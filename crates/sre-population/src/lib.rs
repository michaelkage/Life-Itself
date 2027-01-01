//! Deterministic NPC population state and cross-LOD execution primitives.
//!
//! This crate owns symbolic life state: goals, routines, travel, presence and
//! population execution policy. Rendering, navigation and physical movement are
//! supplied by host adapters; no location or route is inferred here.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use sre_core::{EntityId, SimInstant};
use sre_economy::{AccountId, ApplyOutcome, Ledger, LedgerTransaction, Posting, Side, TransactionId};
use thiserror::Error;
mod household_finance;
pub use household_finance::{HouseholdFinancialAssessment, HouseholdFinancialCondition, HouseholdHardshipPolicy};

pub mod activity;
pub use activity::*;
pub mod actions;
pub use actions::*;
pub mod objects;
pub use objects::*;
pub mod adapters;
pub use adapters::*;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NpcId(pub u64);
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GoalId(pub u64);
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HouseholdId(pub u64);
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LocationId(pub u64);
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RouteEdgeId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum LifeStage { Infant, Child, Adolescent, YoungAdult, Adult, Senior }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PopulationTier { Full, Standard, Background, Dormant }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum GoalStatus { Active, Completed, Failed, Abandoned, Blocked }
impl GoalStatus {
    fn terminal(self) -> bool { matches!(self, Self::Completed | Self::Failed | Self::Abandoned) }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcGoal {
    pub id: GoalId,
    pub owner: NpcId,
    pub category: String,
    pub priority_milli: u32,
    pub created_tick: SimInstant,
    pub review_tick: SimInstant,
    pub deadline_tick: Option<SimInstant>,
    pub progress_milli: u16,
    pub confidence_milli: u16,
    pub dependencies: Vec<GoalId>,
    pub related_entities: Vec<EntityId>,
    pub status: GoalStatus,
}
impl NpcGoal {
    pub fn validate(&self) -> Result<(), PopulationError> {
        if self.category.trim().is_empty() { return Err(PopulationError::EmptyGoalCategory); }
        if self.progress_milli > 1_000 || self.confidence_milli > 1_000 { return Err(PopulationError::InvalidGoalScale); }
        if self.deadline_tick.is_some_and(|deadline| deadline < self.created_tick) { return Err(PopulationError::DeadlineBeforeCreation); }
        if self.dependencies.contains(&self.id) { return Err(PopulationError::SelfDependentGoal(self.id)); }
        let unique: BTreeSet<_> = self.dependencies.iter().copied().collect();
        if unique.len() != self.dependencies.len() { return Err(PopulationError::DuplicateGoalDependency(self.id)); }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GoalEvaluation { pub goal_id: GoalId, pub actionable: bool, pub score_milli: u64, pub reason: GoalBlockReason }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum GoalBlockReason { Ready, NotActive, WaitingForPrerequisite, PrerequisiteFailed }

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct GoalBook { goals: BTreeMap<GoalId, NpcGoal> }
impl GoalBook {
    pub fn add(&mut self, goal: NpcGoal) -> Result<(), PopulationError> {
        goal.validate()?;
        let id = goal.id;
        if self.goals.contains_key(&id) { return Err(PopulationError::DuplicateGoal(id)); }
        self.goals.insert(id, goal);
        if let Err(error) = self.validate_graph() { self.goals.remove(&id); return Err(error); }
        Ok(())
    }
    fn validate_graph(&self) -> Result<(), PopulationError> {
        for goal in self.goals.values() {
            for dependency in &goal.dependencies {
                if !self.goals.contains_key(dependency) { return Err(PopulationError::UnknownGoalDependency { goal: goal.id, dependency: *dependency }); }
            }
        }
        fn visit(id: GoalId, goals: &BTreeMap<GoalId, NpcGoal>, visiting: &mut BTreeSet<GoalId>, visited: &mut BTreeSet<GoalId>) -> Result<(), PopulationError> {
            if visiting.contains(&id) { return Err(PopulationError::GoalDependencyCycle(id)); }
            if visited.contains(&id) { return Ok(()); }
            visiting.insert(id);
            for dependency in &goals[&id].dependencies { visit(*dependency, goals, visiting, visited)?; }
            visiting.remove(&id);
            visited.insert(id);
            Ok(())
        }
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        for id in self.goals.keys() { visit(*id, &self.goals, &mut visiting, &mut visited)?; }
        Ok(())
    }
    pub fn get(&self, id: GoalId) -> Option<&NpcGoal> { self.goals.get(&id) }
    pub fn get_mut(&mut self, id: GoalId) -> Option<&mut NpcGoal> { self.goals.get_mut(&id) }
    pub fn iter(&self) -> impl Iterator<Item = &NpcGoal> { self.goals.values() }
    pub fn evaluate(&self, id: GoalId, tick: SimInstant, experience_adjustment_milli: i16) -> Result<GoalEvaluation, PopulationError> {
        let goal = self.goals.get(&id).ok_or(PopulationError::UnknownGoal(id))?;
        if goal.status != GoalStatus::Active { return Ok(GoalEvaluation { goal_id: id, actionable: false, score_milli: 0, reason: GoalBlockReason::NotActive }); }
        let mut waiting = false;
        for dependency in &goal.dependencies {
            let dep = self.goals.get(dependency).ok_or(PopulationError::UnknownGoalDependency { goal: id, dependency: *dependency })?;
            if matches!(dep.status, GoalStatus::Failed | GoalStatus::Abandoned | GoalStatus::Blocked) {
                return Ok(GoalEvaluation { goal_id: id, actionable: false, score_milli: 0, reason: GoalBlockReason::PrerequisiteFailed });
            }
            waiting |= dep.status != GoalStatus::Completed;
        }
        if waiting { return Ok(GoalEvaluation { goal_id: id, actionable: false, score_milli: 0, reason: GoalBlockReason::WaitingForPrerequisite }); }
        let urgency = if let Some(deadline) = goal.deadline_tick {
            let horizon = deadline.ticks().saturating_sub(goal.created_tick.ticks()).max(1);
            let elapsed = tick.ticks().saturating_sub(goal.created_tick.ticks()).min(horizon);
            1_000_u64 + 1_000_u64.saturating_mul(elapsed) / horizon
        } else { 1_000 };
        let confidence = 500_u64 + u64::from(goal.confidence_milli) / 2;
        let progress = 1_000_u64 - u64::from(goal.progress_milli) / 4;
        let adjustment = (1_000_i64 + i64::from(experience_adjustment_milli)).clamp(750, 1_250) as u64;
        let score = u64::from(goal.priority_milli).saturating_mul(confidence).saturating_mul(urgency).saturating_mul(progress).saturating_mul(adjustment) / 1_000_000_000_000_u64;
        Ok(GoalEvaluation { goal_id: id, actionable: true, score_milli: score, reason: GoalBlockReason::Ready })
    }
    pub fn choose(&self, owner: NpcId, tick: SimInstant) -> Result<Option<GoalEvaluation>, PopulationError> {
        let mut best: Option<GoalEvaluation> = None;
        for goal in self.goals.values().filter(|goal| goal.owner == owner) {
            let candidate = self.evaluate(goal.id, tick, 0)?;
            if candidate.actionable && best.is_none_or(|current| candidate.score_milli > current.score_milli || (candidate.score_milli == current.score_milli && candidate.goal_id < current.goal_id)) { best = Some(candidate); }
        }
        Ok(best)
    }
    pub fn update_progress(&mut self, id: GoalId, progress_milli: u16, confidence_milli: Option<u16>) -> Result<(), PopulationError> {
        if progress_milli > 1_000 || confidence_milli.is_some_and(|value| value > 1_000) { return Err(PopulationError::InvalidGoalScale); }
        let goal = self.goals.get_mut(&id).ok_or(PopulationError::UnknownGoal(id))?;
        if goal.status.terminal() || goal.status == GoalStatus::Blocked { return Err(PopulationError::GoalNotMutable(id)); }
        goal.progress_milli = progress_milli;
        if let Some(value) = confidence_milli { goal.confidence_milli = value; }
        if progress_milli == 1_000 { goal.status = GoalStatus::Completed; }
        Ok(())
    }
    pub fn set_status(&mut self, id: GoalId, status: GoalStatus) -> Result<(), PopulationError> {
        let goal = self.goals.get_mut(&id).ok_or(PopulationError::UnknownGoal(id))?;
        if goal.status.terminal() || status == GoalStatus::Blocked { return Err(PopulationError::GoalNotMutable(id)); }
        goal.status = status;
        if status == GoalStatus::Completed { goal.progress_milli = 1_000; }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineBlock { pub id: u64, pub owner: NpcId, pub start_minute: u16, pub end_minute: u16, pub activity: String, pub location: Option<LocationId> }
impl RoutineBlock {
    fn validate(&self) -> Result<(), PopulationError> {
        if self.start_minute >= self.end_minute || self.end_minute > 1_440 || self.activity.trim().is_empty() { return Err(PopulationError::InvalidRoutine(self.id)); }
        Ok(())
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineBook { blocks: BTreeMap<u64, RoutineBlock> }
impl RoutineBook {
    pub fn add(&mut self, block: RoutineBlock) -> Result<(), PopulationError> {
        block.validate()?;
        if self.blocks.contains_key(&block.id) { return Err(PopulationError::DuplicateRoutine(block.id)); }
        if self.blocks.values().any(|existing| existing.owner == block.owner && existing.start_minute < block.end_minute && block.start_minute < existing.end_minute) { return Err(PopulationError::OverlappingRoutine(block.owner)); }
        self.blocks.insert(block.id, block);
        Ok(())
    }
    pub fn active_at(&self, owner: NpcId, minute: u16) -> Option<&RoutineBlock> {
        self.blocks.values().find(|block| block.owner == owner && block.start_minute <= minute && minute < block.end_minute)
    }
}


/// A recurring activity intent. Outcome uncertainty is supplied explicitly
/// by the world driver, never sampled inside the population domain.
/// Observer-specific trust, updated only by explicit interaction evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TrustDirection { Build, Damage }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SocialInteraction {
    pub id: u64,
    pub observer: NpcId,
    pub target: NpcId,
    pub direction: TrustDirection,
    pub strength_milli: u16,
    pub observed_tick: SimInstant,
    pub context: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SocialTrustState {
    pub observer: NpcId,
    pub target: NpcId,
    pub trust_milli: u16,
    pub interaction_ids: Vec<u64>,
    pub last_updated_tick: SimInstant,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SocialTrustLedger {
    interactions: BTreeMap<u64, SocialInteraction>,
    priors: BTreeMap<(NpcId, NpcId), u16>,
}
impl SocialTrustLedger {
    pub fn set_prior(&mut self, observer: NpcId, target: NpcId, trust_milli: u16) -> Result<(), PopulationError> {
        if observer == target || trust_milli > 1_000 || self.interactions.values().any(|item| (item.observer, item.target) == (observer, target)) {
            return Err(PopulationError::InvalidSocialTrustPrior);
        }
        self.priors.insert((observer, target), trust_milli);
        Ok(())
    }
    pub fn add_many(&mut self, items: &[SocialInteraction]) -> Result<Vec<SocialTrustState>, PopulationError> {
        let mut seen = BTreeSet::new();
        for item in items {
            if item.observer == item.target || item.strength_milli > 1_000 || item.context.trim().is_empty()
                || !seen.insert(item.id) {
                return Err(PopulationError::InvalidSocialInteraction(item.id));
            }
            if let Some(existing) = self.interactions.get(&item.id) {
                if existing != item { return Err(PopulationError::ConflictingSocialInteraction(item.id)); }
            }
        }
        let mut ordered = items.to_vec();
        ordered.sort_by_key(|item| (item.observed_tick, item.id));
        for item in ordered { self.interactions.entry(item.id).or_insert(item); }
        let pairs: BTreeSet<_> = items.iter().map(|item| (item.observer, item.target)).collect();
        Ok(pairs.into_iter().map(|(observer, target)| self.get(observer, target)).collect())
    }
    pub fn get(&self, observer: NpcId, target: NpcId) -> SocialTrustState {
        let mut trust = self.priors.get(&(observer, target)).copied().unwrap_or(500);
        let mut relevant: Vec<_> = self.interactions.values().filter(|item| item.observer == observer && item.target == target).collect();
        relevant.sort_by_key(|item| (item.observed_tick, item.id));
        let mut last_updated_tick = SimInstant::ZERO;
        let mut ids = Vec::with_capacity(relevant.len());
        for item in relevant {
            let target_value = if item.direction == TrustDirection::Build { 1_000_i64 } else { 0 };
            let delta = (target_value - i64::from(trust)) * i64::from(item.strength_milli) / 1_000;
            trust = (i64::from(trust) + delta).clamp(0, 1_000) as u16;
            last_updated_tick = item.observed_tick;
            ids.push(item.id);
        }
        SocialTrustState { observer, target, trust_milli: trust, interaction_ids: ids, last_updated_tick }
    }
    pub fn trust_at(&self, observer: NpcId, target: NpcId, tick: SimInstant) -> u16 {
        if observer == target { return 500; }
        let mut trust = self.priors.get(&(observer, target)).copied().unwrap_or(500);
        let mut relevant: Vec<_> = self.interactions.values().filter(|item| item.observer == observer && item.target == target && item.observed_tick <= tick).collect();
        relevant.sort_by_key(|item| (item.observed_tick, item.id));
        for item in relevant {
            let target_value = if item.direction == TrustDirection::Build { 1_000_i64 } else { 0 };
            let delta = (target_value - i64::from(trust)) * i64::from(item.strength_milli) / 1_000;
            trust = (i64::from(trust) + delta).clamp(0, 1_000) as u16;
        }
        trust
    }
    pub fn interactions(&self) -> impl Iterator<Item = &SocialInteraction> { self.interactions.values() }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineDefinition {
    pub id: u64,
    pub owner: NpcId,
    pub start_minute: u16,
    pub end_minute: u16,
    pub activity: String,
    pub location: Option<LocationId>,
    pub priority_milli: u16,
    pub flexibility_minutes: u16,
    pub fallback_activity: Option<String>,
    pub fallback_location: Option<LocationId>,
}
impl RoutineDefinition {
    pub fn validate(&self) -> Result<(), PopulationError> {
        if self.start_minute >= self.end_minute || self.end_minute > 1_440
            || self.activity.trim().is_empty() || self.priority_milli > 1_000
            || self.fallback_activity.as_ref().is_some_and(|value| value.trim().is_empty()) {
            return Err(PopulationError::InvalidRoutine(self.id));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RoutineDisruptionKind { Traffic, Weather, AlarmFailure, LowMotivation, UnexpectedEvent, LocationAvoidance, Illness, SocialObligation }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineDisruption {
    pub id: u64,
    pub owner: NpcId,
    pub kind: RoutineDisruptionKind,
    pub severity_milli: u16,
    pub start_minute: u16,
    pub end_minute: u16,
    pub affected_location: Option<LocationId>,
    pub delay_minutes: u16,
    pub alternative_activity: Option<String>,
    pub alternative_location: Option<LocationId>,
}
impl RoutineDisruption {
    pub fn validate(&self) -> Result<(), PopulationError> {
        if self.severity_milli > 1_000 || self.start_minute >= self.end_minute || self.end_minute > 1_440
            || self.alternative_activity.as_ref().is_some_and(|value| value.trim().is_empty()) {
            return Err(PopulationError::InvalidRoutineDisruption(self.id));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RoutineOutcome { OnTime, Delayed, Redirected, Missed }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineResolution {
    pub routine_id: u64,
    pub owner: NpcId,
    pub intended_activity: String,
    pub intended_location: Option<LocationId>,
    pub actual_activity: String,
    pub actual_location: Option<LocationId>,
    pub outcome: RoutineOutcome,
    pub delay_minutes: u16,
    pub disruption_ids: Vec<u64>,
}
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct RoutineExecutionId { pub routine_id: u64, pub tick: SimInstant }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineExecution {
    pub execution_id: RoutineExecutionId,
    pub tick: SimInstant,
    pub minute_of_day: u16,
    pub outcome_sample_milli: u16,
    pub disruption_signature: Vec<RoutineDisruption>,
    pub resolution: RoutineResolution,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutinePlanBook { definitions: BTreeMap<u64, RoutineDefinition> }
impl RoutinePlanBook {
    pub fn add(&mut self, definition: RoutineDefinition) -> Result<(), PopulationError> {
        definition.validate()?;
        if self.definitions.contains_key(&definition.id) { return Err(PopulationError::DuplicateRoutine(definition.id)); }
        if self.definitions.values().any(|existing| existing.owner == definition.owner
            && existing.start_minute < definition.end_minute && definition.start_minute < existing.end_minute) {
            return Err(PopulationError::OverlappingRoutine(definition.owner));
        }
        self.definitions.insert(definition.id, definition);
        Ok(())
    }
    pub fn active_for(&self, owner: NpcId, minute: u16) -> impl Iterator<Item = &RoutineDefinition> {
        self.definitions.values().filter(move |item| item.owner == owner && item.start_minute <= minute && minute < item.end_minute)
    }
    pub fn iter(&self) -> impl Iterator<Item = &RoutineDefinition> { self.definitions.values() }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineExecutionLedger { records: BTreeMap<RoutineExecutionId, RoutineExecution> }
impl RoutineExecutionLedger {
    pub fn get(&self, id: RoutineExecutionId) -> Option<&RoutineExecution> { self.records.get(&id) }
    pub fn iter(&self) -> impl Iterator<Item = &RoutineExecution> { self.records.values() }
    pub fn execute(
        &mut self, tick: SimInstant, minute: u16, definition: &RoutineDefinition,
        disruptions: &[RoutineDisruption], outcome_sample_milli: u16,
    ) -> Result<RoutineExecution, PopulationError> {
        if minute >= 1_440 || outcome_sample_milli > 1_000 { return Err(PopulationError::InvalidRoutineSample); }
        definition.validate()?;
        let mut relevant: Vec<_> = disruptions.iter().filter(|item| item.owner == definition.owner
            && item.start_minute <= minute && minute < item.end_minute
            && item.affected_location.is_none_or(|location| Some(location) == definition.location)).cloned().collect();
        relevant.sort_by_key(|item| item.id);
        for item in &relevant { item.validate()?; }
        if relevant.windows(2).any(|pair| pair[0].id == pair[1].id) { return Err(PopulationError::DuplicateRoutineDisruption); }
        let execution_id = RoutineExecutionId { routine_id: definition.id, tick };
        let prior_signature = relevant.clone();
        if let Some(existing) = self.records.get(&execution_id) {
            return if existing.tick == tick && existing.minute_of_day == minute
                && existing.outcome_sample_milli == outcome_sample_milli
                && existing.disruption_signature == prior_signature {
                Ok(existing.clone())
            } else { Err(PopulationError::ConflictingRoutineReplay(execution_id)) };
        }
        let ids: Vec<_> = relevant.iter().map(|item| item.id).collect();
        let matched = relevant.iter().find(|item| outcome_sample_milli < item.severity_milli);
        let resolution = if let Some(disruption) = matched {
            if disruption.alternative_activity.is_some() || disruption.alternative_location.is_some() {
                RoutineResolution {
                    routine_id: definition.id, owner: definition.owner,
                    intended_activity: definition.activity.clone(), intended_location: definition.location,
                    actual_activity: disruption.alternative_activity.clone().or_else(|| definition.fallback_activity.clone()).unwrap_or_else(|| definition.activity.clone()),
                    actual_location: disruption.alternative_location.or(definition.fallback_location).or(definition.location),
                    outcome: RoutineOutcome::Redirected, delay_minutes: 0, disruption_ids: ids,
                }
            } else {
                let delay = match disruption.kind {
                    RoutineDisruptionKind::AlarmFailure => disruption.delay_minutes.max(30),
                    RoutineDisruptionKind::LowMotivation => disruption.delay_minutes.max(15),
                    _ => disruption.delay_minutes,
                };
                if delay <= definition.flexibility_minutes {
                    RoutineResolution { routine_id: definition.id, owner: definition.owner,
                        intended_activity: definition.activity.clone(), intended_location: definition.location,
                        actual_activity: definition.activity.clone(), actual_location: definition.location,
                        outcome: RoutineOutcome::Delayed, delay_minutes: delay, disruption_ids: ids }
                } else if definition.fallback_activity.is_some() || definition.fallback_location.is_some() {
                    RoutineResolution { routine_id: definition.id, owner: definition.owner,
                        intended_activity: definition.activity.clone(), intended_location: definition.location,
                        actual_activity: definition.fallback_activity.clone().unwrap_or_else(|| definition.activity.clone()),
                        actual_location: definition.fallback_location.or(definition.location),
                        outcome: RoutineOutcome::Redirected, delay_minutes: delay, disruption_ids: ids }
                } else {
                    RoutineResolution { routine_id: definition.id, owner: definition.owner,
                        intended_activity: definition.activity.clone(), intended_location: definition.location,
                        actual_activity: definition.activity.clone(), actual_location: None,
                        outcome: RoutineOutcome::Missed, delay_minutes: delay, disruption_ids: ids }
                }
            }
        } else {
            RoutineResolution { routine_id: definition.id, owner: definition.owner,
                intended_activity: definition.activity.clone(), intended_location: definition.location,
                actual_activity: definition.activity.clone(), actual_location: definition.location,
                outcome: RoutineOutcome::OnTime, delay_minutes: 0, disruption_ids: ids }
        };
        let execution = RoutineExecution { execution_id, tick, minute_of_day: minute,
            outcome_sample_milli, disruption_signature: prior_signature, resolution };
        self.records.insert(execution_id, execution.clone());
        Ok(execution)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcRecord { pub id: NpcId, pub household: HouseholdId, pub life_stage: LifeStage, pub birth_tick: SimInstant, pub alive: bool, pub tier: PopulationTier, pub goals: GoalBook }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RouteEdge { pub id: RouteEdgeId, pub from: LocationId, pub to: LocationId, pub cost_units: u64 }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum JourneyStatus { Travelling, Blocked, Unreachable, Arrived }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TravelJourney {
    pub id: u64, pub owner: NpcId, pub origin: LocationId, pub destination: LocationId,
    pub path: Vec<LocationId>, pub edges: Vec<RouteEdge>, pub edge_index: usize,
    pub edge_progress: u64, pub started_tick: SimInstant, pub arrived_tick: Option<SimInstant>, pub status: JourneyStatus,
}
impl TravelJourney {
    pub fn validate(&self) -> Result<(), PopulationError> {
        if self.path.len() < 2 || self.edges.len() + 1 != self.path.len() || self.path.first() != Some(&self.origin) || self.path.last() != Some(&self.destination) { return Err(PopulationError::InvalidJourney(self.id)); }
        for (index, edge) in self.edges.iter().enumerate() {
            if edge.from != self.path[index] || edge.to != self.path[index + 1] || edge.cost_units == 0 { return Err(PopulationError::InvalidJourney(self.id)); }
        }
        if self.edge_index > self.edges.len() || (self.edge_index < self.edges.len() && self.edge_progress >= self.edges[self.edge_index].cost_units) { return Err(PopulationError::InvalidJourney(self.id)); }
        if self.status == JourneyStatus::Arrived {
            if self.edge_index != self.edges.len() || self.arrived_tick.is_none_or(|arrived| arrived < self.started_tick) { return Err(PopulationError::InvalidJourney(self.id)); }
        } else if self.arrived_tick.is_some() {
            return Err(PopulationError::InvalidJourney(self.id));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TravelAdvance { pub journey_id: u64, pub owner: NpcId, pub from: LocationId, pub to: LocationId, pub budget_used: u64, pub arrived: bool, pub status: JourneyStatus }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct TravelTickRecord {
    budgets: Vec<(NpcId, u64)>,
    closed_edges: Vec<RouteEdgeId>,
    advances: Vec<TravelAdvance>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TravelLedger { journeys: BTreeMap<u64, TravelJourney>, tick_results: BTreeMap<SimInstant, TravelTickRecord> }
impl TravelLedger {
    pub fn start(&mut self, journey: TravelJourney) -> Result<(), PopulationError> {
        journey.validate()?;
        if journey.status == JourneyStatus::Arrived { return Err(PopulationError::InvalidJourney(journey.id)); }
        if self.journeys.contains_key(&journey.id) { return Err(PopulationError::DuplicateJourney(journey.id)); }
        if self.journeys.values().any(|existing| existing.owner == journey.owner && existing.status != JourneyStatus::Arrived) { return Err(PopulationError::OwnerAlreadyTravelling(journey.owner)); }
        if self.journeys.values().any(|existing| existing.owner == journey.owner && existing.status == JourneyStatus::Arrived && existing.arrived_tick.is_some_and(|at| at > journey.started_tick)) { return Err(PopulationError::JourneyTimeRegression(journey.owner)); }
        if self.tick_results.keys().next_back().is_some_and(|last| journey.started_tick <= *last) { return Err(PopulationError::JourneyTimeRegression(journey.owner)); }
        self.journeys.insert(journey.id, journey);
        Ok(())
    }
    pub fn advance(&mut self, tick: SimInstant, budgets: &BTreeMap<NpcId, u64>, closed_edges: &BTreeSet<RouteEdgeId>) -> Result<Vec<TravelAdvance>, PopulationError> {
        let signature = (budgets.iter().map(|(owner, budget)| (*owner, *budget)).collect::<Vec<_>>(), closed_edges.iter().copied().collect::<Vec<_>>());
        if let Some(prior) = self.tick_results.get(&tick) {
            return if prior.budgets == signature.0 && prior.closed_edges == signature.1 {
                Ok(prior.advances.clone())
            } else {
                Err(PopulationError::ConflictingTravelReplay(tick))
            };
        }
        if self.tick_results.keys().next_back().is_some_and(|last| tick <= *last) { return Err(PopulationError::TickRegression); }
        if self.journeys.values().any(|journey| journey.status != JourneyStatus::Arrived && tick < journey.started_tick) {
            return Err(PopulationError::JourneyNotStarted);
        }
        let mut updates = Vec::new();
        for journey in self.journeys.values_mut().filter(|journey| journey.status != JourneyStatus::Arrived) {
            let Some(mut budget) = budgets.get(&journey.owner).copied() else { continue; };
            let initial = journey.path[journey.edge_index];
            let original_budget = budget;
            let current_edge_closed = journey.edge_index < journey.edges.len()
                && closed_edges.contains(&journey.edges[journey.edge_index].id);
            if current_edge_closed {
                journey.status = JourneyStatus::Blocked;
            } else {
                if journey.status == JourneyStatus::Blocked {
                    journey.status = JourneyStatus::Travelling;
                }
                while budget > 0 && journey.edge_index < journey.edges.len() {
                    let edge = &journey.edges[journey.edge_index];
                    if closed_edges.contains(&edge.id) { journey.status = JourneyStatus::Blocked; break; }
                    journey.status = JourneyStatus::Travelling;
                    let used = budget.min(edge.cost_units - journey.edge_progress);
                    journey.edge_progress += used;
                    budget -= used;
                    if journey.edge_progress == edge.cost_units { journey.edge_index += 1; journey.edge_progress = 0; }
                }
            }
            let arrived = journey.edge_index == journey.edges.len();
            if arrived { journey.status = JourneyStatus::Arrived; journey.arrived_tick = Some(tick); }
            updates.push(TravelAdvance { journey_id: journey.id, owner: journey.owner, from: initial, to: journey.path[journey.edge_index], budget_used: original_budget - budget, arrived, status: journey.status });
        }
        self.tick_results.insert(tick, TravelTickRecord { budgets: signature.0, closed_edges: signature.1, advances: updates.clone() });
        Ok(updates)
    }
    pub fn journey(&self, id: u64) -> Option<&TravelJourney> { self.journeys.get(&id) }
    pub fn journeys(&self) -> impl Iterator<Item = &TravelJourney> { self.journeys.values() }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PresenceStatus { AtLocation, Travelling, Blocked, Unreachable }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcPresence { pub owner: NpcId, pub status: PresenceStatus, pub location: LocationId, pub journey_id: Option<u64>, pub edge_id: Option<RouteEdgeId>, pub edge_progress: u64, pub updated_tick: SimInstant }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct PresenceTickRecord {
    roster: Vec<NpcId>,
    journeys: Vec<(NpcId, u64, JourneyStatus, usize, u64)>,
    records: Vec<NpcPresence>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PresenceLedger { records: BTreeMap<NpcId, NpcPresence>, sync_ticks: BTreeMap<SimInstant, PresenceTickRecord> }
impl PresenceLedger {
    pub fn place(&mut self, record: NpcPresence) -> Result<(), PopulationError> {
        if let Some(previous) = self.records.get(&record.owner) {
            if previous.status != PresenceStatus::AtLocation || previous.location != record.location || record.updated_tick < previous.updated_tick { return Err(PopulationError::InvalidInitialPresence(record.owner)); }
        }
        self.records.insert(record.owner, record);
        Ok(())
    }
    pub fn get(&self, owner: NpcId) -> Option<&NpcPresence> { self.records.get(&owner) }
    pub fn at_location(&self, location: LocationId) -> Vec<NpcId> { self.records.values().filter(|item| item.status == PresenceStatus::AtLocation && item.location == location).map(|item| item.owner).collect() }
    pub fn synchronize(&mut self, tick: SimInstant, roster: &BTreeSet<NpcId>, travel: &TravelLedger) -> Result<Vec<NpcPresence>, PopulationError> {
        let roster_signature: Vec<_> = roster.iter().copied().collect();
        let signature: Vec<_> = travel.journeys().map(|j| (j.owner, j.id, j.status, j.edge_index, j.edge_progress)).collect();
        if let Some(prior) = self.sync_ticks.get(&tick) {
            return if prior.roster == roster_signature && prior.journeys == signature {
                Ok(prior.records.clone())
            } else {
                Err(PopulationError::ConflictingPresenceReplay(tick))
            };
        }
        if self.sync_ticks.keys().next_back().is_some_and(|last| tick <= *last) { return Err(PopulationError::TickRegression); }
        if self.records.keys().any(|owner| !roster.contains(owner)) { return Err(PopulationError::RosterMismatch); }
        let mut latest: BTreeMap<NpcId, &TravelJourney> = BTreeMap::new();
        for journey in travel.journeys() {
            let replace = latest.get(&journey.owner).is_none_or(|previous| (journey.started_tick, journey.id) > (previous.started_tick, previous.id));
            if replace { latest.insert(journey.owner, journey); }
        }
        for owner in roster {
            if !self.records.contains_key(owner) && !latest.contains_key(owner) {
                return Err(PopulationError::MissingInitialPresence(*owner));
            }
        }
        let mut updates = Vec::new();
        for (owner, journey) in latest {
            if !roster.contains(&owner) { continue; }
            let (status, location, edge_id, edge_progress) = match journey.status {
                JourneyStatus::Arrived => (PresenceStatus::AtLocation, journey.destination, None, 0),
                JourneyStatus::Travelling | JourneyStatus::Blocked | JourneyStatus::Unreachable => {
                    let edge = journey.edges.get(journey.edge_index);
                    let status = match journey.status { JourneyStatus::Travelling => PresenceStatus::Travelling, JourneyStatus::Blocked => PresenceStatus::Blocked, _ => PresenceStatus::Unreachable };
                    (status, journey.path[journey.edge_index], edge.map(|item| item.id), journey.edge_progress)
                }
            };
            if let Some(previous) = self.records.get(&owner) {
                if previous.updated_tick > tick || (previous.status != PresenceStatus::AtLocation && previous.journey_id != Some(journey.id)) ||
                    (previous.status == PresenceStatus::AtLocation && previous.location != journey.origin && previous.journey_id != Some(journey.id)) { return Err(PopulationError::PresenceJourneyConflict(owner)); }
            }
            updates.push(NpcPresence { owner, status, location, journey_id: Some(journey.id), edge_id, edge_progress, updated_tick: tick });
        }
        updates.sort_by_key(|record| record.owner);
        for update in &updates { self.records.insert(update.owner, update.clone()); }
        self.sync_ticks.insert(tick, PresenceTickRecord { roster: roster_signature, journeys: signature, records: updates.clone() });
        Ok(updates)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum PopulationSubsystem { Decisions, Actions, Economy, EventMemory, Social, Routines, Travel, Presence }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LodCadence { pub full: u16, pub standard: u16, pub background: u16, pub dormant: u16 }
impl Default for LodCadence { fn default() -> Self { Self { full: 1, standard: 2, background: 8, dormant: 32 } } }
impl LodCadence {
    pub fn due(&self, tier: PopulationTier, subsystem: PopulationSubsystem, tick: SimInstant) -> bool {
        if subsystem == PopulationSubsystem::Presence || subsystem == PopulationSubsystem::Travel { return true; }
        let cadence = match tier { PopulationTier::Full => self.full, PopulationTier::Standard => self.standard, PopulationTier::Background => self.background, PopulationTier::Dormant => self.dormant };
        cadence > 0 && tick.ticks() % u64::from(cadence) == 0
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PopulationSchedule { pub tick: SimInstant, pub tiers: BTreeMap<NpcId, PopulationTier>, pub subsystem_batches: BTreeMap<PopulationSubsystem, Vec<NpcId>> }
impl PopulationSchedule {
    pub fn build(tick: SimInstant, roster: &BTreeSet<NpcId>, tiers: &BTreeMap<NpcId, PopulationTier>, cadence: &LodCadence) -> Result<Self, PopulationError> {
        let tier_roster: BTreeSet<_> = tiers.keys().copied().collect();
        if roster != &tier_roster { return Err(PopulationError::RosterMismatch); }
        let mut batches = BTreeMap::new();
        for subsystem in [PopulationSubsystem::Decisions, PopulationSubsystem::Actions, PopulationSubsystem::Economy, PopulationSubsystem::EventMemory, PopulationSubsystem::Social, PopulationSubsystem::Routines, PopulationSubsystem::Travel, PopulationSubsystem::Presence] {
            let owners = tiers.iter().filter_map(|(owner, tier)| cadence.due(*tier, subsystem, tick).then_some(*owner)).collect();
            batches.insert(subsystem, owners);
        }
        Ok(Self { tick, tiers: tiers.clone(), subsystem_batches: batches })
    }
    pub fn owners_due(&self, subsystem: PopulationSubsystem) -> &[NpcId] { self.subsystem_batches.get(&subsystem).map(Vec::as_slice).unwrap_or(&[]) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ObligationStatus { Open, Settled }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HouseholdObligation {
    pub id: u64,
    pub household: HouseholdId,
    pub debtor: AccountId,
    pub creditor: AccountId,
    pub amount_minor: i64,
    pub due_tick: SimInstant,
    pub description: String,
    pub status: ObligationStatus,
    pub settlement: Option<TransactionId>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct HouseholdLedger {
    obligations: BTreeMap<u64, HouseholdObligation>,
}

impl HouseholdLedger {
    pub fn add(&mut self, obligation: HouseholdObligation, economy: &Ledger) -> Result<(), PopulationError> {
        if obligation.description.trim().is_empty() || obligation.amount_minor <= 0 || obligation.debtor == obligation.creditor || obligation.settlement.is_some() || obligation.status != ObligationStatus::Open {
            return Err(PopulationError::InvalidHouseholdObligation(obligation.id));
        }
        let debtor = economy.account(obligation.debtor).ok_or(PopulationError::UnknownHouseholdAccount(obligation.debtor))?;
        let creditor = economy.account(obligation.creditor).ok_or(PopulationError::UnknownHouseholdAccount(obligation.creditor))?;
        if debtor.currency != creditor.currency { return Err(PopulationError::HouseholdCurrencyMismatch); }
        if let Some(existing) = self.obligations.get(&obligation.id) {
            return if existing == &obligation { Ok(()) } else { Err(PopulationError::ConflictingHouseholdObligation(obligation.id)) };
        }
        self.obligations.insert(obligation.id, obligation);
        Ok(())
    }

    pub fn get(&self, id: u64) -> Option<&HouseholdObligation> { self.obligations.get(&id) }
    pub fn iter(&self) -> impl Iterator<Item = &HouseholdObligation> { self.obligations.values() }

    /// Posts the complete due set as one balanced transaction. Ledger balances
    /// and obligation statuses change only after every posting validates.
    pub fn settle_many(
        &mut self,
        economy: &mut Ledger,
        ids: &[u64],
        tick: SimInstant,
        transaction_id: TransactionId,
    ) -> Result<ApplyOutcome, PopulationError> {
        let unique: BTreeSet<_> = ids.iter().copied().collect();
        if unique.len() != ids.len() || ids.is_empty() { return Err(PopulationError::InvalidSettlementBatch); }
        let mut ordered_ids = ids.to_vec();
        ordered_ids.sort_unstable();
        let mut obligations = Vec::with_capacity(ids.len());
        let mut postings = Vec::with_capacity(ids.len() * 2);
        for id in &ordered_ids {
            let item = self.obligations.get(id).ok_or(PopulationError::UnknownHouseholdObligation(*id))?;
            if item.status == ObligationStatus::Settled {
                if item.settlement != Some(transaction_id) { return Err(PopulationError::ConflictingHouseholdSettlement(*id)); }
                continue;
            }
            if tick < item.due_tick { return Err(PopulationError::HouseholdObligationNotDue(*id)); }
            let debtor = economy.account(item.debtor).ok_or(PopulationError::UnknownHouseholdAccount(item.debtor))?;
            let creditor = economy.account(item.creditor).ok_or(PopulationError::UnknownHouseholdAccount(item.creditor))?;
            if debtor.currency != creditor.currency { return Err(PopulationError::HouseholdCurrencyMismatch); }
            postings.push(Posting { account: item.creditor, side: Side::Debit, amount_minor: item.amount_minor });
            postings.push(Posting { account: item.debtor, side: Side::Credit, amount_minor: item.amount_minor });
            obligations.push(*id);
        }
        if obligations.is_empty() { return Ok(ApplyOutcome::Duplicate); }
        let memo = format!("household-settlement:{}:{}", tick.ticks(), obligations.iter().map(u64::to_string).collect::<Vec<_>>().join(","));
        let outcome = economy.apply(LedgerTransaction { id: transaction_id, postings, memo })?;
        for id in obligations {
            let item = self.obligations.get_mut(&id).expect("obligation prevalidated");
            item.status = ObligationStatus::Settled;
            item.settlement = Some(transaction_id);
        }
        Ok(outcome)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PopulationState { pub npcs: BTreeMap<NpcId, NpcRecord>, pub activities: NpcActivityLedger, pub actions: ActionRuntime, pub objects: WorldObjectLedger, pub travel_purposes: BTreeMap<u64, TravelPurpose>, pub social_trust: SocialTrustLedger, pub routines: RoutineBook, pub routine_plans: RoutinePlanBook, pub routine_executions: RoutineExecutionLedger, pub travel: TravelLedger, pub presence: PresenceLedger, pub households: HouseholdLedger, pub schedule_history: BTreeMap<SimInstant, PopulationSchedule> }
const OBJECT_ACTIVITY_ID_PREFIX: u64 = 1_u64 << 63;

fn object_activity_id(reservation_id: u64) -> u64 {
    OBJECT_ACTIVITY_ID_PREFIX | reservation_id
}

impl PopulationState {
    pub fn roster(&self) -> BTreeSet<NpcId> { self.npcs.values().filter(|npc| npc.alive).map(|npc| npc.id).collect() }

    /// Installs the symbolic world facts and available resources used by the
    /// deterministic planner. Facts are evidence/state, not scripted tasks.
    pub fn initialize_npc_action_state(
        &mut self, owner: NpcId, facts: BTreeSet<String>,
        resources: BTreeMap<ResourceId, u32>,
    ) -> Result<(), PopulationError> {
        if !self.roster().contains(&owner) { return Err(PopulationError::RosterMismatch); }
        self.actions.set_initial_state(owner, facts, resources)?;
        Ok(())
    }

    /// Installs the explicitly tracked need dimensions for an NPC.
    pub fn initialize_npc_needs(
        &mut self, owner: NpcId, needs: BTreeMap<NeedKind, u16>,
    ) -> Result<(), PopulationError> {
        if !self.roster().contains(&owner) { return Err(PopulationError::RosterMismatch); }
        self.actions.set_initial_needs(owner, needs)?;
        Ok(())
    }

    /// Plans toward a concrete desired world state for an active NPC goal.
    /// Planning is deterministic and explicitly bounded by expansion_limit.
    pub fn plan_npc_actions(
        &mut self, owner: NpcId, goal: GoalId, target_facts: &BTreeSet<String>,
        tick: SimInstant, catalog: &ActionCatalog, expansion_limit: u32,
    ) -> Result<ActionPlan, PopulationError> {
        let record = self.npcs.get(&owner).filter(|npc| npc.alive).ok_or(PopulationError::RosterMismatch)?;
        let goal_record = record.goals.get(goal).ok_or(PopulationError::UnknownGoal(goal))?;
        if goal_record.owner != owner || goal_record.status != GoalStatus::Active {
            return Err(PopulationError::GoalNotMutable(goal));
        }
        Ok(self.actions.plan(owner, goal, target_facts, tick, catalog, expansion_limit)?)
    }

    /// Advances active actions for the Actions LOD batch. A new planned action
    /// starts only when no action is active; each action then consumes real
    /// simulation ticks before its effects become visible.
    pub fn advance_npc_actions(
        &mut self, tick: SimInstant, due_owners: &BTreeSet<NpcId>,
        catalog: &ActionCatalog,
    ) -> Result<Vec<ActionEvent>, PopulationError> {
        if due_owners.iter().any(|owner| !self.roster().contains(owner)) {
            return Err(PopulationError::RosterMismatch);
        }
        let mut output = Vec::new();
        for owner in due_owners {
            let Some(action_state) = self.actions.state(*owner) else { continue; };
            if action_state.active.is_none() && self.activities.active(*owner).is_some() { continue; }
            if action_state.active.is_some() {
                let record = self.npcs.get_mut(owner).ok_or(PopulationError::RosterMismatch)?;
                if let Some(event) = self.actions.advance(*owner, tick, catalog, &mut self.activities, &mut record.goals)? {
                    output.push(event);
                }
            } else if action_state.plan.is_some() {
                if let Some(active) = self.actions.start_next(*owner, tick, catalog, &mut self.activities)? {
                    output.push(self.actions.events(*owner).find(|event| event.execution_id == Some(active.execution_id) && event.kind == ActionEventKind::Started).cloned().ok_or(PopulationError::ActionEventMissing(active.execution_id))?);
                }
            }
        }
        Ok(output)
    }

    /// Finds the nearest usable object, reserves it exclusively, and records
    /// an observable approach activity. The host navigation adapter performs
    /// movement; this method never teleports the NPC.
    pub fn identify_and_approach_object(
        &mut self, owner: NpcId, position: WorldPosition,
        capability: InteractionCapability, purpose: ActivityPurpose, tick: SimInstant,
    ) -> Result<ObjectReservation, PopulationError> {
        if !self.roster().contains(&owner) { return Err(PopulationError::RosterMismatch); }
        if self.activities.active(owner).is_some() { return Err(PopulationError::NpcAlreadyOccupied(owner)); }
        let mut staged_objects = self.objects.clone();
        let reservation = staged_objects.reserve_nearest(owner, position, capability, tick)?;
        let object = staged_objects.get(reservation.object).ok_or(ObjectError::UnknownObject(reservation.object))?;
        let location = object.location;
        let activity_kind = match capability {
            InteractionCapability::Sit => ActivityKind::Resting,
            InteractionCapability::Work => ActivityKind::Working,
            InteractionCapability::Take => ActivityKind::Shopping,
            InteractionCapability::EnterVehicle => ActivityKind::Custom,
            _ => ActivityKind::Custom,
        };
        staged_objects.begin_approach(owner, tick)?;
        let mut staged_activities = self.activities.clone();
        staged_activities.begin(NpcActivity {
            id: object_activity_id(reservation.id), owner, kind: activity_kind, status: ActivityStatus::Approaching,
            purpose, started_tick: tick, last_progress_tick: tick,
            location: Some(location), destination: None, progress_milli: 0,
            participants: BTreeSet::new(),
        })?;
        self.objects = staged_objects;
        self.activities = staged_activities;
        Ok(reservation)
    }

    /// Reserves and approaches the exact object selected by an upstream
    /// planner. Physical arrival remains host-authoritative.
    pub fn identify_specific_object_and_approach(
        &mut self,
        owner: NpcId,
        object_id: WorldObjectId,
        capability: InteractionCapability,
        purpose: ActivityPurpose,
        tick: SimInstant,
    ) -> Result<ObjectReservation, PopulationError> {
        if !self.roster().contains(&owner) {
            return Err(PopulationError::RosterMismatch);
        }
        if self.activities.active(owner).is_some() {
            return Err(PopulationError::NpcAlreadyOccupied(owner));
        }
        let mut staged_objects = self.objects.clone();
        let reservation = staged_objects.reserve_exact(owner, object_id, capability, tick)?;
        let object = staged_objects.get(object_id).ok_or(ObjectError::UnknownObject(object_id))?;
        let location = object.location;
        let activity_kind = match capability {
            InteractionCapability::Sit => ActivityKind::Resting,
            InteractionCapability::Work => ActivityKind::Working,
            InteractionCapability::Take => ActivityKind::Shopping,
            InteractionCapability::EnterVehicle => ActivityKind::Custom,
            _ => ActivityKind::Custom,
        };
        staged_objects.begin_approach(owner, tick)?;
        let mut staged_activities = self.activities.clone();
        staged_activities.begin(NpcActivity {
            id: object_activity_id(reservation.id),
            owner,
            kind: activity_kind,
            status: ActivityStatus::Approaching,
            purpose,
            started_tick: tick,
            last_progress_tick: tick,
            location: Some(location),
            destination: None,
            progress_milli: 0,
            participants: BTreeSet::new(),
        })?;
        self.objects = staged_objects;
        self.activities = staged_activities;
        Ok(reservation)
    }

    /// Resolves an active goal's declared object capability and selects a
    /// usable target. No object type is guessed from a routine label.
    pub fn identify_object_for_active_goal(
        &mut self, owner: NpcId, goal: GoalId, position: WorldPosition,
        tick: SimInstant, catalog: &ActionCatalog,
    ) -> Result<ObjectReservation, PopulationError> {
        let record = self.npcs.get(&owner).filter(|npc| npc.alive).ok_or(PopulationError::RosterMismatch)?;
        let goal_record = record.goals.get(goal).ok_or(PopulationError::UnknownGoal(goal))?;
        if goal_record.owner != owner || goal_record.status != GoalStatus::Active {
            return Err(PopulationError::GoalNotMutable(goal));
        }
        let capability = catalog.object_target_for_goal(&goal_record.category)
            .ok_or(PopulationError::GoalHasNoObjectTarget(goal))?;
        self.identify_and_approach_object(owner, position, capability, ActivityPurpose::Goal(goal), tick)
    }

    /// Starts the reserved interaction only after the host reports the NPC
    /// physically arrived inside the object's interaction radius.
    pub fn start_reserved_object_interaction(
        &mut self, owner: NpcId, position: WorldPosition, radius_mm: u64, tick: SimInstant,
    ) -> Result<WorldObjectId, PopulationError> {
        let mut staged_objects = self.objects.clone();
        let object_id = staged_objects.arrive_and_start(owner, position, radius_mm, tick)?;
        let mut staged_activities = self.activities.clone();
        staged_activities.set_status(owner, tick, ActivityStatus::Performing, "arrived at object; interaction started")?;
        self.objects = staged_objects;
        self.activities = staged_activities;
        Ok(object_id)
    }

    /// Advances the same interaction state exposed to the follow observer.
    pub fn advance_object_interaction(
        &mut self, owner: NpcId, tick: SimInstant, progress_milli: u16,
    ) -> Result<WorldObjectEvent, PopulationError> {
        let mut staged_objects = self.objects.clone();
        let event = staged_objects.advance_interaction(owner, tick, progress_milli)?;
        let location = staged_objects.get(event.object).ok_or(ObjectError::UnknownObject(event.object))?.location;
        let mut staged_activities = self.activities.clone();
        staged_activities.advance(owner, tick, progress_milli, Some(location), event.description.clone())?;
        self.objects = staged_objects;
        self.activities = staged_activities;
        Ok(event)
    }

    /// Commits object-side consequences (including stock reduction for Take)
    /// and closes the follow activity as one staged population mutation.
    pub fn complete_object_interaction(
        &mut self, owner: NpcId, tick: SimInstant,
    ) -> Result<WorldObjectEvent, PopulationError> {
        self.complete_object_interaction_with_need_effects(owner, tick, &[], true)
    }

    pub fn complete_object_interaction_with_catalog(
        &mut self, owner: NpcId, tick: SimInstant, catalog: &ActionCatalog,
    ) -> Result<WorldObjectEvent, PopulationError> {
        let reservation = self.objects.reservation_for(owner).cloned()
            .ok_or(ObjectError::NoReservation(owner))?;
        let goal_id = self.activities.active(owner).and_then(|activity| match &activity.purpose {
            ActivityPurpose::Goal(goal) => Some(*goal),
            _ => None,
        });
        let complete_goal = goal_id.is_none_or(|goal_id| {
            self.npcs.get(&owner)
                .and_then(|npc| npc.goals.get(goal_id))
                .is_none_or(|goal| catalog.shopping_profile(&goal.category).is_none())
        });
        self.complete_object_interaction_with_need_effects(
            owner, tick, catalog.object_need_effects(reservation.object), complete_goal,
        )
    }

    fn complete_object_interaction_with_need_effects(
        &mut self, owner: NpcId, tick: SimInstant, need_effects: &[NeedEffect],
        complete_goal: bool,
    ) -> Result<WorldObjectEvent, PopulationError> {
        let reservation = self.objects.reservation_for(owner).cloned()
            .ok_or(ObjectError::NoReservation(owner))?;
        let mut staged_objects = self.objects.clone();
        let event = staged_objects.complete_interaction(owner, tick)?;
        let mut staged_activities = self.activities.clone();
        staged_activities.set_status(owner, tick, ActivityStatus::Completed, event.description.clone())?;
        let goal_id = self.activities.active(owner).and_then(|activity| match &activity.purpose {
            ActivityPurpose::Goal(goal) => Some(*goal),
            _ => None,
        });
        let mut staged_goals = self.npcs.get(&owner).ok_or(PopulationError::RosterMismatch)?.goals.clone();
        if complete_goal {
            if let Some(goal) = goal_id {
                staged_goals.update_progress(goal, 1_000, None)?;
            }
        }
        let mut staged_actions = self.actions.clone();
        staged_actions.apply_object_completion_with_need_effects(
            owner, event.id, reservation.object.0, reservation.capability, need_effects,
        )?;
        self.objects = staged_objects;
        self.activities = staged_activities;
        self.actions = staged_actions;
        self.npcs.get_mut(&owner).ok_or(PopulationError::RosterMismatch)?.goals = staged_goals;
        Ok(event)
    }

    pub fn interrupt_object_interaction(
        &mut self, owner: NpcId, tick: SimInstant, reason: &str,
    ) -> Result<WorldObjectEvent, PopulationError> {
        let mut staged_objects = self.objects.clone();
        let event = staged_objects.interrupt_interaction(owner, tick, reason)?;
        let mut staged_activities = self.activities.clone();
        staged_activities.set_status(owner, tick, ActivityStatus::Interrupted, reason.to_owned())?;
        self.objects = staged_objects;
        self.activities = staged_activities;
        Ok(event)
    }

    /// Explicitly ends a completed seated/workstation session. Occupancy is
    /// persistent state and is never released by elapsed time or LOD cadence.
    pub fn vacate_object(&mut self, owner: NpcId, tick: SimInstant) -> Result<WorldObjectEvent, PopulationError> {
        let mut staged_objects = self.objects.clone();
        let event = staged_objects.vacate(owner, tick)?;
        self.objects = staged_objects;
        Ok(event)
    }

    /// Starts travel only when an explicit life goal, need, relationship,
    /// employment, emergency, or player command explains the destination.
    /// Both ledgers are staged before either is published.
    pub fn start_purposeful_travel(
        &mut self, journey: TravelJourney, purpose: TravelPurpose, vehicle: bool,
    ) -> Result<(), PopulationError> {
        purpose.validate()?;
        if !self.roster().contains(&journey.owner) { return Err(PopulationError::RosterMismatch); }
        if self.activities.active(journey.owner).is_some() { return Err(PopulationError::NpcAlreadyOccupied(journey.owner)); }
        if self.travel_purposes.contains_key(&journey.id) { return Err(PopulationError::DuplicateJourney(journey.id)); }
        let mut staged_travel = self.travel.clone();
        staged_travel.start(journey.clone())?;
        let activity = NpcActivity {
            id: journey.id,
            owner: journey.owner,
            kind: if vehicle { ActivityKind::VehicleTravel } else { ActivityKind::Travelling },
            status: ActivityStatus::Approaching,
            purpose: match &purpose {
                TravelPurpose::Goal(id) => ActivityPurpose::Goal(*id),
                TravelPurpose::Employment(id) => ActivityPurpose::Employment(*id),
                TravelPurpose::Need(value) => ActivityPurpose::Need(value.clone()),
                TravelPurpose::Social(id) => ActivityPurpose::Social(*id),
                TravelPurpose::Emergency(value) => ActivityPurpose::Emergency(value.clone()),
                TravelPurpose::PlayerCommand(value) => ActivityPurpose::PlayerDirected(value.clone()),
            },
            started_tick: journey.started_tick,
            last_progress_tick: journey.started_tick,
            location: Some(journey.origin),
            destination: Some(journey.destination),
            progress_milli: 0,
            participants: BTreeSet::new(),
        };
        let mut staged_activities = self.activities.clone();
        staged_activities.begin(activity)?;
        self.travel = staged_travel;
        self.activities = staged_activities;
        self.travel_purposes.insert(journey.id, purpose);
        Ok(())
    }

    /// Returns the same authoritative activity, presence and journey state
    /// that the simulation tick advances. Rendering adapters may follow this
    /// snapshot but must not synthesize actions or movement.
    pub fn follow_npc(&self, owner: NpcId, tick: SimInstant, recent_limit: usize) -> Option<NpcFollowSnapshot> {
        if !self.roster().contains(&owner) { return None; }
        let mut snapshot = self.activities.follow(owner, tick, recent_limit);
        snapshot.presence = self.presence.get(owner).cloned();
        snapshot.occupied_object = self.objects.iter().find(|object| matches!(
            object.interaction,
            ObjectInteractionState::Occupied { npc, .. } if npc == owner
        )).cloned();
        snapshot.recent_object_events = self.objects.events(owner)
            .filter(|event| event.tick <= tick).cloned().collect();
        if snapshot.recent_object_events.len() > recent_limit {
            let excess = snapshot.recent_object_events.len() - recent_limit;
            snapshot.recent_object_events.drain(0..excess);
        }
        if let Some(action_state) = self.actions.state(owner) {
            snapshot.inventory = action_state.inventory.clone();
            snapshot.needs = action_state.needs.clone();
            snapshot.action_facts = action_state.facts.clone();
        }
        snapshot.recent_action_events = self.actions.events(owner)
            .filter(|event| event.tick <= tick).cloned().collect();
        if snapshot.recent_action_events.len() > recent_limit {
            let excess = snapshot.recent_action_events.len() - recent_limit;
            snapshot.recent_action_events.drain(0..excess);
        }
        snapshot.journey = self.travel.journeys()
            .filter(|journey| journey.owner == owner && journey.started_tick <= tick)
            .max_by_key(|journey| (journey.started_tick, journey.id))
            .cloned();
        Some(snapshot)
    }
    pub fn schedule(&mut self, tick: SimInstant, cadence: &LodCadence) -> Result<PopulationSchedule, PopulationError> {
        let roster = self.roster();
        let tiers: BTreeMap<_, _> = self.npcs.values().filter(|npc| npc.alive).map(|npc| (npc.id, npc.tier)).collect();
        let schedule = PopulationSchedule::build(tick, &roster, &tiers, cadence)?;
        if let Some(existing) = self.schedule_history.get(&tick) { return if existing == &schedule { Ok(existing.clone()) } else { Err(PopulationError::ConflictingScheduleReplay(tick)) }; }
        if self.schedule_history.keys().next_back().is_some_and(|last| tick <= *last) { return Err(PopulationError::TickRegression); }
        self.schedule_history.insert(tick, schedule.clone());
        Ok(schedule)
    }
    pub fn apply_social_interactions(
        &mut self, tick: SimInstant, due_owners: &BTreeSet<NpcId>, interactions: &[SocialInteraction],
    ) -> Result<Vec<SocialTrustState>, PopulationError> {
        let roster = self.roster();
        for item in interactions {
            if !roster.contains(&item.observer) || !roster.contains(&item.target) {
                return Err(PopulationError::RosterMismatch);
            }
            if item.observed_tick > tick { return Err(PopulationError::FutureSocialInteraction(item.id)); }
        }
        let eligible: Vec<_> = interactions.iter().filter(|item| due_owners.contains(&item.observer) && due_owners.contains(&item.target)).cloned().collect();
        self.social_trust.add_many(&eligible)
    }
    pub fn execute_routines(
        &mut self, tick: SimInstant, minute: u16, owners: &BTreeSet<NpcId>,
        disruptions: &[RoutineDisruption], outcome_samples: &BTreeMap<u64, u16>,
    ) -> Result<Vec<RoutineExecution>, PopulationError> {
        if minute >= 1_440 { return Err(PopulationError::InvalidRoutineSample); }
        if owners.iter().any(|owner| !self.roster().contains(owner)) { return Err(PopulationError::RosterMismatch); }
        let due: Vec<_> = self.routine_plans.iter()
            .filter(|item| owners.contains(&item.owner) && item.start_minute <= minute && minute < item.end_minute)
            .cloned().collect();
        let mut output = Vec::with_capacity(due.len());
        for definition in due {
            let sample = outcome_samples.get(&definition.id).copied().ok_or(PopulationError::MissingRoutineSample(definition.id))?;
            output.push(self.routine_executions.execute(tick, minute, &definition, disruptions, sample)?);
        }
        Ok(output)
    }
    pub fn advance_travel_and_presence(&mut self, tick: SimInstant, budgets: &BTreeMap<NpcId, u64>, closed_edges: &BTreeSet<RouteEdgeId>) -> Result<(Vec<TravelAdvance>, Vec<NpcPresence>), PopulationError> {
        // This mutates only the caller's staged population image. The simulation
        // composition root supplies the enclosing atomic tick/rollback boundary.
        let roster = self.roster();
        let travel = self.travel.advance(tick, budgets, closed_edges)?;
        let presence = self.presence.synchronize(tick, &roster, &self.travel)?;
        for update in &travel {
            let Some(journey) = self.travel.journey(update.journey_id) else { continue; };
            let total = journey.edges.iter().fold(0_u64, |sum, edge| sum.saturating_add(edge.cost_units)).max(1);
            let completed = journey.edges.iter().take(journey.edge_index).fold(0_u64, |sum, edge| sum.saturating_add(edge.cost_units));
            let partial = if journey.edge_index < journey.edges.len() { journey.edge_progress } else { 0 };
            let progress = ((completed.saturating_add(partial) as u128 * 1_000) / total as u128).min(1_000) as u16;
            if let Some(previous_activity) = self.activities.active(update.owner).cloned() {
                self.activities.advance(
                    update.owner, tick, progress, Some(update.to),
                    if update.arrived { "arrived at intended destination" } else if update.status == JourneyStatus::Blocked { "route blocked; holding position" } else { "travelling toward intended destination" },
                )?;
                if update.arrived {
                    self.activities.set_status(update.owner, tick, ActivityStatus::Completed, "travel completed")?;
                } else if update.status == JourneyStatus::Blocked && previous_activity.status != ActivityStatus::Paused {
                    self.activities.set_status(update.owner, tick, ActivityStatus::Paused, "travel paused by route closure")?;
                } else if update.status == JourneyStatus::Travelling && previous_activity.status != ActivityStatus::Performing {
                    self.activities.set_status(update.owner, tick, ActivityStatus::Performing, "travel continuing along the planned route")?;
                }
            }
        }
        Ok((travel, presence))
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum PopulationError {
    #[error("population tick exceeds the reserved population-event identifier range")] TickOutOfRange,
    #[error("household obligation {0} is invalid")] InvalidHouseholdObligation(u64),
    #[error("household obligation {0} already exists with different data")] ConflictingHouseholdObligation(u64),
    #[error("household obligation {0} was settled under a different transaction")] ConflictingHouseholdSettlement(u64),
    #[error("unknown household obligation {0}")] UnknownHouseholdObligation(u64),
    #[error("household obligation {0} is not due")] HouseholdObligationNotDue(u64),
    #[error("household account {0:?} does not exist")] UnknownHouseholdAccount(AccountId),
    #[error("household obligation accounts use different currencies")] HouseholdCurrencyMismatch,
    #[error("household settlement batch must contain unique, non-empty IDs")] InvalidSettlementBatch,
    #[error(transparent)] Economy(#[from] sre_economy::EconomyError),
    #[error(transparent)] Commerce(#[from] sre_economy::CommerceError),
    #[error(transparent)] Household(#[from] sre_economy::HouseholdError),
    #[error(transparent)] BusinessCashFlow(#[from] sre_economy::BusinessCashFlowError),
    #[error("purchased quantity exceeds NPC inventory capacity")] InventoryQuantityOverflow,
    #[error("shopping plan references a non-inspectable shopfront object")] InvalidShoppingShopfront,
    #[error(transparent)] Activity(#[from] ActivityError),
    #[error(transparent)] Action(#[from] ActionError),
    #[error(transparent)] Object(#[from] ObjectError),
    #[error("action execution {0} did not produce its start event")] ActionEventMissing(u64),
    #[error("goal category must not be empty")] EmptyGoalCategory,
    #[error("goal progress and confidence must be in [0, 1000]")] InvalidGoalScale,
    #[error("goal deadline precedes creation")] DeadlineBeforeCreation,
    #[error("goal {0:?} depends on itself")] SelfDependentGoal(GoalId),
    #[error("goal {0:?} has duplicate dependencies")] DuplicateGoalDependency(GoalId),
    #[error("goal {0:?} already exists")] DuplicateGoal(GoalId),
    #[error("goal identifier space exhausted for NPC {0:?}")] GoalIdExhausted(NpcId),
    #[error("unknown goal {0:?}")] UnknownGoal(GoalId),
    #[error("goal {goal:?} references unknown prerequisite {dependency:?}")] UnknownGoalDependency { goal: GoalId, dependency: GoalId },
    #[error("goal dependency cycle involving {0:?}")] GoalDependencyCycle(GoalId),
    #[error("goal {0:?} is not mutable in its current state")] GoalNotMutable(GoalId),
    #[error("goal {0:?} has no declared world-object capability")] GoalHasNoObjectTarget(GoalId),
    #[error("object interaction policy requires a positive radius and progress rate in [1, 1000]")] InvalidObjectInteractionPolicy,
    #[error("host travel feedback is stale or inconsistent for NPC {0:?}")] InvalidHostTravelFeedback(NpcId),
    #[error("host travel feedback contains duplicate NPC {0:?}")] DuplicateHostTravelFeedback(NpcId),
    #[error("social trust prior is invalid")] InvalidSocialTrustPrior,
    #[error("social interaction {0} is invalid")] InvalidSocialInteraction(u64),
    #[error("social interaction {0} conflicts with existing history")] ConflictingSocialInteraction(u64),
    #[error("social interaction {0} is dated after the current population tick")] FutureSocialInteraction(u64),
    #[error("routine {0} is invalid")] InvalidRoutine(u64),
    #[error("routine {0} already exists")] DuplicateRoutine(u64),
    #[error("routine disruption {0} is invalid")] InvalidRoutineDisruption(u64),
    #[error("routine disruption IDs must be unique")] DuplicateRoutineDisruption,
    #[error("routine outcome sample or minute is invalid")] InvalidRoutineSample,
    #[error("routine {0} has no supplied deterministic outcome sample")] MissingRoutineSample(u64),
    #[error("routine execution {0:?} was replayed with different inputs")] ConflictingRoutineReplay(RoutineExecutionId),
    #[error("routine blocks overlap for NPC {0:?}")] OverlappingRoutine(NpcId),
    #[error("journey {0} is invalid")] InvalidJourney(u64),
    #[error("journey {0} already exists")] DuplicateJourney(u64),
    #[error("NPC {0:?} already has an active journey")] OwnerAlreadyTravelling(NpcId),
    #[error("travel or presence tick must advance monotonically")] TickRegression,
    #[error("travel journey for NPC {0:?} regresses time")] JourneyTimeRegression(NpcId),
    #[error("travel journey has not started at the requested tick")] JourneyNotStarted,
    #[error("travel tick replay conflicts at {0:?}")] ConflictingTravelReplay(SimInstant),
    #[error("presence tick replay conflicts at {0:?}")] ConflictingPresenceReplay(SimInstant),
    #[error("initial presence for NPC {0:?} is invalid")] InvalidInitialPresence(NpcId),
    #[error("NPC {0:?} has no authoritative initial presence")] MissingInitialPresence(NpcId),
    #[error("presence conflicts with journey for NPC {0:?}")] PresenceJourneyConflict(NpcId),
    #[error("population roster and tier map do not match")] RosterMismatch,
    #[error("NPC {0:?} is already performing another activity")] NpcAlreadyOccupied(NpcId),
    #[error("population schedule replay conflicts at tick {0:?}")] ConflictingScheduleReplay(SimInstant),
}

#[cfg(test)]
mod tests {
    use super::*;
    fn npc(id: u64, tier: PopulationTier) -> NpcRecord { NpcRecord { id: NpcId(id), household: HouseholdId(id), life_stage: LifeStage::Adult, birth_tick: SimInstant::ZERO, alive: true, tier, goals: GoalBook::default() } }
    fn journey() -> TravelJourney {
        TravelJourney { id: 1, owner: NpcId(1), origin: LocationId(10), destination: LocationId(30),
            path: vec![LocationId(10), LocationId(20), LocationId(30)],
            edges: vec![RouteEdge { id: RouteEdgeId(1), from: LocationId(10), to: LocationId(20), cost_units: 5 }, RouteEdge { id: RouteEdgeId(2), from: LocationId(20), to: LocationId(30), cost_units: 7 }],
            edge_index: 0, edge_progress: 0, started_tick: SimInstant::ZERO, arrived_tick: None, status: JourneyStatus::Travelling }
    }
    #[test]
    fn goal_selection_respects_dependencies_and_stable_ties() {
        let mut book = GoalBook::default();
        book.add(NpcGoal { id: GoalId(1), owner: NpcId(1), category: "qualification".into(), priority_milli: 500, created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None, progress_milli: 0, confidence_milli: 1_000, dependencies: vec![], related_entities: vec![], status: GoalStatus::Active }).unwrap();
        book.add(NpcGoal { id: GoalId(2), owner: NpcId(1), category: "promotion".into(), priority_milli: 1_000, created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None, progress_milli: 0, confidence_milli: 1_000, dependencies: vec![GoalId(1)], related_entities: vec![], status: GoalStatus::Active }).unwrap();
        assert_eq!(book.choose(NpcId(1), SimInstant::ZERO).unwrap().unwrap().goal_id, GoalId(1));
        book.update_progress(GoalId(1), 1_000, None).unwrap();
        assert_eq!(book.choose(NpcId(1), SimInstant::ZERO).unwrap().unwrap().goal_id, GoalId(2));
    }
    #[test]
    fn goal_add_rolls_back_when_dependency_is_unknown() {
        let mut book = GoalBook::default();
        let goal = NpcGoal { id: GoalId(4), owner: NpcId(1), category: "move".into(), priority_milli: 1, created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None, progress_milli: 0, confidence_milli: 500, dependencies: vec![GoalId(99)], related_entities: vec![], status: GoalStatus::Active };
        assert!(matches!(book.add(goal), Err(PopulationError::UnknownGoalDependency { .. })));
        assert_eq!(book.iter().count(), 0);
    }
    #[test]
    fn routine_schedule_rejects_overlaps_and_uses_half_open_intervals() {
        let mut book = RoutineBook::default();
        book.add(RoutineBlock { id: 1, owner: NpcId(1), start_minute: 480, end_minute: 540, activity: "work".into(), location: Some(LocationId(8)) }).unwrap();
        assert!(book.active_at(NpcId(1), 539).is_some());
        assert!(book.active_at(NpcId(1), 540).is_none());
        assert_eq!(book.add(RoutineBlock { id: 2, owner: NpcId(1), start_minute: 530, end_minute: 600, activity: "travel".into(), location: None }), Err(PopulationError::OverlappingRoutine(NpcId(1))));
    }
    #[test]
    fn social_trust_is_observer_specific_historical_and_idempotent() {
        let mut ledger = SocialTrustLedger::default();
        let positive = SocialInteraction {
            id: 1, observer: NpcId(1), target: NpcId(2), direction: TrustDirection::Build,
            strength_milli: 500, observed_tick: SimInstant::from_ticks(2), context: "kept_promise".into(),
        };
        let negative = SocialInteraction {
            id: 2, observer: NpcId(2), target: NpcId(1), direction: TrustDirection::Damage,
            strength_milli: 500, observed_tick: SimInstant::from_ticks(3), context: "betrayal".into(),
        };
        ledger.add_many(&[positive.clone(), negative]).unwrap();
        assert_eq!(ledger.trust_at(NpcId(1), NpcId(2), SimInstant::from_ticks(1)), 500);
        assert_eq!(ledger.trust_at(NpcId(1), NpcId(2), SimInstant::from_ticks(2)), 750);
        assert_eq!(ledger.trust_at(NpcId(2), NpcId(1), SimInstant::from_ticks(3)), 250);
        assert_eq!(ledger.add_many(std::slice::from_ref(&positive)).unwrap()[0].trust_milli, 750);
        let conflicting = SocialInteraction { strength_milli: 400, ..positive };
        assert!(matches!(ledger.add_many(&[conflicting]), Err(PopulationError::ConflictingSocialInteraction(1))));
    }

    #[test]
    fn social_interactions_require_both_owners_in_social_lod_batch() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(1), npc(1, PopulationTier::Full));
        state.npcs.insert(NpcId(2), npc(2, PopulationTier::Dormant));
        let interaction = SocialInteraction {
            id: 9, observer: NpcId(1), target: NpcId(2), direction: TrustDirection::Build,
            strength_milli: 1_000, observed_tick: SimInstant::from_ticks(1), context: "helped".into(),
        };
        assert!(state.apply_social_interactions(SimInstant::from_ticks(1), &BTreeSet::from([NpcId(1)]), std::slice::from_ref(&interaction)).unwrap().is_empty());
        assert_eq!(state.social_trust.interactions().count(), 0);
        state.apply_social_interactions(SimInstant::from_ticks(1), &BTreeSet::from([NpcId(1), NpcId(2)]), &[interaction]).unwrap();
        assert_eq!(state.social_trust.get(NpcId(1), NpcId(2)).trust_milli, 1_000);
    }

    #[test]
    fn routine_disruptions_resolve_deterministically_and_replay_conflicts() {
        let definition = RoutineDefinition {
            id: 41, owner: NpcId(1), start_minute: 480, end_minute: 600,
            activity: "work".into(), location: Some(LocationId(8)), priority_milli: 800,
            flexibility_minutes: 10, fallback_activity: Some("remote_work".into()),
            fallback_location: Some(LocationId(9)),
        };
        let disruption = RoutineDisruption {
            id: 7, owner: NpcId(1), kind: RoutineDisruptionKind::Traffic,
            severity_milli: 900, start_minute: 480, end_minute: 540,
            affected_location: Some(LocationId(8)), delay_minutes: 25,
            alternative_activity: None, alternative_location: None,
        };
        let mut ledger = RoutineExecutionLedger::default();
        let result = ledger.execute(SimInstant::from_ticks(2), 500, &definition, std::slice::from_ref(&disruption), 100).unwrap();
        assert_eq!(result.resolution.outcome, RoutineOutcome::Redirected);
        assert_eq!(result.resolution.actual_activity, "remote_work");
        assert_eq!(ledger.execute(SimInstant::from_ticks(2), 500, &definition, std::slice::from_ref(&disruption), 100).unwrap(), result);
        assert!(matches!(ledger.execute(SimInstant::from_ticks(2), 500, &definition, &[disruption], 101), Err(PopulationError::ConflictingRoutineReplay(_))));
    }

    #[test]
    fn population_executes_only_due_owner_routines_and_requires_explicit_samples() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(1), npc(1, PopulationTier::Full));
        state.npcs.insert(NpcId(2), npc(2, PopulationTier::Dormant));
        state.routine_plans.add(RoutineDefinition {
            id: 51, owner: NpcId(1), start_minute: 400, end_minute: 600,
            activity: "work".into(), location: Some(LocationId(10)), priority_milli: 500,
            flexibility_minutes: 5, fallback_activity: None, fallback_location: None,
        }).unwrap();
        state.routine_plans.add(RoutineDefinition {
            id: 52, owner: NpcId(2), start_minute: 400, end_minute: 600,
            activity: "sleep".into(), location: Some(LocationId(11)), priority_milli: 500,
            flexibility_minutes: 5, fallback_activity: None, fallback_location: None,
        }).unwrap();
        let owners = BTreeSet::from([NpcId(1)]);
        assert!(matches!(state.execute_routines(SimInstant::from_ticks(1), 500, &owners, &[], &BTreeMap::new()), Err(PopulationError::MissingRoutineSample(51))));
        let result = state.execute_routines(SimInstant::from_ticks(1), 500, &owners, &[], &BTreeMap::from([(51, 0)])).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].resolution.outcome, RoutineOutcome::OnTime);
        assert_eq!(state.routine_executions.iter().count(), 1);
    }

    #[test]
    fn travel_carries_budget_across_edges_and_presence_follows_it() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(1), npc(1, PopulationTier::Full));
        state.presence.place(NpcPresence { owner: NpcId(1), status: PresenceStatus::AtLocation, location: LocationId(10), journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO }).unwrap();
        state.travel.start(journey()).unwrap();
        let budgets = BTreeMap::from([(NpcId(1), 8)]);
        let (advances, presence) = state.advance_travel_and_presence(SimInstant::from_ticks(1), &budgets, &BTreeSet::new()).unwrap();
        assert_eq!(advances[0].to, LocationId(20));
        assert_eq!(advances[0].budget_used, 8);
        assert_eq!(presence[0].status, PresenceStatus::Travelling);
        assert_eq!(presence[0].location, LocationId(20));
        assert_eq!(presence[0].edge_progress, 3);
    }
    #[test]
    fn travel_and_presence_reject_conflicting_replay_inputs() {
        let mut ledger = TravelLedger::default();
        ledger.start(journey()).unwrap();
        ledger.advance(SimInstant::from_ticks(1), &BTreeMap::from([(NpcId(1), 3)]), &BTreeSet::new()).unwrap();
        assert_eq!(ledger.advance(SimInstant::from_ticks(1), &BTreeMap::from([(NpcId(1), 4)]), &BTreeSet::new()), Err(PopulationError::ConflictingTravelReplay(SimInstant::from_ticks(1))));
    }
    #[test]
    fn lod_policy_keeps_presence_synchronized_for_every_tier() {
        let roster = BTreeSet::from([NpcId(1), NpcId(2), NpcId(3), NpcId(4)]);
        let tiers = BTreeMap::from([(NpcId(1), PopulationTier::Full), (NpcId(2), PopulationTier::Standard), (NpcId(3), PopulationTier::Background), (NpcId(4), PopulationTier::Dormant)]);
        let schedule = PopulationSchedule::build(SimInstant::from_ticks(2), &roster, &tiers, &LodCadence::default()).unwrap();
        assert_eq!(schedule.owners_due(PopulationSubsystem::Presence).len(), 4);
        assert_eq!(schedule.owners_due(PopulationSubsystem::Travel).len(), 4);
        assert_eq!(schedule.owners_due(PopulationSubsystem::Decisions), &[NpcId(1), NpcId(2)]);
    }
    fn household_accounts() -> Ledger {
        let currency = sre_economy::CurrencyCode::new("USD").unwrap();
        let mut ledger = Ledger::default();
        ledger.create_account(sre_economy::LedgerAccount { id: AccountId(1), currency: currency.clone(), debit_balance: 1_000, allow_overdraft: false }).unwrap();
        ledger.create_account(sre_economy::LedgerAccount { id: AccountId(2), currency: currency.clone(), debit_balance: 0, allow_overdraft: true }).unwrap();
        ledger.create_account(sre_economy::LedgerAccount { id: AccountId(3), currency, debit_balance: 0, allow_overdraft: true }).unwrap();
        ledger
    }

    #[test]
    fn household_due_obligations_settle_as_one_idempotent_ledger_transaction() {
        let mut economy = household_accounts();
        let mut households = HouseholdLedger::default();
        for (id, amount) in [(11, 250), (12, 150)] {
            households.add(HouseholdObligation {
                id, household: HouseholdId(5), debtor: AccountId(1), creditor: AccountId(2),
                amount_minor: amount, due_tick: SimInstant::from_ticks(3),
                description: "monthly rent".into(), status: ObligationStatus::Open, settlement: None,
            }, &economy).unwrap();
        }
        assert_eq!(households.settle_many(&mut economy, &[11, 12], SimInstant::from_ticks(3), TransactionId(500)).unwrap(), ApplyOutcome::Applied);
        assert_eq!(economy.account(AccountId(1)).unwrap().debit_balance, 600);
        assert_eq!(economy.account(AccountId(2)).unwrap().debit_balance, 400);
        assert_eq!(households.get(11).unwrap().status, ObligationStatus::Settled);
        assert_eq!(households.settle_many(&mut economy, &[11, 12], SimInstant::from_ticks(4), TransactionId(500)).unwrap(), ApplyOutcome::Duplicate);
        assert_eq!(economy.account(AccountId(1)).unwrap().debit_balance, 600);
    }

    #[test]
    fn household_settlement_failure_leaves_all_obligations_open() {
        let mut economy = household_accounts();
        let mut households = HouseholdLedger::default();
        households.add(HouseholdObligation {
            id: 21, household: HouseholdId(5), debtor: AccountId(1), creditor: AccountId(3),
            amount_minor: 2_000, due_tick: SimInstant::from_ticks(1),
            description: "unaffordable invoice".into(), status: ObligationStatus::Open, settlement: None,
        }, &economy).unwrap();
        assert!(matches!(households.settle_many(&mut economy, &[21], SimInstant::from_ticks(1), TransactionId(501)), Err(PopulationError::Economy(sre_economy::EconomyError::InsufficientFunds(AccountId(1))))));
        assert_eq!(households.get(21).unwrap().status, ObligationStatus::Open);
        assert_eq!(economy.account(AccountId(1)).unwrap().debit_balance, 1_000);
    }

    #[test]
    fn population_state_round_trips_with_travel_and_goal_history() {
        let mut state = PopulationState::default();
        let mut record = npc(1, PopulationTier::Standard);
        record.goals.add(NpcGoal { id: GoalId(1), owner: NpcId(1), category: "work".into(), priority_milli: 100, created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None, progress_milli: 0, confidence_milli: 800, dependencies: vec![], related_entities: vec![], status: GoalStatus::Active }).unwrap();
        state.npcs.insert(record.id, record);
        state.travel.start(journey()).unwrap();
        let bytes = postcard::to_allocvec(&state).unwrap();
        let restored: PopulationState = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(restored, state);
    }

    #[test]
    fn purposeful_travel_is_visible_in_the_follow_snapshot_and_has_a_reason() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(1), npc(1, PopulationTier::Full));
        state.presence.place(NpcPresence {
            owner: NpcId(1), status: PresenceStatus::AtLocation, location: LocationId(10),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.start_purposeful_travel(journey(), TravelPurpose::Need("buy groceries".into()), true).unwrap();
        let view = state.follow_npc(NpcId(1), SimInstant::ZERO, 10).unwrap();
        assert_eq!(view.active_activity.as_ref().unwrap().kind, ActivityKind::VehicleTravel);
        assert_eq!(view.active_activity.as_ref().unwrap().destination, Some(LocationId(30)));
        assert_eq!(view.journey.as_ref().unwrap().destination, LocationId(30));
        assert_eq!(state.travel_purposes.get(&1), Some(&TravelPurpose::Need("buy groceries".into())));
    }

    #[test]
    fn pointless_vehicle_travel_without_a_reason_is_rejected() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(1), npc(1, PopulationTier::Full));
        let result = state.start_purposeful_travel(journey(), TravelPurpose::Need(" ".into()), true);
        assert!(matches!(result, Err(PopulationError::Activity(ActivityError::MissingTravelPurpose))));
        assert_eq!(state.travel.journeys().count(), 0);
        assert!(state.activities.active(NpcId(1)).is_none());
    }

    #[test]
    fn follow_snapshot_tracks_vehicle_progress_and_arrival() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(1), npc(1, PopulationTier::Full));
        state.presence.place(NpcPresence {
            owner: NpcId(1), status: PresenceStatus::AtLocation, location: LocationId(10),
            journey_id: None, edge_id: None, edge_progress: 0, updated_tick: SimInstant::ZERO,
        }).unwrap();
        state.start_purposeful_travel(journey(), TravelPurpose::Goal(GoalId(9)), true).unwrap();
        state.advance_travel_and_presence(SimInstant::from_ticks(1), &BTreeMap::from([(NpcId(1), 12)]), &BTreeSet::new()).unwrap();
        let view = state.follow_npc(NpcId(1), SimInstant::from_ticks(1), 10).unwrap();
        assert!(view.active_activity.is_none());
        assert_eq!(view.latest_activity.as_ref().unwrap().status, ActivityStatus::Completed);
        assert_eq!(view.latest_activity.as_ref().unwrap().progress_milli, 1_000);
        assert_eq!(view.history_count, 1);
        assert_eq!(view.presence.as_ref().unwrap().location, LocationId(30));
    }


    #[test]
    fn object_interaction_is_reserved_progressed_and_visible_in_follow_view() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(1), npc(1, PopulationTier::Full));
        state.objects.register(WorldObject {
            id: WorldObjectId(10), kind: WorldObjectKind::Chair, name: "kitchen chair".into(),
            location: LocationId(5),
            position: WorldPosition { x_mm: 1_000, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Sit]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        let reservation = state.identify_and_approach_object(
            NpcId(1), origin, InteractionCapability::Sit,
            ActivityPurpose::Need("rest".into()), SimInstant::ZERO,
        ).unwrap();
        assert_eq!(reservation.object, WorldObjectId(10));
        assert!(matches!(&state.objects.get(WorldObjectId(10)).unwrap().interaction, ObjectInteractionState::Approaching { npc: NpcId(1), .. }));
        let approaching = state.follow_npc(NpcId(1), SimInstant::ZERO, 10).unwrap();
        assert_eq!(approaching.active_activity.unwrap().status, ActivityStatus::Approaching);
        assert!(approaching.recent_object_events.iter().any(|event| event.kind == ObjectEventKind::Reserved));

        state.start_reserved_object_interaction(NpcId(1), WorldPosition { x_mm: 1_000, y_mm: 0, z_mm: 0 }, 100, SimInstant::from_ticks(1)).unwrap();
        state.advance_object_interaction(NpcId(1), SimInstant::from_ticks(2), 1_000).unwrap();
        state.complete_object_interaction(NpcId(1), SimInstant::from_ticks(2)).unwrap();
        let followed = state.follow_npc(NpcId(1), SimInstant::from_ticks(2), 10).unwrap();
        assert_eq!(followed.latest_activity.unwrap().status, ActivityStatus::Completed);
        assert!(followed.recent_object_events.iter().any(|event| event.kind == ObjectEventKind::Completed));
        assert_eq!(followed.occupied_object.as_ref().map(|object| object.id), Some(WorldObjectId(10)));
        assert!(state.objects.reservation_for(NpcId(1)).is_some());
        state.vacate_object(NpcId(1), SimInstant::from_ticks(3)).unwrap();
        let vacated = state.follow_npc(NpcId(1), SimInstant::from_ticks(3), 10).unwrap();
        assert!(vacated.occupied_object.is_none());
        assert!(vacated.recent_object_events.iter().any(|event| event.kind == ObjectEventKind::ReservationReleased));
        assert!(state.objects.reservation_for(NpcId(1)).is_none());
    }


    #[test]
    fn completed_item_interaction_transfers_world_stock_into_npc_inventory() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(91), npc(91, PopulationTier::Full));
        let item = WorldObject {
            id: WorldObjectId(901), kind: WorldObjectKind::Item, name: "apple".into(),
            location: LocationId(9), position: WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Take]),
            interaction: ObjectInteractionState::Available, quantity: Some(1),
        };
        state.objects.register(item).unwrap();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        state.identify_and_approach_object(
            NpcId(91), origin, InteractionCapability::Take,
            ActivityPurpose::Need("eat".into()), SimInstant::ZERO,
        ).unwrap();
        state.start_reserved_object_interaction(NpcId(91), origin, 100, SimInstant::from_ticks(1)).unwrap();
        state.advance_object_interaction(NpcId(91), SimInstant::from_ticks(2), 1_000).unwrap();
        let event = state.complete_object_interaction(NpcId(91), SimInstant::from_ticks(2)).unwrap();
        assert_eq!(event.kind, ObjectEventKind::Completed);
        assert_eq!(state.objects.get(WorldObjectId(901)).unwrap().quantity, Some(0));
        let action_state = state.actions.state(NpcId(91)).unwrap();
        assert_eq!(action_state.inventory.get(&901), Some(&1));
        assert!(action_state.facts.contains("object/901/interaction/take"));
    }

    #[test]
    fn item_pickup_inventory_overflow_rolls_back_world_stock_and_activity() {
        let mut state = PopulationState::default();
        state.npcs.insert(NpcId(92), npc(92, PopulationTier::Full));
        state.actions.set_inventory(NpcId(92), BTreeMap::from([(902, u32::MAX)])).unwrap();
        state.objects.register(WorldObject {
            id: WorldObjectId(902), kind: WorldObjectKind::Item, name: "rare item".into(),
            location: LocationId(9), position: WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Take]),
            interaction: ObjectInteractionState::Available, quantity: Some(1),
        }).unwrap();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        state.identify_and_approach_object(
            NpcId(92), origin, InteractionCapability::Take,
            ActivityPurpose::Need("collect".into()), SimInstant::ZERO,
        ).unwrap();
        state.start_reserved_object_interaction(NpcId(92), origin, 100, SimInstant::from_ticks(1)).unwrap();
        state.advance_object_interaction(NpcId(92), SimInstant::from_ticks(2), 1_000).unwrap();
        let before_activity = state.activities.active(NpcId(92)).cloned();
        assert!(matches!(
            state.complete_object_interaction(NpcId(92), SimInstant::from_ticks(2)),
            Err(PopulationError::Action(ActionError::InventoryOverflow(902)))
        ));
        assert_eq!(state.objects.get(WorldObjectId(902)).unwrap().quantity, Some(1));
        assert!(state.objects.reservation_for(NpcId(92)).is_some());
        assert_eq!(state.activities.active(NpcId(92)).cloned(), before_activity);
        assert_eq!(state.actions.state(NpcId(92)).unwrap().inventory.get(&902), Some(&u32::MAX));
    }

    #[test]
    fn active_goal_selects_a_usable_object_through_declared_capability() {
        let mut state = PopulationState::default();
        let mut record = npc(1, PopulationTier::Full);
        record.goals.add(NpcGoal {
            id: GoalId(7), owner: NpcId(1), category: "rest".into(), priority_milli: 500,
            created_tick: SimInstant::ZERO, review_tick: SimInstant::ZERO, deadline_tick: None,
            progress_milli: 0, confidence_milli: 900, dependencies: vec![], related_entities: vec![],
            status: GoalStatus::Active,
        }).unwrap();
        state.npcs.insert(NpcId(1), record);
        state.objects.register(WorldObject {
            id: WorldObjectId(70), kind: WorldObjectKind::Chair, name: "bench".into(),
            location: LocationId(7), position: WorldPosition { x_mm: 500, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Sit]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        let mut catalog = ActionCatalog::default();
        catalog.bind_goal_object_target("rest", InteractionCapability::Sit).unwrap();
        let reservation = state.identify_object_for_active_goal(
            NpcId(1), GoalId(7), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 },
            SimInstant::ZERO, &catalog,
        ).unwrap();
        assert_eq!(reservation.object, WorldObjectId(70));
        assert_eq!(state.activities.active(NpcId(1)).unwrap().purpose, ActivityPurpose::Goal(GoalId(7)));
        state.start_reserved_object_interaction(NpcId(1), WorldPosition { x_mm: 500, y_mm: 0, z_mm: 0 }, 100, SimInstant::from_ticks(1)).unwrap();
        state.advance_object_interaction(NpcId(1), SimInstant::from_ticks(2), 1_000).unwrap();
        state.complete_object_interaction(NpcId(1), SimInstant::from_ticks(2)).unwrap();
        assert_eq!(state.npcs[&NpcId(1)].goals.get(GoalId(7)).unwrap().status, GoalStatus::Completed);
    }

}
