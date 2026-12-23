//! What the file parsers refuse, and that their errors never quote a file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use runtime::config::{
    DeployFile, ExperimentFile, ModelsFile, PlatformFile, PromptDoc, ToolsFile, parse_yaml,
    read_yaml,
};
use serde::de::DeserializeOwned;

/// A made-up value that no error may repeat.
const VALUE: &str = "made-up value 42";

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn error<T: DeserializeOwned>(text: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "file.yaml", text);
    match read_yaml::<T>(&path) {
        Ok(_) => panic!("accepted: {text}"),
        Err(p) => {
            assert_eq!(p.file, path);
            p.message
        }
    }
}

fn models_error(entry: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "models.yaml",
        &format!("models:\n  a: {{{entry}}}\n"),
    );
    ModelsFile::load(&path)
        .map(|_| panic!("accepted: {entry}"))
        .unwrap_err()
        .to_string()
}

fn tools_error(entry: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "tools.yaml",
        &format!("tools:\n  a: {{{entry}}}\n"),
    );
    ToolsFile::load(&path)
        .map(|_| panic!("accepted: {entry}"))
        .unwrap_err()
        .to_string()
}

#[test]
fn parse_errors_give_the_place_and_never_the_content() {
    let models = error::<ModelsFile>;
    let deploy = error::<DeployFile>;
    let platform = error::<PlatformFile>;
    let prompt = error::<PromptDoc>;
    let v = VALUE;
    let head = "models:\n  a:\n    provider: fake\n    model: f\n";
    for (got, want) in [
        // An unknown key: the key is named, its value is not.
        (
            models(&format!("{head}    api_key: {v}\n")),
            &["line 5 column 5", "`api_key`"][..],
        ),
        (
            platform(&format!("sessions: {{ url: {v} }}\n")),
            &["line 1 column 13", "`url`"],
        ),
        // A key that does not look like one may be a value in the wrong place.
        (
            models(&format!("{head}    {v}: x\n")),
            &["line 5 column 5", "unknown key"],
        ),
        (
            models(&format!("{head}    ? {v}\n    ? {v}\n")),
            &["line 5"],
        ),
        // The wrong type.
        (
            deploy(&format!("limits:\n  max_model_calls: {v}\n")),
            &["line 2 column 20", "`max_model_calls`"],
        ),
        (
            deploy(&format!("limits: {v}\n")),
            &["line 1 column 9", "`limits`"],
        ),
        (
            deploy(&format!("limits:\n  - {v}\n")),
            &["line 2 column 3", "`limits`"],
        ),
        (deploy(&format!("{v}\n")), &["line 1 column 1"]),
        (
            platform(&format!("drain_delay_seconds: 1\nlisten: {v}\n")),
            &["line 2 column 9", "`listen`"],
        ),
        (
            platform(&format!(
                "auth: {{type: google_oidc, audience: a, allowed_service_accounts: {v}}}\n"
            )),
            &["`allowed_service_accounts`"],
        ),
        (
            models(&format!("models:\n  a: {{model: f, provider: {v}}}\n")),
            &["line 2 column 27", "`provider`", "gemini_vertex"],
        ),
        (
            models(&format!("{head}    price: {{input: {v}, output: 1}}\n")),
            &["line 5 column 20", "`input`"],
        ),
        (
            models(&format!("models:\n  a: &x {v}\n  b: *x\n")),
            &["line 2"],
        ),
        (
            models(&format!("models:\n  a: !{} x\n", v.replace(' ', "-"))),
            &["line 2"],
        ),
        // Malformed YAML.
        (models(&format!("models:\n  a: \"{v}\n")), &["line"]),
        (models(&format!("models: [{v}\n")), &["line"]),
        (models(&format!("models:\n  a: {v}: {v}\n")), &["line 2"]),
        (models(&format!("models:\n  a: {v}\n b: {v}\n")), &["line"]),
        (
            models(&format!("models:\n  a: *{}\n", v.replace(' ', "-"))),
            &["line 2"],
        ),
        (models(&format!("models: {{}}\n---\n{v}\n")), &["line"]),
        // A value the parser refuses for its content.
        (
            prompt(&format!(
                "name: main\nversions:\n  - name: main\n    version: 1\n    template: t\n    meta: {{created_at: {v}, hash: a}}\n"
            )),
            &["line 6", "`created_at`"],
        ),
        (
            error::<ExperimentFile>("set: s\nvariants: []\n"),
            &["`max_cost_usd`"],
        ),
    ] {
        for want in want {
            assert!(got.contains(want), "{want}: {got}");
        }
        for word in ["made", "value-42", "value 42"] {
            assert!(!got.contains(word), "{got}");
        }
        assert!(!got.contains('\n'), "{got}");
    }
}

#[test]
fn a_duplicate_key_is_named() {
    let got = error::<DeployFile>("limits: {}\nlimits: {}\n");
    assert!(
        got.contains("line 2 column 1") && got.contains("`limits`"),
        "{got}"
    );
}

