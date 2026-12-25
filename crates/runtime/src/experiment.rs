//! Compares variants of an agent on an eval set.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use futures::{StreamExt as _, TryStreamExt as _, stream};
use gadk_agent::Agent;
use gadk_configurable::config::unmarshal;
use gadk_engine::runner::PluginConfig;
use gadk_eval::{
    CaseRun, EvalCase, EvalReport, EvalSet, Evaluator, MeasuredReport, RunMetrics, RunTranscript,
    Variant, VariantReport,
};
use gadk_eval_monitor::ExperimentReport;
use gadk_guard::ModelPrice;
use gadk_platform::env::ProcessEnv;
use gadk_platform::{go_path_clean, safe_subpath};
use gadk_prompts::Selector;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agent::{AgentBundle, LoadOptions, RootHeader, Team, agent_file};
use crate::config::{ExperimentFile, Limits, ToolsFile, VariantEntry, dir_of};
use crate::cost::{CostMeter, INTERRUPTED};
use crate::error::{Error, Problem, Problems};
use crate::inputs::{HIDDEN, Inputs, folder_files, is_hidden, real_paths};
use crate::limits;
use crate::models::ModelOptions;
use crate::output::Output;
use crate::tools::EndpointKind;
use crate::validate::referred_files;

/// How many conversations run at the same time.
const CONCURRENCY: usize = 4;

/// A checked experiment, ready to run.
pub struct ExperimentPlan {
    path: PathBuf,
    name: String,
    agent_dir: PathBuf,
    file: ExperimentFile,
    set: EvalSet,
    judge: String,
    simulator: String,
    prices: BTreeMap<String, ModelPrice>,
    /// Every `tools.yaml` name that a variant uses.
    tools: BTreeSet<String>,
    variants: Vec<LoadOptions>,
    /// The files read by now, for the hash.
    inputs: Inputs,
}

/// Written beside each stored report, so a result can be traced to its inputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub report: String,
    pub experiment: String,
    pub agent: String,
    /// SHA-256 of the agent folder, the experiment, its eval set, `models.yaml`, `tools.yaml` and
    /// the OpenAPI specs.
    pub inputs_sha256: String,
    /// The copy of the inputs in the bucket's `inputs/`; `null` for a folder.
    pub inputs: Option<String>,
    pub git_commit: Option<String>,
    pub git_dirty: Option<bool>,
    pub runner_version: String,
    pub total_cost_usd: f64,
    /// How many calls ended without a known cost. The total has the most each can have cost.
    pub estimated_calls: u64,
    pub cost_cap_reached: bool,
    /// Whether an interruption kept runs from starting or finishing. They are errors in the report.
    pub interrupted: bool,
    /// By `models.yaml` name, fallbacks included, like `simulator` and each variant's `models`.
    pub judge: BTreeMap<String, ModelRecord>,
    pub simulator: BTreeMap<String, ModelRecord>,
    pub variants: Vec<VariantRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariantRecord {
    pub name: String,
    pub agent_file: PathBuf,
    pub prompts: BTreeMap<String, u32>,
    /// By `models.yaml` name, fallbacks included.
    pub models: BTreeMap<String, ModelRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRecord {
    pub provider: String,
    pub model: String,
}

pub struct Outcome {
    pub report: ExperimentReport,
    pub record: RunRecord,
    /// What the record lacks and why, for people.
    pub warnings: Vec<String>,
}

/// The state of the checkout the files came from; `None` where Git cannot say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitState {
    pub commit: Option<String>,
    /// Whether there were uncommitted changes.
    pub dirty: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// How long runs in progress, or storing the inputs before them, may go on after `stop`.
    pub grace: Duration,
    /// Default: what Git says about the agent folder.
    pub git: Option<GitState>,
}

