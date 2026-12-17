import json
from pathlib import Path
import unittest

from simreality import (
    ActionTag, Description, NPCMemory, WorldEventLedger,
    InvestigationCaseLedger, InvestigationEventKind, InvestigationStatus,
)


def make_events():
    ledger = WorldEventLedger()
    ledger.append(ledger.make_event(
        "theft-1", 10, "crime", participants=("player",),
        witnesses=("witness-a", "witness-b"),
        attributes={
            "action_tag": ActionTag.CRIME_THEFT.value,
            "target_entity_id": "player",
        },
    ))
    return ledger


def memory(witness_id="witness-a", root="theft-1:witness-a", target="player", hour=10.0):
    return NPCMemory(
        witness_id=witness_id, target_entity_id=target, initial_impact=1.0,
        retention=0.9, timestamp_hour=hour, action_tag=ActionTag.CRIME_THEFT,
        description=Description(),
        root_evidence_id=root,
    )


class TestInvestigationCaseLifecycle(unittest.TestCase):
    def setUp(self):
        self.events = make_events()
        self.ledger = InvestigationCaseLedger(self.events)
        self.ledger.open_case("theft-1", 10)

    def test_case_ownership_evidence_suspect_and_closure(self):
        case = self.ledger.assign_investigator("theft-1", "officer-7", 11)
        self.assertEqual(case.investigator_id, "officer-7")

        case = self.ledger.collect_evidence(
            "theft-1", memory(), 12, collected_by_id="officer-7",
        )
        self.assertEqual(len(case.evidence), 1)
        self.assertEqual(case.evidence[0].root_evidence_id, "theft-1:witness-a")
        case = self.ledger.collect_evidence(
            "theft-1",
            memory(witness_id="witness-b", root="theft-1:witness-b"),
            13, collected_by_id="officer-7",
        )
        criminal_file = self.ledger.build_criminal_file("theft-1")
        self.assertEqual(len(criminal_file.charges), 1)
        self.assertEqual(criminal_file.charges[0].evidence, "corroborated")

        case = self.ledger.identify_suspect(
            "theft-1", "player", 14, identified_by_id="officer-7",
        )
        self.assertEqual(case.suspect_id, "player")

        case = self.ledger.close_case(
            "theft-1", 15, "evidence referred for prosecution",
            closed_by_id="officer-7",
        )
        self.assertEqual(case.status, InvestigationStatus.CLOSED)
        self.assertEqual(case.closed_tick, 15)
        self.assertEqual(case.closure_reason, "evidence referred for prosecution")

    def test_collected_confidence_is_frozen_after_memory_decay(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        observed = memory()
        self.ledger.collect_evidence(
            "theft-1", observed, 12, collected_by_id="officer-7",
        )
        observed.retention = 0.1
        criminal_file = self.ledger.build_criminal_file("theft-1")
        self.assertEqual(len(criminal_file.provable_charges()), 1)


    def test_published_json_schema_applies_transition_rules_to_entries(self):
        schema_path = Path(__file__).resolve().parents[1] / "schemas" / "investigation-case-journal.schema.json"
        schema = json.loads(schema_path.read_text(encoding="utf-8"))
        self.assertNotIn("allOf", schema)
        entry_schema = schema["properties"]["entries"]["items"]
        self.assertFalse(entry_schema["additionalProperties"])
        self.assertEqual(len(entry_schema["allOf"]), 5)
        opened_rule = next(
            rule for rule in entry_schema["allOf"]
            if rule.get("if", {}).get("properties", {}).get("kind", {}).get("const") == "opened"
        )
        self.assertEqual(
            opened_rule["then"]["properties"]["confidence"]["const"], 0,
        )
        self.assertEqual(
            opened_rule["then"]["properties"]["actor_id"]["const"], "",
        )

    def test_json_rejects_boolean_schema_version(self):
        payload = self.ledger.to_json().replace('"schema_version":1', '"schema_version":true')
        with self.assertRaises(ValueError):
            InvestigationCaseLedger.from_json(payload, self.events)

    def test_json_rejects_duplicate_object_keys(self):
        payload = '{"schema_version":1,"schema_version":1,"entries":[]}'
        with self.assertRaises(ValueError):
            InvestigationCaseLedger.from_json(payload, self.events)

    def test_json_rejects_unknown_or_missing_fields(self):
        payload = self.ledger.to_json()
        with self.assertRaises(ValueError):
            InvestigationCaseLedger.from_json(
                payload.replace('{"entries":', '{"extra":1,"entries":', 1), self.events,
            )
        malformed = self.ledger.to_json().replace('"reason":""', '"unexpected":""')
        with self.assertRaises(ValueError):
            InvestigationCaseLedger.from_json(malformed, self.events)

    def test_journal_rejects_payload_fields_for_wrong_transition_kind(self):
        invalid_entries = (
            __import__("simreality").InvestigationJournalEntry(
                entry_id="open-with-confidence", case_id="theft-1", tick=10,
                kind=InvestigationEventKind.OPENED, confidence=0.5,
            ),
            __import__("simreality").InvestigationJournalEntry(
                entry_id="assignment-with-root", case_id="theft-1", tick=11,
                kind=InvestigationEventKind.ASSIGNED, actor_id="officer-7",
                subject_id="officer-7", root_evidence_id="theft-1:witness-a",
            ),
        )
        for entry in invalid_entries:
            with self.subTest(entry=entry.entry_id):
                with self.assertRaises(ValueError):
                    self.ledger.append(entry)

        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        invalid_evidence = __import__("simreality").InvestigationJournalEntry(
            entry_id="evidence-with-reason", case_id="theft-1", tick=12,
            kind=InvestigationEventKind.EVIDENCE_COLLECTED,
            actor_id="officer-7", subject_id="witness-a",
            root_evidence_id="theft-1:witness-a", confidence=0.8,
            reason="not an evidence field",
        )
        with self.assertRaises(ValueError):
            self.ledger.append(invalid_evidence)
        self.assertEqual(self.ledger.get_case("theft-1").evidence, ())

    def test_journal_rejects_blank_transition_identities(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        with self.assertRaises(ValueError):
            self.ledger.append(__import__("simreality").InvestigationJournalEntry(
                entry_id="blank-evidence-source", case_id="theft-1", tick=12,
                kind=InvestigationEventKind.EVIDENCE_COLLECTED,
                actor_id="officer-7", subject_id="   ",
                root_evidence_id="theft-1:witness-a", confidence=0.8,
            ))
        with self.assertRaises(ValueError):
            self.ledger.append(__import__("simreality").InvestigationJournalEntry(
                entry_id="blank-suspect-actor", case_id="theft-1", tick=12,
                kind=InvestigationEventKind.SUSPECT_IDENTIFIED,
                actor_id="   ", subject_id="player",
            ))
        self.assertEqual(self.ledger.get_case("theft-1").evidence, ())

    def test_initial_assignment_requires_self_assignment(self):
        with self.assertRaises(PermissionError):
            self.ledger.assign_investigator(
                "theft-1", "officer-7", 11, assigned_by_id="officer-8",
            )
        self.assertEqual(self.ledger.get_case("theft-1").investigator_id, "")
        case = self.ledger.assign_investigator(
            "theft-1", "officer-7", 11, assigned_by_id="officer-7",
        )
        self.assertEqual(case.investigator_id, "officer-7")

    def test_only_assigned_investigator_can_collect_or_close(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        with self.assertRaises(PermissionError):
            self.ledger.collect_evidence(
                "theft-1", memory(), 12, collected_by_id="officer-8",
            )
        with self.assertRaises(PermissionError):
            self.ledger.close_case(
                "theft-1", 12, "unauthorized", closed_by_id="officer-8",
            )

    def test_gossip_recipients_cannot_duplicate_one_evidence_root(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        self.ledger.collect_evidence(
            "theft-1", memory(), 12, collected_by_id="officer-7",
        )
        relay = memory(witness_id="recipient")
        with self.assertRaises(ValueError):
            self.ledger.collect_evidence(
                "theft-1", relay, 13, collected_by_id="officer-7",
            )
        self.assertEqual(len(self.ledger.get_case("theft-1").evidence), 1)

    def test_evidence_must_match_incident_actor_action_time_and_root(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        for candidate in (
            memory(target="someone-else"),
            memory(hour=11.0),
            memory(root="another-event:witness-a"),
            memory(root="theft-1:unlisted-witness"),
        ):
            with self.assertRaises(ValueError):
                self.ledger.collect_evidence(
                    "theft-1", candidate, 12, collected_by_id="officer-7",
                )

    def test_suspect_requires_evidence_and_must_match_event_subject(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        with self.assertRaises(ValueError):
            self.ledger.identify_suspect(
                "theft-1", "player", 12, identified_by_id="officer-7",
            )
        self.ledger.collect_evidence(
            "theft-1", memory(), 12, collected_by_id="officer-7",
        )
        with self.assertRaises(ValueError):
            self.ledger.identify_suspect(
                "theft-1", "someone-else", 13, identified_by_id="officer-7",
            )

    def test_closed_case_is_immutable(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        self.ledger.close_case("theft-1", 12, "unfounded", closed_by_id="officer-7")
        with self.assertRaises(ValueError):
            self.ledger.identify_suspect(
                "theft-1", "player", 13, identified_by_id="officer-7",
            )

    def test_case_journal_round_trips_and_replays_identically(self):
        self.ledger.assign_investigator("theft-1", "officer-7", 11)
        self.ledger.collect_evidence(
            "theft-1", memory(), 12, collected_by_id="officer-7",
        )
        self.ledger.identify_suspect(
            "theft-1", "player", 13, identified_by_id="officer-7",
        )
        self.ledger.close_case(
            "theft-1", 14, "referred for prosecution", closed_by_id="officer-7",
        )
        encoded = self.ledger.to_json()
        restored = InvestigationCaseLedger.from_json(encoded, self.events)
        self.assertEqual(restored.to_json(), encoded)
        self.assertEqual(restored.cases(), self.ledger.cases())
        self.assertEqual(
            [entry.kind for entry in restored.snapshot()],
            [InvestigationEventKind.OPENED, InvestigationEventKind.ASSIGNED,
             InvestigationEventKind.EVIDENCE_COLLECTED,
             InvestigationEventKind.SUSPECT_IDENTIFIED,
             InvestigationEventKind.CLOSED],
        )

    def test_opening_non_criminal_event_is_rejected(self):
        self.events.append(self.events.make_event(
            "ordinary", 10, "interaction", participants=("player",),
            attributes={
                "action_tag": ActionTag.INTERACTION_POLITE.value,
                "target_entity_id": "player",
            },
        ))
        with self.assertRaises(ValueError):
            self.ledger.open_case("ordinary", 10)


if __name__ == "__main__":
    unittest.main(verbosity=2)
