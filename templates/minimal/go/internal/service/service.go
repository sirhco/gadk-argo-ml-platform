package service

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const maxBodyBytes = 1 << 20 // 1 MiB

// Config holds minimal service runtime configuration.
type Config struct {
	ListenAddr         string
	ServiceName        string
	GitSHA             string
	BuildID            string
	OTLPEndpoint       string
	OTLPExportInterval time.Duration
	ShutdownTimeout    time.Duration
}

// EchoRequest is a minimal typed domain request payload.
type EchoRequest struct {
	Message string `json:"message"`
}

// ParseEchoRequest validates an EchoRequest payload.
func ParseEchoRequest(raw []byte) (EchoRequest, error) {
	var req EchoRequest
	if err := json.Unmarshal(raw, &req); err != nil {
		return EchoRequest{}, fmt.Errorf("invalid json: %w", err)
	}
	req.Message = strings.TrimSpace(req.Message)
	if req.Message == "" || len(req.Message) > 1024 {
		return EchoRequest{}, errors.New("message must be 1..=1024 characters")
	}
	return req, nil
}

// App encapsulates minimal HTTP routes, readiness state, and OTLP telemetry export.
type App struct {
	cfg        Config
	startedAt  time.Time
	logger     *slog.Logger
	httpClient *http.Client
	ready      atomic.Bool

	mu           sync.Mutex
	requests     uint64
	errorsTotal  uint64
	pendingSpans []map[string]any
}

// NewApp constructs a ready minimal App.
func NewApp(cfg Config, logger *slog.Logger) *App {
	if cfg.ServiceName == "" {
		cfg.ServiceName = "service-starter"
	}
	if logger == nil {
		logger = slog.New(slog.NewJSONHandler(io.Discard, nil))
	}
	a := &App{
		cfg:        cfg,
		startedAt:  time.Now().UTC(),
		logger:     logger.With(slog.String("service", cfg.ServiceName), slog.String("git_sha", cfg.GitSHA), slog.String("build_id", cfg.BuildID)),
		httpClient: &http.Client{Timeout: 3 * time.Second},
	}
	a.ready.Store(true)
	return a
}

// SetDraining flips /readyz to 503 Service Unavailable during graceful shutdown.
func (a *App) SetDraining() {
	a.ready.Store(false)
}

// Handler returns the versioned HTTP handler (/healthz, /readyz, /metrics, POST /v1/echo).
func (a *App) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /healthz", a.handleHealthz)
	mux.HandleFunc("GET /readyz", a.handleReadyz)
	mux.HandleFunc("GET /metrics", a.handleMetrics)
	mux.HandleFunc("POST /v1/echo", a.handleEcho)
	return mux
}

func (a *App) handleHealthz(w http.ResponseWriter, _ *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"status":         "ok",
		"service":        a.cfg.ServiceName,
		"git_sha":        a.cfg.GitSHA,
		"build_id":       a.cfg.BuildID,
		"uptime_seconds": int64(time.Since(a.startedAt).Seconds()),
	})
}

func (a *App) handleReadyz(w http.ResponseWriter, _ *http.Request) {
	if !a.ready.Load() {
		writeJSON(w, http.StatusServiceUnavailable, map[string]any{"status": "draining"})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"status": "ready"})
}

func (a *App) handleMetrics(w http.ResponseWriter, _ *http.Request) {
	a.mu.Lock()
	reqs := a.requests
	errs := a.errorsTotal
	a.mu.Unlock()
	w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	fmt.Fprintf(w, "# HELP service_requests_total Total handled domain requests.\n# TYPE service_requests_total counter\nservice_requests_total %d\n", reqs)
	fmt.Fprintf(w, "# HELP service_errors_total Total domain request errors.\n# TYPE service_errors_total counter\nservice_errors_total %d\n", errs)
}

func (a *App) handleEcho(w http.ResponseWriter, r *http.Request) {
	start := time.Now().UTC()
	traceID := extractOrGenerateTraceID(r.Header.Get("traceparent"))
	spanID := randomHex(8)
	w.Header().Set("traceparent", fmt.Sprintf("00-%s-%s-01", traceID, spanID))

	raw, err := io.ReadAll(io.LimitReader(r.Body, maxBodyBytes+1))
	if err != nil || len(raw) > maxBodyBytes {
		a.recordRequest(true, traceID, spanID, start, "payload_too_large")
		writeJSON(w, http.StatusBadRequest, map[string]string{"code": "INVALID_PAYLOAD", "trace_id": traceID})
		return
	}
	req, err := ParseEchoRequest(raw)
	if err != nil {
		a.recordRequest(true, traceID, spanID, start, err.Error())
		writeJSON(w, http.StatusBadRequest, map[string]string{"code": "VALIDATION_ERROR", "message": err.Error(), "trace_id": traceID})
		return
	}
	a.recordRequest(false, traceID, spanID, start, "")
	a.logger.Info("echo request handled", slog.String("trace_id", traceID), slog.String("span_id", spanID))
	writeJSON(w, http.StatusOK, map[string]string{"message": req.Message, "trace_id": traceID})
}

