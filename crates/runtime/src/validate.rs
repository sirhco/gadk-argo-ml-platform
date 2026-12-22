//! Checks agent folders without contacting a model or a tool.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use gadk_configurable::config::{BaseAgentConfig, unmarshal};
use gadk_configurable::{
    ConfigError, GoMap, GoValue, InstructionResolver, ModelResolver, Registry, ToolsetFactory,
};
use gadk_engine::llm::InstructionProvider;
use gadk_eval::EvalSet;
use gadk_model::Llm;
use gadk_platform::env::MapEnv;
use gadk_prompts::{FileStore, Label, PromptSnapshot, PromptStore as _, Selector};

use crate::agent::{AgentBundle, LoadOptions, Team, agent_file, config_problem};
use crate::config::{
    DeployFile, ExperimentFile, ModelsFile, PromptDoc, ToolsFile, dir_of, parse_yaml, read_yaml,
};
use crate::error::{Error, Problem, Problems};
use crate::experiment::ExperimentPlan;
use crate::models::{ModelCatalog, ModelOptions};
use crate::tools::{ALLOWED_TOOLS, EndpointKind, ToolCatalog};

/// Prompts must fit in one Kubernetes ConfigMap.
const MAX_PROMPT_BYTES: u64 = 900 * 1024;

/// Checks the team files and each agent folder, and reports every file with a problem. A file that
/// only fails because of another one is not reported: fix that one first.
pub async fn validate(models: &Path, tools: &Path, agents: &[PathBuf]) -> Result<(), Error> {
    // With absolute paths, a message that names a file can be told from one that does not.
    let absolute = |p: &Path| std::path::absolute(p).map_err(|e| Problem::new(p, e));
    let mut problems = Problems::default();
    let team = TeamNames::load(&absolute(models)?, &absolute(tools)?, &mut problems)?;
    for dir in agents {
        check_agent(&absolute(dir)?, &team, &mut problems).await?;
    }
    problems.into_result()
}

/// What is known of the team files. A file with a problem is `None`, and then every name that
/// should be in it is accepted.
struct TeamNames {
    team: Option<Team>,
    models: Option<Arc<ModelCatalog>>,
    tools: Option<Arc<ToolCatalog>>,
}

impl TeamNames {
    fn load(models: &Path, tools: &Path, problems: &mut Problems) -> Result<Self, Error> {
        // Nothing is contacted, so no variable is needed.
        let env = Arc::new(MapEnv::default());
        match Team::load(models, tools, env.clone()) {
            Ok(team) => Ok(Self {
                models: Some(team.models.clone()),
                tools: Some(team.tools.clone()),
                team: Some(team),
            }),
            Err(Error::Invalid(p)) => {
                problems.0.extend(p.0);
                let models = ModelsFile::load(models).ok();
                let dir = dir_of(tools).to_path_buf();
                let tools = ToolsFile::load(tools).ok();
                Ok(Self {
                    team: None,
                    models: models.map(|f| Arc::new(ModelCatalog::new(f, env.clone()))),
                    tools: tools.map(|f| Arc::new(ToolCatalog::new(f, dir, env))),
                })
            }
            Err(e) => Err(e),
        }
    }
}

async fn check_agent(dir: &Path, team: &TeamNames, problems: &mut Problems) -> Result<(), Error> {
    if !dir.is_dir() {
        problems.push(dir, "no such folder");
        return Ok(());
    }
    if !dir.join("agent.yaml").is_file() {
        problems.push(dir.join("agent.yaml"), "no such file");
    }
    problems.check(DeployFile::load(dir));
    check_prompts(dir, problems);
    for path in yaml_files(&dir.join("evals"), problems) {
        problems.check(EvalSet::load(&path).map_err(|e| Problem::new(&path, e)));
    }
    let mut experiments = Vec::new();
    for path in yaml_files(&dir.join("experiments"), problems) {
        if let Some(file) = problems.check(ExperimentFile::load(&path)) {
            experiments.push((path, file));
        }
    }
    check_agent_files(dir, team, problems).await?;
    // Now as the runner loads it, which also checks the agents together.
    if let Some(team) = &team.team {
        let options = LoadOptions {
            stand_ins: true,
            ..LoadOptions::new(EndpointKind::Live)
        };
        let loaded = AgentBundle::load(dir, team, &options).await;
        add_new(problems, loaded, &paths_with_problems(problems))?;
    }
    let bad = paths_with_problems(problems);
    for (path, file) in &experiments {
        check_experiment(dir, path, file, team, &bad, problems).await?;
    }
    Ok(())
}

