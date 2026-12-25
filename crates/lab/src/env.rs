//! `lab env new` and `lab env update`: the files that the agents of an environment share.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use granit_parser::{Event, Parser};
use runtime::commands::{print_note, print_result, there_are};
use runtime::config::{EnvironmentFile, GitopsTool, ToolEntry, ToolsFile, parse_yaml};
use runtime::experiment::moved_agent_files;
use runtime::tools::check_specs;
use runtime::{Error, Problem, Problems};

use crate::deploy::{MISSING, own_paths};
use crate::new::check_agent_name;
use crate::render::{self, Files};
use crate::stage::{Staged, find_links, put_in_place, read_folder, replace_file, with};

const PLATFORM: &str = include_str!("../templates/deploy/platform.yaml");

/// The folders that `lab env update` writes again. It repairs what is wrong there, links too.
const SHARED: [&str; 3] = ["base", "setup", "gitops"];

/// What is wrong with a link in an environment.
pub const LINK: &str = "is a link, and Argo CD and Flux do not follow links in a repository; replace it by the real file or folder";

/// One folder in `deploy/`.
pub struct Environment {
    pub name: String,
    pub dir: PathBuf,
    pub file: EnvironmentFile,
}

impl Environment {
    /// Refuses one with a link in it, before anything else is read.
    pub fn load(root: &Path, name: &str) -> Result<Self, Error> {
        let deploy = root.join("deploy");
        if check_name(name).is_ok() {
            refuse_links(root, name)?;
            if is_environment(&deploy.join(name)) {
                return Self::read(&deploy, name);
            }
        }
        Err(Error::Setup(format!(
            "no environment {name:?} in {}; {}",
            deploy.display(),
            there_are(names(root)?)
        )))
    }

    /// The same without a look for links.
    pub fn read(deploy: &Path, name: &str) -> Result<Self, Error> {
        let dir = deploy.join(name);
        Ok(Self {
            name: name.to_owned(),
            file: EnvironmentFile::load(&dir.join("environment.yaml"))?,
            dir,
        })
    }

    /// The agents deployed there.
    pub fn agents(&self) -> Result<BTreeSet<String>, Error> {
        agents(&self.dir)
    }

    /// The same, when each has a name for which `lab` can write an entry in `gitops/`.
    pub fn named_agents(&self) -> Result<BTreeSet<String>, Error> {
        let agents = self.agents()?;
        for agent in &agents {
            check_agent_name(agent)?;
        }
        Ok(agents)
    }

    /// The `files/` of an agent that is deployed there.
    pub fn agent_files(&self, agent: &str) -> Result<PathBuf, Error> {
        let dir = self.dir.join("agents").join(agent).join("files");
        if check_agent_name(agent).is_ok() {
            if dir.is_dir() {
                return Ok(dir);
            }
            if dir.parent().is_some_and(Path::is_dir) {
                return Err(Problem::new(&dir, MISSING).into());
            }
        }
        let names = there_are(self.agents()?.into_iter().collect());
        Err(Error::Setup(format!(
            "no agent {agent:?} in the environment {}; {names}",
            self.name
        )))
    }
}

/// The agents deployed in the environment in `dir`.
pub fn agents(dir: &Path) -> Result<BTreeSet<String>, Error> {
    folders(&dir.join("agents"))
}

/// The links that `deploy/<name>` may not have: `deploy` or the folder itself, or else every one in
/// it, wherever it leads. Those in the folders of [`SHARED`] are left out, and hidden ones, except
/// on the way to what `tools.yaml` or an agent file names.
pub fn links(root: &Path, name: &str) -> Result<BTreeSet<PathBuf>, Problem> {
    let deploy = root.join("deploy");
    let dir = deploy.join(name);
    if let Some(link) = [&deploy, &dir].into_iter().find(|p| p.is_symlink()) {
        return Ok([link.clone()].into());
    }
    if !is_environment(&dir) {
        return Ok(BTreeSet::new());
    }
    let mut links: BTreeSet<_> = find_links(&dir, &SHARED)?.into_iter().collect();
    // What is read by its name, which can be hidden.
    let mut named = Vec::new();
    let tools = dir.join("tools.yaml");
    if !links.contains(&tools)
        && let Ok(file) = ToolsFile::load(&tools)
    {
        named = own_paths(&dir, Some(&file));
    }
    for agent in folders(&dir.join("agents")).unwrap_or_default() {
        let folder = dir.join("agents").join(agent).join("files/agent");
        let mut found = links.iter();
        if !found.any(|link| folder.starts_with(link) || link.starts_with(&folder))
            && let Ok(moved) = moved_agent_files(&folder, [&PathBuf::from("agent.yaml")])
        {
            named.extend(moved.into_keys());
        }
    }
    for path in &named {
        let below = path.ancestors().take_while(|p| *p != dir);
        let below = below.filter(|p| p.starts_with(&dir) && p.is_symlink());
        links.extend(below.map(Path::to_path_buf));
    }
    Ok(links)
}

