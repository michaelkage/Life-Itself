//! Live, inspectable NPC activity state.
//!
//! Activities are consequences of decisions/actions, not timer callbacks. The
//! ledger is also the source consumed by follow/observer adapters: presentation
//! must never synthesize a parallel NPC life.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use sre_core::SimInstant;
use thiserror::Error;

use crate::{GoalId, LocationId, NpcId};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ActivityKind {
    Working, Eating, Sleeping, Resting, Socializing, Shopping, Exercising,
    Entertainment, Caregiving, Travelling, VehicleTravel, Waiting, Custom,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ActivityStatus { Approaching, Performing, Paused, Completed, Interrupted }

impl ActivityStatus {
    fn terminal(self) -> bool { matches!(self, Self::Completed | Self::Interrupted) }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ActivityPurpose {
    Goal(GoalId),
    Need(String),
    Social(NpcId),
    Employment(u64),
    Emergency(String),
    PlayerDirected(String),
    Personal(String),
}

impl ActivityPurpose {
    fn validate(&self) -> bool {
        match self {
            Self::Need(value) | Self::Emergency(value) | Self::PlayerDirected(value) | Self::Personal(value) => !value.trim().is_empty(),
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcActivity {
    pub id: u64,
    pub owner: NpcId,
    pub kind: ActivityKind,
    pub status: ActivityStatus,
    pub purpose: ActivityPurpose,
    pub started_tick: SimInstant,
    pub last_progress_tick: SimInstant,
    pub location: Option<LocationId>,
    pub destination: Option<LocationId>,
    pub progress_milli: u16,
    pub participants: BTreeSet<NpcId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ActivityEventKind { Started, Progressed, Paused, Resumed, Completed, Interrupted, Arrived }

/// A travel request must explain why the NPC is going somewhere. This is
/// deliberately separate from a route: route geometry cannot invent intent.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TravelPurpose {
    Goal(GoalId),
    Employment(u64),
    Need(String),
    Social(NpcId),
    Emergency(String),
    PlayerCommand(String),
}

impl TravelPurpose {
    pub fn validate(&self) -> Result<(), ActivityError> {
        let valid = match self {
            Self::Need(value) | Self::Emergency(value) | Self::PlayerCommand(value) => !value.trim().is_empty(),
            _ => true,
        };
        if valid { Ok(()) } else { Err(ActivityError::MissingTravelPurpose) }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActivityEvent {
    pub id: u64,
    pub owner: NpcId,
    pub tick: SimInstant,
    pub kind: ActivityEventKind,
    pub activity_id: u64,
    pub description: String,
    pub location: Option<LocationId>,
    pub destination: Option<LocationId>,
    pub participants: Vec<NpcId>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcActivityLedger {
    active: BTreeMap<NpcId, NpcActivity>,
    history: BTreeMap<(NpcId, u64), NpcActivity>,
    events: BTreeMap<(NpcId, u64), ActivityEvent>,
    next_event_id: BTreeMap<NpcId, u64>,
}

impl NpcActivityLedger {
    pub fn active(&self, owner: NpcId) -> Option<&NpcActivity> { self.active.get(&owner) }
    pub fn history(&self, owner: NpcId) -> impl Iterator<Item = &NpcActivity> {
        self.history.range((owner, 0)..=(owner, u64::MAX)).map(|(_, activity)| activity)
    }
    pub fn events(&self, owner: NpcId) -> impl Iterator<Item = &ActivityEvent> {
        self.events.range((owner, 0)..=(owner, u64::MAX)).map(|(_, event)| event)
    }

    pub fn begin(&mut self, activity: NpcActivity) -> Result<ActivityEvent, ActivityError> {
        validate_activity(&activity)?;
        if self.active.contains_key(&activity.owner) { return Err(ActivityError::AlreadyActive(activity.owner)); }
        if self.history.contains_key(&(activity.owner, activity.id)) { return Err(ActivityError::DuplicateActivity(activity.owner, activity.id)); }
        if activity.status.terminal() || activity.progress_milli >= 1_000 { return Err(ActivityError::InvalidActivity(activity.id)); }
        let event = self.make_event(&activity, activity.started_tick, ActivityEventKind::Started, "activity started")?;
        self.active.insert(activity.owner, activity);
        Ok(event)
    }

    pub fn advance(
        &mut self, owner: NpcId, tick: SimInstant, progress_milli: u16,
        location: Option<LocationId>, description: impl Into<String>,
    ) -> Result<ActivityEvent, ActivityError> {
        if progress_milli > 1_000 { return Err(ActivityError::InvalidProgress); }
        let mut activity = self.active.get(&owner).cloned().ok_or(ActivityError::NoActiveActivity(owner))?;
        if tick <= activity.last_progress_tick { return Err(ActivityError::TickNotAdvancing(owner)); }
        if activity.status.terminal() || progress_milli < activity.progress_milli { return Err(ActivityError::InvalidProgress); }
        activity.last_progress_tick = tick;
        activity.progress_milli = progress_milli;
        activity.location = location.or(activity.location);
        let event = self.make_event(&activity, tick, ActivityEventKind::Progressed, description.into())?;
        self.active.insert(owner, activity);
        Ok(event)
    }

    pub fn set_status(
        &mut self, owner: NpcId, tick: SimInstant, status: ActivityStatus,
        description: impl Into<String>,
    ) -> Result<ActivityEvent, ActivityError> {
        let mut activity = self.active.get(&owner).cloned().ok_or(ActivityError::NoActiveActivity(owner))?;
        if tick < activity.last_progress_tick || activity.status.terminal() { return Err(ActivityError::TickNotAdvancing(owner)); }
        if status == ActivityStatus::Completed { activity.progress_milli = 1_000; }
        activity.status = status;
        activity.last_progress_tick = tick;
        let kind = match status {
            ActivityStatus::Paused => ActivityEventKind::Paused,
            ActivityStatus::Performing | ActivityStatus::Approaching => ActivityEventKind::Resumed,
            ActivityStatus::Completed => ActivityEventKind::Completed,
            ActivityStatus::Interrupted => ActivityEventKind::Interrupted,
        };
        let event = self.make_event(&activity, tick, kind, description.into())?;
        self.active.remove(&owner);
        if !status.terminal() { self.active.insert(owner, activity); }
        else { self.history.insert((owner, activity.id), activity); }
        Ok(event)
    }

    pub fn arrived(
        &mut self, owner: NpcId, tick: SimInstant, location: LocationId,
    ) -> Result<ActivityEvent, ActivityError> {
        let mut activity = self.active.get(&owner).cloned().ok_or(ActivityError::NoActiveActivity(owner))?;
        if !matches!(activity.kind, ActivityKind::Travelling | ActivityKind::VehicleTravel)
            || activity.destination != Some(location) || tick < activity.last_progress_tick {
            return Err(ActivityError::InvalidArrival(owner));
        }
        activity.location = Some(location);
        activity.last_progress_tick = tick;
        let event = self.make_event(&activity, tick, ActivityEventKind::Arrived, "reached intended destination")?;
        self.active.insert(owner, activity);
        Ok(event)
    }

    fn make_event(
        &mut self, activity: &NpcActivity, tick: SimInstant, kind: ActivityEventKind, description: impl Into<String>,
    ) -> Result<ActivityEvent, ActivityError> {
        let description = description.into();
        if description.trim().is_empty() { return Err(ActivityError::EmptyDescription); }
        let next = self.next_event_id.get(&activity.owner).copied().unwrap_or(1);
        let following = next.checked_add(1).ok_or(ActivityError::EventIdExhausted(activity.owner))?;
        let event = ActivityEvent {
            id: next, owner: activity.owner, tick, kind, activity_id: activity.id,
            description, location: activity.location, destination: activity.destination,
            participants: activity.participants.iter().copied().collect(),
        };
        self.events.insert((activity.owner, next), event.clone());
        self.next_event_id.insert(activity.owner, following);
        Ok(event)
    }

    pub fn follow(&self, owner: NpcId, tick: SimInstant, recent_limit: usize) -> NpcFollowSnapshot {
        let recent_events = self.events(owner).filter(|event| event.tick <= tick)
            .rev_take(recent_limit)
            .into_iter().cloned().collect();
        let active_activity = self.active(owner).filter(|activity| activity.started_tick <= tick).cloned();
        let latest_activity = active_activity.clone().or_else(|| self.history(owner)
            .filter(|activity| activity.last_progress_tick <= tick)
            .max_by_key(|activity| (activity.last_progress_tick, activity.id)).cloned());
        NpcFollowSnapshot {
            owner,
            observed_tick: tick,
            active_activity,
            latest_activity,
            recent_events,
            history_count: self.history(owner).filter(|activity| activity.last_progress_tick <= tick).count(),
            presence: None,
            journey: None,
            recent_object_events: Vec::new(),
            occupied_object: None,
            inventory: BTreeMap::new(),
            needs: BTreeMap::new(),
            action_facts: BTreeSet::new(),
            recent_action_events: Vec::new(),
        }
    }
}

trait ReverseTake<T>: Iterator<Item = T> + Sized {
    fn rev_take(self, limit: usize) -> Vec<T> { self.collect::<Vec<_>>().into_iter().rev().take(limit).collect::<Vec<_>>().into_iter().rev().collect() }
}
impl<I: Iterator> ReverseTake<I::Item> for I {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcFollowSnapshot {
    pub owner: NpcId,
    pub observed_tick: SimInstant,
    pub active_activity: Option<NpcActivity>,
    /// Most recent activity, including one that has just completed or been interrupted.
    pub latest_activity: Option<NpcActivity>,
    pub recent_events: Vec<ActivityEvent>,
    pub history_count: usize,
    /// Authoritative presence and route state, not a camera-side approximation.
    pub presence: Option<crate::NpcPresence>,
    pub journey: Option<crate::TravelJourney>,
    /// Real object discovery, reservation, approach and interaction outcomes.
    pub recent_object_events: Vec<crate::WorldObjectEvent>,
    /// Current exclusive chair/workstation session, even after its action completes.
    pub occupied_object: Option<crate::WorldObject>,
    /// Concrete consequences visible to the observer, not just symbolic activity labels.
    pub inventory: BTreeMap<u64, u32>,
    /// Current typed need levels on the fixed 0..=1,000 scale.
    pub needs: BTreeMap<crate::NeedKind, u16>,
    pub action_facts: BTreeSet<String>,
    pub recent_action_events: Vec<crate::ActionEvent>,
}

fn validate_activity(activity: &NpcActivity) -> Result<(), ActivityError> {
    if !activity.purpose.validate() || activity.progress_milli > 1_000
        || activity.last_progress_tick < activity.started_tick
        || activity.participants.contains(&activity.owner)
        || (matches!(activity.kind, ActivityKind::Travelling | ActivityKind::VehicleTravel)
            && (activity.destination.is_none() || activity.destination == activity.location)) {
        return Err(ActivityError::InvalidActivity(activity.id));
    }
    Ok(())
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ActivityError {
    #[error("NPC {0:?} already has an active activity")] AlreadyActive(NpcId),
    #[error("activity {1} for NPC {0:?} already exists")] DuplicateActivity(NpcId, u64),
    #[error("activity {0} is invalid")] InvalidActivity(u64),
    #[error("NPC {0:?} has no active activity")] NoActiveActivity(NpcId),
    #[error("activity progress must be monotonic and within [0, 1000]")] InvalidProgress,
    #[error("activity tick did not advance for NPC {0:?}")] TickNotAdvancing(NpcId),
    #[error("activity description must not be empty")] EmptyDescription,
    #[error("activity event ID space exhausted for NPC {0:?}")] EventIdExhausted(NpcId),
    #[error("NPC {0:?} arrival does not match its active travel destination")] InvalidArrival(NpcId),
    #[error("travel request must have a concrete purpose")] MissingTravelPurpose,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn activity(kind: ActivityKind) -> NpcActivity {
        NpcActivity {
            id: 1, owner: NpcId(7), kind, status: ActivityStatus::Performing,
            purpose: ActivityPurpose::Personal("get breakfast".into()),
            started_tick: SimInstant::from_ticks(1), last_progress_tick: SimInstant::from_ticks(1),
            location: Some(LocationId(10)),
            destination: if matches!(kind, ActivityKind::Travelling | ActivityKind::VehicleTravel) { Some(LocationId(20)) } else { None },
            progress_milli: 0, participants: BTreeSet::new(),
        }
    }

    #[test]
    fn follow_view_reads_the_same_live_activity_and_event_ledger() {
        let mut ledger = NpcActivityLedger::default();
        ledger.begin(activity(ActivityKind::Eating)).unwrap();
        ledger.advance(NpcId(7), SimInstant::from_ticks(2), 400, Some(LocationId(10)), "eating breakfast").unwrap();
        let view = ledger.follow(NpcId(7), SimInstant::from_ticks(2), 10);
        assert_eq!(view.active_activity.unwrap().progress_milli, 400);
        assert_eq!(view.recent_events.len(), 2);
        assert_eq!(view.recent_events[1].description, "eating breakfast");
    }

    #[test]
    fn travel_activity_requires_a_real_destination_and_arrival_matches_it() {
        let mut ledger = NpcActivityLedger::default();
        let mut travel = activity(ActivityKind::VehicleTravel);
        travel.destination = Some(LocationId(10));
        assert!(matches!(ledger.begin(travel), Err(ActivityError::InvalidActivity(1))));
        ledger.begin(activity(ActivityKind::VehicleTravel)).unwrap();
        assert!(matches!(ledger.arrived(NpcId(7), SimInstant::from_ticks(2), LocationId(30)), Err(ActivityError::InvalidArrival(_))));
        ledger.arrived(NpcId(7), SimInstant::from_ticks(2), LocationId(20)).unwrap();
    }

    #[test]
    fn completed_activities_move_to_history_and_cannot_be_restarted() {
        let mut ledger = NpcActivityLedger::default();
        ledger.begin(activity(ActivityKind::Working)).unwrap();
        ledger.set_status(NpcId(7), SimInstant::from_ticks(2), ActivityStatus::Completed, "shift finished").unwrap();
        assert!(ledger.active(NpcId(7)).is_none());
        assert_eq!(ledger.history(NpcId(7)).count(), 1);
        assert!(matches!(ledger.begin(activity(ActivityKind::Working)), Err(ActivityError::DuplicateActivity(_, _))));
    }
}
