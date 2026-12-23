//! The commands that use a cluster, with a script in place of `kubectl`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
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
        let deadline = Instant::now() + Duration::from_secs(30);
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

fn wait_for(c: &Cluster, name: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !c.0.path().join(name).exists() {
        assert!(Instant::now() < deadline, "no {name}: {}", c.read("calls"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Sends SIGINT once the file `name` is there.
fn interrupted(c: &Cluster, args: &[&str], name: &str) -> Ran {
    let child = c.command(args).spawn().unwrap();
    wait_for(c, name);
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
    // The machine can have a real kubectl in /usr/bin, so the PATH is only a folder without one.
    let r = c.finish(c.command(&["jobs"]).env("PATH", c.team()).spawn().unwrap());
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

const NO_OUTPUT: &str = "Error from server: Get https://10.0.0.1:10250/containerLogs: dial tcp 10.0.0.1:10250: i/o timeout";
const NO_WATCH: &str = "Error from server (Forbidden): pods is forbidden: cannot watch";

#[test]
fn an_unreadable_output_does_not_hide_how_the_run_ended() {
    let refused = r#"Error from server (Forbidden): pods "j-1" is forbidden: cannot get pods/log"#;
    for (said, quick) in [(NO_OUTPUT, false), (refused, true)] {
        let c = Cluster::new(r#"case " $* " in *" logs "*) cat said >&2; exit 1 ;; esac"#);
        c.write("said", said);
        c.write("job", job()).write("pod", ended(3, "Error"));
        let r = c.run(&["logs", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(3), "{}", r.err);
        assert!(
            r.err
                .contains("the output could not be read: kubectl: Error from server"),
            "{}",
            r.err
        );
        assert!(r.err.contains("state: over budget"), "{}", r.err);
        assert!(
            !r.err.contains("goes on") && !r.err.contains("no connection"),
            "{}",
            r.err
        );
        assert_eq!(c.calls(" logs ") == 1, quick);
    }
}

#[test]
fn a_run_is_followed_to_its_end_without_its_output() {
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*) event ADDED pod; until [ -f refused ]; do sleep 0.1; done; sleep 1; event MODIFIED ended; exec sleep 60 ;;
  *" logs "*) touch refused; echo "Error from server (Forbidden): cannot get pods/log" >&2; exit 1 ;;
esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(3, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(3), "{}", r.err);
    assert!(r.err.contains("cannot get pods/log"), "{}", r.err);
}

#[test]
fn a_job_that_cannot_be_watched_is_stopped() {
    // The watch is refused, also after the first list as kubectl does it, or keeps failing.
    for (first, said) in [
        ("", NO_WATCH),
        ("event ADDED pod;", NO_WATCH),
        ("", "Error from server: try later"),
    ] {
        let c = Cluster::new(&format!(
            r#"case " $* " in
  *" --watch "*) {first} echo "{said}" >&2; exit 1 ;;
  *" delete job "*) rm pod job ;;
  *" logs "*) echo "2026-01-01T00:00:01Z one"; exit ;;
esac"#
        ));
        c.write("job", job()).write("pod", running());
        let r = c.run(&["stop", "j", "--give-up-after", "4"]);
        assert_eq!(c.calls("delete job j "), 1, "{}", r.err);
        assert_eq!(r.code, Some(2), "{}", r.err);
        assert!(r.err.contains("result is unknown"), "{}", r.err);
        assert_eq!(
            r.err.contains("cannot watch"),
            said == NO_WATCH,
            "{}",
            r.err
        );
    }
}

#[test]
fn a_waiting_job_that_cannot_be_watched_may_have_run() {
    let c = Cluster::new(&format!(
        r#"case " $* " in
  *" --watch "*) echo "{NO_WATCH}" >&2; exit 1 ;;
  *" delete job "*) rm pod job ;;
esac"#
    ));
    let waiting = json!({"waiting": {"reason": "ContainerCreating"}});
    c.write("job", job()).write("pod", pod(&waiting));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(!r.err.contains("nothing ran"), "{}", r.err);
}

#[test]
fn a_job_that_cannot_be_watched_ends_the_following() {
    let later = "Error from server: try later";
    for (first, said, code) in [
        ("", NO_WATCH, 1),
        ("event ADDED pod;", NO_WATCH, 1),
        ("event ADDED pod;", later, 2),
    ] {
        let c = Cluster::new(&format!(
            r#"case " $* " in *" --watch "*) {first} echo "{said}" >&2; exit 1 ;; esac"#
        ));
        c.write("job", job()).write("pod", running());
        let r = c.run(&["logs", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(code), "{}", r.err);
        assert!(
            r.err.contains(said) && r.err.contains("job j goes on"),
            "{}",
            r.err
        );
        assert!(!r.err.contains("no connection"), "{}", r.err);
        assert_eq!(c.calls("delete"), 0);
    }
}

#[test]
fn a_job_that_ends_before_the_delete_is_left_alone() {
    let c = Cluster::new(
        r#"case " $* " in *" get pods "*) [ "$(count pods)" = 1 ] || cp ended pod ;; esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(0, "Completed"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, c.calls("delete")), (Some(1), 0), "{}", r.err);
    assert!(r.err.contains("already ended: done"), "{}", r.err);
}

#[test]
fn a_delete_that_fails_is_tried_again_and_then_reported() {
    let own = |refusal: &str| {
        format!(
            r#"case " $* " in *" delete job "*) if [ "$(count delete)" = 1 ]; then echo "{refusal}" >&2; exit 1; fi
  cp ended pod ;; esac"#
        )
    };
    let c = Cluster::new(&own("Error from server: try later"));
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(4, "Error"));
    // The stand-in's watch does not see the change; a look at the pod does.
    c.write("logs", "2026-01-01T00:00:01Z one\n");
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, r.out.as_str()), (Some(4), "one\n"), "{}", r.err);
    assert_eq!(c.calls("delete job"), 2);

    let c = Cluster::new(&own("Error from server (Forbidden): cannot delete"));
    c.write("job", job()).write("pod", running());
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(
        r.err.contains("cannot delete") && r.err.contains("job j is not deleted"),
        "{}",
        r.err
    );
}

#[test]
fn much_on_stderr_blocks_nothing() {
    let noise = "head -c 200000 /dev/zero | tr '\\0' x >&2";
    let c = Cluster::new(&format!(
        r#"case " $* " in
  *" logs "*) {noise}; echo "2026-01-01T00:00:01Z one"; exit ;;
  *" --watch "*) {noise}; event MODIFIED ended; exec sleep 60 ;;
esac"#
    ));
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(3, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, r.out.as_str()), (Some(3), "one\n"));
    assert!(r.err.len() < 20_000, "{}", r.err.len());
}

#[test]
fn an_output_that_does_not_end_is_left_after_a_silence() {
    // Lines, and then parts of one, come for longer than the silence may last.
    let c = Cluster::new(
        r#"case " $* " in *" logs "*)
  for i in 1 2 3; do echo "2026-01-01T00:00:0${i}Z $i"; sleep 1; done
  printf "2026-01-01T00:00:04Z "; for i in 1 2 3; do printf $i; sleep 1; done; echo
  exec sleep 60 ;; esac"#,
    );
    c.write("job", job()).write("pod", ended(0, "Completed"));
    let r = c.run(&["logs", "j", "--give-up-after", "2"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (Some(0), "1\n2\n3\n123\n"),
        "{}",
        r.err
    );
    assert!(r.err.contains("the output may be incomplete"), "{}", r.err);
    let place = |text| r.err.find(text).expect(text);
    // The state comes first, and then what the wait is for.
    assert!(
        place("state: done") < place("waiting for the rest of the output"),
        "{}",
        r.err
    );
}

#[test]
fn a_silent_watch_does_not_hide_the_end() {
    let c = Cluster::new(
        r#"case " $* " in *" --watch "*) event ADDED pod; exec sleep 60 ;; *" logs "*) cp ended pod ;; esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(3, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(3), "{}", r.err);
}

#[test]
fn an_output_that_went_with_the_pod_is_missed_aloud() {
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*)
    event ADDED pod
    until [ -f deleted ]; do sleep 0.1; done
    rm pod job; event DELETED last; exec sleep 60 ;;
  *" delete job "*) touch deleted; while [ -f pod ]; do sleep 0.1; done ;;
  *" logs "*) missing pod ;;
esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("last", ended(4, "Error"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, r.out.as_str()), (Some(4), ""), "{}", r.err);
    assert!(
        r.err.contains("the output could not be read: kubectl:"),
        "{}",
        r.err
    );
}

#[test]
fn a_job_that_cannot_be_seen_any_more_is_stopped() {
    let c = Cluster::new(
        r#"case " $* " in *" get pods "*)
  [ "$(count pods)" = 1 ] || { echo "Error from server (Forbidden): cannot list pods" >&2; exit 1; } ;; esac"#,
    );
    c.write("job", job()).write("pod", running());
    let r = c.run(&["stop", "j", "--give-up-after", "2"]);
    assert_eq!(
        (r.code, c.calls("delete job j ")),
        (Some(1), 1),
        "{}",
        r.err
    );
    assert!(r.err.contains("cannot list pods"), "{}", r.err);
    assert!(r.err.contains("job j was told to stop"), "{}", r.err);
}

