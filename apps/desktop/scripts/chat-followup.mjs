// Exercise the production Chat UI and the real hub against a deterministic Codex CLI.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { copyFile, chmod, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import puppeteer from "puppeteer-core";
import { preview } from "vite";

const directory = await mkdtemp(join(tmpdir(), "recallos-chat-"));
const hub = resolve(process.env.RECALLOS_HUB_BIN ?? "../../target/debug/recallos-hub");
const db = ["--database", join(directory, "hub.sqlite")];
let browser, ui, daemon;
try {
  const codex = join(directory, "codex");
  const auth = join(directory, "auth.json");
  await copyFile("../../crates/recallos-hub/tests/fixtures/codex.py", codex);
  await chmod(codex, 0o700);
  await writeFile(auth, "{}");
  const { token } = JSON.parse(execFileSync(hub, [...db, "client", "create", "--name", "fixture", "--admin"]));
  const socket = createServer().listen(0, "127.0.0.1");
  await once(socket, "listening");
  const address = "127.0.0.1:" + socket.address().port;
  await new Promise(resolve => socket.close(resolve));
  const origin = "http://" + address;
  daemon = spawn(hub, [...db, "serve", "--bind", address], {
    stdio: "inherit",
    env: { ...process.env, RECALLOS_CODEX_BIN: codex, RECALLOS_CODEX_AUTH_FILE: auth, RECALLOS_CODEX_MODEL: "fixture" },
  });
  for (let tries = 0; tries < 100; tries++) {
    try { if ((await fetch(origin + "/health")).ok) break; } catch {}
    assert.equal(daemon.exitCode, null, "Hub exited during startup");
    await delay(50);
  }
  async function request(method, path, body) {
    const response = await fetch(origin + path, {
      method,
      headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: body == null ? undefined : JSON.stringify(body),
    });
    const raw = await response.text();
    assert.ok(response.ok, method + " " + path + " " + response.status + " " + raw);
    return path == "/v1/chat/stream"
      ? raw.split("\n").filter(line => line.startsWith("data: ")).map(line => JSON.parse(line.slice(6)))
      : raw ? JSON.parse(raw) : null;
  }
  const { results: [{ node_id: node }] } = await request("POST", "/v1/ingest", {
    records: [{
      connector: "fixture", external_id: "school", domain_id: "school", content_hash: "one",
      kind: "note", title: "School note", raw_text: "School evidence", confidence: 1,
    }],
  });
  ui = await preview({ build: { outDir: process.env.RECALLOS_UI_DIST ?? "dist" }, preview: { host: "127.0.0.1", port: 0 }, logLevel: "error" });
  browser = await puppeteer.launch({
    executablePath: process.env.CHROME_PATH ?? (process.platform === "darwin"
      ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "/usr/bin/google-chrome"),
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"], headless: true,
  });
  const page = await browser.newPage();
  await page.exposeFunction("fixtureIPC", async (name, args) => {
    if (name === "connection_info") return { url: origin, status: "online" };
    if (name === "hub_request") return { data: await request(args.method, args.path, args.body), offline: false };
    if (name === "autostart_status") return false;
    if (name === "stream_chat") {
      assert.match(args.id, /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/);
      const { message, nodeIds, domains, previousTurns } = args.request;
      return request("POST", "/v1/chat/stream", { message, node_ids: nodeIds, domains, previous_turns: previousTurns });
    }
    throw new Error("Unexpected native command: " + name);
  });
  await page.evaluateOnNewDocument(() => {
    const callbacks = new Map();
    let next = 0;
    window.__TAURI_INTERNALS__ = {
      transformCallback(callback) {
        callbacks.set(++next, callback);
        return next;
      },
      unregisterCallback(id) { callbacks.delete(id); },
      async invoke(name, args) {
        if (name !== "stream_chat") return window.fixtureIPC(name, args);
        const events = await window.fixtureIPC(name, { id: args.id, request: args.request });
        const id = args.onEvent.id;
        events.forEach((message, index) => callbacks.get(id)({ message, index }));
        callbacks.get(id)({ end: true, index: events.length });
      },
    };
  });
  await page.goto("http://127.0.0.1:" + ui.httpServer.address().port, { waitUntil: "networkidle0" });
  await page.click("button::-p-text(Chat)");
  const message = 'textarea[aria-label="Message"]';
  await page.type(message, "Draft a title");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.body.innerText.includes("Proposed title"));
  await page.type(message, "Make that shorter");
  await page.keyboard.press("Enter");
  const response = await page.waitForFunction(() => {
    const text = document.body.innerText;
    return text.includes("Shortened the draft.") ? "revised"
      : text.includes("Codex could not complete this turn") ? "failed" : null;
  });
  assert.equal(await response.jsonValue(), "revised", "Codex must receive the prior answer and pending edit");
  await page.waitForFunction(() => [...document.querySelectorAll('[aria-label="Proposed graph edit"]')].some(card =>
    card.textContent.includes("School note") && card.textContent.includes("Short")));
  assert.equal((await request("GET", "/v1/nodes/" + node)).node.title, "School note");
  console.log("Chat follow-up passed: browser composer → hub SSE → Codex CLI → revised draft.");
} finally {
  await browser?.close();
  if (ui) await new Promise(resolve => ui.httpServer.close(resolve));
  if (daemon && daemon.exitCode === null) {
    const closed = once(daemon, "close");
    daemon.kill();
    await closed;
  }
  await rm(directory, { recursive: true, force: true });
}
