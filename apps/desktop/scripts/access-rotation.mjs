// From apps/desktop, build with npm run build, then run node scripts/access-rotation.mjs.
// Build recallos-hub and recallos-pi-browser-bridge in the workspace first.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import puppeteer from "puppeteer-core";
import { preview } from "vite";

const directory = await mkdtemp(join(tmpdir(), "recallos-access-rotation-"));
const hub = resolve(process.env.RECALLOS_HUB_BIN ?? "../../target/debug/recallos-hub");
const bridge = join(dirname(hub), "recallos-pi-browser-bridge");
const db = ["--database", join(directory, "hub.sqlite")];
let browser, ui, daemon;
try {
  const admin = JSON.parse(execFileSync(hub, [...db, "client", "create", "--name", "Rotation test admin", "--admin"]));
  const socket = createServer().listen(0, "127.0.0.1");
  await once(socket, "listening");
  const address = `127.0.0.1:${socket.address().port}`;
  await new Promise((done) => socket.close(done));
  const origin = `http://${address}`;
  daemon = spawn(hub, [...db, "serve", "--without-codex", "--bind", address], { stdio: "ignore" });
  for (let tries = 0; tries < 100; tries++) {
    try { if ((await fetch(`${origin}/health`)).ok) break; } catch {}
    assert.equal(daemon.exitCode, null, "Hub exited during startup");
    await delay(50);
  }
  const request = (method, path, body, token = admin.token) => fetch(origin + path, {
    method,
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: body == null ? undefined : JSON.stringify(body),
  });
  const json = async (...args) => {
    const response = await request(...args);
    assert.ok(response.ok, `${args[0]} ${args[1]} returned ${response.status}`);
    return response.json();
  };
  const name = "GitHub research Pi";
  const worker = await json("POST", "/v1/access/clients", { name, allowed_domains: ["school"], write_policy: "auto_with_undo" });
  const mcp = await json("POST", "/v1/access/clients", { name: "Research MCP", allowed_domains: ["school"], write_policy: "none" });
  const workerPath = "/v1/connectors/github/worker";
  const poll = { action: "poll", device: "research-pi", session: "seed", domain_id: "school", folder_domains: [], continuous: false, due: false };
  await json("POST", workerPath, poll, worker.token);
  const status = (token) => request("GET", "/v1/access/me", null, token).then((response) => response.status);

  // Use a local source for the real worker process so the fixture needs no provider account.
  const key = join(directory, "key");
  const tokenFile = join(directory, "hub-token");
  const config = join(directory, "local-worker.json");
  const notes = join(directory, "fixture.md");
  await writeFile(notes, "# Rotation fixture\n\nSynthetic notes.");
  await writeFile(config, JSON.stringify({ hub: origin, domain: "school", device: "local-rotation-fixture",
    state_dir: join(directory, "state"), hub_token_file: tokenFile, credential_key_file: key,
    source: { type: "claude", path: notes } }));
  execFileSync(bridge, ["credential-keygen", key], { stdio: "ignore" });
  const importToken = (input) => execFileSync(bridge, ["credential-import", config, tokenFile], {
    input, stdio: ["pipe", "ignore", "ignore"],
  });
  const runWorker = () => spawnSync(bridge, ["run", config, "--once"], { stdio: "ignore" }).status;
  importToken(worker.token);
  assert.equal(runWorker(), 0, "The worker should start with the original credential");

  ui = await preview({ preview: { host: "127.0.0.1", port: 0 }, logLevel: "error" });
  const executablePath = process.env.CHROME_PATH ?? (process.platform === "darwin"
    ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "/usr/bin/google-chrome");
  browser = await puppeteer.launch({ executablePath, headless: true, defaultViewport: { width: 1400, height: 900 } });
  const page = await browser.newPage();
  page.setDefaultTimeout(8000);
  await page.exposeFunction("rotationFixtureIPC", async (command, args) => {
    if (command === "connection_info") return { url: origin, status: "online" };
    if (command === "hub_request") return { data: await json(args.method, args.path, args.body), offline: false };
    if (command === "autostart_status") return false;
    throw new Error(`Unexpected native command ${command}`);
  });
  await page.evaluateOnNewDocument(() => {
    window.__TAURI_INTERNALS__ = { invoke: (command, args) => window.rotationFixtureIPC(command, args) };
  });
  await page.goto(`http://127.0.0.1:${ui.httpServer.address().port}`, { waitUntil: "networkidle0" });
  await page.click('button[title^="AI & Access"]');
  const rotateButton = `button[aria-label="Rotate token for ${name}"]`;
  const dialog = "dialog.credential-dialog[open]";
  await page.waitForSelector(rotateButton);
  await page.click(rotateButton);
  const warning = await page.$eval(dialog, (el) => el.innerText);
  assert.match(warning, /stops working immediately/);
  assert.ok(warning.includes("hub_token_file") && warning.includes("RECALLOS_MCP_TOKEN"),
    "Confirmation must help both connector and MCP operators prepare before invalidation");
  await mkdir("smoke-output", { recursive: true });
  await (await page.$(dialog)).screenshot({ path: "smoke-output/connector-rotation.png" });
  await page.keyboard.press("Escape");
  await page.waitForSelector(dialog, { hidden: true });
  assert.equal(await status(worker.token), 200);
  assert.equal(await page.$eval(rotateButton, (button) => button === document.activeElement), true);

  await page.click(rotateButton);
  await page.click(`${dialog} button.danger`);
  await page.waitForSelector(`${dialog} .token-box code`);
  const hasRecovery = await page.$eval(dialog, (el) => {
    const guidance = el.querySelector("ul")?.textContent ?? "";
    return ["hub_token_file", "credential-import", "restart", "RECALLOS_MCP_TOKEN", "bearer"].every((term) => guidance.includes(term));
  });
  assert.ok(hasRecovery, "The issued dialog must explain connector, stdio MCP and HTTP MCP recovery");
  const replacement = await page.$eval(`${dialog} .token-box code`, (el) => el.textContent);
  assert.ok(replacement && replacement !== worker.token, "The dialog should show a one-time replacement");
  assert.equal(await status(worker.token), 401);
  assert.equal(await status(mcp.token), 200);
  const me = await json("GET", "/v1/access/me", null, replacement);
  assert.equal(me.id, worker.client.id);
  assert.deepEqual(me.allowed_domains, ["school"]);
  assert.equal(me.write_policy, "auto_with_undo");
  await json("POST", workerPath, { ...poll, session: "replacement" }, replacement);

  assert.equal(runWorker(), 1, "The worker should fail with the stale credential on disk");
  importToken(replacement);
  assert.equal(runWorker(), 0, "The restarted worker should read the imported credential");
  const { workers } = await json("GET", "/v1/connectors");
  assert.ok(workers.some((entry) => entry.device === "local-rotation-fixture" && entry.last_run?.status === "connected"));
  const audit = JSON.stringify(await json("GET", "/v1/access/audit"));
  assert.ok(!audit.includes(worker.token) && !audit.includes(replacement), "Token values must stay out of the audit log");

  await page.click(`${dialog} button.primary`);
  await page.waitForSelector(dialog, { hidden: true });
  assert.equal(await page.$(".credential-dialog .token-box code"), null);
  console.log("Production Access rotation passed with a disposable hub and scoped worker credentials.");
} finally {
  await browser?.close();
  if (ui) await new Promise((done) => ui.httpServer.close(done));
  if (daemon && daemon.exitCode === null && daemon.signalCode === null) {
    const exited = once(daemon, "exit");
    daemon.kill();
    await exited;
  }
  await rm(directory, { recursive: true, force: true });
}
