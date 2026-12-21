package telemetry

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"sort"
	"strings"
	"sync"
	"time"
)

type traceCtxKey struct{}

// TraceContext models W3C TraceContext fields propagated across requests and workers.
type TraceContext struct {
	TraceID string
	SpanID  string
	Sampled bool
}

// ParseTraceparent parses a W3C traceparent header (00-<32hex>-<16hex>-<2hex>).
func ParseTraceparent(header string) (TraceContext, bool) {
	parts := strings.Split(strings.TrimSpace(header), "-")
	if len(parts) != 4 || parts[0] != "00" {
		return TraceContext{}, false
	}
	if !isLowerHex(parts[1], 32) || !isLowerHex(parts[2], 16) || !isLowerHex(parts[3], 2) {
		return TraceContext{}, false
	}
	if strings.Count(parts[1], "0") == 32 || strings.Count(parts[2], "0") == 16 {
		return TraceContext{}, false
	}
	flags, err := hex.DecodeString(parts[3])
	if err != nil || len(flags) != 1 {
		return TraceContext{}, false
	}
	return TraceContext{
		TraceID: parts[1],
		SpanID:  parts[2],
		Sampled: (flags[0] & 0x01) == 1,
	}, true
}

// FormatTraceparent renders a TraceContext into W3C traceparent header format.
func FormatTraceparent(tc TraceContext) string {
	flags := "00"
	if tc.Sampled {
		flags = "01"
	}
	return fmt.Sprintf("00-%s-%s-%s", tc.TraceID, tc.SpanID, flags)
}

// NewTraceContext creates a fresh random W3C TraceContext.
func NewTraceContext() TraceContext {
	return TraceContext{
		TraceID: randomHex(16),
		SpanID:  randomHex(8),
		Sampled: true,
	}
}

// WithTraceContext attaches a TraceContext to ctx.
func WithTraceContext(ctx context.Context, tc TraceContext) context.Context {
	return context.WithValue(ctx, traceCtxKey{}, tc)
}

// FromContext returns the TraceContext stored in ctx or generates a new one.
func FromContext(ctx context.Context) TraceContext {
	if tc, ok := ctx.Value(traceCtxKey{}).(TraceContext); ok && tc.TraceID != "" {
		return tc
	}
	return NewTraceContext()
}

func isLowerHex(s string, expectedLen int) bool {
	if len(s) != expectedLen {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')) {
			return false
		}
	}
	return true
}

