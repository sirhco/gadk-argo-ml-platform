package worker

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
)

func TestBackoffDelayBoundsAndJitter(t *testing.T) {
	d1 := BackoffDelay(1, 50*time.Millisecond, 500*time.Millisecond, func(n int64) int64 { return n / 2 })
	if d1 != 25*time.Millisecond {
		t.Fatalf("expected 25ms, got %v", d1)
	}
	dCap := BackoffDelay(10, 50*time.Millisecond, 500*time.Millisecond, func(n int64) int64 { return n })
	if dCap != 500*time.Millisecond {
		t.Fatalf("expected capped 500ms, got %v", dCap)
	}
}

func TestPoolRetryThenSucceedAndDeadLetterThenReplay(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(16)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "test", "1")

	var failPerm atomic.Bool
	failPerm.Store(true)
	handler := HandlerFunc(func(ctx context.Context, rec idempotency.Record) error {
		if rec.IdempotencyKey == "transient-key" && rec.Attempts == 1 {
			return errors.New("temporary blip")
		}
		if rec.IdempotencyKey == "dlq-key" && failPerm.Load() {
			return errors.New("downstream unavailable")
		}
		return nil
	})

	pool := NewPool(PoolConfig{
		WorkerCount:   2,
		QueueCapacity: 16,
		MaxAttempts:   3,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    20 * time.Millisecond,
	}, store, handler, metrics, tracer, logger)
	pool.Start()
	defer func() {
		_ = pool.Shutdown(context.Background())
	}()

	_, _, _ = store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: "transient-key",
		EventID:        "evt-t",
		EventType:      "order.updated",
		Source:         "orders",
		PayloadHash:    "h1",
		RawPayload:     json.RawMessage(`{}`),
	})
	_, _, _ = store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: "dlq-key",
		EventID:        "evt-d",
		EventType:      "order.failed",
		Source:         "orders",
		PayloadHash:    "h2",
		RawPayload:     json.RawMessage(`{}`),
	})

	if err := pool.Enqueue(context.Background(), "transient-key"); err != nil {
		t.Fatalf("enqueue transient-key failed: %v", err)
	}
	if err := pool.Enqueue(context.Background(), "dlq-key"); err != nil {
		t.Fatalf("enqueue dlq-key failed: %v", err)
	}

	waitForState(t, store, "transient-key", idempotency.StateSucceeded, 2*time.Second)
	waitForState(t, store, "dlq-key", idempotency.StateDeadLettered, 2*time.Second)

	// Downstream recovers; replay from DLQ should succeed
	failPerm.Store(false)
	replayed, err := pool.Replay(context.Background(), "dlq-key")
	if err != nil {
		t.Fatalf("expected replay to succeed, got %v", err)
	}
	if replayed.ReplayCount != 1 {
		t.Fatalf("expected ReplayCount=1, got %d", replayed.ReplayCount)
	}
	waitForState(t, store, "dlq-key", idempotency.StateSucceeded, 2*time.Second)
}

func TestPoolBackpressureWhenQueueFull(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(1)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "test", "1")

	pool := NewPool(PoolConfig{
		WorkerCount:   1,
		QueueCapacity: 1,
		MaxAttempts:   1,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    10 * time.Millisecond,
	}, store, DefaultHandler{}, metrics, tracer, logger)
	// Intentionally do not call Start() so queue stays full
	if err := pool.Enqueue(context.Background(), "k1"); err != nil {
		t.Fatalf("first enqueue should succeed, got %v", err)
	}
	if err := pool.Enqueue(context.Background(), "k2"); !errors.Is(err, ErrQueueFull) {
		t.Fatalf("expected ErrQueueFull, got %v", err)
	}
}

