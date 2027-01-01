//! Supplier, production, delivery and business stock-flow simulation.
//!
//! Every state change is caused by an explicit order, delivery, production
//! batch, listing restock or closure decision. There are no background sales,
//! automatic deliveries, or fabricated production runs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

use crate::{
    AccountId, Economy, EconomyError, GoodId, LedgerTransaction, Posting,
    Side, TransactionId,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SupplierId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProductionSiteId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RecipeId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SupplyOrderId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeliveryId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProductionEventId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BusinessStatus {
    Operating,
    Suspended,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Supplier {
    pub id: SupplierId,
    pub name: String,
    pub settlement_account: AccountId,
    pub inventory: BTreeMap<GoodId, u64>,
    pub status: BusinessStatus,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProductionSite {
    pub id: ProductionSiteId,
    pub name: String,
    pub treasury_account: AccountId,
    pub operating_cost_account: AccountId,
    pub inventory: BTreeMap<GoodId, u64>,
    pub status: BusinessStatus,
    pub capacity_per_batch: u64,
    pub operating_cost_per_unit_minor: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProductionRecipe {
    pub id: RecipeId,
    pub site: ProductionSiteId,
    pub inputs_per_batch: BTreeMap<GoodId, u64>,
    pub outputs_per_batch: BTreeMap<GoodId, u64>,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SupplyOrderRequest {
    pub id: SupplyOrderId,
    pub supplier: SupplierId,
    pub site: ProductionSiteId,
    pub good: GoodId,
    pub units: u64,
    pub unit_price_minor: u64,
    pub payment_transaction: TransactionId,
}

/// A supplier's current, externally observed quote. Quotes are inputs to a
/// deterministic planning decision; they do not reserve stock or move money.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SupplierQuote {
    pub supplier: SupplierId,
    pub good: GoodId,
    pub unit_price_minor: u64,
    pub lead_time_ticks: u64,
}

/// Read-only replenishment decision. The caller supplies order and ledger IDs
/// only when it chooses to execute this plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SupplyProcurementPlan {
    pub site: ProductionSiteId,
    pub supplier: SupplierId,
    pub good: GoodId,
    pub units: u64,
    pub unit_price_minor: u64,
    pub total_minor: u64,
    pub lead_time_ticks: u64,
    pub stock_before_delivery: u64,
    pub target_stock: u64,
}

/// Persisted, explicit reorder policy. It is evaluated only when the
/// simulation receives a relevant stock/business signal, never on a timer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InventoryReorderPolicy {
    pub site: ProductionSiteId,
    pub good: GoodId,
    pub reorder_below: u64,
    pub target_stock: u64,
    pub enabled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SupplyOrder {
    pub id: SupplyOrderId,
    pub supplier: SupplierId,
    pub site: ProductionSiteId,
    pub good: GoodId,
    pub units: u64,
    pub unit_price_minor: u64,
    pub payment_transaction: TransactionId,
    pub delivered: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SupplyDeliveryReceipt {
    pub id: DeliveryId,
    pub order: SupplyOrderId,
    pub site: ProductionSiteId,
    pub good: GoodId,
    pub units: u64,
    pub resulting_stock: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProductionRunRequest {
    pub event: ProductionEventId,
    pub recipe: RecipeId,
    pub batches: u64,
    pub transaction: TransactionId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProductionReceipt {
    pub event: ProductionEventId,
    pub transaction: Option<TransactionId>,
    pub operating_cost_minor: u64,
    pub recipe: RecipeId,
    pub batches: u64,
    pub consumed: BTreeMap<GoodId, u64>,
    pub produced: BTreeMap<GoodId, u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BusinessClosure {
    pub site: ProductionSiteId,
    pub tick: u64,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnterpriseNetwork {
    suppliers: BTreeMap<SupplierId, Supplier>,
    sites: BTreeMap<ProductionSiteId, ProductionSite>,
    recipes: BTreeMap<RecipeId, ProductionRecipe>,
    orders: BTreeMap<SupplyOrderId, SupplyOrder>,
    deliveries: BTreeMap<DeliveryId, (SupplyOrderId, SupplyDeliveryReceipt)>,
    production: BTreeMap<ProductionEventId, (ProductionRunRequest, ProductionReceipt)>,
    closures: BTreeMap<ProductionSiteId, BusinessClosure>,
    #[serde(default)]
    reorder_policies: BTreeMap<(ProductionSiteId, GoodId), InventoryReorderPolicy>,
}

#[derive(Debug, Eq, PartialEq, Error)]
pub enum EnterpriseError {
    #[error("business, supplier, recipe, order or event identifier already exists")]
    DuplicateId,
    #[error("supplier, site, recipe or order does not exist")]
    UnknownEntity,
    #[error("business is not operating")]
    NotOperating,
    #[error("invalid name, stock, quantity, recipe or price")]
    InvalidValue,
    #[error("supplier does not have enough stock")]
    SupplierShortage,
    #[error("production site does not have enough input stock")]
    ProductionShortage,
    #[error("shop listing seller account must be the production site's treasury account")]
    ShopfrontSellerMismatch,
    #[error("production capacity would be exceeded")]
    CapacityExceeded,
    #[error("delivery or production event was replayed with conflicting details")]
    ConflictingReplay,
    #[error("numeric arithmetic overflow")]
    ArithmeticOverflow,
    #[error(transparent)]
    Economy(#[from] EconomyError),
    #[error(transparent)]
    Commerce(#[from] crate::CommerceError),
}

impl EnterpriseNetwork {
    pub fn supplier(&self, id: SupplierId) -> Option<&Supplier> { self.suppliers.get(&id) }
    pub fn site(&self, id: ProductionSiteId) -> Option<&ProductionSite> { self.sites.get(&id) }
    pub fn recipe(&self, id: RecipeId) -> Option<&ProductionRecipe> { self.recipes.get(&id) }
    pub fn order(&self, id: SupplyOrderId) -> Option<&SupplyOrder> { self.orders.get(&id) }
    pub fn suppliers(&self) -> impl Iterator<Item = &Supplier> { self.suppliers.values() }
    pub fn sites(&self) -> impl Iterator<Item = &ProductionSite> { self.sites.values() }

    pub fn reorder_policy(&self, site: ProductionSiteId, good: GoodId) -> Option<&InventoryReorderPolicy> {
        self.reorder_policies.get(&(site, good))
    }

    pub fn register_reorder_policy(
        &mut self, policy: InventoryReorderPolicy,
    ) -> Result<(), EnterpriseError> {
        if policy.reorder_below == 0 || policy.target_stock <= policy.reorder_below
            || !self.sites.contains_key(&policy.site) {
            return Err(EnterpriseError::InvalidValue);
        }
        self.reorder_policies.insert((policy.site, policy.good), policy);
        Ok(())
    }

    pub fn projected_stock(
        &self, site: ProductionSiteId, good: GoodId,
    ) -> Result<u64, EnterpriseError> {
        let site = self.sites.get(&site).ok_or(EnterpriseError::UnknownEntity)?;
        let on_hand = site.inventory.get(&good).copied().unwrap_or(0);
        let in_transit = self.orders.values()
            .filter(|order| order.site == site.id && order.good == good && !order.delivered)
            .try_fold(0_u64, |sum, order| sum.checked_add(order.units)
                .ok_or(EnterpriseError::ArithmeticOverflow))?;
        on_hand.checked_add(in_transit).ok_or(EnterpriseError::ArithmeticOverflow)
    }

    pub fn register_inventory_reorder_policy(
        &mut self, policy: InventoryReorderPolicy,
    ) -> Result<(), EnterpriseError> {
        self.register_reorder_policy(policy)
    }

    pub fn register_supplier(&mut self, supplier: Supplier) -> Result<(), EnterpriseError> {
        if supplier.id.0 == 0 || supplier.name.trim().is_empty()
            || supplier.inventory.values().any(|units| *units == 0)
            || self.suppliers.contains_key(&supplier.id)
        { return Err(EnterpriseError::InvalidValue); }
        self.suppliers.insert(supplier.id, supplier);
        Ok(())
    }

    pub fn register_site(&mut self, site: ProductionSite) -> Result<(), EnterpriseError> {
        if site.id.0 == 0 || site.name.trim().is_empty() || site.capacity_per_batch == 0
            || site.inventory.values().any(|units| *units == 0)
            || self.sites.contains_key(&site.id)
        { return Err(EnterpriseError::InvalidValue); }
        self.sites.insert(site.id, site);
        Ok(())
    }

    pub fn register_recipe(&mut self, recipe: ProductionRecipe) -> Result<(), EnterpriseError> {
        if recipe.id.0 == 0 || recipe.inputs_per_batch.is_empty()
            || recipe.outputs_per_batch.is_empty()
            || recipe.inputs_per_batch.values().any(|units| *units == 0)
            || recipe.outputs_per_batch.values().any(|units| *units == 0)
            || !self.sites.contains_key(&recipe.site)
            || self.recipes.contains_key(&recipe.id)
        { return Err(EnterpriseError::InvalidValue); }
        self.recipes.insert(recipe.id, recipe);
        Ok(())
    }

    pub fn shortage_for(
        &self,
        site: ProductionSiteId,
        good: GoodId,
        required_units: u64,
    ) -> Result<u64, EnterpriseError> {
        let site = self.sites.get(&site).ok_or(EnterpriseError::UnknownEntity)?;
        Ok(required_units.saturating_sub(site.inventory.get(&good).copied().unwrap_or(0)))
    }

    /// Selects the cheapest viable supplier for a target stock level.
    ///
    /// Undelivered orders count as already committed replenishment. Quotes are
    /// filtered by operating status, matching good, live supplier stock,
    /// settlement currency and the buyer's non-overdraft cash constraint.
    /// Ties resolve by unit price, lead time, then supplier ID. No state changes.
    pub fn plan_replenishment(
        &self,
        economy: &Economy,
        site_id: ProductionSiteId,
        good: GoodId,
        target_stock: u64,
        quotes: &[SupplierQuote],
    ) -> Result<Option<SupplyProcurementPlan>, EnterpriseError> {
        if target_stock == 0 { return Err(EnterpriseError::InvalidValue); }
        let site = self.sites.get(&site_id).ok_or(EnterpriseError::UnknownEntity)?;
        if site.status != BusinessStatus::Operating { return Err(EnterpriseError::NotOperating); }
        let projected = self.projected_stock(site_id, good)?;
        let deficit = target_stock.saturating_sub(projected);
        if deficit == 0 { return Ok(None); }

        let buyer = economy.ledger.account(site.treasury_account)
            .ok_or(EconomyError::UnknownAccount(site.treasury_account))?;
        let mut candidates = Vec::new();
        for quote in quotes.iter().filter(|quote| quote.good == good && quote.unit_price_minor > 0) {
            let Some(supplier) = self.suppliers.get(&quote.supplier) else { continue };
            if supplier.status != BusinessStatus::Operating { continue; }
            let stock = supplier.inventory.get(&good).copied().unwrap_or(0);
            if stock == 0 { continue; }
            let seller = economy.ledger.account(supplier.settlement_account)
                .ok_or(EconomyError::UnknownAccount(supplier.settlement_account))?;
            if seller.currency != buyer.currency { continue; }
            let ledger_limit = u64::try_from(i64::MAX)
                .unwrap_or(u64::MAX) / quote.unit_price_minor;
            let affordable = if buyer.allow_overdraft {
                ledger_limit
            } else {
                ledger_limit.min(
                    u64::try_from(buyer.debit_balance.max(0)).unwrap_or(u64::MAX)
                        / quote.unit_price_minor,
                )
            };
            let units = deficit.min(stock).min(affordable);
            if units == 0 { continue; }
            let total = units.checked_mul(quote.unit_price_minor)
                .ok_or(EnterpriseError::ArithmeticOverflow)?;
            candidates.push(SupplyProcurementPlan {
                site: site_id, supplier: quote.supplier, good, units,
                unit_price_minor: quote.unit_price_minor, total_minor: total,
                lead_time_ticks: quote.lead_time_ticks,
                stock_before_delivery: projected, target_stock,
            });
        }
        candidates.sort_by_key(|plan| (plan.unit_price_minor, plan.lead_time_ticks, plan.supplier));
        Ok(candidates.into_iter().next())
    }

    pub fn close_site(
        &mut self,
        site: ProductionSiteId,
        tick: u64,
        reason: impl Into<String>,
    ) -> Result<BusinessClosure, EnterpriseError> {
        let reason = reason.into();
        if reason.trim().is_empty() { return Err(EnterpriseError::InvalidValue); }
        if let Some(previous) = self.closures.get(&site) {
            return if previous.tick == tick && previous.reason == reason {
                Ok(previous.clone())
            } else { Err(EnterpriseError::ConflictingReplay) };
        }
        let business = self.sites.get_mut(&site).ok_or(EnterpriseError::UnknownEntity)?;
        business.status = BusinessStatus::Closed;
        let closure = BusinessClosure { site, tick, reason };
        self.closures.insert(site, closure.clone());
        Ok(closure)
    }
}

impl Economy {
    pub fn register_inventory_reorder_policy(
        &mut self, policy: InventoryReorderPolicy,
    ) -> Result<(), EnterpriseError> {
        self.enterprises.register_reorder_policy(policy)
    }

    pub fn register_supplier(&mut self, supplier: Supplier) -> Result<(), EnterpriseError> {
        if self.ledger.account(supplier.settlement_account).is_none() {
            return Err(EconomyError::UnknownAccount(supplier.settlement_account).into());
        }
        self.enterprises.register_supplier(supplier)
    }

    pub fn register_production_site(&mut self, site: ProductionSite) -> Result<(), EnterpriseError> {
        if self.ledger.account(site.treasury_account).is_none() {
            return Err(EconomyError::UnknownAccount(site.treasury_account).into());
        }
        if self.ledger.account(site.operating_cost_account).is_none() {
            return Err(EconomyError::UnknownAccount(site.operating_cost_account).into());
        }
        if site.treasury_account == site.operating_cost_account {
            return Err(EnterpriseError::InvalidValue);
        }
        self.enterprises.register_site(site)
    }

    pub fn register_production_recipe(&mut self, recipe: ProductionRecipe) -> Result<(), EnterpriseError> {
        self.enterprises.register_recipe(recipe)
    }

    /// Pays for and reserves supplier stock. Delivery remains a separate
    /// physical business event; an order never teleports inventory to a site.
    pub fn order_supplies(
        &mut self,
        request: SupplyOrderRequest,
    ) -> Result<SupplyOrder, EnterpriseError> {
        let SupplyOrderRequest {
            id: order_id, supplier: supplier_id, site: site_id, good, units,
            unit_price_minor, payment_transaction,
        } = request;
        if units == 0 || unit_price_minor == 0 || order_id.0 == 0 {
            return Err(EnterpriseError::InvalidValue);
        }
        if let Some(previous) = self.enterprises.order(order_id) {
            return if previous.supplier == supplier_id && previous.site == site_id
                && previous.good == good && previous.units == units
                && previous.unit_price_minor == unit_price_minor
                && previous.payment_transaction == payment_transaction {
                Ok(previous.clone())
            } else { Err(EnterpriseError::ConflictingReplay) };
        }
        let supplier = self.enterprises.supplier(supplier_id)
            .ok_or(EnterpriseError::UnknownEntity)?.clone();
        let site = self.enterprises.site(site_id)
            .ok_or(EnterpriseError::UnknownEntity)?.clone();
        if supplier.status != BusinessStatus::Operating || site.status != BusinessStatus::Operating {
            return Err(EnterpriseError::NotOperating);
        }
        let available = supplier.inventory.get(&good).copied().unwrap_or(0);
        if available < units { return Err(EnterpriseError::SupplierShortage); }
        let total = u128::from(units).checked_mul(u128::from(unit_price_minor))
            .ok_or(EnterpriseError::ArithmeticOverflow)?;
        let total = i64::try_from(total).map_err(|_| EnterpriseError::ArithmeticOverflow)?;
        let buyer = self.ledger.account(site.treasury_account)
            .ok_or(EconomyError::UnknownAccount(site.treasury_account))?;
        let seller = self.ledger.account(supplier.settlement_account)
            .ok_or(EconomyError::UnknownAccount(supplier.settlement_account))?;
        if buyer.currency != seller.currency { return Err(EconomyError::CurrencyMismatch.into()); }
        let mut staged = self.clone();
        staged.ledger.apply(LedgerTransaction {
            id: payment_transaction,
            memo: format!("supply order {} from {}", order_id.0, supplier.name),
            postings: vec![
                Posting { account: supplier.settlement_account, side: Side::Debit, amount_minor: total },
                Posting { account: site.treasury_account, side: Side::Credit, amount_minor: total },
            ],
        })?;
        let stock = staged.enterprises.suppliers.get_mut(&supplier_id)
            .expect("supplier validated");
        *stock.inventory.get_mut(&good).expect("supplier stock validated") -= units;
        let order = SupplyOrder {
            id: order_id, supplier: supplier_id, site: site_id, good, units,
            unit_price_minor, payment_transaction, delivered: false,
        };
        staged.enterprises.orders.insert(order_id, order.clone());
        *self = staged;
        Ok(order)
    }

    /// Records physical receipt at the production site. Replaying the same
    /// delivery returns the original receipt without adding stock twice.
    pub fn deliver_supplies(
        &mut self,
        delivery_id: DeliveryId,
        order_id: SupplyOrderId,
    ) -> Result<SupplyDeliveryReceipt, EnterpriseError> {
        if let Some((previous_order, receipt)) = self.enterprises.deliveries.get(&delivery_id) {
            return if *previous_order == order_id { Ok(receipt.clone()) }
                else { Err(EnterpriseError::ConflictingReplay) };
        }
        let order = self.enterprises.order(order_id)
            .ok_or(EnterpriseError::UnknownEntity)?.clone();
        if order.delivered { return Err(EnterpriseError::ConflictingReplay); }
        let site = self.enterprises.sites.get(&order.site)
            .ok_or(EnterpriseError::UnknownEntity)?;
        if site.status != BusinessStatus::Operating { return Err(EnterpriseError::NotOperating); }
        let current = site.inventory.get(&order.good).copied().unwrap_or(0);
        let resulting = current.checked_add(order.units)
            .ok_or(EnterpriseError::ArithmeticOverflow)?;
        let mut staged = self.clone();
        let target = staged.enterprises.sites.get_mut(&order.site).expect("site validated");
        target.inventory.insert(order.good, resulting);
        staged.enterprises.orders.get_mut(&order_id).expect("order validated").delivered = true;
        let receipt = SupplyDeliveryReceipt {
            id: delivery_id, order: order_id, site: order.site,
            good: order.good, units: order.units, resulting_stock: resulting,
        };
        staged.enterprises.deliveries.insert(delivery_id, (order_id, receipt.clone()));
        *self = staged;
        Ok(receipt)
    }

    /// Consumes real input stock and creates recipe outputs in one staged
    /// mutation. No output appears unless every input and capacity check passes.
    pub fn run_production(
        &mut self,
        request: ProductionRunRequest,
    ) -> Result<ProductionReceipt, EnterpriseError> {
        let ProductionRunRequest { event, recipe: recipe_id, batches, transaction } = request;
        if batches == 0 || event.0 == 0 || transaction.0 == 0 {
            return Err(EnterpriseError::InvalidValue);
        }
        if let Some((previous, receipt)) = self.enterprises.production.get(&event) {
            return if *previous == request {
                Ok(receipt.clone())
            } else { Err(EnterpriseError::ConflictingReplay) };
        }
        let recipe = self.enterprises.recipe(recipe_id)
            .ok_or(EnterpriseError::UnknownEntity)?.clone();
        if !recipe.enabled { return Err(EnterpriseError::NotOperating); }
        let site = self.enterprises.site(recipe.site)
            .ok_or(EnterpriseError::UnknownEntity)?.clone();
        if site.status != BusinessStatus::Operating { return Err(EnterpriseError::NotOperating); }
        if batches > site.capacity_per_batch { return Err(EnterpriseError::CapacityExceeded); }

        let mut consumed = BTreeMap::new();
        let mut produced = BTreeMap::new();
        for (good, per_batch) in &recipe.inputs_per_batch {
            let amount = per_batch.checked_mul(batches).ok_or(EnterpriseError::ArithmeticOverflow)?;
            if site.inventory.get(good).copied().unwrap_or(0) < amount {
                return Err(EnterpriseError::ProductionShortage);
            }
            consumed.insert(*good, amount);
        }
        for (good, per_batch) in &recipe.outputs_per_batch {
            produced.insert(*good, per_batch.checked_mul(batches)
                .ok_or(EnterpriseError::ArithmeticOverflow)?);
        }
        let output_units = produced.values().try_fold(0_u64, |total, units| {
            total.checked_add(*units).ok_or(EnterpriseError::ArithmeticOverflow)
        })?;
        let operating_cost = u128::from(output_units)
            .checked_mul(u128::from(site.operating_cost_per_unit_minor))
            .ok_or(EnterpriseError::ArithmeticOverflow)?;
        let operating_cost = u64::try_from(operating_cost)
            .map_err(|_| EnterpriseError::ArithmeticOverflow)?;
        let mut staged = self.clone();
        let cost_transaction = if operating_cost > 0 {
            let cost_account = staged.ledger.account(site.operating_cost_account)
                .ok_or(EconomyError::UnknownAccount(site.operating_cost_account))?;
            let treasury = staged.ledger.account(site.treasury_account)
                .ok_or(EconomyError::UnknownAccount(site.treasury_account))?;
            if cost_account.currency != treasury.currency {
                return Err(EconomyError::CurrencyMismatch.into());
            }
            let amount = i64::try_from(operating_cost)
                .map_err(|_| EnterpriseError::ArithmeticOverflow)?;
            staged.ledger.apply(LedgerTransaction {
                id: transaction,
                memo: format!("production operating cost for site {}", site.id.0),
                postings: vec![
                    Posting { account: site.operating_cost_account, side: Side::Debit, amount_minor: amount },
                    Posting { account: site.treasury_account, side: Side::Credit, amount_minor: amount },
                ],
            })?;
            Some(transaction)
        } else {
            None
        };
        let inventory = &mut staged.enterprises.sites.get_mut(&recipe.site)
            .expect("site validated").inventory;
        for (good, amount) in &consumed {
            let remaining = inventory.get(good).copied().unwrap_or(0) - amount;
            if remaining == 0 { inventory.remove(good); } else { inventory.insert(*good, remaining); }
        }
        for (good, amount) in &produced {
            let next = inventory.get(good).copied().unwrap_or(0).checked_add(*amount)
                .ok_or(EnterpriseError::ArithmeticOverflow)?;
            inventory.insert(*good, next);
        }
        let receipt = ProductionReceipt { event, transaction: cost_transaction, operating_cost_minor: operating_cost, recipe: recipe_id, batches, consumed, produced };
        staged.enterprises.production.insert(event, (request, receipt.clone()));
        *self = staged;
        Ok(receipt)
    }

    /// Transfers finished goods from a site into a registered shop listing.
    /// The commerce restock event is the idempotency key for public stock.
    pub fn restock_shopfront_from_site(
        &mut self,
        event: TransactionId,
        site_id: ProductionSiteId,
        shopfront_id: u64,
        good: GoodId,
        units: u64,
    ) -> Result<crate::RestockReceipt, EnterpriseError> {
        if units == 0 { return Err(EnterpriseError::InvalidValue); }
        let front = self.commerce.shopfront(shopfront_id)
            .ok_or(EnterpriseError::UnknownEntity)?;
        if !front.listings.contains(&good) { return Err(EnterpriseError::InvalidValue); }
        if let Some(receipt) = self.commerce.restock_receipt(event) {
            if receipt.listing == good && receipt.units == units { return Ok(receipt.clone()); }
            return Err(EnterpriseError::ConflictingReplay);
        }
        let site = self.enterprises.site(site_id)
            .ok_or(EnterpriseError::UnknownEntity)?;
        let listing = self.commerce.listing(good)
            .ok_or(EnterpriseError::UnknownEntity)?;
        if listing.seller_account != site.treasury_account {
            return Err(EnterpriseError::ShopfrontSellerMismatch);
        }
        if site.status != BusinessStatus::Operating
            || site.inventory.get(&good).copied().unwrap_or(0) < units {
            return Err(EnterpriseError::ProductionShortage);
        }
        let mut staged = self.clone();
        let stock = staged.enterprises.sites.get_mut(&site_id).expect("site validated");
        let remaining = stock.inventory.get(&good).copied().unwrap_or(0) - units;
        if remaining == 0 { stock.inventory.remove(&good); }
        else { stock.inventory.insert(good, remaining); }
        let receipt = staged.commerce.restock(crate::RestockRequest {
            event, listing: good, units,
        })?;
        *self = staged;
        Ok(receipt)
    }

    pub fn close_production_site(
        &mut self,
        site: ProductionSiteId,
        tick: u64,
        reason: impl Into<String>,
    ) -> Result<BusinessClosure, EnterpriseError> {
        self.enterprises.close_site(site, tick, reason)
    }

    pub fn enterprise_network(&self) -> &EnterpriseNetwork {
        &self.enterprises
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CurrencyCode, LedgerAccount};

    fn economy() -> Economy {
        let mut economy = Economy::default();
        let currency = CurrencyCode::new("NGN").unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(1), currency: currency.clone(), debit_balance: 100_000, allow_overdraft: false,
        }).unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(2), currency: currency.clone(), debit_balance: 0, allow_overdraft: true,
        }).unwrap();
        economy.ledger.create_account(LedgerAccount {
            id: AccountId(3), currency, debit_balance: 0, allow_overdraft: true,
        }).unwrap();
        economy.register_supplier(Supplier {
            id: SupplierId(1), name: "Grain wholesaler".into(), settlement_account: AccountId(2),
            inventory: [(GoodId(1), 100)].into_iter().collect(), status: BusinessStatus::Operating,
        }).unwrap();
        economy.register_production_site(ProductionSite {
            id: ProductionSiteId(1), name: "Mill".into(), treasury_account: AccountId(1),
            operating_cost_account: AccountId(3),
            inventory: BTreeMap::new(), status: BusinessStatus::Operating,
            capacity_per_batch: 10, operating_cost_per_unit_minor: 50,
        }).unwrap();
        economy.register_production_recipe(ProductionRecipe {
            id: RecipeId(1), site: ProductionSiteId(1),
            inputs_per_batch: [(GoodId(1), 2)].into_iter().collect(),
            outputs_per_batch: [(GoodId(2), 1)].into_iter().collect(), enabled: true,
        }).unwrap();
        economy
    }

    #[test]
    fn order_delivery_and_production_move_only_real_inventory() {
        let mut economy = economy();
        economy.order_supplies(SupplyOrderRequest {
            id: SupplyOrderId(1), supplier: SupplierId(1), site: ProductionSiteId(1),
            good: GoodId(1), units: 20, unit_price_minor: 100,
            payment_transaction: TransactionId(1),
        }).unwrap();
        assert_eq!(economy.enterprise_network().supplier(SupplierId(1)).unwrap()
            .inventory.get(&GoodId(1)), Some(&80));
        let receipt = economy.deliver_supplies(DeliveryId(1), SupplyOrderId(1)).unwrap();
        assert_eq!(receipt.resulting_stock, 20);
        economy.deliver_supplies(DeliveryId(1), SupplyOrderId(1)).unwrap();
        let batch = economy.run_production(ProductionRunRequest { event: ProductionEventId(1), recipe: RecipeId(1), batches: 5, transaction: TransactionId(2) }).unwrap();
        assert_eq!(batch.consumed.get(&GoodId(1)), Some(&10));
        assert_eq!(batch.produced.get(&GoodId(2)), Some(&5));
        assert_eq!(batch.operating_cost_minor, 250);
        assert_eq!(economy.ledger.account(AccountId(1)).unwrap().debit_balance, 97_750);
        assert_eq!(economy.ledger.account(AccountId(3)).unwrap().debit_balance, 250);
        economy.run_production(ProductionRunRequest { event: ProductionEventId(1), recipe: RecipeId(1), batches: 5, transaction: TransactionId(2) }).unwrap();
        assert_eq!(economy.enterprise_network().site(ProductionSiteId(1)).unwrap()
            .inventory.get(&GoodId(2)), Some(&5));
    }

    #[test]
    fn replenishment_planning_accounts_for_transit_stock_affordability_and_ties() {
        let mut economy = economy();
        economy.register_supplier(Supplier {
            id: SupplierId(2), name: "Second wholesaler".into(),
            settlement_account: AccountId(3),
            inventory: [(GoodId(1), 100)].into_iter().collect(),
            status: BusinessStatus::Operating,
        }).unwrap();
        let quotes = [
            SupplierQuote { supplier: SupplierId(1), good: GoodId(1), unit_price_minor: 100, lead_time_ticks: 8 },
            SupplierQuote { supplier: SupplierId(2), good: GoodId(1), unit_price_minor: 100, lead_time_ticks: 3 },
        ];
        let plan = economy.enterprise_network().plan_replenishment(
            &economy, ProductionSiteId(1), GoodId(1), 30, &quotes,
        ).unwrap().unwrap();
        assert_eq!(plan.supplier, SupplierId(2));
        assert_eq!(plan.units, 30);
        assert_eq!(plan.total_minor, 3_000);
        assert_eq!(plan.lead_time_ticks, 3);

        economy.order_supplies(SupplyOrderRequest {
            id: SupplyOrderId(77), supplier: SupplierId(2), site: ProductionSiteId(1),
            good: GoodId(1), units: 20, unit_price_minor: 100,
            payment_transaction: TransactionId(77),
        }).unwrap();
        let plan = economy.enterprise_network().plan_replenishment(
            &economy, ProductionSiteId(1), GoodId(1), 30, &quotes,
        ).unwrap().unwrap();
        assert_eq!(plan.units, 10, "in-transit stock must not be ordered twice");

        economy.order_supplies(SupplyOrderRequest {
            id: SupplyOrderId(78), supplier: plan.supplier, site: plan.site,
            good: plan.good, units: plan.units, unit_price_minor: plan.unit_price_minor,
            payment_transaction: TransactionId(78),
        }).unwrap();
        let no_plan = economy.enterprise_network().plan_replenishment(
            &economy, ProductionSiteId(1), GoodId(1), 30, &quotes,
        ).unwrap();
        assert!(no_plan.is_none(), "fully covered target must not trigger another order");
    }

    #[test]
    fn reorder_policy_requires_a_valid_floor_and_target_and_counts_transit_stock() {
        let mut economy = economy();
        let policy = InventoryReorderPolicy {
            site: ProductionSiteId(1), good: GoodId(1),
            reorder_below: 15, target_stock: 40, enabled: true,
        };
        assert!(economy.register_inventory_reorder_policy(policy).is_ok());
        assert_eq!(economy.enterprise_network().reorder_policy(
            ProductionSiteId(1), GoodId(1),
        ), Some(&policy));
        assert_eq!(economy.enterprise_network().projected_stock(
            ProductionSiteId(1), GoodId(1),
        ).unwrap(), 0);
        assert!(matches!(
            economy.register_inventory_reorder_policy(InventoryReorderPolicy {
                reorder_below: 40, target_stock: 40, ..policy
            }),
            Err(EnterpriseError::InvalidValue)
        ));
    }

    #[test]
    fn shortages_and_closed_sites_block_production() {
        let mut economy = economy();
        assert_eq!(economy.enterprise_network().shortage_for(
            ProductionSiteId(1), GoodId(1), 3,
        ).unwrap(), 3);
        assert_eq!(economy.run_production(ProductionRunRequest { event: ProductionEventId(2), recipe: RecipeId(1), batches: 1, transaction: TransactionId(3) }),
            Err(EnterpriseError::ProductionShortage));
        economy.close_production_site(ProductionSiteId(1), 10, "cash-flow insolvency").unwrap();
        assert_eq!(economy.run_production(ProductionRunRequest { event: ProductionEventId(3), recipe: RecipeId(1), batches: 1, transaction: TransactionId(4) }),
            Err(EnterpriseError::NotOperating));
    }
}
