# Production blueprint execution record

This document tracks implementation against the 20-milestone production blueprint. It distinguishes code that exists from planned work. A milestone is complete only when its implementation is connected to the authoritative runtime and its persistence/security boundaries.

## Current execution branch

- Branch: `implementation/production-blueprint-foundation`
- Base: `main`
- Scope delivered in this pass: live browser world-management experience and strict client-side snapshot contract validation.
- This branch does not claim the full 20-milestone blueprint is complete.

## Milestone status

| # | Milestone | Status | Implementation boundary |
|---:|---|---|---|
| 01 | Unified Simulation Domain and Authority | Partial | Existing Python/C++ domain models and browser contracts remain separate. This pass tightened validation of the browser snapshot contract; a generated cross-language canonical schema is outstanding. |
| 02 | Unified World Command, Event and Tick Architecture | Partial | Existing deterministic tick pipelines, replay and transaction participants remain in place. The browser can submit the documented commands. A durable SQLite acceptance queue now enforces campaign membership, idempotency, worker leases and atomic snapshot/revision completion; HTTP transport and engine execution wiring remain outstanding. |
| 03 | Complete Python/C++ Behavioral Parity and Interoperability | Not complete | C++ still implements a subset of Python behavior; canonical JSON interchange and differential parity expansion remain outstanding. |
| 04 | Autonomous World Director and Activity Generation | Not complete | Existing world/population loops orchestrate explicit inputs. Autonomous discovery and generation of world activity remain outstanding. |
| 05 | Complete NPC Goal-to-Action-to-Consequence Lifecycle | Partial | Goal, decision, planning, action execution, economic, household and inventory foundations exist. Complete closed-loop integration across all action types and lifecycle outcomes remains outstanding. |
| 06 | Physical World, Navigation and Spatial Interaction | Partial | Spatial, route, traffic, travel, presence and encounter foundations exist. Unified physical perception and autonomous encounter/opportunity generation remain outstanding. |
| 07 | Integrated Social Intelligence and Information Ecosystem | Partial | Memory, beliefs, gossip, trust, relationships and conversation systems exist. Fully autonomous information propagation from physical encounters across all systems remains outstanding. |
| 08 | Population-Scale Simulation and Adaptive LOD Runtime | Partial | Spatial population scheduling, per-subsystem LOD and whole-tick transaction foundations exist. Dynamic large-world partition maintenance and further measured-cost runtime integration remain outstanding. |
| 09 | Complete Life-Cycle, Family and Generational Simulation | Partial | Life simulation, life history, health and campaign continuity foundations exist. Complete birth-to-death family and generational integration remains outstanding. |
| 10 | Complete Economic, Employment and Market Simulation | Partial | Household transfers, obligations and inventory movement foundations exist. Full employment, production, market pricing, trade, taxation and business lifecycle remain outstanding. |
| 11 | Housing, Property and Dynamic Urban Development | Not complete | Housing, ownership, property markets, zoning and urban development are not a complete integrated subsystem. |
| 12 | Integrated Justice, Law Enforcement and Governance | Partial | Incident-scoped investigations, evidence provenance, testimony and institutional systems exist. End-to-end policing, courts, corrections, elections and government budget execution remain outstanding. |
| 13 | Emergent World Events and Long-Term Consequence Systems | Partial | Authoritative events and institutional/social consequences exist. Autonomous systemic event generation and propagation remain outstanding. |
| 14 | Production Simulation Backend and Service Architecture | Partial | Durable SQLite queue, campaign authorization, idempotency, fenced worker leases, authenticated WSGI transport, exact-origin credentialed CORS and revision-based SSE exist. A population command binding executes the existing PopulationExecutionLoop under its durable whole-tick transaction and recovers checkpoint state on startup. NPC roster checkpoints reconcile births and retirements during transaction rollback and committed recovery while preserving surviving NPC object identity. `PopulationExecutionLoop` now applies `NPCRosterTransition` inside the same whole-tick transaction, requires an explicit sorted `expected_active_ids` pre-state (including the empty roster), and includes the transition in the durable request signature so committed replay does not reapply membership changes. The campaign executor refreshes its roster identity epoch after each successful transition and after startup checkpoint recovery. The injected tick-input provider must reproduce the same canonical transition for a retried command; lifecycle generation is not yet a first-class serialized HTTP command payload. A separate autonomous clock driver schedules paced one-tick commands only while running and only when the campaign queue is idle. Authoritative world-driver inputs and snapshot projection remain injected. Identity-provider integration, dynamic roster epoch transitions, atomic multi-tick batches, shared multi-node database, deployment entry point and production observability remain outstanding. |
| 15 | Complete Persistent Campaign Storage and Cloud Synchronization | Partial | Extensive versioned local snapshots, ledgers and replay exist. Unified account-scoped cloud persistence, synchronization and complete campaign restore service remain outstanding. |
| 16 | Unreal Engine Runtime Integration and Game Framework | Not complete | The portable C++ core exists. Unreal module, subsystem, worker and engine-object adapters are not present. |
| 17 | Complete Player Gameplay and Campaign Experience | Not complete | The browser companion interface is not the Unreal playable experience. Character creation, player-life interaction and full gameplay remain outstanding. |
| 18 | Dynamic World Presentation and Procedural Content Pipeline | Not complete | No complete Unreal presentation, procedural city, NPC animation or environmental asset pipeline is implemented. |
| 19 | Context-Aware NPC Dialogue and Narrative Interaction | Partial | Social conversation and belief-aware systems exist. A player-facing dialogue interface grounded in authoritative simulation commands remains outstanding. |
| 20 | Complete Life Itself Application and Management Interface | Partial | This pass implements live snapshot-driven overview, district and event views, campaign summary, runtime controls, command feedback, connection states and responsive layouts. Full NPC, economy, institution, campaign administration, maps, account workflows and authorized domain projections remain outstanding. |

