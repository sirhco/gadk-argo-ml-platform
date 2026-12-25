//! `AgentBundle`: one agent built from its folder.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gadk_agent::{Agent, ParentMap};
use gadk_configurable::{ConfigError, InstructionResolver, Registry};
use gadk_engine::llm::InstructionProvider;
use gadk_platform::env::EnvProvider;
use gadk_platform::safe_subpath;
use gadk_prompts::{
    FileStore, Label, NewVersion, PromptRegistry, PromptSnapshot, PromptStore, PromptVersion,
    RolloutSnapshot, Selector, StoreError,
};
use parking_lot::Mutex;
use serde::Deserialize;

use crate::config::{
    DeployFile, Limits, ModelsFile, PromptDoc, ToolsFile, dir_of, read_yaml, yaml_files,
};
use crate::cost::CostMeter;
use crate::error::{Error, Problem, Problems};
use crate::models::{CatalogResolver, ModelCatalog, ModelOptions};
use crate::tools::{ALLOWED_TOOLS, EndpointKind, ToolCatalog, UsedTools, check_specs};

/// The files agents of a team share.
pub struct Team {
    pub models: Arc<ModelCatalog>,
    pub tools: Arc<ToolCatalog>,
    pub models_path: PathBuf,
    pub tools_path: PathBuf,
}

impl Team {
    pub fn load(models: &Path, tools: &Path, env: Arc<dyn EnvProvider>) -> Result<Self, Error> {
        let tools_file = ToolsFile::load(tools).and_then(|file| {
            let problems = check_specs(&file, dir_of(tools));
            if problems.0.is_empty() {
                Ok(file)
            } else {
                Err(problems)
            }
        });
        match (ModelsFile::load(models), tools_file) {
            (Ok(m), Ok(t)) => Ok(Self {
                models: Arc::new(ModelCatalog::new(m, env.clone())),
                tools: Arc::new(ToolCatalog::new(t, dir_of(tools).to_path_buf(), env)),
                models_path: models.to_path_buf(),
                tools_path: tools.to_path_buf(),
            }),
            (m, t) => {
                let mut all = Problems::default();
                all.0.extend(m.err().into_iter().flat_map(|p| p.0));
                all.0.extend(t.err().into_iter().flat_map(|p| p.0));
                Err(Error::Invalid(all))
            }
        }
    }
}

impl Team {
    /// The environment variables with the keys that these models, their fallbacks and these tools
    /// need.
    pub fn env_names<'a>(
        &'a self,
        models: impl IntoIterator<Item = &'a String>,
        tools: impl IntoIterator<Item = &'a String>,
    ) -> BTreeSet<String> {
        let models = models
            .into_iter()
            .flat_map(|m| self.models.with_fallback(m))
            .filter_map(|m| self.models.entry(m)?.key_env());
        let tools = tools.into_iter().filter_map(|t| self.tools.bearer_env(t));
        models.chain(tools).map(str::to_owned).collect()
    }
}

/// How to build an agent.
#[derive(Clone)]
pub struct LoadOptions {
    /// The agent file, inside the agent folder and relative to it. See [`agent_file`].
    pub file: PathBuf,
    pub endpoints: EndpointKind,
    /// Check everything but contact nothing; the agent cannot run.
    pub stand_ins: bool,
    /// Replaces the root agent's model.
    pub root_model: Option<String>,
    /// Uses this version of this prompt instead of its `production` label.
    pub prompt: Option<(String, u32)>,
    /// Keep every prompt at the version its label has at load. Otherwise a label's rollout gives
    /// some sessions another version.
    pub pin_prompts: bool,
    pub meter: Option<Arc<CostMeter>>,
    /// How often to reread prompts; zero reads them once.
    pub prompt_refresh: Duration,
}

impl LoadOptions {
    pub fn new(endpoints: EndpointKind) -> Self {
        Self {
            file: PathBuf::from("agent.yaml"),
            endpoints,
            stand_ins: false,
            root_model: None,
            prompt: None,
            pin_prompts: false,
            meter: None,
            prompt_refresh: Duration::ZERO,
        }
    }
}

