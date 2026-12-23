//! The commands that use a cluster.

use std::pin::pin;
use std::time::Duration;

use jiff::Timestamp;
use runtime::Error;
use runtime::commands::{print_note, print_result, shutdown_signal};
use serde_json::Value;

use crate::follow::{End, Follower};
use crate::job::{self, State};
use crate::kubectl::{Failure, Kubectl};

/// The exit code after Ctrl-C.
const INTERRUPTED: u8 = 130;

/// The result of `work`, or `None` when `interrupt` comes first. Dropping `work` ends its calls, which
/// Ctrl-C alone does not reach.
async fn unless<T>(
    interrupt: impl Future<Output = ()>,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<Option<T>, Error> {
    tokio::select! {
        done = work => done.map(Some),
        () = interrupt => Ok(None),
    }
}

/// Lists the jobs that `lab` made.
pub async fn jobs(kube: &Kubectl) -> Result<u8, Error> {
    let selector = format!("--selector={}=lab", job::MANAGED_BY);
    let of_lab = |kind| ["get", kind, selector.as_str()];
    let (jobs, pods) = (of_lab("jobs"), of_lab("pods"));
    let lists = async {
        Ok(tokio::try_join!(
            items(kube, &jobs),
            items(kube, &pods),
            items(kube, &["get", "events"]),
        )?)
    };
    let Some((jobs, pods, events)) = unless(shutdown_signal(), lists).await? else {
        return Ok(INTERRUPTED);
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
    let mut interrupt = pin!(shutdown_signal());
    if unless(&mut interrupt, find(&follower)).await?.is_none() {
        return Ok(INTERRUPTED);
    }
    let end = unless(&mut interrupt, follower.run(false)).await;
    match end.map_err(|e| goes_on(name, &e))? {
        Some(end) => Ok(exit_code(&end)),
        None => Ok(left(name)),
    }
}

/// Stops a Job that has not ended, and prints its output to the end.
pub async fn stop(kube: &Kubectl, name: &str, limit: Duration) -> Result<u8, Error> {
    let follower = Follower {
        kube,
        job: name,
        limit,
    };
    let mut interrupt = pin!(shutdown_signal());
    let Some(status) = unless(&mut interrupt, find(&follower)).await? else {
        return Ok(INTERRUPTED);
    };
    if status
        .state
        .exit_code()
        .is_some_and(|_| status.state != State::CannotStart)
    {
        return Err(Error::Setup(format!(
            "job {name} has already ended: {status}"
        )));
    }
    let Some(end) = unless(&mut interrupt, follower.run(true)).await? else {
        // The request may still have been on its way.
        print_note(format_args!(
            "`lab jobs` shows whether job {name} is stopping; `lab logs {name}` follows it"
        ));
        return Ok(INTERRUPTED);
    };
    if end == End::NeverStarted {
        print_note(format_args!("job {name} is deleted; nothing ran"));
        return Ok(0);
    }
    Ok(exit_code(&end))
}

/// The state of a Job that `lab` made.
async fn find(follower: &Follower<'_>) -> Result<job::Status, Error> {
    match follower.look().await? {
        Some(look) if look.job["metadata"]["labels"][job::MANAGED_BY] == "lab" => Ok(look.status()),
        _ => Err(Error::Setup(format!(
            "no job {:?} in namespace {}; `lab jobs` lists them",
            follower.job, follower.kube.namespace
        ))),
    }
}

fn left(name: &str) -> u8 {
    print_note(format_args!(
        "job {name} goes on; `lab logs {name}` follows it, and `lab stop {name}` stops it"
    ));
    INTERRUPTED
}

fn goes_on(name: &str, e: &Error) -> Error {
    let message = format!("{e}\njob {name} goes on; `lab logs {name}` follows it");
    match e.exit_code() {
        1 => Error::Setup(message),
        _ => Error::Runtime(message),
    }
}

fn exit_code(end: &End) -> u8 {
    match end {
        End::State(status) => {
            if status.state == State::Lost {
                print_note("the results are lost; the bucket has at most the inputs");
            }
            status.state.exit_code().unwrap_or(2)
        }
        End::NeverStarted => {
            print_note("the job was deleted before it started; nothing ran");
            2
        }
        End::Unknown => {
            print_note(
                "the job was deleted and its result is unknown; if it stored a report, it is in the bucket",
            );
            2
        }
    }
}
