use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex, RwLock};
use tracing::{error, info, warn};

use crate::config::{BridgeConfig, McpServerConfig};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallMetric {
    pub timestamp: String,
    pub server: String,
    pub tool: String,
    pub ok: bool,
    pub duration_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub name: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub tool_count: usize,
    pub restarts: u64,
    pub last_error: Option<String>,
}

struct ChildProcess {
    child: Child,
    stdin: Mutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next_id: AtomicU64,
    dynamic_tools: AtomicBool,
}

/// Extract the opt-in dynamic tool passthrough capability advertised by an MCP server
/// during `initialize` (`capabilities.experimental.cua_hub_dynamic_tools`).
fn extract_dynamic_tools_cap(init_resp: &Value) -> bool {
    init_resp["result"]["capabilities"]["experimental"]["cua_hub_dynamic_tools"]
        .as_bool()
        .unwrap_or(false)
}

impl ChildProcess {
    async fn spawn(name: &str, cfg: &McpServerConfig) -> Result<Arc<Self>> {
        let mut cmd = Command::new(&cfg.command);
        cmd.args(&cfg.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &cfg.cwd {
            if !cwd.trim().is_empty() {
                cmd.current_dir(cwd);
            }
        }
        for (k, v) in &cfg.env {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn MCP server `{name}` ({})", cfg.command))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("missing stdin for `{name}`"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("missing stdout for `{name}`"))?;
        let stderr = child.stderr.take();

        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let pending_reader = pending.clone();
        let srv_name = name.to_string();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(msg) => {
                        if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                            let tx = pending_reader.lock().await.remove(&id);
                            if let Some(tx) = tx {
                                let _ = tx.send(msg);
                            }
                        }
                    }
                    Err(_) => {
                        // Ignore non-JSON noise on stdout
                    }
                }
            }
            // Wake any remaining waiters if stdout closed
            let mut map = pending_reader.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(json!({
                    "jsonrpc": "2.0",
                    "error": { "code": -32000, "message": format!("MCP server `{srv_name}` stdout closed") }
                }));
            }
        });

        if let Some(stderr) = stderr {
            let srv_err = name.to_string();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        info!(target: "mcp_child", server = %srv_err, "{trimmed}");
                    }
                }
            });
        }

        let proc = Arc::new(Self {
            child,
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
            dynamic_tools: AtomicBool::new(false),
        });

        // MCP handshake: initialize + notifications/initialized
        let init_resp = proc
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "mcp-web-bridge", "version": env!("CARGO_PKG_VERSION") }
                }),
                Duration::from_secs(20),
            )
            .await
            .with_context(|| format!("MCP initialize handshake failed for `{name}`"))?;

        if let Some(err) = init_resp.get("error") {
            return Err(anyhow!("MCP initialize error from `{name}`: {err}"));
        }
        let dyn_tools = extract_dynamic_tools_cap(&init_resp);
        proc.dynamic_tools.store(dyn_tools, Ordering::Relaxed);
        if dyn_tools {
            info!(server = %name, "MCP server advertises dynamic atomic tool passthrough");
        }

        let _ = proc.notify("notifications/initialized", json!({})).await;

        Ok(proc)
    }

    async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut bytes = serde_json::to_vec(&payload)?;
        bytes.push(b'\n');

        {
            let mut stdin = self.stdin.lock().await;
            if let Err(e) = stdin.write_all(&bytes).await {
                self.pending.lock().await.remove(&id);
                return Err(anyhow!("write to MCP stdin failed: {e}"));
            }
            if let Err(e) = stdin.flush().await {
                self.pending.lock().await.remove(&id);
                return Err(anyhow!("flush MCP stdin failed: {e}"));
            }
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(_)) => Err(anyhow!("MCP child dropped response channel")),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(anyhow!(
                    "MCP request `{method}` timed out after {}s",
                    timeout.as_secs()
                ))
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let mut bytes = serde_json::to_vec(&payload)?;
        bytes.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(&bytes).await?;
        stdin.flush().await?;
        Ok(())
    }

    fn pid(&self) -> Option<u32> {
        self.child.id()
    }
}

struct ManagedServer {
    name: String,
    cfg: McpServerConfig,
    proc: Mutex<Option<Arc<ChildProcess>>>,
    tools: RwLock<Vec<Value>>,
    restarts: AtomicU64,
    last_error: RwLock<Option<String>>,
}

impl ManagedServer {
    fn new(name: String, cfg: McpServerConfig) -> Self {
        Self {
            name,
            cfg,
            proc: Mutex::new(None),
            tools: RwLock::new(Vec::new()),
            restarts: AtomicU64::new(0),
            last_error: RwLock::new(None),
        }
    }

