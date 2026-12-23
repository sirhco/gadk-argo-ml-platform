//! Follows a Job to its end: its states, its output and how it ended.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use runtime::Error;
use runtime::commands::{print_note, print_result};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};

use crate::job::{self, State, Status};
use crate::kubectl::{Failure, Kubectl, Patience};

/// Between two looks at a Job, and before a call that failed is tried again.
const PAUSE: Duration = Duration::from_secs(2);
/// How long the last status of a deleted pod may take to arrive.
const LAST_STATUS: Duration = Duration::from_secs(5);

/// How following a Job ended.
#[derive(Debug, PartialEq)]
pub enum End {
    /// `Done`, `Failed`, `OverBudget`, `Stopped`, `Lost` or `CannotStart`.
    State(Status),
    /// The Job or its pod was deleted before the container started.
    NeverStarted,
    /// The pod was deleted, and its last status was missed.
    Unknown,
}

/// What the watch has seen of the pod.
#[derive(Debug, Clone, Default)]
struct Seen {
    pod: Option<Value>,
    /// The pod was deleted.
    gone: bool,
    /// From now on no status is missed.
    watching: bool,
}

impl Seen {
    fn has_started(&self) -> bool {
        self.pod.as_ref().is_some_and(job::has_started)
    }

    fn is_over(&self) -> bool {
        self.gone || self.pod.as_ref().and_then(job::final_status).is_some()
    }
}

pub struct Follower<'a> {
    pub kube: &'a Kubectl,
    pub job: &'a str,
    /// How long the cluster may be out of reach.
    pub limit: Duration,
}

