//! Follows a Job to its end: its states, its output and how it ended.

use std::pin::pin;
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
/// How long a stop waits for a watch before it deletes the Job without one. The job costs money.
const WATCH_OPENS: Duration = Duration::from_secs(10);
/// A watch that lasted this long had worked.
const WATCH_HELD: Duration = Duration::from_secs(10);
/// How long the output of a run that is over may be silent or fail.
const LAST_OUTPUT: Duration = Duration::from_secs(30);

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

/// What is known of the pod.
#[derive(Debug, Default)]
struct Seen {
    pod: Option<Value>,
    /// The pod was deleted.
    gone: bool,
    /// A stop need not wait longer: no status is missed from now on, or that cannot be had.
    ready: bool,
    /// The pod may have had a later status than the last one seen.
    missed: bool,
}

impl Seen {
    fn has_started(&self) -> bool {
        self.pod.as_ref().is_some_and(job::has_started)
    }

    /// How the run ended. Once known, it stays.
    fn final_status(&self) -> Option<Status> {
        self.pod.as_ref().and_then(job::final_status)
    }

    fn is_over(&self) -> bool {
        self.gone || self.final_status().is_some()
    }

    /// Takes in a pod, unless more is known already: the watch and single requests overtake each
    /// other.
    fn learn(&mut self, pod: Value) {
        let is_older = self.has_started() && !job::has_started(&pod);
        if self.final_status().is_none() && !is_older {
            self.pod = Some(pod);
        }
    }

    /// The pod is no longer there, and no watch has delivered its last status.
    fn lose(&mut self) {
        if self.pod.is_some() && !self.is_over() {
            self.gone = true;
            self.missed = true;
        }
    }

