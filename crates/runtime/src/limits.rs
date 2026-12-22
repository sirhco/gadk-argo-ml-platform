//! Per-run limits on model calls, tokens and time, as a gadk plugin.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gadk_agent::{AgentError, Plugin, PluginConfig};
use gadk_genai::GenerateContentResponseUsageMetadata;
use parking_lot::Mutex;

use crate::config::Limits;
use crate::metrics::Metrics;

/// A run idle this long has ended without saying so (its client left).
const FORGET_AFTER: Duration = Duration::from_secs(3600);

struct Run {
    calls: u32,
    tokens: u64,
    started: Instant,
    used: Instant,
}

struct RunLimits {
    max_calls: u32,
    max_tokens: u64,
    timeout: Option<Duration>,
    runs: Mutex<HashMap<String, Run>>,
    metrics: Metrics,
}

/// `limit reached: max_model_calls (20)`.
pub fn limit_message(name: &str, value: impl std::fmt::Display) -> String {
    format!("limit reached: {name} ({value})")
}

impl RunLimits {
    /// Counts a model call about to start, or says which limit forbids it.
    fn start_call(&self, invocation: &str) -> Result<(), String> {
        let now = Instant::now();
        let mut runs = self.runs.lock();
        if !runs.contains_key(invocation) {
            runs.retain(|_, r| now.duration_since(r.used) < FORGET_AFTER);
        }
        let run = runs.entry(invocation.to_owned()).or_insert(Run {
            calls: 0,
            tokens: 0,
            started: now,
            used: now,
        });
        run.used = now;
        let reached = if run.calls >= self.max_calls {
            Some(("max_model_calls", u64::from(self.max_calls)))
        } else if run.tokens >= self.max_tokens {
            Some(("max_total_tokens", self.max_tokens))
        } else {
            self.timeout
                .filter(|t| now.duration_since(run.started) >= *t)
                .map(|t| ("run_timeout_seconds", t.as_secs()))
        };
        match reached {
            Some((name, value)) => {
                self.metrics.limit_hit(name);
                Err(limit_message(name, value))
            }
            None => {
                run.calls += 1;
                Ok(())
            }
        }
    }

    fn add_tokens(&self, invocation: &str, tokens: i32) {
        if let Some(run) = self.runs.lock().get_mut(invocation) {
            run.tokens += u64::try_from(tokens).unwrap_or(0);
        }
    }
}

/// The plugin enforcing `limits` on every run. `check_time` is off in experiments, where the
/// evaluator bounds a whole case.
pub fn plugin(limits: &Limits, check_time: bool, metrics: Metrics) -> Plugin {
    let state = Arc::new(RunLimits {
        max_calls: limits.max_model_calls,
        max_tokens: limits.max_total_tokens,
        timeout: check_time.then(|| limits.run_timeout()),
        runs: Mutex::new(HashMap::new()),
        metrics,
    });
    let (before, after, done) = (state.clone(), state.clone(), state);
    Plugin::new(PluginConfig {
        name: "run-limits".to_owned(),
        before_model_callback: Some(Arc::new(move |ctx, req| {
            let result = before
                .start_call(ctx.invocation_id())
                .map(|()| None)
                .map_err(AgentError::Config);
            Box::pin(async move { (req, result) })
        })),
        after_model_callback: Some(Arc::new(move |ctx, resp, _err| {
            // Streamed chunks can repeat the counts of the final reply.
            if !resp.partial
                && let Some(u) = &resp.usage_metadata
            {
                after.add_tokens(ctx.invocation_id(), u.total_token_count);
                after.metrics.tokens("input", u.prompt_token_count);
                after.metrics.tokens("output", output_tokens(u));
            }
            Box::pin(async move { (resp, Ok(None)) })
        })),
        after_run_callback: Some(Arc::new(move |ctx| {
            done.runs.lock().remove(ctx.invocation_id());
            Box::pin(async {})
        })),
        ..Default::default()
    })
}

/// Thinking tokens are billed as output, and count towards the token limit.
fn output_tokens(u: &GenerateContentResponseUsageMetadata) -> i32 {
    u.candidates_token_count
        .saturating_add(u.thoughts_token_count)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn thinking_counts_as_output() {
        let usage = GenerateContentResponseUsageMetadata {
            candidates_token_count: 5,
            thoughts_token_count: 7,
            ..Default::default()
        };
        assert_eq!(output_tokens(&usage), 12);
    }

    fn limits(max_calls: u32, max_tokens: u64, timeout: Option<Duration>) -> RunLimits {
        RunLimits {
            max_calls,
            max_tokens,
            timeout,
            runs: Mutex::new(HashMap::new()),
            metrics: Metrics::new("test"),
        }
    }

    #[test]
    fn each_limit_is_named_and_runs_are_separate() {
        let l = limits(2, 100, None);
        l.start_call("a").unwrap();
        l.start_call("a").unwrap();
        assert_eq!(
            l.start_call("a").unwrap_err(),
            "limit reached: max_model_calls (2)"
        );
        l.start_call("b").unwrap();
        l.add_tokens("b", 100);
        assert_eq!(
            l.start_call("b").unwrap_err(),
            "limit reached: max_total_tokens (100)"
        );
        let l = limits(2, 100, Some(Duration::ZERO));
        assert_eq!(
            l.start_call("c").unwrap_err(),
            "limit reached: run_timeout_seconds (0)"
        );
    }
}
