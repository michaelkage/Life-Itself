//! Read-only household hardship assessment over shared wallets and due bills.
use serde::{Deserialize, Serialize};
use sre_core::SimInstant;
use sre_economy::{Economy, HouseholdId as EconomyHouseholdId};
use crate::{HouseholdId, ObligationStatus, PopulationState};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum HouseholdFinancialCondition { Stable, Strained, Critical }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HouseholdHardshipPolicy { pub reserve_per_member_minor: u64 }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HouseholdFinancialAssessment {
    pub household: HouseholdId, pub assessed_at: SimInstant, pub shared_wallet_balance_minor: i64,
    pub due_obligations_minor: u64, pub overdue_obligations_minor: u64, pub open_obligation_count: u32,
    pub member_count: u32, pub dependant_count: u32, pub cash_after_due_obligations_minor: i64,
    pub reserve_target_minor: u64, pub condition: HouseholdFinancialCondition,
}
impl PopulationState {
    /// Evaluates real shared-wallet funds and registered due bills without
    /// fabricating income, charging a bill, or silently changing NPC needs.
    pub fn assess_household_finances(&self, economy: &Economy, household_id: HouseholdId,
        tick: SimInstant, policy: HouseholdHardshipPolicy) -> Option<HouseholdFinancialAssessment> {
        let household = economy.household_registry().household(EconomyHouseholdId(household_id.0))?;
        let wallet = economy.ledger.account(household.shared_wallet)?;
        let mut due = 0_u128; let mut overdue = 0_u128; let mut count = 0_u32;
        for item in self.households.iter().filter(|item| item.household == household_id
            && item.status == ObligationStatus::Open && item.due_tick <= tick) {
            due = due.checked_add(item.amount_minor as u128)?;
            if tick > item.due_tick { overdue = overdue.checked_add(item.amount_minor as u128)?; }
            count = count.checked_add(1)?;
        }
        let due = u64::try_from(due).ok()?; let overdue = u64::try_from(overdue).ok()?;
        let members = u32::try_from(household.members.len()).ok()?;
        let dependants = u32::try_from(household.dependants.len()).ok()?;
        let reserve = u128::from(policy.reserve_per_member_minor).checked_mul(u128::from(members))?;
        let reserve = u64::try_from(reserve).ok()?;
        let remaining = i128::from(wallet.debit_balance).checked_sub(i128::from(due))?;
        let remaining_i64 = i64::try_from(remaining).ok()?;
        let condition = if overdue > 0 || remaining < 0 { HouseholdFinancialCondition::Critical }
            else if remaining < i128::from(reserve) { HouseholdFinancialCondition::Strained }
            else { HouseholdFinancialCondition::Stable };
        Some(HouseholdFinancialAssessment {
            household: household_id, assessed_at: tick, shared_wallet_balance_minor: wallet.debit_balance,
            due_obligations_minor: due, overdue_obligations_minor: overdue, open_obligation_count: count,
            member_count: members, dependant_count: dependants, cash_after_due_obligations_minor: remaining_i64,
            reserve_target_minor: reserve, condition,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::HouseholdObligation;
    use sre_economy::{AccountId, CurrencyCode, Household, HouseholdMember, HouseholdPersonId, LedgerAccount};
    #[test]
    fn due_bills_and_dependants_are_visible_in_hardship_assessment() {
        let currency = CurrencyCode::new("NGN").unwrap();
        let mut economy = Economy::default();
        for (id, balance) in [(1, 1_000), (2, 0)] {
            economy.ledger.create_account(LedgerAccount { id: AccountId(id), currency: currency.clone(), debit_balance: balance, allow_overdraft: false }).unwrap();
        }
        economy.register_household(Household {
            id: EconomyHouseholdId(5), shared_wallet: AccountId(1),
            members: [
                (HouseholdPersonId(1), HouseholdMember { person: HouseholdPersonId(1), dependant: false }),
                (HouseholdPersonId(2), HouseholdMember { person: HouseholdPersonId(2), dependant: true }),
            ].into_iter().collect(), budgets: Default::default(), current_period: 0,
            dependants: [HouseholdPersonId(2)].into_iter().collect(), spending_receipts: Default::default(),
        }).unwrap();
        let mut population = PopulationState::default();
        population.households.add(HouseholdObligation {
            id: 9, household: HouseholdId(5), debtor: AccountId(1), creditor: AccountId(2),
            amount_minor: 400, due_tick: SimInstant::from_ticks(3), description: "rent".into(),
            status: ObligationStatus::Open, settlement: None,
        }, &economy.ledger).unwrap();
        let assessment = population.assess_household_finances(&economy, HouseholdId(5),
            SimInstant::from_ticks(4), HouseholdHardshipPolicy { reserve_per_member_minor: 400 }).unwrap();
        assert_eq!(assessment.dependant_count, 1);
        assert_eq!(assessment.due_obligations_minor, 400);
        assert_eq!(assessment.overdue_obligations_minor, 400);
        assert_eq!(assessment.cash_after_due_obligations_minor, 600);
        assert_eq!(assessment.condition, HouseholdFinancialCondition::Critical);
        population.households.settle_many(&mut economy.ledger, &[9], SimInstant::from_ticks(4), sre_economy::TransactionId(90)).unwrap();
        let after_payment = population.assess_household_finances(&economy, HouseholdId(5),
            SimInstant::from_ticks(4), HouseholdHardshipPolicy { reserve_per_member_minor: 400 }).unwrap();
        assert_eq!(after_payment.due_obligations_minor, 0);
        assert_eq!(after_payment.overdue_obligations_minor, 0);
        assert_eq!(after_payment.shared_wallet_balance_minor, 600);
        assert_eq!(after_payment.condition, HouseholdFinancialCondition::Strained);
    }
}
