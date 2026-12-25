//! What `runner` and `lab` both do.

use std::future::Future;
use std::io::{ErrorKind, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gadk_eval::{Outcome as ScoreOutcome, ScoreResult};
use gadk_eval_monitor::ExperimentReport;
use gadk_platform::env::{EnvProvider, ProcessEnv};
use gadk_prompts::DEFAULT_REFRESH_INTERVAL;
use gadk_server::authn::{Authenticator, GoogleOidcConfig, google_oidc};
pub use gadk_server::lifecycle::shutdown_signal;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::agent::{AgentBundle, LoadOptions, RootHeader, Team};
use crate::config::{AuthEntry, AuthType, PlatformFile, Provider, SessionsEntry, read_yaml};
use crate::cost::{COST_CAP_REACHED, INTERRUPTED};
use crate::error::{Error, Problem};
use crate::experiment::{ExperimentPlan, GitState, Outcome, RunOptions};
use crate::output::Output;
use crate::serve::{ServeConfig, serve};
use crate::telemetry::LogOutput;
use crate::tools::EndpointKind;
use crate::{sessions, telemetry};

/// The exit code of an experiment stopped by its cost cap.
pub const EXIT_COST_CAP: u8 = 3;
/// The exit code of an experiment in which every run failed.
const EXIT_FAILED: u8 = 2;
/// The exit code of an experiment that a signal or its time limit stopped, with a partial report.
const EXIT_INTERRUPTED: u8 = 4;
/// The exit code after a second signal, with no report: what a shell gives for Ctrl-C.
const EXIT_KILLED: i32 = 130;
/// How long the runs in progress, or storing the inputs before them, may go on after a signal or the
/// time limit. Kubernetes allows 30 seconds in all by default, too few for an output in a bucket.
const INTERRUPT_GRACE: Duration = Duration::from_secs(10);

/// Whether anyone still reads stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Present,
    /// It has left, as in `… | head -1`.
    Gone,
}

/// Prints a line of results. A reader that has left is not an error, because the work behind the
/// result is done or must still be finished. A loop that costs money for each line must stop.
pub fn print_result(line: impl std::fmt::Display) -> Result<Reader, Error> {
    match writeln!(std::io::stdout().lock(), "{line}") {
        Ok(()) => Ok(Reader::Present),
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(Reader::Gone),
        Err(e) => Err(Error::Runtime(format!("writing to stdout: {e}"))),
    }
}

/// Prints a line for people on stderr. Nothing useful can be done when that fails.
pub fn print_note(line: impl std::fmt::Display) {
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

pub fn load_team(models: &Path, tools: &Path) -> Result<Team, Error> {
    Team::load(models, tools, Arc::new(ProcessEnv))
}

/// Serves on a loopback address without authentication or stored sessions.
pub async fn serve_local(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    addr: SocketAddr,
) -> Result<(), Error> {
    if !addr.ip().is_loopback() {
        return Err(Error::Setup(format!(
            "local mode has no authentication, so it listens only on a loopback address, not {addr}"
        )));
    }
    let cfg = async { Ok(ServeConfig::local()) };
    start(team, agent_dir, endpoints, addr, cfg).await
}

/// Serves as `platform.yaml` says.
pub async fn serve_platform(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    platform: &Path,
) -> Result<(), Error> {
    let file: PlatformFile = read_yaml(platform)?;
    let (auth, _) = required(platform, &file)?;
    let authenticator = match auth.kind {
        AuthType::GoogleOidc => google_oidc(GoogleOidcConfig {
            audience: auth.audience.clone(),
            allowed_service_accounts: auth.allowed_service_accounts.clone(),
        })
        .map_err(|e| missing(platform, &format!("auth: {e}")))?,
    };
    serve_authenticated(team, agent_dir, endpoints, platform, authenticator).await
}

/// Like [`serve_platform`], with another sign-in than the one that `platform.yaml` names. For the
/// delivery test, whose cluster has no Google accounts.
pub async fn serve_authenticated(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    platform: &Path,
    authenticator: Arc<dyn Authenticator>,
) -> Result<(), Error> {
    let file: PlatformFile = read_yaml(platform)?;
    let (auth, sessions) = required(platform, &file)?;
    let url_env = &sessions.url_env;
    let url = ProcessEnv
        .var(url_env)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            missing(
                platform,
                &format!("environment variable {url_env} is not set"),
            )
        })?;
    refuse_fake_models(team, agent_dir, endpoints).await?;
    let cfg = async {
        Ok(ServeConfig {
            sessions: sessions::postgres(&url).await?,
            authenticator: Some(authenticator),
            act_as_users: auth.act_as_users,
            drain_delay: Duration::from_secs(file.drain_delay_seconds),
            drain_timeout: Duration::from_secs(file.drain_timeout_seconds),
        })
    };
    start(team, agent_dir, endpoints, file.listen, cfg).await
}

