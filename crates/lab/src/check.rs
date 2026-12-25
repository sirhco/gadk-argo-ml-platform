//! The checks of `lab validate` for a whole team folder. They contact nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use runtime::commands::print_note;
use runtime::config::{ToolsFile, read_yaml};
use runtime::tools::check_specs;
use runtime::validate::validate;
use runtime::{Error, Problems};
use serde::Deserialize;

use crate::deploy::{
    MISSING, check_copy, check_sums, generate, mounted, own_files, own_paths, read_platform,
};
use crate::env::{self, Environment, shared};
use crate::new::check_agent_name;
use crate::prompt::refuse_rollouts;
use crate::render::{Files, prompt_key};
use crate::stage::{find_links, read_folder};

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
    let deploy = root.join("deploy");
    let mut problems = Problems::default();
    for name in &names {
        let dir = deploy.join(name);
        let links = env::links(root, name).map_err(Error::from);
        let Some(links) = add(&mut problems, &dir, links)? else {
            continue;
        };
        for link in &links {
            problems.push(link, env::LINK);
        }
        if links.contains(&dir) {
            continue;
        }
        if let Err(e) = env::check_name(name) {
            problems.push(&dir, e);
            continue;
        }
        let mut found = Found {
            name,
            dir,
            links,
            env: None,
        };
        if found.is_real(&found.dir.join("environment.yaml")) {
            let env = Environment::read(&deploy, name);
            found.env = add(&mut problems, &found.dir, env)?;
        }
        check(&found, &mut problems).await?;
    }
    problems.into_result()?;
    Ok(names)
}

/// An environment as far as it can be checked.
struct Found<'a> {
    name: &'a str,
    dir: PathBuf,
    /// Nothing is read through them.
    links: BTreeSet<PathBuf>,
    /// `None` when `environment.yaml` has a problem.
    env: Option<Environment>,
}

impl Found<'_> {
    /// Whether `path` is no link and not behind one.
    fn is_real(&self, path: &Path) -> bool {
        !self.links.iter().any(|link| path.starts_with(link))
    }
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

