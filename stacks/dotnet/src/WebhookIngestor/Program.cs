using System.Collections.Concurrent;
using System.Security.Cryptography;
using System.Text.Json;
using WebhookIngestor.Domain;
using WebhookIngestor.Security;

var builder = WebApplication.CreateBuilder(args);
var app = builder.Build();

var startedAt = DateTimeOffset.UtcNow;
var gitSha = Environment.GetEnvironmentVariable("GIT_SHA") ?? "dev";
var buildId = Environment.GetEnvironmentVariable("BUILD_ID") ?? "local";
var secret = Environment.GetEnvironmentVariable("WEBHOOK_HMAC_SECRET") ?? "local-dev-secret";
var secondary = Environment.GetEnvironmentVariable("WEBHOOK_HMAC_SECRET_SECONDARY");
var verifier = new HmacVerifier(secret, secondary, 300);
var records = new ConcurrentDictionary<string, EventRecord>();

app.MapGet("/healthz", () => Results.Ok(new
{
    status = "ok",
    service = "webhook-ingestor",
    git_sha = gitSha,
    build_id = buildId,
    uptime_seconds = (long)(DateTimeOffset.UtcNow - startedAt).TotalSeconds
}));

app.MapGet("/readyz", () => Results.Ok(new
{
    status = "ready",
    queue_depth = 0,
    queue_capacity = 64
}));

app.MapPost("/v1/webhooks/events", async (HttpRequest req) =>
{
    using var ms = new MemoryStream();
    await req.Body.CopyToAsync(ms);
    var raw = ms.ToArray();

    var ts = req.Headers["X-Webhook-Timestamp"].ToString();
    var sig = req.Headers["X-Webhook-Signature"].ToString();
    var (valid, reason) = verifier.Verify(ts, sig, raw, DateTimeOffset.UtcNow);
    if (!valid)
        return Results.Json(new { code = "INVALID_SIGNATURE", message = reason }, statusCode: 401);

    var idemKey = req.Headers["Idempotency-Key"].ToString().Trim();
    if (string.IsNullOrEmpty(idemKey) || idemKey.Length > 128)
        return Results.BadRequest(new { code = "INVALID_IDEMPOTENCY_KEY", message = "invalid key" });

    using var doc = JsonDocument.Parse(raw);
    var root = doc.RootElement;
    var eventId = root.GetProperty("event_id").GetString() ?? "";
    var eventType = root.GetProperty("event_type").GetString() ?? "";
    var source = root.GetProperty("source").GetString() ?? "";
    var hash = Convert.ToHexString(SHA256.HashData(raw)).ToLowerInvariant();
    var now = DateTimeOffset.UtcNow;

    if (records.TryGetValue(idemKey, out var existing))
    {
        if (!string.Equals(existing.PayloadHash, hash, StringComparison.Ordinal))
            return Results.Conflict(new { code = "IDEMPOTENCY_CONFLICT", message = "payload hash mismatch" });
        return Results.Ok(new { deduplicated = true, record = existing });
    }

    var created = new EventRecord(idemKey, eventId, eventType, source, hash, IdempotencyState.Received, 0, 0, now, now);
    records[idemKey] = created;
    return Results.Accepted($"/v1/events/{idemKey}", new { deduplicated = false, record = created });
});

app.Run();
