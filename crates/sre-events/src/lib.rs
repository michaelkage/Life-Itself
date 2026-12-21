//! Deterministic, append-only event journal with idempotent ingestion.

use serde::{Deserialize, Deserializer, Serialize};
use sre_core::EventId;
use sre_domain::EventOrder;
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventRecord<T> {
    pub id: EventId,
    pub order: EventOrder,
    pub payload: T,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppendOutcome {
    Appended { index: usize },
    Duplicate { index: usize },
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum JournalError {
    #[error("event id {0} was reused with different content")]
    ConflictingDuplicate(u64),
    #[error("event order regressed: previous {previous:?}, incoming {incoming:?}")]
    OrderRegression { previous: EventOrder, incoming: EventOrder },
    #[error("journal index cannot be represented")]
    IndexOverflow,
}

/// Append-only journal. The BTreeMap provides deterministic ID lookup;
/// records remain in canonical append order for replay.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EventJournal<T> {
    records: Vec<EventRecord<T>>,
    #[serde(skip)]
    index_by_id: BTreeMap<EventId, usize>,
}


impl<'de, T> Deserialize<'de> for EventJournal<T>
where
    T: Deserialize<'de> + Clone + Eq,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire<T> {
            records: Vec<EventRecord<T>>,
        }

        let wire = Wire::deserialize(deserializer)?;
        EventJournal::from_records(wire.records).map_err(serde::de::Error::custom)
    }
}

impl<T> Default for EventJournal<T> {
    fn default() -> Self {
        Self { records: Vec::new(), index_by_id: BTreeMap::new() }
    }
}

impl<T: Clone + Eq> EventJournal<T> {
    pub fn from_records(records: Vec<EventRecord<T>>) -> Result<Self, JournalError> {
        let mut journal = Self::default();
        for record in records {
            journal.append(record)?;
        }
        Ok(journal)
    }

    pub fn append(&mut self, incoming: EventRecord<T>) -> Result<AppendOutcome, JournalError> {
        if let Some(&index) = self.index_by_id.get(&incoming.id) {
            return if self.records[index] == incoming {
                Ok(AppendOutcome::Duplicate { index })
            } else {
                Err(JournalError::ConflictingDuplicate(incoming.id.get()))
            };
        }

        if let Some(previous) = self.records.last() {
            if incoming.order < previous.order {
                return Err(JournalError::OrderRegression {
                    previous: previous.order,
                    incoming: incoming.order,
                });
            }
        }

        let index = self.records.len();
        self.records.try_reserve(1).map_err(|_| JournalError::IndexOverflow)?;
        self.records.push(incoming.clone());
        self.index_by_id.insert(incoming.id, index);
        Ok(AppendOutcome::Appended { index })
    }

    pub fn get(&self, id: EventId) -> Option<&EventRecord<T>> {
        self.index_by_id.get(&id).and_then(|&index| self.records.get(index))
    }

    pub fn records(&self) -> &[EventRecord<T>] { &self.records }

    pub fn replay_from(&self, cursor: ReplayCursor) -> Result<&[EventRecord<T>], ReplayError> {
        self.records.get(cursor.next_index..).ok_or(ReplayError::CursorOutOfBounds {
            cursor: cursor.next_index,
            len: self.records.len(),
        })
    }

    pub fn cursor_at_end(&self) -> ReplayCursor {
        ReplayCursor { next_index: self.records.len() }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplayCursor {
    next_index: usize,
}

impl ReplayCursor {
    pub const fn at_start() -> Self { Self { next_index: 0 } }
    pub const fn next_index(self) -> usize { self.next_index }

    pub fn advance(&mut self, count: usize, journal_len: usize) -> Result<(), ReplayError> {
        let next = self.next_index.checked_add(count).ok_or(ReplayError::CursorOverflow)?;
        if next > journal_len {
            return Err(ReplayError::CursorOutOfBounds { cursor: next, len: journal_len });
        }
        self.next_index = next;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum ReplayError {
    #[error("replay cursor {cursor} exceeds journal length {len}")]
    CursorOutOfBounds { cursor: usize, len: usize },
    #[error("replay cursor overflow")]
    CursorOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sre_core::{EntityId, SimInstant};

    fn event(id: u64, sequence: u32, payload: u32) -> EventRecord<u32> {
        EventRecord {
            id: EventId::new(id),
            order: EventOrder {
                tick: SimInstant::from_ticks(7),
                phase: 2,
                source: EntityId::new(10),
                sequence,
            },
            payload,
        }
    }

    #[test]
    fn append_is_idempotent_for_identical_event() {
        let mut journal = EventJournal::default();
        assert_eq!(journal.append(event(1, 0, 9)), Ok(AppendOutcome::Appended { index: 0 }));
        assert_eq!(journal.append(event(1, 0, 9)), Ok(AppendOutcome::Duplicate { index: 0 }));
        assert_eq!(journal.records().len(), 1);
    }

    #[test]
    fn reused_id_with_changed_content_is_rejected() {
        let mut journal = EventJournal::default();
        journal.append(event(1, 0, 9)).unwrap();
        assert_eq!(journal.append(event(1, 0, 10)), Err(JournalError::ConflictingDuplicate(1)));
    }

    #[test]
    fn order_regression_is_rejected_without_mutation() {
        let mut journal = EventJournal::default();
        journal.append(event(1, 4, 9)).unwrap();
        assert!(matches!(journal.append(event(2, 3, 10)), Err(JournalError::OrderRegression { .. })));
        assert_eq!(journal.records().len(), 1);
    }

    #[test]
    fn cursor_replays_suffix_and_checks_bounds() {
        let mut journal = EventJournal::default();
        journal.append(event(1, 0, 9)).unwrap();
        journal.append(event(2, 1, 10)).unwrap();
        let mut cursor = ReplayCursor::at_start();
        assert_eq!(journal.replay_from(cursor).unwrap().len(), 2);
        cursor.advance(1, journal.records().len()).unwrap();
        assert_eq!(journal.replay_from(cursor).unwrap()[0].id, EventId::new(2));
        assert!(cursor.advance(2, journal.records().len()).is_err());
    }

    #[test]
    fn deserialized_journal_rebuilds_id_index() {
        let original = vec![event(1, 0, 9), event(2, 1, 10)];
        let journal = EventJournal::from_records(original.clone()).unwrap();
        let encoded = postcard::to_allocvec(&journal).unwrap();
        let decoded: EventJournal<u32> = postcard::from_bytes(&encoded).unwrap();
        assert_eq!(decoded.get(EventId::new(2)).unwrap().payload, 10);
        assert_eq!(decoded.append(event(3, 2, 11)), Ok(AppendOutcome::Appended { index: 2 }));
    }
}
