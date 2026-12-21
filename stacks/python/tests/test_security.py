import unittest

from webhook_ingestor.idempotency import EventState, InvalidTransitionError, MemoryStore, PayloadConflictError
from webhook_ingestor.security import Verifier, compute_signature, validate_idempotency_key


class TestSecurityAndIdempotency(unittest.TestCase):
    def test_hmac_dual_secret_and_replay_window(self) -> None:
        v = Verifier("primary", "secondary", replay_window_seconds=300)
        body = b'{"event_id":"evt-1"}'
        ts = "1734000000"
        self.assertEqual(v.verify(ts, compute_signature("primary", ts, body), body, now_unix=1734000050), (True, ""))
        self.assertEqual(v.verify(ts, compute_signature("secondary", ts, body), body, now_unix=1734000050), (True, ""))
        self.assertEqual(
            v.verify(ts, compute_signature("primary", ts, body), body, now_unix=1734000400),
            (False, "expired_timestamp"),
        )
        self.assertTrue(validate_idempotency_key("idem-key:1.v1"))
        self.assertFalse(validate_idempotency_key("../bad"))

    def test_state_machine_transitions(self) -> None:
        store = MemoryStore()
        rec, created = store.register_or_get("k1", "e1", "order.created", "billing", "h1")
        self.assertTrue(created)
        self.assertEqual(rec.state, EventState.RECEIVED)
        with self.assertRaises(PayloadConflictError):
            store.register_or_get("k1", "e1", "order.created", "billing", "h2")
        store.transition("k1", EventState.PROCESSING)
        store.transition("k1", EventState.SUCCEEDED)
        with self.assertRaises(InvalidTransitionError):
            store.transition("k1", EventState.RECEIVED)
