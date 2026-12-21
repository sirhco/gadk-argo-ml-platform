package config

import (
	"testing"
	"time"
)

func TestLoadFromEnvDefaultsAndValidation(t *testing.T) {
	t.Setenv("WEBHOOK_HMAC_SECRET", "test-primary-secret")
	t.Setenv("WEBHOOK_HMAC_SECRET_SECONDARY", "test-secondary-secret")
	t.Setenv("WEBHOOK_WORKER_COUNT", "6")
	t.Setenv("WEBHOOK_QUEUE_CAPACITY", "128")
	t.Setenv("WEBHOOK_REPLAY_WINDOW_SECONDS", "180")

	cfg, err := LoadFromEnv("abc1234", "42")
	if err != nil {
		t.Fatalf("expected valid config, got error: %v", err)
	}
	if cfg.WorkerCount != 6 {
		t.Fatalf("expected WorkerCount=6, got %d", cfg.WorkerCount)
	}
	if cfg.QueueCapacity != 128 {
		t.Fatalf("expected QueueCapacity=128, got %d", cfg.QueueCapacity)
	}
	if cfg.ReplayWindow != 180*time.Second {
		t.Fatalf("expected ReplayWindow=180s, got %v", cfg.ReplayWindow)
	}
	if cfg.GitSHA != "abc1234" || cfg.BuildID != "42" {
		t.Fatalf("unexpected build metadata: sha=%q build=%q", cfg.GitSHA, cfg.BuildID)
	}
}

func TestLoadFromEnvRejectsMissingSecret(t *testing.T) {
	t.Setenv("WEBHOOK_HMAC_SECRET", "")
	if _, err := LoadFromEnv("dev", "local"); err == nil {
		t.Fatal("expected error when WEBHOOK_HMAC_SECRET is empty")
	}
}
