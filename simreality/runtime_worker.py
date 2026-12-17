"""Leased command worker adapter for an authoritative simulation engine.

The engine is injected and must perform the actual domain transaction. This
module owns queue leasing, retry classification, revision checks and durable
commit; it deliberately does not fabricate simulation behavior.
"""
from __future__ import annotations

from dataclasses import dataclass
import threading
import time
from typing import Callable, Mapping, Protocol

from .runtime_command_queue import (
    LeasedCommand, LeaseLost, SQLiteCommandQueue,
)

@dataclass(frozen=True)
class CommandExecution:
    snapshot: Mapping[str, object]
    result: Mapping[str, object]

    def __post_init__(self) -> None:
        if not isinstance(self.snapshot, Mapping) or not isinstance(self.result, Mapping):
            raise TypeError("execution snapshot and result must be mappings")

class CommandExecutionError(Exception):
    def __init__(self, code: str, message: str, *, retryable: bool = False):
        if not isinstance(code, str) or not code.strip() or not isinstance(message, str) or not message.strip():
            raise ValueError("execution error requires a code and message")
        if not isinstance(retryable, bool):
            raise ValueError("retryable must be a boolean")
        super().__init__(message)
        self.code = code
        self.retryable = retryable

class SimulationCommandExecutor(Protocol):
    def __call__(
        self,
        campaign_id: str,
        current_revision: int,
        current_snapshot: Mapping[str, object],
        command: Mapping[str, object],
    ) -> CommandExecution: ...

class SimulationCommandWorker:
    def __init__(
        self,
        queue: SQLiteCommandQueue,
        worker_id: str,
        executor: SimulationCommandExecutor,
        *,
        lease_seconds: float = 30.0,
        max_attempts: int = 5,
    ) -> None:
        if not isinstance(queue, SQLiteCommandQueue):
            raise TypeError("queue must be a SQLiteCommandQueue")
        if not isinstance(worker_id, str) or not worker_id.strip():
            raise ValueError("worker_id must be a non-empty string")
        if not callable(executor):
            raise TypeError("executor must be callable")
        if isinstance(max_attempts, bool) or not isinstance(max_attempts, int) or max_attempts < 1:
            raise ValueError("max_attempts must be a positive integer")
        if isinstance(lease_seconds, bool) or not isinstance(lease_seconds, (int, float)) or lease_seconds <= 0:
            raise ValueError("lease_seconds must be positive")
        self.queue = queue
        self.worker_id = worker_id
        self.executor = executor
        self.lease_seconds = float(lease_seconds)
        self.max_attempts = max_attempts

    def process_one(self) -> bool:
        lease = self.queue.claim_next(self.worker_id, lease_seconds=self.lease_seconds)
        if lease is None:
            return False
        self._execute_lease(lease)
        return True

    def _execute_lease(self, lease: LeasedCommand) -> None:
        try:
            revision, snapshot = self.queue.get_snapshot(lease.account_id, lease.campaign_id)
            if revision < lease.accepted_at_revision:
                raise CommandExecutionError("REVISION_REGRESSION", "Campaign revision precedes command acceptance.")
            execution = self.executor(lease.campaign_id, revision, snapshot, lease.command)
            if not isinstance(execution, CommandExecution):
                raise CommandExecutionError("INVALID_ENGINE_RESULT", "Simulation executor returned an invalid result.")
            new_revision = revision + 1
            if execution.snapshot.get("campaignId") != lease.campaign_id:
                raise CommandExecutionError("CAMPAIGN_MISMATCH", "Engine snapshot belongs to another campaign.")
            if execution.snapshot.get("revision") != new_revision:
                raise CommandExecutionError("REVISION_MISMATCH", "Engine snapshot revision must increment exactly once.")
            self.queue.complete(
                lease,
                new_revision=new_revision,
                snapshot=execution.snapshot,
                result=execution.result,
            )
        except LeaseLost:
            # Another worker reclaimed an expired lease. A stale worker must never
            # overwrite the newer worker's outcome.
            return
        except CommandExecutionError as exc:
            retryable = exc.retryable and lease.attempt < self.max_attempts
            try:
                self.queue.fail(lease, {"code": exc.code, "message": str(exc)}, retryable=retryable)
            except LeaseLost:
                return
        except Exception as exc:
            # Unknown engine failures are terminal by default: blind retries can
            # repeat external side effects that the worker cannot prove reversible.
            try:
                self.queue.fail(
                    lease,
                    {"code": "ENGINE_FAILURE", "message": str(exc)[:500]},
                    retryable=False,
                )
            except LeaseLost:
                return

    def run(self, stop_event: threading.Event, *, idle_poll_seconds: float = 0.25) -> None:
        if not isinstance(stop_event, threading.Event):
            raise TypeError("stop_event must be a threading.Event")
        if not 0.01 <= idle_poll_seconds <= 10:
            raise ValueError("idle_poll_seconds must be in [0.01, 10]")
        while not stop_event.is_set():
            if not self.process_one():
                stop_event.wait(idle_poll_seconds)
