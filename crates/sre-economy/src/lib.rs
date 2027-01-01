//! Deterministic, journaled economy primitives for player finance and commerce.
//!
//! Ledger amounts use integer minor units. Every transaction is balanced,
//! idempotent by transaction ID, and applied atomically after all account
//! constraints have been checked.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
use sre_config::GameplayConfig;

mod commerce;
mod household;
mod enterprise;
mod payroll;
mod cashflow;
mod cashflow;
pub use enterprise::{BusinessClosure, BusinessStatus, DeliveryId, EnterpriseError, EnterpriseNetwork, ProductionEventId, ProductionReceipt, ProductionRecipe, ProductionRunRequest, ProductionSite, ProductionSiteId, RecipeId, Supplier, SupplierId, InventoryReorderPolicy, SupplierQuote, SupplyDeliveryReceipt, SupplyOrder, SupplyOrderId, SupplyOrderRequest, SupplyProcurementPlan};
pub use payroll::{PayrollError, PayrollMarket, WageReceipt, WageSettlementRequest};
pub use cashflow::{BusinessCashFlowBook, BusinessCashFlowEntry, BusinessCashFlowError, BusinessCashFlowKind, BusinessCashFlowStatement};
pub use cashflow::{BusinessCashFlowBook, BusinessCashFlowEntry, BusinessCashFlowError, BusinessCashFlowKind, BusinessCashFlowStatement};
pub use household::{BudgetEnvelope, Household, HouseholdError, HouseholdId, HouseholdMember, HouseholdPersonId, HouseholdPurchaseRequest, HouseholdRegistry};
pub use commerce::{CommerceError, CommerceListing, CommerceMarket, CommerceNeedProfile, CommerceShopfront, GoodId, PurchaseRequest, RestockReceipt, RestockRequest, SaleReceipt, ShoppingPlan};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CurrencyCode(String);

