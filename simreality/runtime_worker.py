"""Leased command worker adapter for an authoritative simulation engine.

The engine is injected and must perform the actual domain transaction. This
module owns queue leasing, retry classification, revision checks and durable
commit; it deliberately does not fabricate simulation behavior.
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
import threading
import time
import uuid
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
        heartbeat_stop = threading.Event()
        heartbeat_lost = threading.Event()
        heartbeat_interval = max(0.001, self.lease_seconds / 3.0)

        def renew_while_running() -> None:
            while not heartbeat_stop.wait(heartbeat_interval):
                try:
                    self.queue.renew_lease(lease, lease_seconds=self.lease_seconds)
                except Exception:
                    # A worker that cannot prove continued lease ownership must
                    # not publish a command result. A later claimant is fenced
                    # by the queue token and the domain transaction journal.
                    heartbeat_lost.set()
                    return

        heartbeat = threading.Thread(
            target=renew_while_running,
            name=f"lease-heartbeat-{lease.command_id}",
            daemon=True,
        )
        heartbeat.start()

        def stop_heartbeat() -> None:
            heartbeat_stop.set()
            heartbeat.join()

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
            stop_heartbeat()
            if heartbeat_lost.is_set():
                raise LeaseLost("command lease renewal failed while the engine was executing")
            self.queue.complete(
                lease,
                new_revision=new_revision,
                snapshot=execution.snapshot,
                result=execution.result,
            )
        except LeaseLost:
            # Another worker reclaimed an expired lease, or renewal could not
            # prove ownership. A stale worker must never publish an outcome.
            return
        except CommandExecutionError as exc:
            stop_heartbeat()
            if heartbeat_lost.is_set():
                return
            retryable = exc.retryable and lease.attempt < self.max_attempts
            try:
                self.queue.fail(lease, {"code": exc.code, "message": str(exc)}, retryable=retryable)
            except LeaseLost:
                return
        except Exception as exc:
            stop_heartbeat()
            if heartbeat_lost.is_set():
                return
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
        finally:
            stop_heartbeat()

    def run(self, stop_event: threading.Event, *, idle_poll_seconds: float = 0.25) -> None:
        if not isinstance(stop_event, threading.Event):
            raise TypeError("stop_event must be a threading.Event")
        if not 0.01 <= idle_poll_seconds <= 10:
            raise ValueError("idle_poll_seconds must be in [0.01, 10]")
        while not stop_event.is_set():
            if not self.process_one():
                stop_event.wait(idle_poll_seconds)


@dataclass(frozen=True)
class PopulationTickInputs:
    """Validated inputs supplied by the authoritative world driver for one tick."""

    minute_of_day: int
    kwargs: Mapping[str, object]

    def __post_init__(self) -> None:
        if isinstance(self.minute_of_day, bool) or not isinstance(self.minute_of_day, int) or not 0 <= self.minute_of_day < 1440:
            raise ValueError("minute_of_day must be an integer in [0, 1439]")
        if not isinstance(self.kwargs, Mapping):
            raise TypeError("tick kwargs must be a mapping")
        if "outcome_samples" not in self.kwargs:
            raise ValueError("tick inputs must include outcome_samples")


class PopulationLoopCommandExecutor:
    """Bind accepted runtime commands to the repository's real population tick loop.

    World facts, routine outcomes, travel budgets and other exogenous inputs are
    supplied by the authoritative driver. The executor owns command semantics,
    clock advancement and snapshot revision assembly; PopulationExecutionLoop
    owns the atomic simulation tick itself.
    """

    def __init__(
        self,
        population_loop,
        roster_provider: Callable[[], Mapping[str, object]],
        tick_input_provider: Callable[[int, int, Mapping[str, object]], PopulationTickInputs],
        snapshot_factory: Callable[..., Mapping[str, object]],
        *,
        entity_inspector: Callable[[str, Mapping[str, object]], Mapping[str, object]] | None = None,
    ) -> None:
        from .population_execution import PopulationExecutionLoop
        if not isinstance(population_loop, PopulationExecutionLoop):
            raise TypeError("population_loop must be a PopulationExecutionLoop")
        for name, callback in (
            ("roster_provider", roster_provider),
            ("tick_input_provider", tick_input_provider),
            ("snapshot_factory", snapshot_factory),
        ):
            if not callable(callback):
                raise TypeError(f"{name} must be callable")
        if entity_inspector is not None and not callable(entity_inspector):
            raise TypeError("entity_inspector must be callable or None")
        if population_loop.transaction_coordinator is None:
            raise ValueError("production population command execution requires a durable whole-tick transaction coordinator")
        initial_roster = roster_provider()
        from .model import NPC
        if not isinstance(initial_roster, Mapping) or any(
            not isinstance(npc_id, str) or not isinstance(npc, NPC) or npc.entity_id != npc_id
            for npc_id, npc in initial_roster.items()
        ):
            raise TypeError("roster_provider must return a stable mapping of NPC IDs to matching NPC instances")
        # Checkpoint participants capture the roster mapping and NPC objects by
        # reference. Rebinding that mapping would silently exclude live state from
        # rollback and recovery, so roster membership must be updated in place.
        self._roster = initial_roster
        self._npc_refs = dict(initial_roster)
        # Recover committed participant checkpoints and abort any interrupted PREPARED
        # tick before this executor is allowed to accept work.
        population_loop.transaction_coordinator.recover()
        self.population_loop = population_loop
        self.roster_provider = roster_provider
        self.tick_input_provider = tick_input_provider
        self.snapshot_factory = snapshot_factory
        self.entity_inspector = entity_inspector

    @staticmethod
    def _clock(snapshot: Mapping[str, object]) -> tuple[int, int, int]:
        clock = snapshot.get("clock")
        if not isinstance(clock, Mapping):
            raise CommandExecutionError("INVALID_CLOCK", "Campaign snapshot is missing its clock.")
        tick, day, minute = clock.get("tick"), clock.get("day"), clock.get("minuteOfDay")
        ticks_per_day = clock.get("ticksPerDay")
        values = (tick, day, minute, ticks_per_day)
        if any(isinstance(value, bool) or not isinstance(value, int) for value in values):
            raise CommandExecutionError("INVALID_CLOCK", "Campaign clock fields must be integers.")
        if tick < 0 or day < 0 or not 0 <= minute < 1440 or ticks_per_day < 1:
            raise CommandExecutionError("INVALID_CLOCK", "Campaign clock fields are outside their valid ranges.")
        return tick, day, minute, ticks_per_day

    def _snapshot(
        self,
        campaign_id: str,
        revision: int,
        previous: Mapping[str, object],
        roster: Mapping[str, object],
        tick: int,
        ticks_per_day: int,
        run_state: str,
        speed_multiplier: float,
        tick_result: object | None,
        minute_of_day: int | None = None,
    ) -> Mapping[str, object]:
        minute = int((tick % ticks_per_day) * 1440 / ticks_per_day) if minute_of_day is None else minute_of_day
        value = self.snapshot_factory(
            campaign_id=campaign_id,
            revision=revision + 1,
            previous_snapshot=previous,
            roster=roster,
            tick=tick,
            day=tick // ticks_per_day,
            minute_of_day=minute,
            ticks_per_day=ticks_per_day,
            run_state=run_state,
            speed_multiplier=speed_multiplier,
            tick_result=tick_result,
        )
        if not isinstance(value, Mapping):
            raise CommandExecutionError("INVALID_SNAPSHOT", "Snapshot factory must return a mapping.")
        snapshot = dict(value)
        if snapshot.get("schemaVersion") != 1:
            raise CommandExecutionError("INVALID_SNAPSHOT", "Snapshot factory must publish schema version 1.")
        if snapshot.get("campaignId") != campaign_id:
            raise CommandExecutionError("CAMPAIGN_MISMATCH", "Snapshot factory returned another campaign.")
        if snapshot.get("revision") != revision + 1:
            raise CommandExecutionError("REVISION_MISMATCH", "Snapshot factory must publish the next revision.")
        captured_at = snapshot.get("capturedAt")
        if not isinstance(captured_at, str) or not captured_at.strip():
            raise CommandExecutionError("INVALID_SNAPSHOT", "Snapshot factory must publish capturedAt.")
        try:
            parsed_capture = datetime.fromisoformat(captured_at.replace("Z", "+00:00"))
        except ValueError as exc:
            raise CommandExecutionError("INVALID_SNAPSHOT", "Snapshot capturedAt must be an ISO-8601 timestamp.") from exc
        if parsed_capture.tzinfo is None:
            raise CommandExecutionError("INVALID_SNAPSHOT", "Snapshot capturedAt must include a timezone.")
        clock = snapshot.get("clock")
        if not isinstance(clock, Mapping):
            raise CommandExecutionError("CLOCK_MISMATCH", "Snapshot factory did not publish a clock.")
        expected_clock = {
            "tick": tick,
            "day": tick // ticks_per_day,
            "minuteOfDay": minute,
            "ticksPerDay": ticks_per_day,
        }
        if any(clock.get(key) != value for key, value in expected_clock.items()):
            raise CommandExecutionError("CLOCK_MISMATCH", "Snapshot factory did not publish the authoritative clock.")
        published_speed = clock.get("speedMultiplier", 1.0)
        if (isinstance(published_speed, bool) or not isinstance(published_speed, (int, float))
                or float(published_speed) != speed_multiplier):
            raise CommandExecutionError("SPEED_MISMATCH", "Snapshot factory did not publish the authoritative speed multiplier.")
        if snapshot.get("runState") != run_state:
            raise CommandExecutionError("RUN_STATE_MISMATCH", "Snapshot factory did not publish the requested run state.")
        population = snapshot.get("population")
        if not isinstance(population, Mapping) or any(
            isinstance(population.get(key), bool) or not isinstance(population.get(key), int)
            or population.get(key) < 0 for key in ("total", "active", "archived")
        ):
            raise CommandExecutionError("INVALID_SNAPSHOT", "Snapshot population counters must be non-negative integers.")
        if not isinstance(snapshot.get("districts"), list) or not isinstance(snapshot.get("recentEvents"), list):
            raise CommandExecutionError("INVALID_SNAPSHOT", "Snapshot districts and recentEvents must be arrays.")
        return snapshot

    def __call__(
        self,
        campaign_id: str,
        current_revision: int,
        current_snapshot: Mapping[str, object],
        command: Mapping[str, object],
    ) -> CommandExecution:
        if current_snapshot.get("campaignId") != campaign_id:
            raise CommandExecutionError("CAMPAIGN_MISMATCH", "Loaded snapshot belongs to another campaign.")
        tick, _day, _minute, ticks_per_day = self._clock(current_snapshot)
        clock = current_snapshot.get("clock")
        if not isinstance(clock, Mapping):
            raise CommandExecutionError("INVALID_CLOCK", "Campaign snapshot is missing its clock.")
        speed = clock.get("speedMultiplier", 1.0)
        if isinstance(speed, bool) or not isinstance(speed, (int, float)) or not 0.25 <= speed <= 64:
            raise CommandExecutionError("INVALID_SPEED", "Campaign speed multiplier is invalid.")
        run_state = current_snapshot.get("runState")
        if run_state not in {"stopped", "paused", "running", "faulted"}:
            raise CommandExecutionError("INVALID_RUN_STATE", "Campaign run state is invalid.")
        roster = self.roster_provider()
        kind = command.get("type")
        transition = None
        if kind == "advance":
            from .npc_lifecycle import NPCRosterTransition
            candidate = command.get("roster_transition")
            if candidate is not None and not isinstance(candidate, NPCRosterTransition):
                raise CommandExecutionError("INVALID_ROSTER_TRANSITION", "Advance command roster_transition must be an NPCRosterTransition.")
            transition = candidate
        if roster is not self._roster:
            raise CommandExecutionError(
                "ROSTER_REBOUND",
                "The population roster mapping is checkpoint-bound and cannot be replaced.",
            )
        current_ids = tuple(sorted(roster))
        expected_pre = transition.expected_active_ids if transition is not None else current_ids
        expected_post = tuple(sorted((set(expected_pre) - {item.entity_id for item in transition.retirements}) | {item.state.entity_id for item in transition.births})) if transition is not None else current_ids
        if (set(roster) not in (set(expected_pre), set(expected_post)) if transition is not None else set(roster) != set(self._npc_refs)) or any(
            roster[npc_id] is not npc for npc_id, npc in self._npc_refs.items() if npc_id in roster
        ):
            raise CommandExecutionError(
                "ROSTER_MEMBERSHIP_CHANGED",
                "NPC membership and object identity are fixed for this checkpoint epoch; reconfigure participants before changing the roster.",
            )
        result: dict[str, object] = {"commandId": command.get("commandId"), "type": kind}

        if kind == "pause":
            run_state = "paused"
            tick_result = None
        elif kind == "resume":
            if run_state == "faulted":
                raise CommandExecutionError("CAMPAIGN_FAULTED", "A faulted campaign must be recovered before it can resume.")
            run_state = "running"
            tick_result = None
        elif kind == "set_speed":
            speed = float(command["multiplier"])
            tick_result = None
            result["speedMultiplier"] = speed
        elif kind == "inspect_entity":
            if self.entity_inspector is None:
                raise CommandExecutionError("INSPECTION_UNAVAILABLE", "No authoritative entity inspector is configured.")
            entity_id = command["entityId"]
            inspection = self.entity_inspector(entity_id, roster)
            if not isinstance(inspection, Mapping):
                raise CommandExecutionError("INVALID_INSPECTION", "Entity inspector must return a mapping.")
            result["entity"] = dict(inspection)
            tick_result = None
        elif kind == "advance":
            if command["ticks"] != 1:
                raise CommandExecutionError(
                    "ATOMIC_BATCH_UNAVAILABLE",
                    "This population binding commits one durable population tick per command; submit one-tick commands until batch journaling is available.",
                )
            if run_state in {"stopped", "faulted"}:
                raise CommandExecutionError("CAMPAIGN_NOT_ADVANCEABLE", "Stopped or faulted campaigns cannot advance.")
            next_tick = tick + 1
            inputs = self.tick_input_provider(next_tick, int((next_tick % ticks_per_day) * 1440 / ticks_per_day), command)
            if not isinstance(inputs, PopulationTickInputs):
                raise CommandExecutionError("INVALID_TICK_INPUTS", "Tick input provider returned an invalid input envelope.")
            expected_minute = int((next_tick % ticks_per_day) * 1440 / ticks_per_day)
            if inputs.minute_of_day != expected_minute:
                raise CommandExecutionError("CLOCK_INPUT_MISMATCH", "World-driver minute does not match the authoritative campaign clock.")
            tick_kwargs = dict(inputs.kwargs)
            supplied_transition = tick_kwargs.pop("roster_transition", transition)
            if transition is not None and supplied_transition != transition:
                raise CommandExecutionError("ROSTER_TRANSITION_MISMATCH", "Tick inputs and command supplied different roster transitions.")
            if transition is not None:
                tick_kwargs["roster_transition"] = transition
            tick_result = self.population_loop.run_tick(
                next_tick, inputs.minute_of_day, roster, **tick_kwargs,
            )
            self._npc_refs = dict(roster)
            tick = next_tick
            result["advancedTicks"] = 1
            result["tick"] = tick
        else:
            raise CommandExecutionError("UNSUPPORTED_COMMAND", "Population runtime does not support this command.")

        snapshot = self._snapshot(
            campaign_id, current_revision, current_snapshot, roster, tick,
            ticks_per_day, str(run_state), float(speed), tick_result,
            minute_of_day=None if kind == "advance" else _minute,
        )
        if kind == "inspect_entity":
            result["entityId"] = command["entityId"]
        return CommandExecution(snapshot, result)


class SimulationClockDriver:
    """Enqueue paced autonomous one-tick commands while a campaign is running.

    The driver never mutates simulation state. It observes the committed campaign
    snapshot and atomically schedules a tick only when no player or worker command
    is already queued or leased for that campaign.
    """

    def __init__(
        self,
        queue: SQLiteCommandQueue,
        account_id: str,
        campaign_id: str,
        *,
        base_tick_seconds: float = 1.0,
        poll_seconds: float = 0.1,
        command_id_factory: Callable[[], str] | None = None,
    ) -> None:
        if not isinstance(queue, SQLiteCommandQueue):
            raise TypeError("queue must be a SQLiteCommandQueue")
        if not isinstance(account_id, str) or not account_id.strip():
            raise ValueError("account_id must be a non-empty string")
        if not isinstance(campaign_id, str) or not campaign_id.strip():
            raise ValueError("campaign_id must be a non-empty string")
        if (isinstance(base_tick_seconds, bool) or not isinstance(base_tick_seconds, (int, float))
                or not 0.01 <= base_tick_seconds <= 3600):
            raise ValueError("base_tick_seconds must be in [0.01, 3600]")
        if (isinstance(poll_seconds, bool) or not isinstance(poll_seconds, (int, float))
                or not 0.01 <= poll_seconds <= 10):
            raise ValueError("poll_seconds must be in [0.01, 10]")
        if command_id_factory is not None and not callable(command_id_factory):
            raise TypeError("command_id_factory must be callable or None")
        self.queue = queue
        self.account_id = account_id
        self.campaign_id = campaign_id
        self.base_tick_seconds = float(base_tick_seconds)
        self.poll_seconds = float(poll_seconds)
        self.command_id_factory = command_id_factory or (lambda: uuid.uuid4().hex)
        self._next_due = 0.0
        self._last_speed: float | None = None

    def poll_once(self) -> bool:
        """Schedule at most one due tick; return True only when one was enqueued."""
        _revision, snapshot = self.queue.get_snapshot(self.account_id, self.campaign_id)
        if snapshot.get("runState") != "running":
            self._next_due = time.monotonic() + self.poll_seconds
            self._last_speed = None
            return False
        clock = snapshot.get("clock")
        if not isinstance(clock, Mapping):
            raise CommandExecutionError("INVALID_CLOCK", "Campaign snapshot is missing its clock.")
        speed = clock.get("speedMultiplier", 1.0)
        if (isinstance(speed, bool) or not isinstance(speed, (int, float))
                or not 0.25 <= speed <= 64):
            raise CommandExecutionError("INVALID_SPEED", "Campaign speed multiplier is invalid.")
        now = time.monotonic()
        normalized_speed = float(speed)
        if self._last_speed is not None and normalized_speed != self._last_speed:
            self._next_due = now + self.base_tick_seconds / normalized_speed
        self._last_speed = normalized_speed
        if now < self._next_due:
            return False
        command_id = self.command_id_factory()
        if not isinstance(command_id, str) or not command_id.strip():
            raise ValueError("command_id_factory must return non-empty text")
        acknowledgement = self.queue.enqueue_if_idle(
            self.account_id,
            self.campaign_id,
            {"commandId": command_id, "type": "advance", "ticks": 1},
        )
        if acknowledgement is None:
            return False
        self._next_due = now + self.base_tick_seconds / normalized_speed
        return True

    def run(self, stop_event: threading.Event) -> None:
        if not isinstance(stop_event, threading.Event):
            raise TypeError("stop_event must be a threading.Event")
        while not stop_event.is_set():
            if not self.poll_once():
                stop_event.wait(self.poll_seconds)
