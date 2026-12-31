//! Household ownership, shared wallets and explicit category budgets.
//!
//! Household membership does not create money. All balances remain in the
//! economy ledger; this module adds accountable ownership and spending limits.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

use crate::{AccountId, Economy, EconomyError, Ledger, TransactionId};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HouseholdId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HouseholdPersonId(pub u64);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HouseholdMember {
    pub person: HouseholdPersonId,
    pub dependant: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BudgetEnvelope {
    pub category: String,
    pub limit_minor: u64,
    pub spent_minor: u64,
    pub period: u64,
}

impl BudgetEnvelope {
    pub fn available_minor(&self) -> u64 {
        self.limit_minor.saturating_sub(self.spent_minor)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Household {
    pub id: HouseholdId,
    pub shared_wallet: AccountId,
    pub members: BTreeMap<HouseholdPersonId, HouseholdMember>,
    pub budgets: BTreeMap<String, BudgetEnvelope>,
    pub current_period: u64,
    pub dependants: BTreeSet<HouseholdPersonId>,
    pub spending_receipts: BTreeMap<TransactionId, (String, u64, u64)>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HouseholdPurchaseRequest {
    pub transaction: TransactionId,
    pub person: HouseholdPersonId,
    pub shopfront: u64,
    pub listing: crate::GoodId,
    pub units: u64,
    pub category: String,
    pub period: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct HouseholdRegistry {
    households: BTreeMap<HouseholdId, Household>,
    person_households: BTreeMap<HouseholdPersonId, HouseholdId>,
}

#[derive(Debug, Eq, PartialEq, Error)]
pub enum HouseholdError {
    #[error("household identifier or member is invalid or already registered")]
    DuplicateOrInvalidMember,
    #[error("household does not exist")]
    UnknownHousehold,
    #[error("person is not a member of this household")]
    NotMember,
    #[error("budget category or limit is invalid")]
    InvalidBudget,
    #[error("budget period must advance monotonically")]
    PeriodRegression,
    #[error("household budget would be exceeded")]
    BudgetExceeded,
    #[error("spending event identifier was reused with different details")]
    ConflictingSpend,
    #[error("numeric arithmetic overflow")]
    ArithmeticOverflow,
    #[error(transparent)]
    Economy(#[from] EconomyError),
    #[error(transparent)]
    Commerce(#[from] crate::CommerceError),
    #[error(transparent)]
    Payroll(#[from] crate::PayrollError),
}

impl HouseholdRegistry {
    pub fn household(&self, id: HouseholdId) -> Option<&Household> {
        self.households.get(&id)
    }

    pub fn household_for(&self, person: HouseholdPersonId) -> Option<&Household> {
        self.person_households.get(&person).and_then(|id| self.households.get(id))
    }

    pub fn households(&self) -> impl Iterator<Item = &Household> {
        self.households.values()
    }

    pub fn register(
        &mut self,
        ledger: &Ledger,
        household: Household,
    ) -> Result<(), HouseholdError> {
        if household.id.0 == 0 || household.shared_wallet.0 == 0
            || household.members.is_empty()
            || household.members.iter().any(|(id, member)| {
                *id != member.person || id.0 == 0 || self.person_households.contains_key(id)
                    || household.dependants.contains(id) != member.dependant
            })
            || household.dependants.iter().any(|person| !household.members.contains_key(person))
            || household.budgets.iter().any(|(key, budget)| {
                key.trim().is_empty() || key != &budget.category
                    || budget.spent_minor > budget.limit_minor
                    || budget.period != household.current_period
            })
            || self.households.contains_key(&household.id)
        {
            return Err(HouseholdError::DuplicateOrInvalidMember);
        }
        if ledger.account(household.shared_wallet).is_none() {
            return Err(EconomyError::UnknownAccount(household.shared_wallet).into());
        }
        let id = household.id;
        for member in household.members.keys() {
            self.person_households.insert(*member, id);
        }
        self.households.insert(id, household);
        Ok(())
    }

    pub fn set_budget(
        &mut self,
        household_id: HouseholdId,
        category: impl Into<String>,
        limit_minor: u64,
    ) -> Result<(), HouseholdError> {
        let category = category.into();
        if category.trim().is_empty() {
            return Err(HouseholdError::InvalidBudget);
        }
        let household = self.households.get_mut(&household_id)
            .ok_or(HouseholdError::UnknownHousehold)?;
        let spent = household.budgets.get(&category)
            .filter(|budget| budget.period == household.current_period)
            .map_or(0, |budget| budget.spent_minor);
        if limit_minor < spent {
            return Err(HouseholdError::InvalidBudget);
        }
        household.budgets.insert(category.clone(), BudgetEnvelope {
            category, limit_minor, spent_minor: spent, period: household.current_period,
        });
        Ok(())
    }

    pub fn advance_period(
        &mut self,
        household_id: HouseholdId,
        next_period: u64,
    ) -> Result<(), HouseholdError> {
        let household = self.households.get_mut(&household_id)
            .ok_or(HouseholdError::UnknownHousehold)?;
        if next_period <= household.current_period {
            return Err(HouseholdError::PeriodRegression);
        }
        household.current_period = next_period;
        for budget in household.budgets.values_mut() {
            budget.period = next_period;
            budget.spent_minor = 0;
        }
        // Keep transaction receipts across periods so an old replay cannot
        // be reclassified as new-period spending.
        Ok(())
    }

    pub fn available_budget(
        &self,
        household_id: HouseholdId,
        person: HouseholdPersonId,
        category: &str,
    ) -> Result<Option<u64>, HouseholdError> {
        let household = self.households.get(&household_id)
            .ok_or(HouseholdError::UnknownHousehold)?;
        if !household.members.contains_key(&person) {
            return Err(HouseholdError::NotMember);
        }
        Ok(household.budgets.get(category).map(BudgetEnvelope::available_minor))
    }

    pub fn record_spend(
        &mut self,
        household_id: HouseholdId,
        person: HouseholdPersonId,
        transaction: TransactionId,
        category: &str,
        amount_minor: u64,
        period: u64,
    ) -> Result<(), HouseholdError> {
        if amount_minor == 0 || category.trim().is_empty() {
            return Err(HouseholdError::InvalidBudget);
        }
        let household = self.households.get_mut(&household_id)
            .ok_or(HouseholdError::UnknownHousehold)?;
        if !household.members.contains_key(&person) {
            return Err(HouseholdError::NotMember);
        }
        if let Some(previous) = household.spending_receipts.get(&transaction) {
            return if previous == &(category.to_owned(), amount_minor, period) {
                Ok(())
            } else {
                Err(HouseholdError::ConflictingSpend)
            };
        }
        if period != household.current_period {
            return Err(HouseholdError::PeriodRegression);
        }
        let budget = household.budgets.get_mut(category)
            .ok_or(HouseholdError::InvalidBudget)?;
        if budget.period != period || amount_minor > budget.available_minor() {
            return Err(HouseholdError::BudgetExceeded);
        }
        budget.spent_minor = budget.spent_minor.checked_add(amount_minor)
            .ok_or(HouseholdError::ArithmeticOverflow)?;
        household.spending_receipts.insert(
            transaction, (category.to_owned(), amount_minor, period),
        );
        Ok(())
    }
}

impl Economy {
    pub fn register_household(
        &mut self,
        household: Household,
    ) -> Result<(), HouseholdError> {
        let mut staged = self.clone();
        staged.households.register(&staged.ledger, household.clone())?;
        for member in household.members.keys() {
            let person = member.0;
            match staged.commerce.customer_account(person) {
                Some(existing) if existing == household.shared_wallet => {}
                Some(_) => return Err(HouseholdError::DuplicateOrInvalidMember),
                None => staged.register_customer_wallet(person, household.shared_wallet)?,
            }
            // Payroll credits for household members land in the shared wallet
            // by default, so employment income is visible to household budgets.
            match staged.payroll.employee_wallet(person) {
                Some(existing) if existing == household.shared_wallet => {}
                Some(_) => return Err(HouseholdError::DuplicateOrInvalidMember),
                None => staged.register_employee_wallet(person, household.shared_wallet)?,
            }
        }
        *self = staged;
        Ok(())
    }

    pub fn household_registry(&self) -> &HouseholdRegistry {
        &self.households
    }

    /// Purchases against a shared household wallet and category budget.
    /// Ledger settlement, shop stock, and budget receipt commit together.
    pub fn purchase_for_household(
        &mut self,
        request: HouseholdPurchaseRequest,
    ) -> Result<crate::SaleReceipt, HouseholdError> {
        let HouseholdPurchaseRequest {
            transaction, person, shopfront, listing, units, category, period,
        } = request;
        let household_id = *self.households.person_households.get(&person)
            .ok_or(HouseholdError::NotMember)?;
        let household = self.households.household(household_id)
            .ok_or(HouseholdError::UnknownHousehold)?;
        let wallet = household.shared_wallet;
        let listing_data = self.commerce.listing(listing)
            .ok_or(crate::CommerceError::UnknownListing)?;
        let amount = u128::from(listing_data.unit_price_minor()?)
            .checked_mul(u128::from(units))
            .ok_or(HouseholdError::ArithmeticOverflow)?;
        let amount = u64::try_from(amount).map_err(|_| HouseholdError::ArithmeticOverflow)?;
        let available = self.households.available_budget(household_id, person, &category)?
            .ok_or(HouseholdError::InvalidBudget)?;
        if amount > available {
            return Err(HouseholdError::BudgetExceeded);
        }
        let mut staged = self.clone();
        let receipt = staged.purchase_at_shopfront(
            transaction, person.0, shopfront, listing, units,
        )?;
        if receipt.total_minor != amount || staged.commerce.customer_account(person.0) != Some(wallet) {
            return Err(HouseholdError::ConflictingSpend);
        }
        staged.households.record_spend(
            household_id, person, transaction, &category, receipt.total_minor, period,
        )?;
        *self = staged;
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommerceListing, CommerceShopfront, CurrencyCode, LedgerAccount};

    #[test]
    fn household_members_share_one_wallet_and_budgets_are_replay_safe() {
        let mut economy = Economy::default();
        let currency = CurrencyCode::new("NGN").unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(20), currency, debit_balance: 50_000, allow_overdraft: false,
        }).unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(21), currency: CurrencyCode::new("NGN").unwrap(),
            debit_balance: 0, allow_overdraft: true,
        }).unwrap();
        let household = Household {
            id: HouseholdId(1),
            shared_wallet: AccountId(20),
            members: [
                (HouseholdPersonId(10), HouseholdMember { person: HouseholdPersonId(10), dependant: false }),
                (HouseholdPersonId(11), HouseholdMember { person: HouseholdPersonId(11), dependant: true }),
            ].into_iter().collect(),
            budgets: BTreeMap::new(),
            current_period: 1,
            dependants: [HouseholdPersonId(11)].into_iter().collect(),
            spending_receipts: BTreeMap::new(),
        };
        economy.register_household(household).unwrap();
        assert_eq!(economy.commerce.customer_account(10), Some(AccountId(20)));
        assert_eq!(economy.commerce.customer_account(11), Some(AccountId(20)));
        assert_eq!(economy.payroll.employee_wallet(10), Some(AccountId(20)));
        assert_eq!(economy.payroll.employee_wallet(11), Some(AccountId(20)));
        economy.register_employer_account(77, AccountId(21)).unwrap();
        let wage = economy.settle_attendance_wage(crate::WageSettlementRequest {
            attendance_event_id: 700, transaction: TransactionId(92),
            person: 10, employer: 77, worked_minutes: 60,
            hourly_wage_minor: 1_500, period: 1,
        }).unwrap();
        assert_eq!(wage.amount_minor, 1_500);
        assert_eq!(economy.ledger.account(AccountId(20)).unwrap().debit_balance, 51_500);
        economy.commerce.register_listing(CommerceListing {
            id: crate::GoodId(5), seller: 99, seller_account: AccountId(21),
            name: "Rice".into(), currency: CurrencyCode::new("NGN").unwrap(),
            base_unit_price_minor: 1_000, available_units: 10,
            max_elasticity_bps: 0, fulfilled_demand_units: 0,
        }).unwrap();
        economy.register_shopfront(CommerceShopfront {
            id: 5, world_object_id: 50, location_id: 60,
            listings: [crate::GoodId(5)].into_iter().collect(),
        }).unwrap();
        economy.households.set_budget(HouseholdId(1), "food", 10_000).unwrap();
        economy.households.record_spend(
            HouseholdId(1), HouseholdPersonId(10), TransactionId(90), "food", 3_000, 1,
        ).unwrap();
        economy.households.record_spend(
            HouseholdId(1), HouseholdPersonId(10), TransactionId(90), "food", 3_000, 1,
        ).unwrap();
        assert_eq!(
            economy.households.available_budget(HouseholdId(1), HouseholdPersonId(11), "food").unwrap(),
            Some(7_000),
        );
        let quote = economy.plan_customer_shopping(
            11,
            &crate::CommerceNeedProfile {
                category: "food".into(),
                acceptable_goods: [crate::GoodId(5)].into_iter().collect(),
                desired_units: 10,
            },
        ).unwrap().unwrap();
        assert_eq!(quote.units, 7);
        assert_eq!(quote.total_minor, 7_000);
        let receipt = economy.purchase_for_household(HouseholdPurchaseRequest {
            transaction: TransactionId(91),
            person: HouseholdPersonId(11),
            shopfront: 5,
            listing: crate::GoodId(5),
            units: 2,
            category: "food".into(),
            period: 1,
        }).unwrap();
        assert_eq!(receipt.total_minor, 2_000);
        assert_eq!(economy.ledger.account(AccountId(20)).unwrap().debit_balance, 49_500);
        assert_eq!(
            economy.households.available_budget(HouseholdId(1), HouseholdPersonId(10), "food").unwrap(),
            Some(5_000),
        );
        assert_eq!(economy.commerce.listing(crate::GoodId(5)).unwrap().available_units, 8);
        economy.households.advance_period(HouseholdId(1), 2).unwrap();
        assert_eq!(
            economy.households.record_spend(
                HouseholdId(1), HouseholdPersonId(10), TransactionId(90), "food", 3_000, 2,
            ),
            Err(HouseholdError::ConflictingSpend),
        );
        assert_eq!(
            economy.households.available_budget(HouseholdId(1), HouseholdPersonId(11), "food").unwrap(),
            Some(10_000),
        );
    }
}
