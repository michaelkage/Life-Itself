# Rust re-architecture

This workspace is the foundation for migrating the simulation engine to Rust.
The existing Python and C++ implementations remain the behavioural references
until subsystem parity is demonstrated with deterministic fixtures.

## Workspace boundaries

- **sre-core** — stable identifiers, logical time, deterministic random streams.
- **sre-domain** — engine-independent domain records and canonical event ordering.
- **sre-runtime** — tick staging and transaction lifecycle contracts.
- **sre-persistence** — versioned snapshot envelope primitives.
- **sre-benchmarks** — Criterion baselines for low-level deterministic primitives.
- **sre-gameplay** — engine-independent player controls, combat loadout, camera, and vehicle intent.
- **sre-economy** — balanced ledger, property/business/market transactions, and dealership orders.
- **sre-world** — vehicle interiors, submarine survival, lodging, restaurant service, emergency dispatch, and NPC combat policy.

## Invariants

1. Simulation time is logical integer ticks, never host wall-clock time.
2. Randomness is explicit, seeded, serializable, and subsystem-owned.
3. Event ordering is canonical and independent of hash-map iteration order.
4. Subsystems stage changes; the runtime alone publishes a complete tick.
5. Persistence rejects unknown schema versions rather than silently decoding them.

## Validation

Run:

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo bench -p sre-benchmarks
```

This initial foundation is not a claim of behavioural parity. Parity fixtures,
whole-world transaction rollback, durable replay orchestration, and concrete
engine adapters remain migration gates. Phase 3 world-domain state is serializable
and emits typed events; engine presentation and physics bindings are separate.
