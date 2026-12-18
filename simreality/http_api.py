"""Authenticated WSGI transport for the campaign-scoped simulation runtime.

Authentication is deliberately injected: deployments must validate their own
HttpOnly session cookie and return an account/campaign pair. This module never
accepts account or campaign identity from request bodies or query parameters.
"""
from __future__ import annotations

from dataclasses import dataclass
import json
import re
import time
from typing import Callable, Iterable, Mapping
from urllib.parse import urlsplit

from .runtime_command_queue import (
    Forbidden, IdempotencyConflict, NotFound, QueueError, SQLiteCommandQueue,
)

@dataclass(frozen=True)
class RuntimeSession:
    account_id: str
    campaign_id: str

    def __post_init__(self) -> None:
        if not isinstance(self.account_id, str) or not self.account_id.strip():
            raise ValueError("account_id must be a non-empty string")
        if not isinstance(self.campaign_id, str) or not self.campaign_id.strip():
            raise ValueError("campaign_id must be a non-empty string")

SessionResolver = Callable[[Mapping[str, object]], RuntimeSession | None]

def _json_bytes(value: object) -> bytes:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode("utf-8")

def _error(code: str, message: str, retryable: bool = False) -> dict:
    return {"error": {"code": code, "message": message, "retryable": retryable}}

def _origin(value: str | None) -> str | None:
    if not value:
        return None
    parsed = urlsplit(value)
    if parsed.scheme not in ("http", "https") or not parsed.netloc or parsed.path not in ("", "/") or parsed.query or parsed.fragment:
        return None
    return f"{parsed.scheme}://{parsed.netloc}".lower()