#[test]
fn checks_after_parsing_do_not_quote_values_either() {
    for got in [
        models_error(&format!("provider: fake, model: f, fallback: {VALUE}")),
        models_error(&format!(
            "provider: openai, model: f, base_url: {VALUE}, api_key_env: K"
        )),
        tools_error(&format!(
            "type: openapi, spec: {VALUE}, endpoints: {{live: {VALUE}}}"
        )),
    ] {
        assert!(!got.contains(VALUE), "{got}");
    }
}

#[test]
fn model_keys_need_the_right_provider_and_a_value() {
    for (entry, want) in [
        ("provider: openai, model: f, project: p", "project"),
        ("provider: openai, model: f, location: l", "location"),
        ("provider: fake, model: f, base_url: 'http://x'", "base_url"),
        (
            "provider: gemini_vertex, model: f, api_key_env: K",
            "api_key_env",
        ),
        (
            "provider: openai, model: f, replies: [{text: hi}]",
            "replies",
        ),
        ("provider: fake, model: ''", "model"),
        ("provider: openai, model: f, api_key_env: ''", "api_key_env"),
        (
            "provider: gemini_vertex, model: f, location: ''",
            "location",
        ),
        (
            "provider: gemini_vertex, model: f, location: l, project: ' '",
            "project",
        ),
        (
            "provider: openai, model: f, api_key_env: K, base_url: ''",
            "base_url",
        ),
        (
            "provider: openai, model: f, api_key_env: K, base_url: 'x.example/v1'",
            "base_url",
        ),
        (
            "provider: openai, model: f, api_key_env: K, base_url: 'http://'",
            "base_url",
        ),
        (
            "provider: openai, model: f, api_key_env: K, base_url: 'https:///v1'",
            "base_url",
        ),
        ("provider: anthropic_vertex, model: f", "location"),
        (
            "provider: fake, model: f, replies: [{call: {name: ''}}]",
            "replies[0].call.name",
        ),
    ] {
        let got = models_error(entry);
        assert!(
            got.contains(&format!("models.a.{want}: ")),
            "{entry}: {got}"
        );
    }
}

#[test]
fn tool_entries_are_checked() {
    let live = "endpoints: {live: 'https://a.example'}";
    for (entry, want) in [
        (format!("type: mcp, spec: s.yaml, {live}"), "spec"),
        (format!("type: openapi, {live}"), "spec"),
        (format!("type: openapi, spec: s.yaml, {live}"), "spec"),
        (
            "type: mcp, endpoints: {live: 'ftp://a.example'}".into(),
            "endpoints.live",
        ),
        (
            "type: mcp, endpoints: {live: 'https://a.example', test: a.example}".into(),
            "endpoints.test",
        ),
        (
            "type: mcp, endpoints: {live: 'http://'}".into(),
            "endpoints.live",
        ),
        (
            "type: mcp, endpoints: {live: 'http://a.example:99999'}".into(),
            "endpoints.live",
        ),
        (
            format!("type: mcp, {live}, auth: {{bearer_env: ''}}"),
            "auth.bearer_env",
        ),
    ] {
        let got = tools_error(&entry);
        assert!(got.contains(&format!("tools.a.{want}: ")), "{entry}: {got}");
    }
}

#[test]
fn an_openapi_tool_finds_its_document_next_to_the_file() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "s.yaml", "openapi: 3.0.0\n");
    let path = write(
        dir.path(),
        "tools.yaml",
        "tools:\n  a: {type: openapi, spec: s.yaml, endpoints: {live: 'http://a.example'}}\n",
    );
    assert_eq!(ToolsFile::load(&path).unwrap().tools.len(), 1);
}

#[test]
fn platform_values_must_not_be_empty() {
    let auth = |audience: &str, account: &str| {
        format!(
            "auth: {{type: google_oidc, audience: '{audience}', allowed_service_accounts: ['{account}']}}\n"
        )
    };
    for (text, want) in [
        ("sessions: {url_env: ''}\n".to_owned(), "url_env"),
        (auth("", "a@example.com"), "audience"),
        (auth("a", ""), "allowed_service_accounts"),
    ] {
        let got = error::<PlatformFile>(&text);
        assert!(got.contains(want), "{text}: {got}");
    }
}

#[test]
fn only_an_absent_deploy_file_means_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    assert!(DeployFile::load(dir.path()).is_ok());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("gone.yaml", dir.path().join("deploy.yaml")).unwrap();
        let problem = DeployFile::load(dir.path()).unwrap_err();
        assert_eq!(problem.file, dir.path().join("deploy.yaml"));
    }
}

#[test]
fn a_fixed_name_in_another_case_is_refused() {
    for (name, right) in [
        ("Deploy.yaml", "deploy.yaml"),
        ("deploy.YAML", "deploy.yaml"),
        ("Agent.yaml", "agent.yaml"),
        ("Prompts", "prompts"),
        ("EVALS", "evals"),
        ("Experiments", "experiments"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), name, "limits: {max_model_calls: 1}\n");
        let problem = DeployFile::load(dir.path()).unwrap_err();
        assert_eq!(problem.file, dir.path().join(name));
        let got = problem.to_string();
        assert!(got.contains(&format!("must be named {right}")), "{got}");
    }
}

