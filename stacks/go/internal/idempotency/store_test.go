package idempotency

import (
	"encoding/json"
	"errors"
	"sync"
	"testing"
	"time"
)

func TestDeterministicStateMachineLifecycleAndReplay(t *testing.T) {
	now := time.Unix(1734000000, 0).UTC()
	store := NewMemoryStore(func() time.Time { return now })

	rec, created, err := store.RegisterOrGet(Record{
		IdempotencyKey: "idem-1",
		EventID:        "evt-1",
		EventType:      "order.created",
		Source:         "billing",
		PayloadHash:    "hash-a",
		RawPayload:     json.RawMessage(`{"order_id":"1"}`),
		TraceID:        "0123456789abcdef0123456789abcdef",
	})
	if err != nil || !created || rec.State != StateReceived {
		t.Fatalf("expected created Received record, got rec=%+v created=%v err=%v", rec, created, err)
	}

	// Duplicate with same payload hash returns deduplicated record
	dup, created, err := store.RegisterOrGet(Record{IdempotencyKey: "idem-1", PayloadHash: "hash-a"})
	if err != nil || created || dup.State != StateReceived {
		t.Fatalf("expected deduplicated record, got dup=%+v created=%v err=%v", dup, created, err)
	}

	// Duplicate with different payload hash returns conflict
	if _, _, err := store.RegisterOrGet(Record{IdempotencyKey: "idem-1", PayloadHash: "hash-b"}); !errors.Is(err, ErrPayloadConflict) {
		t.Fatalf("expected ErrPayloadConflict, got %v", err)
	}

	// Received -> Processing -> Received (retry) -> Processing -> DeadLettered -> Received (replay) -> Processing -> Succeeded
	rec, err = store.MarkProcessing("idem-1")
	if err != nil || rec.State != StateProcessing || rec.Attempts != 1 {
		t.Fatalf("expected Processing attempts=1, got %+v err=%v", rec, err)
	}
	rec, err = store.MarkRetry("idem-1", "transient timeout")
	if err != nil || rec.State != StateReceived || rec.LastError != "transient timeout" {
		t.Fatalf("expected Received after retry, got %+v err=%v", rec, err)
	}
	rec, err = store.MarkProcessing("idem-1")
	if err != nil || rec.Attempts != 2 {
		t.Fatalf("expected Processing attempts=2, got %+v err=%v", rec, err)
	}
	rec, err = store.MarkDeadLettered("idem-1", "permanent downstream error")
	if err != nil || rec.State != StateDeadLettered || store.DLQCount() != 1 {
		t.Fatalf("expected DeadLettered with DLQCount=1, got %+v count=%d err=%v", rec, store.DLQCount(), err)
	}

	// Replay transitions DeadLettered -> Received and resets attempts
	rec, err = store.ReplayFromDLQ("idem-1")
	if err != nil || rec.State != StateReceived || rec.Attempts != 0 || rec.ReplayCount != 1 || store.DLQCount() != 0 {
		t.Fatalf("expected replayed Received record, got %+v count=%d err=%v", rec, store.DLQCount(), err)
	}

	if _, err := store.MarkProcessing("idem-1"); err != nil {
		t.Fatalf("unexpected error marking processing: %v", err)
	}
	rec, err = store.MarkSucceeded("idem-1")
	if err != nil || rec.State != StateSucceeded {
		t.Fatalf("expected Succeeded, got %+v err=%v", rec, err)
	}

	// Succeeded is terminal: replay and MarkProcessing must be rejected
	if _, err := store.ReplayFromDLQ("idem-1"); !errors.Is(err, ErrInvalidTransition) {
		t.Fatalf("expected ErrInvalidTransition replaying Succeeded, got %v", err)
	}
	if _, err := store.MarkProcessing("idem-1"); !errors.Is(err, ErrInvalidTransition) {
		t.Fatalf("expected ErrInvalidTransition processing Succeeded, got %v", err)
	}
}

