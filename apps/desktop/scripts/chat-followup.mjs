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
  const dispatched = [];
  const standaloneRequests = [];
  let localAvailable = false;
  let paired = true;
  let hubOffline = false;
  let dropHubOnChat = false;
  let autoApply = false;
  const pickedFile = { fileId: "fixture-file", name: "draft.md", path: "/fixture/draft.md", text: "Old draft" };
  await page.exposeFunction("fixtureIPC", async (name, args) => {
    if (name === "connection_info") return { url: paired ? origin : null, status: !paired ? "disconnected" : hubOffline ? "offline" : "online" };
    if (name === "hub_request") {
      assert.ok(paired, "An unpaired desktop must not consult the hub");
      if (hubOffline) throw { code: "offline", message: "The fixture hub is offline." };
      return { data: await request(args.method, args.path, args.body), offline: false };
    }
    if (name === "autostart_status") return false;
    if (name === "pick_edit_file") return pickedFile;
    if (name === "chat_auto_apply") {
      if (args?.enable !== undefined) autoApply = args.enable;
      return autoApply;
    }
    if (name === "get_chat_models") {
      if (args.host === "hub") {
        assert.ok(paired && !hubOffline, "A disconnected desktop must use the local model catalog");
        return request("GET", "/v1/chat/models");
      }
      if (!localAvailable) throw new Error("Codex is not signed in on this computer.");
      return { default_model: "local-test", models: [{ id: "local-test", label: "Local fixture", supports_fast: false }] };
    }
    if (name === "stream_chat") {
      assert.match(args.id, /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/);
      if (dropHubOnChat && !args.request.standalone) {
        dropHubOnChat = false;
        assert.equal(args.request.host, "local");
        assert.equal(args.request.cachedContext, undefined);
        standaloneRequests.push(args.request);
        return [
          { type: "cached_context" },
          { type: "text_delta", text: "**Local Codex reply.**" },
          { type: "context", id: "standalone-1" },
          { type: "done" },
        ];
      }
      if (args.request.standalone) {
        assert.equal(args.request.host, "local");
        assert.equal(args.request.model, "local-test");
        assert.equal(args.request.speed, "standard");
        assert.equal(args.request.nodeIds, undefined);
        assert.equal(args.request.domains, undefined);
        standaloneRequests.push(args.request);
        const events = [{ type: "text_delta", text: "**Local Codex reply.**" }];
        if (args.request.fileId) {
          assert.equal(args.request.fileId, pickedFile.fileId);
          events.push({ type: "file_proposal", name: pickedFile.name, content: "New draft", preview: {
            id: "standalone-preview", path: pickedFile.path, diff: "@@ -1 +1 @@\n-Old draft\n+New draft",
          } });
        }
        return [...events, { type: "context", id: `standalone-${standaloneRequests.length}` }, { type: "done" }];
      }
      const { message, nodeIds, domains, previousTurns, host, model, speed, effort } = args.request;
      assert.equal(host, "hub");
      dispatched.push({ model, speed, effort });
      return request("POST", "/v1/chat/stream", { message, node_ids: nodeIds, domains, previous_turns: previousTurns, options: { model, speed, effort } });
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
        if (events.error) throw events.error;
        const id = args.onEvent.id;
        events.forEach((message, index) => callbacks.get(id)({ message, index }));
        callbacks.get(id)({ end: true, index: events.length });
      },
    };
  });
  await page.goto("http://127.0.0.1:" + ui.httpServer.address().port, { waitUntil: "networkidle0" });
  await page.setViewport({ width: 1280, height: 800, deviceScaleFactor: 2 });
  const timings = {};
  const trigger = 'button[aria-haspopup="dialog"][aria-label^="Model:"]';
  const panel = '[role="dialog"][aria-label="Choose model and speed"]';
  const search = panel + ' input[role="combobox"]';
  const label = () => page.$eval(trigger, button => button.getAttribute("aria-label"));
  const focused = () => page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.tagName);
  const options = () => page.$$eval(panel + ' [role="option"]', items => items.map(item => ({
    name: item.querySelector(".model-option-name").textContent, selected: item.getAttribute("aria-selected") === "true",
    active: item.hasAttribute("data-active"), id: item.id,
  })));
  const turnsSent = () => page.$$eval(".msg-user", items => items.length);
  const checkComposer = async () => {
    const composer = await page.$(".composer-inner");
    assert.ok(composer);
    const bounds = await composer.evaluate(element => {
      const box = element.getBoundingClientRect();
      const send = element.querySelector(".composer-send").getBoundingClientRect();
      const attach = element.querySelector(".composer-attach").getBoundingClientRect();
      return { trailing: box.right - send.right, rowOffset: Math.abs(send.bottom - attach.bottom) };
    });
    assert.ok(bounds.trailing > 0 && bounds.trailing < 13, "Send stays at the right edge");
    assert.ok(bounds.rowOffset < 9, "Attach and Send stay on the same row");
    if (process.env.CHAT_COMPOSER_SCREENSHOT) await composer.screenshot({ path: process.env.CHAT_COMPOSER_SCREENSHOT });
  };
  async function openPicker() {
    await page.click(trigger);
    await page.waitForSelector(search);
    assert.equal(await page.evaluate(sel => document.activeElement === document.querySelector(sel), search), true, "Opening focuses search");
  }
  async function closeWithEscape() {
    await page.keyboard.press("Escape");
    await page.waitForSelector(panel, { hidden: true });
    assert.match(await focused(), /^Model:/, "Escape returns focus to the trigger");
  }
  const host = name => page.click(panel + ' [role="group"][aria-label="Run on"] button::-p-text(' + name + ")");

  await page.click("button::-p-text(Chat)");
  let started = performance.now();
  assert.equal(await page.$$eval("select", items => items.length), 0, "Composer has no raw selects");
  // Error, then Retry, on this computer.
  if (!await page.evaluate(() => /Mac/i.test(navigator.platform))) {
    await openPicker();
    await host("This computer");
    await closeWithEscape();
  }
  await page.waitForSelector(".chat-catalog-status ::-p-text(Codex is not signed in)");
  localAvailable = true;
  await page.click(".chat-catalog-status button::-p-text(Retry)");
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label").includes("Local fixture"), {}, trigger);
  assert.equal(await page.$(".chat-catalog-status"), null);
  timings.retry = performance.now() - started;

  started = performance.now();
  await openPicker();
  assert.deepEqual((await options()).map(({ name, selected }) => ({ name, selected })), [{ name: "Local fixture", selected: true }]);
  assert.equal(await page.$eval(panel + ' button::-p-text(Fast)', button => button.disabled), true, "Local fixture has no Fast");
  // Tab follows document order inside the popover; Shift+Tab returns to search.
  await page.keyboard.press("Tab");
  assert.equal(await page.evaluate(() => document.activeElement.closest('[aria-label="Run on"]') !== null), true);
  await page.keyboard.down("Shift"); await page.keyboard.press("Tab"); await page.keyboard.up("Shift");
  assert.equal(await page.evaluate(sel => document.activeElement === document.querySelector(sel), search), true);
  await host("Paired hub");
  await page.waitForFunction(sel => document.querySelectorAll(sel + ' [role="option"]').length === 2, {}, panel);
  assert.deepEqual((await options()).map(item => item.name), ["Fixture", "Fixture Fast"]);
  // Search, then arrows and Enter. Enter chooses the model and must not send a message.
  await page.focus(search);
  await page.type(search, "zzz");
  await page.waitForSelector(panel + " ::-p-text(No models match)");
  await page.click(search, { count: 3 });
  await page.keyboard.press("Backspace");
  await page.keyboard.press("ArrowDown");
  assert.equal((await options()).find(item => item.active).name, "Fixture Fast");
  await page.keyboard.press("ArrowDown");
  assert.equal((await options()).find(item => item.active).name, "Fixture", "ArrowDown wraps");
  await page.keyboard.press("ArrowUp");
  const active = (await options()).find(item => item.active);
  assert.equal(await page.$eval(search, input => input.getAttribute("aria-activedescendant")), active.id);
  await page.keyboard.press("Enter");
  await page.waitForSelector(panel, { hidden: true });
  assert.match(await focused(), /^Model: Fixture Fast, Standard speed, on Paired hub$/);
  assert.equal(await turnsSent(), 0, "Enter in the picker sent nothing");
  await openPicker();
  await page.click(panel + ' button::-p-text(Fast)');
  await page.click(panel + ' button::-p-text(High)');
  assert.equal(await page.$eval(panel + ' button::-p-text(Fast)', button => button.getAttribute("aria-pressed")), "true");
  await closeWithEscape();
  assert.equal(await label(), "Model: Fixture Fast, Fast speed, on Paired hub");
  await page.click("button.conn");
  await page.waitForFunction(() => document.querySelectorAll("fieldset select")[1]?.value === "fixture-fast");
  const settings = await page.$$("fieldset select");
  assert.equal(settings.length, 4);
  await settings[1].select("fixture");
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label") === "Model: Fixture, Standard speed, on Paired hub", {}, trigger);
  await settings[1].select("fixture-fast");
  await settings[2].select("fast");
  await settings[3].select("high");
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label")?.includes("Fixture Fast, Fast speed"), {}, trigger);
  await page.click("button.conn");
  // Pointer-down outside closes without moving focus.
  await openPicker();
  await page.click(".chat-intro h1");
  await page.waitForSelector(panel, { hidden: true });
  await checkComposer();
  timings.keyboard = performance.now() - started;

  await page.reload({ waitUntil: "networkidle0" });
  await page.click("button::-p-text(Chat)");
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label") === "Model: Fixture Fast, Fast speed, on Paired hub", {}, trigger);
  if (process.env.CHAT_PICKER_SCREENSHOT) {
    await openPicker();
    await page.screenshot({ path: process.env.CHAT_PICKER_SCREENSHOT });
    await closeWithEscape();
  }
  const message = 'textarea[aria-label="Message"]';
  await page.type(message, "Draft a title");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.body.innerText.includes("Proposed title"));
  assert.match(await page.$eval(".reasoning[open]", block => block.innerText), /Reviewing one note/);
  await openPicker();
  await page.keyboard.press("Home");
  await page.keyboard.press("Enter");
  await page.waitForSelector(panel, { hidden: true });
  assert.equal(await label(), "Model: Fixture, Standard speed, on Paired hub", "Fast resets for a model without it");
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
  assert.deepEqual(dispatched, [{ model: "fixture-fast", speed: "fast", effort: "high" }, { model: "fixture", speed: "standard", effort: undefined }]);
  await page.click('label.chat-auto-apply input');
  await page.waitForFunction(() => document.querySelector("label.chat-auto-apply input").checked);
  await page.type(message, "Automatically apply the title");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".chat-markdown strong");
  await page.waitForFunction(() => [...document.querySelectorAll("button")].some(button => button.textContent === "Undo"));
  assert.equal((await request("GET", "/v1/nodes/" + node)).node.title, "Proposed title");
  await page.click("button::-p-text(Undo)");
  await page.waitForFunction(() => document.body.innerText.includes("Undone"));
  assert.equal((await request("GET", "/v1/nodes/" + node)).node.title, "School note");

  // The hub can disappear after the composer last reported it was online.
  await openPicker();
  await host(await page.evaluate(() => /Mac/i.test(navigator.platform)) ? "This Mac" : "This computer");
  await closeWithEscape();
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label")?.includes("Local fixture"), {}, trigger);
  dropHubOnChat = true;
  await page.type(message, "Continue when the hub drops");
  await page.keyboard.press("Enter");
  const fallback = await page.waitForFunction(() => {
    const last = [...document.querySelectorAll(".msg-ai")].at(-1)?.textContent;
    if (last?.includes("The hub is unreachable.")) return "unreachable";
    if (last?.includes("Local Codex reply.") && last?.includes("without hub")) return "standalone";
    return null;
  });
  assert.equal(await fallback.jsonValue(), "standalone", "An unreachable hub should fall back on the same turn");
  assert.ok(standaloneRequests[0].previousTurns.length > 0);
  assert.deepEqual(standaloneRequests[0].cachedPreviousTurns, []);
  assert.ok(standaloneRequests[0].domains.includes("school"));

  // Opting out drops hub context, including answers previously grounded in the cache.
  await openPicker();
  const contextToggle = await page.waitForSelector(panel + " label.model-hub-context input");
  await contextToggle.click();
  await closeWithEscape();
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label")?.includes("Local fixture"), {}, trigger);
  await page.click('label.chat-auto-apply input');
  await page.type(message, "Use local Chat while paired");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => [...document.querySelectorAll(".chat-markdown strong")].filter(el => el.textContent === "Local Codex reply.").length === 2);
  assert.deepEqual(standaloneRequests[1].previousTurns, []);
  await openPicker();
  await host("Paired hub");
  await closeWithEscape();

  // 390 px touch: the popover fits, and taps choose the model and speed.
  started = performance.now();
  // Switching to touch emulation reloads the page.
  await page.setViewport({ width: 390, height: 844, deviceScaleFactor: 2, isMobile: true, hasTouch: true });
  await page.waitForNetworkIdle();
  await page.tap("button::-p-text(Chat)");
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label") === "Model: Fixture, Standard speed, on Paired hub", {}, trigger);
  await page.tap(trigger);
  await page.waitForSelector(search);
  const fit = await page.evaluate(sel => {
    const box = document.querySelector(sel).getBoundingClientRect();
    return { left: box.left, right: box.right, top: box.top, page: document.documentElement.scrollWidth };
  }, panel);
  assert.ok(fit.left >= 0 && fit.right <= 390 && fit.top >= 0 && fit.page <= 390, "Popover fits at 390 px: " + JSON.stringify(fit));
  await page.tap(panel + ' [role="option"]::-p-text(Fixture Fast)');
  await page.waitForSelector(panel, { hidden: true });
  await page.tap(trigger);
  await page.waitForSelector(search);
  await page.tap(panel + ' button::-p-text(Fast)');
  if (process.env.CHAT_PICKER_SCREENSHOT_NARROW) await page.screenshot({ path: process.env.CHAT_PICKER_SCREENSHOT_NARROW });
  await page.tap(".chat-intro h1");
  await page.waitForSelector(panel, { hidden: true });
  assert.equal(await label(), "Model: Fixture Fast, Fast speed, on Paired hub");
  assert.equal(dispatched.length, 3, "Touch selection sent nothing");
  timings.touch = performance.now() - started;

  // Match the installed Windows smoke test, then try standalone Chat on the same unpaired app.
  paired = false;
  autoApply = false;
  localAvailable = false;
  await page.setViewport({ width: 1280, height: 800 });
  await page.reload({ waitUntil: "networkidle0" });
  await page.click("button::-p-text(Chat)");
  const sampleEdit = await page.waitForSelector('.suggestions button::-p-text(merge Mod 6 Prac Report into Module 6 practical report)', { timeout: 4000 });
  await sampleEdit.click();
  const applySampleEdit = await page.waitForSelector('.diff-card button::-p-text(Apply edit)');
  await applySampleEdit.click();
  const undoSampleEdit = await page.waitForSelector('.diff-card button::-p-text(Undo)');
  await undoSampleEdit.click();
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Undone");
  assert.equal(standaloneRequests.length, 2, "Sample Chat must run without Codex");

  localAvailable = true;
  await page.click('.chat-side button::-p-text(Clear conversation)');
  const localChat = await page.waitForSelector('.chat-intro button::-p-text(Use local Codex)');
  await localChat.click();
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label")?.includes("Local fixture, Standard speed")
    && document.querySelector(sel)?.getAttribute("aria-label")?.includes("without hub context"), {}, trigger);
  await openPicker();
  assert.equal(await page.$eval(panel + ' button::-p-text(Paired hub)', button => button.disabled), true);
  await closeWithEscape();
  await page.type(message, "Start a standalone conversation");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".chat-markdown strong")?.textContent === "Local Codex reply.");
  await page.click('button[aria-label="Attach a text file"]');
  await page.waitForSelector(".attach-note");
  await page.type(message, "Edit the attached draft");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.body.innerText.includes("New draft"));
  assert.deepEqual(standaloneRequests[3].previousTurns.map(turn => turn.id), ["standalone-3"]);
  assert.equal(standaloneRequests[3].fileId, pickedFile.fileId);
  assert.equal(standaloneRequests[3].file, undefined);

  // A saved pairing with an unavailable hub and no cached graph must still open Chat.
  paired = true;
  hubOffline = true;
  await page.reload({ waitUntil: "networkidle0" });
  await page.click("button::-p-text(Chat)");
  await page.waitForFunction(sel => document.querySelector(sel)?.getAttribute("aria-label")?.includes("Local fixture"), {}, trigger);
  await page.type(message, "Continue while the hub is offline");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".chat-markdown strong")?.textContent === "Local Codex reply.");
  assert.equal(standaloneRequests.length, 5);
  console.log("Picker timings (ms):", Object.fromEntries(Object.entries(timings).map(([key, value]) => [key, Math.round(value)])));
  console.log("Chat passed with persisted model and reasoning choices, Markdown, and an automatically applied and undone graph edit.");
  console.log("Sample Chat applied and undid a demo edit without Codex. Standalone Chat passed with no pairing or a reachable hub.");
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
