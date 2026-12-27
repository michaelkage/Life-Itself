# Incident-scoped investigations

An offence is an event, not an action category. Two thefts committed by the same actor are separate incidents even when they have the same action tag.

## Evidence association

`SimulationWorld::build_criminal_file(player_id, incident_id)` resolves the selected `OngoingEvent`, validates that it belongs to the requested actor, and gathers the root evidence identities recorded by that event's original witnesses. It then includes recipient memories carrying those roots, so gossip can deliver evidence to investigators without changing the incident to which the evidence belongs.

The event's creation hour, actor, action tag, and incident-scoped root identity are checked together. New C++ and Python observations use the same `<event_id>:<witness_id>` root format. This also separates two identical offences committed by the same actor in the same simulation hour. Relayed memories are admitted only when they preserve one of the selected event's original roots. Legacy C++ roots are accepted only when the actor/action/hour tuple identifies one unambiguous event; ambiguous legacy evidence is deliberately excluded rather than assigned to the wrong case.

Python exposes the equivalent `simreality.build_incident_criminal_file(player_id, incident_id, events, npcs, ticks_per_hour=...)` helper. It resolves the authoritative `WorldEvent`, validates the actor and criminal action, and admits only witness memories and gossip relays rooted at that event's original `(event_id, witness_id)` observations. Its tick-to-hour conversion uses the caller's explicit `ticks_per_hour` scale so the event and NPC memory timestamps share one simulation-time basis.

The existing `build_criminal_file(player_id)` aggregate API remains available for reputation and broad character-history queries. Legal decisions that concern one incident should use the incident-scoped overload. The `resolve_criminal_incident(incident_id, officer_id)` entry point validates that the event is a criminal offence, builds its incident-scoped file, and passes that file through the existing district enforcement rules. This removes the need for a caller to accidentally supply an aggregate file from unrelated events.

## Investigation advancement

Daily investigation progress is based only on actionable memories whose target, action tag, observation timestamp, and incident-scoped root match the ongoing event. A witness's stale memory or a relay from a different same-hour incident cannot advance the wrong investigation. Legacy roots are considered only when no competing event shares the actor/action/hour tuple.

## Determinism and persistence

Incident identity is the durable `OngoingEvent.event_id`. Evidence identity remains the root ID already persisted on NPC memories. No new random draws or time-dependent ordering are introduced. Existing world snapshots retain their current schema because this change adds no persisted fields. Event and memory timestamps are compared using the same authoritative simulation-hour value captured by `record_witnessed_action`; wall-clock time is not consulted.

## Caller contract

Use the incident overload when handling a concrete police report:

```cpp
const Consequence response =
    world.resolve_criminal_incident(incident_id, officer_id);
```

The method rejects unknown IDs and non-criminal events. It derives the actor, district, action, and evidence set from the authoritative event record; callers cannot substitute an unrelated action tag or aggregate evidence file.

## Regression coverage

Python regression tests cover:
- Same-hour incidents cannot share evidence through a relay.
- Distinct original witness roots from one incident corroborate.
- Actor mismatches and non-criminal events are rejected.

C++ core tests cover:
- Separate incidents with the same actor and action produce separate criminal files.
- Identical incidents recorded in the same simulation hour receive distinct roots; a relay from one cannot enter the other's file or advance its investigation.
- A later single-witness incident does not inherit corroboration from an earlier two-witness incident.
- Unknown incident IDs and actor/incident mismatches are rejected.
- A stale witness memory cannot advance a later event's investigation progress.


## Durable investigation case lifecycle

Python exposes an append-only `InvestigationCaseLedger` keyed by the authoritative world-event ID. The case journal records opening, investigator assignment/reassignment, evidence collection, suspect identification, and closure as immutable transitions. Its projection is rebuilt from that journal and its canonical JSON snapshot replays the same case state.

Evidence collection requires an actionable memory matching the incident's actor, action, and simulation timestamp. The memory must preserve a root created by one of the event's original witnesses. A relayed copy can therefore be collected from a recipient, but collecting the same root again through another recipient is rejected; gossip reach does not manufacture corroboration. Each evidence record retains the original root, current source holder, collecting investigator, collection tick, and observed confidence.

Case ownership is enforced on reassignment, evidence collection, suspect identification, and closure. Suspect identification requires collected evidence and must agree with the actor attributed by the authoritative event. A closed case is immutable. Closure reason and tick are explicit, so an unfounded closure is distinguishable from a referral for prosecution.

Example:

```python
cases = InvestigationCaseLedger(world_events)
case = cases.open_case("incident-42", opened_tick=event.tick)
case = cases.assign_investigator("incident-42", "officer-7", tick=event.tick + 1)
case = cases.collect_evidence(
    "incident-42", witness_memory, collected_tick=event.tick + 2,
    collected_by_id="officer-7",
)
case = cases.identify_suspect(
    "incident-42", "suspect-3", tick=event.tick + 3,
    identified_by_id="officer-7",
)
case = cases.close_case(
    "incident-42", tick=event.tick + 4, reason="referred for prosecution",
    closed_by_id="officer-7",
)
```

