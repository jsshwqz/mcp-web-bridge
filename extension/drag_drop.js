// Page-context drag-and-drop bridge for attaching real images & large .txt files in Web AI chats
(() => {
  if (window.__mcpWebBridgeDropInstalled) return;
  window.__mcpWebBridgeDropInstalled = true;

  window.addEventListener("message", async (ev) => {
    if (ev.source !== window || ev.data?.type !== "MCP_WEB_BRIDGE_ATTACH") return;
    try {
      const { fileName, fileType, dataUrl } = ev.data;
      const resp = await fetch(dataUrl);
      const blob = await resp.blob();
      const file = new File([blob], fileName, { type: fileType, lastModified: Date.now() });
      const dt = new DataTransfer();
      dt.items.add(file);

      const target =
        document.querySelector("div[xapfileselectordropzone]") ||
        document.querySelector(".ql-editor") ||
        document.querySelector('div[contenteditable="true"]') ||
        document.querySelector("textarea");
      if (!target) return;

      for (const type of ["dragenter", "dragover", "drop"]) {
        target.dispatchEvent(
          new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt })
        );
      }
    } catch (e) {
      console.warn("[MCP Web Bridge] attach failed:", e);
    }
  });
})();
