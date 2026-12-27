# Rust re-architecture

This workspace is the foundation for migrating the simulation engine to Rust. Existing Python and C++ implementations remain behavioural references until subsystem parity is demonstrated with deterministic fixtures.

## Workspace boundaries

- **sre-core** — stable identifiers, logical time, deterministic random streams.
- **sre-domain** — entity records and canonical event ordering.
- **sre-runtime** — atomic whole-world tick coordinator, staged rollback, canonical journal publication, and revision checks.
- **sre-persistence** — versioned snapshots and atomic state+journal+replay-cursor checkpoint envelopes.
- **sre-benchmarks** — Criterion baselines.
- **sre-gameplay** — player controls, loadout/camera/vehicle intent, and skateboard controls/trick scoring.
- **sre-economy** — ledger, property/business/market transactions, and dealership orders.
- **sre-world** — interiors, submarine survival, hospitality, dispatch, NPC combat, director mode, mission replay/medals, pet companions, equipment presentation, and venue sessions.
- **sre-population** — deterministic NPC goals/routines, explicit route travel, synchronized presence, per-subsystem LOD cadence, disruption-aware routine execution, observer-specific social trust, and household obligation settlement.
- **sre-simulation** — composition root joining economy, world, and population state under one atomic tick and durable checkpoint contract.

## Phase 5 — Whole-tick transactions

The `sre-simulation` facade stages economy and world changes against one working state and publishes state plus the canonical event batch together. Failed late-stage work rolls back earlier domain changes. Versioned checkpoints package state, revision, event journal, and replay cursor. See `docs/architecture/PHASE-5-WHOLE-TICK-TRANSACTIONS.md` for guarantees and remaining storage/reducer integration.

## Phase 6 — NPC population foundation

The initial Rust population slice introduces dependency-aware NPC goals, non-overlapping routine blocks, disruption-aware routine resolution and replay, observer-specific trust history gated by social LOD, explicit route-edge journeys, full-roster presence synchronization, subsystem-specific LOD batches, and atomic household obligation settlement. Population decisions, travel, presence and selected household settlements can be committed with the economy ledger in one whole-tick transaction and checkpoint. See `docs/architecture/PHASE-6-POPULATION-FOUNDATION.md` for exact guarantees and the remaining port boundary. This is a foundation milestone, not full NPC autonomy or generational simulation parity.

## Invariants

1. Simulation time is logical integer ticks, never host wall-clock time.
2. Randomness is explicit, seeded, serializable, and subsystem-owned.
3. Event ordering is canonical and independent of hash-map iteration order.
4. Subsystems stage changes; the runtime alone publishes a complete tick.
5. Persistence rejects unknown schema versions rather than silently decoding them.

## Validation

Run `cargo fmt --all -- --check`, `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo bench -p sre-benchmarks`.

This is not a claim of behavioural parity or a completed engine port. Parity fixtures, whole-world transaction rollback, durable replay orchestration, concrete engine adapters, content/UI, and integration with the existing C++/Python runtime remain migration gates.


### Live NPC action execution

The population simulation now includes deterministic bounded action planning and multi-tick execution. Actions validate symbolic preconditions, simulate resource feasibility during planning, reserve costs when started, expose progress through the shared activity/follow ledger, interrupt and refund when live preconditions fail, and apply world-state facts and goal progress only on completion. The simulation composition root advances these actions inside the atomic population tick for the Actions LOD batch and records their evidence in the population tick event. See [Live NPC Simulation and Following](docs/architecture/LIVE-NPC-SIMULATION-AND-FOLLOWING.md).

Routine definitions do not execute jobs or create world effects. They remain intent/preferences until translated into a goal and a validated action plan.
