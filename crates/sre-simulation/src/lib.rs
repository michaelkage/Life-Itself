//! Cross-subsystem simulation composition and durable tick checkpoints.
//!
//! This crate is the composition root for authoritative economy and world
//! state. Subsystems stage against one shared state image; only the runtime
//! coordinator can publish the tick and its canonical event batch.

use serde::{Deserialize, Serialize};
use sre_config::GameplayConfig;
use sre_core::SimInstant;
use sre_domain::EventOrder;
use sre_events::{EventRecord, EventJournal};
use sre_persistence::{CheckpointError, TickCheckpoint};
use sre_runtime::{AtomicTickError, AtomicTickRuntime, RuntimeRestoreError, TickCommit};
use sre_economy::{ApplyOutcome, BusinessClosure, CommerceError, DeliveryId, Economy, EnterpriseError, GoodId, HouseholdError, HouseholdPersonId, HouseholdPurchaseRequest, LedgerTransaction, ProductionReceipt, ProductionRunRequest, ProductionSiteId, PurchaseRequest, RestockReceipt, RestockRequest, SaleReceipt, ShoppingPlan, SupplyDeliveryReceipt, SupplierQuote, SupplyOrder, SupplyOrderId, SupplyOrderRequest, TransactionId, WageReceipt, WageSettlementRequest};
use sre_world::{WorldEvent, WorldState};
use sre_institutions::{AttendanceRecord, EmployerId, EmployerStatus, InstitutionError, InstitutionEvent, InstitutionEventId, InstitutionState, PersonId, ShiftId, WellbeingBehaviorSignal, WellbeingEvent, WorkforceEvent};
use thiserror::Error;
use std::collections::{BTreeMap, BTreeSet};
use sre_population::{ActionCatalog, ActionEvent, ActivityPurpose, GoalEvaluation, GoalId, GoalStatus, HostNavigationState, HostTravelFeedback, LodCadence, NpcGoal, NpcId, NpcPresence, ObjectError, ObjectInteractionState, PopulationError, PopulationSchedule, PopulationState, PopulationSubsystem, PresenceStatus, InteractionCapability, WorldObjectId, WorldObjectKind, RouteEdgeId, RoutineDisruption, RoutineExecution, SocialInteraction, SocialTrustState, TravelAdvance, WorldObjectEvent, WorldPosition, NpcFollowSnapshot};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimulationState {
    config: GameplayConfig,
    config_revision: u64,
    pub economy: Economy,
    pub world: WorldState,
    #[serde(default)]
    pub institutions: InstitutionState,
    #[serde(default)]
    business_employers: BTreeMap<ProductionSiteId, EmployerId>,
    pub population: PopulationState,
    #[serde(default)]
    pub streaming: sre_streaming::StreamingWorld,
}

impl SimulationState {
    pub fn new(config: GameplayConfig, config_revision: u64) -> Self {
        Self {
            config,
            config_revision,
            economy: Economy::default(),
            world: WorldState::default(),
            institutions: InstitutionState::default(),
            business_employers: BTreeMap::new(),
            population: PopulationState::default(),
            streaming: sre_streaming::StreamingWorld::default(),
        }
    }

    pub fn config(&self) -> &GameplayConfig { &self.config }
    pub const fn config_revision(&self) -> u64 { self.config_revision }

    /// Links one production site to its employing institution. The mapping is
    /// explicit, persisted and one-to-one so a site closure cannot accidentally
    /// terminate an unrelated employer.
    pub fn bind_business_employer(
        &mut self,
        site: ProductionSiteId,
        employer: EmployerId,
    ) -> Result<(), CommerceTickError> {
        let production = self.economy.enterprise_network().site(site)
            .ok_or(CommerceTickError::BusinessEmployerBindingInvalid)?;
        let employer_record = self.institutions.workforce.employer(employer)
            .ok_or(CommerceTickError::BusinessEmployerBindingInvalid)?;
        if production.status != sre_economy::BusinessStatus::Operating
            || employer_record.status != EmployerStatus::Operating
            || self.economy.employer_account(employer.0) != Some(production.treasury_account)
            || self.business_employers.get(&site).is_some_and(|existing| *existing != employer)
            || self.business_employers.iter().any(|(other_site, existing)| {
                *other_site != site && *existing == employer
            })
        {
            return Err(CommerceTickError::BusinessEmployerBindingInvalid);
        }
        self.business_employers.insert(site, employer);
        Ok(())
    }