    async fn ensure_started(&self) -> Result<Arc<ChildProcess>> {
        let mut guard = self.proc.lock().await;
        if let Some(p) = guard.as_ref() {
            return Ok(p.clone());
        }
        info!(server = %self.name, command = %self.cfg.command, "starting persistent MCP server");
        match ChildProcess::spawn(&self.name, &self.cfg).await {
            Ok(p) => {
                *self.last_error.write().await = None;
                *guard = Some(p.clone());
                Ok(p)
            }
            Err(e) => {
                *self.last_error.write().await = Some(e.to_string());
                Err(e)
            }
        }
    }

    async fn reset_process(&self, reason: &str) {
        let mut guard = self.proc.lock().await;
        *guard = None;
        self.restarts.fetch_add(1, Ordering::Relaxed);
        *self.last_error.write().await = Some(reason.to_string());
        warn!(server = %self.name, reason = %reason, "resetting dead MCP child process");
    }

    async fn refresh_tools(&self) -> Result<Vec<Value>> {
        let proc = self.ensure_started().await?;
        let resp = match proc
            .request("tools/list", json!({}), Duration::from_secs(20))
            .await
        {
            Ok(r) => r,
            Err(e) => {
                self.reset_process(&e.to_string()).await;
                let proc2 = self.ensure_started().await?;
                proc2
                    .request("tools/list", json!({}), Duration::from_secs(20))
                    .await?
            }
        };
        if let Some(err) = resp.get("error") {
            return Err(anyhow!("tools/list error from `{}`: {err}", self.name));
        }
        let tools = resp["result"]["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        *self.tools.write().await = tools.clone();
        Ok(tools)
    }

    async fn call_tool(&self, tool_name: &str, args: Value) -> Result<Value> {
        let timeout = Duration::from_secs(self.cfg.timeout_secs.max(10));
        let proc = self.ensure_started().await?;
        let params = json!({
            "name": tool_name,
            "arguments": args
        });
        match proc.request("tools/call", params.clone(), timeout).await {
            Ok(resp) => Ok(resp),
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("closed") || msg.contains("stdin") || msg.contains("dropped") {
                    self.reset_process(&msg).await;
                    let proc2 = self.ensure_started().await?;
                    proc2.request("tools/call", params, timeout).await
                } else {
                    Err(e)
                }
            }
        }
    }

