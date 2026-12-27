use sre_config::GameplayConfig;

/// Normalized player input and vehicle state needed by the airborne control rule.
///
/// Axes use the inclusive range -1000..=1000. `up_z_milli` is the world-space
/// up-vector Z component scaled by 1000. Speed is expressed in millimetres per
/// second so the recovery threshold is deterministic and unit-explicit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VehicleAirControlInput {
    pub airborne: bool,
    pub pitch_axis: i16,
    pub roll_axis: i16,
    pub up_z_milli: i16,
    pub speed_mm_per_second: u32,
}

/// Engine-neutral normalized torque intent.
///
/// The physics adapter maps these axes to its own mass/inertia-aware torque
/// units. The simulation decides whether the controls are allowed and whether
/// inverted recovery is active; it does not assume a particular solver.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AirControlIntent {
    pub pitch_axis: i16,
    pub roll_axis: i16,
    pub recovering_inverted: bool,
}

const AXIS_LIMIT: i16 = 1000;
const INVERTED_UP_Z_THRESHOLD_MILLI: i16 = -500;
const NEAR_ZERO_SPEED_MM_PER_SECOND: u32 = 250;

fn clamp_axis(axis: i16) -> i16 {
    axis.clamp(-AXIS_LIMIT, AXIS_LIMIT)
}

/// Computes player vehicle air-control intent under the global feature policy.
///
/// Normal airborne pitch/roll controls require `enable_vehicle_air_control`.
/// Inverted recovery is additionally enabled when the vehicle's up-vector Z is
/// below -0.5 and speed is at or below 0.25 m/s. The returned axes are inputs
/// to the engine physics adapter, not forces applied directly to a rigid body.
pub fn vehicle_air_control(
    config: &GameplayConfig,
    input: VehicleAirControlInput,
) -> AirControlIntent {
    if !config.enable_vehicle_air_control {
        return AirControlIntent::default();
    }

    let recovering_inverted = input.up_z_milli < INVERTED_UP_Z_THRESHOLD_MILLI
        && input.speed_mm_per_second <= NEAR_ZERO_SPEED_MM_PER_SECOND;

    if !input.airborne && !recovering_inverted {
        return AirControlIntent::default();
    }

    AirControlIntent {
        pitch_axis: if input.airborne {
            clamp_axis(input.pitch_axis)
        } else {
            0
        },
        roll_axis: clamp_axis(input.roll_axis),
        recovering_inverted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> VehicleAirControlInput {
        VehicleAirControlInput {
            airborne: true,
            pitch_axis: 400,
            roll_axis: -700,
            up_z_milli: 1000,
            speed_mm_per_second: 12_000,
        }
    }

    #[test]
    fn airborne_inputs_become_normalized_control_intent() {
        let intent = vehicle_air_control(&GameplayConfig::default(), input());
        assert_eq!(intent.pitch_axis, 400);
        assert_eq!(intent.roll_axis, -700);
        assert!(!intent.recovering_inverted);
    }

    #[test]
    fn axes_are_clamped_to_the_documented_range() {
        let intent = vehicle_air_control(
            &GameplayConfig::default(),
            VehicleAirControlInput {
                pitch_axis: i16::MAX,
                roll_axis: i16::MIN,
                ..input()
            },
        );
        assert_eq!(intent.pitch_axis, AXIS_LIMIT);
        assert_eq!(intent.roll_axis, -AXIS_LIMIT);
    }

    #[test]
    fn inverted_stationary_vehicle_can_roll_without_airborne_flag() {
        let intent = vehicle_air_control(
            &GameplayConfig::default(),
            VehicleAirControlInput {
                airborne: false,
                up_z_milli: -501,
                speed_mm_per_second: 250,
                ..input()
            },
        );
        assert_eq!(intent.pitch_axis, 0);
        assert_eq!(intent.roll_axis, -700);
        assert!(intent.recovering_inverted);
    }

    #[test]
    fn inverted_recovery_requires_both_orientation_and_low_speed() {
        let config = GameplayConfig::default();
        let not_inverted = vehicle_air_control(
            &config,
            VehicleAirControlInput { up_z_milli: -500, speed_mm_per_second: 0, airborne: false, ..input() },
        );
        let moving = vehicle_air_control(
            &config,
            VehicleAirControlInput { up_z_milli: -900, speed_mm_per_second: 251, airborne: false, ..input() },
        );
        assert_eq!(not_inverted, AirControlIntent::default());
        assert_eq!(moving, AirControlIntent::default());
    }

    #[test]
    fn disabled_feature_produces_no_control_intent() {
        let config = GameplayConfig {
            enable_vehicle_air_control: false,
            ..GameplayConfig::default()
        };
        assert_eq!(vehicle_air_control(&config, input()), AirControlIntent::default());
    }
}
