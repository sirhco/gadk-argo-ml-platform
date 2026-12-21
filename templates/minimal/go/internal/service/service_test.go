package service

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"
)

func TestMinimalServiceEndpointsAndOTLPExport(t *testing.T) {
	var tracesSeen atomic.Bool
	var metricsSeen atomic.Bool
	otlpSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/traces":
			tracesSeen.Store(true)
		case "/v1/metrics":
			metricsSeen.Store(true)
		}
		w.WriteHeader(http.StatusOK)
	}))
	defer otlpSrv.Close()

	app := NewApp(Config{
		ServiceName:        "service-starter",
		GitSHA:             "abc1234",
		BuildID:            "42",
		OTLPEndpoint:       otlpSrv.URL,
		OTLPExportInterval: 5 * time.Second,
		ShutdownTimeout:    5 * time.Second,
	}, nil)
	ts := httptest.NewServer(app.Handler())
	defer ts.Close()

	resp, err := http.Get(ts.URL + "/healthz")
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 /healthz, got resp=%v err=%v", resp, err)
	}
	var health map[string]any
	_ = json.NewDecoder(resp.Body).Decode(&health)
	resp.Body.Close()
	if health["git_sha"] != "abc1234" || health["build_id"] != "42" {
		t.Fatalf("unexpected /healthz body: %+v", health)
	}

	echoResp, err := http.Post(ts.URL+"/v1/echo", "application/json", bytes.NewReader([]byte(`{"message":"hello"}`)))
	if err != nil || echoResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 /v1/echo, got resp=%v err=%v", echoResp, err)
	}
	echoResp.Body.Close()

	if err := app.FlushOTLP(context.Background()); err != nil {
		t.Fatalf("FlushOTLP failed: %v", err)
	}
	if !tracesSeen.Load() || !metricsSeen.Load() {
		t.Fatalf("expected both OTLP traces (%v) and metrics (%v)", tracesSeen.Load(), metricsSeen.Load())
	}

	app.SetDraining()
	readyResp, err := http.Get(ts.URL + "/readyz")
	if err != nil || readyResp.StatusCode != http.StatusServiceUnavailable {
		t.Fatalf("expected 503 /readyz after draining, got resp=%v err=%v", readyResp, err)
	}
	readyResp.Body.Close()
}

func FuzzParseEchoRequest(f *testing.F) {
	f.Add([]byte(`{"message":"hello"}`))
	f.Add([]byte(`{`))
	f.Fuzz(func(t *testing.T, raw []byte) {
		req, err := ParseEchoRequest(raw)
		if err == nil && req.Message == "" {
			t.Fatal("validated EchoRequest must have non-empty message")
		}
	})
}
