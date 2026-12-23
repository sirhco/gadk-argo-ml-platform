//! Where an experiment's report, run record and inputs go: a folder or a bucket.

use std::collections::BTreeSet;
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gadk_eval_monitor::{ExperimentReport, MonitorError, ReportStore};
use gadk_platform::env::EnvProvider;
use jiff::Timestamp;
use tokio::time::Instant;

use crate::error::Error;
use crate::experiment::RunRecord;
use crate::inputs::Inputs;

/// The folders in the output. gadk's reports go to the first.
const REPORTS: &str = "experiments";
const RUNS: &str = "runs";
const INPUTS: &str = "inputs";

/// How long uploads are tried, requests in progress included. A stopped pod has 60 seconds in all: 10
/// for model calls or the inputs, these 30 for the results, and 5 for telemetry.
const RETRY_LIMIT: Duration = Duration::from_secs(30);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(8);

pub struct Output {
    store: ReportStore,
    /// As the user gave it.
    out: PathBuf,
    /// The folders that get written; none for a bucket.
    written: Vec<PathBuf>,
    in_bucket: bool,
    limit: Duration,
    pause: Duration,
}

impl Output {
    /// Opens `gs://<bucket>[/<prefix>]` or a folder. Checks that a folder can be written; for a
    /// bucket only storing something shows it, see [`put_inputs`](Self::put_inputs).
    pub fn open(out: &Path, env: &dyn EnvProvider) -> Result<Self, Error> {
        let setup = |path: &Path, e: &dyn std::fmt::Display| {
            Error::Setup(format!("output {}: {e}", path.display()))
        };
        let in_bucket = out.to_str().is_some_and(|s| s.starts_with("gs://"));
        let url = out
            .to_str()
            .filter(|s| in_bucket || !s.contains("://"))
            .ok_or_else(|| setup(out, &"must be a folder with a UTF-8 path, or a gs:// URL"))?;
        let mut written = Vec::new();
        for name in [REPORTS, RUNS].into_iter().filter(|_| !in_bucket) {
            let dir = out.join(name);
            let probe = dir.join(format!(".write-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(&probe, "test"))
                .and_then(|()| std::fs::remove_file(&probe))
                .and_then(|()| dir.canonicalize())
                .map(|dir| written.push(dir))
                .map_err(|e| setup(&dir, &e))?;
        }
        Ok(Self {
            store: ReportStore::open_with_env(url, env).map_err(|e| setup(out, &e))?,
            out: out.to_path_buf(),
            written,
            in_bucket,
            limit: RETRY_LIMIT,
            pause: FIRST_PAUSE,
        })
    }

    /// Tries uploads for `limit`, each for at most half of it, with `pause` after the first failure
    /// and twice as long after each other one.
    #[must_use]
    pub fn with_retry(self, limit: Duration, pause: Duration) -> Self {
        Self {
            limit,
            pause,
            ..self
        }
    }

    pub(crate) fn written(&self) -> &[PathBuf] {
        &self.written
    }

    /// Where the report `name` is, for people.
    pub(crate) fn address(&self, name: &str) -> String {
        self.out.join(REPORTS).join(name).display().to_string()
    }

    /// Stores a copy of the inputs in a bucket and returns its name. A folder gets none, because the
    /// files are beside it. On GKE a new pod can sign in only after a few seconds. Gives up when
    /// `interrupted` is over.
    pub(crate) async fn put_inputs(
        &self,
        experiment: &str,
        inputs: &Inputs,
        interrupted: impl Future<Output = ()>,
    ) -> Result<Option<String>, Error> {
        if !self.in_bucket {
            return Ok(None);
        }
        let stored = tokio::select! {
            stored = self.upload_inputs(experiment, inputs) => stored,
            () = interrupted => Err("interrupted".to_owned()),
        };
        stored.map(Some).map_err(|e| {
            Error::Setup(format!(
                "output {}: storing the inputs: {e}; nothing was run",
                self.out.display()
            ))
        })
    }

    async fn upload_inputs(&self, experiment: &str, inputs: &Inputs) -> Result<String, String> {
        let json = inputs.to_json();
        let mut retry = Retry::new(self);
        loop {
            // A new name each time: after a lost answer the old one is taken.
            let time = Timestamp::now().strftime("%Y%m%dT%H%M%SZ");
            let name = format!("{experiment}-{time}-{}.json", random_hex());
            let path = format!("{INPUTS}/{name}");
            let Err(e) = retry.attempt(self.create(&path, &json)).await else {
                return Ok(name);
            };
            if !retry.pause().await {
                return Err(e);
            }
        }
    }

    /// Stores the report and its run record, and names the report in both. Each retry stores both
    /// again under a new time: an account that may only create objects can get the same refusal for
    /// a name that is taken as for a missing permission. An upload that failed may still have stored
    /// its file, so the error names what to look for.
    pub(crate) async fn put(
        &self,
        report: &mut ExperimentReport,
        record: &mut RunRecord,
    ) -> Result<(), Error> {
        if !self.in_bucket {
            record.report = self
                .store
                .put_experiment(report)
                .await
                .map_err(Error::runtime)?;
            let path = self.out.join(RUNS).join(&record.report);
            return std::fs::write(path, to_json(record)?).map_err(Error::runtime);
        }
        let mut retry = Retry::new(self);
        let mut stored = None;
        let mut tried = BTreeSet::new();
        loop {
            // gadk's name for the report starts like this.
            let time = report.generated_at.strftime("%Y%m%dT%H%M%SZ");
            tried.insert(self.address(&format!("{}-{time}", report.name)));
            let pair = async {
                let put = self.store.put_experiment(report).await;
                record.report = put.map_err(|e| e.to_string())?;
                stored = Some(record.report.clone());
                let json = to_json(record).map_err(|e| e.to_string())?;
                self.create(&format!("{RUNS}/{}", record.report), &json)
                    .await
            };
            let Err(e) = retry.attempt(pair).await else {
                return Ok(());
            };
            if !retry.pause().await {
                let failed = match stored {
                    Some(name) => format!(
                        "the report is stored as {}, but storing its run record failed",
                        self.address(&name)
                    ),
                    None => "storing the report failed".to_owned(),
                };
                let tried: Vec<_> = tried.into_iter().collect();
                return Err(Error::Runtime(format!(
                    "{failed}: {e}. What failed may still be in the bucket, because an upload can \
                     succeed without an answer. Before you run this again, look for reports that \
                     start with {}, and for run records with the same names in {}",
                    tried.join(" or "),
                    self.out.join(RUNS).display()
                )));
            }
            report.generated_at = Timestamp::now();
        }
    }

    async fn create(&self, path: &str, json: &str) -> Result<(), String> {
        match self.store.put_file(path, json).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("{path} exists already")),
            Err(MonitorError::Store(e)) => Err(e),
            Err(e) => Err(e.to_string()),
        }
    }
}

fn to_json(record: &RunRecord) -> Result<String, Error> {
    serde_json::to_string_pretty(record).map_err(Error::runtime)
}

/// Eight random hexadecimal digits, for names that must differ.
pub fn random_hex() -> String {
    let random = RandomState::new().build_hasher().finish();
    format!("{:08x}", random & 0xffff_ffff)
}

/// The time left for one thing to store.
struct Retry {
    deadline: Instant,
    /// How long one attempt may take, so that one that hangs leaves time for another.
    longest: Duration,
    pause: Duration,
}

impl Retry {
    fn new(output: &Output) -> Self {
        Self {
            deadline: Instant::now() + output.limit,
            longest: output.limit / 2,
            pause: output.pause,
        }
    }

    async fn attempt<T>(
        &self,
        upload: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let end = self.deadline.min(Instant::now() + self.longest);
        tokio::time::timeout_at(end, upload)
            .await
            .unwrap_or_else(|_| Err("no answer in time".to_owned()))
    }

    /// Waits before the next attempt; `false` when there is no time for one.
    async fn pause(&mut self) -> bool {
        if Instant::now() + self.pause >= self.deadline {
            return false;
        }
        tokio::time::sleep(self.pause).await;
        self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        true
    }
}
