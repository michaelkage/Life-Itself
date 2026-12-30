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

Deterministic multi-tick action planning and execution are now implemented. Actions validate live preconditions, reserve resources, make observable progress, and commit effects only on completion. Routine preferences remain inert unless a goal/action policy explicitly consumes them; they are not a separate job scheduler. The legacy explicit routine-resolution API is not called by the simulation tick.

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

This Rust increment supplies the activity/evidence ledger, follow snapshot, deterministic action planner, object discovery/reservation/interaction lifecycle, and purpose-checked travel entry point. It does not yet provide a rendered follow camera, concrete vehicle physics/pathfinding adapter, perception/line-of-sight evidence, or full action-to-economy integration. Those remain explicit integration work rather than implied functionality.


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

The planner does not invent facts, locations, routes, or world effects. A host/gameplay layer must provide the NPC's current symbolic facts and available resources, define valid actions, and connect completed symbolic effects to concrete world/economy/inventory adapters. This increment supplies the deterministic planning/execution core and the first concrete world-object interaction path, not a complete human-level planner or Unreal animation/physics implementation.

Routine definitions remain intent/preference inputs only. They do not directly start actions. The action catalog and decision layer must translate needs/goals into plans; the Actions LOD batch advances those plans.


## Concrete action consequences: inventory

The action catalog can bind a typed inventory consequence to a registered action. A consequence identifies an item ID, quantity, and whether the action consumes or produces that item. These are committed only when the multi-tick action completes:

- Consumption is checked against the NPC's current inventory before the action starts.
- Production and consumption update the NPC's authoritative inventory in the same population state transaction as action facts, goal progress, activity completion, and action evidence.
- Quantity underflow/overflow is rejected; an unavailable item causes the stale plan to be discarded instead of allowing a fictional action.
- Inventory state is serialized with the action runtime and therefore participates in whole-tick rollback and checkpoints.
- Catalog bindings are declarative action consequences, not scheduled jobs.

This is the first concrete bridge from symbolic action completion to an owned world resource. Spatial object identity, ownership, availability, exclusive reservations, approach state, interaction progress, finite item stock, and follow-visible outcomes are now implemented in the population object ledger. Physical collision, pathfinding, hand/prop animation, and engine actor interaction still require host adapters; a symbolic inventory or object update must not be represented as a rendered pickup animation.


## Spatial objects, reservations and real interactions

The population domain now includes a serializable `WorldObjectLedger`. Each object has:

- A stable object ID and kind (chair, workstation, item, container, service point, vehicle, or another domain object).
- A world location and fixed-point millimetre position.
- Ownership, explicit permitted-NPC access, public/private access, and availability state.
- Declared interaction capabilities such as sit, work, take, use, open, inspect, enter vehicle, refuel, and repair.
- A live interaction state: available, reserved, approaching, or in progress.
- Optional finite stock for takeable items.

NPC object selection is deterministic: only objects matching the requested capability, access policy, availability, stock and unreserved state are candidates. The nearest candidate wins; equal distances use stable object ID ordering. Reservation is exclusive, so a second NPC cannot claim the same chair, workstation or item while the first NPC is approaching or using it.

The lifecycle is explicit:

1. `identify_and_approach_object` reserves the nearest usable target for ordinary capability-driven goals. When an upstream planner has already selected a concrete target, `identify_specific_object_and_approach` uses `WorldObjectLedger::reserve_exact` so the simulation cannot silently substitute a different nearby object.
2. The host navigation adapter moves the NPC. The population layer does not teleport or invent movement.
3. `start_reserved_object_interaction` requires the host-reported NPC position to be within the interaction radius and revalidates access and availability.
4. Progress advances in simulation ticks and is visible in the activity ledger and follow snapshot.
5. Completion commits the object consequence and releases the reservation. Taking a finite-stock item decrements world stock; interruption or loss of availability releases the reservation without consuming it.

Object events are stored with the authoritative population state and exposed through `NpcFollowSnapshot.recent_object_events`. The observer can see what the NPC identified, which object was reserved, the approach, interaction progress, completion, and interruption reason. The follow view does not fabricate camera-side activity. Exact reservations validate ownership, availability, capability and exclusive occupancy against the selected object ID; a stale or already-reserved selection fails rather than falling back to another object. The population Decision LOD can resolve an active goal's declared object capability from the action catalog, select and reserve the nearest usable object, and emit the approach evidence in the same population-tick event. The host supplies the current actor positions through the population tick options; without a live position the decision layer does not guess one.

