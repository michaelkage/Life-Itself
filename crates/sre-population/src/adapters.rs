//! Post-commit contracts between deterministic NPC simulation and a host engine.
//!
//! These ports never run inside a population transaction. The host executes
//! idempotent commands after commit, reports physical transforms/navigation
//! on a later tick, and renders the authoritative follow snapshot without
//! inventing activity or outcomes.

use crate::{
    ActivityKind, NpcActivity, NpcFollowSnapshot, NpcId, PopulationState,
    TravelPurpose, WorldObjectId, WorldObjectEvent, ObjectEventKind, WorldPosition,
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
    /// Route edge index; the idempotency key is (command_id, leg_index).
    pub leg_index: usize,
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

/// Physical progress on one exact persisted route edge. edge_progress_units
/// is absolute progress on that edge, not a desired/simulated travel budget.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostTravelFeedback {
    pub owner: NpcId,
    pub journey_id: u64,
    pub edge_index: usize,
    pub edge_progress_units: u64,
    pub navigation: HostNavigationState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NpcFollowFrame {
    pub actor_id: u64,
    pub position: WorldPosition,
    pub navigation: HostNavigationState,
    pub snapshot: NpcFollowSnapshot,
}

pub trait NpcMovementAdapter {
    type Error;

    /// Perform collision-aware pathfinding; never teleport the actor.
    /// Implementations must deduplicate commands by command_id.
    fn request_object_approach(&mut self, request: ObjectApproachRequest) -> Result<(), Self::Error>;
    /// Stop a previously requested approach when its reservation terminates.
    fn cancel_object_approach(&mut self, owner: NpcId, object: WorldObjectId, reservation_id: u64) -> Result<(), Self::Error>;

    /// Follow the persisted route leg and supplied purpose. Vehicle use is
    /// never authorized by this adapter without the simulation's journey.
    fn request_purposeful_travel(&mut self, request: TravelNavigationRequest) -> Result<(), Self::Error>;

    /// Return the actor's actual transform and navigation feedback.
    fn observe_motion(&mut self, owner: NpcId) -> Result<Option<HostMotionSnapshot>, Self::Error>;
    /// Sample physical progress for the current purposeful route leg.
    fn observe_travel_feedback(
        &mut self, owner: NpcId, journey_id: u64, edge_index: usize,
    ) -> Result<Option<HostTravelFeedback>, Self::Error>;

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
    if !matches!(
        object.interaction,
        crate::ObjectInteractionState::Reserved { npc, reservation_id, .. }
            | crate::ObjectInteractionState::Approaching { npc, reservation_id, .. }
            if npc == owner && reservation_id == reservation.id
    ) {
        return Ok(false);
    }
    adapter.request_object_approach(ObjectApproachRequest {
        command_id: reservation.id, owner, object: reservation.object,
        destination: object.position, interaction_radius_mm,
    })?;
    Ok(true)
}

/// Cancel host navigation when authoritative object evidence says the
/// reservation ended, the interaction completed, or the object became unusable.
pub fn dispatch_object_terminal_event<A: NpcMovementAdapter>(
    event: &WorldObjectEvent,
    adapter: &mut A,
) -> Result<bool, A::Error> {
    if matches!(
        event.kind,
        ObjectEventKind::Completed
            | ObjectEventKind::Interrupted
            | ObjectEventKind::ReservationReleased
            | ObjectEventKind::BecameUnavailable
    ) {
        adapter.cancel_object_approach(event.npc, event.object, event.reservation_id)?;
        return Ok(true);
    }
    Ok(false)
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
        command_id: journey.id, leg_index: journey.edge_index, owner, destination: journey.destination,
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
        actor_id: motion.actor_id, position: motion.position, navigation: motion.navigation, snapshot,
    }).map_err(FollowAdapterError::Observer)?;
    Ok(true)
}

