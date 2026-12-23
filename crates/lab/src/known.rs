//! What is known of a Job that `lab` follows, and what follows from it. No input or output.

use jiff::Timestamp;
use runtime::Error;
use serde_json::Value;
use tokio::time::Instant;

use crate::job::{self, State, Status};

/// How following a Job ended.
#[derive(Debug, PartialEq)]
pub enum End {
    /// `Done`, `Failed`, `OverBudget`, `Stopped`, `Lost` or `CannotStart`.
    State(Status),
    /// The Job or its pod was deleted before the container started.
    NeverStarted,
    /// The Job or its pod was deleted, and its last status was missed.
    Unknown,
    /// Ctrl-C came first. The text says what is known of the Job.
    Interrupted(String),
}

/// What `lab` was asked to do.
pub struct Task<'a> {
    pub job: &'a str,
    pub namespace: &'a str,
    /// Delete the Job first.
    pub stop: bool,
}

/// The watch of the pod.
#[derive(Debug, Default)]
pub enum Watch {
    #[default]
    Closed,
    /// It runs, but has not shown a pod.
    Open,
    /// It has shown the pod, so it will also show its last status.
    Delivering,
    /// It is not tried again, since then.
    GivenUp(Error, Instant),
}

/// The output of the container.
#[derive(Debug, Default, PartialEq)]
pub enum Output {
    #[default]
    Closed,
    Open,
    /// All of it has been printed, or a note says why not.
    Done,
}

/// The delete of a stop.
#[derive(Debug, Default)]
pub enum Delete {
    #[default]
    Unsent,
    /// There is no answer yet.
    Sending,
    Sent,
    /// Given up. The text says what that means for the Job.
    Failed(Error, String),
}

/// The facts. The watch, single requests, the output, the delete and Ctrl-C each add theirs, in any
/// order, and `decide` alone says what they mean.
#[derive(Debug, Default)]
pub struct Known {
    pub job: Option<Value>,
    pub job_gone: bool,
    /// There was no such Job from the start, or `lab` did not make it.
    pub no_such_job: bool,
    pub pod: Option<Value>,
    pub pod_gone: bool,
    /// The pod is gone, and the Job has not yet answered how it ended.
    pub must_ask_job: bool,
    /// The pod may have had a later status than the last one seen, or there may have been a pod.
    pub missed: bool,
    /// Those of the last request; `None` when it failed or had nothing to ask about. They only
    /// explain a state.
    pub events: Option<Vec<Value>>,
    /// When the last requests began that worked.
    pub looked_at: Option<Instant>,
    /// The last requests worked and found what was there before.
    pub is_certain: bool,
    /// How many times requests began to fail.
    pub outages: usize,
    /// Requests are refused, or have failed for too long.
    pub cannot_look: Option<Error>,
    pub watch: Watch,
    pub output: Output,
    pub delete: Delete,
    pub interrupted: bool,
}

impl Known {
    /// Whether the container ever ran.
    pub fn has_started(&self) -> bool {
        self.pod.as_ref().is_some_and(job::has_started)
    }

    /// How the pod ended. Once known, it stays.
    fn final_status(&self) -> Option<Status> {
        self.pod.as_ref().and_then(job::final_status)
    }

    /// The pod has ended or is gone.
    pub fn is_over(&self) -> bool {
        self.pod_gone || self.final_status().is_some()
    }

    /// Requests have nothing more to find out.
    pub fn is_settled(&self) -> bool {
        self.final_status().is_some() || (self.pod_gone && !self.must_ask_job)
    }

    fn status(&self) -> Status {
        let job = self.job.as_ref().unwrap_or(&Value::Null);
        let events = self.events.as_deref().unwrap_or_default();
        job::status(job, self.pod.as_ref(), events, Timestamp::now())
    }

    /// How the Job itself says that it ended.
    fn job_status(&self) -> Option<Status> {
        let mut status = job::status(self.job.as_ref()?, None, &[], Timestamp::now());
        if self.looked_at.is_none() {
            // It says that the pod is gone.
            status.detail.clear();
        }
        matches!(status.state, State::Done | State::Lost).then_some(status)
    }

