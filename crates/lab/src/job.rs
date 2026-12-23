//! The Kubernetes objects of an experiment, and what state they are in. No input or output.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jiff::{SignedDuration, Timestamp};
use runtime::Error;
use runtime::config::ClusterFile;
use serde_json::{Map, Value, json};

/// The label that marks what `lab` made, and the name of the container.
pub const MANAGED_BY: &str = "app.kubernetes.io/managed-by";
pub const CONTAINER: &str = "runner";
const AGENT: &str = "lab/agent";
const EXPERIMENT: &str = "lab/experiment";
const SUBMITTED_BY: &str = "lab/submitted-by";
const MARK: &str = "lab/submission";
/// The variable that names the file with Google's credentials.
const GOOGLE_CREDENTIALS: &str = "GOOGLE_APPLICATION_CREDENTIALS";
/// Kubernetes sets it on a Job's pods.
pub const JOB_NAME: &str = "batch.kubernetes.io/job-name";

/// How long a start problem may last before it counts, so that a registry can recover.
const START_PATIENCE: SignedDuration = SignedDuration::from_mins(2);
/// What a pod may take beyond the experiment's own time limit: the image and a runner that hangs.
const POD_MARGIN_SECONDS: u64 = 600;

/// One experiment to run on a cluster.
pub struct Submission<'a> {
    pub cluster: &'a ClusterFile,
    pub agent: &'a str,
    pub experiment: &'a str,
    /// Who sends it, for people. It must not reach the pod.
    pub user: &'a str,
    /// A random text, by which `lab` knows its own Job when the answer to its creation was lost.
    pub mark: &'a str,
    /// The commit of the checkout, and whether it had uncommitted changes.
    pub git: Option<(&'a str, bool)>,
    /// The keys the pod needs from the Secret.
    pub env_names: &'a BTreeSet<String>,
    /// By their path in the team folder, with `/` between its parts.
    pub files: &'a BTreeMap<String, Vec<u8>>,
}

/// `<agent>-<experiment>-<suffix>` as a Kubernetes name of at most 63 characters.
pub fn job_name(agent: &str, experiment: &str, suffix: &str) -> String {
    let name = |c: char| match c.to_ascii_lowercase() {
        c if c.is_ascii_alphanumeric() => c,
        _ => '-',
    };
    let first: String = format!("{agent}-{experiment}").chars().map(name).collect();
    let first = &first[..first.len().min(62 - suffix.len())];
    format!("{}-{suffix}", first.trim_end_matches('-'))
}

impl Submission<'_> {
    /// The Job. Its pod waits until the ConfigMap `name` exists.
    pub fn job(&self, name: &str) -> Value {
        let c = self.cluster;
        let mut args = vec![
            "experiment".to_owned(),
            format!("--agent=/team/agents/{}", self.agent),
            "--models=/team/models.yaml".to_owned(),
            "--tools=/team/tools.yaml".to_owned(),
            format!("--name={}", self.experiment),
            format!("--out={}", c.reports),
            format!("--time-limit={}", c.time_limit_seconds),
        ];
        if let Some((commit, dirty)) = self.git {
            args.push(format!("--git-commit={commit}"));
            args.push(format!("--git-dirty={dirty}"));
        }
        let keys = self.env_names.iter().map(|key| {
            json!({"name": key, "valueFrom": {"secretKeyRef": {"name": c.keys_secret, "key": key}}})
        });
        let settings = c.env.iter().map(|(k, v)| json!({"name": k, "value": v}));
        let mut env: Vec<Value> = keys.chain(settings).collect();
        let paths = self.files.keys().enumerate();
        let items: Vec<Value> = paths
            .map(|(i, path)| json!({"key": format!("f{i}"), "path": path}))
            .collect();
        let mut volumes =
            vec![json!({"name": "team", "configMap": {"name": name, "items": items}})];
        let mut mounts = vec![json!({"name": "team", "mountPath": "/team", "readOnly": true})];
        if let Some(secret) = &c.google_credentials_secret {
            let items = json!([{"key": "credentials.json", "path": "credentials.json"}]);
            volumes
                .push(json!({"name": "google", "secret": {"secretName": secret, "items": items}}));
            mounts.push(json!({"name": "google", "mountPath": "/google", "readOnly": true}));
            let path = "/google/credentials.json";
            env.push(json!({"name": GOOGLE_CREDENTIALS, "value": path}));
        }
        let size = json!({"cpu": c.cpu, "memory": c.memory});
        let container = unexpanded(json!({
            "name": CONTAINER,
            "image": c.image,
            "args": args,
            "env": env,
            "resources": {"requests": size, "limits": size},
            "securityContext": {
                "allowPrivilegeEscalation": false,
                "readOnlyRootFilesystem": true,
                "capabilities": {"drop": ["ALL"]},
            },
            "volumeMounts": mounts,
        }));
        json!({
            "apiVersion": "batch/v1",
            "kind": "Job",
            "metadata": {
                "name": name,
                "labels": {MANAGED_BY: "lab"},
                "annotations": {
                    AGENT: self.agent,
                    EXPERIMENT: self.experiment,
                    SUBMITTED_BY: self.user,
                    MARK: self.mark,
                },
            },
            "spec": {
                "backoffLimit": 0,
                "ttlSecondsAfterFinished": 86400,
                "template": {
                    "metadata": {"labels": {MANAGED_BY: "lab"}},
                    "spec": {
                        "restartPolicy": "Never",
                        "serviceAccountName": c.service_account,
                        "automountServiceAccountToken": false,
                        "enableServiceLinks": false,
                        "terminationGracePeriodSeconds": 60,
                        // From before the image is pulled.
                        "activeDeadlineSeconds": c.time_limit_seconds + POD_MARGIN_SECONDS,
                        "securityContext": {
                            "runAsNonRoot": true,
                            "runAsUser": 65532,
                            "runAsGroup": 65532,
                            "seccompProfile": {"type": "RuntimeDefault"},
                        },
                        "containers": [container],
                        "volumes": volumes,
                    },
                },
            },
        })
    }

    /// The files, owned by the Job `name` so that they go with it. Keys cannot contain a `/`.
    pub fn config_map(&self, name: &str, job_uid: &str) -> Value {
        let data: Map<String, Value> = (self.files.values().enumerate())
            .map(|(i, content)| (format!("f{i}"), STANDARD.encode(content).into()))
            .collect();
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": name,
                "labels": {MANAGED_BY: "lab"},
                "ownerReferences": [
                    {"apiVersion": "batch/v1", "kind": "Job", "name": name, "uid": job_uid},
                ],
            },
            "binaryData": data,
        })
    }
}

