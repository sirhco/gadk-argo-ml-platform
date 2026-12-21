package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/production-blueprint/service-starter/internal/service"
)

var (
	gitSHA  = "dev"
	buildID = "local"
)

func main() {
	cfg := service.Config{
		ListenAddr:         envOr("LISTEN_ADDR", ":8080"),
		ServiceName:        envOr("SERVICE_NAME", "service-starter"),
		GitSHA:             envOr("GIT_SHA", gitSHA),
		BuildID:            envOr("BUILD_ID", buildID),
		OTLPEndpoint:       strings.TrimSpace(os.Getenv("OTEL_EXPORTER_OTLP_ENDPOINT")),
		OTLPExportInterval: time.Duration(envInt("OTEL_EXPORT_INTERVAL_SECONDS", 15)) * time.Second,
		ShutdownTimeout:    time.Duration(envInt("SHUTDOWN_TIMEOUT_SECONDS", 15)) * time.Second,
	}

	logger := slog.New(slog.NewJSONHandler(os.Stdout, nil))
	app := service.NewApp(cfg, logger)

	srv := &http.Server{
		Addr:              cfg.ListenAddr,
		Handler:           app.Handler(),
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       15 * time.Second,
		WriteTimeout:      15 * time.Second,
		IdleTimeout:       60 * time.Second,
	}

	sigCtx, stop := signal.NotifyContext(context.Background(), syscall.SIGTERM, syscall.SIGINT)
	defer stop()

	if cfg.OTLPEndpoint != "" && cfg.OTLPExportInterval > 0 {
		go func() {
			ticker := time.NewTicker(cfg.OTLPExportInterval)
			defer ticker.Stop()
			for {
				select {
				case <-sigCtx.Done():
					return
				case <-ticker.C:
					ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
					_ = app.FlushOTLP(ctx)
					cancel()
				}
			}
		}()
	}

	errCh := make(chan error, 1)
	go func() {
		logger.Info("service listening", slog.String("addr", cfg.ListenAddr), slog.String("git_sha", cfg.GitSHA), slog.String("build_id", cfg.BuildID))
		if err := srv.ListenAndServe(); err != nil && !errors.Is(err, http.ErrServerClosed) {
			errCh <- err
		}
		close(errCh)
	}()

	select {
	case err := <-errCh:
		if err != nil {
			logger.Error("server exited abnormally", slog.String("error", err.Error()))
			os.Exit(1)
		}
	case <-sigCtx.Done():
		logger.Info("shutdown signal received; draining")
	}

	app.SetDraining()
	drainCtx, cancel := context.WithTimeout(context.Background(), cfg.ShutdownTimeout)
	defer cancel()
	_ = srv.Shutdown(drainCtx)
	_ = app.FlushOTLP(drainCtx)
	logger.Info("graceful shutdown complete")
}

func envOr(k, def string) string {
	if v := strings.TrimSpace(os.Getenv(k)); v != "" {
		return v
	}
	return def
}

func envInt(k string, def int) int {
	if v, err := strconv.Atoi(strings.TrimSpace(os.Getenv(k))); err == nil && v > 0 {
		return v
	}
	return def
}
