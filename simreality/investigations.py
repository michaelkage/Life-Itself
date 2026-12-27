"""Append-only, incident-scoped police case lifecycle and deterministic replay."""
from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
import json
import math

from .model import ActionTag, Description, NPCMemory
from .justice import CriminalFile, file_from_memories
from .world_events import WorldEventLedger


CRIMINAL_ACTIONS = frozenset({
    ActionTag.CRIME_THEFT,
    ActionTag.CRIME_ASSAULT,
    ActionTag.CRIME_ARMED_ASSAULT,
    ActionTag.CRIME_VANDALISM,
})


class InvestigationEventKind(str, Enum):
    OPENED = "opened"
    ASSIGNED = "assigned"
    EVIDENCE_COLLECTED = "evidence_collected"
    SUSPECT_IDENTIFIED = "suspect_identified"
    CLOSED = "closed"


class InvestigationStatus(str, Enum):
    OPEN = "open"
    CLOSED = "closed"


@dataclass(frozen=True)
class InvestigationJournalEntry:
    """One immutable case transition; entry IDs make commands replay-safe."""

    entry_id: str
    case_id: str
    tick: int
    kind: InvestigationEventKind
    actor_id: str = ""
    subject_id: str = ""
    root_evidence_id: str = ""
    confidence: float = 0.0
    reason: str = ""

    def __post_init__(self) -> None:
        for name in ("entry_id", "case_id"):
            value = getattr(self, name)
            if not isinstance(value, str) or not value.strip():
                raise ValueError(f"{name} must be a non-empty string")
        if isinstance(self.tick, bool) or not isinstance(self.tick, int) or self.tick < 0:
            raise ValueError("tick must be a non-negative integer")
        if not isinstance(self.kind, InvestigationEventKind):
            raise ValueError("kind must be an InvestigationEventKind")
        if not isinstance(self.confidence, (int, float)) or isinstance(self.confidence, bool):
            raise ValueError("confidence must be finite and in [0, 1]")
        if not math.isfinite(self.confidence) or not 0.0 <= self.confidence <= 1.0:
            raise ValueError("confidence must be finite and in [0, 1]")
        for name in ("actor_id", "subject_id", "root_evidence_id", "reason"):
            if not isinstance(getattr(self, name), str):
                raise ValueError(f"{name} must be a string")


@dataclass(frozen=True)
class InvestigationEvidence:
    root_evidence_id: str
    source_entity_id: str
    collected_by_id: str
    collected_tick: int
    confidence: float


@dataclass(frozen=True)
class InvestigationCase:
    case_id: str
    event_id: str
    opened_tick: int
    status: InvestigationStatus
    investigator_id: str
    suspect_id: str
    evidence: tuple[InvestigationEvidence, ...]
    closed_tick: int | None
    closure_reason: str


