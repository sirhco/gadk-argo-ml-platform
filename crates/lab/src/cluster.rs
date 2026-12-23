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

/// Who the cluster takes the user for; `None` when `interrupt` came first.
pub async fn user(kube: &Kubectl, interrupt: Pin<&mut impl Future<Output = ()>>) -> Option<String> {
    let answer = tokio::select! {
        answer = kube.json(&["auth", "whoami"]) => answer.unwrap_or_default(),
        () = interrupt => return None,
    };
    let name = answer["status"]["userInfo"]["username"].as_str();
    Some(name.unwrap_or("unknown").to_owned())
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
            let left = remove(kube, name, Some(submission.mark), limit).await;
            return Err(Error::Setup(format!("{}\n{left}", f.message)));
        }
        None => {
            print_note(remove(kube, name, Some(submission.mark), limit).await);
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
            let left = remove(kube, name, None, limit).await;
            return Err(Error::Setup(format!("{}\n{left}", f.message)));
        }
        None => {
            print_note(remove(kube, name, None, limit).await);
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
        print_note(remove(kube, name, None, limit).await);
    }
    Ok(exit_code(&end))
}

/// Deletes the Job `name` of this command, and returns what is known of it then. With `mark`, it may
/// not have been created, and another with its name is left alone. Ctrl-C ends this.
async fn remove(kube: &Kubectl, name: &str, mark: Option<&str>, limit: Duration) -> String {
    let mut problem = None;
    let known = tokio::select! {
        biased;
        () = shutdown_signal() => None,
        known = timeout(limit.min(REMOVAL), try_to_remove(kube, name, mark, &mut problem)) => {
            known.ok().flatten()
        }
    };
    known.unwrap_or_else(|| {
        let why = problem.map(|p| format!(": {p}")).unwrap_or_default();
        format!("job {name} may still be there; `lab stop {name}` deletes it{why}")
    })
}

/// `None` when that was refused. `problem` is why the last call failed.
async fn try_to_remove(
    kube: &Kubectl,
    name: &str,
    mut mark: Option<&str>,
    problem: &mut Option<String>,
) -> Option<String> {
    let mut was_missing = false;
    loop {
        let failure = if let Some(m) = mark {
            match kube.json(&["get", "job", name]).await {
                Ok(job) if job::has_mark(&job, m) => {
                    mark = None;
                    continue;
                }
                Ok(_) => return Some(format!("job {name} is someone else's and was left alone")),
                Err(f) if f.is_not_found() && was_missing => {
                    return Some(format!(
                        "there is no job {name}; if it still appears, `lab stop {name}` deletes it"
                    ));
                }
                // The request to create it may still be on its way.
                Err(f) if f.is_not_found() => {
                    was_missing = true;
                    None
                }
                Err(f) => Some(f),
            }
        } else {
            match kube.delete_job(name).await {
                Err(f) if !f.is_not_found() => Some(f),
                _ => return Some(format!("job {name} is deleted")),
            }
        };
        if let Some(f) = failure {
            let is_first = problem.is_none();
            let is_final = f.is_final();
            if is_first && !is_final {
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
        sleep(PAUSE).await;
    }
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
