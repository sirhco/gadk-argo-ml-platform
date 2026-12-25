//! `lab deploy`: an agent's files for an environment.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use runtime::agent::{AgentBundle, LoadOptions};
use runtime::commands::{load_team, print_note, print_result, refuse_fake_models, required};
use runtime::config::{PlatformFile, ToolsFile, read_yaml};
use runtime::experiment::moved_agent_files;
use runtime::inputs::folder_files;
use runtime::tools::EndpointKind;
use runtime::validate::validate;
use runtime::{Error, Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::env::{Environment, shared};
use crate::files::{check_size, places};
use crate::prompt::{self, Merged, Origin};
use crate::render::{self, Files, OWN_VARIABLES, PROMPTS, prompt_key};
use crate::stage::{Staged, put_in_place, read_folder};

/// What `lab` knows about an agent's `files/`, which holds this file.
const RECORD: &str = "lab.json";
/// A deploy would not bring back the labels and versions of an environment.
pub const MISSING: &str = "is missing; get it back from Git";
/// What pods mount, and what is only for Kustomize.
const GENERATED: [&str; 3] = ["kustomization.yaml", "patch.yaml", RECORD];
/// A key of a ConfigMap has at most this many characters.
const MAX_KEY: usize = 253;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    /// The version of `lab`.
    lab: String,
    /// `agents`, or the environment the files came from.
    source: String,
    /// The SHA-256 of every other file.
    files: BTreeMap<String, String>,
}

/// Where the files of a deploy come from.
struct Source {
    name: String,
    /// The folder that the files may not leave.
    root: PathBuf,
    /// The agent folder, relative to `root`.
    agent: String,
}

/// Writes the agent's files to the environment, from `agents/` or from another environment.
pub async fn deploy(
    root: &Path,
    agent: &str,
    env: &Environment,
    from: Option<&str>,
) -> Result<(), Error> {
    let own = env.dir.join("agents").join(agent);
    let target = own.join("files");
    let is_first = own.symlink_metadata().is_err();
    if !is_first && !own.join("kustomization.yaml").is_file() {
        return Err(Error::Setup(format!(
            "{} has no kustomization.yaml, which is the team's; get it back from Git. To start over, {}",
            own.display(),
            start_over(&own)
        )));
    }
    let (current, has_sums) = match is_first {
        true => (Files::new(), true),
        false => current_prompts(&own)?,
    };
    let source = match from {
        None => Source {
            name: "agents".to_owned(),
            root: root.to_path_buf(),
            agent: format!("agents/{agent}"),
        },
        Some(other) => Source {
            name: other.to_owned(),
            root: Environment::load(root, other)?.agent_files(agent)?,
            agent: "agent".to_owned(),
        },
    };
    if from.is_some() {
        check_sums(&source.root, &read_folder(&source.root)?).into_result()?;
    }

    let mut agents = env.named_agents()?;
    agents.insert(agent.to_owned());

    let mut files = collect(&source, env).await?;
    let new = split_prompts(&mut files);
    if from.is_some() {
        for (place, content) in &new {
            prompt::refuse_rollouts(&source.root.join(place), content)?;
        }
    }
    let Merged {
        files: prompts,
        notes,
    } = prompt::merge(
        (&source.root.join(&source.agent), &new),
        (&target.join("agent"), &current),
        &Origin {
            agent,
            other: from.and(source.root.parent()),
            has_sums,
        },
    )?;
    check(&files, &prompts, &own)?;
    files.extend(prompts);

    // The first deploy makes the whole folder, a later one only `files/`.
    let (staged, below) = match is_first {
        true => {
            let own_file = render::team_kustomization(env).into_bytes();
            let first = [("kustomization.yaml".to_owned(), own_file)].into();
            (Staged::write(&own, &first)?, "files")
        }
        false => (Staged::write(&target, &Files::new())?, ""),
    };
    staged.add(below, &files)?;
    let copy = staged.path().join(below);
    let elsewhere = |e: Error| match e {
        Error::Runtime(_) => e,
        e => Error::Setup(format!("the files do not work in the environment: {e}")),
    };
    check_copy(&copy).await.map_err(elsewhere)?;
    let mut generated = generate(env, agent, &copy, &files)
        .await
        .map_err(elsewhere)?;
    let sums = files.iter().chain(&generated);
    let record = Record {
        lab: env!("CARGO_PKG_VERSION").to_owned(),
        source: source.name,
        files: sums.map(|(p, c)| (p.clone(), sha256(c))).collect(),
    };
    generated.insert(RECORD.to_owned(), to_json(&record)?);
    staged.add(below, &generated)?;

    let mut all = vec![staged];
    for (folder, files) in shared(env, &agents) {
        if folder == "gitops" {
            all.push(Staged::write(&env.dir.join(folder), &files)?);
        }
    }
    put_in_place(all)?;
    print_result(format_args!("wrote {}", target.display()))?;
    for note in notes {
        print_note(note);
    }
    print_result("next: commit it and open a pull request")?;
    Ok(())
}

