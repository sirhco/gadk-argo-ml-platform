//! The commands that use a cluster, with a script in place of `kubectl`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Answers from the files `job`, `pod`, `events` and `logs` in its folder, a list or nothing when
/// one is missing. `$OWN` comes first and can answer a call itself.
const KUBECTL: &str = r#"#!/bin/sh
cd "$(dirname "$0")" || exit 9
echo "$*" >> calls; echo $$ >> pids
list() { printf '{"items":['; [ ! -f "$1" ] || cat "$1"; echo ']}'; }
missing() { echo "Error from server (NotFound): $1 not found" >&2; exit 1; }
offline() { echo "Unable to connect to the server: dial tcp: i/o timeout" >&2; exit 1; }
event() { printf '{"type":"%s","object":' "$1"; cat "$2"; echo '}'; }
count() { echo x >> "count-$1"; wc -l < "count-$1" | tr -d ' '; }
case " $* " in
  *" config current-context "*) echo laptop; exit ;;
  *" auth whoami "*) echo '{"status":{"userInfo":{"username":"ada@example.com"}}}'; exit ;;
esac
OWN
case " $* " in
  *" create "*)
    cat > body; kind=$(sed 's/.*"kind":"\(Job\|ConfigMap\)".*/\1/' body); mv body "created-$(count create)"
    echo '{"metadata":{"uid":"uid-1"}}' ;;
  *" delete job "*) ;;
  *" get job "*) [ -f job ] || missing job; cat job ;;
  *" get jobs "*) list job ;;
  *" get events "*) list events ;;
  *" --watch "*) [ ! -f pod ] || event ADDED pod; exec sleep 60 ;;
  *" get pods "*) list pod ;;
  *" logs "*) [ ! -f logs ] || cat logs ;;
  *) echo "unexpected call: $*" >&2; exit 9 ;;
esac
"#;

/// Holds the script and, in `team`, a team with the agent `my-bot`.
struct Cluster(tempfile::TempDir);

struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Cluster {
    /// `own` is shell code, a `case` on `" $* "` for most.
    fn new(own: &str) -> Self {
        // By default the name starts with a '.', as hidden files do.
        let dir = tempfile::Builder::new().prefix("lab").tempdir().unwrap();
        let program = dir.path().join("kubectl");
        std::fs::write(&program, KUBECTL.replace("OWN\n", &format!("{own}\n"))).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cluster = Self(dir);
        let team = cluster.team();
        std::fs::create_dir(&team).unwrap();
        let made = Command::new(env!("CARGO_BIN_EXE_lab"))
            .args(["new", "my-bot"])
            .current_dir(&team)
            .output();
        assert!(made.unwrap().status.success());
        let digest = "0".repeat(64);
        cluster.write(
            "team/cluster.yaml",
            format!("namespace: team-a\nimage: 'r.example/runner@sha256:{digest}'\nreports: gs://b/lab\n"),
        );
        cluster
    }

    fn team(&self) -> PathBuf {
        self.0.path().join("team")
    }

    fn write(&self, name: &str, content: impl std::fmt::Display) -> &Self {
        std::fs::write(self.0.path().join(name), content.to_string()).unwrap();
        self
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.path().join(name)).unwrap_or_default()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lab"));
        let path = format!("{}:/usr/bin:/bin", self.0.path().display());
        c.args(args)
            .current_dir(self.team())
            .env("PATH", path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run(&self, args: &[&str]) -> Ran {
        self.finish(self.command(args).spawn().unwrap())
    }

    /// Waits for the end of `child`, whose output must fit into a pipe, and of its calls.
    fn finish(&self, mut child: Child) -> Ran {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut in_time = true;
        while child.try_wait().unwrap().is_none() {
            if in_time && Instant::now() > deadline {
                in_time = false;
                // Unlike a kill, this ends its calls too.
                interrupt(&child);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let out = child.wait_with_output().unwrap();
        let ran = Ran {
            code: out.status.code(),
            out: String::from_utf8(out.stdout).unwrap(),
            err: String::from_utf8(out.stderr).unwrap(),
        };
        assert!(in_time, "no end: {}\n{}", ran.out, ran.err);
        self.has_no_process();
        ran
    }

    /// Fails when a call goes on after its command has ended.
    fn has_no_process(&self) {
        let pids = self.read("pids").lines().collect::<Vec<_>>().join(",");
        if pids.is_empty() {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let ps = Command::new("ps")
                .args(["-o", "pid=,args=", "-p", &pids])
                .output();
            let left = String::from_utf8(ps.unwrap().stdout).unwrap();
            if left.is_empty() {
                return;
            }
            assert!(Instant::now() < deadline, "still there: {left}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn calls(&self, part: &str) -> usize {
        self.read("calls")
            .lines()
            .filter(|l| l.contains(part))
            .count()
    }
}

const LONG_AGO: &str = "2026-01-01T00:00:00Z";

fn job() -> Value {
    json!({"metadata": {
        "name": "j", "uid": "uid-1", "creationTimestamp": LONG_AGO,
        "labels": {"app.kubernetes.io/managed-by": "lab"},
    }})
}

fn pod(state: &Value) -> Value {
    json!({
        "kind": "Pod",
        "metadata": {"name": "j-1", "uid": "uid-2", "creationTimestamp": LONG_AGO,
            "labels": {"batch.kubernetes.io/job-name": "j"}},
        "status": {
            "phase": "Pending",
            "conditions": [{"type": "PodScheduled", "status": "True", "lastTransitionTime": LONG_AGO}],
            "containerStatuses": [{"name": "runner", "state": state}],
        },
    })
}

fn running() -> Value {
    pod(&json!({"running": {"startedAt": LONG_AGO}}))
}

fn ended(code: i64, reason: &str) -> Value {
    pod(&json!({"terminated": {"exitCode": code, "reason": reason, "startedAt": LONG_AGO}}))
}

#[test]
fn a_finished_job_gives_its_output_and_exit_code() {
    for (code, reason, want) in [(0, "Completed", 0), (3, "Error", 3), (137, "OOMKilled", 2)] {
        let c = Cluster::new("");
        let log = r#"{"timestamp":"t","level":"INFO","message":"m"}"#;
        c.write("job", job()).write("pod", ended(code, reason));
        c.write("logs", format!("2026-01-01T00:00:01.5Z 2 runs\n2026-01-01T00:00:02Z {log}\n2026-01-01T00:00:03Z {{\"a\": 1}}\n"));
        let r = c.run(&["logs", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(want), "{}", r.err);
        assert_eq!(r.out, "2 runs\n{\"a\": 1}\n");
        assert!(
            r.err.starts_with("context laptop, namespace team-a\n"),
            "{}",
            r.err
        );
        assert!(r.err.contains(&format!("\n{log}\n")), "{}", r.err);
        assert_eq!(r.err.contains("OOMKilled"), code == 137, "{}", r.err);
        assert_eq!(
            c.calls("--context laptop --namespace team-a"),
            c.calls("") - 1
        );
    }
}

#[test]
fn a_broken_connection_repeats_no_line() {
    // The first watch and the first output end while the run goes on.
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*)
    if [ "$(count watch)" = 1 ]; then event ADDED pod; exit; fi
    cp ended pod; event MODIFIED pod; exec sleep 60 ;;
  *" logs "*)
    case "$(count logs)" in
      1) printf '2026-01-01T00:00:01Z one\n2026-01-01T00:00:05.1Z two\n2026-01-01T00:00:05.2Z thr'; exit 1 ;;
      *) printf '2026-01-01T00:00:05.1Z two\n2026-01-01T00:00:05.2Z three\n2026-01-01T00:00:06Z four' ;;
    esac; exit ;;
esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(4, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (Some(4), "one\ntwo\nthree\nfour\n"),
        "{}",
        r.err
    );
    assert!(
        c.read("calls")
            .contains("--since-time=2026-01-01T00:00:03Z"),
        "{}",
        c.read("calls")
    );
    let states: Vec<_> = r.err.lines().filter(|l| l.starts_with("state")).collect();
    assert_eq!(states, ["state: running", "state: stopped"]);
}

#[test]
fn a_cluster_out_of_reach_ends_the_following() {
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*) event ADDED pod; touch down; exit ;;
  *) [ ! -f down ] || offline ;;
esac"#,
    );
    c.write("job", job()).write("pod", running());
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(
        r.err
            .contains("no connection to the cluster for 4 seconds: kubectl: Unable"),
        "{}",
        r.err
    );
    assert!(r.err.contains("job j goes on"), "{}", r.err);
}

/// A pod that has waited long for an image that is not there.
fn without_image(c: &Cluster) {
    let waiting = json!({"waiting": {"reason": "ErrImagePull", "message": "not\nfound"}});
    c.write("job", job()).write("pod", pod(&waiting));
}

