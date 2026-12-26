# Open-World Gameplay Expansion

## Scope

The open-world feature blueprint is implemented as independently switchable gameplay capabilities. `config.json` is the external authoring surface; Rust consumes a validated, immutable `GameplayConfig` snapshot. Partial files inherit defaults and unknown keys are rejected.

## Configuration contract

The `sre-config` crate owns the serialized contract. Existing keys cover vehicle/traversal, combat/controls, economy/markets, and world activities including pets, skateboard traversal, venue activities, mission replay, director mode, and unrestricted cheats. `weapon_carry_mode` accepts `arcade` or `realistic`; `sprint_input_mode` accepts `tap` or `toggle`.

## Runtime integration rules

1. Configuration is parsed at session/bootstrap boundaries; each tick sees one immutable revision.
2. Feature switches gate domain behaviour, not only UI prompts.
3. State transitions emit canonical domain events consumed through explicit interfaces.
4. Rendering, collision, animation, navigation, audio, UI, and vehicle solver integration remain engine adapters.
5. Random outcomes use explicit deterministic RNG streams; gameplay does not read wall-clock time or process-global randomness.
6. Saves record the effective configuration revision/fingerprint so replay can detect incompatible rules.

## Delivery status

### Phase 1 — Core physics and controls

Implemented in `sre-gameplay`: first-person camera selection, normalized airborne pitch/roll and inverted-recovery intent, weapon-slot policy, dual-wield compatibility, prone stance modifiers, and tap/toggle sprint. Camera and vehicle physics ports define engine boundaries; concrete engine bindings remain outstanding.

### Phase 2 — Economy and UI

Implemented in `sre-economy`: integer minor-unit currency, balanced atomic double-entry postings, idempotency/conflict checks, mobile deposits and property purchases, business income settlement, dealership delivery orders, stock trades/price movements, and read-only browser catalog projection. External payment/brokerage connectivity, durable journal orchestration, delivery fulfillment, richer market models, UI adapters, and whole-tick cross-system orchestration remain outstanding.

### Phase 3 — World and AI

Implemented in `sre-world`: enterable airliner/submarine interiors; submarine pressure, ballast, hull and oxygen state; water-impact outcomes; hotel reservations and sleep recovery; restaurant service lifecycle; emergency dispatch; combat-zone policies; and deterministic NPC combat dispositions. `WorldEventStream` uses the canonical idempotent journal and `WorldState` is serializable. Engine movement, collision, pathfinding, animation, spawning, and presentation remain adapters.

### Phase 4 — Sandbox and polish

Implemented as deterministic simulation-domain contracts:

- Director mode has an explicit active state, bounded time/weather/wanted-level/traffic commands, monotonic revision, and an authorization check on every command. Enabling the feature does not bypass command authorization.
- Mission replay stores versioned objective definitions and immutable run results. Medal evaluation is deterministic, rejects duplicate/unknown evidence, and requires all mandatory objectives.
- Skateboard input is feature-gated and clamped to fixed-point ranges. Trick landings produce deterministic combo scoring; a bail or expired combo window resets the chain.
- Pet companions persist owner, command mode, needs, and last-advanced simulation tick. Follow/stay/guard/recall commands and tick-based needs advancement are deterministic.
- Equipment presentation persists holster and hand-accessory selections and clears disabled presentation slots when configuration is synchronized.
- Venue activities have validated session identity and an active/completed/cancelled lifecycle with logical-tick ordering.
- Phase 4 events are included in the world event envelope and all new authoritative state is part of the serializable `WorldState` snapshot.

The domain layer does not itself render director controls, replay mission actors, animate skate tricks, navigate pets, attach skeleton accessories, or implement venue minigames. Those require concrete engine adapters and content. The existing `enable_unrestricted_cheats` switch is not treated as authorization: director commands require a separate trusted authorization decision supplied by the host.

## Completion criteria and remaining integration

A feature is complete at the domain layer when it has a config gate, explicit state/transitions, deterministic event output, persistence coverage, and tests. Full game feature delivery additionally requires engine adapter implementations, content/UI, integration tests against the existing Python/C++ behavioural reference, and whole-tick transactional orchestration. Configuration presence alone does not imply implementation completeness.
