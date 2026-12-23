//! Follows a Job to its end: its states, its output and how it ended.
//!
//! Each source of facts has a loop of its own here and puts what it learns into `Known`, which
//! decides when to end.

use std::convert::Infallible;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use runtime::Error;
use runtime::commands::{print_note, print_result, shutdown_signal};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at};

use crate::job::{self, State};
use crate::known::{Delete, Known, Output, Task, Watch, is_of_lab};
use crate::kubectl::{Failure, Kubectl, Patience};

pub use crate::known::End;

/// From one request to the next of its kind, and before a call is tried again.
const PAUSE: Duration = Duration::from_secs(2);
/// How long the last status of a deleted pod may take to arrive.
const LAST_STATUS: Duration = Duration::from_secs(5);
/// How long a stop waits for a watch before it deletes the Job without one. The job costs money.
const WATCH_OPENS: Duration = Duration::from_secs(10);
/// A watch that lasted this long had worked.
const WATCH_HELD: Duration = Duration::from_secs(10);
/// How long the output of a run that is over may bring no new line.
const LAST_OUTPUT: Duration = Duration::from_secs(30);

pub struct Follower<'a> {
    pub kube: &'a Kubectl,
    pub job: &'a str,
    /// How long the cluster may be out of reach.
    pub limit: Duration,
}

type Facts = watch::Sender<Known>;