    /// Whether the currently running child process accepts arbitrary atomic tool names
    /// via `tools/call` even when they are not listed in its `tools/list` response.
    async fn supports_dynamic_tools(&self) -> bool {
        self.proc
            .lock()
            .await
            .as_ref()
            .map(|p| p.dynamic_tools.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    async fn status(&self) -> ServerStatus {
        let pid = self.proc.lock().await.as_ref().and_then(|p| p.pid());
        ServerStatus {
            name: self.name.clone(),
            running: pid.is_some(),
            pid,
            tool_count: self.tools.read().await.len(),
            restarts: self.restarts.load(Ordering::Relaxed),
            last_error: self.last_error.read().await.clone(),
        }
    }
}

pub struct BridgeHub {
    pub config: BridgeConfig,
    servers: Vec<Arc<ManagedServer>>,
    /// Maps exposed tool name -> (server index, original tool name)
    route_table: RwLock<HashMap<String, (usize, String)>>,
    aggregated_tools: RwLock<Vec<Value>>,
    metrics: Mutex<VecDeque<CallMetric>>,
    total_calls: AtomicU64,
}

impl BridgeHub {
    pub fn new(config: BridgeConfig) -> Arc<Self> {
        let servers = config
            .servers
            .iter()
            .filter(|(_, s)| s.enabled)
            .map(|(name, s)| Arc::new(ManagedServer::new(name.clone(), s.clone())))
            .collect();
        Arc::new(Self {
            config,
            servers,
            route_table: RwLock::new(HashMap::new()),
            aggregated_tools: RwLock::new(Vec::new()),
            metrics: Mutex::new(VecDeque::with_capacity(64)),
            total_calls: AtomicU64::new(0),
        })
    }

    pub async fn start_all(&self) -> Result<()> {
        self.refresh_all_tools().await
    }

    pub async fn refresh_all_tools(&self) -> Result<()> {
        let multi = self.servers.len() > 1;
        let mut routes = HashMap::new();
        let mut all_tools = Vec::new();

        for (idx, srv) in self.servers.iter().enumerate() {
            match srv.refresh_tools().await {
                Ok(tools) => {
                    for mut tool in tools {
                        let orig_name = tool["name"].as_str().unwrap_or("").to_string();
                        if orig_name.is_empty() {
                            continue;
                        }
                        let exposed = if let Some(prefix) = &srv.cfg.tool_prefix {
                            format!("{prefix}{orig_name}")
                        } else if multi && routes.contains_key(&orig_name) {
                            format!("{}_{}", srv.name, orig_name)
                        } else {
                            orig_name.clone()
                        };
                        tool["name"] = Value::String(exposed.clone());
                        routes.insert(exposed, (idx, orig_name));
                        all_tools.push(tool);
                    }
                }
                Err(e) => {
                    error!(server = %srv.name, error = %e, "failed to load tools from MCP server");
                }
            }
        }

        *self.route_table.write().await = routes;
        *self.aggregated_tools.write().await = all_tools;
        Ok(())
    }

    /// Find an un-prefixed backend that opted in to dynamic atomic tool calls. Only used
    /// when `name` is absent from the cached/refreshed `tools/list` route table.
    async fn dynamic_fallback_server(&self) -> Option<usize> {
        for (idx, srv) in self.servers.iter().enumerate() {
            if srv.cfg.tool_prefix.is_some() {
                continue;
            }
            if srv.supports_dynamic_tools().await {
                return Some(idx);
            }
        }
        None
    }

    pub async fn list_tools(&self) -> Vec<Value> {
        let cached = self.aggregated_tools.read().await.clone();
        if !cached.is_empty() || self.servers.is_empty() {
            return cached;
        }
        let _ = self.refresh_all_tools().await;
        self.aggregated_tools.read().await.clone()
    }

    pub async fn call_tool(&self, name: &str, args: Value) -> Result<Value> {
        let started = Instant::now();
        self.total_calls.fetch_add(1, Ordering::Relaxed);

        let route = {
            let guard = self.route_table.read().await;
            guard.get(name).cloned()
        };
        let route = match route {
            Some(r) => Some(r),
            None => {
                let _ = self.refresh_all_tools().await;
                self.route_table.read().await.get(name).cloned()
            }
        };

        let (idx, orig_name) = match route {
            Some(pair) => pair,
            None => match self.dynamic_fallback_server().await {
                Some(srv_idx) => {
                    info!(tool = %name, server = %self.servers[srv_idx].name, "forwarding unlisted atomic tool to dynamic-capable backend");
                    (srv_idx, name.to_string())
                }
                None => return Err(anyhow!("unknown MCP tool `{name}`")),
            },
        };
        let srv = &self.servers[idx];
        let res = srv.call_tool(&orig_name, args).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;

        match res {
            Ok(mut rpc_resp) => {
                if let Some(err) = rpc_resp.get("error") {
                    self.record_metric(CallMetric {
                        timestamp: Utc::now().to_rfc3339(),
                        server: srv.name.clone(),
                        tool: name.to_string(),
                        ok: false,
                        duration_ms: elapsed_ms,
                        error: Some(err.to_string()),
                    })
                    .await;
                    return Ok(rpc_resp);
                }

                // Protect browser DOM from runaway single-tool text dumps while keeping images intact
                if let Some(result_obj) = rpc_resp.get_mut("result") {
                    cap_tool_result_text(result_obj, self.config.max_result_chars);
                }

                let is_err = rpc_resp["result"]["isError"].as_bool().unwrap_or(false);
                self.record_metric(CallMetric {
                    timestamp: Utc::now().to_rfc3339(),
                    server: srv.name.clone(),
                    tool: name.to_string(),
                    ok: !is_err,
                    duration_ms: elapsed_ms,
                    error: if is_err {
                        Some("tool returned isError=true".to_string())
                    } else {
                        None
                    },
                })
                .await;
                Ok(rpc_resp)
            }
            Err(e) => {
                self.record_metric(CallMetric {
                    timestamp: Utc::now().to_rfc3339(),
                    server: srv.name.clone(),
                    tool: name.to_string(),
                    ok: false,
                    duration_ms: elapsed_ms,
                    error: Some(e.to_string()),
                })
                .await;
                Err(e)
            }
        }
    }

    async fn record_metric(&self, m: CallMetric) {
        let mut q = self.metrics.lock().await;
        if q.len() >= 50 {
            q.pop_front();
        }
        q.push_back(m);
    }

    pub async fn server_statuses(&self) -> Vec<ServerStatus> {
        let mut out = Vec::with_capacity(self.servers.len());
        for s in &self.servers {
            out.push(s.status().await);
        }
        out
    }

    pub async fn recent_metrics(&self) -> Vec<CallMetric> {
        self.metrics.lock().await.iter().rev().cloned().collect()
    }

    pub fn total_calls(&self) -> u64 {
        self.total_calls.load(Ordering::Relaxed)
    }
}

fn cap_tool_result_text(result: &mut Value, max_chars: usize) {
    if max_chars == 0 {
        return;
    }
    let Some(parts) = result.get_mut("content").and_then(|v| v.as_array_mut()) else {
        return;
    };
    for part in parts {
        if part["type"].as_str() == Some("text") {
            if let Some(txt) = part["text"].as_str() {
                if txt.chars().count() > max_chars {
                    let head_len = (max_chars * 7) / 10;
                    let tail_len = max_chars.saturating_sub(head_len + 120);
                    let head: String = txt.chars().take(head_len).collect();
                    let total = txt.chars().count();
                    let tail: String = txt.chars().skip(total.saturating_sub(tail_len)).collect();
                    let omitted = total.saturating_sub(head_len + tail_len);
                    part["text"] = Value::String(format!(
                        "{head}\n\n... [mcp-web-bridge truncated {omitted} chars to keep browser responsive] ...\n\n{tail}"
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_capability_parsed_from_experimental_initialize() {
        let yes =
            json!({"result": {"capabilities": {"experimental": {"cua_hub_dynamic_tools": true}}}});
        let no = json!({"result": {"capabilities": {"tools": {}}}});
        assert!(extract_dynamic_tools_cap(&yes));
        assert!(!extract_dynamic_tools_cap(&no));
        assert!(!extract_dynamic_tools_cap(&Value::Null));
    }

    #[cfg(unix)]
    async fn start_fake_hub(dynamic_cap: bool) -> (Arc<BridgeHub>, std::path::PathBuf) {
        use std::io::Write;
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let tag = format!(
            "{}{}",
            if dynamic_cap { "on" } else { "off" },
            COUNTER.fetch_add(1, AtomicOrdering::Relaxed)
        );
        let dir =
            std::env::temp_dir().join(format!("bridge-fake-mcp-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake_mcp.py");
        let cap_json = if dynamic_cap {
            r#","experimental":{"cua_hub_dynamic_tools":True}"#
        } else {
            ""
        };
        let body = format!(
            r#"#!/usr/bin/env python3
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line: continue
    try: req = json.loads(line)
    except Exception: continue
    if "method" not in req: continue
    if "id" not in req: continue
    m = req["method"]
    if m == "initialize":
        r = {{"jsonrpc":"2.0","id":req["id"],"result":{{"protocolVersion":"2024-11-05","capabilities":{{"tools":{{}}{cap_json}}},"serverInfo":{{"name":"fake","version":"0.0.1"}}}}}}
    elif m == "tools/list":
        r = {{"jsonrpc":"2.0","id":req["id"],"result":{{"tools":[{{"name":"listed_tool","description":"listed","inputSchema":{{"type":"object"}}}}]}}}}
    elif m == "tools/call":
        tn = req.get("params",{{}}).get("name","")
        if tn == "ghost_unknown_tool":
            r = {{"jsonrpc":"2.0","id":req["id"],"result":{{"content":[{{"type":"text","text":"backend unknown tool"}}],"isError":True}}}}
        else:
            r = {{"jsonrpc":"2.0","id":req["id"],"result":{{"content":[{{"type":"text","text":"ran:"+tn}}],"isError":False}}}}
    else:
        r = {{"jsonrpc":"2.0","id":req["id"],"result":{{}}}}
    sys.stdout.write(json.dumps(r)+"\n"); sys.stdout.flush()
"#
        );
        let mut f = std::fs::File::create(&script).unwrap();
        f.write_all(body.as_bytes()).unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();

        let mut cfg = BridgeConfig::default();
        cfg.servers.insert(
            "fake".to_string(),
            McpServerConfig {
                enabled: true,
                command: script.display().to_string(),
                args: vec![],
                cwd: None,
                env: Default::default(),
                tool_prefix: None,
                timeout_secs: 15,
            },
        );
        let hub = BridgeHub::new(cfg);
        hub.start_all().await.unwrap();
        (hub, script)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unlisted_atomic_tools_forward_only_to_dynamic_capable_server() {
        let (hub, _s1) = start_fake_hub(true).await;
        let listed = hub.call_tool("listed_tool", json!({})).await.unwrap();
        assert_eq!(
            listed["result"]["content"][0]["text"],
            json!("ran:listed_tool"),
            "unexpected listed rpc: {listed}"
        );

        let unlisted = hub
            .call_tool("pointer_control", json!({"action": "status"}))
            .await
            .unwrap();
        assert_eq!(
            unlisted["result"]["isError"],
            json!(false),
            "expected passthrough success, got {unlisted}"
        );
        assert_eq!(
            unlisted["result"]["content"][0]["text"],
            json!("ran:pointer_control")
        );

        let ghost = hub
            .call_tool("ghost_unknown_tool", json!({}))
            .await
            .unwrap();
        assert_eq!(ghost["result"]["isError"], json!(true));
        assert_eq!(
            ghost["result"]["content"][0]["text"],
            json!("backend unknown tool")
        );

        let (hub2, _s2) = start_fake_hub(false).await;
        let err = hub2
            .call_tool("pointer_control", json!({}))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unknown MCP tool"),
            "expected bridge unknown tool rejection, got {err}"
        );
    }
}
