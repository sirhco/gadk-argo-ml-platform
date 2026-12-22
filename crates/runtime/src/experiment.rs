//! Compares variants of an agent on an eval set.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use gadk_agent::Agent;
use gadk_engine::runner::PluginConfig;
use gadk_eval::{EvalSet, Evaluator, Variant};
use gadk_eval_monitor::{ExperimentReport, ReportStore, run_experiment};
use gadk_guard::ModelPrice;
use gadk_prompts::Selector;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::agent::{AgentBundle, LoadOptions, RootHeader, Team, agent_file};
use crate::config::{DeployFile, ExperimentFile, Limits, VariantEntry, dir_of};
use crate::cost::CostMeter;
use crate::error::{Error, Problem, Problems};
use crate::limits;
use crate::metrics::Metrics;
use crate::models::ModelOptions;
use crate::telemetry::hex;
use crate::tools::EndpointKind;

/// A checked experiment, ready to run.
pub struct ExperimentPlan {
    name: String,
    agent: String,
    agent_dir: PathBuf,
    file: ExperimentFile,
    set: EvalSet,
    judge: String,
    simulator: String,
    limits: Limits,
    prices: BTreeMap<String, ModelPrice>,
    variants: Vec<(LoadOptions, VariantRecord)>,
}

/// Written beside each stored report, so a result can be traced to its inputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub report: String,
    pub experiment: String,
    pub agent: String,
    /// SHA-256 of the agent folder, `models.yaml`, `tools.yaml` and the OpenAPI specs.
    pub inputs_sha256: String,
    pub git_commit: Option<String>,
    pub git_dirty: Option<bool>,
    pub runner_version: String,
    pub total_cost_usd: f64,
    pub cost_cap_reached: bool,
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
}

impl ExperimentPlan {
    /// Loads and checks the experiment at `path`, contacting nothing.
    pub async fn load(agent_dir: &Path, team: &Team, path: &Path) -> Result<Self, Error> {
        let file = ExperimentFile::load(path)?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        if !(1..=64).contains(&name.len()) || !name.bytes().all(ok) {
            return Err(Problem::new(path, "the file name must match [A-Za-z0-9_-]{1,64}").into());
        }
        let set_path = dir_of(path).join(&file.set);
        let set = EvalSet::load(&set_path)
            .map_err(|e| Problem::new(path, format!("set: {}: {e}", file.set.display())))?;

        let mut problems = Problems::default();
        let mut variants = Vec::new();
        let mut used = BTreeSet::new();
        let mut agent = String::new();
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
                    used.extend(b.models.iter().cloned());
                    if i == 0 {
                        agent = b.agent.name().to_owned();
                    }
                    let record = VariantRecord {
                        name: entry.name.clone(),
                        agent_file: options.file.clone(),
                        models: model_records(team, &b.models),
                        prompts: b.prompts,
                    };
                    variants.push((options, record));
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
                let root = RootHeader::load(&agent_file(agent_dir, &variants[0].0.file)?)?;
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
                Some(None) => problems.push(
                    &team.models_path,
                    format!(
                        "models.{name}.price: is required, because an experiment uses the model"
                    ),
                ),
                None => {}
            }
        }
        problems.into_result()?;
        Ok(Self {
            name,
            agent,
            agent_dir: agent_dir.to_path_buf(),
            limits: DeployFile::load(agent_dir)?.limits,
            file,
            set,
            judge,
            simulator,
            prices,
            variants,
        })
    }

    /// How many conversations it will run.
    pub fn runs(&self) -> usize {
        self.set.cases.len() * self.variants.len() * self.file.runs as usize
    }

    pub fn max_cost_usd(&self) -> f64 {
        self.file.max_cost_usd
    }

    /// Runs every variant and stores the report and its run record in `out`.
    pub async fn run(&self, team: &Team, out: &Path) -> Result<Outcome, Error> {
        std::fs::create_dir_all(out).map_err(|e| Error::runtime(Problem::new(out, e)))?;
        let store = ReportStore::open(&out.to_string_lossy()).map_err(Error::runtime)?;
        let meter = Arc::new(CostMeter::new(self.file.max_cost_usd, self.prices.clone()));
        let (commit, dirty) = git_state(&self.agent_dir);
        let inputs_sha256 = hash_inputs(&self.agent_dir, team)?;

        let mut agents: BTreeMap<&str, Arc<dyn Agent>> = BTreeMap::new();
        let mut variants = Vec::new();
        for ((options, _), entry) in self.variants.iter().zip(&self.file.variants) {
            let options = LoadOptions {
                stand_ins: false,
                meter: Some(meter.clone()),
                ..options.clone()
            };
            let bundle = AgentBundle::load(&self.agent_dir, team, &options).await?;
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
            max_output_tokens: self.limits.max_output_tokens_per_call,
            meter: Some(meter.clone()),
            stand_ins: false,
        };
        let build = |name| team.models.build(name, &model_options);
        let judge = build(&self.judge).await.map_err(Error::Runtime)?;
        let simulator = build(&self.simulator).await.map_err(Error::Runtime)?;
        let turns = self.set.cases.iter().map(|c| match &c.simulation {
            Some(s) => s.max_turns,
            None => u32::try_from(c.turns.len()).unwrap_or(u32::MAX),
        });
        let evaluator = Evaluator::new(judge)
            .user_simulator(simulator)
            .runs_per_case(self.file.runs)
            .run_timeout(
                self.limits
                    .run_timeout()
                    .saturating_mul(turns.max().unwrap_or(1)),
            )
            .plugin_config(PluginConfig {
                plugins: vec![limits::plugin(
                    &self.limits,
                    false,
                    Metrics::new(&self.agent),
                )],
                ..Default::default()
            });
        let report = run_experiment(&self.name, &evaluator, &self.set, &variants, |v| {
            agents
                .get(v.name())
                .cloned()
                .ok_or_else(|| format!("no variant {:?}", v.name()))
        })
        .await
        .map_err(Error::runtime)?;

        let stored = store
            .put_experiment(&report)
            .await
            .map_err(Error::runtime)?;
        let record = RunRecord {
            report: stored.clone(),
            experiment: self.name.clone(),
            agent: self.agent.clone(),
            inputs_sha256,
            git_commit: commit,
            git_dirty: dirty,
            runner_version: env!("CARGO_PKG_VERSION").to_owned(),
            total_cost_usd: meter.total_usd(),
            cost_cap_reached: meter.reached(),
            variants: self.variants.iter().map(|(_, r)| r.clone()).collect(),
        };
        let runs = out.join("runs");
        std::fs::create_dir_all(&runs).map_err(Error::runtime)?;
        let text = serde_json::to_string_pretty(&record).map_err(Error::runtime)?;
        std::fs::write(runs.join(&stored), text).map_err(Error::runtime)?;
        Ok(Outcome { report, record })
    }
}

