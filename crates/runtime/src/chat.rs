//! Talks to an agent without a server.

use futures::StreamExt as _;
use gadk_agent::RunConfig;
use gadk_engine::runner::{PluginConfig, RunOptions, Runner, RunnerConfig};
use gadk_genai::Content;

use crate::agent::AgentBundle;
use crate::error::Error;
use crate::limits::{self, limit_message};
use crate::metrics::Metrics;

const USER: &str = "local";

/// One conversation, kept in memory.
pub struct Chat {
    runner: Runner,
    limits: crate::config::Limits,
    session: String,
}

impl Chat {
    pub fn new(bundle: &AgentBundle) -> Result<Self, Error> {
        let name = bundle.agent.name().to_owned();
        let runner = Runner::new(RunnerConfig {
            app_name: name.clone(),
            agent: bundle.agent.clone(),
            session_service: crate::sessions::in_memory(),
            artifact_service: None,
            memory_service: None,
            plugin_config: PluginConfig {
                plugins: vec![limits::plugin(
                    &bundle.limits,
                    true,
                    Some(Metrics::new(&name)),
                )],
                ..Default::default()
            },
            auto_create_session: true,
            platform: Default::default(),
            compaction: None,
        })
        .map_err(Error::runtime)?;
        Ok(Self {
            runner,
            limits: bundle.limits.clone(),
            session: "chat".to_owned(),
        })
    }

    /// Sends one message and returns the agent's text.
    pub async fn send(&self, text: &str) -> Result<String, Error> {
        let mut events = self.runner.run(
            USER,
            &self.session,
            Some(Content::from_text(text, gadk_genai::ROLE_USER)),
            RunConfig::default(),
            RunOptions::default(),
        );
        let run = async {
            let mut out = String::new();
            while let Some(event) = events.next().await {
                let response = event.map_err(Error::runtime)?.response;
                if response.partial {
                    continue;
                }
                for part in response.content.iter().flat_map(|c| &c.parts) {
                    if !part.thought {
                        out.push_str(&part.text);
                    }
                }
            }
            Ok(out)
        };
        let deadline = self.limits.run_timeout();
        tokio::time::timeout(deadline, run)
            .await
            .unwrap_or_else(|_| {
                Err(Error::Runtime(limit_message(
                    "run_timeout_seconds",
                    deadline.as_secs(),
                )))
            })
    }
}
