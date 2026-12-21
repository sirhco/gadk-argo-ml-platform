"""Deterministic idempotency state machine for webhook ingestion."""

from __future__ import annotations

import threading
from dataclasses import asdict, dataclass
from datetime import datetime, timezone
from enum import StrEnum
from typing import Any


class EventState(StrEnum):
    RECEIVED = "Received"
    PROCESSING = "Processing"
    SUCCEEDED = "Succeeded"
    DEAD_LETTERED = "DeadLettered"


class PayloadConflictError(Exception):
    pass


class InvalidTransitionError(Exception):
    pass


@dataclass
class EventRecord:
    idempotency_key: str
    event_id: str
    event_type: str
    source: str
    payload_hash: str
    state: EventState
    attempts: int
    replay_count: int
    created_at: str
    updated_at: str
    last_error: str = ""

    def to_dict(self) -> dict[str, Any]:
        data = asdict(self)
        data["state"] = self.state.value
        return data


class MemoryStore:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._records: dict[str, EventRecord] = {}

    def register_or_get(
        self,
        idempotency_key: str,
        event_id: str,
        event_type: str,
        source: str,
        digest: str,
    ) -> tuple[EventRecord, bool]:
        with self._lock:
            existing = self._records.get(idempotency_key)
            if existing is not None:
                if existing.payload_hash != digest:
                    raise PayloadConflictError("Idempotency-Key reused with different payload")
                return existing, False

            now = datetime.now(timezone.utc).isoformat()
            rec = EventRecord(
                idempotency_key=idempotency_key,
                event_id=event_id,
                event_type=event_type,
                source=source,
                payload_hash=digest,
                state=EventState.RECEIVED,
                attempts=0,
                replay_count=0,
                created_at=now,
                updated_at=now,
            )
            self._records[idempotency_key] = rec
            return rec, True

    def transition(self, key: str, target: EventState, last_error: str = "") -> EventRecord:
        with self._lock:
            rec = self._records[key]
            allowed = {
                EventState.RECEIVED: {EventState.PROCESSING},
                EventState.PROCESSING: {EventState.SUCCEEDED, EventState.RECEIVED, EventState.DEAD_LETTERED},
                EventState.DEAD_LETTERED: {EventState.RECEIVED},
                EventState.SUCCEEDED: set(),
            }
            if target not in allowed[rec.state]:
                raise InvalidTransitionError(f"{rec.state} -> {target} not allowed")
            if target == EventState.PROCESSING:
                rec.attempts += 1
            if rec.state == EventState.DEAD_LETTERED and target == EventState.RECEIVED:
                rec.attempts = 0
                rec.replay_count += 1
            rec.state = target
            rec.last_error = last_error
            rec.updated_at = datetime.now(timezone.utc).isoformat()
            return rec
