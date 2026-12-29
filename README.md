# MCP Web Bridge (`D:\mcp-web-bridge`)

Lightweight **Rust companion gateway + ultra-lean Chrome MV3 extension** that bridges local MCP servers (such as `cua-hub`, filesystem, Git, etc.) to Web AI chats (`gemini.google.com`, `aistudio.google.com`, `chatgpt.com`, `claude.ai`) with zero Node.js/PowerShell bridge bloat.

## Why Separate From `cua-hub`?
- **`cua-hub`** stays a pure universal desktop/browser MCP execution engine.
- **`mcp-web-bridge`** handles everything specific to Web AI chats: persistent multi-server stdio supervision, full stateful Streamable HTTP (`/mcp`, `Mcp-Session-Id`, 15s SSE keepalive), strict origin CORS whitelist, smart schema-preserving prompt compilation (`/prompt`), oversized text protection, live dashboard (`/ui`), and optional process-isolated Cloudflare Quick Tunnel (`--tunnel`, never touches V2Ray/Clash).

## Quick Start
1. Configure local MCP server(s) in `data/servers.json` (see `servers.example.json`).
2. Start the gateway:
   ```powershell
   D:\mcp-web-bridge\mcp-web-bridge.exe serve --config D:\mcp-web-bridge\data\servers.json
   ```
   - MCP endpoint: `http://127.0.0.1:3006/mcp`
   - Dashboard UI: `http://127.0.0.1:3006/ui`
   - Compiled prompt: `http://127.0.0.1:3006/prompt`
   - Health check: `http://127.0.0.1:3006/healthz`
3. Chrome Extension: Load `D:\mcp-web-bridge\extension\` as an unpacked extension in `chrome://extensions/` (or point any Streamable-HTTP-capable extension directly to `http://127.0.0.1:3006/mcp`).
4. In any **new** Web AI chat, click `⚡ 注入 MCP 指令` (or enable Auto-Inject on turn 1) so the model receives the live tool schemas before executing local tasks.


## Dynamic Tool Passthrough & Adaptive `cua-hub` Support (v0.2.0)
- **Opt-in dynamic tool forwarding**: when a backend MCP server advertises `capabilities.experimental.cua_hub_dynamic_tools = true` in `initialize`, the bridge still routes tools found in `tools/list` normally, but for names not in the cached list (even after a `tools/list` refresh) it forwards `tools/call` to that dynamic-capable backend instead of failing early with `Bridge error: unknown MCP tool`. The backend validates the tool name itself (returning its own `isError` result for genuinely unknown tools). Backends without the capability (or with `toolPrefix` namespaces) keep the original `unknown MCP tool` behavior unchanged.
- **Dynamic catalog prompt hints**: when a `skill` tool is present in `tools/list`, `/prompt` includes a one-line dynamic catalog rule explaining that atomic tools can be called by exact name or discovered/invoked via `skill(action="discover" | "recommend" | "invoke")`, and recommends reading `_next_tools` hints attached to tool results by adaptive `cua-hub` (`--tools super`).
- **Long enum preview**: `format_type` now previews the first 8 enum values plus `…` instead of omitting enum details entirely when a parameter has more than 8 enum values (fixes `skill.action` rendering in `/prompt`).

## Official GitHub Releases
Push tag `v0.2.0` (or run **Release mcp-web-bridge** workflow) to build Windows x64 MSVC binary on `windows-latest` (with fmt/clippy/test gates) and attach `mcp-web-bridge-windows-x64-<ver>.zip` plus `SHA256SUMS.txt` to a draft GitHub Release for verification before publishing. No npm / MCP Registry publishing is involved.