    /// How a Job ended whose container was never seen to start.
    fn end_without_start(&self) -> End {
        if self.missed {
            End::Unknown
        } else {
            End::NeverStarted
        }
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
    /// over. With `stop`, deletes the Job first, unless it has ended.
    ///
    /// The container's last status decides the end, and nothing overrides it. An error comes only
    /// while the run is not known to be over.
    pub async fn run(&self, stop: bool) -> Result<End, Error> {
        let seen = watch::channel(Seen::default()).0;
        // A pod that is deleted disappears right after its last status, which only a watch delivers.
        let mut watch = pin!(self.watch(&seen, stop));
        if stop {
            let mut delete = pin!(self.delete(&seen));
            tokio::select! {
                deleted = &mut delete => deleted?,
                e = &mut watch => {
                    // Without a view of the pod, the job is stopped all the same.
                    delete.await?;
                    return Err(self.told_to_stop(&e));
                }
            }
        }
        let end = tokio::select! {
            e = &mut watch => Err(e),
            end = self.read(&seen) => end,
        };
        end.map_err(|e| if stop { self.told_to_stop(&e) } else { e })
    }

    fn told_to_stop(&self, e: &Error) -> Error {
        let job = self.job;
        with_note(
            e,
            &format!("job {job} was told to stop; `lab jobs` shows whether it has"),
        )
    }

    /// Deletes the Job as soon as no status can be missed, or after a short wait.
    async fn delete(&self, seen: &watch::Sender<Seen>) -> Result<(), Error> {
        let mut rx = seen.subscribe();
        let ready = rx.wait_for(|seen| seen.ready || seen.is_over());
        let _ = timeout(self.limit.min(WATCH_OPENS), ready).await;
        if let Some(status) = seen.borrow().final_status() {
            return Err(already_ended(self.job, &status));
        }
        let mut patience = Patience::new(self.limit);
        loop {
            match self.kube.delete_job(self.job).await {
                Ok(()) => return Ok(()),
                Err(f) if f.is_not_found() => return Ok(()),
                Err(f) => {
                    let refused = f.is_final();
                    patience.failed(f).map_err(|e| {
                        let job = self.job;
                        // After a broken connection, nobody knows.
                        let note = if refused {
                            format!("job {job} is not deleted")
                        } else {
                            format!("`lab jobs` shows whether job {job} is stopping")
                        };
                        with_note(&e, &note)
                    })?;
                }
            }
            sleep(PAUSE).await;
            // It may have been this delete that ended it.
            if seen.borrow().is_over() {
                return Ok(());
            }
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

    /// Keeps `seen` up to date until the run is over, and then waits. Kubernetes ends every watch
    /// after a while, so this starts it again. When the pod cannot be watched, that is an error, but
    /// with `stop` only single requests go on: they can still see how the run ends.
    async fn watch(&self, seen: &watch::Sender<Seen>, stop: bool) -> Error {
        let mut requests = Patience::new(self.limit);
        let mut watches = Patience::watching(self.limit);
        let mut can_watch = true;
        loop {
            let started = Instant::now();
            match self.pod().await {
                Ok(pod) => {
                    requests.worked();
                    seen.send_modify(|seen| match pod {
                        Some(pod) => seen.learn(pod),
                        None => {
                            seen.lose();
                            seen.ready = true;
                        }
                    });
                }
                Err(f) => {
                    if !seen.borrow().is_over()
                        && let Err(e) = requests.failed(f)
                    {
                        return e;
                    }
                }
            }
            if can_watch && !requests.is_failing() && !seen.borrow().is_over() {
                let opened = Instant::now();
                let ended = self.watch_once(seen).await;
                if ended.is_ok() || opened.elapsed() >= WATCH_HELD {
                    watches.worked();
                }
                if let Err(f) = ended
                    && !seen.borrow().is_over()
                    && let Err(e) = watches.failed(f)
                {
                    if !stop {
                        return e;
                    }
                    print_note(format_args!("{e}\nthe job's result can be missed"));
                    can_watch = false;
                    seen.send_modify(|seen| {
                        seen.ready = true;
                        seen.missed = true;
                    });
                }
            }
            if seen.borrow().is_over() {
                return std::future::pending().await;
            }
            sleep(PAUSE.saturating_sub(started.elapsed())).await;
        }
    }

    /// Watches the pod until the watch or the run ends.
    async fn watch_once(&self, seen: &watch::Sender<Seen>) -> Result<(), Failure> {
        let args = [
            "get",
            "pods",
            &self.selector(),
            "--watch",
            "--output-watch-events",
            "-o",
            "json",
        ];
        let mut events = self.kube.stream(&args)?;
        while let Some(mut event) = events.json().await {
            let pod = event["object"].take();
            if pod["kind"] != "Pod" {
                continue;
            }
            seen.send_modify(|seen| {
                seen.learn(pod);
                seen.ready = true;
                if event["type"] == "DELETED" {
                    seen.gone = true;
                    // This was its last status.
                    seen.missed = false;
                }
            });
            if seen.borrow().is_over() {
                return Ok(());
            }
        }
        events.end().await
    }

    /// Asks once for the pod, for when the watch is silent.
    async fn refresh(
        &self,
        seen: &watch::Sender<Seen>,
        patience: &mut Patience,
    ) -> Result<(), Error> {
        match self.pod().await {
            Ok(Some(pod)) => {
                patience.worked();
                seen.send_modify(|seen| seen.learn(pod));
            }
            Ok(None) => {
                patience.worked();
                let mut rx = seen.subscribe();
                let _ = timeout(LAST_STATUS, rx.wait_for(Seen::is_over)).await;
                seen.send_modify(Seen::lose);
            }
            Err(f) if !seen.borrow().is_over() => patience.failed(f)?,
            Err(_) => {}
        }
        Ok(())
    }

    /// Follows the Job from its start to its end.
    async fn read(&self, seen: &watch::Sender<Seen>) -> Result<End, Error> {
        if let Some(end) = self.wait_for_start(seen).await? {
            return Ok(end);
        }
        let mut lines = Lines::default();
        let mut problem = match self.output(seen, &mut lines).await {
            Ok(problem) => problem,
            Err(e) if seen.borrow().is_over() => Some(e.to_string()),
            Err(e) => return Err(e),
        };
        let nothing_read = lines.last.is_none() && lines.rest.is_empty();
        if let Err(e) = lines.finish() {
            problem.get_or_insert(e.to_string());
        }
        if let Some(problem) = problem {
            let what = if nothing_read {
                "could not be read"
            } else {
                "may be incomplete"
            };
            print_note(format_args!("the output {what}: {problem}"));
        }
        self.wait_until_over(seen).await?;
        let status = seen.borrow().final_status();
        Ok(match status {
            Some(status) => {
                print_note(format_args!("state: {status}"));
                End::State(status)
            }
            None => End::Unknown,
        })
    }

    async fn wait_until_over(&self, seen: &watch::Sender<Seen>) -> Result<(), Error> {
        let mut rx = seen.subscribe();
        let mut patience = Patience::new(self.limit);
        while !seen.borrow().is_over() {
            self.refresh(seen, &mut patience).await?;
            let _ = timeout(PAUSE, rx.wait_for(Seen::is_over)).await;
        }
        Ok(())
    }

    /// Returns `None` once the container has started, or how it ended without.
    async fn wait_for_start(&self, seen: &watch::Sender<Seen>) -> Result<Option<End>, Error> {
        let mut rx = seen.subscribe();
        let mut patience = Patience::new(self.limit);
        let mut shown = None;
        let mut show = |status: &Status| {
            if shown != Some(status.state) {
                print_note(format_args!("state: {status}"));
                shown = Some(status.state);
            }
        };
        loop {
            {
                let seen = rx.borrow_and_update();
                if seen.has_started() {
                    if !seen.is_over() {
                        show(&Status {
                            state: State::Running,
                            detail: String::new(),
                        });
                    }
                    return Ok(None);
                }
                if let Some(status) = seen.final_status() {
                    show(&status);
                    return Ok(Some(End::State(status)));
                }
                if seen.gone {
                    return Ok(Some(seen.end_without_start()));
                }
            }
            match self.look().await {
                Ok(Some(look)) => {
                    patience.worked();
                    let status = look.status();
                    let started = look.pod.as_ref().is_some_and(job::has_started);
                    if let Some(pod) = look.pod {
                        seen.send_modify(|seen| seen.learn(pod));
                    }
                    if started {
                        continue;
                    }
                    show(&status);
                    if status.state.exit_code().is_some() {
                        return Ok(Some(End::State(status)));
                    }
                }
                Ok(None) => {
                    let known = |seen: &Seen| seen.is_over() || seen.has_started();
                    let _ = timeout(LAST_STATUS, rx.wait_for(known)).await;
                    if seen.borrow().pod.is_none() {
                        return Ok(Some(seen.borrow().end_without_start()));
                    }
                    // The pod can stay for a while without its Job.
                    self.refresh(seen, &mut patience).await?;
                }
                Err(f) => {
                    let known = seen.borrow().is_over() || seen.borrow().has_started();
                    if !known {
                        patience.failed(f)?;
                    }
                }
            }
            let _ = timeout(PAUSE, rx.changed()).await;
        }
    }

    /// Prints the output until the run is over, and returns why some of it may be missing. The end of
    /// the output alone does not mean that the run is over: the connection can break. An output that
    /// is refused ends this early.
    async fn output(
        &self,
        seen: &watch::Sender<Seen>,
        lines: &mut Lines,
    ) -> Result<Option<String>, Error> {
        let mut rx = seen.subscribe();
        let mut patience = Patience::new(self.limit);
        let silence = self.limit.min(LAST_OUTPUT);
        let mut over_since = None;
        let mut had_an_end = false;
        loop {
            // Output read after the end is complete.
            let over = seen.borrow().is_over();
            let failure = match self.read_output(seen, lines, silence).await? {
                Reading::Ended if over => return Ok(None),
                Reading::Ended => {
                    had_an_end = true;
                    None
                }
                Reading::Silent => {
                    let seconds = silence.as_secs();
                    return Ok(Some(format!("no more came for {seconds} seconds")));
                }
                // The container's output ended, and then the pod was deleted.
                Reading::Failed(f) if f.is_not_found() && had_an_end => return Ok(None),
                Reading::Failed(f) if f.is_final() => return Ok(Some(f.message)),
                Reading::Failed(f) => {
                    had_an_end = false;
                    Some(f)
                }
            };
            if over {
                let since = *over_since.get_or_insert_with(Instant::now);
                if let Some(f) = failure.filter(|_| since.elapsed() >= silence) {
                    return Ok(Some(f.message));
                }
                sleep(PAUSE).await;
            } else {
                self.refresh(seen, &mut patience).await?;
                let _ = timeout(PAUSE, rx.wait_for(Seen::is_over)).await;
            }
        }
    }

    /// Reads the output once, from where `lines` is. Once the run is over, a `silence` ends it, but
    /// not output that still arrives.
    async fn read_output(
        &self,
        seen: &watch::Sender<Seen>,
        lines: &mut Lines,
        silence: Duration,
    ) -> Result<Reading, Error> {
        let name = match &seen.borrow().pod {
            Some(pod) => pod["metadata"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            None => String::new(),
        };
        let since = lines.since().map(|t| format!("--since-time={t}"));
        let mut args = vec![
            "logs",
            &name,
            "--container",
            job::CONTAINER,
            "--follow",
            "--timestamps",
        ];
        args.extend(since.as_deref());
        let mut stream = match self.kube.stream(&args) {
            Ok(stream) => stream,
            Err(f) => return Ok(Reading::Failed(f)),
        };
        lines.start();
        let mut rx = seen.subscribe();
        loop {
            let had = stream.unfinished().len();
            let silent = async {
                // The sender lives as long as this does.
                let _ = rx.wait_for(Seen::is_over).await;
                sleep(silence).await;
            };
            let line = tokio::select! {
                biased;
                line = stream.line() => Some(line),
                () = silent => None,
            };
            match line {
                Some(Some(line)) => lines.add(&line)?,
                Some(None) => break,
                None if stream.unfinished().len() > had => {}
                None => {
                    lines.add(&String::from_utf8_lossy(stream.unfinished()))?;
                    return Ok(Reading::Silent);
                }
            }
        }
        Ok(match stream.end().await {
            Ok(()) => Reading::Ended,
            Err(f) => Reading::Failed(f),
        })
    }
}

/// How one reading of the output ended.
enum Reading {
    Ended,
    /// The run is over, and nothing more came.
    Silent,
    Failed(Failure),
}

/// The error of a stop that comes too late.
pub fn already_ended(name: &str, status: &Status) -> Error {
    Error::Setup(format!("job {name} has already ended: {status}"))
}

/// The same error with another line.
pub fn with_note(e: &Error, note: &str) -> Error {
    let message = format!("{e}\n{note}");
    match e.exit_code() {
        1 => Error::Setup(message),
        _ => Error::Runtime(message),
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