    pub fn employer_for_business(&self, site: ProductionSiteId) -> Option<EmployerId> {
        self.business_employers.get(&site).copied()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SimulationEvent {
    EconomyTransaction(LedgerTransaction),
    World(WorldEvent),
    Institution(InstitutionEvent),
    PopulationTick(Box<PopulationTickEvent>),
    CommerceSale(CommerceSaleEvent),
    CommerceRestock(CommerceRestockEvent),
    CommerceInventoryDelivery(CommerceInventoryDeliveryEvent),
    PayrollSettlement(PayrollSettlementEvent),
    EnterpriseSupplyOrder(EnterpriseSupplyOrderEvent),
    EnterpriseSupplyDelivery(SupplyDeliveryReceipt),
    EnterpriseProduction(EnterpriseProductionEvent),
    EnterpriseShopRestock(EnterpriseShopRestockEvent),
    BusinessClosure(BusinessClosureEvent),
    BusinessFinancialSettlement(BusinessFinancialSettlementEvent),
    SpatialStreamingPlan(sre_streaming::TileStreamingPlan),
    SpatialTileLoadCompleted(SpatialTileLoadCompletionEvent),
    SpatialTileUnloadCompleted(SpatialTileUnloadCompletionEvent),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PopulationTickEvent {
    pub tick: SimInstant,
    pub schedule: PopulationSchedule,
    pub travel: Vec<TravelAdvance>,
    pub presence: Vec<NpcPresence>,
    pub goal_choices: Vec<(NpcId, GoalEvaluation)>,
    pub settled_obligation_ids: Vec<u64>,
    pub household_transaction: Option<TransactionId>,
    pub routine_executions: Vec<RoutineExecution>,
    pub social_trust_updates: Vec<SocialTrustState>,
    pub action_events: Vec<ActionEvent>,
    pub object_events: Vec<WorldObjectEvent>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommerceSaleEvent {
    pub receipt: SaleReceipt,
    pub transaction: LedgerTransaction,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommerceRestockEvent {
    pub receipt: RestockReceipt,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommerceInventoryDeliveryEvent {
    pub npc: NpcId,
    pub listing: GoodId,
    pub quantity: u32,
    pub transaction: TransactionId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnterpriseReplenishmentCommand {
    pub site: ProductionSiteId,
    pub good: GoodId,
    pub target_stock: u64,
    pub quotes: Vec<SupplierQuote>,
    pub order_id: SupplyOrderId,
    pub payment_transaction: TransactionId,
}

pub struct NpcHouseholdShopPurchaseCommand {
    pub npc: NpcId,
    pub shopfront_id: u64,
    pub listing: GoodId,
    pub units: u64,
    pub category: String,
    pub budget_period: u64,
    pub transaction_id: TransactionId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnterpriseSupplyOrderEvent {
    pub order: SupplyOrder,
    pub transaction: LedgerTransaction,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnterpriseProductionEvent {
    pub receipt: ProductionReceipt,
    pub transaction: Option<LedgerTransaction>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnterpriseShopRestockEvent {
    pub site: ProductionSiteId,
    pub shopfront_id: u64,
    pub receipt: RestockReceipt,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BusinessClosureEvent {
    pub closure: BusinessClosure,
    pub workforce_events: Vec<WorkforceEvent>,
    pub wellbeing_events: Vec<WellbeingEvent>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BusinessFinancialSettlementEvent {
    pub employer: EmployerId,
    pub period: u64,
    pub cash_flow: sre_economy::BusinessCashFlowStatement,
    pub workforce_events: Vec<WorkforceEvent>,
    pub wellbeing_events: Vec<WellbeingEvent>,
    /// Present when period settlement made the employer insolvent and the
    /// linked production site was closed in this same atomic tick.
    pub closure: Option<BusinessClosure>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpatialTileLoadCompletionEvent {
    pub request: sre_streaming::TileLoadRequest,
    pub loaded_revision: u64,
    pub accepted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpatialTileUnloadCompletionEvent {
    pub request: sre_streaming::TileUnloadRequest,
    pub accepted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShiftWageSettlementCommand {
    pub shift: ShiftId,
    pub person: PersonId,
    pub worked_minutes: u32,
    pub attendance_event_id: InstitutionEventId,
    pub wage_transaction: TransactionId,
    pub period: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PayrollSettlementEvent {
    pub attendance: AttendanceRecord,
    pub workforce_events: Vec<WorkforceEvent>,
    pub receipt: WageReceipt,
    pub transaction: LedgerTransaction,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcHouseholdObservation {
    pub institutions: NpcInstitutionObservation,
    pub household_finances: Option<sre_population::HouseholdFinancialAssessment>,
}

pub struct PopulationTickOptions<'a> {
    pub routine_minute: Option<u16>,
    pub routine_disruptions: &'a [RoutineDisruption],
    pub routine_samples: Option<&'a BTreeMap<u64, u16>>,
    pub social_interactions: &'a [SocialInteraction],
    pub settlement_ids: &'a [u64],
    pub settlement_transaction: Option<TransactionId>,
    pub action_catalog: Option<&'a ActionCatalog>,
    /// Live actor positions supplied by the engine adapter for spatial object selection.
    pub object_positions: Option<&'a BTreeMap<NpcId, WorldPosition>>,
    /// Host-validated interaction radius in millimetres.
    pub object_interaction_radius_mm: u64,
    /// Progress per elapsed simulation tick after physical arrival.
    pub object_interaction_progress_per_tick_milli: u16,
    /// Actual engine-reported progress for purposeful route legs.
    pub host_travel_feedback: &'a [HostTravelFeedback],
}
impl<'a> PopulationTickOptions<'a> {
    pub fn empty() -> Self {
        Self {
            routine_minute: None, routine_disruptions: &[], routine_samples: None,
            social_interactions: &[], settlement_ids: &[], settlement_transaction: None,
            action_catalog: None, object_positions: None,
            object_interaction_radius_mm: 1_000,
            object_interaction_progress_per_tick_milli: 250,
            host_travel_feedback: &[],
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcInstitutionObservation {
    pub population: NpcFollowSnapshot,
    pub wellbeing: WellbeingBehaviorSignal,
    pub shopping_plan: Option<ShoppingPlan>,
}

fn validate_npc_shop_visit(
    state: &SimulationState,
    target_tick: SimInstant,
    npc: NpcId,
    shopfront_id: u64,
) -> Result<(), AtomicTickError<CommerceTickError>> {
    let (shop_object_id, shop_location_id) = state.economy.commerce.shopfront(shopfront_id)
        .map(|front| (front.world_object_id, front.location_id))
        .ok_or(AtomicTickError::Stage(CommerceTickError::Commerce(CommerceError::InvalidShopfront)))?;
    let object = state.population.objects.get(WorldObjectId(shop_object_id))
        .ok_or(AtomicTickError::Stage(CommerceTickError::ShopfrontObjectMissing))?;
    if object.kind != WorldObjectKind::ServicePoint
        || object.location.0 != shop_location_id
        || !object.capabilities.contains(&InteractionCapability::Inspect)
    {
        return Err(AtomicTickError::Stage(CommerceTickError::ShopfrontObjectMismatch));
    }
    let presence = state.population.presence.get(npc)
        .ok_or(AtomicTickError::Stage(CommerceTickError::CustomerNotAtShop))?;
    if presence.status != PresenceStatus::AtLocation
        || presence.location.0 != shop_location_id
        || presence.updated_tick > target_tick
    {
        return Err(AtomicTickError::Stage(CommerceTickError::CustomerNotAtShop));
    }
    let inspected = state.population.objects.events(npc).any(|event| {
        event.object.0 == shop_object_id
            && event.capability == InteractionCapability::Inspect
            && event.kind == sre_population::ObjectEventKind::Completed
            && event.tick <= presence.updated_tick
    });
    if !inspected {
        return Err(AtomicTickError::Stage(CommerceTickError::ShopNotInspected));
    }
    Ok(())
}

fn record_sale_cash_flow(
    state: &mut SimulationState,
    listing: GoodId,
    period: u64,
    event_id: u64,
    transaction: TransactionId,
) -> Result<(), sre_economy::BusinessCashFlowError> {
    let seller_account = state.economy.commerce.listing(listing)
        .map(|item| item.seller_account);
    let Some(account) = seller_account else { return Ok(()); };
    let matches: Vec<_> = state.economy.enterprise_network().sites()
        .filter(|site| site.treasury_account == account)
        .map(|site| site.id)
        .collect();
    if let [site] = matches.as_slice() {
        state.economy.record_business_cash_flow(
            *site, period, event_id, transaction, sre_economy::BusinessCashFlowKind::SalesRevenue,
        )?;
    }
    Ok(())
}

pub struct SimulationRuntime {
    runtime: AtomicTickRuntime<SimulationState, SimulationEvent>,
}

impl SimulationRuntime {
    pub fn new(state: SimulationState, initial_tick: SimInstant) -> Self {
        Self { runtime: AtomicTickRuntime::new(state, initial_tick) }
    }

    pub fn restore(
        checkpoint: TickCheckpoint<SimulationState, SimulationEvent>,
    ) -> Result<Self, SimulationRestoreError> {
        checkpoint.validate()?;
        let tick = checkpoint.tick();
        let payload = checkpoint.into_payload();
        if payload.replay_cursor.next_index() != payload.journal.records().len() {
            return Err(SimulationRestoreError::CheckpointHasUnappliedEvents {
                cursor: payload.replay_cursor.next_index(),
                journal_len: payload.journal.records().len(),
            });
        }
        let runtime = AtomicTickRuntime::restore(
            payload.state,
            payload.journal,
            tick,
            payload.revision,
        )?;
        Ok(Self { runtime })
    }

    pub fn state(&self) -> &SimulationState { self.runtime.state() }

    /// Combines the real population follow snapshot with the person's current
    /// institutional wellbeing signals. Person/NPC IDs share the simulation's
    /// stable entity number; no camera-side distress is fabricated.
    pub fn follow_npc_with_institutions(
        &self, owner: NpcId, observed_at: SimInstant, recent_limit: usize,
    ) -> Option<NpcInstitutionObservation> {
        let state = self.runtime.state();
        let population = state.population.follow_npc(owner, observed_at, recent_limit)?;
        let wellbeing = state.institutions.wellbeing.behavior_signal(PersonId(owner.0));
        let shopping_plan = state.population.npcs.get(&owner).and_then(|record| {
            record.goals.iter()
                .filter(|goal| goal.status == GoalStatus::Active)
                .find_map(|goal| state.economy.shopping_plan_for_goal(owner.0, goal.id.0).cloned())
        });
        Some(NpcInstitutionObservation { population, wellbeing, shopping_plan })
    }

    /// Computes a bounded tile residency plan and journals the exact requests.
    /// Tile registration is performed when the city catalog is loaded; this
    /// method only changes residency and never creates simulation entities.
    pub fn execute_tile_streaming_plan(
        &mut self,
        target_tick: SimInstant,
        event_id: u64,
        center: sre_streaming::TileCoord,
        radius_tiles: i32,
        max_loads: usize,
        max_unloads: usize,
    ) -> Result<(TickCommit, sre_streaming::TileStreamingPlan), AtomicTickError<CommerceTickError>> {
        if event_id == 0 || event_id >= (1_u64 << 51) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let plan = state.streaming.plan_residency(center, radius_tiles, max_loads, max_unloads)
                .map_err(CommerceTickError::SpatialStreaming)?;
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 51) | event_id),
                order: event_order(target_tick, 5, sre_core::EntityId::new(event_id), 0),
                payload: SimulationEvent::SpatialStreamingPlan(plan.clone()),
            });
            committed = Some(plan);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful streaming plan must be published")))
    }

    /// Accepts a host tile-load completion only for the exact outstanding
    /// generation and content revision, then journals whether it was current.
    pub fn execute_tile_load_completion(
        &mut self,
        target_tick: SimInstant,
        event_id: u64,
        request: sre_streaming::TileLoadRequest,
        loaded_revision: u64,
    ) -> Result<(TickCommit, SpatialTileLoadCompletionEvent), AtomicTickError<CommerceTickError>> {
        if event_id == 0 || event_id >= (1_u64 << 51) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let accepted = state.streaming.complete_load(&request, loaded_revision)
                .map_err(CommerceTickError::SpatialStreaming)?;
            let event = SpatialTileLoadCompletionEvent { request: request.clone(), loaded_revision, accepted };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 51) | event_id),
                order: event_order(target_tick, 6, sre_core::EntityId::new(event_id), 0),
                payload: SimulationEvent::SpatialTileLoadCompleted(event.clone()),
            });
            committed = Some(event);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful tile load completion must be published")))
    }

    /// Completes a host-side visual unload. Persistent entity placement and all
    /// simulation-domain records remain untouched.
    pub fn execute_tile_unload_completion(
        &mut self,
        target_tick: SimInstant,
        event_id: u64,
        request: sre_streaming::TileUnloadRequest,
    ) -> Result<(TickCommit, SpatialTileUnloadCompletionEvent), AtomicTickError<CommerceTickError>> {
        if event_id == 0 || event_id >= (1_u64 << 51) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let accepted = state.streaming.complete_unload(request)
                .map_err(CommerceTickError::SpatialStreaming)?;
            let event = SpatialTileUnloadCompletionEvent { request, accepted };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 51) | event_id),
                order: event_order(target_tick, 6, sre_core::EntityId::new(event_id), 0),
                payload: SimulationEvent::SpatialTileUnloadCompleted(event),
            });
            committed = Some(event);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful tile unload completion must be published")))
    }

    /// Settles a concrete market purchase inside the same atomic tick and
    /// journals both its ledger postings and immutable sale receipt.
    /// A settled transaction cannot be emitted as a second sale event.
    pub fn execute_commerce_purchase(
        &mut self,
        target_tick: SimInstant,
        request: PurchaseRequest,
    ) -> Result<(TickCommit, CommerceSaleEvent), AtomicTickError<CommerceTickError>> {
        if request.transaction.0 >= (1_u64 << 59) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        if self.runtime.state().economy.commerce.purchase_receipt(request.transaction).is_some() {
            return Err(AtomicTickError::Stage(CommerceTickError::AlreadySettled));
        }
        let mut committed_sale = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let receipt = state.economy.purchase_good(request)
                .map_err(CommerceTickError::from)?;
            record_sale_cash_flow(state, request.listing, target_tick.ticks(), request.transaction.0, request.transaction)?;
            let transaction = state.economy.ledger.transaction(request.transaction)
                .ok_or(CommerceTickError::MissingLedgerTransaction)?.clone();
            let sale = CommerceSaleEvent { receipt, transaction };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 62) | request.transaction.0),
                order: event_order(target_tick, 20, sre_core::EntityId::new(request.buyer), 0),
                payload: SimulationEvent::CommerceSale(sale.clone()),
            });
            committed_sale = Some(sale);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed_sale.expect("successful commerce tick must publish its sale")))
    }

    /// Executes an NPC purchase only after the population ledger confirms
    /// the NPC is physically present at the registered shop and has completed
    /// an Inspect interaction with that shopfront. Wallet identity is resolved
    /// from the customer's registered account, never supplied by the caller.
    pub fn execute_npc_shop_purchase(
        &mut self,
        target_tick: SimInstant,
        npc: NpcId,
        shopfront_id: u64,
        listing: GoodId,
        units: u64,
        transaction_id: TransactionId,
    ) -> Result<(TickCommit, CommerceSaleEvent), AtomicTickError<CommerceTickError>> {
        if transaction_id.0 >= (1_u64 << 59) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        if self.runtime.state().economy.commerce.purchase_receipt(transaction_id).is_some() {
            return Err(AtomicTickError::Stage(CommerceTickError::AlreadySettled));
        }
        let state = self.runtime.state();
        let (shop_object_id, shop_location_id) = state.economy.commerce.shopfront(shopfront_id)
            .map(|front| (front.world_object_id, front.location_id))
            .ok_or(AtomicTickError::Stage(CommerceTickError::Commerce(CommerceError::InvalidShopfront)))?;
        let object = state.population.objects.get(WorldObjectId(shop_object_id))
            .ok_or(AtomicTickError::Stage(CommerceTickError::ShopfrontObjectMissing))?;
        if object.kind != WorldObjectKind::ServicePoint
            || object.location.0 != shop_location_id
            || !object.capabilities.contains(&InteractionCapability::Inspect)
        {
            return Err(AtomicTickError::Stage(CommerceTickError::ShopfrontObjectMismatch));
        }
        let presence = state.population.presence.get(npc)
            .ok_or(AtomicTickError::Stage(CommerceTickError::CustomerNotAtShop))?;
        if presence.status != PresenceStatus::AtLocation
            || presence.location.0 != shop_location_id
            || presence.updated_tick > target_tick
        {
            return Err(AtomicTickError::Stage(CommerceTickError::CustomerNotAtShop));
        }
        let inspected = state.population.objects.events(npc).any(|event| {
            event.object.0 == shop_object_id
                && event.capability == InteractionCapability::Inspect
                && event.kind == sre_population::ObjectEventKind::Completed
                && event.tick <= presence.updated_tick
        });
        if !inspected {
            return Err(AtomicTickError::Stage(CommerceTickError::ShopNotInspected));
        }

        let mut committed_sale = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let receipt = state.economy.purchase_at_shopfront(
                transaction_id, npc.0, shopfront_id, listing, units,
            ).map_err(CommerceTickError::from)?;
            record_sale_cash_flow(state, listing, target_tick.ticks(), transaction_id.0, transaction_id)?;
            let transaction = state.economy.ledger.transaction(transaction_id)
                .ok_or(CommerceTickError::MissingLedgerTransaction)?.clone();
            let sale = CommerceSaleEvent { receipt, transaction };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 62) | transaction_id.0),
                order: event_order(target_tick, 20, sre_core::EntityId::new(npc.0), 0),
                payload: SimulationEvent::CommerceSale(sale.clone()),
            });
            committed_sale = Some(sale);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed_sale.expect("successful NPC purchase must publish its sale")))
    }

    /// Settles a physical shop purchase and delivers the purchased quantity
    /// into the NPC's authoritative inventory in the same atomic tick.
    pub fn execute_npc_shop_purchase_and_deliver(
        &mut self,
        target_tick: SimInstant,
        npc: NpcId,
        shopfront_id: u64,
        listing: GoodId,
        units: u64,
        transaction_id: TransactionId,
    ) -> Result<(TickCommit, CommerceSaleEvent, CommerceInventoryDeliveryEvent), AtomicTickError<CommerceTickError>> {
        if transaction_id.0 == 0 || transaction_id.0 >= (1_u64 << 59) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        if self.runtime.state().economy.commerce.purchase_receipt(transaction_id).is_some() {
            return Err(AtomicTickError::Stage(CommerceTickError::AlreadySettled));
        }
        validate_npc_shop_visit(self.runtime.state(), target_tick, npc, shopfront_id)?;
        let quantity = u32::try_from(units)
            .map_err(|_| AtomicTickError::Stage(CommerceTickError::InventoryDeliveryQuantityOverflow))?;
        let mut committed_sale = None;
        let mut committed_delivery = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let receipt = state.economy.purchase_at_shopfront(
                transaction_id, npc.0, shopfront_id, listing, units,
            ).map_err(CommerceTickError::from)?;
            record_sale_cash_flow(state, listing, target_tick.ticks(), transaction_id.0, transaction_id)?;
            let transaction = state.economy.ledger.transaction(transaction_id)
                .ok_or(CommerceTickError::MissingLedgerTransaction)?.clone();
            let sale = CommerceSaleEvent { receipt, transaction };
            state.population.actions.deliver_inventory(npc, transaction_id.0, listing.0, quantity)
                .map_err(|_| CommerceTickError::InventoryDeliveryFailed)?;
            let delivery = CommerceInventoryDeliveryEvent {
                npc, listing, quantity, transaction: transaction_id,
            };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 62) | transaction_id.0),
                order: event_order(target_tick, 20, sre_core::EntityId::new(npc.0), 0),
                payload: SimulationEvent::CommerceSale(sale.clone()),
            });
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 60) | transaction_id.0),
                order: event_order(target_tick, 21, sre_core::EntityId::new(npc.0), 0),
                payload: SimulationEvent::CommerceInventoryDelivery(delivery.clone()),
            });
            committed_sale = Some(sale);
            committed_delivery = Some(delivery);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((
            commit,
            committed_sale.expect("successful purchase tick must publish its sale"),
            committed_delivery.expect("successful purchase tick must publish inventory delivery"),
        ))
    }

    /// Household-aware counterpart: wallet, budget, shop stock, sale and NPC
    /// inventory either commit together or are all rolled back.
    pub fn execute_npc_household_shop_purchase_and_deliver(
        &mut self,
        target_tick: SimInstant,
        command: NpcHouseholdShopPurchaseCommand,
    ) -> Result<(TickCommit, CommerceSaleEvent, CommerceInventoryDeliveryEvent), AtomicTickError<CommerceTickError>> {
        let NpcHouseholdShopPurchaseCommand {
            npc, shopfront_id, listing, units, category, budget_period, transaction_id,
        } = command;
        if transaction_id.0 == 0 || transaction_id.0 >= (1_u64 << 60) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        if self.runtime.state().economy.commerce.purchase_receipt(transaction_id).is_some() {
            return Err(AtomicTickError::Stage(CommerceTickError::AlreadySettled));
        }
        validate_npc_shop_visit(self.runtime.state(), target_tick, npc, shopfront_id)?;
        let quantity = u32::try_from(units)
            .map_err(|_| AtomicTickError::Stage(CommerceTickError::InventoryDeliveryQuantityOverflow))?;
        let mut committed_sale = None;
        let mut committed_delivery = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let receipt = state.economy.purchase_for_household(HouseholdPurchaseRequest {
                transaction: transaction_id,
                person: HouseholdPersonId(npc.0),
                shopfront: shopfront_id,
                listing,
                units,
                category,
                period: budget_period,
            }).map_err(CommerceTickError::Household)?;
            record_sale_cash_flow(state, listing, target_tick.ticks(), transaction_id.0, transaction_id)?;
            let transaction = state.economy.ledger.transaction(transaction_id)
                .ok_or(CommerceTickError::MissingLedgerTransaction)?.clone();
            let sale = CommerceSaleEvent { receipt, transaction };
            state.population.actions.deliver_inventory(npc, transaction_id.0, listing.0, quantity)
                .map_err(|_| CommerceTickError::InventoryDeliveryFailed)?;
            let delivery = CommerceInventoryDeliveryEvent {
                npc, listing, quantity, transaction: transaction_id,
            };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 62) | transaction_id.0),
                order: event_order(target_tick, 20, sre_core::EntityId::new(npc.0), 0),
                payload: SimulationEvent::CommerceSale(sale.clone()),
            });
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 60) | transaction_id.0),
                order: event_order(target_tick, 21, sre_core::EntityId::new(npc.0), 0),
                payload: SimulationEvent::CommerceInventoryDelivery(delivery.clone()),
            });
            committed_sale = Some(sale);
            committed_delivery = Some(delivery);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((
            commit,
            committed_sale.expect("successful household purchase tick must publish its sale"),
            committed_delivery.expect("successful household purchase tick must publish inventory delivery"),
        ))
    }

    /// Extends the live NPC follow view with the shared household's actual
    /// bills, wallet balance, dependant count and caller-policy hardship state.
    pub fn follow_npc_with_household_finances(
        &self,
        owner: NpcId,
        observed_at: SimInstant,
        recent_limit: usize,
        policy: sre_population::HouseholdHardshipPolicy,
    ) -> Option<NpcHouseholdObservation> {
        let institutions = self.follow_npc_with_institutions(owner, observed_at, recent_limit)?;
        let state = self.runtime.state();
        let household = state.population.npcs.get(&owner)?.household;
        let household_finances = state.population.assess_household_finances(
            &state.economy, household, observed_at, policy,
        );
        Some(NpcHouseholdObservation { institutions, household_finances })
    }

    /// Clocks an employee out using host-confirmed worked minutes and pays
    /// the resulting wage in the same atomic simulation tick.
    pub fn execute_work_shift_clock_out_and_pay(
        &mut self,
        target_tick: SimInstant,
        command: ShiftWageSettlementCommand,
    ) -> Result<(TickCommit, PayrollSettlementEvent), AtomicTickError<CommerceTickError>> {
        let ShiftWageSettlementCommand {
            shift, person, worked_minutes, attendance_event_id,
            wage_transaction, period,
        } = command;
        if attendance_event_id.0 == 0 || attendance_event_id.0 >= (1_u64 << 58)
            || wage_transaction.0 == 0 || wage_transaction.0 >= (1_u64 << 58)
        {
            return Err(AtomicTickError::Stage(CommerceTickError::PayrollTransactionIdOutOfRange));
        }
        if self.runtime.state().economy.payroll_market().receipt(attendance_event_id.0).is_some() {
            return Err(AtomicTickError::Stage(CommerceTickError::AttendanceAlreadyPaid));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let (attendance, workforce_events) = state.institutions.workforce.record_attendance(
                attendance_event_id, shift, person, target_tick.ticks(), worked_minutes,
            ).map_err(CommerceTickError::Institution)?;
            let receipt = state.economy.settle_attendance_wage(WageSettlementRequest {
                attendance_event_id: attendance_event_id.0,
                transaction: wage_transaction,
                person: attendance.person.0,
                employer: attendance.employer.0,
                worked_minutes: attendance.worked_minutes,
                hourly_wage_minor: attendance.hourly_wage_minor,
                period,
            }).map_err(CommerceTickError::Payroll)?;
            if let Some((site, _)) = state.business_employers.iter().find(|(_, bound)| **bound == attendance.employer) {
                state.economy.record_business_cash_flow(*site, period, wage_transaction.0, wage_transaction, sre_economy::BusinessCashFlowKind::Payroll)?;
            }
            let transaction = state.economy.ledger.transaction(wage_transaction)
                .ok_or(CommerceTickError::MissingLedgerTransaction)?.clone();
            let settlement = PayrollSettlementEvent {
                attendance, workforce_events, receipt, transaction,
            };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 59) | attendance_event_id.0),
                order: event_order(target_tick, 30, sre_core::EntityId::new(person.0), 0),
                payload: SimulationEvent::PayrollSettlement(settlement.clone()),
            });
            committed = Some(settlement);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((
            commit,
            committed.expect("successful payroll tick must publish its settlement"),
        ))
    }

    /// Applies an explicit inventory delivery/restock inside an atomic tick.
    /// Replayed restock event IDs cannot add stock a second time.
    pub fn execute_commerce_restock(
        &mut self,
        target_tick: SimInstant,
        request: RestockRequest,
    ) -> Result<(TickCommit, CommerceRestockEvent), AtomicTickError<CommerceTickError>> {
        if request.event.0 >= (1_u64 << 61) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        if self.runtime.state().economy.commerce.restock_receipt(request.event).is_some() {
            return Err(AtomicTickError::Stage(CommerceTickError::AlreadyRestocked));
        }
        let mut committed_restock = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let receipt = state.economy.commerce.restock(request)
                .map_err(CommerceTickError::from)?;
            let restock = CommerceRestockEvent { receipt };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 61) | request.event.0),
                order: event_order(target_tick, 19, sre_core::EntityId::new(request.listing.0), 0),
                payload: SimulationEvent::CommerceRestock(restock.clone()),
            });
            committed_restock = Some(restock);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed_restock.expect("successful restock tick must publish its event")))
    }

    /// Pays a supplier and reserves actual supplier inventory in one journalled tick.
    pub fn execute_enterprise_supply_order(
        &mut self,
        target_tick: SimInstant,
        request: SupplyOrderRequest,
    ) -> Result<(TickCommit, EnterpriseSupplyOrderEvent), AtomicTickError<CommerceTickError>> {
        if request.id.0 == 0 || request.id.0 >= (1_u64 << 55) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let order = state.economy.order_supplies(request)
                .map_err(CommerceTickError::Enterprise)?;
            state.economy.record_business_cash_flow(request.site, target_tick.ticks(), request.payment_transaction.0, request.payment_transaction, sre_economy::BusinessCashFlowKind::SupplierPayment)?;
            let transaction = state.economy.ledger.transaction(order.payment_transaction)
                .ok_or(CommerceTickError::MissingLedgerTransaction)?.clone();
            let event = EnterpriseSupplyOrderEvent { order, transaction };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 57) | request.id.0),
                order: event_order(target_tick, 16, sre_core::EntityId::new(request.id.0), 0),
                payload: SimulationEvent::EnterpriseSupplyOrder(event.clone()),
            });
            committed = Some(event);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful supply order must publish its event")))
    }

    /// Evaluates a real stock shortage against current supplier quotes and,
    /// when a viable quote exists, pays/reserves that stock and journals the
    /// order. This is called by a business stock signal, never by a timer.
    pub fn execute_enterprise_replenishment(
        &mut self,
        target_tick: SimInstant,
        command: EnterpriseReplenishmentCommand,
    ) -> Result<Option<(TickCommit, EnterpriseSupplyOrderEvent)>, AtomicTickError<CommerceTickError>> {
        let EnterpriseReplenishmentCommand { site, good, target_stock, quotes, order_id, payment_transaction } = command;
        let plan = self.runtime.state().economy.enterprise_network()
            .plan_replenishment(&self.runtime.state().economy, site, good, target_stock, &quotes)
            .map_err(|error| AtomicTickError::Stage(CommerceTickError::Enterprise(error)))?;
        let Some(plan) = plan else { return Ok(None) };
        let request = SupplyOrderRequest {
            id: order_id, supplier: plan.supplier, site: plan.site, good: plan.good,
            units: plan.units, unit_price_minor: plan.unit_price_minor,
            payment_transaction,
        };
        self.execute_enterprise_supply_order(target_tick, request).map(Some)
    }

    /// Evaluates a registered reorder policy in response to an explicit
    /// stock/business signal. In-transit stock counts toward the threshold;
    /// a purchase is made only below the configured floor and is capped at
    /// the configured target stock.
    pub fn execute_enterprise_reorder_signal(
        &mut self,
        target_tick: SimInstant,
        site: ProductionSiteId,
        good: GoodId,
        quotes: &[SupplierQuote],
        order_id: SupplyOrderId,
        payment_transaction: TransactionId,
    ) -> Result<Option<(TickCommit, EnterpriseSupplyOrderEvent)>, AtomicTickError<CommerceTickError>> {
        let network = self.runtime.state().economy.enterprise_network();
        let policy = network.reorder_policy(site, good).copied()
            .ok_or(AtomicTickError::Stage(CommerceTickError::Enterprise(EnterpriseError::InvalidValue)))?;
        if !policy.enabled || network.projected_stock(site, good)
            .map_err(|error| AtomicTickError::Stage(CommerceTickError::Enterprise(error)))?
            >= policy.reorder_below {
            return Ok(None);
        }
        self.execute_enterprise_replenishment(target_tick, EnterpriseReplenishmentCommand {
            site, good, target_stock: policy.target_stock, quotes: quotes.to_vec(), order_id, payment_transaction,
        })
    }

    /// Records physical receipt of reserved supplier stock at a production site.
    pub fn execute_enterprise_supply_delivery(
        &mut self,
        target_tick: SimInstant,
        delivery: DeliveryId,
        order: SupplyOrderId,
    ) -> Result<(TickCommit, SupplyDeliveryReceipt), AtomicTickError<CommerceTickError>> {
        if delivery.0 == 0 || delivery.0 >= (1_u64 << 55) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let receipt = state.economy.deliver_supplies(delivery, order)
                .map_err(CommerceTickError::Enterprise)?;
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 56) | delivery.0),
                order: event_order(target_tick, 17, sre_core::EntityId::new(delivery.0), 0),
                payload: SimulationEvent::EnterpriseSupplyDelivery(receipt.clone()),
            });
            committed = Some(receipt);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful supply delivery must publish its event")))
    }

    /// Executes a configured production recipe against delivered site inventory.
    pub fn execute_enterprise_production(
        &mut self,
        target_tick: SimInstant,
        request: ProductionRunRequest,
    ) -> Result<(TickCommit, EnterpriseProductionEvent), AtomicTickError<CommerceTickError>> {
        if request.event.0 == 0 || request.event.0 >= (1_u64 << 55) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        let production_event_id = request.event.0;
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let recipe_site = state.economy.enterprise_network().recipe(request.recipe).map(|recipe| recipe.site);
            let receipt = state.economy.run_production(request)
                .map_err(CommerceTickError::Enterprise)?;
            if receipt.operating_cost_minor > 0 {
                if let (Some(site), Some(transaction)) = (recipe_site, receipt.transaction) {
                    state.economy.record_business_cash_flow(site, target_tick.ticks(), transaction.0, transaction, sre_economy::BusinessCashFlowKind::ProductionOperatingCost)?;
                }
            }
            let transaction = match receipt.transaction {
                Some(id) => Some(state.economy.ledger.transaction(id)
                    .ok_or(CommerceTickError::MissingLedgerTransaction)?.clone()),
                None => None,
            };
            let event = EnterpriseProductionEvent { receipt, transaction };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 55) | production_event_id),
                order: event_order(target_tick, 18, sre_core::EntityId::new(production_event_id), 0),
                payload: SimulationEvent::EnterpriseProduction(event.clone()),
            });
            committed = Some(event);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful production must publish its event")))
    }

    /// Transfers produced stock into a registered physical shop and journals
    /// the production-site debit and shop restock in one atomic tick.
    pub fn execute_enterprise_shop_restock(
        &mut self,
        target_tick: SimInstant,
        event: TransactionId,
        site: ProductionSiteId,
        shopfront_id: u64,
        good: GoodId,
        units: u64,
    ) -> Result<(TickCommit, EnterpriseShopRestockEvent), AtomicTickError<CommerceTickError>> {
        if event.0 >= (1_u64 << 61) {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        if self.runtime.state().economy.commerce.restock_receipt(event).is_some() {
            return Err(AtomicTickError::Stage(CommerceTickError::AlreadyRestocked));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let receipt = state.economy.restock_shopfront_from_site(
                event, site, shopfront_id, good, units,
            ).map_err(CommerceTickError::Enterprise)?;
            let restock = EnterpriseShopRestockEvent { site, shopfront_id, receipt };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 61) | event.0),
                order: event_order(target_tick, 19, sre_core::EntityId::new(site.0), 0),
                payload: SimulationEvent::EnterpriseShopRestock(restock.clone()),
            });
            committed = Some(restock);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful enterprise restock must publish its event")))
    }

    /// Settles a declared business period against institutional revenue,
    /// operating costs, reserves and payroll. If the employer becomes
    /// insolvent, the linked production site and employer are closed in the
    /// same atomic tick, remaining staff are laid off, and every job-loss
    /// wellbeing effect is journalled with the settlement.
    pub fn execute_business_financial_settlement(
        &mut self,
        target_tick: SimInstant,
        site: ProductionSiteId,
        employer: EmployerId,
        period: u64,
        settlement_event_id: u64,
        first_wellbeing_event_id: InstitutionEventId,
    ) -> Result<(TickCommit, BusinessFinancialSettlementEvent), AtomicTickError<CommerceTickError>> {
        if site.0 == 0 || settlement_event_id == 0 || settlement_event_id >= (1_u64 << 54)
            || first_wellbeing_event_id.0 == 0
            || self.runtime.state().employer_for_business(site) != Some(employer) {
            return Err(AtomicTickError::Stage(CommerceTickError::BusinessEmployerBindingInvalid));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let cash_flow = state.economy.business_cash_flow_statement(site, period)
                .map_err(CommerceTickError::BusinessCashFlow)?;
            let has_period_entries = state.economy.business_cash_flow().entries()
                .any(|entry| entry.site == site && entry.period == period);
            let existing_financials = state.institutions.workforce.employer(employer)
                .ok_or(CommerceTickError::BusinessEmployerBindingInvalid)?.clone();
            let opening_reserve = u64::try_from(cash_flow.opening_cash_minor.max(0))
                .map_err(|_| CommerceTickError::BusinessCashFlow(sre_economy::BusinessCashFlowError::ArithmeticOverflow))?
                .checked_add(cash_flow.capital_injections_minor)
                .ok_or(CommerceTickError::BusinessCashFlow(sre_economy::BusinessCashFlowError::ArithmeticOverflow))?;
            let opening_deficit = cash_flow.opening_cash_minor.unsigned_abs()
                .checked_sub(cash_flow.opening_cash_minor.max(0) as u64)
                .ok_or(CommerceTickError::BusinessCashFlow(sre_economy::BusinessCashFlowError::ArithmeticOverflow))?;
            let (period_inflows, mut operating_costs) = if has_period_entries {
                let costs = cash_flow.supplier_payments_minor
                    .checked_add(cash_flow.production_costs_minor)
                    .and_then(|value| value.checked_add(cash_flow.payroll_minor))
                    .and_then(|value| value.checked_add(cash_flow.owner_withdrawals_minor))
                    .ok_or(CommerceTickError::BusinessCashFlow(sre_economy::BusinessCashFlowError::ArithmeticOverflow))?;
                (cash_flow.sales_revenue_minor, costs)
            } else {
                (existing_financials.revenue_per_period_minor, existing_financials.operating_cost_per_period_minor)
            };
            operating_costs = operating_costs.checked_add(opening_deficit)
                .ok_or(CommerceTickError::BusinessCashFlow(sre_economy::BusinessCashFlowError::ArithmeticOverflow))?;
            state.institutions.workforce.reconcile_financial_position(
                employer, opening_reserve, period_inflows, operating_costs,
            ).map_err(CommerceTickError::Institution)?;
            let (mut workforce_events, mut wellbeing_events) = state.institutions
                .settle_employer_period(
                    employer, period, target_tick.ticks(), first_wellbeing_event_id,
                ).map_err(CommerceTickError::Institution)?;
            let insolvent = state.institutions.workforce.employer(employer)
                .is_some_and(|record| record.status == EmployerStatus::Insolvent);
            let closure = if insolvent {
                let closure = state.economy.close_production_site(
                    site, target_tick.ticks(), "employer_insolvency",
                ).map_err(CommerceTickError::Enterprise)?;
                let layoffs = workforce_events.iter().filter(|event|
                    matches!(event, WorkforceEvent::LaidOff { .. })
                ).count() as u64;
                let closure_wellbeing_id = InstitutionEventId(
                    first_wellbeing_event_id.0.checked_add(layoffs)
                        .ok_or(CommerceTickError::BusinessEmployerBindingInvalid)?
                );
                let (closed_workforce, closed_wellbeing) = state.institutions.close_employer(
                    employer, target_tick.ticks(), closure_wellbeing_id,
                ).map_err(CommerceTickError::Institution)?;
                workforce_events.extend(closed_workforce);
                wellbeing_events.extend(closed_wellbeing);
                Some(closure)
            } else {
                None
            };
            let event = BusinessFinancialSettlementEvent {
                employer, period, cash_flow, workforce_events, wellbeing_events, closure,
            };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 54) | settlement_event_id),
                order: event_order(target_tick, 30, sre_core::EntityId::new(site.0), 0),
                payload: SimulationEvent::BusinessFinancialSettlement(event.clone()),
            });
            committed = Some(event);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful business settlement must publish its event")))
    }

    /// Closes a production business and its explicitly linked employer as one
    /// durable transition. All active employees are laid off and receive the
    /// institution's declared job-loss wellbeing consequences; no future
    /// attendance can be settled against the closed employer.
    pub fn execute_business_closure(
        &mut self,
        target_tick: SimInstant,
        site: ProductionSiteId,
        employer: sre_institutions::EmployerId,
        reason: &str,
        first_wellbeing_event_id: InstitutionEventId,
    ) -> Result<(TickCommit, BusinessClosureEvent), AtomicTickError<CommerceTickError>> {
        if site.0 == 0 || site.0 >= (1_u64 << 58) || reason.trim().is_empty()
            || first_wellbeing_event_id.0 == 0 {
            return Err(AtomicTickError::Stage(CommerceTickError::TransactionIdOutOfRange));
        }
        if self.runtime.state().employer_for_business(site) != Some(employer) {
            return Err(AtomicTickError::Stage(CommerceTickError::BusinessEmployerBindingInvalid));
        }
        let mut committed = None;
        let commit = self.execute_tick(target_tick, |state, events| {
            let closure = state.economy.close_production_site(site, target_tick.ticks(), reason)
                .map_err(CommerceTickError::Enterprise)?;
            let (workforce_events, wellbeing_events) = state.institutions.close_employer(
                employer, target_tick.ticks(), first_wellbeing_event_id,
            ).map_err(CommerceTickError::Institution)?;
            let event = BusinessClosureEvent { closure, workforce_events, wellbeing_events };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 58) | site.0),
                order: event_order(target_tick, 31, sre_core::EntityId::new(site.0), 0),
                payload: SimulationEvent::BusinessClosure(event.clone()),
            });
            committed = Some(event);
            Ok::<_, CommerceTickError>(())
        })?;
        Ok((commit, committed.expect("successful business closure must publish its event")))
    }

    pub fn tick(&self) -> SimInstant { self.runtime.tick() }
    pub fn revision(&self) -> u64 { self.runtime.revision() }
    pub fn journal(&self) -> &EventJournal<SimulationEvent> { self.runtime.journal() }

    /// Stage any cross-system work in deterministic subsystem order. For
    /// example: NPC intent -> travel/presence -> economy -> household/social
    /// consequences -> world actions. The callback receives no published
    /// mutable state, so a late failure rolls back every earlier mutation.
    pub fn execute_tick<X, F>(
        &mut self,
        target_tick: SimInstant,
        stage: F,
    ) -> Result<TickCommit, AtomicTickError<X>>
    where
        F: FnOnce(
            &mut SimulationState,
            &mut Vec<EventRecord<SimulationEvent>>,
        ) -> Result<(), X>,
    {
        self.runtime.execute_tick(target_tick, stage)
    }

    /// Executes population phases with an explicit, immutable input bundle.
    pub fn execute_population_tick(
        &mut self,
        target_tick: SimInstant,
        cadence: &LodCadence,
        travel_budgets: &BTreeMap<NpcId, u64>,
        closed_edges: &BTreeSet<RouteEdgeId>,
    ) -> Result<(TickCommit, PopulationTickEvent), AtomicTickError<PopulationError>> {
        self.execute_population_tick_internal(target_tick, cadence, travel_budgets, closed_edges, PopulationTickOptions::empty())
    }

    pub fn execute_population_tick_with_households(
        &mut self,
        target_tick: SimInstant,
        cadence: &LodCadence,
        travel_budgets: &BTreeMap<NpcId, u64>,
        closed_edges: &BTreeSet<RouteEdgeId>,
        options: PopulationTickOptions<'_>,
    ) -> Result<(TickCommit, PopulationTickEvent), AtomicTickError<PopulationError>> {
        self.execute_population_tick_internal(target_tick, cadence, travel_budgets, closed_edges, options)
    }

    /// Compatibility entry point for callers migrating from routine-driven ticks.
    /// Routine windows are not executed automatically; they are not scheduled jobs.
    pub fn execute_population_tick_with_routines(
        &mut self,
        target_tick: SimInstant,
        cadence: &LodCadence,
        travel_budgets: &BTreeMap<NpcId, u64>,
        closed_edges: &BTreeSet<RouteEdgeId>,
        options: PopulationTickOptions<'_>,
    ) -> Result<(TickCommit, PopulationTickEvent), AtomicTickError<PopulationError>> {
        self.execute_population_tick_internal(target_tick, cadence, travel_budgets, closed_edges, options)
    }

    fn execute_population_tick_internal(
        &mut self,
        target_tick: SimInstant,
        cadence: &LodCadence,
        travel_budgets: &BTreeMap<NpcId, u64>,
        closed_edges: &BTreeSet<RouteEdgeId>,
        options: PopulationTickOptions<'_>,
    ) -> Result<(TickCommit, PopulationTickEvent), AtomicTickError<PopulationError>> {
        if options.settlement_ids.is_empty() != options.settlement_transaction.is_none() {
            return Err(AtomicTickError::Stage(PopulationError::InvalidSettlementBatch));
        }
        let tick = target_tick.ticks();
        if tick >= (1_u64 << 63) {
            return Err(AtomicTickError::Stage(PopulationError::TickOutOfRange));
        }
        let mut committed_event = None;
        let commit = self.runtime.execute_tick(target_tick, |state, events| {
            let schedule = state.population.schedule(target_tick, cadence)?;
            let mut effective_travel_budgets = travel_budgets.clone();
            let effective_closed_edges = closed_edges.clone();
            let mut feedback_owners = BTreeSet::new();
            for feedback in options.host_travel_feedback {
                if !feedback_owners.insert(feedback.owner) {
                    return Err(PopulationError::DuplicateHostTravelFeedback(feedback.owner));
                }
                let journey = state.population.travel.journeys()
                    .find(|journey| journey.owner == feedback.owner && journey.id == feedback.journey_id)
                    .ok_or(PopulationError::InvalidHostTravelFeedback(feedback.owner))?;
                if journey.edge_index != feedback.edge_index {
                    return Err(PopulationError::InvalidHostTravelFeedback(feedback.owner));
                }
                let edge = journey.edges.get(feedback.edge_index)
                    .ok_or(PopulationError::InvalidHostTravelFeedback(feedback.owner))?;
                let current_progress = journey.edge_progress;
                let remaining = edge.cost_units.saturating_sub(current_progress);
                let budget = match feedback.navigation {
                    HostNavigationState::Moving => {
                        if feedback.edge_progress_units < current_progress
                            || feedback.edge_progress_units > edge.cost_units
                        {
                            return Err(PopulationError::InvalidHostTravelFeedback(feedback.owner));
                        }
                        feedback.edge_progress_units - current_progress
                    }
                    HostNavigationState::Arrived => {
                        if feedback.edge_progress_units != edge.cost_units {
                            return Err(PopulationError::InvalidHostTravelFeedback(feedback.owner));
                        }
                        remaining
                    }
                    HostNavigationState::Blocked | HostNavigationState::Cancelled | HostNavigationState::Idle => {
                        if feedback.edge_progress_units != current_progress {
                            return Err(PopulationError::InvalidHostTravelFeedback(feedback.owner));
                        }
                        0
                    },
                };
                effective_travel_budgets.insert(feedback.owner, budget);
            }
            let (travel, presence) = state.population.advance_travel_and_presence(
                target_tick, &effective_travel_budgets, &effective_closed_edges,
            )?;
            if options.object_interaction_radius_mm == 0
                || options.object_interaction_progress_per_tick_milli == 0
                || options.object_interaction_progress_per_tick_milli > 1_000
            {
                return Err(PopulationError::InvalidObjectInteractionPolicy);
            }
            // Host transforms are sampled from real actors and fed into this
            // transaction. Arrival, range validation, progress and completion
            // therefore advance only from physical feedback plus sim time.
            for owner in schedule.owners_due(PopulationSubsystem::Decisions) {
                let Some(position) = options.object_positions.and_then(|positions| positions.get(owner)).copied() else {
                    continue;
                };
                let radius_squared = u128::from(options.object_interaction_radius_mm)
                    .saturating_mul(u128::from(options.object_interaction_radius_mm));
                // Occupancy ends only when the host reports that the real
                // actor has physically left the occupied object's radius.
                // Missing transforms preserve occupancy; elapsed time never
                // releases chairs or workstations.
                let occupied_position = state.population.objects.iter().find_map(|object| {
                    matches!(
                        object.interaction,
                        ObjectInteractionState::Occupied { npc, .. } if npc == *owner
                    ).then_some(object.position)
                });
                if occupied_position.is_some_and(|occupied| position.distance_squared_mm(occupied) > radius_squared) {
                    state.population.vacate_object(*owner, target_tick)?;
                }
                let has_reservation = state.population.objects.reservation_for(*owner).is_some();
                let approaching = state.population.activities.active(*owner)
                    .is_some_and(|activity| activity.status == sre_population::ActivityStatus::Approaching);
                if has_reservation && approaching {
                    match state.population.start_reserved_object_interaction(
                        *owner, position, options.object_interaction_radius_mm, target_tick,
                    ) {
                        Ok(_) | Err(PopulationError::Object(ObjectError::NotInRange(_))) => {},
                        Err(error) => return Err(error),
                    }
                }
                let Some((progress_milli, last_progress_tick)) =
                    state.population.objects.interaction_progress(*owner)
                else {
                    continue;
                };
                let Some(reservation) = state.population.objects.reservation_for(*owner) else {
                    continue;
                };
                let Some(object) = state.population.objects.get(reservation.object) else {
                    continue;
                };
                if position.distance_squared_mm(object.position) > radius_squared {
                    state.population.interrupt_object_interaction(
                        *owner, target_tick, "NPC left the physical interaction range",
                    )?;
                    continue;
                }
                let elapsed_ticks = target_tick.ticks().saturating_sub(last_progress_tick.ticks());
                if elapsed_ticks == 0 {
                    continue;
                }
                let increment = u64::from(options.object_interaction_progress_per_tick_milli)
                    .saturating_mul(elapsed_ticks);
                let next_progress = (u64::from(progress_milli).saturating_add(increment))
                    .min(1_000) as u16;
                state.population.advance_object_interaction(*owner, target_tick, next_progress)?;
                if next_progress == 1_000 {
                    if let Some(catalog) = options.action_catalog {
                        state.population.complete_object_interaction_with_catalog(*owner, target_tick, catalog)?;
                    } else {
                        state.population.complete_object_interaction(*owner, target_tick)?;
                    }
                }
            }
            let mut goal_choices = Vec::new();
            for owner in schedule.owners_due(PopulationSubsystem::Decisions) {
                // A persisted shopping intention settles only after the exact
                // selected service point was inspected and host presence confirms
                // the NPC is still at that shop. No timer or simulated arrival.
                let shopping_plan = state.population.npcs.get(owner).and_then(|record| {
                    record.goals.iter()
                        .filter(|goal| goal.status == GoalStatus::Active)
                        .find_map(|goal| state.economy.shopping_plan_for_goal(owner.0, goal.id.0)
                            .cloned().map(|plan| (goal.id, goal.created_tick, plan)))
                });
                if let Some((goal_id, goal_created_tick, plan)) = shopping_plan {
                    let object_id = WorldObjectId(plan.world_object_id);
                    let object = state.population.objects.get(object_id)
                        .ok_or(ObjectError::UnknownObject(object_id))?;
                    if object.kind != WorldObjectKind::ServicePoint
                        || object.location.0 != plan.location_id
                        || !object.capabilities.contains(&InteractionCapability::Inspect)
                    {
                        return Err(PopulationError::InvalidShoppingShopfront);
                    }
                    let physically_present = state.population.presence.get(*owner).is_some_and(|presence| {
                        presence.status == PresenceStatus::AtLocation
                            && presence.location.0 == plan.location_id
                            && presence.updated_tick <= target_tick
                    });
                    let inspected = state.population.objects.events(*owner).any(|event| {
                        event.object == object_id
                            && event.capability == InteractionCapability::Inspect
                            && event.kind == sre_population::ObjectEventKind::Completed
                            && event.tick > goal_created_tick
                            && event.tick <= target_tick
                    });
                    if physically_present && inspected {
                        let transaction_id = state.economy.allocate_autonomous_purchase_transaction()?;
                        let receipt = if let Some(household) = state.economy.household_registry()
                            .household_for(sre_economy::HouseholdPersonId(owner.0)).cloned()
                        {
                            state.economy.purchase_for_household(HouseholdPurchaseRequest {
                                transaction: transaction_id,
                                person: sre_economy::HouseholdPersonId(owner.0),
                                shopfront: plan.shopfront,
                                listing: plan.listing,
                                units: plan.units,
                                category: plan.category.clone(),
                                period: household.current_period,
                            })?
                        } else {
                            state.economy.purchase_at_shopfront(
                                transaction_id, owner.0, plan.shopfront, plan.listing, plan.units,
                            )?
                        };
                        record_sale_cash_flow(state, plan.listing, target_tick.ticks(), transaction_id.0, transaction_id)?;
                        state.economy.complete_shopping_goal(owner.0, goal_id.0, transaction_id)?;
                        state.population.npcs.get_mut(owner)
                            .ok_or(PopulationError::RosterMismatch)?
                            .goals.update_progress(goal_id, 1_000, None)?;
                        let quantity = u32::try_from(receipt.units)
                            .map_err(|_| PopulationError::InventoryQuantityOverflow)?;
                        state.population.actions.deliver_inventory(
                            *owner, transaction_id.0, plan.listing.0, quantity,
                        )?;
                        let transaction = state.economy.ledger.transaction(transaction_id)
                            .ok_or(PopulationError::Commerce(sre_economy::CommerceError::ConflictingShoppingIntent))?
                            .clone();
                        let sale = CommerceSaleEvent { receipt, transaction };
                        let delivery = CommerceInventoryDeliveryEvent {
                            npc: *owner, listing: plan.listing, quantity, transaction: transaction_id,
                        };
                        events.push(EventRecord {
                            id: sre_core::EventId::new((1_u64 << 62) | transaction_id.0),
                            order: event_order(target_tick, 20, sre_core::EntityId::new(owner.0), 0),
                            payload: SimulationEvent::CommerceSale(sale),
                        });
                        events.push(EventRecord {
                            id: sre_core::EventId::new((1_u64 << 60) | transaction_id.0),
                            order: event_order(target_tick, 21, sre_core::EntityId::new(owner.0), 0),
                            payload: SimulationEvent::CommerceInventoryDelivery(delivery),
                        });
                    }
                }
                // A completed Sit/Work interaction may leave the NPC physically
                // occupying its object. Do not start another goal until host
                // movement or an explicit vacate event ends that occupancy.
                let physically_occupied = state.population.objects.iter().any(|object| matches!(
                    object.interaction,
                    ObjectInteractionState::Occupied { npc, .. } if npc == *owner
                ));
                if physically_occupied {
                    continue;
                }
                // Promote only explicitly configured, initialized need pressure
                // into ordinary goals. The threshold and category are catalog
                // policy; no default need levels or clock-triggered jobs exist.
                if let Some(catalog) = options.action_catalog {
                    let action_state = state.population.actions.state(*owner);
                    let needs = action_state.map(|action| action.needs.clone()).unwrap_or_default();
                    let inventory = action_state.map(|action| action.inventory.clone()).unwrap_or_default();
                    for (category, binding) in catalog.need_goal_bindings() {
                        let Some(level) = needs.get(&binding.need).copied() else { continue; };
                        // Do not create another shopping goal while the NPC
                        // already holds the configured quantity. A separately
                        // configured consumption goal can now use that inventory.
                        if catalog.shopping_profile(category).is_some_and(|profile| {
                            profile.acceptable_goods.iter().any(|good| {
                                u64::from(inventory.get(&good.0).copied().unwrap_or(0))
                                    >= profile.desired_units
                            })
                        }) {
                            continue;
                        }
                        if level < binding.threshold_milli { continue; }
                        let Some(npc) = state.population.npcs.get_mut(owner) else { continue; };
                        let already_active = npc.goals.iter().any(|goal| {
                            goal.category == category && goal.status == GoalStatus::Active
                        });
                        if already_active { continue; }
                        let next_id = npc.goals.iter().map(|goal| goal.id.0).max().unwrap_or(0)
                            .checked_add(1).ok_or(PopulationError::GoalIdExhausted(*owner))?;
                        let urgency_scaled = u64::from(binding.priority_milli)
                            .saturating_mul(u64::from(level)) / 1_000;
                        let priority_milli = u32::try_from(urgency_scaled.max(1))
                            .map_err(|_| PopulationError::InvalidGoalScale)?;
                        npc.goals.add(NpcGoal {
                            id: GoalId(next_id), owner: *owner, category: category.to_owned(),
                            priority_milli, created_tick: target_tick, review_tick: target_tick,
                            deadline_tick: None, progress_milli: 0, confidence_milli: 1_000,
                            dependencies: Vec::new(), related_entities: Vec::new(),
                            status: GoalStatus::Active,
                        })?;
                    }
                }
                let choice_and_category = if let Some(npc) = state.population.npcs.get(owner) {
                    if let Some(choice) = npc.goals.choose(*owner, target_tick)? {
                        let category = npc.goals.get(choice.goal_id)
                            .ok_or(PopulationError::UnknownGoal(choice.goal_id))?.category.clone();
                        Some((choice, category))
                    } else { None }
                } else { None };
                if let Some((choice, category)) = choice_and_category {
                    if let Some(catalog) = options.action_catalog {
                        if let Some(mut profile) = catalog.shopping_profile(&category).cloned() {
                            // Goods are alternatives, not additive substitutes.
                            // Use the largest configured-good quantity already
                            // held, and shop only for the remaining deficit.
                            let held_units = profile.acceptable_goods.iter()
                                .map(|good| u64::from(
                                    state.population.actions.state(*owner)
                                        .and_then(|action| action.inventory.get(&good.0).copied())
                                        .unwrap_or(0)
                                ))
                                .max().unwrap_or(0);
                            profile.desired_units = profile.desired_units.saturating_sub(held_units);
                            if profile.desired_units > 0 {
                                if let Some(plan) = state.economy.plan_shopping_for_goal(
                                    owner.0, choice.goal_id.0, &profile,
                                )? {
                                    let object_id = WorldObjectId(plan.world_object_id);
                                    let object = state.population.objects.get(object_id)
                                        .ok_or(ObjectError::UnknownObject(object_id))?;
                                    if object.kind != WorldObjectKind::ServicePoint
                                        || object.location.0 != plan.location_id
                                        || !object.capabilities.contains(&InteractionCapability::Inspect)
                                    {
                                        return Err(PopulationError::InvalidShoppingShopfront);
                                    }
                                    let goal_created_tick = state.population.npcs.get(owner)
                                        .and_then(|npc| npc.goals.get(choice.goal_id))
                                        .map(|goal| goal.created_tick)
                                        .ok_or(PopulationError::UnknownGoal(choice.goal_id))?;
                                    let inspection_completed = state.population.objects.events(*owner).any(|event| {
                                        event.object == object_id
                                            && event.capability == InteractionCapability::Inspect
                                            && event.kind == sre_population::ObjectEventKind::Completed
                                            && event.tick > goal_created_tick
                                    });
                                    if !inspection_completed && state.population.activities.active(*owner).is_none() {
                                        match state.population.identify_specific_object_and_approach(
                                            *owner, object_id, InteractionCapability::Inspect,
                                            ActivityPurpose::Goal(choice.goal_id), target_tick,
                                        ) {
                                            Ok(_) => {},
                                            Err(PopulationError::Object(ObjectError::NoLongerUsable(_)))
                                                | Err(PopulationError::Object(ObjectError::ReservationLost(_))) => {},
                                            Err(error) => return Err(error),
                                        }
                                    }
                                }
                            } else if state.population.activities.active(*owner).is_none() {
                                // Once the required good is in inventory, the
                                // need goal switches to its configured action
                                // plan. Need satisfaction is bound to the
                                // matching inventory debit at action completion.
                                let can_plan = state.population.actions.state(*owner)
                                    .is_some_and(|action| action.active.is_none() && action.plan.is_none());
                                if can_plan {
                                    if let Some(targets) = catalog.target_for_goal(&category) {
                                        match state.population.plan_npc_actions(
                                            *owner, choice.goal_id, targets, target_tick, catalog, 256,
                                        ) {
                                            Ok(_) => {},
                                            Err(PopulationError::Action(sre_population::ActionError::NoPlan { .. })) => {},
                                            Err(error) => return Err(error),
                                        }
                                    }
                                }
                            }
                        } else {
                            let object_capability = catalog.object_target_for_goal(&category);
                            if let (Some(_), Some(positions)) = (object_capability, options.object_positions) {
                                if let Some(position) = positions.get(owner).copied() {
                                    if state.population.activities.active(*owner).is_none() {
                                        match state.population.identify_object_for_active_goal(*owner, choice.goal_id, position, target_tick, catalog) {
                                            Ok(_) => {},
                                            Err(PopulationError::Object(ObjectError::NoUsableObject(_))) => {},
                                            Err(error) => return Err(error),
                                        }
                                    }
                                }
                            } else if object_capability.is_none() {
                                let can_plan = state.population.actions.state(*owner)
                                    .is_some_and(|action| action.active.is_none() && action.plan.is_none());
                                if can_plan {
                                    if let Some(targets) = catalog.target_for_goal(&category) {
                                        match state.population.plan_npc_actions(*owner, choice.goal_id, targets, target_tick, catalog, 256) {
                                            Ok(_) => {},
                                            Err(PopulationError::Action(sre_population::ActionError::NoPlan { .. })) => {},
                                            Err(error) => return Err(error),
                                        }
                                    }
                                }
                            }
                        }
                    }
                    goal_choices.push((*owner, choice));
                }
            }
            let action_events = if let Some(catalog) = options.action_catalog {
                let action_owners = schedule.owners_due(PopulationSubsystem::Actions).iter()
                    .filter(|owner| !state.population.objects.iter().any(|object| matches!(
                        object.interaction,
                        ObjectInteractionState::Occupied { npc, .. } if npc == **owner
                    )))
                    .copied().collect();
                state.population.advance_npc_actions(target_tick, &action_owners, catalog)?
            } else { Vec::new() };
            let object_events = schedule.owners_due(PopulationSubsystem::Decisions).iter()
                .flat_map(|owner| state.population.objects.events(*owner).filter(|event| event.tick == target_tick).cloned())
                .collect();
            let social_owners = schedule.owners_due(PopulationSubsystem::Social).iter().copied().collect();
            let social_trust_updates = state.population.apply_social_interactions(target_tick, &social_owners, options.social_interactions)?;
            // Routine definitions are intent/preferences only. They never
            // dispatch actions or create time-triggered world outcomes.
            let routine_executions = Vec::new();
            let mut settled_obligation_ids = Vec::new();
            if let Some(transaction_id) = options.settlement_transaction {
                let outcome: ApplyOutcome = state.population.households.settle_many(
                    &mut state.economy.ledger, options.settlement_ids, target_tick, transaction_id,
                )?;
                let _ = outcome;
                settled_obligation_ids.extend_from_slice(options.settlement_ids);
                settled_obligation_ids.sort_unstable();
            }
            let payload = PopulationTickEvent {
                tick: target_tick, schedule, travel, presence, goal_choices,
                settled_obligation_ids, household_transaction: options.settlement_transaction, routine_executions,
                social_trust_updates, action_events, object_events,
            };
            events.push(EventRecord {
                id: sre_core::EventId::new((1_u64 << 63) | tick),
                order: event_order(target_tick, 30, sre_core::EntityId::new(0), 0),
                payload: SimulationEvent::PopulationTick(Box::new(payload.clone())),
            });
            committed_event = Some(payload);
            Ok::<_, PopulationError>(())
        })?;
        Ok((commit, committed_event.expect("successful population stage must produce its event")))
    }

    /// Builds a single persistence object containing the state, config
    /// revision, full event journal, and replay boundary for crash-safe save.
    pub fn checkpoint(
        &self,
    ) -> Result<TickCheckpoint<SimulationState, SimulationEvent>, CheckpointError> {
        TickCheckpoint::new(
            self.runtime.tick(),
            self.runtime.revision(),
            self.runtime.state().clone(),
            self.runtime.journal().clone(),
            self.runtime.replay_cursor(),
        )
    }
}