impl Follower<'_> {
    /// Prints each change of state to stderr and the output as the runner would, until the run is
    /// over. With `stop`, deletes the Job once no status can be missed.
    pub async fn run(&self, stop: bool) -> Result<End, Error> {
        let (tx, rx) = watch::channel(Seen::default());
        // A pod that is deleted disappears right after its last status, which only a watch delivers.
        tokio::select! {
            e = self.watch(&tx) => Err(e),
            end = self.read(rx, stop) => end,
        }
    }

    /// The Job, its pod and the events of both; `None` when there is no such Job.
    pub async fn look(&self) -> Result<Option<Look>, Failure> {
        let job = match self.kube.json(&["get", "job", self.job]).await {
            Ok(job) => job,
            Err(f) if f.is_not_found() => return Ok(None),
            Err(f) => return Err(f),
        };
        let pod = self.pod().await?;
        let mut events = Vec::new();
        for object in [Some(&job), pod.as_ref()].into_iter().flatten() {
            let uid = object["metadata"]["uid"].as_str().unwrap_or_default();
            let of = format!("--field-selector=involvedObject.uid={uid}");
            let mut list = self.kube.json(&["get", "events", &of]).await?;
            if let Value::Array(items) = list["items"].take() {
                events.extend(items);
            }
        }
        Ok(Some(Look { job, pod, events }))
    }

    async fn pod(&self) -> Result<Option<Value>, Failure> {
        let pods = self.kube.json(&["get", "pods", &self.selector()]).await?;
        let items = pods["items"].as_array();
        Ok(items.and_then(|i| job::newest(i.iter())).cloned())
    }

    fn selector(&self) -> String {
        format!("--selector={}={}", job::JOB_NAME, self.job)
    }

    /// Keeps `tx` up to date until the run is over, and then waits. Kubernetes ends every watch after
    /// a while, so this starts it again.
    async fn watch(&self, tx: &watch::Sender<Seen>) -> Error {
        let mut patience = Patience::new(self.limit);
        loop {
            let started = Instant::now();
            match self.pod().await {
                Ok(pod) => {
                    patience.worked();
                    tx.send_modify(|seen| match pod {
                        Some(pod) => seen.pod = Some(pod),
                        // Deleted while nothing watched, or not there yet.
                        None => {
                            seen.gone = seen.pod.is_some();
                            seen.watching = true;
                        }
                    });
                }
                Err(f) => {
                    if let Err(e) = patience.failed(f) {
                        return e;
                    }
                    sleep(PAUSE).await;
                    continue;
                }
            }
            if !tx.borrow().is_over() {
                self.watch_once(tx).await;
            }
            if tx.borrow().is_over() {
                return std::future::pending().await;
            }
            sleep(PAUSE.saturating_sub(started.elapsed())).await;
        }
    }

    async fn watch_once(&self, tx: &watch::Sender<Seen>) {
        let args = [
            "get",
            "pods",
            &self.selector(),
            "--watch",
            "--output-watch-events",
            "-o",
            "json",
        ];
        // The request before this one shows whether the cluster can be reached.
        let Ok(mut events) = self.kube.stream(&args) else {
            return;
        };
        while let Some(mut event) = events.json().await {
            let pod = event["object"].take();
            if pod["kind"] != "Pod" {
                continue;
            }
            tx.send_modify(|seen| {
                seen.pod = Some(pod);
                seen.gone = event["type"] == "DELETED";
                seen.watching = true;
            });
            if tx.borrow().is_over() {
                return;
            }
        }
    }

    async fn read(&self, mut rx: watch::Receiver<Seen>, stop: bool) -> Result<End, Error> {
        if stop {
            // The sender lives as long as this does.
            let _ = rx.wait_for(|seen| seen.watching || seen.is_over()).await;
            self.kube.delete_job(self.job).await?;
        }
        if let Some(end) = self.wait_for_start(&mut rx).await? {
            return Ok(end);
        }
        self.output(&mut rx).await?;
        let seen = rx.borrow().clone();
        Ok(match seen.pod.as_ref().and_then(job::final_status) {
            Some(status) => {
                print_note(format_args!("state: {status}"));
                End::State(status)
            }
            None => End::Unknown,
        })
    }

    /// Returns `None` once the container has started, or how it ended without.
    async fn wait_for_start(&self, rx: &mut watch::Receiver<Seen>) -> Result<Option<End>, Error> {
        let mut patience = Patience::new(self.limit);
        let mut shown = None;
        let mut show = |status: &Status| {
            if shown != Some(status.state) {
                print_note(format_args!("state: {status}"));
                shown = Some(status.state);
            }
        };
        loop {
            let seen = rx.borrow_and_update().clone();
            if seen.has_started() {
                if !seen.is_over() {
                    show(&Status {
                        state: State::Running,
                        detail: String::new(),
                    });
                }
                return Ok(None);
            }
            if seen.gone {
                return Ok(Some(End::NeverStarted));
            }
            match self.look().await {
                Ok(Some(look)) => {
                    patience.worked();
                    let status = look.status();
                    let started = look.pod.as_ref().is_some_and(job::has_started);
                    if status.state.exit_code().is_some() && !started {
                        show(&status);
                        return Ok(Some(End::State(status)));
                    }
                    if !started {
                        show(&status);
                    }
                }
                Ok(None) => {
                    let _ = timeout(LAST_STATUS, rx.wait_for(Seen::is_over)).await;
                    let started = rx.borrow().has_started();
                    return Ok((!started).then_some(End::NeverStarted));
                }
                Err(f) => patience.failed(f)?,
            }
            let _ = timeout(PAUSE, rx.changed()).await;
        }
    }

    /// Prints the output until the run is over. The end of the output alone does not mean that: the
    /// connection can break.
    async fn output(&self, rx: &mut watch::Receiver<Seen>) -> Result<(), Error> {
        let mut lines = Lines::default();
        let mut patience = Patience::new(self.limit);
        loop {
            // Output read after the end is complete.
            let over = rx.borrow().is_over();
            match self.read_output(rx, &mut lines).await? {
                Ok(()) if over => break,
                Ok(()) => {}
                Err(f) if f.is_not_found() => {
                    let _ = timeout(LAST_STATUS, rx.wait_for(Seen::is_over)).await;
                    break;
                }
                // Until the end, the watch notices that the cluster is out of reach.
                Err(f) if over || f.is_final() => patience.failed(f)?,
                Err(_) => {}
            }
            let _ = timeout(PAUSE, rx.wait_for(Seen::is_over)).await;
            if over {
                sleep(PAUSE).await;
            }
        }
        lines.finish()
    }

    /// Reads the output once, from where `lines` is.
    async fn read_output(
        &self,
        rx: &watch::Receiver<Seen>,
        lines: &mut Lines,
    ) -> Result<Result<(), Failure>, Error> {
        let pod = rx.borrow().pod.clone().unwrap_or_default();
        let name = pod["metadata"]["name"].as_str().unwrap_or_default();
        let since = lines.since().map(|t| format!("--since-time={t}"));
        let mut args = vec![
            "logs",
            name,
            "--container",
            job::CONTAINER,
            "--follow",
            "--timestamps",
        ];
        args.extend(since.as_deref());
        let mut stream = match self.kube.stream(&args) {
            Ok(stream) => stream,
            Err(f) => return Ok(Err(f)),
        };
        lines.start();
        while let Some(line) = stream.line().await {
            lines.add(&line)?;
        }
        Ok(stream.end().await)
    }
}

