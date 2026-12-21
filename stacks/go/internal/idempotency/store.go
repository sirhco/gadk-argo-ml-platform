package idempotency

import (
	"encoding/json"
	"errors"
	"sort"
	"sync"
	"time"
)

// State represents a deterministic lifecycle state of an ingested webhook event.
type State string

const (
	StateReceived     State = "Received"
	StateProcessing   State = "Processing"
	StateSucceeded    State = "Succeeded"
	StateDeadLettered State = "DeadLettered"
)

var (
	ErrNotFound          = errors.New("event record not found")
	ErrPayloadConflict   = errors.New("idempotency key reused with different payload hash")
	ErrInvalidTransition = errors.New("invalid idempotency state transition")
)

// Record represents persisted event state exposed via HTTP APIs.
type Record struct {
	IdempotencyKey string          `json:"idempotency_key"`
	EventID        string          `json:"event_id"`
	EventType      string          `json:"event_type"`
	Source         string          `json:"source"`
	PayloadHash    string          `json:"payload_hash"`
	State          State           `json:"state"`
	Attempts       int             `json:"attempts"`
	ReplayCount    int             `json:"replay_count"`
	LastError      string          `json:"last_error,omitempty"`
	TraceID        string          `json:"trace_id,omitempty"`
	CreatedAt      time.Time       `json:"created_at"`
	UpdatedAt      time.Time       `json:"updated_at"`
	RawPayload     json.RawMessage `json:"-"`
}

// Store defines atomic persistence operations enforcing state machine invariants.
type Store interface {
	RegisterOrGet(rec Record) (Record, bool, error)
	DeleteReceived(idempotencyKey string) error
	Get(idempotencyKey string) (Record, error)
	MarkProcessing(idempotencyKey string) (Record, error)
	MarkSucceeded(idempotencyKey string) (Record, error)
	MarkRetry(idempotencyKey, errMsg string) (Record, error)
	MarkDeadLettered(idempotencyKey, errMsg string) (Record, error)
	ReplayFromDLQ(idempotencyKey string) (Record, error)
	ReplayFromDLQWithSnapshot(idempotencyKey string) (replayed Record, previous Record, err error)
	RevertReplay(idempotencyKey string, previous Record) error
	ListDLQ() []Record
	DLQCount() int
}

// MemoryStore is a race-safe in-memory Store implementation.
type MemoryStore struct {
	mu      sync.RWMutex
	records map[string]Record
	nowFn   func() time.Time
}

// NewMemoryStore initializes an empty MemoryStore.
func NewMemoryStore(nowFn func() time.Time) *MemoryStore {
	if nowFn == nil {
		nowFn = time.Now
	}
	return &MemoryStore{
		records: make(map[string]Record),
		nowFn:   nowFn,
	}
}

func (s *MemoryStore) RegisterOrGet(rec Record) (Record, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	if existing, ok := s.records[rec.IdempotencyKey]; ok {
		if existing.PayloadHash != rec.PayloadHash {
			return Record{}, false, ErrPayloadConflict
		}
		return cloneRecord(existing), false, nil
	}

	now := s.nowFn().UTC()
	rec.State = StateReceived
	rec.Attempts = 0
	rec.ReplayCount = 0
	rec.LastError = ""
	rec.CreatedAt = now
	rec.UpdatedAt = now
	s.records[rec.IdempotencyKey] = cloneRecord(rec)
	return cloneRecord(rec), true, nil
}

func (s *MemoryStore) DeleteReceived(idempotencyKey string) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return ErrNotFound
	}
	if rec.State != StateReceived {
		return ErrInvalidTransition
	}
	delete(s.records, idempotencyKey)
	return nil
}

func (s *MemoryStore) Get(idempotencyKey string) (Record, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkProcessing(idempotencyKey string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateReceived {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateProcessing
	rec.Attempts++
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkSucceeded(idempotencyKey string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateProcessing {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateSucceeded
	rec.LastError = ""
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkRetry(idempotencyKey, errMsg string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateProcessing {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateReceived
	rec.LastError = errMsg
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkDeadLettered(idempotencyKey, errMsg string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateProcessing {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateDeadLettered
	rec.LastError = errMsg
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) ReplayFromDLQ(idempotencyKey string) (Record, error) {
	rec, _, err := s.ReplayFromDLQWithSnapshot(idempotencyKey)
	return rec, err
}

func (s *MemoryStore) ReplayFromDLQWithSnapshot(idempotencyKey string) (replayed Record, previous Record, err error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, Record{}, ErrNotFound
	}
	if rec.State != StateDeadLettered {
		return Record{}, Record{}, ErrInvalidTransition
	}
	prev := cloneRecord(rec)
	rec.State = StateReceived
	rec.Attempts = 0
	rec.ReplayCount++
	rec.LastError = ""
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), prev, nil
}

func (s *MemoryStore) RevertReplay(idempotencyKey string, previous Record) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return ErrNotFound
	}
	if rec.State != StateReceived {
		return ErrInvalidTransition
	}
	rec.State = StateDeadLettered
	rec.Attempts = previous.Attempts
	rec.ReplayCount = previous.ReplayCount
	rec.LastError = previous.LastError
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return nil
}

func (s *MemoryStore) ListDLQ() []Record {
	s.mu.RLock()
	defer s.mu.RUnlock()

	out := make([]Record, 0)
	for _, rec := range s.records {
		if rec.State == StateDeadLettered {
			out = append(out, cloneRecord(rec))
		}
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].IdempotencyKey < out[j].IdempotencyKey
	})
	return out
}

func (s *MemoryStore) DLQCount() int {
	s.mu.RLock()
	defer s.mu.RUnlock()

	count := 0
	for _, rec := range s.records {
		if rec.State == StateDeadLettered {
			count++
		}
	}
	return count
}

func cloneRecord(r Record) Record {
	cp := r
	if len(r.RawPayload) > 0 {
		cp.RawPayload = append(json.RawMessage(nil), r.RawPayload...)
	}
	return cp
}