The case journal is a separate persisted component: restore the authoritative `WorldEventLedger` first, then restore with `InvestigationCaseLedger.from_json(payload, events)`. `build_criminal_file(case_id)` derives charges only from collected roots and freezes their confidence at collection time, so later NPC memory decay cannot erase evidence already secured. No existing world-event or NPC snapshot schema is changed.


## C++ world-save integration

The portable C++ world model now carries the same durable case projection: incident ID, attributed actor, investigator, identified suspect, open/closed state, opening and closure ticks, closure reason, collected evidence provenance, and an ordered immutable journal. World snapshot schema 14 persists this projection after the information ledger. Schemas 5–12 remain readable and restore with an empty case collection. Schema 13 remains readable: its journal entry IDs are deterministically reconstructed from case ID, transition kind, tick, subject, and evidence root; evidence-collection confidence is recovered from the corresponding durable evidence record. Schema 14 persists stable entry IDs and per-transition confidence directly.

The C++ persistence boundary rejects duplicate case IDs, duplicate evidence roots, invalid confidence values, missing provenance, inconsistent closure state, non-monotonic journal ticks, and cases detached from their source event. It also replays every journal transition during save and load and verifies that the resulting investigator, suspect, evidence set, closure state, closure tick, and closure reason exactly reproduce the persisted case projection. Stable transition IDs are checked against their canonical transition payload, preventing a well-formed but forged journal from being paired with a different projection. Native C++ lifecycle mutation APIs are implemented separately below. The binary snapshot is not the standalone JSON interchange format; a direct C++ JSON import/export bridge remains follow-on work.


### Native C++ lifecycle operations

`SimulationWorld` now exposes the same authoritative case transitions through `open_investigation_case`, `assign_investigator`, `collect_investigation_evidence`, `identify_investigation_suspect`, and `close_investigation_case`. The opening transition is bound to an existing criminal `OngoingEvent`. Initial assignment is self-assignment; subsequent reassignment is authorized only by the current investigator. Collection requires the assigned investigator and an actionable memory held by the submitting NPC. The memory may be a gossip relay: its current holder is recorded as the source holder, while its immutable root must still equal one of the incident's original witness roots (`event_id:witness_id`). The holder need not be the original witness. A root can be secured once only, regardless of how many recipients hold copies. Suspect identification requires at least one collected root and must identify the event's attributed actor. Closure requires the assigned investigator and a non-empty reason. Closed cases reject further mutation.

Every transition appends a monotonically sequenced journal record using caller-supplied simulation ticks. Each record carries a deterministic, replay-safe `entry_id` matching the Python ledger's ID convention and a confidence value (nonzero only for evidence collection). These fields are persisted by world snapshot schema 14; schema 13 migration reconstructs them deterministically. The tick is explicitly supplied by the simulation host; these operations do not independently advance world time.


`SimulationWorld::build_criminal_file_from_case(case_id)` converts only formally collected case evidence into a `CriminalFile`. It reconstructs immutable evidence memories from the collection-time confidence and original root IDs, rather than rereading mutable NPC memories. Later memory decay therefore cannot remove secured evidence, and gossip copies cannot create corroboration because duplicate roots are rejected at collection. The returned file is caller-owned; retain it for the full lifetime of any `Arrest` that references it.

## Canonical Python case-journal interchange format

The standalone case-ledger interchange document is UTF-8 JSON with exactly two top-level members: `schema_version` (integer `1`) and `entries` (an ordered array). Each entry has exactly these members:

- `entry_id`, `case_id`: non-empty stable strings; `entry_id` is idempotency identity.
- `tick`: non-negative integer simulation tick.
- `kind`: one of `opened`, `assigned`, `evidence_collected`, `suspect_identified`, `closed`.
- `actor_id`, `subject_id`, `root_evidence_id`, `reason`: strings; unused transition fields are serialized as empty strings.
- `confidence`: finite number in the inclusive range 0–1; unused transition fields are serialized as `0.0`.

The machine-readable JSON Schema is published at `schemas/investigation-case-journal.schema.json`. Canonical serialization sorts object keys and uses compact separators. Import rejects duplicate JSON keys, unknown or missing members, invalid scalar types, unsupported schema versions, duplicate transition IDs with conflicting content, non-monotonic per-case ticks, invalid ownership transitions, and evidence that is not rooted in an original incident witness. Consumers must restore the authoritative event ledger before replaying entries; journal replay never treats an event ID or evidence root supplied by the payload as authoritative.

This standalone Python interchange format is distinct from the C++ binary world-snapshot schema 14. Both implementations now represent the same stable transition IDs and collection-time confidence semantics, and C++ binary persistence retains them across save/load. A direct C++ JSON import/export bridge is still a separate integration task; it must validate this canonical schema and authoritative event ledger rather than treating binary snapshot bytes as JSON.
