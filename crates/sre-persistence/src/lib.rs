//! Versioned persistence envelope primitives.
//!
//! Concrete snapshot codecs and migrations are added only after the existing
//! save schemas have explicit compatibility tests.

use serde::{Deserialize, Serialize};
use sre_core::SimInstant;

pub const CURRENT_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SnapshotEnvelope<T> {
    pub schema_version: u16,
    pub tick: SimInstant,
    pub payload: T,
}

impl<T> SnapshotEnvelope<T> {
    pub fn new(tick: SimInstant, payload: T) -> Self {
        Self { schema_version: CURRENT_SCHEMA_VERSION, tick, payload }
    }

    pub fn validate_version(&self) -> Result<(), UnsupportedSchemaVersion> {
        if self.schema_version == CURRENT_SCHEMA_VERSION {
            Ok(())
        } else {
            Err(UnsupportedSchemaVersion(self.schema_version))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("unsupported snapshot schema version: {0}")]
pub struct UnsupportedSchemaVersion(pub u16);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_rejects_unknown_versions() {
        let mut snapshot = SnapshotEnvelope::new(SimInstant::ZERO, 42_u32);
        assert!(snapshot.validate_version().is_ok());
        snapshot.schema_version = 99;
        assert_eq!(snapshot.validate_version(), Err(UnsupportedSchemaVersion(99)));
    }
}
