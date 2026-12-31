//! Replay-safe wage settlement against host-confirmed attendance records.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

use crate::{
    AccountId, Economy, EconomyError, LedgerTransaction, Posting, Side, TransactionId,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WageSettlementRequest {
    pub attendance_event_id: u64,
    pub transaction: TransactionId,
    pub person: u64,
    pub employer: u64,
    pub worked_minutes: u32,
    pub hourly_wage_minor: u64,
    pub period: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WageReceipt {
    pub attendance_event_id: u64,
    pub transaction: TransactionId,
    pub person: u64,
    pub employee_account: AccountId,
    pub employer: u64,
    pub employer_account: AccountId,
    pub worked_minutes: u32,
    pub hourly_wage_minor: u64,
    pub amount_minor: u64,
    pub period: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PayrollMarket {
    employee_wallets: BTreeMap<u64, AccountId>,
    employer_accounts: BTreeMap<u64, AccountId>,
    settlements: BTreeMap<u64, (WageSettlementRequest, WageReceipt)>,
}

#[derive(Debug, Eq, PartialEq, Error)]
pub enum PayrollError {
    #[error("employee or payroll account is invalid")]
    InvalidAccount,
    #[error("employee wallet is not registered")]
    UnknownEmployeeWallet,
    #[error("employer settlement account is not registered")]
    UnknownEmployerAccount,
    #[error("attendance event, worked minutes or wage is invalid")]
    InvalidAttendance,
    #[error("wage rounds to zero minor currency units")]
    ZeroPayableWage,
    #[error("attendance event was replayed with conflicting wage details")]
    ConflictingReplay,
    #[error("numeric arithmetic overflow")]
    ArithmeticOverflow,
    #[error(transparent)]
    Economy(#[from] EconomyError),
}

impl PayrollMarket {
    pub fn employee_wallet(&self, person: u64) -> Option<AccountId> {
        self.employee_wallets.get(&person).copied()
    }

    pub fn receipt(&self, attendance_event_id: u64) -> Option<&WageReceipt> {
        self.settlements.get(&attendance_event_id).map(|(_, receipt)| receipt)
    }
}

impl Economy {
    /// Returns the registered treasury used to pay an employer's actual wages.
    pub fn employer_account(&self, employer: u64) -> Option<AccountId> {
        self.payroll.employer_accounts.get(&employer).copied()
    }

    pub fn register_employee_wallet(
        &mut self,
        person: u64,
        account: AccountId,
    ) -> Result<(), PayrollError> {
        if person == 0 || self.ledger.account(account).is_none()
            || self.payroll.employee_wallet(person).is_some()
        {
            return Err(PayrollError::InvalidAccount);
        }
        self.payroll.employee_wallets.insert(person, account);
        Ok(())
    }

    pub fn register_employer_account(
        &mut self,
        employer: u64,
        account: AccountId,
    ) -> Result<(), PayrollError> {
        if employer == 0 || self.ledger.account(account).is_none()
            || self.payroll.employer_accounts.contains_key(&employer) {
            return Err(PayrollError::InvalidAccount);
        }
        self.payroll.employer_accounts.insert(employer, account);
        Ok(())
    }

    /// Pays only explicitly recorded worked minutes. The attendance event ID
    /// is the idempotency key; no shift schedule is interpreted as attendance.
    pub fn settle_attendance_wage(
        &mut self,
        request: WageSettlementRequest,
    ) -> Result<WageReceipt, PayrollError> {
        if request.attendance_event_id == 0 || request.person == 0 || request.employer == 0
            || request.worked_minutes == 0 || request.hourly_wage_minor == 0
        {
            return Err(PayrollError::InvalidAttendance);
        }
        if let Some((previous, receipt)) = self.payroll.settlements.get(&request.attendance_event_id) {
            return if previous == &request {
                Ok(receipt.clone())
            } else {
                Err(PayrollError::ConflictingReplay)
            };
        }
        let employee_account = self.payroll.employee_wallet(request.person)
            .ok_or(PayrollError::UnknownEmployeeWallet)?;
        let employer_account = self.payroll.employer_accounts.get(&request.employer).copied()
            .ok_or(PayrollError::UnknownEmployerAccount)?;
        if employee_account == employer_account {
            return Err(PayrollError::InvalidAccount);
        }
        let employer = self.ledger.account(employer_account)
            .ok_or(EconomyError::UnknownAccount(employer_account))?;
        let employee = self.ledger.account(employee_account)
            .ok_or(EconomyError::UnknownAccount(employee_account))?;
        if employer.currency != employee.currency {
            return Err(EconomyError::CurrencyMismatch.into());
        }
        let amount = u128::from(request.hourly_wage_minor)
            .checked_mul(u128::from(request.worked_minutes))
            .ok_or(PayrollError::ArithmeticOverflow)? / 60;
        let amount = u64::try_from(amount).map_err(|_| PayrollError::ArithmeticOverflow)?;
        if amount == 0 { return Err(PayrollError::ZeroPayableWage); }
        let amount_i64 = i64::try_from(amount).map_err(|_| PayrollError::ArithmeticOverflow)?;

        let mut staged = self.clone();
        staged.ledger.apply(LedgerTransaction {
            id: request.transaction,
            memo: format!("wage payment for person {}", request.person),
            postings: vec![
                Posting { account: employee_account, side: Side::Debit, amount_minor: amount_i64 },
                Posting { account: employer_account, side: Side::Credit, amount_minor: amount_i64 },
            ],
        })?;
        let receipt = WageReceipt {
            attendance_event_id: request.attendance_event_id,
            transaction: request.transaction,
            person: request.person,
            employee_account,
            employer: request.employer,
            employer_account,
            worked_minutes: request.worked_minutes,
            hourly_wage_minor: request.hourly_wage_minor,
            amount_minor: amount,
            period: request.period,
        };
        staged.payroll.settlements.insert(request.attendance_event_id, (request, receipt.clone()));
        *self = staged;
        Ok(receipt)
    }

    pub fn payroll_market(&self) -> &PayrollMarket {
        &self.payroll
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CurrencyCode, LedgerAccount};

    #[test]
    fn attendance_wages_transfer_funds_once_and_conflicts_are_rejected() {
        let mut economy = Economy::default();
        let currency = CurrencyCode::new("NGN").unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(1), currency: currency.clone(),
            debit_balance: 1_000_000, allow_overdraft: false,
        }).unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(2), currency,
            debit_balance: 0, allow_overdraft: false,
        }).unwrap();
        economy.register_employee_wallet(7, AccountId(2)).unwrap();
        economy.register_employer_account(1, AccountId(1)).unwrap();
        let request = WageSettlementRequest {
            attendance_event_id: 90,
            transaction: TransactionId(91),
            person: 7,
            employer: 1,
            worked_minutes: 120,
            hourly_wage_minor: 250_000,
            period: 4,
        };
        let receipt = economy.settle_attendance_wage(request).unwrap();
        assert_eq!(receipt.amount_minor, 500_000);
        assert_eq!(economy.ledger.account(AccountId(1)).unwrap().debit_balance, 500_000);
        assert_eq!(economy.ledger.account(AccountId(2)).unwrap().debit_balance, 500_000);
        assert_eq!(economy.settle_attendance_wage(request).unwrap(), receipt);
        let mut conflict = request;
        conflict.worked_minutes = 180;
        assert_eq!(economy.settle_attendance_wage(conflict), Err(PayrollError::ConflictingReplay));
        assert_eq!(economy.ledger.account(AccountId(2)).unwrap().debit_balance, 500_000);
    }
}