#[test]
fn a_job_that_cannot_start_ends_the_following() {
    let c = Cluster::new("");
    without_image(&c);
    let r = c.run(&["logs", "j"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(
        r.err
            .contains("state: cannot start: ErrImagePull: not found"),
        "{}",
        r.err
    );
    assert_eq!(c.calls("delete"), 0);
}

fn interrupt(child: &Child) {
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status();
    assert!(sent.unwrap().success());
}

/// Sends SIGINT once the file `name` is there.
fn interrupted(c: &Cluster, args: &[&str], name: &str) -> Ran {
    let child = c.command(args).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !c.0.path().join(name).exists() {
        assert!(Instant::now() < deadline, "no {name}: {}", c.read("calls"));
        std::thread::sleep(Duration::from_millis(20));
    }
    interrupt(&child);
    c.finish(child)
}

#[test]
fn stopping_waits_for_the_last_status() {
    // The pod disappears with its last status, and then the Job.
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*)
    event ADDED pod
    until [ -f deleted ]; do sleep 0.1; done
    rm pod job; event DELETED last; exec sleep 60 ;;
  *" delete job "*) touch deleted ;;
  *" logs "*) echo "2026-01-01T00:00:01Z one"; [ -f pod ] || echo "unable to retrieve container logs"; exit ;;
esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("last", ended(4, "Error"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, r.out.as_str()), (Some(4), "one\n"), "{}", r.err);
    assert_eq!(c.calls("delete job j --cascade=foreground --wait=false"), 1);
}

#[test]
fn a_job_that_never_started_is_stopped_with_nothing_run() {
    // Without a pod, and with one that Kubernetes gives an exit code although it never ran.
    let own = r#"case " $* " in
  *" --watch "*)
    [ -f pod ] || exec sleep 60
    event ADDED pod
    until [ -f deleted ]; do sleep 0.1; done
    rm pod; event DELETED last; exec sleep 60 ;;
  *" delete job "*) touch deleted; rm job ;;
esac"#;
    for with_pod in [false, true] {
        let c = Cluster::new(own);
        c.write("job", job());
        if with_pod {
            let mut last =
                pod(&json!({"terminated": {"exitCode": 137, "reason": "ContainerStatusUnknown"}}));
            last["metadata"]["deletionTimestamp"] = json!(LONG_AGO);
            last["status"]["phase"] = json!("Failed");
            c.write(
                "pod",
                pod(&json!({"waiting": {"reason": "ContainerCreating"}})),
            )
            .write("last", last);
        }
        let r = c.run(&["stop", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(0), "{with_pod}: {}", r.err);
        assert!(r.err.contains("nothing ran"), "{}", r.err);
    }
}

#[test]
fn a_missed_last_status_is_an_unknown_result() {
    let c = Cluster::new(
        r#"case " $* " in *" --watch "*) event ADDED pod; rm pod job; exit ;; *" logs "*) missing pod ;; esac"#,
    );
    c.write("job", job()).write("pod", running());
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(r.err.contains("result is unknown"), "{}", r.err);
}