/// How someone gives up what an environment has for the agent in the folder `own`.
pub fn start_over(own: &Path) -> String {
    format!(
        "remove the whole folder {} and deploy the agent again; what only that environment has is lost: its production labels, prompt versions and the team's kustomization.yaml",
        own.display()
    )
}

/// The prompt files of the agent that is deployed in `own`, whose labels and versions stay, and
/// whether they were compared with their checksums: `lab.json` cannot be read after a merge with a
/// conflict. Refuses those that were lost or changed.
fn current_prompts(own: &Path) -> Result<(Files, bool), Error> {
    let dir = own.join("files");
    let mut problems = Problems::default();
    let mut files = Files::new();
    let mut has_sums = false;
    if dir.is_dir() {
        files = read_folder(&dir)?;
        has_sums = !files.contains_key(RECORD) || read_record(&dir.join(RECORD), &files).is_ok();
        if has_sums {
            problems = check_sums(&dir, &files);
            // Every other file is replaced.
            problems.0.retain(|p| {
                let place = p.file.strip_prefix(&dir).unwrap_or(&p.file);
                let place = place.to_string_lossy();
                place == RECORD || prompt_key(&place).is_some()
            });
        }
    } else {
        problems.push(&dir, MISSING);
    }
    if problems.0.iter().any(|p| !p.file.exists()) {
        let over = start_over(own);
        return Err(Error::Setup(format!("{problems}\nTo start over, {over}")));
    }
    problems.into_result()?;
    Ok((split_prompts(&mut files), has_sums))
}

/// The agent's files, `models.yaml`, and the environment's `platform.yaml`, `tools.yaml` and OpenAPI
/// documents, by their place in `files/`. The agent works with them where they are.
async fn collect(source: &Source, env: &Environment) -> Result<Files, Error> {
    let models = source.root.join("models.yaml");
    let tools = env.dir.join("tools.yaml");
    let dir = source.root.join(&source.agent);
    let team = load_team(&models, &tools)?;
    AgentBundle::load(&dir, &team, &stand_ins()).await?;

    let skipped = ["evals", "experiments"].map(|n| dir.join(n).canonicalize());
    let skipped: Vec<PathBuf> = skipped.into_iter().flatten().collect();
    let mut found = Vec::new();
    for (_, path) in folder_files("agent", &dir, &skipped)? {
        found.push(read(path)?);
    }
    found.push(read(models)?);
    let moved = moved_agent_files(&dir, [&PathBuf::from("agent.yaml")])?;
    let prefix = format!("{}/", source.agent);
    let mut files: Files = places(&source.root, found, moved)?
        .into_iter()
        .map(|(place, content)| match place.strip_prefix(&prefix) {
            Some(rest) => (format!("agent/{rest}"), content),
            None => (place, content),
        })
        .collect();

    let file = ToolsFile::load(&tools).map_err(Error::Invalid)?;
    for (place, content) in own_files(&env.dir, own_paths(&env.dir, Some(&file)))? {
        if GENERATED.contains(&place.as_str()) || files.contains_key(&place) {
            let path = env.dir.join(&place);
            let why = "an agent's files already have this name; move it to specs/";
            return Err(Problem::new(path, why).into());
        }
        files.insert(place, content);
    }
    // Here, so that a message names the file itself and not its copy.
    read_platform(&env.dir.join("platform.yaml"))?;
    Ok(files)
}