fn missing(platform: &Path, what: &str) -> Error {
    Problem::new(platform, what).into()
}

/// What `platform.yaml` must have outside local mode.
pub fn required<'a>(
    platform: &Path,
    file: &'a PlatformFile,
) -> Result<(&'a AuthEntry, &'a SessionsEntry), Error> {
    let auth = file.auth.as_ref();
    let auth = auth.ok_or_else(|| missing(platform, "auth: is required outside local mode"))?;
    let sessions = file.sessions.as_ref();
    let sessions =
        sessions.ok_or_else(|| missing(platform, "sessions: is required outside local mode"))?;
    Ok((auth, sessions))
}

/// Refuses an agent that uses a `fake` model, also as a fallback. It contacts nothing.
pub async fn refuse_fake_models(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
) -> Result<(), Error> {
    let options = LoadOptions {
        stand_ins: true,
        ..LoadOptions::new(endpoints)
    };
    let bundle = AgentBundle::load(agent_dir, team, &options).await?;
    for name in bundle
        .models
        .iter()
        .flat_map(|m| team.models.with_fallback(m))
    {
        if team
            .models
            .entry(name)
            .is_some_and(|e| e.provider == Provider::Fake)
        {
            return Err(Error::Setup(format!(
                "model {name:?} is fake; fake models are served only in local mode"
            )));
        }
    }
    Ok(())
}

/// Serves until a signal comes, also when it comes before `cfg` and the agent are ready.
async fn start(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    addr: SocketAddr,
    cfg: impl Future<Output = Result<ServeConfig, Error>>,
) -> Result<(), Error> {
    let mut shutdown = Box::pin(shutdown_signal());
    let header = RootHeader::load(&agent_dir.join("agent.yaml"))?;
    let providers = telemetry::init(&header.name, LogOutput::Stdout).await?;
    let options = LoadOptions {
        prompt_refresh: DEFAULT_REFRESH_INTERVAL,
        ..LoadOptions::new(endpoints)
    };
    let startup = async {
        let cfg = cfg.await?;
        let bundle = AgentBundle::load(agent_dir, team, &options).await?;
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| Error::Setup(format!("listening on {addr}: {e}")))?;
        Ok((cfg, bundle, listener))
    };
    let ready = tokio::select! {
        ready = startup => ready.map(Some),
        () = &mut shutdown => Ok(None),
    };
    let served = match ready {
        Ok(Some((cfg, bundle, listener))) => serve(listener, &bundle, cfg, shutdown).await,
        Ok(None) => {
            tracing::info!("stopped before serving");
            Ok(())
        }
        Err(e) => Err(e),
    };
    telemetry::shutdown(&providers).await;
    served
}

/// One run of an experiment from the command line.
pub struct ExperimentRun<'a> {
    pub models: &'a Path,
    pub tools: &'a Path,
    pub agent_dir: &'a Path,
    /// A file in `experiments/`, without `.yaml`.
    pub name: &'a str,
    pub out: &'a Path,
    /// Counted from the call; then the experiment stops as after a first signal.
    pub time_limit: Option<Duration>,
    /// The state of the checkout, when the files are not in it.
    pub git: Option<GitState>,
}

/// The file of the experiment `name`.
pub fn experiment_path(agent_dir: &Path, name: &str) -> Result<PathBuf, Error> {
    let folder = agent_dir.join("experiments");
    if name.contains(['/', '\\']) || name.contains("..") {
        return Err(Error::Setup(format!(
            "experiment {name:?}: must be the name of a file in experiments/, without .yaml; {}",
            there_are(experiment_names(&folder))
        )));
    }
    let path = folder.join(format!("{name}.yaml"));
    if !path.is_file() {
        return Err(Error::Setup(format!(
            "no experiment {name:?}: {} does not exist; {}",
            path.display(),
            there_are(experiment_names(&folder))
        )));
    }
    Ok(path)
}