func randomHex(numBytes int) string {
	b := make([]byte, numBytes)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

// NewJSONLogger constructs a structured JSON logger with immutable service/build fields.
func NewJSONLogger(w io.Writer, service, gitSHA, buildID string) *slog.Logger {
	h := slog.NewJSONHandler(w, &slog.HandlerOptions{Level: slog.LevelInfo})
	return slog.New(h).With(
		slog.String("service", service),
		slog.String("git_sha", gitSHA),
		slog.String("build_id", buildID),
	)
}

// LogWithEvent attaches canonical correlation fields (trace_id, span_id, event_id, idempotency_key).
func LogWithEvent(ctx context.Context, logger *slog.Logger, eventID, idempotencyKey string) *slog.Logger {
	tc := FromContext(ctx)
	return logger.With(
		slog.String("trace_id", tc.TraceID),
		slog.String("span_id", tc.SpanID),
		slog.String("event_id", eventID),
		slog.String("idempotency_key", idempotencyKey),
	)
}

const maxBufferedSpans = 512

// SpanRecord captures an OpenTelemetry-compatible span for in-memory inspection and OTLP/HTTP export.
type SpanRecord struct {
	TraceID      string
	SpanID       string
	ParentSpanID string
	Name         string
	StartTime    time.Time
	EndTime      time.Time
	Attributes   map[string]string
	Error        string
}

// Tracer records spans and optionally exports them via OTLP/HTTP JSON (/v1/traces).
type Tracer struct {
	serviceName  string
	otlpEndpoint string
	httpClient   *http.Client

	mu       sync.Mutex
	recorded []SpanRecord
	pending  []SpanRecord
}

// NewTracer constructs a Tracer; when otlpEndpoint is empty, spans remain in-memory only.
func NewTracer(serviceName, otlpEndpoint string) *Tracer {
	return &Tracer{
		serviceName:  serviceName,
		otlpEndpoint: strings.TrimRight(strings.TrimSpace(otlpEndpoint), "/"),
		httpClient:   &http.Client{Timeout: 3 * time.Second},
	}
}

// StartSpan creates a child span on ctx and returns the updated ctx and completion callback.
func (t *Tracer) StartSpan(ctx context.Context, name string, attrs map[string]string) (context.Context, func(error)) {
	parent := FromContext(ctx)
	child := TraceContext{
		TraceID: parent.TraceID,
		SpanID:  randomHex(8),
		Sampled: parent.Sampled,
	}
	start := time.Now().UTC()
	copiedAttrs := make(map[string]string, len(attrs))
	for k, v := range attrs {
		copiedAttrs[k] = v
	}
	ctx = WithTraceContext(ctx, child)
	return ctx, func(err error) {
		rec := SpanRecord{
			TraceID:      child.TraceID,
			SpanID:       child.SpanID,
			ParentSpanID: parent.SpanID,
			Name:         name,
			StartTime:    start,
			EndTime:      time.Now().UTC(),
			Attributes:   copiedAttrs,
		}
		if err != nil {
			rec.Error = err.Error()
		}
		t.mu.Lock()
		if len(t.recorded) >= maxBufferedSpans {
			copy(t.recorded, t.recorded[1:])
			t.recorded[len(t.recorded)-1] = rec
		} else {
			t.recorded = append(t.recorded, rec)
		}
		if t.otlpEndpoint != "" {
			if len(t.pending) >= maxBufferedSpans {
				copy(t.pending, t.pending[1:])
				t.pending[len(t.pending)-1] = rec
			} else {
				t.pending = append(t.pending, rec)
			}
		}
		t.mu.Unlock()
	}
}

// RecordedSpans returns a snapshot of recorded spans for diagnostics and tests.
func (t *Tracer) RecordedSpans() []SpanRecord {
	t.mu.Lock()
	defer t.mu.Unlock()
	out := make([]SpanRecord, len(t.recorded))
	copy(out, t.recorded)
	return out
}

// Flush exports any pending spans to the configured OTLP/HTTP collector endpoint.
func (t *Tracer) Flush(ctx context.Context) error {
	if t.otlpEndpoint == "" {
		return nil
	}
	t.mu.Lock()
	batch := t.pending
	t.pending = nil
	t.mu.Unlock()
	if len(batch) == 0 {
		return nil
	}

	otlpSpans := make([]map[string]any, 0, len(batch))
	for _, s := range batch {
		attrs := make([]map[string]any, 0, len(s.Attributes))
		for k, v := range s.Attributes {
			attrs = append(attrs, map[string]any{
				"key":   k,
				"value": map[string]string{"stringValue": v},
			})
		}
		statusCode := 1
		if s.Error != "" {
			statusCode = 2
		}
		otlpSpans = append(otlpSpans, map[string]any{
			"traceId":           s.TraceID,
			"spanId":            s.SpanID,
			"parentSpanId":      s.ParentSpanID,
			"name":              s.Name,
			"kind":              2,
			"startTimeUnixNano": fmt.Sprintf("%d", s.StartTime.UnixNano()),
			"endTimeUnixNano":   fmt.Sprintf("%d", s.EndTime.UnixNano()),
			"attributes":        attrs,
			"status":            map[string]any{"code": statusCode, "message": s.Error},
		})
	}
	payload := map[string]any{
		"resourceSpans": []map[string]any{
			{
				"resource": map[string]any{
					"attributes": []map[string]any{
						{"key": "service.name", "value": map[string]string{"stringValue": t.serviceName}},
					},
				},
				"scopeSpans": []map[string]any{
					{
						"scope": map[string]string{"name": "webhook-ingestor"},
						"spans": otlpSpans,
					},
				},
			},
		},
	}
	return postOTLPJSON(ctx, t.httpClient, t.otlpEndpoint+"/v1/traces", payload)
}

// Shutdown flushes any pending spans to the configured OTLP/HTTP collector endpoint.
func (t *Tracer) Shutdown(ctx context.Context) error {
	return t.Flush(ctx)
}

func postOTLPJSON(ctx context.Context, client *http.Client, url string, payload any) error {
	raw, err := json.Marshal(payload)
	if err != nil {
		return err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(raw))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := client.Do(req)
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

var durationBuckets = []float64{0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5}

// Metrics stores race-safe Prometheus/OpenTelemetry-aligned metrics.
type Metrics struct {
	mu             sync.Mutex
	startedAt      time.Time
	httpClient     *http.Client
	received       map[string]uint64
	processed      map[string]uint64
	signatureFails map[string]uint64
	storeErrors    map[string]uint64
	dlqDepth       int
	queueDepth     int
	queueCapacity  int
	bucketCounts   []uint64
	durationSum    float64
	durationCount  uint64
}

// NewMetrics initializes Metrics with the configured bounded queue capacity.
func NewMetrics(queueCapacity int) *Metrics {
	return &Metrics{
		startedAt:      time.Now().UTC(),
		httpClient:     &http.Client{Timeout: 3 * time.Second},
		received:       make(map[string]uint64),
		processed:      make(map[string]uint64),
		signatureFails: make(map[string]uint64),
		storeErrors:    make(map[string]uint64),
		queueCapacity:  queueCapacity,
		bucketCounts:   make([]uint64, len(durationBuckets)),
	}
}

func (m *Metrics) IncReceived(status string) {
	m.mu.Lock()
	m.received[status]++
	m.mu.Unlock()
}

func (m *Metrics) IncProcessed(outcome string) {
	m.mu.Lock()
	m.processed[outcome]++
	m.mu.Unlock()
}

func (m *Metrics) IncSignatureFailure(reason string) {
	m.mu.Lock()
	m.signatureFails[reason]++
	m.mu.Unlock()
}

func (m *Metrics) IncStoreError(operation string) {
	m.mu.Lock()
	m.storeErrors[operation]++
	m.mu.Unlock()
}

func (m *Metrics) SetDLQDepth(n int) {
	m.mu.Lock()
	m.dlqDepth = n
	m.mu.Unlock()
}

func (m *Metrics) SetQueueDepth(n int) {
	m.mu.Lock()
	m.queueDepth = n
	m.mu.Unlock()
}

func (m *Metrics) ObserveDuration(seconds float64) {
	m.mu.Lock()
	for i, b := range durationBuckets {
		if seconds <= b {
			m.bucketCounts[i]++
		}
	}
	m.durationSum += seconds
	m.durationCount++
	m.mu.Unlock()
}

// RenderPrometheus renders all metrics in Prometheus 0.0.4 text exposition format.
func (m *Metrics) RenderPrometheus() string {
	m.mu.Lock()
	defer m.mu.Unlock()

	var b strings.Builder
	writeCounterMap(&b, "webhook_events_received_total", "Inbound webhook requests by status", "status", m.received)
	writeCounterMap(&b, "webhook_events_processed_total", "Webhook worker processing outcomes", "outcome", m.processed)
	writeCounterMap(&b, "webhook_signature_failures_total", "Webhook authentication and replay failures", "reason", m.signatureFails)
	writeCounterMap(&b, "webhook_store_errors_total", "Idempotency store errors by operation", "operation", m.storeErrors)

	fmt.Fprintf(&b, "# HELP webhook_dlq_depth Current number of dead-lettered webhook events.\n# TYPE webhook_dlq_depth gauge\nwebhook_dlq_depth %d\n", m.dlqDepth)
	fmt.Fprintf(&b, "# HELP webhook_worker_queue_depth Current number of queued items in worker pool.\n# TYPE webhook_worker_queue_depth gauge\nwebhook_worker_queue_depth %d\n", m.queueDepth)
	fmt.Fprintf(&b, "# HELP webhook_worker_queue_capacity Configured bounded worker queue capacity.\n# TYPE webhook_worker_queue_capacity gauge\nwebhook_worker_queue_capacity %d\n", m.queueCapacity)

	b.WriteString("# HELP webhook_processing_duration_seconds Webhook event handler duration in seconds.\n# TYPE webhook_processing_duration_seconds histogram\n")
	for i, bound := range durationBuckets {
		fmt.Fprintf(&b, "webhook_processing_duration_seconds_bucket{le=\"%g\"} %d\n", bound, m.bucketCounts[i])
	}
	fmt.Fprintf(&b, "webhook_processing_duration_seconds_bucket{le=\"+Inf\"} %d\n", m.durationCount)
	fmt.Fprintf(&b, "webhook_processing_duration_seconds_sum %.6f\n", m.durationSum)
	fmt.Fprintf(&b, "webhook_processing_duration_seconds_count %d\n", m.durationCount)
	return b.String()
}

func writeCounterMap(b *strings.Builder, name, help, label string, values map[string]uint64) {
	fmt.Fprintf(b, "# HELP %s %s.\n# TYPE %s counter\n", name, help, name)
	keys := make([]string, 0, len(values))
	for k := range values {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		fmt.Fprintf(b, "%s{%s=%q} %d\n", name, label, k, values[k])
	}
}

// BuildOTLPPayload builds a standard OTLP/HTTP v1 metrics JSON payload for all recorded metrics.
func (m *Metrics) BuildOTLPPayload(serviceName string) map[string]any {
	m.mu.Lock()
	defer m.mu.Unlock()

	nowNano := fmt.Sprintf("%d", time.Now().UTC().UnixNano())
	startNano := fmt.Sprintf("%d", m.startedAt.UnixNano())

	metricItems := []map[string]any{
		otlpCounterMetric("webhook_events_received_total", "Inbound webhook requests by status", "status", m.received, startNano, nowNano),
		otlpCounterMetric("webhook_events_processed_total", "Webhook worker processing outcomes", "outcome", m.processed, startNano, nowNano),
		otlpCounterMetric("webhook_signature_failures_total", "Webhook authentication and replay failures", "reason", m.signatureFails, startNano, nowNano),
		otlpCounterMetric("webhook_store_errors_total", "Idempotency store errors by operation", "operation", m.storeErrors, startNano, nowNano),
		otlpGaugeMetric("webhook_dlq_depth", "Current number of dead-lettered webhook events", m.dlqDepth, nowNano),
		otlpGaugeMetric("webhook_worker_queue_depth", "Current number of queued items in worker pool", m.queueDepth, nowNano),
		otlpGaugeMetric("webhook_worker_queue_capacity", "Configured bounded worker queue capacity", m.queueCapacity, nowNano),
		otlpHistogramMetric("webhook_processing_duration_seconds", "Webhook event handler duration in seconds", durationBuckets, m.bucketCounts, m.durationCount, m.durationSum, startNano, nowNano),
	}

	return map[string]any{
		"resourceMetrics": []map[string]any{
			{
				"resource": map[string]any{
					"attributes": []map[string]any{
						{"key": "service.name", "value": map[string]string{"stringValue": serviceName}},
					},
				},
				"scopeMetrics": []map[string]any{
					{
						"scope":   map[string]string{"name": "webhook-ingestor"},
						"metrics": metricItems,
					},
				},
			},
		},
	}
}

// ExportOTLP pushes the current metric snapshot via OTLP/HTTP JSON (/v1/metrics).
func (m *Metrics) ExportOTLP(ctx context.Context, serviceName, otlpEndpoint string) error {
	endpoint := strings.TrimRight(strings.TrimSpace(otlpEndpoint), "/")
	if endpoint == "" {
		return nil
	}
	return postOTLPJSON(ctx, m.httpClient, endpoint+"/v1/metrics", m.BuildOTLPPayload(serviceName))
}

// StartPeriodicExporter runs a background loop exporting OTLP traces and metrics on interval.
func StartPeriodicExporter(
	ctx context.Context,
	interval time.Duration,
	serviceName, otlpEndpoint string,
	tracer *Tracer,
	metrics *Metrics,
	logger *slog.Logger,
) func() {
	if strings.TrimSpace(otlpEndpoint) == "" || interval <= 0 {
		return func() {}
	}
	loopCtx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	go func() {
		defer close(done)
		ticker := time.NewTicker(interval)
		defer ticker.Stop()
		for {
			select {
			case <-loopCtx.Done():
				return
			case <-ticker.C:
				flushCtx, flushCancel := context.WithTimeout(context.Background(), 3*time.Second)
				if err := tracer.Flush(flushCtx); err != nil && logger != nil {
					logger.Warn("periodic otlp trace export failed", slog.String("error", err.Error()))
				}
				if err := metrics.ExportOTLP(flushCtx, serviceName, otlpEndpoint); err != nil && logger != nil {
					logger.Warn("periodic otlp metrics export failed", slog.String("error", err.Error()))
				}
				flushCancel()
			}
		}
	}()
	return func() {
		cancel()
		<-done
	}
}

func otlpCounterMetric(name, desc, label string, values map[string]uint64, startNano, nowNano string) map[string]any {
	keys := make([]string, 0, len(values))
	for k := range values {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	dps := make([]map[string]any, 0, len(keys))
	for _, k := range keys {
		dps = append(dps, map[string]any{
			"startTimeUnixNano": startNano,
			"timeUnixNano":      nowNano,
			"asInt":             fmt.Sprintf("%d", values[k]),
			"attributes": []map[string]any{
				{"key": label, "value": map[string]string{"stringValue": k}},
			},
		})
	}
	return map[string]any{
		"name":        name,
		"description": desc,
		"sum": map[string]any{
			"aggregationTemporality": 2,
			"isMonotonic":            true,
			"dataPoints":             dps,
		},
	}
}

func otlpGaugeMetric(name, desc string, value int, nowNano string) map[string]any {
	return map[string]any{
		"name":        name,
		"description": desc,
		"gauge": map[string]any{
			"dataPoints": []map[string]any{
				{
					"timeUnixNano": nowNano,
					"asInt":        fmt.Sprintf("%d", value),
				},
			},
		},
	}
}

func otlpHistogramMetric(name, desc string, bounds []float64, cumulativeCounts []uint64, totalCount uint64, sum float64, startNano, nowNano string) map[string]any {
	perBucket := make([]string, len(bounds)+1)
	var prev uint64
	for i := range bounds {
		c := cumulativeCounts[i]
		perBucket[i] = fmt.Sprintf("%d", c-prev)
		prev = c
	}
	perBucket[len(bounds)] = fmt.Sprintf("%d", totalCount-prev)
	return map[string]any{
		"name":        name,
		"description": desc,
		"unit":        "s",
		"histogram": map[string]any{
			"aggregationTemporality": 2,
			"dataPoints": []map[string]any{
				{
					"startTimeUnixNano": startNano,
					"timeUnixNano":      nowNano,
					"count":             fmt.Sprintf("%d", totalCount),
					"sum":               sum,
					"explicitBounds":    bounds,
					"bucketCounts":      perBucket,
				},
			},
		},
	}
}
