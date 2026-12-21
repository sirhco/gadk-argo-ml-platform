package config

import (
	"errors"
	"fmt"
	"os"
	"strconv"
	"strings"
	"time"
)

// Config holds immutable runtime configuration for the webhook ingestion engine.
type Config struct {
	ListenAddr          string
	ServiceName         string
	HMACSecret          string
	HMACSecretSecondary string
	ReplayWindow        time.Duration
	WorkerCount         int
	QueueCapacity       int
	MaxAttempts         int
	BaseBackoff         time.Duration
	MaxBackoff          time.Duration
	ShutdownTimeout     time.Duration
	OTLPEndpoint        string
	OTLPExportInterval  time.Duration
	GitSHA              string
	BuildID             string
}

// LoadFromEnv loads configuration from environment variables with safe defaults.
func LoadFromEnv(defaultGitSHA, defaultBuildID string) (Config, error) {
	cfg := Config{
		ListenAddr:          envOrDefault("LISTEN_ADDR", ":8080"),
		ServiceName:         envOrDefault("SERVICE_NAME", "webhook-ingestor"),
		HMACSecret:          strings.TrimSpace(os.Getenv("WEBHOOK_HMAC_SECRET")),
		HMACSecretSecondary: strings.TrimSpace(os.Getenv("WEBHOOK_HMAC_SECRET_SECONDARY")),
		ReplayWindow:        time.Duration(envIntOrDefault("WEBHOOK_REPLAY_WINDOW_SECONDS", 300)) * time.Second,
		WorkerCount:         envIntOrDefault("WEBHOOK_WORKER_COUNT", 4),
		QueueCapacity:       envIntOrDefault("WEBHOOK_QUEUE_CAPACITY", 64),
		MaxAttempts:         envIntOrDefault("WEBHOOK_MAX_ATTEMPTS", 3),
		BaseBackoff:         time.Duration(envIntOrDefault("WEBHOOK_BASE_BACKOFF_MS", 50)) * time.Millisecond,
		MaxBackoff:          time.Duration(envIntOrDefault("WEBHOOK_MAX_BACKOFF_MS", 2000)) * time.Millisecond,
		ShutdownTimeout:     time.Duration(envIntOrDefault("SHUTDOWN_TIMEOUT_SECONDS", 15)) * time.Second,
		OTLPEndpoint:        strings.TrimSpace(os.Getenv("OTEL_EXPORTER_OTLP_ENDPOINT")),
		OTLPExportInterval:  time.Duration(envIntOrDefault("OTEL_EXPORT_INTERVAL_SECONDS", 15)) * time.Second,
		GitSHA:              envOrDefault("GIT_SHA", fallback(defaultGitSHA, "dev")),
		BuildID:             envOrDefault("BUILD_ID", fallback(defaultBuildID, "local")),
	}
	if err := cfg.Validate(); err != nil {
		return Config{}, err
	}
	return cfg, nil
}

// Validate enforces operational safety invariants on Config.
func (c Config) Validate() error {
	if c.HMACSecret == "" {
		return errors.New("WEBHOOK_HMAC_SECRET must be non-empty")
	}
	if c.ReplayWindow <= 0 {
		return fmt.Errorf("ReplayWindow must be > 0, got %v", c.ReplayWindow)
	}
	if c.WorkerCount < 1 || c.WorkerCount > 256 {
		return fmt.Errorf("WorkerCount must be in [1, 256], got %d", c.WorkerCount)
	}
	if c.QueueCapacity < 1 || c.QueueCapacity > 100000 {
		return fmt.Errorf("QueueCapacity must be in [1, 100000], got %d", c.QueueCapacity)
	}
	if c.MaxAttempts < 1 || c.MaxAttempts > 20 {
		return fmt.Errorf("MaxAttempts must be in [1, 20], got %d", c.MaxAttempts)
	}
	if c.BaseBackoff <= 0 || c.MaxBackoff < c.BaseBackoff {
		return fmt.Errorf("invalid backoff bounds: base=%v max=%v", c.BaseBackoff, c.MaxBackoff)
	}
	if c.ShutdownTimeout <= 0 {
		return fmt.Errorf("ShutdownTimeout must be > 0, got %v", c.ShutdownTimeout)
	}
	if c.OTLPExportInterval <= 0 {
		return fmt.Errorf("OTLPExportInterval must be > 0, got %v", c.OTLPExportInterval)
	}
	return nil
}

func envOrDefault(key, def string) string {
	if v := strings.TrimSpace(os.Getenv(key)); v != "" {
		return v
	}
	return def
}

func envIntOrDefault(key string, def int) int {
	v := strings.TrimSpace(os.Getenv(key))
	if v == "" {
		return def
	}
	parsed, err := strconv.Atoi(v)
	if err != nil {
		return def
	}
	return parsed
}

func fallback(v, def string) string {
	if strings.TrimSpace(v) != "" {
		return v
	}
	return def
}