/// A Job as it is now.
pub struct Look {
    pub job: Value,
    pub pod: Option<Value>,
    pub events: Vec<Value>,
}

impl Look {
    pub fn status(&self) -> Status {
        job::status(&self.job, self.pod.as_ref(), &self.events, Timestamp::now())
    }
}

/// Prints lines with timestamps once each, however often they are read.
#[derive(Default)]
struct Lines {
    last: Option<Timestamp>,
    /// The lines of the last seconds, which the next reading brings again.
    recent: Vec<(Timestamp, String)>,
    /// Those of `recent` that this reading has not brought yet.
    expected: Vec<String>,
    /// The start of a line whose end has not come.
    rest: String,
    /// What Kubernetes said in place of the output, such as that the container is gone.
    remark: Option<String>,
}

/// Kubernetes takes whole seconds, and stdout and stderr can be slightly out of order.
const OVERLAP: SignedDuration = SignedDuration::from_secs(2);

impl Lines {
    /// From when to read.
    fn since(&self) -> Option<Timestamp> {
        let since = self.last?.checked_sub(OVERLAP).ok()?;
        Timestamp::from_second(since.as_second()).ok()
    }

    /// Begins another reading.
    fn start(&mut self) {
        self.expected = self.recent.iter().map(|(_, line)| line.clone()).collect();
        self.rest.clear();
    }

    fn add(&mut self, line: &str) -> Result<(), Error> {
        let Some(line) = line.strip_suffix('\n') else {
            line.clone_into(&mut self.rest);
            return Ok(());
        };
        if let Some(i) = self.expected.iter().position(|l| l == line) {
            self.expected.remove(i);
            return Ok(());
        }
        let Some((time, text)) = with_time(line) else {
            self.remark = Some(line.to_owned());
            return Ok(());
        };
        let last = self.last.map_or(time, |last| last.max(time));
        self.last = Some(last);
        self.recent.push((time, line.to_owned()));
        // Longer than the overlap, because `since` cuts to a whole second.
        let keep = |t: Timestamp| last.duration_since(t) <= OVERLAP + SignedDuration::from_secs(1);
        self.recent.retain(|(t, _)| keep(*t));
        print_line(text)
    }

    /// Prints a last line that has no end. Without any output, says why.
    fn finish(self) -> Result<(), Error> {
        if let (None, Some(remark)) = (self.last, &self.remark) {
            print_note(job::printable(remark));
        }
        match with_time(&self.rest) {
            Some((_, text)) if !self.expected.contains(&self.rest) => print_line(text),
            _ => Ok(()),
        }
    }
}

/// A line of the container: `--timestamps` puts the time before it.
fn with_time(line: &str) -> Option<(Timestamp, &str)> {
    let (time, text) = line.split_once(' ')?;
    Some((time.parse().ok()?, text))
}

/// Prints a line without its control characters. Log lines, which are JSON, go to stderr as with
/// the runner, and others to stdout. A container has only one output.
fn print_line(text: &str) -> Result<(), Error> {
    let text = job::printable(text);
    let is_log = text.starts_with('{')
        && serde_json::from_str::<Value>(&text)
            .is_ok_and(|v| v.get("timestamp").is_some() && v.get("level").is_some());
    if is_log {
        print_note(text);
        return Ok(());
    }
    print_result(text).map(drop)
}
