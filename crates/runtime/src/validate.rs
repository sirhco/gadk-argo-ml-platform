//! Checks agent folders without contacting a model or a tool.
//!
//! Each file is checked on its own first. What takes several files, such as two agents with one
//! name, is checked only when all of them are good, so that no problem is reported twice.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use gadk_agent::{ParentMap, Tool, Toolset};
use gadk_configurable::config::{
    BaseAgentConfig, FunctionNodeYamlConfig, LlmAgentYamlConfig, ToolNodeYamlConfig, unmarshal,
};
use gadk_configurable::{
    ConfigError, GoMap, GoValue, InstructionResolver, ModelResolver, Registry, ToolCtx,
    ToolsetFactory,
};
use gadk_engine::llm::InstructionProvider;
use gadk_eval::EvalSet;
use gadk_model::Llm;
use gadk_platform::env::MapEnv;
use gadk_platform::safe_subpath;
use gadk_prompts::{FileStore, PromptStore as _};

use crate::agent::{AgentBundle, LoadOptions, Team, agent_file, config_problem, read_prompts};
use crate::config::{
    ClusterFile, DeployFile, ExperimentFile, ModelsFile, PromptDoc, ToolsFile, dir_of, is_named,
    parse_yaml, read_yaml, yaml_files,
};
use crate::error::{Error, Problem, Problems};
use crate::experiment::{ExperimentPlan, experiment_name, missing_price};
use crate::inputs::leads_back;
use crate::models::{ModelCatalog, ModelOptions};
use crate::tools::{ALLOWED_TOOLS, EndpointKind, ToolCatalog, UsedTools};

type FoundTool = (Option<Arc<dyn Tool>>, Option<Arc<dyn Toolset>>);

/// Prompts must fit in one Kubernetes ConfigMap.
const MAX_PROMPT_BYTES: u64 = 900 * 1024;

/// Checks the team files and each agent folder, and reports every file with a problem.
pub async fn validate(models: &Path, tools: &Path, agents: &[PathBuf]) -> Result<(), Error> {
    let absolute = |p: &Path| std::path::absolute(p).map_err(|e| Problem::new(p, e));
    let mut problems = Problems::default();
    let team = TeamNames::load(&absolute(models)?, &absolute(tools)?, &mut problems)?;
    for dir in agents {
        let dir = absolute(dir)?;
        if dir.is_dir() {
            Folder::new(&dir, &team, &mut problems)?.check().await?;
        } else {
            problems.push(&dir, "no such folder");
        }
    }
    let cluster = dir_of(&absolute(models)?).join("cluster.yaml");
    // A broken link is a problem, not an absent file.
    if cluster.symlink_metadata().is_ok() {
        let _: Option<ClusterFile> = problems.check(read_yaml(&cluster));
    }
    // Two agents or experiments can lead to the same problem.
    let mut seen = HashSet::new();
    problems
        .0
        .retain(|p| seen.insert((real_path(&p.file), p.message.clone())));
    problems.into_result()
}

fn real_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// What is known of the team files. When one has a problem, every name that should be in it is
/// accepted.
struct TeamNames {
    /// `None` when either file has a problem.
    team: Option<Team>,
    models: Option<Arc<ModelCatalog>>,
    models_path: PathBuf,
    remote_tools: ToolsetFactory,
}

impl TeamNames {
    fn load(models: &Path, tools: &Path, problems: &mut Problems) -> Result<Self, Error> {
        // Nothing is contacted, so no variable is needed.
        let env = Arc::new(MapEnv::default());
        let team = match Team::load(models, tools, env.clone()) {
            Ok(team) => Some(team),
            Err(Error::Invalid(p)) => {
                problems.0.extend(p.0);
                None
            }
            Err(e) => return Err(e),
        };
        let catalog = ModelsFile::load(models).ok();
        let remote_tools = match ToolsFile::load(tools) {
            Ok(file) => {
                let catalog = ToolCatalog::new(file, dir_of(tools).to_path_buf(), env.clone());
                Arc::new(catalog).factory(EndpointKind::Live, true, UsedTools::default())
            }
            Err(_) => any_tool()?,
        };
        Ok(Self {
            team,
            models: catalog.map(|f| Arc::new(ModelCatalog::new(f, env))),
            models_path: models.to_path_buf(),
            remote_tools,
        })
    }
}

