//! Deterministic symbolic action planning and multi-tick execution.
//!
//! Planning is bounded breadth-first search over canonical fact/resource states.
//! Execution revalidates preconditions every tick, reserves resources at start,
//! and publishes effects only at completion. No wall-clock jobs or implicit
//! world side effects are used.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use thiserror::Error;

use sre_core::SimInstant;
use crate::{
    ActivityKind, ActivityPurpose, ActivityStatus, GoalBook, GoalId, NpcActivity,
    NpcActivityLedger, NpcId,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActionId(pub u64);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ResourceId(pub u64);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActionDefinition {
    pub id: ActionId,
    pub name: String,
    pub activity: ActivityKind,
    pub duration_ticks: u32,
    pub preconditions: BTreeSet<String>,
    pub add_effects: BTreeSet<String>,
    pub remove_effects: BTreeSet<String>,
    pub resource_costs: BTreeMap<ResourceId, u32>,
    pub goal_progress_milli: u16,
}

impl ActionDefinition {
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.name.trim().is_empty() || self.duration_ticks == 0 || self.goal_progress_milli > 1_000
            || self.preconditions.iter().any(|fact| fact.trim().is_empty())
            || self.add_effects.iter().any(|fact| fact.trim().is_empty())
            || self.remove_effects.iter().any(|fact| fact.trim().is_empty())
            || self.add_effects.iter().any(|fact| self.remove_effects.contains(fact))
            || self.resource_costs.values().any(|amount| *amount == 0) {
            return Err(ActionError::InvalidDefinition(self.id));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActionCatalog {
    definitions: BTreeMap<ActionId, ActionDefinition>,
    #[serde(default)]
    goal_targets: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    inventory_effects: BTreeMap<ActionId, Vec<InventoryEffect>>,
    #[serde(default)]
    need_effects: BTreeMap<ActionId, Vec<NeedEffect>>,
    #[serde(default)]
    object_need_effects: BTreeMap<crate::WorldObjectId, Vec<NeedEffect>>,
    #[serde(default)]
    object_goal_targets: BTreeMap<String, crate::InteractionCapability>,
    #[serde(default)]
    need_goal_bindings: BTreeMap<String, NeedGoalBinding>,
    #[serde(default)]
    shopping_profiles: BTreeMap<String, sre_economy::CommerceNeedProfile>,
    #[serde(default)]
    consumption_effects: BTreeMap<ActionId, Vec<ConsumptionEffect>>,
}


#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum InventoryEffectKind { Consume, Produce }

/// A concrete item transfer caused by a completed physical action.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InventoryEffect {
    pub item_id: u64,
    pub quantity: u32,
    pub kind: InventoryEffectKind,
}

/// Stable, typed NPC need dimensions. Values use a fixed 0..=1,000 scale.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum NeedKind { Energy, Hunger, Thirst, Hygiene, Bladder, Social, Fun, Comfort }

/// A catalog-declared change to one need, applied only when its action completes.
/// Need values are pressure: negative deltas relieve pressure, positive deltas increase it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NeedEffect {
    pub need: NeedKind,
    pub delta_milli: i16,
}

/// A configured consumable transfer. Need effects apply only after this exact
/// item and quantity have been successfully removed from NPC inventory.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConsumptionEffect {
    pub item_id: u64,
    pub quantity: u32,
    pub need_effects: Vec<NeedEffect>,
}

/// Explicit policy for promoting a measured need into an autonomous goal.
/// The threshold is a pressure level: a goal becomes eligible at or above it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NeedGoalBinding {
    pub need: NeedKind,
    pub threshold_milli: u16,
    pub priority_milli: u32,
}

impl InventoryEffect {
    fn validate(self) -> Result<(), ActionError> {
        if self.item_id == 0 || self.quantity == 0 { return Err(ActionError::InvalidInventoryEffect); }
        Ok(())
    }
}

