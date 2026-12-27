"""Regression tests for the durable campaign-scoped command queue."""
import os, tempfile, time, unittest
from simreality import (
    SQLiteCommandQueue, Forbidden, IdempotencyConflict, LeaseLost, NotFound, RevisionConflict,
    SimulationClockDriver,
)

class RuntimeCommandQueueTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.temp.name, "runtime.sqlite3")
        self.queue = SQLiteCommandQueue(self.path)
        self.queue.create_campaign("campaign-a", "owner", {"tick": 0})
    def tearDown(self): self.temp.cleanup()
    def command(self, command_id="cmd-1", ticks=1):
        return {"commandId": command_id, "type": "advance", "ticks": ticks}
    def test_acceptance_is_durable_and_idempotent_across_instances(self):
        first = self.queue.enqueue("owner", "campaign-a", self.command())
        reopened = SQLiteCommandQueue(self.path)
        self.assertEqual(first, reopened.enqueue("owner", "campaign-a", self.command()))
        self.assertEqual(first.to_dict(), {"commandId":"cmd-1","accepted":True,"acceptedAtRevision":0})
        self.assertEqual(reopened.claim_next("worker").command["ticks"], 1)
    def test_reusing_id_with_changed_payload_conflicts(self):
        self.queue.enqueue("owner","campaign-a",self.command())
        with self.assertRaises(IdempotencyConflict): self.queue.enqueue("owner","campaign-a",self.command(ticks=2))
    def test_membership_and_command_permission_are_enforced(self):
        with self.assertRaises(NotFound): self.queue.enqueue("intruder","campaign-a",self.command())
        self.queue.set_member_permission("campaign-a","owner","reader",can_command=False)
        with self.assertRaises(Forbidden): self.queue.enqueue("reader","campaign-a",self.command())
    def test_non_owner_cannot_grant_membership(self):
        with self.assertRaises(Forbidden): self.queue.set_member_permission("campaign-a","reader","intruder",can_command=True)
    def test_completion_commits_snapshot_revision_and_result(self):
        self.queue.enqueue("owner","campaign-a",self.command()); lease=self.queue.claim_next("worker")
        self.queue.complete(lease,new_revision=1,snapshot={"tick":1},result={"advanced":1})
        self.assertEqual(self.queue.get_snapshot("owner","campaign-a"),(1,{"tick":1}))
        record=self.queue.get_command("owner","campaign-a","cmd-1")
        self.assertEqual(record.status,"completed"); self.assertEqual(record.result,{"advanced":1})
    def test_revision_conflict_rolls_back(self):
        self.queue.enqueue("owner","campaign-a",self.command()); lease=self.queue.claim_next("worker")
        with self.assertRaises(RevisionConflict): self.queue.complete(lease,new_revision=3,snapshot={"tick":3})
        self.assertEqual(self.queue.get_snapshot("owner","campaign-a"),(0,{"tick":0}))
        self.assertEqual(self.queue.get_command("owner","campaign-a","cmd-1").status,"leased")
    def test_expired_lease_is_reclaimed_and_stale_worker_fenced(self):
        self.queue.enqueue("owner","campaign-a",self.command())
        base=time.time()
        old=self.queue.claim_next("worker-a",now=base,lease_seconds=5)
        current=self.queue.claim_next("worker-b",now=base+6,lease_seconds=30)
        self.assertEqual(current.attempt,2)
        with self.assertRaises(LeaseLost): self.queue.complete(old,new_revision=1,snapshot={"tick":1})
        self.queue.complete(current,new_revision=1,snapshot={"tick":1})
    def test_campaign_commands_are_serialized_without_blocking_other_campaigns(self):
        self.queue.create_campaign("campaign-b","owner",{"tick":0})
        self.queue.enqueue("owner","campaign-a",self.command("a-1"))
        self.queue.enqueue("owner","campaign-a",self.command("a-2"))
        self.queue.enqueue("owner","campaign-b",self.command("b-1"))
        first=self.queue.claim_next("worker-a")
        self.assertEqual(first.command_id,"a-1")
        second=self.queue.claim_next("worker-b")
        self.assertEqual(second.command_id,"b-1")
        self.queue.complete(second,new_revision=1,snapshot={"tick":1})
        self.assertEqual(self.queue.claim_next("worker-c"),None)  # campaign A is still leased
        self.queue.complete(first,new_revision=1,snapshot={"tick":1})
        third=self.queue.claim_next("worker-c")
        self.assertEqual(third.command_id,"a-2")
    def test_expired_lease_cannot_commit_even_before_reclaim(self):
        self.queue.enqueue("owner","campaign-a",self.command())
        lease=self.queue.claim_next("worker",now=time.time()-10,lease_seconds=1)
        with self.assertRaises(LeaseLost): self.queue.complete(lease,new_revision=1,snapshot={"tick":1})
        with self.assertRaises(LeaseLost): self.queue.fail(lease,{"code":"LATE"},retryable=True)

    def test_live_lease_can_be_renewed_but_expired_lease_cannot(self):
        self.queue.enqueue("owner", "campaign-a", self.command("renew-1"))
        # Keep a generous initial lease so a loaded CI runner cannot expire it
        # before the renewal call is scheduled.
        lease = self.queue.claim_next("renew-worker", lease_seconds=1.0)
        expires_at = self.queue.renew_lease(lease, lease_seconds=0.5)
        self.assertGreater(expires_at, time.time() + 0.4)
        time.sleep(0.06)
        self.queue.complete(lease, new_revision=1, snapshot={"tick": 1})

    def test_expired_lease_cannot_be_renewed(self):
        self.queue.enqueue("owner", "campaign-a", self.command("expired-renew"))
        lease = self.queue.claim_next("renew-worker", now=time.time() - 10, lease_seconds=1)
        with self.assertRaises(LeaseLost):
            self.queue.renew_lease(lease, lease_seconds=10)

    def test_retryable_failure_requeues(self):
        self.queue.enqueue("owner","campaign-a",self.command()); first=self.queue.claim_next("worker")
        self.queue.fail(first,{"code":"TEMPORARY"},retryable=True)
        second=self.queue.claim_next("worker-2")
        self.assertEqual(second.command_id,first.command_id); self.assertEqual(second.attempt,2)
    def test_terminal_failure_stays_failed(self):
        self.queue.enqueue("owner","campaign-a",self.command()); lease=self.queue.claim_next("worker")
        self.queue.fail(lease,{"code":"INVALID_STATE"},retryable=False)
        self.assertIsNone(self.queue.claim_next("worker-2"))
        self.assertEqual(self.queue.get_command("owner","campaign-a","cmd-1").status,"failed")

    def test_autonomous_tick_enqueue_is_atomic_and_only_when_campaign_is_idle(self):
        first = self.queue.enqueue_if_idle("owner", "campaign-a", self.command("clock-1"))
        self.assertEqual(first.command_id, "clock-1")
        self.assertIsNone(self.queue.enqueue_if_idle("owner", "campaign-a", self.command("clock-1")))
        self.assertIsNone(self.queue.enqueue_if_idle("owner", "campaign-a", self.command("clock-2")))
        lease = self.queue.claim_next("clock-worker")
        self.queue.complete(lease, new_revision=1, snapshot={"tick": 1})
        next_ack = self.queue.enqueue_if_idle("owner", "campaign-a", self.command("clock-3"))
        self.assertEqual(next_ack.command_id, "clock-3")

    def test_autonomous_tick_enqueue_rejects_multi_tick_payloads(self):
        with self.assertRaisesRegex(ValueError, "exactly one tick"):
            self.queue.enqueue_if_idle("owner", "campaign-a", self.command("clock-many", ticks=24))

    def test_clock_driver_schedules_only_running_campaigns_and_never_builds_backlog(self):
        snapshot = {
            "schemaVersion": 1, "campaignId": "clock-campaign", "revision": 0,
            "capturedAt": "2026-12-18T00:00:00Z",
            "clock": {"tick": 0, "day": 0, "minuteOfDay": 0,
                      "ticksPerDay": 1440, "speedMultiplier": 2.0},
            "runState": "running",
            "population": {"total": 0, "active": 0, "archived": 0},
            "districts": [], "recentEvents": [],
        }
        self.queue.create_campaign("clock-campaign", "owner", snapshot)
        driver = SimulationClockDriver(
            self.queue, "owner", "clock-campaign",
            base_tick_seconds=1.0, command_id_factory=lambda: "auto-tick-1",
        )
        self.assertTrue(driver.poll_once())
        driver._next_due = 0.0  # Force a due poll to exercise the atomic pending-command guard.
        self.assertFalse(driver.poll_once())
        self.assertEqual(
            self.queue.get_command("owner", "clock-campaign", "auto-tick-1").status,
            "queued",
        )

    def test_clock_driver_does_not_schedule_paused_campaigns(self):
        snapshot = {
            "schemaVersion": 1, "campaignId": "paused-campaign", "revision": 0,
            "capturedAt": "2026-12-18T00:00:00Z",
            "clock": {"tick": 0, "day": 0, "minuteOfDay": 0,
                      "ticksPerDay": 1440, "speedMultiplier": 1.0},
            "runState": "paused",
            "population": {"total": 0, "active": 0, "archived": 0},
            "districts": [], "recentEvents": [],
        }
        self.queue.create_campaign("paused-campaign", "owner", snapshot)
        driver = SimulationClockDriver(
            self.queue, "owner", "paused-campaign",
            command_id_factory=lambda: "should-not-exist",
        )
        self.assertFalse(driver.poll_once())
        with self.assertRaises(NotFound):
            self.queue.get_command("owner", "paused-campaign", "should-not-exist")

    def test_command_union_rejects_unknown_fields_and_unsafe_values(self):
        invalid=[
            {"commandId":"x","type":"pause","extra":True},
            {"commandId":"x","type":[]},
            {"commandId":"x","type":"advance","ticks":True},
            {"commandId":"x","type":"advance","ticks":0},
            {"commandId":"x","type":"set_speed","multiplier":float("nan")},
            {"commandId":"x","type":"inspect_entity","entityId":" "},
        ]
        for command in invalid:
            with self.subTest(command=command), self.assertRaises(ValueError):
                self.queue.enqueue("owner","campaign-a",command)

if __name__ == "__main__": unittest.main()
