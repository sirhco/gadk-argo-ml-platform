//! Prompts changed on disk, the way a Kubernetes ConfigMap volume changes them.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fmt::{Debug, Write as _};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{TeamDir, main_model, save_prompt};
use runtime::serve::ServeConfig;
use tracing::field::Field;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use tracing_subscriber::util::SubscriberInitExt as _;

/// Collects the messages of warnings.
#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<String>>);

impl<S: Subscriber> Layer<S> for Warnings {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() == Level::WARN {
            event.record(&mut |field: &Field, value: &dyn Debug| {
                write!(self.0.lock().unwrap(), "{field}={value:?} ").unwrap();
            });
        }
    }
}

/// Points `prompts/..data` at `prompts/<version>`, atomically.
fn publish(prompts: &Path, version: &str) {
    let tmp = prompts.join("..tmp");
    symlink(version, &tmp).unwrap();
    std::fs::rename(&tmp, prompts.join("..data")).unwrap();
}

#[tokio::test]
async fn a_new_prompt_is_used_and_a_bad_one_is_not() {
    let warnings = Warnings::default();
    tracing_subscriber::registry().with(warnings.clone()).init();
    let t = TeamDir::new(&main_model("{echo_instruction: true}"));
    t.write(
        "agents/bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction_prompt: greet\n",
    );
    let prompts = t.agent_dir().join("prompts");
    save_prompt(&prompts.join("..v1"), "greet", "Say one.", true).await;
    save_prompt(&prompts.join("..v2"), "greet", "Say two.", true).await;
    std::fs::create_dir_all(prompts.join("..v3")).unwrap();
    let broken = "name: greet\nversions: sk-private\n";
    std::fs::write(prompts.join("..v3/greet.yaml"), broken).unwrap();
    save_prompt(&prompts.join("..v4"), "greet", "Say four.", false).await;
    publish(&prompts, "..v1");
    symlink("..data/greet.yaml", prompts.join("greet.yaml")).unwrap();

    let refresh = Duration::from_millis(50);
    let s = t.start_with(ServeConfig::local(), refresh).await;
    assert!(s.run_text("/run", "a").await.1.contains("Say one."));
    for (i, (version, want, warns)) in [
        ("..v2", "Say two.", false),
        ("..v3", "Say two.", true),
        ("..v4", "Say two.", true),
    ]
    .into_iter()
    .enumerate()
    {
        warnings.0.lock().unwrap().clear();
        publish(&prompts, version);
        tokio::time::sleep(refresh * 6).await;
        let (_, body) = s.run_text("/run", &format!("s{i}")).await;
        assert!(body.contains(want), "{version}: {body}");
        let log = warnings.0.lock().unwrap().clone();
        let warned = log.contains("prompt registry refresh failed");
        assert_eq!(warned, warns, "{version}: {log}");
        if version == "..v3" {
            assert!(log.contains("greet.yaml"), "{log}");
        }
        assert!(!log.contains("private"), "{log}");
    }
}

#[tokio::test]
async fn a_rollout_serves_both_versions() {
    let t = TeamDir::new(&main_model("{echo_instruction: true}"));
    t.write(
        "agents/bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction_prompt: greet\n",
    );
    t.prompt("greet", "Say one.", true).await;
    t.prompt("greet", "Say two.", false).await;
    let path = t.agent_dir().join("prompts/greet.yaml");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("rollouts:\n  production: {version: 2, percent: 50}\n");
    std::fs::write(&path, text).unwrap();
    let s = t.start().await;
    let mut replies = String::new();
    for i in 0..20 {
        replies += &s.run_text("/run", &format!("s{i}")).await.1;
    }
    assert!(replies.contains("Say one.") && replies.contains("Say two."));
}