#[test]
fn a_pod_that_failed_before_its_start_ends_the_following() {
    let c = Cluster::new("");
    let mut evicted = pod(&json!({"waiting": {"reason": "ContainerCreating"}}));
    evicted["status"]["phase"] = json!("Failed");
    evicted["status"]["reason"] = json!("Evicted");
    c.write("job", job()).write("pod", evicted);
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(r.err.contains("state: lost: Evicted"), "{}", r.err);
}

fn waiting() -> Value {
    pod(&json!({"waiting": {"reason": "ContainerCreating"}}))
}

fn job_with(condition: &str) -> Value {
    let mut job = job();
    job["status"] = json!({"conditions": [{"type": condition, "status": "True"}]});
    job
}

#[test]
fn a_job_that_fails_because_of_the_stop_never_ran() {
    // After the delete, the Job counts as failed for a moment. That is seen after the pod's last
    // status, or before it.
    for (seen, sent) in [
        ("until [ -f sent ]; do sleep 0.05; done; sleep 0.3;", ""),
        ("", "sleep 1;"),
    ] {
        let c = Cluster::new(&format!(
            r#"case " $* " in
  *" --watch "*)
    event ADDED pod
    until [ -f deleted ]; do sleep 0.05; done
    rm pod
    until [ -f asked ]; do sleep 0.05; done
    {sent} event DELETED last; touch sent; exec sleep 60 ;;
  *" delete job "*) touch deleted ;;
  *" get job "*) if [ -f deleted ]; then
    [ "$(count failed)" = 1 ] || missing job
    touch asked; {seen} cat failed; exit; fi ;;
esac"#
        ));
        let mut last = waiting();
        last["metadata"]["deletionTimestamp"] = json!(LONG_AGO);
        c.write("job", job()).write("failed", job_with("Failed"));
        c.write("pod", waiting()).write("last", last);
        let r = c.run(&["stop", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(0), "{seen}{sent}: {}", r.err);
        assert!(r.err.contains("nothing ran"), "{}", r.err);
        assert!(!r.err.contains("lost"), "{}", r.err);
    }
}

#[test]
fn a_job_without_a_pod_that_fails_because_of_the_stop_never_ran() {
    let c = Cluster::new(
        r#"case " $* " in
  *" delete job "*) touch deleted ;;
  *" get job "*) if [ -f deleted ]; then [ "$(count failed)" = 1 ] || missing job; cat failed; exit; fi ;;
esac"#,
    );
    c.write("job", job()).write("failed", job_with("Failed"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(
        r.err.contains("nothing ran") && !r.err.contains("lost"),
        "{}",
        r.err
    );
}

#[test]
fn a_finished_job_without_its_pod_needs_no_watch() {
    for (condition, code, state) in [("Complete", 0, "done"), ("Failed", 2, "lost")] {
        let c = Cluster::new(&format!(
            r#"case " $* " in
  *" --watch "*) echo "{NO_WATCH}" >&2; exit 1 ;;
  *" get events "*) sleep 0.5 ;;
esac"#
        ));
        c.write("job", job_with(condition));
        let r = c.run(&["logs", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(code), "{}", r.err);
        assert!(r.err.contains(&format!("state: {state}")), "{}", r.err);
        assert!(!r.err.contains("goes on"), "{}", r.err);
        let r = c.run(&["stop", "j", "--give-up-after", "4"]);
        assert_eq!((r.code, c.calls("delete")), (Some(1), 0), "{}", r.err);
        assert!(r.err.contains("already ended"), "{}", r.err);
    }
}

#[test]
fn a_run_that_ends_when_its_watch_is_refused_has_ended() {
    let c = Cluster::new(&format!(
        r#"case " $* " in
  *" --watch "*) touch refused; echo "{NO_WATCH}" >&2; exit 1 ;;
  *" get pods "*) [ ! -f refused ] || cp ended pod ;;
esac"#
    ));
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(3, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(3), "{}", r.err);
    assert!(!r.err.contains("goes on"), "{}", r.err);
}

#[test]
fn ctrl_c_after_the_end_does_not_say_that_the_job_goes_on() {
    let c = Cluster::new(r#"case " $* " in *" logs "*) touch here; exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", ended(0, "Completed"));
    let r = interrupted(&c, &["logs", "j"], "here");
    assert_eq!(r.code, Some(130), "{}", r.err);
    assert!(r.err.contains("state: done"), "{}", r.err);
    assert!(r.err.contains("job j has ended: done"), "{}", r.err);
    assert!(
        !r.err.contains("goes on") && !r.err.contains("lab stop"),
        "{}",
        r.err
    );
}

#[test]
fn ctrl_c_before_the_delete_says_that_there_was_none() {
    // The watch says nothing, so the stop waits for it.
    let c = Cluster::new(r#"case " $* " in *" --watch "*) touch here; exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", running());
    let r = interrupted(&c, &["stop", "j"], "here");
    assert_eq!((r.code, c.calls("delete")), (Some(130), 0), "{}", r.err);
    assert!(r.err.contains("job j was not told to stop"), "{}", r.err);
}

#[test]
fn a_cluster_is_not_asked_without_a_pause() {
    let ends = "event ADDED pod; exit";
    let changes = "for i in $(seq 200); do event MODIFIED pod; done; exec sleep 60";
    let refused = r#"echo "Error from server: try later" >&2; exit 1"#;
    // A look at a waiting pod has four calls, and at a running one has one.
    let cases = [
        (waiting(), "event ADDED pod; exec sleep 60", "exit"),
        (waiting(), ends, "exit"),
        (waiting(), changes, "exit"),
        (running(), ends, "exit"),
        (running(), refused, refused),
        (running(), changes, "exit"),
    ];
    let start = |(pod, watch, logs): (Value, &str, &str)| {
        let c = Cluster::new(&format!(
            r#"case " $* " in *" --watch "*) {watch} ;; *" logs "*) {logs} ;; esac"#
        ));
        c.write("job", job()).write("pod", pod);
        let child = c.command(&["logs", "j"]).spawn().unwrap();
        (c, child)
    };
    let begin = Instant::now();
    let started: Vec<_> = cases.into_iter().map(start).collect();
    std::thread::sleep(Duration::from_secs(5));
    started.iter().for_each(|(_, child)| interrupt(child));
    for (c, child) in started {
        let r = c.finish(child);
        assert_eq!(r.code, Some(130), "{}", r.err);
        // One for the context, and then every two seconds a look and a watch or an output.
        let rounds = usize::try_from(begin.elapsed().as_secs() / 2 + 2).unwrap();
        let calls = c.calls("");
        assert!(
            (3..=1 + 5 * rounds).contains(&calls),
            "{calls} calls: {}",
            r.err
        );
    }
}

#[test]
fn a_request_that_fails_does_not_keep_a_job_from_being_stopped() {
    let forbidden = r#"{ echo "Error from server (Forbidden): events" >&2; exit 1; }"#;
    for (call, fails) in [
        ("get job", r#"[ "$(count first)" != 1 ] || offline"#),
        (
            "get pods --selector=batch.kubernetes.io/job-name=j -o",
            r#"[ "$(count first)" != 1 ] || offline"#,
        ),
        ("get events", "offline"),
        ("get events", forbidden),
    ] {
        let c = Cluster::new(&format!(
            r#"case " $* " in
  *" {call} "*) {fails} ;;
  *" delete job "*) cp ended pod ;;
esac"#
        ));
        c.write("job", job())
            .write("pod", waiting())
            .write("ended", ended(4, "Error"));
        let r = c.run(&["stop", "j", "--give-up-after", "4"]);
        assert_eq!(
            (r.code, c.calls("delete job j ")),
            (Some(4), 1),
            "{call}: {}",
            r.err
        );
    }
}

/// Shell code for the reads of the Job and of its pods, without the watch.
fn reads(job: &str, pods: &str) -> String {
    format!(
        r#"case " $* " in *" --watch "*) ;; *" get job "*) {job} ;; *" get pods "*) {pods} ;; esac"#
    )
}

const REFUSE: &str =
    r#"echo "Error from server (Forbidden): $3 $4 $5 $6 is forbidden" >&2; exit 1"#;

fn of_lab(mut pod: Value) -> Value {
    pod["metadata"]["labels"]["app.kubernetes.io/managed-by"] = json!("lab");
    pod
}

/// What a stop must say that did not find out whose the job is.
fn was_not_stopped(c: &Cluster, r: &Ran, code: i32) {
    assert_eq!((r.code, c.calls("delete")), (Some(code), 0), "{}", r.err);
    for text in [
        "no delete was sent",
        "job j may go on",
        "`lab stop j` tries again",
    ] {
        assert!(r.err.contains(text), "{text}: {}", r.err);
    }
    assert!(!r.err.contains("was told to stop"), "{}", r.err);
}

#[test]
fn a_job_of_others_is_never_deleted() {
    // The label on its pod is no proof once the Job is read.
    let mut other = job();
    other["metadata"]["labels"] = json!({"app.kubernetes.io/managed-by": "Helm"});
    // When it cannot be read at first, the limit passes before it can.
    let late = r#"[ "$(count first)" != 1 ] || offline"#;
    for (first, pod, limit) in [
        ("", running(), "4"),
        ("", of_lab(running()), "4"),
        (late, running(), "1"),
    ] {
        let c = Cluster::new(&reads(first, ""));
        c.write("job", &other).write("pod", pod);
        let r = c.run(&["stop", "j", "--give-up-after", limit]);
        assert_eq!((r.code, c.calls("delete")), (Some(1), 0), "{}", r.err);
        assert!(r.err.contains("no job \"j\""), "{}", r.err);
    }
}

#[test]
fn a_delete_is_not_repeated_for_a_job_of_others() {
    // The Job is read only after the first delete has failed.
    let own = reads("[ -f tried ] || offline", "");
    let c = Cluster::new(&format!(
        r#"case " $* " in *" delete job "*) touch tried; offline ;; esac
{own}"#
    ));
    c.write("job", json!({"metadata": {"name": "j", "uid": "uid-1"}}))
        .write("pod", of_lab(running()));
    let r = c.run(&["stop", "j", "--give-up-after", "8"]);
    assert_eq!((r.code, c.calls("delete")), (Some(1), 1), "{}", r.err);
    assert!(r.err.contains("no job \"j\""), "{}", r.err);
}

#[test]
fn the_label_of_the_pod_is_enough_for_a_stop() {
    for fails in ["offline", REFUSE] {
        let own = format!(
            r#"case " $* " in *" delete job "*) cp ended pod ;; esac
{}"#,
            reads(fails, "")
        );
        let c = Cluster::new(&own);
        c.write("pod", of_lab(running()))
            .write("ended", of_lab(ended(4, "Error")));
        let r = c.run(&["stop", "j", "--give-up-after", "4"]);
        assert_eq!((r.code, c.calls("delete")), (Some(4), 1), "{}", r.err);

        // Without the label, nobody knows whose it is.
        let c = Cluster::new(&own);
        c.write("pod", running());
        let r = c.run(&["stop", "j", "--give-up-after", "3"]);
        was_not_stopped(&c, &r, 2);
    }
}

#[test]
fn a_job_that_nobody_can_read_is_not_deleted() {
    // One refusal is not the end while the other request can still work.
    for (job, pods) in [
        ("offline", "offline"),
        (REFUSE, "offline"),
        ("offline", REFUSE),
        (REFUSE, ""),
    ] {
        let c = Cluster::new(&reads(job, pods));
        let r = c.run(&["stop", "j", "--give-up-after", "3"]);
        was_not_stopped(&c, &r, 2);
        assert!(
            r.err.contains("job j cannot be read, trying again"),
            "{}",
            r.err
        );
        assert!(c.calls("get job") > 1, "{}", c.read("calls"));
    }
    let c = Cluster::new(&reads(REFUSE, REFUSE));
    let r = c.run(&["stop", "j", "--give-up-after", "3"]);
    was_not_stopped(&c, &r, 1);
    assert!(r.err.contains("is forbidden"), "{}", r.err);
    assert_eq!(c.calls("get job"), 1);
}

#[test]
fn a_job_that_is_read_late_is_stopped() {
    let c = Cluster::new(&format!(
        r#"case " $* " in *" delete job "*) cp ended pod ;; esac
{}"#,
        reads(
            r#"[ "$(count job)" -gt 2 ] || offline"#,
            r#"[ "$(count pods)" -gt 2 ] || offline"#
        )
    ));
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(4, "Error"));
    let r = c.run(&["stop", "j", "--give-up-after", "6"]);
    assert_eq!((r.code, c.calls("delete")), (Some(4), 1), "{}", r.err);
}

