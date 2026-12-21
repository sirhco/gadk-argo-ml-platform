package httpapi

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/security"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
	"github.com/production-blueprint/webhook-ingestor/internal/worker"
)

func setupTestServer(t *testing.T) (*httptest.Server, *idempotency.MemoryStore, *worker.Pool, *telemetry.Tracer) {
	t.Helper()
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(16)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "sha-test", "build-77")
	verifier := security.NewVerifier("test-secret", "rotation-secret", 300*time.Second, nil)

	pool := worker.NewPool(worker.PoolConfig{
		WorkerCount:   2,
		QueueCapacity: 16,
		MaxAttempts:   2,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    20 * time.Millisecond,
	}, store, worker.DefaultHandler{}, metrics, tracer, logger)
	pool.Start()

	h := NewHandler(ServerConfig{
		ServiceName: "webhook-ingestor",
		GitSHA:      "sha-test",
		BuildID:     "build-77",
		StartedAt:   time.Now().UTC(),
	}, verifier, store, pool, metrics, tracer, logger)

	ts := httptest.NewServer(h)
	t.Cleanup(func() {
		ts.Close()
		_ = pool.Shutdown(context.Background())
	})
	return ts, store, pool, tracer
}

func TestIntegrationEndToEndWebhookLifecycleAndDLQReplay(t *testing.T) {
	ts, store, pool, tracer := setupTestServer(t)

	// 1. /healthz exposes GIT_SHA and BUILD_ID
	resp, err := http.Get(ts.URL + "/healthz")
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /healthz, got resp=%v err=%v", resp, err)
	}
	var health map[string]any
	_ = json.NewDecoder(resp.Body).Decode(&health)
	resp.Body.Close()
	if health["git_sha"] != "sha-test" || health["build_id"] != "build-77" {
		t.Fatalf("unexpected /healthz body: %+v", health)
	}

	// 2. /readyz reports ready
	resp, err = http.Get(ts.URL + "/readyz")
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /readyz, got resp=%v err=%v", resp, err)
	}
	resp.Body.Close()

	// 3. Valid signed webhook -> 202 Accepted, duplicate -> 200 OK, conflict -> 409 Conflict
	body := []byte(`{"event_id":"evt-int-1","event_type":"invoice.paid","source":"billing","payload":{"amount":4200}}`)
	nowStr := strconv.FormatInt(time.Now().UTC().Unix(), 10)
	sig := security.ComputeSignature("test-secret", nowStr, body)

	postEvent := func(key, tsHeader, sigHeader string, raw []byte) *http.Response {
		req, _ := http.NewRequest(http.MethodPost, ts.URL+"/v1/webhooks/events", bytes.NewReader(raw))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("X-Webhook-Timestamp", tsHeader)
		req.Header.Set("X-Webhook-Signature", sigHeader)
		req.Header.Set("Idempotency-Key", key)
		req.Header.Set("traceparent", "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
		r, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("POST failed: %v", err)
		}
		return r
	}

	r1 := postEvent("idem-int-1", nowStr, sig, body)
	r1.Body.Close()
	if r1.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202, got %d", r1.StatusCode)
	}
	if !strings.HasPrefix(r1.Header.Get("traceparent"), "00-4bf92f3577b34da6a3ce929d0e0e4736-") {
		t.Fatalf("expected propagated traceparent header, got %q", r1.Header.Get("traceparent"))
	}

	rDup := postEvent("idem-int-1", nowStr, sig, body)
	rDup.Body.Close()
	if rDup.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 for duplicate, got %d", rDup.StatusCode)
	}

	otherBody := []byte(`{"event_id":"evt-int-1","event_type":"invoice.paid","source":"billing","payload":{"amount":9999}}`)
	otherSig := security.ComputeSignature("rotation-secret", nowStr, otherBody)
	rConflict := postEvent("idem-int-1", nowStr, otherSig, otherBody)
	rConflict.Body.Close()
	if rConflict.StatusCode != http.StatusConflict {
		t.Fatalf("expected 409 conflict, got %d", rConflict.StatusCode)
	}

	// Wait for async worker to succeed
	waitUntil(t, 2*time.Second, func() bool {
		rec, err := store.Get("idem-int-1")
		return err == nil && rec.State == idempotency.StateSucceeded
	})

	// 4. Permanent failure moves to DLQ, inspect via GET /v1/dlq, replay via POST /v1/dlq/{key}/replay
	permBody := []byte(`{"event_id":"evt-perm-1","event_type":"invoice.paid","source":"billing","payload":{"simulate_failure":"permanent"}}`)
	permSig := security.ComputeSignature("test-secret", nowStr, permBody)
	rPerm := postEvent("idem-perm-1", nowStr, permSig, permBody)
	rPerm.Body.Close()
	if rPerm.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 for perm event, got %d", rPerm.StatusCode)
	}

	waitUntil(t, 2*time.Second, func() bool {
		rec, err := store.Get("idem-perm-1")
		return err == nil && rec.State == idempotency.StateDeadLettered
	})

	dlqResp, err := http.Get(ts.URL + "/v1/dlq")
	if err != nil || dlqResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /v1/dlq, got resp=%v err=%v", dlqResp, err)
	}
	var dlqList struct {
		Count int `json:"count"`
	}
	_ = json.NewDecoder(dlqResp.Body).Decode(&dlqList)
	dlqResp.Body.Close()
	if dlqList.Count != 1 {
		t.Fatalf("expected 1 DLQ item, got %d", dlqList.Count)
	}

	replayResp, err := http.Post(ts.URL+"/v1/dlq/idem-perm-1/replay", "application/json", nil)
	if err != nil || replayResp.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 on replay, got resp=%v err=%v", replayResp, err)
	}
	replayResp.Body.Close()

	// 5. /metrics exposes Prometheus counters & tracer recorded spans
	metricsResp, err := http.Get(ts.URL + "/metrics")
	if err != nil || metricsResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /metrics")
	}
	metricsRaw, _ := io.ReadAll(metricsResp.Body)
	metricsResp.Body.Close()
	if !strings.Contains(string(metricsRaw), "webhook_events_received_total") {
		t.Fatalf("expected Prometheus metrics output, got:\n%s", string(metricsRaw))
	}
	if len(tracer.RecordedSpans()) == 0 {
		t.Fatal("expected recorded OpenTelemetry spans")
	}

	// 6. Graceful shutdown flips /readyz to 503
	if err := pool.Shutdown(context.Background()); err != nil {
		t.Fatalf("pool shutdown failed: %v", err)
	}
	readyAfter, err := http.Get(ts.URL + "/readyz")
	if err != nil || readyAfter.StatusCode != http.StatusServiceUnavailable {
		t.Fatalf("expected 503 on /readyz after shutdown, got resp=%v err=%v", readyAfter, err)
	}
	readyAfter.Body.Close()
}

