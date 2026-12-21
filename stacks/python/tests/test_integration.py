import json
import pathlib
import threading
import time
import unittest
import urllib.request

from webhook_ingestor.app import create_server
from webhook_ingestor.security import compute_signature


class TestHTTPIntegration(unittest.TestCase):
    def test_healthz_and_signed_webhook_ingest(self) -> None:
        srv = create_server(host="127.0.0.1", port=0, secret="int-secret")
        port = srv.server_address[1]
        t = threading.Thread(target=srv.serve_forever, daemon=True)
        t.start()
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/healthz") as resp:
                self.assertEqual(resp.status, 200)
                health = json.loads(resp.read().decode("utf-8"))
                self.assertEqual(health["status"], "ok")

            body = pathlib.Path("testdata/fuzz/seed_valid_envelope.json").read_bytes()
            ts = str(int(time.time()))
            sig = compute_signature("int-secret", ts, body)
            req = urllib.request.Request(
                f"http://127.0.0.1:{port}/v1/webhooks/events",
                data=body,
                headers={
                    "Content-Type": "application/json",
                    "X-Webhook-Timestamp": ts,
                    "X-Webhook-Signature": sig,
                    "Idempotency-Key": "py-int-1",
                },
                method="POST",
            )
            with urllib.request.urlopen(req) as resp:
                self.assertEqual(resp.status, 202)
        finally:
            srv.shutdown()
            srv.server_close()
