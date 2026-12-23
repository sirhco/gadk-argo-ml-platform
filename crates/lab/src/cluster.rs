//! The commands that use a cluster.

use std::pin::{Pin, pin};
use std::time::Duration;

use jiff::Timestamp;
use runtime::Error;
use runtime::commands::{print_note, print_result, shutdown_signal};
use serde_json::Value;
use tokio::time::{sleep, timeout};

use crate::follow::{End, Follower};
use crate::job::{self, State, Submission};
use crate::kubectl::{Failure, Kubectl};

/// The exit code after Ctrl-C.
pub const INTERRUPTED: u8 = 130;
/// How long `submit` tries to delete a Job that it does not leave behind.
const REMOVAL: Duration = Duration::from_secs(60);
/// Before a call of that is tried again.
const PAUSE: Duration = Duration::from_secs(2);

/// Lists the jobs that `lab` made.
pub async fn jobs(kube: &Kubectl) -> Result<u8, Error> {
    let selector = format!("--selector={}=lab", job::MANAGED_BY);
    let of_lab = |kind| ["get", kind, selector.as_str()];
    let (jobs, pods) = (of_lab("jobs"), of_lab("pods"));
    let lists = async {
        tokio::try_join!(
            items(kube, &jobs),
            items(kube, &pods),
            items(kube, &["get", "events"]),
        )
    };
    let (jobs, pods, events) = tokio::select! {
        lists = lists => lists?,
        // Ctrl-C does not reach the calls. Dropping them ends them.
        () = shutdown_signal() => return Ok(INTERRUPTED),
    };
    if jobs.is_empty() {
        print_note("no jobs");
    } else {
        print_result(job::table(&jobs, &pods, &events, Timestamp::now()))?;
    }
    Ok(0)
}

async fn items(kube: &Kubectl, args: &[&str]) -> Result<Vec<Value>, Failure> {
    match kube.json(args).await?["items"].take() {
        Value::Array(items) => Ok(items),
        _ => Ok(Vec::new()),
    }
}

/// Prints the output of a Job from its start to its end.
pub async fn logs(kube: &Kubectl, name: &str, limit: Duration) -> Result<u8, Error> {
    let follower = Follower {
        kube,
        job: name,
        limit,
    };
    Ok(exit_code(&follower.run(false).await?))
}

/// Stops a Job that has not ended, and prints its output to the end.
pub async fn stop(kube: &Kubectl, name: &str, limit: Duration) -> Result<u8, Error> {
    let follower = Follower {
        kube,
        job: name,
        limit,
    };
    let end = follower.run(true).await?;
    if end == End::NeverStarted {
        print_note(format_args!("job {name} is deleted; nothing ran"));
        return Ok(0);
    }
    Ok(exit_code(&end))
}

/// Who the cluster takes the user for; `None` when `interrupt` came first. A cluster that does not
/// say so is asked for the Job `name`: any answer will do, but without one, nothing is created.
pub async fn user(
    kube: &Kubectl,
    name: &str,
    interrupt: Pin<&mut impl Future<Output = ()>>,
) -> Result<Option<String>, Error> {
    let ask = async {
        let Ok(answer) = kube.json(&["auth", "whoami"]).await else {
            return match kube.json(&["get", "job", name]).await {
                Err(f) if !f.is_answer() => Err(Error::from(f)),
                _ => Ok(Value::Null),
            };
        };
        Ok(answer)
    };
    let answer = tokio::select! {
        answer = ask => answer?,
        () = interrupt => return Ok(None),
    };
    let user = answer["status"]["userInfo"]["username"].as_str();
    Ok(Some(user.unwrap_or("unknown").to_owned()))
}