/// Whether the Job comes from the submission with this mark.
pub fn has_mark(job: &Value, mark: &str) -> bool {
    job["metadata"]["annotations"][MARK] == mark
}

/// Refuses a variable that the pod would get twice. Kubernetes takes the last value, so a plain
/// setting would win over a key.
pub fn check_env(cluster: &ClusterFile, env_names: &BTreeSet<String>) -> Result<(), Error> {
    let mut twice = Vec::new();
    let credentials = GOOGLE_CREDENTIALS.to_owned();
    let has_credentials = cluster.google_credentials_secret.is_some();
    let all: BTreeSet<&String> = env_names
        .iter()
        .chain(cluster.env.keys())
        .chain([&credentials])
        .collect();
    for name in all {
        let places = [
            (
                env_names.contains(name),
                "as a key in models.yaml or tools.yaml",
            ),
            (cluster.env.contains_key(name), "in `env` in cluster.yaml"),
            (
                has_credentials && *name == credentials,
                "by `google_credentials_secret` in cluster.yaml",
            ),
        ];
        let places: Vec<_> = places.iter().filter(|(is, _)| *is).map(|p| p.1).collect();
        if places.len() > 1 {
            twice.push(format!("{name} is set twice: {}", places.join(" and ")));
        }
    }
    if twice.is_empty() {
        return Ok(());
    }
    Err(Error::Setup(twice.join("\n")))
}

/// The container with every string that Kubernetes expands taken literally. In those, `$(NAME)`
/// stands for a variable, which can be a key, and `$$` for one `$`.
fn unexpanded(mut container: Value) -> Value {
    let escape = |value: &mut Value| {
        if let Value::String(s) = value {
            *s = s.replace('$', "$$");
        }
    };
    for list in ["command", "args"] {
        let strings = container.get_mut(list).and_then(Value::as_array_mut);
        strings.into_iter().flatten().for_each(escape);
    }
    let env = container.get_mut("env").and_then(Value::as_array_mut);
    let values = env.into_iter().flatten();
    values.filter_map(|e| e.get_mut("value")).for_each(escape);
    container
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Done,
    /// With the runner's exit code, 1 or 2.
    Failed(u8),
    OverBudget,
    Stopped,
    Lost,
    Stopping,
    Running,
    CannotStart,
    WaitingForRoom,
    WaitingForNode,
    Starting,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Done => "done",
            Self::Failed(_) => "failed",
            Self::OverBudget => "over budget",
            Self::Stopped => "stopped",
            Self::Lost => "lost",
            Self::Stopping => "stopping",
            Self::Running => "running",
            Self::CannotStart => "cannot start",
            Self::WaitingForRoom => "waiting for room",
            Self::WaitingForNode => "waiting for a node",
            Self::Starting => "starting",
        })
    }
}

impl State {
    /// The exit code of a run that ended like this; `None` while it can still go on.
    pub fn exit_code(self) -> Option<u8> {
        match self {
            Self::Done => Some(0),
            Self::Failed(code) => Some(code),
            Self::OverBudget => Some(3),
            Self::Stopped => Some(4),
            Self::Lost | Self::CannotStart => Some(2),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// The cause, on one line; empty when there is nothing to say.
    pub detail: String,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.state)?;
        if !self.detail.is_empty() {
            write!(f, ": {}", self.detail)?;
        }
        Ok(())
    }
}

