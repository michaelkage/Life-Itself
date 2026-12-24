# Phase 6 — NPC population foundation

## Scope and behavioral reference

This phase begins the Rust port of the repository's existing population systems. The Python implementations and their contracts remain the behavioral reference; this crate is a first deterministic vertical slice, not a claim of complete subsystem parity.

The implementation deliberately separates:
- **Intent:** an NPC's goals and their prerequisites.
- **Schedule:** explicit daily routine blocks.
- **Travel:** a route supplied by the world driver and progress against explicit edge costs.
- **Presence:** the authoritative symbolic location/edge state derived from travel.
- **Execution policy:** per-subsystem LOD batches, not one universal selected-NPC list.
- **Material consequences:** explicit household obligations posted through the shared economy ledger.

## Implemented in `sre-population`

### Goals

Goals use stable IDs, integer fixed-point priority/progress/confidence, deadlines, dependencies and explicit lifecycle status. Evaluation rejects unresolved prerequisites and deterministic selection breaks equal-score ties by goal ID. Progress may decrease when circumstances worsen; completion is explicit at 1000 permille. The engine does not invent world facts or actions from a goal category.

### Routines

Routine blocks use half-open minute intervals `[start, end)`. Invalid ranges and overlapping blocks for the same NPC are rejected. The book stores intended activity and optional location; physical movement remains a travel adapter responsibility.

### Travel and presence

A journey must provide a complete, contiguous path and one explicit positive-cost edge per segment. A tick's budget can carry across multiple edges and partial edge progress persists. Closed edges block advancement without fabricating a detour. Travel replay compares both owner budgets and closed-edge inputs.

Presence is synchronized from the travel ledger, including in-transit edge position and progress. The complete live roster is checked; an NPC without a placed location or a journey is rejected rather than assigned an invented location. Presence synchronization cannot be partially applied. The population state mutates only the private working image supplied by the whole-tick coordinator; travel and presence therefore publish together only after both phases succeed.

### LOD execution policy

Each NPC has a Full, Standard, Background or Dormant tier. Cadence is independently resolved for decisions, actions, economy, event memory, social, routines, travel and presence. Travel and presence remain due for every tier; other systems use explicit cadence inputs. The schedule must partition the exact live roster. Default cadence values are policy defaults, not performance claims; production thresholds must be profiled.

### Household obligations

Household obligations are explicit records with a debtor, creditor, integer minor-unit amount, due tick and household identity. A due batch is canonicalized by obligation ID and posted as one balanced transaction through the existing economy ledger. The ledger validates the entire posting batch before balances change; obligation statuses change only after the posting succeeds. Wages, prices, consumption and bills are never inferred from action names.

### Social trust

Social interaction evidence is explicit and observer-specific: each record identifies observer, target, direction, strength in permille, observed tick, and context. Trust begins at a neutral 500/1000 prior unless an explicit prior is configured. Interactions are applied in canonical (observed_tick, interaction_id) order using fixed-point movement toward 0 or 1000. Historical reads replay only evidence at or before the requested tick; later events do not rewrite earlier trust. Duplicate IDs are idempotent only for identical content; conflicting reuse is rejected.

The population tick applies an interaction only when both participants are in that tick's social LOD batch. Evidence not yet eligible remains the caller's responsibility to submit again on a later due tick; no unbounded implicit queue is created. Future-dated interactions and interactions referencing absent NPCs are rejected.

### Routine resolution and execution history

The routine execution slice is separate from the minimal schedule index so existing schedule consumers remain stable. A routine definition carries intended activity/location, priority, flexibility, and optional fallback. Disruptions are explicit, owner-scoped, time-windowed inputs with fixed-point severity, delay, and optional redirection. The world driver supplies one deterministic outcome sample per due routine; the population layer never draws randomness or invents disruption facts.

Resolution applies the first matching disruption in stable disruption-ID order. Outcomes are on-time, delayed within flexibility, redirected to an explicit alternative/fallback, or missed when delay exceeds flexibility and no fallback exists. Alarm failure and low motivation have explicit minimum delay policies. Routine execution IDs are the composite `(routine_id, tick)` pair, avoiding hash collisions; identical replay returns the original resolution and conflicting replay inputs are rejected. Per-subsystem routine LOD batches select which owners execute while presence remains full-roster.

## Whole-tick composition

`SimulationRuntime::execute_population_tick` computes the LOD schedule, evaluates due NPC goals, advances travel, synchronizes presence, and appends one typed population event inside `AtomicTickRuntime`. `execute_population_tick_with_routines` additionally applies social trust evidence for due participant pairs and resolves due routine blocks against explicit disruptions and caller-supplied fixed-point outcome samples; resulting histories are included in the same population snapshot and event. `execute_population_tick_with_households` additionally settles an explicitly selected due-obligation batch through the same economy state. A late failure discards population state, economy balances, obligation statuses and event output together. The population state is included in the versioned simulation checkpoint.

Population tick events use the reserved high-bit event-ID namespace; population tick values must remain below `2^63`. The host should treat this namespace as reserved for the population composition event.

## Current boundaries

This is not yet the complete Python `PopulationExecutionLoop` port. The following remain separate milestones:
- Full NPC psychology, memory, social beliefs/trust, conversations and witness-specific event memory.
- Multi-tick action planning/dispatch, action facts/resources, action-goal progress and inventory effects.
- Routine disruption resolution, routine execution history and consequence materialization.
- Spatial-cell scheduling, adaptive measured budgets and the full Python subsystem-specific LOD policy.
- Economic action adapters for configured wages/spending, household obligation generation, and inventory transfers.
- NPC aging/death, dependents, estate/succession, inherited property/business responsibilities and generational cultural memory.
- Reducers for replaying every population/economy event into state, plus concrete crash-safe storage adapters.
- Engine pathfinding, physical movement, perception, animation and encounter evidence.

The existing Python population loop documents the canonical broader phase ordering and replay/transaction participant requirements in `docs/POPULATION-EXECUTION-LOOP.md`. The Rust implementation must port those contracts incrementally and keep every newly mutable participant inside the whole-tick transaction before claiming global atomicity.
