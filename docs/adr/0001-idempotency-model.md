# ADR-0001: Deterministic Idempotency State Machine & DLQ Replay Semantics

- **Status:** Accepted
- **Date:** 2026-12-11
- **Owners:** Platform Engineering & Production Operations
- **Supersedes:** None

## Context

Webhook providers guarantee at-least-once delivery and aggressively retry on timeouts, transient 5xx responses, or network partitions. Without a deterministic idempotency mechanism, duplicate deliveries cause double-charging, duplicate downstream mutations, or race conditions between concurrent workers. Conversely, silently swallowing failures causes unrecoverable data loss during downstream outages.

Operations teams inheriting this service at 2:00 AM need unambiguous answers to three questions:
1. Was a given `Idempotency-Key` already processed, currently running, or failed?
2. Did a caller accidentally reuse an `Idempotency-Key` for a different payload?
3. How can failed events be inspected and safely replayed without manual database surgery?

## Decision

We implement a strict, explicit four-state finite state machine (`Received`, `Processing`, `Succeeded`, `DeadLettered`) keyed by `Idempotency-Key` and bound to the SHA-256 hash (`payload_hash`) of the raw request body:

1. **Ingress Deduplication & Conflict Detection:**
   - First valid receipt inserts a record in `Received` state with `payload_hash` and returns `202 Accepted`.
   - Repeat receipt with an identical `Idempotency-Key` and identical `payload_hash` returns `200 OK` with `deduplicated: true` and the current record state without re-enqueuing.
   - Repeat receipt with an identical `Idempotency-Key` and a different `payload_hash` fails fast with `409 Conflict`, protecting callers from accidental key collision bugs.

2. **Bounded Worker Pool & Retries:**
   - Events flow into a bounded FIFO channel. If full, ingress returns `503 Service Unavailable` immediately so upstream webhook providers apply their own backoff instead of exhausting service memory.
   - Workers transition `Received -> Processing` atomically before invoking the handler.
   - Failed attempts with `attempts < max_attempts` transition `Processing -> Received` and wait for truncated exponential backoff with full jitter before re-execution.
   - Exhausted attempts (`attempts >= max_attempts`) transition `Processing -> DeadLettered` and increment `webhook_dlq_depth`.

3. **Auditable DLQ Inspection & Controlled Replay:**
   - `GET /v1/dlq` exposes dead-lettered records without requiring direct database shell access.
   - `POST /v1/dlq/{idempotency_key}/replay` is the **only** valid path out of `DeadLettered`. It transitions `DeadLettered -> Received`, resets `attempts` to `0`, increments `replay_count`, decrements `webhook_dlq_depth`, and re-enqueues the event through the same bounded worker pool.
   - `Succeeded` is strictly terminal: replaying a `Succeeded` event is rejected with `409 Conflict`.

4. **Storage Abstraction:**
   - The reference engines ship with a thread-safe in-memory `Store` implementation backed by mutex-guarded maps so local testing, race detection, and fuzzing run with zero external infrastructure.
   - Production deployments swap the `Store` interface for PostgreSQL/Azure SQL/Cosmos DB using `INSERT ... ON CONFLICT DO NOTHING` and `UPDATE ... WHERE state = $expected` optimistic concurrency guards enforcing identical transition invariants.

## Consequences

- **Positive:** Every event has an inspectable, linearizable lifecycle; accidental duplicate execution is impossible; operators can safely replay DLQ bursts via HTTP/CLI with full trace correlation (`trace_id`, `event_id`, `idempotency_key`).
- **Negative:** Requires callers to supply stable `Idempotency-Key` values and persists records for at least the provider's maximum retry retention window (recommended 7-30 days in production SQL backing stores).
- **Operational Impact:** Any growth in `webhook_dlq_depth` triggers `WebhookHighDLQDepth` pointing directly to `docs/RUNBOOK.md#high-dlq-depth`.