#[test]
fn only_unfinished_jobs_of_lab_can_be_stopped() {
    let c = Cluster::new("");
    c.write("job", job()).write("pod", ended(0, "Completed"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("already ended: done"), "{}", r.err);
    c.write("job", json!({"metadata": {"name": "j", "uid": "uid-1"}}));
    for command in ["stop", "logs"] {
        let r = c.run(&[command, "j"]);
        assert_eq!(r.code, Some(1));
        assert!(r.err.contains("no job \"j\""), "{}", r.err);
    }
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn a_cluster_that_refuses_is_a_setup_error() {
    let c = Cluster::new(
        r#"echo "error: You must be logged in to the server (Unauthorized)" >&2; exit 1"#,
    );
    let r = c.run(&["jobs"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("You must be logged in"), "{}", r.err);
    std::fs::remove_file(c.0.path().join("kubectl")).unwrap();
    let r = c.run(&["jobs"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("kubectl is not on the PATH"), "{}", r.err);
}

#[test]
fn ctrl_c_leaves_a_job_alone() {
    let c = Cluster::new(r#"case " $* " in *" logs "*) touch here; exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", running());
    let r = interrupted(&c, &["logs", "j"], "here");
    assert_eq!(r.code, Some(130), "{}", r.err);
    assert!(
        r.err.contains("goes on") && r.err.contains("lab stop j"),
        "{}",
        r.err
    );
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn ctrl_c_ends_a_call_that_hangs() {
    let c = Cluster::new(r#"touch here; exec sleep 60"#);
    for args in [&["jobs"][..], &["logs", "j"], &["stop", "j"]] {
        let args = [args, &["--context", "other"]].concat();
        let r = interrupted(&c, &args, "here");
        assert_eq!(r.code, Some(130), "{args:?}: {}", r.err);
        std::fs::remove_file(c.0.path().join("here")).unwrap();
    }
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn ctrl_c_while_a_job_stops_does_not_say_that_it_goes_on() {
    let c = Cluster::new(
        r#"case " $* " in *" delete job "*) touch here ;; *" logs "*) exec sleep 60 ;; esac"#,
    );
    c.write("job", job()).write("pod", running());
    let r = interrupted(&c, &["stop", "j"], "here");
    assert_eq!(r.code, Some(130), "{}", r.err);
    assert!(
        r.err.contains("`lab jobs` shows whether job j is stopping"),
        "{}",
        r.err
    );
    assert!(!r.err.contains("goes on"), "{}", r.err);
}

#[test]
fn nothing_from_the_cluster_controls_the_terminal() {
    const HOSTILE: &str = "a\u{1b}[2J\t  b\r\u{7}\u{202e}\u{200b}c";
    const HARMLESS: &str = "a[2J\t  bc";
    let c = Cluster::new("");
    c.write("job", job()).write("pod", ended(0, "Completed"));
    // The last line has no end.
    let time = "2026-01-01T00:00:01Z";
    let log = |text| format!(r#"{{"timestamp":"t","level":"INFO","message":"{text}"}}"#);
    let output = format!(
        "{time} {HOSTILE}\n{time} {}\n{time} {HOSTILE}",
        log("\u{202e}m")
    );
    c.write("logs", output);
    let r = c.run(&["logs", "j"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert_eq!(r.out, format!("{HARMLESS}\n{HARMLESS}\n"));
    assert!(r.err.contains(&format!("\n{}\n", log("m"))), "{:?}", r.err);

    // What Kubernetes says in place of the output.
    c.write("logs", format!("{HOSTILE}\n"));
    let r = c.run(&["logs", "j"]);
    assert_eq!((r.code, r.out.as_str()), (Some(0), ""));
    assert!(r.err.contains(&format!("\n{HARMLESS}\n")), "{:?}", r.err);

    let c = Cluster::new("cat said >&2; exit 1");
    c.write("said", format!("{HOSTILE}\nsecond"));
    let r = c.run(&["jobs", "--context", "other"]);
    assert_eq!(r.code, Some(1));
    assert!(
        r.err.ends_with(&format!("kubectl: {HARMLESS}\nsecond\n")),
        "{:?}",
        r.err
    );
}

#[test]
fn a_container_that_the_cluster_adds_does_not_count() {
    let c = Cluster::new("");
    let mut pod = ended(3, "Error");
    let other = json!({"name": "a-proxy", "state": {"running": {"startedAt": LONG_AGO}}});
    let all = pod["status"]["containerStatuses"].as_array_mut().unwrap();
    all.insert(0, other);
    c.write("job", job()).write("pod", pod);
    let r = c.run(&["logs", "j"]);
    assert_eq!(r.code, Some(3), "{}", r.err);
    assert_eq!(c.calls("logs j-1 --container runner "), 1);
}

#[test]
fn another_context_reaches_every_call() {
    let c = Cluster::new("");
    c.write("job", job()).write("pod", ended(0, "Completed"));
    let r = c.run(&["logs", "j", "--context", "other"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(
        r.err.starts_with("context other, namespace team-a\n"),
        "{}",
        r.err
    );
    assert_eq!(c.calls("--context other --namespace team-a"), c.calls(""));
}

#[test]
fn jobs_are_listed() {
    let c = Cluster::new("");
    let r = c.run(&["jobs"]);
    assert_eq!((r.code, r.out.as_str()), (Some(0), ""), "{}", r.err);
    c.write("job", job()).write("pod", running());
    let r = c.run(&["jobs"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(
        r.out.starts_with("NAME  AGENT") && r.out.contains("running"),
        "{}",
        r.out
    );
}

#[test]
fn a_team_without_a_cluster_is_told_so() {
    let c = Cluster::new("");
    std::fs::remove_file(c.team().join("cluster.yaml")).unwrap();
    let r = c.run(&["jobs"]);
    assert_eq!((r.code, c.calls("")), (Some(1), 0));
    assert!(r.err.contains("docs/CLUSTER.md"), "{}", r.err);
}

#[test]
fn a_broken_link_is_a_problem_with_the_file() {
    let c = Cluster::new("");
    let file = c.team().join("cluster.yaml");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("nowhere", &file).unwrap();
    let r = c.run(&["jobs"]);
    assert_eq!((r.code, c.calls("")), (Some(1), 0));
    assert!(r.err.contains("cluster.yaml"), "{}", r.err);
    assert!(!r.err.contains("docs/CLUSTER.md"), "{}", r.err);
}
