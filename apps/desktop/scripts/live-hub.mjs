// Run the production web bundle against a disposable Rust hub. Chromium substitutes
// for the native WebView; only the IPC transport is supplied by the test.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import puppeteer from "puppeteer-core";
import { preview } from "vite";

const directory = await mkdtemp(join(tmpdir(), "recallos-production-ui-"));
const hub = resolve(process.env.RECALLOS_HUB_BIN ?? "../../target/debug/recallos-hub");
const db = ["--database", join(directory, "fixture.sqlite")];
let browser, ui, daemon;
try {
  const { token } = JSON.parse(execFileSync(hub, [...db, "client", "create", "--name", "fixture", "--admin"]));
  const socket = createServer().listen(0, "127.0.0.1");
  await once(socket, "listening");
  const { port } = socket.address();
  await new Promise(resolve => socket.close(resolve));
  const address = "127.0.0.1:" + port;
  const origin = "http://" + address;
  daemon = spawn(hub, [...db, "serve", "--without-codex", "--bind", address], { stdio: "inherit" });
  for (let tries = 0; tries < 100; tries++) {
    try { if ((await fetch(origin + "/health")).ok) break; } catch {}
    assert.equal(daemon.exitCode, null, "Hub exited during startup");
    await delay(50);
  }
  async function request(method, path, body) {
    assert.match(path, /^\/v1\//);
    const response = await fetch(origin + path, {
      method, headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: body == null ? undefined : JSON.stringify(body),
    });
    const raw = await response.text();
    assert.ok(response.ok, method + " " + path + " " + response.status + " " + raw);
    return raw ? JSON.parse(raw) : null;
  }
  const record = {
    connector: "fixture", external_id: "review", domain_id: "personal", content_hash: "fixture-v1",
    kind: "note", title: "Field survey notes", raw_text: "Synthetic field survey", confidence: 0.42,
  };
  const { results } = await request("POST", "/v1/ingest", { records: [record] });
  ui = await preview({ build: { outDir: process.env.RECALLOS_UI_DIST ?? "dist" }, preview: { host: "127.0.0.1", port: 0 }, logLevel: "error" });
  browser = await puppeteer.launch({
    executablePath: process.env.CHROME_PATH ?? (process.platform === "darwin"
      ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "/usr/bin/google-chrome"),
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"], headless: true,
    defaultViewport: { width: 1400, height: 900 },
  });
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.exposeFunction("fixtureIPC", async (name, args) => {
    if (name === "connection_info") return { url: origin, status: "online" };
    if (name === "hub_request") return { data: await request(args.method, args.path, args.body), offline: false };
    if (name === "autostart_status") return false;
    throw new Error("Unexpected native command: " + name);
  });
  await page.evaluateOnNewDocument(() => {
    window.__TAURI_INTERNALS__ = { invoke: (name, args) => window.fixtureIPC(name, args) };
  });
  await page.goto("http://127.0.0.1:" + ui.httpServer.address().port, { waitUntil: "networkidle0" });
  const prompt = ".startup-clarification";
  await page.waitForSelector(prompt);
  assert.match(await page.$eval(prompt, el => el.innerText), /Field survey notes/);
  await mkdir("smoke-output", { recursive: true });
  await page.screenshot({ path: "smoke-output/live-clarification.png" });
  await page.click('button[aria-label="Open Field survey notes in Tree"]');
  await page.waitForFunction(() => document.querySelector(".doc h1")?.textContent === "Field survey notes");
  await page.select(prompt + " select", "school");
  await page.click(prompt + ' button[type=submit]');
  await page.waitForSelector(prompt, { hidden: true });
  const persisted = await request("GET", "/v1/nodes/" + results[0].node_id);
  assert.equal(persisted.node.domain_id, "school");
  assert.equal(persisted.node.user_locked, true);
  await page.reload({ waitUntil: "networkidle0" });
  assert.equal(await page.$(prompt), null);
  assert.equal((await request("GET", "/v1/clarifications")).clarifications.length, 0);
  assert.deepEqual(errors, []);
  console.log("Live UI passed: a genuine uncertain import prompted on launch, persisted its answer and stayed resolved after reopen.");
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
