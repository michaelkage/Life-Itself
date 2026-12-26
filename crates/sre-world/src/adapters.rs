//! Narrow engine boundary contracts. Implementations belong in the host engine adapter.

use crate::{
    CombatDisposition, DispatchEvent, HotelBookingState, RestaurantOrderState,
    SubmarineState,
};

/// Maps deterministic seat ownership to engine attachment and detach operations.
pub trait VehicleInteriorAdapter {
    type Error;

    fn attach_actor_to_seat(
        &mut self,
        vehicle_id: u64,
        actor_id: u64,
        seat_id: u16,
    ) -> Result<(), Self::Error>;

    fn detach_actor_from_seat(
        &mut self,
        vehicle_id: u64,
        actor_id: u64,
        seat_id: u16,
    ) -> Result<(), Self::Error>;
}

/// Applies the domain submarine target/state to a concrete vehicle physics solver.
pub trait SubmarinePhysicsAdapter {
    type Error;

    fn synchronize_submarine(&mut self, state: &SubmarineState) -> Result<(), Self::Error>;
}

/// Converts an authoritative NPC decision into navigation, animation, and AI commands.
pub trait NpcCombatAdapter {
    type Error;

    fn apply_disposition(
        &mut self,
        actor_id: u64,
        disposition: CombatDisposition,
    ) -> Result<(), Self::Error>;
}

/// Bridges domain hospitality states to venue presentation and guest interaction.
pub trait HospitalityAdapter {
    type Error;

    fn set_booking_presentation(
        &mut self,
        booking_id: u64,
        guest_id: u64,
        state: HotelBookingState,
    ) -> Result<(), Self::Error>;

    fn set_order_presentation(
        &mut self,
        order_id: u64,
        state: RestaurantOrderState,
    ) -> Result<(), Self::Error>;
}

/// Delivers a committed dispatch event to the engine's service-job presentation layer.
pub trait EmergencyDispatchAdapter {
    type Error;

    fn publish_dispatch_event(&mut self, event: DispatchEvent) -> Result<(), Self::Error>;
}


/// Projects committed sandbox-domain state into engine-side presentation and AI systems.
/// Implementations must be invoked only after the host tick transaction commits.
pub trait SandboxPresentationAdapter {
    type Error;

    fn apply_director_state(
        &mut self,
        state: &crate::DirectorModeState,
    ) -> Result<(), Self::Error>;

    fn apply_pet_state(
        &mut self,
        pet: &crate::PetCompanion,
    ) -> Result<(), Self::Error>;

    fn apply_equipment_presentation(
        &mut self,
        actor_id: u64,
        presentation: crate::EquipmentPresentation,
    ) -> Result<(), Self::Error>;

    fn publish_venue_event(
        &mut self,
        event: crate::VenueEvent,
    ) -> Result<(), Self::Error>;
}
