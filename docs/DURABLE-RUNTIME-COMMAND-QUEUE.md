# Durable Runtime Command Queue

The SQLite-backed runtime command queue is the first server-side persistence boundary for the browser command contract. It is independent of FastAPI, Supabase, and the simulation engine so transport and worker processes can be deployed separately.

## Guarantees

- Campaign membership is checked in the same write transaction that accepts a command.
- Only members with command permission can enqueue.
- Command IDs are unique per account and campaign. An identical retry returns the original acknowledgement; reusing the ID with a different payload raises an idempotency conflict.
- Acceptance records the campaign revision. Acceptance means queued, not executed.
- Workers claim commands under an immediate write transaction and receive expiring lease tokens. Only one unexpired command lease may exist per campaign, preserving world revision order while allowing different campaigns to execute concurrently. Expired leases can be reclaimed.
- Lease tokens fence stale workers. Only the current lease holder can complete or fail a command.
- Completing a command commits the next snapshot, revision increment, and command result in one transaction.
- Retryable failures return to the queue; terminal failures remain failed.
- Canonical JSON rejects NaN/Infinity. Command schemas reject unknown fields.

## Delivery and engine integration

Delivery is **at-least-once**, not exactly-once. A worker can crash after changing in-memory engine state but before committing the snapshot. The worker must therefore execute against an engine transaction/checkpoint or use command_id as an engine-level replay key before acknowledging work.

Do not publish a new snapshot before completion succeeds. Do not interpret queue acceptance as successful execution. HTTP handlers must derive account identity from a verified server-side session, never request JSON. This module does not implement authentication, HTTP routes, SSE, or a concrete engine adapter.

## Storage

Use a file-backed SQLite database on a durable volume, not an in-memory database, for deployment. WAL mode supports concurrent readers and serialized writers. SQLite is suitable for a single-host service; use a transactional Postgres implementation for horizontally scaled API/worker fleets.

## Tests

Run `python -m pytest tests/test_runtime_command_queue.py -q`.
