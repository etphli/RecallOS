// Run the production web bundle against a disposable Rust hub. Chromium substitutes
// for the native WebView; only the IPC transport is supplied by the test.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer as createHttpServer } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve, dirname } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import puppeteer from "puppeteer-core";
import { preview } from "vite";

const directory = await mkdtemp(join(tmpdir(), "recallos-production-ui-"));
const hub = resolve(process.env.RECALLOS_HUB_BIN ?? "../../target/debug/recallos-hub");
const db = ["--database", join(directory, "fixture.sqlite")];
const clientName = "Field Research Desktop";
let browser, ui, daemon, provider;
try {
  const { token } = JSON.parse(execFileSync(hub, [...db, "client", "create", "--name", clientName, "--admin"]));
  const socket = createServer().listen(0, "127.0.0.1");
  await once(socket, "listening");
  const { port } = socket.address();
  await new Promise(resolve => socket.close(resolve));
  const address = "127.0.0.1:" + port;
  const origin = "http://" + address;
  const managedRoot = join(directory, "managed");
  const acceptedKey = "synthetic-organato-access";
  const rejectedKey = "synthetic-rejected-access";
  let authenticatedSyncs = 0;
  provider = createHttpServer((req, res) => {
    if (req.headers.authorization !== `Bearer ${acceptedKey}`) return res.writeHead(401).end();
    if (req.url === "/api/v1/subjects") authenticatedSyncs++;
    const body = req.url === "/api/v1/subjects"
      ? { subjects: [{ id: "fixture", displayName: "Managed Organato fixture" }] }
      : { items: [], nextCursor: null };
    res.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify(body));
  }).listen(0, "127.0.0.1");
  await once(provider, "listening");
  const providerUrl = `http://127.0.0.1:${provider.address().port}`;
  const startHub = () => spawn(hub, [...db, "serve", "--without-codex", "--bind", address], {
    stdio: "inherit",
    env: { ...process.env, RECALLOS_MANAGED_CONNECTORS_DIR: managedRoot, RECALLOS_ORGANATO_ORIGINS: providerUrl },
  });
  const waitForHub = async () => {
    for (let tries = 0; tries < 100; tries++) {
      try { if ((await fetch(origin + "/health")).ok) return; } catch {}
      assert.equal(daemon.exitCode, null, "Hub exited during startup");
      await delay(50);
    }
    assert.fail("Hub did not become ready");
  };
  daemon = startHub();
  await waitForHub();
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
  // An unnamed conversation has no source filing information. Go through the
  // shipping connector so this check also exercises its confidence decision.
  const exportPath = join(directory, "conversations.json");
  const secretPath = join(directory, "token");
  const configPath = join(directory, "worker.json");
  await writeFile(secretPath, token, { mode: 0o600 });
  await writeFile(exportPath, JSON.stringify([{ uuid: "review", name: "",
    chat_messages: [{ sender: "human", text: "Field survey notes" }] }]));
  await writeFile(configPath, JSON.stringify({ hub: origin, hub_token_file: secretPath,
    domain: "personal", device: "ui-fixture", state_dir: join(directory, "worker-state"),
    source: { type: "claude", path: exportPath } }));
  execFileSync(join(dirname(hub), "recallos-pi-browser-bridge"), ["run", configPath, "--once"]);
  const questions = (await request("GET", "/v1/clarifications")).clarifications;
  assert.equal(questions.length, 1, "An unfiled conversation should prompt on first launch");
  ui = await preview({ build: { outDir: process.env.RECALLOS_UI_DIST ?? "dist" }, preview: { host: "127.0.0.1", port: 0 }, logLevel: "error" });
  browser = await puppeteer.launch({
    executablePath: process.env.CHROME_PATH ?? (process.platform === "darwin"
      ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "/usr/bin/google-chrome"),
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"], headless: true,
    defaultViewport: { width: 1400, height: 900 },
  });
  const page = await browser.newPage();
  page.setDefaultTimeout(20000);
  page.setDefaultNavigationTimeout(60000);
  const errors = [];
  const searches = [];
  const reverts = [];
  const imports = [];
  const t3Queries = [];
  const watchRequests = [];
  const standardRequests = [];
  const scheduleUpdates = [];
  const googleSignIns = [];
  let googleConfigured = false;
  let piViewerAttempts = 0;
  const piSignIns = {};
  let watchedFolders = [];
  let delayedPropertySave;
  let delayedSearch;
  const outsideSnapshotIds = new Set();
  let frozenGraphNode;
  page.on("pageerror", error => errors.push(error.message));
  await page.exposeFunction("fixtureIPC", async (name, args) => {
    if (name === "connection_info") return { url: origin, status: "online" };
    if (name === "list_t3_projects") return args.query ? [] : [{ id: "study", title: "Study" }];
    if (name === "search_t3_threads") {
      t3Queries.push(args.query);
      return [{id:"thread", title:"Homework tracker", project:"Study", excerpt:"Biology worksheet feedback"}];
    }
    if (name === "list_file_watches") return watchedFolders;
    if (name === "update_file_watch") {
      scheduleUpdates.push(args);
      watchedFolders = watchedFolders.map(watch => watch.id === args.id ? { ...watch, schedule: args.schedule } : watch);
      return watchedFolders.find(watch => watch.id === args.id);
    }
    if (name === "google_client_setup") {
      if (args.configure) googleConfigured = true;
      return googleConfigured;
    }
    if (name === "connect_google") {
      assert.ok(googleConfigured);
      googleSignIns.push(args.connector);
      return true;
    }
    if (name === "start_pi_browser") return null;
    if (name === "pi_browser_sign_ins") {
      if (args?.change?.confirmed) piSignIns[args.change.service] = Math.floor(Date.now() / 1000);
      return { pairingId: "fixture-pairing", signIns: piSignIns };
    }
    if (name === "open_pi_viewer") {
      if (++piViewerAttempts === 1) throw { code: "pi_viewer_waiting", message: "Waiting for the test workspace." };
      return null;
    }
    if (name === "get_chat_models") return { default_model: "local-fixture", models: [{ id: "local-fixture", label: "Local fixture", supports_fast: false }] };
    if (name === "sync_standard_folders") {
      standardRequests.push(args);
      watchedFolders = ["Downloads", "Desktop"].map(path => ({ path, id: path, aiSorted: true,
        domainId: "personal", maxBytes: 2097152, persistent: true, lastError: null }));
      return watchedFolders;
    }
    if (name === "start_file_watch") {
      watchRequests.push(args);
      return null;
    }
    if (name === "import_provider_export") {
      imports.push(args.request);
      return null; // Native picker cancellation. The on-disk path is tested in Rust.
    }
    if (name === "hub_request") {
      const query = new URL(args.path, origin).searchParams;
      if (args.path.startsWith("/v1/search?")) searches.push(query);
      if (args.path.endsWith("/revert")) reverts.push(args.path);
      const held = args.path === "/v1/batches" && args.body.operations[0]?.properties?.approved === false
        ? delayedPropertySave
        : delayedSearch?.query === query.get("q") ? delayedSearch : null;
      const data = await request(args.method, args.path, args.body);
      if (args.path.startsWith("/v1/graph?")) {
        data.nodes = data.nodes.filter((node) => !outsideSnapshotIds.has(node.id))
          .map((node) => node.id === frozenGraphNode?.id ? frozenGraphNode : node);
        data.edges = data.edges.filter((edge) => !outsideSnapshotIds.has(edge.from_node_id) && !outsideSnapshotIds.has(edge.to_node_id));
      }
      if (held) {
        held.ready.resolve();
        await held.release.promise;
      }
      return { data, offline: false };
    }
    if (name === "autostart_status") return false;
    throw new Error("Unexpected native command: " + name);
  });
  await page.evaluateOnNewDocument(() => {
    window.__TAURI_INTERNALS__ = { invoke: (name, args) => window.fixtureIPC(name, args) };
  });
  await page.goto("http://127.0.0.1:" + ui.httpServer.address().port, { waitUntil: "domcontentloaded" });
  const prompt = ".startup-clarification";
  try {
    await page.waitForFunction(name => document.querySelector(".statusbar")?.textContent.includes(`Signed in as ${name}`), { timeout: 45000, polling: 150 }, clientName);
    await page.waitForSelector(prompt, { timeout: 45000 });
  } catch (cause) {
    const state = await page.evaluate(() => ({
      title: document.title, status: document.querySelector(".statusbar")?.textContent,
      notices: Array.from(document.querySelectorAll('[role="alert"], .notice')).map(el => el.textContent.slice(0, 240)),
    }));
    throw new Error(`Paired fixture startup failed: ${JSON.stringify({ state, errors })}`, { cause });
  }
  assert.match(await page.$eval(prompt, el => el.innerText), /Field survey notes/);
  await page.waitForFunction(() => document.querySelector(".clarification-source")?.textContent?.includes("Field survey notes"));
  const clearance = await page.evaluate(() => {
    const prompt = document.querySelector(".startup-clarification").getBoundingClientRect();
    const fit = document.querySelector(".web-tools").getBoundingClientRect();
    const status = document.querySelector(".statusbar").getBoundingClientRect();
    return fit.bottom <= prompt.top && prompt.bottom <= status.top + 1;
  });
  assert.ok(clearance, "Question must leave graph and status controls unobstructed");
  await mkdir("smoke-output", { recursive: true });
  await page.screenshot({ path: "smoke-output/live-clarification.png" });
  await page.click('button[aria-label="Open Field survey notes in Tree"]');
  await page.waitForFunction(() => document.querySelector(".doc h1")?.textContent === "Field survey notes");
  await page.select(prompt + " select", "school");
  await page.click(prompt + ' button[type=submit]');
  await page.waitForSelector(prompt, { hidden: true });
  const persisted = await request("GET", "/v1/nodes/" + questions[0].node_id);
  assert.equal(persisted.node.domain_id, "school");
  assert.equal(persisted.node.user_locked, true);
  await page.reload({ waitUntil: "networkidle0" });
  assert.equal(await page.$(prompt), null);
  assert.equal((await request("GET", "/v1/clarifications")).clarifications.length, 0);

  await page.click('.tabs button[title^="Connectors"]');
  await page.type('input[aria-label="Search connectors"]', "Jira");
  await page.click('button[aria-label="Import from Jira"]');
  const destination = 'select[aria-label="Import destination domain"]';
  await page.waitForSelector(destination);
  const fileButton = await page.evaluateHandle(() => Array.from(document.querySelectorAll(".conn-detail button"))
    .find(button => button.textContent === "Choose CSV file"));
  assert.ok(await fileButton.evaluate(button => button.disabled));
  await page.select(destination, "projects");
  await fileButton.click();
  await page.waitForFunction(() => [...document.querySelectorAll(".conn-detail button")].some(b => b.textContent === "Choose CSV file" && !b.disabled));
  const currentClient = await request("GET", "/v1/access/me");
  assert.deepEqual(imports, [{ provider: "jira", domainId: "projects", clientId: currentClient.id, hubUrl: origin }]);

  const limited = await request("POST", "/v1/access/clients", {
    name: "Fixture non-admin", allowed_domains: ["school"], write_policy: "auto_with_undo",
  });
  const unapproved = await fetch(origin + "/v1/connectors/organato/connection", {
    method: "PUT",
    headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
    body: JSON.stringify({ client_id: currentClient.id, domain_id: "school", base_url: origin, credential: rejectedKey }),
  });
  assert.equal(unapproved.status, 403, "Even administrators may only connect an approved provider origin");
  const denied = await fetch(origin + "/v1/connectors/organato/connection", {
    method: "PUT",
    headers: { Authorization: "Bearer " + limited.token, "Content-Type": "application/json" },
    body: JSON.stringify({ client_id: limited.client.id, domain_id: "school", base_url: providerUrl, credential: acceptedKey }),
  });
  assert.equal(denied.status, 403);
  assert.ok(!(await denied.text()).includes(acceptedKey));
  const searchConnector = 'input[aria-label="Search connectors"]';
  const replaceQuery = async (query) => {
    await page.click(searchConnector, { count: 3 });
    await page.type(searchConnector, query);
  };
  await replaceQuery("Google Drive");
  await page.click('button[aria-label="Connect Google Drive"]');
  const signGoogle = 'button::-p-text(Sign in with Google)';
  await page.waitForSelector('button::-p-text(Import Google OAuth client JSON)');
  assert.equal(await page.$eval(signGoogle, button => button.disabled), true);
  await page.click('button::-p-text(Import Google OAuth client JSON)');
  await page.waitForFunction(() => [...document.querySelectorAll(".connector-form button")].some(button => button.textContent === "Sign in with Google" && !button.disabled));
  await page.click(signGoogle);
  await page.waitForFunction(() => document.body.innerText.includes("Google Drive connected."));
  await replaceQuery("Gmail");
  await page.click('button[aria-label="Connect Gmail"]');
  await page.waitForFunction(() => [...document.querySelectorAll(".connector-form button")].some(button => button.textContent === "Sign in with Google" && !button.disabled));
  await page.click(signGoogle);
  await page.waitForFunction(() => document.body.innerText.includes("Gmail connected."));
  assert.deepEqual(googleSignIns, ["gdrive", "gmail"]);

  await replaceQuery("Outlook");
  await page.click('button[aria-label="Connect School Outlook"], button[aria-label="Details for School Outlook"]');
  await page.click('button::-p-text(Sign in to School Outlook)');
  await page.type("#pi-host", "fixture-pi");
  await page.click("button::-p-text(Start Pi session)");
  await page.waitForFunction(() => document.body.innerText.includes("The Pi sign-in window is open."));
  assert.equal(piViewerAttempts, 2);
  await page.click('button::-p-text(I’m signed in)');
  await page.waitForSelector(".modal", { hidden: true });
  await page.waitForFunction(() => document.querySelector('.conn-row[data-kind="browser"]')?.textContent.includes("Pi browser sign-in confirmed"));

  await replaceQuery("Organato");
  await page.click('button[aria-label="Connect Organato"]');
  const form = ".connector-form";
  const secret = form + ' input[type="password"]';
  await page.waitForSelector(secret);
  assert.equal(await page.$eval(".connector-advanced", (element) => element.open), false);
  const providerAddress = form + ' input[type="url"]';
  assert.equal(await page.$eval(providerAddress, input => input.value), "https://organato.etphli.workers.dev/api/v1");
  await (await page.$(".conn-detail")).screenshot({ path: "smoke-output/quick-connect.png" });
  await page.$eval(providerAddress, input => input.select());
  await page.type(providerAddress, providerUrl);
  await page.type(secret, rejectedKey);
  await page.click(form + " button.primary");
  await page.waitForFunction(() => document.querySelector(".conn-msg")?.textContent.includes("Authorization needed"));
  await page.click('button[aria-label="Details for Organato"]');
  await page.waitForSelector(secret);
  assert.equal(new URL(await page.$eval(providerAddress, input => input.value)).origin, providerUrl);
  await page.type(secret, acceptedKey);
  await page.click(form + " button.primary");
  await page.waitForFunction(() => document.querySelector(".conn-msg")?.textContent.includes("Succeeded"), { timeout: 20000 });
  const connections = await request("GET", "/v1/connectors");
  assert.equal(connections.managed.length, 1);
  const [saved] = connections.managed;
  assert.deepEqual([saved.connector, saved.device, saved.domain_id, saved.base_url],
    ["organato", "hub-organato", "school", providerUrl + "/api/v1"]);
  const nodes = await request("GET", "/v1/graph?domains=school");
  assert.ok(nodes.nodes.some((node) => node.title === "Managed Organato fixture"));
  const file = await readFile(join(managedRoot, "organato", "provider-token"));
  assert.ok(file.includes(Buffer.from("RecallOS credential\0")));
  assert.ok(!file.includes(Buffer.from(acceptedKey)) && !file.includes(Buffer.from(rejectedKey)));
  assert.ok(!JSON.stringify(await request("GET", "/v1/access/audit")).includes(acceptedKey));
  await replaceQuery("Breezer");
  await page.click('button[aria-label="Import from Breezer"]');
  await page.select(destination, "projects");
  await page.click(".conn-detail .export-import button");
  await page.waitForFunction(() => !document.querySelector(".conn-detail .export-import button")?.disabled);
  assert.equal(imports.at(-1).provider, "breezer");
  await replaceQuery("Files on this device");
  await page.click('button[aria-label="Watch folders Files on this device"]');
  const folder = 'select[aria-label="Domain for new folder"]';
  const choose = ".conn-detail button.btn.small";
  const persist = '.conn-detail input[type="checkbox"]';
  assert.ok(await page.$eval(choose, (button) => button.disabled));
  assert.ok(await page.$eval(persist, (checkbox) => checkbox.checked));
  await page.select(folder, "personal");
  await page.click(choose);
  await page.waitForFunction((s) => !document.querySelector(s)?.disabled, {}, choose);
  assert.deepEqual(watchRequests, [{ domainId: "personal", persistent: true }]);
  await page.click(persist);
  await page.click(choose);
  await page.waitForFunction((s) => !document.querySelector(s)?.disabled, {}, choose);
  assert.deepEqual(watchRequests.at(-1), { domainId: "personal" });
  await page.select(folder, "@sort");
  await page.click(choose);
  await page.waitForFunction((s) => !document.querySelector(s)?.disabled, {}, choose);
  assert.deepEqual(watchRequests.at(-1), { domainId: "personal", sortOptions: {speed: "standard"} });
  await page.click("button::-p-text(Sync Downloads and Desktop)");
  await page.waitForFunction(() => document.querySelectorAll(".watch-row").length === 2);
  assert.equal(standardRequests.length, 1);
  assert.ok(standardRequests[0].sortOptions);
  assert.deepEqual(await page.$$eval(".watch-row .mono", els => els.map(el => el.textContent)), ["Downloads", "Desktop"]);
  const syncSettings = ".watch-row + details";
  await page.click(syncSettings + " summary");
  await page.select(syncSettings + " select", "hourly");
  await page.click(syncSettings + " input[type=checkbox]");
  await page.click(syncSettings + " button::-p-text(Save sync settings)");
  await page.waitForFunction(sel => document.querySelector(sel)?.textContent.includes("Every hour · Plugged in only"), {}, syncSettings + " summary");
  assert.deepEqual(scheduleUpdates, [{ id: "Downloads", schedule: { cadence: "hourly", pluggedInOnly: true } }]);
  await page.select(folder, "projects");
  await page.click("button::-p-text(Choose folder…)");
  await page.waitForFunction(() => !document.querySelector('.conn-detail select[aria-label="Domain for new folder"]')?.disabled);
  assert.deepEqual(watchRequests.at(-1), { domainId: "projects" });
  assert.equal(standardRequests.length, 1, "Choosing a custom folder must use the normal picker");
  await (await page.$(".conn-detail")).screenshot({ path: "smoke-output/standard-and-custom-folders.png" });
  await page.click(".search-trigger");
  await page.click('button::-p-text(Search T3 Code)');
  await (await page.waitForSelector('button::-p-text(Study)')).click();
  await page.waitForFunction(() => [...document.querySelectorAll(".palette button")].some(button => button.textContent.includes("Homework tracker")));
  assert.equal(t3Queries.at(-1), "");
  await page.type('input[aria-label="Search T3 Code"]', "biology");
  await page.waitForSelector('.palette button::-p-text(Homework tracker)');
  await page.click('.palette button::-p-text(Homework tracker)');
  await page.waitForSelector('.t3-excerpt');
  assert.match(await page.$eval(".t3-excerpt", el => el.innerText), /Biology worksheet feedback/);
  assert.equal(t3Queries.at(-1), "biology");
  assert.ok(!searches.some(query => query.get("q") === "biology"));
  await page.keyboard.press("Escape");
  await page.click('.tabs button[title^="Web"]');

  // Import after the graph has loaded to exercise opening a search hit outside the snapshot.
  await page.waitForSelector(".web-canvas");
  const typedProperties = { samples: [1, "two"], approved: true, count: 4, settings: { nested: false }, code: "04" };
  const fixtures = await request("POST", "/v1/ingest", { records: [
    { ...record, external_id: "editable", content_hash: "editable-v1", title: "Editable fixture", summary: "Microscopy session handout.", confidence: 1, properties: typedProperties,
      raw_text: "Unique cedarmarker inside a source. See Linear motion guide and Calibration worksheet for context." },
    { ...record, external_id: "other", content_hash: "other-v1", domain_id: "school", title: "Other fixture", confidence: 1, raw_text: "Another cedarmarker inside a source" },
    { ...record, external_id: "motion-guide", content_hash: "motion-v1", title: "Linear motion guide", confidence: 1, raw_text: "Synthetic link target for motion." },
    { ...record, external_id: "calibration", content_hash: "calibration-v1", title: "Calibration worksheet", confidence: 1, raw_text: "Synthetic link target for calibration." },
  ] });
  const editable = fixtures.results[0].node_id;
  await page.click(".search-trigger");
  await page.type('.palette input[role="combobox"]', "Editable fixture");
  await page.waitForFunction(() => document.querySelector('.palette [aria-selected=true]')?.textContent.includes("Editable fixture"));
  await page.keyboard.press("Enter");
  await page.waitForSelector(".palette", { hidden: true });
  await page.click('.tabs button[title^="Tree"]');
  await page.waitForFunction(() => document.querySelector(".doc h1")?.textContent === "Editable fixture");
  async function property(label) {
    const handle = await page.evaluateHandle(label => Array.from(document.querySelectorAll(".doc dt"))
      .find(el => el.textContent === label)?.nextElementSibling?.querySelector(".editable"), label);
    const field = handle.asElement();
    assert.ok(field, "Missing property " + label);
    await field.click();
    await field.dispose();
  }
  const read = async () => (await request("GET", "/v1/nodes/" + editable)).node;

  for (const label of ["Samples", "Approved", "Count", "Settings", "Code"]) {
    await property(label);
    await page.click(".doc .section-title");
  }
  assert.deepEqual((await read()).properties, typedProperties, "Blur must preserve unchanged properties");
  assert.equal((await read()).user_locked, false, "Blur must not lock an untouched import");

  async function edit(label, next, key = "Enter") {
    await property(label);
    const field = await page.waitForSelector(`.doc input[aria-label="${label}"]`);
    await field.evaluate(el => el.select());
    await page.keyboard.type(next);
    assert.equal(await field.evaluate(el => el.value), next, `${label} draft`);
    await page.keyboard.press(key);
  }
  const edits = [
    ["Samples", '[2,"three"]', [2, "three"]],
    ["Approved", "false", false],
    ["Count", "8.5", 8.5],
    ["Settings", '{"nested":[true]}', { nested: [true] }],
    ["Code", "false", "false"],
  ];
  const properties = { ...typedProperties };
  const waitForProperty = (label, value) => page.waitForFunction((label, value) => {
    const field = Array.from(document.querySelectorAll(".doc dt")).find(el => el.textContent === label);
    const editable = field?.nextElementSibling?.querySelector(".editable");
    return editable?.textContent === (typeof value === "object" ? JSON.stringify(value) : String(value));
  }, {}, label, value);
  const undo = ".toast button.toast-action";
  const enabledUndo = `${undo}:not([aria-disabled="true"])`;
  for (const [label, draft, value] of edits) {
    if (label === "Approved") {
      const held = { ready: Promise.withResolvers(), release: Promise.withResolvers() };
      const revertsBeforeSave = reverts.length;
      let beforeClick, afterClick;
      delayedPropertySave = held;
      try {
        await edit(label, draft);
        await Promise.race([held.ready.promise, delay(5000, null, { ref: false }).then(() => assert.fail("Second save did not reach hub"))]);
        const action = () => page.$eval(undo, button => ({ label: button.textContent, disabled: button.getAttribute("aria-disabled") }));
        beforeClick = await action();
        await page.click(undo);
        afterClick = await action();
      } finally {
        delayedPropertySave = undefined;
        held.release.resolve();
      }
      await waitForProperty(label, value);
      await page.waitForSelector(enabledUndo);
      assert.equal(reverts.length, revertsBeforeSave, "A click during the pending save must send no revert");
      assert.deepEqual([beforeClick, afterClick], [
        { label: "Saving…", disabled: "true" }, { label: "Saving…", disabled: "true" },
      ], "The pending save must disable Undo without entering the undoing state");
    } else await edit(label, draft);
    await waitForProperty(label, value);
    properties[label.toLowerCase()] = value;
  }
  assert.deepEqual((await read()).properties, properties);
  assert.equal(await page.$$eval(undo, buttons => buttons.length), 1, "Five saves on one node should leave one visible Undo action");
  await page.screenshot({ path: "smoke-output/live-property-saves.png" });
  for (const [label, input] of [["Count", "8oops"], ["Approved", "0"], ["Samples", "{}"], ["Settings", '{"nested":1e400}']]) {
    await edit(label, input, "Tab");
    await page.waitForSelector('.doc input[aria-invalid="true"]');
    assert.equal(await page.$eval('.doc input[aria-invalid="true"]', el => el.value), input);
    await page.focus('.doc input[aria-invalid="true"]');
    await page.keyboard.press("Escape");
  }
  assert.deepEqual((await read()).properties, properties);
  for (const [index, [label]] of edits.toReversed().entries()) {
    assert.deepEqual(await page.$$eval(".toast:has(.toast-action) .toast-text", notices => notices.map(el => el.textContent)),
      [`${label} saved. Locked against sync.`]);
    if (index === 0) await page.click(undo);
    else {
      assert.ok(await page.$eval(undo, button => button === document.activeElement), "Focus should stay on Undo between saves");
      await page.keyboard.press("Enter");
    }
    const key = label.toLowerCase();
    properties[key] = typedProperties[key];
    await waitForProperty(label, properties[key]);
    assert.deepEqual((await read()).properties, properties, `Undo should restore only the previous ${label} edit`);
  }
  assert.equal(await page.$(undo), null, "Undo should disappear after the last edit is restored");
  assert.equal(reverts.length, edits.length, "Each saved edit should produce exactly one revert");
  assert.equal((await read()).user_locked, false, "Undo should restore the original sync lock");

  const input = '.palette input[role="combobox"]';
  const empty = () => page.waitForFunction(() => document.querySelector(".palette [role=status]")?.textContent.includes("Nothing matches"));
  await page.click('button[aria-label="Hide School in the web"]');
  await page.click(".search-trigger");
  await page.type(input, "cedarmarker");
  await page.waitForSelector(".palette [role=option]");
  assert.deepEqual(await page.$$eval(".palette [role=option] .title", options => options.map(option => option.textContent)), ["Editable fixture"]);
  assert.ok(!searches.findLast((params) => params.get("q") === "cedarmarker").get("domains").split(",").includes("school"));
  assert.match(await page.$eval(".palette [role=option]", option => option.textContent), /Fixture.*cedarmarker inside a source/);
  await page.screenshot({ path: "smoke-output/live-source-search.png" });
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".palette", { hidden: true });
  await page.waitForFunction(() => document.querySelector(".doc h1")?.textContent === "Editable fixture");

  const first = { query: "cedarmarker", ready: Promise.withResolvers(), release: Promise.withResolvers() };
  delayedSearch = first;
  await page.click(".search-trigger");
  await page.type(input, first.query);
  await Promise.race([first.ready.promise, delay(5000, null, { ref: false }).then(() => assert.fail("Search did not reach hub"))]);
  await page.$eval(input, el => el.select());
  await page.keyboard.type("notapresentterm");
  await empty();
  first.release.resolve();
  delayedSearch = null;
  await delay(100);
  assert.equal(await page.$(".palette [role=option]"), null, "Late response must not replace the current results");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  assert.ok(await page.$(input), "Enter on an empty result list must keep the palette open");
  await page.keyboard.press("Escape");
  assert.equal(await page.$eval(".search-trigger", el => document.activeElement === el), true);

  const linkSearch = 'input[aria-label="Search nodes to link"]';
  await page.click(".doc button::-p-text(Add link)");
  await page.type(linkSearch, "Another cedarmarker");
  await page.waitForFunction(() => document.querySelector(".link-picker [role=status]")?.textContent === "No unlinked nodes match this search.");
  assert.ok(!searches.findLast((params) => params.get("q") === "Another cedarmarker").get("domains").split(",").includes("school"));
  await page.keyboard.press("Escape");
  await page.waitForSelector(".link-picker[open]", { hidden: true });
  await page.click('button[aria-label="Show School in the web"]');
  await page.click(".doc button::-p-text(Add link)");
  await page.type(linkSearch, "Another cedarmarker");
  const linkMatch = await page.waitForSelector(".link-picker-options button::-p-text(Other fixture)");
  await linkMatch.click();
  await page.click(".link-picker button::-p-text(Create link)");
  await page.waitForSelector(".link-picker[open]", { hidden: true });
  const newLink = (await request("GET", `/v1/nodes/${editable}`)).edges.find((edge) => edge.to_node_id === fixtures.results[1].node_id);
  assert.equal(newLink?.from_node_id, editable);
  assert.equal(newLink?.relation, "RELATED_TO");
  await page.click(".toast button::-p-text(Undo)");
  await page.waitForFunction(() => [...document.querySelectorAll(".toast-text")].some((el) => el.textContent === "Undone"));
  assert.ok(!(await request("GET", `/v1/nodes/${editable}`)).edges.some((edge) => edge.id === newLink.id));

  const older = await request("POST", "/v1/ingest", { records: [
    { ...record, external_id: "older-measurements", content_hash: "measurements-v1", title: "Field measurements", confidence: 1,
      raw_text: "The methods are recorded in Editable fixture. This file holds our raw field measurements." },
    { ...record, external_id: "weak-checklist", content_hash: "checklist-v1", title: "Microscopy checklist", confidence: 1,
      raw_text: "Equipment sign-out and room keys." },
  ] });
  const outsideSnapshotId = older.results[0].node_id;
  const forwardReference = fixtures.results[3].node_id;
  outsideSnapshotIds.add(outsideSnapshotId);
  outsideSnapshotIds.add(forwardReference);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.waitForFunction(() => ![...document.querySelectorAll(".leaf-row")].some((row) => row.textContent.includes("Calibration worksheet")));
  await page.click(".doc button::-p-text(Add link)");
  const olderSuggestion = await page.waitForSelector(".link-picker-options button::-p-text(Field measurements)");
  assert.match(await olderSuggestion.evaluate((el) => el.closest("button").textContent), /Names this node in its sources/);
  const forwardSuggestion = await page.waitForSelector(".link-picker-options button::-p-text(Calibration worksheet)");
  assert.match(await forwardSuggestion.evaluate((el) => el.closest("button").textContent), /Named in this node’s summary or sources/);
  const bulkReview = await page.waitForSelector(".link-picker button:enabled::-p-text(Review suggested links (4))");
  await bulkReview.click();
  const choices = await page.$$('.link-picker-batch-choice input[type="checkbox"]');
  assert.equal(choices.length, 4);
  const unchecked = await page.$$(".link-picker-batch-choice input:not(:checked)");
  assert.equal(unchecked.length, 1, "Only the two direct references and the indexed reverse reference are preselected");
  assert.match(await unchecked[0].evaluate((el) => el.closest("label").textContent), /Microscopy checklist/);
  assert.equal((await request("GET", `/v1/nodes/${editable}`)).edges.length, 0, "Review alone must not write a link");
  const guideChoice = await page.$(".link-picker-batch-choice::-p-text(Linear motion guide)");
  await guideChoice.click();
  await page.waitForSelector(".link-picker button::-p-text(Create 2 links)");
  await guideChoice.click();
  // Change only the evidence visible to the renderer. Keep the recent graph payload identical.
  frozenGraphNode = await read();
  await request("POST", "/v1/ingest", { records: [{ ...record, external_id: "editable", content_hash: "editable-v2",
    title: "Editable fixture", summary: frozenGraphNode.summary, confidence: 1, properties: typedProperties,
    raw_text: "Unique cedarmarker inside a source. See Linear motion guide for context." }] });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.waitForFunction(() => {
    const dialog = document.querySelector(".link-picker");
    return [...dialog.querySelectorAll("button")].some((button) => button.textContent === "Create 2 links" && !button.disabled)
      && ![...dialog.querySelectorAll(".link-picker-batch-choice")].some((choice) => choice.textContent.includes("Calibration worksheet") && choice.querySelector("input").checked);
  });
  await page.click(".link-picker button::-p-text(Create 2 links)");
  await page.waitForSelector(".link-picker[open]", { hidden: true });
  const batchEdges = (await request("GET", `/v1/nodes/${editable}`)).edges;
  assert.deepEqual(new Set(batchEdges.map((edge) => edge.to_node_id)), new Set([fixtures.results[2].node_id, outsideSnapshotId]));
  const olderLink = await page.waitForSelector(".side-pane .link-list button::-p-text(Field measurements)");
  await olderLink.click();
  await page.waitForFunction(() => document.querySelector(".doc h1")?.textContent === "Field measurements");
  const beforeBatchUndo = reverts.length;
  await page.click(".toast button::-p-text(Undo)");
  await page.waitForFunction(() => !document.querySelector(".side-pane .link-list li"));
  assert.equal(reverts.length, beforeBatchUndo + 1);
  assert.equal((await request("GET", `/v1/nodes/${editable}`)).edges.length, 0, "One Undo must remove the complete link group");

  for (const button of await page.$$('button[aria-label^="Hide "]')) await button.click();
  const searchCount = searches.length;
  await page.click(".search-trigger");
  await page.type(input, "cedarmarker");
  await page.waitForFunction(() => document.querySelector(".palette [role=status]")?.textContent === "No visible domains to search.");
  await delay(200);
  assert.equal(searches.length, searchCount, "Empty scope must not fall back to a broad hub search");
  assert.deepEqual(errors, []);
  const stopped = once(daemon, "close");
  daemon.kill();
  await stopped;
  const syncsBeforeRestart = authenticatedSyncs;
  daemon = startHub();
  await waitForHub();
  assert.deepEqual((await request("GET", "/v1/connectors")).managed, connections.managed);
  const deadline = Date.now() + 45000;
  while (authenticatedSyncs === syncsBeforeRestart && Date.now() < deadline) await delay(500);
  assert.ok(authenticatedSyncs > syncsBeforeRestart, "Managed connector resumes after restart and the previous lease expires");
  console.log("Live UI passed: clarification, typed edits and undo, scoped search and linking, credential setup and replacement, export picker, and sync after restart.");
} finally {
  await browser?.close();
  if (provider) await new Promise(resolve => provider.close(resolve));
  if (ui) await new Promise(resolve => ui.httpServer.close(resolve));
  if (daemon && daemon.exitCode === null) {
    const closed = once(daemon, "close");
    daemon.kill();
    await closed;
  }
  await rm(directory, { recursive: true, force: true });
}