class InvestigationCaseLedger:
    """Authoritative case projection over an append-only transition journal.

    A case is keyed by the immutable world-event ID. Evidence is counted by its
    original witness root, never by the number of gossip recipients holding a copy.
    """

    SCHEMA_VERSION = 1

    def __init__(
        self,
        events: WorldEventLedger,
        entries: tuple[InvestigationJournalEntry, ...] = (),
    ) -> None:
        if not isinstance(events, WorldEventLedger):
            raise TypeError("events must be a WorldEventLedger")
        self.events = events
        self._entries: list[InvestigationJournalEntry] = []
        self._entry_ids: dict[str, InvestigationJournalEntry] = {}
        self._cases: dict[str, InvestigationCase] = {}
        for entry in entries:
            self.append(entry)

    @staticmethod
    def _event_action(event) -> ActionTag:
        raw = dict(event.attributes).get("action_tag")
        try:
            action = ActionTag(raw)
        except (TypeError, ValueError):
            raise ValueError("world event has no supported criminal action") from None
        if action not in CRIMINAL_ACTIONS:
            raise ValueError("world event is not a criminal offence")
        return action

    def _replace_case(self, case: InvestigationCase) -> None:
        self._cases[case.case_id] = case

    def append(self, entry: InvestigationJournalEntry) -> InvestigationJournalEntry:
        if not isinstance(entry, InvestigationJournalEntry):
            raise TypeError("entry must be an InvestigationJournalEntry")
        existing = self._entry_ids.get(entry.entry_id)
        if existing is not None:
            if existing != entry:
                raise ValueError("investigation entry ID reused with different content")
            return existing

        case = self._cases.get(entry.case_id)
        if case is not None:
            last_tick = next(
                item.tick for item in reversed(self._entries)
                if item.case_id == entry.case_id
            )
            if entry.tick < last_tick:
                raise ValueError("case journal ticks must be monotonic")

        if entry.kind is InvestigationEventKind.OPENED:
            if case is not None:
                raise ValueError("case is already open or has been closed")
            event = self.events.get(entry.case_id)
            self._event_action(event)
            event_actor_id(event)
            if entry.tick < event.tick:
                raise ValueError("case cannot open before its world event")
            if (entry.actor_id or entry.subject_id or entry.root_evidence_id
                    or entry.reason or entry.confidence != 0.0):
                raise ValueError("case-open entries cannot carry transition payloads")
            case = InvestigationCase(
                case_id=entry.case_id, event_id=event.event_id, opened_tick=entry.tick,
                status=InvestigationStatus.OPEN, investigator_id="", suspect_id="",
                evidence=(), closed_tick=None, closure_reason="",
            )
        else:
            if case is None:
                raise ValueError("case must be opened before transitions are recorded")
            if case.status is not InvestigationStatus.OPEN:
                raise ValueError("closed cases cannot be changed")
            event = self.events.get(case.event_id)
            if entry.kind is InvestigationEventKind.ASSIGNED:
                if not entry.actor_id.strip() or not entry.subject_id.strip():
                    raise ValueError("assignment requires non-empty assigning officer and investigator IDs")
                if entry.root_evidence_id or entry.reason or entry.confidence != 0.0:
                    raise ValueError("assignment entries cannot carry evidence or closure payloads")
                if not case.investigator_id and entry.actor_id != entry.subject_id:
                    raise PermissionError("initial assignment must be self-assignment")
                if case.investigator_id and entry.actor_id != case.investigator_id:
                    raise PermissionError("only the current investigator can reassign a case")
                case = InvestigationCase(
                    **{**case.__dict__, "investigator_id": entry.subject_id}
                )
            elif entry.kind is InvestigationEventKind.EVIDENCE_COLLECTED:
                if not case.investigator_id or entry.actor_id != case.investigator_id:
                    raise PermissionError("only the assigned investigator can collect evidence")
                if not entry.subject_id.strip() or not entry.root_evidence_id.strip():
                    raise ValueError("evidence collection requires a non-empty source and root ID")
                if entry.reason:
                    raise ValueError("evidence entries cannot carry a closure reason")
                allowed_roots = {f"{event.event_id}:{witness_id}" for witness_id in event.witnesses}
                if entry.root_evidence_id not in allowed_roots:
                    raise ValueError("evidence root does not originate from an incident witness")
                if any(item.root_evidence_id == entry.root_evidence_id for item in case.evidence):
                    raise ValueError("evidence root has already been collected")
                evidence = InvestigationEvidence(
                    root_evidence_id=entry.root_evidence_id,
                    source_entity_id=entry.subject_id,
                    collected_by_id=entry.actor_id,
                    collected_tick=entry.tick,
                    confidence=float(entry.confidence),
                )
                case = InvestigationCase(
                    **{**case.__dict__, "evidence": case.evidence + (evidence,)}
                )
            elif entry.kind is InvestigationEventKind.SUSPECT_IDENTIFIED:
                if not entry.actor_id.strip():
                    raise ValueError("suspect identification requires an investigator ID")
                if entry.root_evidence_id or entry.reason or entry.confidence != 0.0:
                    raise ValueError("suspect entries cannot carry evidence or closure payloads")
                if not case.investigator_id or entry.actor_id != case.investigator_id:
                    raise PermissionError("only the assigned investigator can identify a suspect")
                if not case.evidence:
                    raise ValueError("suspect identification requires collected evidence")
                if not entry.subject_id.strip() or entry.subject_id != event_actor_id(event):
                    raise ValueError("suspect does not match the incident evidence subject")
                case = InvestigationCase(
                    **{**case.__dict__, "suspect_id": entry.subject_id}
                )
            elif entry.kind is InvestigationEventKind.CLOSED:
                if not entry.actor_id.strip():
                    raise ValueError("case closure requires an investigator ID")
                if entry.subject_id or entry.root_evidence_id or entry.confidence != 0.0:
                    raise ValueError("closure entries cannot carry assignment or evidence payloads")
                if not case.investigator_id or entry.actor_id != case.investigator_id:
                    raise PermissionError("only the assigned investigator can close a case")
                if not entry.reason.strip():
                    raise ValueError("case closure requires a reason")
                case = InvestigationCase(
                    **{**case.__dict__, "status": InvestigationStatus.CLOSED,
                       "closed_tick": entry.tick, "closure_reason": entry.reason}
                )
            else:
                raise ValueError("unsupported investigation transition")

        self._entries.append(entry)
        self._entry_ids[entry.entry_id] = entry
        self._replace_case(case)
        return entry

    def open_case(self, event_id: str, opened_tick: int) -> InvestigationCase:
        entry = InvestigationJournalEntry(
            entry_id=f"case:{event_id}:opened", case_id=event_id,
            tick=opened_tick, kind=InvestigationEventKind.OPENED,
        )
        self.append(entry)
        return self.get_case(event_id)

    def assign_investigator(
        self, case_id: str, investigator_id: str, tick: int,
        *, assigned_by_id: str = "",
    ) -> InvestigationCase:
        if not investigator_id.strip():
            raise ValueError("investigator_id must be non-empty")
        case = self.get_case(case_id)
        actor_id = assigned_by_id or case.investigator_id or investigator_id
        entry = InvestigationJournalEntry(
            entry_id=f"case:{case_id}:assign:{tick}:{investigator_id}",
            case_id=case_id, tick=tick, kind=InvestigationEventKind.ASSIGNED,
            actor_id=actor_id, subject_id=investigator_id,
        )
        self.append(entry)
        return self.get_case(case_id)

    def collect_evidence(
        self, case_id: str, memory: NPCMemory, collected_tick: int,
        *, collected_by_id: str, ticks_per_hour: float = 1.0,
    ) -> InvestigationCase:
        if not isinstance(memory, NPCMemory):
            raise TypeError("memory must be an NPCMemory")
        if isinstance(ticks_per_hour, bool) or not isinstance(ticks_per_hour, (int, float)):
            raise ValueError("ticks_per_hour must be positive and finite")
        if not math.isfinite(ticks_per_hour) or ticks_per_hour <= 0.0:
            raise ValueError("ticks_per_hour must be positive and finite")
        case = self.get_case(case_id)
        event = self.events.get(case.event_id)
        action = self._event_action(event)
        expected_hour = event.tick / float(ticks_per_hour)
        if (memory.target_entity_id != event_actor_id(event)
                or memory.action_tag is not action
                or not math.isclose(memory.timestamp_hour, expected_hour, rel_tol=0.0, abs_tol=1e-9)
                or not memory.is_actionable):
            raise ValueError("memory is not actionable evidence for this incident")
        allowed_roots = {f"{event.event_id}:{witness_id}" for witness_id in event.witnesses}
        if memory.root_evidence_id not in allowed_roots:
            raise ValueError("memory does not preserve an original incident evidence root")
        entry = InvestigationJournalEntry(
            entry_id=f"case:{case_id}:evidence:{memory.root_evidence_id}",
            case_id=case_id, tick=collected_tick,
            kind=InvestigationEventKind.EVIDENCE_COLLECTED,
            actor_id=collected_by_id, subject_id=memory.witness_id,
            root_evidence_id=memory.root_evidence_id, confidence=memory.retention,
        )
        self.append(entry)
        return self.get_case(case_id)

    def identify_suspect(self, case_id: str, suspect_id: str, tick: int, *, identified_by_id: str) -> InvestigationCase:
        entry = InvestigationJournalEntry(
            entry_id=f"case:{case_id}:suspect:{tick}:{suspect_id}",
            case_id=case_id, tick=tick, kind=InvestigationEventKind.SUSPECT_IDENTIFIED,
            actor_id=identified_by_id, subject_id=suspect_id,
        )
        self.append(entry)
        return self.get_case(case_id)

    def close_case(self, case_id: str, tick: int, reason: str, *, closed_by_id: str) -> InvestigationCase:
        entry = InvestigationJournalEntry(
            entry_id=f"case:{case_id}:closed:{tick}", case_id=case_id, tick=tick,
            kind=InvestigationEventKind.CLOSED, actor_id=closed_by_id, reason=reason,
        )
        self.append(entry)
        return self.get_case(case_id)

    def build_criminal_file(self, case_id: str) -> CriminalFile:
        """Build charges only from evidence formally collected into this case.

        Collection records freeze confidence at collection time. Later NPC memory
        decay cannot silently erase evidence already secured by police. One
        collected root yields one witness; duplicate gossip holders never
        manufacture corroboration.
        """
        case = self.get_case(case_id)
        event = self.events.get(case.event_id)
        actor_id = event_actor_id(event)
        action = self._event_action(event)
        memories = [
            NPCMemory(
                witness_id=item.source_entity_id,
                target_entity_id=actor_id,
                initial_impact=item.confidence,
                retention=item.confidence,
                timestamp_hour=0.0,
                action_tag=action,
                description=Description(),
                root_evidence_id=item.root_evidence_id,
            )
            for item in case.evidence
        ]
        return file_from_memories(actor_id, memories)

    def get_case(self, case_id: str) -> InvestigationCase:
        try:
            return self._cases[case_id]
        except KeyError:
            raise KeyError(case_id) from None

    def cases(self) -> tuple[InvestigationCase, ...]:
        return tuple(self._cases[key] for key in sorted(self._cases))

    def snapshot(self) -> tuple[InvestigationJournalEntry, ...]:
        return tuple(self._entries)

    def to_json(self) -> str:
        return json.dumps({
            "schema_version": self.SCHEMA_VERSION,
            "entries": [{
                "entry_id": item.entry_id, "case_id": item.case_id, "tick": item.tick,
                "kind": item.kind.value, "actor_id": item.actor_id,
                "subject_id": item.subject_id, "root_evidence_id": item.root_evidence_id,
                "confidence": item.confidence, "reason": item.reason,
            } for item in self._entries],
        }, sort_keys=True, separators=(",", ":"), allow_nan=False)

    @classmethod
    def from_json(cls, payload: str, events: WorldEventLedger) -> "InvestigationCaseLedger":
        try:
            def reject_duplicate_keys(pairs):
                result = {}
                for key, value in pairs:
                    if key in result:
                        raise ValueError(f"duplicate JSON object key: {key}")
                    result[key] = value
                return result

            raw = json.loads(payload, object_pairs_hook=reject_duplicate_keys)
            if (not isinstance(raw, dict)
                    or set(raw) != {"schema_version", "entries"}
                    or isinstance(raw.get("schema_version"), bool)
                    or not isinstance(raw.get("schema_version"), int)
                    or raw.get("schema_version") != cls.SCHEMA_VERSION):
                raise ValueError("unsupported investigation case schema version")
            if not isinstance(raw.get("entries"), list):
                raise ValueError("investigation entries must be a list")
            entry_fields = {
                "entry_id", "case_id", "tick", "kind", "actor_id",
                "subject_id", "root_evidence_id", "confidence", "reason",
            }
            entries_list = []
            for item in raw["entries"]:
                if not isinstance(item, dict) or set(item) != entry_fields:
                    raise ValueError("investigation journal entry has an invalid shape")
                entries_list.append(InvestigationJournalEntry(
                    entry_id=item["entry_id"], case_id=item["case_id"], tick=item["tick"],
                    kind=InvestigationEventKind(item["kind"]), actor_id=item["actor_id"],
                    subject_id=item["subject_id"], root_evidence_id=item["root_evidence_id"],
                    confidence=item["confidence"], reason=item["reason"],
                ))
            entries = tuple(entries_list)
            return cls(events, entries)
        except ValueError:
            raise
        except (TypeError, KeyError, json.JSONDecodeError) as exc:
            raise ValueError("invalid investigation case snapshot") from exc


def event_actor_id(event) -> str:
    actor_id = dict(event.attributes).get("target_entity_id")
    if not isinstance(actor_id, str) or not actor_id.strip():
        raise ValueError("world event has no attributable actor")
    return actor_id