/// The path of `file` in the agent folder `dir`. An absolute path, a `..` and a link that leads out
/// of the folder are errors, by the rule gadk has for `sub_agents`. Links that stay inside work,
/// because a Kubernetes ConfigMap volume is made of them.
pub fn agent_file(dir: &Path, file: &Path) -> Result<PathBuf, Problem> {
    let base = dir.canonicalize().map_err(|e| Problem::new(dir, e))?;
    let bad = |e: &str| Problem::new(dir, format!("agent file {file:?}: {e}"));
    if file.components().any(|c| c == Component::ParentDir) {
        return Err(bad("must not contain '..'"));
    }
    let name = file.to_str().ok_or_else(|| bad("must be UTF-8"))?;
    safe_subpath(&base, name).map_err(|e| bad(&e.to_string()))?;
    Ok(dir.join(file))
}

/// Reads the prompt files of the agent folder `dir`, by prompt name, with `None` for each that has a
/// problem. Links may not lead out of the folder, as in [`agent_file`].
pub(crate) fn read_prompts(
    dir: &Path,
    problems: &mut Problems,
) -> BTreeMap<String, Option<PromptDoc>> {
    let folder = dir.join("prompts");
    let mut out = BTreeMap::new();
    for path in yaml_files(&folder, &|_| true, problems) {
        let name = path.with_extension("");
        let name = name.strip_prefix(&folder).ok().and_then(Path::to_str);
        let Some(name) = name else {
            problems.push(&path, "the file name must be UTF-8");
            continue;
        };
        let doc = dir
            .canonicalize()
            .map_err(|e| Problem::new(dir, e))
            .and_then(|base| {
                safe_subpath(&base, &format!("prompts/{name}.yaml"))
                    .map_err(|e| Problem::new(&path, e))
            })
            .and_then(|_| PromptDoc::load(&path, name));
        out.insert(name.to_owned(), problems.check(doc));
    }
    out
}

/// What the runtime reads from the root agent's file before gadk loads it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RootHeader {
    pub name: String,
    pub model: Option<String>,
    pub instruction_prompt: Option<String>,
}

impl RootHeader {
    pub fn load(path: &Path) -> Result<Self, Problem> {
        read_yaml(path)
    }
}

pub struct AgentBundle {
    pub agent: Arc<dyn Agent>,
    pub limits: Limits,
    /// Every `models.yaml` name the agent uses, without fallbacks.
    pub models: BTreeSet<String>,
    /// Every `tools.yaml` name the agent uses.
    pub tools: BTreeSet<String>,
    /// Every prompt the agent uses, with the version in use at load.
    pub prompts: BTreeMap<String, u32>,
}

type UsedPrompts = Arc<Mutex<Vec<(String, Selector)>>>;

impl AgentBundle {
    pub async fn load(dir: &Path, team: &Team, options: &LoadOptions) -> Result<Self, Error> {
        let path = agent_file(dir, &options.file)?;
        let header = RootHeader::load(&path)?;
        let limits = DeployFile::load(dir)?.limits;
        if options.root_model.is_some() && header.model.is_none() {
            return Err(
                Problem::new(&path, "model: the root agent has no model to replace").into(),
            );
        }

        let mut problems = Problems::default();
        read_prompts(dir, &mut problems);
        problems.into_result()?;
        let used_prompts = UsedPrompts::default();
        let store = CheckedStore {
            dir: dir.to_path_buf(),
            files: FileStore::new(dir.join("prompts")),
            used: used_prompts.clone(),
        };
        let prompts = PromptRegistry::builder(Arc::new(store))
            .refresh_interval(options.prompt_refresh)
            .load()
            .await
            .map_err(|e| Problem::new(dir.join("prompts"), e))?;

        let used_models = Arc::new(Mutex::new(BTreeSet::new()));
        let used_tools = UsedTools::default();
        let registry = Registry::builder()
            .model_resolver(Arc::new(CatalogResolver {
                catalog: team.models.clone(),
                options: ModelOptions {
                    max_output_tokens: limits.max_output_tokens_per_call,
                    meter: options.meter.clone(),
                    stand_ins: options.stand_ins,
                },
                root_model: options.root_model.clone().map(|m| (header.name, m)),
                used: used_models.clone(),
            }))
            .instruction_resolver(Arc::new(PromptResolver {
                prompts: prompts.clone(),
                pinned: options.prompt.clone(),
                pin_all: options.pin_prompts,
                used: used_prompts.clone(),
            }))
            .allowed_tools(ALLOWED_TOOLS)
            .strict(true)
            .build();
        registry
            .register_toolset_factory(
                "RemoteTool",
                team.tools
                    .factory(options.endpoints, options.stand_ins, used_tools.clone()),
            )
            .map_err(Error::runtime)?;
        let agent = registry
            .from_config(&path)
            .await
            .map_err(|e| config_problem(&path, &e))?;
        // gadk's `Runner` applies this rule too, but only once the agent is served.
        ParentMap::new(&agent).map_err(|e| Problem::new(&path, e))?;

        let mut versions = BTreeMap::new();
        for (name, sel) in used_prompts.lock().iter() {
            let v = prompts.get(name, sel).map_err(Error::runtime)?;
            versions.insert(name.clone(), v.version);
        }
        if let Some((name, _)) = &options.prompt
            && !versions.contains_key(name)
        {
            return Err(
                Problem::new(&path, format!("the agent does not use prompt {name:?}")).into(),
            );
        }
        let models = used_models.lock().clone();
        let tools = used_tools.lock().clone();
        Ok(Self {
            agent,
            limits,
            models,
            tools,
            prompts: versions,
        })
    }
}