async fn check(found: &Found<'_>, problems: &mut Problems) -> Result<(), Error> {
    let before = problems.0.len();
    let path = found.dir.join("platform.yaml");
    if found.is_real(&path) {
        add(problems, &path, read_platform(&path))?;
    }
    let path = found.dir.join("tools.yaml");
    let mut tools = None;
    if found.is_real(&path) {
        let file = ToolsFile::load(&path).map_err(Error::Invalid);
        tools = add(problems, &path, file)?;
    }
    if let Some(tools) = &mut tools {
        let is_real = |spec: &PathBuf| found.is_real(&found.dir.join(spec));
        tools
            .tools
            .retain(|_, tool| tool.spec.as_ref().is_none_or(is_real));
        problems.0.extend(check_specs(tools, &found.dir).0);
    }
    // One that is not there is named already.
    let mut paths = own_paths(&found.dir, tools.as_ref());
    paths.retain(|path| found.is_real(path) && path.is_file());
    let shared_files = add(problems, &found.dir, own_files(&found.dir, paths))?;
    // With a problem in them, or a link, no deploy works yet.
    let is_good = problems.0.len() == before && found.links.is_empty();
    let shared_files = shared_files.filter(|_| is_good).unwrap_or_default();

    let folder = found.dir.join("agents");
    let mut agents = None;
    if found.is_real(&folder) {
        agents = add(problems, &folder, env::agents(&found.dir))?;
    }
    for agent in agents.iter().flatten() {
        let dir = folder.join(agent);
        if !found.is_real(&dir) {
            continue;
        }
        if let Err(e) = check_agent_name(agent) {
            problems.push(&dir, e);
        } else {
            check_agent(found, agent, &dir, &shared_files, problems).await?;
        }
    }
    let Some(env) = &found.env else {
        return Ok(());
    };
    let gitops = found.dir.join("gitops");
    if let Some(agents) = &mut agents {
        // `lab env update` writes no entry for another name. Whether a link is an agent, only its
        // entry can say.
        agents.retain(|agent| {
            let has_entry = || gitops.join(format!("agent-{agent}.yaml")).exists();
            check_agent_name(agent).is_ok() && (found.is_real(&folder.join(agent)) || has_entry())
        });
    }
    let update = format!("run `lab env update {}`", found.name);
    let written = shared(env, agents.as_ref().unwrap_or(&BTreeSet::new()));
    for (name, want) in &written {
        // Its entries are those of the agents.
        if *name != "gitops" || agents.is_some() {
            compare(&found.dir.join(name), want, &update, problems)?;
        }
    }
    if gitops.symlink_metadata().is_ok() && !written.iter().any(|(name, _)| *name == "gitops") {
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
    let (mut have, mut links) = (Files::new(), Vec::new());
    if dir.is_dir() {
        let found = find_links(dir, &[]).map_err(Error::from);
        let found = found.and_then(|links| Ok((read_folder(dir)?, links)));
        let Some(found) = add(problems, dir, found)? else {
            return Ok(());
        };
        (have, links) = found;
    }
    for path in &links {
        problems.push(path, format!("{link}; {fix}"));
    }
    for place in want
        .keys()
        .chain(have.keys().filter(|p| !want.contains_key(*p)))
        .filter(|p| !links.iter().any(|link| dir.join(p).starts_with(link)))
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
    found: &Found<'_>,
    agent: &str,
    dir: &Path,
    shared_files: &Files,
    problems: &mut Problems,
) -> Result<(), Error> {
    check_team_file(found, dir, problems);
    let dir = dir.join("files");
    if !found.is_real(&dir) {
        return Ok(());
    }
    if !dir.is_dir() {
        problems.push(&dir, MISSING);
        return Ok(());
    }
    let before = problems.0.len();
    let Some(files) = add(problems, &dir, read_folder(&dir))? else {
        return Ok(());
    };
    let sums = check_sums(&dir, &files).0.into_iter();
    problems.0.extend(sums.filter(|p| found.is_real(&p.file)));
    // Loading them would follow the links.
    let has_links = found.links.iter().any(|link| link.starts_with(&dir));
    if !has_links {
        add(problems, &dir, check_copy(&dir).await)?;
    }
    for (place, content) in files.iter().filter(|(p, _)| prompt_key(p).is_some()) {
        // One that cannot be read is named already.
        if let Err(problem) = refuse_rollouts(&dir.join(place), content)
            && !problems.0.contains(&problem)
        {
            problems.0.push(problem);
        }
    }
    // Only good files can be compared with what they would give now.
    if let Some(env) = &found.env
        && !has_links
        && problems.0.len() == before
    {
        let made = generate(env, agent, &dir, &mounted(&files)).await;
        if let Some(made) = add(problems, &dir, made)? {
            if differs(&made, &files) {
                problems.push(&dir, outdated(env, agent));
            } else {
                note_changes(env, agent, shared_files, &files);
            }
        }
    }
    Ok(())
}

/// What matters here in the team's own `kustomization.yaml`. The rest is up to the team.
#[derive(Deserialize)]
struct TeamFile {
    resources: Option<Vec<String>>,
}

/// Checks the team's own file in the agent's folder `dir`.
fn check_team_file(found: &Found<'_>, dir: &Path, problems: &mut Problems) {
    let path = dir.join("kustomization.yaml");
    if !path.exists() && found.is_real(&path) {
        let why = "is missing; it is the team's, so get it back from Git";
        problems.push(&path, why);
    } else if found.is_real(&path)
        && let Some(file) = problems.check(read_yaml::<TeamFile>(&path))
    {
        let is_files = |r: &String| Path::new(r.trim_start_matches("./")) == Path::new("files");
        if !file.resources.iter().flatten().any(is_files) {
            let why = "`resources` lacks `files`, so nothing of the agent would run; add it";
            problems.push(&path, why);
        }
    }
    for name in ["kustomization.yml", "Kustomization"] {
        let path = dir.join(name);
        if path.is_file() && found.is_real(&path) {
            let why = "Kustomize takes only one such file, and here it is kustomization.yaml; move what you need there and remove it";
            problems.push(&path, why);
        }
    }
}

/// Says which of the environment's own files changed since the agent got its copy in `files`.
fn note_changes(env: &Environment, agent: &str, shared_files: &Files, files: &Files) {
    let changed = shared_files
        .iter()
        .filter(|(p, c)| files.get(*p) != Some(c));
    let changed: Vec<_> = changed.map(|(place, _)| place.as_str()).collect();
    if !changed.is_empty() {
        let (env, changed) = (&env.name, changed.join(", "));
        print_note(format_args!(
            "deploy/{env}: {agent} does not have the changes in {changed} yet; to bring them, run `lab deploy {agent} {env} --from {env}`"
        ));
    }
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
        let files = read_folder(&dir)?;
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
