package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/config"
	"github.com/production-blueprint/webhook-ingestor/internal/httpapi"
	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/security"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
	"github.com/production-blueprint/webhook-ingestor/internal/worker"
)

var (
	gitSHA  = "dev"
	buildID = "local"
)

func main() {
	cfg, err := config.LoadFromEnv(gitSHA, buildID)
	if err != nil {
		slog.New(slog.NewJSONHandler(os.Stderr, nil)).Error("invalid startup configuration", slog.String("error", err.Error()))
		os.Exit(1)
	}

	logger := telemetry.NewJSONLogger(os.Stdout, cfg.ServiceName, cfg.GitSHA, cfg.BuildID)
	metrics := telemetry.NewMetrics(cfg.QueueCapacity)
	tracer := telemetry.NewTracer(cfg.ServiceName, cfg.OTLPEndpoint)
	store := idempotency.NewMemoryStore(nil)
	verifier := security.NewVerifier(cfg.HMACSecret, cfg.HMACSecretSecondary, cfg.ReplayWindow, nil)

	pool := worker.NewPool(worker.PoolConfig{
		WorkerCount:   cfg.WorkerCount,
		QueueCapacity: cfg.QueueCapacity,
		MaxAttempts:   cfg.MaxAttempts,
		BaseBackoff:   cfg.BaseBackoff,
		MaxBackoff:    cfg.MaxBackoff,
	}, store, worker.DefaultHandler{}, metrics, tracer, logger)
	pool.Start()

	handler := httpapi.NewHandler(httpapi.ServerConfig{
		ServiceName: cfg.ServiceName,
		GitSHA:      cfg.GitSHA,
		BuildID:     cfg.BuildID,
		StartedAt:   time.Now().UTC(),
	}, verifier, store, pool, metrics, tracer, logger)

	srv := &http.Server{
		Addr:              cfg.ListenAddr,
		Handler:           handler,
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       15 * time.Second,
		WriteTimeout:      15 * time.Second,
		IdleTimeout:       60 * time.Second,
	}

	sigCtx, stop := signal.NotifyContext(context.Background(), syscall.SIGTERM, syscall.SIGINT)
	defer stop()

	stopExporter := telemetry.StartPeriodicExporter(
		sigCtx,
		cfg.OTLPExportInterval,
		cfg.ServiceName,
		cfg.OTLPEndpoint,
		tracer,
		metrics,
		logger,
	)
	defer stopExporter()

	errCh := make(chan error, 1)
	go func() {
		logger.Info("webhook-ingestor listening", slog.String("addr", cfg.ListenAddr))
		if serveErr := srv.ListenAndServe(); serveErr != nil && !errors.Is(serveErr, http.ErrServerClosed) {
			errCh <- serveErr
		}
		close(errCh)
	}()

	select {
	case serveErr := <-errCh:
		if serveErr != nil {
			logger.Error("http server terminated unexpectedly", slog.String("error", serveErr.Error()))
			os.Exit(1)
		}
	case <-sigCtx.Done():
		logger.Info("shutdown signal received; starting graceful drain")
	}

	drainCtx, cancel := context.WithTimeout(context.Background(), cfg.ShutdownTimeout)
	defer cancel()

	stopExporter()
	if err := srv.Shutdown(drainCtx); err != nil {
		logger.Error("http server shutdown error", slog.String("error", err.Error()))
	}
	if err := pool.Shutdown(drainCtx); err != nil {
		logger.Error("worker pool drain error", slog.String("error", err.Error()))
	}
	if err := tracer.Shutdown(drainCtx); err != nil {
		logger.Warn("otlp trace flush warning", slog.String("error", err.Error()))
	}
	if err := metrics.ExportOTLP(drainCtx, cfg.ServiceName, cfg.OTLPEndpoint); err != nil {
		logger.Warn("otlp metrics flush warning", slog.String("error", err.Error()))
	}
	logger.Info("graceful shutdown complete")
}
