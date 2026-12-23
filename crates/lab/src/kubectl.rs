//! Runs the `kubectl` program, which knows how to reach the cluster and as whom.

use std::io::ErrorKind;
use std::process::Stdio;
use std::time::Duration;

use runtime::Error;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::time::{Instant, timeout};

use crate::job::printable;

/// How long a call that is not a stream may take. It makes up to a few requests, of at most 20
/// seconds each, and before them it can wait for a login without an end.
const CALL: Duration = Duration::from_secs(45);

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

    /// Whether a server answered that takes the user for someone. Without that, a request cannot have
    /// done anything.
    pub fn is_answer(&self) -> bool {
        let is_answer = |line: &str| {
            let line = line.strip_prefix("kubectl: ").unwrap_or(line);
            line.starts_with("Error from server") && !line.contains("(Unauthorized)")
        };
        self.message.lines().any(is_answer)
    }

    /// Whether the cluster said no, or `kubectl` sent nothing, so that nothing was created. Any other
    /// failure, such as a broken connection, leaves that open.
    pub fn is_refusal(&self) -> bool {
        const REASONS: [&str; 5] = [
            "AlreadyExists",
            "BadRequest",
            "Forbidden",
            "NotFound",
            "Unauthorized",
        ];
        let is_refusal = |line: &str| {
            let line = line.strip_prefix("kubectl: ").unwrap_or(line);
            let reason = line.strip_prefix("Error from server (");
            reason.is_some_and(|r| REASONS.iter().any(|known| r.starts_with(known)))
                || line.ends_with("(Unauthorized)")
                // kubectl's own words for the reason `Invalid`.
                || (line.starts_with("The ") && line.contains(" is invalid"))
                // It asks the server how to check an object before it sends the object.
                || line.starts_with("error: error validating ")
        };
        !self.started || self.message.lines().any(is_refusal)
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
    call_limit: Duration,
}

impl Kubectl {
    /// With kubectl's current context, unless `context` names one. `limit` is how long the cluster
    /// may be out of reach.
    pub async fn new(
        context: Option<String>,
        namespace: String,
        limit: Duration,
    ) -> Result<Self, Error> {
        let call_limit = limit.min(CALL);
        let context = match context {
            Some(context) => context,
            None => {
                let args = ["config", "current-context"];
                let mut c = command();
                c.args(args);
                let name = answer(c, &args, None, call_limit).await?;
                String::from_utf8_lossy(&name).trim().to_owned()
            }
        };
        Ok(Self {
            context,
            namespace,
            call_limit,
        })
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
        let out = answer(c, args, input, self.call_limit).await?;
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
        let args = ["delete", "job", name];
        let mut c = self.command(&args);
        c.args([
            "--cascade=foreground",
            "--wait=false",
            "--request-timeout=20s",
        ]);
        answer(c, &args, None, self.call_limit).await.map(drop)
    }