/// Creates the Job `name` and its ConfigMap, and with `follow` prints its output to the end. When
/// `interrupt` comes before both exist, neither stays.
pub async fn submit(
    kube: &Kubectl,
    submission: &Submission<'_>,
    name: &str,
    limit: Duration,
    follow: bool,
    interrupt: impl Future<Output = ()>,
) -> Result<u8, Error> {
    let mut interrupt = pin!(interrupt);
    let unconfirmed = Unwanted::Unconfirmed(submission.mark);
    let object = submission.job(name);
    let created = tokio::select! {
        biased;
        () = &mut interrupt => None,
        created = kube.create(&object) => Some(created),
    };
    let job = match created {
        Some(Ok(job)) => job,
        Some(Err(f)) if f.message.contains("exceeded quota") => {
            return Err(Error::Setup(format!(
                "{}\nthe namespace has as many jobs as it may have, finished ones included; wait until some are removed, or ask the operator",
                f.message
            )));
        }
        Some(Err(f)) if f.is_refusal() => return Err(f.into()),
        // The Job may exist, and its pod would wait for the files and take up room.
        Some(Err(f)) => {
            return remove(kube, name, unconfirmed, limit).await.after(&f);
        }
        None => {
            print_note(remove(kube, name, unconfirmed, limit).await.text);
            return Ok(INTERRUPTED);
        }
    };
    let uid = job["metadata"]["uid"].as_str().unwrap_or_default();
    let map = submission.config_map(name, uid);
    let created = tokio::select! {
        biased;
        () = &mut interrupt => None,
        created = kube.create(&map) => Some(created),
    };
    match created {
        Some(Ok(_)) => {}
        Some(Err(f)) => {
            let removal = remove(kube, name, Unwanted::WithoutFiles, limit).await;
            return removal.after(&f);
        }
        None => {
            let removal = remove(kube, name, Unwanted::WithoutFiles, limit).await;
            print_note(removal.text);
            return Ok(INTERRUPTED);
        }
    }
    print_result(name).map_err(|e| Error::Runtime(format!("{e}\njob {name} goes on")))?;
    if !follow {
        return Ok(0);
    }
    let follower = Follower {
        kube,
        job: name,
        limit,
    };
    let end = follower.run_created(job, interrupt).await?;
    if matches!(&end, End::State(s) if s.state == State::CannotStart) {
        // Otherwise it could start later, with nobody watching.
        let removal = remove(kube, name, Unwanted::CannotStart, limit).await;
        print_note(removal.text);
        if removal.interrupted {
            return Ok(INTERRUPTED);
        }
    }
    Ok(exit_code(&end))
}

/// Why a Job of this command must not stay.
#[derive(Clone, Copy)]
enum Unwanted<'a> {
    /// It may not have been created. Another Job with its name lacks this mark, and is left alone.
    Unconfirmed(&'a str),
    WithoutFiles,
    /// It is left alone once it has started after all.
    CannotStart,
}

/// What became of a Job that must not stay.
struct Removal {
    text: String,
    /// Ctrl-C ended it.
    interrupted: bool,
}

impl Removal {
    /// The result of `submit`, which failed with `problem`.
    fn after(self, problem: &Failure) -> Result<u8, Error> {
        let text = format!("{}\n{}", problem.message, self.text);
        if self.interrupted {
            print_note(text);
            return Ok(INTERRUPTED);
        }
        Err(Error::Setup(text))
    }
}

/// Deletes the Job `name` of this command, until that worked, was refused or took too long.
async fn remove(kube: &Kubectl, name: &str, why: Unwanted<'_>, limit: Duration) -> Removal {
    let mut problem = None;
    let (known, interrupted) = tokio::select! {
        biased;
        () = shutdown_signal() => (None, true),
        known = timeout(limit.min(REMOVAL), try_to_remove(kube, name, why, &mut problem)) => {
            (known.ok().flatten(), false)
        }
    };
    let text = known.unwrap_or_else(|| {
        let why = problem.map(|p| format!(": {p}")).unwrap_or_default();
        format!("job {name} may still be there; `lab stop {name}` deletes it{why}")
    });
    Removal { text, interrupted }
}

