# External Engine Reference: Openworld Engine

Reviewed: 2026-12-31 against the public main README, engine documentation, package documentation, extension documentation, game lifecycle documentation, tile worker/streaming modules and current licence/NOTICE.

## Repository and purpose

- Project: https://github.com/jwhengeveld/openworld-engine
- Project site: https://jwhengeveld.github.io/openworld-engine/
- Public repository; browser-first, full-scale real-city open-world engine.
- Three.js with WebGPU and WebGL 2 fallback; plain JavaScript ES modules.
- City source, game source and engine source are separate layers.
- Its world includes real map geometry and place data, traffic, public transport, pedestrians, animals and multiple game modes.

This remains an architecture reference, not an SRE dependency or a source of copied implementation.

## Deep architecture review

### 1. Spatial streaming and tile construction

The engine streams a moving window of 250 m × 250 m city tiles around the player. A worker fetches or reads a tile from an installed city pack/cache/network, unpacks it, partitions facade/detail data into smaller cells and transfers geometry buffers back to the main thread. The streaming layer places tiles, refines nearby detail, and removes tiles that leave the active region. Distant city representation is simplified. The engine also creates a temporary terrain patch where a tile fails to load so a missing tile does not leave a visual void.

The worker and streaming implementation separates expensive decode/build work from scene installation. Its frame loop uses a small cooperative task queue with priority for pinned work, detail level, distance and view direction. The engine uses quality tiers, device capability detection, geometry reduction and fallback quality changes to stay within device budgets.

**SRE decision:** adopt the principles, not the implementation or exact grid size.

- Use stable, hierarchical integer spatial-cell IDs; do not use renderer object IDs or transient tile indices as persistent simulation identity.
- Keep authoritative world facts and entities in durable simulation state, keyed independently of whether a tile is currently loaded.
- Treat 250 m as a candidate presentation/content tile size, not a universal simulation cell. Benchmark city density, building scale, routing and host memory before selecting SRE's tile hierarchy.
- Use separate budgets for core collision/navigation data, authoritative nearby interaction data, visual geometry, and optional distant detail. Visual LOD must never change NPC decisions, ownership, object reservations, economy, employment or need values.
- Parse/decompress/import content off-thread. Publish immutable validated tile products through bounded host-thread installation steps.
- Assign cross-tile buildings, roads and other large features a canonical owner or stable indirection so adjacent tiles cannot duplicate or independently mutate the same entity.
- Keep seams deterministic: neighbour borders, terrain heights, roads, portals and building footprints need explicit edge contracts.
- Stream based on player/camera position, velocity and known purposeful travel destinations. A planned NPC route may be a prefetch hint, never proof of arrival.
- If optional detail is unavailable, show a fallback visual representation. Missing authoritative collision, interaction or navigation data must block the dependent action rather than fabricate success.

### 2. City data and ingestion

The repository supports browser-generated cities and more thorough offline city builds. The README describes open map data for roads, pavements, water, greenery, buildings, street names, signs and transit. Its Dutch city-building workflow has explicit stages for terrain, buildings, shops, ground, interiors, objects/roads, rail, tiles, walls, landmarks and review. It records provenance and uses human sign-off for recognisable places, final review and publication.

The documented Dutch builder relies on Dutch municipal/national sources and OSM/Overture; that particular automated pipeline is not a turnkey global city importer. The browser place-generation path is broader but has a smaller feature set.

**SRE decision:** create a source-aware city import pipeline with per-dataset attribution, licence, version/date, coordinate reference system, confidence and transformation history. Keep imported facts separate from authored interiors, employment, ownership, schedules, prices and other simulation facts. Never treat an OSM shop POI as proof of its current stock, opening hours, staff or business viability.

### 3. Engine / city / game boundaries

The dependency direction is explicitly downward: the engine does not import a city or game; games use engine capabilities; city data/code can use engine and game interfaces. The engine has stable entry points and internal modules behind those entry points. Game modules expose a small lifecycle (start, stop, per-frame step, display state and options), and request city capabilities such as circuits, tram stops or hospitals instead of assuming every city has them. City-specific code and extensions register through hooks. The documented extension hooks transform people appearance and traffic selection.

This is a presentation/game-loop contract, not an authoritative simulation transaction contract.

**SRE decision:** preserve a stricter domain boundary:

- sre-core / domain types: stable IDs, time, events and deterministic primitives.
- sre-world: city content, spatial features, locations, routes and physical-object metadata.
- sre-population, sre-economy, sre-institutions: authoritative domain subsystems with explicit commands, validated inputs and emitted events.
- sre-simulation: composition root; cross-system work is staged as one atomic tick and journaled.
- Host adapters: movement, rendering, physics, audio, input and streaming. They report observations/results; they do not mutate authoritative state directly.
- Optional gameplay modules: register typed capabilities and declarative action/goal/effect catalogues. They must not reach into another subsystem's private state or bypass the tick coordinator.