func (a *App) recordRequest(isErr bool, traceID, spanID string, start time.Time, errMsg string) {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.requests++
	if isErr {
		a.errorsTotal++
	}
	if strings.TrimSpace(a.cfg.OTLPEndpoint) == "" {
		return
	}
	statusCode := 1
	if isErr {
		statusCode = 2
	}
	span := map[string]any{
		"traceId":           traceID,
		"spanId":            spanID,
		"name":              "POST /v1/echo",
		"kind":              2,
		"startTimeUnixNano": fmt.Sprintf("%d", start.UnixNano()),
		"endTimeUnixNano":   fmt.Sprintf("%d", time.Now().UTC().UnixNano()),
		"status":            map[string]any{"code": statusCode, "message": errMsg},
	}
	if len(a.pendingSpans) >= 512 {
		copy(a.pendingSpans, a.pendingSpans[1:])
		a.pendingSpans[len(a.pendingSpans)-1] = span
	} else {
		a.pendingSpans = append(a.pendingSpans, span)
	}
}

// FlushOTLP pushes pending spans (/v1/traces) and current metrics (/v1/metrics) via OTLP/HTTP JSON.
func (a *App) FlushOTLP(ctx context.Context) error {
	endpoint := strings.TrimRight(strings.TrimSpace(a.cfg.OTLPEndpoint), "/")
	if endpoint == "" {
		return nil
	}
	a.mu.Lock()
	spans := a.pendingSpans
	a.pendingSpans = nil
	reqs := a.requests
	errs := a.errorsTotal
	a.mu.Unlock()

	if len(spans) > 0 {
		tracePayload := map[string]any{
			"resourceSpans": []map[string]any{
				{
					"resource": map[string]any{
						"attributes": []map[string]any{{"key": "service.name", "value": map[string]string{"stringValue": a.cfg.ServiceName}}},
					},
					"scopeSpans": []map[string]any{{"scope": map[string]string{"name": a.cfg.ServiceName}, "spans": spans}},
				},
			},
		}
		if err := a.postJSON(ctx, endpoint+"/v1/traces", tracePayload); err != nil {
			return err
		}
	}

	nowNano := fmt.Sprintf("%d", time.Now().UTC().UnixNano())
	startNano := fmt.Sprintf("%d", a.startedAt.UnixNano())
	metricPayload := map[string]any{
		"resourceMetrics": []map[string]any{
			{
				"resource": map[string]any{
					"attributes": []map[string]any{{"key": "service.name", "value": map[string]string{"stringValue": a.cfg.ServiceName}}},
				},
				"scopeMetrics": []map[string]any{
					{
						"scope": map[string]string{"name": a.cfg.ServiceName},
						"metrics": []map[string]any{
							{
								"name": "service_requests_total",
								"sum": map[string]any{
									"aggregationTemporality": 2,
									"isMonotonic":            true,
									"dataPoints":             []map[string]any{{"startTimeUnixNano": startNano, "timeUnixNano": nowNano, "asInt": fmt.Sprintf("%d", reqs)}},
								},
							},
							{
								"name": "service_errors_total",
								"sum": map[string]any{
									"aggregationTemporality": 2,
									"isMonotonic":            true,
									"dataPoints":             []map[string]any{{"startTimeUnixNano": startNano, "timeUnixNano": nowNano, "asInt": fmt.Sprintf("%d", errs)}},
								},
							},
						},
					},
				},
			},
		},
	}
	return a.postJSON(ctx, endpoint+"/v1/metrics", metricPayload)
}

func (a *App) postJSON(ctx context.Context, url string, payload any) error {
	raw, err := json.Marshal(payload)
	if err != nil {
		return err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(raw))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := a.httpClient.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, resp.Body)
	if resp.StatusCode >= 300 {
		return fmt.Errorf("otlp export returned status %d", resp.StatusCode)
	}
	return nil
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func extractOrGenerateTraceID(header string) string {
	parts := strings.Split(strings.TrimSpace(header), "-")
	if len(parts) == 4 && parts[0] == "00" && len(parts[1]) == 32 {
		return parts[1]
	}
	return randomHex(16)
}

func randomHex(n int) string {
	b := make([]byte, n)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}
