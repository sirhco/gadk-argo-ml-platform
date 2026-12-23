//! A team folder in a temporary directory, and a server for it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse as _;
use gadk_platform::env::MapEnv;
use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _};
use gadk_server::authn::{Authenticator, AuthnError, Caller, custom};
use runtime::agent::{AgentBundle, LoadOptions, Team};
use runtime::serve::{ServeConfig, serve};
use runtime::tools::EndpointKind;
use serde_json::{Value, json};
use tokio::sync::oneshot;

pub const AGENT: &str =
    "name: bot\ndescription: A test agent.\nmodel: main\ninstruction: Be brief.\n";

/// A `models.yaml` whose `main` model has these replies.
pub fn main_model(replies: &str) -> String {
    format!(
        "models:\n  main: {{provider: fake, model: f, price: {{input: 1, output: 1}}, replies: [{replies}]}}\n"
    )
}

pub struct TeamDir {
    pub dir: tempfile::TempDir,
    /// The environment variables the team sees.
    pub env: MapEnv,
}

impl TeamDir {
    pub fn new(models: &str) -> Self {
        let t = Self {
            dir: tempfile::tempdir().unwrap(),
            env: MapEnv::default(),
        };
        t.write("models.yaml", models);
        t.write("tools.yaml", "tools: {}\n");
        t.write("agents/bot/agent.yaml", AGENT);
        t
    }

    pub fn write(&self, path: &str, text: &str) -> &Self {
        let path = self.dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        self
    }

    pub fn agent_dir(&self) -> PathBuf {
        self.dir.path().join("agents/bot")
    }

    pub fn team(&self) -> Team {
        let p = self.dir.path();
        let env = Arc::new(self.env.clone());
        Team::load(&p.join("models.yaml"), &p.join("tools.yaml"), env).unwrap()
    }

    pub async fn prompt(&self, name: &str, text: &str, production: bool) -> u32 {
        save_prompt(&self.agent_dir().join("prompts"), name, text, production).await
    }

    pub async fn start(&self) -> TestServer {
        self.start_with(ServeConfig::local(), Duration::ZERO).await
    }

    pub async fn start_with(&self, cfg: ServeConfig, prompt_refresh: Duration) -> TestServer {
        let team = self.team();
        let options = LoadOptions {
            prompt_refresh,
            ..LoadOptions::new(EndpointKind::Test)
        };
        let bundle = AgentBundle::load(&self.agent_dir(), &team, &options)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            serve(listener, &bundle, cfg, async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
        });
        let server = TestServer {
            addr,
            team,
            stop: Some(stop),
            task,
            http: reqwest::Client::new(),
        };
        while server
            .http
            .get(server.url("/healthz"))
            .send()
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        server
    }
}

pub async fn save_prompt(dir: &Path, name: &str, text: &str, production: bool) -> u32 {
    std::fs::create_dir_all(dir).unwrap();
    let store = FileStore::new(dir);
    let new = NewVersion {
        name: name.into(),
        template: text.into(),
        config: None,
        author: String::new(),
        message: String::new(),
    };
    let version = store.create_version(new).await.unwrap().version;
    if production {
        store
            .set_label(name, &Label::production(), version, None)
            .await
            .unwrap();
    }
    version
}

pub struct TestServer {
    pub addr: SocketAddr,
    pub team: Team,
    pub stop: Option<oneshot::Sender<()>>,
    pub task: tokio::task::JoinHandle<()>,
    pub http: reqwest::Client,
}

impl TestServer {
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    pub async fn session(&self, id: &str) {
        let r = self
            .http
            .post(self.url(&format!("/apps/bot/users/u/sessions/{id}")))
            .bearer_auth("good")
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    }

    pub async fn run(&self, path: &str, session: &str) -> reqwest::Response {
        self.http
            .post(self.url(path))
            .bearer_auth("good")
            .json(&run_body(session))
            .send()
            .await
            .unwrap()
    }

    /// The status and body of a run in a new session.
    pub async fn run_text(&self, path: &str, session: &str) -> (u16, String) {
        self.session(session).await;
        let r = self.run(path, session).await;
        (r.status().as_u16(), r.text().await.unwrap())
    }

    pub fn calls(&self, model: &str) -> usize {
        self.team.models.fake(model).unwrap().calls()
    }
}

pub fn run_body(session: &str) -> Value {
    json!({
        "appName": "bot", "userId": "u", "sessionId": session, "streaming": true,
        "newMessage": {"role": "user", "parts": [{"text": "hello"}]}
    })
}

/// Accepts the bearer token `good` as user `u`, and `other` as user `other`.
pub fn token_auth() -> Arc<dyn Authenticator> {
    custom(|parts| {
        let token = parts.headers.get("authorization");
        let user = match token.map(|v| v.as_bytes()) {
            Some(b"Bearer good") => Some("u"),
            Some(b"Bearer other") => Some("other"),
            _ => None,
        };
        async move {
            let user = user.ok_or(AuthnError::Unauthenticated(None))?;
            Ok(Some(Caller {
                user_id: user.into(),
                claims: None,
            }))
        }
    })
}

