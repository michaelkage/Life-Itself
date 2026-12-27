"""Durable campaign-scoped command acceptance and worker leasing."""
from __future__ import annotations
from dataclasses import dataclass
from contextlib import contextmanager
import hashlib, json, math, os, sqlite3, time, uuid
from typing import Any, Mapping

class QueueError(Exception): pass
class NotFound(QueueError): pass
class Forbidden(QueueError): pass
class IdempotencyConflict(QueueError): pass
class LeaseLost(QueueError): pass
class RevisionConflict(QueueError): pass

@dataclass(frozen=True)
class CommandAcknowledgement:
    command_id: str
    accepted: bool
    accepted_at_revision: int
    def to_dict(self):
        return {"commandId": self.command_id, "accepted": self.accepted, "acceptedAtRevision": self.accepted_at_revision}

@dataclass(frozen=True)
class LeasedCommand:
    command_id: str
    account_id: str
    campaign_id: str
    command: Mapping[str, Any]
    lease_token: str
    attempt: int
    accepted_at_revision: int

@dataclass(frozen=True)
class CommandRecord:
    command_id: str
    campaign_id: str
    status: str
    accepted_at_revision: int
    attempt: int
    result: Mapping[str, Any] | None
    error: Mapping[str, Any] | None

def _json(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)

def _identifier(value, name):
    if not isinstance(value, str) or not value.strip() or len(value) > 200:
        raise ValueError(f"{name} must be a non-empty string of at most 200 characters")
    return value

def validate_command(command):
    if not isinstance(command, Mapping): raise ValueError("command must be an object")
    kind = command.get("type")
    if not isinstance(kind, str):
        raise ValueError("command type must be a string")
    expected = {
        "advance": {"commandId", "type", "ticks"},
        "pause": {"commandId", "type"},
        "resume": {"commandId", "type"},
        "set_speed": {"commandId", "type", "multiplier"},
        "inspect_entity": {"commandId", "type", "entityId"},
    }
    if kind not in expected: raise ValueError("unsupported command type")
    if set(command) != expected[kind]: raise ValueError("command fields do not match the selected command type")
    _identifier(command["commandId"], "commandId")
    if kind == "advance":
        value = command["ticks"]
        if isinstance(value, bool) or not isinstance(value, int) or not 1 <= value <= 1000:
            raise ValueError("ticks must be an integer in [1, 1000]")
    elif kind == "set_speed":
        value = command["multiplier"]
        if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or not 0.25 <= value <= 64:
            raise ValueError("multiplier must be finite and in [0.25, 64]")
    elif kind == "inspect_entity": _identifier(command["entityId"], "entityId")
    return dict(command)