Module lifecycle hooks are useful for host presentation and content registration. SRE needs typed commands/results, versioned capability declarations, deterministic ordering and replay-safe events for simulation-affecting modules.

### 4. Content packages, integrity and trust

The package format has a manifest containing file paths, byte sizes and SHA-256 hashes, a package version and minimum/maximum compatible engine versions. The client downloads only changed files, verifies integrity and caches packages locally for offline use. Package code may be disabled by the player, but the documentation explicitly says there is no sandbox: code runs in the same page and can do what the game can do. Package errors are isolated so one faulty package does not stop the entire game.

**SRE decision:** adopt immutable manifests, checksums, compatibility declarations, offline cache and failure isolation. Add signatures/trusted publisher policy, schema validation, size limits and provenance. Prefer declarative data packs for city content and game configuration. Arbitrary executable third-party modules must not be loaded into the authoritative Rust process; use reviewed, versioned native modules or a constrained capability boundary if executable extensions are ever supported.

### 5. Traffic and movement

Openworld Engine covers walking, cycling, driving, sailing, swimming and flying, plus road traffic and public transport. Its per-frame loop updates player, traffic, people and the active game. This is useful for a broad presentation and movement layer.

**SRE decision:** keep travel goal-driven and host-authoritative. The renderer can interpolate movement and stream route-adjacent tiles. Only the simulation's persisted journey plus host-confirmed progress/presence can advance an NPC's physical location. No random vehicle use, scheduled job dispatch or LOD-driven teleportation.

## Comparison with SRE

| Concern | Openworld Engine | SRE target / decision |
|---|---|---|
| Primary purpose | Real-city browser engine and game modes | Persistent systemic life simulation with engine-independent authoritative state |
| Spatial unit | 250 m presentation tiles plus finer detail cells | Hierarchical stable spatial IDs; multiple measured grids for simulation, navigation and rendering |
| Streaming work | Worker fetch/decode/build, cooperative scene tasks | Background import/decode; bounded validated publication; authoritative state survives unload |
| Distant LOD | Simplified city representation | Visual-only LOD; simulation fidelity is governed by deterministic subsystem policies, never renderer detail |
| City data | OSM/Overture and regional open data, hand-authored additions | Provenance/licence-aware import plus authored simulation facts |
| Game modules | Small frame lifecycle and city capability requests | Typed capability contracts, explicit commands/events, deterministic tick order and rollback |
| Extensions | Hooks and optionally executable packages; no sandbox | Declarative content first; trusted and isolated executable extensions only |
| NPC movement | Per-frame actor movement and traffic | Goal-driven journeys; host-reported movement/presence is authoritative |
| Persistence | Browser cache for files and player progress | Durable event journal, checkpoints and replay-safe domain transactions |
| Economy / society | Primarily game-mode-specific interactions | First-class shared ledger, businesses, workforce, households, institutions and inspectable consequences |

## Concrete SRE adoption plan

1. **Spatial foundation:** add stable hierarchical cell keys and a tile manifest with bounds, neighbour edges, content hashes, schema version and source provenance.
2. **Streaming adapter:** implement worker-backed decode and bounded host-thread installation; expose loaded/desired tile sets as observations, not simulation state.
3. **Authoritative residency policy:** define which data must be resident for collision, navigation, object interaction and inspection. Reject actions when required authoritative data is unavailable.
4. **LOD separation:** keep rendering LOD independent from population LOD and subsystem execution policy. Test that changing render quality produces byte-identical simulation state and event journals.
5. **City import:** build a staged OSM/Overture/import adapter with per-source licences and dates; preserve stable IDs and canonical cross-tile ownership.
6. **Module contracts:** formalize capability registration, command schemas, event schemas, compatibility and deterministic module ordering around the existing simulation composition root.
7. **Content integrity:** version and hash world packs, validate schema and references before activation, and cache verified data offline.

## Licensing and reuse warning

The current repository licence is titled **Openworld Engine Licence (MIT terms, non-commercial use only)**. Its terms permit personal, education, research and hobby use but prohibit commercial use without prior written permission. Earlier revisions published under standard MIT remain available under that earlier licence, but the current revision is not an unrestricted MIT grant. The NOTICE also identifies third-party data, models, sounds, fonts, libraries and adapted tram code with separate rights and licences.

Do not copy, vendor, adapt or redistribute current-revision code or assets into SRE unless the exact applicable licence and written permission allow the intended use. Reimplement general architectural ideas independently. If evaluating an older MIT revision, verify the exact commit and the licence for every file and asset.

## Review status

- [x] Repository identity and current licence/NOTICE reviewed.
- [x] README and engine architecture reviewed.
- [x] Tile worker, streaming, cache and cooperative task queue inspected.
- [x] City/game/engine boundaries, lifecycle and extension/package contracts reviewed.
- [x] SRE comparison and independent adoption plan recorded.
- [ ] Implement SRE hierarchical spatial cells and streaming adapter.
- [ ] Add tests proving render LOD and tile residency cannot alter authoritative simulation.