fn read(path: PathBuf) -> Result<(PathBuf, Vec<u8>), Problem> {
    match std::fs::read(&path) {
        Ok(content) => Ok((path, content)),
        Err(e) => Err(Problem::new(&path, e)),
    }
}

/// The files that every agent gets from the environment in `dir`. `tools` is its `tools.yaml`, which
/// names the OpenAPI documents.
pub fn own_paths(dir: &Path, tools: Option<&ToolsFile>) -> Vec<PathBuf> {
    let mut paths = vec![dir.join("platform.yaml"), dir.join("tools.yaml")];
    let tools = tools.into_iter().flat_map(|file| file.tools.values());
    paths.extend(tools.filter_map(|t| Some(dir.join(t.spec.as_ref()?))));
    paths
}

/// Reads them, by their place in the environment in `dir`, which they may not leave.
pub fn own_files(dir: &Path, paths: Vec<PathBuf>) -> Result<Files, Error> {
    let found = paths.into_iter().map(read).collect::<Result<Vec<_>, _>>()?;
    places(dir, found, BTreeMap::new())
}

fn stand_ins() -> LoadOptions {
    LoadOptions {
        stand_ins: true,
        ..LoadOptions::new(EndpointKind::Live)
    }
}

/// Takes the prompt files out of `files`.
fn split_prompts(files: &mut Files) -> Files {
    let (prompts, rest) = std::mem::take(files)
        .into_iter()
        .partition(|(place, _)| prompt_key(place).is_some());
    *files = rest;
    prompts
}

const LOST: &str = "which Kustomize refuses or changes";

/// The first character that Kustomize refuses, or, as U+0085, turns into another.
fn unwritable(text: &str) -> Option<String> {
    let is_lost = |c: &char| matches!(c, '\u{7f}'..='\u{9f}' | '\u{fffe}' | '\u{ffff}');
    let c = text.chars().find(is_lost)?;
    Some(format!("U+{:04X}", u32::from(c)))
}

/// What Kustomize and ConfigMaps can hold.
fn check(files: &Files, prompts: &Files, own: &Path) -> Result<(), Error> {
    check_size(files)?;
    let mut problems = Problems::default();
    for (place, content) in files.iter().chain(prompts) {
        let path = own.join("files").join(place);
        match std::str::from_utf8(content) {
            Err(_) => problems.push(&path, "is not UTF-8 text, and only text can be deployed"),
            Ok(text) => {
                if let Some(c) = unwritable(text) {
                    problems.push(&path, format!("has the character {c}, {LOST}"));
                }
                if text.starts_with('\t') {
                    problems.push(&path, format!("starts with a tab, {LOST}"));
                }
            }
        }
        if place.contains('=') {
            problems.push(&path, "Kustomize does not take a '=' in the name of a file");
        }
        if let Some(c) = unwritable(place) {
            problems.push(&path, format!("has the character {c} in its name, {LOST}"));
        }
        if prompt_key(place).is_some_and(|key| key.len() > MAX_KEY) {
            problems.push(&path, "the prompt's name is too long for a ConfigMap");
        }
    }
    problems.into_result()
}

/// Checks an agent's `files/` as the pod will find them.
pub async fn check_copy(dir: &Path) -> Result<(), Error> {
    let agent = [dir.join("agent")];
    validate(&dir.join("models.yaml"), &dir.join("tools.yaml"), &agent).await
}