/// Checks each agent file on its own, and then loads each one, which follows its references.
async fn check_agent_files(
    dir: &Path,
    team: &TeamNames,
    problems: &mut Problems,
) -> Result<(), Error> {
    let registry = checking_registry(dir, team, problems).await?;
    let mut failures = Vec::new();
    for path in agent_files(dir, problems) {
        let checked = registry.check_file(&path);
        let ok = problems.check(checked.map_err(|e| config_problem(&path, &e)));
        // A workflow loads its nodes; they are not agents.
        if ok.is_some()
            && !is_workflow_node(&path)
            && let Err(e) = registry.from_config(&path).await
        {
            failures.push((paths_of(&path), config_problem(&path, &e)));
        }
    }
    // A file also fails when one it refers to does. Keep only the failures at the origin.
    let mut bad = paths_with_problems(problems);
    loop {
        failures.retain(|(_, p)| !mentions(p, &bad));
        // In a cycle every file mentions another one; then the first stands for all.
        let origin = failures.iter().position(|(own, p)| {
            let mut others = failures.iter().filter(|(paths, _)| paths != own);
            !others.any(|(paths, _)| mentions(p, paths))
        });
        if failures.is_empty() {
            return Ok(());
        }
        let (paths, problem) = failures.remove(origin.unwrap_or(0));
        bad.extend(paths);
        problems.0.push(problem);
    }
}

fn is_workflow_node(path: &Path) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|data| unmarshal::<BaseAgentConfig>(&data).ok())
        .is_some_and(|c| ["FunctionNode", "JoinNode", "ToolNode"].contains(&c.agent_class.as_str()))
}

async fn check_experiment(
    dir: &Path,
    path: &Path,
    file: &ExperimentFile,
    team: &TeamNames,
    bad: &[String],
    problems: &mut Problems,
) -> Result<(), Error> {
    if let Some(models) = &team.models {
        let mut named = vec![
            ("judge".to_owned(), &file.judge),
            ("simulator".to_owned(), &file.simulator),
        ];
        if team.team.is_none() {
            let variants = file.variants.iter().enumerate();
            named.extend(variants.map(|(i, v)| (format!("variants[{i}].model"), &v.model)));
        }
        for (key, name) in named {
            if let Some(name) = name
                && models.entry(name).is_none()
            {
                problems.push(
                    path,
                    format!("{key}: unknown model {name:?} (not in models.yaml)"),
                );
            }
        }
    }
    let set = paths_of(&dir_of(path).join(&file.set));
    if let Some(team) = &team.team
        && !set.iter().any(|p| bad.contains(p))
    {
        add_new(problems, ExperimentPlan::load(dir, team, path).await, bad)?;
    }
    Ok(())
}

/// A file as spelled and with its links resolved. Messages have either.
fn paths_of(file: &Path) -> Vec<String> {
    let mut out = vec![file.display().to_string()];
    out.extend(file.canonicalize().map(|p| p.display().to_string()));
    out
}

fn paths_with_problems(problems: &Problems) -> Vec<String> {
    problems.0.iter().flat_map(|p| paths_of(&p.file)).collect()
}

fn mentions(problem: &Problem, paths: &[String]) -> bool {
    let text = problem.to_string();
    paths.iter().any(|p| text.contains(p))
}

