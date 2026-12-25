//! The checks of `deploy/` in `lab validate`. They contact nothing.

use std::path::Path;

use runtime::config::{ToolsFile, dir_of};
use runtime::tools::check_specs;
use runtime::{Error, Problems};

use crate::deploy::{check_copy, check_sums, generate, mounted, read_platform};
use crate::env::{self, Environment, shared};
use crate::files::from_inside;
use crate::new::check_agent_name;
use crate::prompt::refuse_rollouts;
use crate::render::{Files, prompt_key};
use crate::stage::read_folder;

/// Checks every environment and returns their names.
pub async fn environments(root: &Path) -> Result<Vec<String>, Error> {
    let names = env::names(root)?;
    let mut problems = Problems::default();
    for name in &names {
        let dir = root.join("deploy").join(name);
        if let Err(e) = env::check_name(name) {
            problems.push(&dir, e);
            continue;
        }
        if let Some(env) = add(&mut problems, &dir, Environment::load(root, name))? {
            check(&env, &mut problems).await?;
        }
    }
    problems.into_result()?;
    Ok(names)
}

/// The value, or `None` after recording what is wrong with the files. `path` is for an error that
/// names none.
fn add<T>(
    problems: &mut Problems,
    path: &Path,
    result: Result<T, Error>,
) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Invalid(found)) => {
            problems.0.extend(found.0);
            Ok(None)
        }
        Err(Error::Setup(why)) => {
            problems.push(path, why);
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

async fn check(env: &Environment, problems: &mut Problems) -> Result<(), Error> {
    let path = env.dir.join("platform.yaml");
    add(problems, &path, read_platform(&path))?;
    let path = env.dir.join("tools.yaml");
    match ToolsFile::load(&path) {
        Ok(tools) => problems.0.extend(check_specs(&tools, dir_of(&path)).0),
        Err(found) => problems.0.extend(found.0),
    }

    let path = env.dir.join("agents");
    let Some(mut agents) = add(problems, &path, env.agents())? else {
        return Ok(());
    };
    for agent in &agents {
        let dir = env.dir.join("agents").join(agent);
        if let Err(e) = check_agent_name(agent) {
            problems.push(&dir, e);
        } else {
            check_agent(env, agent, &dir, problems).await?;
        }
    }
    // `lab env update` writes no entry for another name.
    agents.retain(|agent| check_agent_name(agent).is_ok());
    let update = format!("run `lab env update {}`", env.name);
    let written = shared(env, &agents);
    for (folder, want) in &written {
        compare(&env.dir.join(folder), want, &update, problems)?;
    }
    let gitops = env.dir.join("gitops");
    if gitops.exists() && !written.iter().any(|(folder, _)| *folder == "gitops") {
        problems.push(&gitops, format!("Argo CD does not use it; {update}"));
    }
    Ok(())
}

/// Names each file in `dir` that is not as `lab` would write it.
fn compare(dir: &Path, want: &Files, fix: &str, problems: &mut Problems) -> Result<(), Error> {
    let have = match dir.is_dir() {
        true => add(problems, dir, read_folder(dir))?,
        false => Some(Files::new()),
    };
    let Some(have) = have else {
        return Ok(());
    };
    for place in want
        .keys()
        .chain(have.keys().filter(|p| !want.contains_key(*p)))
    {
        let why = match (have.get(place), want.get(place)) {
            (Some(a), Some(b)) if a == b => continue,
            (Some(_), Some(_)) => "is not what this `lab` writes",
            (None, _) => "is missing",
            (_, None) => "is not from `lab`",
        };
        problems.push(dir.join(place), format!("{why}; {fix}"));
    }
    Ok(())
}

async fn check_agent(
    env: &Environment,
    agent: &str,
    dir: &Path,
    problems: &mut Problems,
) -> Result<(), Error> {
    if add(problems, dir, env.check_agent(agent))?.is_none() {
        return Ok(());
    }
    if !dir.join("kustomization.yaml").is_file() {
        let why = "is missing; it is the team's, so get it back from Git";
        problems.push(dir.join("kustomization.yaml"), why);
    }
    let dir = dir.join("files");
    if !dir.is_dir() {
        problems.push(
            &dir,
            "is missing; deploy the agent again, or get it back from Git",
        );
        return Ok(());
    }
    let before = problems.0.len();
    let Some(files) = add(problems, &dir, read_folder(&dir))? else {
        return Ok(());
    };
    problems.0.extend(check_sums(&dir, &files).0);
    // A deploy would refuse a link, so what it leads to is not checked.
    if add(problems, &dir, from_inside(&dir, files.clone()))?.is_none() {
        return Ok(());
    }
    add(problems, &dir, check_copy(&dir).await)?;
    for (place, content) in files.iter().filter(|(p, _)| prompt_key(p).is_some()) {
        // One that cannot be read is named already.
        if let Err(problem) = refuse_rollouts(&dir.join(place), content)
            && !problems.0.contains(&problem)
        {
            problems.0.push(problem);
        }
    }
    // Only good files can be compared with what they would give now.
    if problems.0.len() == before {
        let made = generate(env, agent, &dir, &mounted(&files)).await;
        if let Some(made) = add(problems, &dir, made)?
            && differs(&made, &files)
        {
            problems.push(&dir, outdated(env, agent));
        }
    }
    Ok(())
}

fn outdated(env: &Environment, agent: &str) -> String {
    let env = &env.name;
    format!(
        "does not fit environment.yaml or this `lab` any more; run `lab deploy {agent} {env} --from {env}`"
    )
}

/// Whether the agent's own Kubernetes files would be others now. What cannot be read is not: `lab
/// validate` says what is wrong with it.
pub async fn is_outdated(env: &Environment, agent: &str) -> bool {
    let read = || {
        let dir = env.agent_files(agent)?;
        let files = from_inside(&dir, read_folder(&dir)?)?;
        Ok::<_, Error>((dir, files))
    };
    let Ok((dir, files)) = read() else {
        return false;
    };
    let made = generate(env, agent, &dir, &mounted(&files)).await;
    made.is_ok_and(|made| differs(&made, &files))
}

/// Whether `files` lacks one of `made`, or has it with another content.
fn differs(made: &Files, files: &Files) -> bool {
    made.iter().any(|(place, c)| files.get(place) != Some(c))
}