/// `kustomization.yaml` and `patch.yaml` for the files in `dir`, which are `files`. Refuses what
/// `runner serve` would refuse in the pod.
pub async fn generate(
    env: &Environment,
    agent: &str,
    dir: &Path,
    files: &Files,
) -> Result<Files, Error> {
    let team = load_team(&dir.join("models.yaml"), &dir.join("tools.yaml"))?;
    let folder = dir.join("agent");
    let bundle = AgentBundle::load(&folder, &team, &stand_ins()).await?;
    refuse_fake_models(&team, &folder, EndpointKind::Live).await?;
    let path = dir.join("platform.yaml");
    let platform = read_platform(&path)?;
    let mut keys = team.env_names(&bundle.models, &bundle.tools);
    let (_, sessions) = required(&path, &platform)?;
    keys.insert(sessions.url_env.clone());
    check_variables(env, &keys)?;
    let agent = render::Agent {
        name: agent,
        files,
        keys: &keys,
        grace_seconds: platform.drain_delay_seconds + platform.drain_timeout_seconds + 10,
    };
    Ok(render::agent(env, &agent))
}

/// Reads an environment's `platform.yaml`, which must fit the pods.
pub fn read_platform(path: &Path) -> Result<PlatformFile, Error> {
    let file: PlatformFile = read_yaml(path)?;
    required(path, &file)?;
    if file.listen != SocketAddr::from(([0, 0, 0, 0], 8080)) {
        let why = "listen: must be 0.0.0.0:8080, where the pod's probes and its Service look";
        return Err(Problem::new(path, why).into());
    }
    Ok(file)
}

/// Kubernetes takes the last value of a variable that is there twice.
fn check_variables(env: &Environment, keys: &BTreeSet<String>) -> Result<(), Error> {
    let mut twice = Vec::new();
    for key in keys {
        if env.file.env.contains_key(key) {
            twice.push(format!(
                "{key} is set twice: as a key in models.yaml, tools.yaml or platform.yaml and in `env` in environment.yaml"
            ));
        } else if OWN_VARIABLES.contains(&key.as_str()) {
            twice.push(format!("{key} is a variable that the platform sets itself"));
        }
    }
    if twice.is_empty() {
        return Ok(());
    }
    Err(Error::Setup(twice.join("\n")))
}

/// The files that pods mount, out of everything in `files/`.
pub fn mounted(all: &Files) -> Files {
    let mut files = all.clone();
    files.retain(|place, _| !GENERATED.contains(&place.as_str()));
    files
}

const AGAIN: &str =
    "get the file back from Git, or deploy the agent again from agents/ or another environment";

/// Compares an agent's `files/` in `dir` with their checksums.
pub fn check_sums(dir: &Path, files: &Files) -> Problems {
    let mut problems = Problems::default();
    let path = dir.join(RECORD);
    let Some(record) = problems.check(read_record(&path, files)) else {
        return problems;
    };
    // A deploy keeps what is in the prompt files, or fails because of it.
    let fix = |place: &str| match place.starts_with(PROMPTS) {
        true => "get the file back from Git, and move its production label with `lab prompt use`",
        false => AGAIN,
    };
    for (place, content) in files.iter().filter(|(place, _)| *place != RECORD) {
        match record.files.get(place) {
            Some(sum) if *sum == sha256(content) => {}
            Some(_) => {
                let why = format!("was changed by hand; {}", fix(place));
                problems.push(dir.join(place), why);
            }
            None => problems.push(dir.join(place), "is not from `lab deploy`; remove it"),
        }
    }
    for place in record.files.keys().filter(|p| !files.contains_key(*p)) {
        problems.push(dir.join(place), MISSING);
    }
    problems
}

fn read_record(path: &Path, files: &Files) -> Result<Record, Problem> {
    let content = files.get(RECORD);
    let content = content.ok_or_else(|| Problem::new(path, MISSING))?;
    serde_json::from_slice(content).map_err(|e| Problem::new(path, format!("{e}; {AGAIN}")))
}

/// Stores the checksum of new contents for `place` in the record of `files`.
pub fn set_sum(dir: &Path, files: &mut Files, place: &str, content: &[u8]) -> Result<(), Error> {
    let mut record = read_record(&dir.join(RECORD), files)?;
    record.files.insert(place.to_owned(), sha256(content));
    files.insert(RECORD.to_owned(), to_json(&record)?);
    Ok(())
}

fn to_json(record: &Record) -> Result<Vec<u8>, Error> {
    let mut text = serde_json::to_vec_pretty(record).map_err(Error::runtime)?;
    text.push(b'\n');
    Ok(text)
}

fn sha256(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