/// Runs an experiment, printing what it will do and what came out. Returns the exit code. The
/// first signal or the time limit stops it with a partial report, and a second signal ends the
/// process.
pub async fn experiment(run: ExperimentRun<'_>) -> Result<u8, Error> {
    let stop = CancellationToken::new();
    let stored = CancellationToken::new();
    // Before the files are loaded: in a container nothing else would react to a signal.
    let first_signal = shutdown_signal();
    // On a task of its own, so that work which blocks this one does not hold up the signal.
    tokio::spawn(stop_early(
        first_signal,
        run.time_limit,
        stop.clone(),
        stored.clone(),
    ));
    let team = load_team(run.models, run.tools)?;
    let path = experiment_path(run.agent_dir, run.name)?;
    let plan = ExperimentPlan::load(run.agent_dir, &team, &path).await?;
    let header = RootHeader::load(&run.agent_dir.join("agent.yaml"))?;
    let providers = telemetry::init(&header.name, LogOutput::Stderr).await?;
    let options = RunOptions {
        grace: INTERRUPT_GRACE,
        git: run.git,
    };
    let done = match Output::open(run.out, &ProcessEnv) {
        Ok(output) => run_experiment(&plan, &team, &output, &stop, &options, &stored).await,
        Err(e) => Err(e),
    };
    telemetry::shutdown(&providers).await;
    done
}

/// Cancels `stop` at the first signal or when `time_limit` is over, and ends the process at the
/// signal after the first.
async fn stop_early(
    first_signal: impl Future<Output = ()>,
    time_limit: Option<Duration>,
    stop: CancellationToken,
    stored: CancellationToken,
) {
    let mut first_signal = std::pin::pin!(first_signal);
    let limit_reached = match time_limit {
        Some(limit) => tokio::time::timeout(limit, &mut first_signal)
            .await
            .is_err(),
        None => {
            (&mut first_signal).await;
            false
        }
    };
    // The time that the calls in progress have began with the first reason to stop.
    let stopped = Instant::now();
    if limit_reached {
        if !stored.is_cancelled() {
            stop.cancel();
            print_note(format_args!(
                "stopping: the time limit of {} seconds is reached; model calls in progress have {} seconds",
                time_limit.unwrap_or_default().as_secs(),
                INTERRUPT_GRACE.as_secs()
            ));
        }
        first_signal.await;
    }
    let second_signal = shutdown_signal();
    stop.cancel();
    if stored.is_cancelled() {
        print_note("sending telemetry, then stopping; a second signal ends it at once");
    } else {
        let left = INTERRUPT_GRACE.saturating_sub(stopped.elapsed());
        print_note(format_args!(
            "stopping: no new model call starts, and those in progress have {} seconds; a second signal ends it at once, without a report",
            left.as_millis().div_ceil(1000)
        ));
    }
    second_signal.await;
    std::process::exit(EXIT_KILLED);
}

/// The experiments in `folder`, without `.yaml`.
fn experiment_names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let names = entries.filter(|e| e.path().is_file()).filter_map(|e| {
        let name = e.file_name().into_string().ok()?;
        name.strip_suffix(".yaml").map(str::to_owned)
    });
    names.collect()
}

/// Lists names for a message about one that does not exist.
pub fn there_are(mut names: Vec<String>) -> String {
    if names.is_empty() {
        return "there are none".to_owned();
    }
    names.sort();
    format!("there are: {}", names.join(", "))
}

/// Cancels `stored` once the report is stored, or will not be.
async fn run_experiment(
    plan: &ExperimentPlan,
    team: &Team,
    output: &Output,
    stop: &CancellationToken,
    options: &RunOptions,
    stored: &CancellationToken,
) -> Result<u8, Error> {
    print_result(format_args!(
        "{} runs, at most ${} in model calls; calls in progress when that is reached can go past it",
        plan.runs(),
        plan.max_cost_usd()
    ))?;
    let ran = plan.run_until(team, output, stop, options).await;
    stored.cancel();
    let Outcome {
        report,
        record,
        warnings,
    } = ran?;
    for warning in warnings {
        print_note(format_args!("warning: {warning}"));
    }
    for line in failures(&report) {
        print_note(format_args!("warning: {line}"));
    }
    let nothing_scored = report.variant_stats().iter().all(|v| v.errors == v.runs);
    if nothing_scored {
        print_note("warning: every run failed, so nothing was compared");
    }
    if record.interrupted {
        print_note("stopped: interrupted, so the report is partial");
    } else if record.cost_cap_reached {
        print_note("stopped: the cost reached max_cost_usd, so the report is partial");
    }
    let estimate = match record.estimated_calls {
        0 => String::new(),
        n => format!(" (includes a worst-case estimate for {n} calls without token counts)"),
    };
    print_result(report.summary().trim_end())?;
    print_result(format_args!(
        "cost: ${:.4}{estimate}",
        record.total_cost_usd
    ))?;
    print_result(format_args!("report: {}", output.address(&record.report)))?;
    Ok(if record.interrupted {
        EXIT_INTERRUPTED
    } else if record.cost_cap_reached {
        EXIT_COST_CAP
    } else if nothing_scored {
        EXIT_FAILED
    } else {
        0
    })
}

