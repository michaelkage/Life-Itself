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


/// A crash-consistent checkpoint: authoritative state, event history, and the
/// exact replay boundary are encoded under one versioned envelope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(bound(serialize = "S: Serialize, E: Serialize", deserialize = "S: Deserialize<'de>, E: Deserialize<'de> + Clone + Eq"))]
pub struct TickCheckpoint<S, E> {
    envelope: SnapshotEnvelope<TickCheckpointPayload<S, E>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(bound(serialize = "S: Serialize, E: Serialize", deserialize = "S: Deserialize<'de>, E: Deserialize<'de> + Clone + Eq"))]
pub struct TickCheckpointPayload<S, E> {
    pub revision: u64,
    pub state: S,
    pub journal: sre_events::EventJournal<E>,
    pub replay_cursor: sre_events::ReplayCursor,
}

impl<S, E> TickCheckpoint<S, E>
where
    S: Clone,
    E: Clone + Eq,
{
    pub fn new(
        tick: SimInstant,
        revision: u64,
        state: S,
        journal: sre_events::EventJournal<E>,
        replay_cursor: sre_events::ReplayCursor,
    ) -> Result<Self, CheckpointError> {
        let checkpoint = Self {
            envelope: SnapshotEnvelope::new(tick, TickCheckpointPayload {
                revision, state, journal, replay_cursor,
            }),
        };
        checkpoint.validate()?;
        Ok(checkpoint)
    }

    pub fn validate(&self) -> Result<(), CheckpointError> {
        self.envelope.validate_version().map_err(CheckpointError::Schema)?;
        let records = self.envelope.payload.journal.records();
        let cursor = self.envelope.payload.replay_cursor.next_index();
        if cursor > records.len() {
            return Err(CheckpointError::CursorOutOfBounds { cursor, journal_len: records.len() });
        }
        if cursor > 0 {
            let last_applied = records[cursor - 1].order.tick;
            if last_applied > self.envelope.tick {
                return Err(CheckpointError::AppliedEventAfterSnapshot {
                    event_tick: last_applied,
                    snapshot_tick: self.envelope.tick,
                });
            }
        }
        if cursor < records.len() && cursor > 0 {
            let previous_tick = records[cursor - 1].order.tick;
            let next_tick = records[cursor].order.tick;
            if previous_tick == next_tick {
                return Err(CheckpointError::CursorSplitsTick { tick: previous_tick });
            }
        }
        if cursor < records.len() && records[cursor].order.tick <= self.envelope.tick {
            return Err(CheckpointError::UnappliedEventAtOrBeforeSnapshot {
                event_tick: records[cursor].order.tick,
                snapshot_tick: self.envelope.tick,
            });
        }
        Ok(())
    }

    pub fn tick(&self) -> SimInstant { self.envelope.tick }
    pub fn payload(&self) -> &TickCheckpointPayload<S, E> { &self.envelope.payload }
    pub fn into_payload(self) -> TickCheckpointPayload<S, E> { self.envelope.payload }
    pub fn schema_version(&self) -> u16 { self.envelope.schema_version }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CheckpointError {
    #[error(transparent)]
    Schema(#[from] UnsupportedSchemaVersion),
    #[error("replay cursor {cursor} exceeds journal length {journal_len}")]
    CursorOutOfBounds { cursor: usize, journal_len: usize },
    #[error("applied event at {event_tick:?} is later than snapshot tick {snapshot_tick:?}")]
    AppliedEventAfterSnapshot { event_tick: SimInstant, snapshot_tick: SimInstant },
    #[error("replay cursor splits events from tick {tick:?}")]
    CursorSplitsTick { tick: SimInstant },
    #[error("unapplied event at {event_tick:?} is not after snapshot tick {snapshot_tick:?}")]
    UnappliedEventAtOrBeforeSnapshot { event_tick: SimInstant, snapshot_tick: SimInstant },
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;
    use sre_core::{EntityId, EventId};
    use sre_domain::EventOrder;
    use sre_events::{EventJournal, EventRecord, ReplayCursor};

    fn event(id: u64, tick: u64, sequence: u32) -> EventRecord<u64> {
        EventRecord {
            id: EventId::new(id),
            order: EventOrder {
                tick: SimInstant::from_ticks(tick),
                phase: 1,
                source: EntityId::new(1),
                sequence,
            },
            payload: id,
        }
    }

    #[test]
    fn checkpoint_round_trips_state_journal_and_replay_cursor_together() {
        let journal = EventJournal::from_records(vec![
            event(1, 1, 0),
            event(2, 1, 1),
            event(3, 2, 0),
        ]).unwrap();
        let checkpoint = TickCheckpoint::new(
            SimInstant::from_ticks(1),
            7,
            vec![10_u64, 20],
            journal,
            {
                let mut cursor = ReplayCursor::at_start();
                cursor.advance(2, 3).unwrap();
                cursor
            },
        ).unwrap();
        let bytes = postcard::to_allocvec(&checkpoint).unwrap();
        let decoded: TickCheckpoint<Vec<u64>, u64> = postcard::from_bytes(&bytes).unwrap();
        decoded.validate().unwrap();
        assert_eq!(decoded.tick(), SimInstant::from_ticks(1));
        assert_eq!(decoded.payload().revision, 7);
        assert_eq!(decoded.payload().state, vec![10, 20]);
        assert_eq!(decoded.payload().journal.records().len(), 3);
        assert_eq!(decoded.payload().replay_cursor.next_index(), 2);
    }

    #[test]
    fn checkpoint_rejects_cursor_that_splits_a_tick_batch() {
        let journal = EventJournal::from_records(vec![event(1, 1, 0), event(2, 1, 1)]).unwrap();
        let result = TickCheckpoint::new(
            SimInstant::from_ticks(1), 1, (), journal, {
                let mut cursor = ReplayCursor::at_start();
                cursor.advance(1, 2).unwrap();
                cursor
            },
        );
        assert_eq!(result, Err(CheckpointError::CursorSplitsTick {
            tick: SimInstant::from_ticks(1),
        }));
    }

    #[test]
    fn checkpoint_rejects_applied_events_after_snapshot_tick() {
        let journal = EventJournal::from_records(vec![event(1, 2, 0)]).unwrap();
        let mut cursor = ReplayCursor::at_start();
        cursor.advance(1, 1).unwrap();
        let result = TickCheckpoint::new(SimInstant::from_ticks(1), 1, (), journal, cursor);
        assert_eq!(result, Err(CheckpointError::AppliedEventAfterSnapshot {
            event_tick: SimInstant::from_ticks(2),
            snapshot_tick: SimInstant::from_ticks(1),
        }));
    }
}


#[cfg(test)]
mod checkpoint_validation_tests {
    use super::*;
    use sre_core::{EntityId, EventId};
    use sre_domain::EventOrder;
    use sre_events::{EventJournal, EventRecord, ReplayCursor};

    #[test]
    fn checkpoint_rejects_unapplied_events_from_committed_ticks() {
        let event = EventRecord {
            id: EventId::new(1),
            order: EventOrder {
                tick: SimInstant::from_ticks(1),
                phase: 1,
                source: EntityId::new(1),
                sequence: 0,
            },
            payload: 1_u64,
        };
        let journal = EventJournal::from_records(vec![event]).unwrap();
        let result = TickCheckpoint::new(
            SimInstant::from_ticks(1), 1, (), journal, ReplayCursor::at_start(),
        );
        assert_eq!(result, Err(CheckpointError::UnappliedEventAtOrBeforeSnapshot {
            event_tick: SimInstant::from_ticks(1),
            snapshot_tick: SimInstant::from_ticks(1),
        }));
    }
}
