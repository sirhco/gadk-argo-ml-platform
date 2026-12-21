package security

import (
	"errors"
	"strconv"
	"testing"
	"time"
)

func TestVerifySignatureSuccessAndDualSecretRotation(t *testing.T) {
	fixedNow := time.Unix(1734000100, 0).UTC()
	v := NewVerifier("primary-secret", "secondary-secret", 300*time.Second, func() time.Time { return fixedNow })

	body := []byte(`{"event_id":"evt-1","event_type":"order.created","source":"billing","payload":{}}`)
	ts := strconv.FormatInt(fixedNow.Unix()-60, 10)

	primarySig := ComputeSignature("primary-secret", ts, body)
	if reason, err := v.Verify(ts, primarySig, body); err != nil {
		t.Fatalf("expected primary signature to pass, got reason=%q err=%v", reason, err)
	}

	secondarySig := ComputeSignature("secondary-secret", ts, body)
	if reason, err := v.Verify(ts, secondarySig, body); err != nil {
		t.Fatalf("expected secondary signature to pass during rotation, got reason=%q err=%v", reason, err)
	}
}

func TestVerifySignatureRejections(t *testing.T) {
	fixedNow := time.Unix(1734000500, 0).UTC()
	v := NewVerifier("primary-secret", "", 300*time.Second, func() time.Time { return fixedNow })
	body := []byte(`{"event_id":"evt-2"}`)

	cases := []struct {
		name       string
		ts         string
		sig        string
		wantErr    error
		wantReason string
	}{
		{
			name:       "missing headers",
			ts:         "",
			sig:        "",
			wantErr:    ErrMissingHeader,
			wantReason: "missing_header",
		},
		{
			name:       "invalid signature prefix",
			ts:         strconv.FormatInt(fixedNow.Unix(), 10),
			sig:        "sha256=deadbeef",
			wantErr:    ErrInvalidFormat,
			wantReason: "invalid_format",
		},
		{
			name:       "expired timestamp",
			ts:         strconv.FormatInt(fixedNow.Unix()-301, 10),
			sig:        ComputeSignature("primary-secret", strconv.FormatInt(fixedNow.Unix()-301, 10), body),
			wantErr:    ErrExpiredTimestamp,
			wantReason: "expired_timestamp",
		},
		{
			name:       "future timestamp",
			ts:         strconv.FormatInt(fixedNow.Unix()+301, 10),
			sig:        ComputeSignature("primary-secret", strconv.FormatInt(fixedNow.Unix()+301, 10), body),
			wantErr:    ErrFutureTimestamp,
			wantReason: "future_timestamp",
		},
		{
			name:       "signature mismatch",
			ts:         strconv.FormatInt(fixedNow.Unix(), 10),
			sig:        ComputeSignature("wrong-secret", strconv.FormatInt(fixedNow.Unix(), 10), body),
			wantErr:    ErrSignatureMismatch,
			wantReason: "mismatch",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			reason, err := v.Verify(tc.ts, tc.sig, body)
			if !errors.Is(err, tc.wantErr) {
				t.Fatalf("expected error %v, got %v", tc.wantErr, err)
			}
			if reason != tc.wantReason {
				t.Fatalf("expected reason %q, got %q", tc.wantReason, reason)
			}
		})
	}
}

func TestValidateIdempotencyKey(t *testing.T) {
	if err := ValidateIdempotencyKey("evt_01J9X2:order-1.v1"); err != nil {
		t.Fatalf("expected valid key, got %v", err)
	}
	for _, bad := range []string{"", "has space", "../traversal", string(make([]byte, 129))} {
		if err := ValidateIdempotencyKey(bad); err == nil {
			t.Fatalf("expected invalid key %q to be rejected", bad)
		}
	}
}

func FuzzVerifySignature(f *testing.F) {
	f.Add("secret-key", "1734000000", "v1=0000000000000000000000000000000000000000000000000000000000000000", []byte(`{"event_id":"evt-1"}`))
	f.Fuzz(func(t *testing.T, secret, ts, sig string, body []byte) {
		if secret == "" {
			secret = "fallback-secret"
		}
		v := NewVerifier(secret, "", 300*time.Second, func() time.Time { return time.Unix(1734000000, 0).UTC() })
		_, _ = v.Verify(ts, sig, body)

		validTS := "1734000000"
		validSig := ComputeSignature(secret, validTS, body)
		if reason, err := v.Verify(validTS, validSig, body); err != nil {
			t.Fatalf("valid signature failed verification: reason=%q err=%v", reason, err)
		}
	})
}
