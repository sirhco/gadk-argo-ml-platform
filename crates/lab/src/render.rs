//! The Kubernetes files of an environment and its agents. No input or output.

use std::collections::{BTreeMap, BTreeSet};

use runtime::config::GitopsTool;
use serde_json::{Value, json};

use crate::env::Environment;

/// Files by their path in a folder, with `/` between its parts.
pub type Files = BTreeMap<String, Vec<u8>>;

/// The prompts of an agent in the folder that its pods mount.
pub const PROMPTS: &str = "agent/prompts/";
/// The label with which the pods of an agent are found.
const INSTANCE: &str = "app.kubernetes.io/instance";
/// What the pods get in their environment besides keys and settings.
pub const OWN_VARIABLES: [&str; 6] = [
    "POD_NAME",
    "POD_NAMESPACE",
    "POD_AGENT",
    "POD_HASH",
    "AGENT_REVISION",
    "OTEL_RESOURCE_ATTRIBUTES",
];
/// The analyses in `base/steps.yaml`.
const ANALYSIS_STEPS: [usize; 2] = [2, 5];

/// The template with the value of each `@@name@@`.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let parts = template.split("@@").enumerate();
    let filled = parts.map(|(i, part)| {
        let value = values.iter().find(|(name, _)| i % 2 == 1 && *name == part);
        value.map_or(part, |(_, value)| value)
    });
    filled.collect()
}

/// `s` as a string in YAML, whatever it holds.
fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}

fn files<const N: usize>(all: [(&str, String); N]) -> Files {
    all.into_iter()
        .map(|(path, text)| (path.to_owned(), text.into_bytes()))
        .collect()
}

/// A path below the team folder, as the repository has it.
fn in_repository(env: &Environment, below: &str) -> String {
    let path = format!("deploy/{}/{below}", env.name);
    match env.file.path.as_str() {
        "." => path,
        team => format!("{team}/{path}"),
    }
}

/// The folders of the agents, as Argo CD looks for them.
pub fn agents_pattern(env: &Environment) -> String {
    in_repository(env, "agents/*")
}

/// `base/`: what the agents of an environment share.
pub fn base(env: &Environment) -> Files {
    let namespace = quoted(&env.file.namespace);
    let steps = include_str!("../templates/deploy/base/steps.yaml");
    let steps = match env.file.canary {
        true => fill(steps, &[("namespace", &namespace)]),
        false => String::new(),
    };
    // Kubernetes would expand `$(NAME)`.
    let setting = |(name, value): (&String, &String)| {
        let value = quoted(&value.replace('$', "$$"));
        format!("            - {{ name: {name}, value: {value} }}\n")
    };
    let settings: String = env.file.env.iter().map(setting).collect();
    let rollout = fill(
        include_str!("../templates/deploy/base/rollout.yaml"),
        &[
            ("steps", &steps),
            ("image", &quoted(&env.file.image)),
            ("env", &settings),
        ],
    );
    let names = include_str!("../templates/deploy/base/names.yaml");
    let objects = include_str!("../templates/deploy/base/objects.yaml");
    let resources = match env.file.canary {
        true => "[rollout.yaml, objects.yaml, canary.yaml]",
        false => "[rollout.yaml, objects.yaml]",
    };
    let list = include_str!("../templates/deploy/base/kustomization.yaml");
    let mut out = files([
        (
            "kustomization.yaml",
            fill(list, &[("resources", resources)]),
        ),
        ("names.yaml", names.to_owned()),
        ("objects.yaml", objects.to_owned()),
        ("rollout.yaml", rollout),
    ]);
    if let Some(prometheus) = env.file.prometheus.as_ref().filter(|_| env.file.canary) {
        let canary = include_str!("../templates/deploy/base/canary.yaml");
        let canary = fill(canary, &[("prometheus", &quoted(prometheus))]);
        out.extend(files([("canary.yaml", canary)]));
    }
    out
}

/// `setup/`: what the operator applies once.
pub fn setup(env: &Environment) -> Files {
    let file = &env.file;
    let (tool, objects) = match file.gitops {
        GitopsTool::ArgoCd => (
            "argo-cd",
            include_str!("../templates/deploy/setup/argo-cd.yaml"),
        ),
        GitopsTool::Flux => ("flux", include_str!("../templates/deploy/setup/flux.yaml")),
    };
    let secret = match &file.repository_secret {
        Some(name) => format!("  secretRef: {{ name: {} }}\n", quoted(name)),
        None => String::new(),
    };
    let gitops = format!("./{}", in_repository(env, "gitops"));
    let values = [
        ("tool", tool),
        ("ns", &file.namespace),
        ("namespace", &quoted(&file.namespace)),
        ("repository", &quoted(&file.repository)),
        ("branch", &quoted(&file.branch)),
        ("agents", &quoted(&agents_pattern(env))),
        ("gitops", &quoted(&gitops)),
        ("secret", &secret),
    ];
    let list = include_str!("../templates/deploy/setup/kustomization.yaml");
    let namespace = include_str!("../templates/deploy/setup/namespace.yaml");
    files([
        ("kustomization.yaml", fill(list, &values)),
        ("namespace.yaml", fill(namespace, &values)),
        (&format!("{tool}.yaml"), fill(objects, &values)),
    ])
}

