//! Per-run limits on model calls, tokens and time, as a gadk plugin.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gadk_agent::{AgentError, Plugin, PluginConfig};
use gadk_genai::GenerateContentResponseUsageMetadata;
use gadk_model::{LlmResponse, MODEL_LABEL_KEY};
use parking_lot::Mutex;

use crate::config::Limits;
use crate::metrics::Metrics;

struct Run {
    calls: u32,
    tokens: u64,
    started: Instant,
}

struct RunLimits {
    max_calls: u32,
    max_tokens: u64,
    timeout: Option<Duration>,
    /// By invocation ID. gadk calls `after_run_callback` however a run ends, also when its stream
    /// is dropped, so no entry outlives its run.
    runs: Mutex<HashMap<String, Run>>,
    metrics: Option<Metrics>,
}

/// `limit reached: max_model_calls (20)`.
pub fn limit_message(name: &str, value: impl std::fmt::Display) -> String {
    format!("limit reached: {name} ({value})")
}

/// The first limit an error names, as [`limit_message`] writes it and without the text around it.
pub(crate) fn limit_in(error: &str) -> Option<String> {
    let (_, rest) = error.split_once("limit reached: ")?;
    let (name, rest) = rest.split_once(" (")?;
    let (value, _) = rest.split_once(')')?;
    let known = ["max_model_calls", "max_total_tokens", "run_timeout_seconds"].contains(&name);
    let value: u64 = value.parse().ok()?;
    known.then(|| limit_message(name, value))
}

/// The end of the error about a model that does not say how many tokens it used.
pub(crate) const NO_TOKEN_COUNTS: &str =
    "replied without token counts, so max_total_tokens cannot be checked";

impl RunLimits {
    /// Counts a model call about to start, or says which limit forbids it.
    fn start_call(&self, invocation: &str) -> Result<(), String> {
        let now = Instant::now();
        let mut runs = self.runs.lock();
        let run = runs.entry(invocation.to_owned()).or_insert(Run {
            calls: 0,
            tokens: 0,
            started: now,
        });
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
                if let Some(metrics) = &self.metrics {
                    metrics.limit_hit(name);
                }
                Err(limit_message(name, value))
            }
            None => {
                run.calls += 1;
                Ok(())
            }
        }
    }

    /// Counts the tokens of a complete reply. A reply without counts is an error, because the
    /// token limit would never be reached.
    fn add_reply(&self, invocation: &str, resp: &LlmResponse) -> Result<(), String> {
        let usage = resp.usage_metadata.as_ref();
        let Some((usage, tokens)) = usage.map(|u| (u, total(u))).filter(|(_, n)| *n > 0) else {
            let label = resp.custom_metadata.get(MODEL_LABEL_KEY);
            let label = label.and_then(|v| v.as_str()).unwrap_or_default();
            return Err(format!("model {label:?} {NO_TOKEN_COUNTS}"));
        };
        if let Some(run) = self.runs.lock().get_mut(invocation) {
            run.tokens = run.tokens.saturating_add(tokens);
        }
        if let Some(metrics) = &self.metrics {
            metrics.tokens("input", usage.prompt_token_count);
            metrics.tokens("output", output_tokens(usage));
        }
        Ok(())
    }
}

/// The plugin enforcing `limits` on every run. `check_time` is off in experiments, where the
/// evaluator bounds a whole case, and `metrics` is `None` there: the served agent has the same name,
/// and its alerts must not count them.
pub fn plugin(limits: &Limits, check_time: bool, metrics: Option<Metrics>) -> Plugin {
    enforce(Arc::new(RunLimits {
        max_calls: limits.max_model_calls,
        max_tokens: limits.max_total_tokens,
        timeout: check_time.then(|| limits.run_timeout()),
        runs: Mutex::new(HashMap::new()),
        metrics,
    }))
}

fn enforce(state: Arc<RunLimits>) -> Plugin {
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
            // Streamed chunks can lack the counts or repeat those of the complete reply, which
            // every model client sends last.
            let result = if resp.partial {
                Ok(None)
            } else {
                after
                    .add_reply(ctx.invocation_id(), &resp)
                    .map(|()| None)
                    .map_err(AgentError::Config)
            };
            Box::pin(async move { (resp, result) })
        })),
        after_run_callback: Some(Arc::new(move |ctx| {
            done.runs.lock().remove(ctx.invocation_id());
            Box::pin(async {})
        })),
        ..Default::default()
    })
}

/// The tokens of one reply. Some servers leave the total out, so the parts are added up as well.
fn total(u: &GenerateContentResponseUsageMetadata) -> u64 {
    let count = |n: i32| u64::try_from(n).unwrap_or(0);
    let parts = count(u.prompt_token_count)
        + count(u.candidates_token_count)
        + count(u.thoughts_token_count)
        + count(u.tool_use_prompt_token_count);
    parts.max(count(u.total_token_count))
}

