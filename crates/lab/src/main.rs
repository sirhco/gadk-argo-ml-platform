//! `lab`: create, check, try, compare and serve agents from a team folder.

mod new;

use std::io::{IsTerminal as _, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _};
use runtime::agent::{AgentBundle, LoadOptions};
use runtime::chat::Chat;
use runtime::commands::{print_note, print_result};
use runtime::tools::EndpointKind;
use runtime::validate::validate;
use runtime::{Error, commands};
use tokio::io::{AsyncBufReadExt as _, BufReader};

#[derive(Parser)]
#[command(name = "lab", version, about = "Build and compare agents")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create an agent folder.
    New { agent: String },
    /// Check one agent, or all of them.
    Validate { agent: Option<String> },
    /// Send one message, or chat until end of input.
    Run {
        agent: String,
        message: Option<String>,
        /// Use the tools' live endpoints instead of their test endpoints.
        #[arg(long)]
        live_tools: bool,
    },
    /// Serve an agent on this machine.
    Serve {
        agent: String,
        /// Use the tools' live endpoints instead of their test endpoints.
        #[arg(long)]
        live_tools: bool,
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
    },
    /// Compare variants of an agent.
    Experiment {
        agent: String,
        name: String,
        /// Where to store the report [default: .lab/reports in the team folder].
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Manage prompts.
    Prompt {
        #[command(subcommand)]
        command: PromptCommand,
    },
}

#[derive(Subcommand)]
enum PromptCommand {
    /// Add a version of a prompt.
    Save {
        agent: String,
        prompt: String,
        /// The file with the prompt's text.
        #[arg(long)]
        file: PathBuf,
        /// Move this label to the new version, for example `production`.
        #[arg(long)]
        label: Option<String>,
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
        new::create(&cwd, root.as_deref(), agent).await?;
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
            let agents = match agent {
                Some(a) => vec![a],
                None => agent_names(&root)?,
            };
            let dirs = agents
                .iter()
                .map(|a| agent_dir(&root, a))
                .collect::<Result<Vec<_>, _>>()?;
            validate(&root.join("models.yaml"), &root.join("tools.yaml"), &dirs).await?;
            for agent in agents {
                print_result(format_args!("{agent}: ok"))?;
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
            chat(&Chat::new(&bundle)?, message).await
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
            let (dir, team) = (agent_dir(&root, &agent)?, team()?);
            let out = match out {
                Some(out) => out,
                None => {
                    // Git ignores the reports, so they do not mark the next run as changed.
                    new::write_if_absent(&root.join(".lab/.gitignore"), "*\n")?;
                    root.join(".lab/reports")
                }
            };
            commands::experiment(&team, &dir, &name, &out).await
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
            let dir = agent_dir(&root, &agent)?.join("prompts");
            save_prompt(&dir, &prompt, &file, label.as_deref()).await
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

/// The nearest folder, upward, with a `models.yaml`.
fn team_root(from: &Path) -> Option<PathBuf> {
    from.ancestors()
        .find(|d| d.join("models.yaml").is_file())
        .map(Path::to_path_buf)
}

fn agent_dir(root: &Path, agent: &str) -> Result<PathBuf, Error> {
    new::check_agent_name(agent)?;
    let dir = root.join("agents").join(agent);
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(Error::Setup(format!(
            "no agent {agent:?} in {}",
            root.join("agents").display()
        )))
    }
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
    if names.is_empty() {
        return Err(Error::Setup(format!("no agents in {}", dir.display())));
    }
    names.sort();
    Ok(names)
}

async fn chat(chat: &Chat, message: Option<String>) -> Result<u8, Error> {
    if let Some(m) = message {
        print_result(chat.send(&m).await?)?;
        return Ok(0);
    }
    let interactive = std::io::stdin().is_terminal();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        if interactive {
            // Not a result, so not on stdout.
            let _ = write!(std::io::stderr(), "> ");
        }
        let Some(line) = lines.next_line().await.map_err(Error::runtime)? else {
            return Ok(0);
        };
        if !line.trim().is_empty() {
            print_result(chat.send(&line).await?)?;
        }
    }
}

async fn save_prompt(
    dir: &Path,
    prompt: &str,
    file: &Path,
    label: Option<&str>,
) -> Result<u8, Error> {
    let setup = |e: &dyn std::fmt::Display| Error::Setup(e.to_string());
    // `FileStore` checks the rest of the name; to it a '/' is a folder.
    if prompt.contains('/') {
        return Err(Error::Setup(format!(
            "prompt name {prompt:?} must not contain '/'"
        )));
    }
    let label = label.map(Label::new).transpose().map_err(|e| setup(&e))?;
    let template = std::fs::read_to_string(file)
        .map_err(|e| Error::Setup(format!("{}: {e}", file.display())))?;
    let store = FileStore::new(dir);
    let (saved, created) = store
        .create_version_reporting(NewVersion {
            name: prompt.to_owned(),
            template,
            config: None,
            author: String::new(),
            message: String::new(),
        })
        .await
        .map_err(|e| setup(&e))?;
    let state = if created { "saved" } else { "unchanged" };
    print_result(format_args!("{prompt} version {} {state}", saved.version))?;
    if let Some(label) = label {
        store
            .set_label(prompt, &label, saved.version, None)
            .await
            .map_err(Error::runtime)?;
        print_result(format_args!(
            "{} is now version {}",
            label.as_str(),
            saved.version
        ))?;
    }
    Ok(0)
}