/// The state of a Job from itself, its pod and the events of both.
pub fn status(job: &Value, pod: Option<&Value>, events: &[Value], now: Timestamp) -> Status {
    let is = |state, detail: String| Status { state, detail };
    if let Some(status) = pod.and_then(final_status) {
        return status;
    }
    let condition = |kind: &str| has_condition(job, kind);
    if pod.is_none() && condition("Complete") {
        return is(State::Done, "its pod and output are gone".to_owned());
    }
    if pod.is_none() && condition("Failed") {
        return is(State::Lost, "its pod is gone".to_owned());
    }
    if is_being_deleted(job) || pod.is_some_and(is_being_deleted) {
        return is(State::Stopping, String::new());
    }
    if pod.is_some_and(|p| !container_state(p, "running").is_null()) {
        return is(State::Running, String::new());
    }
    let quota = |e: &&Value| text(&e["message"]).contains("exceeded quota");
    let refusals = || events.iter().filter(|e| e["reason"] == "FailedCreate");
    let refusal = refusals().max_by_key(|e| event_time(e));
    let (since, problem) = match pod {
        Some(pod) => (scheduled_at(pod), start_problem(pod, events)),
        None => {
            let last_wait = refusals().filter(quota).filter_map(event_time).max();
            let problem = refusal.filter(|e| !quota(e)).map(|e| line(&e["message"]));
            (
                time(&job["metadata"]["creationTimestamp"]).max(last_wait),
                problem,
            )
        }
    };
    let long = since.is_some_and(|t| now.duration_since(t) >= START_PATIENCE);
    if let Some(problem) = problem.clone().filter(|_| long) {
        return is(State::CannotStart, problem);
    }
    if pod.is_none() && refusal.as_ref().is_some_and(quota) {
        return is(State::WaitingForRoom, String::new());
    }
    if pod.is_some() && since.is_none() {
        return is(State::WaitingForNode, String::new());
    }
    is(State::Starting, problem.unwrap_or_default())
}

/// How the pod's run ended; `None` while it has not.
pub fn final_status(pod: &Value) -> Option<Status> {
    let status = &pod["status"];
    let ended = container_state(pod, "terminated");
    let cause = |of: &Value| {
        let parts = [line(&of["reason"]), line(&of["message"])];
        parts
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(": ")
    };
    if has_started(pod) && !ended.is_null() {
        let state = match ended["exitCode"].as_i64() {
            Some(0) => State::Done,
            Some(1) => State::Failed(1),
            Some(2) => State::Failed(2),
            Some(3) => State::OverBudget,
            Some(4) => State::Stopped,
            _ => State::Lost,
        };
        let detail = match state {
            // The pod can say more, such as that its node was full.
            State::Lost => match (cause(ended), cause(status)) {
                (own, pod) if pod.is_empty() || pod == own => own,
                (own, pod) => format!("{own}; {pod}"),
            },
            _ => String::new(),
        };
        return Some(Status { state, detail });
    }
    // A pod that is deleted before its container starts also ends as `Failed`.
    let failed = status["phase"] == "Failed" && (has_started(pod) || !is_being_deleted(pod));
    failed.then(|| Status {
        state: State::Lost,
        detail: cause(status),
    })
}

/// Whether the pod's container ever existed. For one that did not, Kubernetes can still report an
/// exit code when the pod is deleted.
pub fn has_started(pod: &Value) -> bool {
    let id = &container_status(pod)["containerID"];
    let started = !container_state(pod, "terminated")["startedAt"].is_null();
    started || !container_state(pod, "running").is_null() || !text(id).is_empty()
}

fn start_problem(pod: &Value, events: &[Value]) -> Option<String> {
    let waiting = container_state(pod, "waiting");
    match text(&waiting["reason"]) {
        reason @ ("CreateContainerConfigError"
        | "CreateContainerError"
        | "ErrImagePull"
        | "ImagePullBackOff"
        | "InvalidImageName") => Some(format!("{reason}: {}", line(&waiting["message"]))),
        "ContainerCreating" => {
            let steps = ["FailedMount", "Pulling", "Pulled", "Created"];
            let of_start = events
                .iter()
                .filter(|e| steps.contains(&text(&e["reason"])));
            // Times have whole seconds: in the same one, the mount came before the image.
            let last = of_start.max_by_key(|e| (event_time(e), e["reason"] != "FailedMount"))?;
            (last["reason"] == "FailedMount").then(|| line(&last["message"]))
        }
        _ => None,
    }
}

/// When the pod got its node.
fn scheduled_at(pod: &Value) -> Option<Timestamp> {
    let conditions = pod["status"]["conditions"].as_array()?;
    let scheduled = |c: &&Value| c["type"] == "PodScheduled" && c["status"] == "True";
    time(&conditions.iter().find(scheduled)?["lastTransitionTime"])
}

fn has_condition(job: &Value, kind: &str) -> bool {
    let conditions = job["status"]["conditions"].as_array();
    conditions.is_some_and(|c| c.iter().any(|c| c["type"] == kind && c["status"] == "True"))
}

pub fn is_being_deleted(object: &Value) -> bool {
    !object["metadata"]["deletionTimestamp"].is_null()
}

/// The status of the runner's container. A cluster can add other containers to a pod.
fn container_status(pod: &Value) -> &Value {
    let all = pod["status"]["containerStatuses"].as_array();
    let own = all.and_then(|all| all.iter().find(|c| c["name"] == CONTAINER));
    own.unwrap_or(&Value::Null)
}

