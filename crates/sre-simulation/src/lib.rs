//! Cross-subsystem simulation composition and durable tick checkpoints.
//!
//! This crate is the composition root for authoritative economy and world
//! state. Subsystems stage against one shared state image; only the runtime
//! coordinator can publish the tick and its canonical event batch.

use serde::{Deserialize, Serialize};
use sre_config::GameplayConfig;
use sre_core::SimInstant;
use sre_domain::EventOrder;
use sre_events::{EventRecord, EventJournal};
use sre_persistence::{CheckpointError, TickCheckpoint};
use sre_runtime::{AtomicTickError, AtomicTickRuntime, RuntimeRestoreError, TickCommit};
use sre_economy::{Economy, LedgerTransaction};
use sre_world::{WorldEvent, WorldState};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimulationState {
    config: GameplayConfig,
    config_revision: u64,
    pub economy: Economy,
    pub world: WorldState,
}

impl SimulationState {
    pub fn new(config: GameplayConfig, config_revision: u64) -> Self {
        Self {
            config,
            config_revision,
            economy: Economy::default(),
            world: WorldState::default(),
        }
    }

    pub fn config(&self) -> &GameplayConfig { &self.config }
    pub const fn config_revision(&self) -> u64 { self.config_revision }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SimulationEvent {
    EconomyTransaction(LedgerTransaction),
    World(WorldEvent),
}

pub struct SimulationRuntime {
    runtime: AtomicTickRuntime<SimulationState, SimulationEvent>,
}

impl SimulationRuntime {
    pub fn new(state: SimulationState, initial_tick: SimInstant) -> Self {
        Self { runtime: AtomicTickRuntime::new(state, initial_tick) }
    }

    pub fn restore(
        checkpoint: TickCheckpoint<SimulationState, SimulationEvent>,
    ) -> Result<Self, SimulationRestoreError> {
        checkpoint.validate()?;
        let tick = checkpoint.tick();
        let payload = checkpoint.into_payload();
        if payload.replay_cursor.next_index() != payload.journal.records().len() {
            return Err(SimulationRestoreError::CheckpointHasUnappliedEvents {
                cursor: payload.replay_cursor.next_index(),
                journal_len: payload.journal.records().len(),
            });
        }
        let runtime = AtomicTickRuntime::restore(
            payload.state,
            payload.journal,
            tick,
            payload.revision,
        )?;
        Ok(Self { runtime })
    }

    pub fn state(&self) -> &SimulationState { self.runtime.state() }
    pub fn tick(&self) -> SimInstant { self.runtime.tick() }
    pub fn revision(&self) -> u64 { self.runtime.revision() }
    pub fn journal(&self) -> &EventJournal<SimulationEvent> { self.runtime.journal() }

    /// Stage any cross-system work in deterministic subsystem order. For
    /// example: NPC intent -> travel/presence -> economy -> household/social
    /// consequences -> world actions. The callback receives no published
    /// mutable state, so a late failure rolls back every earlier mutation.
    pub fn execute_tick<X, F>(
        &mut self,
        target_tick: SimInstant,
        stage: F,
    ) -> Result<TickCommit, AtomicTickError<X>>
    where
        F: FnOnce(
            &mut SimulationState,
            &mut Vec<EventRecord<SimulationEvent>>,
        ) -> Result<(), X>,
    {
        self.runtime.execute_tick(target_tick, stage)
    }

