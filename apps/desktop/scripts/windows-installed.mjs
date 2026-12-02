// Launched only on the disposable Windows CI runner after the MSI installs and starts RecallOS.
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
// WebView2 exposes page targets directly. Some runtimes omit the browser-level
// Target methods that Chrome automation libraries use during discovery.
const endpoint = "http://127.0.0.1:19422/json/list";
let target;
let diagnostic = "waiting for discovery";
for (let i = 0; i < 120; i++) {
  try {
    const response = await fetch(endpoint, { signal: AbortSignal.timeout(1500) });
    const targets = await response.json();
    diagnostic = JSON.stringify(targets.map(({ type, url }) => ({ type, url })));
    target = targets.find(item => /^https?:\/\/tauri\.localhost\//.test(item.url) && item.webSocketDebuggerUrl);
    if (target) break;
  } catch (error) {
    diagnostic = error.cause?.message ?? error.message;
  }
  await delay(500);
}
assert.ok(target, `Installed WebView2 page missing: ${diagnostic}`);
const socket = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  socket.addEventListener("open", resolve, { once: true });
  socket.addEventListener("error", reject, { once: true });
});
try {
  const result = new Promise((resolve, reject) => {
    socket.addEventListener("message", ({ data }) => {
      const message = JSON.parse(data);
      if (message.id !== 1) return;
      if (message.error || message.result?.exceptionDetails)
        reject(new Error(JSON.stringify(message.error ?? message.result.exceptionDetails)));
      else resolve(message.result.result.value);
    });
    socket.addEventListener("close", () => reject(new Error("WebView2 closed during the installed UI test")));
  });
  async function exercise() {
    async function until(read, name) {
      for (let i = 0; i < 250; i++) {
        const value = read();
        if (value) return value;
        await new Promise(resolve => setTimeout(resolve, 100));
      }
      throw new Error(`Timed out waiting for ${name}: ${document.body.innerText.slice(0, 500)}`);
    }
    const element = (selector) => until(() => document.querySelector(selector), selector);
    const info = await window.__TAURI_INTERNALS__.invoke("connection_info");
    if (info.status !== "disconnected") throw new Error("Expected fresh install");
    (await element(".tabs button:nth-child(2)")).click();
    await element(".doc h1");
    (await element(".tabs button:nth-child(3)")).click();
    const composer = await element(".composer textarea");
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(
      composer, "merge Mod 6 Prac Report into Module 6 practical report"
    );
    composer.dispatchEvent(new Event("input", { bubbles: true }));
    await until(() => !document.querySelector(".composer textarea")?.disabled, "composer ready");
    composer.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    const state = expected => until(() => document.querySelector(".diff-card .state-pill")?.textContent === expected, expected);
    await state("Preview");
    (await element(".diff-card .btn.primary")).click();
    await state("Applied");
    (await element(".diff-card footer .btn")).click();
    await state("Undone");
    return true;
  }
  socket.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: {
    expression: `(${exercise})()`, awaitPromise: true, returnByValue: true,
  } }));
  assert.equal(await result, true);
  console.log("Installed WebView2 verified native IPC, Tree and Chat preview/apply/undo.");
} finally {
  socket.close();
}