#[test]
fn concurrent_runs_have_a_maximum() {
    let dir = tempfile::tempdir().unwrap();
    let load = |runs: u64| {
        write(
            dir.path(),
            "deploy.yaml",
            &format!("limits: {{max_concurrent_runs: {runs}}}\n"),
        );
        DeployFile::load(dir.path())
    };
    assert_eq!(load(10_000).unwrap().limits.max_concurrent_runs, 10_000);
    for runs in [10_001, u64::MAX] {
        let got = load(runs).unwrap_err().to_string();
        assert!(
            got.contains("limits.max_concurrent_runs: must be at most 10000"),
            "{got}"
        );
    }
}

#[test]
fn times_have_a_maximum() {
    let dir = tempfile::tempdir().unwrap();
    for (seconds, ok) in [(86_400, true), (86_401, false), (u64::MAX, false)] {
        write(
            dir.path(),
            "deploy.yaml",
            &format!("limits: {{run_timeout_seconds: {seconds}}}\n"),
        );
        match DeployFile::load(dir.path()) {
            Ok(_) => assert!(ok, "{seconds}"),
            Err(e) => {
                let got = e.to_string();
                let want = "limits.run_timeout_seconds: must be at most 86400";
                assert!(!ok && got.contains(want), "{seconds}: {got}");
            }
        }
        for key in ["drain_delay_seconds", "drain_timeout_seconds"] {
            let text = format!("{key}: {seconds}\n");
            if ok {
                assert!(parse_yaml::<PlatformFile>(&text).is_ok(), "{text}");
            } else {
                let got = error::<PlatformFile>(&text);
                let want = format!("`{key}` to be at most 86400");
                assert!(got.contains(&want), "{text}: {got}");
            }
        }
    }
}

#[test]
fn experiment_names_must_not_be_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "x.yaml",
        "set: ''\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    let got = ExperimentFile::load(&path).unwrap_err().to_string();
    assert!(got.contains("set: "), "{got}");
    for (extra, a, want) in [
        ("judge: ''\n", "", "judge: "),
        ("simulator: ''\n", "", "simulator: "),
        ("", ", model: ''", "variants[0].model: "),
        (
            "",
            ", prompt: {name: '', version: 1}",
            "variants[0].prompt.name: ",
        ),
    ] {
        let text =
            format!("set: s\nmax_cost_usd: 1\n{extra}variants: [{{name: a{a}}}, {{name: b}}]\n");
        let path = write(dir.path(), "x.yaml", &text);
        let got = ExperimentFile::load(&path).unwrap_err().to_string();
        assert!(got.contains(want), "{text}: {got}");
    }
}

fn prompt(created_at: &str, version: u32, percent: u32) -> String {
    format!(
        "name: main\nversions:\n  - {{name: main, version: 1, template: t, meta: {{created_at: \"{created_at}\", hash: a}}}}\n\
         rollouts: {{production: {{version: {version}, percent: {percent}}}}}\n"
    )
}

#[test]
fn a_prompt_file_follows_the_rules_of_gadks_store() {
    let now = "2026-12-21T23:58:19.838386Z";
    let dir = tempfile::tempdir().unwrap();
    let ok = |text: &str| {
        let path = write(dir.path(), "main.yaml", text);
        read_yaml::<PromptDoc>(&path).map(|_| ())
    };
    for percent in [1, 99] {
        assert_eq!(ok(&prompt(now, 1, percent)), Ok(()));
    }
    for percent in [0, 100, 300] {
        let got = error::<PromptDoc>(&prompt(now, 1, percent));
        assert!(got.contains("percent"), "{got}");
    }
    let got = error::<PromptDoc>(&prompt(now, 0, 10));
    assert!(got.contains("version"), "{got}");

    for good in [
        "2026-12-21T00:00:00Z",
        "2024-02-29t23:59:60.123456789z",
        "2000-02-29 00:00:00+05:30",
        "2026-12-31T23:59:59-23:59",
    ] {
        assert_eq!(ok(&prompt(good, 1, 10)), Ok(()), "{good}");
    }
    for bad in [
        "",
        "yesterday",
        "2026-12-21",
        "2026-12-21T00:00:00",
        "2026-13-01T00:00:00Z",
        "2026-00-01T00:00:00Z",
        "2026-04-31T00:00:00Z",
        "2026-02-29T00:00:00Z",
        "1900-02-29T00:00:00Z",
        "2026-12-00T00:00:00Z",
        "2026-12-21T24:00:00Z",
        "2026-12-21T00:60:00Z",
        "2026-12-21T00:00:61Z",
        "2026-12-21T00:00:00.Z",
        "2026-12-21T00:00:00+0530",
        "2026-12-21T00:00:00+24:00",
        "2026-12-21T00:00:00Z!",
        "+026-12-21T00:00:00Z",
        "2026-12-21T00:00:00\u{e9}",
        "202\u{e9}-12-21T00:00:00Z",
    ] {
        let got = error::<PromptDoc>(&prompt(bad, 1, 10));
        assert!(got.contains("created_at"), "{bad}: {got}");
    }
}
