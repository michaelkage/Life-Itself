# Spatial Streaming

SRE's spatial streaming boundary separates **persistent simulation state** from **loaded world presentation**.

## Ownership

- The simulation owns NPCs, vehicles, object ownership, inventory, needs, employment, economy, journeys and authoritative world events.
- The streaming layer owns tile descriptors, content revisions, residency state, load generations, pins and a persistent entity-to-tile placement index.
- The host owns rendering, mesh upload, navigation/physics resource creation and destruction. A host load completion is accepted only when its request generation and content revision still match.
- Unloading a tile changes residency only. It never deletes an NPC, vehicle, object, household, journey, business or other persistent simulation record.

## Implemented Rust foundation

The `sre-streaming` crate provides stable integer tile coordinates with correct negative-coordinate floor semantics, a catalog of known tiles, deterministic radius-based residency planning with explicit load/unload budgets, nearest-first loads, farthest-first unloads, generation-checked async completion, explicit player/NPC/vehicle/mission/editor pins, and a serializable entity placement index independent of tile residency.

The crate remains a small independent domain dependency, and `SimulationState` now persists its `StreamingWorld` alongside population, economy and world state. `SimulationRuntime` journals residency plans and generation-checked host load/unload completions. A checkpoint round-trip test unloads a tile and proves its persistent entity placement survives. Integration with city-data ingestion, navigation caches and renderer resource lifecycles remains the next stage.

## Invariants

1. A tile is a loading and presentation unit, not a simulation ownership boundary.
2. Entity placement survives unload/reload and changes only through an explicit revisioned movement update.
3. Async completion must match the exact generation and content revision that initiated it.
4. Pinned tiles cannot be selected for eviction.
5. Planning is deterministic and bounded; it introduces no scheduled NPC jobs or random vehicle activity.
