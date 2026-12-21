package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strings"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/security"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
	"github.com/production-blueprint/webhook-ingestor/internal/worker"
)

const maxBodyBytes = 1 << 20 // 1 MiB

// ServerConfig holds immutable metadata surfaced on /healthz.
type ServerConfig struct {
	ServiceName string
	GitSHA      string
	BuildID     string
	StartedAt   time.Time
}

// WebhookEnvelope models the canonical JSON request body for POST /v1/webhooks/events.
type WebhookEnvelope struct {
	EventID   string          `json:"event_id"`
	EventType string          `json:"event_type"`
	Source    string          `json:"source"`
	Payload   json.RawMessage `json:"payload"`
}

// ParseWebhookEnvelope validates the canonical webhook JSON envelope.
func ParseWebhookEnvelope(raw []byte) (WebhookEnvelope, error) {
	var env WebhookEnvelope
	if err := json.Unmarshal(raw, &env); err != nil {
		return WebhookEnvelope{}, fmt.Errorf("invalid json: %w", err)
	}
	env.EventID = strings.TrimSpace(env.EventID)
	env.EventType = strings.TrimSpace(env.EventType)
	env.Source = strings.TrimSpace(env.Source)
	if env.EventID == "" || len(env.EventID) > 128 {
		return WebhookEnvelope{}, errors.New("event_id must be 1..=128 characters")
	}
	if env.EventType == "" || len(env.EventType) > 128 {
		return WebhookEnvelope{}, errors.New("event_type must be 1..=128 characters")
	}
	if env.Source == "" || len(env.Source) > 128 {
		return WebhookEnvelope{}, errors.New("source must be 1..=128 characters")
	}
	var payloadObj map[string]any
	if len(env.Payload) == 0 || json.Unmarshal(env.Payload, &payloadObj) != nil || payloadObj == nil {
		return WebhookEnvelope{}, errors.New("payload must be a non-null JSON object")
	}
	return env, nil
}

type server struct {
	cfg      ServerConfig
	verifier *security.Verifier
	store    idempotency.Store
	pool     *worker.Pool
	metrics  *telemetry.Metrics
	tracer   *telemetry.Tracer
	logger   *slog.Logger
}

// NewHandler constructs the versioned HTTP handler conforming to api/openapi.yaml.
func NewHandler(
	cfg ServerConfig,
	verifier *security.Verifier,
	store idempotency.Store,
	pool *worker.Pool,
	metrics *telemetry.Metrics,
	tracer *telemetry.Tracer,
	logger *slog.Logger,
) http.Handler {
	if cfg.StartedAt.IsZero() {
		cfg.StartedAt = time.Now().UTC()
	}
	s := &server{
		cfg:      cfg,
		verifier: verifier,
		store:    store,
		pool:     pool,
		metrics:  metrics,
		tracer:   tracer,
		logger:   logger,
	}

	mux := http.NewServeMux()
	mux.HandleFunc("POST /v1/webhooks/events", s.handleIngest)
	mux.HandleFunc("GET /v1/events/{idempotency_key}", s.handleGetEvent)
	mux.HandleFunc("GET /v1/dlq", s.handleListDLQ)
	mux.HandleFunc("POST /v1/dlq/{idempotency_key}/replay", s.handleReplayDLQ)
	mux.HandleFunc("GET /healthz", s.handleHealthz)
	mux.HandleFunc("GET /readyz", s.handleReadyz)
	mux.HandleFunc("GET /metrics", s.handleMetrics)

	return s.traceMiddleware(mux)
}

func (s *server) traceMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		tc, ok := telemetry.ParseTraceparent(r.Header.Get("traceparent"))
		if !ok {
			tc = telemetry.NewTraceContext()
		}
		ctx := telemetry.WithTraceContext(r.Context(), tc)
		spanCtx, endSpan := s.tracer.StartSpan(ctx, r.Method+" "+r.URL.Path, map[string]string{
			"http.method": r.Method,
			"http.target": r.URL.Path,
		})
		defer endSpan(nil)

		w.Header().Set("traceparent", telemetry.FormatTraceparent(telemetry.FromContext(spanCtx)))
		next.ServeHTTP(w, r.WithContext(spanCtx))
	})
}

