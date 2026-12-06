pub const DASHBOARD_HTML: &str = r##"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>MCP Web Bridge Dashboard</title>
<style>
  :root { color-scheme: dark; --bg:#0d1117; --card:#161b22; --bd:#30363d; --fg:#e6edf3; --mut:#8b949e; --ok:#3fb950; --err:#f85149; --acc:#58a6ff; }
  * { box-sizing:border-box; }
  body { margin:0; font-family:system-ui,-apple-system,Segoe UI,sans-serif; background:var(--bg); color:var(--fg); padding:20px; }
  h1 { margin:0 0 6px; font-size:20px; display:flex; align-items:center; gap:10px; }
  .sub { color:var(--mut); font-size:13px; margin-bottom:18px; }
  .grid { display:grid; grid-template-columns:repeat(auto-fit,minmax(280px,1fr)); gap:14px; margin-bottom:16px; }
  .card { background:var(--card); border:1px solid var(--bd); border-radius:10px; padding:14px; }
  .card h2 { margin:0 0 10px; font-size:14px; color:var(--mut); text-transform:uppercase; letter-spacing:.04em; }
  .kv { display:flex; justify-content:space-between; padding:4px 0; font-size:13px; border-bottom:1px solid #21262d; }
  .kv:last-child { border-bottom:none; }
  .badge { display:inline-block; padding:2px 8px; border-radius:999px; font-size:12px; font-weight:600; }
  .ok { background:rgba(63,185,80,.15); color:var(--ok); }
  .err { background:rgba(248,81,73,.15); color:var(--err); }
  button { background:#21262d; color:var(--fg); border:1px solid var(--bd); border-radius:6px; padding:6px 12px; cursor:pointer; font-size:13px; }
  button:hover { border-color:var(--acc); color:var(--acc); }
  .row { display:flex; gap:8px; flex-wrap:wrap; margin-bottom:12px; }
  table { width:100%; border-collapse:collapse; font-size:12px; }
  th, td { text-align:left; padding:6px 8px; border-bottom:1px solid #21262d; }
  th { color:var(--mut); font-weight:600; }
  pre { background:#090d13; border:1px solid var(--bd); border-radius:8px; padding:10px; font-size:12px; overflow:auto; max-height:260px; white-space:pre-wrap; }
  code { font-family:ui-monospace,Consolas,monospace; }
</style>
</head>
<body>
  <h1>MCP Web Bridge <span id="pill" class="badge ok">Checking...</span></h1>
  <div class="sub">Rust 单文件有状态 Streamable HTTP 网关 · 持久化多路 MCP 托管 · 零 Node.js 依赖</div>

  <div class="row">
    <button onclick="refresh()">刷新状态</button>
    <button onclick="reloadTools()">重载 MCP 工具列表</button>
    <button onclick="copyPrompt()">复制精简 Web Prompt</button>
  </div>

  <div class="grid">
    <div class="card">
      <h2>端点与会话</h2>
      <div class="kv"><span>Streamable HTTP</span><code id="mcpUrl">-</code></div>
      <div class="kv"><span>活跃会话数</span><strong id="sessions">0</strong></div>
      <div class="kv"><span>累计调用次数</span><strong id="totalCalls">0</strong></div>
      <div class="kv"><span>远程隧道</span><code id="tunnelUrl">未启用</code></div>
    </div>
    <div class="card">
      <h2>托管 MCP 服务</h2>
      <div id="servers">加载中...</div>
    </div>
  </div>

  <div class="card" style="margin-bottom:16px;">
    <h2>最近工具调用延迟</h2>
    <table>
      <thead><tr><th>时间</th><th>服务</th><th>工具</th><th>状态</th><th>耗时</th></tr></thead>
      <tbody id="metrics"><tr><td colspan="5" style="color:var(--mut)">暂无记录</td></tr></tbody>
    </table>
  </div>

  <div class="card">
    <h2>预编译 Web AI 系统提示词 (GET /prompt)</h2>
    <pre id="promptBox">加载中...</pre>
  </div>

<script>
let cachedPrompt = "";
async function refresh() {
  try {
    const r = await fetch('/api/status');
    const d = await r.json();
    document.getElementById('pill').textContent = `在线 · ${d.toolCount} 个工具`;
    document.getElementById('pill').className = 'badge ok';
    document.getElementById('mcpUrl').textContent = d.mcpEndpoint;
    document.getElementById('sessions').textContent = d.activeSessions;
    document.getElementById('totalCalls').textContent = d.totalCalls;
    document.getElementById('tunnelUrl').textContent = d.tunnel?.publicMcpUrl || (d.tunnel?.enabled ? '连接中...' : '未启用');

    document.getElementById('servers').innerHTML = (d.servers || []).map(s =>
      `<div class="kv"><span><strong>${s.name}</strong> (PID ${s.pid ?? '-'}, 工具 ${s.toolCount})</span>` +
      `<span class="badge ${s.running ? 'ok' : 'err'}">${s.running ? 'Running' : 'Stopped'}</span></div>`
    ).join('') || '<div style="color:var(--mut)">无已启用服务</div>';

    const rows = (d.recentCalls || []).slice(0, 20).map(m =>
      `<tr><td>${m.timestamp.slice(11,19)}</td><td>${m.server}</td><td><code>${m.tool}</code></td>` +
      `<td><span class="badge ${m.ok ? 'ok' : 'err'}">${m.ok ? 'OK' : 'ERR'}</span></td><td>${m.durationMs} ms</td></tr>`
    ).join('');
    document.getElementById('metrics').innerHTML = rows || '<tr><td colspan="5" style="color:var(--mut)">暂无记录</td></tr>';

    const pr = await fetch('/prompt');
    cachedPrompt = await pr.text();
    document.getElementById('promptBox').textContent = cachedPrompt;
  } catch (e) {
    document.getElementById('pill').textContent = '离线';
    document.getElementById('pill').className = 'badge err';
  }
}
async function reloadTools() {
  await fetch('/api/reload', { method: 'POST' });
  await refresh();
}
async function copyPrompt() {
  if (!cachedPrompt) await refresh();
  await navigator.clipboard.writeText(cachedPrompt);
  alert('已复制 Web AI 精简提示词到剪贴板！');
}
refresh();
setInterval(refresh, 5000);
</script>
</body>
</html>
"##;