/// One agent folder.
struct Folder<'a> {
    dir: &'a Path,
    team: &'a TeamNames,
    /// Knows the tools, and accepts every model and prompt: those are checked file by file.
    registry: Registry,
    /// See [`read_prompts`].
    prompts: BTreeMap<String, Option<PromptDoc>>,
    /// The agent files checked so far, by real path.
    checked: HashMap<PathBuf, AgentFile>,
    /// The files being checked, each referred to by the one before it.
    open: Vec<PathBuf>,
    problems: &'a mut Problems,
}

/// What the check of an agent file found.
#[derive(Clone, Default)]
struct AgentFile {
    /// Neither the file nor one it refers to has a problem.
    good: bool,
    /// `None` when the file cannot be read.
    own: Option<Own>,
    /// The prompts that the file and those it refers to use; `None` when one cannot be read.
    prompts: Option<BTreeSet<String>>,
}

impl<'a> Folder<'a> {
    fn new(dir: &'a Path, team: &'a TeamNames, problems: &'a mut Problems) -> Result<Self, Error> {
        let any_model = parse_yaml("models: {any: {provider: fake, model: any}}");
        let any_name = Arc::new(AnyName(ModelCatalog::new(
            any_model.map_err(Error::Runtime)?,
            Arc::new(MapEnv::default()),
        )));
        let registry = Registry::builder()
            .model_resolver(any_name.clone())
            .instruction_resolver(any_name)
            .allowed_tools(ALLOWED_TOOLS)
            .strict(true)
            .build();
        registry
            .register_toolset_factory("RemoteTool", team.remote_tools.clone())
            .map_err(Error::runtime)?;
        Ok(Self {
            dir,
            team,
            registry,
            prompts: BTreeMap::new(),
            checked: HashMap::new(),
            open: Vec::new(),
            problems,
        })
    }

    async fn check(mut self) -> Result<(), Error> {
        let before = self.problems.0.len();
        self.problems.check(DeployFile::load(self.dir));
        self.check_prompts().await;
        // Every load reads these files.
        let mut team = self.team.team.as_ref();
        team = team.filter(|_| self.problems.0.len() == before);

        // The root first: its references decide how the other files are read.
        let root = agent_file(self.dir, Path::new("agent.yaml"));
        if let Some(root) = self.problems.check(root) {
            if root.is_file() {
                let checked = self.check_agent(root.clone(), root).await;
                // Now as the runner loads it.
                if let Some(t) = team.filter(|_| checked.good) {
                    let options = LoadOptions {
                        stand_ins: true,
                        ..LoadOptions::new(EndpointKind::Live)
                    };
                    if !self.add(AgentBundle::load(self.dir, t, &options).await)? {
                        team = None;
                    }
                }
            } else {
                self.problems.push(root, "no such file");
            }
        }
        let other = |d: &Path| {
            !["prompts", "evals", "experiments"]
                .iter()
                .any(|k| d.ends_with(k))
                && !leads_back(self.dir, d)
        };
        for path in yaml_files(self.dir, &other, self.problems) {
            if !is_named(&path, "deploy.yaml") {
                self.check_agent(path.clone(), path).await;
            }
        }

        for path in yaml_files(&self.dir.join("evals"), &|_| false, self.problems) {
            self.check_set(&path);
        }
        for path in yaml_files(&self.dir.join("experiments"), &|_| false, self.problems) {
            self.check_experiment(&path, team).await?;
        }
        Ok(())
    }

