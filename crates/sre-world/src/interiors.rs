use serde::{Deserialize, Serialize};
use sre_config::GameplayConfig;

use crate::WorldError;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum InteriorKind {
    Airliner,
    Submarine,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InteriorSeat {
    pub id: u16,
    pub occupant: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VehicleInterior {
    pub vehicle_id: u64,
    pub kind: InteriorKind,
    pub seats: Vec<InteriorSeat>,
}

impl VehicleInterior {
    pub fn new(vehicle_id: u64, kind: InteriorKind, seat_count: u16) -> Result<Self, WorldError> {
        if seat_count == 0 {
            return Err(WorldError::InvalidCapacity);
        }
        Ok(Self {
            vehicle_id,
            kind,
            seats: (0..seat_count).map(|id| InteriorSeat { id, occupant: None }).collect(),
        })
    }

    pub fn occupant_count(&self) -> usize {
        self.seats.iter().filter(|seat| seat.occupant.is_some()).count()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum InteriorEvent {
    Boarded { vehicle_id: u64, actor_id: u64, seat_id: u16 },
    Exited { vehicle_id: u64, actor_id: u64, seat_id: u16 },
}

pub fn board_vehicle(
    config: &GameplayConfig,
    interior: &mut VehicleInterior,
    actor_id: u64,
    seat_id: u16,
) -> Result<InteriorEvent, WorldError> {
    match interior.kind {
        InteriorKind::Airliner if !config.enable_enterable_airliners => {
            return Err(WorldError::FeatureDisabled("enterable airliners"));
        }
        InteriorKind::Submarine if !config.enable_submarines => {
            return Err(WorldError::FeatureDisabled("submarines"));
        }
        _ => {}
    }
    if interior.seats.iter().any(|seat| seat.occupant == Some(actor_id)) {
        return Err(WorldError::AlreadyParticipating(actor_id));
    }
    let seat = interior.seats.iter_mut().find(|seat| seat.id == seat_id)
        .ok_or(WorldError::UnknownEntity(u64::from(seat_id)))?;
    if seat.occupant.is_some() {
        return Err(WorldError::Occupied(u64::from(seat_id)));
    }
    seat.occupant = Some(actor_id);
    Ok(InteriorEvent::Boarded { vehicle_id: interior.vehicle_id, actor_id, seat_id })
}

pub fn exit_vehicle(
    interior: &mut VehicleInterior,
    actor_id: u64,
) -> Result<InteriorEvent, WorldError> {
    let seat = interior.seats.iter_mut()
        .find(|seat| seat.occupant == Some(actor_id))
        .ok_or(WorldError::NotParticipating(actor_id))?;
    let seat_id = seat.id;
    seat.occupant = None;
    Ok(InteriorEvent::Exited { vehicle_id: interior.vehicle_id, actor_id, seat_id })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SubmarineStatus {
    Operational,
    Emergency,
    HullBreached,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SubmarineState {
    pub vehicle_id: u64,
    pub depth_cm: u32,
    pub ballast_permille: u16,
    pub rated_pressure_kpa: u32,
    pub hull_integrity_permille: u16,
    pub oxygen_remaining_seconds: u32,
    pub status: SubmarineStatus,
}

impl SubmarineState {
    pub fn new(
        vehicle_id: u64,
        rated_pressure_kpa: u32,
        oxygen_capacity_seconds: u32,
    ) -> Result<Self, WorldError> {
        if rated_pressure_kpa <= 101 || oxygen_capacity_seconds == 0 {
            return Err(WorldError::InvalidValue);
        }
        Ok(Self {
            vehicle_id,
            depth_cm: 0,
            ballast_permille: 500,
            rated_pressure_kpa,
            hull_integrity_permille: 1000,
            oxygen_remaining_seconds: oxygen_capacity_seconds,
            status: SubmarineStatus::Operational,
        })
    }

    /// Set depth in centimetres. Pressure is approximated deterministically as
    /// 101 kPa at the surface plus 1 kPa per 10 cm of water depth.
    pub fn set_depth(&mut self, depth_cm: u32) -> Result<(), WorldError> {
        if self.status == SubmarineStatus::HullBreached {
            return Err(WorldError::HullBreached);
        }
        self.depth_cm = depth_cm;
        Ok(())
    }

    pub fn set_ballast_permille(&mut self, ballast_permille: u16) -> Result<SubmarineEvent, WorldError> {
        if self.status == SubmarineStatus::HullBreached {
            return Err(WorldError::HullBreached);
        }
        if ballast_permille > 1000 {
            return Err(WorldError::InvalidValue);
        }
        self.ballast_permille = ballast_permille;
        Ok(SubmarineEvent::BallastChanged { vehicle_id: self.vehicle_id, ballast_permille })
    }

    pub fn ambient_pressure_kpa(&self) -> u32 {
        101_u32.saturating_add(self.depth_cm / 10)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SubmarineEvent {
    BallastChanged { vehicle_id: u64, ballast_permille: u16 },
    PressureWarning { vehicle_id: u64, pressure_kpa: u32 },
    OxygenWarning { vehicle_id: u64, remaining_seconds: u32 },
    HullIntegrityChanged { vehicle_id: u64, integrity_permille: u16 },
    HullBreached { vehicle_id: u64 },
    OxygenDepleted { vehicle_id: u64 },
}

pub fn advance_submarine(
    config: &GameplayConfig,
    state: &mut SubmarineState,
    elapsed_seconds: u32,
    occupied: bool,
) -> Result<Vec<SubmarineEvent>, WorldError> {
    if !config.enable_submarines {
        return Err(WorldError::FeatureDisabled("submarines"));
    }
    if state.status == SubmarineStatus::HullBreached {
        return Err(WorldError::HullBreached);
    }
    let mut events = Vec::new();
    let pressure = state.ambient_pressure_kpa();
    if pressure > state.rated_pressure_kpa {
        state.status = SubmarineStatus::Emergency;
        events.push(SubmarineEvent::PressureWarning {
            vehicle_id: state.vehicle_id,
            pressure_kpa: pressure,
        });
        let excess = pressure - state.rated_pressure_kpa;
        let damage = (u64::from(excess) * u64::from(elapsed_seconds))
            .div_ceil(u64::from(state.rated_pressure_kpa).max(1))
            .max(if elapsed_seconds > 0 { 1 } else { 0 });
        let previous = state.hull_integrity_permille;
        state.hull_integrity_permille = state.hull_integrity_permille
            .saturating_sub(u16::try_from(damage).unwrap_or(u16::MAX));
        if state.hull_integrity_permille != previous {
            events.push(SubmarineEvent::HullIntegrityChanged {
                vehicle_id: state.vehicle_id,
                integrity_permille: state.hull_integrity_permille,
            });
        }
        if state.hull_integrity_permille == 0 {
            state.status = SubmarineStatus::HullBreached;
            events.push(SubmarineEvent::HullBreached { vehicle_id: state.vehicle_id });
            return Ok(events);
        }
    } else if state.status == SubmarineStatus::Emergency && state.oxygen_remaining_seconds > 0 {
        state.status = SubmarineStatus::Operational;
    }

    if occupied && elapsed_seconds > 0 {
        let previous = state.oxygen_remaining_seconds;
        state.oxygen_remaining_seconds = previous.saturating_sub(elapsed_seconds);
        if previous > 60 && state.oxygen_remaining_seconds <= 60 {
            events.push(SubmarineEvent::OxygenWarning {
                vehicle_id: state.vehicle_id,
                remaining_seconds: state.oxygen_remaining_seconds,
            });
        }
        if state.oxygen_remaining_seconds == 0 && previous > 0 {
            state.status = SubmarineStatus::Emergency;
            events.push(SubmarineEvent::OxygenDepleted { vehicle_id: state.vehicle_id });
        }
    }
    Ok(events)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WaterImpact {
    /// Impact velocity in millimetres per second.
    pub impact_speed_mm_per_second: u32,
    /// Water depth in centimetres.
    pub water_depth_cm: u32,
    /// Body condition in permille, where 1000 is fully healthy.
    pub body_condition_permille: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DiveOutcome {
    Survived,
    Injured { severity_permille: u16 },
    Fatal,
}

pub fn resolve_water_impact(
    config: &GameplayConfig,
    impact: WaterImpact,
) -> Result<DiveOutcome, WorldError> {
    if !config.enable_high_dive_survival {
        return Ok(DiveOutcome::Fatal);
    }
    if impact.body_condition_permille > 1000 {
        return Err(WorldError::InvalidValue);
    }
    if impact.water_depth_cm < 250 || impact.impact_speed_mm_per_second > 18_000 {
        return Ok(DiveOutcome::Fatal);
    }
    let speed_penalty = impact.impact_speed_mm_per_second.saturating_sub(8_000) / 20;
    let shallow_penalty = 300_u32.saturating_sub(impact.water_depth_cm) * 2;
    let condition_penalty = 1000_u32 - u32::from(impact.body_condition_permille);
    let severity = speed_penalty.saturating_add(shallow_penalty).saturating_add(condition_penalty)
        .min(1000) as u16;
    if severity == 0 {
        Ok(DiveOutcome::Survived)
    } else if severity < 700 {
        Ok(DiveOutcome::Injured { severity_permille: severity })
    } else {
        Ok(DiveOutcome::Fatal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airliner_boarding_is_feature_gated_and_seat_exclusive() {
        let config = GameplayConfig::default();
        let mut interior = VehicleInterior::new(10, InteriorKind::Airliner, 2).unwrap();
        assert_eq!(board_vehicle(&config, &mut interior, 1, 0).unwrap(),
            InteriorEvent::Boarded { vehicle_id: 10, actor_id: 1, seat_id: 0 });
        assert_eq!(board_vehicle(&config, &mut interior, 2, 0), Err(WorldError::Occupied(0)));
        assert_eq!(exit_vehicle(&mut interior, 1).unwrap(),
            InteriorEvent::Exited { vehicle_id: 10, actor_id: 1, seat_id: 0 });
        let disabled = GameplayConfig { enable_enterable_airliners: false, ..GameplayConfig::default() };
        assert_eq!(board_vehicle(&disabled, &mut interior, 2, 0),
            Err(WorldError::FeatureDisabled("enterable airliners")));
    }

    #[test]
    fn submarine_pressure_damage_and_oxygen_are_deterministic() {
        let config = GameplayConfig::default();
        let mut sub = SubmarineState::new(5, 300, 120).unwrap();
        sub.set_depth(3000).unwrap();
        let events = advance_submarine(&config, &mut sub, 60, true).unwrap();
        assert!(events.contains(&SubmarineEvent::PressureWarning { vehicle_id: 5, pressure_kpa: 401 }));
        assert_eq!(sub.oxygen_remaining_seconds, 60);
        assert_eq!(sub.hull_integrity_permille, 979);
        let again = advance_submarine(&config, &mut sub, 60, true).unwrap();
        assert!(again.contains(&SubmarineEvent::OxygenDepleted { vehicle_id: 5 }));
    }

    #[test]
    fn breached_submarine_cannot_advance() {
        let config = GameplayConfig::default();
        let mut sub = SubmarineState::new(5, 110, 120).unwrap();
        sub.set_depth(100_000).unwrap();
        for _ in 0..10 {
            if advance_submarine(&config, &mut sub, 1000, true).unwrap()
                .contains(&SubmarineEvent::HullBreached { vehicle_id: 5 }) { break; }
        }
        assert_eq!(sub.status, SubmarineStatus::HullBreached);
        assert_eq!(advance_submarine(&config, &mut sub, 1, true), Err(WorldError::HullBreached));
    }

    #[test]
    fn submarine_ballast_is_validated_and_persisted_as_control_intent() {
        let mut sub = SubmarineState::new(6, 400, 300).unwrap();
        assert_eq!(sub.set_ballast_permille(700).unwrap(), SubmarineEvent::BallastChanged { vehicle_id: 6, ballast_permille: 700 });
        assert_eq!(sub.ballast_permille, 700);
        assert_eq!(sub.set_ballast_permille(1001), Err(WorldError::InvalidValue));
    }

    #[test]
    fn water_impact_uses_integer_deterministic_thresholds() {
        let config = GameplayConfig::default();
        assert_eq!(resolve_water_impact(&config, WaterImpact {
            impact_speed_mm_per_second: 8_000, water_depth_cm: 400, body_condition_permille: 1000,
        }).unwrap(), DiveOutcome::Survived);
        assert_eq!(resolve_water_impact(&config, WaterImpact {
            impact_speed_mm_per_second: 20_000, water_depth_cm: 400, body_condition_permille: 1000,
        }).unwrap(), DiveOutcome::Fatal);
    }
}
