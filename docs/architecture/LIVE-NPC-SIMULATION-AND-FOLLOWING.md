# Live NPC Simulation, Activity and Following

## Non-negotiable behavior

NPCs are simulated people, not scheduled-job records. A routine window may contribute a preference, expectation, or urgency signal, but it must never directly fire an activity, teleport an NPC, complete work, or create travel. Physical and social outcomes must come from decisions, validated actions, world state, and elapsed simulation time.

The player-facing follow view must read the same authoritative state that the population tick advances. A camera is only a presentation adapter. It must not own a second activity state machine, synthesize interactions, or play a scripted substitute for the NPC's actual behavior.

## Live activity model

The Rust population crate now has an `NpcActivityLedger`:

- One active activity per NPC, with a typed activity kind, explicit purpose, status, start/progress ticks, location, optional destination, progress, and participants.
- Append-only, per-NPC activity evidence for start, progress, pause/resume, arrival, completion, and interruption.
- Monotonic progress and tick validation; activity IDs cannot be reused after completion.
- `NpcFollowSnapshot` reads the active activity and recent evidence from this same ledger.
- `PopulationState::follow_npc` enriches that snapshot with authoritative presence and the current/most recent route journey.

The snapshot is suitable for an engine camera/follow adapter, an activity inspector, and debugging tools. It is not itself a rendered camera feed. Unreal actor movement, animation, perception, and physical observation remain host integrations.

## Purposeful travel

New Rust travel dispatch goes through `PopulationState::start_purposeful_travel`. It requires a concrete purpose:

- A goal
- Employment
- A need
- A social relationship
- An emergency
- An explicit player command

It rejects blank reasons, unknown NPCs, an NPC already occupied by another activity, duplicate journey purpose records, and invalid routes before publishing either the travel or activity state. Vehicle travel is represented as a live activity with a real destination. Route advancement updates activity progress and the follow snapshot; arrival completes that travel activity. A blocked route pauses it rather than inventing a destination or looping aimlessly.

Direct low-level `TravelLedger::start` remains available for compatibility and internal tests. New gameplay dispatch must use the purposeful entry point. A later migration will make the purpose-bearing request the only public gameplay route-dispatch API.

## No scheduled-job behavior

The existing routine definitions and routine-resolution ledger are retained as compatibility/domain data only. The population tick no longer automatically resolves routine windows or writes routine execution records. They are not scheduled jobs and are not a source of physical world effects. In particular:

- A clock boundary must not cause a teleport or instant completion.
- A routine must not create a vehicle journey without a destination, route, and reason.
- A routine label such as `work` or `eat` is not proof that work or eating occurred.
- Routine preferences should eventually influence goal/action selection as soft constraints; current Rust routine resolution is not yet replaced by that planner.

The next implementation step is deterministic multi-tick action planning and execution. Actions will validate live preconditions, reserve resources, make observable progress, and complete/interupt through world evidence. Routine preferences may later become soft inputs to this process, not a separate job scheduler. The legacy explicit routine-resolution API is not called by the simulation tick.

## Follow-view contract

For a followed NPC, the simulation must expose:

1. Current authoritative presence (location or route edge/progress).
2. Current activity and why it is being done.
3. Activity progress and state transitions.
4. Destination and route state when travelling.
5. Recent activity evidence with simulation ticks and participants.
6. The same world events, interactions, and action consequences visible to other simulation systems.

The presentation layer may choose camera position, framing, animation, and audio. It may not fabricate the activity, location, destination, or event history.

## Remaining integration

This Rust increment supplies the activity/evidence ledger, follow snapshot, and purpose-checked travel entry point. It does not yet provide a rendered follow camera, full action planner, vehicle physics/pathfinding adapter, perception/line-of-sight evidence, or a complete action-to-economy/inventory pipeline. Those remain explicit integration work rather than implied functionality.


## Deterministic action planning and execution

The population crate now includes an action catalog, bounded deterministic planner, and per-NPC execution runtime.

- Actions declare symbolic preconditions, add/remove effects, resource costs, activity kind, duration in simulation ticks, and goal-progress contribution.
- Planning uses bounded breadth-first search over canonical fact/resource states. Shortest plans win; equal-cost alternatives resolve by ascending action ID.
- Resource availability is simulated across the entire candidate plan. The plan is rejected when no resource-feasible sequence reaches the requested target facts within the expansion budget.
- Starting an action revalidates live preconditions and resources, reserves costs, and creates the corresponding live activity.
- Every action tick revalidates preconditions. If they no longer hold, the action is interrupted and reserved resources are refunded.
- Progress is visible in the activity ledger. Symbolic effects and goal progress are applied only when the duration has elapsed; completion is recorded once.
- The population tick advances action execution only for the Actions LOD batch. Active actions therefore progress in simulation time, not via wall-clock timers.
- The simulation composition root accepts an immutable action catalog for the tick and records action events inside the same whole-tick transaction. A later stage failure rolls back action progress, effects, resource reservations, goals, and activity evidence with the rest of population state.

The planner does not invent facts, locations, routes, or world effects. A host/gameplay layer must provide the NPC's current symbolic facts and available resources, define valid actions, and connect completed symbolic effects to concrete world/economy/inventory adapters. This increment supplies the deterministic planning/execution core, not a complete human-level planner or Unreal animation/physics implementation.

Routine definitions remain intent/preference inputs only. They do not directly start actions. The action catalog and decision layer must translate needs/goals into plans; the Actions LOD batch advances those plans.


## Concrete action consequences: inventory

The action catalog can bind a typed inventory consequence to a registered action. A consequence identifies an item ID, quantity, and whether the action consumes or produces that item. These are committed only when the multi-tick action completes:

- Consumption is checked against the NPC's current inventory before the action starts.
- Production and consumption update the NPC's authoritative inventory in the same population state transaction as action facts, goal progress, activity completion, and action evidence.
- Quantity underflow/overflow is rejected; an unavailable item causes the stale plan to be discarded instead of allowing a fictional action.
- Inventory state is serialized with the action runtime and therefore participates in whole-tick rollback and checkpoints.
- Catalog bindings are declarative action consequences, not scheduled jobs.

This is the first concrete bridge from symbolic action completion to an owned world resource. It does not yet implement spatial object reservation, hand/prop animation, physical collision, or engine actor interaction. Those require world object identities and a host presentation/physics adapter; a symbolic inventory update must not be represented as a rendered pickup animation.