impl ExperimentPlan {
    /// Loads and checks the experiment at `path`, contacting nothing.
    pub async fn load(agent_dir: &Path, team: &Team, path: &Path) -> Result<Self, Error> {
        // As in `validate`. gadk would make it absolute with `PWD`, where a `..` can lead elsewhere.
        let agent_dir = &std::path::absolute(agent_dir).map_err(|e| Problem::new(agent_dir, e))?;
        let mut inputs = Inputs::default();
        inputs.add("experiment", path)?;
        inputs.add("models.yaml", &team.models_path)?;
        inputs.add("tools.yaml", &team.tools_path)?;
        let file = ExperimentFile::load(path)?;
        let name = experiment_name(path)?;
        if is_hidden(&file.set) {
            return Err(Problem::new(path, format!("set: {HIDDEN}")).into());
        }
        let tools = ToolsFile::load(&team.tools_path).map_err(Error::Invalid)?;
        for (tool, entry) in &tools.tools {
            if entry.spec.as_deref().is_some_and(is_hidden) {
                let message = format!("tools.{tool}.spec: {HIDDEN}");
                return Err(Problem::new(&team.tools_path, message).into());
            }
        }
        let set_path = dir_of(path).join(&file.set);
        let set = EvalSet::load(&set_path)
            .map_err(|e| Problem::new(path, format!("set: {}: {e}", file.set.display())))?;
        inputs.add("set", &set_path)?;

        // The output is not known yet; `inputs` checks again without it.
        let visible = folder_files("agent", agent_dir, &[])?;
        let visible = real_paths(visible.iter().map(|(_, path)| path));
        let mut problems = Problems::default();
        let mut variants = Vec::new();
        let mut used = BTreeSet::new();
        let mut tools_used = BTreeSet::new();
        for (i, entry) in file.variants.iter().enumerate() {
            let at = |e: &dyn std::fmt::Display| format!("variants[{i}] ({}): {e}", entry.name);
            let options = match variant_options(agent_dir, entry) {
                Ok(o) => o,
                Err(e) => {
                    problems.push(path, at(&e));
                    continue;
                }
            };
            match AgentBundle::load(agent_dir, team, &options).await {
                Ok(b) => {
                    if let Err(e) = check_agent_files(agent_dir, &options.file, &visible) {
                        problems.push(path, at(&e));
                    }
                    used.extend(b.models);
                    tools_used.extend(b.tools);
                    variants.push(options);
                }
                Err(Error::Invalid(p)) => {
                    for problem in p.0 {
                        problems.push(path, at(&problem));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        problems.into_result()?;

        let first = &file.variants[0];
        let judge = match &file.judge {
            Some(j) => j.clone(),
            None => {
                let root = RootHeader::load(&agent_file(agent_dir, &variants[0].file)?)?;
                first.model.clone().or(root.model).ok_or_else(|| {
                    Problem::new(
                        path,
                        "judge: is required, because the first variant's root agent has no model",
                    )
                })?
            }
        };
        let simulator = file.simulator.clone().unwrap_or_else(|| judge.clone());

        let mut prices = BTreeMap::new();
        let mut problems = Problems::default();
        for (key, model) in [("judge", &judge), ("simulator", &simulator)] {
            if team.models.entry(model).is_none() {
                problems.push(
                    path,
                    format!("{key}: unknown model {model:?} (not in models.yaml)"),
                );
            }
            used.insert(model.clone());
        }
        for name in used.iter().flat_map(|m| team.models.with_fallback(m)) {
            match team.models.entry(name).map(|e| e.price) {
                Some(Some(p)) => {
                    prices.insert(name.to_owned(), ModelPrice::new(p.input, p.output));
                }
                Some(None) => problems.0.push(missing_price(&team.models_path, name)),
                None => {}
            }
        }
        problems.into_result()?;
        Ok(Self {
            path: path.to_path_buf(),
            name,
            agent_dir: agent_dir.to_path_buf(),
            file,
            set,
            judge,
            simulator,
            prices,
            tools: tools_used,
            variants,
            inputs,
        })
    }

    /// How many conversations it will run.
    pub fn runs(&self) -> usize {
        self.set.cases.len() * self.variants.len() * self.file.runs as usize
    }

    pub fn max_cost_usd(&self) -> f64 {
        self.file.max_cost_usd
    }

    /// The environment variables with the keys that the experiment's models and tools need.
    pub fn env_names(&self, team: &Team) -> BTreeSet<String> {
        team.env_names(self.prices.keys(), &self.tools)
    }

    /// Runs every variant and stores the report and its run record in the folder or bucket `out`.
    pub async fn run(&self, team: &Team, out: &Path) -> Result<Outcome, Error> {
        let output = Output::open(out, &ProcessEnv)?;
        let never = CancellationToken::new();
        self.run_until(team, &output, &never, &RunOptions::default())
            .await
    }

    /// Like [`run`](Self::run), until `stop` is cancelled. From then on no run and no model call
    /// starts, because each checks `stop` before it does, also when that was during the setup. Runs
    /// in progress get `options.grace` to finish what they are doing and are then given up.
    /// Everything that finished is stored. Storing the inputs gets `options.grace` too; when that is
    /// not enough, the experiment fails.
    pub async fn run_until(
        &self,
        team: &Team,
        output: &Output,
        stop: &CancellationToken,
        options: &RunOptions,
    ) -> Result<Outcome, Error> {
        let meter = Arc::new(CostMeter::new(
            self.file.max_cost_usd,
            self.prices.clone(),
            stop.clone(),
        ));
        let (git, warnings) = match &options.git {
            Some(git) => (git.clone(), Vec::new()),
            None => git_state("git", &self.agent_dir),
        };
        let inputs = self.inputs(team, output.written())?;

        // Every variant has these limits: they are the folder's.
        let mut limits = Limits::default();
        let mut agents: BTreeMap<&str, Arc<dyn Agent>> = BTreeMap::new();
        let mut variants = Vec::new();
        let mut records = Vec::new();
        for (options, entry) in self.variants.iter().zip(&self.file.variants) {
            let options = LoadOptions {
                stand_ins: false,
                meter: Some(meter.clone()),
                ..options.clone()
            };
            let bundle = AgentBundle::load(&self.agent_dir, team, &options).await?;
            limits = bundle.limits;
            records.push(VariantRecord {
                name: entry.name.clone(),
                agent_file: options.file,
                models: model_records(team, bundle.models.iter().map(String::as_str)),
                prompts: bundle.prompts,
            });
            agents.insert(&entry.name, bundle.agent);
            let mut v = match &entry.prompt {
                Some(p) => Variant::prompt(&entry.name, Selector::Version(p.version)),
                None => Variant::new(&entry.name),
            };
            if let Some(m) = &entry.model {
                v = v.with_model(m);
            }
            variants.push(v);
        }

        let model_options = ModelOptions {
            max_output_tokens: limits.max_output_tokens_per_call,
            meter: Some(meter.clone()),
            stand_ins: false,
        };
        let build = async |role: &str, name: &str| {
            let model = team.models.build(name, &model_options).await;
            model.map_err(|e| Problem::new(&self.path, format!("{role}: {e}")))
        };
        let judge = build("judge", &self.judge).await?;
        let simulator = build("simulator", &self.simulator).await?;
        // Before the first model call: this also shows that the bucket can be written.
        let interrupted = async {
            stop.cancelled().await;
            tokio::time::sleep(options.grace).await;
        };
        let stored_inputs = output.put_inputs(&self.name, &inputs, interrupted).await?;
        let turns = self.set.cases.iter().map(|c| match &c.simulation {
            Some(s) => s.max_turns,
            None => u32::try_from(c.turns.len()).unwrap_or(u32::MAX),
        });
        let agent = agents[self.file.variants[0].name.as_str()]
            .name()
            .to_owned();
        let evaluator = Evaluator::new(judge)
            .user_simulator(simulator)
            .run_timeout(
                limits
                    .run_timeout()
                    .saturating_mul(turns.max().unwrap_or(1)),
            )
            .plugin_config(PluginConfig {
                plugins: vec![limits::plugin(&limits, false, None)],
                ..Default::default()
            });
        let jobs = Jobs {
            evaluator,
            variants: &variants,
            agents: self
                .file
                .variants
                .iter()
                .filter_map(|v| agents.get(v.name.as_str()).cloned())
                .collect(),
            stop,
            give_up: CancellationToken::new(),
        };
        let interruption = async {
            stop.cancelled().await;
            tokio::time::sleep(options.grace).await;
            jobs.give_up.cancel();
            std::future::pending::<Infallible>().await
        };
        let (report, all_ran) = tokio::select! {
            done = jobs.run_all(&self.set, self.file.runs) => done?,
            never = interruption => match never {},
        };
        let mut report = ExperimentReport::new(&self.name, Timestamp::now(), &variants, report);
        meter.close();

        let mut record = RunRecord {
            report: String::new(),
            experiment: self.name.clone(),
            agent,
            inputs_sha256: inputs.sha256(),
            inputs: stored_inputs,
            git_commit: git.commit,
            git_dirty: git.dirty,
            runner_version: env!("CARGO_PKG_VERSION").to_owned(),
            total_cost_usd: meter.total_usd(),
            estimated_calls: meter.estimated_calls(),
            cost_cap_reached: meter.reached(),
            interrupted: !all_ran || meter.cut_short(),
            judge: model_records(team, [self.judge.as_str()]),
            simulator: model_records(team, [self.simulator.as_str()]),
            variants: records,
        };
        output.put(&mut report, &mut record).await?;
        Ok(Outcome {
            report,
            record,
            warnings,
        })
    }

    /// Every file the experiment depends on, without the folders in `written`. The experiment, its
    /// set and the team files are as they were when the plan was loaded. An agent file that a variant
    /// uses and that is not among them is an error.
    pub fn inputs(&self, team: &Team, written: &[PathBuf]) -> Result<Inputs, Error> {
        let mut inputs = self.inputs.clone();
        inputs.add_folder("agent", &self.agent_dir, written)?;
        let real = real_paths(inputs.files().map(|f| &f.path));
        for variant in &self.variants {
            check_agent_files(&self.agent_dir, &variant.file, &real)?;
        }
        let tools = ToolsFile::load(&team.tools_path).map_err(Error::Invalid)?;
        for spec in tools.tools.values().filter_map(|t| t.spec.as_ref()) {
            let name = spec
                .to_str()
                .ok_or_else(|| Problem::new(&team.tools_path, "spec: must be UTF-8"))?;
            inputs.add(
                format!("tools/{name}"),
                &dir_of(&team.tools_path).join(spec),
            )?;
        }
        Ok(inputs)
    }

    /// [`moved_agent_files`] of every variant.
    pub fn moved_agent_files(&self) -> Result<BTreeMap<PathBuf, PathBuf>, Error> {
        moved_agent_files(&self.agent_dir, self.variants.iter().map(|v| &v.file))
    }
}

/// Those of the agent files `files`, and of the files they refer to, that are not where their name
/// says, by that place, with where they really are: a link leads there, or the disk ignores case. In
/// a copy without links, such a name, or what the file refers to, can be another file. The files must
/// have been loaded once.
pub fn moved_agent_files<'a>(
    agent_dir: &Path,
    files: impl IntoIterator<Item = &'a PathBuf>,
) -> Result<BTreeMap<PathBuf, PathBuf>, Error> {
    // The agent folder itself may be a link.
    let dir = agent_dir.canonicalize();
    let dir = dir.map_err(|e| Problem::new(agent_dir, e))?;
    let mut moved = BTreeMap::new();
    for file in files {
        for file in agent_files(&dir, file)? {
            if file.place != file.real {
                let place = file.place.strip_prefix(&dir).unwrap_or(&file.place);
                moved.insert(agent_dir.join(place), file.real);
            }
        }
    }
    Ok(moved)
}

/// The conversations of an experiment. gadk's evaluator runs each one by itself, so that the
/// finished ones can be kept when the others are given up.
struct Jobs<'a> {
    evaluator: Evaluator,
    variants: &'a [Variant],
    /// One for each variant.
    agents: Vec<Arc<dyn Agent>>,
    /// Start no more.
    stop: &'a CancellationToken,
    /// Drop those in progress.
    give_up: CancellationToken,
}

impl Jobs<'_> {
    /// Runs every case of `set` `runs` times for each variant. Also returns whether all of them
    /// could run to their end.
    async fn run_all(&self, set: &EvalSet, runs: u32) -> Result<(MeasuredReport, bool), Error> {
        let mut jobs = Vec::new();
        for (variant, agent) in self.variants.iter().zip(&self.agents) {
            for case in &set.cases {
                jobs.extend((1..=runs).map(|run| self.run_one(set, variant, agent, case, run)));
            }
        }
        let numbered = jobs
            .into_iter()
            .enumerate()
            .map(|(i, job)| async move { Ok::<_, Error>((i, job.await?)) });
        let done: BTreeMap<_, _> = stream::iter(numbered)
            .buffer_unordered(CONCURRENCY)
            .try_collect()
            .await?;
        let mut done = done.into_values();
        let mut all_ran = true;
        let mut report = EvalReport {
            set: set.name.clone(),
            variants: Vec::new(),
        };
        let mut metrics = Vec::new();
        for variant in self.variants {
            let mut of_variant = (Vec::new(), Vec::new());
            for (run, measured) in done.by_ref().take(set.cases.len() * runs as usize) {
                all_ran &= measured.is_some();
                of_variant.0.push(run);
                of_variant.1.push(measured.unwrap_or_default());
            }
            report.variants.push(VariantReport {
                name: variant.name().to_owned(),
                runs: of_variant.0,
            });
            metrics.push(of_variant.1);
        }
        Ok((MeasuredReport::new(report, metrics), all_ran))
    }

    /// Runs `case` once. Without metrics, it was interrupted.
    async fn run_one(
        &self,
        set: &EvalSet,
        variant: &Variant,
        agent: &Arc<dyn Agent>,
        case: &EvalCase,
        run: u32,
    ) -> Result<(CaseRun, Option<RunMetrics>), Error> {
        let interrupted = CaseRun {
            case: case.id.clone(),
            run,
            transcript: RunTranscript {
                error: Some(INTERRUPTED.to_owned()),
                ..Default::default()
            },
            scores: Vec::new(),
        };
        if self.stop.is_cancelled() {
            return Ok((interrupted, None));
        }
        let only = EvalSet {
            cases: vec![case.clone()],
            ..set.clone()
        };
        let variants = std::slice::from_ref(variant);
        let build = |_: &Variant| Ok::<_, Infallible>(agent.clone());
        let measured = tokio::select! {
            done = self.evaluator.run_measured(&only, variants, build) => done,
            () = self.give_up.cancelled() => return Ok((interrupted, None)),
        }
        .map_err(Error::runtime)?;
        let done = measured.report.variants.into_iter().flat_map(|v| v.runs);
        let metrics = measured.metrics.into_iter().flatten();
        let (done, metrics) = done
            .zip(metrics)
            .next()
            .ok_or_else(|| Error::Runtime(format!("case {:?} was not run", case.id)))?;
        Ok((CaseRun { run, ..done }, Some(metrics)))
    }
}

/// The experiment's name, which is its file's.
pub(crate) fn experiment_name(path: &Path) -> Result<String, Problem> {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    if !(1..=64).contains(&name.len()) || !name.bytes().all(ok) {
        return Err(Problem::new(
            path,
            "the file name must match [A-Za-z0-9_-]{1,64}",
        ));
    }
    Ok(name.to_owned())
}

pub(crate) fn missing_price(models: &Path, name: &str) -> Problem {
    let message = format!("models.{name}.price: is required, because an experiment uses the model");
    Problem::new(models, message)
}

fn variant_options(agent_dir: &Path, v: &VariantEntry) -> Result<LoadOptions, Problem> {
    let mut options = LoadOptions::new(EndpointKind::Test);
    options.stand_ins = true;
    options.pin_prompts = true;
    if let Some(file) = &v.agent {
        if is_hidden(file) {
            return Err(Problem::new(
                agent_dir,
                format!("agent file {file:?}: {HIDDEN}"),
            ));
        }
        options.file.clone_from(file);
    }
    options.root_model.clone_from(&v.model);
    if let Some(p) = &v.prompt {
        let path = agent_file(agent_dir, &options.file)?;
        let name = match &p.name {
            Some(n) => n.clone(),
            None => RootHeader::load(&path)?.instruction_prompt.ok_or_else(|| {
                Problem::new(
                    &path,
                    "prompt.name: is required, because the root agent has no instruction_prompt",
                )
            })?,
        };
        options.prompt = Some((name, p.version));
    }
    Ok(options)
}

/// An agent file that a variant loads, by one of its names.
struct NamedFile {
    /// The file or folder that names it.
    by: PathBuf,
    /// As it is written there.
    name: PathBuf,
    /// Where the name leads when no link is followed after `by`.
    place: PathBuf,
    /// Where it really is.
    real: PathBuf,
}

/// The agent file `file` and all it refers to, each by every name it is given. gadk has loaded the
/// files, so they can be read.
fn agent_files(agent_dir: &Path, file: &Path) -> Result<Vec<NamedFile>, Problem> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    let root = agent_file(agent_dir, file)?;
    let clean = |path: PathBuf| PathBuf::from(go_path_clean(&path.to_string_lossy()));
    // gadk drops `x/..` from the path of the root file without following a link `x`.
    let root = clean(root);
    // Each with the file or folder that names it, its place, and the path gadk opens.
    let mut open = vec![(
        agent_dir.to_path_buf(),
        file.to_path_buf(),
        root.clone(),
        root,
    )];
    while let Some((by, name, place, path)) = open.pop() {
        let real = path.canonicalize().map_err(|e| Problem::new(&path, e))?;
        if seen.insert(real.clone()) {
            let data = std::fs::read(&path).map_err(|e| Problem::new(&path, e))?;
            let config = unmarshal(&data).map_err(|e| Problem::new(&path, e))?;
            for file in referred_files(&config) {
                let dir = dir_of(&path);
                let (target, _) = safe_subpath(dir, &file).map_err(|e| Problem::new(&path, e))?;
                let place = clean(dir.join(&file));
                open.push((path.clone(), file.into(), place, target));
            }
        }
        found.push(NamedFile {
            by,
            name,
            place,
            real,
        });
    }
    Ok(found)
}