func TestQueueFullRollbackAllowsUpstreamRetry(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(1)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "sha-test", "build-77")
	verifier := security.NewVerifier("test-secret", "", 300*time.Second, nil)

	entered := make(chan struct{}, 1)
	release := make(chan struct{})
	var releaseOnce sync.Once
	closeRelease := func() { releaseOnce.Do(func() { close(release) }) }
	blockingHandler := worker.HandlerFunc(func(ctx context.Context, rec idempotency.Record) error {
		if rec.IdempotencyKey == "idem-blocker-1" {
			select {
			case entered <- struct{}{}:
			default:
			}
			<-release
		}
		return nil
	})

	pool := worker.NewPool(worker.PoolConfig{
		WorkerCount:   1,
		QueueCapacity: 1,
		MaxAttempts:   1,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    10 * time.Millisecond,
	}, store, blockingHandler, metrics, tracer, logger)
	pool.Start()
	defer func() {
		closeRelease()
		_ = pool.Shutdown(context.Background())
	}()

	h := NewHandler(ServerConfig{ServiceName: "webhook-ingestor", GitSHA: "sha", BuildID: "1"}, verifier, store, pool, metrics, tracer, logger)
	ts := httptest.NewServer(h)
	defer ts.Close()

	nowStr := strconv.FormatInt(time.Now().UTC().Unix(), 10)
	send := func(key, eventID string) *http.Response {
		body := []byte(`{"event_id":"` + eventID + `","event_type":"invoice.paid","source":"billing","payload":{"amount":50}}`)
		sig := security.ComputeSignature("test-secret", nowStr, body)
		req, _ := http.NewRequest(http.MethodPost, ts.URL+"/v1/webhooks/events", bytes.NewReader(body))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("X-Webhook-Timestamp", nowStr)
		req.Header.Set("X-Webhook-Signature", sig)
		req.Header.Set("Idempotency-Key", key)
		r, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("POST failed: %v", err)
		}
		return r
	}

	// Occupy the single worker goroutine
	r1 := send("idem-blocker-1", "evt-b1")
	r1.Body.Close()
	if r1.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 for blocker-1, got %d", r1.StatusCode)
	}
	<-entered

	// Fill the 1-slot bounded queue
	r2 := send("idem-blocker-2", "evt-b2")
	r2.Body.Close()
	if r2.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 for blocker-2, got %d", r2.StatusCode)
	}

	// Third event hits QUEUE_SATURATED -> 503 and rolls back idempotency record
	r503 := send("idem-503-retry", "evt-retry-503")
	r503.Body.Close()
	if r503.StatusCode != http.StatusServiceUnavailable {
		t.Fatalf("expected 503 when queue full, got %d", r503.StatusCode)
	}

	// Release worker and verify upstream retry with the exact same Idempotency-Key is accepted and succeeds
	closeRelease()
	waitUntil(t, 2*time.Second, func() bool { return pool.QueueDepth() == 0 })

	rRetry := send("idem-503-retry", "evt-retry-503")
	rRetry.Body.Close()
	if rRetry.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 Accepted on retry after 503 rollback, got %d", rRetry.StatusCode)
	}
	waitUntil(t, 2*time.Second, func() bool {
		rec, err := store.Get("idem-503-retry")
		return err == nil && rec.State == idempotency.StateSucceeded
	})
}

func FuzzParseWebhookEnvelope(f *testing.F) {
	f.Add([]byte(`{"event_id":"evt-1","event_type":"order.created","source":"billing","payload":{"id":1}}`))
	f.Add([]byte(`{`))
	f.Fuzz(func(t *testing.T, raw []byte) {
		env, err := ParseWebhookEnvelope(raw)
		if err == nil {
			if env.EventID == "" || env.EventType == "" || env.Source == "" {
				t.Fatalf("validated envelope had empty required fields: %+v", env)
			}
		}
	})
}

func waitUntil(t *testing.T, timeout time.Duration, pred func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if pred() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("condition not satisfied before timeout")
}