#[derive(Debug, Eq, PartialEq)]
pub enum FollowAdapterError<MovementError, ObserverError> {
    Movement(MovementError),
    Observer(ObserverError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ActivityPurpose, GoalBook, HouseholdId, InteractionCapability, LifeStage,
        NpcRecord, ObjectAvailability, ObjectInteractionState, ObjectOwnership,
        PopulationTier, WorldObject, WorldObjectKind, LocationId, TravelJourney, RouteEdge, RouteEdgeId, JourneyStatus,
    };
    use std::collections::BTreeSet;

    #[derive(Default)]
    struct MockMovement {
        object_requests: Vec<ObjectApproachRequest>,
        cancelled: Vec<(NpcId, WorldObjectId, u64)>,
        travel_requests: Vec<TravelNavigationRequest>,
        motion: Option<HostMotionSnapshot>,
        presented: usize,
    }
    impl NpcMovementAdapter for MockMovement {
        type Error = ();
        fn request_object_approach(&mut self, request: ObjectApproachRequest) -> Result<(), Self::Error> {
            self.object_requests.push(request);
            Ok(())
        }
        fn cancel_object_approach(&mut self, owner: NpcId, object: WorldObjectId, reservation_id: u64) -> Result<(), Self::Error> {
            self.cancelled.push((owner, object, reservation_id));
            Ok(())
        }
        fn request_purposeful_travel(&mut self, request: TravelNavigationRequest) -> Result<(), Self::Error> {
            self.travel_requests.push(request);
            Ok(())
        }
        fn observe_motion(&mut self, _owner: NpcId) -> Result<Option<HostMotionSnapshot>, Self::Error> {
            Ok(self.motion)
        }
        fn observe_travel_feedback(
            &mut self, _owner: NpcId, _journey_id: u64, _edge_index: usize,
        ) -> Result<Option<HostTravelFeedback>, Self::Error> { Ok(None) }
        fn present_activity(&mut self, _actor_id: u64, _activity: Option<&NpcActivity>) -> Result<(), Self::Error> {
            self.presented += 1;
            Ok(())
        }
    }

    #[derive(Default)]
    struct MockObserver {
        target: Option<u64>,
        frames: Vec<NpcFollowFrame>,
    }
    impl NpcFollowObserver for MockObserver {
        type Error = ();
        fn set_follow_target(&mut self, actor_id: Option<u64>) -> Result<(), Self::Error> {
            self.target = actor_id;
            Ok(())
        }
        fn publish_follow_frame(&mut self, frame: &NpcFollowFrame) -> Result<(), Self::Error> {
            self.frames.push(frame.clone());
            Ok(())
        }
    }