    /// Starts a call whose output goes on.
    pub fn stream(&self, args: &[&str]) -> Result<Stream, Failure> {
        let mut c = self.command(args);
        c.stdin(Stdio::null());
        let mut child = c.spawn().map_err(|e| not_started(&e))?;
        let out = child.stdout.take().map(BufReader::new);
        let said = Said {
            from: child.stderr.take(),
            last: Vec::new(),
        };
        Ok(Stream {
            child,
            out,
            line: Vec::new(),
            said,
        })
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

/// Runs `c`, which a message names by `args`, to its end. After `limit` it is ended, and what it
/// asked for may still have been done.
async fn answer(
    mut c: Command,
    args: &[&str],
    input: Option<&[u8]>,
    limit: Duration,
) -> Result<Vec<u8>, Failure> {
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
    let done = async { tokio::join!(write, child.wait_with_output()).1 };
    let done = timeout(limit, done).await.map_err(|_| Failure {
        message: printable(&format!(
            "kubectl {}: no answer in {} seconds; it may be waiting for a login, so sign in to the cluster first",
            args.join(" "),
            limit.as_secs()
        )),
        started: true,
    })?;
    let done = done.map_err(|e| not_started(&e))?;
    if done.status.success() {
        Ok(done.stdout)
    } else {
        Err(refused(&done.stderr, &done.status.to_string()))
    }
}

/// How much of what a call says on stderr is kept.
const SAID: usize = 8 * 1024;
/// How long a call may take to end once its output has.
const ENDS: Duration = Duration::from_secs(5);

/// The running output of a call. Dropping it ends the call.
pub struct Stream {
    child: Child,
    out: Option<BufReader<ChildStdout>>,
    /// The start of a line whose end has not come.
    line: Vec<u8>,
    said: Said,
}

/// The last of what a call says on stderr.
struct Said {
    from: Option<ChildStderr>,
    last: Vec<u8>,
}

impl Said {
    /// Reads until the end. It can be dropped at any time and called again.
    async fn read(&mut self) {
        let mut some = [0; 4096];
        while let Some(from) = &mut self.from {
            match from.read(&mut some).await {
                Ok(n) if n > 0 => {
                    self.last.extend_from_slice(&some[..n]);
                    let more = self.last.len().saturating_sub(SAID);
                    self.last.drain(..more);
                }
                _ => self.from = None,
            }
        }
    }
}

impl Stream {
    /// The next line with its line end, or what is left at the end of the output. Dropping this loses
    /// nothing: the next call goes on.
    pub async fn line(&mut self) -> Option<String> {
        let read = self.out.as_mut()?.read_until(b'\n', &mut self.line);
        let said = async {
            self.said.read().await;
            std::future::pending::<()>().await;
        };
        // A call that says much would stop if nobody read it.
        let read = tokio::select! {
            read = read => read,
            () = said => return None,
        };
        let line = std::mem::take(&mut self.line);
        (read.is_ok() && !line.is_empty()).then(|| String::from_utf8_lossy(&line).into_owned())
    }

    /// The start of a line whose end has not come.
    pub fn unfinished(&self) -> &[u8] {
        &self.line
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
        // Another process can keep stderr open.
        let _ = timeout(ENDS, async {
            tokio::join!(self.said.read(), self.child.wait())
        })
        .await;
        match self.child.try_wait() {
            Ok(Some(status)) if status.success() => Ok(()),
            Ok(Some(status)) => Err(refused(&self.said.last, &status.to_string())),
            Ok(None) => Err(refused(&self.said.last, "it did not end")),
            Err(e) => Err(refused(&self.said.last, &e.to_string())),
        }
    }
}

/// How long calls may fail before `lab` gives up.
pub struct Patience {
    limit: Duration,
    failing_since: Option<Instant>,
    /// What fails, when that is not the connection.
    what: Option<&'static str>,
}

impl Patience {
    pub fn new(limit: Duration) -> Self {
        Self {
            limit,
            failing_since: None,
            what: None,
        }
    }

    /// For the watch of a pod.
    pub fn watching(limit: Duration) -> Self {
        Self {
            what: Some("the job's pod could not be watched"),
            ..Self::new(limit)
        }
    }

    pub fn is_failing(&self) -> bool {
        self.failing_since.is_some()
    }

    pub fn worked(&mut self) {
        self.failing_since = None;
    }

    /// An error when trying again cannot help, or has not for too long.
    pub fn failed(&mut self, f: Failure) -> Result<(), Error> {
        if f.is_final() {
            self.failing_since.get_or_insert_with(Instant::now);
            return Err(f.into());
        }
        self.failed_for_now(f)
    }

    /// The same for a failure that is not the end, even when that call was refused.
    pub fn failed_for_now(&mut self, f: Failure) -> Result<(), Error> {
        let since = *self.failing_since.get_or_insert_with(Instant::now);
        if since.elapsed() < self.limit {
            return Ok(());
        }
        let what = match self.what {
            Some(what) => what,
            None if f.message.contains("Error from server") => "the cluster answered with errors",
            None => "no connection to the cluster",
        };
        Err(Error::Runtime(format!(
            "{what} for {} seconds: {}",
            self.limit.as_secs(),
            f.message
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answer_is_a_refusal() {
        for (said, want) in [
            ("Error from server (Forbidden): exceeded quota: x", true),
            ("Warning: old\nError from server (AlreadyExists): x", true),
            ("The Job \"x\" is invalid: spec: Required value", true),
            (
                "error: You must be logged in to the server (Unauthorized)",
                true,
            ),
            // Checked before anything is sent, which needs the server too.
            (
                "error: error validating \"STDIN\": error validating data: the server has asked for the client to provide credentials; if you choose to ignore these errors, turn validation off with --validate=false",
                true,
            ),
            ("Error from server (Timeout): x", false),
            ("Error from server (InternalError): (Forbidden)", false),
            ("Error from server: etcdserver: request timed out", false),
            ("Unable to connect to the server: EOF", false),
            ("", false),
        ] {
            assert_eq!(
                refused(said.as_bytes(), "exit status: 1").is_refusal(),
                want,
                "{said}"
            );
        }
        assert!(not_started(&ErrorKind::NotFound.into()).is_refusal());
    }

    #[test]
    fn a_server_that_was_reached_has_answered() {
        for (said, want) in [
            (
                "Error from server (NotFound): jobs.batch \"x\" not found",
                true,
            ),
            ("Error from server (Forbidden): x", true),
            ("Error from server (Unauthorized): x", false),
            (
                "error: You must be logged in to the server (Unauthorized)",
                false,
            ),
            ("Unable to connect to the server: EOF", false),
            ("error: context \"x\" does not exist", false),
        ] {
            let f = refused(said.as_bytes(), "exit status: 1");
            assert_eq!(f.is_answer(), want, "{said}");
        }
    }
}
