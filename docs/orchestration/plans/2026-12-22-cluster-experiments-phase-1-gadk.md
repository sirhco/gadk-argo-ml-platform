# Cluster Experiments, Phase 1: gadk 0.6.2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let gadk's report store write to a Cloud Storage stand-in and store extra files beside a report.

**Architecture:** All work is in `../adk-rust`, crate `gadk-eval-monitor`. An HTTP client that sends every request to another host makes the stand-in work without touching the Cloud Storage code. `put_file` reuses the store's existing create-only write.

**Tech Stack:** Rust 2024, tokio, http, gadk's `HttpClient` seam.

**Phases:** this is phase 1 of 4 for `docs/orchestration/specs/2026-12-22-cluster-experiments-design.md`. Phase 2 needs it published from its Task 5 on.

## Global Constraints

- `AGENTS.md` applies in full. In particular: unknown keys are rejected, files name environment variables and hold no secrets, experiments call tools only at their `test` endpoint, and message content, tool arguments and credentials are never logged.
- Rust edition 2024, `rust-version = "1.95"`; toolchain pinned to 1.100.1 in `mise.toml` and the `Dockerfile`.
- gadk crates come from crates.io, at `0.6.2` once its owner has published it. Until then a feature branch may pin a gadk commit. Only the owner publishes gadk.
- `lab` reaches a cluster only through the `kubectl` program. It never reads kubeconfig files, tokens or Secret values.
- Only built-in Kubernetes resources; no custom resource definitions and nothing specific to GKE except annotations in the guide.
- Kubernetes and `kubectl` 1.28 or later. CI tests the version that kind's pinned node image has.
- Nothing names Argo CD or Flux.
- Images are referred to by digest.
- No test uses a cloud account, a paid model or a cluster it did not create.

Also, in `../adk-rust`: changes are additive; new files carry the Apache header; `unwrap`, `expect` and `panic` are denied outside tests; commit subjects follow `feat(eval-monitor): …`. Work on a new local branch `feat/report-store-files` from `main`. Do not push: the controller asks the owner first.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R27: `STORAGE_EMULATOR_HOST` | Task 1 |
| R28: `put_file` | Task 2 |

R1 to R26 belong to phases 2 to 4. Task 3 prepares the release that the Global Constraints ask for.

---

### Task 1: A Cloud Storage stand-in for the report store

**Implements:** R27

**Files:**
- Create: `crates/gadk-eval-monitor/src/store/emulator.rs`
- Modify: `crates/gadk-eval-monitor/src/store/mod.rs` — module list, imports, `ReportStore::open`, `mod tests`
- Modify: `CHANGELOG.md` — `## [Unreleased]`

**Interfaces:**
- Consumes: `gadk_model::{HttpClient, BodyStream, ModelError}` with `async fn send(&self, req: http::Request<Bytes>) -> Result<http::Response<BodyStream>, ModelError>`; `crate::gcp::{NoAuth, GcpHttp}` with `GcpHttp::default_http() -> Arc<dyn HttpClient>`; `gadk_platform::env::{EnvProvider, ProcessEnv, MapEnv}`, where `MapEnv(pub HashMap<String, String>)`; `ReportStore::gcs_with_client(url: &str, http: Arc<dyn HttpClient>, auth: Arc<dyn TokenSource>) -> Result<Self, MonitorError>`.
- Produces: `pub fn ReportStore::open_with_env(url: &str, env: &dyn EnvProvider) -> Result<ReportStore, MonitorError>`; `ReportStore::open(url)` is the same with `ProcessEnv`.

- [ ] **Step 1: Write the failing test** at the end of `mod tests` in `store/mod.rs`

