# Rust migration foundation

## Decision

Introduce Rust as the authoritative simulation implementation through a new
workspace and incremental subsystem migration. Do not remove or silently
replace the Python and C++ implementations until deterministic parity fixtures
cover the relevant subsystem contracts.

## Runtime invariants

- Logical simulation time is represented by integer ticks.
- Host time is an adapter concern and must not influence deterministic state.
- Random streams are owned by the world or subsystem, seeded explicitly, and
  included in snapshots.
- Cross-subsystem events have a stable total ordering key.
- A tick stages all subsystem changes before the runtime publishes them.
- Failed ticks must not expose partial state.
- Unknown persistence schema versions fail closed.

## Initial crate responsibilities

| Crate | Responsibility | Must not own |
| --- | --- | --- |
| sre-core | IDs, logical time, deterministic primitives | NPC policy, I/O |
| sre-domain | Shared domain records and event contracts | Runtime scheduling |
| sre-runtime | Tick lifecycle and subsystem coordination | Rendering, UI |
| sre-persistence | Snapshot envelopes and migrations | Domain decision logic |
| sre-benchmarks | Reproducible performance measurements | Production state |

Subsystem crates should be introduced when their contracts and ownership
boundaries are clear. The intended next boundaries are cognition, social,
population, mobility, economy, institutions, and world simulation.

## Transaction model

A complete tick follows this lifecycle:

1. Validate the input command batch and canonicalize its ordering.
2. Capture the rollback boundary and deterministic RNG states.
3. Stage subsystem transitions against the same logical tick context.
4. Validate cross-subsystem invariants.
5. Persist the commit record and replay metadata.
6. Publish the new state and immutable read snapshot.

Any failure before publication aborts the transaction and restores the
pre-tick state, including RNG streams and subsystem-local replay cursors.
Persistence ordering and crash recovery must be proven before this lifecycle
is considered durable.

## Migration gates

1. Workspace compiles and deterministic primitive tests pass.
2. Existing save schemas and clock semantics are represented by fixtures.
3. NPC cognition and action transitions pass Python/Rust differential tests.
4. Social, travel, presence, and encounter transitions pass differential tests.
5. Whole-tick rollback and replay survive injected failures.
6. Population LOD, household/economic ledgers, and lifecycle systems reach parity.
7. Benchmarks demonstrate improvements without changing deterministic outputs.

## Performance policy

Prefer compact typed IDs, dense storage for hot entity-indexed components,
interned symbols, stable iteration order, and immutable read snapshots.
Introduce SIMD, parallel execution, custom allocators, or GPU compute only
behind deterministic reference implementations and measured benchmarks.
