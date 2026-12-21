export type EventState = "Received" | "Processing" | "Succeeded" | "DeadLettered";

export interface EventRecord {
  idempotency_key: string;
  event_id: string;
  event_type: string;
  source: string;
  payload_hash: string;
  state: EventState;
  attempts: number;
  replay_count: number;
  created_at: string;
  updated_at: string;
}

export class PayloadConflictError extends Error {}

export class MemoryStore {
  private readonly records = new Map<string, EventRecord>();

  registerOrGet(
    idempotencyKey: string,
    eventId: string,
    eventType: string,
    source: string,
    hash: string
  ): { record: EventRecord; created: boolean } {
    const existing = this.records.get(idempotencyKey);
    if (existing) {
      if (existing.payload_hash !== hash) {
        throw new PayloadConflictError("Idempotency-Key reused with different payload");
      }
      return { record: existing, created: false };
    }
    const now = new Date().toISOString();
    const record: EventRecord = {
      idempotency_key: idempotencyKey,
      event_id: eventId,
      event_type: eventType,
      source,
      payload_hash: hash,
      state: "Received",
      attempts: 0,
      replay_count: 0,
      created_at: now,
      updated_at: now
    };
    this.records.set(idempotencyKey, record);
    return { record, created: true };
  }
}