## Browser application delivered in this pass

- Replaced the generic placeholder dashboard with a snapshot-driven world control center.
- Added population, district, revision and run-state metrics sourced only from validated API snapshots.
- Added district registry and event history views.
- Added pause/resume, one-tick/24-tick advance, speed control and district inspection commands through the existing runtime port.
- Added command acceptance/error feedback and connection/empty/loading states.
- Added a campaign summary using the campaign ID and clock supplied by the runtime.
- Added responsive layouts, keyboard focus treatment, reduced-motion support and explicit disabled states.
- Strengthened runtime payload validation for clock bounds, population counters, district records, event records and duplicate IDs.
- No mock telemetry is displayed when the API is not configured or does not return a valid snapshot.

## Durable command queue delivered after the initial browser pass\n\n- Added `simreality/runtime_command_queue.py`, a file-backed SQLite command journal with campaign-scoped membership and command permissions.\n- Command acceptance is transactional and idempotent per account/campaign/command ID; a changed payload under an existing ID is rejected.\n- Worker claims use expiring lease tokens and attempts; expired leases are reclaimed and stale or expired workers are fenced from completion.
- A committed population-tick replay restores its durable post-checkpoint and returns the stored canonical JSON result; it never invokes the tick operation again. Same-process population-loop retries may return the original typed in-memory result, while restart replay uses the durable JSON result envelope.
- `NPCRosterTransition` applies explicit, deterministic births and retirements from canonical `NPCStateSnapshot` inputs inside the whole-tick transaction. It requires the expected pre-transition roster IDs, which are included in the transaction signature; committed replay restores the post-checkpoint and never reapplies the transition. The NPC roster participant restores membership on rollback/restart, rehydrates missing entities, removes uncommitted births, and updates surviving instances in place. The campaign executor refreshes its identity epoch after transitions and startup recovery. The injected tick-input provider must be deterministic across command retries; a serialized lifecycle command payload in the external HTTP contract remains outstanding.\n- Retryable failures return to the queue; terminal failures are retained.\n- Completion atomically commits the next snapshot, revision and command result.\n- Added regression coverage in `tests/test_runtime_command_queue.py` and operational boundaries in `docs/DURABLE-RUNTIME-COMMAND-QUEUE.md`.\n- Delivery is at-least-once. A worker must use an engine transaction/checkpoint or engine-level command replay key; no concrete engine handler, HTTP API, authentication/session middleware or SSE publisher is claimed.\n\n## Required next implementation boundaries

