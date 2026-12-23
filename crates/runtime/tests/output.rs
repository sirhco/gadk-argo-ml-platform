//! Experiments that store their output in a bucket.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use common::{Answer, Bucket, TeamDir, main_model};
use runtime::Error;
use runtime::experiment::{ExperimentPlan, Outcome, RunOptions};
use runtime::output::Output;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

fn team() -> TeamDir {
    let t = TeamDir::new(&main_model("{text: hi}"));
    t.write(
        "agents/bot/evals/s.yaml",
        "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n",
    );
    t.write(
        "agents/bot/experiments/x.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    t
}

/// Runs the experiment with retries for `limit`. Also returns the number of model calls.
async fn run(
    t: &TeamDir,
    out: &Path,
    bucket: &Bucket,
    limit: Duration,
) -> (Result<Outcome, Error>, usize) {
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
        .await
        .unwrap();
    let output = Output::open(out, &bucket.env())
        .unwrap()
        .with_retry(limit, Duration::from_millis(10));
    let (stop, options) = (CancellationToken::new(), RunOptions::default());
    let done = plan.run_until(&team, &output, &stop, &options).await;
    (done, team.models.fake("main").unwrap().calls())
}

/// The hash of saved inputs, as docs/DATA_CONTRACTS.md describes it.
fn hash_of(files: &Value) -> String {
    use sha2::{Digest as _, Sha256};

    let files: BTreeMap<_, _> = files.as_object().unwrap().iter().collect();
    let mut hash = Sha256::new();
    for (name, content) in files {
        for text in [name.as_str(), content["text"].as_str().unwrap()] {
            hash.update((text.len() as u64).to_be_bytes());
            hash.update(text);
        }
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

const LONG: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_millis(300);

async fn in_bucket(
    script: &[(&'static str, Answer)],
    limit: Duration,
) -> (Bucket, Result<Outcome, Error>, usize) {
    let bucket = Bucket::start(script).await;
    let (done, calls) = run(&team(), Path::new("gs://bucket/lab"), &bucket, limit).await;
    (bucket, done, calls)
}

#[tokio::test]
async fn a_bucket_gets_what_a_folder_gets_and_the_inputs() {
    let (bucket, done, calls) = in_bucket(&[], LONG).await;
    let record = done.unwrap().record;
    assert_eq!(calls, 2);
    let [(report, _)] = &bucket.folder("experiments")[..] else {
        panic!("one report")
    };
    let [(run_record, stored)] = &bucket.folder("runs")[..] else {
        panic!("one record")
    };
    let [(inputs, copy)] = &bucket.folder("inputs")[..] else {
        panic!("one copy")
    };
    assert_eq!((report, run_record), (&record.report, &record.report));
    assert_eq!(stored, &serde_json::to_value(&record).unwrap());
    assert_eq!(record.inputs.as_deref(), Some(inputs.as_str()));
    assert!(inputs.starts_with("x-"), "{inputs}");
    assert_eq!(copy["inputs_sha256"], *record.inputs_sha256);
    assert!(
        copy["files"]["agent/agent.yaml"]["text"]
            .as_str()
            .unwrap()
            .contains("Be brief.")
    );
    assert_eq!(hash_of(&copy["files"]), record.inputs_sha256);

    let t = team();
    let folder = t.dir.path().join("out");
    let local = run(&t, &folder, &bucket, LONG).await.0.unwrap().record;
    assert_eq!(
        (local.inputs.as_ref(), &local.inputs_sha256),
        (None, &record.inputs_sha256)
    );
    let read = |name: &str| -> Value {
        let path = folder.join(name).join(&local.report);
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&read("runs")), keys(stored));
    let variants = |v: &Value| v["variants"].clone();
    assert_eq!(
        variants(&read("experiments")),
        variants(&bucket.folder("experiments")[0].1)
    );
}

#[tokio::test]
async fn without_the_inputs_no_model_is_called() {
    let twice = [("inputs/", Answer::Refuse(503)), ("inputs/", Answer::Lose)];
    let (bucket, done, calls) = in_bucket(&twice, LONG).await;
    let named = done.unwrap().record.inputs.unwrap();
    assert_eq!(calls, 2);
    let copies = bucket.folder("inputs");
    assert_eq!(copies.len(), 2, "each attempt has a name of its own");
    assert!(copies.iter().any(|(name, _)| *name == named));

    let (bucket, done, calls) = in_bucket(&[("inputs/", Answer::Refuse(403)); 100], SHORT).await;
    let e = done.err().unwrap();
    assert_eq!((e.exit_code(), calls), (1, 0), "{e}");
    assert!(
        e.to_string().contains("gs://bucket/lab") && e.to_string().contains("403"),
        "{e}"
    );
    assert!(bucket.objects.lock().unwrap().is_empty());
}

#[tokio::test]
async fn storing_the_results_is_retried() {
    for script in [
        &[
            ("experiments/", Answer::Refuse(503)),
            ("experiments/", Answer::Refuse(403)),
        ][..],
        // The first name is then taken, which this bucket reports as 403.
        &[("experiments/", Answer::Lose)],
        &[("runs/", Answer::Refuse(503))],
        &[("runs/", Answer::Lose)],
    ] {
        let (bucket, done, _) = in_bucket(script, LONG).await;
        let record = done.unwrap().record;
        let named = |folder: &str| {
            bucket
                .folder(folder)
                .into_iter()
                .find(|(n, _)| *n == record.report)
        };
        assert!(named("experiments").is_some(), "{script:?}");
        assert_eq!(
            named("runs").unwrap().1["report"],
            *record.report,
            "{script:?}"
        );
    }
}

#[tokio::test]
async fn what_could_not_be_stored_is_named() {
    for (folder, want, stored) in [
        ("experiments/", "the results are lost", 0),
        ("runs/", "but not its run record", 1),
    ] {
        let (bucket, done, calls) = in_bucket(&[(folder, Answer::Refuse(500)); 100], SHORT).await;
        let e = done.err().unwrap();
        assert_eq!((e.exit_code(), calls), (2, 2), "{e}");
        assert!(e.to_string().contains(want), "{e}");
        assert!(bucket.folder("experiments").len() >= stored);
    }
}