/// `gitops/`: an entry for each agent. Argo CD needs none.
pub fn gitops(env: &Environment, agents: &BTreeSet<String>) -> Option<Files> {
    if env.file.gitops == GitopsTool::ArgoCd {
        return None;
    }
    // So that no agent has the name of the list.
    let names: Vec<String> = agents.iter().map(|a| format!("agent-{a}.yaml")).collect();
    let list = include_str!("../templates/deploy/gitops/kustomization.yaml");
    let entries = json!(names).to_string();
    let mut out = files([("kustomization.yaml", fill(list, &[("entries", &entries)]))]);
    for agent in agents {
        let path = format!("./{}", in_repository(env, &format!("agents/{agent}")));
        let entry = fill(
            include_str!("../templates/deploy/gitops/agent.yaml"),
            &[
                ("agent", agent),
                ("namespace", &quoted(&env.file.namespace)),
                ("path", &quoted(&path)),
            ],
        );
        out.insert(format!("agent-{agent}.yaml"), entry.into_bytes());
    }
    Some(out)
}

/// The team's own `kustomization.yaml` of an agent, to start with.
pub fn team_kustomization(env: &Environment) -> String {
    let mut out = include_str!("../templates/deploy/agent/team.yaml").to_owned();
    if env.file.canary {
        out.push_str(include_str!("../templates/deploy/agent/thresholds.yaml"));
    }
    out
}

/// What the Kubernetes files of an agent depend on.
pub struct Agent<'a> {
    pub name: &'a str,
    /// The files that its pods mount.
    pub files: &'a Files,
    /// The variables it gets from its Secret.
    pub keys: &'a BTreeSet<String>,
    pub grace_seconds: u64,
}

/// The key of a prompt file in its ConfigMap, which cannot have a `/`. It does not depend on the
/// other prompts: during a canary, old and new pods read the same ConfigMap.
pub fn prompt_key(path: &str) -> Option<String> {
    let name = path.strip_prefix(PROMPTS)?;
    name.ends_with(".yaml")
        .then(|| name.replace('/', ".SLASH."))
}

/// `kustomization.yaml` and `patch.yaml` in the agent's `files/`.
pub fn agent(env: &Environment, agent: &Agent<'_>) -> Files {
    let (mut plain, mut prompts) = (Vec::new(), Vec::new());
    for path in agent.files.keys() {
        match prompt_key(path) {
            Some(key) => prompts.push((key, path)),
            None => plain.push((format!("f{}", plain.len()), path)),
        }
    }
    files([
        (
            "kustomization.yaml",
            kustomization(env, agent.name, &plain, &prompts),
        ),
        ("patch.yaml", patch(env, agent, &plain, &prompts)),
    ])
}

fn kustomization(
    env: &Environment,
    agent: &str,
    plain: &[(String, &String)],
    prompts: &[(String, &String)],
) -> String {
    let labels = json!({ INSTANCE: agent });
    let select = |kind: &str, path: &str, value: &Value| {
        let patch = json!([{"op": "replace", "path": path, "value": value}]);
        format!("  - target: {{ kind: {kind} }}\n    patch: '{patch}'\n")
    };
    let of_pods = json!({ "matchLabels": labels });
    let selectors = [
        select("Service", "/spec/selector", &labels),
        select("PodDisruptionBudget", "/spec/selector", &of_pods),
        select("NetworkPolicy", "/spec/podSelector", &of_pods),
    ]
    .concat();
    let list = |files: &[(String, &String)]| -> String {
        let line = |(key, path): &(String, &String)| {
            format!("      - {}\n", quoted(&format!("{key}={path}")))
        };
        files.iter().map(line).collect()
    };
    let prompts = match prompts {
        [] => String::new(),
        some => format!(
            "  # Its name stays the same, so that a change reaches running pods.\n  - name: prompts\n    options: {{ disableNameSuffixHash: true }}\n    files:\n{}",
            list(some)
        ),
    };
    fill(
        include_str!("../templates/deploy/agent/files.yaml"),
        &[
            ("namespace", &quoted(&env.file.namespace)),
            ("agent", agent),
            ("selectors", &selectors),
            ("files", &list(plain)),
            ("prompts", &prompts),
        ],
    )
}

fn patch(
    env: &Environment,
    agent: &Agent<'_>,
    plain: &[(String, &String)],
    prompts: &[(String, &String)],
) -> String {
    let labels = json!({ INSTANCE: agent.name });
    let op = |op: &str, path: &str, value: &Value| {
        format!("- {{ op: {op}, path: {path}, value: {value} }}\n")
    };
    let pod = "/spec/template/spec";
    let mut out = "# Written by `lab`. Change the agent and deploy it again instead.\n".to_owned();
    out += &op("replace", "/spec/selector/matchLabels", &labels);
    out += &op("replace", "/spec/template/metadata/labels", &labels);
    let spread = format!("{pod}/topologySpreadConstraints/0/labelSelector/matchLabels");
    out += &op("replace", &spread, &labels);
    let grace = format!("{pod}/terminationGracePeriodSeconds");
    out += &op("add", &grace, &agent.grace_seconds.into());
    let secret = format!("{}-keys", agent.name);
    for key in agent.keys {
        let from = json!({"secretKeyRef": {"name": secret, "key": key}});
        let variable = json!({"name": key, "valueFrom": from});
        out += &op("add", &format!("{pod}/containers/0/env/-"), &variable);
    }
    if env.file.canary {
        for step in ANALYSIS_STEPS {
            let path = format!("/spec/strategy/canary/steps/{step}/analysis/args/-");
            out += &op("add", &path, &json!({"name": "agent", "value": agent.name}));
        }
    }
    out += &format!(
        "- op: add\n  path: {pod}/volumes\n  value:\n    - name: team\n      projected:\n        sources:\n"
    );
    for (name, files) in [("files", plain), ("prompts", prompts)] {
        if files.is_empty() {
            continue;
        }
        out +=
            &format!("          - configMap:\n              name: {name}\n              items:\n");
        for (key, path) in files {
            let item = json!({"key": key, "path": path});
            out += &format!("                - {item}\n");
        }
    }
    out
}