The next substantial work should not be simulated with frontend fixtures. It requires actual authoritative services and engine ownership:

1. Complete the server side of `docs/SIMULATION-HTTP-API.md`: authenticated HTTP routes, account-session integration, a worker that executes commands against a checkpointed authoritative engine, and committed-revision SSE. The SQLite queue in `simreality/runtime_command_queue.py` is a transport-independent persistence primitive, not a complete API server.
2. Implement canonical generated domain contracts shared by Python, C++, the backend and TypeScript.
3. Build the autonomous world director around the existing population/tick subsystems, replacing caller-authored world activity with deterministic discovery and generation.
4. Complete native C++ parity and JSON interchange before selecting C++ as the authoritative production runtime.
5. Integrate a real Unreal project and its game framework; this cannot be completed by modifying the current Python/React/C++ library alone.
6. Complete economic, household, family, housing, governance and event systems as integrated authoritative domains.
7. Expand the browser application only when the backend exposes the corresponding authorized domain projections.

## Configuration used by the browser

- `VITE_SIMULATION_API_URL`: base URL of the trusted simulation HTTP API. The browser expects the routes and response envelopes documented in `docs/SIMULATION-HTTP-API.md`.
- The API must use authenticated HttpOnly session cookies, exact-origin credentialed CORS where cross-origin, campaign-level authorization and TLS outside local development.
- No Supabase service-role secret belongs in browser environment variables.


## Runtime service foundation added after the browser console

- `simreality/http_api.py`: authenticated WSGI routes for campaign snapshots, idempotent command acceptance and revision-based SSE. Session verification is injected by the host; no insecure default authentication is provided.
- `simreality/runtime_worker.py`: fenced command-lease processing, authoritative executor contract, campaign/revision validation, atomic snapshot completion and bounded retry classification.
- `tests/test_runtime_http_api.py`: transport authentication, CORS, idempotency conflict, SSE replay behavior, worker commit, malformed executor output and retry-limit regression coverage.
- The HTTP service and worker are modular foundations. They are not yet connected to a production identity provider or a complete simulation-world executor. SQLite remains a single-host persistence choice; it is not a multi-region/cloud campaign store.


## Population command execution integration

- `PopulationLoopCommandExecutor` binds the leased command worker to the existing `PopulationExecutionLoop`; it requires a configured durable `PopulationTickTransactionCoordinator`.
- The authoritative world driver supplies the live NPC roster and deterministic per-tick inputs. The snapshot factory publishes the resulting complete world projection, campaign revision, clock and run state.
- One `advance` command commits exactly one population tick. Multi-tick UI actions are decomposed into sequential one-tick commands; the adapter rejects multi-tick payloads until a batch-level transaction/replay protocol exists.
- Pause/resume, speed changes and entity inspection are mapped into revisioned snapshots without advancing the simulation clock.
- `tests/test_population_runtime_host.py` covers the real loop binding, clock/revision projection, read-only inspection and the atomic batch boundary.

This is a concrete orchestration adapter, not a fully autonomous world host: world activity, routine samples, travel budgets and other exogenous simulation facts remain owned by the authoritative world-driver callback. The snapshot factory remains responsible for complete, privacy-filtered dashboard projections.


## Autonomous clock and queue backpressure

- `SimulationClockDriver` converts committed `runState` and `clock.speedMultiplier` into paced one-tick commands.
- `SQLiteCommandQueue.enqueue_if_idle` makes the pending-command check and autonomous enqueue atomic, preventing queue buildup and ensuring player commands are ordered ahead of future autonomous ticks.
- The clock driver does not mutate simulation state; the command worker still executes each tick through the durable population transaction.
- Deploy the clock driver and command worker as separate long-running processes against the same persistent queue and campaign checkpoint journal.
