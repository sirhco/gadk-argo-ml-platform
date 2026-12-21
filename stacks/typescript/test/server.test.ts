import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import test from "node:test";
import { computeSignature, Verifier } from "../src/security.ts";
import { buildServer } from "../src/server.ts";

test("HMAC dual-secret rotation and HTTP ingestion lifecycle", async () => {
  const verifier = new Verifier("primary", "secondary", 300);
  const seed = readFileSync("testdata/fuzz/seed_valid_envelope.json");
  const fixedTs = "1734000000";
  assert.equal(verifier.verify(fixedTs, computeSignature("secondary", fixedTs, seed), seed, 1734000010).valid, true);
  assert.equal(verifier.verify(fixedTs, computeSignature("primary", fixedTs, seed), seed, 1734000500).reason, "expired_timestamp");

  const srv = buildServer("ts-secret");
  await new Promise<void>((resolve) => srv.listen(0, "127.0.0.1", resolve));
  const { port } = srv.address() as AddressInfo;
  try {
    const health = await fetch(`http://127.0.0.1:${port}/healthz`);
    assert.equal(health.status, 200);

    const ts = String(Math.floor(Date.now() / 1000));
    const sig = computeSignature("ts-secret", ts, seed);
    const resp = await fetch(`http://127.0.0.1:${port}/v1/webhooks/events`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-webhook-timestamp": ts,
        "x-webhook-signature": sig,
        "idempotency-key": "ts-idem-1"
      },
      body: seed
    });
    assert.equal(resp.status, 202);
  } finally {
    srv.close();
  }
});