#[test]
fn a_pod_can_be_missed_before_the_watch_opens() {
    // The delete does not wait for the second watch, and the Job goes only after that.
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*) [ "$(count watch)" != 1 ] || offline; touch opened; exec sleep 60 ;;
  *" get job "*) [ ! -f opened ] || missing job ;;
esac"#,
    );
    c.write("job", job());
    let r = c.run(&["stop", "j", "--give-up-after", "1"]);
    assert_eq!((r.code, c.calls("delete")), (Some(2), 1), "{}", r.err);
    assert!(r.err.contains("result is unknown"), "{}", r.err);
}

#[test]
fn a_job_that_ends_behind_the_back_of_the_watch_is_left_alone() {
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*) touch watched; event ADDED running; exec sleep 60 ;;
  *" get pods "*) [ ! -f watched ] || cp ended pod ;;
esac"#,
    );
    c.write("job", job()).write("pod", running());
    c.write("running", running())
        .write("ended", ended(0, "Completed"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, c.calls("delete")), (Some(1), 0), "{}", r.err);
    assert!(r.err.contains("already ended: done"), "{}", r.err);
}

#[test]
fn a_job_that_was_never_read_is_not_said_to_go_on() {
    let c = Cluster::new(r#"case " $* " in *" get "*) offline ;; esac"#);
    let r = c.run(&["logs", "j", "--give-up-after", "3"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(r.err.contains("no connection to the cluster"), "{}", r.err);
    assert!(!r.err.contains("job j goes on;"), "{}", r.err);
    assert!(r.err.contains("is not known"), "{}", r.err);
}

#[test]
fn a_stopped_job_that_never_had_a_pod_lost_none() {
    let c = Cluster::new(&format!(
        r#"case " $* " in
  *" --watch "*) echo "{NO_WATCH}" >&2; exit 1 ;;
  *" delete job "*) rm job ;;
esac"#
    ));
    c.write("job", job());
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, c.calls("delete")), (Some(2), 1), "{}", r.err);
    assert!(r.err.contains("result is unknown"), "{}", r.err);
    assert!(!r.err.contains("the job's pod was deleted"), "{}", r.err);
}

#[test]
fn a_job_that_cannot_start_is_stopped_with_nothing_run() {
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*) event ADDED pod; until [ -f deleted ]; do sleep 0.1; done
    cp pod last; sleep 3; rm pod job; event DELETED last; exec sleep 60 ;;
  *" delete job "*) touch deleted ;;
esac"#,
    );
    without_image(&c);
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, c.calls("delete")), (Some(0), 1), "{}", r.err);
    assert!(r.err.contains("nothing ran"), "{}", r.err);
}