/// `running`, `waiting` or `terminated` of the runner's container.
fn container_state<'a>(pod: &'a Value, state: &str) -> &'a Value {
    &container_status(pod)["state"][state]
}

/// When an event last happened. Which field has it depends on who wrote the event.
fn event_time(event: &Value) -> Option<Timestamp> {
    [
        &event["series"]["lastObservedTime"],
        &event["lastTimestamp"],
        &event["eventTime"],
        &event["metadata"]["creationTimestamp"],
    ]
    .into_iter()
    .find_map(time)
}

fn time(value: &Value) -> Option<Timestamp> {
    value.as_str()?.parse().ok()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Text from the cluster, made safe to show: on one line, without hidden characters. Others can
/// write it, so all of it that leaves this module goes through here.
fn line(value: &Value) -> String {
    let shown = text(value).chars().filter(|c| !is_hidden(*c));
    let shown: String = shown.collect();
    shown.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text from the cluster that has a layout, such as output, made safe to show. Of the control
/// characters, only tabs and line ends stay.
pub fn printable(text: &str) -> String {
    let may_stay = |c: &char| matches!(c, '\t' | '\n') || !(c.is_control() || is_hidden(*c));
    text.chars().filter(may_stay).collect()
}

/// Whether a character can control a terminal, or changes how text is shown without being seen.
/// White space is neither.
fn is_hidden(c: char) -> bool {
    let is_format = matches!(c,
        '\u{ad}' // soft hyphen
        | '\u{34f}' // grapheme joiner
        | '\u{61c}' // Arabic letter mark
        | '\u{180e}' // Mongolian vowel separator
        | '\u{200b}'..='\u{200f}' // zero-width characters, direction marks
        | '\u{202a}'..='\u{202e}' // embeddings and overrides
        | '\u{2060}'..='\u{206f}' // word joiner, isolates
        | '\u{feff}' // zero-width no-break space
        | '\u{fff9}'..='\u{fffb}' // annotations
        | '\u{e0000}'..='\u{e007f}' // tags
    );
    is_format || (c.is_control() && !c.is_whitespace())
}

/// The table of `lab jobs`, newest first. `pods` and `events` are those of the namespace.
pub fn table(jobs: &[Value], pods: &[Value], events: &[Value], now: Timestamp) -> String {
    let mut jobs: Vec<_> = jobs.iter().collect();
    jobs.sort_by_key(|j| std::cmp::Reverse(time(&j["metadata"]["creationTimestamp"])));
    let mut rows = vec![["NAME", "AGENT", "EXPERIMENT", "BY", "AGE", "STATE"].map(str::to_owned)];
    for job in jobs {
        let meta = &job["metadata"];
        let pod = newest(
            pods.iter()
                .filter(|p| p["metadata"]["labels"][JOB_NAME] == meta["name"]),
        );
        let uids = [
            &meta["uid"],
            pod.map_or(&Value::Null, |p| &p["metadata"]["uid"]),
        ];
        let own = events.iter().filter(|e| {
            let uid = &e["involvedObject"]["uid"];
            !uid.is_null() && uids.contains(&uid)
        });
        let own: Vec<Value> = own.cloned().collect();
        let of = |key: &str| line(&meta["annotations"][key]);
        rows.push([
            line(&meta["name"]),
            of(AGENT),
            of(EXPERIMENT),
            of(SUBMITTED_BY),
            age(time(&meta["creationTimestamp"]), now),
            status(job, pod, &own, now).to_string(),
        ]);
    }
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..5).map(width).collect();
    let lines = rows.iter().map(|row| {
        let cells = row
            .iter()
            .zip(&widths)
            .map(|(cell, w)| format!("{cell:<w$}  "));
        cells.collect::<String>() + &row[5]
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The pod made last.
pub fn newest<'a>(pods: impl Iterator<Item = &'a Value>) -> Option<&'a Value> {
    pods.max_by_key(|p| time(&p["metadata"]["creationTimestamp"]))
}

fn age(created: Option<Timestamp>, now: Timestamp) -> String {
    let Some(created) = created else {
        return "unknown".to_owned();
    };
    match now.duration_since(created).as_secs().max(0) {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-22T10:10:00Z";
    /// Under and over two minutes before `NOW`.
    const RECENT: &str = "2026-12-22T10:08:30Z";
    const OLD: &str = "2026-12-22T10:07:30Z";

    fn cluster(more: &str) -> ClusterFile {
        let digest = "0".repeat(64);
        runtime::config::parse_yaml(&format!(
            "namespace: team-a\nimage: 'r.example/runner@sha256:{digest}'\nreports: gs://b/lab\n{more}"
        ))
        .unwrap()
    }

    fn job_and_map(cluster: &ClusterFile, env_names: &[&str]) -> (Value, Value) {
        let files = [
            ("agents/bot/agent.yaml", &b"name: bot"[..]),
            ("models.yaml", b"\xff"),
        ];
        let submission = Submission {
            cluster,
            agent: "bot",
            experiment: "x",
            user: "ada@example.com",
            mark: "m1",
            git: Some(("abc", true)),
            env_names: &env_names.iter().map(|s| (*s).to_owned()).collect(),
            files: &files.map(|(k, v)| (k.to_owned(), v.to_vec())).into(),
        };
        (
            submission.job("bot-x-1"),
            submission.config_map("bot-x-1", "uid-1"),
        )
    }

    #[test]
    fn the_job_runs_once_and_is_locked_down() {
        let (job, _) = job_and_map(&cluster("cpu: 2\ntime_limit_seconds: 60\n"), &[]);
        assert_eq!(job["spec"]["backoffLimit"], 0);
        assert_eq!(job["spec"]["ttlSecondsAfterFinished"], 86400);
        let pod = &job["spec"]["template"]["spec"];
        assert_eq!(pod["restartPolicy"], "Never");
        assert_eq!(pod["serviceAccountName"], "experiment");
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["terminationGracePeriodSeconds"], 60);
        assert_eq!(pod["activeDeadlineSeconds"], 660);
        assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
        assert_eq!(
            pod["securityContext"]["seccompProfile"]["type"],
            "RuntimeDefault"
        );
        let container = &pod["containers"][0];
        assert_eq!(
            container["securityContext"],
            json!({
                "allowPrivilegeEscalation": false,
                "readOnlyRootFilesystem": true,
                "capabilities": {"drop": ["ALL"]},
            })
        );
        let size = json!({"cpu": "2", "memory": "1Gi"});
        assert_eq!(
            container["resources"],
            json!({"requests": size, "limits": size})
        );
        let args: Vec<_> = container["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(text)
            .collect();
        assert_eq!(
            args,
            [
                "experiment",
                "--agent=/team/agents/bot",
                "--models=/team/models.yaml",
                "--tools=/team/tools.yaml",
                "--name=x",
                "--out=gs://b/lab",
                "--time-limit=60",
                "--git-commit=abc",
                "--git-dirty=true",
            ]
        );
    }

    #[test]
    fn the_pod_gets_the_named_keys_and_not_the_user() {
        let file = cluster("env: {GOOGLE_CLOUD_PROJECT: p}\ngoogle_credentials_secret: g\n");
        let (job, _) = job_and_map(&file, &["A_KEY", "B_TOKEN"]);
        let template = &job["spec"]["template"];
        let key = |k: &str| json!({"name": k, "valueFrom": {"secretKeyRef": {"name": "experiment-keys", "key": k}}});
        assert_eq!(
            template["spec"]["containers"][0]["env"],
            json!([
                key("A_KEY"),
                key("B_TOKEN"),
                {"name": "GOOGLE_CLOUD_PROJECT", "value": "p"},
                {"name": "GOOGLE_APPLICATION_CREDENTIALS", "value": "/google/credentials.json"},
            ])
        );
        assert_eq!(template["spec"]["volumes"][1]["secret"]["secretName"], "g");
        assert_eq!(
            template["spec"]["containers"][0]["volumeMounts"],
            json!([
                {"name": "team", "mountPath": "/team", "readOnly": true},
                {"name": "google", "mountPath": "/google", "readOnly": true},
            ])
        );
        assert!(!template.to_string().contains("ada@"), "{template}");
        assert!(has_mark(&job, "m1") && !has_mark(&job, "m2") && !has_mark(&json!({}), ""));
        assert_eq!(
            job["metadata"]["annotations"][SUBMITTED_BY],
            "ada@example.com"
        );
    }

    #[test]
    fn a_variable_has_one_source() {
        let names = |names: &[&str]| names.iter().map(|s| (*s).to_owned()).collect();
        let env = "env: {GOOGLE_CLOUD_PROJECT: s3cret}\n";
        let secret = "google_credentials_secret: s3cret\n";
        let both = format!("{env}{secret}");
        check_env(&cluster(&both), &names(&["A_KEY"])).unwrap();
        check_env(&cluster(env), &names(&[GOOGLE_CREDENTIALS])).unwrap();
        let mut in_env = cluster(secret);
        let value = "s3cret".to_owned();
        in_env.env.insert(GOOGLE_CREDENTIALS.to_owned(), value);
        for (file, keys, name) in [
            (
                cluster(env),
                names(&["GOOGLE_CLOUD_PROJECT"]),
                "GOOGLE_CLOUD_PROJECT",
            ),
            (
                cluster(secret),
                names(&[GOOGLE_CREDENTIALS]),
                GOOGLE_CREDENTIALS,
            ),
            (in_env, names(&[]), GOOGLE_CREDENTIALS),
        ] {
            let e = check_env(&file, &keys).unwrap_err();
            assert_eq!(e.exit_code(), 1);
            let e = e.to_string();
            assert!(e.starts_with(name) && e.contains("cluster.yaml"), "{e}");
            assert!(!e.contains("s3cret"), "{e}");
        }
    }

    #[test]
    fn kubernetes_puts_no_key_into_an_argument_or_a_setting() {
        let mut file = cluster("env: {STORAGE_EMULATOR_HOST: 'http://$(OPENAI_API_KEY)'}\n");
        file.reports = "gs://b/$(OPENAI_API_KEY)/$$x".to_owned();
        let (job, _) = job_and_map(&file, &["OPENAI_API_KEY"]);
        let container = &job["spec"]["template"]["spec"]["containers"][0];
        // Kubernetes turns `$$` into `$`, and does not look for a name after it.
        assert_eq!(
            container["args"][5],
            "--out=gs://b/$$(OPENAI_API_KEY)/$$$$x"
        );
        assert_eq!(container["env"][1]["value"], "http://$$(OPENAI_API_KEY)");
        assert_eq!(container["env"][0]["name"], "OPENAI_API_KEY");
    }

    #[test]
    fn every_string_that_kubernetes_expands_is_escaped() {
        let container = json!({
            "image": "$(A)",
            "command": ["$(A)"],
            "args": ["$(A)", "$(B)"],
            "env": [{"name": "C", "value": "$(A)"}, {"name": "D", "valueFrom": {}}],
        });
        assert_eq!(
            unexpanded(container),
            json!({
                "image": "$(A)",
                "command": ["$$(A)"],
                "args": ["$$(A)", "$$(B)"],
                "env": [{"name": "C", "value": "$$(A)"}, {"name": "D", "valueFrom": {}}],
            })
        );
        assert_eq!(unexpanded(json!({"name": "x"})), json!({"name": "x"}));
    }

    #[test]
    fn the_files_go_with_the_job_and_keep_their_places() {
        let (job, map) = job_and_map(&cluster(""), &[]);
        assert_eq!(map["metadata"]["name"], job["metadata"]["name"]);
        assert_eq!(
            map["metadata"]["ownerReferences"],
            json!([{"apiVersion": "batch/v1", "kind": "Job", "name": "bot-x-1", "uid": "uid-1"}])
        );
        assert_eq!(
            map["binaryData"],
            json!({"f0": "bmFtZTogYm90", "f1": "/w=="})
        );
        assert_eq!(
            job["spec"]["template"]["spec"]["volumes"][0]["configMap"],
            json!({"name": "bot-x-1", "items": [
                {"key": "f0", "path": "agents/bot/agent.yaml"},
                {"key": "f1", "path": "models.yaml"},
            ]})
        );
    }

    #[test]
    fn job_names_are_valid() {
        assert_eq!(
            job_name("my-bot", "First_Try", "a1b2c3"),
            "my-bot-first-try-a1b2c3"
        );
        assert_eq!(job_name("bot", "__", "a1b2c3"), "bot-a1b2c3");
        let long = job_name(&"a".repeat(40), &"b".repeat(64), "a1b2c3");
        assert_eq!((long.len(), &long[55..]), (63, "b-a1b2c3"));
    }

    fn job(more: &Value) -> Value {
        let mut job = json!({"metadata": {"name": "j", "uid": "u", "creationTimestamp": OLD}});
        merge(&mut job, more);
        job
    }

    fn merge(into: &mut Value, more: &Value) {
        match (into, more) {
            (Value::Object(into), Value::Object(more)) => {
                for (k, v) in more {
                    merge(into.entry(k.clone()).or_insert(Value::Null), v);
                }
            }
            (into, more) => *into = more.clone(),
        }
    }

    /// A pod that got its node at `scheduled`, with its container in `state`.
    fn pod(scheduled: &str, state: &Value) -> Value {
        json!({
            "metadata": {"name": "p"},
            "status": {
                "phase": "Pending",
                "conditions": [{"type": "PodScheduled", "status": "True", "lastTransitionTime": scheduled}],
                "containerStatuses": [{"name": CONTAINER, "state": state}],
            },
        })
    }

    fn event(reason: &str, message: &str, at: &str) -> Value {
        json!({"reason": reason, "message": message, "lastTimestamp": at})
    }

    fn seen(job: &Value, pod: Option<&Value>, events: &[Value]) -> (State, String) {
        let s = status(job, pod, events, NOW.parse().unwrap());
        (s.state, s.detail)
    }

    fn exited(code: i64) -> Value {
        pod(
            OLD,
            &json!({"terminated": {"exitCode": code, "reason": "Error", "startedAt": OLD}}),
        )
    }

    #[test]
    fn a_container_that_ended_decides_first() {
        let deleted = job(&json!({"metadata": {"deletionTimestamp": NOW}}));
        for (code, want, exit) in [
            (0, State::Done, 0),
            (1, State::Failed(1), 1),
            (2, State::Failed(2), 2),
            (3, State::OverBudget, 3),
            (4, State::Stopped, 4),
            (137, State::Lost, 2),
        ] {
            let (state, detail) = seen(&deleted, Some(&exited(code)), &[]);
            assert_eq!((state, state.exit_code()), (want, Some(exit)));
            assert_eq!(detail, if want == State::Lost { "Error" } else { "" });
        }
    }

    #[test]
    fn a_lost_run_has_its_cause() {
        let lost = |pod: Option<&Value>, more: &Value| {
            let (state, detail) = seen(&job(more), pod, &[]);
            assert_eq!(state, State::Lost, "{detail}");
            detail
        };
        let killed =
            json!({"terminated": {"exitCode": 137, "reason": "OOMKilled", "startedAt": OLD}});
        assert_eq!(lost(Some(&pod(OLD, &killed)), &json!({})), "OOMKilled");
        let mut full_node = pod(OLD, &killed);
        merge(&mut full_node, &json!({"status": {"reason": "Evicted"}}));
        assert_eq!(lost(Some(&full_node), &json!({})), "OOMKilled; Evicted");
        let evicted = json!({"status": {
            "phase": "Failed", "reason": "Evicted", "message": "The node was low on\nresource: memory."
        }});
        let detail = lost(Some(&evicted), &json!({}));
        assert_eq!(detail, "Evicted: The node was low on resource: memory.");
        let failed = json!({"status": {"conditions": [{"type": "Failed", "status": "True"}]}});
        assert_eq!(lost(None, &failed), "its pod is gone");
    }

    #[test]
    fn a_finished_job_whose_pod_is_gone_is_done() {
        let done = json!({"status": {"conditions": [{"type": "Complete", "status": "True"}]}});
        assert_eq!(seen(&job(&done), None, &[]).0, State::Done);
    }

    #[test]
    fn a_deleted_pod_that_never_started_is_not_lost() {
        let mut p = pod(
            OLD,
            &json!({"terminated": {"exitCode": 137, "reason": "ContainerStatusUnknown"}}),
        );
        merge(
            &mut p,
            &json!({"metadata": {"deletionTimestamp": NOW}, "status": {"phase": "Failed"}}),
        );
        assert!(!has_started(&p));
        assert_eq!(final_status(&p), None);
        assert_eq!(seen(&job(&json!({})), Some(&p), &[]).0, State::Stopping);
    }

    #[test]
    fn running_and_waiting() {
        let j = job(&json!({}));
        let running = pod(OLD, &json!({"running": {"startedAt": OLD}}));
        assert_eq!(seen(&j, Some(&running), &[]).0, State::Running);
        let no_node = json!({"status": {"phase": "Pending", "conditions": [
            {"type": "PodScheduled", "status": "False", "lastTransitionTime": OLD}
        ]}});
        assert_eq!(seen(&j, Some(&no_node), &[]).0, State::WaitingForNode);
        let full = event(
            "FailedCreate",
            "pods \"p\" is forbidden: exceeded quota: experiments",
            OLD,
        );
        assert_eq!(seen(&j, None, &[full]).0, State::WaitingForRoom);
        assert_eq!(seen(&j, None, &[]).0, State::Starting);
    }

    #[test]
    fn a_start_problem_counts_after_two_minutes() {
        let j = job(&json!({}));
        for reason in [
            "CreateContainerConfigError",
            "CreateContainerError",
            "ErrImagePull",
            "ImagePullBackOff",
            "InvalidImageName",
        ] {
            let waiting = json!({"waiting": {"reason": reason, "message": "why"}});
            for (scheduled, want) in [(RECENT, State::Starting), (OLD, State::CannotStart)] {
                let (state, detail) = seen(&j, Some(&pod(scheduled, &waiting)), &[]);
                assert_eq!((state, detail), (want, format!("{reason}: why")));
            }
        }
    }

    #[test]
    fn only_a_mount_that_still_fails_is_a_problem() {
        let j = job(&json!({}));
        let p = pod(OLD, &json!({"waiting": {"reason": "ContainerCreating"}}));
        let mount = |at| event("FailedMount", "secret \"g\" not found", at);
        let pulling = |at| event("Pulling", "Pulling image", at);
        let state = |events: &[Value]| seen(&j, Some(&p), events);
        let (cannot, cause) = state(&[mount(OLD)]);
        assert_eq!(
            (cannot, cause.as_str()),
            (State::CannotStart, "secret \"g\" not found")
        );
        // The pod was there before its ConfigMap; the image then takes three minutes.
        assert_eq!(state(&[mount(OLD), pulling(RECENT)]).0, State::Starting);
        assert_eq!(state(&[pulling(OLD), mount(OLD)]).0, State::Starting);
        assert_eq!(state(&[]).0, State::Starting);
    }

    #[test]
    fn a_pod_that_is_refused_is_a_problem_unless_the_quota_is_full() {
        let j = job(&json!({}));
        let refused = |at| event("FailedCreate", "violates PodSecurity", at);
        let full = |at| event("FailedCreate", "exceeded quota: experiments", at);
        assert_eq!(seen(&j, None, &[refused(RECENT)]).0, State::CannotStart);
        assert_eq!(
            seen(&j, None, &[refused(OLD), full(RECENT)]).0,
            State::WaitingForRoom
        );
        // The clock starts again after waiting for room.
        assert_eq!(
            seen(&j, None, &[full(RECENT), refused(NOW)]).0,
            State::Starting
        );
    }

    /// What a cluster could send to a terminal, and what may be left of it.
    const HOSTILE: &str =
        "Zoë\u{1b}[2J\u{1b}]0;x\u{7}\n\u{202e}李\u{7f}\u{9b}1m\u{200b}\u{2066}\u{feff}é";
    const HARMLESS: &str = "Zoë[2J]0;x 李1mé";

    #[test]
    fn a_status_has_no_control_characters_from_the_cluster() {
        let j = job(&json!({}));
        let detail = |pod: Option<&Value>, events: &[Value]| seen(&j, pod, events).1;
        let both = format!("{HARMLESS}: {HARMLESS}");

        let ended = json!({"terminated": {
            "exitCode": 137, "reason": HOSTILE, "message": HOSTILE, "startedAt": OLD
        }});
        let mut lost = pod(OLD, &ended);
        assert_eq!(detail(Some(&lost), &[]), both);
        merge(&mut lost, &json!({"status": {"reason": HOSTILE}}));
        assert_eq!(detail(Some(&lost), &[]), format!("{both}; {HARMLESS}"));
        let evicted = json!({"status": {"phase": "Failed", "reason": HOSTILE, "message": HOSTILE}});
        assert_eq!(detail(Some(&evicted), &[]), both);

        let waiting = json!({"waiting": {"reason": "ErrImagePull", "message": HOSTILE}});
        assert_eq!(
            detail(Some(&pod(OLD, &waiting)), &[]),
            format!("ErrImagePull: {HARMLESS}")
        );
        let creating = pod(OLD, &json!({"waiting": {"reason": "ContainerCreating"}}));
        let mount = event("FailedMount", HOSTILE, OLD);
        assert_eq!(detail(Some(&creating), &[mount]), HARMLESS);
        let refused = event("FailedCreate", HOSTILE, OLD);
        assert_eq!(detail(None, &[refused]), HARMLESS);
    }

    #[test]
    fn the_table_has_no_control_characters_from_the_cluster() {
        let annotations = json!({AGENT: HOSTILE, EXPERIMENT: HOSTILE, SUBMITTED_BY: HOSTILE});
        let one = job(&json!({"metadata": {"name": HOSTILE, "annotations": annotations}}));
        let mut refused = event("FailedCreate", HOSTILE, OLD);
        merge(&mut refused, &json!({"involvedObject": {"uid": "u"}}));
        let h = HARMLESS;
        assert_eq!(
            table(&[one], &[], &[refused], NOW.parse().unwrap()),
            // As wide as what is shown.
            format!(
                "{:<15}  {:<15}  {:<15}  {:<15}  AGE  STATE\n\
                 {h}  {h}  {h}  {h}  2m   cannot start: {h}",
                "NAME", "AGENT", "EXPERIMENT", "BY"
            )
        );
    }

    #[test]
    fn every_hidden_character_is_removed_and_others_stay() {
        let hidden = ('\0'..='\u{1f}')
            .chain('\u{7f}'..='\u{9f}')
            .chain('\u{200b}'..='\u{200f}')
            .chain('\u{202a}'..='\u{202e}')
            .chain('\u{2060}'..='\u{206f}')
            .chain(['\u{ad}', '\u{61c}', '\u{180e}', '\u{feff}', '\u{e0041}']);
        for c in hidden {
            let shown = line(&format!("a{c}b").into());
            let want = if c.is_whitespace() { "a b" } else { "ab" };
            assert_eq!(shown, want, "{c:?}");
        }
        let names = "Zoë Łukasz 李小龍 محمد שרה नेहा 🙂";
        assert_eq!(line(&names.into()), names);
    }

    #[test]
    fn printable_text_keeps_its_layout() {
        assert_eq!(
            printable("a\t b  c\n\u{1b}[1md\r\u{b}\u{c}\u{85}\u{202e}e"),
            "a\t b  c\n[1mde"
        );
    }

    #[test]
    fn other_containers_of_the_pod_do_not_count() {
        let other = |state: Value| json!({"name": "a-proxy", "containerID": "x", "state": state});
        let running = json!({"running": {"startedAt": OLD}});
        let ended = |code: i64| json!({"terminated": {"exitCode": code, "startedAt": OLD}});
        let beside = |other: Value, mut pod: Value| {
            if let Some(all) = pod["status"]["containerStatuses"].as_array_mut() {
                all.insert(0, other);
            }
            pod
        };
        let waiting = pod(OLD, &json!({"waiting": {"reason": "PodInitializing"}}));
        let p = beside(other(running.clone()), waiting);
        assert!(!has_started(&p));
        let p = beside(other(ended(0)), pod(OLD, &running));
        assert!(has_started(&p));
        assert_eq!(final_status(&p), None);
        let p = beside(other(running), pod(OLD, &ended(3)));
        assert_eq!(final_status(&p).unwrap().state, State::OverBudget);
    }

    #[test]
    fn the_table_shows_each_job_with_its_own_pod() {
        let annotations = json!({AGENT: "bot", EXPERIMENT: "x", SUBMITTED_BY: "ada"});
        let one =
            job(&json!({"metadata": {"name": "one", "uid": "1", "annotations": annotations}}));
        let two = job(
            &json!({"metadata": {"name": "two", "uid": "2", "creationTimestamp": RECENT, "annotations": annotations}}),
        );
        let mut p = exited(3);
        merge(&mut p, &json!({"metadata": {"labels": {JOB_NAME: "one"}}}));
        let mut full = event("FailedCreate", "exceeded quota", RECENT);
        merge(&mut full, &json!({"involvedObject": {"uid": "2"}}));
        let table = table(&[one, two], &[p], &[full], NOW.parse().unwrap());
        assert_eq!(
            table,
            "NAME  AGENT  EXPERIMENT  BY   AGE  STATE\n\
             two   bot    x           ada  1m   waiting for room\n\
             one   bot    x           ada  2m   over budget"
        );
    }
}
