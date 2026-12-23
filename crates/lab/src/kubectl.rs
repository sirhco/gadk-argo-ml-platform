//! Runs the `kubectl` program, which knows how to reach the cluster and as whom.

use std::io::ErrorKind;
use std::process::Stdio;
use std::time::Duration;

use runtime::Error;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::time::Instant;

use crate::job::printable;

/// Why a call failed, in `kubectl`'s own words.
#[derive(Debug, Clone)]
pub struct Failure {
    pub message: String,
    started: bool,
}

impl Failure {
    pub fn is_not_found(&self) -> bool {
        self.message.contains("(NotFound)")
    }

    /// Whether trying again cannot help.
    pub fn is_final(&self) -> bool {
        let answers = ["(NotFound)", "(Forbidden)", "(Unauthorized)"];
        !self.started || answers.iter().any(|a| self.message.contains(a))
    }
}

impl From<Failure> for Error {
    fn from(f: Failure) -> Self {
        Self::Setup(f.message)
    }
}

/// One namespace of one cluster.
pub struct Kubectl {
    pub context: String,
    pub namespace: String,
}

impl Kubectl {
    /// With kubectl's current context, unless `context` names one.
    pub async fn new(context: Option<String>, namespace: String) -> Result<Self, Error> {
        let context = match context {
            Some(context) => context,
            None => {
                let mut c = command();
                c.args(["config", "current-context"]);
                let name = answer(c, None).await?;
                String::from_utf8_lossy(&name).trim().to_owned()
            }
        };
        Ok(Self { context, namespace })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = command();
        c.args(["--context", &self.context, "--namespace", &self.namespace]);
        c.args(args);
        c
    }

    /// One request that answers with JSON.
    pub async fn json(&self, args: &[&str]) -> Result<Value, Failure> {
        self.request(args, None).await
    }

    // Used from the next commit on.
    #[allow(dead_code)]
    /// Creates `object` and returns it as the cluster has it. Not `apply`, which would copy the whole
    /// object into an annotation.
    pub async fn create(&self, object: &Value) -> Result<Value, Failure> {
        let input = object.to_string();
        self.request(&["create", "-f", "-"], Some(input.as_bytes()))
            .await
    }

    async fn request(&self, args: &[&str], input: Option<&[u8]>) -> Result<Value, Failure> {
        let mut c = self.command(args);
        c.args(["-o", "json", "--request-timeout=20s"]);
        let out = answer(c, input).await?;
        serde_json::from_slice(&out).map_err(|e| Failure {
            message: printable(&format!(
                "kubectl {}: unexpected answer: {e}",
                args.join(" ")
            )),
            started: true,
        })
    }

    /// Deletes the Job `name` without waiting. It stays until its pod is gone.
    pub async fn delete_job(&self, name: &str) -> Result<(), Failure> {
        let mut c = self.command(&["delete", "job", name]);
        c.args([
            "--cascade=foreground",
            "--wait=false",
            "--request-timeout=20s",
        ]);
        answer(c, None).await.map(drop)
    }

    /// Starts a call whose output goes on.
    pub fn stream(&self, args: &[&str]) -> Result<Stream, Failure> {
        let mut c = self.command(args);
        c.stdin(Stdio::null());
        let mut child = c.spawn().map_err(|e| not_started(&e))?;
        let out = child.stdout.take().map(BufReader::new);
        let err = child.stderr.take();
        Ok(Stream { child, out, err })
    }
}

fn command() -> Command {
    let mut c = Command::new("kubectl");
    c.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Ctrl-C in a terminal goes to a whole process group; `lab` decides itself what it ends.
    #[cfg(unix)]
    c.process_group(0);
    c
}

fn not_started(e: &std::io::Error) -> Failure {
    let message = match e.kind() {
        ErrorKind::NotFound => {
            "kubectl is not on the PATH; `mise install` has it, or see https://kubernetes.io/docs/tasks/tools/".to_owned()
        }
        _ => format!("kubectl: {e}"),
    };
    Failure {
        message,
        started: false,
    }
}

fn refused(stderr: &[u8], status: &str) -> Failure {
    let said = printable(&String::from_utf8_lossy(stderr));
    Failure {
        message: match said.trim() {
            "" => format!("kubectl failed: {status}"),
            said => format!("kubectl: {said}"),
        },
        started: true,
    }
}

async fn answer(mut c: Command, input: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
    c.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = c.spawn().map_err(|e| not_started(&e))?;
    let stdin = child.stdin.take();
    let write = async {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            // When kubectl does not read it all, its own message says why.
            let _ = stdin.write_all(input).await;
        }
    };
    let ((), done) = tokio::join!(write, child.wait_with_output());
    let done = done.map_err(|e| not_started(&e))?;
    if done.status.success() {
        Ok(done.stdout)
    } else {
        Err(refused(&done.stderr, &done.status.to_string()))
    }
}

/// The running output of a call. Dropping it ends the call.
pub struct Stream {
    child: Child,
    out: Option<BufReader<ChildStdout>>,
    err: Option<ChildStderr>,
}

impl Stream {
    /// The next line with its line end, or what is left at the end of the output.
    pub async fn line(&mut self) -> Option<String> {
        let mut line = Vec::new();
        let read = self.out.as_mut()?.read_until(b'\n', &mut line).await;
        (read.is_ok() && !line.is_empty()).then(|| String::from_utf8_lossy(&line).into_owned())
    }

    /// The next of several JSON documents, each of which ends with its line.
    pub async fn json(&mut self) -> Option<Value> {
        let mut text = String::new();
        loop {
            let line = self.line().await?;
            // Printed over many lines, only the last starts with the closing brace.
            let may_end = text.is_empty() || line.starts_with('}');
            text.push_str(&line);
            if may_end && let Ok(value) = serde_json::from_str(&text) {
                return Some(value);
            }
        }
    }

    /// How the call ended, once its output has.
    pub async fn end(mut self) -> Result<(), Failure> {
        let mut said = Vec::new();
        if let Some(err) = &mut self.err {
            let _ = err.read_to_end(&mut said).await;
        }
        match self.child.wait().await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(refused(&said, &status.to_string())),
            Err(e) => Err(refused(&said, &e.to_string())),
        }
    }
}

/// How long calls may fail before `lab` gives up.
pub struct Patience {
    limit: Duration,
    failing_since: Option<Instant>,
}

impl Patience {
    pub fn new(limit: Duration) -> Self {
        Self {
            limit,
            failing_since: None,
        }
    }

    pub fn worked(&mut self) {
        self.failing_since = None;
    }

    /// An error when trying again cannot help, or has not for too long.
    pub fn failed(&mut self, f: Failure) -> Result<(), Error> {
        let since = *self.failing_since.get_or_insert_with(Instant::now);
        if f.is_final() {
            return Err(f.into());
        }
        if since.elapsed() < self.limit {
            return Ok(());
        }
        Err(Error::Runtime(format!(
            "no connection to the cluster for {} seconds: {}",
            self.limit.as_secs(),
            f.message
        )))
    }
}
