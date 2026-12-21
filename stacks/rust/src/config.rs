use std::env;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    pub listen_addr: String,
    pub service_name: String,
    pub hmac_secret: String,
    pub hmac_secret_secondary: Option<String>,
    pub replay_window: Duration,
    pub worker_count: usize,
    pub queue_capacity: usize,
    pub max_attempts: u32,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    pub shutdown_timeout: Duration,
    pub otlp_endpoint: Option<String>,
    pub otlp_export_interval: Duration,
    pub git_sha: String,
    pub build_id: String,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let hmac_secret = env::var("WEBHOOK_HMAC_SECRET")
            .unwrap_or_default()
            .trim()
            .to_string();
        if hmac_secret.is_empty() {
            return Err("WEBHOOK_HMAC_SECRET must be non-empty".to_string());
        }
        let hmac_secret_secondary = env::var("WEBHOOK_HMAC_SECRET_SECONDARY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let cfg = Self {
            listen_addr: env_or("LISTEN_ADDR", "0.0.0.0:8080"),
            service_name: env_or("SERVICE_NAME", "webhook-ingestor"),
            hmac_secret,
            hmac_secret_secondary,
            replay_window: Duration::from_secs(env_parse("WEBHOOK_REPLAY_WINDOW_SECONDS", 300)),
            worker_count: env_parse("WEBHOOK_WORKER_COUNT", 4),
            queue_capacity: env_parse("WEBHOOK_QUEUE_CAPACITY", 64),
            max_attempts: env_parse("WEBHOOK_MAX_ATTEMPTS", 3),
            base_backoff: Duration::from_millis(env_parse("WEBHOOK_BASE_BACKOFF_MS", 50)),
            max_backoff: Duration::from_millis(env_parse("WEBHOOK_MAX_BACKOFF_MS", 2000)),
            shutdown_timeout: Duration::from_secs(env_parse("SHUTDOWN_TIMEOUT_SECONDS", 15)),
            otlp_endpoint: env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            otlp_export_interval: Duration::from_secs(env_parse(
                "OTEL_EXPORT_INTERVAL_SECONDS",
                15,
            )),
            git_sha: env_or("GIT_SHA", option_env!("GIT_SHA").unwrap_or("dev")),
            build_id: env_or("BUILD_ID", option_env!("BUILD_ID").unwrap_or("local")),
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.hmac_secret.is_empty() {
            return Err("WEBHOOK_HMAC_SECRET must be non-empty".to_string());
        }
        if self.replay_window.is_zero() {
            return Err("replay_window must be > 0".to_string());
        }
        if self.worker_count == 0 || self.worker_count > 256 {
            return Err(format!("worker_count out of range: {}", self.worker_count));
        }
        if self.queue_capacity == 0 || self.queue_capacity > 100_000 {
            return Err(format!(
                "queue_capacity out of range: {}",
                self.queue_capacity
            ));
        }
        if self.max_attempts == 0 || self.max_attempts > 20 {
            return Err(format!("max_attempts out of range: {}", self.max_attempts));
        }
        if self.base_backoff.is_zero() || self.max_backoff < self.base_backoff {
            return Err(
                "base_backoff must be > 0 and max_backoff must be >= base_backoff".to_string(),
            );
        }
        if self.shutdown_timeout.is_zero() {
            return Err("shutdown_timeout must be > 0".to_string());
        }
        if self.otlp_export_interval.is_zero() {
            return Err("otlp_export_interval must be > 0".to_string());
        }
        Ok(())
    }
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_parse<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|s| s.trim().parse::<T>().ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_config() -> Config {
        Config {
            listen_addr: "127.0.0.1:8080".into(),
            service_name: "webhook-ingestor".into(),
            hmac_secret: "secret".into(),
            hmac_secret_secondary: None,
            replay_window: Duration::from_secs(300),
            worker_count: 4,
            queue_capacity: 64,
            max_attempts: 3,
            base_backoff: Duration::from_millis(50),
            max_backoff: Duration::from_millis(2000),
            shutdown_timeout: Duration::from_secs(15),
            otlp_endpoint: None,
            otlp_export_interval: Duration::from_secs(15),
            git_sha: "dev".into(),
            build_id: "local".into(),
        }
    }

    #[test]
    fn validate_accepts_valid_config() {
        assert!(valid_config().validate().is_ok());
    }

    #[test]
    fn validate_rejects_zero_durations() {
        let mut cfg = valid_config();
        cfg.replay_window = Duration::ZERO;
        assert!(cfg.validate().is_err());

        let mut cfg = valid_config();
        cfg.base_backoff = Duration::ZERO;
        assert!(cfg.validate().is_err());

        let mut cfg = valid_config();
        cfg.shutdown_timeout = Duration::ZERO;
        assert!(cfg.validate().is_err());

        let mut cfg = valid_config();
        cfg.otlp_export_interval = Duration::ZERO;
        assert!(cfg.validate().is_err());
    }
}
