//! `lab new`.

use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _};
use runtime::Error;
use runtime::commands::print_result;
use runtime::config::{ModelsFile, Provider, parse_yaml};
use runtime::error::Problem;

const MODELS: &str = include_str!("../templates/models.yaml");
const TOOLS: &str = include_str!("../templates/tools.yaml");
const SMOKE: &str = include_str!("../templates/smoke.yaml");
const FIRST: &str = include_str!("../templates/first.yaml");
const PROMPTS: [&str; 2] = [
    "You are a helpful assistant.\n",
    "You are a helpful assistant. Answer in one sentence.\n",
];

/// Lowercase letters, digits and `-`, starting with a letter: also valid in Kubernetes names.
/// gadk reserves the agent name `user`.
pub fn check_agent_name(name: &str) -> Result<(), Error> {
    let ok = name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && name != "user";
    if ok {
        return Ok(());
    }
    Err(Error::Setup(format!(
        "agent name {name:?} must be lowercase letters, digits and '-', start with a letter, not end with '-', have at most 40 characters and not be \"user\""
    )))
}

/// Creates `agents/<agent>` in `cwd`, and the team files when there are none. Nothing that exists
/// is changed, and nothing new is left when it cannot finish.
pub async fn new_agent(cwd: &Path, team_root: Option<&Path>, agent: &str) -> Result<(), Error> {
    check_agent_name(agent)?;
    if let Some(root) = team_root
        && root != cwd
    {
        return Err(Error::Setup(format!(
            "this folder is inside the team folder {}; run `lab new` there",
            root.display()
        )));
    }
    let agents = cwd.join("agents");
    let dir = agents.join(agent);
    check_inside(&agents, cwd)?;
    if exists(&dir) {
        return Err(Error::Setup(format!("{} already exists", dir.display())));
    }
    let (models_path, tools_path) = (cwd.join("models.yaml"), cwd.join("tools.yaml"));
    if exists(&tools_path) && !tools_path.is_file() {
        return Err(Problem::new(&tools_path, "is not a file").into());
    }
    let models = if exists(&models_path) {
        ModelsFile::load(&models_path).map_err(Error::Invalid)?
    } else {
        parse_yaml(MODELS).map_err(Error::Runtime)?
    };
    let model = free_model(&models)?;

    let mut made = Made::default();
    let files = [
        (models_path, MODELS.to_owned()),
        (tools_path, TOOLS.to_owned()),
        (dir.join("agent.yaml"), agent_yaml(agent, model)),
        (dir.join("evals/smoke.yaml"), SMOKE.to_owned()),
        (dir.join("experiments/first.yaml"), FIRST.to_owned()),
    ];
    if let Err(e) = make(&mut made, &agents, &dir, &files).await {
        made.remove();
        return Err(e);
    }
    print_result(format_args!("created {}", dir.display()))?;
    print_result(format_args!("try: lab run {agent} hello"))?;
    Ok(())
}

async fn make(
    made: &mut Made,
    agents: &Path,
    dir: &Path,
    files: &[(PathBuf, String)],
) -> Result<(), Error> {
    if !exists(agents) {
        made.dir(agents)?;
    }
    // Fails when someone else has just made it.
    made.dir(dir)?;
    for name in ["evals", "experiments", "prompts"] {
        made.dir(&dir.join(name))?;
    }
    for (path, text) in files {
        made.file(path, text)?;
    }
    let prompts = dir.join("prompts");
    // gadk writes `main.yaml`, and the others while it does.
    for name in ["main.yaml", "main.yaml.lock", "main.yaml.tmp"] {
        made.0.push(prompts.join(name));
    }
    let store = FileStore::new(prompts);
    for text in PROMPTS {
        let new = NewVersion {
            name: "main".to_owned(),
            template: text.to_owned(),
            config: None,
            author: String::new(),
            message: String::new(),
        };
        store.create_version(new).await.map_err(Error::runtime)?;
    }
    store
        .set_label("main", &Label::production(), 1, None)
        .await
        .map_err(Error::runtime)
}

/// What `lab new` has made, to remove it when it cannot finish.
#[derive(Default)]
struct Made(Vec<PathBuf>);

impl Made {
    fn dir(&mut self, path: &Path) -> Result<(), Error> {
        std::fs::create_dir(path).map_err(|e| failed(path, &e))?;
        self.0.push(path.to_path_buf());
        Ok(())
    }

    /// Writes a new file; one that exists is kept.
    fn file(&mut self, path: &Path, text: &str) -> Result<(), Error> {
        if let Some(mut file) = create(path)? {
            self.0.push(path.to_path_buf());
            file.write_all(text.as_bytes())
                .map_err(|e| failed(path, &e))?;
        }
        Ok(())
    }

    /// Leaves a folder in which someone else has put something.
    fn remove(self) {
        for path in self.0.iter().rev() {
            let _ = match path.is_dir() {
                true => std::fs::remove_dir(path),
                false => std::fs::remove_file(path),
            };
        }
    }
}

fn agent_yaml(name: &str, model: &str) -> String {
    include_str!("../templates/agent.yaml")
        .replace("{{name}}", &yaml_string(&name.replace('-', "_")))
        .replace("{{model}}", &yaml_string(model))
}

/// The model of a new agent: its example experiment must cost nothing, and needs a price.
fn free_model(file: &ModelsFile) -> Result<&str, Error> {
    let mut models = file.models.iter();
    models
        .find(|(_, m)| m.provider == Provider::Fake && m.price.is_some())
        .map(|(name, _)| name.as_str())
        .ok_or_else(|| {
            Error::Setup(
                "models.yaml has no model with `provider: fake` and a `price`; add one, for example:\n  \
                 demo: { provider: fake, model: demo, price: { input: 1, output: 1 } }"
                    .to_owned(),
            )
        })
}

/// `s` as a YAML string: quoted where YAML could read something else, such as `null` or `no`.
fn yaml_string(s: &str) -> String {
    let words = ["null", "true", "false", "yes", "no", "on", "off", "y", "n"];
    let plain = s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !words.contains(&s.to_ascii_lowercase().as_str());
    if plain {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

/// Whether there is anything at `path`, a link that leads nowhere included.
fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Refuses a link at `path` that leads out of the team folder `root`.
pub fn check_inside(path: &Path, root: &Path) -> Result<(), Error> {
    let real = |p: &Path| p.canonicalize().map_err(|e| Problem::new(p, e));
    if exists(path) && !real(path)?.starts_with(real(root)?) {
        let path = path.display();
        return Err(Error::Setup(format!("{path} leads out of the team folder")));
    }
    Ok(())
}

fn failed(path: &Path, e: &std::io::Error) -> Error {
    Error::Runtime(format!("{}: {e}", path.display()))
}

/// Opens a new file, or returns `None` when there is one. A link is not followed.
fn create(path: &Path) -> Result<Option<File>, Error> {
    match File::create_new(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(None),
        Err(e) => Err(failed(path, &e)),
    }
}

/// Makes the reports folder `dir`, which Git ignores.
pub fn reports_folder(dir: &Path) -> Result<PathBuf, Error> {
    std::fs::create_dir_all(dir).map_err(|e| failed(dir, &e))?;
    let ignore = dir.join(".gitignore");
    if let Some(mut file) = create(&ignore)? {
        file.write_all(b"*\n").map_err(|e| failed(&ignore, &e))?;
    }
    Ok(dir.join("reports"))
}
