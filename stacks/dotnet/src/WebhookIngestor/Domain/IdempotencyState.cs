namespace WebhookIngestor.Domain;

public enum IdempotencyState
{
    Received,
    Processing,
    Succeeded,
    DeadLettered
}

public sealed record EventRecord(
    string IdempotencyKey,
    string EventId,
    string EventType,
    string Source,
    string PayloadHash,
    IdempotencyState State,
    int Attempts,
    int ReplayCount,
    DateTimeOffset CreatedAt,
    DateTimeOffset UpdatedAt);
