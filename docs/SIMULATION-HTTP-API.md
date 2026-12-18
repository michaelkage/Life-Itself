# Simulation HTTP API contract

This document defines the browser-to-runtime transport boundary. It does not claim that a production HTTP server or Unreal adapter is present.

## Base URL

Set `VITE_SIMULATION_API_URL` to the origin/base path of the trusted simulation API. The browser adapter accepts HTTP or HTTPS URLs and appends the versioned routes below.

## Read a snapshot

`GET /v1/world/snapshot`

Returns a JSON `WorldSnapshot` matching `src/types/domain-contracts.ts`. The response must include schema version 1, campaign identity, monotonically increasing revision, capture timestamp, clock, run state, population counts, district summaries and recent event summaries.

The client rejects structurally invalid snapshots. The API must not expose private NPC memories, credentials, account secrets or unredacted personal data in this public summary.

## Submit a command

`POST /v1/world/commands`

Request body is a `SimulationCommand`. The client sends `Idempotency-Key: <commandId>`. The server must persist command IDs in the same transaction as command acceptance and return the original acknowledgement for an identical retry. Reusing an ID with a different payload must return a conflict error.

Successful response:

```json
{
  "commandId": "client-generated-stable-id",
  "accepted": true,
  "acceptedAtRevision": 42
}
```

Acceptance means queued/accepted, not necessarily executed. Execution outcome belongs in later world snapshots and event history.

## Subscribe to world updates

`GET /v1/world/stream`

The endpoint is a Server-Sent Events stream. Each default `message` event contains one complete, validated `WorldSnapshot` JSON object. The server should emit an initial snapshot after connection and then publish committed revisions only. Clients should reconnect using standard EventSource behavior; the server should support event IDs based on monotonically increasing revisions and honor `Last-Event-ID` where practical.

## Error envelope

Non-2xx responses should use:

```json
{
  "error": {
    "code": "COMMAND_CONFLICT",
    "message": "The command ID was already used with a different payload.",
    "retryable": false
  }
}
```

The browser adapter falls back to a stable HTTP status error when the envelope is missing or malformed.

## Operational and security requirements

- Authenticate every request using a secure, HttpOnly account-session cookie; the browser adapter sends credentials on HTTP requests and opens the event stream with credentials enabled.
- For cross-origin deployments, configure an exact allowed origin, credentialed CORS and secure SameSite cookie policy; never use wildcard origins with credentials.
- Authorize campaign membership and command permissions on the server, never from client-supplied IDs alone.
- Enforce payload size limits, rate limits, schema validation and command allow-lists.
- Keep simulation mutations behind the command queue; snapshot and stream endpoints are read-only.
- Publish only committed revisions. Failed commands must not leak partial state.
- Apply per-account and per-campaign isolation in persistence and streaming subscriptions.
- Use TLS in production and never place service-role credentials in browser environment variables.
- Record command ID, account/campaign scope, accepted revision, execution result and trace correlation ID in server-side observability.

## Current implementation boundary

The web application has a validated HTTP adapter. The branch now includes a WSGI transport, campaign-scoped durable command queue, SSE publisher, leased worker, population-loop command binding and autonomous clock driver. A production identity-provider/session lifecycle, complete world-driver composition, deployment entry point and shared multi-node persistence topology remain outstanding.


## Implemented Python transport boundary

The branch now includes a standard-library WSGI implementation in `simreality/http_api.py`:

- `GET /v1/world/snapshot` reads the caller's active campaign snapshot through the campaign membership join.
- `POST /v1/world/commands` validates the body, requires an exact matching `Idempotency-Key`, and durably enqueues the command.
- `GET /v1/world/stream` emits complete committed snapshots as SSE events with monotonically increasing revision IDs, honors `Last-Event-ID`, and sends keep-alive comments.
- CORS is exact-origin only, credentialed, and never uses wildcard origins. Command POSTs require an allowed `Origin`.
- Request bodies are size-limited; unknown routes and methods receive stable error envelopes.

Authentication is an explicit deployment seam, not a hard-coded or fake login. Construct `SimulationHttpApplication` with a `resolve_session(environ)` callback that validates the deployment's secure, HttpOnly session cookie and returns `RuntimeSession(account_id, campaign_id)`. The callback must reject expired, revoked, malformed, or incorrectly signed sessions. Never derive account or campaign identity from request JSON, headers supplied by the client, or query parameters.

The WSGI application does not issue sessions, implement account registration, or replace an identity provider. Deploy it behind TLS and a production WSGI server. Configure the exact browser origin in `allowed_origins`. For cross-site cookies, the identity provider and browser deployment must use an appropriate `SameSite=None; Secure; HttpOnly` policy and CSRF protections; same-site deployments should prefer stricter cookie policy.

