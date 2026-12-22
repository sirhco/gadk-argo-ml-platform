//! `lab new`.

use std::io::{ErrorKind, Write as _};
use std::path::Path;

use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _};
use runtime::Error;
use runtime::commands::print_result;
use runtime::config::{ModelsFile, Provider, parse_yaml};
use runtime::error::Problem;

const MODELS: &str = include_str!("../templates/models.yaml");
const TOOLS: &str = include_str!("../templates/tools.yaml");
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

/// Creates `agents/<agent>` in `cwd`, and the team files when there are none. Nothing is created
/// unless all of it can be, and nothing that exists is changed.
pub async fn create(cwd: &Path, team_root: Option<&Path>, agent: &str) -> Result<(), Error> {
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
    if exists(&agents) && !is_inside(&agents, cwd)? {
        return Err(Error::Setup(format!(
            "{} leads out of this folder",
            agents.display()
        )));
    }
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

    std::fs::create_dir_all(&agents).map_err(Error::runtime)?;
    // Fails when someone else has just made it.
    std::fs::create_dir(&dir).map_err(|e| Error::Setup(format!("{}: {e}", dir.display())))?;
    write_if_absent(&models_path, MODELS)?;
    write_if_absent(&tools_path, TOOLS)?;
    let text = include_str!("../templates/agent.yaml")
        .replace("{{name}}", &yaml_string(&agent.replace('-', "_")))
        .replace("{{model}}", &yaml_string(model));
    write_if_absent(&dir.join("agent.yaml"), &text)?;
    write_if_absent(
        &dir.join("evals/smoke.yaml"),
        include_str!("../templates/smoke.yaml"),
    )?;
    write_if_absent(
        &dir.join("experiments/first.yaml"),
        include_str!("../templates/first.yaml"),
    )?;

    let store = FileStore::new(dir.join("prompts"));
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
        .map_err(Error::runtime)?;
    print_result(format_args!("created {}", dir.display()))?;
    print_result(format_args!("try: lab run {agent} hello"))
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

fn is_inside(path: &Path, dir: &Path) -> Result<bool, Error> {
    let real = |p: &Path| p.canonicalize().map_err(|e| Problem::new(p, e));
    Ok(real(path)?.starts_with(real(dir)?))
}

/// Writes a new file. One that exists is kept, and a link is not followed.
pub fn write_if_absent(path: &Path, text: &str) -> Result<(), Error> {
    let failed = |e| Error::Runtime(format!("{}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(failed)?;
    }
    match std::fs::File::create_new(path) {
        Ok(mut file) => file.write_all(text.as_bytes()).map_err(failed),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(failed(e)),
    }
}
