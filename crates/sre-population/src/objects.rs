//! Deterministic spatial world-object discovery, reservation and interaction.
//!
//! Objects are authoritative domain entities. NPCs may only interact with an
//! object after selecting a reachable candidate, reserving it, and arriving
//! within the configured interaction radius. This module has no timers,
//! autonomous jobs, rendering, or implicit vehicle dispatch.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use sre_core::SimInstant;
use crate::{NpcId, LocationId};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorldObjectId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorldPosition { pub x_mm: i64, pub y_mm: i64, pub z_mm: i64 }

impl WorldPosition {
    pub fn distance_squared_mm(self, other: Self) -> u128 {
        let dx = (i128::from(self.x_mm) - i128::from(other.x_mm)).unsigned_abs();
        let dy = (i128::from(self.y_mm) - i128::from(other.y_mm)).unsigned_abs();
        let dz = (i128::from(self.z_mm) - i128::from(other.z_mm)).unsigned_abs();
        dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)).saturating_add(dz.saturating_mul(dz))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum WorldObjectKind { Chair, Workstation, Item, Container, Door, ServicePoint, Vehicle, Other }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum InteractionCapability { Sit, Work, Take, Use, Open, Inspect, EnterVehicle, Refuel, Repair }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ObjectAvailability { Available, Unavailable, Closed }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ObjectOwnership {
    pub owner: Option<NpcId>,
    /// Explicitly granted access. The owner always has access.
    pub permitted_npcs: BTreeSet<NpcId>,
    pub public: bool,
}
impl Default for ObjectOwnership {
    fn default() -> Self { Self { owner: None, permitted_npcs: BTreeSet::new(), public: true } }
}
impl ObjectOwnership {
    fn allows(&self, npc: NpcId) -> bool {
        self.public || self.owner == Some(npc) || self.permitted_npcs.contains(&npc)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ObjectInteractionState {
    Available,
    Reserved { npc: NpcId, reservation_id: u64, since: SimInstant },
    Approaching { npc: NpcId, reservation_id: u64, since: SimInstant },
    InProgress { npc: NpcId, reservation_id: u64, started: SimInstant, last_progress_tick: SimInstant, progress_milli: u16 },
    /// A completed Sit/Work interaction keeps exclusive ownership until the
    /// NPC explicitly vacates or the object becomes unavailable.
    Occupied { npc: NpcId, reservation_id: u64, since: SimInstant, capability: InteractionCapability },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorldObject {
    pub id: WorldObjectId,
    pub kind: WorldObjectKind,
    pub name: String,
    pub location: LocationId,
    pub position: WorldPosition,
    pub ownership: ObjectOwnership,
    pub availability: ObjectAvailability,
    pub capabilities: BTreeSet<InteractionCapability>,
    pub interaction: ObjectInteractionState,
    /// Current stock/uses for consumable or takeable objects. Zero means empty.
    pub quantity: Option<u32>,
}

impl WorldObject {
    pub fn validate(&self) -> Result<(), ObjectError> {
        if self.id.0 == 0 || self.name.trim().is_empty() || self.capabilities.is_empty()
            || matches!(&self.interaction, ObjectInteractionState::InProgress { progress_milli, .. } if *progress_milli > 1_000)
        { return Err(ObjectError::InvalidObject(self.id)); }
        if self.quantity == Some(0) && self.capabilities.contains(&InteractionCapability::Take) {
            return Err(ObjectError::InvalidObject(self.id));
        }
        Ok(())
    }
    fn usable_by(&self, npc: NpcId, capability: InteractionCapability) -> bool {
        self.availability == ObjectAvailability::Available
            && self.ownership.allows(npc)
            && self.capabilities.contains(&capability)
            && matches!(&self.interaction, ObjectInteractionState::Available)
            && self.quantity != Some(0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ObjectEventKind { Discovered, Reserved, Approaching, Arrived, Started, Progressed, Completed, Interrupted, ReservationReleased, BecameUnavailable }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorldObjectEvent {
    pub id: u64,
    /// Reservation command identity used to cancel/reconcile host navigation.
    pub reservation_id: u64,
    pub npc: NpcId,
    pub object: WorldObjectId,
    pub tick: SimInstant,
    pub kind: ObjectEventKind,
    pub capability: InteractionCapability,
    pub description: String,
    pub position: WorldPosition,
    pub progress_milli: u16,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ObjectReservation {
    pub id: u64,
    pub npc: NpcId,
    pub object: WorldObjectId,
    pub capability: InteractionCapability,
    pub reserved_tick: SimInstant,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorldObjectLedger {
    objects: BTreeMap<WorldObjectId, WorldObject>,
    reservations: BTreeMap<u64, ObjectReservation>,
    events: BTreeMap<(NpcId, u64), WorldObjectEvent>,
    next_reservation_id: u64,
    next_event_id: BTreeMap<NpcId, u64>,
}

impl WorldObjectLedger {
    pub fn register(&mut self, object: WorldObject) -> Result<(), ObjectError> {
        object.validate()?;
        if self.objects.contains_key(&object.id) { return Err(ObjectError::DuplicateObject(object.id)); }
        self.objects.insert(object.id, object);
        Ok(())
    }
    pub fn get(&self, id: WorldObjectId) -> Option<&WorldObject> { self.objects.get(&id) }
    pub fn iter(&self) -> impl Iterator<Item = &WorldObject> { self.objects.values() }
    pub fn events(&self, npc: NpcId) -> impl Iterator<Item = &WorldObjectEvent> {
        self.events.range((npc, 0)..=(npc, u64::MAX)).map(|(_, event)| event)
    }
    pub fn reservation_for(&self, npc: NpcId) -> Option<&ObjectReservation> {
        self.reservations.values().find(|reservation| reservation.npc == npc)
    }

    /// Returns authoritative progress and last-progress tick for the NPC's
    /// current interaction, if it has physically arrived and started.
    pub fn interaction_progress(&self, npc: NpcId) -> Option<(u16, SimInstant)> {
        let reservation = self.reservation_for(npc)?;
        let object = self.objects.get(&reservation.object)?;
        match &object.interaction {
            ObjectInteractionState::InProgress {
                npc: owner, reservation_id, last_progress_tick, progress_milli, ..
            } if *owner == npc && *reservation_id == reservation.id =>
                Some((*progress_milli, *last_progress_tick)),
            _ => None,
        }
    }

    /// Chooses the nearest currently usable object. Equal distances resolve by
    /// stable object ID, never hash-map or insertion order.
    pub fn nearest_usable(
        &self, npc: NpcId, position: WorldPosition, capability: InteractionCapability,
    ) -> Option<&WorldObject> {
        self.objects.values().filter(|object| object.usable_by(npc, capability))
            .min_by_key(|object| (position.distance_squared_mm(object.position), object.id))
    }

    /// Reserves the nearest valid target before an NPC approaches it. A
    /// reservation is exclusive across all NPCs and interaction types.
    pub fn reserve_nearest(&mut self, npc: NpcId, position: WorldPosition, capability: InteractionCapability, tick: SimInstant) -> Result<ObjectReservation, ObjectError> {
        let mut staged = self.clone();
        let result = staged.reserve_nearest_inner(npc, position, capability, tick)?;
        *self = staged;
        Ok(result)
    }

    /// Reserves one explicitly selected object. This is used when a higher-level
    /// planner has already selected a concrete shop, workstation or resource;
    /// it must not silently substitute a different nearest object.
    pub fn reserve_exact(
        &mut self,
        npc: NpcId,
        object_id: WorldObjectId,
        capability: InteractionCapability,
        tick: SimInstant,
    ) -> Result<ObjectReservation, ObjectError> {
        let mut staged = self.clone();
        let result = staged.reserve_exact_inner(npc, object_id, capability, tick)?;
        *self = staged;
        Ok(result)
    }

    fn reserve_exact_inner(
        &mut self,
        npc: NpcId,
        object_id: WorldObjectId,
        capability: InteractionCapability,
        tick: SimInstant,
    ) -> Result<ObjectReservation, ObjectError> {
        if self.reservation_for(npc).is_some() {
            return Err(ObjectError::NpcAlreadyReserved(npc));
        }
        let object = self.objects.get(&object_id).ok_or(ObjectError::UnknownObject(object_id))?;
        if !object.usable_by(npc, capability) {
            return Err(ObjectError::NoLongerUsable(object_id));
        }
        let id = self.next_reservation_id.checked_add(1).ok_or(ObjectError::ReservationIdExhausted)?;
        let object = self.objects.get_mut(&object_id).expect("validated object exists");
        object.interaction = ObjectInteractionState::Reserved { npc, reservation_id: id, since: tick };
        let reservation = ObjectReservation { id, npc, object: object_id, capability, reserved_tick: tick };
        self.reservations.insert(id, reservation.clone());
        self.next_reservation_id = id;
        let object_name = object.name.clone();
        let object_position = object.position;
        self.emit(
            npc, object_id, tick, ObjectEventKind::Discovered, capability,
            format!("selected usable {object_name} {}", object_id.0), object_position, 0,
        )?;
        self.emit(
            npc, object_id, tick, ObjectEventKind::Reserved, capability,
            format!("reserved selected {object_name} exclusively"), object_position, 0,
        )?;
        Ok(reservation)
    }

    fn reserve_nearest_inner(
        &mut self, npc: NpcId, position: WorldPosition, capability: InteractionCapability,
        tick: SimInstant,
    ) -> Result<ObjectReservation, ObjectError> {
        if self.reservation_for(npc).is_some() { return Err(ObjectError::NpcAlreadyReserved(npc)); }
        let object_id = self.nearest_usable(npc, position, capability)
            .map(|object| object.id).ok_or(ObjectError::NoUsableObject(capability))?;
        let id = self.next_reservation_id.checked_add(1).ok_or(ObjectError::ReservationIdExhausted)?;
        let object = self.objects.get_mut(&object_id).expect("selected object exists");
        object.interaction = ObjectInteractionState::Reserved { npc, reservation_id: id, since: tick };
        let reservation = ObjectReservation { id, npc, object: object_id, capability, reserved_tick: tick };
        self.reservations.insert(id, reservation.clone());
        self.next_reservation_id = id;
        let object_name = object.name.clone();
        let object_position = object.position;
        self.emit(npc, object_id, tick, ObjectEventKind::Discovered, capability, format!("identified usable {object_name} {}", object_id.0), object_position, 0)?;
        self.emit(npc, object_id, tick, ObjectEventKind::Reserved, capability, format!("reserved {object_name} exclusively"), object_position, 0)?;
        Ok(reservation)
    }

    /// Marks a reserved object as the NPC's approach target. Physical movement
    /// is driven by the host navigation adapter; this ledger never teleports.
    pub fn begin_approach(&mut self, npc: NpcId, tick: SimInstant) -> Result<WorldObjectId, ObjectError> {
        let mut staged = self.clone();
        let result = staged.begin_approach_inner(npc, tick)?;
        *self = staged;
        Ok(result)
    }

    fn begin_approach_inner(&mut self, npc: NpcId, tick: SimInstant) -> Result<WorldObjectId, ObjectError> {
        let reservation = self.reservation_for(npc).cloned().ok_or(ObjectError::NoReservation(npc))?;
        let object = self.objects.get_mut(&reservation.object).ok_or(ObjectError::UnknownObject(reservation.object))?;
        match &object.interaction {
            ObjectInteractionState::Reserved { npc: owner, reservation_id, .. } if *owner == npc && *reservation_id == reservation.id => {},
            _ => return Err(ObjectError::ReservationLost(reservation.object)),
        }
        object.interaction = ObjectInteractionState::Approaching { npc, reservation_id: reservation.id, since: tick };
        let id = object.id;
        let name = object.name.clone();
        let position = object.position;
        self.emit(npc, id, tick, ObjectEventKind::Approaching, reservation.capability, format!("approaching {name}"), position, 0)?;
        Ok(id)
    }

    /// Starts an interaction only after the host reports arrival within the
    /// interaction radius. Ownership, availability and reservation are
    /// revalidated at the point of use.
    pub fn arrive_and_start(&mut self, npc: NpcId, npc_position: WorldPosition, radius_mm: u64, tick: SimInstant) -> Result<WorldObjectId, ObjectError> {
        let mut staged = self.clone();
        let result = staged.arrive_and_start_inner(npc, npc_position, radius_mm, tick)?;
        *self = staged;
        Ok(result)
    }

    fn arrive_and_start_inner(
        &mut self, npc: NpcId, npc_position: WorldPosition, radius_mm: u64, tick: SimInstant,
    ) -> Result<WorldObjectId, ObjectError> {
        let reservation = self.reservation_for(npc).cloned().ok_or(ObjectError::NoReservation(npc))?;
        let object = self.objects.get_mut(&reservation.object).ok_or(ObjectError::UnknownObject(reservation.object))?;
        let in_range = npc_position.distance_squared_mm(object.position) <= u128::from(radius_mm) * u128::from(radius_mm);
        if !in_range { return Err(ObjectError::NotInRange(reservation.object)); }
        if object.availability != ObjectAvailability::Available || !object.ownership.allows(npc)
            || !object.capabilities.contains(&reservation.capability) {
            return Err(ObjectError::NoLongerUsable(reservation.object));
        }
        match &object.interaction {
            ObjectInteractionState::Approaching { npc: owner, reservation_id, .. }
                if *owner == npc && *reservation_id == reservation.id => {},
            _ => return Err(ObjectError::ReservationLost(reservation.object)),
        }
        object.interaction = ObjectInteractionState::InProgress { npc, reservation_id: reservation.id, started: tick, last_progress_tick: tick, progress_milli: 0 };
        let id = object.id;
        let name = object.name.clone();
        let position = object.position;
        self.emit(npc, id, tick, ObjectEventKind::Arrived, reservation.capability, format!("arrived at {name}"), position, 0)?;
        self.emit(npc, id, tick, ObjectEventKind::Started, reservation.capability, format!("started {:?} interaction with {name}", reservation.capability), position, 0)?;
        Ok(id)
    }

    pub fn advance_interaction(&mut self, npc: NpcId, tick: SimInstant, progress_milli: u16) -> Result<WorldObjectEvent, ObjectError> {
        let mut staged = self.clone();
        let result = staged.advance_interaction_inner(npc, tick, progress_milli)?;
        *self = staged;
        Ok(result)
    }

    fn advance_interaction_inner(
        &mut self, npc: NpcId, tick: SimInstant, progress_milli: u16,
    ) -> Result<WorldObjectEvent, ObjectError> {
        if progress_milli == 0 || progress_milli > 1_000 { return Err(ObjectError::InvalidProgress); }
        let reservation = self.reservation_for(npc).cloned().ok_or(ObjectError::NoReservation(npc))?;
        let object = self.objects.get_mut(&reservation.object).ok_or(ObjectError::UnknownObject(reservation.object))?;
        let (started, last_progress_tick, previous) = match &object.interaction {
            ObjectInteractionState::InProgress { npc: owner, reservation_id, started, last_progress_tick, progress_milli }
                if *owner == npc && *reservation_id == reservation.id => (*started, *last_progress_tick, *progress_milli),
            _ => return Err(ObjectError::InteractionNotActive(npc)),
        };
        if tick <= last_progress_tick || tick < started || progress_milli <= previous { return Err(ObjectError::InvalidProgress); }
        object.interaction = ObjectInteractionState::InProgress { npc, reservation_id: reservation.id, started, last_progress_tick: tick, progress_milli };
        let id = object.id;
        let capability = reservation.capability;
        let position = object.position;
        self.emit(npc, id, tick, ObjectEventKind::Progressed, capability, format!("{:?} interaction at {}% complete", capability, progress_milli / 10), position, progress_milli)
    }

    /// Completes the interaction exactly once. Sit/Work transitions to a
    /// persistent occupied session; transient capabilities release normally.
    /// Taking an item decrements its world stock atomically.
    pub fn complete_interaction(&mut self, npc: NpcId, tick: SimInstant) -> Result<WorldObjectEvent, ObjectError> {
        let mut staged = self.clone();
        let result = staged.complete_interaction_inner(npc, tick)?;
        *self = staged;
        Ok(result)
    }

    fn complete_interaction_inner(&mut self, npc: NpcId, tick: SimInstant) -> Result<WorldObjectEvent, ObjectError> {
        let reservation = self.reservation_for(npc).cloned().ok_or(ObjectError::NoReservation(npc))?;
        let (id, name, position) = {
            let object = self.objects.get_mut(&reservation.object).ok_or(ObjectError::UnknownObject(reservation.object))?;
            let last_progress_tick = match &object.interaction {
                ObjectInteractionState::InProgress { npc: owner, reservation_id, last_progress_tick, progress_milli: 1_000, .. }
                    if *owner == npc && *reservation_id == reservation.id => *last_progress_tick,
                _ => return Err(ObjectError::InteractionNotComplete(npc)),
            };
            if tick < last_progress_tick { return Err(ObjectError::InvalidProgress); }
            if reservation.capability == InteractionCapability::Take {
                if let Some(quantity) = object.quantity.as_mut() {
                    *quantity = quantity.checked_sub(1).ok_or(ObjectError::ObjectOutOfStock(object.id))?;
                    if *quantity == 0 { object.availability = ObjectAvailability::Unavailable; }
                }
            }
            if matches!(reservation.capability, InteractionCapability::Sit | InteractionCapability::Work) {
                object.interaction = ObjectInteractionState::Occupied {
                    npc, reservation_id: reservation.id, since: tick,
                    capability: reservation.capability,
                };
            } else {
                object.interaction = ObjectInteractionState::Available;
            }
            (object.id, object.name.clone(), object.position)
        };
        let event = self.emit(
            npc, id, tick, ObjectEventKind::Completed, reservation.capability,
            format!("completed {:?} interaction with {name}", reservation.capability), position, 1_000,
        )?;
        if !matches!(reservation.capability, InteractionCapability::Sit | InteractionCapability::Work) {
            self.reservations.remove(&reservation.id);
        }
        Ok(event)
    }

    /// Releases a completed seated/workstation session. Occupancy is never
    /// time-expired; the owning NPC or an authoritative availability change
    /// must explicitly end it.
    pub fn vacate(&mut self, npc: NpcId, tick: SimInstant) -> Result<WorldObjectEvent, ObjectError> {
        let mut staged = self.clone();
        let event = staged.vacate_inner(npc, tick)?;
        *self = staged;
        Ok(event)
    }

    fn vacate_inner(&mut self, npc: NpcId, tick: SimInstant) -> Result<WorldObjectEvent, ObjectError> {
        let reservation = self.reservation_for(npc).cloned().ok_or(ObjectError::NoReservation(npc))?;
        let position = {
            let object = self.objects.get_mut(&reservation.object).ok_or(ObjectError::UnknownObject(reservation.object))?;
            match &object.interaction {
                ObjectInteractionState::Occupied { npc: owner, reservation_id, .. }
                    if *owner == npc && *reservation_id == reservation.id => {}
                _ => return Err(ObjectError::NotOccupied(npc)),
            }
            object.interaction = ObjectInteractionState::Available;
            object.position
        };
        let event = self.emit(
            npc, reservation.object, tick, ObjectEventKind::ReservationReleased,
            reservation.capability, "NPC vacated occupied object".into(), position, 1_000,
        )?;
        self.reservations.remove(&reservation.id);
        Ok(event)
    }

    pub fn interrupt_interaction(&mut self, npc: NpcId, tick: SimInstant, reason: &str) -> Result<WorldObjectEvent, ObjectError> {
        let mut staged = self.clone();
        let result = staged.interrupt_interaction_inner(npc, tick, reason)?;
        *self = staged;
        Ok(result)
    }

    fn interrupt_interaction_inner(&mut self, npc: NpcId, tick: SimInstant, reason: &str) -> Result<WorldObjectEvent, ObjectError> {
        if reason.trim().is_empty() { return Err(ObjectError::EmptyDescription); }
        let reservation = self.reservation_for(npc).cloned().ok_or(ObjectError::NoReservation(npc))?;
        let position = {
            let object = self.objects.get_mut(&reservation.object).ok_or(ObjectError::UnknownObject(reservation.object))?;
            match &object.interaction {
                ObjectInteractionState::Reserved { npc: owner, reservation_id, .. }
                | ObjectInteractionState::Approaching { npc: owner, reservation_id, .. }
                | ObjectInteractionState::InProgress { npc: owner, reservation_id, .. }
                    if *owner == npc && *reservation_id == reservation.id => {}
                ObjectInteractionState::Occupied { .. } => return Err(ObjectError::NotOccupied(npc)),
                _ => return Err(ObjectError::ReservationLost(reservation.object)),
            }
            object.interaction = ObjectInteractionState::Available;
            object.position
        };
        let event = self.emit(
            npc, reservation.object, tick, ObjectEventKind::Interrupted,
            reservation.capability, reason.to_owned(), position, 0,
        )?;
        self.reservations.remove(&reservation.id);
        Ok(event)
    }

    pub fn set_availability(&mut self, id: WorldObjectId, availability: ObjectAvailability, tick: SimInstant) -> Result<(), ObjectError> {
        let mut staged = self.clone();
        staged.set_availability_inner(id, availability, tick)?;
        *self = staged;
        Ok(())
    }

    fn set_availability_inner(&mut self, id: WorldObjectId, availability: ObjectAvailability, tick: SimInstant) -> Result<(), ObjectError> {
        let pending = {
            let object = self.objects.get_mut(&id).ok_or(ObjectError::UnknownObject(id))?;
            object.availability = availability;
            if availability != ObjectAvailability::Available {
                match &object.interaction {
                    ObjectInteractionState::Reserved { npc, reservation_id, .. }
                    | ObjectInteractionState::Approaching { npc, reservation_id, .. }
                    | ObjectInteractionState::InProgress { npc, reservation_id, .. }
                    | ObjectInteractionState::Occupied { npc, reservation_id, .. } => {
                        let pending = (*npc, *reservation_id, object.name.clone(), object.position);
                        object.interaction = ObjectInteractionState::Available;
                        Some(pending)
                    }
                    ObjectInteractionState::Available => None,
                }
            } else {
                None
            }
        };
        if let Some((npc, reservation_id, name, position)) = pending {
            let capability = self.reservations.get(&reservation_id)
                .filter(|reservation| reservation.npc == npc && reservation.object == id)
                .map(|reservation| reservation.capability)
                .ok_or(ObjectError::ReservationLost(id))?;
            let _event = self.emit(
                npc, id, tick, ObjectEventKind::BecameUnavailable, capability,
                format!("{name} became unavailable; reservation released"), position, 0,
            )?;
            self.reservations.remove(&reservation_id);
        }
        Ok(())
    }

    // Event construction intentionally keeps the complete immutable evidence tuple together.
    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self, npc: NpcId, object: WorldObjectId, tick: SimInstant, kind: ObjectEventKind,
        capability: InteractionCapability, description: String, position: WorldPosition, progress_milli: u16,
    ) -> Result<WorldObjectEvent, ObjectError> {
        if description.trim().is_empty() { return Err(ObjectError::EmptyDescription); }
        let next = self.next_event_id.get(&npc).copied().unwrap_or(1);
        let following = next.checked_add(1).ok_or(ObjectError::EventIdExhausted(npc))?;
        let reservation_id = self.reservation_for(npc).map(|reservation| reservation.id)
            .ok_or(ObjectError::NoReservation(npc))?;
        let event = WorldObjectEvent { id: next, reservation_id, npc, object, tick, kind, capability, description, position, progress_milli };
        self.events.insert((npc, next), event.clone());
        self.next_event_id.insert(npc, following);
        Ok(event)
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ObjectError {
    #[error("world object {0:?} is invalid")] InvalidObject(WorldObjectId),
    #[error("world object {0:?} already exists")] DuplicateObject(WorldObjectId),
    #[error("world object {0:?} does not exist")] UnknownObject(WorldObjectId),
    #[error("no usable object supports {0:?}")] NoUsableObject(InteractionCapability),
    #[error("NPC {0:?} already owns an object reservation")] NpcAlreadyReserved(NpcId),
    #[error("NPC {0:?} has no object reservation")] NoReservation(NpcId),
    #[error("reservation for object {0:?} is no longer valid")] ReservationLost(WorldObjectId),
    #[error("NPC is not within interaction range of object {0:?}")] NotInRange(WorldObjectId),
    #[error("object {0:?} is no longer usable")] NoLongerUsable(WorldObjectId),
    #[error("interaction for NPC {0:?} is not active")] InteractionNotActive(NpcId),
    #[error("interaction for NPC {0:?} has not reached completion")] InteractionNotComplete(NpcId),
    #[error("NPC {0:?} does not own an occupied object")] NotOccupied(NpcId),
    #[error("interaction progress is invalid or did not advance")] InvalidProgress,
    #[error("object {0:?} has no remaining stock")] ObjectOutOfStock(WorldObjectId),
    #[error("object reservation ID space exhausted")] ReservationIdExhausted,
    #[error("object event ID space exhausted for NPC {0:?}")] EventIdExhausted(NpcId),
    #[error("event description must not be empty")] EmptyDescription,
}


#[cfg(test)]
mod tests {
    use super::*;

    fn object(id: u64, x: i64, owner: Option<NpcId>) -> WorldObject {
        WorldObject {
            id: WorldObjectId(id), kind: WorldObjectKind::Chair, name: format!("chair-{id}"),
            location: LocationId(5), position: WorldPosition { x_mm: x, y_mm: 0, z_mm: 0 },
            ownership: ObjectOwnership { owner, permitted_npcs: BTreeSet::new(), public: owner.is_none() },
            availability: ObjectAvailability::Available,
            capabilities: BTreeSet::from([InteractionCapability::Sit]),
            interaction: ObjectInteractionState::Available, quantity: None,
        }
    }

    #[test]
    fn nearest_selection_is_deterministic_and_reservation_is_exclusive() {
        let mut ledger = WorldObjectLedger::default();
        ledger.register(object(9, 1_000, None)).unwrap();
        ledger.register(object(3, -1_000, None)).unwrap();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        assert_eq!(ledger.nearest_usable(NpcId(1), origin, InteractionCapability::Sit).unwrap().id, WorldObjectId(3));
        let reservation = ledger.reserve_nearest(NpcId(1), origin, InteractionCapability::Sit, SimInstant::ZERO).unwrap();
        assert_eq!(reservation.object, WorldObjectId(3));
        assert_eq!(ledger.reserve_nearest(NpcId(2), origin, InteractionCapability::Sit, SimInstant::ZERO).unwrap().object, WorldObjectId(9));
        assert!(matches!(ledger.reserve_nearest(NpcId(1), origin, InteractionCapability::Sit, SimInstant::ZERO), Err(ObjectError::NpcAlreadyReserved(NpcId(1)))));
    }

    #[test]
    fn exact_reservation_never_substitutes_the_nearest_object() {
        let mut ledger = WorldObjectLedger::default();
        ledger.register(object(9, 9_000, None)).unwrap();
        ledger.register(object(3, 1_000, None)).unwrap();
        let reservation = ledger.reserve_exact(
            NpcId(1), WorldObjectId(9), InteractionCapability::Sit, SimInstant::ZERO,
        ).unwrap();
        assert_eq!(reservation.object, WorldObjectId(9));
        assert_eq!(ledger.reservation_for(NpcId(1)).unwrap().object, WorldObjectId(9));
        assert!(matches!(
            ledger.reserve_exact(
                NpcId(2), WorldObjectId(9), InteractionCapability::Sit, SimInstant::ZERO,
            ),
            Err(ObjectError::NoLongerUsable(WorldObjectId(9))),
        ));
    }

    #[test]
    fn ownership_and_availability_are_checked_before_reservation() {
        let mut ledger = WorldObjectLedger::default();
        ledger.register(object(1, 0, Some(NpcId(8)))).unwrap();
        assert!(matches!(ledger.reserve_nearest(NpcId(7), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 }, InteractionCapability::Sit, SimInstant::ZERO), Err(ObjectError::NoUsableObject(_))));
        ledger.objects.get_mut(&WorldObjectId(1)).unwrap().ownership.permitted_npcs.insert(NpcId(7));
        ledger.set_availability(WorldObjectId(1), ObjectAvailability::Closed, SimInstant::from_ticks(1)).unwrap();
        assert!(matches!(ledger.reserve_nearest(NpcId(7), WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 }, InteractionCapability::Sit, SimInstant::from_ticks(1)), Err(ObjectError::NoUsableObject(_))));
    }

    #[test]
    fn interaction_requires_arrival_and_completion_consumes_world_stock_once() {
        let mut ledger = WorldObjectLedger::default();
        let mut item = object(2, 0, None);
        item.kind = WorldObjectKind::Item;
        item.capabilities = BTreeSet::from([InteractionCapability::Take]);
        item.quantity = Some(1);
        ledger.register(item).unwrap();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        ledger.reserve_nearest(NpcId(1), origin, InteractionCapability::Take, SimInstant::ZERO).unwrap();
        ledger.begin_approach(NpcId(1), SimInstant::ZERO).unwrap();
        assert!(matches!(ledger.arrive_and_start(NpcId(1), WorldPosition { x_mm: 5_000, y_mm: 0, z_mm: 0 }, 100, SimInstant::from_ticks(1)), Err(ObjectError::NotInRange(_))));
        ledger.arrive_and_start(NpcId(1), origin, 100, SimInstant::from_ticks(1)).unwrap();
        ledger.advance_interaction(NpcId(1), SimInstant::from_ticks(2), 1_000).unwrap();
        let completed = ledger.complete_interaction(NpcId(1), SimInstant::from_ticks(2)).unwrap();
        assert_eq!(completed.kind, ObjectEventKind::Completed);
        assert_eq!(ledger.get(WorldObjectId(2)).unwrap().quantity, Some(0));
        assert_eq!(ledger.get(WorldObjectId(2)).unwrap().availability, ObjectAvailability::Unavailable);
        assert!(ledger.reservation_for(NpcId(1)).is_none());
    }

    #[test]
    fn interruption_releases_object_for_another_npc() {
        let mut ledger = WorldObjectLedger::default();
        ledger.register(object(1, 0, None)).unwrap();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        ledger.reserve_nearest(NpcId(1), origin, InteractionCapability::Sit, SimInstant::ZERO).unwrap();
        ledger.interrupt_interaction(NpcId(1), SimInstant::from_ticks(1), "higher priority need").unwrap();
        assert_eq!(ledger.reserve_nearest(NpcId(2), origin, InteractionCapability::Sit, SimInstant::from_ticks(2)).unwrap().object, WorldObjectId(1));
    }

    #[test]
    fn terminal_events_preserve_the_exact_reservation_identity() {
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };

        let mut completed = WorldObjectLedger::default();
        let mut chair = object(11, 0, None);
        chair.capabilities = BTreeSet::from([InteractionCapability::Sit]);
        completed.register(chair).unwrap();
        let reservation = completed.reserve_nearest(
            NpcId(1), origin, InteractionCapability::Sit, SimInstant::ZERO,
        ).unwrap();
        completed.begin_approach(NpcId(1), SimInstant::ZERO).unwrap();
        completed.arrive_and_start(NpcId(1), origin, 100, SimInstant::from_ticks(1)).unwrap();
        completed.advance_interaction(NpcId(1), SimInstant::from_ticks(2), 1_000).unwrap();
        let event = completed.complete_interaction(NpcId(1), SimInstant::from_ticks(3)).unwrap();
        assert_eq!(event.reservation_id, reservation.id);
        assert_eq!(event.capability, InteractionCapability::Sit);

        let mut interrupted = WorldObjectLedger::default();
        interrupted.register(object(12, 0, None)).unwrap();
        let reservation = interrupted.reserve_nearest(
            NpcId(2), origin, InteractionCapability::Sit, SimInstant::ZERO,
        ).unwrap();
        let event = interrupted.interrupt_interaction(
            NpcId(2), SimInstant::from_ticks(1), "left interaction area",
        ).unwrap();
        assert_eq!(event.reservation_id, reservation.id);

        let mut unavailable = WorldObjectLedger::default();
        let mut workstation = object(13, 0, None);
        workstation.kind = WorldObjectKind::Workstation;
        workstation.capabilities = BTreeSet::from([InteractionCapability::Work]);
        unavailable.register(workstation).unwrap();
        let reservation = unavailable.reserve_nearest(
            NpcId(3), origin, InteractionCapability::Work, SimInstant::ZERO,
        ).unwrap();
        unavailable.set_availability(
            WorldObjectId(13), ObjectAvailability::Closed, SimInstant::from_ticks(1),
        ).unwrap();
        let event = unavailable.events(NpcId(3))
            .find(|event| event.kind == ObjectEventKind::BecameUnavailable).unwrap();
        assert_eq!(event.reservation_id, reservation.id);
        assert_eq!(event.capability, InteractionCapability::Work);
    }

    #[test]
    fn completed_sitting_keeps_chair_exclusive_until_explicit_vacate() {
        let mut ledger = WorldObjectLedger::default();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        let mut chair = object(21, 0, None);
        chair.kind = WorldObjectKind::Chair;
        chair.capabilities = BTreeSet::from([InteractionCapability::Sit]);
        ledger.register(chair).unwrap();
        let reservation = ledger.reserve_nearest(
            NpcId(1), origin, InteractionCapability::Sit, SimInstant::ZERO,
        ).unwrap();
        ledger.begin_approach(NpcId(1), SimInstant::ZERO).unwrap();
        ledger.arrive_and_start(NpcId(1), origin, 100, SimInstant::from_ticks(1)).unwrap();
        ledger.advance_interaction(NpcId(1), SimInstant::from_ticks(2), 1_000).unwrap();
        let completed = ledger.complete_interaction(NpcId(1), SimInstant::from_ticks(3)).unwrap();
        assert_eq!(completed.reservation_id, reservation.id);
        assert!(matches!(
            ledger.get(WorldObjectId(21)).unwrap().interaction,
            ObjectInteractionState::Occupied { npc: NpcId(1), reservation_id, capability: InteractionCapability::Sit, .. }
                if reservation_id == reservation.id
        ));
        assert_eq!(ledger.reservation_for(NpcId(1)).unwrap().id, reservation.id);
        assert!(matches!(
            ledger.reserve_nearest(NpcId(2), origin, InteractionCapability::Sit, SimInstant::from_ticks(4)),
            Err(ObjectError::NoUsableObject(InteractionCapability::Sit))
        ));
        let vacated = ledger.vacate(NpcId(1), SimInstant::from_ticks(5)).unwrap();
        assert_eq!(vacated.kind, ObjectEventKind::ReservationReleased);
        assert_eq!(vacated.reservation_id, reservation.id);
        assert!(ledger.reservation_for(NpcId(1)).is_none());
        assert!(matches!(ledger.get(WorldObjectId(21)).unwrap().interaction, ObjectInteractionState::Available));
        assert!(ledger.reserve_nearest(
            NpcId(2), origin, InteractionCapability::Sit, SimInstant::from_ticks(6),
        ).is_ok());
    }

    #[test]
    fn workstation_occupancy_ends_when_workstation_becomes_unavailable() {
        let mut ledger = WorldObjectLedger::default();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        let mut desk = object(22, 0, None);
        desk.kind = WorldObjectKind::Workstation;
        desk.capabilities = BTreeSet::from([InteractionCapability::Work]);
        ledger.register(desk).unwrap();
        let reservation = ledger.reserve_nearest(
            NpcId(3), origin, InteractionCapability::Work, SimInstant::ZERO,
        ).unwrap();
        ledger.begin_approach(NpcId(3), SimInstant::ZERO).unwrap();
        ledger.arrive_and_start(NpcId(3), origin, 100, SimInstant::from_ticks(1)).unwrap();
        ledger.advance_interaction(NpcId(3), SimInstant::from_ticks(2), 1_000).unwrap();
        ledger.complete_interaction(NpcId(3), SimInstant::from_ticks(3)).unwrap();
        ledger.set_availability(WorldObjectId(22), ObjectAvailability::Closed, SimInstant::from_ticks(4)).unwrap();
        assert!(ledger.reservation_for(NpcId(3)).is_none());
        let event = ledger.events(NpcId(3)).find(|event| event.kind == ObjectEventKind::BecameUnavailable).unwrap();
        assert_eq!(event.reservation_id, reservation.id);
        assert_eq!(event.capability, InteractionCapability::Work);
        assert!(matches!(ledger.get(WorldObjectId(22)).unwrap().interaction, ObjectInteractionState::Available));
    }

    #[test]
    fn reservation_event_exhaustion_rolls_back_object_and_reservation_mutations() {
        let mut ledger = WorldObjectLedger::default();
        ledger.register(object(1, 0, None)).unwrap();
        ledger.next_event_id.insert(NpcId(1), u64::MAX - 1);
        let before = ledger.clone();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        assert!(matches!(
            ledger.reserve_nearest(NpcId(1), origin, InteractionCapability::Sit, SimInstant::ZERO),
            Err(ObjectError::EventIdExhausted(NpcId(1)))
        ));
        assert_eq!(ledger, before);
        assert!(ledger.reservation_for(NpcId(1)).is_none());
        assert!(matches!(
            ledger.get(WorldObjectId(1)).unwrap().interaction,
            ObjectInteractionState::Available
        ));
    }

    #[test]
    fn completion_event_exhaustion_does_not_consume_stock_or_release_reservation() {
        let mut ledger = WorldObjectLedger::default();
        let mut item = object(2, 0, None);
        item.kind = WorldObjectKind::Item;
        item.capabilities = BTreeSet::from([InteractionCapability::Take]);
        item.quantity = Some(1);
        ledger.register(item).unwrap();
        let origin = WorldPosition { x_mm: 0, y_mm: 0, z_mm: 0 };
        ledger.reserve_nearest(NpcId(1), origin, InteractionCapability::Take, SimInstant::ZERO).unwrap();
        ledger.begin_approach(NpcId(1), SimInstant::ZERO).unwrap();
        ledger.arrive_and_start(NpcId(1), origin, 100, SimInstant::from_ticks(1)).unwrap();
        ledger.advance_interaction(NpcId(1), SimInstant::from_ticks(2), 1_000).unwrap();
        ledger.next_event_id.insert(NpcId(1), u64::MAX);
        let before = ledger.clone();
        assert!(matches!(
            ledger.complete_interaction(NpcId(1), SimInstant::from_ticks(3)),
            Err(ObjectError::EventIdExhausted(NpcId(1)))
        ));
        assert_eq!(ledger, before);
        assert_eq!(ledger.get(WorldObjectId(2)).unwrap().quantity, Some(1));
        assert!(ledger.reservation_for(NpcId(1)).is_some());
    }
}
