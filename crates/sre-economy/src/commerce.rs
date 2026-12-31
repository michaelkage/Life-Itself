//! Deterministic, inventory-backed commerce with replay-safe settlement.
//!
//! Prices respond to fulfilled demand and available supply. No background
//! sales, fabricated customers, or random price movements are generated:
//! callers submit concrete purchase and restock events.

use super::{
    AccountId, Economy, EconomyError, LedgerTransaction, Posting, Side,
    TransactionId,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GoodId(pub u64);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommerceListing {
    pub id: GoodId,
    pub seller: u64,
    pub seller_account: AccountId,
    pub name: String,
    pub currency: super::CurrencyCode,
    pub base_unit_price_minor: u64,
    pub available_units: u64,
    /// Maximum scarcity premium over base price, in basis points.
    pub max_elasticity_bps: u16,
    /// Fulfilled demand since the most recent explicit restock.
    pub fulfilled_demand_units: u64,
}

impl CommerceListing {
    pub fn unit_price_minor(&self) -> Result<u64, CommerceError> {
        let denominator = u128::from(self.available_units)
            .checked_add(u128::from(self.fulfilled_demand_units))
            .ok_or(CommerceError::ArithmeticOverflow)?;
        if denominator == 0 {
            return Ok(self.base_unit_price_minor);
        }
        let demand_share = u128::from(self.fulfilled_demand_units)
            .checked_mul(10_000)
            .ok_or(CommerceError::ArithmeticOverflow)?
            / denominator;
        let premium = demand_share
            .checked_mul(u128::from(self.max_elasticity_bps))
            .ok_or(CommerceError::ArithmeticOverflow)?
            / 10_000;
        let multiplier = 10_000_u128 + premium;
        let price = u128::from(self.base_unit_price_minor)
            .checked_mul(multiplier)
            .ok_or(CommerceError::ArithmeticOverflow)?
            / 10_000;
        u64::try_from(price).map_err(|_| CommerceError::ArithmeticOverflow)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RestockRequest {
    pub event: TransactionId,
    pub listing: GoodId,
    pub units: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RestockReceipt {
    pub event: TransactionId,
    pub listing: GoodId,
    pub units: u64,
    pub remaining_units: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommerceShopfront {
    pub id: u64,
    pub world_object_id: u64,
    pub location_id: u64,
    pub listings: std::collections::BTreeSet<GoodId>,
}


#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommerceNeedProfile {
    pub category: String,
    pub acceptable_goods: std::collections::BTreeSet<GoodId>,
    pub desired_units: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShoppingPlan {
    pub customer: u64,
    pub category: String,
    pub wallet: AccountId,
    pub shopfront: u64,
    pub world_object_id: u64,
    pub location_id: u64,
    pub listing: GoodId,
    pub units: u64,
    pub unit_price_minor: u64,
    pub total_minor: u64,
    pub currency: super::CurrencyCode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PurchaseRequest {
    pub transaction: TransactionId,
    pub buyer: u64,
    pub buyer_account: AccountId,
    pub listing: GoodId,
    pub units: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SaleReceipt {
    pub transaction: TransactionId,
    pub buyer: u64,
    pub seller: u64,
    pub listing: GoodId,
    pub units: u64,
    pub unit_price_minor: u64,
    pub total_minor: u64,
    pub currency: super::CurrencyCode,
    pub remaining_units: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommerceMarket {
    listings: BTreeMap<GoodId, CommerceListing>,
    purchases: BTreeMap<TransactionId, (PurchaseRequest, SaleReceipt)>,
    restocks: BTreeMap<TransactionId, (RestockRequest, RestockReceipt)>,
    customer_accounts: BTreeMap<u64, AccountId>,
    shopfronts: BTreeMap<u64, CommerceShopfront>,
    #[serde(default)]
    shopping_intents: BTreeMap<(u64, u64), (String, ShoppingPlan)>,
    #[serde(default = "initial_autonomous_purchase_transaction_id")]
    next_autonomous_purchase_transaction_id: u64,
}

#[derive(Debug, Eq, PartialEq, Error)]
pub enum CommerceError {
    #[error("listing identifier already exists")]
    DuplicateListing,
    #[error("listing does not exist")]
    UnknownListing,
    #[error("listing name, price, stock, or elasticity is invalid")]
    InvalidListing,
    #[error("requested quantity is zero")]
    ZeroQuantity,
    #[error("insufficient stock")]
    InsufficientStock,
    #[error("transaction identifier was reused with different purchase details")]
    ConflictingPurchase,
    #[error("restock event identifier was reused with different details")]
    ConflictingRestock,
    #[error("buyer and seller must be distinct parties and ledger accounts")]
    InvalidPurchase,
    #[error("customer wallet is not registered")]
    UnknownCustomer,
    #[error("shopfront is invalid or already registered")]
    InvalidShopfront,
    #[error("good is not sold at this shopfront")]
    GoodNotSoldHere,
    #[error("shopping profile is invalid")]
    InvalidShoppingProfile,
    #[error("shopping goal identifier is invalid")]
    InvalidShoppingGoal,
    #[error("shopping goal was reused with a conflicting customer or profile")]
    ConflictingShoppingIntent,
    #[error("autonomous shopping transaction ID space is exhausted")]
    ShoppingTransactionIdExhausted,
    #[error("numeric arithmetic overflow")]
    ArithmeticOverflow,
    #[error(transparent)]
    Economy(#[from] EconomyError),
}

fn initial_autonomous_purchase_transaction_id() -> u64 { 1_u64 << 59 }

impl CommerceMarket {
    pub fn listing(&self, id: GoodId) -> Option<&CommerceListing> {
        self.listings.get(&id)
    }

    pub fn listings(&self) -> impl Iterator<Item = &CommerceListing> {
        self.listings.values()
    }

    pub fn purchase_receipt(&self, transaction: TransactionId) -> Option<&SaleReceipt> {
        self.purchases.get(&transaction).map(|(_, receipt)| receipt)
    }

    pub fn customer_account(&self, customer: u64) -> Option<AccountId> {
        self.customer_accounts.get(&customer).copied()
    }

    pub fn shopfront(&self, id: u64) -> Option<&CommerceShopfront> {
        self.shopfronts.get(&id)
    }

    pub fn register_shopfront(&mut self, shopfront: CommerceShopfront) -> Result<(), CommerceError> {
        if shopfront.id == 0 || shopfront.world_object_id == 0 || shopfront.location_id == 0
            || shopfront.listings.is_empty() || self.shopfronts.contains_key(&shopfront.id)
            || shopfront.listings.iter().any(|id| !self.listings.contains_key(id))
        {
            return Err(CommerceError::InvalidShopfront);
        }
        self.shopfronts.insert(shopfront.id, shopfront);
        Ok(())
    }

    pub fn register_listing(&mut self, listing: CommerceListing) -> Result<(), CommerceError> {
        if listing.name.trim().is_empty()
            || listing.base_unit_price_minor == 0
            || listing.max_elasticity_bps > 10_000
        {
            return Err(CommerceError::InvalidListing);
        }
        if self.listings.contains_key(&listing.id) {
            return Err(CommerceError::DuplicateListing);
        }
        self.listings.insert(listing.id, listing);
        Ok(())
    }

    pub fn restock_receipt(&self, event: TransactionId) -> Option<&RestockReceipt> {
        self.restocks.get(&event).map(|(_, receipt)| receipt)
    }

    /// Adds real inventory supplied by a production, delivery, or restock event.
    /// The event identity makes supply changes replay-safe.
    pub fn restock(&mut self, request: RestockRequest) -> Result<RestockReceipt, CommerceError> {
        if request.units == 0 {
            return Err(CommerceError::ZeroQuantity);
        }
        if let Some((previous, receipt)) = self.restocks.get(&request.event) {
            return if previous == &request {
                Ok(receipt.clone())
            } else {
                Err(CommerceError::ConflictingRestock)
            };
        }
        let listing = self.listings.get_mut(&request.listing).ok_or(CommerceError::UnknownListing)?;
        listing.available_units = listing.available_units
            .checked_add(request.units).ok_or(CommerceError::ArithmeticOverflow)?;
        let receipt = RestockReceipt {
            event: request.event,
            listing: request.listing,
            units: request.units,
            remaining_units: listing.available_units,
        };
        self.restocks.insert(request.event, (request, receipt.clone()));
        Ok(receipt)
    }
}

impl Economy {

    /// Returns the cheapest currently affordable physical shop for an explicit need profile.
    /// This is a quote only: it never reserves inventory or changes balances.
    pub fn plan_customer_shopping(
        &self,
        customer: u64,
        profile: &CommerceNeedProfile,
    ) -> Result<Option<ShoppingPlan>, CommerceError> {
        if profile.category.trim().is_empty() || profile.acceptable_goods.is_empty()
            || profile.desired_units == 0 {
            return Err(CommerceError::InvalidShoppingProfile);
        }
        let wallet_id = self.commerce.customer_account(customer)
            .ok_or(CommerceError::UnknownCustomer)?;
        let wallet = self.ledger.account(wallet_id)
            .ok_or(EconomyError::UnknownAccount(wallet_id))?;
        // A household quote must respect the same active category envelope
        // that settlement will enforce. Missing household budgets mean no
        // authorized spend, not unlimited purchasing power.
        let budget_available = self.households.household_for(
            crate::HouseholdPersonId(customer),
        ).map_or(u64::MAX, |household| {
            household.budgets.get(&profile.category)
                .filter(|budget| budget.period == household.current_period)
                .map_or(0, crate::BudgetEnvelope::available_minor)
        });
        let mut best: Option<ShoppingPlan> = None;
        for front in self.commerce.shopfronts.values() {
            for good in front.listings.intersection(&profile.acceptable_goods) {
                let Some(listing) = self.commerce.listing(*good) else { continue; };
                if listing.available_units == 0 || listing.currency != wallet.currency { continue; }
                let unit_price = listing.unit_price_minor()?;
                if unit_price == 0 { continue; }
                let stock_limited = profile.desired_units.min(listing.available_units);
                let affordable = if wallet.allow_overdraft {
                    stock_limited
                } else {
                    u64::try_from(wallet.debit_balance.max(0)).unwrap_or(0) / unit_price
                };
                let budget_limited = budget_available / unit_price;
                let units = stock_limited.min(affordable).min(budget_limited);
                if units == 0 { continue; }
                let total = u128::from(unit_price).checked_mul(u128::from(units))
                    .ok_or(CommerceError::ArithmeticOverflow)?;
                let candidate = ShoppingPlan {
                    customer, category: profile.category.clone(), wallet: wallet_id,
                    shopfront: front.id, world_object_id: front.world_object_id,
                    location_id: front.location_id, listing: *good, units,
                    unit_price_minor: unit_price,
                    total_minor: u64::try_from(total).map_err(|_| CommerceError::ArithmeticOverflow)?,
                    currency: listing.currency.clone(),
                };
                let replace = best.as_ref().is_none_or(|current| {
                    (candidate.unit_price_minor, candidate.total_minor, candidate.shopfront, candidate.listing)
                        < (current.unit_price_minor, current.total_minor, current.shopfront, current.listing)
                });
                if replace { best = Some(candidate); }
            }
        }
        Ok(best)
    }

    /// Allocates a durable transaction ID from the reserved autonomous
    /// shopping range. The allocation is part of Economy state and rolls back
    /// with the surrounding simulation tick.
    pub fn allocate_autonomous_purchase_transaction(&mut self) -> Result<TransactionId, CommerceError> {
        let mut next = self.commerce.next_autonomous_purchase_transaction_id.max(1_u64 << 59);
        while next < (1_u64 << 60) {
            let transaction = TransactionId(next);
            next = next.checked_add(1).ok_or(CommerceError::ShoppingTransactionIdExhausted)?;
            if self.ledger.transaction(transaction).is_none()
                && self.commerce.purchase_receipt(transaction).is_none()
            {
                self.commerce.next_autonomous_purchase_transaction_id = next;
                return Ok(transaction);
            }
        }
        Err(CommerceError::ShoppingTransactionIdExhausted)
    }

    /// Selects and persists one exact shop/listing choice for an NPC goal.
    /// Existing intents are returned unchanged; stale selections fail later
    /// rather than silently switching the NPC to a different shop.
    pub fn plan_shopping_for_goal(
        &mut self,
        customer: u64,
        goal_id: u64,
        profile: &CommerceNeedProfile,
    ) -> Result<Option<ShoppingPlan>, CommerceError> {
        if customer == 0 || goal_id == 0 {
            return Err(CommerceError::InvalidShoppingGoal);
        }
        if let Some((category, plan)) = self.commerce.shopping_intents.get(&(customer, goal_id)) {
            return if category == &profile.category && plan.customer == customer {
                Ok(Some(plan.clone()))
            } else {
                Err(CommerceError::ConflictingShoppingIntent)
            };
        }
        let Some(plan) = self.plan_customer_shopping(customer, profile)? else {
            return Ok(None);
        };
        self.commerce.shopping_intents.insert(
            (customer, goal_id), (profile.category.clone(), plan.clone()),
        );
        Ok(Some(plan))
    }

    pub fn shopping_plan_for_goal(&self, customer: u64, goal_id: u64) -> Option<&ShoppingPlan> {
        self.commerce.shopping_intents.get(&(customer, goal_id)).map(|(_, plan)| plan)
    }

    /// Clears a shopping intention only after the matching sale is committed.
    pub fn complete_shopping_goal(
        &mut self,
        customer: u64,
        goal_id: u64,
        transaction: TransactionId,
    ) -> Result<(), CommerceError> {
        let Some((_, plan)) = self.commerce.shopping_intents.get(&(customer, goal_id)) else {
            return Err(CommerceError::InvalidShoppingGoal);
        };
        let receipt = self.commerce.purchase_receipt(transaction)
            .ok_or(CommerceError::ConflictingShoppingIntent)?;
        if receipt.buyer != customer || receipt.listing != plan.listing
            || receipt.units != plan.units || receipt.transaction != transaction {
            return Err(CommerceError::ConflictingShoppingIntent);
        }
        self.commerce.shopping_intents.remove(&(customer, goal_id));
        Ok(())
    }

    /// Associates a customer identity with an authoritative ledger wallet.
    pub fn register_customer_wallet(&mut self, customer: u64, account: AccountId) -> Result<(), CommerceError> {
        if customer == 0 || self.ledger.account(account).is_none()
            || self.commerce.customer_accounts.contains_key(&customer) {
            return Err(CommerceError::UnknownCustomer);
        }
        self.commerce.customer_accounts.insert(customer, account);
        Ok(())
    }

    /// Registers a physical shopfront and its explicitly stocked listings.
    pub fn register_shopfront(&mut self, shopfront: CommerceShopfront) -> Result<(), CommerceError> {
        self.commerce.register_shopfront(shopfront)
    }

    /// Settles a purchase using the customer's registered wallet and a listing
    /// explicitly exposed by the selected shopfront.
    pub fn purchase_at_shopfront(
        &mut self, transaction: TransactionId, customer: u64, shopfront: u64,
        listing: GoodId, units: u64,
    ) -> Result<SaleReceipt, CommerceError> {
        let account = self.commerce.customer_account(customer).ok_or(CommerceError::UnknownCustomer)?;
        let front = self.commerce.shopfront(shopfront).ok_or(CommerceError::InvalidShopfront)?;
        if !front.listings.contains(&listing) { return Err(CommerceError::GoodNotSoldHere); }
        self.purchase_good(PurchaseRequest {
            transaction, buyer: customer, buyer_account: account, listing, units,
        })
    }

    /// Settles a concrete purchase against the authoritative ledger and stock.
    /// Ledger, inventory, price pressure, and receipt publication are atomic.
    pub fn purchase_good(&mut self, request: PurchaseRequest) -> Result<SaleReceipt, CommerceError> {
        if request.units == 0 {
            return Err(CommerceError::ZeroQuantity);
        }
        if let Some((previous, receipt)) = self.commerce.purchases.get(&request.transaction) {
            return if previous == &request {
                Ok(receipt.clone())
            } else {
                Err(CommerceError::ConflictingPurchase)
            };
        }

        let listing = self.commerce.listings.get(&request.listing)
            .ok_or(CommerceError::UnknownListing)?.clone();
        if request.buyer == listing.seller || request.buyer_account == listing.seller_account {
            return Err(CommerceError::InvalidPurchase);
        }
        if self.ledger.transaction(request.transaction).is_some() {
            return Err(EconomyError::ConflictingTransaction(request.transaction).into());
        }
        if listing.available_units < request.units {
            return Err(CommerceError::InsufficientStock);
        }
        let unit_price = listing.unit_price_minor()?;
        let total = u128::from(unit_price)
            .checked_mul(u128::from(request.units))
            .ok_or(CommerceError::ArithmeticOverflow)?;
        let total = i64::try_from(total).map_err(|_| CommerceError::ArithmeticOverflow)?;
        let seller = self.ledger.account(listing.seller_account)
            .ok_or(EconomyError::UnknownAccount(listing.seller_account))?;
        let buyer = self.ledger.account(request.buyer_account)
            .ok_or(EconomyError::UnknownAccount(request.buyer_account))?;
        if seller.currency != listing.currency || buyer.currency != listing.currency {
            return Err(EconomyError::CurrencyMismatch.into());
        }

        let mut staged = self.clone();
        staged.ledger.apply(LedgerTransaction {
            id: request.transaction,
            memo: format!("commerce sale: {}", listing.name),
            postings: vec![
                Posting { account: listing.seller_account, side: Side::Debit, amount_minor: total },
                Posting { account: request.buyer_account, side: Side::Credit, amount_minor: total },
            ],
        })?;
        let updated = staged.commerce.listings.get_mut(&request.listing)
            .expect("listing was validated before staging");
        updated.available_units -= request.units;
        updated.fulfilled_demand_units = updated.fulfilled_demand_units
            .checked_add(request.units).ok_or(CommerceError::ArithmeticOverflow)?;
        let receipt = SaleReceipt {
            transaction: request.transaction,
            buyer: request.buyer,
            seller: listing.seller,
            listing: request.listing,
            units: request.units,
            unit_price_minor: unit_price,
            total_minor: u64::try_from(total).map_err(|_| CommerceError::ArithmeticOverflow)?,
            currency: listing.currency,
            remaining_units: updated.available_units,
        };
        staged.commerce.purchases.insert(request.transaction, (request, receipt.clone()));
        *self = staged;
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CurrencyCode, LedgerAccount};

    fn funded_economy() -> Economy {
        let mut economy = Economy::default();
        let currency = CurrencyCode::new("NGN").unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(1), currency: currency.clone(), debit_balance: 0, allow_overdraft: true,
        }).unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(2), currency: currency.clone(), debit_balance: 100_000, allow_overdraft: false,
        }).unwrap();
        economy.commerce.register_listing(CommerceListing {
            id: GoodId(1), seller: 9, seller_account: AccountId(1), name: "Rice (50kg)".into(),
            currency, base_unit_price_minor: 50_000, available_units: 10,
            max_elasticity_bps: 2_000, fulfilled_demand_units: 0,
        }).unwrap();
        economy
    }

    #[test]
    fn purchase_moves_money_and_consumes_real_stock() {
        let mut economy = funded_economy();
        let receipt = economy.purchase_good(PurchaseRequest {
            transaction: TransactionId(1), buyer: 7, buyer_account: AccountId(2),
            listing: GoodId(1), units: 2,
        }).unwrap();
        assert_eq!(receipt.total_minor, 100_000);
        assert_eq!(receipt.remaining_units, 8);
        assert_eq!(economy.ledger.account(AccountId(1)).unwrap().debit_balance, 100_000);
        assert_eq!(economy.ledger.account(AccountId(2)).unwrap().debit_balance, 0);
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 8);
    }

    #[test]
    fn repeated_purchase_is_idempotent_and_conflicting_reuse_is_rejected() {
        let mut economy = funded_economy();
        let request = PurchaseRequest {
            transaction: TransactionId(2), buyer: 7, buyer_account: AccountId(2),
            listing: GoodId(1), units: 1,
        };
        let first = economy.purchase_good(request).unwrap();
        assert_eq!(economy.purchase_good(request).unwrap(), first);
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 9);
        let conflicting = PurchaseRequest { units: 2, ..request };
        assert_eq!(economy.purchase_good(conflicting), Err(CommerceError::ConflictingPurchase));
    }

    #[test]
    fn failed_ledger_settlement_does_not_consume_stock() {
        let mut economy = funded_economy();
        let request = PurchaseRequest {
            transaction: TransactionId(3), buyer: 7, buyer_account: AccountId(2),
            listing: GoodId(1), units: 3,
        };
        assert!(matches!(economy.purchase_good(request), Err(CommerceError::Economy(EconomyError::InsufficientFunds(_)))));
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 10);
    }

    #[test]
    fn scarcity_price_rises_and_restock_relaxes_it() {
        let mut economy = funded_economy();
        let currency = economy.commerce.listing(GoodId(1)).unwrap().currency.clone();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(3), currency, debit_balance: 500_000, allow_overdraft: false,
        }).unwrap();
        let before = economy.commerce.listing(GoodId(1)).unwrap().unit_price_minor().unwrap();
        economy.purchase_good(PurchaseRequest {
            transaction: TransactionId(4), buyer: 7, buyer_account: AccountId(3),
            listing: GoodId(1), units: 5,
        }).unwrap();
        let scarce = economy.commerce.listing(GoodId(1)).unwrap().unit_price_minor().unwrap();
        assert!(scarce > before);
        economy.commerce.restock(RestockRequest { event: TransactionId(44), listing: GoodId(1), units: 20 }).unwrap();
        let replenished = economy.commerce.listing(GoodId(1)).unwrap().unit_price_minor().unwrap();
        assert!(replenished < scarce);
    }

    #[test]
    fn commerce_inventory_and_receipts_survive_checkpoint_codec() {
        let mut economy = funded_economy();
        economy.purchase_good(PurchaseRequest {
            transaction: TransactionId(8), buyer: 7, buyer_account: AccountId(2),
            listing: GoodId(1), units: 2,
        }).unwrap();
        let bytes = postcard::to_allocvec(&economy).unwrap();
        let restored: Economy = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(restored, economy);
        assert_eq!(restored.commerce.listing(GoodId(1)).unwrap().available_units, 8);
    }

    #[test]
    fn unrelated_ledger_transaction_cannot_be_reused_as_a_sale() {
        let mut economy = funded_economy();
        economy.ledger.apply(LedgerTransaction {
            id: TransactionId(6),
            memo: "unrelated transfer".into(),
            postings: vec![
                Posting { account: AccountId(1), side: Side::Debit, amount_minor: 50_000 },
                Posting { account: AccountId(2), side: Side::Credit, amount_minor: 50_000 },
            ],
        }).unwrap();
        let request = PurchaseRequest {
            transaction: TransactionId(6), buyer: 7, buyer_account: AccountId(2),
            listing: GoodId(1), units: 1,
        };
        assert_eq!(economy.purchase_good(request),
            Err(CommerceError::Economy(EconomyError::ConflictingTransaction(TransactionId(6)))));
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 10);
    }

    #[test]
    fn self_purchase_is_rejected_without_manipulating_demand() {
        let mut economy = funded_economy();
        let request = PurchaseRequest {
            transaction: TransactionId(7), buyer: 9, buyer_account: AccountId(2),
            listing: GoodId(1), units: 1,
        };
        assert_eq!(economy.purchase_good(request), Err(CommerceError::InvalidPurchase));
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().fulfilled_demand_units, 0);
    }

    #[test]
    fn customer_wallet_and_shopfront_constrain_autonomous_purchase() {
        let mut economy = funded_economy();
        economy.register_customer_wallet(7, AccountId(2)).unwrap();
        economy.register_shopfront(CommerceShopfront {
            id: 10, world_object_id: 100, location_id: 20,
            listings: std::collections::BTreeSet::from([GoodId(1)]),
        }).unwrap();
        let receipt = economy.purchase_at_shopfront(TransactionId(46), 7, 10, GoodId(1), 1).unwrap();
        assert_eq!(receipt.buyer, 7);
        assert_eq!(receipt.total_minor, 50_000);
        assert_eq!(economy.ledger.account(AccountId(2)).unwrap().debit_balance, 50_000);
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 9);
        assert_eq!(economy.purchase_at_shopfront(TransactionId(47), 7, 10, GoodId(99), 1),
            Err(CommerceError::GoodNotSoldHere));
    }


    #[test]
    fn shopping_quote_selects_cheapest_affordable_physical_shopfront() {
        let mut economy = funded_economy();
        economy.register_customer_wallet(7, AccountId(2)).unwrap();
        economy.commerce.register_listing(CommerceListing {
            id: GoodId(2), seller: 10, seller_account: AccountId(1),
            name: "Rice small bag".into(), currency: CurrencyCode::new("NGN").unwrap(),
            base_unit_price_minor: 20_000, available_units: 20,
            max_elasticity_bps: 0, fulfilled_demand_units: 0,
        }).unwrap();
        economy.register_shopfront(CommerceShopfront {
            id: 20, world_object_id: 200, location_id: 30,
            listings: std::collections::BTreeSet::from([GoodId(1)]),
        }).unwrap();
        economy.register_shopfront(CommerceShopfront {
            id: 10, world_object_id: 100, location_id: 20,
            listings: std::collections::BTreeSet::from([GoodId(2)]),
        }).unwrap();
        let profile = CommerceNeedProfile {
            category: "hunger".into(),
            acceptable_goods: std::collections::BTreeSet::from([GoodId(1), GoodId(2)]),
            desired_units: 3,
        };
        let plan = economy.plan_customer_shopping(7, &profile).unwrap().unwrap();
        assert_eq!(plan.shopfront, 10);
        assert_eq!(plan.listing, GoodId(2));
        assert_eq!(plan.units, 3);
        assert_eq!(plan.total_minor, 60_000);
        assert_eq!(economy.commerce.listing(GoodId(2)).unwrap().available_units, 20);
        assert_eq!(economy.ledger.account(AccountId(2)).unwrap().debit_balance, 100_000);
    }

    #[test]
    fn shopping_quote_returns_partial_quantity_within_available_funds() {
        let mut economy = funded_economy();
        economy.register_customer_wallet(7, AccountId(2)).unwrap();
        economy.register_shopfront(CommerceShopfront {
            id: 10, world_object_id: 100, location_id: 20,
            listings: std::collections::BTreeSet::from([GoodId(1)]),
        }).unwrap();
        let profile = CommerceNeedProfile {
            category: "hunger".into(),
            acceptable_goods: std::collections::BTreeSet::from([GoodId(1)]),
            desired_units: 3,
        };
        let plan = economy.plan_customer_shopping(7, &profile).unwrap().unwrap();
        assert_eq!(plan.units, 2);
        assert_eq!(plan.total_minor, 100_000);
    }

    #[test]
    fn restock_events_are_replay_safe() {
        let mut economy = funded_economy();
        let request = RestockRequest { event: TransactionId(45), listing: GoodId(1), units: 5 };
        let first = economy.commerce.restock(request).unwrap();
        assert_eq!(economy.commerce.restock(request).unwrap(), first);
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 15);
        let conflicting = RestockRequest { units: 10, ..request };
        assert_eq!(economy.commerce.restock(conflicting), Err(CommerceError::ConflictingRestock));
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 15);
    }

    #[test]
    fn currency_mismatch_is_rejected_before_any_mutation() {
        let mut economy = funded_economy();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(3), currency: CurrencyCode::new("USD").unwrap(),
            debit_balance: 100_000, allow_overdraft: false,
        }).unwrap();
        let request = PurchaseRequest {
            transaction: TransactionId(5), buyer: 7, buyer_account: AccountId(3),
            listing: GoodId(1), units: 1,
        };
        assert_eq!(economy.purchase_good(request), Err(CommerceError::Economy(EconomyError::CurrencyMismatch)));
        assert_eq!(economy.commerce.listing(GoodId(1)).unwrap().available_units, 10);
    }
}
