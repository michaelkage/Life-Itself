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

    /// Validates a complete batch before mutating the journal. Logical errors
    /// and vector reservation failures leave the original journal untouched.
    /// Identical duplicate IDs are ignored; conflicting reuse is rejected.
    pub fn append_batch(
        &mut self,
        incoming: Vec<EventRecord<T>>,
    ) -> Result<Vec<AppendOutcome>, JournalError> {
        let mut accepted: Vec<EventRecord<T>> = Vec::new();
        let mut staged_ids: BTreeMap<EventId, usize> = BTreeMap::new();
        let mut outcomes = Vec::with_capacity(incoming.len());
        let mut previous_order = self.records.last().map(|record| record.order);

        for record in incoming {
            if let Some(&index) = self.index_by_id.get(&record.id) {
                if self.records[index] != record {
                    return Err(JournalError::ConflictingDuplicate(record.id.get()));
                }
                outcomes.push(AppendOutcome::Duplicate { index });
                continue;
            }

            if let Some(&accepted_index) = staged_ids.get(&record.id) {
                if accepted[accepted_index] != record {
                    return Err(JournalError::ConflictingDuplicate(record.id.get()));
                }
                let index = self.records.len().checked_add(accepted_index)
                    .ok_or(JournalError::IndexOverflow)?;
                outcomes.push(AppendOutcome::Duplicate { index });
                continue;
            }

            if let Some(previous) = previous_order {
                if record.order < previous {
                    return Err(JournalError::OrderRegression {
                        previous,
                        incoming: record.order,
                    });
                }
            }

            let accepted_index = accepted.len();
            let index = self.records.len().checked_add(accepted_index)
                .ok_or(JournalError::IndexOverflow)?;
            staged_ids.insert(record.id, accepted_index);
            previous_order = Some(record.order);
            accepted.push(record);
            outcomes.push(AppendOutcome::Appended { index });
        }

        self.records.try_reserve(accepted.len()).map_err(|_| JournalError::IndexOverflow)?;
        for record in accepted {
            let index = self.records.len();
            self.index_by_id.insert(record.id, index);
            self.records.push(record);
        }
        Ok(outcomes)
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


/// Applies a journal suffix atomically to an in-memory state and advances the
/// cursor only after every event succeeds. The caller must persist state and
/// cursor together to obtain crash-safe replay semantics.
pub fn apply_batch_atomic<S, T, E, F>(
    state: &mut S,
    journal: &EventJournal<T>,
    cursor: &mut ReplayCursor,
    max_events: usize,
    mut apply: F,
) -> Result<usize, ReplayApplyError<E>>
where
    S: Clone,
    T: Clone + Eq,
    F: FnMut(&mut S, &EventRecord<T>) -> Result<(), E>,
{
    let events = journal.replay_from(*cursor).map_err(ReplayApplyError::Cursor)?;
    let count = events.len().min(max_events);
    let checkpoint = state.clone();

    for event in &events[..count] {
        if let Err(error) = apply(state, event) {
            *state = checkpoint;
            return Err(ReplayApplyError::Apply(error));
        }
    }

    cursor.advance(count, journal.records().len()).map_err(ReplayApplyError::Cursor)?;
    Ok(count)
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ReplayApplyError<E> {
    #[error(transparent)]
    Cursor(#[from] ReplayError),
    #[error("event application failed")]
    Apply(E),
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
    fn failed_batch_restores_state_and_does_not_advance_cursor() {
        let mut journal = EventJournal::default();
        journal.append(event(1, 0, 3)).unwrap();
        journal.append(event(2, 1, 5)).unwrap();
        let mut state = vec![100_u32];
        let mut cursor = ReplayCursor::at_start();

        let result = apply_batch_atomic(&mut state, &journal, &mut cursor, 10, |state, record| {
            if record.payload == 5 { return Err("injected failure"); }
            state.push(record.payload);
            Ok(())
        });

        assert_eq!(result, Err(ReplayApplyError::Apply("injected failure")));
        assert_eq!(state, vec![100]);
        assert_eq!(cursor.next_index(), 0);
    }

    #[test]
    fn successful_batch_advances_cursor_after_all_events() {
        let mut journal = EventJournal::default();
        journal.append(event(1, 0, 3)).unwrap();
        journal.append(event(2, 1, 5)).unwrap();
        let mut state = Vec::new();
        let mut cursor = ReplayCursor::at_start();

        let count = apply_batch_atomic(&mut state, &journal, &mut cursor, 1, |state, record| {
            state.push(record.payload);
            Ok::<_, ()>(())
        }).unwrap();

        assert_eq!(count, 1);
        assert_eq!(state, vec![3]);
        assert_eq!(cursor.next_index(), 1);
    }

    #[test]
    fn deserialized_journal_rebuilds_id_index() {
        let original = vec![event(1, 0, 9), event(2, 1, 10)];
        let journal = EventJournal::from_records(original.clone()).unwrap();
        let encoded = postcard::to_allocvec(&journal).unwrap();
        let mut decoded: EventJournal<u32> = postcard::from_bytes(&encoded).unwrap();
        assert_eq!(decoded.get(EventId::new(2)).unwrap().payload, 10);
        assert_eq!(decoded.append(event(3, 2, 11)), Ok(AppendOutcome::Appended { index: 2 }));
    }
}


#[cfg(test)]
mod batch_tests {
    use super::*;
    use sre_core::{EntityId, SimInstant};

    fn record(id: u64, sequence: u32, payload: u32) -> EventRecord<u32> {
        EventRecord {
            id: EventId::new(id),
            order: EventOrder {
                tick: SimInstant::from_ticks(5),
                phase: 1,
                source: EntityId::new(1),
                sequence,
            },
            payload,
        }
    }

    #[test]
    fn batch_append_commits_new_events_and_reports_identical_duplicates() {
        let mut journal = EventJournal::default();
        let result = journal.append_batch(vec![
            record(1, 0, 10),
            record(1, 0, 10),
            record(2, 1, 20),
        ]).unwrap();
        assert_eq!(result, vec![
            AppendOutcome::Appended { index: 0 },
            AppendOutcome::Duplicate { index: 0 },
            AppendOutcome::Appended { index: 1 },
        ]);
        assert_eq!(journal.records().len(), 2);
    }

    #[test]
    fn invalid_batch_leaves_existing_journal_unchanged() {
        let mut journal = EventJournal::default();
        journal.append(record(1, 0, 10)).unwrap();
        let before = journal.clone();
        let result = journal.append_batch(vec![
            record(2, 1, 20),
            record(3, 0, 30),
        ]);
        assert!(matches!(result, Err(JournalError::OrderRegression { .. })));
        assert_eq!(journal, before);
    }

    #[test]
    fn conflicting_duplicate_inside_batch_is_rejected_without_mutation() {
        let mut journal = EventJournal::default();
        let result = journal.append_batch(vec![
            record(1, 0, 10),
            record(1, 0, 11),
        ]);
        assert_eq!(result, Err(JournalError::ConflictingDuplicate(1)));
        assert!(journal.records().is_empty());
    }
}