    /// Builds a single persistence object containing the state, config
    /// revision, full event journal, and replay boundary for crash-safe save.
    pub fn checkpoint(
        &self,
    ) -> Result<TickCheckpoint<SimulationState, SimulationEvent>, CheckpointError> {
        TickCheckpoint::new(
            self.runtime.tick(),
            self.runtime.revision(),
            self.runtime.state().clone(),
            self.runtime.journal().clone(),
            self.runtime.replay_cursor(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum SimulationRestoreError {
    #[error(transparent)]
    Checkpoint(#[from] CheckpointError),
    #[error(transparent)]
    Runtime(#[from] RuntimeRestoreError),
    #[error("checkpoint replay cursor {cursor} does not match journal length {journal_len}")]
    CheckpointHasUnappliedEvents { cursor: usize, journal_len: usize },
}

/// Helper to construct canonical event ordering for a subsystem's phase.
/// The caller still owns stable source IDs and per-source sequence allocation.
pub fn event_order(tick: SimInstant, phase: u16, source: sre_core::EntityId, sequence: u32) -> EventOrder {
    EventOrder { tick, phase, source, sequence }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sre_core::{EntityId, EventId};
    use sre_economy::{AccountId, ApplyOutcome, CurrencyCode, LedgerAccount, Money, TransactionId};
    use sre_world::{PetCompanion, PetMode};

    fn money(amount: i64) -> Money {
        Money::new(amount, CurrencyCode::new("USD").unwrap()).unwrap()
    }

    fn funded_state() -> SimulationState {
        let mut state = SimulationState::new(GameplayConfig::default(), 4);
        state.economy.ledger.create_account(LedgerAccount {
            id: AccountId(1), currency: CurrencyCode::new("USD").unwrap(),
            debit_balance: 10_000, allow_overdraft: false,
        }).unwrap();
        state.economy.ledger.create_account(LedgerAccount {
            id: AccountId(2), currency: CurrencyCode::new("USD").unwrap(),
            debit_balance: 0, allow_overdraft: true,
        }).unwrap();
        state.world.pets.insert(7, PetCompanion {
            pet_id: 7, owner_id: 9, mode: PetMode::Following,
            hunger_permille: 900, energy_permille: 800, last_advanced_tick: 0,
        });
        state
    }

    #[test]
    fn economy_and_pet_updates_commit_as_one_tick() {
        let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |state, events| {
            let config = state.config().clone();
            let outcome = state.economy.deposit(
                &config, TransactionId(100), AccountId(1), AccountId(2), money(250),
            ).map_err(|_| "deposit failed")?;
            assert_eq!(outcome, ApplyOutcome::Applied);
            let transaction = state.economy.ledger.transaction(TransactionId(100)).unwrap().clone();
            events.push(EventRecord {
                id: EventId::new(100),
                order: event_order(SimInstant::from_ticks(1), 10, EntityId::new(1), 0),
                payload: SimulationEvent::EconomyTransaction(transaction),
            });

            let pet_event = state.world.pets.get_mut(&7).unwrap()
                .advance(&config, 1)
                .map_err(|_| "pet update failed")?;
            events.push(EventRecord {
                id: EventId::new(101),
                order: event_order(SimInstant::from_ticks(1), 20, EntityId::new(7), 0),
                payload: SimulationEvent::World(WorldEvent::Sandbox(
                    sre_world::SandboxEvent::Pet(pet_event),
                )),
            });
            Ok::<_, &'static str>(())
        }).unwrap();

        assert_eq!(runtime.state().economy.ledger.account(AccountId(1)).unwrap().debit_balance, 9_750);
        assert_eq!(runtime.state().economy.ledger.account(AccountId(2)).unwrap().debit_balance, 250);
        assert_eq!(runtime.state().world.pets[&7].hunger_permille, 899);
        assert_eq!(runtime.journal().records().len(), 2);
        assert_eq!(result.appended_events, 2);
        assert_eq!(runtime.tick(), SimInstant::from_ticks(1));
    }

    #[test]
    fn failure_in_late_social_or_world_stage_rolls_back_economy_and_all_events() {
        let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
        let before = runtime.state().clone();
        let result = runtime.execute_tick(SimInstant::from_ticks(1), |state, events| {
            let config = state.config().clone();
            state.economy.deposit(
                &config, TransactionId(200), AccountId(1), AccountId(2), money(500),
            ).map_err(|_| "deposit failed")?;
            events.push(EventRecord {
                id: EventId::new(200),
                order: event_order(SimInstant::from_ticks(1), 10, EntityId::new(1), 0),
                payload: SimulationEvent::EconomyTransaction(
                    state.economy.ledger.transaction(TransactionId(200)).unwrap().clone(),
                ),
            });
            let pet_event = state.world.pets.get_mut(&7).unwrap()
                .advance(&config, 1)
                .map_err(|_| "pet failure")?;
            events.push(EventRecord {
                id: EventId::new(201),
                order: event_order(SimInstant::from_ticks(1), 20, EntityId::new(7), 0),
                payload: SimulationEvent::World(WorldEvent::Sandbox(
                    sre_world::SandboxEvent::Pet(pet_event),
                )),
            });
            Err::<(), _>("injected downstream household failure")
        });

        assert_eq!(result, Err(AtomicTickError::Stage("injected downstream household failure")));
        assert_eq!(runtime.state(), &before);
        assert!(runtime.journal().records().is_empty());
        assert_eq!(runtime.tick(), SimInstant::ZERO);
        assert_eq!(runtime.revision(), 0);
    }

    #[test]
    fn checkpoint_restores_economy_world_and_replay_boundary_together() {
        let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
        runtime.execute_tick(SimInstant::from_ticks(1), |state, events| {
            let config = state.config().clone();
            state.economy.deposit(
                &config, TransactionId(300), AccountId(1), AccountId(2), money(100),
            ).map_err(|_| "deposit failed")?;
            let transaction = state.economy.ledger.transaction(TransactionId(300)).unwrap().clone();
            events.push(EventRecord {
                id: EventId::new(300),
                order: event_order(SimInstant::from_ticks(1), 10, EntityId::new(1), 0),
                payload: SimulationEvent::EconomyTransaction(transaction),
            });
            Ok::<_, &'static str>(())
        }).unwrap();

        let checkpoint = runtime.checkpoint().unwrap();
        let bytes = postcard::to_allocvec(&checkpoint).unwrap();
        let decoded: TickCheckpoint<SimulationState, SimulationEvent> =
            postcard::from_bytes(&bytes).unwrap();
        let restored = SimulationRuntime::restore(decoded).unwrap();

        assert_eq!(restored.state(), runtime.state());
        assert_eq!(restored.tick(), runtime.tick());
        assert_eq!(restored.revision(), runtime.revision());
        assert_eq!(restored.journal(), runtime.journal());
        assert_eq!(restored.journal().records()[0].id, EventId::new(300));
    }

    #[test]
    fn deterministic_runs_produce_identical_state_and_event_history() {
        fn run() -> SimulationRuntime {
            let mut runtime = SimulationRuntime::new(funded_state(), SimInstant::ZERO);
            for tick in 1..=5 {
                runtime.execute_tick(SimInstant::from_ticks(tick), |state, events| {
                    let config = state.config().clone();
                    let pet_event = state.world.pets.get_mut(&7).unwrap()
                        .advance(&config, tick)
                        .map_err(|_| "pet error")?;
                    events.push(EventRecord {
                        id: EventId::new(1_000 + tick),
                        order: event_order(SimInstant::from_ticks(tick), 20, EntityId::new(7), 0),
                        payload: SimulationEvent::World(WorldEvent::Sandbox(
                            sre_world::SandboxEvent::Pet(pet_event),
                        )),
                    });
                    Ok::<_, &'static str>(())
                }).unwrap();
            }
            runtime
        }
        let left = run();
        let right = run();
        assert_eq!(left.state(), right.state());
        assert_eq!(left.journal(), right.journal());
        assert_eq!(left.tick(), right.tick());
    }
}
