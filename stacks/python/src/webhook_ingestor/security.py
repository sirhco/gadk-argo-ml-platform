"""Constant-time HMAC-SHA256 verification and replay-window validation."""

from __future__ import annotations

import hashlib
import hmac
import re
import time

SIGNATURE_PREFIX = "v1="
_IDEM_KEY_RE = re.compile(r"^[A-Za-z0-9._:-]{1,128}$")


def compute_signature(secret: str, timestamp: str, body: bytes) -> str:
    mac = hmac.new(secret.encode("utf-8"), digestmod=hashlib.sha256)
    mac.update(timestamp.encode("utf-8"))
    mac.update(b".")
    mac.update(body)
    return f"{SIGNATURE_PREFIX}{mac.hexdigest()}"


def payload_hash(body: bytes) -> str:
    return hashlib.sha256(body).hexdigest()


def validate_idempotency_key(key: str) -> bool:
    return bool(_IDEM_KEY_RE.match(key))


class Verifier:
    def __init__(
        self,
        primary_secret: str,
        secondary_secret: str = "",
        replay_window_seconds: int = 300,
    ) -> None:
        if not primary_secret:
            raise ValueError("primary_secret must be non-empty")
        self._primary = primary_secret.encode("utf-8")
        self._secondary = secondary_secret.encode("utf-8") if secondary_secret else None
        self._replay_window = replay_window_seconds

    def verify(
        self,
        timestamp_header: str,
        signature_header: str,
        body: bytes,
        now_unix: int | None = None,
    ) -> tuple[bool, str]:
        ts_str = timestamp_header.strip()
        sig_str = signature_header.strip()
        if not ts_str or not sig_str:
            return False, "missing_header"

        try:
            ts_int = int(ts_str)
        except ValueError:
            return False, "invalid_format"

        if not sig_str.startswith(SIGNATURE_PREFIX):
            return False, "invalid_format"
        hex_part = sig_str[len(SIGNATURE_PREFIX) :]
        if len(hex_part) != 64:
            return False, "invalid_format"
        try:
            provided = bytes.fromhex(hex_part)
        except ValueError:
            return False, "invalid_format"

        now = int(time.time()) if now_unix is None else now_unix
        if now - ts_int > self._replay_window:
            return False, "expired_timestamp"
        if ts_int - now > self._replay_window:
            return False, "future_timestamp"

        if self._verify_key(self._primary, ts_str, body, provided):
            return True, ""
        if self._secondary and self._verify_key(self._secondary, ts_str, body, provided):
            return True, ""
        return False, "mismatch"

    @staticmethod
    def _verify_key(secret: bytes, timestamp: str, body: bytes, provided: bytes) -> bool:
        expected = hmac.new(secret, timestamp.encode("utf-8") + b"." + body, hashlib.sha256).digest()
        return hmac.compare_digest(expected, provided)