These object operations stage object and activity ledgers together. When invoked inside the simulation's whole-tick transaction, a later stage failure rolls back both. The object ledger is serializable and therefore participates in population snapshots/checkpoints.

### Navigation and vehicle boundary

The object ledger ranks usable objects by Euclidean distance; it does not perform collision-aware pathfinding or prove that a target is reachable. The host navigation adapter must supply actual movement and report the resulting position. An out-of-range NPC cannot begin the interaction.

Vehicle movement remains separate from merely entering or inspecting a vehicle. A vehicle journey must use `start_purposeful_travel` with a concrete goal, employment, need, social, emergency, or player-command purpose, a destination and a validated route. The object interaction capability `EnterVehicle` does not create a journey or start a drive. No timer or routine window dispatches vehicle use.

The remaining engine integration is physical actor movement, collision-aware pathfinding, hand/prop animation, vehicle access and physics, and rendering the follow camera. The deterministic action planner, object target selection, reservation lifecycle, and observer evidence are simulation-side systems; the host still supplies real transforms and performs movement/animation.


## Concrete object consequences and host movement/observation ports

Completed object interactions now update the NPC's authoritative action state in
the same staged population mutation as world stock, activity completion, and
goal progress. A successful Take transfers one unit into inventory under the
stable world-object ID and records a canonical fact of the form
`object/{object_id}/interaction/take`. Other completed capabilities record
their corresponding interaction fact. Per-NPC object event identity makes
consequence delivery idempotent. Inventory overflow or any later validation
failure leaves the world stock, reservation, activity, goal, and NPC inventory
unchanged.

The follow snapshot now includes bounded recent object and action evidence,
authoritative inventory, and action facts. An observer can therefore inspect
not just that an NPC performed an activity, but which object they used, what
happened, and the resulting owned items/state.

The population crate exposes post-commit engine ports in `adapters.rs`:

- `NpcMovementAdapter` receives idempotent object-approach commands keyed by
  reservation ID. It performs collision-aware pathfinding and never teleports.
  Terminal object evidence (completion, interruption, release, or unavailability)
  carries the exact reservation ID and dispatches a matching cancellation, so a
  delayed event cannot cancel a newer approach to the same object.
- Purposeful travel commands carry the persisted journey ID, route-leg index,
  next location, final destination, explicit `TravelPurpose`, and vehicle
  intent. Adapters deduplicate by (journey ID, route-leg index). No journey or
  purpose means no movement command; entering a vehicle object alone cannot
  dispatch driving.
- HostTravelFeedback identifies the exact journey and route edge and reports
  absolute physical progress plus navigation state. The simulation rejects
  stale, regressing, out-of-range, or duplicate feedback and uses the reported
  progress delta instead of a synthetic travel budget for that NPC. Blocked,
  idle, or cancelled feedback advances no distance; a local obstacle never
  closes a shared route edge for other NPCs.
- The host reports actual actor transforms and navigation feedback. That
  sampled position is supplied to a later simulation tick, where interaction
  range is revalidated before the object lifecycle advances. Decisions LOD
  starts an approach only after the reported position is inside the configured
  interaction radius. Once started, progress uses elapsed simulation ticks and
  a bounded per-tick rate. If the host reports the NPC outside the radius, the
  interaction is interrupted and its reservation is released. Missing host
  transforms never imply arrival or progress.
- Activity presentation receives the authoritative active activity (or None
  to clear stale animation).
- `NpcFollowObserver` receives a frame containing the real actor ID/transform,
  host navigation state, and the exact simulation follow snapshot. Camera
  selection and rendering remain presentation-only; the observer cannot
  create activity, move the actor, or fabricate object outcomes.

All host commands are dispatched after the whole simulation tick commits.
They must be idempotent because a host may retry delivery after a crash. Host
movement feedback is input to a later tick, never a mutation of committed
simulation state. The same contract applies to vehicle navigation: the host
may solve the physical route, but it cannot invent a destination, journey, or
reason to drive.

No routine-window scheduler or wall-clock callback is introduced. Decisions
remain goal-driven, interactions require explicit reservations and arrival,
and movement is driven only by committed object approach or purposeful travel.


## Terminal object evidence preserves reservation semantics

