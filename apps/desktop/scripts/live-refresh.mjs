// Exercise the production desktop UI against a disposable Rust hub.
// Chromium supplies the WebView, including a small IPC/cache stand-in.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import puppeteer from "puppeteer-core";
import { preview } from "vite";

const directory = await mkdtemp(join(tmpdir(), "recallos-live-refresh-"));
const binary = resolve(process.env.RECALLOS_HUB_BIN ?? "../../target/debug/recallos-hub");
const db = ["--database", join(directory, "fixture.sqlite")];
let browser, ui, daemon;
try {
  const admin = JSON.parse(execFileSync(binary, [...db, "client", "create", "--name", "fixture-admin", "--admin"]));
  const desktop = JSON.parse(execFileSync(binary, [...db, "client", "create", "--name", "fixture-desktop", "--admin"]));
  const socket = createServer().listen(0, "127.0.0.1");
  await once(socket, "listening");
  const address = "127.0.0.1:" + socket.address().port;
  const origin = "http://" + address;
  await new Promise((done) => socket.close(done));
  daemon = spawn(binary, [...db, "serve", "--without-codex", "--bind", address], { stdio: "inherit" });

  async function until(condition, timeout = 5000) {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      if (await condition()) return;
      await delay(50);
    }
    assert.fail("Fixture condition timed out");
  }
  await until(async () => {
    try { return (await fetch(origin + "/health")).ok; } catch { return false; }
  });

  async function http(method, path, body, token) {
    const res = await fetch(origin + path, {
      method, headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: body == null ? undefined : JSON.stringify(body),
    });
    const raw = await res.text();
    return { ok: res.ok, status: res.status, data: raw ? JSON.parse(raw) : null };
  }
  async function call(method, path, body) {
    const res = await http(method, path, body, admin.token);
    assert.ok(res.ok, method + " " + path + " " + res.status + " " + JSON.stringify(res.data));
    return res.data;
  }
  const record = (title, domain = "personal") => ({
    connector: "fixture", external_id: title, domain_id: domain, content_hash: title,
    kind: "note", title, raw_text: title, confidence: 1,
  });
  async function importNote(note) {
    return (await call("POST", "/v1/ingest", { records: [note] })).results[0].node_id;
  }
  const selected = record("Selected note");
  const selectedId = await importNote(selected);
  const linkedId = await importNote(record("Linked note"));
  await importNote(record("School note", "school"));
  await importNote({ ...record("Launch checklist", "school"), kind: "project" });
  await call("POST", "/v1/batches", {
    operations: [
      { op: "link_nodes", from_node_id: selectedId, to_node_id: linkedId, relation: "related_to" },
      { op: "update_node", id: selectedId, summary: "Locked user summary" },
    ],
  });

  ui = await preview({ build: { outDir: process.env.RECALLOS_UI_DIST ?? "dist" }, preview: { host: "127.0.0.1", port: 0 }, logLevel: "error" });
  browser = await puppeteer.launch({
    executablePath: process.env.CHROME_PATH ?? (process.platform === "darwin"
      ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "/usr/bin/google-chrome"),
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"], headless: true,
    defaultViewport: { width: 1400, height: 900 },
  });
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error" && message.text().includes("same key")) errors.push(message.text());
  });
  let pairedToken = desktop.token;
  let online = true;
  let graphReads = 0;
  let searchReads = 0;
  const cache = new Map();
  const failure = (status, body) => ({ error: { status, code: body?.error?.code ?? "transport", message: body?.error?.message ?? "Fixture error" } });
  await page.exposeFunction("fixtureIPC", async (name, args) => {
    if (name === "connection_info") return { value: { url: origin, status: online ? "online" : "offline" } };
    if (name === "autostart_status") return { value: false };
    if (name === "connect_hub") {
      assert.equal(args.url, origin);
      const res = await http("GET", "/v1/access/me", null, args.token);
      if (!res.ok) return failure(res.status, res.data);
      pairedToken = args.token;
      cache.clear();
      return { value: { url: origin, status: "online" } };
    }
    assert.equal(name, "hub_request");
    assert.match(args.path, /^\/v1\//);
    if (args.path.startsWith("/v1/search?")) searchReads++;
    if (!online) {
      if (args.method === "GET" && cache.has(args.path)) return { value: { data: cache.get(args.path), offline: true } };
      return { error: { code: "offline", message: "The hub is unreachable." } };
    }
    const res = await http(args.method, args.path, args.body, pairedToken);
    if (!res.ok) {
      if (res.status === 401) cache.clear();
      return failure(res.status, res.data);
    }
    if (args.path === "/v1/access/me") {
      const previous = cache.get(args.path);
      if (previous && JSON.stringify(previous.allowed_domains) !== JSON.stringify(res.data.allowed_domains)) cache.clear();
    }
    if (args.method === "GET") cache.set(args.path, res.data);
    if (args.path.startsWith("/v1/graph?")) graphReads++;
    return { value: { data: res.data, offline: false } };
  });
  await page.evaluateOnNewDocument(() => {
    window.__TAURI_INTERNALS__ = { invoke: async (name, args) => {
      const { value, error } = await window.fixtureIPC(name, args);
      if (error) throw error;
      return value;
    } };
  });
  await page.goto("http://127.0.0.1:" + ui.httpServer.address().port, { waitUntil: "networkidle0" });

  const tab = (name) => page.click(`.tabs button[title^="${name}"]`);
  const foreground = () => page.evaluate(() => window.dispatchEvent(new Event("focus")));
  const waitText = async (selector, text, timeout = 15000) => {
    try {
      await page.waitForFunction((selector, text) => Array.from(document.querySelectorAll(selector))
        .some((element) => element.textContent.includes(text)), { timeout, polling: 100 }, selector, text);
    } catch (cause) {
      const observed = await page.$$eval(selector, elements => elements.slice(0, 4).map(el => el.textContent.slice(0, 200)));
      throw new Error(`Expected ${selector} to include ${JSON.stringify(text)}. Found ${JSON.stringify(observed)}`, { cause });
    }
  };
  const paletteInput = '.palette input[role="combobox"]';
  const paletteStatus = '.palette [role="status"]';
  const paletteOption = '.palette [role="option"]';
  const searchInPalette = async (query) => {
    await page.click(".search-trigger");
    await page.type(paletteInput, query);
  };
  const select = async (title) => {
    await page.type(".rail-filter", title);
    await page.click(`.leaf-row[title="${title}"]`);
    await page.$eval(".rail-filter", (el) => el.select());
    await page.keyboard.press("Backspace");
  };
  await tab("Tree");
  await select(selected.title);
  await waitText(".doc h1", selected.title);
  await importNote(record("Imported on foreground"));
  await foreground();
  await waitText(".explorer", "Imported on foreground");
  assert.equal(await page.$eval(".doc h1", (el) => el.textContent), selected.title);

  await page.evaluate(() => {
    const scene = window.__recallos.scene;
    const original = scene.setData.bind(scene);
    window.fixtureDraws = 0;
    scene.setData = (...args) => {
      window.fixtureDraws += 1;
      return original(...args);
    };
  });
  const previousReads = graphReads;
  await foreground();
  await until(() => graphReads > previousReads);
  await delay(150);
  assert.equal(await page.evaluate(() => window.fixtureDraws), 0, "Unchanged graph must leave the layout alone");

  await page.click(".doc button::-p-text(Archive)");
  await waitText(".statusbar", "0 links");
  await page.click(".toasts button::-p-text(Undo)");
  await waitText(".statusbar", "1 link");
  await select(selected.title);
  await waitText(".doc h1", selected.title);
  await importNote({ ...selected, content_hash: "source-revision", raw_text: "Updated source on a locked note" });
  await foreground();
  await waitText(".dock", "Updated source on a locked note");

  await importNote(record("Imported during background refresh"));
  await waitText(".explorer", "Imported during background refresh", 18000);
  assert.equal(await page.$eval(".doc h1", (el) => el.textContent), selected.title);

  const workerPath = "/v1/connectors/onenote/worker";
  const worker = { device: "fixture-worker", session: "fixture-session", domain_id: "personal", folder_domains: [], continuous: true, due: false };
  await call("POST", workerPath, { ...worker, action: "poll" });
  await tab("Connectors");
  await page.waitForFunction(() => Array.from(document.querySelectorAll("button")).some((el) => el.textContent === "Sync now" && !el.disabled));
  await page.evaluate(() => {
    const row = Array.from(document.querySelectorAll(".conn-row")).find((el) => el.textContent.includes("fixture-worker"));
    Array.from(row.querySelectorAll("button")).find((el) => el.textContent === "Details").click();
  });
  await page.click(".conn-detail summary::-p-text(Existing worker settings)");
  await waitText(".conn-detail details[open]", "credential_key_file");
  await page.click(".conn-row button::-p-text(Sync now)");
  await waitText(".conn-list", "Queued");
  // Check completion after leaving Connectors, before the next graph timer.
  await tab("Tree");
  const { run_id: runId } = await call("POST", workerPath, { ...worker, action: "poll" });
  assert.ok(runId);
  await call("POST", workerPath, {
    action: "ingest", device: worker.device, run_id: runId,
    records: [{ ...record("Synced in another tab"), connector: "onenote", device_id: worker.device }],
  });
  await call("POST", workerPath, { action: "finish", device: worker.device, run_id: runId, status: "connected" });
  await waitText(".explorer", "Synced in another tab", 9000);

  await searchInPalette("Updated source");
  await waitText(paletteOption, "Updated source on a locked note");
  await page.keyboard.press("Escape");
  online = false;
  await searchInPalette("  locked summ  ");
  await waitText(paletteOption, selected.title);
  await waitText(paletteOption, "Summary Locked user summary");
  await waitText(paletteStatus, "Offline · Results from the cached graph");
  await page.waitForSelector(".conn[data-status=offline]");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".palette", { hidden: true });
  await waitText(".doc h1", selected.title);
  const searchesBeforeOffline = searchReads;
  await searchInPalette("project");
  await waitText(paletteOption, "Launch checklist");
  await page.keyboard.press("Escape");
  await page.click('button[aria-label="Hide School in the web"]');
  await searchInPalette("Launch checklist");
  await waitText(paletteStatus, "Nothing in the cached graph matches");
  assert.equal(await page.$(paletteOption), null);
  await page.keyboard.press("Escape");
  await page.click('button[aria-label="Show School in the web"]');
  await searchInPalette("Updated source");
  await waitText(paletteStatus, "Nothing in the cached graph matches");
  assert.equal(await page.$(paletteOption), null);
  await page.keyboard.press("Escape");
  assert.equal(searchReads, searchesBeforeOffline, "Offline palette queries must use the graph");

  await importNote(record("Imported while offline"));
  online = true;
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await page.waitForSelector(".conn[data-status=online]");
  await waitText(".explorer", "Imported while offline");
  assert.equal(await page.$eval(".doc h1", (el) => el.textContent), selected.title);

  const scoped = await call("POST", "/v1/access/clients", {
    name: "fixture-scoped", allowed_domains: ["school", "personal"], write_policy: "auto_with_undo",
  });
  execFileSync(binary, [...db, "client", "revoke", "--id", desktop.client.id]);
  await foreground();
  await page.waitForSelector(".conn[data-status=disconnected]");
  await waitText(".popover", "Pair your hub again");
  assert.equal(await page.$eval("#hub-url", (el) => el.value), origin);
  assert.equal(await page.$eval(".workspace", (el) => el.textContent.includes("Selected note")), false);
  await page.type("#hub-token", scoped.token);
  await page.click(".popover button.primary");
  await page.waitForSelector(".conn[data-status=online]");
  await waitText(".explorer", "Personal");
  await select(selected.title);
  await page.click(".doc button::-p-text(Edit in Chat)");
  await page.type(".composer textarea", "Private draft");
  await waitText(".composer", selected.title);
  await call("PUT", "/v1/access/clients/" + scoped.client.id, {
    name: scoped.client.name, allowed_domains: ["school"], write_policy: scoped.client.write_policy,
  });
  await page.click(".conn");
  await page.click(".popover button::-p-text(Refresh graph)");
  await page.waitForFunction(() => document.querySelector(".explorer")?.textContent.includes("School")
    && !document.querySelector(".explorer")?.textContent.includes("Personal")
    && document.querySelector(".composer textarea")?.value === "");
  assert.ok(await page.$(".conn[data-status=online]"));
  assert.ok(!await page.$eval(".composer", (el) => el.textContent.includes("Selected note")));

  online = false;
  await page.reload({ waitUntil: "networkidle0" });
  await page.waitForSelector(".conn[data-status=offline]");
  await searchInPalette(selected.title);
  await waitText(paletteStatus, "Nothing in the cached graph matches");
  assert.equal(await page.$(paletteOption), null, "Offline search must omit a revoked domain after restart");
  await page.keyboard.press("Escape");
  await searchInPalette("Launch checklist");
  await waitText(paletteOption, "Launch checklist");
  await waitText(paletteStatus, "Offline · Results from the cached graph");
  cache.clear();
  await foreground();
  await waitText(paletteStatus, "No cached graph is available to search");
  assert.equal(await page.$(paletteOption), null, "A failed cache refresh must remove the displayed matches");
  assert.deepEqual(errors, []);
  console.log("Live refresh passed: foreground, no-op redraw, archive undo, source refresh, connector completion, background timer, reconnect, re-pair, grant removal, and offline palette search.");
} finally {
  await browser?.close();
  if (ui) await new Promise((done) => ui.httpServer.close(done));
  if (daemon && daemon.exitCode === null) {
    const closed = once(daemon, "close");
    daemon.kill();
    await closed;
  }
  await rm(directory, { recursive: true, force: true });
}