/// gadk's loader errors start with the file they are about. For a sub-agent's file that is the
/// root agent's, and the message names the other one.
pub(crate) fn config_problem(path: &Path, e: &ConfigError) -> Problem {
    let text = e.to_string();
    match text.split_once(": ") {
        Some((file, message)) if Path::new(file).is_absolute() => Problem::new(file, message),
        _ => Problem::new(path, text),
    }
}

/// Resolves `instruction_prompt: <name>`.
struct PromptResolver {
    prompts: PromptRegistry,
    pinned: Option<(String, u32)>,
    pin_all: bool,
    used: UsedPrompts,
}

impl InstructionResolver for PromptResolver {
    fn resolve(&self, prompt: &str) -> Result<InstructionProvider, ConfigError> {
        let mut sel = match &self.pinned {
            Some((name, version)) if name == prompt => Selector::Version(*version),
            _ => Selector::Label(Label::production()),
        };
        let resolved = self
            .prompts
            .get(prompt, &sel)
            .map_err(|e| ConfigError::msg(format!("instruction_prompt: {e}")))?;
        if self.pin_all {
            sel = Selector::Version(resolved.version);
        }
        self.used.lock().push((prompt.to_owned(), sel.clone()));
        Ok(self.prompts.instruction(prompt, sel).into_provider())
    }
}

/// A `FileStore` that fails to load when a file has a problem that gadk accepts, or when a prompt in
/// use is missing, so that the registry keeps its last good snapshot.
struct CheckedStore {
    /// The agent folder.
    dir: PathBuf,
    files: FileStore,
    used: UsedPrompts,
}

#[async_trait::async_trait]
impl PromptStore for CheckedStore {
    async fn load_all(&self) -> Result<PromptSnapshot, StoreError> {
        Ok(self.load_all_with_rollouts().await?.0)
    }

    async fn load_all_with_rollouts(
        &self,
    ) -> Result<(PromptSnapshot, RolloutSnapshot), StoreError> {
        let mut problems = Problems::default();
        read_prompts(&self.dir, &mut problems);
        if !problems.0.is_empty() {
            return Err(StoreError::Invalid(problems.to_string()));
        }
        let loaded = self.files.load_all_with_rollouts().await?;
        for (name, sel) in self.used.lock().iter() {
            loaded.0.resolve(name, sel)?;
        }
        Ok(loaded)
    }

    async fn create_version(&self, new: NewVersion) -> Result<PromptVersion, StoreError> {
        self.files.create_version(new).await
    }

    async fn set_label(
        &self,
        name: &str,
        label: &Label,
        version: u32,
        expected: Option<Option<u32>>,
    ) -> Result<(), StoreError> {
        self.files.set_label(name, label, version, expected).await
    }

    async fn remove_label(&self, name: &str, label: &Label) -> Result<(), StoreError> {
        self.files.remove_label(name, label).await
    }
}
