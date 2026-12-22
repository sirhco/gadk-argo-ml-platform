//! What `runner` and `lab` both do.

use std::future::Future;
use std::io::{ErrorKind, Write as _};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gadk_eval::{Outcome as ScoreOutcome, ScoreResult};
use gadk_eval_monitor::ExperimentReport;
use gadk_platform::env::{EnvProvider, ProcessEnv};
use gadk_prompts::DEFAULT_REFRESH_INTERVAL;
use gadk_server::authn::{GoogleOidcConfig, google_oidc};
use gadk_server::lifecycle::shutdown_signal;
use tokio::net::TcpListener;

use crate::agent::{AgentBundle, LoadOptions, RootHeader, Team};
use crate::config::{AuthType, PlatformFile, Provider, read_yaml};
use crate::error::Error;
use crate::experiment::{ExperimentPlan, Outcome};
use crate::serve::{ServeConfig, serve};
use crate::telemetry::LogOutput;
use crate::tools::EndpointKind;
use crate::{sessions, telemetry};

/// The exit code of an experiment stopped by its cost cap.
pub const EXIT_COST_CAP: u8 = 3;
/// The exit code of an experiment in which every run failed.
const EXIT_FAILED: u8 = 2;

/// Prints a line of results. A reader that has left, as in `… | head -1`, is not an error, because
/// the work behind the result is done or must still be finished.
pub fn print_result(line: impl std::fmt::Display) -> Result<(), Error> {
    match writeln!(std::io::stdout().lock(), "{line}") {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            Err(Error::Runtime(format!("writing to stdout: {e}")))
        }
        _ => Ok(()),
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
    let missing = |what: &str| Error::Setup(format!("{}: {what}", platform.display()));
    let auth = file
        .auth
        .ok_or_else(|| missing("auth: is required outside local mode"))?;
    let url_env = file
        .sessions
        .ok_or_else(|| missing("sessions: is required outside local mode"))?
        .url_env;
    let url = ProcessEnv
        .var(&url_env)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| missing(&format!("environment variable {url_env} is not set")))?;
    refuse_fake_models(team, agent_dir, endpoints).await?;
    let authenticator = match auth.kind {
        AuthType::GoogleOidc => google_oidc(GoogleOidcConfig {
            audience: auth.audience,
            allowed_service_accounts: auth.allowed_service_accounts,
        })
        .map_err(|e| missing(&format!("auth: {e}")))?,
    };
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

async fn refuse_fake_models(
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

/// Runs an experiment, printing what it will do and what came out. Returns the exit code.
pub async fn experiment(
    team: &Team,
    agent_dir: &Path,
    name: &str,
    out: &Path,
) -> Result<u8, Error> {
    if name.contains(['/', '\\']) || name.contains("..") {
        return Err(Error::Setup(format!(
            "experiment {name:?}: must be the name of a file in experiments/, without .yaml"
        )));
    }
    let path = agent_dir.join("experiments").join(format!("{name}.yaml"));
    let plan = ExperimentPlan::load(agent_dir, team, &path).await?;
    let header = RootHeader::load(&agent_dir.join("agent.yaml"))?;
    let providers = telemetry::init(&header.name, LogOutput::Stderr).await?;
    let done = run_experiment(&plan, team, out).await;
    telemetry::shutdown(&providers).await;
    done
}

async fn run_experiment(plan: &ExperimentPlan, team: &Team, out: &Path) -> Result<u8, Error> {
    print_result(format_args!(
        "{} runs, at most ${} in model calls; calls in progress when that is reached can go past it",
        plan.runs(),
        plan.max_cost_usd()
    ))?;
    let Outcome {
        report,
        record,
        warnings,
    } = plan.run(team, out).await?;
    for warning in warnings {
        print_note(format_args!("warning: {warning}"));
    }
    let nothing_scored = first_error_if_all_failed(&report);
    if let Some(cause) = &nothing_scored {
        print_note(format_args!(
            "warning: every run failed, so nothing was compared; the first: {cause}"
        ));
    }
    if record.cost_cap_reached {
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
    let stored = out.join("experiments").join(&record.report);
    print_result(format_args!("report: {}", stored.display()))?;
    Ok(if record.cost_cap_reached {
        EXIT_COST_CAP
    } else if nothing_scored.is_some() {
        EXIT_FAILED
    } else {
        0
    })
}

/// The first run's error, when every run has an error of its own or of a scorer.
fn first_error_if_all_failed(report: &ExperimentReport) -> Option<String> {
    let stats = report.variant_stats();
    if stats.iter().any(|v| v.errors < v.runs) {
        return None;
    }
    let run = report.report.variants.iter().flat_map(|v| &v.runs).next()?;
    let scorer = || {
        let failed = |s: &&ScoreResult| s.outcome == ScoreOutcome::Error;
        run.scores.iter().find(failed).map(|s| s.rationale.clone())
    };
    run.transcript.error.clone().or_else(scorer)
}