/// Thinking tokens are billed as output.
fn output_tokens(u: &GenerateContentResponseUsageMetadata) -> i32 {
    u.candidates_token_count
        .saturating_add(u.thoughts_token_count)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use futures::StreamExt as _;
    use gadk_agent::{EventStream, RunConfig};
    use gadk_engine::runner::{RunOptions, Runner, RunnerConfig};
    use gadk_genai::Content;

    use super::*;
    use crate::agent::{AgentBundle, LoadOptions, Team};
    use crate::tools::EndpointKind;

    #[test]
    fn thinking_counts_as_output() {
        let usage = GenerateContentResponseUsageMetadata {
            candidates_token_count: 5,
            thoughts_token_count: 7,
            ..Default::default()
        };
        assert_eq!(output_tokens(&usage), 12);
    }

    fn usage(prompt: i32, output: i32, total: i32) -> GenerateContentResponseUsageMetadata {
        GenerateContentResponseUsageMetadata {
            prompt_token_count: prompt,
            candidates_token_count: output,
            total_token_count: total,
            ..Default::default()
        }
    }

    fn reply(usage: GenerateContentResponseUsageMetadata) -> LlmResponse {
        LlmResponse {
            usage_metadata: Some(usage),
            ..Default::default()
        }
    }

    #[test]
    fn a_missing_total_is_added_up() {
        let mut all = usage(10, 5, 0);
        assert_eq!(total(&all), 15);
        all.thoughts_token_count = 7;
        all.tool_use_prompt_token_count = 3;
        assert_eq!(total(&all), 25);
        // The larger of the two counts.
        assert_eq!(total(&usage(10, 5, 40)), 40);
        assert_eq!(total(&usage(10, 5, 1)), 15);
        assert_eq!(total(&usage(i32::MAX, i32::MAX, -1)), 2 * i32::MAX as u64);
    }

    #[test]
    fn a_reply_without_counts_is_an_error() {
        let l = limits(2, 100, None);
        let mut none = LlmResponse::default();
        none.custom_metadata
            .insert(MODEL_LABEL_KEY.to_owned(), "fast".into());
        let want =
            "model \"fast\" replied without token counts, so max_total_tokens cannot be checked";
        assert_eq!(l.add_reply("a", &none).unwrap_err(), want);
        none.usage_metadata = Some(usage(0, 0, 0));
        assert_eq!(l.add_reply("a", &none).unwrap_err(), want);
    }

    /// Runs an agent with `replies` until `stop` says to drop the stream, and returns how many
    /// runs are still counted afterwards.
    async fn counted_after(replies: &str, stop: impl AsyncFnOnce(&mut EventStream)) -> usize {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: String| std::fs::write(dir.path().join(name), text).unwrap();
        write(
            "models.yaml",
            format!("models:\n  main: {{provider: fake, model: f, replies: [{replies}]}}\n"),
        );
        write("tools.yaml", "tools: {}\n".to_owned());
        write(
            "agent.yaml",
            "agent_class: LoopAgent\nname: bot\nmax_iterations: 3\nsub_agents: [{config_path: w.yaml}]\n".to_owned(),
        );
        write(
            "w.yaml",
            "name: w\nmodel: main\ninstruction: Go.\n".to_owned(),
        );
        let path = |name: &str| dir.path().join(name);
        let env = Arc::new(gadk_platform::env::MapEnv::default());
        let team = Team::load(&path("models.yaml"), &path("tools.yaml"), env).unwrap();
        let options = LoadOptions::new(EndpointKind::Test);
        let bundle = AgentBundle::load(dir.path(), &team, &options)
            .await
            .unwrap();
        let state = Arc::new(limits(2, 100, None));
        let runner = Runner::new(RunnerConfig {
            app_name: "bot".to_owned(),
            agent: bundle.agent.clone(),
            session_service: crate::sessions::in_memory(),
            artifact_service: None,
            memory_service: None,
            plugin_config: gadk_engine::runner::PluginConfig {
                plugins: vec![enforce(state.clone())],
                ..Default::default()
            },
            auto_create_session: true,
            platform: Default::default(),
            compaction: None,
        })
        .unwrap();
        let mut events = runner.run(
            "u",
            "s",
            Some(Content::from_text("hi", gadk_genai::ROLE_USER)),
            RunConfig::default(),
            RunOptions::default(),
        );
        stop(&mut events).await;
        assert_eq!(state.runs.lock().len(), 1, "the run was counted");
        drop(events);
        // gadk ends a dropped run on a task of its own.
        tokio::time::sleep(Duration::from_millis(100)).await;
        state.runs.lock().len()
    }

    #[tokio::test]
    async fn no_count_outlives_its_run() {
        // Dropped after an event, and while the model is being asked.
        let after_event = counted_after("{text: hi}", async |events: &mut EventStream| {
            events.next().await.unwrap().unwrap();
        });
        assert_eq!(after_event.await, 0);
        let while_asking = counted_after("{hang: true}", async |events: &mut EventStream| {
            let waited = tokio::time::timeout(Duration::from_millis(200), events.next()).await;
            assert!(waited.is_err());
        });
        assert_eq!(while_asking.await, 0);
        // Ended by a limit, by a model's error and by a missing count.
        for replies in ["{text: hi}", "{error: {code: 400}}", "{no_tokens: true}"] {
            let failed = counted_after(
                replies,
                async |events: &mut EventStream| {
                    while events.next().await.unwrap().is_ok() {}
                },
            );
            assert_eq!(failed.await, 0, "{replies}");
        }
    }

    fn limits(max_calls: u32, max_tokens: u64, timeout: Option<Duration>) -> RunLimits {
        RunLimits {
            max_calls,
            max_tokens,
            timeout,
            runs: Mutex::new(HashMap::new()),
            metrics: None,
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
        l.add_reply("b", &reply(usage(0, 0, 100))).unwrap();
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
