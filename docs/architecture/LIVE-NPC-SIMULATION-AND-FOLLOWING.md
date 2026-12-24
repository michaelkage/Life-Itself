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

The existing routine definitions and routine-resolution ledger are retained as compatibility/domain data while the action system is migrated. They are not a valid source of physical world effects. In particular:

- A clock boundary must not cause a teleport or instant completion.
- A routine must not create a vehicle journey without a destination, route, and reason.
- A routine label such as `work` or `eat` is not proof that work or eating occurred.
- Routine preferences should eventually influence goal/action selection as soft constraints; current Rust routine resolution is not yet replaced by that planner.

The next implementation step is deterministic multi-tick action planning and execution. Actions will validate live preconditions, reserve resources, make observable progress, and complete/interupt through world evidence. Routine preferences will be inputs to this process, not a separate job scheduler.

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
