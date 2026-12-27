"""HTTP transport and authoritative command-worker regression tests."""
import io
import json
import os
import tempfile
import threading
import time
import unittest

from simreality import (
    CommandExecution, CommandExecutionError, RuntimeSession,
    SimulationCommandWorker, SimulationHttpApplication,
    SQLiteCommandQueue,
)

class HttpRuntimeTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.queue = SQLiteCommandQueue(os.path.join(self.temp.name, "runtime.sqlite3"))
        self.campaign_id = "campaign-a"
        self.snapshot = {
            "schemaVersion": 1, "campaignId": self.campaign_id, "revision": 0,
            "capturedAt": "2026-12-17T00:00:00Z",
            "clock": {"tick": 0, "day": 0, "minuteOfDay": 0, "ticksPerDay": 1440},
            "runState": "paused",
            "population": {"total": 0, "active": 0, "archived": 0},
            "districts": [], "recentEvents": [],
        }
        self.queue.create_campaign(self.campaign_id, "account-a", self.snapshot)
        self.app = SimulationHttpApplication(
            self.queue, lambda environ: RuntimeSession("account-a", self.campaign_id)
            if environ.get("HTTP_COOKIE") == "session=valid" else None,
            allowed_origins={"https://game.example"},
            stream_poll_seconds=0.01, stream_heartbeat_seconds=1,
        )
        self.status = None
        self.headers = None

    def tearDown(self):
        self.temp.cleanup()

    def request(self, path, method="GET", body=None, headers=None):
        payload = b"" if body is None else json.dumps(body).encode()
        environ = {
            "REQUEST_METHOD": method, "PATH_INFO": path, "QUERY_STRING": "",
            "CONTENT_LENGTH": str(len(payload)), "CONTENT_TYPE": "application/json",
            "wsgi.input": io.BytesIO(payload), "HTTP_COOKIE": "session=valid",
        }
        for key, value in (headers or {}).items():
            environ[key] = value
        def start_response(status, response_headers):
            self.status, self.headers = status, dict(response_headers)
        result = self.app(environ, start_response)
        return result, environ

    def test_snapshot_is_campaign_scoped_and_cache_disabled(self):
        result, _ = self.request("/v1/world/snapshot")
        self.assertEqual(self.status, "200 OK")
        self.assertEqual(json.loads(b"".join(result))["campaignId"], self.campaign_id)
        self.assertEqual(self.headers["Cache-Control"], "no-store")
        result, _ = self.request("/v1/world/snapshot", headers={"HTTP_ORIGIN":"https://game.example"})
        self.assertEqual(self.headers["Access-Control-Allow-Origin"], "https://game.example")
        self.assertEqual(self.headers["Access-Control-Allow-Credentials"], "true")

    def test_unauthenticated_request_is_rejected(self):
        environ = {"REQUEST_METHOD": "GET", "PATH_INFO": "/v1/world/snapshot"}
        def start_response(status, headers):
            self.status = status
        body = self.app(environ, start_response)
        self.assertEqual(self.status, "401 Unauthorized")
        self.assertEqual(json.loads(b"".join(body))["error"]["code"], "UNAUTHENTICATED")

    def test_command_requires_matching_idempotency_key_and_allowed_origin(self):
        command = {"commandId": "cmd-1", "type": "advance", "ticks": 1}
        result, _ = self.request("/v1/world/commands", "POST", command, {
            "HTTP_ORIGIN": "https://game.example", "HTTP_IDEMPOTENCY_KEY": "wrong",
        })
        self.assertEqual(self.status, "400 Bad Request")
        result, _ = self.request("/v1/world/commands", "POST", command, {
            "HTTP_ORIGIN": "https://game.example", "HTTP_IDEMPOTENCY_KEY": "cmd-1",
        })
        self.assertEqual(self.status, "202 Accepted")
        self.assertEqual(json.loads(b"".join(result))["commandId"], "cmd-1")
        result, _ = self.request("/v1/world/commands", "POST", command, {
            "HTTP_ORIGIN": "https://evil.example", "HTTP_IDEMPOTENCY_KEY": "cmd-1",
        })
        self.assertEqual(self.status, "403 Forbidden")

    def test_command_rejects_non_json_content_type(self):
        command = {"commandId":"cmd-type","type":"pause"}
        result, _ = self.request("/v1/world/commands", "POST", command, {
            "HTTP_ORIGIN":"https://game.example", "HTTP_IDEMPOTENCY_KEY":"cmd-type",
            "CONTENT_TYPE":"text/plain",
        })
        self.assertEqual(self.status, "415 Unsupported Media Type")

    def test_command_conflict_is_http_409(self):
        headers = {"HTTP_ORIGIN": "https://game.example", "HTTP_IDEMPOTENCY_KEY": "cmd-1"}
        self.request("/v1/world/commands", "POST", {"commandId":"cmd-1","type":"advance","ticks":1}, headers)
        result, _ = self.request("/v1/world/commands", "POST", {"commandId":"cmd-1","type":"advance","ticks":2}, headers)
        self.assertEqual(self.status, "409 Conflict")
        self.assertEqual(json.loads(b"".join(result))["error"]["code"], "COMMAND_CONFLICT")

    def test_sse_emits_revision_and_snapshot_then_closes_cleanly(self):
        result, _ = self.request("/v1/world/stream")
        self.assertEqual(self.status, "200 OK")
        self.assertEqual(self.headers["Content-Type"], "text/event-stream; charset=utf-8")
        stream = iter(result)
        first = next(stream).decode()
        self.assertIn("id: 0", first)
        self.assertIn('"campaignId":"campaign-a"', first)
        stream.close()

    def test_sse_publishes_only_a_new_committed_revision(self):
        result, _ = self.request("/v1/world/stream")
        stream = iter(result)
        self.assertIn("id: 0", next(stream).decode())
        self.queue.enqueue("account-a", self.campaign_id, {"commandId":"stream-1","type":"advance","ticks":1})
        worker = SimulationCommandWorker(
            self.queue, "worker-stream",
            lambda campaign_id, revision, snapshot, command: CommandExecution(
                dict(snapshot, revision=revision + 1,
                     clock=dict(snapshot["clock"], tick=snapshot["clock"]["tick"] + 1)),
                {"advancedTicks":1},
            ),
        )
        self.assertTrue(worker.process_one())
        event = next(stream).decode()
        self.assertIn("id: 1", event)
        self.assertIn('"tick":1', event)
        stream.close()

    def test_sse_resumes_after_last_event_id(self):
        result, _ = self.request("/v1/world/stream", headers={"HTTP_LAST_EVENT_ID":"0"})
        self.assertEqual(self.status, "200 OK")
        stream = iter(result)
        # The stream emits a heartbeat rather than replaying an already-seen revision.
        chunk = next(stream)
        self.assertEqual(chunk, b": keep-alive\n\n")
        stream.close()

    def test_preflight_is_exact_origin_and_credentialed(self):
        result, _ = self.request("/v1/world/commands", "OPTIONS", headers={"HTTP_ORIGIN":"https://game.example"})
        self.assertEqual(self.status, "204 No Content")
        self.assertEqual(self.headers["Access-Control-Allow-Origin"], "https://game.example")
        self.assertEqual(self.headers["Access-Control-Allow-Credentials"], "true")

    def test_worker_commits_one_authoritative_revision(self):
        self.queue.enqueue("account-a", self.campaign_id, {"commandId":"advance-1","type":"advance","ticks":1})
        def execute(campaign_id, revision, snapshot, command):
            updated = dict(snapshot)
            updated["revision"] = revision + 1
            updated["clock"] = dict(snapshot["clock"], tick=snapshot["clock"]["tick"] + command["ticks"])
            return CommandExecution(updated, {"advancedTicks":command["ticks"]})
        worker = SimulationCommandWorker(self.queue, "worker-a", execute)
        self.assertTrue(worker.process_one())
        revision, snapshot = self.queue.get_snapshot("account-a", self.campaign_id)
        self.assertEqual(revision, 1)
        self.assertEqual(snapshot["clock"]["tick"], 1)
        self.assertEqual(self.queue.get_command("account-a", self.campaign_id, "advance-1").status, "completed")


    def test_worker_renews_lease_during_long_simulation_execution(self):
        self.queue.enqueue(
            "account-a", self.campaign_id,
            {"commandId": "long-tick", "type": "pause"},
        )

        lease_seconds = 0.5
        renewal_observed = threading.Event()
        original_renew = self.queue.renew_lease

        def observe_renewal(lease, *, lease_seconds=30.0):
            expiry = original_renew(lease, lease_seconds=lease_seconds)
            renewal_observed.set()
            return expiry

        self.queue.renew_lease = observe_renewal

        def slow_execute(campaign_id, revision, snapshot, command):
            time.sleep(1.5)
            updated = dict(snapshot, revision=revision + 1)
            return CommandExecution(updated, {"completed": True})

        worker = SimulationCommandWorker(
            self.queue, "slow-worker", slow_execute, lease_seconds=lease_seconds,
        )
        started = time.monotonic()
        thread = threading.Thread(target=worker.process_one)
        thread.start()

        # Observe an actual successful renewal, then wait beyond the original
        # lease deadline while the engine is deliberately still executing.
        self.assertTrue(renewal_observed.wait(timeout=1.0))
        remaining = lease_seconds + 0.05 - (time.monotonic() - started)
        if remaining > 0:
            time.sleep(remaining)

        self.assertIsNone(self.queue.claim_next("competing-worker"))
        thread.join(timeout=2)
        self.assertFalse(thread.is_alive())
        record = self.queue.get_command("account-a", self.campaign_id, "long-tick")
        self.assertEqual(record.status, "completed")
        self.assertEqual(self.queue.get_snapshot("account-a", self.campaign_id)[0], 1)

    def test_worker_terminally_rejects_malformed_engine_snapshot(self):
        self.queue.enqueue("account-a", self.campaign_id, {"commandId":"bad-1","type":"pause"})
        worker = SimulationCommandWorker(
            self.queue, "worker-a",
            lambda *args: CommandExecution({"campaignId":"other","revision":1}, {}),
        )
        worker.process_one()
        record = self.queue.get_command("account-a", self.campaign_id, "bad-1")
        self.assertEqual(record.status, "failed")
        self.assertEqual(record.error["code"], "CAMPAIGN_MISMATCH")
        self.assertEqual(self.queue.get_snapshot("account-a", self.campaign_id)[0], 0)

    def test_retryable_engine_failure_requeues_until_attempt_limit(self):
        self.queue.enqueue("account-a", self.campaign_id, {"commandId":"retry-1","type":"pause"})
        worker = SimulationCommandWorker(
            self.queue, "worker-a",
            lambda *args: (_ for _ in ()).throw(CommandExecutionError("BUSY","temporarily unavailable",retryable=True)),
            max_attempts=2,
        )
        worker.process_one()
        self.assertEqual(self.queue.get_command("account-a", self.campaign_id, "retry-1").status, "queued")
        worker.process_one()
        record = self.queue.get_command("account-a", self.campaign_id, "retry-1")
        self.assertEqual(record.status, "failed")
        self.assertEqual(record.attempt, 2)

if __name__ == "__main__":
    unittest.main()
