//! Canonical event journal integration for world-domain transitions.

use serde::{Deserialize, Serialize};
use sre_core::EventId;
use sre_domain::EventOrder;
use sre_events::{
    AppendOutcome, EventJournal, EventRecord, JournalError, ReplayCursor,
};

use crate::WorldEvent;

/// Append-only, serializable stream for all Phase 3 world events.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorldEventStream {
    journal: EventJournal<WorldEvent>,
}

impl WorldEventStream {
    pub fn append(
        &mut self,
        id: EventId,
        order: EventOrder,
        payload: WorldEvent,
    ) -> Result<AppendOutcome, JournalError> {
        self.journal.append(EventRecord { id, order, payload })
    }

    pub fn journal(&self) -> &EventJournal<WorldEvent> {
        &self.journal
    }

    pub fn replay_from(
        &self,
        cursor: ReplayCursor,
    ) -> Result<&[EventRecord<WorldEvent>], sre_events::ReplayError> {
        self.journal.replay_from(cursor)
    }

    pub fn cursor_at_end(&self) -> ReplayCursor {
        self.journal.cursor_at_end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InteriorEvent;
    use sre_core::{EntityId, SimInstant};

    fn order(sequence: u32) -> EventOrder {
        EventOrder {
            tick: SimInstant::from_ticks(12),
            phase: 3,
            source: EntityId::new(44),
            sequence,
        }
    }

    #[test]
    fn world_events_are_idempotent_ordered_and_replayable() {
        let mut stream = WorldEventStream::default();
        let event = WorldEvent::Interior(InteriorEvent::Boarded {
            vehicle_id: 7,
            actor_id: 8,
            seat_id: 2,
        });
        assert_eq!(
            stream.append(EventId::new(1), order(0), event),
            Ok(AppendOutcome::Appended { index: 0 }),
        );
        assert_eq!(
            stream.append(EventId::new(1), order(0), event),
            Ok(AppendOutcome::Duplicate { index: 0 }),
        );
        assert!(stream.append(EventId::new(2), order(1), event).is_ok());
        assert_eq!(stream.replay_from(ReplayCursor::at_start()).unwrap().len(), 2);
        assert_eq!(stream.cursor_at_end().next_index(), 2);
    }

    #[test]
    fn world_event_stream_snapshot_rebuilds_journal_indexes() {
        let mut stream = WorldEventStream::default();
        stream.append(
            EventId::new(1),
            order(0),
            WorldEvent::NpcDisposition {
                actor_id: 9,
                disposition: crate::CombatDisposition::Flee,
            },
        ).unwrap();
        let encoded = serde_json::to_vec(&stream).unwrap();
        let decoded: WorldEventStream = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded.journal().records().len(), 1);
        assert_eq!(decoded.journal().records()[0].id, EventId::new(1));
    }
}


    #[test]
    fn phase_four_events_share_the_canonical_world_journal() {
        let mut stream = WorldEventStream::default();
        let order = EventOrder { tick: sre_core::SimInstant::from_ticks(12), phase: 3,
            source: sre_core::EntityId::new(44), sequence: 0 };
        let event = WorldEvent::Sandbox(crate::SandboxEvent::Equipment(
            crate::EquipmentEvent::HolsterChanged {
                side: crate::HolsterSide::Right,
                weapon_id: Some(77),
            },
        ));
        assert_eq!(stream.append(EventId::new(44), order, event),
            Ok(AppendOutcome::Appended { index: 0 }));
        assert_eq!(stream.append(EventId::new(44), order, event),
            Ok(AppendOutcome::Duplicate { index: 0 }));
        let encoded = serde_json::to_vec(&stream).unwrap();
        let decoded: WorldEventStream = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded.journal().records()[0].payload, event);
    }
