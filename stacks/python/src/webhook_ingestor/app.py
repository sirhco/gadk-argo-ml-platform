"""HTTP server entrypoint exposing /healthz, /readyz, and /v1/webhooks/events."""

from __future__ import annotations

import json
import os
import time
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

from webhook_ingestor.idempotency import MemoryStore, PayloadConflictError
from webhook_ingestor.security import Verifier, payload_hash, validate_idempotency_key


def create_server(host: str = "0.0.0.0", port: int = 8080, secret: str | None = None) -> ThreadingHTTPServer:
    hmac_secret = secret or os.environ.get("WEBHOOK_HMAC_SECRET", "local-dev-secret")
    secondary = os.environ.get("WEBHOOK_HMAC_SECRET_SECONDARY", "")
    verifier = Verifier(hmac_secret, secondary)
    store = MemoryStore()
    started = time.monotonic()
    git_sha = os.environ.get("GIT_SHA", "dev")
    build_id = os.environ.get("BUILD_ID", "local")

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            print(
                json.dumps(
                    {
                        "service": "webhook-ingestor",
                        "git_sha": git_sha,
                        "build_id": build_id,
                        "msg": format % args,
                    }
                )
            )

        def _write_json(self, status: int, body: dict[str, Any]) -> None:
            raw = json.dumps(body).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self) -> None:
            if self.path == "/healthz":
                self._write_json(
                    HTTPStatus.OK,
                    {
                        "status": "ok",
                        "service": "webhook-ingestor",
                        "git_sha": git_sha,
                        "build_id": build_id,
                        "uptime_seconds": int(time.monotonic() - started),
                    },
                )
                return
            if self.path == "/readyz":
                self._write_json(HTTPStatus.OK, {"status": "ready", "queue_depth": 0, "queue_capacity": 64})
                return
            self._write_json(HTTPStatus.NOT_FOUND, {"code": "NOT_FOUND", "message": "route not found"})

        def do_POST(self) -> None:
            if self.path != "/v1/webhooks/events":
                self._write_json(HTTPStatus.NOT_FOUND, {"code": "NOT_FOUND", "message": "route not found"})
                return
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            ok, reason = verifier.verify(
                self.headers.get("X-Webhook-Timestamp", ""),
                self.headers.get("X-Webhook-Signature", ""),
                raw,
            )
            if not ok:
                self._write_json(HTTPStatus.UNAUTHORIZED, {"code": "INVALID_SIGNATURE", "message": reason})
                return

            idem_key = self.headers.get("Idempotency-Key", "").strip()
            if not validate_idempotency_key(idem_key):
                self._write_json(HTTPStatus.BAD_REQUEST, {"code": "INVALID_IDEMPOTENCY_KEY", "message": "invalid key"})
                return

            try:
                parsed = json.loads(raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                self._write_json(HTTPStatus.BAD_REQUEST, {"code": "INVALID_JSON", "message": "invalid json"})
                return

            try:
                rec, created = store.register_or_get(
                    idem_key,
                    str(parsed["event_id"]),
                    str(parsed["event_type"]),
                    str(parsed["source"]),
                    payload_hash(raw),
                )
            except KeyError:
                self._write_json(HTTPStatus.BAD_REQUEST, {"code": "VALIDATION_ERROR", "message": "missing fields"})
                return
            except PayloadConflictError as exc:
                self._write_json(HTTPStatus.CONFLICT, {"code": "IDEMPOTENCY_CONFLICT", "message": str(exc)})
                return

            code = HTTPStatus.ACCEPTED if created else HTTPStatus.OK
            self._write_json(code, {"deduplicated": not created, "record": rec.to_dict()})

    return ThreadingHTTPServer((host, port), Handler)


if __name__ == "__main__":
    srv = create_server(port=int(os.environ.get("PORT", "8080")))
    srv.serve_forever()
