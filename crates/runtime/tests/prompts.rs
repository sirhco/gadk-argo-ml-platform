//! Prompts changed on disk, the way a Kubernetes ConfigMap volume changes them.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fmt::{Debug, Write as _};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{TeamDir, main_model, save_prompt};
use gadk_prompts::{FileStore, PromptStore as _};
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

/// Turns a good prompt file into a bad one.
type Break = fn(&str) -> String;

/// Files that gadk would accept and `lab validate` refuses.
#[tokio::test]
async fn a_refresh_refuses_what_validate_refuses() {
    let warnings = Warnings::default();
    // The server and its refresh run on this test's thread.
    let collect = tracing_subscriber::registry().with(warnings.clone());
    let _guard = tracing::subscriber::set_default(collect);
    let t = TeamDir::new(&main_model("{echo_instruction: true}"));
    t.write(
        "agents/bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction_prompt: greet\n",
    );
    let prompts = t.agent_dir().join("prompts");
    save_prompt(&prompts.join("..v1"), "greet", "Say one.", true).await;
    publish(&prompts, "..v1");
    symlink("..data/greet.yaml", prompts.join("greet.yaml")).unwrap();
    let refresh = Duration::from_millis(20);
    let s = t.start_with(ServeConfig::local(), refresh).await;
    let mut runs = 0;
    let mut answer = async || {
        runs += 1;
        s.run_text("/run", &format!("s{runs}")).await.1
    };
    assert!(answer().await.contains("Say one."));

    let unknown_key = |good: &str| format!("{good}notes: private-note\n");
    let out_of_order = |good: &str| {
        let (head, versions) = good.split_once("versions:\n").unwrap();
        let second = versions.rfind("- name:").unwrap();
        let second = versions[..second].rfind('\n').unwrap() + 1;
        let (first, second) = versions.split_at(second);
        format!("{head}versions:\n{second}{first}")
    };
    let breaks: [(&str, &str, &str, Break); 2] = [
        ("Say one.", "Say two.", "unknown", unknown_key),
        ("Say two.", "Say three.", "ascending order", out_of_order),
    ];
    for (i, (old, new, why, break_it)) in breaks.into_iter().enumerate() {
        let (good, bad) = (format!("..good{i}"), format!("..bad{i}"));
        save_prompt(&prompts.join(&good), "greet", "private-draft", false).await;
        save_prompt(&prompts.join(&good), "greet", new, true).await;
        let text = std::fs::read_to_string(prompts.join(&good).join("greet.yaml")).unwrap();
        std::fs::create_dir(prompts.join(&bad)).unwrap();
        std::fs::write(prompts.join(&bad).join("greet.yaml"), break_it(&text)).unwrap();
        // Otherwise the test would say nothing about the platform's own check.
        let accepted = FileStore::new(prompts.join(&bad)).load_all().await;
        assert!(accepted.is_ok(), "{accepted:?}");

        let deadline = Instant::now() + Duration::from_secs(30);
        warnings.0.lock().unwrap().clear();
        publish(&prompts, &bad);
        let log = loop {
            let body = answer().await;
            assert!(body.contains(old), "{bad}: {body}");
            let log = warnings.0.lock().unwrap().clone();
            if log.contains("prompt registry refresh failed") {
                break log;
            }
            assert!(Instant::now() < deadline, "{bad}: no warning: {log}");
        };
        assert!(log.contains("greet.yaml") && log.contains(why), "{log}");
        assert!(!log.contains("private") && !log.contains(new), "{log}");
        // Also after the refresh that failed.
        let body = answer().await;
        assert!(body.contains(old), "{bad}: {body}");

        publish(&prompts, &good);
        while !answer().await.contains(new) {
            assert!(Instant::now() < deadline, "{good} is not used");
        }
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