/// An MCP server with the tools `lookup` and `delete`.
#[derive(Clone, Default)]
pub struct McpStub {
    pub url: String,
    /// The `Authorization` header and the method of each request, with the tool for a call.
    pub requests: Arc<Mutex<Vec<(String, String)>>>,
}

impl McpStub {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stub = Self {
            url: format!("http://{}/mcp", listener.local_addr().unwrap()),
            ..Self::default()
        };
        let seen = stub.requests.clone();
        let app = axum::Router::new().route(
            "/mcp",
            axum::routing::post(
                move |headers: HeaderMap, axum::Json(req): axum::Json<Value>| async move {
                    let auth = headers.get("authorization");
                    let auth = auth.map_or("", |v| v.to_str().unwrap()).to_owned();
                    let method = req["method"].as_str().unwrap();
                    let tool = req["params"]["name"].as_str().filter(|_| method == "tools/call");
                    let what = tool.map_or(method.to_owned(), |t| format!("{method} {t}"));
                    seen.lock().unwrap().push((auth, what));
                    let tool = |name: &str| json!({"name": name, "description": name, "inputSchema": {"type": "object"}});
                    let result = match method {
                        "initialize" => json!({
                            "protocolVersion": req["params"]["protocolVersion"],
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "stub", "version": "1"}
                        }),
                        "tools/list" => json!({"tools": [tool("lookup"), tool("delete")]}),
                        "tools/call" => json!({"content": [{"type": "text", "text": "found it"}]}),
                        _ => return StatusCode::ACCEPTED.into_response(),
                    };
                    let reply = json!({"jsonrpc": "2.0", "id": req["id"], "result": result});
                    axum::Json(reply).into_response()
                },
            ),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        stub
    }

    /// The tools that were called.
    pub fn calls(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        let calls = requests
            .iter()
            .filter_map(|(_, m)| m.strip_prefix("tools/call "));
        calls.map(str::to_owned).collect()
    }
}

/// How a [`Bucket`] answers an upload.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Answer {
    /// Stores nothing.
    Refuse(u16),
    /// Stores the object but fails to say so.
    Lose,
    /// Stores nothing and never answers.
    Hang,
}

/// A stand-in for Cloud Storage that only takes new objects.
#[derive(Clone, Default)]
pub struct Bucket {
    pub host: String,
    pub objects: Arc<Mutex<BTreeMap<String, String>>>,
    /// The answers to the next uploads whose name contains the text; then it works.
    pub script: Arc<Mutex<Vec<(&'static str, Answer)>>>,
}

impl Bucket {
    pub async fn start(script: &[(&'static str, Answer)]) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bucket = Self {
            host: listener.local_addr().unwrap().to_string(),
            script: Arc::new(Mutex::new(script.to_vec())),
            ..Self::default()
        };
        let state = bucket.clone();
        let upload = move |uri: axum::http::Uri, body: String| async move {
            match state.upload(&uri, body) {
                Some(answer) => answer,
                None => std::future::pending().await,
            }
        };
        let app =
            axum::Router::new().route("/upload/storage/v1/b/bucket/o", axum::routing::post(upload));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        bucket
    }

    fn upload(&self, uri: &axum::http::Uri, body: String) -> Option<(StatusCode, &'static str)> {
        let query = url::form_urlencoded::parse(uri.query().unwrap().as_bytes());
        let name = query
            .into_iter()
            .find(|(k, _)| k == "name")
            .unwrap()
            .1
            .into_owned();
        let mut script = self.script.lock().unwrap();
        let next = script.iter().position(|(part, _)| name.contains(part));
        let answer = next.map(|i| script.remove(i).1);
        let status = match answer {
            Some(Answer::Hang) => return None,
            Some(Answer::Refuse(status)) => {
                return Some((StatusCode::from_u16(status).unwrap(), "{}"));
            }
            Some(Answer::Lose) => StatusCode::SERVICE_UNAVAILABLE,
            None => StatusCode::OK,
        };
        let mut objects = self.objects.lock().unwrap();
        // What Cloud Storage says to an account that may only create objects.
        if objects.contains_key(&name) {
            return Some((StatusCode::FORBIDDEN, "{}"));
        }
        objects.insert(name, body);
        Some((status, "{}"))
    }

    pub fn env(&self) -> MapEnv {
        MapEnv([("STORAGE_EMULATOR_HOST".to_owned(), self.host.clone())].into())
    }

    /// The objects under `lab/<folder>/`, by the rest of their name.
    pub fn folder(&self, folder: &str) -> Vec<(String, Value)> {
        let objects = self.objects.lock().unwrap();
        let prefix = format!("lab/{folder}/");
        let of_folder = objects.iter().filter_map(|(name, text)| {
            let rest = name.strip_prefix(&prefix)?;
            Some((rest.to_owned(), serde_json::from_str(text).unwrap()))
        });
        of_folder.collect()
    }
}
