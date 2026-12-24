//! Deterministic world-interaction systems for Phase 3 open-world gameplay.
//!
//! The crate owns authoritative domain transitions. Rendering, collision,
//! animation, navigation, audio, and engine physics remain adapter concerns.

mod adapters;
mod combat;
mod dispatch;
mod hospitality;
mod interiors;
mod journal;

pub use adapters::{
    EmergencyDispatchAdapter, HospitalityAdapter, NpcCombatAdapter,
    SubmarinePhysicsAdapter, VehicleInteriorAdapter,
};
pub use combat::{
    resolve_npc_combat_response, resolve_vehicle_access, resolve_weapon_action,
    CombatAction, CombatDisposition, CombatZoneKind, CombatZonePolicy, NpcCombatProfile,
    NpcThreatAssessment, VehicleAccessDecision, WeaponActionDecision,
};
pub use dispatch::{
    DispatchEvent, DispatchJob, DispatchQueue, DispatchRequest, DispatchState, ServiceKind, ServiceRole,
};
pub use hospitality::{
    Hotel, HotelBooking, HotelBookingState, HotelEvent, HotelReservationRequest, HotelRoom,
    MenuItem, Restaurant, RestaurantEvent, RestaurantOrder, RestaurantOrderRequest,
    RestaurantOrderState, SleepRecovery, Table,
};
pub use journal::WorldEventStream;
pub use interiors::{
    advance_submarine, board_vehicle, exit_vehicle, resolve_water_impact,
    DiveOutcome, InteriorEvent, InteriorKind, InteriorSeat, SubmarineEvent,
    SubmarineState, SubmarineStatus, VehicleInterior, WaterImpact,
};

use thiserror::Error;

/// Domain failures are explicit so adapters can distinguish invalid commands,
/// unavailable features, and conflicts without parsing error strings.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum WorldError {
    #[error("feature is disabled: {0}")]
    FeatureDisabled(&'static str),
    #[error("invalid capacity or quantity")]
    InvalidCapacity,
    #[error("entity {0} does not exist")]
    UnknownEntity(u64),
    #[error("resource {0} is unavailable")]
    Unavailable(u64),
    #[error("resource {0} is already occupied or reserved")]
    Occupied(u64),
    #[error("actor {0} is already participating")]
    AlreadyParticipating(u64),
    #[error("actor {0} is not participating")]
    NotParticipating(u64),
    #[error("invalid state transition")]
    InvalidTransition,
    #[error("time interval is invalid")]
    InvalidTimeRange,
    #[error("requested capacity exceeds available capacity")]
    CapacityExceeded,
    #[error("numeric value is outside the supported range")]
    InvalidValue,
    #[error("operation conflicts with an existing identifier")]
    ConflictingIdentifier,
    #[error("submarine has already suffered a catastrophic hull failure")]
    HullBreached,
}

/// Complete serializable Phase 3 world-domain snapshot. The host runtime owns
/// transaction boundaries and persists this value with its tick/event cursor.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldState {
    pub vehicle_interiors: std::collections::BTreeMap<u64, VehicleInterior>,
    pub submarines: std::collections::BTreeMap<u64, SubmarineState>,
    pub hotels: std::collections::BTreeMap<u64, Hotel>,
    pub restaurants: std::collections::BTreeMap<u64, Restaurant>,
    pub dispatch: DispatchQueue,
    pub combat_zones: std::collections::BTreeMap<u64, CombatZonePolicy>,
}

/// Tagged event envelope for the authoritative Phase 3 world event stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum WorldEvent {
    Interior(InteriorEvent),
    Submarine(SubmarineEvent),
    Hotel(HotelEvent),
    Restaurant(RestaurantEvent),
    Dispatch(DispatchEvent),
    NpcDisposition { actor_id: u64, disposition: CombatDisposition },
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn world_snapshot_round_trips_through_persistence_codec() {
        let mut state = WorldState::default();
        state.vehicle_interiors.insert(
            1,
            VehicleInterior::new(1, InteriorKind::Airliner, 12).unwrap(),
        );
        state.submarines.insert(2, SubmarineState::new(2, 450, 3600).unwrap());
        state.hotels.insert(3, Hotel::default());
        state.restaurants.insert(4, Restaurant::default());
        state.combat_zones.insert(5, CombatZonePolicy {
            zone_id: 5,
            kind: CombatZoneKind::SafeZone,
            weapons_restricted: true,
            vehicle_entry_locked: true,
            warning_shots_allowed: false,
            club_combat_allowed: false,
        });

        let encoded = serde_json::to_vec(&state).unwrap();
        let decoded: WorldState = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, state);
    }
}
