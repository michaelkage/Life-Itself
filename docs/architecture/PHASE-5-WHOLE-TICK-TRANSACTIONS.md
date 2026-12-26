# Phase 5 — Whole-tick transactions and durable checkpoints

## Objective

Publish a simulation tick as one authoritative unit. Economy, world activity, NPC/household work, travel/presence, and social consequences must stage against the same working state. A late subsystem failure must discard every earlier mutation and every event produced by that tick.

## Delivered runtime contract

### Atomic tick coordinator

`sre-runtime::AtomicTickRuntime<S, E>` owns:
- One authoritative state value.
- One canonical append-only `EventJournal<E>`.
- The committed logical tick.
- A monotonic runtime revision.

A tick executes against a private state clone and a private event buffer. Before publication it validates:
- The requested tick strictly advances.
- Every staged event belongs to the requested tick.
- Events are emitted in canonical `EventOrder`.
- Event IDs are unique or exact idempotent duplicates.
- The journal accepts the complete batch.
- The next revision does not overflow.

Only after all checks pass are state, journal, tick, and revision published. Stage errors, invalid event order, wrong-tick events, conflicting IDs, and revision overflow leave published state unchanged.

The journal now supports `append_batch`: it validates an entire batch before changing journal contents and no longer requires cloning the full event history on each tick.

### Cross-subsystem composition

The new `sre-simulation` crate composes:
- Validated immutable `GameplayConfig` plus its revision.
- `sre-economy::Economy`.
- `sre-world::WorldState`.
- `sre-runtime::AtomicTickRuntime`.
- A typed `SimulationEvent` journal.

Its tests exercise an economy deposit and pet-needs update in one tick, then inject a downstream failure and verify both domains and the event journal roll back together. Identical input sequences produce identical state and event history.

### Durable checkpoint contract

`sre-persistence::TickCheckpoint` stores the authoritative state, revision, full event journal, and replay cursor inside one versioned snapshot envelope.

Checkpoint validation rejects:
- Unsupported schema versions.
- Replay cursors beyond journal length.
- A cursor that splits events belonging to the same atomic tick.
- A checkpoint whose applied events extend beyond its snapshot tick.

The simulation facade can serialize a checkpoint, restore it, and continue from the exact committed tick and revision.

## Execution order

The composition API deliberately leaves subsystem ordering explicit. The intended production order is:

1. Scheduled inputs and external commands are validated and frozen for the tick.
2. NPC goals, social decisions, and routine intent are staged.
3. Travel advancement and presence/LOD transitions are staged.
4. World and service actions are staged.
5. Economy, inventory, household, wage, spending, and obligation effects are staged.
6. Relationships, memories, reputation, and public consequences are staged.
7. Cross-domain invariants and canonical event order are validated.
8. The complete state and event batch are committed.

No subsystem may publish directly to an engine actor, external service, or persistent store during staging. Side effects are dispatched from committed events after publication and must be idempotent.

The current repository does not yet contain all NPC, household, travel, and social domain implementations needed to fill every phase above. The coordinator provides the transaction boundary; those systems must be connected as they are ported.

## Important boundaries

- The coordinator uses a cloned working state for correctness. Large-world copy-on-write or partitioned staging is a later optimization and must preserve the same atomic semantics.
- The checkpoint is one serializable object. Actual crash durability still depends on a storage adapter that writes/replaces the checkpoint atomically (or commits it in one database transaction). No concrete disk/database storage adapter is claimed here.
- The event journal is durable history, but a complete event-sourced rebuild requires deterministic reducers for every event variant. The existing generic atomic replay helper and checkpoint cursor are primitives; complete reducers for every economy/world subsystem remain integration work.
- Engine rendering, physics, actor spawning, navigation, and external network side effects remain outside the deterministic transaction.

## Verification target

The workspace CI must run:
- `cargo fmt --all -- --check`
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`

Phase 5 is considered validated only when those checks pass on the exact PR head commit.