func TestPoolReplayRollbackPreservesRecordAndMetrics(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(1)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "test", "1")

	pool := NewPool(PoolConfig{
		WorkerCount:   1,
		QueueCapacity: 1,
		MaxAttempts:   2,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    10 * time.Millisecond,
	}, store, DefaultHandler{}, metrics, tracer, logger)
	// Do not call Start() so queue stays deterministically full after blocker enqueue.
	if err := pool.Enqueue(context.Background(), "blocker"); err != nil {
		t.Fatalf("blocker enqueue failed: %v", err)
	}

	_, _, err := store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: "idem-dlq-full",
		EventID:        "evt-dlq",
		EventType:      "order.failed",
		Source:         "billing",
		PayloadHash:    "hash-dlq",
		RawPayload:     json.RawMessage(`{}`),
	})
	if err != nil {
		t.Fatalf("register failed: %v", err)
	}
	_, _ = store.MarkProcessing("idem-dlq-full")
	_, _ = store.MarkRetry("idem-dlq-full", "err-1")
	_, _ = store.MarkProcessing("idem-dlq-full")
	_, _ = store.MarkDeadLettered("idem-dlq-full", "original failure")

	if _, err := pool.Replay(context.Background(), "idem-dlq-full"); !errors.Is(err, ErrQueueFull) {
		t.Fatalf("expected ErrQueueFull, got %v", err)
	}

	rec, err := store.Get("idem-dlq-full")
	if err != nil {
		t.Fatalf("get failed: %v", err)
	}
	if rec.State != idempotency.StateDeadLettered || rec.Attempts != 2 || rec.ReplayCount != 0 || rec.LastError != "original failure" {
		t.Fatalf("expected rolled-back DeadLettered record with original counters/error, got %+v", rec)
	}

	prom := metrics.RenderPrometheus()
	if strings.Contains(prom, `outcome="replayed"`) {
		t.Fatalf("expected replayed metric not to be incremented on rollback, got:\n%s", prom)
	}
	if !strings.Contains(prom, "webhook_dlq_depth 1") {
		t.Fatalf("expected webhook_dlq_depth 1, got:\n%s", prom)
	}
}

func TestPoolGracefulShutdownDrainsAndRejectsNewWork(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(4)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "test", "1")

	pool := NewPool(PoolConfig{
		WorkerCount:   1,
		QueueCapacity: 4,
		MaxAttempts:   2,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    10 * time.Millisecond,
	}, store, DefaultHandler{}, metrics, tracer, logger)

	if pool.IsReady() {
		t.Fatal("expected pool not ready before Start")
	}
	if pool.QueueCapacity() != 4 {
		t.Fatalf("expected QueueCapacity=4, got %d", pool.QueueCapacity())
	}

	pool.Start()
	if !pool.IsReady() {
		t.Fatal("expected pool ready after Start")
	}

	_, _, _ = store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: "drain-key",
		EventID:        "evt-drain",
		EventType:      "invoice.paid",
		Source:         "billing",
		PayloadHash:    "h-drain",
		RawPayload:     json.RawMessage(`{"simulate_failure":"transient_once"}`),
	})
	if err := pool.Enqueue(context.Background(), "drain-key"); err != nil {
		t.Fatalf("enqueue failed: %v", err)
	}

	if err := pool.Shutdown(context.Background()); err != nil {
		t.Fatalf("shutdown failed: %v", err)
	}
	if pool.IsReady() {
		t.Fatal("expected pool not ready after Shutdown")
	}
	if err := pool.Enqueue(context.Background(), "after-shutdown"); !errors.Is(err, ErrPoolDraining) {
		t.Fatalf("expected ErrPoolDraining after Shutdown, got %v", err)
	}
	rec, err := store.Get("drain-key")
	if err != nil || rec.State != idempotency.StateSucceeded || rec.Attempts != 2 {
		t.Fatalf("expected drained event to succeed on attempt 2, got rec=%+v err=%v", rec, err)
	}
}

func waitForState(t *testing.T, store idempotency.Store, key string, want idempotency.State, timeout time.Duration) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		rec, err := store.Get(key)
		if err == nil && rec.State == want {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	rec, _ := store.Get(key)
	t.Fatalf("timed out waiting for key=%q state=%q (last=%+v)", key, want, rec)
}
