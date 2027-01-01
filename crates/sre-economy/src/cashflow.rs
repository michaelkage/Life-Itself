//! Reconciled business cash-flow records derived from real ledger transactions.
//!
//! This book never creates money. Each entry is accepted only when the referenced
//! transaction exists and its postings move the production treasury in the
//! direction required by the classified business event.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

use crate::{AccountId, Economy, Ledger, ProductionSiteId, Side, TransactionId};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BusinessCashFlowKind {
    SalesRevenue,
    CapitalInjection,
    SupplierPayment,
    ProductionOperatingCost,
    Payroll,
    OwnerWithdrawal,
}

impl BusinessCashFlowKind {
    fn expects_inflow(self) -> bool {
        matches!(self, Self::SalesRevenue | Self::CapitalInjection)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BusinessCashFlowEntry {
    pub site: ProductionSiteId,
    pub period: u64,
    pub event_id: u64,
    pub transaction: TransactionId,
    pub kind: BusinessCashFlowKind,
    /// Signed change to the site's treasury debit balance. Positive is cash in.
    pub signed_amount_minor: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BusinessCashFlowStatement {
    pub site: ProductionSiteId,
    pub period: u64,
    pub opening_cash_minor: i64,
    pub sales_revenue_minor: u64,
    pub capital_injections_minor: u64,
    pub supplier_payments_minor: u64,
    pub production_costs_minor: u64,
    pub payroll_minor: u64,
    pub owner_withdrawals_minor: u64,
    pub net_cash_flow_minor: i64,
    pub closing_cash_minor: i64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct BusinessCashFlowBook {
    entries: BTreeMap<(ProductionSiteId, u64), BusinessCashFlowEntry>,
    transaction_events: BTreeMap<(ProductionSiteId, TransactionId), u64>,
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum BusinessCashFlowError {
    #[error("business cash-flow event ID must be non-zero")]
    InvalidEventId,
    #[error("business treasury account does not exist")]
    UnknownTreasury,
    #[error("ledger transaction does not exist")]
    UnknownTransaction,
    #[error("ledger transaction does not move the business treasury")]
    NoTreasuryMovement,
    #[error("ledger movement direction does not match the cash-flow category")]
    DirectionMismatch,
    #[error("cash-flow event ID was replayed with different details")]
    ConflictingReplay,
    #[error("ledger transaction was already classified for this business")]
    TransactionAlreadyClassified,
    #[error("cash-flow arithmetic overflow")]
    ArithmeticOverflow,
}

impl BusinessCashFlowBook {
    pub fn entries(&self) -> impl Iterator<Item = &BusinessCashFlowEntry> {
        self.entries.values()
    }

    pub fn record(
        &mut self,
        ledger: &Ledger,
        site: ProductionSiteId,
        treasury: AccountId,
        period: u64,
        event_id: u64,
        transaction_id: TransactionId,
        kind: BusinessCashFlowKind,
    ) -> Result<&BusinessCashFlowEntry, BusinessCashFlowError> {
        if event_id == 0 { return Err(BusinessCashFlowError::InvalidEventId); }
        if ledger.account(treasury).is_none() { return Err(BusinessCashFlowError::UnknownTreasury); }
        let transaction = ledger.transaction(transaction_id).ok_or(BusinessCashFlowError::UnknownTransaction)?;
        let delta = transaction.postings.iter().filter(|posting| posting.account == treasury)
            .try_fold(0_i128, |sum, posting| {
                let amount = i128::from(posting.amount_minor);
                match posting.side {
                    Side::Debit => sum.checked_add(amount),
                    Side::Credit => sum.checked_sub(amount),
                }.ok_or(BusinessCashFlowError::ArithmeticOverflow)
            })?;
        if delta == 0 { return Err(BusinessCashFlowError::NoTreasuryMovement); }
        if (delta > 0) != kind.expects_inflow() { return Err(BusinessCashFlowError::DirectionMismatch); }
        let signed_amount_minor = i64::try_from(delta).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?;
        let entry = BusinessCashFlowEntry {
            site, period, event_id, transaction: transaction_id, kind, signed_amount_minor,
        };
        let key = (site, event_id);
        if let Some(previous) = self.entries.get(&key) {
            return if previous == &entry { Ok(self.entries.get(&key).expect("entry exists")) }
            else { Err(BusinessCashFlowError::ConflictingReplay) };
        }
        if self.transaction_events.contains_key(&(site, transaction_id)) {
            return Err(BusinessCashFlowError::TransactionAlreadyClassified);
        }
        self.transaction_events.insert((site, transaction_id), event_id);
        self.entries.insert(key, entry);
        Ok(self.entries.get(&key).expect("entry was inserted"))
    }

    pub fn statement(
        &self,
        ledger: &Ledger,
        site: ProductionSiteId,
        treasury: AccountId,
        period: u64,
    ) -> Result<BusinessCashFlowStatement, BusinessCashFlowError> {
        let closing = ledger.account(treasury).ok_or(BusinessCashFlowError::UnknownTreasury)?.debit_balance;
        let mut totals = [0_i128; 6];
        let mut net = 0_i128;
        for entry in self.entries.values().filter(|entry| entry.site == site && entry.period == period) {
            let amount = i128::from(entry.signed_amount_minor);
            net = net.checked_add(amount).ok_or(BusinessCashFlowError::ArithmeticOverflow)?;
            let index = match entry.kind {
                BusinessCashFlowKind::SalesRevenue => 0,
                BusinessCashFlowKind::CapitalInjection => 1,
                BusinessCashFlowKind::SupplierPayment => 2,
                BusinessCashFlowKind::ProductionOperatingCost => 3,
                BusinessCashFlowKind::Payroll => 4,
                BusinessCashFlowKind::OwnerWithdrawal => 5,
            };
            totals[index] = totals[index].checked_add(amount.abs()).ok_or(BusinessCashFlowError::ArithmeticOverflow)?;
        }
        let net_i64 = i64::try_from(net).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?;
        let opening = i128::from(closing).checked_sub(net).ok_or(BusinessCashFlowError::ArithmeticOverflow)?;
        Ok(BusinessCashFlowStatement {
            site, period, opening_cash_minor: i64::try_from(opening).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?,
            sales_revenue_minor: u64::try_from(totals[0]).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?,
            capital_injections_minor: u64::try_from(totals[1]).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?,
            supplier_payments_minor: u64::try_from(totals[2]).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?,
            production_costs_minor: u64::try_from(totals[3]).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?,
            payroll_minor: u64::try_from(totals[4]).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?,
            owner_withdrawals_minor: u64::try_from(totals[5]).map_err(|_| BusinessCashFlowError::ArithmeticOverflow)?,
            net_cash_flow_minor: net_i64,
            closing_cash_minor: closing,
        })
    }
}

impl Economy {
    pub fn record_business_cash_flow(
        &mut self,
        site: ProductionSiteId,
        period: u64,
        event_id: u64,
        transaction: TransactionId,
        kind: BusinessCashFlowKind,
    ) -> Result<&BusinessCashFlowEntry, BusinessCashFlowError> {
        let treasury = self.enterprises.site(site).ok_or(BusinessCashFlowError::UnknownTreasury)?.treasury_account;
        self.business_cash_flow.record(&self.ledger, site, treasury, period, event_id, transaction, kind)
    }

    pub fn business_cash_flow(&self) -> &BusinessCashFlowBook { &self.business_cash_flow }

    pub fn business_cash_flow_statement(
        &self,
        site: ProductionSiteId,
        period: u64,
    ) -> Result<BusinessCashFlowStatement, BusinessCashFlowError> {
        let treasury = self.enterprises.site(site).ok_or(BusinessCashFlowError::UnknownTreasury)?.treasury_account;
        self.business_cash_flow.statement(&self.ledger, site, treasury, period)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BusinessStatus, CurrencyCode, LedgerAccount, ProductionSite};

    #[test]
    fn statement_reconciles_real_sales_supplier_cost_and_payroll_transactions() {
        let currency = CurrencyCode::new("NGN").unwrap();
        let mut economy = Economy::default();
        for (id, balance) in [(1, 10_000), (2, 0), (3, 0)] {
            economy.ledger.create_account(LedgerAccount {
                id: AccountId(id), currency: currency.clone(), debit_balance: balance, allow_overdraft: true,
            }).unwrap();
        }
        economy.register_production_site(ProductionSite {
            id: ProductionSiteId(7), name: "Bakery".into(), treasury_account: AccountId(2),
            operating_cost_account: AccountId(3), inventory: Default::default(),
            status: BusinessStatus::Operating, capacity_per_batch: 10, operating_cost_per_unit_minor: 0,
        }).unwrap();
        economy.ledger.apply(crate::LedgerTransaction {
            id: TransactionId(10), memo: "actual customer sale".into(),
            postings: vec![
                crate::Posting { account: AccountId(2), side: crate::Side::Debit, amount_minor: 500 },
                crate::Posting { account: AccountId(1), side: crate::Side::Credit, amount_minor: 500 },
            ],
        }).unwrap();
        economy.record_business_cash_flow(ProductionSiteId(7), 4, 1, TransactionId(10), BusinessCashFlowKind::SalesRevenue).unwrap();
        economy.ledger.apply(crate::LedgerTransaction {
            id: TransactionId(11), memo: "actual supplier payment".into(),
            postings: vec![
                crate::Posting { account: AccountId(1), side: crate::Side::Debit, amount_minor: 100 },
                crate::Posting { account: AccountId(2), side: crate::Side::Credit, amount_minor: 100 },
            ],
        }).unwrap();
        economy.record_business_cash_flow(ProductionSiteId(7), 4, 2, TransactionId(11), BusinessCashFlowKind::SupplierPayment).unwrap();
        let statement = economy.business_cash_flow_statement(ProductionSiteId(7), 4).unwrap();
        assert_eq!(statement.opening_cash_minor, 0);
        assert_eq!(statement.sales_revenue_minor, 500);
        assert_eq!(statement.supplier_payments_minor, 100);
        assert_eq!(statement.net_cash_flow_minor, 400);
        assert_eq!(statement.closing_cash_minor, 400);
        assert_eq!(
            economy.record_business_cash_flow(ProductionSiteId(7), 4, 2, TransactionId(11), BusinessCashFlowKind::SupplierPayment).unwrap().signed_amount_minor,
            -100,
        );
        assert_eq!(
            economy.record_business_cash_flow(ProductionSiteId(7), 4, 3, TransactionId(11), BusinessCashFlowKind::Payroll),
            Err(BusinessCashFlowError::TransactionAlreadyClassified),
        );
    }

    #[test]
    fn cash_flow_rejects_a_category_that_does_not_match_the_real_posting_direction() {
        let currency = CurrencyCode::new("NGN").unwrap();
        let mut economy = Economy::default();
        for id in [1, 2, 3] {
            economy.ledger.create_account(LedgerAccount { id: AccountId(id), currency: currency.clone(), debit_balance: 1_000, allow_overdraft: true }).unwrap();
        }
        economy.register_production_site(ProductionSite {
            id: ProductionSiteId(8), name: "Workshop".into(), treasury_account: AccountId(2),
            operating_cost_account: AccountId(3), inventory: Default::default(),
            status: BusinessStatus::Operating, capacity_per_batch: 1, operating_cost_per_unit_minor: 0,
        }).unwrap();
        economy.ledger.apply(crate::LedgerTransaction { id: TransactionId(20), memo: "expense".into(), postings: vec![
            crate::Posting { account: AccountId(1), side: crate::Side::Debit, amount_minor: 50 },
            crate::Posting { account: AccountId(2), side: crate::Side::Credit, amount_minor: 50 },
        ]}).unwrap();
        assert_eq!(
            economy.record_business_cash_flow(ProductionSiteId(8), 1, 1, TransactionId(20), BusinessCashFlowKind::SalesRevenue),
            Err(BusinessCashFlowError::DirectionMismatch),
        );
    }
}
