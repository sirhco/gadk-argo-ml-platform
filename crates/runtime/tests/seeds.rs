//! Replays the parser seeds in `testdata/fuzz/<file kind>/`: `ok-*` must parse, `bad-*` must not,
//! and none may panic.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use runtime::config::{
    ClusterFile, DeployFile, EnvironmentFile, ExperimentFile, ModelsFile, PlatformFile, PromptDoc,
    ToolsFile, parse_yaml,
};
use serde::de::DeserializeOwned;

fn replay<T: DeserializeOwned>(kind: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/fuzz")
        .join(kind);
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let result = parse_yaml::<T>(&text).map(|_| ());
        assert_eq!(
            result.is_ok(),
            name.starts_with("ok-"),
            "{kind}/{name}: {result:?}"
        );
        // Every prefix is a file cut short; it may parse or not, but must not panic.
        for (end, _) in text.char_indices() {
            let _ = parse_yaml::<T>(&text[..end]);
        }
        seen += 1;
    }
    assert!(seen > 0, "no seeds for {kind}");
}

#[test]
fn models() {
    replay::<ModelsFile>("models");
}

#[test]
fn tools() {
    replay::<ToolsFile>("tools");
}

#[test]
fn platform() {
    replay::<PlatformFile>("platform");
}

#[test]
fn deploy() {
    replay::<DeployFile>("deploy");
}

#[test]
fn experiment() {
    replay::<ExperimentFile>("experiment");
}

#[test]
fn prompt() {
    replay::<PromptDoc>("prompt");
}

#[test]
fn cluster() {
    replay::<ClusterFile>("cluster");
}

#[test]
fn environment() {
    replay::<EnvironmentFile>("environment");
}
