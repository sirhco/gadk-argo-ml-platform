//! What `runner` and `lab` both do.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gadk_platform::env::{EnvProvider, ProcessEnv};
use gadk_prompts::DEFAULT_REFRESH_INTERVAL;
use gadk_server::authn::{GoogleOidcConfig, google_oidc};
use gadk_server::lifecycle::shutdown_signal;
use tokio::net::TcpListener;

use crate::agent::{AgentBundle, LoadOptions, Team};
use crate::config::{AuthType, PlatformFile, Provider, read_yaml};
use crate::error::Error;
use crate::experiment::ExperimentPlan;
use crate::serve::{ServeConfig, serve};
use crate::tools::EndpointKind;
use crate::{sessions, telemetry};

/// The exit code of an experiment stopped by its cost cap.
pub const EXIT_COST_CAP: u8 = 3;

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
    start(team, agent_dir, endpoints, addr, ServeConfig::local()).await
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
    let cfg = ServeConfig {
        sessions: sessions::postgres(&url).await?,
        authenticator: Some(authenticator),
        act_as_users: auth.act_as_users,
        drain_delay: Duration::from_secs(file.drain_delay_seconds),
        drain_timeout: Duration::from_secs(file.drain_timeout_seconds),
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

async fn start(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    addr: SocketAddr,
    cfg: ServeConfig,
) -> Result<(), Error> {
    let header = crate::agent::RootHeader::load(&agent_dir.join("agent.yaml"))?;
    let providers = telemetry::init(&header.name).await?;
    let shutdown = shutdown_signal();
    let options = LoadOptions {
        prompt_refresh: DEFAULT_REFRESH_INTERVAL,
        ..LoadOptions::new(endpoints)
    };
    let bundle = AgentBundle::load(agent_dir, team, &options).await?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| Error::Setup(format!("listening on {addr}: {e}")))?;
    let served = serve(listener, &bundle, cfg, shutdown).await;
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
    let path = agent_dir.join("experiments").join(format!("{name}.yaml"));
    let plan = ExperimentPlan::load(agent_dir, team, &path).await?;
    println!(
        "{} runs, at most ${} in model calls",
        plan.runs(),
        plan.max_cost_usd()
    );
    let outcome = plan.run(team, out).await?;
    println!("{}", outcome.report.summary().trim_end());
    println!("cost: ${:.4}", outcome.record.total_cost_usd);
    println!(
        "report: {}",
        out.join("experiments")
            .join(&outcome.record.report)
            .display()
    );
    if outcome.record.cost_cap_reached {
        eprintln!("stopped: the cost reached max_cost_usd, so the report is partial");
        return Ok(EXIT_COST_CAP);
    }
    Ok(0)
}
