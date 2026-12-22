//! Postgres sessions. Runs when `TEST_DATABASE_URL` is set, as it is in CI.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{TeamDir, main_model};
use runtime::serve::ServeConfig;
use runtime::sessions;

#[tokio::test]
async fn conversations_survive_a_restart() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        assert!(
            std::env::var("CI").is_err(),
            "CI must set TEST_DATABASE_URL"
        );
        println!("skipped: TEST_DATABASE_URL is not set");
        return;
    };
    let t = TeamDir::new(&main_model("{text: remembered}"));
    let id = format!("s{}", std::process::id());
    let start = || async {
        let cfg = ServeConfig {
            sessions: sessions::postgres(&url).await.unwrap(),
            ..ServeConfig::local()
        };
        t.start_with(cfg, Duration::ZERO).await
    };
    let s = start().await;
    assert_eq!(s.run_text("/run", &id).await.0, 200);
    drop(s);
    let s = start().await;
    let path = format!("/apps/bot/users/u/sessions/{id}");
    let got = s
        .http
        .get(s.url(&path))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(got.contains("remembered"), "{got}");
    drop(s);

    // docs/DATA_CONTRACTS.md allows one run at a time in a session: another one that writes first
    // makes this one fail. In the same test, because it needs the tables made above.
    t.write(
        "models.yaml",
        &main_model("{text: slow, delay_ms: 1500}, {text: quick}"),
    );
    let s = start().await;
    let slow = s.run("/run", &id);
    let quick = async {
        while s.calls("main") == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        s.run("/run", &id).await.status()
    };
    let (slow, quick) = tokio::join!(slow, quick);
    assert_eq!((slow.status().as_u16(), quick.as_u16()), (500, 200));
    let error = slow.text().await.unwrap();
    assert!(error.contains("stale session error"), "{error}");
}

#[tokio::test]
async fn only_postgres_urls_are_accepted() {
    let e = sessions::postgres("sqlite::memory:").await.err().unwrap();
    assert_eq!(e.exit_code(), 1);
}