impl ActionCatalog {
    pub fn bind_inventory_effects(&mut self, action: ActionId, effects: Vec<InventoryEffect>) -> Result<(), ActionError> {
        if !self.definitions.contains_key(&action) { return Err(ActionError::UnknownAction(action)); }
        if effects.is_empty() || effects.iter().any(|effect| effect.validate().is_err()) {
            return Err(ActionError::InvalidInventoryEffect);
        }
        if self.inventory_effects.contains_key(&action) { return Err(ActionError::DuplicateInventoryBinding(action)); }
        self.inventory_effects.insert(action, effects);
        Ok(())
    }
    pub fn inventory_effects(&self, action: ActionId) -> &[InventoryEffect] {
        self.inventory_effects.get(&action).map(Vec::as_slice).unwrap_or(&[])
    }
    /// Binds explicit need consequences to an action. Empty and duplicate bindings
    /// are rejected so an omitted binding can never imply a hidden need change.
    pub fn bind_need_effects(&mut self, action: ActionId, effects: Vec<NeedEffect>) -> Result<(), ActionError> {
        if !self.definitions.contains_key(&action) { return Err(ActionError::UnknownAction(action)); }
        if effects.is_empty() || effects.iter().any(|effect| effect.delta_milli == 0)
            || effects.iter().map(|effect| effect.need).collect::<BTreeSet<_>>().len() != effects.len()
            || self.consumption_effects.contains_key(&action) {
            return Err(ActionError::InvalidNeedEffect);
        }
        if self.need_effects.contains_key(&action) { return Err(ActionError::DuplicateNeedBinding(action)); }
        self.need_effects.insert(action, effects);
        Ok(())
    }
    pub fn need_effects(&self, action: ActionId) -> &[NeedEffect] {
        self.need_effects.get(&action).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Bind need satisfaction to a specific consumed item. The action must
    /// already declare an inventory debit for the same item and quantity.
    pub fn bind_consumption_effects(
        &mut self,
        action: ActionId,
        effects: Vec<ConsumptionEffect>,
    ) -> Result<(), ActionError> {
        if !self.definitions.contains_key(&action) {
            return Err(ActionError::UnknownAction(action));
        }
        if effects.is_empty() || self.consumption_effects.contains_key(&action)
            || self.need_effects.contains_key(&action) {
            return Err(ActionError::InvalidConsumptionEffect);
        }
        let mut seen = BTreeSet::new();
        for effect in &effects {
            let consumed = self.inventory_effects(action).iter()
                .filter(|inventory| inventory.item_id == effect.item_id
                    && inventory.kind == InventoryEffectKind::Consume)
                .try_fold(0_u32, |total, inventory| total.checked_add(inventory.quantity))
                .ok_or(ActionError::InvalidConsumptionEffect)?;
            if effect.item_id == 0 || effect.quantity == 0 || effect.need_effects.is_empty()
                || !seen.insert(effect.item_id) || consumed < effect.quantity
                || effect.need_effects.iter().any(|need| need.delta_milli >= 0)
                || effect.need_effects.iter().map(|need| need.need).collect::<BTreeSet<_>>().len()
                    != effect.need_effects.len()
            {
                return Err(ActionError::InvalidConsumptionEffect);
            }
        }
        self.consumption_effects.insert(action, effects);
        Ok(())
    }

    pub fn consumption_effects(&self, action: ActionId) -> &[ConsumptionEffect] {
        self.consumption_effects.get(&action).map(Vec::as_slice).unwrap_or(&[])
    }
    /// Declares need consequences of a completed physical object interaction.
    /// Effects are applied only after the object ledger confirms completion.
    pub fn bind_object_need_effects(
        &mut self, object: crate::WorldObjectId, effects: Vec<NeedEffect>,
    ) -> Result<(), ActionError> {
        if effects.is_empty() || effects.iter().any(|effect| effect.delta_milli == 0)
            || effects.iter().map(|effect| effect.need).collect::<BTreeSet<_>>().len() != effects.len() {
            return Err(ActionError::InvalidNeedEffect);
        }
        if self.object_need_effects.contains_key(&object) {
            return Err(ActionError::DuplicateObjectNeedBinding(object));
        }
        self.object_need_effects.insert(object, effects);
        Ok(())
    }
    pub fn object_need_effects(&self, object: crate::WorldObjectId) -> &[NeedEffect] {
        self.object_need_effects.get(&object).map(Vec::as_slice).unwrap_or(&[])
    }
    pub fn register(&mut self, definition: ActionDefinition) -> Result<(), ActionError> {
        definition.validate()?;
        if self.definitions.contains_key(&definition.id) { return Err(ActionError::DuplicateDefinition(definition.id)); }
        self.definitions.insert(definition.id, definition);
        Ok(())
    }
    /// Binds a semantic goal category to the world-state facts that satisfy it.
    /// This is declarative domain knowledge, not a clock-triggered job.
    pub fn bind_goal_target(
        &mut self, category: impl Into<String>, target_facts: BTreeSet<String>,
    ) -> Result<(), ActionError> {
        let category = category.into();
        if category.trim().is_empty() || target_facts.is_empty()
            || target_facts.iter().any(|fact| fact.trim().is_empty()) {
            return Err(ActionError::InvalidGoalBinding);
        }
        if self.goal_targets.contains_key(&category) || self.object_goal_targets.contains_key(&category) {
            return Err(ActionError::DuplicateGoalBinding(category));
        }
        self.goal_targets.insert(category, target_facts);
        Ok(())
    }
    pub fn target_for_goal(&self, category: &str) -> Option<&BTreeSet<String>> {
        self.goal_targets.get(category)
    }
    /// Declares which physical object capability can satisfy a semantic goal.
    /// The host supplies the NPC's live transform; object choice remains
    /// deterministic and availability/ownership are revalidated at reservation.
    pub fn bind_goal_object_target(
        &mut self, category: impl Into<String>, capability: crate::InteractionCapability,
    ) -> Result<(), ActionError> {
        let category = category.into();
        if category.trim().is_empty() { return Err(ActionError::InvalidObjectGoalBinding); }
        if self.object_goal_targets.contains_key(&category) || self.goal_targets.contains_key(&category) {
            return Err(ActionError::DuplicateObjectGoalBinding(category));
        }
        self.object_goal_targets.insert(category, capability);
        Ok(())
    }
    pub fn object_target_for_goal(&self, category: &str) -> Option<crate::InteractionCapability> {
        self.object_goal_targets.get(category).copied()
    }
    /// Binds a semantic goal category to a measured need threshold. Goal
    /// creation is performed by the simulation decision stage, never by time.
    pub fn bind_need_goal(&mut self, category: impl Into<String>, binding: NeedGoalBinding) -> Result<(), ActionError> {
        let category = category.into();
        if category.trim().is_empty() || binding.threshold_milli == 0 || binding.threshold_milli > 1_000 || binding.priority_milli == 0 {
            return Err(ActionError::InvalidNeedGoalBinding);
        }
        if self.need_goal_bindings.contains_key(&category) { return Err(ActionError::DuplicateNeedGoalBinding(category)); }
        self.need_goal_bindings.insert(category, binding);
        Ok(())
    }
    /// Binds a need-driven goal category to an explicit purchasable-goods
    /// profile. The profile never guesses what satisfies a need.
    pub fn bind_shopping_profile(
        &mut self,
        category: impl Into<String>,
        profile: sre_economy::CommerceNeedProfile,
    ) -> Result<(), ActionError> {
        let category = category.into();
        if category.trim().is_empty() || profile.category != category
            || !self.need_goal_bindings.contains_key(&category)
            || profile.acceptable_goods.is_empty() || profile.desired_units == 0 {
            return Err(ActionError::InvalidShoppingProfileBinding);
        }
        if self.shopping_profiles.contains_key(&category) {
            return Err(ActionError::DuplicateShoppingProfileBinding(category));
        }
        self.shopping_profiles.insert(category, profile);
        Ok(())
    }

    pub fn shopping_profile(&self, category: &str) -> Option<&sre_economy::CommerceNeedProfile> {
        self.shopping_profiles.get(category)
    }

    pub fn need_goal_bindings(&self) -> impl Iterator<Item = (&str, &NeedGoalBinding)> {
        self.need_goal_bindings.iter().map(|(category, binding)| (category.as_str(), binding))
    }
    pub fn get(&self, id: ActionId) -> Option<&ActionDefinition> { self.definitions.get(&id) }
    pub fn iter(&self) -> impl Iterator<Item = &ActionDefinition> { self.definitions.values() }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActionPlan {
    pub owner: NpcId,
    pub goal: GoalId,
    pub actions: Vec<ActionId>,
    pub planned_at: SimInstant,
    pub expansions: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ActionEventKind { Planned, Started, Progressed, Interrupted, Completed }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActionEvent {
    pub id: u64,
    pub owner: NpcId,
    pub tick: SimInstant,
    pub kind: ActionEventKind,
    pub execution_id: Option<u64>,
    pub action_id: Option<ActionId>,
    pub progress_ticks: u32,
    pub duration_ticks: u32,
    pub description: String,
}

struct ActionEventDraft {
    owner: NpcId,
    tick: SimInstant,
    kind: ActionEventKind,
    execution_id: Option<u64>,
    action_id: Option<ActionId>,
    progress_ticks: u32,
    duration_ticks: u32,
    description: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActiveAction {
    pub execution_id: u64,
    pub owner: NpcId,
    pub action_id: ActionId,
    pub goal: GoalId,
    pub started_tick: SimInstant,
    pub last_advanced_tick: SimInstant,
    pub progress_ticks: u32,
    pub duration_ticks: u32,
    pub activity_id: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcActionState {
    pub facts: BTreeSet<String>,
    pub resources: BTreeMap<ResourceId, u32>,
    #[serde(default)]
    pub inventory: BTreeMap<u64, u32>,
    #[serde(default)]
    pub needs: BTreeMap<NeedKind, u16>,
    pub plan: Option<ActionPlan>,
    pub active: Option<ActiveAction>,
    pub completed_executions: BTreeSet<u64>,
    #[serde(default)]
    pub applied_object_events: BTreeSet<(u64, u64)>,
    #[serde(default)]
    pub applied_inventory_deliveries: BTreeMap<u64, (u64, u32)>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActionRuntime {
    npcs: BTreeMap<NpcId, NpcActionState>,
    events: BTreeMap<(NpcId, u64), ActionEvent>,
    next_execution_id: u64,
    next_event_id: BTreeMap<NpcId, u64>,
}

fn inventory_available_fact(item_id: u64) -> String {
    format!("inventory/{item_id}/available")
}

impl ActionRuntime {
    pub fn state(&self, owner: NpcId) -> Option<&NpcActionState> { self.npcs.get(&owner) }
    pub fn events(&self, owner: NpcId) -> impl Iterator<Item = &ActionEvent> {
        self.events.range((owner, 0)..=(owner, u64::MAX)).map(|(_, event)| event)
    }
    pub fn set_initial_state(
        &mut self, owner: NpcId, facts: BTreeSet<String>, resources: BTreeMap<ResourceId, u32>,
    ) -> Result<(), ActionError> {
        if facts.iter().any(|fact| fact.trim().is_empty()) { return Err(ActionError::EmptyFact); }
        let state = self.npcs.entry(owner).or_default();
        if state.active.is_some() || state.plan.is_some() { return Err(ActionError::StateInUse(owner)); }
        state.facts = facts;
        state.resources = resources;
        Ok(())
    }

    /// Applies a completed world-object interaction to authoritative NPC facts
    /// and inventory. The per-NPC event identity makes delivery idempotent.
    pub fn apply_object_completion(
        &mut self, owner: NpcId, event_id: u64, object_id: u64,
        capability: crate::InteractionCapability,
    ) -> Result<(), ActionError> {
        self.apply_object_completion_with_need_effects(owner, event_id, object_id, capability, &[])
    }

    pub fn apply_object_completion_with_need_effects(
        &mut self,
        owner: NpcId,
        event_id: u64,
        object_id: u64,
        capability: crate::InteractionCapability,
        need_effects: &[NeedEffect],
    ) -> Result<(), ActionError> {
        if event_id == 0 || object_id == 0 {
            return Err(ActionError::InvalidObjectCompletion);
        }
        let state = self.npcs.entry(owner).or_default();
        if state.applied_object_events.contains(&(event_id, object_id)) {
            return Ok(());
        }
        let mut staged = state.clone();
        if capability == crate::InteractionCapability::Take {
            let current = staged.inventory.get(&object_id).copied().unwrap_or(0);
            let next = current.checked_add(1).ok_or(ActionError::InventoryOverflow(object_id))?;
            staged.inventory.insert(object_id, next);
            staged.facts.insert(inventory_available_fact(object_id));
        }
        for effect in need_effects {
            let current = staged.needs.get(&effect.need).copied()
                .ok_or(ActionError::NeedNotInitialized(effect.need))?;
            let next = i32::from(current) + i32::from(effect.delta_milli);
            if !(0..=1_000).contains(&next) {
                return Err(ActionError::NeedOutOfRange);
            }
            staged.needs.insert(effect.need, next as u16);
        }
        staged.facts.insert(format!(
            "object/{object_id}/interaction/{}",
            match capability {
                crate::InteractionCapability::Sit => "sit",
                crate::InteractionCapability::Work => "work",
                crate::InteractionCapability::Take => "take",
                crate::InteractionCapability::Use => "use",
                crate::InteractionCapability::Open => "open",
                crate::InteractionCapability::Inspect => "inspect",
                crate::InteractionCapability::EnterVehicle => "enter_vehicle",
                crate::InteractionCapability::Refuel => "refuel",
                crate::InteractionCapability::Repair => "repair",
            }
        ));
        staged.applied_object_events.insert((event_id, object_id));
        *state = staged;
        Ok(())
    }

    pub fn set_inventory(&mut self, owner: NpcId, inventory: BTreeMap<u64, u32>) -> Result<(), ActionError> {
        if inventory.iter().any(|(item, _)| *item == 0) { return Err(ActionError::InvalidInventoryEffect); }
        let state = self.npcs.entry(owner).or_default();
        if state.active.is_some() || state.plan.is_some() { return Err(ActionError::StateInUse(owner)); }
        let previous_items: Vec<_> = state.inventory.keys().copied().collect();
        for item_id in previous_items {
            state.facts.remove(&inventory_available_fact(item_id));
        }
        state.inventory = inventory;
        for (item_id, quantity) in &state.inventory {
            if *quantity > 0 {
                state.facts.insert(inventory_available_fact(*item_id));
            }
        }
        Ok(())
    }

    /// Delivers purchased goods to an NPC inventory after a settled sale.
    /// The sale transaction ID prevents duplicate delivery on replay.
    pub fn deliver_inventory(
        &mut self,
        owner: NpcId,
        event_id: u64,
        item_id: u64,
        quantity: u32,
    ) -> Result<(), ActionError> {
        if event_id == 0 || item_id == 0 || quantity == 0 {
            return Err(ActionError::InvalidInventoryEffect);
        }
        let state = self.npcs.entry(owner).or_default();
        if let Some(previous) = state.applied_inventory_deliveries.get(&event_id) {
            return if *previous == (item_id, quantity) {
                Ok(())
            } else {
                Err(ActionError::InvalidInventoryEffect)
            };
        }
        let mut staged = state.clone();
        let current = staged.inventory.get(&item_id).copied().unwrap_or(0);
        let next = current.checked_add(quantity)
            .ok_or(ActionError::InventoryOverflow(item_id))?;
        staged.inventory.insert(item_id, next);
        staged.facts.insert(inventory_available_fact(item_id));
        staged.applied_inventory_deliveries.insert(event_id, (item_id, quantity));
        *state = staged;
        Ok(())
    }

    /// Installs measured need levels. Every declared need effect requires its
    /// dimension to be initialized; no default need state is fabricated.
    pub fn set_initial_needs(&mut self, owner: NpcId, needs: BTreeMap<NeedKind, u16>) -> Result<(), ActionError> {
        if needs.values().any(|value| *value > 1_000) { return Err(ActionError::NeedOutOfRange); }
        let state = self.npcs.entry(owner).or_default();
        if state.active.is_some() || state.plan.is_some() { return Err(ActionError::StateInUse(owner)); }
        state.needs = needs;
        Ok(())
    }

    /// Finds the shortest action sequence; ties resolve by ascending ActionId.
    /// Resource availability is simulated during search, not merely checked
    /// against the first action.
    pub fn plan(
        &mut self, owner: NpcId, goal: GoalId, target_facts: &BTreeSet<String>,
        tick: SimInstant, catalog: &ActionCatalog, expansion_limit: u32,
    ) -> Result<ActionPlan, ActionError> {
        if target_facts.is_empty() || target_facts.iter().any(|fact| fact.trim().is_empty()) {
            return Err(ActionError::InvalidTarget);
        }
        if expansion_limit == 0 { return Err(ActionError::ExpansionLimitZero); }
        let state = self.npcs.entry(owner).or_default();
        if state.active.is_some() { return Err(ActionError::AlreadyActive(owner)); }
        let start_facts = state.facts.clone();
        let start_resources = state.resources.clone();
        let mut queue = VecDeque::from([(start_facts.clone(), start_resources.clone(), Vec::<ActionId>::new())]);
        let mut visited = BTreeSet::from([(start_facts, start_resources)]);
        let mut expansions = 0_u32;
        let mut found = None;
        while let Some((facts, resources, path)) = queue.pop_front() {
            if target_facts.is_subset(&facts) { found = Some(path); break; }
            if expansions >= expansion_limit { break; }
            expansions += 1;
            for definition in catalog.iter() {
                if !definition.preconditions.is_subset(&facts) { continue; }
                if definition.resource_costs.iter().any(|(resource, cost)| resources.get(resource).copied().unwrap_or(0) < *cost) { continue; }
                let mut next_facts = facts.clone();
                for fact in &definition.remove_effects { next_facts.remove(fact); }
                next_facts.extend(definition.add_effects.iter().cloned());
                let mut next_resources = resources.clone();
                for (resource, cost) in &definition.resource_costs {
                    let available = next_resources.get(resource).copied().unwrap_or(0);
                    next_resources.insert(*resource, available - cost);
                }
                if visited.insert((next_facts.clone(), next_resources.clone())) {
                    let mut next_path = path.clone();
                    next_path.push(definition.id);
                    queue.push_back((next_facts, next_resources, next_path));
                }
            }
        }
        let actions = found.ok_or(ActionError::NoPlan { owner, expansions })?;
        let plan = ActionPlan { owner, goal, actions, planned_at: tick, expansions };
        self.npcs.get_mut(&owner).expect("state inserted").plan = Some(plan.clone());
        self.emit(ActionEventDraft { owner, tick, kind: ActionEventKind::Planned, execution_id: None, action_id: None, progress_ticks: 0, duration_ticks: 0, description: "deterministic action plan selected".into() })?;
        Ok(plan)
    }

    /// Starts exactly the next planned action after live precondition and
    /// resource checks. Costs are reserved by deducting them immediately;
    /// interruption refunds them, completion consumes them.
    pub fn start_next(
        &mut self, owner: NpcId, tick: SimInstant, catalog: &ActionCatalog,
        activities: &mut NpcActivityLedger,
    ) -> Result<Option<ActiveAction>, ActionError> {
        let state = self.npcs.get(&owner).ok_or(ActionError::UnknownNpc(owner))?;
        if state.active.is_some() { return Err(ActionError::AlreadyActive(owner)); }
        let plan = state.plan.clone().ok_or(ActionError::NoPlanStored(owner))?;
        let Some(action_id) = plan.actions.first().copied() else { return Ok(None); };
        let definition = catalog.get(action_id).ok_or(ActionError::UnknownAction(action_id))?.clone();
        let preconditions_hold = definition.preconditions.is_subset(&state.facts);
        let resources_available = definition.resource_costs.iter()
            .all(|(resource, cost)| state.resources.get(resource).copied().unwrap_or(0) >= *cost);
        let inventory_available = catalog.inventory_effects(action_id).iter()
            .filter(|effect| effect.kind == InventoryEffectKind::Consume)
            .all(|effect| state.inventory.get(&effect.item_id).copied().unwrap_or(0) >= effect.quantity);
        if !preconditions_hold || !resources_available || !inventory_available {
            self.npcs.get_mut(&owner).expect("state exists").plan = None;
            self.emit(ActionEventDraft {
                owner, tick, kind: ActionEventKind::Interrupted, execution_id: None,
                action_id: Some(action_id), progress_ticks: 0, duration_ticks: definition.duration_ticks,
                description: format!("discarded stale plan for {}", definition.name),
            })?;
            return Ok(None);
        }
        let execution_id = self.next_execution_id.checked_add(1).ok_or(ActionError::ExecutionIdExhausted)?;
        let activity = NpcActivity {
            id: execution_id, owner, kind: definition.activity, status: ActivityStatus::Performing,
            purpose: ActivityPurpose::Goal(plan.goal),
            started_tick: tick, last_progress_tick: tick, location: None, destination: None,
            progress_milli: 0, participants: BTreeSet::new(),
        };
        activities.begin(activity)?;
        let state = self.npcs.get_mut(&owner).expect("state exists");
        for (resource, cost) in &definition.resource_costs {
            let available = state.resources.get(resource).copied().unwrap_or(0);
            state.resources.insert(*resource, available - cost);
        }
        let active = ActiveAction {
            execution_id, owner, action_id, goal: plan.goal, started_tick: tick,
            last_advanced_tick: tick, progress_ticks: 0, duration_ticks: definition.duration_ticks,
            activity_id: execution_id,
        };
        state.active = Some(active.clone());
        self.next_execution_id = execution_id;
        self.emit(ActionEventDraft { owner, tick, kind: ActionEventKind::Started, execution_id: Some(execution_id), action_id: Some(action_id), progress_ticks: 0, duration_ticks: definition.duration_ticks, description: format!("started {}", definition.name) })?;
        Ok(Some(active))
    }

    /// Advances an action as an atomic domain transition. Action state,
    /// activity evidence, and goal progress publish together or not at all.
    pub fn advance(
        &mut self, owner: NpcId, tick: SimInstant, catalog: &ActionCatalog,
        activities: &mut NpcActivityLedger, goals: &mut GoalBook,
    ) -> Result<Option<ActionEvent>, ActionError> {
        let mut staged_runtime = self.clone();
        let mut staged_activities = activities.clone();
        let mut staged_goals = goals.clone();
        let event = staged_runtime.advance_staged(
            owner, tick, catalog, &mut staged_activities, &mut staged_goals,
        )?;
        *self = staged_runtime;
        *activities = staged_activities;
        *goals = staged_goals;
        Ok(event)
    }

    /// Advances one simulation tick. Preconditions are revalidated; no effects
    /// are applied until the final tick. A failed precondition interrupts and
    /// refunds reserved costs.
    fn advance_staged(
        &mut self, owner: NpcId, tick: SimInstant, catalog: &ActionCatalog,
        activities: &mut NpcActivityLedger, goals: &mut GoalBook,
    ) -> Result<Option<ActionEvent>, ActionError> {
        let Some(mut active) = self.npcs.get(&owner).and_then(|state| state.active.clone()) else { return Ok(None); };
        if tick <= active.last_advanced_tick { return Err(ActionError::TickNotAdvancing(owner)); }
        let definition = catalog.get(active.action_id).ok_or(ActionError::UnknownAction(active.action_id))?.clone();
        let state = self.npcs.get(&owner).expect("active state exists");
        if !definition.preconditions.is_subset(&state.facts) {
            for (resource, cost) in &definition.resource_costs {
                let current = self.npcs[&owner].resources.get(resource).copied().unwrap_or(0);
                self.npcs.get_mut(&owner).expect("state exists").resources.insert(*resource, current.saturating_add(*cost));
            }
            let interrupted_state = self.npcs.get_mut(&owner).expect("state exists");
            interrupted_state.active = None;
            interrupted_state.plan = None;
            activities.set_status(owner, tick, ActivityStatus::Interrupted, format!("{} interrupted: preconditions no longer hold", definition.name))?;
            let event = self.emit(ActionEventDraft { owner, tick, kind: ActionEventKind::Interrupted, execution_id: Some(active.execution_id), action_id: Some(active.action_id), progress_ticks: active.progress_ticks, duration_ticks: active.duration_ticks, description: "live precondition invalidated the action".into() })?;
            return Ok(Some(event));
        }
        let elapsed_ticks = tick.ticks().saturating_sub(active.last_advanced_tick.ticks())
            .min(u64::from(u32::MAX)) as u32;
        active.progress_ticks = active.progress_ticks.saturating_add(elapsed_ticks).min(active.duration_ticks);
        active.last_advanced_tick = tick;
        let progress = ((u64::from(active.progress_ticks) * 1_000) / u64::from(active.duration_ticks)) as u16;
        activities.advance(owner, tick, progress, None, format!("{} in progress", definition.name))?;
        if active.progress_ticks < active.duration_ticks {
            self.npcs.get_mut(&owner).expect("state exists").active = Some(active.clone());
            let event = self.emit(ActionEventDraft { owner, tick, kind: ActionEventKind::Progressed, execution_id: Some(active.execution_id), action_id: Some(active.action_id), progress_ticks: active.progress_ticks, duration_ticks: active.duration_ticks, description: format!("{} progressing", definition.name) })?;
            return Ok(Some(event));
        }
        let state = self.npcs.get_mut(&owner).expect("state exists");
        for fact in &definition.remove_effects { state.facts.remove(fact); }
        state.facts.extend(definition.add_effects.iter().cloned());
        for effect in catalog.inventory_effects(active.action_id) {
            let current = state.inventory.get(&effect.item_id).copied().unwrap_or(0);
            let next = match effect.kind {
                InventoryEffectKind::Consume => current.checked_sub(effect.quantity).ok_or(ActionError::InventoryUnderflow(effect.item_id))?,
                InventoryEffectKind::Produce => current.checked_add(effect.quantity).ok_or(ActionError::InventoryOverflow(effect.item_id))?,
            };
            if next == 0 {
                state.inventory.remove(&effect.item_id);
                state.facts.remove(&inventory_available_fact(effect.item_id));
            } else {
                state.inventory.insert(effect.item_id, next);
                state.facts.insert(inventory_available_fact(effect.item_id));
            }
        }
        for effect in catalog.need_effects(active.action_id) {
            let current = state.needs.get(&effect.need).copied()
                .ok_or(ActionError::NeedNotInitialized(effect.need))?;
            let next = i32::from(current) + i32::from(effect.delta_milli);
            if !(0..=1_000).contains(&next) { return Err(ActionError::NeedOutOfRange); }
            state.needs.insert(effect.need, next as u16);
        }
        // This path runs only after the declared inventory debit above succeeded.
        for consumption in catalog.consumption_effects(active.action_id) {
            for effect in &consumption.need_effects {
                let current = state.needs.get(&effect.need).copied()
                    .ok_or(ActionError::NeedNotInitialized(effect.need))?;
                let next = i32::from(current) + i32::from(effect.delta_milli);
                if !(0..=1_000).contains(&next) { return Err(ActionError::NeedOutOfRange); }
                state.needs.insert(effect.need, next as u16);
            }
        }
        state.active = None;
        state.completed_executions.insert(active.execution_id);
        let plan_finished = if let Some(plan) = state.plan.as_mut() {
            if plan.actions.first() == Some(&active.action_id) { plan.actions.remove(0); }
            plan.actions.is_empty()
        } else { false };
        if plan_finished { state.plan = None; }
        let current_goal_progress = goals.get(active.goal)
            .ok_or_else(|| ActionError::GoalUpdateFailed(format!("goal {:?} disappeared during execution", active.goal)))?
            .progress_milli;
        let combined_goal_progress = current_goal_progress.saturating_add(definition.goal_progress_milli).min(1_000);
        goals.update_progress(active.goal, combined_goal_progress, None)
            .map_err(|error| ActionError::GoalUpdateFailed(error.to_string()))?;
        activities.set_status(owner, tick, ActivityStatus::Completed, format!("{} completed", definition.name))?;
        let event = self.emit(ActionEventDraft { owner, tick, kind: ActionEventKind::Completed, execution_id: Some(active.execution_id), action_id: Some(active.action_id), progress_ticks: active.progress_ticks, duration_ticks: active.duration_ticks, description: format!("{} completed; effects committed", definition.name) })?;
        Ok(Some(event))
    }

    fn emit(&mut self, draft: ActionEventDraft) -> Result<ActionEvent, ActionError> {
        let next = self.next_event_id.get(&draft.owner).copied().unwrap_or(1);
        let following = next.checked_add(1).ok_or(ActionError::EventIdExhausted(draft.owner))?;
        if draft.description.trim().is_empty() { return Err(ActionError::EmptyDescription); }
        let event = ActionEvent {
            id: next, owner: draft.owner, tick: draft.tick, kind: draft.kind,
            execution_id: draft.execution_id, action_id: draft.action_id,
            progress_ticks: draft.progress_ticks, duration_ticks: draft.duration_ticks,
            description: draft.description,
        };
        self.events.insert((draft.owner, next), event.clone());
        self.next_event_id.insert(draft.owner, following);
        Ok(event)
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ActionError {
    #[error("action definition {0:?} is invalid")] InvalidDefinition(ActionId),
    #[error("action definition {0:?} already exists")] DuplicateDefinition(ActionId),
    #[error("goal-to-action target binding is invalid")] InvalidGoalBinding,
    #[error("goal-to-object capability binding is invalid")] InvalidObjectGoalBinding,
    #[error("goal category {0} already has an object capability binding")] DuplicateObjectGoalBinding(String),
    #[error("inventory effect is invalid")] InvalidInventoryEffect,
    #[error("action {0:?} already has inventory effects bound")] DuplicateInventoryBinding(ActionId),
    #[error("inventory item {0} quantity would become negative")] InventoryUnderflow(u64),
    #[error("inventory item {0} quantity overflowed")] InventoryOverflow(u64),
    #[error("need effect is invalid")] InvalidNeedEffect,
    #[error("consumption effects must match a declared inventory debit and negative pressure deltas")]
    InvalidConsumptionEffect,
    #[error("action {0:?} already has need effects bound")] DuplicateNeedBinding(ActionId),
    #[error("need level is outside the fixed 0..=1,000 range")] NeedOutOfRange,
    #[error("need {0:?} has no initialized state")] NeedNotInitialized(NeedKind),
    #[error("need-goal binding is invalid")] InvalidNeedGoalBinding,
    #[error("shopping profile binding is invalid")] InvalidShoppingProfileBinding,
    #[error("shopping profile for goal category {0} already exists")] DuplicateShoppingProfileBinding(String),
    #[error("need-goal category {0} is already bound")] DuplicateNeedGoalBinding(String),
    #[error("object need effects for capability {0:?} are already bound")] DuplicateObjectNeedBinding(crate::WorldObjectId),
    #[error("world-object completion identity is invalid")] InvalidObjectCompletion,
    #[error("goal category {0} already has an action target binding")] DuplicateGoalBinding(String),
    #[error("NPC {0:?} action state is in use")] StateInUse(NpcId),
    #[error("NPC {0:?} has no action state")] UnknownNpc(NpcId),
    #[error("NPC {0:?} already has an active action")] AlreadyActive(NpcId),
    #[error("NPC {0:?} has no stored action plan")] NoPlanStored(NpcId),
    #[error("action {0:?} does not exist")] UnknownAction(ActionId),
    #[error("no action plan found for NPC {owner:?} after {expansions} expansions")] NoPlan { owner: NpcId, expansions: u32 },
    #[error("action planning expansion limit must be nonzero")] ExpansionLimitZero,
    #[error("action planning target facts are invalid")] InvalidTarget,
    #[error("symbolic fact must not be empty")] EmptyFact,
    #[error("action {0:?} preconditions changed before start")] PreconditionsChanged(ActionId),
    #[error("action {0:?} resources are unavailable")] InsufficientResources(ActionId),
    #[error("action tick did not advance for NPC {0:?}")] TickNotAdvancing(NpcId),
    #[error("action execution ID space exhausted")] ExecutionIdExhausted,
    #[error("action event ID space exhausted for NPC {0:?}")] EventIdExhausted(NpcId),
    #[error("action event description must not be empty")] EmptyDescription,
    #[error("action {0:?} was already completed")] DuplicateCompletion(u64),
    #[error(transparent)] Activity(#[from] crate::ActivityError),
    #[error("goal progress update failed: {0}")] GoalUpdateFailed(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GoalStatus, NpcGoal};

    fn catalog() -> ActionCatalog {
        let mut catalog = ActionCatalog::default();
        catalog.register(ActionDefinition {
            id: ActionId(1), name: "prepare ingredients".into(), activity: ActivityKind::Custom,
            duration_ticks: 2, preconditions: BTreeSet::from(["has_food".into()]),
            add_effects: BTreeSet::from(["meal_ready".into()]), remove_effects: BTreeSet::new(),
            resource_costs: BTreeMap::from([(ResourceId(1), 1)]), goal_progress_milli: 1_000,
        }).unwrap();
        catalog
    }
    fn goals() -> GoalBook {
        let mut goals = GoalBook::default();
        goals.add(NpcGoal {
            id: GoalId(1), owner: NpcId(1), category: "eat".into(), priority_milli: 100,
            created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None,
            progress_milli: 0, confidence_milli: 900, dependencies: vec![], related_entities: vec![],
            status: GoalStatus::Active,
        }).unwrap();
        goals
    }

    #[test]
    fn planner_finds_shortest_deterministic_resource_feasible_plan() {
        let catalog = catalog();
        let mut runtime = ActionRuntime::default();
        runtime.set_initial_state(NpcId(1), BTreeSet::from(["has_food".into()]), BTreeMap::from([(ResourceId(1), 1)])).unwrap();
        let plan = runtime.plan(NpcId(1), GoalId(1), &BTreeSet::from(["meal_ready".into()]), SimInstant::ZERO, &catalog, 32).unwrap();
        assert_eq!(plan.actions, vec![ActionId(1)]);
    }

    #[test]
    fn action_executes_over_multiple_ticks_and_commits_effect_once() {
        let catalog = catalog();
        let mut runtime = ActionRuntime::default();
        runtime.set_initial_state(NpcId(1), BTreeSet::from(["has_food".into()]), BTreeMap::from([(ResourceId(1), 1)])).unwrap();
        runtime.plan(NpcId(1), GoalId(1), &BTreeSet::from(["meal_ready".into()]), SimInstant::ZERO, &catalog, 32).unwrap();
        let mut activities = NpcActivityLedger::default();
        let mut goals = goals();
        runtime.start_next(NpcId(1), SimInstant::from_ticks(1), &catalog, &mut activities).unwrap();
        runtime.advance(NpcId(1), SimInstant::from_ticks(2), &catalog, &mut activities, &mut goals).unwrap();
        assert!(!runtime.state(NpcId(1)).unwrap().facts.contains("meal_ready"));
        runtime.advance(NpcId(1), SimInstant::from_ticks(3), &catalog, &mut activities, &mut goals).unwrap();
        assert!(runtime.state(NpcId(1)).unwrap().facts.contains("meal_ready"));
        assert_eq!(goals.get(GoalId(1)).unwrap().status, GoalStatus::Completed);
        assert_eq!(activities.history(NpcId(1)).count(), 1);
        assert!(runtime.state(NpcId(1)).unwrap().plan.is_none());
    }


    #[test]
    fn completed_action_commits_concrete_inventory_consumption_and_production() {
        let mut catalog = catalog();
        catalog.bind_inventory_effects(ActionId(1), vec![
            InventoryEffect { item_id: 10, quantity: 1, kind: InventoryEffectKind::Consume },
            InventoryEffect { item_id: 20, quantity: 1, kind: InventoryEffectKind::Produce },
        ]).unwrap();
        let mut runtime = ActionRuntime::default();
        runtime.set_initial_state(NpcId(1), BTreeSet::from(["has_food".into()]), BTreeMap::from([(ResourceId(1), 1)])).unwrap();
        runtime.set_inventory(NpcId(1), BTreeMap::from([(10, 2)])).unwrap();
        runtime.plan(NpcId(1), GoalId(1), &BTreeSet::from(["meal_ready".into()]), SimInstant::ZERO, &catalog, 32).unwrap();
        let mut activities = NpcActivityLedger::default();
        let mut goals = goals();
        runtime.start_next(NpcId(1), SimInstant::from_ticks(1), &catalog, &mut activities).unwrap();
        runtime.advance(NpcId(1), SimInstant::from_ticks(3), &catalog, &mut activities, &mut goals).unwrap();
        assert_eq!(runtime.state(NpcId(1)).unwrap().inventory, BTreeMap::from([(10, 1), (20, 1)]));
    }

    #[test]
    fn catalog_declared_need_effect_is_applied_only_on_action_completion() {
        let mut catalog = catalog();
        catalog.bind_need_effects(ActionId(1), vec![
            NeedEffect { need: NeedKind::Energy, delta_milli: 250 },
            NeedEffect { need: NeedKind::Hunger, delta_milli: -100 },
        ]).unwrap();
        let mut runtime = ActionRuntime::default();
        runtime.set_initial_state(NpcId(1), BTreeSet::from(["has_food".into()]), BTreeMap::from([(ResourceId(1), 1)])).unwrap();
        runtime.set_initial_needs(NpcId(1), BTreeMap::from([
            (NeedKind::Energy, 300), (NeedKind::Hunger, 400),
        ])).unwrap();
        runtime.plan(NpcId(1), GoalId(1), &BTreeSet::from(["meal_ready".into()]), SimInstant::ZERO, &catalog, 32).unwrap();
        let mut activities = NpcActivityLedger::default();
        let mut goals = goals();
        runtime.start_next(NpcId(1), SimInstant::from_ticks(1), &catalog, &mut activities).unwrap();
        runtime.advance(NpcId(1), SimInstant::from_ticks(2), &catalog, &mut activities, &mut goals).unwrap();
        assert_eq!(runtime.state(NpcId(1)).unwrap().needs[&NeedKind::Energy], 300);
        runtime.advance(NpcId(1), SimInstant::from_ticks(3), &catalog, &mut activities, &mut goals).unwrap();
        assert_eq!(runtime.state(NpcId(1)).unwrap().needs[&NeedKind::Energy], 550);
        assert_eq!(runtime.state(NpcId(1)).unwrap().needs[&NeedKind::Hunger], 300);
    }

    #[test]
    fn need_effect_requires_initialized_need_and_rejects_saturation_overflow() {
        let mut catalog = catalog();
        catalog.bind_need_effects(ActionId(1), vec![
            NeedEffect { need: NeedKind::Energy, delta_milli: 100 },
        ]).unwrap();
        let mut runtime = ActionRuntime::default();
        runtime.set_initial_state(NpcId(1), BTreeSet::from(["has_food".into()]), BTreeMap::from([(ResourceId(1), 1)])).unwrap();
        runtime.set_initial_needs(NpcId(1), BTreeMap::from([(NeedKind::Energy, 950)])).unwrap();
        runtime.plan(NpcId(1), GoalId(1), &BTreeSet::from(["meal_ready".into()]), SimInstant::ZERO, &catalog, 32).unwrap();
        let mut activities = NpcActivityLedger::default();
        let mut goals = goals();
        runtime.start_next(NpcId(1), SimInstant::from_ticks(1), &catalog, &mut activities).unwrap();
        let before_runtime = runtime.clone();
        let before_activities = activities.clone();
        let before_goals = goals.clone();
        let error = runtime.advance(NpcId(1), SimInstant::from_ticks(3), &catalog, &mut activities, &mut goals).unwrap_err();
        assert_eq!(error, ActionError::NeedOutOfRange);
        assert_eq!(runtime, before_runtime, "failed need effects must not partially publish action state");
        assert_eq!(activities, before_activities, "failed need effects must not publish activity evidence");
        assert_eq!(goals, before_goals, "failed need effects must not publish goal progress");
    }

    #[test]
    fn object_completion_transfers_taken_item_and_records_idempotent_fact() {
        let mut runtime = ActionRuntime::default();
        runtime.apply_object_completion(NpcId(7), 11, 900, crate::InteractionCapability::Take).unwrap();
        let state = runtime.state(NpcId(7)).unwrap();
        assert_eq!(state.inventory.get(&900), Some(&1));
        assert!(state.facts.contains("object/900/interaction/take"));
        runtime.apply_object_completion(NpcId(7), 11, 900, crate::InteractionCapability::Take).unwrap();
        assert_eq!(runtime.state(NpcId(7)).unwrap().inventory.get(&900), Some(&1));
    }

    #[test]
    fn purchased_inventory_delivery_is_idempotent_and_conflicts_are_rejected() {
        let mut runtime = ActionRuntime::default();
        runtime.deliver_inventory(NpcId(7), 55, 900, 3).unwrap();
        runtime.deliver_inventory(NpcId(7), 55, 900, 3).unwrap();
        assert_eq!(runtime.state(NpcId(7)).unwrap().inventory.get(&900), Some(&3));
        assert_eq!(
            runtime.deliver_inventory(NpcId(7), 55, 901, 3),
            Err(ActionError::InvalidInventoryEffect),
        );
        assert_eq!(runtime.state(NpcId(7)).unwrap().inventory.get(&900), Some(&3));
    }

    #[test]
    fn invalidated_precondition_interrupts_and_refunds_reserved_resources() {
        let catalog = catalog();
        let mut runtime = ActionRuntime::default();
        runtime.set_initial_state(NpcId(1), BTreeSet::from(["has_food".into()]), BTreeMap::from([(ResourceId(1), 1)])).unwrap();
        runtime.plan(NpcId(1), GoalId(1), &BTreeSet::from(["meal_ready".into()]), SimInstant::ZERO, &catalog, 32).unwrap();
        let mut activities = NpcActivityLedger::default();
        runtime.start_next(NpcId(1), SimInstant::from_ticks(1), &catalog, &mut activities).unwrap();
        runtime.npcs.get_mut(&NpcId(1)).unwrap().facts.clear();
        let mut goals = goals();
        runtime.advance(NpcId(1), SimInstant::from_ticks(2), &catalog, &mut activities, &mut goals).unwrap();
        assert_eq!(runtime.state(NpcId(1)).unwrap().resources.get(&ResourceId(1)), Some(&1));
        assert_eq!(activities.history(NpcId(1)).next().unwrap().status, ActivityStatus::Interrupted);
        assert!(!runtime.state(NpcId(1)).unwrap().facts.contains("meal_ready"));
        assert!(runtime.state(NpcId(1)).unwrap().plan.is_none());
    }

    #[test]
    fn configured_consumption_satisfies_needs_only_after_exact_inventory_debit() {
        let mut catalog = ActionCatalog::default();
        catalog.register(ActionDefinition {
            id: ActionId(77), name: "eat stored meal".into(),
            activity: ActivityKind::Custom, duration_ticks: 1,
            preconditions: BTreeSet::from(["meal_available".into()]),
            add_effects: BTreeSet::from(["meal_consumed".into()]),
            remove_effects: BTreeSet::new(), resource_costs: BTreeMap::new(),
            goal_progress_milli: 1_000,
        }).unwrap();
        catalog.bind_inventory_effects(ActionId(77), vec![InventoryEffect {
            item_id: 400, quantity: 1, kind: InventoryEffectKind::Consume,
        }]).unwrap();
        catalog.bind_consumption_effects(ActionId(77), vec![ConsumptionEffect {
            item_id: 400, quantity: 1,
            need_effects: vec![NeedEffect { need: NeedKind::Hunger, delta_milli: -500 }],
        }]).unwrap();

        let owner = NpcId(77);
        let mut runtime = ActionRuntime::default();
        runtime.set_initial_state(owner, BTreeSet::from(["meal_available".into()]), BTreeMap::new()).unwrap();
        runtime.set_inventory(owner, BTreeMap::from([(400, 1)])).unwrap();
        runtime.set_initial_needs(owner, BTreeMap::from([(NeedKind::Hunger, 700)])).unwrap();
        let mut goals = GoalBook::default();
        goals.add(NpcGoal {
            id: GoalId(77), owner, category: "eat".into(), priority_milli: 100,
            created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO,
            deadline_tick: None, progress_milli: 0, confidence_milli: 1_000,
            dependencies: Vec::new(), related_entities: Vec::new(), status: GoalStatus::Active,
        }).unwrap();
        runtime.plan(owner, GoalId(77), &BTreeSet::from(["meal_consumed".into()]),
            SimInstant::ZERO, &catalog, 8).unwrap();
        let mut activities = NpcActivityLedger::default();
        runtime.start_next(owner, SimInstant::from_ticks(1), &catalog, &mut activities).unwrap();
        runtime.advance(owner, SimInstant::from_ticks(2), &catalog, &mut activities, &mut goals).unwrap();
        let state = runtime.state(owner).unwrap();
        assert_eq!(state.inventory.get(&400), None);
        assert_eq!(state.needs.get(&NeedKind::Hunger), Some(&200));
        assert!(state.facts.contains("meal_consumed"));
    }

    #[test]
    fn consumption_binding_rejects_need_effect_without_matching_inventory_debit() {
        let mut catalog = ActionCatalog::default();
        catalog.register(ActionDefinition {
            id: ActionId(78), name: "pretend to eat".into(),
            activity: ActivityKind::Custom, duration_ticks: 1,
            preconditions: BTreeSet::new(), add_effects: BTreeSet::new(),
            remove_effects: BTreeSet::new(), resource_costs: BTreeMap::new(),
            goal_progress_milli: 0,
        }).unwrap();
        assert_eq!(
            catalog.bind_consumption_effects(ActionId(78), vec![ConsumptionEffect {
                item_id: 400, quantity: 1,
                need_effects: vec![NeedEffect { need: NeedKind::Hunger, delta_milli: 500 }],
            }]),
            Err(ActionError::InvalidConsumptionEffect),
        );
    }

}
