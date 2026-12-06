// Ultra-lean MV3 Service Worker: Stateful Streamable HTTP MCP client (zero browser_* hijacking)
const DEFAULT_CFG = {
  baseUrl: "http://127.0.0.1:3006",
  bearerToken: "",
  autoExecute: true,
  autoInsert: true,
  autoSubmit: true,
  autoInjectFirstTurn: true,
  enabled: true,
};

let sessionId = "";
let rpcId = 1;

async function getCfg() {
  const stored = await chrome.storage.local.get(DEFAULT_CFG);
  return { ...DEFAULT_CFG, ...stored };
}

function authHeaders(cfg, extra = {}) {
  const h = {
    "Content-Type": "application/json",
    Accept: "application/json, text/event-stream",
    ...extra,
  };
  if (cfg.bearerToken) h.Authorization = `Bearer ${cfg.bearerToken}`;
  if (sessionId) h["mcp-session-id"] = sessionId;
  return h;
}

async function parseMcpResponse(resp) {
  const sid = resp.headers.get("mcp-session-id");
  if (sid) sessionId = sid;
  const ct = (resp.headers.get("content-type") || "").toLowerCase();
  const txt = await resp.text();
  if (ct.includes("text/event-stream")) {
    const dataLines = txt
      .split(/\r?\n/)
      .filter((l) => l.startsWith("data:"))
      .map((l) => l.slice(5).trim())
      .filter(Boolean);
    if (dataLines.length > 0) return JSON.parse(dataLines[dataLines.length - 1]);
  }
  return txt ? JSON.parse(txt) : {};
}

async function rpc(method, params = {}, timeoutMs = 90000) {
  const cfg = await getCfg();
  const url = `${cfg.baseUrl.replace(/\/+$/, "")}/mcp`;
  if (!sessionId && method !== "initialize") {
    await rpc(
      "initialize",
      {
        protocolVersion: "2025-03-26",
        capabilities: {},
        clientInfo: { name: "mcp-web-bridge-ext", version: "0.1.0" },
      },
      15000
    );
  }
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const resp = await fetch(url, {
      method: "POST",
      headers: authHeaders(cfg),
      body: JSON.stringify({ jsonrpc: "2.0", id: rpcId++, method, params }),
      signal: ctrl.signal,
    });
    if (!resp.ok) throw new Error(`HTTP ${resp.status}: ${await resp.text()}`);
    return await parseMcpResponse(resp);
  } finally {
    clearTimeout(timer);
  }
}

async function fetchStatus() {
  const cfg = await getCfg();
  const base = cfg.baseUrl.replace(/\/+$/, "");
  const r = await fetch(`${base}/api/status`, {
    headers: cfg.bearerToken ? { Authorization: `Bearer ${cfg.bearerToken}` } : {},
  });
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  return await r.json();
}

async function fetchPrompt() {
  const cfg = await getCfg();
  const base = cfg.baseUrl.replace(/\/+$/, "");
  const r = await fetch(`${base}/prompt`, {
    headers: cfg.bearerToken ? { Authorization: `Bearer ${cfg.bearerToken}` } : {},
  });
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  return await r.text();
}

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  (async () => {
    switch (msg?.type) {
      case "bridge:get-config":
        return { ok: true, config: await getCfg() };
      case "bridge:set-config": {
        const next = { ...(await getCfg()), ...(msg.patch || {}) };
        if (msg.patch?.baseUrl) sessionId = "";
        await chrome.storage.local.set(next);
        return { ok: true, config: next };
      }
      case "bridge:status":
        return { ok: true, status: await fetchStatus() };
      case "bridge:prompt":
        return { ok: true, prompt: await fetchPrompt() };
      case "bridge:call-tool": {
        const res = await rpc(
          "tools/call",
          { name: msg.name, arguments: msg.args || {} },
          90000
        );
        if (res.error) throw new Error(res.error.message || JSON.stringify(res.error));
        return { ok: true, result: res.result };
      }
      default:
        return { ok: false, error: `Unknown message type: ${msg?.type}` };
    }
  })()
    .then(sendResponse)
    .catch((err) => sendResponse({ ok: false, error: err?.message || String(err) }));
  return true;
});