    /// The Job says that it ended, without a delete, and no pod is known that says more.
    fn has_ended_by_itself(&self) -> bool {
        (self.pod_gone || self.pod.is_none())
            && matches!(self.delete, Delete::Unsent)
            && self.job_status().is_some()
    }

    /// Takes in a pod, unless more is known already: the watch and requests overtake each other.
    fn learn(&mut self, pod: Value) {
        let is_older = self.has_started() && !job::has_started(&pod);
        if self.final_status().is_none() && !is_older {
            self.pod = Some(pod);
        }
    }

    /// A request found this pod.
    pub fn found(&mut self, pod: Value) {
        if !self.pod_gone {
            self.learn(pod);
        }
    }

    /// The watch showed this pod. With `deleted`, that was its last status.
    pub fn watched(&mut self, pod: Value, deleted: bool) {
        self.watch = Watch::Delivering;
        self.learn(pod);
        if deleted {
            self.pod_gone = true;
            self.missed = false;
        }
    }

    /// The pod is gone, and the watch has not delivered its last status.
    pub fn lose_pod(&mut self) {
        if !self.is_over() {
            self.pod_gone = true;
            self.missed = true;
        }
    }

    /// The Job is gone. Only a watch would have shown a pod that came and went.
    pub fn lose_job(&mut self) {
        self.job_gone = true;
        if self.pod.is_none() && !self.is_watching() {
            self.missed = true;
        }
    }

    /// The watch has ended. It may never have opened, and until it does, a pod can come and go.
    pub fn close_watch(&mut self, now: Watch) {
        self.watch = now;
        self.missed |= self.pod.is_none();
    }

    /// Requests found the Job. Without a delete, a pod that had come would still be there.
    pub fn found_job(&mut self) {
        if self.pod.is_none() && matches!(self.delete, Delete::Unsent) {
            self.missed = false;
        }
    }

    pub fn is_watching(&self) -> bool {
        matches!(self.watch, Watch::Open | Watch::Delivering)
    }

    /// Whether the watch and the output do not say enough. Either can hang from its start, so an open
    /// watch counts only once it has shown the pod.
    pub fn needs_requests(&self) -> bool {
        !matches!(self.watch, Watch::Delivering) || self.output != Output::Open || self.must_ask_job
    }

    /// No status of the pod can be missed from now on.
    pub fn sees_all(&self) -> bool {
        self.looked_at.is_some()
            && match self.watch {
                Watch::Delivering => true,
                Watch::Open => self.pod.is_none(),
                Watch::Closed | Watch::GivenUp(..) => false,
            }
    }

    /// The Job is one of lab's own. The label on its pod is enough while the Job cannot be read.
    pub fn is_recognised(&self) -> bool {
        match &self.job {
            Some(job) => is_of_lab(job),
            None => self.pod.as_ref().is_some_and(is_of_lab),
        }
    }

    /// Whether a stop that may delete the Job has nothing to wait for.
    pub fn is_ready_for_delete(&self) -> bool {
        let without_watch = self.looked_at.is_some() && matches!(self.watch, Watch::GivenUp(..));
        self.sees_all() || without_watch || self.cannot_look.is_some() || self.is_over()
    }

    /// A stop deletes only a Job of lab's own, and only when it is not known to have ended.
    pub fn may_delete(&self) -> bool {
        let has_ended = matches!(self.end(true), Some(End::State(_)));
        // Before the pods were read, how it ended is not known, but that it did is.
        let has_ended = has_ended || self.has_ended_by_itself();
        self.is_recognised() && !self.no_such_job && !has_ended
    }

    /// Whether to read the output. A stop reads it after the delete.
    pub fn has_output(&self, stop: bool) -> bool {
        let may_read = match self.delete {
            Delete::Sent => true,
            Delete::Unsent => !stop,
            Delete::Sending | Delete::Failed(..) => self.is_over(),
        };
        self.has_started() && may_read
    }