/// What is known of the Job at the end; `None` when a call was refused. `problem` is why the last
/// call failed.
async fn try_to_remove(
    kube: &Kubectl,
    name: &str,
    mut why: Unwanted<'_>,
    problem: &mut Option<String>,
) -> Option<String> {
    let mut was_missing = false;
    loop {
        let done = match why {
            Unwanted::Unconfirmed(mark) => match kube.json(&["get", "job", name]).await {
                Ok(job) if job::has_mark(&job, mark) => {
                    why = Unwanted::WithoutFiles;
                    continue;
                }
                Ok(_) => Ok(Some(format!(
                    "job {name} is someone else's and was left alone"
                ))),
                Err(f) if f.is_not_found() && was_missing => Ok(Some(format!(
                    "there is no job {name}; if it still appears, `lab stop {name}` deletes it"
                ))),
                // The request to create it may still be on its way.
                Err(f) if f.is_not_found() => {
                    was_missing = true;
                    Ok(None)
                }
                Err(f) => Err(f),
            },
            // The follower has just looked, but since then time has passed.
            Unwanted::CannotStart if problem.is_some() => match left_alone(kube, name).await {
                Ok(None) => delete(kube, name).await.map(Some),
                left => left,
            },
            Unwanted::WithoutFiles | Unwanted::CannotStart => delete(kube, name).await.map(Some),
        };
        match done {
            Ok(Some(text)) => return Some(text),
            Ok(None) => {}
            Err(f) => {
                let is_final = f.is_final();
                if problem.is_none() && !is_final {
                    print_note(format_args!(
                        "job {name} cannot be deleted, trying again: {}",
                        f.message
                    ));
                }
                *problem = Some(f.message);
                if is_final {
                    return None;
                }
            }
        }
        sleep(PAUSE).await;
    }
}

async fn delete(kube: &Kubectl, name: &str) -> Result<String, Failure> {
    match kube.delete_job(name).await {
        Err(f) if !f.is_not_found() => Err(f),
        _ => Ok(format!("job {name} is deleted")),
    }
}

/// What to say of a Job that needs no other delete: it is being deleted, or its container has
/// started.
async fn left_alone(kube: &Kubectl, name: &str) -> Result<Option<String>, Failure> {
    let selector = format!("--selector={}={name}", job::JOB_NAME);
    // Before the Job, whose deletion comes first: a pod that a delete ended is not taken for one
    // that ended by itself.
    let pods = items(kube, &["get", "pods", &selector]).await?;
    let job = match kube.json(&["get", "job", name]).await {
        Err(f) if f.is_not_found() => return Ok(Some(format!("job {name} is deleted"))),
        job => job?,
    };
    let pod = job::newest(pods.iter()).filter(|p| job::has_started(p));
    if job::is_being_deleted(&job) {
        let started = pod.map_or(
            "",
            |_| "; it had started, and if it stored a report, it is in the bucket",
        );
        return Ok(Some(format!("job {name} is being deleted{started}")));
    }
    // A pod that is deleted without its Job leaves the Job behind.
    let Some(pod) = pod.filter(|p| !job::is_being_deleted(p)) else {
        return Ok(None);
    };
    let status = job::status(&job, Some(pod), &[], Timestamp::now());
    let now = match status.state.exit_code() {
        Some(_) => format!("has ended: {status}"),
        None => "goes on".to_owned(),
    };
    Ok(Some(format!(
        "job {name} has started after all and {now}; `lab logs {name}` follows it"
    )))
}

fn exit_code(end: &End) -> u8 {
    match end {
        End::State(status) => {
            if status.state == State::Lost {
                print_note("the results are lost, unless the bucket has a report");
            }
            status.state.exit_code().unwrap_or(2)
        }
        End::NeverStarted => {
            print_note("the job or its pod was deleted before it started; nothing ran");
            2
        }
        End::Unknown => {
            print_note(
                "the job or its pod was deleted, and its result is unknown; if it stored a report, it is in the bucket",
            );
            2
        }
        End::Interrupted(what_is_known) => {
            print_note(what_is_known);
            INTERRUPTED
        }
    }
}
