import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { MemoryStore, PayloadConflictError } from "./idempotency.ts";
import { payloadHash, validateIdempotencyKey, Verifier } from "./security.ts";

export function buildServer(secret = process.env.WEBHOOK_HMAC_SECRET || "local-dev-secret") {
  const verifier = new Verifier(secret, process.env.WEBHOOK_HMAC_SECRET_SECONDARY || "");
  const store = new MemoryStore();
  const startedAt = Date.now();
  const gitSha = process.env.GIT_SHA || "dev";
  const buildId = process.env.BUILD_ID || "local";

  return createServer(async (req: IncomingMessage, res: ServerResponse) => {
    const sendJson = (status: number, body: unknown) => {
      const payload = JSON.stringify(body);
      res.writeHead(status, { "content-type": "application/json" });
      res.end(payload);
    };

    if (req.method === "GET" && req.url === "/healthz") {
      sendJson(200, {
        status: "ok",
        service: "webhook-ingestor",
        git_sha: gitSha,
        build_id: buildId,
        uptime_seconds: Math.floor((Date.now() - startedAt) / 1000)
      });
      return;
    }

    if (req.method === "GET" && req.url === "/readyz") {
      sendJson(200, { status: "ready", queue_depth: 0, queue_capacity: 64 });
      return;
    }

    if (req.method === "POST" && req.url === "/v1/webhooks/events") {
      const chunks: Buffer[] = [];
      for await (const chunk of req) {
        chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
      }
      const raw = Buffer.concat(chunks);
      const ts = String(req.headers["x-webhook-timestamp"] ?? "");
      const sig = String(req.headers["x-webhook-signature"] ?? "");
      const check = verifier.verify(ts, sig, raw);
      if (!check.valid) {
        sendJson(401, { code: "INVALID_SIGNATURE", message: check.reason });
        return;
      }

      const idemKey = String(req.headers["idempotency-key"] ?? "").trim();
      if (!validateIdempotencyKey(idemKey)) {
        sendJson(400, { code: "INVALID_IDEMPOTENCY_KEY", message: "invalid key" });
        return;
      }

      let parsed: { event_id?: string; event_type?: string; source?: string };
      try {
        parsed = JSON.parse(raw.toString("utf8"));
      } catch {
        sendJson(400, { code: "INVALID_JSON", message: "invalid json" });
        return;
      }
      if (!parsed.event_id || !parsed.event_type || !parsed.source) {
        sendJson(400, { code: "VALIDATION_ERROR", message: "missing required fields" });
        return;
      }

      try {
        const { record, created } = store.registerOrGet(
          idemKey,
          parsed.event_id,
          parsed.event_type,
          parsed.source,
          payloadHash(raw)
        );
        sendJson(created ? 202 : 200, { deduplicated: !created, record });
      } catch (err) {
        if (err instanceof PayloadConflictError) {
          sendJson(409, { code: "IDEMPOTENCY_CONFLICT", message: err.message });
          return;
        }
        sendJson(500, { code: "INTERNAL_ERROR", message: "unexpected error" });
      }
      return;
    }

    sendJson(404, { code: "NOT_FOUND", message: "route not found" });
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const port = Number.parseInt(process.env.PORT || "8080", 10);
  buildServer().listen(port, () => {
    console.log(JSON.stringify({ service: "webhook-ingestor", msg: "listening", port }));
  });
}
