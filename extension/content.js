// Ultra-lean Content Script: strictly throttled DOM observer, zero dead sleeps,
// auto-inject on first turn of new chats, parallel JSONL execution, real image/text attachments.
(() => {
  if (window.__mcpWebBridgeLoaded) return;
  window.__mcpWebBridgeLoaded = true;

  const PROCESSED = new WeakSet();
  const MAX_INLINE_CHARS = 32000;
  let cfg = {
    enabled: true,
    autoExecute: true,
    autoInsert: true,
    autoSubmit: true,
    autoInjectFirstTurn: true,
  };
  let cachedPrompt = "";
  let scanTimer = null;
  let running = false;
  let injecting = false;

  const sendBg = (msg) =>
    new Promise((resolve) => chrome.runtime.sendMessage(msg, (res) => resolve(res || { ok: false })));

  function ensureDropBridge() {
    if (document.getElementById("mcp-web-bridge-drop-script")) return;
    const s = document.createElement("script");
    s.id = "mcp-web-bridge-drop-script";
    s.src = chrome.runtime.getURL("drag_drop.js");
    (document.head || document.documentElement).appendChild(s);
  }

  function findComposer() {
    return (
      document.querySelector(".ql-editor[contenteditable='true']") ||
      document.querySelector("div[contenteditable='true'][role='textbox']") ||
      document.querySelector("textarea")
    );
  }

  function findSendButton() {
    return (
      document.querySelector('button[aria-label*="发送"], button[aria-label*="Send"]') ||
      document.querySelector('button.send-button:not([disabled])') ||
      document.querySelector('button[data-testid="send-button"]:not([disabled])')
    );
  }

  function isGenerating() {
    return Boolean(
      document.querySelector(
        'button[aria-label*="停止"], button[aria-label*="Stop"], button[data-testid="stop-button"]'
      )
    );
  }

  function getComposerText(el) {
    if (!el) return "";
    return el.tagName === "TEXTAREA" ? el.value || "" : el.innerText || "";
  }

  function setComposerText(el, text) {
    if (!el) return false;
    el.focus();
    if (el.tagName === "TEXTAREA") {
      el.value = text;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    } else {
      el.innerText = text;
      el.dispatchEvent(new InputEvent("input", { bubbles: true, data: text }));
    }
    return true;
  }

  function insertIntoComposer(text) {
    const el = findComposer();
    if (!el) return false;
    const prev = getComposerText(el).trim();
    return setComposerText(el, prev ? `${prev}\n\n${text}` : text);
  }

  function pageHasPromptAlready() {
    const bodyTxt = document.body?.innerText || "";
    return (
      bodyTxt.includes("[MCP Web Bridge") ||
      bodyTxt.includes("[SuperAssistant tools") ||
      bodyTxt.includes("function_call_start")
    );
  }

  async function refreshCachedPrompt() {
    const res = await sendBg({ type: "bridge:prompt" });
    if (res.ok && res.prompt) cachedPrompt = res.prompt;
    return cachedPrompt;
  }

  function maybePrependPromptBeforeSend() {
    if (!cfg.enabled || !cfg.autoInjectFirstTurn || injecting) return false;
    if (!cachedPrompt || pageHasPromptAlready()) return false;
    const el = findComposer();
    if (!el) return false;
    const cur = getComposerText(el).trim();
    if (!cur || cur.includes("[MCP Web Bridge") || cur.includes("<system>")) return false;
    injecting = true;
    try {
      setComposerText(el, `${cachedPrompt}\n\n${cur}`);
    } finally {
      setTimeout(() => (injecting = false), 500);
    }
    return true;
  }

  async function attachFile(fileName, fileType, dataUrl) {
    ensureDropBridge();
    window.postMessage({ type: "MCP_WEB_BRIDGE_ATTACH", fileName, fileType, dataUrl }, "*");
    await new Promise((r) => setTimeout(r, 250));
  }

  function parseJsonlCalls(rawText) {
    const calls = new Map();
    for (const line of rawText.split(/\r?\n/)) {
      const s = line.trim();
      if (!s.startsWith("{") || !s.endsWith("}")) continue;
      let obj;
      try {
        obj = JSON.parse(s);
      } catch {
        continue;
      }
      const id = obj.call_id ?? 1;
      if (obj.type === "function_call_start" && obj.name) {
        calls.set(id, { call_id: id, name: obj.name, args: {}, complete: false });
      } else if (obj.type === "parameter" && obj.key && calls.has(id)) {
        let val = obj.value;
        if (typeof val === "string" && /^[\[{]/.test(val.trim())) {
          try {
            val = JSON.parse(val);
          } catch {}
        }
        calls.get(id).args[obj.key] = val;
      } else if (obj.type === "function_call_end" && calls.has(id)) {
        calls.get(id).complete = true;
      }
    }
    return [...calls.values()].filter((c) => c.complete);
  }

  async function executeBlock(preEl, calls) {
    if (running) return;
    running = true;
    try {
      const resultBlocks = [];
      for (const call of calls) {
        const res = await sendBg({ type: "bridge:call-tool", name: call.name, args: call.args });
        if (!res.ok) {
          resultBlocks.push(
            `<function_result call_id="${call.call_id}" name="${call.name}">\nERROR: ${res.error}\n</function_result>`
          );
          continue;
        }
        const parts = Array.isArray(res.result?.content) ? res.result.content : [];
        const texts = parts.filter((p) => p.type === "text" && p.text).map((p) => p.text);
        const imgs = parts.filter((p) => p.type === "image" && p.data);

        for (let i = 0; i < imgs.length; i++) {
          const mt = imgs[i].mimeType || "image/png";
          const ext = mt.includes("jpeg") || mt.includes("jpg") ? "jpg" : "png";
          await attachFile(`${call.name}_${call.call_id}_${i}.${ext}`, mt, `data:${mt};base64,${imgs[i].data}`);
        }

        let body = texts.join("\n");
        if (!body && imgs.length > 0) body = `[Attached ${imgs.length} image(s)]`;
        if (!body) body = JSON.stringify(res.result ?? {});

        if (body.length > MAX_INLINE_CHARS) {
          const b64 = btoa(unescape(encodeURIComponent(body)));
          await attachFile(`${call.name}_${call.call_id}.txt`, "text/plain", `data:text/plain;base64,${b64}`);
          body = `[Output (${body.length} chars) attached as ${call.name}_${call.call_id}.txt]\n${body.slice(0, 1200)}`;
        }
        resultBlocks.push(
          `<function_result call_id="${call.call_id}" name="${call.name}">\n${body}\n</function_result>`
        );
      }

      if (cfg.autoInsert && resultBlocks.length > 0) {
        insertIntoComposer(resultBlocks.join("\n\n"));
        if (cfg.autoSubmit) {
          await new Promise((r) => setTimeout(r, 120));
          const btn = findSendButton();
          if (btn && !btn.disabled) btn.click();
        }
      }
      preEl.dataset.mcpBridgeDone = "1";
    } finally {
      running = false;
    }
  }

  function scanForCalls() {
    if (!cfg.enabled || !cfg.autoExecute || running || isGenerating()) return;
    const pres = document.querySelectorAll("pre, code");
    for (const el of pres) {
      if (PROCESSED.has(el) || el.dataset.mcpBridgeDone === "1") continue;
      const txt = el.textContent || "";
      if (!txt.includes('"function_call_end"')) continue;
      const calls = parseJsonlCalls(txt);
      if (calls.length > 0) {
        PROCESSED.add(el);
        executeBlock(el, calls);
        break;
      }
    }
  }

  function mountFloatingPill() {
    if (document.getElementById("mcp-web-bridge-pill")) return;
    const pill = document.createElement("button");
    pill.id = "mcp-web-bridge-pill";
    pill.textContent = "⚡ 注入 MCP 指令";
    pill.title = "手动插入最新完整精简指令（默认新对话首轮已自动注入）";
    Object.assign(pill.style, {
      position: "fixed",
      right: "18px",
      bottom: "18px",
      zIndex: "999999",
      background: "#161b22",
      color: "#58a6ff",
      border: "1px solid #30363d",
      borderRadius: "999px",
      padding: "7px 14px",
      fontSize: "12px",
      fontWeight: "600",
      cursor: "pointer",
      boxShadow: "0 4px 14px rgba(0,0,0,.35)",
    });
    pill.onclick = async () => {
      pill.textContent = "⏳ 拉取中...";
      const p = await refreshCachedPrompt();
      if (p) {
        insertIntoComposer(p);
        pill.textContent = "✅ 已注入指令";
      } else {
        pill.textContent = "❌ 网关未连接";
      }
      setTimeout(() => (pill.textContent = "⚡ 注入 MCP 指令"), 2000);
    };
    document.body.appendChild(pill);
  }

  async function init() {
    const res = await sendBg({ type: "bridge:get-config" });
    if (res.ok && res.config) cfg = { ...cfg, ...res.config };
    mountFloatingPill();
    refreshCachedPrompt();

    // Prepend cached MCP prompt automatically on turn 1 of a fresh chat (Enter or Send click)
    document.addEventListener(
      "keydown",
      (ev) => {
        if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
          maybePrependPromptBeforeSend();
        }
      },
      true
    );
    document.addEventListener(
      "pointerdown",
      (ev) => {
        const btn = ev.target?.closest?.("button");
        if (btn && btn === findSendButton()) {
          maybePrependPromptBeforeSend();
        }
      },
      true
    );

    // Mark historical pre blocks already on screen at load so old tool cards never re-run
    for (const el of document.querySelectorAll("pre, code")) {
      if ((el.textContent || "").includes('"function_call_end"')) PROCESSED.add(el);
    }

    const observer = new MutationObserver(() => {
      if (scanTimer) return;
      scanTimer = setTimeout(() => {
        scanTimer = null;
        scanForCalls();
      }, 200);
    });
    observer.observe(document.body, { childList: true, subtree: true });

    chrome.storage.onChanged.addListener((changes) => {
      for (const [k, v] of Object.entries(changes)) cfg[k] = v.newValue;
    });
  }

  init();
})();
