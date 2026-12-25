//! Post-commit contracts between deterministic NPC simulation and a host engine.
//!
//! These ports never run inside a population transaction. The host executes
//! idempotent commands after commit, reports physical transforms/navigation
//! on a later tick, and renders the authoritative follow snapshot without
//! inventing activity or outcomes.

use crate::{
    ActivityKind, NpcActivity, NpcFollowSnapshot, NpcId, PopulationState,
    TravelPurpose, WorldObjectId, WorldPosition,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostNavigationState { Idle, Moving, Arrived, Blocked, Cancelled }

/// A navigation command is keyed by reservation ID. Replaying the same
/// command must not create duplicate paths or movement tasks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObjectApproachRequest {
    pub command_id: u64,
    pub owner: NpcId,
    pub object: WorldObjectId,
    pub destination: WorldPosition,
    pub interaction_radius_mm: u64,
}

/// Travel navigation is only dispatched for a persisted purposeful journey.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TravelNavigationRequest {
    pub command_id: u64,
    pub owner: NpcId,
    pub destination: crate::LocationId,
    pub next_location: crate::LocationId,
    pub purpose: TravelPurpose,
    pub vehicle: bool,
}

/// Physical feedback sampled from the actual engine actor, never inferred
/// from route budgets or desired transforms.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostMotionSnapshot {
    pub actor_id: u64,
    pub position: WorldPosition,
    pub navigation: HostNavigationState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NpcFollowFrame {
    pub actor_id: u64,
    pub position: WorldPosition,
    pub snapshot: NpcFollowSnapshot,
}

pub trait NpcMovementAdapter {
    type Error;

    /// Perform collision-aware pathfinding; never teleport the actor.
    /// Implementations must deduplicate commands by command_id.
    fn request_object_approach(&mut self, request: ObjectApproachRequest) -> Result<(), Self::Error>;

    /// Follow the persisted route leg and supplied purpose. Vehicle use is
    /// never authorized by this adapter without the simulation's journey.
    fn request_purposeful_travel(&mut self, request: TravelNavigationRequest) -> Result<(), Self::Error>;

    /// Return the actor's actual transform and navigation feedback.
    fn observe_motion(&mut self, owner: NpcId) -> Result<Option<HostMotionSnapshot>, Self::Error>;

    /// Apply presentation for the authoritative activity. None clears stale
    /// interaction animations when no activity is active.
    fn present_activity(&mut self, actor_id: u64, activity: Option<&NpcActivity>) -> Result<(), Self::Error>;
}

pub trait NpcFollowObserver {
    type Error;
    fn set_follow_target(&mut self, actor_id: Option<u64>) -> Result<(), Self::Error>;
    fn publish_follow_frame(&mut self, frame: &NpcFollowFrame) -> Result<(), Self::Error>;
}

/// Dispatch the current exclusive object reservation after the tick commits.
/// Repeated calls are safe because command_id is the stable reservation ID.
pub fn dispatch_object_approach<A: NpcMovementAdapter>(
    population: &PopulationState, owner: NpcId, interaction_radius_mm: u64, adapter: &mut A,
) -> Result<bool, A::Error> {
    let Some(reservation) = population.objects.reservation_for(owner) else { return Ok(false); };
    let Some(object) = population.objects.get(reservation.object) else { return Ok(false); };
    adapter.request_object_approach(ObjectApproachRequest {
        command_id: reservation.id, owner, object: reservation.object,
        destination: object.position, interaction_radius_mm,
    })?;
    Ok(true)
}

/// Dispatch only the next leg of a persisted purposeful journey. The host
/// receives its reason and destination; it cannot invent an aimless drive.
pub fn dispatch_purposeful_travel<A: NpcMovementAdapter>(
    population: &PopulationState, owner: NpcId, adapter: &mut A,
) -> Result<bool, A::Error> {
    let Some(journey) = population.travel.journeys()
        .filter(|journey| journey.owner == owner && journey.status == crate::JourneyStatus::Travelling)
        .max_by_key(|journey| (journey.started_tick, journey.id))
    else { return Ok(false); };
    let Some(purpose) = population.travel_purposes.get(&journey.id).cloned() else { return Ok(false); };
    let Some(next_location) = journey.path.get(journey.edge_index.saturating_add(1)).copied() else { return Ok(false); };
    let vehicle = population.activities.active(owner)
        .is_some_and(|activity| activity.kind == ActivityKind::VehicleTravel);
    adapter.request_purposeful_travel(TravelNavigationRequest {
        command_id: journey.id, owner, destination: journey.destination,
        next_location, purpose, vehicle,
    })?;
    Ok(true)
}

/// Publish a real follow frame by combining the engine's sampled actor
/// transform with the simulation's authoritative activity/evidence snapshot.
pub fn publish_follow_observation<M, O>(
    population: &PopulationState, owner: NpcId, tick: sre_core::SimInstant,
    recent_limit: usize, movement: &mut M, observer: &mut O,
) -> Result<bool, FollowAdapterError<M::Error, O::Error>>
where M: NpcMovementAdapter, O: NpcFollowObserver {
    let Some(snapshot) = population.follow_npc(owner, tick, recent_limit) else {
        observer.set_follow_target(None).map_err(FollowAdapterError::Observer)?;
        return Ok(false);
    };
    let motion = movement.observe_motion(owner).map_err(FollowAdapterError::Movement)?;
    let Some(motion) = motion else {
        observer.set_follow_target(None).map_err(FollowAdapterError::Observer)?;
        return Ok(false);
    };
    movement.present_activity(motion.actor_id, snapshot.active_activity.as_ref())
        .map_err(FollowAdapterError::Movement)?;
    observer.set_follow_target(Some(motion.actor_id)).map_err(FollowAdapterError::Observer)?;
    observer.publish_follow_frame(&NpcFollowFrame {
        actor_id: motion.actor_id, position: motion.position, snapshot,
    }).map_err(FollowAdapterError::Observer)?;
    Ok(true)
}

#[derive(Debug, Eq, PartialEq)]
pub enum FollowAdapterError<MovementError, ObserverError> {
    Movement(MovementError),
    Observer(ObserverError),
}