```rust
    /// Answers each connection with `status` and an empty JSON object, and passes on what it got.
    fn stand_in(status: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut line) = (String::new(), String::new());
                while reader.read_line(&mut line).unwrap() > 2 {
                    head.push_str(&line);
                    line.clear();
                }
                let length = head.to_lowercase().lines().find_map(|l| {
                    l.strip_prefix("content-length: ")?.parse::<usize>().ok()
                });
                let mut body = vec![0; length.unwrap_or(0)];
                reader.read_exact(&mut body).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}"
                )
                .unwrap();
                if tx.send(head + &String::from_utf8(body).unwrap()).is_err() {
                    return;
                }
            }
        });
        (addr, rx)
    }

    fn env(host: &str) -> gadk_platform::env::MapEnv {
        let var = ("STORAGE_EMULATOR_HOST".to_owned(), host.to_owned());
        gadk_platform::env::MapEnv([var].into())
    }

    #[tokio::test]
    async fn an_emulator_gets_the_requests_without_credentials() {
        for scheme in ["", "http://"] {
            let (addr, got) = stand_in("200 OK");
            let store =
                ReportStore::open_with_env("gs://evals/lab", &env(&format!("{scheme}{addr}")))
                    .unwrap();
            let name = store
                .put_experiment(&experiment("x", 1_800_000_000))
                .await
                .unwrap();
            assert_eq!(name, "x-20270115T080000Z.json");
            let request = got.recv().unwrap();
            assert!(
                request.starts_with(
                    "POST /upload/storage/v1/b/evals/o?uploadType=media&name=lab%2Fexperiments%2Fx-20270115T080000Z.json&ifGenerationMatch=0 HTTP/1.1\r\n"
                ),
                "{request}"
            );
            assert!(!request.to_lowercase().contains("authorization:"), "{request}");
            assert!(request.to_lowercase().contains(&format!("host: {addr}")), "{request}");
        }
    }

    #[test]
    fn a_bad_emulator_address_is_an_error_and_an_empty_one_is_none() {
        let e = ReportStore::open_with_env("gs://evals", &env("http://")).err().unwrap();
        assert!(e.to_string().contains("STORAGE_EMULATOR_HOST"), "{e}");
        // A folder needs no address.
        assert!(ReportStore::open_with_env("reports", &env("http://")).is_ok());
    }
```

- [ ] **Step 2: Run it to see it fail**

Run: `cargo test -p gadk-eval-monitor --lib emulator`
Expected: does not compile, `no function or associated item named open_with_env`.

- [ ] **Step 3: Write `store/emulator.rs`** (with the Apache header of `store/local.rs`)

```rust
//! A stand-in for Cloud Storage, named by `STORAGE_EMULATOR_HOST`.

use std::sync::Arc;

use bytes::Bytes;
use gadk_model::{BodyStream, HttpClient, ModelError};
use http::Uri;
use http::uri::{Authority, PathAndQuery, Scheme};

use crate::error::MonitorError;

/// The variable that Google's own clients read too.
pub(super) const HOST: &str = "STORAGE_EMULATOR_HOST";

/// Sends every request to one host, whatever host its URL names.
pub(super) struct EmulatorClient {
    scheme: Scheme,
    authority: Authority,
    inner: Arc<dyn HttpClient>,
}

impl EmulatorClient {
    /// `host` is `host[:port]`, reached over plain HTTP, or a URL, whose path is ignored.
    pub(super) fn new(host: &str, inner: Arc<dyn HttpClient>) -> Result<Self, MonitorError> {
        let bad = || MonitorError::Store(format!("{HOST}: not a host or URL: {host:?}"));
        let url = if host.contains("://") {
            host.to_owned()
        } else {
            format!("http://{host}")
        };
        let parts = url.parse::<Uri>().map_err(|_| bad())?.into_parts();
        Ok(Self {
            scheme: parts.scheme.ok_or_else(bad)?,
            authority: parts.authority.ok_or_else(bad)?,
            inner,
        })
    }
}

#[async_trait::async_trait]
impl HttpClient for EmulatorClient {
    async fn send(
        &self,
        mut req: http::Request<Bytes>,
    ) -> Result<http::Response<BodyStream>, ModelError> {
        let path = req.uri().path_and_query().cloned();
        *req.uri_mut() = Uri::builder()
            .scheme(self.scheme.clone())
            .authority(self.authority.clone())
            .path_and_query(path.unwrap_or_else(|| PathAndQuery::from_static("/")))
            .build()
            .map_err(|e| ModelError::Config(format!("{HOST}: {e}")))?;
        self.inner.send(req).await
    }
}
```

- [ ] **Step 4: Use it in `store/mod.rs`**

Add `mod emulator;` between the two existing `mod` lines, `use gadk_platform::env::{EnvProvider, ProcessEnv};`, and `NoAuth` to the `crate::gcp` import. Replace the start of `open` (its body from `if url.starts_with("gs://")` to the end of that `if`) so that the two functions read:

