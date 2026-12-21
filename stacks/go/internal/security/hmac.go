package security

import (
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"strconv"
	"strings"
	"time"
)

var (
	ErrMissingHeader     = errors.New("missing authentication header")
	ErrInvalidFormat     = errors.New("invalid signature or timestamp format")
	ErrSignatureMismatch = errors.New("signature verification failed")
	ErrExpiredTimestamp  = errors.New("webhook timestamp older than replay window")
	ErrFutureTimestamp   = errors.New("webhook timestamp ahead of replay window")
	ErrInvalidIdemKey    = errors.New("invalid idempotency key")
)

const signaturePrefix = "v1="

// Verifier validates webhook HMAC-SHA256 signatures and replay windows.
type Verifier struct {
	primarySecret   []byte
	secondarySecret []byte
	replayWindow    time.Duration
	nowFn           func() time.Time
}

// NewVerifier constructs a Verifier supporting optional dual-secret rotation.
func NewVerifier(primarySecret, secondarySecret string, replayWindow time.Duration, nowFn func() time.Time) *Verifier {
	if nowFn == nil {
		nowFn = time.Now
	}
	return &Verifier{
		primarySecret:   []byte(primarySecret),
		secondarySecret: []byte(secondarySecret),
		replayWindow:    replayWindow,
		nowFn:           nowFn,
	}
}

// ComputeSignature generates the canonical v1=<hex> HMAC-SHA256 signature for "{timestamp}.{body}".
func ComputeSignature(secret, timestamp string, body []byte) string {
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write([]byte(timestamp))
	mac.Write([]byte("."))
	mac.Write(body)
	return signaturePrefix + hex.EncodeToString(mac.Sum(nil))
}

// Verify checks header presence, replay window bounds, and constant-time HMAC equality.
func (v *Verifier) Verify(timestampHeader, signatureHeader string, body []byte) (string, error) {
	tsStr := strings.TrimSpace(timestampHeader)
	sigStr := strings.TrimSpace(signatureHeader)
	if tsStr == "" || sigStr == "" {
		return "missing_header", ErrMissingHeader
	}

	tsInt, err := strconv.ParseInt(tsStr, 10, 64)
	if err != nil {
		return "invalid_format", ErrInvalidFormat
	}

	if !strings.HasPrefix(sigStr, signaturePrefix) {
		return "invalid_format", ErrInvalidFormat
	}
	providedDigest, err := hex.DecodeString(strings.TrimPrefix(sigStr, signaturePrefix))
	if err != nil || len(providedDigest) != sha256.Size {
		return "invalid_format", ErrInvalidFormat
	}

	now := v.nowFn().UTC()
	tsTime := time.Unix(tsInt, 0).UTC()
	if now.Sub(tsTime) > v.replayWindow {
		return "expired_timestamp", ErrExpiredTimestamp
	}
	if tsTime.Sub(now) > v.replayWindow {
		return "future_timestamp", ErrFutureTimestamp
	}

	if verifyWithSecret(v.primarySecret, tsStr, body, providedDigest) {
		return "", nil
	}
	if len(v.secondarySecret) > 0 && verifyWithSecret(v.secondarySecret, tsStr, body, providedDigest) {
		return "", nil
	}
	return "mismatch", ErrSignatureMismatch
}

func verifyWithSecret(secret []byte, timestamp string, body []byte, providedDigest []byte) bool {
	mac := hmac.New(sha256.New, secret)
	mac.Write([]byte(timestamp))
	mac.Write([]byte("."))
	mac.Write(body)
	expected := mac.Sum(nil)
	return hmac.Equal(expected, providedDigest)
}

// ValidateIdempotencyKey enforces ASCII [A-Za-z0-9._:-] with length 1..=128.
func ValidateIdempotencyKey(key string) error {
	if len(key) < 1 || len(key) > 128 {
		return ErrInvalidIdemKey
	}
	for i := 0; i < len(key); i++ {
		c := key[i]
		valid := (c >= 'a' && c <= 'z') ||
			(c >= 'A' && c <= 'Z') ||
			(c >= '0' && c <= '9') ||
			c == '.' || c == '_' || c == ':' || c == '-'
		if !valid {
			return ErrInvalidIdemKey
		}
	}
	return nil
}

// PayloadHash returns lowercase hex SHA-256 of the raw request body bytes.
func PayloadHash(body []byte) string {
	sum := sha256.Sum256(body)
	return hex.EncodeToString(sum[:])
}