impl Follower<'_> {
    /// Prints each change of state to stderr and the output as the runner would, until the run is
    /// over or Ctrl-C comes, which this handles itself. With `stop`, deletes the Job first, unless it
    /// has ended. An error says what is known of the Job.
    pub async fn run(&self, stop: bool) -> Result<End, Error> {
        self.run_from(Known::default(), stop, shutdown_signal())
            .await
    }

    /// The same for `job`, which the caller has just created. `interrupt` is the caller's own, so that
    /// no Ctrl-C is lost in between.
    pub async fn run_created(
        &self,
        job: Value,
        interrupt: impl Future<Output = ()>,
    ) -> Result<End, Error> {
        let known = Known {
            job: Some(job),
            ..Known::default()
        };
        self.run_from(known, false, interrupt).await
    }

    async fn run_from(
        &self,
        known: Known,
        stop: bool,
        interrupt: impl Future<Output = ()>,
    ) -> Result<End, Error> {
        let facts = Facts::new(known);
        let task = Task {
            job: self.job,
            namespace: &self.kube.namespace,
            stop,
        };
        let sources = async {
            let interrupted = async {
                interrupt.await;
                facts.send_modify(|k| k.interrupted = true);
            };
            let delete = async {
                if stop {
                    self.delete(&facts).await;
                }
            };
            tokio::join!(
                interrupted,
                self.look(&facts, stop),
                self.watch(&facts, stop),
                delete,
                self.read(&facts, stop),
            );
            std::future::pending::<Infallible>().await
        };
        // Dropping the sources ends their calls.
        tokio::select! {
            biased;
            end = self.until_decided(&facts, &task) => end,
            never = sources => match never {},
        }
    }

    /// Shows each new state, and ends when the facts say so.
    async fn until_decided(&self, facts: &Facts, task: &Task<'_>) -> Result<End, Error> {
        let mut rx = facts.subscribe();
        let mut shown = None;
        let mut waits_since = None;
        let mut said = false;
        loop {
            {
                let known = rx.borrow_and_update();
                let decided = known.decide(task);
                let news = match &decided {
                    Some(Ok(End::State(status))) => Some(status.clone()),
                    Some(_) => None,
                    None => known.news(),
                };
                let news = news.filter(|s| shown != Some(s.state));
                // Without its events, a Job that waits for room looks like one that starts.
                let is_vague =
                    |s: &job::Status| known.events.is_none() && s.state == State::Starting;
                if let Some(status) = news.filter(|s| shown.is_none() || !is_vague(s)) {
                    print_note(format_args!("state: {status}"));
                    shown = Some(status.state);
                }
                if let Some(end) = decided {
                    return end;
                }
                if known.is_over() && known.has_output(task.stop) {
                    waits_since.get_or_insert_with(Instant::now);
                }
            }
            let long = async {
                match waits_since.filter(|_| !said) {
                    Some(since) => sleep_until(since + PAUSE).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                // The sender lives as long as this does.
                _ = rx.changed() => {}
                () = long => {
                    print_note(format_args!(
                        "waiting for the rest of the output, until {} seconds bring no more",
                        self.silence().as_secs()
                    ));
                    said = true;
                }
            }
        }
    }

    fn silence(&self) -> Duration {
        self.limit.min(LAST_OUTPUT)
    }

    /// Asks for the pod, and for the Job and the events of both until the container runs. While the
    /// watch and the output are both open, they say enough.
    async fn look(&self, facts: &Facts, stop: bool) {
        let mut rx = facts.subscribe();
        let mut patience = Patience::new(self.limit);
        while !facts.borrow().is_settled() {
            let started = Instant::now();
            if let Err(problem) = self.look_once(facts, started, stop).await {
                let is_new = !patience.is_failing();
                let message = problem.failure().message.clone();
                let given_up = match problem {
                    Problem::Failed(f) => patience.failed(f),
                    Problem::NotYet(f) => patience.failed_for_now(f),
                }
                .err();
                if is_new && given_up.is_none() && !facts.borrow().is_settled() {
                    print_note(format_args!(
                        "job {} cannot be read, trying again: {message}",
                        self.job
                    ));
                }
                let stays = given_up.is_none();
                facts.send_modify(|k| {
                    k.outages += usize::from(is_new);
                    k.cannot_look = given_up;
                });
                if !stays {
                    return;
                }
            } else {
                patience.worked();
            }
            sleep_until(started + PAUSE).await;
            let needed = |k: &Known| !k.is_watching() || k.output != Output::Open || k.must_ask_job;
            let _ = rx.wait_for(needed).await;
        }
    }

    /// With `stop`, a pod without the label counts only once the Job is known.
    async fn look_once(&self, facts: &Facts, started: Instant, stop: bool) -> Result<(), Problem> {
        let (knew_job, knew_pod, must_ask_job) = {
            let known = facts.borrow();
            (known.job.is_some(), known.pod.is_some(), known.must_ask_job)
        };
        let pod = self.pod().await;
        let runs = matches!(&pod, Ok(Some(pod)) if job::has_started(pod));
        // A stop needs the Job even when its pod cannot be read.
        let job = if knew_job && !must_ask_job && (runs || pod.is_err()) {
            None
        } else {
            Some(self.kube.json(&["get", "job", self.job]).await)
        };
        let job_gone = matches!(&job, Some(Err(f)) if f.is_not_found());
        let (job, job_failed) = match job {
            Some(Err(f)) if !job_gone => (None, Some(f)),
            job => (job.and_then(Result::ok), None),
        };
        let (pod, pod_failed) = match pod {
            Ok(pod) => (Some(pod), None),
            Err(f) => (None, Some(f)),
        };
        // The pod says enough without its Job.
        let is_proof = matches!(&pod, Some(Some(pod)) if is_of_lab(pod));
        let job_failed = job_failed.filter(|_| !is_proof || must_ask_job);
        let pod_gone = knew_pod && matches!(pod, Some(None));
        let must_ask_job = job_failed.is_some() && (must_ask_job || pod_gone);
        let both = [&job_failed, &pod_failed].map(|f| f.as_ref().is_some_and(Failure::is_final));
        let all_refused = both == [true, true];
        let problem = pod_failed.or(job_failed);
        let found = pod.as_ref().and_then(Option::as_ref);
        let events = if runs || (job.is_none() && found.is_none()) {
            None
        } else {
            self.events(job.iter().chain(found)).await
        };

        facts.send_modify(|k| {
            if !knew_job && !matches!(k.delete, Delete::Sent) {
                let of_others = job.as_ref().is_some_and(|job| !is_of_lab(job));
                // Later, a Job that is gone has been there.
                k.no_such_job = of_others || (job_gone && !k.is_recognised());
            }
            if let Some(job) = job {
                k.job = Some(job);
            }
            k.events = events;
            k.must_ask_job = must_ask_job;
            k.is_certain = problem.is_none() && !(pod_gone || job_gone);
            if let Some(Some(pod)) = pod
                && (!stop || is_proof || k.is_recognised())
            {
                k.found(pod);
            }
            if problem.is_none() {
                k.looked_at = Some(started);
                if !job_gone {
                    k.found_job();
                }
            }
        });
        if pod_gone || (job_gone && !facts.borrow().no_such_job) {
            // An open watch can still deliver the last status.
            let done =
                |k: &Known| k.is_over() || !k.is_watching() || (!knew_pod && k.pod.is_some());
            let _ = timeout(LAST_STATUS, facts.subscribe().wait_for(done)).await;
            facts.send_modify(|k| {
                if pod_gone {
                    k.lose_pod();
                }
                if job_gone {
                    k.lose_job();
                }
            });
        }
        match problem {
            None => Ok(()),
            Some(f) if stop && !all_refused && !facts.borrow().is_recognised() => {
                Err(Problem::NotYet(f))
            }
            Some(f) => Err(Problem::Failed(f)),
        }
    }

    async fn pod(&self) -> Result<Option<Value>, Failure> {
        let pods = self.kube.json(&["get", "pods", &self.selector()]).await?;
        let items = pods["items"].as_array();
        Ok(items.and_then(|i| job::newest(i.iter())).cloned())
    }

    /// The events of `objects`; `None` when they cannot be read.
    async fn events(&self, objects: impl Iterator<Item = &Value>) -> Option<Vec<Value>> {
        let mut events = Vec::new();
        for object in objects {
            let uid = object["metadata"]["uid"].as_str().unwrap_or_default();
            let of = format!("--field-selector=involvedObject.uid={uid}");
            let mut list = self.kube.json(&["get", "events", &of]).await.ok()?;
            if let Value::Array(items) = list["items"].take() {
                events.extend(items);
            }
        }
        Some(events)
    }

    fn selector(&self) -> String {
        format!("--selector={}={}", job::JOB_NAME, self.job)
    }

    /// Watches the pod until the run is over. A pod that is deleted disappears right after its last
    /// status, which only a watch delivers. Kubernetes ends every watch after a while, so this starts
    /// it again, each time after a request that worked.
    async fn watch(&self, facts: &Facts, stop: bool) {
        let mut rx = facts.subscribe();
        let mut patience = Patience::watching(self.limit);
        let mut ended_at = None;
        let mut outages = 0;
        loop {
            {
                let next = |k: &Known| k.is_over() || k.looked_at > ended_at;
                let Ok(known) = rx.wait_for(next).await else {
                    return;
                };
                if known.is_over() {
                    return;
                }
                // Without a connection, the watch was not to blame.
                if known.outages != outages {
                    outages = known.outages;
                    patience.worked();
                }
            }
            let opened = Instant::now();
            let ended = self.watch_once(facts).await;
            let now = Instant::now();
            ended_at = Some(now);
            if ended.is_ok() || opened.elapsed() >= WATCH_HELD {
                patience.worked();
            }
            let given_up = ended.err().and_then(|f| patience.failed(f).err());
            let stays = given_up.is_none();
            if let Some(e) = given_up
                .as_ref()
                .filter(|_| stop && !facts.borrow().is_over())
            {
                print_note(format_args!("{e}\nthe job's result can be missed"));
            }
            facts.send_modify(|k| {
                k.close_watch(given_up.map_or(Watch::Closed, |e| Watch::GivenUp(e, now)));
            });
            if !stays {
                return;
            }
        }
    }

    /// Watches the pod until the watch or the run ends.
    async fn watch_once(&self, facts: &Facts) -> Result<(), Failure> {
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
        facts.send_modify(|k| k.watch = Watch::Open);
        while let Some(mut event) = events.json().await {
            let pod = event["object"].take();
            if pod["kind"] != "Pod" {
                continue;
            }
            facts.send_modify(|k| k.watched(pod, event["type"] == "DELETED"));
            if facts.borrow().is_over() {
                return Ok(());
            }
        }
        events.end().await
    }

    /// Deletes the Job once it is recognised as one of lab's own, unless it is known to have ended.
    /// Waits for a watch, but not long.
    async fn delete(&self, facts: &Facts) {
        let mut rx = facts.subscribe();
        let _ = rx.wait_for(Known::may_delete).await;
        let by = Instant::now() + self.limit.min(WATCH_OPENS);
        let _ = timeout_at(by, rx.wait_for(Known::is_ready_for_delete)).await;
        // It may have ended since the last request, and the watch can be late.
        if let Ok(Ok(Some(pod))) = timeout_at(by, self.pod()).await {
            facts.send_modify(|k| k.found(pod));
        }
        let goes_on = facts.send_if_modified(|k| {
            let goes_on = k.may_delete();
            if goes_on {
                k.delete = Delete::Sending;
                k.missed |= !k.sees_all();
            }
            goes_on
        });
        if !goes_on {
            return;
        }
        let result = self.send_delete(facts).await;
        facts.send_modify(|k| k.delete = result);
    }

    async fn send_delete(&self, facts: &Facts) -> Delete {
        let job = self.job;
        let mut patience = Patience::new(self.limit);
        loop {
            let f = match self.kube.delete_job(job).await {
                Ok(()) => {
                    print_note(format_args!("job {job} was told to stop"));
                    return Delete::Sent;
                }
                Err(f) => f,
            };
            // After a broken connection, nobody knows whether an earlier one arrived.
            let is_first = !patience.is_failing();
            if f.is_not_found() {
                return Delete::Sent;
            }
            let note = if f.is_final() && is_first {
                format!("job {job} is not deleted")
            } else {
                format!("`lab jobs` shows whether job {job} is stopping")
            };
            let message = f.message.clone();
            if let Err(e) = patience.failed(f) {
                return Delete::Failed(e, note);
            }
            if is_first {
                print_note(format_args!(
                    "job {job} cannot be deleted, trying again: {message}"
                ));
            }
            sleep(PAUSE).await;
            // Its pod had the label, but the Job, read since, does not.
            if !facts.borrow().is_recognised() {
                return Delete::Unsent;
            }
            // It may have been this delete that ended it.
            if matches!(facts.borrow().end(true), Some(End::State(_))) {
                return Delete::Sent;
            }
        }
    }

    /// Prints the output once there is some, and a note when some of it may be missing.
    async fn read(&self, facts: &Facts, stop: bool) {
        let _ = facts.subscribe().wait_for(|k| k.has_output(stop)).await;
        let mut lines = Lines::default();
        let read = self.output(facts, &mut lines).await;
        let mut problem = read.unwrap_or_else(|e| Some(e.to_string()));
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
        facts.send_modify(|k| k.output = Output::Done);
    }

    /// Prints the output until the run is over, and returns why some of it may be missing. The end of
    /// the output alone does not mean that the run is over: the connection can break. An output that
    /// is refused ends this early.
    async fn output(&self, facts: &Facts, lines: &mut Lines) -> Result<Option<String>, Error> {
        let mut rx = facts.subscribe();
        let silence = self.silence();
        let mut over_since = None;
        let mut had_an_end = false;
        let mut failed = 0;
        loop {
            // Output read after the end is complete.
            let over = facts.borrow().is_over();
            let printed = lines.printed;
            facts.send_modify(|k| k.output = Output::Open);
            let reading = self.read_output(facts, lines).await?;
            facts.send_modify(|k| k.output = Output::Closed);
            let has_news = lines.printed > printed;
            let failure = match reading {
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
            failed = if failure.is_none() || has_news {
                0
            } else {
                failed + 1
            };
            if let Some(f) = failure.as_ref().filter(|_| failed == 2) {
                // A single break is normal.
                print_note(format_args!(
                    "the output cannot be read, trying again: {}",
                    f.message
                ));
            }
            if over {
                let now = Instant::now();
                let since = *over_since.get_or_insert(now);
                if has_news {
                    over_since = Some(now);
                } else if let Some(f) = failure.filter(|_| since.elapsed() >= silence) {
                    return Ok(Some(f.message));
                }
                sleep(PAUSE).await;
            } else {
                let _ = timeout(PAUSE, rx.wait_for(Known::is_over)).await;
            }
        }
    }

    /// Reads the output once, from where `lines` is. Once the run is over, a silence ends it, but
    /// not output that still arrives.
    async fn read_output(&self, facts: &Facts, lines: &mut Lines) -> Result<Reading, Error> {
        let name = match &facts.borrow().pod {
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
        let mut rx = facts.subscribe();
        loop {
            let had = stream.unfinished().len();
            let silent = async {
                // The sender lives as long as this does.
                let _ = rx.wait_for(Known::is_over).await;
                sleep(self.silence()).await;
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

/// Why a look at the Job and its pod failed.
enum Problem {
    Failed(Failure),
    /// Only one of them was refused, and a stop can still recognise the Job by the other.
    NotYet(Failure),
}

impl Problem {
    fn failure(&self) -> &Failure {
        let (Self::Failed(f) | Self::NotYet(f)) = self;
        f
    }
}

/// How one reading of the output ended.
enum Reading {
    Ended,
    /// The run is over, and nothing more came.
    Silent,
    Failed(Failure),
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
    /// How many lines were new.
    printed: usize,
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
    }

    fn add(&mut self, line: &str) -> Result<(), Error> {
        let Some(line) = line.strip_suffix('\n') else {
            line.clone_into(&mut self.rest);
            return Ok(());
        };
        self.rest.clear();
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
        self.printed += 1;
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
