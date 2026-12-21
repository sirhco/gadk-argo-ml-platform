use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventState {
    Received,
    Processing,
    Succeeded,
    DeadLettered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    NotFound,
    PayloadConflict,
    InvalidTransition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub idempotency_key: String,
    pub event_id: String,
    pub event_type: String,
    pub source: String,
    pub payload_hash: String,
    pub state: EventState,
    pub attempts: u32,
    pub replay_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(skip)]
    pub raw_payload: serde_json::Value,
}

#[derive(Debug, Clone, Default)]
pub struct MemoryStore {
    inner: Arc<RwLock<HashMap<String, EventRecord>>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_or_get(
        &self,
        idempotency_key: String,
        event_id: String,
        event_type: String,
        source: String,
        payload_hash: String,
        trace_id: String,
        raw_payload: serde_json::Value,
    ) -> Result<(EventRecord, bool), StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        if let Some(existing) = map.get(&idempotency_key) {
            if existing.payload_hash != payload_hash {
                return Err(StoreError::PayloadConflict);
            }
            return Ok((existing.clone(), false));
        }

        let now = Utc::now();
        let rec = EventRecord {
            idempotency_key: idempotency_key.clone(),
            event_id,
            event_type,
            source,
            payload_hash,
            state: EventState::Received,
            attempts: 0,
            replay_count: 0,
            last_error: None,
            trace_id: Some(trace_id),
            created_at: now,
            updated_at: now,
            raw_payload,
        };
        map.insert(idempotency_key, rec.clone());
        Ok((rec, true))
    }

    pub fn delete_received(&self, key: &str) -> Result<(), StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Received {
            return Err(StoreError::InvalidTransition);
        }
        map.remove(key);
        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<EventRecord, StoreError> {
        let map = self.inner.read().expect("store lock poisoned");
        map.get(key).cloned().ok_or(StoreError::NotFound)
    }

    pub fn mark_processing(&self, key: &str) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Received {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::Processing;
        rec.attempts += 1;
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn mark_succeeded(&self, key: &str) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Processing {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::Succeeded;
        rec.last_error = None;
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn mark_retry(&self, key: &str, err_msg: String) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Processing {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::Received;
        rec.last_error = Some(err_msg);
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn mark_dead_lettered(
        &self,
        key: &str,
        err_msg: String,
    ) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Processing {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::DeadLettered;
        rec.last_error = Some(err_msg);
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn replay_from_dlq(&self, key: &str) -> Result<EventRecord, StoreError> {
        self.replay_from_dlq_with_snapshot(key).map(|(rec, _)| rec)
    }

    pub fn replay_from_dlq_with_snapshot(
        &self,
        key: &str,
    ) -> Result<(EventRecord, EventRecord), StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::DeadLettered {
            return Err(StoreError::InvalidTransition);
        }
        let previous = rec.clone();
        rec.state = EventState::Received;
        rec.attempts = 0;
        rec.replay_count += 1;
        rec.last_error = None;
        rec.updated_at = Utc::now();
        Ok((rec.clone(), previous))
    }

    pub fn revert_replay(
        &self,
        key: &str,
        previous: &EventRecord,
    ) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Received {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::DeadLettered;
        rec.attempts = previous.attempts;
        rec.replay_count = previous.replay_count;
        rec.last_error = previous.last_error.clone();
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn list_dlq(&self) -> Vec<EventRecord> {
        let map = self.inner.read().expect("store lock poisoned");
        let mut items: Vec<EventRecord> = map
            .values()
            .filter(|r| r.state == EventState::DeadLettered)
            .cloned()
            .collect();
        items.sort_by(|a, b| a.idempotency_key.cmp(&b.idempotency_key));
        items
    }

    pub fn dlq_count(&self) -> usize {
        let map = self.inner.read().expect("store lock poisoned");
        map.values()
            .filter(|r| r.state == EventState::DeadLettered)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_state_transitions_and_payload_conflicts() {
        let store = MemoryStore::new();
        let (rec, created) = store
            .register_or_get(
                "idem-1".into(),
                "evt-1".into(),
                "order.created".into(),
                "billing".into(),
                "hash-1".into(),
                "0123456789abcdef0123456789abcdef".into(),
                serde_json::json!({}),
            )
            .expect("insert succeeds");
        assert!(created);
        assert_eq!(rec.state, EventState::Received);

        let err = store.register_or_get(
            "idem-1".into(),
            "evt-1".into(),
            "order.created".into(),
            "billing".into(),
            "hash-2".into(),
            "0123456789abcdef0123456789abcdef".into(),
            serde_json::json!({}),
        );
        assert_eq!(err.unwrap_err(), StoreError::PayloadConflict);

        assert_eq!(store.mark_processing("idem-1").unwrap().attempts, 1);
        assert_eq!(
            store
                .mark_dead_lettered("idem-1", "boom".into())
                .unwrap()
                .state,
            EventState::DeadLettered
        );
        assert_eq!(store.dlq_count(), 1);
        assert_eq!(store.replay_from_dlq("idem-1").unwrap().replay_count, 1);
        assert_eq!(store.mark_processing("idem-1").unwrap().attempts, 1);
        assert_eq!(
            store.mark_succeeded("idem-1").unwrap().state,
            EventState::Succeeded
        );
        assert_eq!(
            store.replay_from_dlq("idem-1").unwrap_err(),
            StoreError::InvalidTransition
        );
    }

    #[test]
    fn revert_replay_restores_dead_lettered_record_counters() {
        let store = MemoryStore::new();
        store
            .register_or_get(
                "idem-revert".into(),
                "evt-revert".into(),
                "order.failed".into(),
                "billing".into(),
                "hash-revert".into(),
                "0123456789abcdef0123456789abcdef".into(),
                serde_json::json!({}),
            )
            .unwrap();
        store.mark_processing("idem-revert").unwrap();
        store.mark_retry("idem-revert", "err-1".into()).unwrap();
        store.mark_processing("idem-revert").unwrap();
        store
            .mark_dead_lettered("idem-revert", "permanent boom".into())
            .unwrap();

        let (replayed, previous) = store.replay_from_dlq_with_snapshot("idem-revert").unwrap();
        assert_eq!(replayed.state, EventState::Received);
        assert_eq!(replayed.attempts, 0);
        assert_eq!(replayed.replay_count, 1);
        assert_eq!(replayed.last_error, None);

        let reverted = store.revert_replay("idem-revert", &previous).unwrap();
        assert_eq!(reverted.state, EventState::DeadLettered);
        assert_eq!(reverted.attempts, 2);
        assert_eq!(reverted.replay_count, 0);
        assert_eq!(reverted.last_error.as_deref(), Some("permanent boom"));
    }
}
