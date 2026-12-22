//! `Chat`: conversations without a server.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{TeamDir, main_model};
use runtime::agent::{AgentBundle, LoadOptions};
use runtime::chat::Chat;
use runtime::tools::EndpointKind;

async fn chat(t: &TeamDir) -> Chat {
    let options = LoadOptions::new(EndpointKind::Test);
    let bundle = AgentBundle::load(&t.agent_dir(), &t.team(), &options)
        .await
        .unwrap();
    Chat::new(&bundle).unwrap()
}

#[tokio::test]
async fn messages_get_replies_in_turn() {
    let t = TeamDir::new(&main_model("{text: one}, {text: two}"));
    let chat = chat(&t).await;
    assert_eq!(chat.send("a").await.unwrap(), "one");
    assert_eq!(chat.send("b").await.unwrap(), "two");
}

#[tokio::test]
async fn a_failed_model_is_a_runtime_error_and_the_chat_goes_on() {
    let t = TeamDir::new(&main_model(
        "{error: {code: 400, message: broken}}, {text: ok}",
    ));
    let chat = chat(&t).await;
    let e = chat.send("a").await.unwrap_err();
    assert_eq!(e.exit_code(), 2);
    assert!(e.to_string().contains("broken"), "{e}");
    assert_eq!(chat.send("b").await.unwrap(), "ok");
}

#[tokio::test]
async fn the_limits_of_a_run_apply() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {run_timeout_seconds: 1}\n",
    );
    let e = chat(&t).await.send("a").await.unwrap_err().to_string();
    assert!(e.contains("run_timeout_seconds (1)"), "{e}");

    let t = TeamDir::new(&main_model(
        "{tokens: {input: 10, output: 10}, call: {name: x}}",
    ));
    t.write("agents/bot/deploy.yaml", "limits: {max_total_tokens: 15}\n");
    let e = chat(&t).await.send("a").await.unwrap_err().to_string();
    assert!(e.contains("max_total_tokens (15)"), "{e}");
}
