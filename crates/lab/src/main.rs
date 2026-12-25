//! `lab`: create, check, try, compare and serve agents from a team folder.

mod chat;
mod check;
mod cluster;
mod deploy;
mod env;
mod files;
mod follow;
mod job;
mod known;
mod kubectl;
mod new;
mod prompt;
mod render;
mod stage;

use std::io::IsTerminal as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use runtime::agent::{AgentBundle, LoadOptions};
use runtime::chat::Chat;
use runtime::commands::{ExperimentRun, print_note, print_result, shutdown_signal, there_are};
use runtime::config::{ClusterFile, GitopsTool, read_yaml};
use runtime::experiment::git_state;
use runtime::output::random_hex;
use runtime::tools::EndpointKind;
use runtime::validate::validate;
use runtime::{Error, commands};
use tokio::io::BufReader;

use crate::env::{Environment, NewEnvironment};
use crate::job::Submission;
use crate::kubectl::Kubectl;

#[derive(Parser)]
#[command(name = "lab", version, about = "Build and compare agents")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create an agent folder.
    New {
        /// Its name: lowercase letters, digits and '-', starting with a letter, at most 40 characters.
        /// In agent.yaml each '-' becomes '_'.
        agent: String,
    },
    /// Check one agent, or all of them and the environments in deploy/.
    Validate {
        /// A folder in agents/; without it, all of them, and every environment.
        agent: Option<String>,
    },
    /// Send one message, or chat until end of input.
    Run {
        /// The agent's folder in agents/.
        agent: String,
        /// The message; without it, each line of input is one.
        message: Option<String>,
        /// Use the tools' live endpoints instead of their test endpoints.
        #[arg(long)]
        live_tools: bool,
    },
    /// Serve an agent on this machine.
    Serve {
        /// The agent's folder in agents/.
        agent: String,
        /// Use the tools' live endpoints instead of their test endpoints.
        #[arg(long)]
        live_tools: bool,
        /// A loopback address, because there is no authentication.
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
    },
    /// Compare variants of an agent. Ctrl-C stops it and stores a partial report.
    Experiment {
        /// The agent's folder in agents/.
        agent: String,
        /// A file in the agent's experiments/, without .yaml.
        name: String,
        /// Where to store the report: a folder or gs://<bucket>[/<prefix>] [default: .lab/reports in the team folder].
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Run an experiment on the cluster, with the files as they are now, and follow it. Ctrl-C ends
    /// only the following.
    Submit {
        /// The agent's folder in agents/.
        agent: String,
        /// A file in the agent's experiments/, without .yaml.
        name: String,
        /// Print the job's name and do not follow it.
        #[arg(long)]
        detach: bool,
        #[command(flatten)]
        cluster: ClusterArgs,
    },
    /// List the jobs on the cluster.
    Jobs {
        #[command(flatten)]
        cluster: ClusterArgs,
    },
    /// Print a job's output, and follow it to its end. Ctrl-C ends only this command.
    Logs {
        /// The job's name, as `lab jobs` shows it.
        job: String,
        #[command(flatten)]
        cluster: ClusterArgs,
    },
    /// Stop a job, which stores a partial report, and print its output to the end.
    Stop {
        /// The job's name, as `lab jobs` shows it.
        job: String,
        #[command(flatten)]
        cluster: ClusterArgs,
    },
    /// Manage environments: the Kubernetes files in deploy/ that agents share.
    Env {
        #[command(subcommand)]
        command: EnvCommand,
    },
    /// Write an agent's files for an environment to deploy/. Nothing reaches the cluster until they
    /// are merged.
    Deploy {
        /// The agent's folder in agents/.
        agent: String,
        /// The environment's folder in deploy/.
        env: String,
        /// Take the agent as it is in this environment, for example to promote it from staging.
        #[arg(long)]
        from: Option<String>,
    },
    /// Manage prompts.
    Prompt {
        #[command(subcommand)]
        command: PromptCommand,
    },
}