```rust
    /// Opens `url`: `gs://<bucket>[/<prefix>]` (Application Default Credentials; must be called
    /// inside a Tokio runtime), `file://<dir>` or a plain directory path. A local directory is
    /// created on the first `put`. A non-empty `STORAGE_EMULATOR_HOST` (`host[:port]` or a URL)
    /// replaces Google's address for `gs://` and turns credentials off.
    ///
    /// # Errors
    ///
    /// [`MonitorError::Store`] for an empty URL, a URL with another scheme (such as `s3://`), a
    /// `gs://` URL without a valid bucket, an invalid `STORAGE_EMULATOR_HOST`, or when no
    /// credentials can be built; some credential failures (such as metadata-server credentials
    /// with no metadata server) only show on the first request.
    pub fn open(url: &str) -> Result<Self, MonitorError> {
        Self::open_with_env(url, &ProcessEnv)
    }

    /// [`open`](Self::open) with `STORAGE_EMULATOR_HOST` read from `env`.
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open).
    pub fn open_with_env(url: &str, env: &dyn EnvProvider) -> Result<Self, MonitorError> {
        if url.starts_with("gs://") {
            let http = GcpHttp::default_http();
            if let Some(host) = env.var(emulator::HOST).filter(|h| !h.is_empty()) {
                let http = emulator::EmulatorClient::new(&host, http)?;
                return Self::gcs_with_client(url, Arc::new(http), Arc::new(NoAuth));
            }
            let auth = AdcTokenSource::adc().map_err(|e| {
                MonitorError::Store(format!("Application Default Credentials: {e}"))
            })?;
            return Self::gcs_with_client(url, http, Arc::new(auth));
        }
```

The rest of the old `open` follows unchanged.

- [ ] **Step 5: Run the tests**

Run: `cargo test -p gadk-eval-monitor --lib`
Expected: all pass, the two new ones included.

- [ ] **Step 6: Changelog and commit**

Under `## [Unreleased]` in `CHANGELOG.md`:

```markdown
### Added

- `gadk-eval-monitor`: `ReportStore::open` honours `STORAGE_EMULATOR_HOST` for `gs://` stores, and
  `ReportStore::open_with_env` reads it from an `EnvProvider`.
```

```bash
cargo fmt --all && cargo clippy -p gadk-eval-monitor --all-targets --all-features -- -D warnings
git add CHANGELOG.md crates/gadk-eval-monitor && git commit -m "feat(eval-monitor): a stand-in for Cloud Storage"
```

---

### Task 2: Store a file beside the reports

**Implements:** R28

**Files:**
- Modify: `crates/gadk-eval-monitor/src/store/mod.rs` — `impl ReportStore` (after `put_experiment`), `mod tests`
- Modify: `CHANGELOG.md` — `## [Unreleased]`

**Interfaces:**
- Consumes: the private `Backend::child(&self, name: &str) -> Backend` and `async fn Backend::create(&self, name: &str, body: &str) -> Result<bool, MonitorError>`; from Task 1 the test helpers `stand_in(status) -> (String, Receiver<String>)` and `env(host) -> MapEnv`, and `ReportStore::open_with_env`.
- Produces: `pub async fn ReportStore::put_file(&self, path: &str, json: &str) -> Result<bool, MonitorError>`.

- [ ] **Step 1: Write the failing tests** in `mod tests`

```rust
    #[tokio::test]
    async fn put_file_creates_folders_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let store = ReportStore::open(dir.path().to_str().unwrap()).unwrap();
        assert!(store.put_file("runs/a.json", "{}").await.unwrap());
        assert!(!store.put_file("runs/a.json", "[]").await.unwrap());
        assert!(store.put_file("a/b/c.json", "1").await.unwrap());
        assert!(store.put_file("top.json", "2").await.unwrap());
        let read = |p: &str| std::fs::read_to_string(dir.path().join(p)).unwrap();
        assert_eq!(
            (read("runs/a.json"), read("a/b/c.json"), read("top.json")),
            ("{}".into(), "1".into(), "2".into())
        );
        for bad in ["", "/a", "a/", "a//b", "../a", "a/./b", "a\\b"] {
            let e = store.put_file(bad, "{}").await.unwrap_err();
            assert!(e.to_string().contains("invalid file path"), "{bad:?}: {e}");
        }
    }

    #[tokio::test]
    async fn put_file_tells_a_taken_name_from_a_refusal() {
        for (status, want) in [("200 OK", Some(true)), ("412 Precondition Failed", Some(false)), ("403 Forbidden", None)] {
            let (addr, got) = stand_in(status);
            let store = ReportStore::open_with_env("gs://evals/lab", &env(&addr)).unwrap();
            assert_eq!(store.put_file("runs/a.json", "{}").await.ok(), want, "{status}");
            let request = got.recv().unwrap();
            assert!(request.contains("name=lab%2Fruns%2Fa.json&ifGenerationMatch=0"), "{request}");
        }
    }
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p gadk-eval-monitor --lib put_file`
Expected: does not compile, `no method named put_file`.

- [ ] **Step 3: Implement** after `put_experiment`

```rust
    /// Stores `json` as the file `path`, unless there is one; `false` when there is. `path` is
    /// relative to the store, with `/` between its parts, such as `runs/a.json`. Missing local
    /// directories are created. The listings of this store do not include such files, unless the
    /// path is that of a report.
    ///
    /// # Errors
    ///
    /// [`MonitorError::Store`] when a part of `path` is empty, `.`, `..` or contains a `\`, or
    /// when the write fails or is refused.
    pub async fn put_file(&self, path: &str, json: &str) -> Result<bool, MonitorError> {
        let bad = |part: &str| matches!(part, "" | "." | "..") || part.contains('\\');
        if path.split('/').any(bad) {
            return Err(MonitorError::Store(format!("invalid file path {path:?}")));
        }
        let Some((folders, name)) = path.rsplit_once('/') else {
            return self.backend.create(path, json).await;
        };
        let folder = folders.split('/').fold(None::<Backend>, |parent, part| {
            Some(parent.as_ref().unwrap_or(&self.backend).child(part))
        });
        folder.as_ref().unwrap_or(&self.backend).create(name, json).await
    }
```

- [ ] **Step 4: Run the tests**

Run: `cargo test -p gadk-eval-monitor`
Expected: all pass.

- [ ] **Step 5: Changelog and commit**

Add under `### Added`: ``- `gadk-eval-monitor`: `ReportStore::put_file` stores a JSON file beside the reports unless it exists.``

```bash
cargo fmt --all && cargo clippy -p gadk-eval-monitor --all-targets --all-features -- -D warnings
git add CHANGELOG.md crates/gadk-eval-monitor && git commit -m "feat(eval-monitor): store a file beside the reports"
```

---

### Task 3: Prepare release 0.6.2

**Implements:** the Global Constraint "gadk crates come from crates.io, at `0.6.2`" (needed by R19 to R21)

**Files:**
- Modify: `Cargo.toml` — `[workspace.package] version`, every `gadk-*` line of `[workspace.dependencies]`, the `=0.6.1` pin of `gadk-guard`
- Modify: `Cargo.lock`, `CHANGELOG.md`

**Interfaces:**
- Consumes: Tasks 1 and 2.
- Produces: version `0.6.2` of all 44 crates, unpublished.

- [ ] **Step 1: Change the versions.** The release commit `448e4f3d` (0.6.1) is the model.

```bash
sed -i '' -E '/^version = "0\.6\.1"$/s/0\.6\.1/0.6.2/; /^gadk(-[a-z0-9-]+)? = \{ path/s/version = "(=?)0\.6\.1"/version = "\10.6.2"/' Cargo.toml
cargo check --workspace   # rewrites the versions in Cargo.lock
git diff --stat           # Cargo.toml and Cargo.lock, the same number of lines added and removed
grep -c '0\.6\.1' Cargo.toml   # 0
```

- [ ] **Step 2: Changelog.** Put `## [0.6.2] - <today, YYYY-MM-DD>` under an empty `## [Unreleased]`. At the end of the file point `[Unreleased]` at `v0.6.2...HEAD` and add `[0.6.2]: https://github.com/sirhco/gadk-rust/compare/v0.6.1...v0.6.2`, as for 0.6.1.

- [ ] **Step 3: Run CI's checks.** Independent ones side by side, each with its own target folder in the scratch directory `$S`:

```bash
(CARGO_TARGET_DIR=$S/t1 CARGO_BUILD_JOBS=6 cargo clippy --workspace --all-targets --all-features -- -D warnings; echo "clippy $?") &
(CARGO_TARGET_DIR=$S/t2 CARGO_BUILD_JOBS=6 CARGO_PROFILE_DEV_DEBUG=0 cargo test --workspace --all-features; echo "test $?") &
(CARGO_TARGET_DIR=$S/t3 CARGO_BUILD_JOBS=4 cargo +1.95 build --workspace --all-features; echo "msrv $?") &
(cargo fmt --all --check && cargo deny check && for f in check-workspace-deps check_workspace_deps_test check_no_chrono_test check-no-chrono check_go_refs_test check-go-refs gen_console_client_test; do python3 scripts/$f.py || exit 1; done && python3 scripts/gen-console-client.py --check; echo "scripts $?") &
wait
cargo publish --workspace --dry-run --allow-dirty   # packages 44 crates
```

Expected: every line ends with `0`; the dry run ends with `aborting upload due to dry run`.

- [ ] **Step 4: Commit**

```bash
git add Cargo.toml Cargo.lock CHANGELOG.md && git commit -m "chore: release 0.6.2"
```

- [ ] **Step 5: Stop.** The controller asks the owner for permission to push the branch. The owner merges, tags and publishes. Phase 2 can start meanwhile, up to its Task 4.