    /// Records the problems of a load, and says whether there were none.
    fn add<T>(&mut self, loaded: Result<T, Error>) -> Result<bool, Error> {
        match loaded {
            Ok(_) => Ok(true),
            Err(Error::Invalid(p)) => {
                self.problems.0.extend(p.0);
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    async fn check_prompts(&mut self) {
        let before = self.problems.0.len();
        self.prompts = read_prompts(self.dir, self.problems);
        let folder = self.dir.join("prompts");
        if self.problems.0.len() == before {
            // gadk's own rules, such as those for label names.
            let loaded = FileStore::new(&folder).load_all().await;
            self.problems
                .check(loaded.map_err(|e| Problem::new(&folder, e)));
        }
        let size = |name| std::fs::metadata(folder.join(format!("{name}.yaml")));
        let total: u64 = self
            .prompts
            .keys()
            .map(|name| size(name).map_or(0, |m| m.len()))
            .sum();
        if total >= MAX_PROMPT_BYTES {
            self.problems
                .push(folder, "the files must total less than 900 KiB");
        }
    }

    /// Checks that a prompt has this version, or by default one labeled `production`. A file with a
    /// problem is not looked into.
    fn check_prompt(&self, name: &str, version: Option<u32>) -> Result<(), String> {
        let doc = match self.prompts.get(name) {
            None => return Err(format!("prompt {name:?} not found")),
            Some(None) => return Ok(()),
            Some(Some(doc)) => doc,
        };
        let wanted = version.or_else(|| doc.labels.get("production").copied());
        if doc.versions.iter().any(|v| Some(v.version) == wanted) {
            return Ok(());
        }
        Err(match version {
            Some(v) => format!("prompt {name:?} has no version {v}"),
            None => format!("prompt {name:?} has no version labeled production"),
        })
    }

    /// Checks an agent file, then those it refers to, and loads it when all are good. `real` is the
    /// path gadk opens, with links followed when another file refers to it, and `path` the one to
    /// report.
    async fn check_agent(&mut self, path: PathBuf, real: PathBuf) -> AgentFile {
        let key = real_path(&real);
        if let Some(done) = self.checked.get(&key) {
            return done.clone();
        }
        self.open.push(key.clone());
        let mut out = AgentFile::default();
        match self.check_own(&real).await {
            Err(e) => self.problems.push(&path, config_problem(&real, &e).message),
            Ok(own) => {
                out.good = own.problems.is_empty();
                for problem in &own.problems {
                    self.problems.push(&path, problem);
                }
                out.prompts = Some(own.prompt.iter().cloned().collect());
                for file in &own.refers_to {
                    let child = self.check_reference(&path, &real, file).await;
                    out.good &= child.good;
                    out.prompts = out.prompts.zip(child.prompts).map(|(a, b)| &a | &b);
                }
                if out.good && own.is_agent {
                    let loaded = match self.registry.from_config(&real).await {
                        Ok(agent) => ParentMap::new(&agent).err().map(|e| e.to_string()),
                        Err(e) => Some(config_problem(&real, &e).message),
                    };
                    if let Some(problem) = loaded {
                        self.problems.push(&path, problem);
                        out.good = false;
                    }
                }
                out.own = Some(own);
            }
        }
        self.open.pop();
        self.checked.insert(key, out.clone());
        out
    }

    /// Checks the file that `path` calls `file`.
    async fn check_reference(&mut self, path: &Path, real: &Path, file: &str) -> AgentFile {
        let problem = match safe_subpath(dir_of(real), file) {
            Err(e) => e.to_string(),
            Ok((target, _)) if !target.is_file() => "no such file".to_owned(),
            Ok((target, _)) if self.open.contains(&real_path(&target)) => {
                "the agent files form a cycle".to_owned()
            }
            Ok((target, _)) => {
                return Box::pin(self.check_agent(dir_of(path).join(file), target)).await;
            }
        };
        self.problems.push(path, format!("{file:?}: {problem}"));
        AgentFile::default()
    }

    /// Checks everything in an agent file but the files it refers to. An error means that the file
    /// itself is malformed.
    async fn check_own(&self, path: &Path) -> Result<Own, ConfigError> {
        self.registry.check_file(path)?;
        let data = std::fs::read(path).map_err(ConfigError::other)?;
        let base: BaseAgentConfig = unmarshal(&data)?;
        let mut own = Own {
            is_agent: !["FunctionNode", "JoinNode", "ToolNode"]
                .contains(&base.agent_class.as_str()),
            refers_to: referred_files(&base),
            ..Own::default()
        };
        match base.agent_class.as_str() {
            "Workflow" => {
                for node in edge_nodes(base.additional_properties.get("edges")) {
                    match node {
                        GoValue::String(s) if s == "START" => {}
                        GoValue::String(s) if is_node_file(s) => {}
                        GoValue::String(s) => own.no_code("edges", s),
                        _ => own.problems.push("edges: a node must be a file".to_owned()),
                    }
                }
            }
            "FunctionNode" => {
                let node: FunctionNodeYamlConfig = unmarshal(&data)?;
                own.no_code("func_code", &node.func_code);
            }
            "ToolNode" => {
                let node: ToolNodeYamlConfig = unmarshal(&data)?;
                match self.tool(path, &node.tool_code, node.args.as_ref()).await {
                    Ok((Some(_), _)) => {}
                    Ok(_) => own.problems.push("tool_code: is a set of tools".to_owned()),
                    Err(e) => own.problems.push(format!("tool_code: {e}")),
                }
            }
            class => {
                if ["", "LlmAgent"].contains(&class) {
                    let agent: LlmAgentYamlConfig = unmarshal(&data)?;
                    own.problems
                        .extend(self.unknown_model("model", &agent.model));
                    if let Some(prompt) = &agent.instruction_prompt
                        && let Err(e) = self.check_prompt(prompt, None)
                    {
                        own.problems.push(format!("instruction_prompt: {e}"));
                    }
                    for tool in agent.tools.iter().filter(|t| !t.name.is_empty()) {
                        if let Err(e) = self.tool(path, &tool.name, tool.args.as_ref()).await {
                            own.problems.push(format!("tools: {e}"));
                        }
                    }
                    let callbacks = agent.before_agent_callbacks.iter();
                    for callback in callbacks.chain(&agent.after_agent_callbacks) {
                        if !callback.name.is_empty() {
                            own.no_code("callbacks", &callback.name);
                        }
                    }
                    own.model = Some(agent.model);
                    own.prompt = agent.instruction_prompt;
                }
                for agent in base.sub_agents {
                    if agent.config_path.is_empty() && !agent.code.is_empty() {
                        own.no_code("sub_agents", &agent.code);
                    }
                }
            }
        }
        Ok(own)
    }

    async fn tool(
        &self,
        file: &Path,
        name: &str,
        args: Option<&GoMap>,
    ) -> Result<FoundTool, ConfigError> {
        let ctx = ToolCtx::default().with_parent_path(dir_of(file));
        self.registry.resolve_tool_reference(&ctx, name, args).await
    }

    fn unknown_model(&self, key: &str, name: &str) -> Option<String> {
        let models = self.team.models.as_ref()?;
        let unknown = models.entry(name).is_none();
        unknown.then(|| format!("{key}: unknown model {name:?} (not in models.yaml)"))
    }

    fn check_set(&mut self, path: &Path) {
        let set = EvalSet::load(path).map_err(|e| Problem::new(path, e));
        self.problems.check(set);
    }

    /// Checks an experiment on its own, and then loads it when all it needs is good. `team` is
    /// `None` when no agent of the folder can be loaded.
    async fn check_experiment(&mut self, path: &Path, team: Option<&Team>) -> Result<(), Error> {
        let Some(file) = self.problems.check(ExperimentFile::load(path)) else {
            return Ok(());
        };
        let before = self.problems.0.len();
        self.problems.check(experiment_name(path));
        let set = dir_of(path).join(&file.set);
        if set.is_file() {
            self.check_set(&real_path(&set));
        } else {
            let message = format!("set: {}: no such file", file.set.display());
            self.problems.push(path, message);
        }

        let mut models = vec![
            ("judge".to_owned(), file.judge.as_ref()),
            ("simulator".to_owned(), file.simulator.as_ref()),
        ];
        let mut good = true;
        for (i, variant) in file.variants.iter().enumerate() {
            let at = |e: &str| format!("variants[{i}] ({}): {e}", variant.name);
            models.push((at("model"), variant.model.as_ref()));
            let named = variant.agent.as_deref();
            let file_name = named.unwrap_or(Path::new("agent.yaml"));
            let agent = match agent_file(self.dir, file_name) {
                Ok(agent) if agent.is_file() => self.check_agent(agent.clone(), agent).await,
                other => {
                    // `agent.yaml` is not named by the experiment, and is a problem of its own.
                    if named.is_some() {
                        let missing = format!("agent file {file_name:?}: no such file");
                        let message = other.err().map_or(missing, |e| e.message);
                        self.problems.push(path, at(&message));
                    }
                    AgentFile::default()
                }
            };
            good &= agent.good;

            if agent.own.as_ref().is_some_and(|o| o.model.is_none()) {
                if variant.model.is_some() {
                    let message = "model: the root agent has no model to replace";
                    self.problems.push(path, at(message));
                } else if i == 0 && file.judge.is_none() {
                    let message =
                        "judge: is required, because the first variant's root agent has no model";
                    self.problems.push(path, message);
                }
            }
            if let Some(change) = &variant.prompt {
                let of_root = agent.own.as_ref().map(|o| o.prompt.as_ref());
                let problem = match (change.name.as_ref(), of_root) {
                    (None, None) => None,
                    // The agent's own problem.
                    (None, Some(Some(name))) if !self.prompts.contains_key(name) => None,
                    (None, Some(None)) => Some(
                        "prompt.name: is required, because the root agent has no instruction_prompt"
                            .to_owned(),
                    ),
                    (Some(name), _) | (None, Some(Some(name))) => {
                        if agent.prompts.as_ref().is_some_and(|p| !p.contains(name)) {
                            Some(format!("the agent does not use prompt {name:?}"))
                        } else {
                            self.check_prompt(name, Some(change.version)).err()
                        }
                    }
                };
                if let Some(problem) = problem {
                    self.problems.push(path, at(&problem));
                }
            }
        }

        for (key, name) in &models {
            let unknown = name.and_then(|name| self.unknown_model(key, name));
            if let Some(problem) = unknown {
                self.problems.push(path, problem);
            }
        }
        if let Some(team) = team.filter(|_| good && self.problems.0.len() == before) {
            self.add(ExperimentPlan::load(self.dir, team, path).await)?;
        } else if let Some(catalog) = &self.team.models {
            // Loading also checks the prices of the agent's models.
            let named = models.iter().filter_map(|(_, name)| *name);
            for name in named.flat_map(|name| catalog.with_fallback(name)) {
                if catalog.entry(name).is_some_and(|e| e.price.is_none()) {
                    let problem = missing_price(&self.team.models_path, name);
                    self.problems.0.push(problem);
                }
            }
        }
        Ok(())
    }
}

/// An agent file without those it refers to.
#[derive(Clone, Default)]
struct Own {
    problems: Vec<String>,
    /// As written, relative to the file.
    refers_to: Vec<String>,
    model: Option<String>,
    prompt: Option<String>,
    /// Not a node that only a workflow can load.
    is_agent: bool,
}

impl Own {
    fn no_code(&mut self, key: &str, name: &str) {
        self.problems.push(format!(
            "{key}: {name:?} is not in the runner, which has no functions of its own"
        ));
    }
}

/// The files that an agent file refers to: its sub-agents, or the nodes of a workflow. As written,
/// relative to the file. No allowed tool refers to a file.
pub(crate) fn referred_files(file: &BaseAgentConfig) -> Vec<String> {
    match file.agent_class.as_str() {
        "Workflow" => edge_nodes(file.additional_properties.get("edges"))
            .into_iter()
            .filter_map(|node| match node {
                GoValue::String(s) if is_node_file(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        "FunctionNode" | "JoinNode" | "ToolNode" => Vec::new(),
        _ => {
            let paths = file.sub_agents.iter().map(|a| &a.config_path);
            paths.filter(|p| !p.is_empty()).cloned().collect()
        }
    }
}

/// Whether a workflow's node is a file and not a function, by gadk's rule.
fn is_node_file(node: &str) -> bool {
    node.ends_with(".yaml") || node.ends_with(".yml")
}

/// The nodes in `edges`: a list of lists of nodes and of maps from a route to a node.
fn edge_nodes(edges: Option<&GoValue>) -> Vec<&GoValue> {
    match edges {
        Some(GoValue::Seq(items)) => items.iter().flat_map(|v| edge_nodes(Some(v))).collect(),
        Some(GoValue::Map(routes)) => routes.iter().map(|(_, node)| node).collect(),
        Some(GoValue::MapAny(routes)) => routes.iter().map(|(_, node)| node).collect(),
        Some(node) => vec![node],
        None => Vec::new(),
    }
}

/// Accepts every `RemoteTool`.
fn any_tool() -> Result<ToolsetFactory, Error> {
    let file = parse_yaml("tools: {any: {type: mcp, endpoints: {live: 'http://any'}}}");
    let catalog = ToolCatalog::new(
        file.map_err(Error::Runtime)?,
        PathBuf::new(),
        Arc::new(MapEnv::default()),
    );
    let factory = Arc::new(catalog).factory(EndpointKind::Live, true, UsedTools::default());
    Ok(Arc::new(move |registry, ctx, _| {
        let args = GoMap::from([("endpoint".to_owned(), GoValue::String("any".to_owned()))]);
        factory(registry, ctx, Some(args))
    }))
}

/// Accepts every model and prompt. Holds the one model `any`, which stands for all.
struct AnyName(ModelCatalog);

impl ModelResolver for AnyName {
    fn resolve<'a>(
        &'a self,
        _model: &'a str,
        _agent_name: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn Llm>, ConfigError>> {
        Box::pin(async {
            let options = ModelOptions {
                max_output_tokens: 1,
                meter: None,
                stand_ins: true,
            };
            let model = self.0.build("any", &options).await;
            model.map_err(ConfigError::msg)
        })
    }
}

impl InstructionResolver for AnyName {
    fn resolve(&self, _prompt: &str) -> Result<InstructionProvider, ConfigError> {
        Ok(Arc::new(|_| Box::pin(async { Ok(String::new()) })))
    }
}
