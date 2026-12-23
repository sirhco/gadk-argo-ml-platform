//! `ToolCatalog`: the remote tools of `tools.yaml`, and the `RemoteTool` factory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gadk_agent::Toolset;
use gadk_agent::tool::ToolPredicate;
use gadk_configurable::{ConfigError, GoMap, GoValue, ToolsetFactory};
use gadk_platform::env::EnvProvider;
use parking_lot::Mutex;

use crate::config::{ToolEntry, ToolType, ToolsFile};
use crate::error::{Problem, Problems};

/// The built-in tools an agent may use. The others would start programs (`McpToolset`), escape
/// the run limits (`AgentTool`) or need functions compiled in (`LongRunningFunctionTool`).
pub const ALLOWED_TOOLS: [&str; 6] = [
    "RemoteTool",
    "exit_loop",
    "google_search",
    "url_context",
    "google_maps_grounding",
    "ExampleTool",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointKind {
    Live,
    Test,
}

/// The names of the tools that agents were given.
pub type UsedTools = Arc<Mutex<BTreeSet<String>>>;

/// Builds toolsets by their `tools.yaml` name.
pub struct ToolCatalog {
    entries: BTreeMap<String, ToolEntry>,
    /// The directory of `tools.yaml`.
    dir: PathBuf,
    env: Arc<dyn EnvProvider>,
}

/// Reads the OpenAPI documents, so that a broken one is found before a tool is used.
pub fn check_specs(file: &ToolsFile, dir: &Path) -> Problems {
    let mut problems = Problems::default();
    for tool in file.tools.values() {
        let Some(spec) = &tool.spec else { continue };
        let path = dir.join(spec);
        let checked = gadk_openapi::OpenApiSpec::from_file(&path).and_then(|doc| {
            let cfg = gadk_openapi::OpenApiConfig::new().base_url(tool.endpoints.live.clone());
            gadk_openapi::OpenApiToolset::new(&doc, cfg)
        });
        problems.check(checked.map_err(|e| Problem::new(&path, e)));
    }
    problems
}

/// The arguments of a `RemoteTool`.
struct RemoteArgs {
    endpoint: String,
    tools: Option<Vec<String>>,
}

fn remote_args(args: Option<&GoMap>) -> Result<RemoteArgs, String> {
    let args = args.ok_or("RemoteTool: args.endpoint is required")?;
    if let Some(key) = args.keys().find(|k| *k != "endpoint" && *k != "tools") {
        return Err(format!("RemoteTool: unknown key args.{key}"));
    }
    let Some(GoValue::String(endpoint)) = args.get("endpoint") else {
        return Err("RemoteTool: args.endpoint must be the name of a tool in tools.yaml".into());
    };
    let tools = match args.get("tools") {
        None => None,
        Some(GoValue::Seq(items)) => Some(
            items
                .iter()
                .map(|v| match v {
                    GoValue::String(s) => Ok(s.clone()),
                    _ => Err("RemoteTool: args.tools must be a list of names".to_owned()),
                })
                .collect::<Result<_, _>>()?,
        ),
        Some(_) => return Err("RemoteTool: args.tools must be a list of names".into()),
    };
    Ok(RemoteArgs {
        endpoint: endpoint.clone(),
        tools,
    })
}

impl ToolCatalog {
    pub fn new(file: ToolsFile, dir: PathBuf, env: Arc<dyn EnvProvider>) -> Self {
        Self {
            entries: file.tools,
            dir,
            env,
        }
    }

    /// The factory registered as `RemoteTool`. With `stand_ins` it checks the arguments and
    /// contacts nothing. It adds the name of each tool it builds to `used`.
    pub fn factory(
        self: &Arc<Self>,
        kind: EndpointKind,
        stand_ins: bool,
        used: UsedTools,
    ) -> ToolsetFactory {
        let catalog = self.clone();
        Arc::new(move |_registry, _ctx, args| {
            let result = catalog
                .build(args.as_ref(), kind, stand_ins, &used)
                .map_err(ConfigError::msg);
            Box::pin(async move { result })
        })
    }

    /// The environment variable with the token of `tool`.
    pub fn bearer_env(&self, tool: &str) -> Option<&str> {
        let auth = self.entries.get(tool)?.auth.as_ref()?;
        Some(&auth.bearer_env)
    }

    fn build(
        &self,
        args: Option<&GoMap>,
        kind: EndpointKind,
        stand_ins: bool,
        used: &UsedTools,
    ) -> Result<Arc<dyn Toolset>, String> {
        let RemoteArgs {
            endpoint: name,
            tools,
        } = remote_args(args)?;
        let entry = self
            .entries
            .get(&name)
            .ok_or_else(|| format!("unknown tool {name:?} (not in tools.yaml)"))?;
        used.lock().insert(name.clone());
        let url = match kind {
            EndpointKind::Live => &entry.endpoints.live,
            EndpointKind::Test => entry.endpoints.test.as_ref().ok_or_else(|| {
                format!("tool {name:?} has no test endpoint (tools.{name}.endpoints.test)")
            })?,
        };
        if stand_ins {
            return Ok(Arc::new(NoTools(name)));
        }
        let auth = match &entry.auth {
            None => None,
            Some(a) => Some(gadk_auth::static_token(
                self.env
                    .var(&a.bearer_env)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("environment variable {} is not set", a.bearer_env))?,
            )),
        };
        let filter = tools.map(|names| -> ToolPredicate {
            Arc::new(move |_ctx, tool| names.iter().any(|n| n == tool.name()))
        });
        let failed = |e: String| format!("tool {name:?}: {e}");
        match entry.kind {
            ToolType::Mcp => {
                let mut cfg = gadk_mcp::Config::new(gadk_mcp::McpTransport::Endpoint(url.clone()));
                cfg.auth = auth;
                cfg.tool_filter = filter;
                let set = gadk_mcp::new(cfg).map_err(|e| failed(e.to_string()))?;
                Ok(Arc::new(set))
            }
            ToolType::Openapi => {
                let path = self.dir.join(entry.spec.clone().unwrap_or_default());
                let spec = gadk_openapi::OpenApiSpec::from_file(path)
                    .map_err(|e| failed(e.to_string()))?;
                let mut cfg = gadk_openapi::OpenApiConfig::new().base_url(url.clone());
                if let Some(a) = auth {
                    cfg = cfg.auth(a);
                }
                if let Some(f) = filter {
                    cfg = cfg.tool_filter(f);
                }
                let set = gadk_openapi::OpenApiToolset::new(&spec, cfg)
                    .map_err(|e| failed(e.to_string()))?;
                Ok(Arc::new(set))
            }
        }
    }
}

/// The stand-in for a remote toolset.
struct NoTools(String);

#[async_trait::async_trait]
impl Toolset for NoTools {
    fn name(&self) -> &str {
        &self.0
    }

    async fn tools(
        &self,
        _ctx: &gadk_agent::ReadonlyContext,
    ) -> Result<Vec<Arc<dyn gadk_agent::Tool>>, gadk_agent::ToolError> {
        Ok(Vec::new())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