/// Checks that the agent file `file` and all it refers to are among `inputs`, which has real paths.
/// The written name is not enough: a reference is relative to where a link leads.
fn check_agent_files(
    agent_dir: &Path,
    file: &Path,
    inputs: &BTreeSet<PathBuf>,
) -> Result<(), Problem> {
    for NamedFile { by, name, real, .. } in agent_files(agent_dir, file)? {
        let refuse = |why| Problem::new(&by, format!("agent file {name:?}: {why}"));
        if is_hidden(&name) {
            return Err(refuse(HIDDEN));
        }
        if !inputs.contains(&real) {
            return Err(refuse(NOT_AN_INPUT));
        }
    }
    Ok(())
}

const NOT_AN_INPUT: &str = "is not among the files of the experiment: it needs a name in the agent \
     folder that is not hidden, outside the output";

fn model_records<'a>(
    team: &'a Team,
    used: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, ModelRecord> {
    used.into_iter()
        .flat_map(|m| team.models.with_fallback(m))
        .filter_map(|name| {
            let e = team.models.entry(name)?;
            let record = ModelRecord {
                provider: e.provider.as_str().to_owned(),
                model: e.model.clone(),
            };
            Some((name.to_owned(), record))
        })
        .collect()
}

/// The state of the checkout that `dir` is in, and why Git could not say. Outside a
/// checkout there is no commit and nothing to warn about.
pub fn git_state(program: &str, dir: &Path) -> (GitState, Vec<String>) {
    let git = |args: &[&str]| {
        let out = Command::new(program)
            .env("LC_ALL", "C")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
        }
        let error = String::from_utf8_lossy(&out.stderr);
        Err(error.lines().next().unwrap_or("git failed").to_owned())
    };
    let commit = git(&["rev-parse", "HEAD"]);
    let dirty = git(&["status", "--porcelain"]).map(|s| !s.is_empty());
    let error = commit.as_ref().err().or(dirty.as_ref().err());
    let warnings = error
        .filter(|e| !e.contains("not a git repository (or any"))
        .map(|e| format!("the Git state is not recorded in full: {e}"));
    let state = GitState {
        commit: commit.ok(),
        dirty: dirty.ok(),
    };
    (state, warnings.into_iter().collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_git_is_a_warning() {
        let (state, warnings) = git_state("no-such-git", Path::new("."));
        assert_eq!((state.commit, state.dirty), (None, None));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }
}
