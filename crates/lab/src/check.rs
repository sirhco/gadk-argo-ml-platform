//! The checks of `lab validate` for a whole team folder. They contact nothing.

use std::path::Path;

use runtime::config::ToolsFile;
use runtime::tools::check_specs;
use runtime::validate::validate;
use runtime::{Error, Problems};

use crate::deploy::{
    check_copy, check_sums, generate, mounted, own_files, own_paths, read_platform,
};
use crate::env::{self, Environment, shared};
use crate::files::from_inside;
use crate::new::check_agent_name;
use crate::prompt::refuse_rollouts;
use crate::render::{Files, prompt_key};
use crate::stage::{read_folder, read_real};

/// Checks the team files, `agents`, which are the folders in `agents/`, and every environment.
/// Returns the names of the environments.
pub async fn all(root: &Path, agents: &[String]) -> Result<Vec<String>, Error> {
    let mut problems = Problems::default();
    let folder = root.join("agents");
    let mut dirs = Vec::new();
    for agent in agents {
        let dir = folder.join(agent);
        match check_agent_name(agent) {
            Ok(()) => dirs.push(dir),
            Err(e) => problems.push(&dir, e),
        }
    }
    let (models, tools) = (root.join("models.yaml"), root.join("tools.yaml"));
    add(&mut problems, root, validate(&models, &tools, &dirs).await)?;
    let deploy = root.join("deploy");
    let names = add(&mut problems, &deploy, environments(root).await)?;
    if agents.is_empty() {
        if names.as_ref().is_some_and(Vec::is_empty) {
            let folder = folder.display();
            return Err(Error::Setup(format!("no agents in {folder}")));
        }
        problems.push(&folder, "has no agents");
    }
    problems.into_result()?;
    Ok(names.unwrap_or_default())
}

/// Checks every environment and returns their names.
async fn environments(root: &Path) -> Result<Vec<String>, Error> {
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
    let tools = add(
        problems,
        &path,
        ToolsFile::load(&path).map_err(Error::Invalid),
    )?;
    if let Some(tools) = &tools {
        problems.0.extend(check_specs(tools, &env.dir).0);
    }
    // One that is not there is named already.
    let mut paths = own_paths(env, tools.as_ref());
    paths.retain(|path| path.is_file());
    add(problems, &env.dir, own_files(env, paths))?;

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
    if gitops.symlink_metadata().is_ok() && !written.iter().any(|(folder, _)| *folder == "gitops") {
        problems.push(&gitops, format!("Argo CD does not use it; {update}"));
    }
    Ok(())
}

/// Names each file in `dir` that is not as `lab` would write it.
fn compare(dir: &Path, want: &Files, fix: &str, problems: &mut Problems) -> Result<(), Error> {
    // Kustomize takes no file from outside, and `lab` writes no links.
    let link = "is a link, and `lab` writes the file or folder itself";
    if dir.is_symlink() {
        problems.push(dir, format!("{link}; {fix}"));
        return Ok(());
    }
    let have = match dir.is_dir() {
        true => add(problems, dir, read_real(dir).map_err(Error::from))?,
        false => Some(Default::default()),
    };
    let Some((have, links)) = have else {
        return Ok(());
    };
    for place in &links {
        problems.push(dir.join(place), format!("{link}; {fix}"));
    }
    for place in want
        .keys()
        .chain(have.keys().filter(|p| !want.contains_key(*p)))
        .filter(|p| !links.contains(p))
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
    let own = dir.join("kustomization.yaml");
    let leads_inside = || {
        Some(
            own.canonicalize()
                .ok()?
                .starts_with(dir.canonicalize().ok()?),
        )
    };
    if own.is_symlink() && leads_inside() != Some(true) {
        let why = "is a link that leads to no file in the agent's folder, which Kustomize refuses; replace it by a real file";
        problems.push(&own, why);
    } else if !own.is_file() {
        problems.push(
            &own,
            "is missing; it is the team's, so get it back from Git",
        );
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
