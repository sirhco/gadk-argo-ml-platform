//! Runs one agent in a container: `serve`, `validate` and `experiment`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use runtime::Error;
use runtime::commands::{self, ExperimentRun};
use runtime::experiment::GitState;
use runtime::tools::EndpointKind;
use runtime::validate::validate;

#[derive(Parser)]
#[command(name = "runner", version, about = "Runs one agent")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Files {
    /// The agent folder.
    #[arg(long)]
    agent: PathBuf,
    /// The models file.
    #[arg(long)]
    models: PathBuf,
    /// The tools file.
    #[arg(long)]
    tools: PathBuf,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the agent over HTTP.
    Serve {
        #[command(flatten)]
        files: Files,
        /// The platform file; required without --local.
        #[arg(long, required_unless_present = "local")]
        platform: Option<PathBuf>,
        /// No authentication, sessions in memory, loopback only; ignores --platform.
        #[arg(long)]
        local: bool,
        /// The address in local mode.
        #[arg(long, requires = "local", default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        /// Use the tools' test endpoints.
        #[arg(long)]
        test_tools: bool,
    },
    /// Check the agent without contacting a model or a tool.
    Validate {
        #[command(flatten)]
        files: Files,
    },
    /// Compare variants of the agent.
    Experiment {
        #[command(flatten)]
        files: Files,
        /// The experiment: a file name in `experiments/`, without `.yaml`.
        #[arg(long)]
        name: String,
        /// Where to store the report: a folder or gs://<bucket>[/<prefix>].
        #[arg(long)]
        out: PathBuf,
        /// Stop after this many seconds, with a partial report.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        time_limit: Option<u64>,
        /// The commit of the checkout the files come from, when they are not in one.
        #[arg(long, requires = "git_dirty")]
        git_commit: Option<String>,
        /// Whether that checkout had uncommitted changes.
        #[arg(long, requires = "git_commit", action = clap::ArgAction::Set)]
        git_dirty: Option<bool>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    // clap exits with 2 on bad arguments; here that is invalid input, so 1.
    let cli = Cli::try_parse().unwrap_or_else(|e| {
        let _ = e.print();
        std::process::exit(i32::from(e.use_stderr()))
    });
    match run(cli.command).await {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            commands::print_note(&e);
            ExitCode::from(e.exit_code())
        }
    }
}

async fn run(command: Command) -> Result<u8, Error> {
    match command {
        Command::Serve {
            files,
            platform,
            local,
            listen,
            test_tools,
        } => {
            let team = commands::load_team(&files.models, &files.tools)?;
            let endpoints = if test_tools {
                EndpointKind::Test
            } else {
                EndpointKind::Live
            };
            match platform {
                Some(p) if !local => {
                    commands::serve_platform(&team, &files.agent, endpoints, &p).await?;
                }
                _ => commands::serve_local(&team, &files.agent, endpoints, listen).await?,
            }
            Ok(0)
        }
        Command::Validate { files } => {
            let agents = std::slice::from_ref(&files.agent);
            validate(&files.models, &files.tools, agents).await?;
            commands::print_result(format_args!("{}: ok", files.agent.display()))?;
            Ok(0)
        }
        Command::Experiment {
            files,
            name,
            out,
            time_limit,
            git_commit,
            git_dirty,
        } => {
            commands::experiment(ExperimentRun {
                models: &files.models,
                tools: &files.tools,
                agent_dir: &files.agent,
                name: &name,
                out: &out,
                time_limit: time_limit.map(Duration::from_secs),
                git: git_commit.map(|commit| GitState {
                    commit: Some(commit),
                    dirty: git_dirty,
                }),
            })
            .await
        }
    }
}