class SQLiteCommandQueue:
    """SQLite queue with campaign authorization, idempotency and fenced worker leases."""
    def __init__(self, database_path, *, busy_timeout_ms=5000):
        if not isinstance(database_path, str) or not database_path.strip() or database_path == ":memory:": raise ValueError("database_path must be a durable file path; in-memory databases are not supported")
        if isinstance(busy_timeout_ms, bool) or not isinstance(busy_timeout_ms, int) or busy_timeout_ms < 0:
            raise ValueError("busy_timeout_ms must be a non-negative integer")
        self.database_path, self.busy_timeout_ms = database_path, busy_timeout_ms
        if database_path != ":memory:": os.makedirs(os.path.dirname(os.path.abspath(database_path)), exist_ok=True)
        self.initialize()

    def _connect(self):
        db = sqlite3.connect(self.database_path, timeout=self.busy_timeout_ms / 1000, isolation_level=None)
        db.row_factory = sqlite3.Row
        db.execute(f"PRAGMA busy_timeout = {self.busy_timeout_ms}")
        db.execute("PRAGMA foreign_keys = ON")
        return db

    @contextmanager
    def _connection(self):
        db = self._connect()
        try:
            yield db
        finally:
            db.close()

    def initialize(self):
        with self._connection() as db:
            db.execute("PRAGMA journal_mode = WAL")
            db.executescript("""
                CREATE TABLE IF NOT EXISTS runtime_campaigns (
                    campaign_id TEXT PRIMARY KEY, owner_id TEXT NOT NULL,
                    revision INTEGER NOT NULL CHECK(revision >= 0),
                    snapshot_json TEXT NOT NULL CHECK(json_valid(snapshot_json)), created_at REAL NOT NULL
                );
                CREATE TABLE IF NOT EXISTS runtime_campaign_members (
                    campaign_id TEXT NOT NULL REFERENCES runtime_campaigns(campaign_id) ON DELETE CASCADE,
                    account_id TEXT NOT NULL, can_command INTEGER NOT NULL CHECK(can_command IN (0,1)),
                    PRIMARY KEY(campaign_id, account_id)
                );
                CREATE TABLE IF NOT EXISTS runtime_commands (
                    sequence INTEGER PRIMARY KEY AUTOINCREMENT, command_id TEXT NOT NULL,
                    account_id TEXT NOT NULL, campaign_id TEXT NOT NULL REFERENCES runtime_campaigns(campaign_id) ON DELETE CASCADE,
                    payload_json TEXT NOT NULL CHECK(json_valid(payload_json)), payload_hash TEXT NOT NULL,
                    status TEXT NOT NULL CHECK(status IN ('queued','leased','completed','failed')),
                    accepted_at_revision INTEGER NOT NULL CHECK(accepted_at_revision >= 0),
                    attempt INTEGER NOT NULL DEFAULT 0 CHECK(attempt >= 0), lease_token TEXT, lease_expires_at REAL,
                    result_json TEXT CHECK(result_json IS NULL OR json_valid(result_json)),
                    error_json TEXT CHECK(error_json IS NULL OR json_valid(error_json)),
                    created_at REAL NOT NULL, updated_at REAL NOT NULL,
                    UNIQUE(campaign_id, account_id, command_id)
                );
                CREATE INDEX IF NOT EXISTS runtime_commands_ready ON runtime_commands(status, lease_expires_at, sequence);
                CREATE INDEX IF NOT EXISTS runtime_commands_campaign ON runtime_commands(campaign_id, sequence DESC);
            """)

    def create_campaign(self, campaign_id, owner_id, initial_snapshot, *, revision=0):
        _identifier(campaign_id, "campaign_id"); _identifier(owner_id, "owner_id")
        if isinstance(revision, bool) or not isinstance(revision, int) or revision < 0: raise ValueError("revision must be a non-negative integer")
        if not isinstance(initial_snapshot, Mapping): raise ValueError("initial_snapshot must be an object")
        snapshot_json, now = _json(dict(initial_snapshot)), time.time()
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                db.execute("INSERT INTO runtime_campaigns VALUES(?,?,?,?,?)", (campaign_id, owner_id, revision, snapshot_json, now))
                db.execute("INSERT INTO runtime_campaign_members VALUES(?,?,1)", (campaign_id, owner_id))
                db.commit()
            except BaseException: db.rollback(); raise

    def set_member_permission(self, campaign_id, owner_id, account_id, *, can_command):
        _identifier(campaign_id, "campaign_id"); _identifier(owner_id, "owner_id"); _identifier(account_id, "account_id")
        if not isinstance(can_command, bool): raise ValueError("can_command must be a boolean")
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                campaign = db.execute("SELECT owner_id FROM runtime_campaigns WHERE campaign_id=?", (campaign_id,)).fetchone()
                if campaign is None: raise NotFound("campaign not found")
                if campaign["owner_id"] != owner_id: raise Forbidden("only the campaign owner can change membership")
                db.execute("""INSERT INTO runtime_campaign_members VALUES(?,?,?)
                    ON CONFLICT(campaign_id,account_id) DO UPDATE SET can_command=excluded.can_command""",
                    (campaign_id, account_id, int(can_command)))
                db.commit()
            except BaseException: db.rollback(); raise

    def enqueue(self, account_id, campaign_id, command):
        _identifier(account_id, "account_id"); _identifier(campaign_id, "campaign_id")
        payload = validate_command(command); encoded = _json(payload)
        digest, now = hashlib.sha256(encoded.encode()).hexdigest(), time.time()
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                campaign = db.execute("""SELECT c.revision,m.can_command FROM runtime_campaigns c
                    JOIN runtime_campaign_members m ON m.campaign_id=c.campaign_id
                    WHERE c.campaign_id=? AND m.account_id=?""", (campaign_id, account_id)).fetchone()
                if campaign is None: raise NotFound("campaign not found")
                if not campaign["can_command"]: raise Forbidden("account is not allowed to issue campaign commands")
                existing = db.execute("""SELECT payload_hash,accepted_at_revision FROM runtime_commands
                    WHERE campaign_id=? AND account_id=? AND command_id=?""",
                    (campaign_id, account_id, payload["commandId"])).fetchone()
                if existing:
                    if existing["payload_hash"] != digest: raise IdempotencyConflict("command ID was already used with a different payload")
                    ack = CommandAcknowledgement(payload["commandId"], True, existing["accepted_at_revision"])
                else:
                    revision = campaign["revision"]
                    db.execute("""INSERT INTO runtime_commands(command_id,account_id,campaign_id,payload_json,payload_hash,
                        status,accepted_at_revision,created_at,updated_at) VALUES(?,?,?,?,?,'queued',?,?,?)""",
                        (payload["commandId"], account_id, campaign_id, encoded, digest, revision, now, now))
                    ack = CommandAcknowledgement(payload["commandId"], True, revision)
                db.commit()
                return ack
            except BaseException: db.rollback(); raise

    def enqueue_if_idle(self, account_id, campaign_id, command):
        """Atomically enqueue one autonomous tick only when the campaign queue is idle.

        This prevents multiple clock drivers from building an unbounded tick backlog
        and serializes autonomous ticks behind already accepted player commands.
        """
        _identifier(account_id, "account_id")
        _identifier(campaign_id, "campaign_id")
        payload = validate_command(command)
        if payload["type"] != "advance" or payload["ticks"] != 1:
            raise ValueError("autonomous clock commands must advance exactly one tick")
        encoded = _json(payload)
        digest, now = hashlib.sha256(encoded.encode()).hexdigest(), time.time()
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                campaign = db.execute("""SELECT c.revision,m.can_command FROM runtime_campaigns c
                    JOIN runtime_campaign_members m ON m.campaign_id=c.campaign_id
                    WHERE c.campaign_id=? AND m.account_id=?""",
                    (campaign_id, account_id)).fetchone()
                if campaign is None:
                    raise NotFound("campaign not found")
                if not campaign["can_command"]:
                    raise Forbidden("account is not allowed to issue campaign commands")
                existing = db.execute("""SELECT payload_hash,accepted_at_revision FROM runtime_commands
                    WHERE campaign_id=? AND account_id=? AND command_id=?""",
                    (campaign_id, account_id, payload["commandId"])).fetchone()
                if existing is not None:
                    if existing["payload_hash"] != digest:
                        raise IdempotencyConflict("command ID was already used with a different payload")
                    # The command already exists; the clock driver must not treat
                    # an idempotent replay as a newly scheduled tick.
                    db.commit()
                    return None
                pending = db.execute("""SELECT 1 FROM runtime_commands
                    WHERE campaign_id=? AND status IN ('queued','leased') LIMIT 1""",
                    (campaign_id,)).fetchone()
                if pending is not None:
                    db.commit()
                    return None
                db.execute("""INSERT INTO runtime_commands(command_id,account_id,campaign_id,payload_json,payload_hash,
                    status,accepted_at_revision,created_at,updated_at)
                    VALUES(?,?,?,?,?,'queued',?,?,?)""",
                    (payload["commandId"], account_id, campaign_id, encoded, digest,
                     campaign["revision"], now, now))
                acknowledgement = CommandAcknowledgement(payload["commandId"], True, campaign["revision"])
                db.commit()
                return acknowledgement
            except BaseException:
                db.rollback()
                raise

    def claim_next(self, worker_id, *, lease_seconds=30.0, now=None):
        _identifier(worker_id, "worker_id")
        if isinstance(lease_seconds, bool) or not isinstance(lease_seconds, (int,float)) or not math.isfinite(lease_seconds) or lease_seconds <= 0:
            raise ValueError("lease_seconds must be finite and positive")
        instant = time.time() if now is None else now
        if isinstance(instant, bool) or not isinstance(instant, (int,float)) or not math.isfinite(instant): raise ValueError("now must be a finite timestamp")
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                row = db.execute("""SELECT candidate.* FROM runtime_commands candidate
                    WHERE (candidate.status='queued'
                       OR (candidate.status='leased' AND candidate.lease_expires_at<=?))
                      AND NOT EXISTS (
                        SELECT 1 FROM runtime_commands active
                        WHERE active.campaign_id=candidate.campaign_id
                          AND active.status='leased' AND active.lease_expires_at>?
                          AND active.sequence<>candidate.sequence
                      )
                    ORDER BY candidate.sequence LIMIT 1""", (instant, instant)).fetchone()
                if row is None: db.commit(); return None
                token, attempt = uuid.uuid4().hex, row["attempt"] + 1
                db.execute("""UPDATE runtime_commands SET status='leased',lease_token=?,lease_expires_at=?,
                    attempt=?,updated_at=? WHERE sequence=?""", (token, instant + float(lease_seconds), attempt, instant, row["sequence"]))
                db.commit()
                return LeasedCommand(row["command_id"], row["account_id"], row["campaign_id"],
                    json.loads(row["payload_json"]), token, attempt, row["accepted_at_revision"])
            except BaseException: db.rollback(); raise

    def renew_lease(self, lease, *, lease_seconds=30.0):
        """Extend a live worker lease without changing its fencing token."""
        if not isinstance(lease, LeasedCommand):
            raise TypeError("lease must be a LeasedCommand")
        if (isinstance(lease_seconds, bool) or not isinstance(lease_seconds, (int, float))
                or not math.isfinite(lease_seconds) or lease_seconds <= 0):
            raise ValueError("lease_seconds must be finite and positive")
        now = time.time()
        expires_at = now + float(lease_seconds)
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                cursor = db.execute("""UPDATE runtime_commands
                    SET lease_expires_at=?,updated_at=?
                    WHERE campaign_id=? AND account_id=? AND command_id=?
                      AND status='leased' AND lease_token=? AND lease_expires_at>?""",
                    (expires_at, now, lease.campaign_id, lease.account_id,
                     lease.command_id, lease.lease_token, now))
                if cursor.rowcount != 1:
                    raise LeaseLost("command lease expired or is no longer owned by this worker")
                db.commit()
                return expires_at
            except BaseException:
                db.rollback()
                raise

    def complete(self, lease, *, new_revision, snapshot, result=None):
        if not isinstance(lease, LeasedCommand): raise TypeError("lease must be a LeasedCommand")
        if isinstance(new_revision, bool) or not isinstance(new_revision, int) or new_revision < 0: raise ValueError("new_revision must be a non-negative integer")
        if not isinstance(snapshot, Mapping) or (result is not None and not isinstance(result, Mapping)): raise ValueError("snapshot and result must be objects")
        snapshot_json, result_json, now = _json(dict(snapshot)), _json(dict(result or {})), time.time()
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                command = db.execute("""SELECT status,lease_token,lease_expires_at FROM runtime_commands
                    WHERE campaign_id=? AND account_id=? AND command_id=?""",
                    (lease.campaign_id, lease.account_id, lease.command_id)).fetchone()
                if command is None or command["status"] != "leased" or command["lease_token"] != lease.lease_token or command["lease_expires_at"] <= now:
                    raise LeaseLost("command lease is no longer valid for this worker")
                campaign = db.execute("SELECT revision FROM runtime_campaigns WHERE campaign_id=?", (lease.campaign_id,)).fetchone()
                if campaign is None: raise NotFound("campaign not found")
                if new_revision != campaign["revision"] + 1: raise RevisionConflict("committed revision must increment by exactly one")
                db.execute("UPDATE runtime_campaigns SET revision=?,snapshot_json=? WHERE campaign_id=?", (new_revision,snapshot_json,lease.campaign_id))
                db.execute("""UPDATE runtime_commands SET status='completed',lease_token=NULL,lease_expires_at=NULL,
                    result_json=?,error_json=NULL,updated_at=? WHERE campaign_id=? AND account_id=? AND command_id=?""",
                    (result_json,now,lease.campaign_id,lease.account_id,lease.command_id))
                db.commit()
            except BaseException: db.rollback(); raise

    def fail(self, lease, error, *, retryable):
        if not isinstance(lease, LeasedCommand) or not isinstance(error, Mapping): raise ValueError("lease and error object are required")
        if not isinstance(retryable, bool): raise ValueError("retryable must be a boolean")
        encoded, now = _json(dict(error)), time.time()
        with self._connection() as db:
            db.execute("BEGIN IMMEDIATE")
            try:
                cursor = db.execute("""UPDATE runtime_commands SET status=?,lease_token=NULL,lease_expires_at=NULL,
                    error_json=?,updated_at=? WHERE campaign_id=? AND account_id=? AND command_id=?
                    AND status='leased' AND lease_token=? AND lease_expires_at>?""",
                    ("queued" if retryable else "failed",encoded,now,lease.campaign_id,lease.account_id,lease.command_id,lease.lease_token,now))
                if cursor.rowcount != 1: raise LeaseLost("command lease is no longer owned by this worker")
                db.commit()
            except BaseException: db.rollback(); raise

    def get_snapshot(self, account_id, campaign_id):
        with self._connection() as db:
            row = db.execute("""SELECT c.revision,c.snapshot_json FROM runtime_campaigns c
                JOIN runtime_campaign_members m ON m.campaign_id=c.campaign_id
                WHERE c.campaign_id=? AND m.account_id=?""", (campaign_id,account_id)).fetchone()
        if row is None: raise NotFound("campaign not found")
        return row["revision"], json.loads(row["snapshot_json"])

    def get_command(self, account_id, campaign_id, command_id):
        with self._connection() as db:
            row = db.execute("""SELECT q.command_id,q.campaign_id,q.status,q.accepted_at_revision,q.attempt,q.result_json,q.error_json
                FROM runtime_commands q JOIN runtime_campaign_members m ON m.campaign_id=q.campaign_id AND m.account_id=q.account_id
                WHERE q.account_id=? AND q.campaign_id=? AND q.command_id=?""",
                (account_id,campaign_id,command_id)).fetchone()
        if row is None: raise NotFound("command not found")
        return CommandRecord(row["command_id"],row["campaign_id"],row["status"],row["accepted_at_revision"],
            row["attempt"],json.loads(row["result_json"]) if row["result_json"] else None,
            json.loads(row["error_json"]) if row["error_json"] else None)
