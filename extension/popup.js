const send = (msg) =>
  new Promise((resolve) => chrome.runtime.sendMessage(msg, (r) => resolve(r || { ok: false })));

async function refreshStatus() {
  const pill = document.getElementById("st");
  const res = await send({ type: "bridge:status" });
  if (res.ok && res.status) {
    pill.textContent = `在线 · ${res.status.toolCount} 工具`;
    pill.className = "dot ok";
  } else {
    pill.textContent = "未连接";
    pill.className = "dot err";
  }
}

async function init() {
  const res = await send({ type: "bridge:get-config" });
  const c = res.config || {};
  document.getElementById("baseUrl").value = c.baseUrl || "http://127.0.0.1:3006";
  document.getElementById("bearerToken").value = c.bearerToken || "";
  document.getElementById("enabled").checked = c.enabled !== false;
  document.getElementById("autoExecute").checked = c.autoExecute !== false;
  document.getElementById("autoInsert").checked = c.autoInsert !== false;
  document.getElementById("autoSubmit").checked = c.autoSubmit !== false;
  document.getElementById("autoInjectFirstTurn").checked = c.autoInjectFirstTurn !== false;
  await refreshStatus();
}

document.getElementById("saveBtn").onclick = async () => {
  await send({
    type: "bridge:set-config",
    patch: {
      baseUrl: document.getElementById("baseUrl").value.trim(),
      bearerToken: document.getElementById("bearerToken").value.trim(),
      enabled: document.getElementById("enabled").checked,
      autoExecute: document.getElementById("autoExecute").checked,
      autoInsert: document.getElementById("autoInsert").checked,
      autoSubmit: document.getElementById("autoSubmit").checked,
      autoInjectFirstTurn: document.getElementById("autoInjectFirstTurn").checked,
    },
  });
  await refreshStatus();
};

document.getElementById("dashBtn").onclick = () => {
  const base = document.getElementById("baseUrl").value.trim().replace(/\/+$/, "");
  chrome.tabs.create({ url: `${base}/ui` });
};

init();