fn refuse_links(root: &Path, name: &str) -> Result<(), Error> {
    let mut problems = Problems::default();
    for link in links(root, name)? {
        problems.push(link, LINK);
    }
    problems.into_result()
}

/// The environments: the folders in `deploy/` with an `environment.yaml`, and broken links.
pub fn names(root: &Path) -> Result<Vec<String>, Error> {
    let deploy = root.join("deploy");
    if deploy.is_symlink() {
        return Err(Problem::new(&deploy, LINK).into());
    }
    let mut names: Vec<_> = folders(&deploy)?.into_iter().collect();
    names.retain(|name| {
        let dir = deploy.join(name);
        is_environment(&dir) || !dir.exists()
    });
    Ok(names)
}

/// A broken link at `environment.yaml` counts, so that the problem is named.
fn is_environment(dir: &Path) -> bool {
    dir.join("environment.yaml").symlink_metadata().is_ok()
}

/// The folders in `dir`, without hidden ones; none when there is no `dir`. A broken link counts, so
/// that the problem is named.
fn folders(dir: &Path) -> Result<BTreeSet<String>, Error> {
    let mut out = BTreeSet::new();
    if dir.is_dir() {
        for entry in std::fs::read_dir(dir).map_err(|e| Problem::new(dir, e))? {
            let entry = entry.map_err(|e| Problem::new(dir, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if (path.is_dir() || !path.exists()) && !name.starts_with('.') {
                out.insert(name);
            }
        }
    }
    Ok(out)
}

pub fn check_name(name: &str) -> Result<(), Error> {
    check_agent_name(name)
        .map_err(|e| Error::Setup(e.to_string().replacen("agent name", "environment name", 1)))
}

/// What `lab env new` writes to `environment.yaml`.
pub struct NewEnvironment {
    pub name: String,
    pub gitops: GitopsTool,
    pub repository: String,
    pub branch: String,
    pub path: String,
    pub namespace: Option<String>,
    pub image: String,
    pub prometheus: Option<String>,
    pub otlp_endpoint: Option<String>,
    pub canary: bool,
}

impl NewEnvironment {
    fn to_yaml(&self) -> String {
        let quoted = |s: &str| serde_json::Value::from(s).to_string();
        let tool = match self.gitops {
            GitopsTool::ArgoCd => "argo-cd",
            GitopsTool::Flux => "flux",
        };
        let namespace = self.namespace.clone();
        let namespace = namespace.unwrap_or_else(|| format!("agents-{}", self.name));
        let mut out = format!(
            "# Where the agents of this environment run. After a change, run `lab env update {}`.\ngitops: {tool}\nrepository: {}\nbranch: {}\n# The folder with models.yaml in the repository.\npath: {}\n",
            self.name,
            quoted(&self.repository),
            quoted(&self.branch),
            quoted(&self.path),
        );
        if self.gitops == GitopsTool::Flux {
            out += "# The Secret with the credentials for a private repository.\n# repository_secret: team-git\n";
        }
        out += &format!(
            "namespace: {}\n# From the release notes. `lab env update {} --image` changes it.\nimage: {}\n# Whether new versions start with a few pods, which are compared with the old ones.\ncanary: {}\n",
            quoted(&namespace),
            self.name,
            quoted(&self.image),
            self.canary,
        );
        if let Some(url) = &self.prometheus {
            out += &format!("prometheus: {}\n", quoted(url));
        }
        match &self.otlp_endpoint {
            Some(url) => {
                out += &format!("env:\n  OTEL_EXPORTER_OTLP_ENDPOINT: {}\n", quoted(url));
            }
            None => out += "env: {}\n",
        }
        out
    }
}

/// Creates `deploy/<env>/`, or leaves nothing.
pub fn new_environment(root: &Path, new: &NewEnvironment) -> Result<(), Error> {
    check_name(&new.name)?;
    let deploy = root.join("deploy");
    refuse_links(root, &new.name)?;
    let dir = deploy.join(&new.name);
    if dir.symlink_metadata().is_ok() {
        return Err(Error::Setup(format!("{} already exists", dir.display())));
    }
    let text = new.to_yaml();
    let file = EnvironmentFile::parse(&text).map_err(|e| {
        let options = "from the options --repository, --branch, --path, --namespace, --image, --prometheus and --otlp-endpoint";
        Error::Setup(format!("environment.yaml, {options}: {e}"))
    })?;
    let is_plain_http = file.repository.starts_with("http://");
    let env = Environment {
        name: new.name.clone(),
        dir: dir.clone(),
        file,
    };
    let mut files = team_files(root)?;
    files.insert("environment.yaml".to_owned(), text.into_bytes());
    let staged = Staged::write(&dir, &files)?;
    for (folder, files) in shared(&env, &BTreeSet::new()) {
        staged.add(folder, &files)?;
    }
    put_in_place(vec![staged])?;
    if is_plain_http {
        print_note(
            "warning: http:// sends the repository without encryption; use it only in tests",
        );
    }
    print_result(format_args!("created {}", dir.display()))?;
    print_result(format_args!(
        "next: set this environment's addresses in platform.yaml and tools.yaml there, let the operator apply setup/, then: lab deploy <agent> {}",
        new.name
    ))?;
    Ok(())
}

/// What `lab` writes besides the agents.
pub fn shared(env: &Environment, agents: &BTreeSet<String>) -> Vec<(&'static str, Files)> {
    let mut out = vec![("base", render::base(env)), ("setup", render::setup(env))];
    out.extend(render::gitops(env, agents).map(|files| ("gitops", files)));
    out
}

/// The team's `platform.yaml` and `tools.yaml` to start with, and the OpenAPI documents, which go to
/// `specs/`.
fn team_files(root: &Path) -> Result<Files, Error> {
    let read = |path: &Path| std::fs::read(path).map_err(|e| Problem::new(path, e));
    let mut out = Files::new();
    let platform = root.join("platform.yaml");
    let platform = match platform.symlink_metadata() {
        Ok(_) => read(&platform)?,
        Err(_) => PLATFORM.into(),
    };
    out.insert("platform.yaml".to_owned(), platform);

    let path = root.join("tools.yaml");
    let tools = ToolsFile::load(&path).map_err(Error::Invalid)?;
    let problems = check_specs(&tools, root);
    problems.into_result()?;
    let mut moved = BTreeMap::new();
    for spec in tools.tools.values().filter_map(|t| t.spec.as_ref()) {
        let content = read(&root.join(spec))?;
        let name = spec.file_name().and_then(|n| n.to_str());
        let name = name.ok_or_else(|| Problem::new(&path, "spec: must be UTF-8"))?;
        // Two documents can have the same name, also on a disk that ignores its case.
        let is_free = |place: &String| {
            let mut others = out.iter().filter(|(p, c)| *p != place || **c != content);
            others.all(|(p, _)| p.to_lowercase() != place.to_lowercase())
        };
        let place = (1..)
            .map(|i| match i {
                1 => format!("specs/{name}"),
                i => format!("specs/{i}-{name}"),
            })
            .find(is_free)
            .unwrap_or_default();
        moved.insert(spec.to_string_lossy().into_owned(), place.clone());
        out.insert(place, content);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| Problem::new(&path, e))?;
    let text = replace_values(&text, "spec", &moved);
    // Every tool must have the copy of its own document.
    let is_right = parse_yaml::<ToolsFile>(&text).is_ok_and(|copied| {
        tools.tools.iter().all(|(name, tool)| {
            let spec = |t: &ToolEntry| Some(t.spec.as_ref()?.to_string_lossy().into_owned());
            let want = spec(tool).and_then(|s| moved.get(&s).cloned());
            copied.tools.get(name).is_some_and(|t| spec(t) == want)
        })
    });
    if !is_right {
        let why = "spec: write each path as a plain value beside its key, so that it can be changed in the copy";
        return Err(Problem::new(&path, why).into());
    }
    out.insert("tools.yaml".to_owned(), text.into_bytes());
    Ok(out)
}

/// `text` with other values of `key`: `new` has them by the old ones. The rest, comments included,
/// stays.
fn replace_values(text: &str, key: &str, new: &BTreeMap<String, String>) -> String {
    let mut found: Vec<(Range<usize>, &String)> = Vec::new();
    let mut after_key = false;
    for (event, span) in Parser::new_from_str(text).map_while(Result::ok) {
        let value = match &event {
            Event::Comment(..) => continue,
            Event::Scalar(value, ..) => Some(value.as_ref()),
            _ => None,
        };
        if let Some(new) = value.filter(|_| after_key).and_then(|old| new.get(old)) {
            found.extend(span.byte_range().map(|range| (range, new)));
        }
        after_key = value == Some(key);
    }
    let mut out = text.to_owned();
    for (range, new) in found.into_iter().rev() {
        out.replace_range(range, &serde_json::Value::from(new.as_str()).to_string());
    }
    out
}

/// Writes `base/`, `setup/` and `gitops/` again, with another image when there is one.
pub async fn update(root: &Path, name: &str, image: Option<&str>) -> Result<(), Error> {
    let mut env = Environment::load(root, name)?;
    let path = env.dir.join("environment.yaml");
    let mut staged = Vec::new();
    let mut text = None;
    if let Some(image) = image.filter(|i| *i != env.file.image) {
        let old = std::fs::read_to_string(&path).map_err(|e| Problem::new(&path, e))?;
        let image_of = [(env.file.image.clone(), image.to_owned())].into();
        let new = replace_values(&old, "image", &image_of);
        env.file =
            EnvironmentFile::parse(&new).map_err(|e| Error::Setup(format!("--image: {e}")))?;
        if env.file.image != image {
            let why =
                "image: write it as a plain value beside its key, so that `lab` can change it";
            return Err(Problem::new(&path, why).into());
        }
        text = Some((old, new));
    }
    let agents = env.named_agents()?;
    let setup = env.dir.join("setup");
    let old_setup = match setup.is_dir() {
        // What cannot be read is written again, and so has changed.
        true => read_folder(&setup).unwrap_or_default(),
        false => Files::new(),
    };
    let old_list = std::fs::read(setup.join("argo-cd.yaml")).ok();
    let folders = shared(&env, &agents);
    let is_new_setup = folders
        .iter()
        .any(|(f, new)| *f == "setup" && *new != old_setup);
    for (folder, files) in &folders {
        staged.push(Staged::write(&env.dir.join(folder), files)?);
    }
    if let Some((_, new)) = &text {
        replace_file(&path, new)?;
    }
    if let Err(e) = put_in_place(staged) {
        let undone = text.map_or(Ok(()), |(old, _)| replace_file(&path, &old));
        return Err(with(e, undone));
    }
    print_result(format_args!("updated {}", env.dir.display()))?;
    if is_new_setup {
        print_result(format_args!(
            "setup/ changed; the operator must apply it again: kubectl apply -k {}",
            setup.display()
        ))?;
    }
    let pattern = format!("path: \"{}\"", render::agents_pattern(&env));
    let old_list = old_list.map(|c| String::from_utf8_lossy(&c).into_owned());
    if env.file.gitops == GitopsTool::ArgoCd && old_list.is_some_and(|t| !t.contains(&pattern)) {
        print_note(format_args!(
            "warning: `path` changed; Argo CD deletes every agent of this environment if {} does not match their folders in the repository when setup/ is applied",
            render::agents_pattern(&env)
        ));
    }
    for agent in &agents {
        if crate::check::is_outdated(&env, agent).await {
            print_result(format_args!(
                "{agent} needs a new deploy to fit these settings: lab deploy {agent} {name} --from {name}"
            ))?;
        }
    }
    // Last, because the next run would not say again what has changed.
    let gitops = env.dir.join("gitops");
    if env.file.gitops == GitopsTool::ArgoCd && (gitops.is_dir() || gitops.is_symlink()) {
        std::fs::remove_dir_all(&gitops).map_err(|e| Problem::new(&gitops, e))?;
    }
    Ok(())
}