Object lifecycle evidence is bound to the exact reservation that caused it. Completion, interruption, explicit release, and availability changes carry the reservation ID used by the host navigation command. A delayed terminal event therefore cannot be interpreted as a command to stop a later approach to the same object.

Terminal evidence also preserves the capability that was actually reserved. For example, a workstation becoming unavailable while reserved for `Work` is recorded as a `Work` interruption, not as a generic inspection. Consumers can use the event's capability and reservation identity without reconstructing intent from the object's current state (which may already have been reset).

Regression coverage exercises completion, interruption, and availability-loss evidence, including exact reservation identity and the reserved capability. These events remain part of the same staged object-ledger mutation: if evidence cannot be emitted, the availability transition is rolled back.


## Persistent chair and workstation occupancy

A completed `Sit` or `Work` interaction transitions the object to an exclusive `Occupied` state and retains its reservation. Completion ends the multi-tick interaction activity; it does not imply that the NPC has stood up or left the workstation. Other NPCs cannot reserve that object while occupied.

Occupancy has no wall-clock expiry and is not cleared by LOD cadence. The owning NPC must explicitly vacate through the population API, or an authoritative availability change (for example, a workstation closing) ends the session and emits reservation-scoped terminal evidence. Follow snapshots expose the currently occupied object independently of the completed activity, so observers can distinguish "finished an interaction" from "no longer using the object".

Host approach dispatch is limited to Reserved/Approaching states. Once the NPC arrives, starts interacting, or becomes the occupant, repeated post-commit dispatch cannot accidentally restart pathfinding toward the same object.


Host transform feedback also ends occupancy: on a Decisions tick with a valid actor transform, an occupied NPC is released only when the real transform is outside the object's configured interaction radius. Missing transform feedback leaves occupancy intact, regardless of elapsed simulation time. The explicit vacate API remains available to hosts that receive a stronger engine-side seat/interaction-ended signal.

## Explicit NPC needs and action consequences

NPC need levels are typed, fixed-point values in the inclusive range 0–1,000.
The simulation does not infer that sitting restores energy, eating reduces
hunger, or any other activity changes a need. A domain owner initializes the
need dimensions it actually tracks, and the action catalog must explicitly bind
a signed `NeedEffect` to an action before completion can change those values.
Positive deltas satisfy a need; negative deltas increase its pressure.

Need effects are applied only on the action's completion tick, alongside its
declared fact and inventory effects, goal progress, activity completion, and
action evidence. Missing need initialization and out-of-range results reject
the completion. Action runtime, activity ledger, and goal state are staged
together, so a rejected consequence publishes none of them. No elapsed-time,
routine-window, or idle-time callback changes needs implicitly.

Follow snapshots expose the same authoritative need map used by action
execution. This makes an NPC's visible condition inspectable without a
presentation layer inventing recovery or deterioration.


## Need-aware autonomous goal selection

Need pressure becomes actionable only through an explicit `ActionCatalog`
binding. A binding names the semantic goal category, typed need dimension,
minimum pressure threshold, and base priority. The Decisions LOD stage reads
the NPC's initialized need state and creates an ordinary goal when pressure
reaches the configured threshold. Goal priority scales deterministically with
the measured pressure. Existing active goals in that category are reused;
goal identifiers are allocated monotonically from that NPC's current goal set.

The resulting goal follows the same execution path as every other goal:

- A category bound to an object capability discovers and reserves the nearest
  usable object. The host supplies the live transform and performs movement;
  the simulation never teleports the NPC.
- A category bound to desired world facts invokes the bounded action planner.
  Action preconditions, resource costs, and declared inventory effects are
  checked before execution.
- Physical object interactions may also declare resource-identity-scoped `NeedEffect`
  bindings (for example, a specific food resource). These are applied
  atomically with object stock, inventory, activity evidence, and goal progress;
  absent bindings cause no implicit need change.
- A completed action applies its explicitly declared `NeedEffect` in the
  same atomic completion as facts, inventory, activity evidence, and goal
  progress. Follow snapshots expose the actual updated need map and completed
  action evidence.

No need level is fabricated when a dimension is absent. No need decays or
recovers merely because time passes. Thresholds, goal categories, desired
facts/object capabilities, and action consequences are content configuration,
not hidden hard-coded assumptions. If a resource or object is unavailable, the
goal remains unresolved and no fictional completion or need recovery occurs.