#[test]
fn output_that_still_comes_after_the_end_is_not_given_up() {
    // Each connection but one brings a line and breaks, for longer than a silence may last.
    let c = Cluster::new(
        r#"case " $* " in *" logs "*)
  n=$(count logs); [ "$n" = 4 ] || echo "2026-01-01T00:0$n:00Z $n"
  [ "$n" = 5 ] || { echo "error: unexpected EOF" >&2; exit 1; }; exit ;; esac"#,
    );
    c.write("job", job()).write("pod", ended(3, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "3"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (Some(3), "1\n2\n3\n5\n"),
        "{}",
        r.err
    );
    assert!(!r.err.contains("incomplete"), "{}", r.err);
}

/// Fails only the first request for the pods.
const FIRST_FAILS: &str = r#"[ "$(count pods)" != 1 ] || offline"#;

/// The Job could not make a pod long ago.
fn refused_pod(message: &str) -> Value {
    json!({"reason": "FailedCreate", "message": message, "lastTimestamp": LONG_AGO})
}

fn states(r: &Ran) -> Vec<&str> {
    r.err.lines().filter(|l| l.starts_with("state")).collect()
}

#[test]
fn a_job_can_start_until_its_pods_were_read() {
    let denied = refused_pod("admission webhook denied");
    let own = format!(
        r#"case " $* " in *" logs "*) cp ended pod ;; esac
{}"#,
        reads("", FIRST_FAILS)
    );
    let c = Cluster::new(&own);
    c.write("job", job()).write("events", &denied);
    c.write("pod", running()).write("ended", ended(3, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(3), "{}", r.err);
    assert!(!r.err.contains("cannot start"), "{}", r.err);

    let c = Cluster::new(&reads("", REFUSE));
    c.write("job", job()).write("events", &denied);
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(r.err.contains("is forbidden"), "{}", r.err);
    assert_eq!(states(&r), [""; 0], "{}", r.err);

    // Without a pod, it is true once they were read.
    for pods in ["", FIRST_FAILS] {
        let c = Cluster::new(&reads("", pods));
        c.write("job", job()).write("events", &denied);
        let r = c.run(&["logs", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(2), "{}", r.err);
        assert_eq!(
            states(&r),
            ["state: cannot start: admission webhook denied"],
            "{}",
            r.err
        );
    }
}

#[test]
fn no_state_is_shown_before_the_pods_were_read() {
    let c = Cluster::new(&format!(
        r#"case " $* " in *" logs "*) cp ended pod ;; esac
{}"#,
        reads("", FIRST_FAILS)
    ));
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(3, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(
        states(&r),
        ["state: running", "state: over budget"],
        "{}",
        r.err
    );
}

#[test]
fn a_failed_request_does_not_change_the_state() {
    // The second look fails, and the third finds the end.
    let third = r#"case "$(count pods)" in 1) ;; 2) offline ;; *) cp ended pod ;; esac"#;
    let c = Cluster::new(&reads("", third));
    c.write("job", job())
        .write("events", refused_pod("exceeded quota: q"))
        .write("ended", ended(0, "Completed"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(
        states(&r),
        ["state: waiting for room", "state: done"],
        "{}",
        r.err
    );
}

#[test]
fn a_stop_says_how_a_job_ended_only_once_its_pods_were_read() {
    let stop = |pods: &str, pod: Option<Value>| {
        let c = Cluster::new(&reads("", pods));
        c.write("job", job_with("Failed"));
        if let Some(pod) = pod {
            c.write("pod", pod);
        }
        let r = c.run(&["stop", "j", "--give-up-after", "3"]);
        assert_eq!(c.calls("delete"), 0, "{}", r.err);
        r
    };
    let r = stop(FIRST_FAILS, Some(ended(3, "Error")));
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(r.err.contains("already ended: over budget"), "{}", r.err);
    let r = stop(FIRST_FAILS, None);
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(r.err.contains("already ended: lost"), "{}", r.err);

    for (pods, code) in [(REFUSE, 1), ("offline", 2)] {
        let r = stop(pods, Some(ended(3, "Error")));
        assert_eq!(r.code, Some(code), "{}", r.err);
        assert!(!r.err.contains("lost"), "{}", r.err);
        assert!(
            r.err
                .contains("no delete was sent, because job j has ended"),
            "{}",
            r.err
        );
    }
}

/// The pod goes with its watch. `later` answers for the Job from then on.
fn without_its_pod(later: &str, pods: &str) -> Cluster {
    let c = Cluster::new(&format!(
        r#"case " $* " in
  *" --watch "*) event ADDED pod; rm pod; exit ;;
  *" logs "*) missing pod ;;
esac
{}"#,
        reads(&format!("[ -f pod ] || {{ {later}; }}"), pods)
    ));
    c.write("job", job())
        .write("pod", of_lab(running()))
        .write("complete", job_with("Complete"));
    c
}

#[test]
fn a_job_without_its_pod_is_asked_again_for_its_result() {
    let once = r#"[ "$(count gone)" != 1 ] || offline; cat complete; exit"#;
    let c = without_its_pod(once, "");
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(!r.err.contains("unknown"), "{}", r.err);

    // Not without end, also when another pod comes.
    let another = r#"[ ! -f count-gone ] || cp another pod"#;
    for (later, pods) in [
        ("count gone >&2; offline", ""),
        ("count gone >&2; offline", another),
        (REFUSE, ""),
    ] {
        let c = without_its_pod(later, pods);
        c.write("another", of_lab(running()));
        let r = c.run(&["logs", "j", "--give-up-after", "3"]);
        assert_eq!(r.code, Some(2), "{}", r.err);
        assert!(r.err.contains("result is unknown"), "{}", r.err);
        assert!(!r.err.contains("goes on"), "{}", r.err);
    }
}

#[test]
fn ctrl_c_while_a_job_without_its_pod_is_asked_again() {
    let c = without_its_pod(r#"[ "$(count gone)" = 1 ] || touch here; offline"#, "");
    let r = interrupted(&c, &["logs", "j"], "here");
    assert_eq!(r.code, Some(130), "{}", r.err);
    assert!(r.err.contains("job j or its pod was deleted"), "{}", r.err);
}

const SUBMIT: [&str; 5] = ["submit", "my-bot", "first", "--give-up-after", "4"];

#[test]
fn submitting_creates_the_job_and_then_its_files() {
    let c = Cluster::new("");
    std::fs::write(c.team().join("agents/my-bot/.env"), "KEY=secret").unwrap();
    let r = c.run(&["submit", "my-bot", "first", "--detach"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    let name = r.out.trim_end();
    assert!(
        name.starts_with("my-bot-first-") && !name.contains('\n'),
        "{name}"
    );
    assert_eq!(c.calls("get"), 0);
    let object = |n: u8| serde_json::from_str::<Value>(&c.read(&format!("created-{n}"))).unwrap();
    let (job, map) = (object(1), object(2));
    assert_eq!(
        (&job["kind"], &map["kind"]),
        (&json!("Job"), &json!("ConfigMap"))
    );
    assert_eq!(map["metadata"]["ownerReferences"][0]["uid"], "uid-1");
    assert_eq!(
        (&job["metadata"]["name"], &map["metadata"]["name"]),
        (&json!(name), &json!(name))
    );
    assert_eq!(
        job["metadata"]["annotations"]["lab/submitted-by"],
        "ada@example.com"
    );
    let items = &job["spec"]["template"]["spec"]["volumes"][0]["configMap"]["items"];
    let places: Vec<_> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap())
        .collect();
    for place in [
        "agents/my-bot/agent.yaml",
        "agents/my-bot/evals/smoke.yaml",
        "agents/my-bot/experiments/first.yaml",
        "agents/my-bot/prompts/main.yaml",
        "models.yaml",
        "tools.yaml",
    ] {
        assert!(places.contains(&place), "{place}: {places:?}");
    }
    assert!(!places.iter().any(|p| p.contains("/.")), "{places:?}");
    assert_eq!(map["binaryData"].as_object().unwrap().len(), places.len());
}

#[test]
fn submitting_follows_the_job() {
    let c = Cluster::new("");
    c.write("job", job()).write("pod", ended(3, "Error"));
    c.write("logs", "2026-01-01T00:00:01Z 2 runs\n");
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(3), "{}", r.err);
    assert!(
        r.out.starts_with("my-bot-first-") && r.out.ends_with("\n2 runs\n"),
        "{}",
        r.out
    );
}

#[test]
fn submitting_deletes_a_job_that_cannot_start() {
    let c = Cluster::new("");
    without_image(&c);
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);
}

#[test]
fn ctrl_c_removes_half_a_job_and_leaves_a_whole_one() {
    let c = Cluster::new(
        r#"case " $* " in *" create "*) if [ "$(count n)" = 2 ]; then touch here; exec sleep 60; fi ;; esac"#,
    );
    let r = interrupted(&c, &SUBMIT, "here");
    assert_eq!((r.code, r.out.as_str()), (Some(130), ""), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);

    let c = Cluster::new(r#"case " $* " in *" logs "*) touch here; exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", running());
    let r = interrupted(&c, &SUBMIT, "here");
    assert_eq!(r.code, Some(130), "{}", r.err);
    assert!(r.err.contains("lab stop my-bot-first-"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn a_config_map_that_is_refused_takes_the_job_with_it() {
    let c = Cluster::new(
        r#"case " $* " in *" create "*)
  if [ "$(count refuse)" = 2 ]; then echo "Error from server (Forbidden): configmaps is forbidden" >&2; exit 1; fi ;;
esac"#,
    );
    let r = c.run(&SUBMIT);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert!(r.err.contains("configmaps is forbidden"), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);
}

#[test]
fn a_full_quota_is_explained() {
    let c = Cluster::new(
        r#"case " $* " in *" create "*) echo "Error from server (Forbidden): exceeded quota: experiments" >&2; exit 1 ;; esac"#,
    );
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(r.err.contains("ask the operator"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

/// What `lab submit` says of a team that it must not send. It contacts nothing.
fn refused(change: impl Fn(&Path)) -> String {
    let c = Cluster::new("");
    change(&c.team());
    let r = c.run(&SUBMIT);
    assert_eq!(
        (r.code, r.out.as_str(), c.calls("")),
        (Some(1), "", 0),
        "{}",
        r.err
    );
    r.err
}

const TWO: &str = "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n";

#[test]
fn files_that_are_too_large_are_not_sent() {
    let err = refused(|team| {
        for i in 1..=6 {
            let path = team.join(format!("agents/my-bot/notes-{i}.txt"));
            std::fs::write(path, "x".repeat(i * 100_000)).unwrap();
        }
    });
    assert!(err.contains("1000000"), "{err}");
    assert!(err.contains("600000  agents/my-bot/notes-6.txt"), "{err}");
    assert!(
        err.contains("notes-2.txt") && !err.contains("notes-1.txt"),
        "{err}"
    );
}

#[test]
fn files_outside_the_team_folder_are_not_sent() {
    let set = "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n";
    let experiment = "agents/my-bot/experiments/first.yaml";
    for absolute in [false, true] {
        let err = refused(|team| {
            std::fs::write(team.join("../set.yaml"), set).unwrap();
            let path = match absolute {
                false => "../../../../set.yaml".to_owned(),
                // Inside the folder, but in the pod it is somewhere else.
                true => team
                    .join("agents/my-bot/evals/smoke.yaml")
                    .display()
                    .to_string(),
            };
            std::fs::write(team.join(experiment), format!("set: {path}\n{TWO}")).unwrap();
        });
        assert!(err.contains("outside the team folder"), "{absolute}: {err}");
    }
    let err = refused(|team| {
        let spec = "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/x: {get: {operationId: x, responses: {}}}}\n";
        std::fs::write(team.join("../spec.yaml"), spec).unwrap();
        let tools = "tools:\n  o: {type: openapi, spec: ../spec.yaml, endpoints: {live: 'http://x', test: 'http://x'}}\n";
        std::fs::write(team.join("tools.yaml"), tools).unwrap();
    });
    assert!(
        err.contains("outside the team folder") && err.contains("spec.yaml"),
        "{err}"
    );
}

#[test]
fn hidden_files_are_refused_by_every_command() {
    let set = std::include_str!("../templates/smoke.yaml");
    let spec = "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/x: {get: {operationId: x, responses: {}}}}\n";
    for hidden in ["set", "agent", "spec"] {
        let c = Cluster::new("");
        let agent = c.team().join("agents/my-bot");
        let experiment = match hidden {
            "set" => {
                std::fs::write(agent.join("evals/.smoke.yaml"), set).unwrap();
                format!("set: ../evals/.smoke.yaml\n{TWO}")
            }
            "agent" => {
                std::fs::copy(agent.join("agent.yaml"), agent.join(".alt.yaml")).unwrap();
                "set: ../evals/smoke.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b, agent: .alt.yaml}]\n".to_owned()
            }
            _ => {
                std::fs::write(c.team().join(".spec.yaml"), spec).unwrap();
                let tools = "tools:\n  o: {type: openapi, spec: .spec.yaml, endpoints: {live: 'http://x', test: 'http://x'}}\n";
                std::fs::write(c.team().join("tools.yaml"), tools).unwrap();
                format!("set: ../evals/smoke.yaml\n{TWO}")
            }
        };
        std::fs::write(agent.join("experiments/first.yaml"), experiment).unwrap();
        for args in [
            &["validate"][..],
            &["experiment", "my-bot", "first"],
            &SUBMIT,
        ] {
            let r = c.run(args);
            assert_eq!(
                (r.code, c.calls("")),
                (Some(1), 0),
                "{hidden} {args:?}: {}",
                r.err
            );
            assert!(
                r.err.contains("hidden file"),
                "{hidden} {args:?}: {}",
                r.err
            );
        }
    }
}

#[test]
fn a_variable_that_is_set_twice_is_refused() {
    let model = |key: &str| {
        format!(
            "models:\n  demo: {{provider: openai, model: m, base_url: 'http://x', api_key_env: {key}, price: {{input: 1, output: 1}}}}\n"
        )
    };
    for (key, more) in [
        (
            "GOOGLE_CLOUD_PROJECT",
            "env: {GOOGLE_CLOUD_PROJECT: s3cret}\n",
        ),
        (
            "GOOGLE_APPLICATION_CREDENTIALS",
            "google_credentials_secret: s3cret\n",
        ),
    ] {
        let err = refused(|team| {
            std::fs::write(team.join("models.yaml"), model(key)).unwrap();
            let path = team.join("cluster.yaml");
            let before = std::fs::read_to_string(&path).unwrap();
            std::fs::write(path, before + more).unwrap();
        });
        for part in [key, "models.yaml", "tools.yaml", "cluster.yaml"] {
            assert!(err.contains(part), "{part}: {err}");
        }
        assert!(!err.contains("s3cret"), "{err}");
    }
}

#[test]
fn too_many_files_are_not_sent() {
    let err = refused(|team| {
        let notes = team.join("agents/my-bot").join("n".repeat(200));
        std::fs::create_dir(&notes).unwrap();
        for i in 0..3500 {
            std::fs::write(notes.join(i.to_string()), "").unwrap();
        }
    });
    assert!(err.contains("350") && err.contains("too many"), "{err}");
}

#[test]
fn a_job_without_a_known_user_is_submitted() {
    let c = Cluster::new("");
    let script = c.read("kubectl");
    let whoami = script.lines().find(|l| l.contains("auth whoami")).unwrap();
    c.write(
        "kubectl",
        script.replace(whoami, r#"*" auth whoami "*) offline ;;"#),
    );
    let r = c.run(&["submit", "my-bot", "first", "--detach"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(
        c.read("created-1")
            .contains(r#""lab/submitted-by":"unknown""#),
        "{}",
        c.read("created-1")
    );
}

/// Shell code for the creation of a Job whose answer is lost, after `first`.
fn lost_answer(first: &str) -> String {
    format!(r#"case " $* " in *" create "*) {first}; offline ;; esac"#)
}

#[test]
fn a_job_whose_creation_was_not_confirmed_is_deleted() {
    // Unlike the answer, the Job arrived.
    let c = Cluster::new(&lost_answer("cat > job"));
    let r = c.run(&SUBMIT);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert!(r.err.contains("i/o timeout"), "{}", r.err);
    assert!(r.err.contains("job my-bot-first-"), "{}", r.err);
    assert!(r.err.contains(" is deleted"), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);

    // An answer that is not the Job is no confirmation either.
    let c = Cluster::new(r#"case " $* " in *" create "*) cat > job; echo created; exit ;; esac"#);
    let r = c.run(&SUBMIT);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);
}

#[test]
fn a_job_that_arrives_after_its_creation_failed_is_deleted() {
    let own = lost_answer("cat > late").replace(
        "esac",
        r#"*" get job "*) if [ "$(count get)" = 1 ]; then missing job; fi; cp late job ;; esac"#,
    );
    let c = Cluster::new(&own);
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1, "{}", r.err);
}

#[test]
fn a_job_that_was_not_created_is_not_deleted() {
    let c = Cluster::new(&lost_answer("true"));
    let r = c.run(&SUBMIT);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert!(r.err.contains("no job my-bot-first-"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn a_job_of_others_with_the_same_name_is_not_deleted() {
    // One that was there before, also when the answer that says so is lost.
    let exists = r#"case " $* " in *" create "*) echo 'Error from server (AlreadyExists): jobs.batch "x" already exists' >&2; exit 1 ;; esac"#;
    for (own, asks) in [(exists.to_owned(), 0), (lost_answer("true"), 1)] {
        let c = Cluster::new(&own);
        c.write("job", job());
        let r = c.run(&SUBMIT);
        assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
        assert_eq!((c.calls("delete"), c.calls("get")), (0, asks), "{}", r.err);
    }
}

#[test]
fn a_job_that_may_be_left_is_named() {
    // Nobody answers any more, or the delete is refused.
    let gone = r#"case " $* " in *" create "*|*" get "*) offline ;; esac"#;
    let refused = r#"case " $* " in
  *" create "*) if [ "$(count refuse)" = 2 ]; then offline; fi ;;
  *" delete "*) echo "Error from server (Forbidden): no delete" >&2; exit 1 ;;
esac"#;
    for (own, says, deletes) in [(gone, "i/o timeout", 0), (refused, "no delete", 1)] {
        let c = Cluster::new(own);
        let r = c.run(&SUBMIT);
        assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
        assert!(r.err.contains("`lab stop my-bot-first-"), "{}", r.err);
        assert!(r.err.contains(says), "{}", r.err);
        assert_eq!(c.calls("delete"), deletes, "{}", r.err);
    }
}

#[test]
fn a_delete_after_a_failed_submit_is_tried_again() {
    let c = Cluster::new(
        r#"case " $* " in
  *" create "*) if [ "$(count refuse)" = 2 ]; then offline; fi ;;
  *" delete "*) if [ "$(count delete)" = 1 ]; then offline; fi ;;
esac"#,
    );
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(r.err.contains(" is deleted"), "{}", r.err);
    assert_eq!(c.calls("delete"), 2);
}

#[test]
fn ctrl_c_before_there_is_a_job() {
    let c = Cluster::new("");
    let script = c.read("kubectl");
    let slow = script.replace(
        r#"*" auth whoami "*)"#,
        r#"*" auth whoami "*) touch here; exec sleep 60;"#,
    );
    assert_ne!(script, slow);
    c.write("kubectl", slow);
    let r = interrupted(&c, &SUBMIT, "here");
    assert_eq!((r.code, r.out.as_str()), (Some(130), ""), "{}", r.err);
    assert_eq!((c.calls("create"), c.calls("delete")), (0, 0));

    // While it is created.
    let c = Cluster::new(
        r#"case " $* " in *" create "*) cat > job; touch here; exec sleep 60 ;; esac"#,
    );
    let r = interrupted(&c, &SUBMIT, "here");
    assert_eq!((r.code, r.out.as_str()), (Some(130), ""), "{}", r.err);
    assert_eq!((c.calls("create"), c.calls("delete job")), (1, 1));
}

#[test]
fn a_second_ctrl_c_ends_a_delete_that_hangs() {
    let c = Cluster::new(
        r#"case " $* " in
  *" create "*) if [ "$(count n)" = 2 ]; then touch here; exec sleep 60; fi ;;
  *" delete "*) touch there; exec sleep 60 ;;
esac"#,
    );
    let child = c.command(&SUBMIT).spawn().unwrap();
    for name in ["here", "there"] {
        wait_for(&c, name);
        interrupt(&child);
    }
    let r = c.finish(child);
    assert_eq!((r.code, r.out.as_str()), (Some(130), ""), "{}", r.err);
    assert!(r.err.contains("`lab stop my-bot-first-"), "{}", r.err);
}

#[test]
fn ctrl_c_between_the_creation_and_the_following_counts() {
    use std::io::{Read as _, Write as _};
    let c = Cluster::new(r#"case " $* " in *" logs "*) exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", running());
    // `lab` cannot print the job's name while the pipe is full, so it stays between the two.
    let (mut reader, mut writer) = std::io::pipe().unwrap();
    let stdout = writer.try_clone().unwrap();
    let filler = std::thread::spawn(move || writer.write_all(&vec![b'\n'; 1 << 20]).unwrap());
    std::thread::sleep(Duration::from_millis(200));
    let child = c.command(&SUBMIT).stdout(stdout).spawn().unwrap();
    wait_for(&c, "created-2");
    std::thread::sleep(Duration::from_millis(500));
    interrupt(&child);
    std::thread::sleep(Duration::from_millis(100));
    let reading = std::thread::spawn(move || {
        let mut out = String::new();
        reader.read_to_string(&mut out).unwrap();
        out
    });
    let r = c.finish(child);
    filler.join().unwrap();
    let out = reading.join().unwrap();
    assert_eq!(r.code, Some(130), "{}", r.err);
    // On a slow machine it can come before the ConfigMap is confirmed.
    if c.calls("delete") == 0 {
        assert!(out.contains("my-bot-first-"));
        assert!(r.err.contains("goes on"), "{}", r.err);
        assert!(r.err.contains("`lab stop my-bot-first-"), "{}", r.err);
        assert!(r.err.contains("`lab logs my-bot-first-"), "{}", r.err);
    }
}

#[test]
fn a_new_job_that_someone_else_deletes_is_not_a_wrong_name() {
    // `get job` finds nothing, although it was there.
    let c = Cluster::new("");
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(r.err.contains("deleted"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

fn link(target: &str, at: impl AsRef<Path>) {
    std::os::unix::fs::symlink(target, at).unwrap();
}

/// The run record of a local run in `team`.
fn local_run(c: &Cluster, team: &Path) -> Value {
    let out = c
        .command(&["experiment", "my-bot", "first"])
        .current_dir(team)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut runs = std::fs::read_dir(team.join(".lab/reports/runs")).unwrap();
    let run = std::fs::read_to_string(runs.next().unwrap().unwrap().path()).unwrap();
    serde_json::from_str(&run).unwrap()
}

/// Submits, and fails unless a run of the files that the pod gets is a run of the team's: with the
/// same inputs and the same models. Returns the folder with the pod's files.
fn runs_as_locally(c: &Cluster) -> PathBuf {
    use base64::Engine as _;
    let r = c.run(&["submit", "my-bot", "first", "--detach"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    let object = |n: u8| serde_json::from_str::<Value>(&c.read(&format!("created-{n}"))).unwrap();
    let (job, map) = (object(1), object(2));
    let pod = c.0.path().join("pod-files");
    let items = &job["spec"]["template"]["spec"]["volumes"][0]["configMap"]["items"];
    for item in items.as_array().unwrap() {
        let path = pod.join(item["path"].as_str().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = map["binaryData"][item["key"].as_str().unwrap()]
            .as_str()
            .unwrap();
        let content = base64::engine::general_purpose::STANDARD.decode(content);
        std::fs::write(path, content.unwrap()).unwrap();
    }
    let (there, here) = (local_run(c, &pod), local_run(c, &c.team()));
    for key in ["inputs_sha256", "variants", "judge", "simulator"] {
        assert_eq!(there[key], here[key], "{key}");
    }
    pod
}

#[test]
fn what_is_sent_has_the_hash_of_a_local_run() {
    let c = Cluster::new("");
    // Links to visible files and folders of the team are sent as what they lead to, also in a team
    // folder that is hidden and reached by a link.
    let team = c.0.path().join(".teams/a");
    std::fs::create_dir(c.0.path().join(".teams")).unwrap();
    std::fs::rename(c.team(), &team).unwrap();
    link(".teams/a", c.team());
    std::fs::create_dir(team.join("shared")).unwrap();
    std::fs::write(team.join("shared/notes.txt"), "notes").unwrap();
    link("../../shared", team.join("agents/my-bot/more"));
    link("smoke.yaml", team.join("agents/my-bot/evals/again.yaml"));
    let pod = runs_as_locally(&c);
    assert!(pod.join("agents/my-bot/more/notes.txt").is_file());
}

/// Adds to the team the model `other`, and the agent folders `lib` and `parts`: the first has the
/// agents `a`, which uses `helper.yaml` beside it, and `helper`. In `parts`, `helper` has the model
/// `other`.
fn with_parts(team: &Path) {
    let models = std::fs::read_to_string(team.join("models.yaml")).unwrap();
    let other = "  other: {provider: fake, model: other, price: {input: 1, output: 1}, replies: [{text: hi}]}\n";
    std::fs::write(team.join("models.yaml"), format!("{models}{other}")).unwrap();
    let agent = team.join("agents/my-bot");
    for folder in ["lib", "parts"] {
        std::fs::create_dir(agent.join(folder)).unwrap();
    }
    for (file, content) in [
        (
            "lib/a.yaml",
            format!("name: a\n{DEMO}{}", uses("helper.yaml")),
        ),
        ("lib/helper.yaml", format!("name: helper\n{DEMO}")),
        (
            "parts/helper.yaml",
            "name: helper\nmodel: other\ninstruction: Help.\n".to_owned(),
        ),
    ] {
        std::fs::write(agent.join(file), content).unwrap();
    }
}

const DEMO: &str = "model: demo\ninstruction: Help.\n";

fn uses(file: &str) -> String {
    format!("sub_agents: [{{config_path: {file}}}]\n")
}

/// Makes `file` of the agent folder the root agent that uses `other`.
fn root(team: &Path, file: &str, other: &str) {
    let content = format!("name: my_bot\n{DEMO}{}", uses(other));
    let agent = team.join("agents/my-bot");
    std::fs::write(agent.join(file), content).unwrap();
    variants(team, "{name: a}");
}

/// Makes `first` an experiment with this variant and one of the same agent file.
fn variants(team: &Path, first: &str) {
    let second = first.replace("name: a", "name: b");
    let experiment =
        format!("set: ../evals/smoke.yaml\nmax_cost_usd: 1\nvariants: [{first}, {second}]\n");
    let path = team.join("agents/my-bot/experiments/first.yaml");
    std::fs::write(path, experiment).unwrap();
}

#[test]
fn an_agent_file_behind_a_link_is_not_sent() {
    type Change = fn(&Path, &Path);
    let cases: [(&str, &str, &str, Change); 8] = [
        ("a link", "parts/a.yaml", "lib/a.yaml", |team, agent| {
            root(team, "agent.yaml", "parts/a.yaml");
            link("../lib/a.yaml", agent.join("parts/a.yaml"));
        }),
        ("a chain", "parts/a.yaml", "lib/a.yaml", |team, agent| {
            root(team, "agent.yaml", "parts/a.yaml");
            link("b.yaml", agent.join("parts/a.yaml"));
            link("../lib/a.yaml", agent.join("parts/b.yaml"));
        }),
        ("a folder", "more/a.yaml", "lib/a.yaml", |team, agent| {
            root(team, "agent.yaml", "more/a.yaml");
            link("lib", agent.join("more"));
        }),
        (
            "below",
            "lib/helper.yaml",
            "lib/deep/helper.yaml",
            |team, agent| {
                root(team, "agent.yaml", "lib/a.yaml");
                std::fs::create_dir(agent.join("lib/deep")).unwrap();
                let from = agent.join("lib/helper.yaml");
                std::fs::rename(from, agent.join("lib/deep/helper.yaml")).unwrap();
                link("deep/helper.yaml", agent.join("lib/helper.yaml"));
            },
        ),
        ("a node", "parts/a.yaml", "lib/a.yaml", |team, agent| {
            let flow = "name: my_bot\nagent_class: Workflow\nedges: [[START, one.yaml], [one.yaml, {x: parts/a.yaml}]]\n";
            std::fs::write(agent.join("agent.yaml"), flow).unwrap();
            std::fs::write(agent.join("one.yaml"), format!("name: one\n{DEMO}")).unwrap();
            variants(team, "{name: a}");
            let path = agent.join("experiments/first.yaml");
            let experiment = std::fs::read_to_string(&path).unwrap();
            std::fs::write(path, format!("{experiment}judge: demo\n")).unwrap();
            link("../lib/a.yaml", agent.join("parts/a.yaml"));
        }),
        ("a variant", "alt.yaml", "lib/alt.yaml", |team, agent| {
            root(team, "lib/alt.yaml", "helper.yaml");
            std::fs::write(agent.join("helper.yaml"), format!("name: h\n{DEMO}")).unwrap();
            link("lib/alt.yaml", agent.join("alt.yaml"));
            variants(team, "{name: a, agent: alt.yaml}");
        }),
        ("the root", "agent.yaml", "lib/root.yaml", |team, agent| {
            root(team, "lib/root.yaml", "lib/a.yaml");
            std::fs::remove_file(agent.join("agent.yaml")).unwrap();
            link("lib/root.yaml", agent.join("agent.yaml"));
        }),
        ("both names", "b.yaml", "lib/helper.yaml", |team, agent| {
            // The file is also used by its own name, and first.
            let two = "sub_agents: [{config_path: b.yaml}, {config_path: c.yaml}]\n";
            root(team, "agent.yaml", "lib/helper.yaml");
            let own = std::fs::read_to_string(agent.join("agent.yaml")).unwrap();
            std::fs::write(agent.join("own.yaml"), own).unwrap();
            let linked = format!("name: my_bot\n{DEMO}{two}");
            std::fs::write(agent.join("linked.yaml"), linked).unwrap();
            std::fs::write(agent.join("c.yaml"), format!("name: c\n{DEMO}")).unwrap();
            link("lib/helper.yaml", agent.join("b.yaml"));
            let path = agent.join("experiments/first.yaml");
            let experiment = "set: ../evals/smoke.yaml\nmax_cost_usd: 1\nvariants: [{name: a, agent: own.yaml}, {name: b, agent: linked.yaml}]\n";
            std::fs::write(path, experiment).unwrap();
        }),
    ];
    for (case, written, leads_to, change) in cases {
        let err = refused(|team| {
            with_parts(team);
            change(team, &team.join("agents/my-bot"));
            // Without the rule for the cluster, it is a good experiment.
            let c = Cluster::new("");
            local_run(&c, team);
        });
        let line = format!("agents/my-bot/{written}: ");
        let lines: Vec<_> = err.lines().filter(|l| l.contains(": leads to ")).collect();
        assert_eq!(lines.len(), 1, "{case}: {err}");
        assert!(lines[0].contains(&line), "{case}: {err}");
        for part in [
            &format!("agents/my-bot/{leads_to}, "),
            "put the file itself in the agent folder",
        ] {
            assert!(lines[0].contains(part), "{case}: no {part}: {err}");
        }
    }
}

#[test]
fn other_links_run_in_the_cluster_as_locally() {
    let c = Cluster::new("");
    let team = c.team();
    with_parts(&team);
    root(&team, "agent.yaml", "./parts/../lib/a.yaml");
    // The agent folder, the folder of all agents and the team folder are links, and so are files
    // that refer to nothing.
    let agent = team.join("agents/my-bot");
    std::fs::create_dir(agent.join("texts")).unwrap();
    for (file, text) in [
        ("prompts/main.yaml", "main.txt"),
        ("evals/smoke.yaml", "set.txt"),
    ] {
        std::fs::rename(agent.join(file), agent.join("texts").join(text)).unwrap();
        link(&format!("../texts/{text}"), agent.join(file));
    }
    link("../../models.yaml", agent.join("notes.yaml"));
    // Nothing uses this one.
    link("../lib/a.yaml", agent.join("parts/unused.yaml"));
    let bots = team.join("bots");
    std::fs::rename(team.join("agents"), &bots).unwrap();
    std::fs::rename(bots.join("my-bot"), bots.join("real")).unwrap();
    link("real", bots.join("my-bot"));
    link("bots", team.join("agents"));
    std::fs::rename(&team, c.0.path().join("real-team")).unwrap();
    link("real-team", &team);
    let pod = runs_as_locally(&c);
    assert!(!pod.join("agents").is_symlink());
}

#[test]
fn an_agent_file_named_in_another_case_is_not_sent() {
    for (variant, file, written) in [
        ("{name: a, agent: Alt.yaml}", "alt.yaml", "Alt.yaml"),
        ("{name: a}", "agent.yaml", "Lib/a.yaml"),
    ] {
        let err = refused(|team| {
            with_parts(team);
            root(team, file, "Lib/a.yaml");
            if file == "alt.yaml" {
                root(team, file, "lib/a.yaml");
            }
            variants(team, variant);
        });
        // Where case counts, there is no such file.
        assert!(err.contains(written), "{err}");
        let ignores_case = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("cargo.TOML")
            .exists();
        if ignores_case {
            let own = format!(
                "agents/my-bot/{}, ",
                if file == "alt.yaml" {
                    file
                } else {
                    "lib/a.yaml"
                }
            );
            assert!(err.contains(&own) && err.contains("its own name"), "{err}");
        }
    }
}

#[test]
fn a_name_that_leads_elsewhere_through_a_link_is_not_sent() {
    for has_own_set in [false, true] {
        let err = refused(|team| {
            let agent = team.join("agents/my-bot");
            let shared = team.join("shared");
            std::fs::create_dir(&shared).unwrap();
            for folder in ["experiments", "evals"] {
                std::fs::rename(agent.join(folder), shared.join(folder)).unwrap();
            }
            link("../../shared/experiments", agent.join("experiments"));
            if has_own_set {
                std::fs::create_dir(agent.join("evals")).unwrap();
                let set = "name: other\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n";
                std::fs::write(agent.join("evals/smoke.yaml"), set).unwrap();
            }
        });
        assert!(!err.contains("changed"), "{has_own_set}: {err}");
        assert!(
            err.contains("smoke.yaml") && err.contains("link"),
            "{has_own_set}: {err}"
        );
    }
}

#[test]
fn limits_in_a_file_with_another_name_are_refused() {
    let err = refused(|team| {
        let path = team.join("agents/my-bot/Deploy.yaml");
        std::fs::write(path, "limits: {max_model_calls: 1}\n").unwrap();
    });
    assert!(
        err.contains("Deploy.yaml") && err.contains("must be named deploy.yaml"),
        "{err}"
    );
}

#[test]
fn a_name_in_another_case_is_not_said_to_have_changed() {
    let err = refused(|team| {
        let experiment = format!("set: ../evals/Smoke.yaml\n{TWO}");
        std::fs::write(
            team.join("agents/my-bot/experiments/first.yaml"),
            experiment,
        )
        .unwrap();
    });
    // Where case counts, there is no such file.
    assert!(
        err.contains("Smoke.yaml") && !err.contains("changed"),
        "{err}"
    );
}

#[test]
fn links_do_not_take_other_files_along() {
    let set = "name: s3cret\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n";
    for (name, target, leads_to, why) in [
        (
            "notes.txt",
            "../../../outside.txt",
            "outside.txt",
            "outside the team folder",
        ),
        ("env.txt", ".env", "agents/my-bot/.env", "hidden"),
        ("more", ".private", ".private/x", "hidden"),
        (
            "evals/smoke.yaml",
            "../../../../outside.txt",
            "outside.txt",
            "outside the team folder",
        ),
        (
            "evals/smoke.yaml",
            "../.env",
            "agents/my-bot/.env",
            "hidden",
        ),
    ] {
        let err = refused(|team| {
            let agent = team.join("agents/my-bot");
            std::fs::create_dir(agent.join(".private")).unwrap();
            for file in [
                team.join("../outside.txt"),
                agent.join(".env"),
                agent.join(".private/x"),
            ] {
                std::fs::write(file, set).unwrap();
            }
            let _ = std::fs::remove_file(agent.join(name));
            link(target, agent.join(name));
        });
        for part in [name, leads_to, why] {
            assert!(err.contains(part), "{name}: no {part}: {err}");
        }
        assert!(!err.contains("s3cret"), "{err}");
    }
}

/// The script with another answer to `auth whoami`.
fn with_whoami(c: &Cluster, answer: &str) {
    let script = c.read("kubectl");
    let whoami = script.lines().find(|l| l.contains("auth whoami")).unwrap();
    let other = script.replace(whoami, &format!(r#"*" auth whoami "*) {answer} ;;"#));
    c.write("kubectl", other);
}

#[test]
fn a_cluster_that_is_never_reached_ends_a_submit_at_once() {
    for said in [
        "error: context \"x\" does not exist",
        "Unable to connect to the server: getting credentials: exec: executable x not found",
        "error: You must be logged in to the server (Unauthorized)",
    ] {
        let fails = format!("echo '{said}' >&2; exit 1");
        let c = Cluster::new(&fails);
        with_whoami(&c, &fails);
        let started = Instant::now();
        let r = c.run(&["submit", "my-bot", "first"]);
        assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
        assert!(r.err.contains(said), "{}", r.err);
        assert!(!r.err.contains("may still be there"), "{}", r.err);
        assert_eq!((c.calls("create"), c.calls("delete")), (0, 0));
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}

#[test]
fn a_cluster_that_does_not_say_who_the_user_is_takes_jobs() {
    let no_get = r#"case " $* " in *" get job "*) echo 'Error from server (Forbidden): no get' >&2; exit 1 ;; esac"#;
    for (said, own) in [
        ("error: unknown command \"whoami\" for \"kubectl auth\"", ""),
        ("Error from server (Forbidden): no whoami", no_get),
    ] {
        let c = Cluster::new(own);
        with_whoami(&c, &format!("echo '{said}' >&2; exit 1"));
        let r = c.run(&["submit", "my-bot", "first", "--detach"]);
        assert_eq!(r.code, Some(0), "{said}: {}", r.err);
        assert!(
            c.read("created-1")
                .contains(r#""lab/submitted-by":"unknown""#)
        );
    }
}

#[test]
fn a_job_that_starts_before_it_is_deleted_goes_on() {
    // The first delete does not arrive.
    for (later, deletes, says) in [
        (running(), 1, "goes on"),
        (ended(0, "Completed"), 1, "has ended: done"),
        (waiting(), 2, " is deleted"),
    ] {
        let c = Cluster::new(
            r#"case " $* " in *" delete "*) if [ "$(count delete)" = 1 ]; then cp later pod; offline; fi ;; esac"#,
        );
        without_image(&c);
        c.write("later", later);
        let r = c.run(&SUBMIT);
        assert_eq!(r.code, Some(2), "{}", r.err);
        assert_eq!(c.calls("delete"), deletes, "{says}: {}", r.err);
        assert!(r.err.contains(says), "{says}: {}", r.err);
        if deletes == 1 {
            assert!(r.err.contains("`lab logs my-bot-first-"), "{}", r.err);
        }
    }
}

#[test]
fn a_job_that_is_being_deleted_is_not_said_to_have_ended() {
    // The first delete arrives, but its answer is lost.
    let deleted = |mut object: Value| {
        object["metadata"]["deletionTimestamp"] = json!(LONG_AGO);
        object
    };
    let is_started = "had started";
    for (case, job_later, pod_later, deletes, says) in [
        (
            "both",
            Some(deleted(job())),
            deleted(ended(4, "Error")),
            1,
            is_started,
        ),
        ("the job", Some(deleted(job())), running(), 1, is_started),
        (
            "not started",
            Some(deleted(job())),
            deleted(waiting()),
            1,
            "being deleted",
        ),
        // Without its Job, the pod has nobody to keep it.
        ("no job", None, deleted(ended(4, "Error")), 1, " is deleted"),
        // The Job must go too.
        (
            "the pod",
            Some(job()),
            deleted(ended(4, "Error")),
            2,
            " is deleted",
        ),
    ] {
        let c = Cluster::new(
            r#"case " $* " in *" delete "*) if [ "$(count delete)" = 1 ]; then cp later pod; rm job; [ ! -f job-later ] || cp job-later job; offline; fi ;; esac"#,
        );
        without_image(&c);
        c.write("later", pod_later);
        if let Some(job) = job_later {
            c.write("job-later", job);
        }
        let r = c.run(&SUBMIT);
        assert_eq!(r.code, Some(2), "{case}: {}", r.err);
        assert_eq!(c.calls("delete"), deletes, "{case}: {}", r.err);
        assert!(r.err.contains(says), "{case}: {}", r.err);
        for wrong in ["has ended", "goes on", "lab logs"] {
            assert!(!r.err.contains(wrong), "{case}: {}", r.err);
        }
    }
}

#[test]
fn a_call_that_hangs_does_not_defeat_the_limit() {
    let limit = ["--give-up-after", "3"];
    // Every request and the watch hang, as with a login that nobody sees.
    let c = Cluster::new(r#"case " $* " in *" get "*) exec sleep 60 ;; esac"#);
    let r = c.run(&[&["logs", "j"][..], &limit].concat());
    assert_eq!(r.code, Some(2), "{}", r.err);
    for says in [
        "no connection to the cluster for 3 seconds: kubectl get ",
        "no answer in 3 seconds",
        "waiting for a login",
        "whether it goes on is not known",
    ] {
        assert!(r.err.contains(says), "{says}: {}", r.err);
    }
    let r = c.run(&[&["jobs"][..], &limit].concat());
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(r.err.contains("no answer in 3 seconds"), "{}", r.err);

    // Before the first request.
    let script = c.read("kubectl");
    c.write(
        "kubectl",
        script.replace("echo laptop; exit", "exec sleep 60"),
    );
    let r = c.run(&[&["jobs"][..], &limit].concat());
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(
        r.err.contains("kubectl config current-context: no answer"),
        "{}",
        r.err
    );
}

#[test]
fn streams_that_hang_from_their_start_do_not_defeat_the_limit() {
    // Once both are open, the requests hang too.
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*) exec sleep 60 ;;
  *" logs "*) touch down; exec sleep 60 ;;
  *) [ ! -f down ] || exec sleep 60 ;;
esac"#,
    );
    c.write("job", job()).write("pod", running());
    let r = c.run(&["logs", "j", "--give-up-after", "3"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(r.err.contains("no connection to the cluster"), "{}", r.err);
    assert!(r.err.contains("job j goes on"), "{}", r.err);
}

#[test]
fn a_delete_that_hangs_ends_a_stop() {
    let c = Cluster::new(r#"case " $* " in *" delete job "*) exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", running());
    let r = c.run(&["stop", "j", "--give-up-after", "3"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(
        r.err.contains("kubectl delete job j: no answer")
            && r.err.contains("`lab jobs` shows whether job j is stopping"),
        "{}",
        r.err
    );
}

#[test]
fn a_submit_whose_first_calls_hang_creates_nothing() {
    let c = Cluster::new(r#"case " $* " in *" get "*) exec sleep 60 ;; esac"#);
    with_whoami(&c, "exec sleep 60");
    let detach = [&SUBMIT[..], &["--detach"]].concat();
    let r = c.run(&detach);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert!(r.err.contains("waiting for a login"), "{}", r.err);
    assert_eq!((c.calls("create"), c.calls("delete")), (0, 0));
}

#[test]
fn a_create_that_hangs_is_an_unconfirmed_one() {
    // What it asked for arrived, did not arrive, or nobody knows; the last is the ConfigMap's.
    let job = r#"case " $* " in *" create "*) cat > job; exec sleep 60 ;; esac"#;
    let nothing = r#"case " $* " in *" create "*) exec sleep 60 ;; esac"#;
    let unknown = r#"case " $* " in *" create "*|*" get "*) exec sleep 60 ;; esac"#;
    let map = r#"case " $* " in *" create "*) [ "$(count n)" = 1 ] || exec sleep 60 ;; esac"#;
    for (own, creates, deletes, says) in [
        (job, 1, 1, " is deleted"),
        (nothing, 1, 0, "there is no job my-bot-first-"),
        (unknown, 1, 0, "`lab stop my-bot-first-"),
        (map, 2, 1, " is deleted"),
    ] {
        let c = Cluster::new(own);
        let r = c.run(&SUBMIT);
        assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
        assert!(
            r.err.contains("kubectl create -f -: no answer"),
            "{}",
            r.err
        );
        assert!(r.err.contains(says), "{says}: {}", r.err);
        assert_eq!(
            (c.calls("create"), c.calls("delete")),
            (creates, deletes),
            "{says}: {}",
            r.err
        );
    }
}

#[test]
fn ctrl_c_during_a_cleanup_after_a_failure_counts() {
    let hangs = r#"*" delete "*) touch here; exec sleep 60 ;; esac"#;
    let no_map = format!(
        r#"case " $* " in *" create "*) if [ "$(count n)" = 2 ]; then offline; fi ;; {hangs}"#
    );
    let lost = format!(r#"case " $* " in *" create "*) cat > job; offline ;; {hangs}"#);
    let cannot_start = format!(r#"case " $* " in {hangs}"#);
    for (own, says) in [
        (no_map, "i/o timeout"),
        (lost, "i/o timeout"),
        (cannot_start, "cannot start"),
    ] {
        let c = Cluster::new(&own);
        without_image(&c);
        let r = interrupted(&c, &["submit", "my-bot", "first"], "here");
        assert_eq!(r.code, Some(130), "{says}: {}", r.err);
        assert!(r.err.contains(says), "{}", r.err);
        assert!(r.err.contains("`lab stop my-bot-first-"), "{}", r.err);
    }
}
