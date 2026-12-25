//! The Kubernetes files of an environment and its agents. No input or output.

use std::collections::{BTreeMap, BTreeSet};

use runtime::config::GitopsTool;
use serde_json::{Value, json};

use crate::env::Environment;

/// Files by their path in a folder, with `/` between its parts.
pub type Files = BTreeMap<String, Vec<u8>>;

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