    /// How the run ended; `None` while that is not known.
    pub fn end(&self, stop: bool) -> Option<End> {
        if let Some(status) = self.final_status() {
            return Some(End::State(status));
        }
        if self.pod_gone && !self.missed && !self.has_started() {
            return Some(End::NeverStarted);
        }
        if self.pod_gone || self.pod.is_none() {
            // Without a pod, only the Job says how it ended. It also fails because of the delete.
            let by_itself = matches!(self.delete, Delete::Unsent);
            let ended = self
                .job_status()
                .filter(|s| by_itself || s.state == State::Done);
            // Until the pod could be looked for, it may still be there with its exit code and its
            // output. A stop needs neither of a Job that is done.
            let was_looked_for = self.pod_gone || self.looked_at.is_some();
            let is_enough = |s: &Status| was_looked_for || (stop && s.state == State::Done);
            if let Some(status) = ended.filter(is_enough) {
                return Some(End::State(status));
            }
        }
        if self.pod_gone && self.must_ask_job && self.cannot_look.is_none() {
            return None;
        }
        if self.pod_gone || (self.job_gone && self.pod.is_none()) {
            return Some(if self.missed || self.has_started() {
                End::Unknown
            } else {
                End::NeverStarted
            });
        }
        // Otherwise the pod may have come or started since.
        let is_current = self.is_certain || matches!(self.watch, Watch::Delivering);
        let status = self.status();
        let cannot_start = status.state == State::CannotStart && !self.has_started();
        (cannot_start && is_current && !stop).then_some(End::State(status))
    }

    /// Whether the command ends now, and how. Asked after every new fact.
    pub fn decide(&self, task: &Task<'_>) -> Option<Result<End, Error>> {
        let (job, stop) = (task.job, task.stop);
        if self.no_such_job {
            return Some(Err(Error::Setup(format!(
                "no job {job:?} in namespace {}; `lab jobs` lists them",
                task.namespace
            ))));
        }
        let end = self.end(stop);
        let answered = match (&self.delete, &end) {
            (Delete::Unsent, Some(End::State(status))) if stop => {
                return Some(Err(Error::Setup(format!(
                    "job {job} has already ended: {status}"
                ))));
            }
            (Delete::Unsent, _) if stop && !self.is_recognised() && self.cannot_look.is_some() => {
                let note = format!(
                    "no delete was sent, because it is not known whether `lab` made job {job}\n\
                     job {job} may go on; `lab stop {job}` tries again"
                );
                return self.cannot_look.as_ref().map(|e| Err(with_note(e, &note)));
            }
            // Until then, the pods may still be read.
            (Delete::Unsent, _)
                if stop && self.has_ended_by_itself() && self.cannot_look.is_some() =>
            {
                let note = format!(
                    "no delete was sent, because job {job} has ended; `lab logs {job}` shows how"
                );
                return self.cannot_look.as_ref().map(|e| Err(with_note(e, &note)));
            }
            (Delete::Failed(..), Some(End::State(_))) | (Delete::Sent, _) => true,
            (Delete::Failed(e, note), _) => return Some(Err(with_note(e, note))),
            (Delete::Unsent | Delete::Sending, _) => !stop,
        };
        let is_printed = !self.has_started() || self.output == Output::Done;
        if self.interrupted && !(end.is_some() && answered && is_printed) {
            let text = self.when_interrupted(task, end.as_ref());
            return Some(Ok(End::Interrupted(text)));
        }
        if !answered {
            return None;
        }
        if end.is_some() {
            return end.filter(|_| is_printed).map(Ok);
        }
        if let Some(e) = &self.cannot_look {
            let note = if stop {
                format!("job {job} was told to stop; `lab jobs` shows whether it has")
            } else {
                self.going_on(job)
            };
            return Some(Err(with_note(e, &note)));
        }
        match &self.watch {
            // The run may have ended since the last request before that.
            Watch::GivenUp(e, at) if !stop && self.looked_at >= Some(*at) => {
                Some(Err(with_note(e, &self.going_on(job))))
            }
            _ => None,
        }
    }

    /// What is true of a Job whose end is not known.
    fn going_on(&self, job: &str) -> String {
        let how = if self.job.is_none() && self.pod.is_none() {
            format!("`lab` did not stop job {job}, and whether it goes on is not known")
        } else if self.pod.is_none() && self.job_status().is_some() {
            format!("job {job} has ended")
        } else if self.status().state == State::Stopping {
            format!("job {job} is stopping")
        } else if self.is_certain {
            format!("job {job} goes on")
        } else {
            format!("job {job} goes on, as far as is known")
        };
        format!("{how}; `lab logs {job}` follows it")
    }