class SimulationHttpApplication:
    """Small WSGI app implementing snapshot, command and SSE contract routes."""

    def __init__(
        self,
        queue: SQLiteCommandQueue,
        resolve_session: SessionResolver,
        *,
        allowed_origins: Iterable[str],
        max_request_bytes: int = 16_384,
        stream_poll_seconds: float = 0.5,
        stream_heartbeat_seconds: float = 15.0,
    ) -> None:
        if not isinstance(queue, SQLiteCommandQueue):
            raise TypeError("queue must be a SQLiteCommandQueue")
        if not callable(resolve_session):
            raise TypeError("resolve_session must be callable")
        origins = frozenset(_origin(item) for item in allowed_origins)
        if not origins or None in origins:
            raise ValueError("allowed_origins must contain exact HTTP(S) origins")
        if isinstance(max_request_bytes, bool) or not isinstance(max_request_bytes, int) or max_request_bytes < 1:
            raise ValueError("max_request_bytes must be a positive integer")
        if not 0 < stream_poll_seconds <= 10 or not 1 <= stream_heartbeat_seconds <= 120:
            raise ValueError("stream timing values are outside safe bounds")
        self.queue = queue
        self.resolve_session = resolve_session
        self.allowed_origins = origins
        self.max_request_bytes = max_request_bytes
        self.stream_poll_seconds = stream_poll_seconds
        self.stream_heartbeat_seconds = stream_heartbeat_seconds

    def __call__(self, environ, start_response):
        method = environ.get("REQUEST_METHOD", "GET").upper()
        path = environ.get("PATH_INFO", "")
        origin_header = environ.get("HTTP_ORIGIN")
        normalized_origin = _origin(origin_header)
        if origin_header and (normalized_origin is None or normalized_origin not in self.allowed_origins):
            return self._respond(start_response, "403 Forbidden", _error("ORIGIN_DENIED", "Request origin is not allowed."))

        raw_start_response = start_response
        def start_response_with_cors(status, headers, exc_info=None):
            response_headers = list(headers)
            if normalized_origin is not None and normalized_origin in self.allowed_origins:
                existing = {name.lower() for name, _ in response_headers}
                if "access-control-allow-origin" not in existing:
                    response_headers.extend(self._cors_headers(normalized_origin))
            if exc_info is None:
                return raw_start_response(status, response_headers)
            return raw_start_response(status, response_headers, exc_info)

        start_response = start_response_with_cors
        if method == "OPTIONS":
            if normalized_origin is None or normalized_origin not in self.allowed_origins:
                return self._respond(start_response, "403 Forbidden", _error("ORIGIN_DENIED", "Preflight origin is not allowed."))
            headers = [
                ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
                ("Access-Control-Allow-Headers", "Content-Type, Idempotency-Key, Last-Event-ID"),
                ("Access-Control-Max-Age", "600"),
            ]
            start_response("204 No Content", headers)
            return [b""]
        if method not in ("GET", "POST"):
            return self._respond(start_response, "405 Method Not Allowed", _error("METHOD_NOT_ALLOWED", "Method is not supported."), [("Allow", "GET, POST, OPTIONS")])
        if method == "POST" and (normalized_origin is None or normalized_origin not in self.allowed_origins):
            return self._respond(start_response, "403 Forbidden", _error("ORIGIN_REQUIRED", "Command requests require an allowed Origin header."))

        try:
            session = self.resolve_session(environ)
        except Exception:
            session = None
        if not isinstance(session, RuntimeSession):
            return self._respond(start_response, "401 Unauthorized", _error("UNAUTHENTICATED", "A valid account session is required."))

        if path == "/v1/world/snapshot" and method == "GET":
            try:
                revision, snapshot = self.queue.get_snapshot(session.account_id, session.campaign_id)
            except NotFound:
                return self._respond(start_response, "404 Not Found", _error("CAMPAIGN_NOT_FOUND", "Campaign not found."))
            if not isinstance(snapshot, dict) or snapshot.get("campaignId") != session.campaign_id or snapshot.get("revision") != revision:
                return self._respond(start_response, "503 Service Unavailable", _error("SNAPSHOT_INVALID", "Stored campaign snapshot is inconsistent.", True))
            return self._respond(start_response, "200 OK", snapshot)

        if path == "/v1/world/commands" and method == "POST":
            raw_length = environ.get("CONTENT_LENGTH", "")
            try:
                length = int(raw_length)
            except (TypeError, ValueError):
                return self._respond(start_response, "411 Length Required", _error("CONTENT_LENGTH_REQUIRED", "A valid Content-Length is required."))
            if length < 1 or length > self.max_request_bytes:
                return self._respond(start_response, "413 Content Too Large", _error("PAYLOAD_TOO_LARGE", "Command payload is empty or exceeds the configured limit."))
            content_type = environ.get("CONTENT_TYPE", "").split(";", 1)[0].strip().lower()
            if content_type != "application/json":
                return self._respond(start_response, "415 Unsupported Media Type", _error("UNSUPPORTED_MEDIA_TYPE", "Command requests must use application/json."))
            try:
                raw = environ["wsgi.input"].read(length)
                if len(raw) != length:
                    raise ValueError("incomplete request body")
                command = json.loads(raw.decode("utf-8"))
                if not isinstance(command, dict):
                    raise ValueError("command body must be a JSON object")
                key = environ.get("HTTP_IDEMPOTENCY_KEY")
                if not isinstance(key, str) or not key.strip() or command.get("commandId") != key:
                    return self._respond(start_response, "400 Bad Request", _error("IDEMPOTENCY_KEY_MISMATCH", "Idempotency-Key must match commandId."))
                acknowledgement = self.queue.enqueue(session.account_id, session.campaign_id, command)
                return self._respond(start_response, "202 Accepted", acknowledgement.to_dict())
            except UnicodeDecodeError:
                return self._respond(start_response, "400 Bad Request", _error("INVALID_JSON", "Request body must be UTF-8 JSON."))
            except json.JSONDecodeError:
                return self._respond(start_response, "400 Bad Request", _error("INVALID_JSON", "Request body must be valid JSON."))
            except ValueError as exc:
                return self._respond(start_response, "400 Bad Request", _error("INVALID_COMMAND", str(exc)))
            except IdempotencyConflict:
                return self._respond(start_response, "409 Conflict", _error("COMMAND_CONFLICT", "The command ID was already used with a different payload."))
            except Forbidden:
                return self._respond(start_response, "403 Forbidden", _error("COMMAND_FORBIDDEN", "Account cannot issue commands for this campaign."))
            except NotFound:
                return self._respond(start_response, "404 Not Found", _error("CAMPAIGN_NOT_FOUND", "Campaign not found."))

        if path == "/v1/world/stream" and method == "GET":
            try:
                revision, snapshot = self.queue.get_snapshot(session.account_id, session.campaign_id)
            except NotFound:
                return self._respond(start_response, "404 Not Found", _error("CAMPAIGN_NOT_FOUND", "Campaign not found."))
            last_event_id = environ.get("HTTP_LAST_EVENT_ID", "")
            if last_event_id:
                if not re.fullmatch(r"0|[1-9][0-9]{0,15}", last_event_id):
                    return self._respond(start_response, "400 Bad Request", _error("INVALID_EVENT_ID", "Last-Event-ID must be a non-negative revision."))
                last_revision = int(last_event_id)
            else:
                last_revision = -1
            if not isinstance(snapshot, dict) or snapshot.get("campaignId") != session.campaign_id or snapshot.get("revision") != revision:
                return self._respond(start_response, "503 Service Unavailable", _error("SNAPSHOT_INVALID", "Stored campaign snapshot is inconsistent.", True))
            headers = [
                ("Content-Type", "text/event-stream; charset=utf-8"),
                ("Cache-Control", "no-cache, no-transform"),
                ("X-Accel-Buffering", "no"),
                ("Connection", "keep-alive"),
            ]
            start_response("200 OK", headers)
            return self._stream(session, last_revision)
        return self._respond(start_response, "404 Not Found", _error("NOT_FOUND", "Route not found."))

    def _cors_headers(self, origin: str | None) -> list[tuple[str, str]]:
        if origin is None:
            return []
        return [
            ("Access-Control-Allow-Origin", origin),
            ("Access-Control-Allow-Credentials", "true"),
            ("Vary", "Origin"),
        ]

    def _respond(self, start_response, status: str, payload: object, extra_headers=None):
        body = _json_bytes(payload)
        headers = [
            ("Content-Type", "application/json; charset=utf-8"),
            ("Content-Length", str(len(body))),
            ("Cache-Control", "no-store"),
            ("X-Content-Type-Options", "nosniff"),
        ]
        headers.extend(extra_headers or [])
        start_response(status, headers)
        return [body]

    def _stream(self, session: RuntimeSession, last_revision: int):
        last_heartbeat = time.monotonic()
        try:
            while True:
                revision, snapshot = self.queue.get_snapshot(session.account_id, session.campaign_id)
                if revision > last_revision:
                    payload = _json_bytes(snapshot).decode("utf-8")
                    yield f"id: {revision}\nevent: message\ndata: {payload}\n\n".encode("utf-8")
                    last_revision = revision
                    last_heartbeat = time.monotonic()
                elif time.monotonic() - last_heartbeat >= self.stream_heartbeat_seconds:
                    yield b": keep-alive\n\n"
                    last_heartbeat = time.monotonic()
                time.sleep(self.stream_poll_seconds)
        except (GeneratorExit, BrokenPipeError, ConnectionResetError):
            return
        except NotFound:
            yield b"event: error\ndata: {\"code\":\"CAMPAIGN_NOT_FOUND\"}\n\n"

