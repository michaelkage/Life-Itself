//! Deterministic primitives shared by every simulation subsystem.
//!
//! This crate intentionally contains no wall-clock access, global state, or
//! subsystem-specific policy. A simulation tick is an integer logical instant.

mod clock;
mod id;
mod rng;

pub use clock::{SimDuration, SimInstant, TickRate};
pub use id::{EntityId, EventId, StableId};
pub use rng::DeterministicRng;
