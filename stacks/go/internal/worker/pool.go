package worker

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math/rand/v2"
	"sync"
	"sync/atomic"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
)

var (
	ErrQueueFull    = errors.New("worker queue at capacity")
	ErrPoolDraining = errors.New("worker pool is draining")
)

// EventHandler executes domain business logic for a single webhook event.
type EventHandler interface {
	Handle(ctx context.Context, rec idempotency.Record) error
}

// HandlerFunc adapts a plain function to EventHandler.
type HandlerFunc func(ctx context.Context, rec idempotency.Record) error

func (f HandlerFunc) Handle(ctx context.Context, rec idempotency.Record) error {
	return f(ctx, rec)
}

// DefaultHandler processes webhook events and supports deterministic failure drills
// via payload.simulate_failure ("permanent" | "transient_once").
type DefaultHandler struct{}

func (DefaultHandler) Handle(_ context.Context, rec idempotency.Record) error {
	var body struct {
		SimulateFailure string `json:"simulate_failure"`
	}
	if len(rec.RawPayload) > 0 {
		_ = json.Unmarshal(rec.RawPayload, &body)
	}
	switch body.SimulateFailure {
	case "permanent":
		return errors.New("simulated permanent downstream failure")
	case "transient_once":
		if rec.Attempts == 1 {
			return errors.New("simulated transient downstream failure")
		}
	}
	return nil
}

// PoolConfig controls bounded concurrency, queue depth, and retry backoff.
type PoolConfig struct {
	WorkerCount   int
	QueueCapacity int
	MaxAttempts   int
	BaseBackoff   time.Duration
	MaxBackoff    time.Duration
}

type job struct {
	idempotencyKey string
	trace          telemetry.TraceContext
}

// Pool runs a bounded worker pool with exponential backoff, jitter, and graceful draining.
type Pool struct {
	cfg     PoolConfig
	store   idempotency.Store
	handler EventHandler
	metrics *telemetry.Metrics
	tracer  *telemetry.Tracer
	logger  *slog.Logger

	queue    chan job
	mu       sync.RWMutex
	draining bool
	started  atomic.Bool
	wg       sync.WaitGroup
}

// NewPool creates an unstarted bounded worker Pool.
func NewPool(cfg PoolConfig, store idempotency.Store, handler EventHandler, metrics *telemetry.Metrics, tracer *telemetry.Tracer, logger *slog.Logger) *Pool {
	if handler == nil {
		handler = DefaultHandler{}
	}
	return &Pool{
		cfg:     cfg,
		store:   store,
		handler: handler,
		metrics: metrics,
		tracer:  tracer,
		logger:  logger,
		queue:   make(chan job, cfg.QueueCapacity),
	}
}

// Start launches the configured number of worker goroutines.
func (p *Pool) Start() {
	if !p.started.CompareAndSwap(false, true) {
		return
	}
	for i := 0; i < p.cfg.WorkerCount; i++ {
		p.wg.Add(1)
		go p.runWorker(i)
	}
}

// Enqueue attempts a non-blocking push to the bounded worker queue.
func (p *Pool) Enqueue(ctx context.Context, idempotencyKey string) error {
	p.mu.RLock()
	defer p.mu.RUnlock()

	if p.draining {
		return ErrPoolDraining
	}
	item := job{
		idempotencyKey: idempotencyKey,
		trace:          telemetry.FromContext(ctx),
	}
	select {
	case p.queue <- item:
		p.metrics.SetQueueDepth(len(p.queue))
		return nil
	default:
		return ErrQueueFull
	}
}

// Replay transitions a DeadLettered event back to Received and re-enqueues it.
func (p *Pool) Replay(ctx context.Context, idempotencyKey string) (idempotency.Record, error) {
	p.mu.RLock()
	if p.draining {
		p.mu.RUnlock()
		return idempotency.Record{}, ErrPoolDraining
	}
	p.mu.RUnlock()

	rec, prev, err := p.store.ReplayFromDLQWithSnapshot(idempotencyKey)
	if err != nil {
		return idempotency.Record{}, err
	}

	if err := p.Enqueue(ctx, idempotencyKey); err != nil {
		_ = p.store.RevertReplay(idempotencyKey, prev)
		p.metrics.SetDLQDepth(p.store.DLQCount())
		return idempotency.Record{}, err
	}
	p.metrics.SetDLQDepth(p.store.DLQCount())
	p.metrics.IncProcessed("replayed")
	return rec, nil
}

