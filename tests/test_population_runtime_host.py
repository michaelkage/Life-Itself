"""Concrete population-loop runtime command binding tests."""
import tempfile
import unittest
from pathlib import Path

from simreality import (
    CommandExecutionError,
    PopulationLoopCommandExecutor,
    PopulationTickInputs,
    PopulationExecutionLoop,
    PopulationTickTransactionCoordinator,
    TransactionParticipant,
)
from simreality.model import NPC
from simreality.npc_lifecycle import NPCBirth, NPCRetirement, NPCRosterTransition
from simreality.npc_save_state import NPCStateSnapshot
from simreality.routine_execution import RoutineExecutionLedger
from simreality.routines import RoutineBook
from simreality.simulation_tick import SimulationTickCoordinator
from simreality.social_beliefs import SocialBeliefSystem
from simreality.social_conversations import SocialConversationAdapter
from simreality.social_trust import SocialTrustLedger
from simreality.world_event_memory import WorldEventMemoryAdapter
from simreality.world_events import WorldEventLedger


class PopulationLoopCommandExecutorTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.events = WorldEventLedger()
        trust = SocialTrustLedger()
        conversations = SocialConversationAdapter(trust, SocialBeliefSystem(trust))
        coordinator = SimulationTickCoordinator(
            self.events, WorldEventMemoryAdapter(self.events), conversations,
        )
        participants = tuple(
            TransactionParticipant(name, lambda: "{}", lambda _payload: None)
            for name in (
                "npcs", "world_events", "event_memory", "social_conversations",
                "social_beliefs", "social_trust", "routine_book", "routine_executions",
            )
        )
        transaction = PopulationTickTransactionCoordinator(
            Path(self.temp.name) / "population-transactions.json", participants,
        )
        self.loop = PopulationExecutionLoop(
            coordinator, RoutineBook(), RoutineExecutionLedger(),
            transaction_coordinator=transaction,
        )
        self.roster = {"npc-a": NPC("npc-a")}
        self.inputs = []

        def tick_inputs(tick, minute, command):
            self.inputs.append((tick, minute, command["commandId"]))
            return PopulationTickInputs(minute, {"outcome_samples": {}})

        def snapshot_factory(**values):
            previous = values["previous_snapshot"]
            return {
                "schemaVersion": 1,
                "campaignId": values["campaign_id"],
                "revision": values["revision"],
                "capturedAt": "2026-12-18T00:00:00Z",
                "clock": {
                    "tick": values["tick"],
                    "day": values["day"],
                    "minuteOfDay": values["minute_of_day"],
                    "ticksPerDay": values["ticks_per_day"],
                    "speedMultiplier": values["speed_multiplier"],
                },
                "runState": values["run_state"],
                "population": {
                    "total": len(values["roster"]), "active": len(values["roster"]),
                    "archived": 0,
                },
                "districts": previous["districts"],
                "recentEvents": previous["recentEvents"],
            }

        self.executor = PopulationLoopCommandExecutor(
            self.loop, lambda: self.roster, tick_inputs, snapshot_factory,
            entity_inspector=lambda entity_id, roster: {
                "id": entity_id, "exists": entity_id in roster,
            },
        )
        self.snapshot = {
            "schemaVersion": 1, "campaignId": "campaign-a", "revision": 4,
            "capturedAt": "2026-12-18T00:00:00Z",
            "clock": {"tick": 0, "day": 0, "minuteOfDay": 0, "ticksPerDay": 1440},
            "runState": "paused",
            "population": {"total": 1, "active": 1, "archived": 0},
            "districts": [], "recentEvents": [],
        }

    def tearDown(self):
        self.temp.cleanup()

    def execute(self, command):
        return self.executor("campaign-a", 4, self.snapshot, command)

    def test_advance_runs_the_real_population_loop_and_builds_authoritative_snapshot(self):
        execution = self.execute({"commandId": "step-1", "type": "advance", "ticks": 1})
        self.assertEqual(execution.snapshot["revision"], 5)
        self.assertEqual(execution.snapshot["clock"]["tick"], 1)
        self.assertEqual(execution.snapshot["runState"], "paused")
        self.assertEqual(execution.result["advancedTicks"], 1)
        self.assertEqual(self.inputs, [(1, 1, "step-1")])
        self.assertEqual(self.loop._results[1].processed_npc_ids, ("npc-a",))

    def test_authoritative_tick_inputs_apply_roster_transition_and_replay_without_reapplying(self):
        transition = NPCRosterTransition(
            births=(NPCBirth(NPCStateSnapshot.capture(NPC("npc-b"))),),
            retirements=(NPCRetirement("npc-a"),),
            expected_active_ids=("npc-a",),
        )

        def lifecycle_inputs(tick, minute, command):
            self.inputs.append((tick, minute, command["commandId"]))
            return PopulationTickInputs(
                minute,
                {"outcome_samples": {}, "roster_transition": transition},
            )

        self.executor.tick_input_provider = lifecycle_inputs
        first = self.execute({"commandId": "lifecycle-1", "type": "advance", "ticks": 1})
        self.assertEqual(set(self.roster), {"npc-b"})
        self.assertEqual(first.snapshot["population"]["total"], 1)

        # Simulate queue redelivery after the population journal committed but
        # before the command queue could publish its snapshot revision.
        replay = self.execute({"commandId": "lifecycle-1", "type": "advance", "ticks": 1})
        self.assertEqual(set(self.roster), {"npc-b"})
        self.assertEqual(replay.snapshot["population"]["total"], 1)
        self.assertEqual(len(self.inputs), 2)
        self.assertEqual(len(self.loop.transaction_coordinator.journal_snapshot()), 1)

    def test_batch_advance_is_rejected_before_mutating_simulation(self):
        with self.assertRaisesRegex(CommandExecutionError, "one durable population tick"):
            self.execute({"commandId": "step-many", "type": "advance", "ticks": 24})
        self.assertEqual(self.inputs, [])
        self.assertEqual(self.loop._results, {})

    def test_pause_and_speed_commands_preserve_world_tick(self):
        paused = self.execute({"commandId": "pause-1", "type": "pause"})
        self.assertEqual(paused.snapshot["runState"], "paused")
        self.assertEqual(paused.snapshot["clock"]["tick"], 0)
        speed = self.execute({
            "commandId": "speed-1", "type": "set_speed", "multiplier": 2.0,
        })
        self.assertEqual(speed.snapshot["clock"]["speedMultiplier"], 2.0)
        self.assertEqual(speed.snapshot["clock"]["tick"], 0)

    def test_entity_inspection_is_explicit_and_read_only(self):
        execution = self.execute({
            "commandId": "inspect-1", "type": "inspect_entity", "entityId": "npc-a",
        })
        self.assertEqual(execution.result["entity"], {"id": "npc-a", "exists": True})
        self.assertEqual(execution.snapshot["clock"]["tick"], 0)



    def test_roster_mapping_cannot_be_rebound_away_from_checkpoint_participants(self):
        self.roster = {"npc-b": NPC("npc-b")}
        with self.assertRaisesRegex(CommandExecutionError, "cannot be replaced"):
            self.execute({"commandId": "pause-roster", "type": "pause"})
        self.assertEqual(self.loop._results, {})


    def test_roster_membership_is_fixed_for_the_checkpoint_epoch(self):
        self.roster["npc-b"] = NPC("npc-b")
        with self.assertRaisesRegex(CommandExecutionError, "membership and object identity are fixed"):
            self.execute({"commandId": "pause-membership", "type": "pause"})
        self.assertEqual(self.loop._results, {})

    def test_snapshot_factory_cannot_publish_a_divergent_clock(self):
        original = self.executor.snapshot_factory

        def divergent_snapshot(**values):
            snapshot = original(**values)
            snapshot["clock"] = dict(snapshot["clock"], tick=99)
            return snapshot

        self.executor.snapshot_factory = divergent_snapshot
        with self.assertRaisesRegex(CommandExecutionError, "authoritative clock"):
            self.execute({"commandId": "pause-bad-clock", "type": "pause"})

    def test_advance_rejects_stopped_and_faulted_campaigns(self):
        for state in ("stopped", "faulted"):
            snapshot = dict(self.snapshot, runState=state)
            with self.assertRaisesRegex(CommandExecutionError, "cannot advance"):
                self.executor("campaign-a", 4, snapshot, {
                    "commandId": f"advance-{state}", "type": "advance", "ticks": 1,
                })
        self.assertEqual(self.inputs, [])


if __name__ == "__main__":
    unittest.main()
