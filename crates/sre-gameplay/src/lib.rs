//! Engine-independent gameplay rules and control intent generation.

mod player;
mod vehicle;

pub use player::{can_dual_wield, resolve_stance, update_sprint_state, PlayerStance, SprintInput, WeaponClass};
pub use vehicle::{AirControlIntent, VehicleAirControlInput, vehicle_air_control};