/// One line for each variant with failed runs: how many, and why the first one failed. A run fails
/// by an error of its own or of a scorer.
fn failures(report: &ExperimentReport) -> Vec<String> {
    let mut out = Vec::new();
    for variant in &report.report.variants {
        let mut errors = variant.runs.iter().filter_map(|run| {
            let failed = |s: &&ScoreResult| s.outcome == ScoreOutcome::Error;
            let scorer = || run.scores.iter().find(failed).map(|s| &s.rationale);
            let error = run.transcript.error.as_ref().or_else(scorer)?;
            Some((run, error))
        });
        if let Some((run, error)) = errors.next() {
            out.push(format!(
                "variant {:?}: {} of {} runs failed; the first (case {:?}, run {}): {}",
                variant.name,
                1 + errors.count(),
                variant.runs.len(),
                run.case,
                run.run,
                cause(error)
            ));
        }
    }
    out
}

/// What an error text says, without repeating it: providers, tools and judges quote messages in
/// theirs. Only fixed texts and status codes come out.
fn cause(error: &str) -> String {
    let after = |marker: &str| error.split_once(marker).map(|(_, rest)| rest);
    for known in [COST_CAP_REACHED, "replied without token counts"] {
        if error.contains(known) {
            return match known {
                COST_CAP_REACHED => known.to_owned(),
                _ => format!("a model {known}, so its cost and tokens are unknown"),
            };
        }
    }
    for limit in ["max_model_calls", "max_total_tokens"] {
        if after("limit reached: ").is_some_and(|rest| rest.starts_with(limit)) {
            return format!("limit reached: {limit}");
        }
    }
    for marker in ["model API error ", "OpenAI API error: ", "(status "] {
        let code = after(marker).and_then(|rest| rest.get(..3));
        if let Some(code) = code.filter(|c| c.bytes().all(|b| b.is_ascii_digit())) {
            return format!("model API error {code}");
        }
    }
    for (marker, what) in [
        (
            "run timed out after ",
            "the run took longer than run_timeout_seconds allows",
        ),
        ("judge timed out after ", "the judge did not answer in time"),
        (
            "unparseable judge reply",
            "the judge's reply had the wrong form",
        ),
        (
            "state key does not exist",
            "a placeholder in an instruction has no value in the session state",
        ),
    ] {
        if error.contains(marker) {
            return what.to_owned();
        }
    }
    if error == INTERRUPTED || error.ends_with(&format!(": {INTERRUPTED}")) {
        return INTERRUPTED.to_owned();
    }
    "see the error in the report, which can quote messages".to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_cause_never_repeats_foreign_text() {
        for (error, want) in [
            (
                "turn 1: model API error 429 : secret",
                "model API error 429",
            ),
            ("turn 1: model API error 12x secret", "see the error"),
            (
                "openai: call failed: OpenAI API error: 401 secret",
                "model API error 401",
            ),
            (
                "judge model error: anthropicmodel: api error (status 529) [type=x]: secret",
                "model API error 529",
            ),
            (
                "turn 2: limit reached: max_total_tokens (30)",
                "limit reached: max_total_tokens",
            ),
            ("turn 2: limit reached: secret (30)", "see the error"),
            (
                "cost cap reached: max_cost_usd",
                "cost cap reached: max_cost_usd",
            ),
            ("run timed out after 1s", "run_timeout_seconds"),
            ("unparseable judge reply: secret", "wrong form"),
            ("turn 1: interrupted", "interrupted"),
            ("error tool \"x\" secret", "see the error"),
            (
                "model \"secret\" replied without token counts, so",
                "without token counts",
            ),
        ] {
            let got = cause(error);
            assert!(got.contains(want), "{error}: {got}");
            assert!(!got.contains("secret"), "{error}: {got}");
        }
    }
}
