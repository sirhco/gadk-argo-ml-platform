//! Checks an agent folder without contacting a model or a tool.

use std::path::{Path, PathBuf};

use gadk_configurable::Registry;
use gadk_eval::EvalSet;

use crate::agent::{AgentBundle, LoadOptions, Team, config_problem};
use crate::config::{DeployFile, ExperimentFile, PromptDoc, read_yaml};
use crate::error::{Error, Problem, Problems};
use crate::experiment::ExperimentPlan;
use crate::tools::{ALLOWED_TOOLS, EndpointKind};

/// Prompts must fit in one Kubernetes ConfigMap.
const MAX_PROMPT_BYTES: u64 = 900 * 1024;

/// First checks every file on its own; then, if all are good, that they fit together. `team` is
/// the result of loading the team files, whose problems are reported with the others.
pub async fn validate(team: Result<Team, Error>, agents: &[PathBuf]) -> Result<(), Error> {
    let mut problems = Problems::default();
    let team = collect(&mut problems, team)?;
    for dir in agents {
        check_files(dir, &mut problems)?;
    }
    if let Some(team) = team
        && problems.0.is_empty()
    {
        for dir in agents {
            check_loading(dir, &team, &mut problems).await?;
        }
    }
    problems.into_result()
}

fn check_files(dir: &Path, problems: &mut Problems) -> Result<(), Error> {
    if !dir.join("agent.yaml").is_file() {
        problems.push(dir.join("agent.yaml"), "no such file");
    }
    let registry = Registry::builder()
        .allowed_tools(ALLOWED_TOOLS)
        .strict(true)
        .build();
    for path in agent_files(dir)? {
        problems.check(
            registry
                .check_file(&path)
                .map_err(|e| config_problem(&path, &e)),
        );
    }
    problems.check(DeployFile::load(dir));
    check_prompts(dir, problems)?;
    for path in yaml_files(&dir.join("evals"))? {
        problems.check(EvalSet::load(&path).map_err(|e| Problem::new(&path, e)));
    }
    for path in yaml_files(&dir.join("experiments"))? {
        problems.check(ExperimentFile::load(&path));
    }
    Ok(())
}

async fn check_loading(dir: &Path, team: &Team, problems: &mut Problems) -> Result<(), Error> {
    let options = LoadOptions {
        stand_ins: true,
        ..LoadOptions::new(EndpointKind::Live)
    };
    collect(problems, AgentBundle::load(dir, team, &options).await)?;
    for path in yaml_files(&dir.join("experiments"))? {
        collect(problems, ExperimentPlan::load(dir, team, &path).await)?;
    }
    Ok(())
}

/// Records invalid input and passes on any other failure.
fn collect<T>(problems: &mut Problems, result: Result<T, Error>) -> Result<Option<T>, Error> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(Error::Invalid(p)) => {
            for problem in p.0 {
                if !problems.0.contains(&problem) {
                    problems.0.push(problem);
                }
            }
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn check_prompts(dir: &Path, problems: &mut Problems) -> Result<(), Error> {
    let mut total = 0;
    for path in yaml_files(&dir.join("prompts"))? {
        total += std::fs::metadata(&path).map_err(Error::runtime)?.len();
        let doc = problems.check(read_yaml::<PromptDoc>(&path));
        if let Some(doc) = doc
            && path.file_stem().is_none_or(|s| *s != *doc.name)
        {
            problems.push(&path, "name: must match the file name");
        }
    }
    if total >= MAX_PROMPT_BYTES {
        problems.push(
            dir.join("prompts"),
            "the files must total less than 900 KiB",
        );
    }
    Ok(())
}

/// The YAML files directly in `dir`, sorted; none when there is no such directory.
fn yaml_files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(Error::runtime)? {
        let path = entry.map_err(Error::runtime)?.path();
        if path.extension().is_some_and(|e| e == "yaml") && path.is_file() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// The agent files: every YAML file but `deploy.yaml` and those in the other known folders.
fn agent_files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut out = yaml_files(dir)?;
    out.retain(|p| p.file_name().is_none_or(|n| n != "deploy.yaml"));
    for entry in std::fs::read_dir(dir).map_err(Error::runtime)? {
        let path = entry.map_err(Error::runtime)?.path();
        let known = ["prompts", "evals", "experiments"];
        if path.is_dir() && !known.iter().any(|k| path.ends_with(k)) {
            out.extend(agent_files(&path)?);
        }
    }
    Ok(out)
}