impl CurrencyCode {
    pub fn new(value: impl Into<String>) -> Result<Self, EconomyError> {
        let value = value.into();
        if value.len() != 3 || !value.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(EconomyError::InvalidCurrency);
        }
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str { &self.0 }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TransactionId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AssetId(pub u64);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Money {
    minor_units: i64,
    currency: CurrencyCode,
}

impl Money {
    pub fn new(minor_units: i64, currency: CurrencyCode) -> Result<Self, EconomyError> {
        if minor_units < 0 { return Err(EconomyError::NegativeAmount); }
        Ok(Self { minor_units, currency })
    }
    pub const fn minor_units(&self) -> i64 { self.minor_units }
    pub fn currency(&self) -> &CurrencyCode { &self.currency }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LedgerAccount {
    pub id: AccountId,
    pub currency: CurrencyCode,
    pub debit_balance: i64,
    pub allow_overdraft: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Side { Debit, Credit }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Posting {
    pub account: AccountId,
    pub side: Side,
    pub amount_minor: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LedgerTransaction {
    pub id: TransactionId,
    pub postings: Vec<Posting>,
    pub memo: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplyOutcome { Applied, Duplicate }

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    accounts: BTreeMap<AccountId, LedgerAccount>,
    transactions: BTreeMap<TransactionId, LedgerTransaction>,
}

impl Ledger {
    pub fn create_account(&mut self, account: LedgerAccount) -> Result<(), EconomyError> {
        if account.debit_balance < 0 { return Err(EconomyError::NegativeBalance); }
        if self.accounts.contains_key(&account.id) { return Err(EconomyError::AccountAlreadyExists(account.id)); }
        self.accounts.insert(account.id, account);
        Ok(())
    }

    pub fn account(&self, id: AccountId) -> Option<&LedgerAccount> { self.accounts.get(&id) }
    pub fn transaction(&self, id: TransactionId) -> Option<&LedgerTransaction> { self.transactions.get(&id) }

    pub fn apply(&mut self, transaction: LedgerTransaction) -> Result<ApplyOutcome, EconomyError> {
        if let Some(existing) = self.transactions.get(&transaction.id) {
            return if existing == &transaction { Ok(ApplyOutcome::Duplicate) }
            else { Err(EconomyError::ConflictingTransaction(transaction.id)) };
        }
        if transaction.postings.len() < 2 { return Err(EconomyError::UnbalancedTransaction); }

        let mut totals: BTreeMap<AccountId, i128> = BTreeMap::new();
        let mut debit_total = 0_i128;
        let mut credit_total = 0_i128;
        for posting in &transaction.postings {
            if posting.amount_minor <= 0 { return Err(EconomyError::InvalidPostingAmount); }
            if !self.accounts.contains_key(&posting.account) {
                return Err(EconomyError::UnknownAccount(posting.account));
            }
            let amount = i128::from(posting.amount_minor);
            let delta = match posting.side {
                Side::Debit => { debit_total += amount; amount }
                Side::Credit => { credit_total += amount; -amount }
            };
            *totals.entry(posting.account).or_default() += delta;
        }
        if debit_total != credit_total { return Err(EconomyError::UnbalancedTransaction); }

        let mut updates = Vec::with_capacity(totals.len());
        for (id, delta) in totals {
            let account = self.accounts.get(&id).expect("account validated above");
            let next = i128::from(account.debit_balance) + delta;
            if next < 0 && !account.allow_overdraft { return Err(EconomyError::InsufficientFunds(id)); }
            if next < i128::from(i64::MIN) || next > i128::from(i64::MAX) {
                return Err(EconomyError::BalanceOverflow(id));
            }
            updates.push((id, next as i64));
        }

        for (id, balance) in updates {
            self.accounts.get_mut(&id).expect("account validated above").debit_balance = balance;
        }
        self.transactions.insert(transaction.id, transaction);
        Ok(ApplyOutcome::Applied)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PropertyListing {
    pub id: AssetId,
    pub price: Money,
    pub available: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Business {
    pub id: AssetId,
    pub owner: u64,
    pub income_per_period: Money,
    pub last_settled_period: u64,
    pub treasury_account: AccountId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MarketInstrument {
    pub id: AssetId,
    pub symbol: String,
    pub price: Money,
    pub outstanding_units: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VehicleOffer {
    pub id: AssetId,
    pub price: Money,
    pub delivery_location: DeliveryLocation,
    pub available: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DeliveryLocation { Garage, Marina, Hangar }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BrowserSnapshot {
    pub properties: Vec<PropertyListing>,
    pub vehicles: Vec<VehicleOffer>,
    pub instruments: Vec<MarketInstrument>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VehicleOrder {
    pub transaction: TransactionId,
    pub buyer: u64,
    pub offer: AssetId,
    pub delivery_location: DeliveryLocation,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnedProperty {
    pub property: AssetId,
    pub owner: u64,
    pub purchase_transaction: TransactionId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TradeSide { Buy, Sell }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StockTradeRequest {
    pub transaction: TransactionId,
    pub trader: u64,
    pub cash_account: AccountId,
    pub broker_account: AccountId,
    pub instrument: AssetId,
    pub units: u64,
    pub side: TradeSide,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Economy {
    pub ledger: Ledger,
    #[serde(default)]
    business_cash_flow: BusinessCashFlowBook,
    #[serde(default)]
    pub commerce: CommerceMarket,
    #[serde(default)]
    pub(crate) households: HouseholdRegistry,
    #[serde(default)]
    pub(crate) enterprises: EnterpriseNetwork,
    #[serde(default)]
    pub(crate) payroll: PayrollMarket,
    properties: BTreeMap<AssetId, PropertyListing>,
    property_owners: BTreeMap<AssetId, OwnedProperty>,
    businesses: BTreeMap<AssetId, Business>,
    instruments: BTreeMap<AssetId, MarketInstrument>,
    vehicle_offers: BTreeMap<AssetId, VehicleOffer>,
    vehicle_orders: BTreeMap<TransactionId, VehicleOrder>,
    holdings: BTreeMap<u64, BTreeMap<AssetId, u64>>,
    completed_trades: BTreeMap<TransactionId, (u64, AssetId, u64, bool)>,
    market_updates: BTreeMap<TransactionId, (AssetId, u64, i32)>,
    market_epoch_by_instrument: BTreeMap<AssetId, u64>,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum EconomyError {
    #[error("currency must be a three-letter uppercase ISO-style code")]
    InvalidCurrency,
    #[error("money amount cannot be negative")]
    NegativeAmount,
    #[error("account balance cannot start negative")]
    NegativeBalance,
    #[error("account {0:?} already exists")]
    AccountAlreadyExists(AccountId),
    #[error("transaction {0:?} was reused with different content")]
    ConflictingTransaction(TransactionId),
    #[error("transaction is not balanced")]
    UnbalancedTransaction,
    #[error("posting amounts must be positive")]
    InvalidPostingAmount,
    #[error("account {0:?} does not exist")]
    UnknownAccount(AccountId),
    #[error("account {0:?} has insufficient funds")]
    InsufficientFunds(AccountId),
    #[error("account {0:?} balance overflow")]
    BalanceOverflow(AccountId),
    #[error("feature is disabled: {0}")]
    FeatureDisabled(&'static str),
    #[error("asset {0:?} does not exist")]
    UnknownAsset(AssetId),
    #[error("asset {0:?} is not available")]
    UnavailableAsset(AssetId),
    #[error("asset {0:?} is already owned")]
    AlreadyOwned(AssetId),
    #[error("asset currency does not match account currency")]
    CurrencyMismatch,
    #[error("period must advance monotonically")]
    PeriodRegression,
    #[error("unit count must be positive")]
    InvalidUnitCount,
    #[error("arithmetic overflow")]
    ArithmeticOverflow,
    #[error("market epoch must advance monotonically")]
    MarketEpochRegression,
    #[error("basis-point movement must be between -10000 and 100000")]
    InvalidMarketMovement,
}

impl Economy {
    pub fn add_property(&mut self, listing: PropertyListing) -> Result<(), EconomyError> {
        if self.properties.contains_key(&listing.id) { return Err(EconomyError::AlreadyOwned(listing.id)); }
        self.properties.insert(listing.id, listing);
        Ok(())
    }

    pub fn add_business(&mut self, business: Business) -> Result<(), EconomyError> {
        if self.businesses.contains_key(&business.id) { return Err(EconomyError::AlreadyOwned(business.id)); }
        self.businesses.insert(business.id, business);
        Ok(())
    }

    pub fn add_instrument(&mut self, instrument: MarketInstrument) -> Result<(), EconomyError> {
        if instrument.symbol.is_empty() || self.instruments.contains_key(&instrument.id) {
            return Err(EconomyError::AlreadyOwned(instrument.id));
        }
        self.instruments.insert(instrument.id, instrument);
        Ok(())
    }

    pub fn add_vehicle_offer(&mut self, offer: VehicleOffer) -> Result<(), EconomyError> {
        if self.vehicle_offers.contains_key(&offer.id) { return Err(EconomyError::AlreadyOwned(offer.id)); }
        self.vehicle_offers.insert(offer.id, offer);
        Ok(())
    }

    pub fn deposit(
        &mut self, config: &GameplayConfig, id: TransactionId, wallet: AccountId,
        bank: AccountId, amount: Money,
    ) -> Result<ApplyOutcome, EconomyError> {
        if !config.enable_mobile_deposits { return Err(EconomyError::FeatureDisabled("mobile deposits")); }
        self.ensure_currency(wallet, &amount.currency)?;
        self.ensure_currency(bank, &amount.currency)?;
        self.ledger.apply(LedgerTransaction {
            id, memo: "mobile wallet deposit".into(),
            postings: vec![
                Posting { account: bank, side: Side::Debit, amount_minor: amount.minor_units },
                Posting { account: wallet, side: Side::Credit, amount_minor: amount.minor_units },
            ],
        })
    }

    pub fn purchase_property(
        &mut self, config: &GameplayConfig, id: TransactionId, buyer: u64,
        wallet: AccountId, treasury: AccountId, property: AssetId,
    ) -> Result<ApplyOutcome, EconomyError> {
        if !config.enable_property_market { return Err(EconomyError::FeatureDisabled("property market")); }
        if let Some(owned) = self.property_owners.get(&property) {
            if owned.owner == buyer && owned.purchase_transaction == id { return Ok(ApplyOutcome::Duplicate); }
            return Err(EconomyError::AlreadyOwned(property));
        }
        let listing = self.properties.get(&property).ok_or(EconomyError::UnknownAsset(property))?;
        if !listing.available { return Err(EconomyError::UnavailableAsset(property)); }
        self.ensure_currency(wallet, &listing.price.currency)?;
        self.ensure_currency(treasury, &listing.price.currency)?;
        let tx = LedgerTransaction { id, memo: "property purchase".into(), postings: vec![
            Posting { account: treasury, side: Side::Debit, amount_minor: listing.price.minor_units },
            Posting { account: wallet, side: Side::Credit, amount_minor: listing.price.minor_units },
        ]};
        let outcome = self.ledger.apply(tx)?;
        self.properties.get_mut(&property).expect("listing validated").available = false;
        self.property_owners.insert(property, OwnedProperty { property, owner: buyer, purchase_transaction: id });
        Ok(outcome)
    }

    pub fn settle_business_income(
        &mut self, config: &GameplayConfig, id: TransactionId, business_id: AssetId,
        owner_account: AccountId, period: u64,
    ) -> Result<ApplyOutcome, EconomyError> {
        if !config.enable_business_income { return Err(EconomyError::FeatureDisabled("business income")); }
        let business = self.businesses.get(&business_id).ok_or(EconomyError::UnknownAsset(business_id))?.clone();
        if period < business.last_settled_period { return Err(EconomyError::PeriodRegression); }
        if period == business.last_settled_period || business.income_per_period.minor_units == 0 {
            return Ok(ApplyOutcome::Duplicate);
        }
        self.ensure_currency(business.treasury_account, &business.income_per_period.currency)?;
        self.ensure_currency(owner_account, &business.income_per_period.currency)?;
        let periods = period.checked_sub(business.last_settled_period).ok_or(EconomyError::ArithmeticOverflow)?;
        let amount = i128::from(business.income_per_period.minor_units)
            .checked_mul(i128::from(periods)).ok_or(EconomyError::ArithmeticOverflow)?;
        let amount = i64::try_from(amount).map_err(|_| EconomyError::ArithmeticOverflow)?;
        let outcome = self.ledger.apply(LedgerTransaction { id, memo: "business income settlement".into(),
            postings: vec![
                Posting { account: owner_account, side: Side::Debit, amount_minor: amount },
                Posting { account: business.treasury_account, side: Side::Credit, amount_minor: amount },
            ],
        })?;
        self.businesses.get_mut(&business_id).expect("business validated").last_settled_period = period;
        Ok(outcome)
    }

    pub fn purchase_vehicle(
        &mut self, config: &GameplayConfig, id: TransactionId, buyer: u64,
        wallet: AccountId, dealership: AccountId, offer_id: AssetId,
    ) -> Result<ApplyOutcome, EconomyError> {
        if !config.enable_online_vehicle_shops { return Err(EconomyError::FeatureDisabled("online vehicle shops")); }
        if let Some(order) = self.vehicle_orders.get(&id) {
            return if order.buyer == buyer && order.offer == offer_id { Ok(ApplyOutcome::Duplicate) }
            else { Err(EconomyError::ConflictingTransaction(id)) };
        }
        let offer = self.vehicle_offers.get(&offer_id).ok_or(EconomyError::UnknownAsset(offer_id))?.clone();
        if !offer.available { return Err(EconomyError::UnavailableAsset(offer_id)); }
        self.ensure_currency(wallet, &offer.price.currency)?;
        self.ensure_currency(dealership, &offer.price.currency)?;
        let outcome = self.ledger.apply(LedgerTransaction { id, memo: "vehicle dealership purchase".into(),
            postings: vec![
                Posting { account: dealership, side: Side::Debit, amount_minor: offer.price.minor_units },
                Posting { account: wallet, side: Side::Credit, amount_minor: offer.price.minor_units },
            ],
        })?;
        self.vehicle_offers.get_mut(&offer_id).expect("offer validated").available = false;
        self.vehicle_orders.insert(id, VehicleOrder {
            transaction: id, buyer, offer: offer_id, delivery_location: offer.delivery_location,
        });
        Ok(outcome)
    }

    pub fn trade_stock(
        &mut self, config: &GameplayConfig, request: StockTradeRequest,
    ) -> Result<ApplyOutcome, EconomyError> {
        if !config.enable_stock_market { return Err(EconomyError::FeatureDisabled("stock market")); }
        if request.units == 0 { return Err(EconomyError::InvalidUnitCount); }
        let id = request.transaction;
        let buy = request.side == TradeSide::Buy;
        let command = (request.trader, request.instrument, request.units, buy);
        if let Some(existing) = self.completed_trades.get(&id) {
            return if *existing == command { Ok(ApplyOutcome::Duplicate) }
            else { Err(EconomyError::ConflictingTransaction(id)) };
        }
        let instrument = self.instruments.get(&request.instrument)
            .ok_or(EconomyError::UnknownAsset(request.instrument))?.clone();
        let total = i128::from(instrument.price.minor_units)
            .checked_mul(i128::from(request.units))
            .ok_or(EconomyError::ArithmeticOverflow)?;
        let total = i64::try_from(total).map_err(|_| EconomyError::ArithmeticOverflow)?;
        self.ensure_currency(request.cash_account, &instrument.price.currency)?;
        self.ensure_currency(request.broker_account, &instrument.price.currency)?;
        let postings = if buy {
            let held = self.holding(request.trader, request.instrument);
            held.checked_add(request.units).ok_or(EconomyError::ArithmeticOverflow)?;
            vec![
                Posting { account: request.broker_account, side: Side::Debit, amount_minor: total },
                Posting { account: request.cash_account, side: Side::Credit, amount_minor: total },
            ]
        } else {
            let held = self.holding(request.trader, request.instrument);
            if held < request.units { return Err(EconomyError::InvalidUnitCount); }
            vec![
                Posting { account: request.cash_account, side: Side::Debit, amount_minor: total },
                Posting { account: request.broker_account, side: Side::Credit, amount_minor: total },
            ]
        };
        self.ledger.apply(LedgerTransaction {
            id,
            memo: if buy { "stock purchase" } else { "stock sale" }.into(),
            postings,
        })?;
        let owner_holdings = self.holdings.entry(request.trader).or_default();
        let holding = owner_holdings.entry(request.instrument).or_default();
        if buy { *holding += request.units; } else { *holding -= request.units; }
        self.completed_trades.insert(id, command);
        Ok(ApplyOutcome::Applied)
    }

    /// Apply a deterministic market movement supplied by the simulation's
    /// market model. The event ID makes replay idempotent; the epoch prevents
    /// stale market ticks from overwriting newer prices.
    pub fn apply_market_movement(
        &mut self, config: &GameplayConfig, event: TransactionId,
        instrument_id: AssetId, epoch: u64, basis_points: i32,
    ) -> Result<ApplyOutcome, EconomyError> {
        if !config.enable_stock_market { return Err(EconomyError::FeatureDisabled("stock market")); }
        let incoming = (instrument_id, epoch, basis_points);
        if let Some(existing) = self.market_updates.get(&event) {
            return if *existing == incoming { Ok(ApplyOutcome::Duplicate) }
            else { Err(EconomyError::ConflictingTransaction(event)) };
        }
        if epoch <= self.market_epoch_by_instrument.get(&instrument_id).copied().unwrap_or(0) { return Err(EconomyError::MarketEpochRegression); }
        if !(-10_000..=100_000).contains(&basis_points) {
            return Err(EconomyError::InvalidMarketMovement);
        }
        let instrument = self.instruments.get_mut(&instrument_id).ok_or(EconomyError::UnknownAsset(instrument_id))?;
        let scaled = i128::from(instrument.price.minor_units)
            .checked_mul(i128::from(10_000_i32 + basis_points))
            .ok_or(EconomyError::ArithmeticOverflow)?;
        let next = (scaled / 10_000).max(1);
        instrument.price.minor_units = i64::try_from(next).map_err(|_| EconomyError::ArithmeticOverflow)?;
        self.market_epoch_by_instrument.insert(instrument_id, epoch);
        self.market_updates.insert(event, incoming);
        Ok(ApplyOutcome::Applied)
    }

    /// Browser-facing data is a read-only projection; it never performs
    /// purchases or reaches external networks from the deterministic core.
    pub fn browser_snapshot(&self, config: &GameplayConfig) -> Result<BrowserSnapshot, EconomyError> {
        if !config.enable_in_game_browser { return Err(EconomyError::FeatureDisabled("in-game browser")); }
        Ok(BrowserSnapshot {
            properties: self.properties.values().filter(|item| item.available).cloned().collect(),
            vehicles: self.vehicle_offers.values().filter(|item| item.available).cloned().collect(),
            instruments: self.instruments.values().cloned().collect(),
        })
    }

    pub fn property_owner(&self, id: AssetId) -> Option<&OwnedProperty> { self.property_owners.get(&id) }
    pub fn vehicle_order(&self, id: TransactionId) -> Option<&VehicleOrder> { self.vehicle_orders.get(&id) }
    pub fn holding(&self, owner: u64, instrument: AssetId) -> u64 {
        self.holdings.get(&owner).and_then(|assets| assets.get(&instrument)).copied().unwrap_or(0)
    }
    pub fn business(&self, id: AssetId) -> Option<&Business> { self.businesses.get(&id) }
    pub fn market_instrument(&self, id: AssetId) -> Option<&MarketInstrument> { self.instruments.get(&id) }

    fn ensure_currency(&self, account: AccountId, currency: &CurrencyCode) -> Result<(), EconomyError> {
        let found = self.ledger.account(account).ok_or(EconomyError::UnknownAccount(account))?;
        if &found.currency != currency { return Err(EconomyError::CurrencyMismatch); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn currency() -> CurrencyCode { CurrencyCode::new("USD").unwrap() }
    fn money(amount: i64) -> Money { Money::new(amount, currency()).unwrap() }
    fn account(id: u64, balance: i64, overdraft: bool) -> LedgerAccount {
        LedgerAccount { id: AccountId(id), currency: currency(), debit_balance: balance, allow_overdraft: overdraft }
    }
    fn funded_economy() -> Economy {
        let mut economy = Economy::default();
        economy.ledger.create_account(account(1, 100_000, false)).unwrap();
        economy.ledger.create_account(account(2, 0, true)).unwrap();
        economy.ledger.create_account(account(3, 0, true)).unwrap();
        economy.ledger.create_account(account(4, 0, false)).unwrap();
        economy
    }

    #[test]
    fn balanced_posting_conserves_total_debit_balance() {
        let mut e = funded_economy();
        let before: i64 = (1..=4).map(|id| e.ledger.account(AccountId(id)).unwrap().debit_balance).sum();
        e.ledger.apply(LedgerTransaction { id: TransactionId(1), memo: "transfer".into(), postings: vec![
            Posting { account: AccountId(2), side: Side::Debit, amount_minor: 250 },
            Posting { account: AccountId(1), side: Side::Credit, amount_minor: 250 },
        ]}).unwrap();
        let after: i64 = (1..=4).map(|id| e.ledger.account(AccountId(id)).unwrap().debit_balance).sum();
        assert_eq!(before, after);
    }

    #[test]
    fn duplicate_deposit_is_idempotent_and_debits_wallet_once() {
        let mut e = funded_economy();
        let cfg = GameplayConfig::default();
        assert_eq!(e.deposit(&cfg, TransactionId(1), AccountId(1), AccountId(2), money(500)).unwrap(), ApplyOutcome::Applied);
        assert_eq!(e.deposit(&cfg, TransactionId(1), AccountId(1), AccountId(2), money(500)).unwrap(), ApplyOutcome::Duplicate);
        assert_eq!(e.ledger.account(AccountId(1)).unwrap().debit_balance, 99_500);
        assert_eq!(e.ledger.account(AccountId(2)).unwrap().debit_balance, 500);
    }

    #[test]
    fn insufficient_funds_leave_every_account_unchanged() {
        let mut e = funded_economy();
        let before = e.ledger.clone();
        assert_eq!(e.deposit(&GameplayConfig::default(), TransactionId(1), AccountId(1), AccountId(2), money(200_000)),
            Err(EconomyError::InsufficientFunds(AccountId(1))));
        assert_eq!(e.ledger, before);
    }

    #[test]
    fn property_purchase_transfers_money_and_records_ownership_once() {
        let mut e = funded_economy();
        e.add_property(PropertyListing { id: AssetId(10), price: money(20_000), available: true }).unwrap();
        assert_eq!(e.purchase_property(&GameplayConfig::default(), TransactionId(10), 7, AccountId(1), AccountId(2), AssetId(10)).unwrap(), ApplyOutcome::Applied);
        assert_eq!(e.property_owner(AssetId(10)).unwrap().owner, 7);
        assert_eq!(e.ledger.account(AccountId(1)).unwrap().debit_balance, 80_000);
        assert_eq!(e.purchase_property(&GameplayConfig::default(), TransactionId(10), 7, AccountId(1), AccountId(2), AssetId(10)).unwrap(), ApplyOutcome::Duplicate);
    }

    #[test]
    fn business_income_catches_up_elapsed_periods_once() {
        let mut e = funded_economy();
        e.add_business(Business { id: AssetId(20), owner: 7, income_per_period: money(1_000), last_settled_period: 2, treasury_account: AccountId(3) }).unwrap();
        e.settle_business_income(&GameplayConfig::default(), TransactionId(20), AssetId(20), AccountId(4), 5).unwrap();
        assert_eq!(e.ledger.account(AccountId(4)).unwrap().debit_balance, 3_000);
        assert_eq!(e.business(AssetId(20)).unwrap().last_settled_period, 5);
    }

    #[test]
    fn vehicle_purchase_creates_delivery_order_not_a_spawn_side_effect() {
        let mut e = funded_economy();
        e.add_vehicle_offer(VehicleOffer { id: AssetId(30), price: money(15_000), delivery_location: DeliveryLocation::Garage, available: true }).unwrap();
        e.purchase_vehicle(&GameplayConfig::default(), TransactionId(30), 7, AccountId(1), AccountId(2), AssetId(30)).unwrap();
        assert_eq!(e.vehicle_order(TransactionId(30)).unwrap().delivery_location, DeliveryLocation::Garage);
    }

    #[test]
    fn stock_trade_updates_cash_and_holdings_atomically() {
        let mut e = funded_economy();
        e.add_instrument(MarketInstrument { id: AssetId(40), symbol: "LIFE".into(), price: money(100), outstanding_units: 1_000_000 }).unwrap();
        e.trade_stock(&GameplayConfig::default(), StockTradeRequest { transaction: TransactionId(40), trader: 7, cash_account: AccountId(1), broker_account: AccountId(2), instrument: AssetId(40), units: 25, side: TradeSide::Buy }).unwrap();
        assert_eq!(e.holding(7, AssetId(40)), 25);
        assert_eq!(e.ledger.account(AccountId(1)).unwrap().debit_balance, 97_500);
        assert_eq!(e.trade_stock(&GameplayConfig::default(), StockTradeRequest { transaction: TransactionId(40), trader: 7, cash_account: AccountId(1), broker_account: AccountId(2), instrument: AssetId(40), units: 25, side: TradeSide::Buy }).unwrap(), ApplyOutcome::Duplicate);
        assert_eq!(e.trade_stock(&GameplayConfig::default(), StockTradeRequest { transaction: TransactionId(40), trader: 8, cash_account: AccountId(1), broker_account: AccountId(2), instrument: AssetId(40), units: 25, side: TradeSide::Buy }), Err(EconomyError::ConflictingTransaction(TransactionId(40))));
    }

    #[test]
    fn market_movement_is_deterministic_epoch_ordered_and_idempotent() {
        let mut e = funded_economy();
        e.add_instrument(MarketInstrument { id: AssetId(41), symbol: "SRE".into(), price: money(10_000), outstanding_units: 500_000 }).unwrap();
        let cfg = GameplayConfig::default();
        assert_eq!(e.apply_market_movement(&cfg, TransactionId(91), AssetId(41), 1, 1250).unwrap(), ApplyOutcome::Applied);
        assert_eq!(e.market_instrument(AssetId(41)).unwrap().price.minor_units(), 11_250);
        assert_eq!(e.apply_market_movement(&cfg, TransactionId(91), AssetId(41), 1, 1250).unwrap(), ApplyOutcome::Duplicate);
        assert_eq!(e.apply_market_movement(&cfg, TransactionId(92), AssetId(41), 1, -500), Err(EconomyError::MarketEpochRegression));
    }

    #[test]
    fn browser_snapshot_is_read_only_and_feature_gated() {
        let mut e = funded_economy();
        e.add_property(PropertyListing { id: AssetId(50), price: money(500), available: true }).unwrap();
        let snapshot = e.browser_snapshot(&GameplayConfig::default()).unwrap();
        assert_eq!(snapshot.properties.len(), 1);
        let config = GameplayConfig { enable_in_game_browser: false, ..GameplayConfig::default() };
        assert_eq!(e.browser_snapshot(&config), Err(EconomyError::FeatureDisabled("in-game browser")));
    }

    #[test]
    fn economy_state_round_trips_through_snapshot_codec() {
        let mut e = funded_economy();
        e.add_instrument(MarketInstrument { id: AssetId(42), symbol: "SIM".into(), price: money(75), outstanding_units: 1000 }).unwrap();
        e.trade_stock(&GameplayConfig::default(), StockTradeRequest { transaction: TransactionId(42), trader: 9, cash_account: AccountId(1), broker_account: AccountId(2), instrument: AssetId(42), units: 2, side: TradeSide::Buy }).unwrap();
        let bytes = postcard::to_allocvec(&e).unwrap();
        let decoded: Economy = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, e);
        assert_eq!(decoded.holding(9, AssetId(42)), 2);
    }

    #[test]
    fn feature_gates_block_domain_actions() {
        let config = GameplayConfig { enable_mobile_deposits: false, ..GameplayConfig::default() };
        let mut e = funded_economy();
        assert_eq!(e.deposit(&config, TransactionId(1), AccountId(1), AccountId(2), money(1)),
            Err(EconomyError::FeatureDisabled("mobile deposits")));
    }

    #[test]
    fn currency_and_transaction_validation_reject_corrupt_inputs() {
        assert!(CurrencyCode::new("usd").is_err());
        let mut e = funded_economy();
        assert_eq!(e.ledger.apply(LedgerTransaction { id: TransactionId(1), memo: String::new(), postings: vec![
            Posting { account: AccountId(1), side: Side::Debit, amount_minor: 10 },
            Posting { account: AccountId(2), side: Side::Credit, amount_minor: 9 },
        ]}), Err(EconomyError::UnbalancedTransaction));
    }
}
