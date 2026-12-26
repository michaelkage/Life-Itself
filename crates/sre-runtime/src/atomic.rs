//! Whole-world tick transaction coordinator.
//!
//! A tick stages every subsystem against one private world snapshot, validates
//! its complete event batch, and publishes state plus journal as one in-memory
//! commit. The caller persists the returned checkpoint atomically.

use sre_core::{EventId, SimInstant};
use sre_domain::EventOrder;
use sre_events::{AppendOutcome, EventJournal, EventRecord, JournalError, ReplayCursor};
use thiserror::Error;

/// Authoritative state and event history published at the same tick boundary.
#[derive(Clone, Debug)]
pub struct AtomicTickRuntime<S, E> {
    state: S,
    journal: EventJournal<E>,
    tick: SimInstant,
    revision: u64,
}

impl<S, E> AtomicTickRuntime<S, E>
where
    S: Clone,
    E: Clone + Eq,
{
    pub fn new(state: S, initial_tick: SimInstant) -> Self {
        Self { state, journal: EventJournal::default(), tick: initial_tick, revision: 0 }
    }

    /// Restores a committed runtime from one checkpoint's state and journal.
    /// The caller must validate the checkpoint's replay cursor before calling.
    pub fn restore(
        state: S,
        journal: EventJournal<E>,
        tick: SimInstant,
        revision: u64,
    ) -> Result<Self, RuntimeRestoreError> {
        if let Some(last) = journal.records().last() {
            if last.order.tick > tick {
                return Err(RuntimeRestoreError::JournalAhead {
                    journal_tick: last.order.tick,
                    snapshot_tick: tick,
                });
            }
        }
        Ok(Self { state, journal, tick, revision })
    }

    pub fn state(&self) -> &S { &self.state }
    pub fn journal(&self) -> &EventJournal<E> { &self.journal }
    pub const fn tick(&self) -> SimInstant { self.tick }
    pub const fn revision(&self) -> u64 { self.revision }
    pub fn replay_cursor(&self) -> ReplayCursor { self.journal.cursor_at_end() }

    /// Runs one complete tick. The callback may invoke any number of subsystem
    /// policies in canonical phase order. It must only mutate the supplied
    /// working state and event buffer, never external systems.
    ///
    /// Events must be emitted in canonical EventOrder order and belong to the
    /// target tick. Any stage, validation, journal, or revision failure
    /// discards every staged mutation.
    pub fn execute_tick<X, F>(
        &mut self,
        target_tick: SimInstant,
        stage: F,
    ) -> Result<TickCommit, AtomicTickError<X>>
    where
        F: FnOnce(&mut S, &mut Vec<EventRecord<E>>) -> Result<(), X>,
    {
        if target_tick <= self.tick {
            return Err(AtomicTickError::TimeRegression {
                current: self.tick,
                requested: target_tick,
            });
        }

        let next_revision = self.revision.checked_add(1).ok_or(AtomicTickError::RevisionOverflow)?;
        let mut working_state = self.state.clone();
        let mut staged_events = Vec::new();
        stage(&mut working_state, &mut staged_events).map_err(AtomicTickError::Stage)?;

        let mut previous_order: Option<EventOrder> = None;
        for event in &staged_events {
            if event.order.tick != target_tick {
                return Err(AtomicTickError::EventTickMismatch {
                    expected: target_tick,
                    actual: event.order.tick,
                    event_id: event.id,
                });
            }
            if let Some(previous) = previous_order {
                if event.order < previous {
                    return Err(AtomicTickError::EventOrderRegression {
                        previous,
                        incoming: event.order,
                    });
                }
            }
            previous_order = Some(event.order);
        }

        let outcomes = self.journal.append_batch(staged_events).map_err(AtomicTickError::Journal)?;
        let appended = outcomes.iter().filter(|outcome| matches!(outcome, AppendOutcome::Appended { .. })).count();
        let duplicates = outcomes.len() - appended;

        self.state = working_state;
        self.tick = target_tick;
        self.revision = next_revision;

        Ok(TickCommit {
            tick: target_tick,
            revision: next_revision,
            appended_events: appended,
            duplicate_events: duplicates,
            journal_cursor: self.journal.cursor_at_end(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickCommit {
    pub tick: SimInstant,
    pub revision: u64,
    pub appended_events: usize,
    pub duplicate_events: usize,
    pub journal_cursor: ReplayCursor,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum AtomicTickError<E> {
    #[error("tick stage failed")]
    Stage(E),
    #[error("simulation tick regressed from {current:?} to {requested:?}")]
    TimeRegression { current: SimInstant, requested: SimInstant },
    #[error("event {event_id:?} belongs to {actual:?}, expected {expected:?}")]
    EventTickMismatch { expected: SimInstant, actual: SimInstant, event_id: EventId },
    #[error("staged event order regressed from {previous:?} to {incoming:?}")]
    EventOrderRegression { previous: EventOrder, incoming: EventOrder },
    #[error("event journal rejected staged batch: {0}")]
    Journal(#[from] JournalError),
    #[error("tick revision overflow")]
    RevisionOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sre_core::EntityId;

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct World {
        wallet: i64,
        household: i64,
        npc_mood: i32,
    }

    fn record(id: u64, phase: u16, sequence: u32, value: i64) -> EventRecord<i64> {
        EventRecord {
            id: EventId::new(id),
            order: EventOrder {
                tick: SimInstant::from_ticks(1),
                phase,
                source: EntityId::new(1),
                sequence,
            },
            payload: value,
        }
    }

    fn runtime() -> AtomicTickRuntime<World, i64> {
        AtomicTickRuntime::new(World { wallet: 100, household: 20, npc_mood: 0 }, SimInstant::ZERO)
    }

    #[test]
    fn whole_tick_commits_cross_subsystem_state_and_events_together() {
        let mut runtime = runtime();
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |world, events| {
            world.wallet -= 25;
            world.household += 25;
            world.npc_mood += 4;
            events.push(record(1, 1, 0, 25));
            events.push(record(2, 2, 0, 4));
            Ok::<_, ()>(())
        }).unwrap();

        assert_eq!(runtime.state(), &World { wallet: 75, household: 45, npc_mood: 4 });
        assert_eq!(runtime.journal().records().len(), 2);
        assert_eq!(result.revision, 1);
        assert_eq!(result.appended_events, 2);
        assert_eq!(runtime.tick(), SimInstant::from_ticks(1));
    }

    #[test]
    fn failed_late_subsystem_rolls_back_every_prior_subsystem_and_event() {
        let mut runtime = runtime();
        let before = runtime.state().clone();
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |world, events| {
            world.wallet -= 80;
            events.push(record(1, 1, 0, 80));
            world.household += 80;
            Err::<(), _>("household ledger rejected")
        });

        assert_eq!(result, Err(AtomicTickError::Stage("household ledger rejected")));
        assert_eq!(runtime.state(), &before);
        assert!(runtime.journal().records().is_empty());
        assert_eq!(runtime.tick(), SimInstant::ZERO);
        assert_eq!(runtime.revision(), 0);
    }

    #[test]
    fn invalid_event_batch_rolls_back_state_and_journal() {
        let mut runtime = runtime();
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |world, events| {
            world.wallet -= 1;
            events.push(record(1, 2, 0, 1));
            events.push(record(2, 1, 0, 2));
            Ok::<_, ()>(())
        });

        assert!(matches!(result, Err(AtomicTickError::EventOrderRegression { .. })));
        assert_eq!(runtime.state().wallet, 100);
        assert!(runtime.journal().records().is_empty());
    }

    #[test]
    fn event_from_another_tick_is_rejected_atomically() {
        let mut runtime = runtime();
        let mut wrong_tick = record(1, 1, 0, 1);
        wrong_tick.order.tick = SimInstant::from_ticks(2);
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |world, events| {
            world.wallet -= 1;
            events.push(wrong_tick);
            Ok::<_, ()>(())
        });

        assert!(matches!(result, Err(AtomicTickError::EventTickMismatch { .. })));
        assert_eq!(runtime.state().wallet, 100);
    }

    #[test]
    fn tick_must_advance_strictly_and_successful_retries_cannot_double_apply() {
        let mut runtime = runtime();
        runtime.execute_tick(SimInstant::from_ticks(1), |world, _| {
            world.wallet -= 10;
            Ok::<_, ()>(())
        }).unwrap();

        assert!(matches!(
            runtime.execute_tick(SimInstant::from_ticks(1), |_, _| Ok::<_, ()>(())),
            Err(AtomicTickError::TimeRegression { .. })
        ));
        assert_eq!(runtime.state().wallet, 90);
        assert_eq!(runtime.revision(), 1);
    }
}


#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum RuntimeRestoreError {
    #[error("journal ends at {journal_tick:?}, after snapshot tick {snapshot_tick:?}")]
    JournalAhead { journal_tick: SimInstant, snapshot_tick: SimInstant },
}


#[cfg(test)]
mod restore_tests {
    use super::*;
    use sre_core::EntityId;

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct World { wallet: i64, household: i64, npc_mood: i32 }

    fn record(id: u64, phase: u16, sequence: u32, value: i64) -> EventRecord<i64> {
        EventRecord {
            id: EventId::new(id),
            order: EventOrder {
                tick: SimInstant::from_ticks(1),
                phase,
                source: EntityId::new(1),
                sequence,
            },
            payload: value,
        }
    }

    fn runtime() -> AtomicTickRuntime<World, i64> {
        AtomicTickRuntime::new(World { wallet: 100, household: 20, npc_mood: 0 }, SimInstant::ZERO)
    }

    #[test]
    fn conflicting_event_id_in_later_tick_rolls_back_state_and_tick() {
        let mut runtime = runtime();
        runtime.execute_tick(SimInstant::from_ticks(1), |world, events| {
            world.wallet -= 1;
            events.push(record(1, 1, 0, 1));
            Ok::<_, ()>(())
        }).unwrap();
        let before = runtime.state().clone();
        let result = runtime.execute_tick(SimInstant::from_ticks(2), |world, events| {
            world.wallet -= 50;
            let mut conflicting = record(1, 1, 0, 50);
            conflicting.order.tick = SimInstant::from_ticks(2);
            events.push(conflicting);
            Ok::<_, ()>(())
        });
        assert!(matches!(result, Err(AtomicTickError::Journal(JournalError::ConflictingDuplicate(1)))));
        assert_eq!(runtime.state(), &before);
        assert_eq!(runtime.tick(), SimInstant::from_ticks(1));
        assert_eq!(runtime.journal().records().len(), 1);
    }

    #[test]
    fn restored_runtime_rejects_revision_overflow_before_staging() {
        let mut runtime = AtomicTickRuntime::<World, i64>::restore(
            World { wallet: 1, household: 2, npc_mood: 3 },
            EventJournal::default(),
            SimInstant::from_ticks(10),
            u64::MAX,
        ).unwrap();
        let result = runtime.execute_tick(SimInstant::from_ticks(11), |_, _| -> Result<(), ()> {
            panic!("stage must not execute when revision cannot advance");
        });
        assert_eq!(result, Err(AtomicTickError::RevisionOverflow));
        assert_eq!(runtime.tick(), SimInstant::from_ticks(10));
        assert_eq!(runtime.revision(), u64::MAX);
    }

    #[test]
    fn restore_rejects_journal_history_after_snapshot_tick() {
        let journal = EventJournal::from_records(vec![record(1, 1, 0, 1)]).unwrap();
        assert_eq!(
            AtomicTickRuntime::restore(
                World { wallet: 1, household: 2, npc_mood: 3 },
                journal,
                SimInstant::ZERO,
                1,
            ).err(),
            Some(RuntimeRestoreError::JournalAhead {
                journal_tick: SimInstant::from_ticks(1),
                snapshot_tick: SimInstant::ZERO,
            }),
        );
    }
}
