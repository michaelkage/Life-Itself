//! Engine boundary ports for gameplay control outputs.
//!
//! Implementations live in the game-engine integration layer. These traits
//! keep simulation decisions deterministic while allowing the engine to own
//! camera transforms, rigid-body solvers, viewmodels, and presentation assets.

use sre_core::EntityId;

use crate::{AirControlIntent, PlayerCameraMode, SkateboardIntent};

/// Applies normalized simulation air-control intent to an engine rigid body.
///
/// Implementations are responsible for mass/inertia-aware torque conversion,
/// solver timing, and rejecting entities that are not player-controlled.
pub trait VehiclePhysicsPort {
    type Error;

    fn apply_air_control(
        &mut self,
        vehicle: EntityId,
        intent: AirControlIntent,
    ) -> Result<(), Self::Error>;
}

/// Applies the selected camera mode to a player in the engine presentation layer.
///
/// First-person implementations attach the camera to the head/eye transform,
/// configure weapon viewmodels, and switch to vehicle dashboard cameras when
/// appropriate. Third-person implementations restore the external camera rig.
pub trait PlayerCameraPort {
    type Error;

    fn set_camera_mode(
        &mut self,
        player: EntityId,
        mode: PlayerCameraMode,
    ) -> Result<(), Self::Error>;
}


/// Sends deterministic skateboard control intent to the engine movement solver.
/// Trick animation, board collision, grind rails, and physical impulses remain engine-owned.
pub trait SkateboardPhysicsPort {
    type Error;

    fn apply_skateboard_intent(
        &mut self,
        rider: EntityId,
        intent: SkateboardIntent,
    ) -> Result<(), Self::Error>;
}