## Command worker boundary

`simreality/runtime_worker.py` provides `SimulationCommandWorker`. It claims fenced leases, loads the latest committed snapshot, invokes an injected authoritative executor, verifies campaign identity and the next revision, and atomically commits the new snapshot and command result through the SQLite queue.

The executor must be deterministic for a given campaign state and command, and must not publish external side effects before the queue commit. Its returned snapshot is the complete, privacy-filtered WorldSnapshot read projection. If domain state is stored outside that projection, it must have a separate durable checkpoint/replay journal that is recovered before command execution; replay must reconstruct the same result for an identical command. PopulationLoopCommandExecutor uses PopulationTickTransactionCoordinator for this domain journal and SQLite for the campaign read projection and command result. Unknown exceptions are terminal by default to avoid unsafe blind retries; explicitly classified retryable failures are retried up to the configured attempt limit.

The HTTP transport and worker are now connected to a concrete population-loop command binding and autonomous clock driver, but the world-driver input provider, snapshot projection, identity provider, deployment entry point and production database topology remain injected or outstanding. SQLite is a single-host durable queue suitable for development and a constrained single-node deployment; multi-node production requires a shared transactional database and an operational backup/restore plan.


## Population execution binding

`PopulationLoopCommandExecutor` connects the command worker to the existing `PopulationExecutionLoop`. It requires:

- A live `PopulationExecutionLoop` configured with a `PopulationTickTransactionCoordinator` and its complete participant set.
- A roster provider returning the authoritative NPC mapping.
- A deterministic world-driver callback returning `PopulationTickInputs` for the requested tick, including the required routine `outcome_samples` and any configured travel, social, decision, LOD, action or economy inputs.
- A snapshot factory that projects the resulting authoritative roster and tick result into the complete `WorldSnapshot` contract. It must return the supplied campaign ID, next revision, requested tick and run state.
- An entity inspector for `inspect_entity` commands.

The binding advances exactly one simulation tick per `advance` command. It deliberately rejects multi-tick commands: the current population transaction journal commits one tick at a time, so executing a multi-tick command could leave the world ahead of the queue snapshot after a process crash. A batch transaction/replay envelope must be implemented before this limit is relaxed. The browser's 24-tick convenience action must therefore be split into individually accepted one-tick commands by its command orchestration layer.

Pause, resume, speed and entity inspection commands still produce a new campaign revision without advancing the simulation clock. A faulted or stopped campaign cannot advance; a faulted campaign cannot be resumed through this adapter.

The executor calls `PopulationTickTransactionCoordinator.recover()` during construction, after all participant adapters have been bound to their live ledgers. Deploy one durable population transaction journal per campaign/runtime shard and keep it on persistent storage. The population transaction journal is the domain recovery record; the queue's `WorldSnapshot` is the versioned read projection consumed by HTTP/SSE clients. The tick-input provider must be deterministic for the same campaign tick and command so a worker retry can replay a tick committed just before a process interruption. Do not place external non-idempotent side effects in the tick-input provider or snapshot factory.

The roster provider must return the same mapping object and the same NPC object instances captured by the transaction participants for the lifetime of the checkpoint epoch. The current participant codec requires an exact roster match during restore, so NPC membership and object identity are fixed for that epoch. Birth/death roster changes require a controlled checkpoint/participant reconfiguration boundary; they must not be applied by replacing the mapping or mutating its membership during an active epoch.

## Autonomous campaign clock

`SimulationClockDriver` is the separate paced clock process. Run one driver per campaign with an authorized scheduler account and a configured `base_tick_seconds`. While the committed snapshot is `running`, it schedules one-tick `advance` commands at `base_tick_seconds / clock.speedMultiplier`. It does not mutate the world itself; the normal leased command worker executes each tick through `PopulationLoopCommandExecutor`.

The driver uses `SQLiteCommandQueue.enqueue_if_idle`, which performs the pending-command check and enqueue in one SQLite write transaction. This serializes autonomous ticks behind player commands and prevents multiple drivers from accumulating a tick backlog. Paused, stopped or faulted campaigns are not advanced. `resume` activates clock scheduling only when the clock-driver process is deployed and running; `pause` stops new autonomous scheduling after already-accepted commands drain. The clock driver and command worker are separate long-running processes and both require persistent queue storage.

The worker renews its fenced lease periodically while an engine command is executing. Renewal is conditional on the same live lease token and an unexpired lease; a stale or expired worker cannot extend ownership. If renewal fails, that worker does not publish a result. This allows long population ticks to exceed the initial lease duration without being reclaimed by a competing worker, while preserving token-based fencing.
