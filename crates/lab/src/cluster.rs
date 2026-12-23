//! The commands that use a cluster.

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