    fn population_with_approaching_npc() -> PopulationState {
        let mut population = PopulationState::default();
        population.npcs.insert(NpcId(4), NpcRecord {
            id: NpcId(4), household: HouseholdId(4), life_stage: LifeStage::Adult,
            birth_tick: sre_core::SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        population.objects.register(WorldObject {
            id: WorldObjectId(40), kind: WorldObjectKind::Chair, name: "bench".into(),
            location: LocationId(4), position: WorldPosition { x_mm: 4_000, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership::default(), availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Sit]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }).unwrap();
        population.identify_and_approach_object(
            NpcId(4), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 },
            InteractionCapability::Sit, ActivityPurpose::Need("rest".into()),
            sre_core::SimInstant::from_ticks(1),
        ).unwrap();
        population
    }

    #[test]
    fn object_approach_dispatch_uses_reserved_target_and_stable_command_id() {
        let population = population_with_approaching_npc();
        let mut movement = MockMovement::default();
        assert!(dispatch_object_approach(&population, NpcId(4), 250, &mut movement).unwrap());
        let request = movement.object_requests.first().unwrap();
        assert_eq!(request.command_id, population.objects.reservation_for(NpcId(4)).unwrap().id);
        assert_eq!(request.object, WorldObjectId(40));
        assert_eq!(request.destination.x_mm, 4_000);
        assert_eq!(request.interaction_radius_mm, 250);
    }

    #[test]
    fn terminal_object_evidence_cancels_stale_host_navigation() {
        let event = WorldObjectEvent {
            id: 1, reservation_id: 99, npc: NpcId(4), object: WorldObjectId(40),
            tick: sre_core::SimInstant::from_ticks(2), kind: ObjectEventKind::Interrupted,
            capability: InteractionCapability::Sit, description: "reservation released".into(),
            position: WorldPosition { x_mm: 4_000, y_mm: 0, z_mm: 0 }, progress_milli: 0,
        };
        let mut movement = MockMovement::default();
        assert!(dispatch_object_terminal_event(&event, &mut movement).unwrap());
        assert_eq!(movement.cancelled, vec![(NpcId(4), WorldObjectId(40), 99)]);
    }

    #[test]
    fn follow_observation_uses_real_transform_and_authoritative_object_evidence() {
        let population = population_with_approaching_npc();
        let mut movement = MockMovement {
            motion: Some(HostMotionSnapshot {
                actor_id: 404, position: WorldPosition { x_mm: 1_500, y_mm: 0, z_mm: 0 },
                navigation: HostNavigationState::Moving,
            }),
            ..MockMovement::default()
        };
        let mut observer = MockObserver::default();
        assert!(publish_follow_observation(
            &population, NpcId(4), sre_core::SimInstant::from_ticks(1), 10,
            &mut movement, &mut observer,
        ).unwrap());
        assert_eq!(observer.target, Some(404));
        assert_eq!(observer.frames[0].position.x_mm, 1_500);
        assert_eq!(observer.frames[0].navigation, HostNavigationState::Moving);
        assert!(observer.frames[0].snapshot.recent_object_events.iter()
            .any(|event| event.kind == crate::ObjectEventKind::Approaching));
        assert_eq!(movement.presented, 1);
    }

    #[test]
    fn vehicle_navigation_requires_and_carries_a_persisted_purposeful_journey() {
        let mut population = PopulationState::default();
        population.npcs.insert(NpcId(4), NpcRecord {
            id: NpcId(4), household: HouseholdId(4), life_stage: LifeStage::Adult,
            birth_tick: sre_core::SimInstant::ZERO, alive: true, tier: PopulationTier::Full,
            goals: GoalBook::default(),
        });
        let journey = TravelJourney {
            id: 77, owner: NpcId(4), origin: LocationId(4), destination: LocationId(6),
            path: vec![LocationId(4), LocationId(5), LocationId(6)],
            edges: vec![
                RouteEdge { id: RouteEdgeId(1), from: LocationId(4), to: LocationId(5), cost_units: 10 },
                RouteEdge { id: RouteEdgeId(2), from: LocationId(5), to: LocationId(6), cost_units: 10 },
            ],
            edge_index: 0, edge_progress: 0, started_tick: sre_core::SimInstant::ZERO,
            arrived_tick: None, status: JourneyStatus::Travelling,
        };
        population.start_purposeful_travel(
            journey, TravelPurpose::Need("reach the grocery store".into()), true,
        ).unwrap();
        let mut movement = MockMovement::default();
        assert!(dispatch_purposeful_travel(&population, NpcId(4), &mut movement).unwrap());
        let request = movement.travel_requests.first().unwrap();
        assert_eq!(request.command_id, 77);
        assert_eq!(request.leg_index, 0);
        assert_eq!(request.destination, LocationId(6));
        assert_eq!(request.next_location, LocationId(5));
        assert_eq!(request.purpose, TravelPurpose::Need("reach the grocery store".into()));
        assert!(request.vehicle);
    }

    #[test]
    fn entering_a_vehicle_object_does_not_dispatch_a_vehicle_journey() {
        let population = population_with_approaching_npc();
        let mut movement = MockMovement::default();
        assert!(!dispatch_purposeful_travel(&population, NpcId(4), &mut movement).unwrap());
        assert!(movement.travel_requests.is_empty());
    }
}