#[derive(clap::Args)]
struct ClusterArgs {
    /// The kubectl context to use instead of the current one.
    #[arg(long)]
    context: Option<String>,
    /// How many seconds the cluster may be out of reach. Tests shorten it.
    #[arg(long, hide = true, default_value_t = 300)]
    give_up_after: u64,
}

impl ClusterArgs {
    fn limit(&self) -> Duration {
        Duration::from_secs(self.give_up_after)
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Gitops {
    ArgoCd,
    Flux,
}

#[derive(clap::Args)]
struct NewEnv {
    /// Its name, by the rule for agent names.
    env: String,
    /// The tool that brings what is merged to the cluster.
    #[arg(long)]
    gitops: Gitops,
    /// The URL of this repository, as the cluster reaches it.
    #[arg(long)]
    repository: String,
    /// The runner: <name>@sha256:<digest>, from the release notes.
    #[arg(long)]
    image: String,
    /// The folder with models.yaml in the repository.
    #[arg(long, default_value = ".")]
    path: String,
    /// The branch that is deployed.
    #[arg(long, default_value = "main")]
    branch: String,
    /// The Kubernetes namespace [default: agents-<env>].
    #[arg(long)]
    namespace: Option<String>,
    /// The URL of Prometheus, which decides on a canary.
    #[arg(long, required_unless_present = "no_canary")]
    prometheus: Option<String>,
    /// The URL of the OpenTelemetry collector that agents send metrics to.
    #[arg(long, required_unless_present = "no_canary")]
    otlp_endpoint: Option<String>,
    /// Replace pods one after the other as new ones get ready, without comparing them.
    #[arg(long)]
    no_canary: bool,
}

#[derive(Subcommand)]
enum EnvCommand {
    /// Create an environment in deploy/.
    New(NewEnv),
    /// Write base/, setup/ and gitops/ again, after a change to environment.yaml or a new `lab`.
    Update {
        /// The environment's folder in deploy/.
        env: String,
        /// Another runner: <name>@sha256:<digest>.
        #[arg(long)]
        image: Option<String>,
    },
}

#[derive(Subcommand)]
enum PromptCommand {
    /// Add a version of a prompt.
    Save {
        /// The agent's folder in agents/.
        agent: String,
        /// The prompt's name: lowercase letters, digits, '.', '_' and '-', starting with a letter or
        /// digit, no '/'. A new name makes a new prompt.
        prompt: String,
        /// The file with the prompt's text.
        #[arg(long)]
        file: PathBuf,
        /// Move this label to the new version, for example `production`.
        #[arg(long)]
        label: Option<String>,
    },
    /// Use another version of a prompt in an environment.
    Use {
        /// The agent's folder in deploy/<env>/agents/.
        agent: String,
        /// The prompt's name, with its folder if it is in one.
        prompt: String,
        /// A version that the environment has. `lab deploy` brings new ones.
        version: u32,
        /// The environment's folder in deploy/.
        #[arg(long = "in", value_name = "ENV")]
        env: String,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::try_parse().unwrap_or_else(|e| {
        let _ = e.print();
        std::process::exit(i32::from(e.use_stderr()))
    });
    match run(cli.command).await {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            print_note(&e);
            ExitCode::from(e.exit_code())
        }
    }
}

async fn run(command: Command) -> Result<u8, Error> {
    let cwd = std::env::current_dir().map_err(Error::runtime)?;
    let root = team_root(&cwd);
    if let Command::New { agent } = &command {
        new::new_agent(&cwd, root.as_deref(), agent).await?;
        return Ok(0);
    }
    let root = root.ok_or_else(|| {
        Error::Setup(
            "no models.yaml here or in a parent folder; start with `lab new <agent>`".into(),
        )
    })?;
    let team = || commands::load_team(&root.join("models.yaml"), &root.join("tools.yaml"));
    match command {
        Command::New { .. } => Ok(0),
        Command::Validate { agent } => {
            let all = agent.is_none();
            let agents = match agent {
                Some(a) => vec![a],
                None => {
                    let names = agent_names(&root)?;
                    if names.is_empty() {
                        let dir = root.join("agents");
                        return Err(Error::Setup(format!("no agents in {}", dir.display())));
                    }
                    names
                }
            };
            let dirs = agents
                .iter()
                .map(|a| agent_dir(&root, a))
                .collect::<Result<Vec<_>, _>>()?;
            let checked =
                validate(&root.join("models.yaml"), &root.join("tools.yaml"), &dirs).await;
            // A problem with an agent must not hide one in an environment.
            let environments = match all {
                true => check::environments(&root).await,
                false => Ok(Vec::new()),
            };
            let environments = match (checked, environments) {
                (Err(Error::Invalid(mut a)), Err(Error::Invalid(b))) => {
                    a.0.extend(b.0);
                    return Err(Error::Invalid(a));
                }
                (checked, environments) => {
                    checked?;
                    environments?
                }
            };
            for agent in agents {
                print_result(format_args!("{agent}: ok"))?;
            }
            for env in environments {
                print_result(format_args!("deploy/{env}: ok"))?;
            }
            Ok(0)
        }
        Command::Run {
            agent,
            message,
            live_tools,
        } => {
            let options = LoadOptions::new(endpoints(live_tools));
            let bundle = AgentBundle::load(&agent_dir(&root, &agent)?, &team()?, &options).await?;
            let chat = Chat::new(&bundle)?;
            match message {
                Some(m) => {
                    print_result(chat.send(&m).await?)?;
                }
                None => {
                    let interactive = std::io::stdin().is_terminal();
                    chat::talk(&chat, BufReader::new(tokio::io::stdin()), interactive).await?;
                }
            }
            Ok(0)
        }
        Command::Serve {
            agent,
            live_tools,
            listen,
        } => {
            let dir = agent_dir(&root, &agent)?;
            commands::serve_local(&team()?, &dir, endpoints(live_tools), listen).await?;
            Ok(0)
        }
        Command::Experiment { agent, name, out } => {
            let dir = agent_dir(&root, &agent)?;
            // Before the reports folder is made.
            team()?;
            let out = match out {
                Some(out) => out,
                // Git ignores the reports, so they do not mark the next run as changed.
                None => new::reports_folder(&root.join(".lab"))?,
            };
            commands::experiment(ExperimentRun {
                models: &root.join("models.yaml"),
                tools: &root.join("tools.yaml"),
                agent_dir: &dir,
                name: &name,
                out: &out,
                time_limit: None,
                git: None,
            })
            .await
        }
        Command::Submit {
            agent,
            name,
            detach,
            cluster,
        } => {
            let dir = agent_dir(&root, &agent)?;
            let file = cluster_file(&root)?;
            let sent = files::collect(&root, &agent, &name).await?;
            job::check_env(&file, &sent.env_names)?;
            // The image has no Git, and the pod no checkout.
            let (git, warnings) = git_state("git", &dir);
            warnings.iter().for_each(print_note);
            let kube = connect(&file, &cluster).await?;
            let job = job::job_name(&agent, &name, &random_hex()[..6]);
            // One listener from here to the end, so that no Ctrl-C is lost.
            let mut interrupt = std::pin::pin!(shutdown_signal());
            let Some(user) = cluster::user(&kube, &job, interrupt.as_mut()).await? else {
                return Ok(cluster::INTERRUPTED);
            };
            let submission = Submission {
                cluster: &file,
                agent: &agent,
                experiment: &name,
                user: &user,
                mark: &random_hex(),
                git: git.commit.as_deref().zip(git.dirty),
                env_names: &sent.env_names,
                files: &sent.files,
            };
            let limit = cluster.limit();
            cluster::submit(&kube, &submission, &job, limit, !detach, interrupt).await
        }
        Command::Jobs { cluster } => {
            cluster::jobs(&connect(&cluster_file(&root)?, &cluster).await?).await
        }
        Command::Logs { job, cluster } => {
            let kube = connect(&cluster_file(&root)?, &cluster).await?;
            cluster::logs(&kube, &job, cluster.limit()).await
        }
        Command::Stop { job, cluster } => {
            let kube = connect(&cluster_file(&root)?, &cluster).await?;
            cluster::stop(&kube, &job, cluster.limit()).await
        }
        Command::Env {
            command: EnvCommand::New(new),
        } => {
            let new = NewEnvironment {
                name: new.env,
                gitops: match new.gitops {
                    Gitops::ArgoCd => GitopsTool::ArgoCd,
                    Gitops::Flux => GitopsTool::Flux,
                },
                repository: new.repository,
                branch: new.branch,
                path: new.path,
                namespace: new.namespace,
                image: new.image,
                prometheus: new.prometheus,
                otlp_endpoint: new.otlp_endpoint,
                canary: !new.no_canary,
            };
            env::new_environment(&root, &new)?;
            Ok(0)
        }
        Command::Env {
            command: EnvCommand::Update { env, image },
        } => {
            env::update(&root, &env, image.as_deref()).await?;
            Ok(0)
        }
        Command::Deploy { agent, env, from } => {
            if from.is_none() {
                agent_dir(&root, &agent)?;
            }
            let env = Environment::load(&root, &env)?;
            deploy::deploy(&root, &agent, &env, from.as_deref()).await?;
            Ok(0)
        }
        Command::Prompt {
            command:
                PromptCommand::Use {
                    agent,
                    prompt,
                    version,
                    env,
                },
        } => {
            prompt::use_version(&Environment::load(&root, &env)?, &agent, &prompt, version)?;
            Ok(0)
        }
        Command::Prompt {
            command:
                PromptCommand::Save {
                    agent,
                    prompt,
                    file,
                    label,
                },
        } => {
            let dir = agent_dir(&root, &agent)?;
            prompt::save(&dir, &agent, &prompt, &file, label.as_deref()).await?;
            Ok(0)
        }
    }
}

fn endpoints(live: bool) -> EndpointKind {
    if live {
        EndpointKind::Live
    } else {
        EndpointKind::Test
    }
}

fn cluster_file(root: &Path) -> Result<ClusterFile, Error> {
    let path = root.join("cluster.yaml");
    // A broken link is a problem with the file, not an absent one.
    if path.symlink_metadata().is_err() {
        return Err(Error::Setup(format!(
            "no {}, which says where experiments run; docs/CLUSTER.md in the platform's repository explains it",
            path.display()
        )));
    }
    Ok(read_yaml(&path)?)
}

/// Says which cluster is about to be used, before it is.
async fn connect(file: &ClusterFile, args: &ClusterArgs) -> Result<Kubectl, Error> {
    let (context, namespace) = (args.context.clone(), file.namespace.clone());
    let kube = Kubectl::new(context, namespace, args.limit()).await?;
    print_note(format_args!(
        "context {}, namespace {}",
        job::printable(&kube.context),
        kube.namespace
    ));
    Ok(kube)
}

/// The nearest folder, upward, with a `models.yaml`.
fn team_root(from: &Path) -> Option<PathBuf> {
    from.ancestors()
        .find(|d| d.join("models.yaml").is_file())
        .map(Path::to_path_buf)
}

fn agent_dir(root: &Path, agent: &str) -> Result<PathBuf, Error> {
    let agents = root.join("agents");
    let dir = agents.join(agent);
    let problem = match new::check_agent_name(agent) {
        Ok(()) if dir.is_dir() => return Ok(dir),
        Ok(()) => format!("no agent {agent:?} in {}", agents.display()),
        Err(e) => e.to_string(),
    };
    let names = there_are(agent_names(root)?);
    Err(Error::Setup(format!("{problem}; {names}")))
}

fn agent_names(root: &Path) -> Result<Vec<String>, Error> {
    let dir = root.join("agents");
    let mut names = Vec::new();
    if dir.is_dir() {
        for entry in std::fs::read_dir(&dir).map_err(Error::runtime)? {
            let entry = entry.map_err(Error::runtime)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            // Tools keep folders such as `.idea`; no agent name starts with a '.'.
            if entry.path().is_dir() && !name.starts_with('.') {
                names.push(name);
            }
        }
    }
    names.sort();
    Ok(names)
}