/// Adds the problems that are new and do not come from a file in `bad`. Passes on any failure that
/// is not invalid input.
fn add_new<T>(
    problems: &mut Problems,
    result: Result<T, Error>,
    bad: &[String],
) -> Result<(), Error> {
    match result {
        Ok(_) => Ok(()),
        Err(Error::Invalid(p)) => {
            for problem in p.0 {
                if !problems.0.contains(&problem) && !mentions(&problem, bad) {
                    problems.0.push(problem);
                }
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// A registry that knows which names exist, and builds only stand-ins.
async fn checking_registry(
    dir: &Path,
    team: &TeamNames,
    problems: &mut Problems,
) -> Result<Registry, Error> {
    let folder = dir.join("prompts");
    let prompts = match FileStore::new(&folder).load_all().await {
        Ok(snapshot) => Some(snapshot),
        Err(e) => {
            let failed = Err::<(), _>(Problem::new(&folder, e).into());
            add_new(problems, failed, &paths_with_problems(problems))?;
            None
        }
    };
    let any_model = parse_yaml("models: {any: {provider: fake, model: any}}");
    let names = Arc::new(Names {
        dir: dir.to_path_buf(),
        models: team.models.clone(),
        any_model: ModelCatalog::new(
            any_model.map_err(Error::Runtime)?,
            Arc::new(MapEnv::default()),
        ),
        prompts,
    });
    let registry = Registry::builder()
        .model_resolver(names.clone())
        .instruction_resolver(names)
        .allowed_tools(ALLOWED_TOOLS)
        .strict(true)
        .build();
    let tools = match &team.tools {
        Some(tools) => tools.factory(EndpointKind::Live, true),
        None => any_tool()?,
    };
    registry
        .register_toolset_factory("RemoteTool", tools)
        .map_err(Error::runtime)?;
    Ok(registry)
}

/// Accepts every `RemoteTool`.
fn any_tool() -> Result<ToolsetFactory, Error> {
    let file = parse_yaml("tools: {any: {type: mcp, endpoints: {live: 'http://any'}}}");
    let catalog = ToolCatalog::new(
        file.map_err(Error::Runtime)?,
        PathBuf::new(),
        Arc::new(MapEnv::default()),
    );
    let factory = Arc::new(catalog).factory(EndpointKind::Live, true);
    Ok(Arc::new(move |registry, ctx, _| {
        let args = GoMap::from([("endpoint".to_owned(), GoValue::String("any".to_owned()))]);
        factory(registry, ctx, Some(args))
    }))
}

struct Names {
    dir: PathBuf,
    models: Option<Arc<ModelCatalog>>,
    /// Has the one model `any`, which stands for every model when `models` is `None`.
    any_model: ModelCatalog,
    /// `None` when a prompt file cannot be read.
    prompts: Option<PromptSnapshot>,
}

impl ModelResolver for Names {
    fn resolve<'a>(
        &'a self,
        model: &'a str,
        _agent_name: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn Llm>, ConfigError>> {
        Box::pin(async move {
            let options = ModelOptions {
                max_output_tokens: 1,
                meter: None,
                stand_ins: true,
            };
            let (catalog, name) = match &self.models {
                Some(models) => (models.as_ref(), model),
                None => (&self.any_model, "any"),
            };
            let model = catalog.build(name, &options).await;
            model.map_err(|e| ConfigError::msg(format!("model: {e}")))
        })
    }
}

impl InstructionResolver for Names {
    fn resolve(&self, prompt: &str) -> Result<InstructionProvider, ConfigError> {
        let found = match &self.prompts {
            Some(prompts) => prompts
                .resolve(prompt, &Selector::Label(Label::production()))
                .map(|_| ())
                .map_err(|e| e.to_string()),
            None => agent_file(&self.dir, Path::new(&format!("prompts/{prompt}.yaml")))
                .ok()
                .filter(|path| path.is_file())
                .map(|_| ())
                .ok_or_else(|| format!("not found: {prompt}")),
        };
        found.map_err(|e| ConfigError::msg(format!("instruction_prompt: {e}")))?;
        Ok(Arc::new(|_| Box::pin(async { Ok(String::new()) })))
    }
}

fn check_prompts(dir: &Path, problems: &mut Problems) {
    let mut total = 0;
    for path in yaml_files(&dir.join("prompts"), problems) {
        total += std::fs::metadata(&path).map_or(0, |m| m.len());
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
}

/// What is directly in `dir`, sorted. A Kubernetes ConfigMap volume holds its files again under
/// `..data` and `..<timestamp>`, which are left out.
fn entries(dir: &Path, problems: &mut Problems) -> Vec<PathBuf> {
    let read = std::fs::read_dir(dir).and_then(|entries| {
        entries
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()
    });
    let found = problems.check(read.map_err(|e| Problem::new(dir, e)));
    let mut out = found.unwrap_or_default();
    out.retain(|p| {
        p.file_name()
            .is_some_and(|n| !n.as_encoded_bytes().starts_with(b".."))
    });
    out.sort();
    out
}

fn is_yaml_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "yaml") && path.is_file()
}

/// The YAML files directly in `dir`; none when there is no such folder.
fn yaml_files(dir: &Path, problems: &mut Problems) -> Vec<PathBuf> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut out = entries(dir, problems);
    out.retain(|p| is_yaml_file(p));
    out
}

/// The agent files: every YAML file but `deploy.yaml` and those in the other known folders.
fn agent_files(dir: &Path, problems: &mut Problems) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for path in entries(dir, problems) {
        let known = ["prompts", "evals", "experiments"];
        if path.is_dir() {
            if !known.iter().any(|k| path.ends_with(k)) {
                out.extend(agent_files(&path, problems));
            }
        } else if is_yaml_file(&path) && !path.ends_with("deploy.yaml") {
            out.push(path);
        }
    }
    out
}