    fn when_interrupted(&self, task: &Task<'_>, end: Option<&End>) -> String {
        let job = task.job;
        match (end, &self.delete) {
            (Some(End::State(status)), _) => {
                format!("job {job} has ended: {status}; `lab` did not wait for all of its output")
            }
            (_, Delete::Unsent) if task.stop => format!("job {job} was not told to stop"),
            _ if !task.stop && (end.is_some() || self.pod_gone) => {
                format!("job {job} or its pod was deleted")
            }
            // The request may still have been on its way.
            _ if task.stop => format!(
                "`lab jobs` shows whether job {job} is stopping; `lab logs {job}` follows it"
            ),
            _ => format!("{}, and `lab stop {job}` stops it", self.going_on(job)),
        }
    }

    /// The state to show while the command goes on; `None` when it is not known.
    pub fn news(&self) -> Option<Status> {
        if self.pod_gone && self.final_status().is_none() {
            return None;
        }
        // Whether a Job without a pod has ended depends on more, and until the pods were read, there
        // may be one.
        let is_unclear =
            self.job.is_none() || self.looked_at.is_none() || self.job_status().is_some();
        if self.pod.is_none() && is_unclear {
            return None;
        }
        let status = self.status();
        let is_known = status.state.exit_code().is_some() || status.state == State::Stopping;
        if self.has_started() && !is_known {
            return Some(Status {
                state: State::Running,
                detail: String::new(),
            });
        }
        Some(status)
    }
}

/// Whether `lab` made this Job, or the Job of this pod.
pub fn is_of_lab(object: &Value) -> bool {
    object["metadata"]["labels"][job::MANAGED_BY] == "lab"
}