fn variant_options(agent_dir: &Path, v: &VariantEntry) -> Result<LoadOptions, Problem> {
    let mut options = LoadOptions::new(EndpointKind::Test);
    options.stand_ins = true;
    if let Some(file) = &v.agent {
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

fn model_records(team: &Team, used: &BTreeSet<String>) -> BTreeMap<String, ModelRecord> {
    used.iter()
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

/// The commit and whether there are uncommitted changes; `None` outside a Git checkout.
fn git_state(dir: &Path) -> (Option<String>, Option<bool>) {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    (
        git(&["rev-parse", "HEAD"]),
        git(&["status", "--porcelain"]).map(|s| !s.is_empty()),
    )
}

/// Hashes names, lengths and contents, so that moving bytes between files changes the result.
fn hash_inputs(agent_dir: &Path, team: &Team) -> Result<String, Error> {
    let mut files = BTreeMap::new();
    collect_files(agent_dir, Path::new("agent"), &mut files)?;
    files.insert(PathBuf::from("models.yaml"), team.models_path.clone());
    files.insert(PathBuf::from("tools.yaml"), team.tools_path.clone());
    let tools_dir = dir_of(&team.tools_path);
    for spec in team.tools.specs() {
        let name = spec.strip_prefix(tools_dir).unwrap_or(&spec);
        files.insert(Path::new("tools").join(name), spec.clone());
    }
    let mut hash = Sha256::new();
    for (name, path) in files {
        let content = std::fs::read(&path).map_err(|e| Error::runtime(Problem::new(&path, e)))?;
        let name = name.to_string_lossy();
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        hash.update((content.len() as u64).to_be_bytes());
        hash.update(&content);
    }
    Ok(hex(&hash.finalize()))
}

fn collect_files(
    dir: &Path,
    name: &Path,
    out: &mut BTreeMap<PathBuf, PathBuf>,
) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir).map_err(|e| Error::runtime(Problem::new(dir, e)))? {
        let entry = entry.map_err(Error::runtime)?;
        let (path, name) = (entry.path(), name.join(entry.file_name()));
        if path.is_dir() {
            collect_files(&path, &name, out)?;
        } else {
            out.insert(name, path);
        }
    }
    Ok(())
}
