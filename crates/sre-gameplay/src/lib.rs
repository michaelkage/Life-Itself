//! Engine-independent gameplay rules and control intent generation.

mod adapter;
mod camera;
mod loadout;
mod player;
mod skateboard;
mod vehicle;

pub use adapter::{PlayerCameraPort, SkateboardPhysicsPort, VehiclePhysicsPort};
pub use camera::{resolve_camera_mode, PlayerCameraMode};
pub use loadout::{can_equip_weapon, weapon_wheel_is_unrestricted, EquipDecision, WeaponSlot};
pub use player::{can_dual_wield, resolve_stance, stance_modifiers, update_sprint_state, PlayerStance, SprintInput, StanceModifiers, WeaponClass};
pub use skateboard::{resolve_skateboard_input, SkateboardCombo, SkateboardError, SkateboardInput, SkateboardIntent, SkateboardTrick, TrickLanding};
pub use vehicle::{AirControlIntent, VehicleAirControlInput, vehicle_air_control};