func TestDeleteReceivedOnlyRemovesReceivedRecords(t *testing.T) {
	store := NewMemoryStore(nil)
	if err := store.DeleteReceived("missing"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("expected ErrNotFound for missing key, got %v", err)
	}

	_, created, err := store.RegisterOrGet(Record{
		IdempotencyKey: "rollback-key",
		EventID:        "evt-rb",
		EventType:      "order.created",
		Source:         "billing",
		PayloadHash:    "hash-rb",
		RawPayload:     json.RawMessage(`{}`),
	})
	if err != nil || !created {
		t.Fatalf("unexpected register failure: created=%v err=%v", created, err)
	}

	if err := store.DeleteReceived("rollback-key"); err != nil {
		t.Fatalf("expected DeleteReceived to succeed for Received record, got %v", err)
	}
	if _, err := store.Get("rollback-key"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("expected ErrNotFound after DeleteReceived, got %v", err)
	}

	_, _, _ = store.RegisterOrGet(Record{
		IdempotencyKey: "in-flight-key",
		EventID:        "evt-if",
		EventType:      "order.created",
		Source:         "billing",
		PayloadHash:    "hash-if",
		RawPayload:     json.RawMessage(`{}`),
	})
	if _, err := store.MarkProcessing("in-flight-key"); err != nil {
		t.Fatalf("unexpected MarkProcessing error: %v", err)
	}
	if err := store.DeleteReceived("in-flight-key"); !errors.Is(err, ErrInvalidTransition) {
		t.Fatalf("expected ErrInvalidTransition deleting Processing record, got %v", err)
	}
}

func TestConcurrentRegistrationOnlyCreatesOnce(t *testing.T) {
	store := NewMemoryStore(nil)
	var wg sync.WaitGroup
	createdCount := 0
	var mu sync.Mutex

	for i := 0; i < 32; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, created, err := store.RegisterOrGet(Record{
				IdempotencyKey: "race-key",
				EventID:        "evt-race",
				EventType:      "ping",
				Source:         "test",
				PayloadHash:    "same-hash",
				RawPayload:     json.RawMessage(`{}`),
			})
			if err != nil {
				t.Errorf("unexpected error: %v", err)
				return
			}
			if created {
				mu.Lock()
				createdCount++
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	if createdCount != 1 {
		t.Fatalf("expected exactly 1 creator across 32 goroutines, got %d", createdCount)
	}
}

func TestReplayFromDLQWithSnapshotAndRevertReplay(t *testing.T) {
	now := time.Unix(1734000000, 0).UTC()
	store := NewMemoryStore(func() time.Time { return now })

	if err := store.RevertReplay("missing", Record{}); !errors.Is(err, ErrNotFound) {
		t.Fatalf("expected ErrNotFound for missing key, got %v", err)
	}

	_, _, err := store.RegisterOrGet(Record{
		IdempotencyKey: "idem-revert",
		EventID:        "evt-revert",
		EventType:      "order.failed",
		Source:         "billing",
		PayloadHash:    "hash-revert",
		RawPayload:     json.RawMessage(`{}`),
	})
	if err != nil {
		t.Fatalf("register failed: %v", err)
	}
	if _, err := store.MarkProcessing("idem-revert"); err != nil {
		t.Fatalf("mark processing 1 failed: %v", err)
	}
	if _, err := store.MarkRetry("idem-revert", "err-1"); err != nil {
		t.Fatalf("mark retry failed: %v", err)
	}
	if _, err := store.MarkProcessing("idem-revert"); err != nil {
		t.Fatalf("mark processing 2 failed: %v", err)
	}
	if _, err := store.MarkDeadLettered("idem-revert", "permanent boom"); err != nil {
		t.Fatalf("mark dead lettered failed: %v", err)
	}

	replayed, prev, err := store.ReplayFromDLQWithSnapshot("idem-revert")
	if err != nil {
		t.Fatalf("replay with snapshot failed: %v", err)
	}
	if replayed.State != StateReceived || replayed.Attempts != 0 || replayed.ReplayCount != 1 || replayed.LastError != "" {
		t.Fatalf("unexpected replayed record: %+v", replayed)
	}
	if prev.State != StateDeadLettered || prev.Attempts != 2 || prev.ReplayCount != 0 || prev.LastError != "permanent boom" {
		t.Fatalf("unexpected snapshot record: %+v", prev)
	}

	if err := store.RevertReplay("idem-revert", prev); err != nil {
		t.Fatalf("revert replay failed: %v", err)
	}
	reverted, err := store.Get("idem-revert")
	if err != nil {
		t.Fatalf("get reverted failed: %v", err)
	}
	if reverted.State != StateDeadLettered || reverted.Attempts != 2 || reverted.ReplayCount != 0 || reverted.LastError != "permanent boom" {
		t.Fatalf("expected reverted DeadLettered record with original fields, got %+v", reverted)
	}
	if store.DLQCount() != 1 {
		t.Fatalf("expected DLQCount=1 after revert, got %d", store.DLQCount())
	}

	// Calling RevertReplay when record is no longer Received must fail
	if err := store.RevertReplay("idem-revert", prev); !errors.Is(err, ErrInvalidTransition) {
		t.Fatalf("expected ErrInvalidTransition reverting non-Received record, got %v", err)
	}
}
