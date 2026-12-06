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
