//! Engine-independent simulation domain types.

use serde::{Deserialize, Serialize};
use sre_core::{EntityId, SimInstant};

/// Minimal entity identity record. Behavioural components are introduced in
/// subsystem crates rather than growing a monolithic world struct.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EntityRecord {
    pub id: EntityId,
    pub created_at: SimInstant,
}

/// Canonical ordering key for events emitted during one logical tick.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct EventOrder {
    pub tick: SimInstant,
    pub phase: u16,
    pub source: EntityId,
    pub sequence: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_order_is_total_and_stable() {
        let t = SimInstant::from_ticks(9);
        let a = EventOrder { tick: t, phase: 1, source: EntityId::new(2), sequence: 0 };
        let b = EventOrder { tick: t, phase: 1, source: EntityId::new(3), sequence: 0 };
        assert!(a < b);
    }
}
