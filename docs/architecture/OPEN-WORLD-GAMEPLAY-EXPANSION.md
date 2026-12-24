# Open-World Gameplay Expansion

## Scope

The open-world feature blueprint is implemented as a set of independently switchable gameplay capabilities. `config.json` is the external authoring surface; the Rust runtime consumes a validated, immutable `GameplayConfig` snapshot.

The canonical example is `/config.example.json`. Copy it to `config.json` for a full-featured development profile. Partial files are supported: omitted fields inherit defaults. Unknown keys are rejected so spelling mistakes do not silently disable intended behaviour.

## Configuration contract

The `sre-config` crate owns the serialized contract. Feature names and enum spellings intentionally match the blueprint:

- Vehicle and traversal: air control, submarines, enterable airliners, water-impact survivability, safe-zone vehicle locks.
- Combat and controls: carry mode, dual wield, prone, visible holsters, warning shots, character abilities, heavy melee, weapon-lock zones, first-person camera, sprint input mode.
- Economy and markets: property market, business income, safehouse vehicle registration, in-game browser, online vehicle shops, stock market, mobile deposits.
- World activities: dynamic sleep, restaurant interiors, hand accessories, pets, service jobs, skateboard traversal, venue activities, street solicitation, mission replay, director mode, unrestricted cheats.

`weapon_carry_mode` accepts `arcade` or `realistic`; `sprint_input_mode` accepts `tap` or `toggle`. Invalid enum values and unknown keys fail during parsing, before a simulation session starts.

## Runtime integration rules

1. Configuration is parsed and validated at session/bootstrap boundaries. A tick reads one immutable configuration revision; a mid-tick file edit cannot partially enable a feature.
2. Feature switches gate domain behaviour, not just UI affordances. Hiding a prompt while leaving the underlying action callable is not considered a disabled feature.
3. Gameplay state transitions emit canonical domain events. Economy, inventory, vehicle ownership, NPC reactions, law response, and persistence consume those events through explicit interfaces.
4. Engine-specific presentation remains outside the deterministic simulation: camera rigs, skeleton attachment, collision/animation assets, audio, UI browser rendering, and vehicle solver integration are adapters.
5. Random outcomes use owned deterministic RNG streams. No gameplay feature reads wall-clock time or process-global randomness.
6. Save data records the effective configuration revision or a canonical configuration fingerprint so replay can detect incompatible rule sets.

## Delivery order

### Phase 1 — Core physics and controls

Implemented in the Rust gameplay layer: first-person camera-mode selection; normalized airborne pitch/roll and inverted-recovery intent; arcade/realistic weapon-slot policy; dual-wield compatibility; prone stance with movement, hitbox, and sway modifiers; and tap/toggle sprint state. `PlayerCameraPort` and `VehiclePhysicsPort` define the engine boundary. Concrete engine implementations still need to bind head/eye transforms, viewmodels, dashboard cameras, and solver-specific torque. Submarine buoyancy and pressure constraints share the vehicle physics contract but are scheduled after the initial land/air handling.

### Phase 2 — Economy and UI

The initial engine-independent economy slice is implemented in `sre-economy`:

- Integer minor-unit money and validated three-letter currency codes.
- Balanced, atomic double-entry ledger postings with overdraft constraints, transaction-ID idempotency, conflict detection, and overflow checks.
- Feature-gated mobile wallet deposits and property purchases with ownership records.
- Business income settlement that catches up elapsed periods in one transaction.
- Vehicle dealership purchases that create explicit garage/marina/hangar delivery orders; they do not spawn entities from UI code.
- Stock trades with cash/holding updates and deterministic, per-instrument epoch-ordered price movements.
- A feature-gated, read-only browser catalog projection for available properties, vehicles, and market instruments.

This is the deterministic domain layer, not a payment processor, real-world exchange connection, browser renderer, or world-spawn implementation. Durable journal integration, engine/UI adapters, delivery fulfillment, richer market supply/demand models, and cross-tick transaction orchestration remain follow-on work.

### Phase 3 — World and AI

Implemented in the engine-independent `sre-world` crate:

- Enterable airliner and submarine interiors with exclusive seat occupancy, duplicate-boarding protection, and feature gates.
- Submarine depth/pressure state, ballast control intent, hull-integrity degradation, oxygen consumption, emergency/breach transitions, and typed warning/failure events.
- Deterministic water-impact outcome resolution using integer impact speed, water depth, and body-condition inputs.
- Hotel room reservations with overlap and guest-capacity prevention, integer nightly-rate quotes, check-in/check-out/cancellation lifecycle, and dynamic-sleep fatigue recovery.
- Restaurant table occupancy, menu availability, quantity pricing, and explicit order lifecycle from placement through acceptance, preparation, serving, completion, or cancellation.
- Emergency dispatch jobs with incident/location references, severity, role-qualified assignment, and validated pending/assigned/en-route/on-scene/resolved/cancelled transitions.
- Configurable open, safe-zone, club, and restricted-zone policies for weapon actions, warning shots, club combat permissions, and safe-zone vehicle access.
- NPC combat dispositions driven by perceived threat, panic, courage, skill, cover, law-enforcement role, and zone policy; outcomes include routine continuation, cover, flee, cower, self-defence, engagement, and assistance calls.

All transitions return typed serializable domain events and use integer simulation inputs; no wall-clock or process-global randomness is involved. `WorldEventStream` journals those events through the shared canonical, idempotent `sre-events` journal, with ordered replay and snapshot index reconstruction. `WorldState` is a serializable snapshot boundary. The crate exposes authoritative state and decisions, not engine movement, collision, pathfinding, animation, vehicle spawning, UI, or emergency-service presentation. Those remain adapter responsibilities. Phase 3 tests cover state transitions, feature gates, policy overrides, journal replay, and persistence round trips.

Configuration adds explicit `enable_hotel_lodging`, `enable_emergency_dispatch`, and `enable_combat_zone_policies` switches. Existing partial config files remain compatible because omitted fields inherit defaults.

### Phase 4 — Sandbox and polish

Add director/replay tooling, mission medals, skateboard traversal, pet companion state and commands, holster/accessory presentation, gloves, and venue activities. Debug/sandbox commands remain permission-gated in production builds even when the gameplay cheat feature is enabled.

## Completion criteria

A feature is complete only when it has: a config gate; explicit domain state and transitions; deterministic event output; persistence/replay coverage; interaction tests with the systems it affects; and an adapter contract for any engine-specific presentation or physics. Configuration presence alone does not imply the feature implementation is complete.