func (s *server) handleIngest(w http.ResponseWriter, r *http.Request) {
	ctx := r.Context()
	if !s.pool.IsReady() {
		s.metrics.IncReceived("rejected_overloaded")
		writeError(w, ctx, http.StatusServiceUnavailable, "SERVICE_DRAINING", "service is draining")
		return
	}

	limited := io.LimitReader(r.Body, maxBodyBytes+1)
	raw, err := io.ReadAll(limited)
	if err != nil {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "READ_ERROR", "unable to read request body")
		return
	}
	if len(raw) > maxBodyBytes {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "PAYLOAD_TOO_LARGE", "payload exceeds 1 MiB limit")
		return
	}

	reason, verifyErr := s.verifier.Verify(
		r.Header.Get("X-Webhook-Timestamp"),
		r.Header.Get("X-Webhook-Signature"),
		raw,
	)
	if verifyErr != nil {
		s.metrics.IncSignatureFailure(reason)
		if reason == "expired_timestamp" || reason == "future_timestamp" {
			s.metrics.IncReceived("rejected_replay")
		} else {
			s.metrics.IncReceived("rejected_signature")
		}
		telemetry.LogWithEvent(ctx, s.logger, "", "").Warn("webhook signature verification failed", slog.String("reason", reason))
		writeError(w, ctx, http.StatusUnauthorized, "INVALID_SIGNATURE", "authentication failed: "+reason)
		return
	}

	idemKey := strings.TrimSpace(r.Header.Get("Idempotency-Key"))
	if err := security.ValidateIdempotencyKey(idemKey); err != nil {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "INVALID_IDEMPOTENCY_KEY", err.Error())
		return
	}

	env, err := ParseWebhookEnvelope(raw)
	if err != nil {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "VALIDATION_ERROR", err.Error())
		return
	}

	tc := telemetry.FromContext(ctx)
	rec, created, err := s.store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: idemKey,
		EventID:        env.EventID,
		EventType:      env.EventType,
		Source:         env.Source,
		PayloadHash:    security.PayloadHash(raw),
		TraceID:        tc.TraceID,
		RawPayload:     env.Payload,
	})
	if err != nil {
		if errors.Is(err, idempotency.ErrPayloadConflict) {
			s.metrics.IncReceived("conflict")
			writeError(w, ctx, http.StatusConflict, "IDEMPOTENCY_CONFLICT", err.Error())
			return
		}
		s.metrics.IncStoreError("put")
		writeError(w, ctx, http.StatusInternalServerError, "STORE_ERROR", "failed to persist event")
		return
	}

	log := telemetry.LogWithEvent(ctx, s.logger, rec.EventID, rec.IdempotencyKey)
	if !created {
		s.metrics.IncReceived("duplicate")
		log.Info("duplicate webhook deduplicated")
		writeJSON(w, http.StatusOK, map[string]any{"deduplicated": true, "record": rec})
		return
	}

	if err := s.pool.Enqueue(ctx, rec.IdempotencyKey); err != nil {
		_ = s.store.DeleteReceived(rec.IdempotencyKey)
		s.metrics.IncReceived("rejected_overloaded")
		if errors.Is(err, worker.ErrQueueFull) || errors.Is(err, worker.ErrPoolDraining) {
			writeError(w, ctx, http.StatusServiceUnavailable, "QUEUE_SATURATED", err.Error())
			return
		}
		writeError(w, ctx, http.StatusInternalServerError, "ENQUEUE_ERROR", err.Error())
		return
	}

	s.metrics.IncReceived("accepted")
	log.Info("webhook event accepted and queued")
	writeJSON(w, http.StatusAccepted, map[string]any{"deduplicated": false, "record": rec})
}

func (s *server) handleGetEvent(w http.ResponseWriter, r *http.Request) {
	key := r.PathValue("idempotency_key")
	rec, err := s.store.Get(key)
	if err != nil {
		if errors.Is(err, idempotency.ErrNotFound) {
			writeError(w, r.Context(), http.StatusNotFound, "NOT_FOUND", "event not found")
			return
		}
		s.metrics.IncStoreError("get")
		writeError(w, r.Context(), http.StatusInternalServerError, "STORE_ERROR", "store read failed")
		return
	}
	writeJSON(w, http.StatusOK, rec)
}

func (s *server) handleListDLQ(w http.ResponseWriter, _ *http.Request) {
	items := s.store.ListDLQ()
	writeJSON(w, http.StatusOK, map[string]any{
		"count": len(items),
		"items": items,
	})
}

func (s *server) handleReplayDLQ(w http.ResponseWriter, r *http.Request) {
	key := r.PathValue("idempotency_key")
	rec, err := s.pool.Replay(r.Context(), key)
	if err != nil {
		switch {
		case errors.Is(err, idempotency.ErrNotFound):
			writeError(w, r.Context(), http.StatusNotFound, "NOT_FOUND", "event not found")
		case errors.Is(err, idempotency.ErrInvalidTransition):
			writeError(w, r.Context(), http.StatusConflict, "INVALID_STATE", "only DeadLettered events may be replayed")
		case errors.Is(err, worker.ErrQueueFull), errors.Is(err, worker.ErrPoolDraining):
			writeError(w, r.Context(), http.StatusServiceUnavailable, "QUEUE_SATURATED", err.Error())
		default:
			writeError(w, r.Context(), http.StatusInternalServerError, "REPLAY_ERROR", err.Error())
		}
		return
	}
	telemetry.LogWithEvent(r.Context(), s.logger, rec.EventID, rec.IdempotencyKey).Info("dead-lettered event replayed", slog.Int("replay_count", rec.ReplayCount))
	writeJSON(w, http.StatusAccepted, rec)
}

func (s *server) handleHealthz(w http.ResponseWriter, _ *http.Request) {
	uptime := int64(time.Since(s.cfg.StartedAt).Seconds())
	if uptime < 0 {
		uptime = 0
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"status":         "ok",
		"service":        s.cfg.ServiceName,
		"git_sha":        s.cfg.GitSHA,
		"build_id":       s.cfg.BuildID,
		"uptime_seconds": uptime,
	})
}

func (s *server) handleReadyz(w http.ResponseWriter, _ *http.Request) {
	ready := s.pool.IsReady()
	statusCode := http.StatusOK
	statusLabel := "ready"
	if !ready {
		statusCode = http.StatusServiceUnavailable
		statusLabel = "draining"
	}
	writeJSON(w, statusCode, map[string]any{
		"status":         statusLabel,
		"queue_depth":    s.pool.QueueDepth(),
		"queue_capacity": s.pool.QueueCapacity(),
	})
}

func (s *server) handleMetrics(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	_, _ = io.WriteString(w, s.metrics.RenderPrometheus())
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeError(w http.ResponseWriter, ctx context.Context, status int, code, msg string) {
	writeJSON(w, status, map[string]string{
		"code":     code,
		"message":  msg,
		"trace_id": telemetry.FromContext(ctx).TraceID,
	})
}