/// The same error with another line.
fn with_note(e: &Error, note: &str) -> Error {
    let message = format!("{e}\n{note}");
    match e.exit_code() {
        1 => Error::Setup(message),
        _ => Error::Runtime(message),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    const LOGS: Task<'_> = Task {
        job: "j",
        namespace: "n",
        stop: false,
    };
    const STOP: Task<'_> = Task { stop: true, ..LOGS };

    fn job(condition: &str) -> Value {
        json!({
            "metadata": {"labels": {"app.kubernetes.io/managed-by": "lab"}},
            "status": {"conditions": [{"type": condition, "status": "True"}]},
        })
    }

    fn pod(state: &Value) -> Value {
        let at = "2026-01-01T00:00:00Z";
        json!({"status": {
            "conditions": [{"type": "PodScheduled", "status": "True", "lastTransitionTime": at}],
            "containerStatuses": [{"name": "runner", "state": state}],
        }})
    }

    fn waiting() -> Value {
        pod(&json!({"waiting": {"reason": "ContainerCreating"}}))
    }

    fn running() -> Value {
        pod(&json!({"running": {"startedAt": "2026-01-01T00:00:00Z"}}))
    }

    fn ended(code: u8) -> Value {
        let at = "2026-01-01T00:00:00Z";
        pod(&json!({"terminated": {"exitCode": code, "startedAt": at}}))
    }

    /// A Job, and its pod if there is one, that a request and an open watch have shown.
    fn seen(pod: Option<Value>) -> Known {
        let mut k = Known {
            job: Some(job("")),
            looked_at: Some(Instant::now()),
            is_certain: true,
            events: Some(Vec::new()),
            watch: Watch::Open,
            ..Known::default()
        };
        if let Some(pod) = pod {
            k.watched(pod, false);
        }
        k
    }

    fn sent(mut k: Known) -> Known {
        k.delete = Delete::Sent;
        k
    }

    fn printed(mut k: Known) -> Known {
        k.output = Output::Done;
        k
    }

    fn refused() -> Error {
        Error::Setup("refused".to_owned())
    }

    /// The decision in short: a state, a kind of end, the exit code and text of an error, or `-`.
    fn decided(k: &Known, task: &Task<'_>) -> String {
        match k.decide(task) {
            None => "-".to_owned(),
            Some(Ok(End::State(status))) => status.state.to_string(),
            Some(Ok(End::NeverStarted)) => "never started".to_owned(),
            Some(Ok(End::Unknown)) => "unknown".to_owned(),
            Some(Ok(End::Interrupted(text))) => format!("130 {text}"),
            Some(Err(e)) => format!("{} {e}", e.exit_code()),
        }
    }

    #[test]
    fn the_last_status_of_the_container_decides() {
        let mut troubled = printed(seen(Some(ended(3))));
        troubled.pod_gone = true;
        troubled.missed = true;
        troubled.job_gone = true;
        troubled.cannot_look = Some(refused());
        troubled.watch = Watch::GivenUp(refused(), Instant::now());
        troubled.interrupted = true;
        assert_eq!(decided(&troubled, &LOGS), "over budget");
        troubled.delete = Delete::Failed(refused(), "not deleted".to_owned());
        assert_eq!(decided(&troubled, &STOP), "over budget");
        troubled.delete = Delete::Sending;
        troubled.interrupted = false;
        assert_eq!(decided(&troubled, &STOP), "-");
        // Its output comes first.
        assert_eq!(decided(&seen(Some(ended(0))), &LOGS), "-");
        assert_eq!(decided(&sent(seen(Some(ended(4)))), &STOP), "-");
        assert_eq!(
            decided(&printed(sent(seen(Some(ended(4))))), &STOP),
            "stopped"
        );
    }

    #[test]
    fn a_pod_that_is_gone_leaves_what_the_watch_and_the_job_say() {
        for (last, by_watch, condition, logs, stop) in [
            (waiting(), true, "", "never started", "never started"),
            (waiting(), true, "Failed", "never started", "never started"),
            (waiting(), false, "", "unknown", "unknown"),
            (waiting(), false, "Failed", "lost", "unknown"),
            (running(), true, "", "unknown", "unknown"),
            (running(), false, "", "unknown", "unknown"),
            (running(), false, "Complete", "done", "done"),
        ] {
            let k = || {
                let mut k = printed(seen(Some(last.clone())));
                k.job = Some(job(condition));
                if by_watch {
                    k.watched(last.clone(), true);
                }
                // Too late: the watch knows better.
                k.lose_pod();
                k.found(ended(0));
                k
            };
            let case = format!("{last} {by_watch} {condition}");
            assert_eq!(decided(&k(), &LOGS), logs, "{case}");
            assert_eq!(decided(&sent(k()), &STOP), stop, "{case}");
        }
    }

    #[test]
    fn without_a_pod_the_job_decides() {
        for (condition, gone, watched, logs, stop) in [
            ("Complete", false, true, "done", "done"),
            ("Failed", false, true, "lost", "-"),
            ("", false, true, "-", "-"),
            ("", true, true, "never started", "never started"),
            ("Failed", true, true, "lost", "never started"),
            ("", true, false, "unknown", "unknown"),
        ] {
            let k = || {
                let mut k = seen(None);
                k.job = Some(job(condition));
                if !watched {
                    k.watch = Watch::Closed;
                }
                if gone {
                    k.lose_job();
                }
                k
            };
            let case = format!("{condition} {gone} {watched}");
            assert_eq!(decided(&k(), &LOGS), logs, "{case}");
            assert_eq!(decided(&sent(k()), &STOP), stop, "{case}");
        }
        // The pod can stay for a while without its Job.
        let mut k = seen(Some(waiting()));
        k.lose_job();
        assert_eq!(decided(&k, &LOGS), "-");
    }

    #[test]
    fn a_pod_can_come_and_go_without_a_watch() {
        for (delete, end) in [(Delete::Unsent, "never started"), (Delete::Sent, "unknown")] {
            let mut k = seen(None);
            k.delete = delete;
            k.close_watch(Watch::Closed);
            k.found_job();
            k.watch = Watch::Open;
            k.lose_job();
            assert_eq!(decided(&k, &LOGS), end);
        }
    }

    #[test]
    fn a_stop_deletes_unless_the_job_has_ended_or_does_not_exist() {
        let mut finished = seen(None);
        finished.job = Some(job("Complete"));
        for k in [seen(Some(ended(0))), finished] {
            assert!(!k.may_delete());
            assert_eq!(
                decided(&k, &STOP).get(..27),
                Some("1 job j has already ended: ")
            );
        }
        // Even when the pod cannot be read.
        let finished = Known {
            job: Some(job("Failed")),
            ..Known::default()
        };
        assert!(!finished.may_delete());
        assert_eq!(decided(&finished, &LOGS), "-");

        let none = Known {
            no_such_job: true,
            ..Known::default()
        };
        assert!(!none.may_delete());
        assert!(decided(&none, &STOP).starts_with("1 no job \"j\" in namespace n"));

        let mut unread = Known {
            job: Some(job("")),
            ..Known::default()
        };
        assert!(unread.may_delete() && !unread.is_ready_for_delete());
        unread.cannot_look = Some(refused());
        let mut unwatched = seen(Some(running()));
        unwatched.watch = Watch::GivenUp(refused(), Instant::now());
        let mut gone = seen(Some(waiting()));
        gone.lose_pod();
        for k in [unread, unwatched, gone, seen(None), seen(Some(running()))] {
            assert!(k.may_delete() && k.is_ready_for_delete(), "{k:?}");
            // It is on its way, whatever else is known.
            assert_eq!(decided(&k, &STOP), "-");
        }
        let mut silent = seen(None);
        silent.found(running());
        assert!(!silent.is_ready_for_delete());
    }

    #[test]
    fn a_stop_deletes_only_what_it_recognises() {
        let labelled = || {
            let mut pod = running();
            pod["metadata"] = job("")["metadata"].take();
            pod
        };
        for (job, pod, may) in [
            (Some(job("")), None, true),
            (Some(job("")), Some(running()), true),
            (None, Some(labelled()), true),
            (Some(json!({})), Some(labelled()), false),
            (None, Some(running()), false),
            (None, None, false),
        ] {
            let mut k = Known {
                job,
                pod,
                ..Known::default()
            };
            assert_eq!(k.may_delete(), may, "{k:?}");
            assert_eq!(decided(&k, &STOP), "-");
            k.cannot_look = Some(refused());
            let says = decided(&k, &STOP);
            assert_eq!(
                says.starts_with("1 refused\nno delete was sent"),
                !may,
                "{says}"
            );
        }
    }

    #[test]
    fn before_the_pods_were_read_only_the_job_counts() {
        let old = "2026-01-01T00:00:00Z";
        let unread = |condition: &str| {
            let mut job = job(condition);
            job["metadata"]["creationTimestamp"] = json!(old);
            let denied =
                json!({"reason": "FailedCreate", "message": "denied", "lastTimestamp": old});
            Known {
                job: Some(job),
                events: Some(vec![denied]),
                ..Known::default()
            }
        };
        let read = |condition: &str| Known {
            looked_at: Some(Instant::now()),
            is_certain: true,
            ..unread(condition)
        };
        for (condition, before, after, stop_before, stop_after) in [
            ("", "-", "cannot start", "-", "-"),
            (
                "Failed",
                "-",
                "lost",
                "-",
                "1 job j has already ended: lost",
            ),
            (
                "Complete",
                "-",
                "done",
                "1 job j has already ended: done",
                "1 job j has already ended: done",
            ),
        ] {
            let k = unread(condition);
            assert!(k.news().is_none(), "{condition}");
            assert_eq!(decided(&k, &LOGS), before, "{condition}");
            let says = decided(&k, &STOP);
            assert!(says.starts_with(stop_before), "{condition}: {says}");
            assert_eq!(k.may_delete(), condition.is_empty());

            let k = read(condition);
            assert_eq!(decided(&k, &LOGS), after, "{condition}");
            let says = decided(&k, &STOP);
            assert!(says.starts_with(stop_after), "{condition}: {says}");
            assert_eq!(k.may_delete(), condition.is_empty());
        }
        let mut k = unread("Failed");
        k.interrupted = true;
        assert_eq!(decided(&k, &STOP), "130 job j was not told to stop");
        // The Job has failed, but its pod still runs.
        let mut k = read("Failed");
        k.found(running());
        assert!(k.may_delete());
    }

    #[test]
    fn a_pod_that_cannot_start_is_known_from_a_request_or_the_watch() {
        let stuck = pod(&json!({"waiting": {"reason": "ErrImagePull", "message": "m"}}));
        let mut k = seen(Some(stuck));
        k.is_certain = false;
        assert_eq!(decided(&k, &LOGS), "cannot start");
        // It may have started since.
        k.close_watch(Watch::Closed);
        assert_eq!(decided(&k, &LOGS), "-");
        k.is_certain = true;
        assert_eq!(decided(&k, &LOGS), "cannot start");
    }

    #[test]
    fn a_result_is_unknown_only_once_the_job_was_asked() {
        for last in [running(), waiting()] {
            for task in [LOGS, STOP] {
                let mut k = printed(seen(Some(last.clone())));
                if task.stop {
                    k = sent(k);
                }
                k.must_ask_job = true;
                k.lose_pod();
                assert!(!k.is_settled());
                assert_eq!(decided(&k, &task), "-");
                let mut given_up = k;
                given_up.cannot_look = Some(refused());
                assert_eq!(decided(&given_up, &task), "unknown");
                let mut answered = given_up;
                answered.cannot_look = None;
                answered.must_ask_job = false;
                assert!(answered.is_settled());
                assert_eq!(decided(&answered, &task), "unknown");
                answered.job = Some(job("Complete"));
                assert_eq!(decided(&answered, &task), "done");
            }
        }
    }

    #[test]
    fn trouble_ends_only_what_is_not_known_to_be_over() {
        let mut k = seen(Some(running()));
        k.is_certain = false;
        k.cannot_look = Some(refused());
        assert_eq!(
            decided(&k, &LOGS),
            "1 refused\njob j goes on, as far as is known; `lab logs j` follows it"
        );
        assert!(decided(&sent(k), &STOP).starts_with("1 refused\njob j was told to stop"));

        let mut k = seen(Some(running()));
        k.watch = Watch::GivenUp(refused(), Instant::now());
        // The last request is older.
        assert_eq!(decided(&k, &LOGS), "-");
        k.looked_at = Some(Instant::now());
        assert_eq!(
            decided(&k, &LOGS),
            "1 refused\njob j goes on; `lab logs j` follows it"
        );
        assert_eq!(decided(&sent(k), &STOP), "-");

        let mut k = seen(Some(running()));
        k.delete = Delete::Failed(refused(), "job j is not deleted".to_owned());
        assert_eq!(decided(&k, &STOP), "1 refused\njob j is not deleted");

        let k = Known {
            job: Some(job("Complete")),
            cannot_look: Some(refused()),
            ..Known::default()
        };
        assert!(decided(&k, &LOGS).contains("job j has ended;"));
    }

    #[test]
    fn ctrl_c_says_only_what_is_known() {
        let mut stopping = seen(Some(running()));
        stopping.job = Some(json!({"metadata": {"deletionTimestamp": "2026-01-01T00:00:00Z"}}));
        let mut doubtful = seen(Some(running()));
        doubtful.is_certain = false;
        let mut lost = seen(Some(running()));
        lost.lose_pod();
        for (mut k, task, says) in [
            (seen(Some(running())), LOGS, "job j goes on; "),
            (doubtful, LOGS, "job j goes on, as far as is known; "),
            (stopping, LOGS, "job j is stopping; "),
            (
                Known::default(),
                LOGS,
                "`lab` did not stop job j, and whether",
            ),
            (seen(Some(ended(0))), LOGS, "job j has ended: done; "),
            (lost, LOGS, "job j or its pod was deleted"),
            (Known::default(), STOP, "job j was not told to stop"),
            (seen(Some(running())), STOP, "job j was not told to stop"),
            (
                sent(seen(Some(running()))),
                STOP,
                "`lab jobs` shows whether",
            ),
            (
                sent(seen(Some(ended(4)))),
                STOP,
                "job j has ended: stopped; ",
            ),
        ] {
            k.interrupted = true;
            let text = decided(&k, &task);
            assert!(text.starts_with(&format!("130 {says}")), "{says}: {text}");
        }
    }

    #[test]
    fn a_state_is_shown_when_it_is_known() {
        let state = |k: &Known| k.news().map(|s| s.state);
        assert_eq!(state(&Known::default()), None);
        let mut k = seen(Some(waiting()));
        assert_eq!(state(&k), Some(State::Starting));
        k.watched(running(), false);
        k.found(waiting());
        assert_eq!(state(&k), Some(State::Running));
        k.lose_pod();
        assert_eq!(state(&k), None);
        // This can be the work of the delete.
        let mut k = sent(seen(None));
        k.job = Some(job("Failed"));
        assert_eq!(state(&k), None);
    }
}