// IsReady returns true when the pool is started and not draining.
func (p *Pool) IsReady() bool {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.started.Load() && !p.draining
}

func (p *Pool) QueueDepth() int {
	return len(p.queue)
}

func (p *Pool) QueueCapacity() int {
	return cap(p.queue)
}

// Shutdown stops accepting new work and waits for in-flight jobs to drain up to ctx deadline.
func (p *Pool) Shutdown(ctx context.Context) error {
	p.mu.Lock()
	if !p.draining {
		p.draining = true
		close(p.queue)
	}
	p.mu.Unlock()

	done := make(chan struct{})
	go func() {
		p.wg.Wait()
		close(done)
	}()

	select {
	case <-done:
		p.metrics.SetQueueDepth(0)
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (p *Pool) runWorker(workerID int) {
	defer p.wg.Done()
	for item := range p.queue {
		p.metrics.SetQueueDepth(len(p.queue))
		p.processJob(workerID, item)
	}
}

func (p *Pool) processJob(workerID int, item job) {
	baseCtx := telemetry.WithTraceContext(context.Background(), item.trace)

	for {
		rec, err := p.store.MarkProcessing(item.idempotencyKey)
		if err != nil {
			p.metrics.IncStoreError("transition")
			telemetry.LogWithEvent(baseCtx, p.logger, "", item.idempotencyKey).Error(
				"failed to claim event for processing",
				slog.Int("worker_id", workerID),
				slog.String("error", err.Error()),
			)
			return
		}

		spanCtx, endSpan := p.tracer.StartSpan(baseCtx, "webhook.process", map[string]string{
			"event.id":        rec.EventID,
			"idempotency.key": rec.IdempotencyKey,
			"attempt":         fmt.Sprintf("%d", rec.Attempts),
		})
		start := time.Now()
		handleErr := p.handler.Handle(spanCtx, rec)
		elapsed := time.Since(start).Seconds()
		p.metrics.ObserveDuration(elapsed)
		endSpan(handleErr)

		log := telemetry.LogWithEvent(spanCtx, p.logger, rec.EventID, rec.IdempotencyKey)
		if handleErr == nil {
			if _, err := p.store.MarkSucceeded(rec.IdempotencyKey); err != nil {
				p.metrics.IncStoreError("transition")
				log.Error("failed to mark event succeeded", slog.String("error", err.Error()))
				return
			}
			p.metrics.IncProcessed("succeeded")
			log.Info("webhook event processed", slog.Int("attempts", rec.Attempts), slog.Float64("duration_seconds", elapsed))
			return
		}

		if rec.Attempts < p.cfg.MaxAttempts {
			if _, err := p.store.MarkRetry(rec.IdempotencyKey, handleErr.Error()); err != nil {
				p.metrics.IncStoreError("transition")
				log.Error("failed to mark event for retry", slog.String("error", err.Error()))
				return
			}
			p.metrics.IncProcessed("retried")
			delay := BackoffDelay(rec.Attempts, p.cfg.BaseBackoff, p.cfg.MaxBackoff, nil)
			log.Warn("webhook event failed; retrying after backoff",
				slog.Int("attempts", rec.Attempts),
				slog.Duration("backoff", delay),
				slog.String("error", handleErr.Error()),
			)
			time.Sleep(delay)
			continue
		}

		if _, err := p.store.MarkDeadLettered(rec.IdempotencyKey, handleErr.Error()); err != nil {
			p.metrics.IncStoreError("transition")
			log.Error("failed to mark event dead-lettered", slog.String("error", err.Error()))
			return
		}
		p.metrics.IncProcessed("dead_lettered")
		p.metrics.SetDLQDepth(p.store.DLQCount())
		log.Error("webhook event dead-lettered after exhausting retries",
			slog.Int("attempts", rec.Attempts),
			slog.String("error", handleErr.Error()),
		)
		return
	}
}

// BackoffDelay computes truncated exponential backoff with full jitter.
func BackoffDelay(attempt int, base, max time.Duration, jitterFn func(int64) int64) time.Duration {
	if attempt < 1 {
		attempt = 1
	}
	shift := attempt - 1
	if shift > 10 {
		shift = 10
	}
	capDelay := base * time.Duration(1<<shift)
	if capDelay > max || capDelay <= 0 {
		capDelay = max
	}
	if capDelay <= 0 {
		return 0
	}
	if jitterFn == nil {
		return time.Duration(rand.Int64N(int64(capDelay) + 1))
	}
	return time.Duration(jitterFn(int64(capDelay)))
}