#[derive(Debug, Eq, PartialEq, Error)]
pub enum CommerceTickError {
    #[error("commerce transaction ID exceeds the journal event ID range")]
    TransactionIdOutOfRange,
    #[error("commerce transaction has already been committed to the simulation journal")]
    AlreadySettled,
    #[error("commerce restock has already been committed to the simulation journal")]
    AlreadyRestocked,
    #[error("commerce ledger transaction was not produced")]
    MissingLedgerTransaction,
    #[error("registered shopfront world object is missing")]
    ShopfrontObjectMissing,
    #[error("shopfront registration does not match a usable inspection service point")]
    ShopfrontObjectMismatch,
    #[error("NPC is not physically present at the shopfront")]
    CustomerNotAtShop,
    #[error("NPC has not completed an inspection of this shopfront")]
    ShopNotInspected,
    #[error("payroll event or transaction ID exceeds the journal event ID range")]
    PayrollTransactionIdOutOfRange,
    #[error("attendance event has already been paid")]
    AttendanceAlreadyPaid,
    #[error(transparent)]
    Institution(#[from] InstitutionError),
    #[error(transparent)]
    Payroll(#[from] sre_economy::PayrollError),
    #[error("production site and employer must have one explicit, unique binding")]
    BusinessEmployerBindingInvalid,
    #[error("purchased quantity exceeds the NPC inventory quantity range")]
    InventoryDeliveryQuantityOverflow,
    #[error("purchased goods could not be committed to NPC inventory")]
    InventoryDeliveryFailed,
    #[error(transparent)]
    Household(#[from] HouseholdError),
    #[error(transparent)]
    Commerce(#[from] CommerceError),
    #[error(transparent)]
    Enterprise(#[from] EnterpriseError),
    #[error(transparent)]
    BusinessCashFlow(#[from] sre_economy::BusinessCashFlowError),
    #[error(transparent)]
    SpatialStreaming(#[from] sre_streaming::StreamingError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum SimulationRestoreError {
    #[error(transparent)]
    Checkpoint(#[from] CheckpointError),
    #[error(transparent)]
    Runtime(#[from] RuntimeRestoreError),
    #[error("checkpoint replay cursor {cursor} does not match journal length {journal_len}")]
    CheckpointHasUnappliedEvents { cursor: usize, journal_len: usize },
}

/// Helper to construct canonical event ordering for a subsystem's phase.
/// The caller still owns stable source IDs and per-source sequence allocation.
pub fn event_order(tick: SimInstant, phase: u16, source: sre_core::EntityId, sequence: u32) -> EventOrder {
    EventOrder { tick, phase, source, sequence }

}

#[cfg(test)]
mod tests {
    use super::*;
    use sre_institutions::{InstitutionEventId, PressureEvent, PressureSource};
    use sre_core::{EntityId, EventId};
    use sre_economy::{AccountId, ApplyOutcome, CommerceNeedProfile, CurrencyCode, LedgerAccount, Money, TransactionId};
    use sre_world::{PetCompanion, PetMode};
    use sre_population::{ActionCatalog, ActionDefinition, ActionId, ActivityKind, ConsumptionEffect, InventoryEffect, InventoryEffectKind, GoalBook, GoalId, GoalStatus, NeedEffect, NeedGoalBinding, NeedKind, HostNavigationState, HostTravelFeedback, HouseholdId, HouseholdObligation, InteractionCapability, JourneyStatus, LifeStage, LocationId, NpcGoal, NpcRecord, NpcPresence, ObjectAvailability, ObjectOwnership, ObjectInteractionState, WorldObject, WorldObjectId, WorldObjectKind, WorldPosition, ObligationStatus, PopulationTier, PresenceStatus, ResourceId, RouteEdge, RouteEdgeId, RoutineDefinition, RoutineDisruption, RoutineDisruptionKind, SocialInteraction, TrustDirection, TravelJourney, TravelPurpose};
    use std::collections::{BTreeMap, BTreeSet};

    fn money(amount: i64) -> Money {
        Money::new(amount, CurrencyCode::new("USD").unwrap()).unwrap()
    }

    fn funded_state() -> SimulationState {
        let mut state = SimulationState::new(GameplayConfig::default(), 4);
        state.economy.ledger.create_account(LedgerAccount {
            id: AccountId(1), currency: CurrencyCode::new("USD").unwrap(),
            debit_balance: 10_000, allow_overdraft: false,
        }).unwrap();
        state.economy.ledger.create_account(LedgerAccount {
            id: AccountId(2), currency: CurrencyCode::new("USD").unwrap(),
            debit_balance: 0, allow_overdraft: true,
        }).unwrap();
        state.world.pets.insert(7, PetCompanion {
            pet_id: 7, owner_id: 9, mode: PetMode::Following,
            hunger_permille: 900, energy_permille: 800, last_advanced_tick: 0,
        });
        state
    }

    #[test]
    fn commerce_purchase_commits_ledger_stock_and_receipt_to_one_tick() {
        let mut state = funded_state();
        state.economy.commerce.register_listing(sre_economy::CommerceListing {
            id: sre_economy::GoodId(1), seller: 1, seller_account: AccountId(1),
            name: "Water".into(), currency: CurrencyCode::new("USD").unwrap(),
            base_unit_price_minor: 100, available_units: 10, max_elasticity_bps: 1_000,
            fulfilled_demand_units: 0,
        }).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let request = PurchaseRequest {
            transaction: TransactionId(901), buyer: 2, buyer_account: AccountId(2),
            listing: sre_economy::GoodId(1), units: 2,
        };
        let (commit, sale) = runtime.execute_commerce_purchase(SimInstant::from_ticks(1), request).unwrap();
        assert_eq!(commit.appended_events, 1);
        assert_eq!(sale.receipt.total_minor, 200);
        assert_eq!(sale.receipt.remaining_units, 8);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(1)).unwrap().debit_balance, 10_200);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(2)).unwrap().debit_balance, -200);
        assert_eq!(runtime.journal().records().len(), 1);
        assert!(matches!(
            &runtime.journal().records()[0].payload,
            SimulationEvent::CommerceSale(event) if event == &sale
        ));
        let before = runtime.state().clone();
        assert_eq!(
            runtime.execute_commerce_purchase(SimInstant::from_ticks(2), request),
            Err(AtomicTickError::Stage(CommerceTickError::AlreadySettled))
        );
        assert_eq!(runtime.state(), &before);
        assert_eq!(runtime.tick(), SimInstant::from_ticks(1));
    }

    #[test]
    fn commerce_restock_is_journaled_and_cannot_duplicate_supply() {
        let mut state = funded_state();
        state.economy.commerce.register_listing(sre_economy::CommerceListing {
            id: sre_economy::GoodId(2), seller: 1, seller_account: AccountId(1),
            name: "Bread".into(), currency: CurrencyCode::new("USD").unwrap(),
            base_unit_price_minor: 100, available_units: 3, max_elasticity_bps: 1_000,
            fulfilled_demand_units: 0,
        }).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let request = RestockRequest { event: TransactionId(902), listing: sre_economy::GoodId(2), units: 7 };
        let (commit, event) = runtime.execute_commerce_restock(SimInstant::from_ticks(1), request).unwrap();
        assert_eq!(commit.appended_events, 1);
        assert_eq!(event.receipt.remaining_units, 10);
        assert_eq!(runtime.state().economy.commerce.listing(sre_economy::GoodId(2)).unwrap().available_units, 10);
        assert!(matches!(
            &runtime.journal().records()[0].payload,
            SimulationEvent::CommerceRestock(restock) if restock == &event
        ));
        let before = runtime.state().clone();
        assert_eq!(
            runtime.execute_commerce_restock(SimInstant::from_ticks(2), request),
            Err(AtomicTickError::Stage(CommerceTickError::AlreadyRestocked))
        );
        assert_eq!(runtime.state(), &before);
        assert_eq!(runtime.tick(), SimInstant::from_ticks(1));
    }

    #[test]
    fn npc_can_only_buy_after_physically_inspecting_a_registered_shop() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(7), NpcRecord {
            id: NpcId(7), household: HouseholdId(7), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(7), status: PresenceStatus::AtLocation, location: LocationId(20),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::from_ticks(1),
        }).unwrap();
        let shop_position = WorldPosition { x_mm: 500, y_mm: 0, z_mm: 0 };
        state.population.objects.register(WorldObject {
            id: WorldObjectId(100), kind: WorldObjectKind::ServicePoint, name: "Corner Shop".into(),
            location: LocationId(20), position: shop_position, ownership: ObjectOwnership::default(),
            availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Inspect]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        state.economy.commerce.register_listing(sre_economy::CommerceListing {
            id: GoodId(5), seller: 1, seller_account: AccountId(1), name: "Drinking Water".into(),
            currency: CurrencyCode::new("USD").unwrap(), base_unit_price_minor: 100,
            available_units: 5, max_elasticity_bps: 500, fulfilled_demand_units: 0,
        }).unwrap();
        state.economy.register_customer_wallet(7, AccountId(2)).unwrap();
        state.economy.register_shopfront(sre_economy::CommerceShopfront {
            id: 10, world_object_id: 100, location_id: 20,
            listings: BTreeSet::from([GoodId(5)]),
        }).unwrap();

        state.population.identify_and_approach_object(
            NpcId(7), shop_position, InteractionCapability::Inspect,
            sre_population::ActivityPurpose::Personal("inspect shop stock".into()),
            SimInstant::from_ticks(1),
        ).unwrap();
        state.population.start_reserved_object_interaction(
            NpcId(7), shop_position, 1_000, SimInstant::from_ticks(1),
        ).unwrap();
        state.population.advance_object_interaction(
            NpcId(7), SimInstant::from_ticks(2), 1_000,
        ).unwrap();
        state.population.complete_object_interaction(NpcId(7), SimInstant::from_ticks(2)).unwrap();
        state.population.presence.place(NpcPresence {
            owner: NpcId(7), status: PresenceStatus::AtLocation, location: LocationId(20),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::from_ticks(2),
        }).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::from_ticks(2));
        let (commit, sale) = runtime.execute_npc_shop_purchase(
            SimInstant::from_ticks(3), NpcId(7), 10, GoodId(5), 2, TransactionId(903),
        ).unwrap();
        assert_eq!(commit.appended_events, 1);
        assert_eq!(sale.receipt.buyer, 7);
        assert_eq!(sale.receipt.total_minor, 200);
        assert_eq!(sale.receipt.remaining_units, 3);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(2)).unwrap().debit_balance, -200);
        assert!(matches!(
            &runtime.journal().records()[0].payload,
            SimulationEvent::CommerceSale(event) if event == &sale
        ));
    }

    #[test]
    fn npc_shop_purchase_delivers_goods_to_inventory_in_the_same_tick() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(7), NpcRecord {
            id: NpcId(7), household: HouseholdId(7), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        let shop_position = WorldPosition { x_mm: 500, y_mm: 0, z_mm: 0 };
        state.population.objects.register(WorldObject {
            id: WorldObjectId(100), kind: WorldObjectKind::ServicePoint, name: "Corner Shop".into(),
            location: LocationId(20), position: shop_position, ownership: ObjectOwnership::default(),
            availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Inspect]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        state.economy.commerce.register_listing(sre_economy::CommerceListing {
            id: GoodId(5), seller: 1, seller_account: AccountId(1), name: "Drinking Water".into(),
            currency: CurrencyCode::new("USD").unwrap(), base_unit_price_minor: 100,
            available_units: 5, max_elasticity_bps: 500, fulfilled_demand_units: 0,
        }).unwrap();
        state.economy.register_customer_wallet(7, AccountId(2)).unwrap();
        state.economy.register_shopfront(sre_economy::CommerceShopfront {
            id: 10, world_object_id: 100, location_id: 20,
            listings: BTreeSet::from([GoodId(5)]),
        }).unwrap();
        state.population.identify_and_approach_object(
            NpcId(7), shop_position, InteractionCapability::Inspect,
            sre_population::ActivityPurpose::Personal("inspect shop stock".into()),
            SimInstant::from_ticks(1),
        ).unwrap();
        state.population.start_reserved_object_interaction(
            NpcId(7), shop_position, 1_000, SimInstant::from_ticks(1),
        ).unwrap();
        state.population.advance_object_interaction(
            NpcId(7), SimInstant::from_ticks(2), 1_000,
        ).unwrap();
        state.population.complete_object_interaction(NpcId(7), SimInstant::from_ticks(2)).unwrap();
        state.population.presence.place(NpcPresence {
            owner: NpcId(7), status: PresenceStatus::AtLocation, location: LocationId(20),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::from_ticks(2),
        }).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::from_ticks(2));
        let (commit, sale, delivery) = runtime.execute_npc_shop_purchase_and_deliver(
            SimInstant::from_ticks(3), NpcId(7), 10, GoodId(5), 2, TransactionId(904),
        ).unwrap();
        assert_eq!(commit.appended_events, 2);
        assert_eq!(sale.receipt.total_minor, 200);
        assert_eq!(delivery.quantity, 2);
        assert_eq!(runtime.state().population.actions.state(NpcId(7)).unwrap()
            .inventory.get(&5), Some(&2));
        assert_eq!(runtime.journal().records().len(), 2);
        assert!(matches!(
            &runtime.journal().records()[1].payload,
            SimulationEvent::CommerceInventoryDelivery(event) if event == &delivery
        ));
    }

    #[test]
    fn shift_clock_out_pays_only_host_confirmed_attendance_atomically() {
        let mut state = SimulationState::new(GameplayConfig::default(), 1);
        let currency = CurrencyCode::new("NGN").unwrap();
        state.economy.ledger.create_account(sre_economy::LedgerAccount {
            id: AccountId(1), currency: currency.clone(),
            debit_balance: 1_000_000, allow_overdraft: false,
        }).unwrap();
        state.economy.ledger.create_account(sre_economy::LedgerAccount {
            id: AccountId(2), currency, debit_balance: 0, allow_overdraft: false,
        }).unwrap();
        state.economy.register_employee_wallet(7, AccountId(2)).unwrap();
        state.economy.register_employer_account(1, AccountId(1)).unwrap();
        let role = sre_institutions::JobRole {
            id: sre_institutions::RoleId(10),
            title: "Operator".into(),
            department: "Production".into(),
            funded_positions: 1,
            active_positions: 0,
            hourly_wage_minor: 250_000,
            standard_weekly_minutes: 2_400,
        };
        state.institutions.workforce.register_employer(sre_institutions::Employer {
            id: sre_institutions::EmployerId(1),
            name: "Factory".into(),
            status: sre_institutions::EmployerStatus::Operating,
            roles: BTreeMap::from([(role.id, role)]),
            cash_reserve_minor: 1_000_000,
            revenue_per_period_minor: 0,
            operating_cost_per_period_minor: 0,
            last_settled_period: 0,
            last_period_events: Vec::new(),
        }).unwrap();
        state.institutions.workforce.hire(
            sre_institutions::EmployerId(1), PersonId(7),
            sre_institutions::RoleId(10), 1, 2_400,
        ).unwrap();
        state.institutions.workforce.create_shift(sre_institutions::WorkShift {
            id: ShiftId(4), employer: sre_institutions::EmployerId(1),
            role: sre_institutions::RoleId(10), starts_at: 1, ends_at: 100,
            capacity: 1, assigned: BTreeSet::new(), clocked_in: BTreeSet::new(),
        }).unwrap();
        state.institutions.workforce.assign_shift(ShiftId(4), PersonId(7)).unwrap();
        state.institutions.workforce.clock_in(ShiftId(4), PersonId(7), 1).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::from_ticks(1));
        let command = ShiftWageSettlementCommand {
            shift: ShiftId(4), person: PersonId(7), worked_minutes: 60,
            attendance_event_id: InstitutionEventId(500),
            wage_transaction: TransactionId(501), period: 1,
        };
        let (commit, settlement) = runtime.execute_work_shift_clock_out_and_pay(
            SimInstant::from_ticks(2), command,
        ).unwrap();
        assert_eq!(commit.appended_events, 1);
        assert_eq!(settlement.attendance.worked_minutes, 60);
        assert_eq!(settlement.receipt.amount_minor, 250_000);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(1)).unwrap().debit_balance, 750_000);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(2)).unwrap().debit_balance, 250_000);
        assert_eq!(
            runtime.execute_work_shift_clock_out_and_pay(
                SimInstant::from_ticks(3), command,
            ),
            Err(AtomicTickError::Stage(CommerceTickError::AttendanceAlreadyPaid)),
        );
        assert_eq!(runtime.tick(), SimInstant::from_ticks(2));
    }

    #[test]
    fn following_an_npc_exposes_real_acute_distress_signals() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(900), NpcRecord {
            id: NpcId(900), household: HouseholdId(900), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.institutions.wellbeing.apply(PressureEvent {
            id: InstitutionEventId(90), person: PersonId(900), source: PressureSource::ViolenceExposure,
            stress_delta_milli: 900, exhaustion_delta_milli: 950, tick: 12,
        }).unwrap();
        let runtime = SimulationRuntime::new(state, SimInstant::from_ticks(12));
        let followed = runtime.follow_npc_with_institutions(NpcId(900), SimInstant::from_ticks(12), 10).unwrap();
        assert_eq!(followed.population.owner, NpcId(900));
        assert!(followed.wellbeing.acute_distress);
        assert_eq!(followed.wellbeing.attention_disruption_milli, 932);
        assert_eq!(followed.wellbeing.work_reliability_penalty_milli, 935);
    }

    #[test]
    fn economy_and_pet_updates_commit_as_one_tick() {
        let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |state, events| {
            let config = state.config().clone();
            let outcome = state.economy.deposit(
                &config, TransactionId(100), AccountId(1), AccountId(2), money(250),
            ).map_err(|_| "deposit failed")?;
            assert_eq!(outcome, ApplyOutcome::Applied);
            let transaction = state.economy.ledger.transaction(TransactionId(100)).unwrap().clone();
            events.push(EventRecord {
                id: EventId::new(100),
                order: event_order(SimInstant::from_ticks(1), 10, EntityId::new(1), 0),
                payload: SimulationEvent::EconomyTransaction(transaction),
            });

            let pet_event = state.world.pets.get_mut(&7).unwrap()
                .advance(&config, 1)
                .map_err(|_| "pet update failed")?;
            events.push(EventRecord {
                id: EventId::new(101),
                order: event_order(SimInstant::from_ticks(1), 20, EntityId::new(7), 0),
                payload: SimulationEvent::World(WorldEvent::Sandbox(
                    sre_world::SandboxEvent::Pet(pet_event),
                )),
            });
            Ok::<_, &'static str>(())
        }).unwrap();

        assert_eq!(runtime.state().economy.ledger.account(AccountId(1)).unwrap().debit_balance, 9_750);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(2)).unwrap().debit_balance, 250);
        assert_eq!(runtime.state().world.pets[&7].hunger_permille, 899);
        assert_eq!(runtime.journal().records().len(), 2);
        assert_eq!(result.appended_events, 2);
        assert_eq!(runtime.tick(), SimInstant::from_ticks(1));
    }

    #[test]
    fn failure_in_late_social_or_world_stage_rolls_back_economy_and_all_events() {
        let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
        let before = runtime.state().clone();
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |state, events| {
            let config = state.config().clone();
            state.economy.deposit(
                &config, TransactionId(200), AccountId(1), AccountId(2), money(500),
            ).map_err(|_| "deposit failed")?;
            events.push(EventRecord {
                id: EventId::new(200),
                order: event_order(SimInstant::from_ticks(1), 10, EntityId::new(1), 0),
                payload: SimulationEvent::EconomyTransaction(
                    state.economy.ledger.transaction(TransactionId(200)).unwrap().clone(),
                ),
            });
            let pet_event = state.world.pets.get_mut(&7).unwrap()
                .advance(&config, 1)
                .map_err(|_| "pet failure")?;
            events.push(EventRecord {
                id: EventId::new(201),
                order: event_order(SimInstant::from_ticks(1), 20, EntityId::new(7), 0),
                payload: SimulationEvent::World(WorldEvent::Sandbox(
                    sre_world::SandboxEvent::Pet(pet_event),
                )),
            });
            Err::<(), _>("injected downstream household failure")
        });

        assert_eq!(result, Err(AtomicTickError::Stage("injected downstream household failure")));
        assert_eq!(runtime.state(), &before);
        assert!(runtime.journal().records().is_empty());
        assert_eq!(runtime.tick(), SimInstant::ZERO);
        assert_eq!(runtime.revision(), 0);
    }

    #[test]
    fn checkpoint_restores_economy_world_and_replay_boundary_together() {
        let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
        runtime.execute_tick(SimInstant::from_ticks(1), |state, events| {
            let config = state.config().clone();
            state.economy.deposit(
                &config, TransactionId(300), AccountId(1), AccountId(2), money(100),
            ).map_err(|_| "deposit failed")?;
            let transaction = state.economy.ledger.transaction(TransactionId(300)).unwrap().clone();
            events.push(EventRecord {
                id: EventId::new(300),
                order: event_order(SimInstant::from_ticks(1), 10, EntityId::new(1), 0),
                payload: SimulationEvent::EconomyTransaction(transaction),
            });
            Ok::<_, &'static str>(())
        }).unwrap();

        let checkpoint = runtime.checkpoint().unwrap();
        let bytes = postcard::to_allocvec(&checkpoint).unwrap();
        let decoded: TickCheckpoint<SimulationState, SimulationEvent> =
            postcard::from_bytes(&bytes).unwrap();
        let restored = SimulationRuntime::restore(decoded).unwrap();

        assert_eq!(restored.state(), runtime.state());
        assert_eq!(restored.tick(), runtime.tick());
        assert_eq!(restored.revision(), runtime.revision());
        assert_eq!(restored.journal(), runtime.journal());
        assert_eq!(restored.journal().records()[0].id, EventId::new(300));
    }

    #[test]
    fn population_travel_presence_and_lod_commit_atomically_and_checkpoint() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(7), NpcRecord {
            id: NpcId(7), household: HouseholdId(3), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(7), status: PresenceStatus::AtLocation, location: LocationId(10),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.travel.start(TravelJourney {
            id: 77, owner: NpcId(7), origin: LocationId(10), destination: LocationId(30),
            path: vec![LocationId(10), LocationId(20), LocationId(30)],
            edges: vec![
                RouteEdge { id: RouteEdgeId(1), from: LocationId(10), to: LocationId(20), cost_units: 5 },
                RouteEdge { id: RouteEdgeId(2), from: LocationId(20), to: LocationId(30), cost_units: 7 },
            ],
            edge_index: 0, edge_progress: 0, started_tick: SimInstant::ZERO,
            arrived_tick: None, status: JourneyStatus::Travelling,
        }).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let (commit, event) = runtime.execute_population_tick(
            SimInstant::from_ticks(1), &LodCadence::default(),
            &BTreeMap::from([(NpcId(7), 8)]), &BTreeSet::new(),
        ).unwrap();
        assert_eq!(commit.appended_events, 1);
        assert_eq!(event.travel[0].budget_used, 8);
        assert_eq!(event.presence[0].location, LocationId(20));
        assert_eq!(event.presence[0].edge_progress, 3);
        assert_eq!(runtime.journal().records().len(), 1);
        let bytes = postcard::to_allocvec(&runtime.checkpoint().unwrap()).unwrap();
        let restored = SimulationRuntime::restore(postcard::from_bytes(&bytes).unwrap()).unwrap();
        assert_eq!(restored.state(), runtime.state());
        assert_eq!(restored.journal(), runtime.journal());
    }

    #[test]
    fn population_tick_failure_rolls_back_roster_and_travel_changes() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(7), NpcRecord {
            id: NpcId(7), household: HouseholdId(3), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.npcs.insert(NpcId(8), NpcRecord {
            id: NpcId(8), household: HouseholdId(4), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Standard,
            goals: GoalBook::default(),
        });
        state.population.travel.start(TravelJourney {
            id: 78, owner: NpcId(7), origin: LocationId(10), destination: LocationId(20),
            path: vec![LocationId(10), LocationId(20)],
            edges: vec![RouteEdge { id: RouteEdgeId(3), from: LocationId(10), to: LocationId(20), cost_units: 4 }],
            edge_index: 0, edge_progress: 0, started_tick: SimInstant::ZERO,
            arrived_tick: None, status: JourneyStatus::Travelling,
        }).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let before = runtime.state().clone();
        let result = runtime.execute_population_tick(
            SimInstant::from_ticks(1), &LodCadence::default(),
            &BTreeMap::from([(NpcId(7), 2)]), &BTreeSet::new(),
        );
        assert!(matches!(result, Err(AtomicTickError::Stage(PopulationError::MissingInitialPresence(NpcId(8))))));
        assert_eq!(runtime.state(), &before);
        assert!(runtime.journal().records().is_empty());
        assert_eq!(runtime.tick(), SimInstant::ZERO);
    }

    #[test]
    fn routine_windows_do_not_auto_dispatch_scheduled_actions() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(7), NpcRecord {
            id: NpcId(7), household: HouseholdId(3), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(7), status: PresenceStatus::AtLocation, location: LocationId(8),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.routine_plans.add(RoutineDefinition {
            id: 77, owner: NpcId(7), start_minute: 400, end_minute: 600,
            activity: "commute".into(), location: Some(LocationId(8)), priority_milli: 800,
            flexibility_minutes: 5, fallback_activity: Some("remote_work".into()),
            fallback_location: Some(LocationId(9)),
        }).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let disruptions = vec![RoutineDisruption {
            id: 4, owner: NpcId(7), kind: RoutineDisruptionKind::Traffic,
            severity_milli: 900, start_minute: 400, end_minute: 600,
            affected_location: Some(LocationId(8)), delay_minutes: 20,
            alternative_activity: None, alternative_location: None,
        }];
        let (_, event) = runtime.execute_population_tick_with_routines(
            SimInstant::from_ticks(1), &LodCadence::default(), &BTreeMap::new(),
            &BTreeSet::new(), PopulationTickOptions {
                routine_minute: Some(500), routine_disruptions: &disruptions,
                routine_samples: Some(&BTreeMap::from([(77, 100)])), social_interactions: &[],
                settlement_ids: &[], settlement_transaction: None, action_catalog: None, object_positions: None,
                object_interaction_radius_mm: 1_000, object_interaction_progress_per_tick_milli: 250, host_travel_feedback: &[],
            },
        ).unwrap();
        assert!(event.routine_executions.is_empty());
        let checkpoint = runtime.checkpoint().unwrap();
        let restored = SimulationRuntime::restore(checkpoint).unwrap();
        assert_eq!(restored.state().population.routine_executions.iter().count(), 0);
        assert_eq!(restored.journal().records().len(), 1);
    }

    #[test]
    fn social_trust_updates_join_the_same_population_tick_transaction() {
        let mut state = funded_state();
        for id in [7, 8] {
            state.population.npcs.insert(NpcId(id), NpcRecord {
                id: NpcId(id), household: HouseholdId(id), life_stage: LifeStage::Adult,
                birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
                goals: GoalBook::default(),
            });
            state.population.presence.place(NpcPresence {
                owner: NpcId(id), status: PresenceStatus::AtLocation, location: LocationId(8),
                journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
            }).unwrap();
        }
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let interaction = SocialInteraction {
            id: 99, observer: NpcId(7), target: NpcId(8), direction: TrustDirection::Build,
            strength_milli: 800, observed_tick: SimInstant::from_ticks(1), context: "kept_commitment".into(),
        };
        let (_, event) = runtime.execute_population_tick_with_routines(
            SimInstant::from_ticks(1), &LodCadence::default(), &BTreeMap::new(),
            &BTreeSet::new(), PopulationTickOptions {
                routine_minute: Some(700), routine_disruptions: &[],
                routine_samples: Some(&BTreeMap::new()), social_interactions: &[interaction],
                settlement_ids: &[], settlement_transaction: None, action_catalog: None, object_positions: None,
                object_interaction_radius_mm: 1_000, object_interaction_progress_per_tick_milli: 250, host_travel_feedback: &[],
            },
        ).unwrap();
        assert_eq!(event.social_trust_updates[0].trust_milli, 900);
        assert_eq!(runtime.state().population.social_trust.trust_at(NpcId(7), NpcId(8), SimInstant::from_ticks(1)), 900);
    }

    #[test]
    fn household_settlement_is_part_of_the_population_tick_commit() {
        let mut state = funded_state();
        state.population.households.add(HouseholdObligation {
            id: 901, household: HouseholdId(9), debtor: AccountId(1), creditor: AccountId(2),
            amount_minor: 400, due_tick: SimInstant::from_ticks(1),
            description: "rent".into(), status: ObligationStatus::Open, settlement: None,
        }, &state.economy.ledger).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let (_, event) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(1), &LodCadence::default(), &BTreeMap::new(),
            &BTreeSet::new(), PopulationTickOptions {
                routine_minute: None, routine_disruptions: &[], routine_samples: None,
                social_interactions: &[], settlement_ids: &[901],
                settlement_transaction: Some(TransactionId(901)), action_catalog: None, object_positions: None,
                object_interaction_radius_mm: 1_000, object_interaction_progress_per_tick_milli: 250, host_travel_feedback: &[],
            },
        ).unwrap();
        assert_eq!(event.settled_obligation_ids, vec![901]);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(1)).unwrap().debit_balance, 9_600);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(2)).unwrap().debit_balance, 400);
        assert_eq!(runtime.state().population.households.get(901).unwrap().status, ObligationStatus::Settled);
    }

    #[test]
    fn deterministic_runs_produce_identical_state_and_event_history() {
        fn run() -> SimulationRuntime {
            let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
            for tick in 1..=5 {
                runtime.execute_tick(SimInstant::from_ticks(tick), |state, events| {
                    let config = state.config().clone();
                    let pet_event = state.world.pets.get_mut(&7).unwrap()
                        .advance(&config, tick)
                        .map_err(|_| "pet error")?;
                    events.push(EventRecord {
                        id: EventId::new(1_000 + tick),
                        order: event_order(SimInstant::from_ticks(tick), 20, EntityId::new(7), 0),
                        payload: SimulationEvent::World(WorldEvent::Sandbox(
                            sre_world::SandboxEvent::Pet(pet_event),
                        )),
                    });
                    Ok::<_, &'static str>(())
                }).unwrap();
            }
            runtime
        }
        let left = run();
        let right = run();
        assert_eq!(left.state(), right.state());
        assert_eq!(left.journal(), right.journal());
        assert_eq!(left.tick(), right.tick());
    }
    #[test]
    fn multi_tick_npc_action_is_committed_inside_the_atomic_population_tick() {
        let mut state = funded_state();
        let mut goals = GoalBook::default();
        goals.add(NpcGoal {
            id: GoalId(50), owner: NpcId(50), category: "prepare food".into(),
            priority_milli: 500, created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO,
            deadline_tick: None, progress_milli: 0, confidence_milli: 900,
            dependencies: vec![], related_entities: vec![], status: GoalStatus::Active,
        }).unwrap();
        state.population.npcs.insert(NpcId(50), NpcRecord {
            id: NpcId(50), household: HouseholdId(50), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full, goals,
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(50), status: PresenceStatus::AtLocation, location: LocationId(50),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.initialize_npc_action_state(
            NpcId(50), BTreeSet::from(["has_food".to_string()]),
            BTreeMap::from([(ResourceId(1), 1)]),
        ).unwrap();
        let mut catalog = ActionCatalog::default();
        catalog.register(ActionDefinition {
            id: ActionId(50), name: "prepare a meal".into(), activity: ActivityKind::Eating,
            duration_ticks: 2, preconditions: BTreeSet::from(["has_food".to_string()]),
            add_effects: BTreeSet::from(["meal_ready".to_string()]), remove_effects: BTreeSet::new(),
            resource_costs: BTreeMap::from([(ResourceId(1), 1)]), goal_progress_milli: 1_000,
        }).unwrap();
        catalog.bind_goal_target(
            "prepare food",
            BTreeSet::from(["meal_ready".to_string()]),
        ).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let options = PopulationTickOptions { action_catalog: Some(&catalog), ..PopulationTickOptions::empty() };
        let (_, started) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(1), &LodCadence::default(), &BTreeMap::new(), &BTreeSet::new(), options,
        ).unwrap();
        assert_eq!(started.action_events[0].kind, sre_population::ActionEventKind::Started);
        assert!(!runtime.state().population.actions.state(NpcId(50)).unwrap().facts.contains("meal_ready"));
        let options = PopulationTickOptions { action_catalog: Some(&catalog), ..PopulationTickOptions::empty() };
        let (_, progressed) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(2), &LodCadence::default(), &BTreeMap::new(), &BTreeSet::new(), options,
        ).unwrap();
        assert_eq!(progressed.action_events[0].kind, sre_population::ActionEventKind::Progressed);
        assert!(!runtime.state().population.actions.state(NpcId(50)).unwrap().facts.contains("meal_ready"));
        let options = PopulationTickOptions { action_catalog: Some(&catalog), ..PopulationTickOptions::empty() };
        let (_, completed) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(3), &LodCadence::default(), &BTreeMap::new(), &BTreeSet::new(), options,
        ).unwrap();
        assert_eq!(completed.action_events[0].kind, sre_population::ActionEventKind::Completed);
        assert!(runtime.state().population.actions.state(NpcId(50)).unwrap().facts.contains("meal_ready"));
        assert_eq!(runtime.state().population.npcs[&NpcId(50)].goals.get(GoalId(50)).unwrap().status, GoalStatus::Completed);
        let follow = runtime.state().population.follow_npc(NpcId(50), SimInstant::from_ticks(3), 20).unwrap();
        assert_eq!(follow.latest_activity.unwrap().status, sre_population::ActivityStatus::Completed);
    }


    #[test]
    fn population_decision_lod_selects_and_reserves_goal_object_for_following() {
        let mut state = funded_state();
        let mut goals = GoalBook::default();
        goals.add(NpcGoal {
            id: GoalId(80), owner: NpcId(80), category: "rest".into(), priority_milli: 800,
            created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None,
            progress_milli: 0, confidence_milli: 900, dependencies: vec![], related_entities: vec![],
            status: GoalStatus::Active,
        }).unwrap();
        state.population.npcs.insert(NpcId(80), NpcRecord {
            id: NpcId(80), household: HouseholdId(80), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full, goals,
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(80), status: PresenceStatus::AtLocation, location: LocationId(80),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.objects.register(WorldObject {
            id: WorldObjectId(800), kind: WorldObjectKind::Chair, name: "park bench".into(),
            location: LocationId(80), position: WorldPosition { x_mm: 2_000, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Sit]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        let mut catalog = ActionCatalog::default();
        catalog.bind_goal_object_target("rest", InteractionCapability::Sit).unwrap();
        catalog.bind_goal_object_target("work", InteractionCapability::Work).unwrap();
        let positions = BTreeMap::from([(NpcId(80), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 })]);
        let options = PopulationTickOptions {
            action_catalog: Some(&catalog), object_positions: Some(&positions),
            ..PopulationTickOptions::empty()
        };
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let (_, tick_event) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(1), &LodCadence::default(), &BTreeMap::new(), &BTreeSet::new(), options,
        ).unwrap();
        assert!(tick_event.object_events.iter().any(|event| event.kind == sre_population::ObjectEventKind::Approaching));
        let follow = runtime.state().population.follow_npc(NpcId(80), SimInstant::from_ticks(1), 10).unwrap();
        assert_eq!(follow.active_activity.unwrap().status, sre_population::ActivityStatus::Approaching);
        assert_eq!(follow.recent_object_events.last().unwrap().object, WorldObjectId(800));
    }

    #[test]
    fn measured_need_selects_shop_approaches_inspects_purchases_and_delivers_goods() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(501), NpcRecord {
            id: NpcId(501), household: HouseholdId(501), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(501), status: PresenceStatus::AtLocation, location: LocationId(20),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.initialize_npc_needs(
            NpcId(501), BTreeMap::from([(NeedKind::Hunger, 800)]),
        ).unwrap();
        let shop_position = WorldPosition { x_mm: 500, y_mm: 0, z_mm: 0 };
        state.population.objects.register(WorldObject {
            id: WorldObjectId(100), kind: WorldObjectKind::ServicePoint,
            name: "Food shop".into(), location: LocationId(20), position: shop_position,
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Inspect]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        state.economy.commerce.register_listing(sre_economy::CommerceListing {
            id: GoodId(5), seller: 1, seller_account: AccountId(1), name: "Rice".into(),
            currency: CurrencyCode::new("USD").unwrap(), base_unit_price_minor: 100,
            available_units: 5, max_elasticity_bps: 0, fulfilled_demand_units: 0,
        }).unwrap();
        state.economy.register_customer_wallet(501, AccountId(2)).unwrap();
        state.economy.register_shopfront(sre_economy::CommerceShopfront {
            id: 10, world_object_id: 100, location_id: 20,
            listings: BTreeSet::from([GoodId(5)]),
        }).unwrap();

        let mut catalog = ActionCatalog::default();
        catalog.bind_need_goal("shop_food", NeedGoalBinding {
            need: NeedKind::Hunger, threshold_milli: 600, priority_milli: 900,
        }).unwrap();
        catalog.bind_shopping_profile("shop_food", CommerceNeedProfile {
            category: "shop_food".into(),
            acceptable_goods: BTreeSet::from([GoodId(5)]),
            desired_units: 2,
        }).unwrap();
        catalog.bind_need_goal("eat_food", NeedGoalBinding {
            need: NeedKind::Hunger, threshold_milli: 600, priority_milli: 800,
        }).unwrap();
        catalog.bind_goal_target("eat_food", BTreeSet::from(["fed".into()])).unwrap();
        catalog.register(ActionDefinition {
            id: ActionId(505), name: "eat purchased rice".into(),
            activity: ActivityKind::Custom, duration_ticks: 1,
            preconditions: BTreeSet::from(["inventory/5/available".into()]),
            add_effects: BTreeSet::from(["fed".into()]),
            remove_effects: BTreeSet::new(), resource_costs: BTreeMap::new(),
            goal_progress_milli: 1_000,
        }).unwrap();
        catalog.bind_inventory_effects(ActionId(505), vec![InventoryEffect {
            item_id: 5, quantity: 2, kind: InventoryEffectKind::Consume,
        }]).unwrap();
        catalog.bind_consumption_effects(ActionId(505), vec![ConsumptionEffect {
            item_id: 5, quantity: 2,
            need_effects: vec![NeedEffect {
                need: NeedKind::Hunger, delta_milli: -400,
            }],
        }]).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let first_options = PopulationTickOptions {
            action_catalog: Some(&catalog), ..PopulationTickOptions::empty()
        };
        runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(1), &LodCadence::default(),
            &BTreeMap::new(), &BTreeSet::new(), first_options,
        ).unwrap();
        let followed = runtime.follow_npc_with_institutions(
            NpcId(501), SimInstant::from_ticks(1), 10,
        ).unwrap();
        assert_eq!(followed.shopping_plan.as_ref().expect("need-driven shopping plan should be persisted").shopfront, 10);
        assert_eq!(followed.population.active_activity.expect("exact shop reservation should create an approach activity").status, sre_population::ActivityStatus::Approaching);

        let positions = BTreeMap::from([(NpcId(501), shop_position)]);
        for tick in 2..=40 {
            let options = PopulationTickOptions {
                action_catalog: Some(&catalog), object_positions: Some(&positions),
                object_interaction_progress_per_tick_milli: 1_000,
                ..PopulationTickOptions::empty()
            };
            if let Err(error) = runtime.execute_population_tick_with_households(
                SimInstant::from_ticks(tick), &LodCadence::default(),
                &BTreeMap::new(), &BTreeSet::new(), options,
            ) {
                let action_state = runtime.state().population.actions.state(NpcId(501));
                let goals: Vec<_> = runtime.state().population.npcs[&NpcId(501)].goals.iter().cloned().collect();
                panic!("shopping tick {tick} failed: {error:?}; action_state={action_state:?}; goals={goals:?}");
            }
        }
        let receipt = runtime.state().economy.commerce.purchase_receipt(TransactionId(1_u64 << 59)).expect("completed inspection should trigger the autonomous purchase");
        assert_eq!(receipt.listing, GoodId(5));
        assert_eq!(receipt.units, 2);
        assert_eq!(runtime.state().economy.commerce.listing(GoodId(5)).expect("purchased listing should remain registered").available_units, 3);
        assert_eq!(runtime.state().population.actions.state(NpcId(501)).expect("NPC action state should remain present")
            .inventory.get(&5), None);
        assert_eq!(runtime.state().population.actions.state(NpcId(501)).expect("NPC action state should remain present")
            .needs.get(&NeedKind::Hunger), Some(&400));
        assert!(runtime.state().population.npcs[&NpcId(501)].goals.iter()
            .any(|goal| goal.category == "shop_food" && goal.status == GoalStatus::Completed));
        assert!(runtime.state().population.npcs[&NpcId(501)].goals.iter()
            .any(|goal| goal.category == "eat_food" && goal.status == GoalStatus::Completed));
        let followed = runtime.follow_npc_with_institutions(
            NpcId(501), SimInstant::from_ticks(40), 20,
        ).unwrap();
        assert_eq!(followed.shopping_plan, None);
        assert_eq!(followed.population.inventory.get(&5), None);
        assert_eq!(followed.population.needs.get(&NeedKind::Hunger), Some(&400));
        assert!(runtime.journal().records().iter().any(|record|
            matches!(record.payload, SimulationEvent::CommerceInventoryDelivery(_))
        ));
    }

    #[test]
    fn occupied_chair_is_released_only_after_host_transform_leaves_its_radius() {
        let mut state = funded_state();
        let mut goals = GoalBook::default();
        goals.add(NpcGoal {
            id: GoalId(82), owner: NpcId(82), category: "rest".into(), priority_milli: 800,
            created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None,
            progress_milli: 0, confidence_milli: 900, dependencies: vec![], related_entities: vec![],
            status: GoalStatus::Active,
        }).unwrap();
        goals.add(NpcGoal {
            id: GoalId(83), owner: NpcId(82), category: "work".into(), priority_milli: 700,
            created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None,
            progress_milli: 0, confidence_milli: 900, dependencies: vec![], related_entities: vec![],
            status: GoalStatus::Active,
        }).unwrap();
        state.population.npcs.insert(NpcId(82), NpcRecord {
            id: NpcId(82), household: HouseholdId(82), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full, goals,
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(82), status: PresenceStatus::AtLocation, location: LocationId(82),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.objects.register(WorldObject {
            id: WorldObjectId(820), kind: WorldObjectKind::Chair, name: "chair".into(),
            location: LocationId(82), position: WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Sit]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        state.population.objects.register(WorldObject {
            id: WorldObjectId(830), kind: WorldObjectKind::Workstation, name: "workstation".into(),
            location: LocationId(82), position: WorldPosition { x_mm: 5_000, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Work]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        let mut catalog = ActionCatalog::default();
        catalog.bind_goal_object_target("rest", InteractionCapability::Sit).unwrap();
        catalog.bind_goal_object_target("work", InteractionCapability::Work).unwrap();
        let mut positions = BTreeMap::from([(NpcId(82), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 })]);
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        for tick in 1..=6 {
            let options = PopulationTickOptions {
                action_catalog: Some(&catalog), object_positions: Some(&positions),
                ..PopulationTickOptions::empty()
            };
            runtime.execute_population_tick_with_households(
                SimInstant::from_ticks(tick), &LodCadence::default(),
                &BTreeMap::new(), &BTreeSet::new(), options,
            ).unwrap();
        }
        let occupied = runtime.state().population.follow_npc(NpcId(82), SimInstant::from_ticks(6), 20).unwrap();
        assert_eq!(occupied.occupied_object.as_ref().map(|object| object.id), Some(WorldObjectId(820)));
        assert!(runtime.state().population.objects.reservation_for(NpcId(82)).is_some());
        assert_eq!(
            runtime.state().population.npcs[&NpcId(82)].goals.get(GoalId(83)).unwrap().status,
            GoalStatus::Active,
            "a second goal must not begin while the NPC is still seated",
        );

        // Occupancy and its exclusive reservation are durable simulation state,
        // not transient presentation state. A save/restore must preserve both.
        let checkpoint = runtime.checkpoint().unwrap();
        runtime = SimulationRuntime::restore(checkpoint).unwrap();
        let restored = runtime.state().population.follow_npc(
            NpcId(82), SimInstant::from_ticks(6), 20,
        ).unwrap();
        assert_eq!(restored.occupied_object.as_ref().map(|object| object.id), Some(WorldObjectId(820)));
        assert!(runtime.state().population.objects.reservation_for(NpcId(82)).is_some());

        // Many elapsed ticks with no transform cannot release the occupancy.
        let no_transform = PopulationTickOptions::empty();
        runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(20), &LodCadence::default(),
            &BTreeMap::new(), &BTreeSet::new(), no_transform,
        ).unwrap();
        assert!(runtime.state().population.objects.reservation_for(NpcId(82)).is_some());

        // A real actor transform outside the interaction radius is the
        // authoritative vacate signal.
        positions.insert(NpcId(82), WorldPosition { x_mm: 5_000, y_mm: 0, z_mm: 0 });
        let options = PopulationTickOptions {
            action_catalog: Some(&catalog),
            object_positions: Some(&positions),
            ..PopulationTickOptions::empty()
        };
        let (_, tick_event) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(21), &LodCadence::default(),
            &BTreeMap::new(), &BTreeSet::new(), options,
        ).unwrap();
        assert!(
            tick_event.goal_choices.iter().any(|(owner, choice)| *owner == NpcId(82) && choice.goal_id == GoalId(83)),
            "after vacating, Decisions must select the next active goal in the same tick: {:?}",
            tick_event.goal_choices,
        );
        let vacated = runtime.state().population.follow_npc(NpcId(82), SimInstant::from_ticks(21), 20).unwrap();
        assert!(vacated.occupied_object.is_none());
        assert!(
            runtime.state().population.objects.reservation_for(NpcId(82))
                .is_some_and(|reservation| reservation.object == WorldObjectId(830)),
            "the chair reservation must be released and replaced by the workstation reservation",
        );
        assert!(vacated.recent_object_events.iter().any(|event| event.kind == sre_population::ObjectEventKind::ReservationReleased));
        assert_eq!(
            vacated.active_activity.as_ref().map(|activity| activity.status),
            Some(sre_population::ActivityStatus::Approaching),
            "the next declared goal may begin once host movement releases occupancy",
        );
        assert_eq!(
            runtime.state().population.objects.reservation_for(NpcId(82)).unwrap().object,
            WorldObjectId(830),
        );
    }

    #[test]
    fn host_route_feedback_controls_vehicle_progress_and_blocked_resume() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(93), NpcRecord {
            id: NpcId(93), household: HouseholdId(93), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(93), status: PresenceStatus::AtLocation, location: LocationId(1),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        let journey = TravelJourney {
            id: 930, owner: NpcId(93), origin: LocationId(1), destination: LocationId(3),
            path: vec![LocationId(1), LocationId(2), LocationId(3)],
            edges: vec![
                RouteEdge { id: RouteEdgeId(931), from: LocationId(1), to: LocationId(2), cost_units: 10 },
                RouteEdge { id: RouteEdgeId(932), from: LocationId(2), to: LocationId(3), cost_units: 10 },
            ],
            edge_index: 0, edge_progress: 0, started_tick: SimInstant::ZERO,
            arrived_tick: None, status: JourneyStatus::Travelling,
        };
        state.population.start_purposeful_travel(
            journey, TravelPurpose::Need("deliver a package".into()), true,
        ).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let budgets = BTreeMap::from([(NpcId(93), 999)]);
        let feedback = [HostTravelFeedback {
            owner: NpcId(93), journey_id: 930, edge_index: 0,
            edge_progress_units: 4, navigation: HostNavigationState::Moving,
        }];
        let options = PopulationTickOptions {
            host_travel_feedback: &feedback,
            ..PopulationTickOptions::empty()
        };
        runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(1), &LodCadence::default(), &budgets, &BTreeSet::new(), options,
        ).unwrap();
        let current = runtime.state().population.travel.journey(930).unwrap();
        assert_eq!(current.edge_progress, 4);
        assert_eq!(current.edge_index, 0);

        let blocked = [HostTravelFeedback {
            owner: NpcId(93), journey_id: 930, edge_index: 0,
            edge_progress_units: 4, navigation: HostNavigationState::Blocked,
        }];
        let options = PopulationTickOptions {
            host_travel_feedback: &blocked,
            ..PopulationTickOptions::empty()
        };
        runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(2), &LodCadence::default(), &budgets, &BTreeSet::new(), options,
        ).unwrap();
        assert_eq!(runtime.state().population.travel.journey(930).unwrap().status, JourneyStatus::Travelling);
        assert_eq!(runtime.state().population.travel.journey(930).unwrap().edge_progress, 4);

        let resumed = [HostTravelFeedback {
            owner: NpcId(93), journey_id: 930, edge_index: 0,
            edge_progress_units: 7, navigation: HostNavigationState::Moving,
        }];
        let options = PopulationTickOptions {
            host_travel_feedback: &resumed,
            ..PopulationTickOptions::empty()
        };
        runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(3), &LodCadence::default(), &budgets, &BTreeSet::new(), options,
        ).unwrap();
        let current = runtime.state().population.travel.journey(930).unwrap();
        assert_eq!(current.edge_progress, 7);
        assert_eq!(current.status, JourneyStatus::Travelling);
    }

    #[test]
    fn host_position_drives_real_object_arrival_progress_and_inventory_outcome() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(81), NpcRecord {
            id: NpcId(81), household: HouseholdId(81), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.initialize_npc_action_state(
            NpcId(81), BTreeSet::new(), BTreeMap::new(),
        ).unwrap();
        state.population.initialize_npc_needs(
            NpcId(81), BTreeMap::from([(NeedKind::Hunger, 700)]),
        ).unwrap();
        state.population.presence.place(NpcPresence {
            owner: NpcId(81), status: PresenceStatus::AtLocation, location: LocationId(81),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.objects.register(WorldObject {
            id: WorldObjectId(810), kind: WorldObjectKind::Item, name: "apple".into(),
            location: LocationId(81), position: WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Take]),
            interaction: ObjectInteractionState::Available, quantity: Some(1),
        }).unwrap();
        let mut catalog = ActionCatalog::default();
        catalog.bind_goal_object_target("collect", InteractionCapability::Take).unwrap();
        catalog.bind_need_goal("collect", NeedGoalBinding {
            need: NeedKind::Hunger, threshold_milli: 600, priority_milli: 900,
        }).unwrap();
        catalog.bind_object_need_effects(WorldObjectId(810), vec![
            NeedEffect { need: NeedKind::Hunger, delta_milli: -200 },
        ]).unwrap();
        let positions = BTreeMap::from([(NpcId(81), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 })]);
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        for tick in 1..=6 {
            let options = PopulationTickOptions {
                action_catalog: Some(&catalog),
                object_positions: Some(&positions),
                ..PopulationTickOptions::empty()
            };
            runtime.execute_population_tick_with_households(
                SimInstant::from_ticks(tick), &LodCadence::default(),
                &BTreeMap::new(), &BTreeSet::new(), options,
            ).unwrap();
        }
        assert_eq!(runtime.state().population.objects.get(WorldObjectId(810)).unwrap().quantity, Some(0));
        let follow = runtime.state().population.follow_npc(NpcId(81), SimInstant::from_ticks(6), 20).unwrap();
        assert_eq!(follow.inventory.get(&810), Some(&1));
        assert_eq!(follow.needs.get(&NeedKind::Hunger), Some(&500));
        assert!(follow.action_facts.contains("object/810/interaction/take"));
        assert!(follow.recent_object_events.iter().any(|event| event.kind == sre_population::ObjectEventKind::Completed));
        assert_eq!(follow.latest_activity.unwrap().status, sre_population::ActivityStatus::Completed);
        let checkpoint = runtime.checkpoint().unwrap();
        let restored = SimulationRuntime::restore(checkpoint).unwrap();
        let restored_follow = restored.state().population.follow_npc(
            NpcId(81), SimInstant::from_ticks(6), 20,
        ).unwrap();
        assert_eq!(restored_follow.needs.get(&NeedKind::Hunger), Some(&500));
        assert_eq!(restored_follow.inventory.get(&810), Some(&1));
    }
    #[test]
    fn competing_need_goals_use_measured_pressure_and_catalog_priority() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(502), NpcRecord {
            id: NpcId(502), household: HouseholdId(502), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(502), status: PresenceStatus::AtLocation, location: LocationId(502),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.initialize_npc_needs(
            NpcId(502), BTreeMap::from([
                (NeedKind::Hunger, 700), (NeedKind::Thirst, 900), (NeedKind::Comfort, 100),
            ]),
        ).unwrap();

        let mut catalog = ActionCatalog::default();
        catalog.bind_need_goal("eat", NeedGoalBinding {
            need: NeedKind::Hunger, threshold_milli: 600, priority_milli: 500,
        }).unwrap();
        catalog.bind_need_goal("drink", NeedGoalBinding {
            need: NeedKind::Thirst, threshold_milli: 600, priority_milli: 900,
        }).unwrap();
        catalog.bind_need_goal("relax", NeedGoalBinding {
            need: NeedKind::Comfort, threshold_milli: 500, priority_milli: 1_000,
        }).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let options = PopulationTickOptions {
            action_catalog: Some(&catalog), ..PopulationTickOptions::empty()
        };
        let (_, event) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(1), &LodCadence::default(),
            &BTreeMap::new(), &BTreeSet::new(), options,
        ).unwrap();
        let npc = &runtime.state().population.npcs[&NpcId(502)];
        assert_eq!(npc.goals.iter().count(), 2, "below-threshold needs must not create goals");
        let selected = event.goal_choices.iter().find(|(owner, _)| *owner == NpcId(502)).unwrap().1;
        assert_eq!(npc.goals.get(selected.goal_id).unwrap().category, "drink");
        let drink = npc.goals.iter().find(|goal| goal.category == "drink").unwrap();
        let eat = npc.goals.iter().find(|goal| goal.category == "eat").unwrap();
        assert_eq!(drink.priority_milli, 810);
        assert_eq!(eat.priority_milli, 350);
    }

    #[test]
    fn configured_need_pressure_creates_goal_executes_action_and_is_visible_when_followed() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(501), NpcRecord {
            id: NpcId(501), household: HouseholdId(501), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(501), status: PresenceStatus::AtLocation, location: LocationId(501),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.initialize_npc_action_state(
            NpcId(501), BTreeSet::new(), BTreeMap::new(),
        ).unwrap();
        state.population.initialize_npc_needs(
            NpcId(501), BTreeMap::from([(NeedKind::Hunger, 700)]),
        ).unwrap();

        let mut catalog = ActionCatalog::default();
        catalog.register(ActionDefinition {
            id: ActionId(501), name: "eat prepared meal".into(),
            activity: ActivityKind::Custom, duration_ticks: 1,
            preconditions: BTreeSet::new(), add_effects: BTreeSet::from(["fed".into()]),
            remove_effects: BTreeSet::new(), resource_costs: BTreeMap::new(),
            goal_progress_milli: 1_000,
        }).unwrap();
        catalog.bind_goal_target("eat", BTreeSet::from(["fed".into()])).unwrap();
        catalog.bind_need_goal("eat", NeedGoalBinding {
            need: NeedKind::Hunger, threshold_milli: 600, priority_milli: 900,
        }).unwrap();
        catalog.bind_need_effects(ActionId(501), vec![
            NeedEffect { need: NeedKind::Hunger, delta_milli: -400 },
        ]).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let first_options = PopulationTickOptions {
            action_catalog: Some(&catalog), ..PopulationTickOptions::empty()
        };
        let (_, first) = runtime.execute_population_tick_with_households(
            SimInstant::from_ticks(1), &LodCadence::default(),
            &BTreeMap::new(), &BTreeSet::new(), first_options,
        ).unwrap();
        assert!(first.goal_choices.iter().any(|(owner, _)| *owner == NpcId(501)));
        assert_eq!(runtime.state().population.npcs[&NpcId(501)].goals.iter().count(), 1);

        // Let the normal LOD cadence advance the planned action. No wall-clock
        // timer or scheduled job is introduced by this test or the simulation.
        for tick in 2..=20 {
            let options = PopulationTickOptions {
                action_catalog: Some(&catalog), ..PopulationTickOptions::empty()
            };
            runtime.execute_population_tick_with_households(
                SimInstant::from_ticks(tick), &LodCadence::default(),
                &BTreeMap::new(), &BTreeSet::new(), options,
            ).unwrap();
        }
        let followed = runtime.state().population.follow_npc(
            NpcId(501), SimInstant::from_ticks(20), 20,
        ).unwrap();
        assert_eq!(followed.needs.get(&NeedKind::Hunger), Some(&300));
        assert!(followed.recent_action_events.iter().any(|event|
            event.kind == sre_population::ActionEventKind::Completed
        ));
        assert_eq!(
            runtime.state().population.npcs[&NpcId(501)].goals.iter().next().unwrap().status,
            GoalStatus::Completed,
        );
    }

    #[test]
    fn supplier_delivery_production_and_shop_restock_form_one_journalled_chain() {
        let mut state = funded_state();
        state.economy.register_supplier(sre_economy::Supplier {
            id: sre_economy::SupplierId(10), name: "Flour supplier".into(),
            settlement_account: AccountId(1),
            inventory: [(GoodId(3), 20)].into_iter().collect(),
            status: sre_economy::BusinessStatus::Operating,
        }).unwrap();
        state.economy.register_production_site(sre_economy::ProductionSite {
            id: ProductionSiteId(20), name: "Bakery".into(),
            treasury_account: AccountId(2), operating_cost_account: AccountId(1),
            inventory: BTreeMap::new(),
            status: sre_economy::BusinessStatus::Operating,
            capacity_per_batch: 10, operating_cost_per_unit_minor: 0,
        }).unwrap();
        state.economy.register_production_recipe(sre_economy::ProductionRecipe {
            id: sre_economy::RecipeId(30), site: ProductionSiteId(20),
            inputs_per_batch: [(GoodId(3), 2)].into_iter().collect(),
            outputs_per_batch: [(GoodId(4), 1)].into_iter().collect(),
            enabled: true,
        }).unwrap();
        state.economy.register_inventory_reorder_policy(
            sre_economy::InventoryReorderPolicy {
                site: ProductionSiteId(20), good: GoodId(3),
                reorder_below: 5, target_stock: 10, enabled: true,
            },
        ).unwrap();
        state.economy.commerce.register_listing(sre_economy::CommerceListing {
            id: GoodId(4), seller: 20, seller_account: AccountId(2),
            name: "Bread".into(), currency: CurrencyCode::new("USD").unwrap(),
            base_unit_price_minor: 250, available_units: 0,
            max_elasticity_bps: 0, fulfilled_demand_units: 0,
        }).unwrap();
        state.economy.register_shopfront(sre_economy::CommerceShopfront {
            id: 30, world_object_id: 300, location_id: 30,
            listings: [GoodId(4)].into_iter().collect(),
        }).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let (order_tick, order) = runtime.execute_enterprise_reorder_signal(
            SimInstant::from_ticks(1),
            ProductionSiteId(20), GoodId(3),
            &[sre_economy::SupplierQuote {
                supplier: sre_economy::SupplierId(10), good: GoodId(3),
                unit_price_minor: 100, lead_time_ticks: 2,
            }],
            sre_economy::SupplyOrderId(1), TransactionId(901),
        ).unwrap().expect("a real shortage with a viable supplier must create an order");
        assert_eq!(order_tick.appended_events, 1);
        assert!(!order.order.delivered);
        assert_eq!(runtime.state().economy.enterprise_network().supplier(
            sre_economy::SupplierId(10),
        ).unwrap().inventory.get(&GoodId(3)), Some(&10));

        let (_, delivery) = runtime.execute_enterprise_supply_delivery(
            SimInstant::from_ticks(2), sre_economy::DeliveryId(1),
            sre_economy::SupplyOrderId(1),
        ).unwrap();
        assert_eq!(delivery.resulting_stock, 10);

        let (_, production) = runtime.execute_enterprise_production(
            SimInstant::from_ticks(3),
            ProductionRunRequest {
                event: sre_economy::ProductionEventId(1),
                recipe: sre_economy::RecipeId(30), batches: 5,
                transaction: TransactionId(902),
            },
        ).unwrap();
        assert_eq!(production.receipt.consumed.get(&GoodId(3)), Some(&10));
        assert_eq!(production.receipt.produced.get(&GoodId(4)), Some(&5));

        let (restock_tick, restock) = runtime.execute_enterprise_shop_restock(
            SimInstant::from_ticks(4), TransactionId(903),
            ProductionSiteId(20), 30, GoodId(4), 3,
        ).unwrap();
        assert_eq!(restock_tick.appended_events, 1);
        assert_eq!(restock.receipt.units, 3);
        assert_eq!(runtime.state().economy.enterprise_network().site(ProductionSiteId(20))
            .unwrap().inventory.get(&GoodId(4)), Some(&2));
        assert_eq!(runtime.state().economy.commerce.listing(GoodId(4))
            .unwrap().available_units, 3);
        assert_eq!(runtime.journal().records().len(), 4);
        assert!(matches!(
            &runtime.journal().records()[0].payload,
            SimulationEvent::EnterpriseSupplyOrder(found) if found == &order
        ));
        assert!(matches!(
            &runtime.journal().records()[1].payload,
            SimulationEvent::EnterpriseSupplyDelivery(found) if found == &delivery
        ));
        assert!(matches!(
            &runtime.journal().records()[2].payload,
            SimulationEvent::EnterpriseProduction(found) if found == &production
        ));
        assert!(matches!(
            &runtime.journal().records()[3].payload,
            SimulationEvent::EnterpriseShopRestock(found) if found.receipt == restock.receipt
        ));

        // Shop sales credit the same production treasury that paid suppliers
        // and is later used as the linked employer's payroll account.
        let (sale_tick, sale) = runtime.execute_commerce_purchase(
            SimInstant::from_ticks(5),
            PurchaseRequest {
                transaction: TransactionId(904), buyer: 99,
                buyer_account: AccountId(1), listing: GoodId(4), units: 2,
            },
        ).unwrap();
        assert_eq!(sale_tick.appended_events, 1);
        assert_eq!(sale.receipt.total_minor, 500);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(2))
            .unwrap().debit_balance, -500);
        let supplier_cash = runtime.state().economy.business_cash_flow_statement(ProductionSiteId(20), 1).unwrap();
        assert_eq!(supplier_cash.supplier_payments_minor, 1_000);
        let sales_cash = runtime.state().economy.business_cash_flow_statement(ProductionSiteId(20), 5).unwrap();
        assert_eq!(sales_cash.sales_revenue_minor, 500);
        assert_eq!(sales_cash.net_cash_flow_minor, 500);
    }

    #[test]
    fn insolvent_period_atomically_closes_site_and_terminates_remaining_employment() {
        let mut state = funded_state();
        state.economy.register_production_site(sre_economy::ProductionSite {
            id: ProductionSiteId(50), name: "Insolvent factory".into(),
            treasury_account: AccountId(1), operating_cost_account: AccountId(2),
            inventory: BTreeMap::new(), status: sre_economy::BusinessStatus::Operating,
            capacity_per_batch: 1, operating_cost_per_unit_minor: 0,
        }).unwrap();
        let role = sre_institutions::RoleId(51);
        let employer = sre_institutions::EmployerId(50);
        state.institutions.workforce.register_employer(sre_institutions::Employer {
            id: employer, name: "Insolvent factory".into(),
            status: sre_institutions::EmployerStatus::Operating,
            roles: [(role, sre_institutions::JobRole {
                id: role, title: "Operator".into(), department: "Production".into(),
                funded_positions: 2, active_positions: 0, hourly_wage_minor: 1_000,
                standard_weekly_minutes: 2_400,
            })].into_iter().collect(),
            cash_reserve_minor: 0, revenue_per_period_minor: 0,
            operating_cost_per_period_minor: 1_000_000, last_settled_period: 0,
            last_period_events: Vec::new(),
        }).unwrap();
        for person in [PersonId(52), PersonId(53)] {
            state.institutions.workforce.hire(employer, person, role, 0, 2_400).unwrap();
        }
        state.economy.register_employer_account(employer.0, AccountId(1)).unwrap();
        state.bind_business_employer(ProductionSiteId(50), employer).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let (commit, event) = runtime.execute_business_financial_settlement(
            SimInstant::from_ticks(1), ProductionSiteId(50), employer,
            1, 700, InstitutionEventId(800),
        ).unwrap();
        assert_eq!(commit.appended_events, 1);
        assert!(event.closure.is_some());
        assert!(event.workforce_events.iter().any(|item| matches!(item,
            WorkforceEvent::PeriodSettled { insolvent: true, .. })));
        assert!(event.workforce_events.iter().any(|item| matches!(item,
            WorkforceEvent::EmployerClosed { employer: found, .. } if *found == employer
        )));
        assert_eq!(runtime.state().economy.enterprise_network().site(ProductionSiteId(50))
            .unwrap().status, sre_economy::BusinessStatus::Closed);
        assert_eq!(runtime.state().institutions.workforce.employer(employer).unwrap().status,
            EmployerStatus::Closed);
        for person in [PersonId(52), PersonId(53)] {
            assert_eq!(runtime.state().institutions.workforce.employee(person).unwrap().status,
                sre_institutions::EmploymentStatus::LaidOff);
        }
        assert_eq!(event.wellbeing_events.len(), 2);
        assert!(matches!(
            &runtime.journal().records()[0].payload,
            SimulationEvent::BusinessFinancialSettlement(found) if found == &event
        ));
    }

    #[test]
    fn production_business_closure_lays_off_employees_and_records_wellbeing_atomically() {
        let mut state = funded_state();
        state.economy.register_production_site(sre_economy::ProductionSite {
            id: ProductionSiteId(40), name: "Closed factory".into(),
            treasury_account: AccountId(1), operating_cost_account: AccountId(2),
            inventory: BTreeMap::new(), status: sre_economy::BusinessStatus::Operating,
            capacity_per_batch: 1, operating_cost_per_unit_minor: 0,
        }).unwrap();
        let role = sre_institutions::RoleId(41);
        let employer = sre_institutions::EmployerId(40);
        state.institutions.workforce.register_employer(sre_institutions::Employer {
            id: employer, name: "Closed factory".into(),
            status: sre_institutions::EmployerStatus::Operating,
            roles: [(role, sre_institutions::JobRole {
                id: role, title: "Operator".into(), department: "Production".into(),
                funded_positions: 1, active_positions: 0, hourly_wage_minor: 1_000,
                standard_weekly_minutes: 2_400,
            })].into_iter().collect(),
            cash_reserve_minor: 0, revenue_per_period_minor: 0,
            operating_cost_per_period_minor: 0, last_settled_period: 0,
            last_period_events: Vec::new(),
        }).unwrap();
        state.institutions.workforce.hire(
            employer, sre_institutions::PersonId(42), role, 0, 2_400,
        ).unwrap();
        state.economy.register_employer_account(employer.0, AccountId(1)).unwrap();
        state.bind_business_employer(ProductionSiteId(40), employer).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let (commit, event) = runtime.execute_business_closure(
            SimInstant::from_ticks(1), ProductionSiteId(40), employer,
            "permanent insolvency", InstitutionEventId(500),
        ).unwrap();
        assert_eq!(commit.appended_events, 1);
        assert_eq!(runtime.state().economy.enterprise_network().site(ProductionSiteId(40))
            .unwrap().status, sre_economy::BusinessStatus::Closed);
        assert_eq!(runtime.state().institutions.workforce.employee(
            sre_institutions::PersonId(42),
        ).unwrap().status, sre_institutions::EmploymentStatus::LaidOff);
        assert_eq!(event.workforce_events.len(), 2);
        assert_eq!(event.wellbeing_events.len(), 1);
        assert!(matches!(
            &runtime.journal().records()[0].payload,
            SimulationEvent::BusinessClosure(found) if found == &event
        ));
    }


    #[test]
    fn configured_hygiene_goal_uses_a_real_shower_object_and_reduces_pressure() {
        let mut state = funded_state();
        state.population.npcs.insert(NpcId(880), NpcRecord {
            id: NpcId(880), household: HouseholdId(880), life_stage: LifeStage::Adult,
            birth_tick: SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        state.population.presence.place(NpcPresence {
            owner: NpcId(880), status: PresenceStatus::AtLocation, location: LocationId(880),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.population.initialize_npc_needs(NpcId(880), BTreeMap::from([(NeedKind::Hygiene, 800)])).unwrap();
        state.population.objects.register(WorldObject {
            id: WorldObjectId(880), kind: WorldObjectKind::Other, name: "shower".into(),
            location: LocationId(880), position: WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Use]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        let mut catalog = ActionCatalog::default();
        catalog.bind_goal_object_target("shower", InteractionCapability::Use).unwrap();
        catalog.bind_need_goal("shower", NeedGoalBinding {
            need: NeedKind::Hygiene, threshold_milli: 600, priority_milli: 900,
        }).unwrap();
        catalog.bind_object_need_effects(WorldObjectId(880), vec![
            NeedEffect { need: NeedKind::Hygiene, delta_milli: -650 },
        ]).unwrap();
        let positions = BTreeMap::from([(NpcId(880), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 })]);
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        for tick in 1..=8 {
            runtime.execute_population_tick_with_households(
                SimInstant::from_ticks(tick), &LodCadence::default(), &BTreeMap::new(), &BTreeSet::new(),
                PopulationTickOptions { action_catalog: Some(&catalog), object_positions: Some(&positions), ..PopulationTickOptions::empty() },
            ).unwrap();
        }
        let followed = runtime.state().population.follow_npc(NpcId(880), SimInstant::from_ticks(8), 20).unwrap();
        assert_eq!(followed.needs.get(&NeedKind::Hygiene), Some(&150));
        assert!(followed.recent_object_events.iter().any(|event| event.kind == sre_population::ObjectEventKind::Completed));
    }

    #[test]
    fn business_period_settlement_uses_real_sales_supplier_payments_and_treasury_overdraft() {
        let mut state = funded_state();
        state.economy.register_production_site(sre_economy::ProductionSite {
            id: ProductionSiteId(50), name: "Cash-flow bakery".into(),
            treasury_account: AccountId(2), operating_cost_account: AccountId(1),
            inventory: BTreeMap::new(), status: sre_economy::BusinessStatus::Operating,
            capacity_per_batch: 1, operating_cost_per_unit_minor: 0,
        }).unwrap();
        state.economy.register_supplier(sre_economy::Supplier {
            id: sre_economy::SupplierId(60), name: "Flour supplier".into(),
            settlement_account: AccountId(1), inventory: BTreeMap::from([(GoodId(60), 10)]),
            status: sre_economy::BusinessStatus::Operating,
        }).unwrap();
        state.economy.commerce.register_listing(sre_economy::CommerceListing {
            id: GoodId(61), seller: 50, seller_account: AccountId(2), name: "Bread".into(),
            currency: CurrencyCode::new("USD").unwrap(), base_unit_price_minor: 100,
            available_units: 10, max_elasticity_bps: 0, fulfilled_demand_units: 0,
        }).unwrap();
        let role = sre_institutions::RoleId(51);
        let employer = sre_institutions::EmployerId(50);
        state.institutions.workforce.register_employer(sre_institutions::Employer {
            id: employer, name: "Cash-flow bakery".into(), status: EmployerStatus::Operating,
            roles: [(role, sre_institutions::JobRole {
                id: role, title: "Baker".into(), department: "Production".into(),
                funded_positions: 1, active_positions: 0, hourly_wage_minor: 1_000,
                standard_weekly_minutes: 2_400,
            })].into_iter().collect(),
            cash_reserve_minor: 9_000_000, revenue_per_period_minor: 9_000_000,
            operating_cost_per_period_minor: 0, last_settled_period: 0, last_period_events: Vec::new(),
        }).unwrap();
        state.institutions.workforce.hire(employer, PersonId(52), role, 1, 2_400).unwrap();
        state.economy.register_employer_account(employer.0, AccountId(2)).unwrap();
        state.bind_business_employer(ProductionSiteId(50), employer).unwrap();

        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        runtime.execute_enterprise_supply_order(
            SimInstant::from_ticks(1), SupplyOrderRequest {
                id: SupplyOrderId(1), supplier: sre_economy::SupplierId(60),
                site: ProductionSiteId(50), good: GoodId(60), units: 10,
                unit_price_minor: 100, payment_transaction: TransactionId(910),
            },
        ).unwrap();
        runtime.execute_commerce_purchase(
            SimInstant::from_ticks(2), PurchaseRequest {
                transaction: TransactionId(911), buyer: 1, buyer_account: AccountId(1),
                listing: GoodId(61), units: 5,
            },
        ).unwrap();
        let (_, settlement) = runtime.execute_business_financial_settlement(
            SimInstant::from_ticks(3), ProductionSiteId(50), employer, 2, 7_000,
            InstitutionEventId(8_000),
        ).unwrap();
        assert_eq!(settlement.cash_flow.opening_cash_minor, -1_000);
        assert_eq!(settlement.cash_flow.sales_revenue_minor, 500);
        assert_eq!(settlement.cash_flow.closing_cash_minor, -500);
        assert!(settlement.closure.is_some());
        assert_eq!(runtime.state().economy.enterprise_network().site(ProductionSiteId(50)).unwrap().status,
            sre_economy::BusinessStatus::Closed);
        assert_eq!(runtime.state().institutions.workforce.employer(employer).unwrap().status,
            EmployerStatus::Closed);
    }

    #[test]
    fn simulation_checkpoint_keeps_entity_placement_after_visual_tile_unload() {
        let mut state = funded_state();
        let near = sre_streaming::TileCoord { x: 0, y: 0, level: 0 };
        let far = sre_streaming::TileCoord { x: 8, y: 0, level: 0 };
        for coord in [near, far] {
            state.streaming.register_tile(sre_streaming::TileDescriptor {
                coord, content_revision: 1, source_key: format!("city/{}/{}", coord.x, coord.y),
            }).unwrap();
        }
        state.streaming.register_entity(sre_streaming::PersistentEntityLocation {
            entity: sre_streaming::PersistentEntityId(700), tile: near,
            local_x_mm: 100, local_y_mm: 200, local_z_mm: 0, revision: 1,
        }).unwrap();
        let mut runtime = SimulationRuntime::new(state, SimInstant::ZERO);
        let (_, first_plan) = runtime.execute_tile_streaming_plan(
            SimInstant::from_ticks(1), 1, near, 0, 1, 0,
        ).unwrap();
        let first_load = first_plan.loads.into_iter().next().unwrap();
        assert!(runtime.execute_tile_load_completion(
            SimInstant::from_ticks(2), 2, first_load, 1,
        ).unwrap().1.accepted);
        let (_, next_plan) = runtime.execute_tile_streaming_plan(
            SimInstant::from_ticks(3), 3, far, 0, 1, 1,
        ).unwrap();
        let unload = next_plan.unloads.into_iter().next().unwrap();
        let load = next_plan.loads.into_iter().next().unwrap();
        assert!(runtime.execute_tile_unload_completion(
            SimInstant::from_ticks(4), 4, unload,
        ).unwrap().1.accepted);
        assert!(runtime.execute_tile_load_completion(
            SimInstant::from_ticks(5), 5, load, 1,
        ).unwrap().1.accepted);
        assert_eq!(runtime.state().streaming.tile(near).unwrap().state, sre_streaming::TileState::Unloaded);
        assert_eq!(runtime.state().streaming.entity(sre_streaming::PersistentEntityId(700)).unwrap().tile, near);
        let restored = SimulationRuntime::restore(runtime.checkpoint().unwrap()).unwrap();
        assert_eq!(restored.state().streaming.entity(sre_streaming::PersistentEntityId(700)).unwrap().tile, near);
    }

}