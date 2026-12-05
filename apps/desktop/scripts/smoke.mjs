// End-to-end smoke test in a real Chromium against the built app (demo workspace).
// Usage: npm run build && npm run smoke   (CHROME_PATH overrides the browser)
import { spawn } from "node:child_process";
import { mkdirSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import puppeteer from "puppeteer-core";
import { checkExplorerKeyboard } from "./explorer-keyboard.mjs";

const CHROME =
  process.env.CHROME_PATH ??
  (process.platform === "darwin"
    ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    : process.platform === "win32"
      ? "C:/Program Files/Google/Chrome/Application/chrome.exe"
      : "/usr/bin/google-chrome");
const OUT = new URL("../smoke-output/", import.meta.url).pathname;
const PORT = 4321;
mkdirSync(OUT, { recursive: true });

const server = spawn("npx", ["vite", "preview", "--port", String(PORT), "--strictPort"], { stdio: "pipe" });
const base = `http://localhost:${PORT}/`;
for (let i = 0; i < 60; i++) {
  try {
    if ((await fetch(base)).ok) break;
  } catch {}
  await sleep(250);
}

const browser = await puppeteer.launch({
  executablePath: CHROME,
  headless: true,
  args: ["--use-angle=default", "--enable-gpu", "--ignore-gpu-blocklist", "--window-size=1440,900"],
  defaultViewport: { width: 1440, height: 900 },
});
const results = [];
const check = (name, ok, detail = "") => {
  results.push({ name, ok, detail });
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
};

try {
  await checkExplorerKeyboard(browser, base, OUT);
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));

  // 1. Web view renders the demo graph.
  await page.goto(base, { waitUntil: "networkidle0" });
  await page.waitForSelector(".web-canvas");
  await sleep(3500);
  const stats = await page.$eval(".web-stats", (el) => el.textContent);
  check("web renders demo graph", /\d+ nodes/.test(stats ?? ""), stats ?? "");
  check("demo banner labels sample data", !!(await page.$(".status-demo")));
  await page.screenshot({ path: `${OUT}web.png` });

  // 2. Clicking a node in 3D (GPU picking) opens the inspector.
  const initial = await page.$eval(".inspector .node-title", (el) => el.textContent);
  const dragStart = await page.evaluate(() => window.__recallos?.scene?.screenPosition("sub-phys"));
  if (dragStart) {
    const [x, y] = dragStart;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 32, y, { steps: 4 });
    await page.mouse.move(x, y, { steps: 4 });
    await page.mouse.up();
  }
  const afterDrag = await page.$eval(".inspector .node-title", (el) => el.textContent).catch(() => null);
  check("returning an orbit drag to its starting point keeps selection", !!dragStart && initial === afterDrag);
  const pos = await page.evaluate(() => window.__recallos?.scene?.screenPosition("sub-phys"));
  if (pos) await page.mouse.click(pos[0], pos[1]);
  await page.waitForSelector(".inspector", { timeout: 3000 }).catch(() => {});
  const inspTitle = await page.$eval(".inspector .node-title", (el) => el.textContent).catch(() => null);
  check("3D click selects node via GPU picking", inspTitle === "Physics", String(inspTitle));
  const tapped = await browser.newPage();
  await tapped.setViewport({ width: 780, height: 800, isMobile: true, hasTouch: true });
  await tapped.goto(base, { waitUntil: "networkidle0" });
  await tapped.waitForFunction(() => window.__recallos?.scene?.screenPosition("sub-phys"));
  await sleep(1600);
  const [x, y] = await tapped.evaluate(() => window.__recallos.scene.screenPosition("sub-phys"));
  await tapped.touchscreen.tap(x, y);
  const visibleDetails = await tapped.waitForSelector('.workspace[data-sheet="dock"] .inspector[aria-label="Details for Physics"]', {
    visible: true, timeout: 2500,
  }).catch(() => null);
  check("first touch opens the tapped node's details in a narrow window", !!visibleDetails);
  await tapped.setViewport({ width: 390, height: 800, isMobile: true, hasTouch: true });
  await tapped.tap(".inspector button::-p-text(Add link)");
  await tapped.waitForSelector(".link-picker[open]");
  check("node link picker fits the narrow Web view", await tapped.$eval(".link-picker", (el) => {
    const rect = el.getBoundingClientRect();
    return rect.left >= 0 && rect.right <= innerWidth && rect.bottom <= innerHeight;
  }));
  await tapped.keyboard.press("Escape");
  await tapped.waitForSelector(".link-picker[open]", { hidden: true });
  check("Escape restores the link trigger without closing node details", await tapped.evaluate(() => (
    document.activeElement?.textContent === "Add link" && !!document.querySelector('.workspace[data-sheet="dock"] .inspector')
  )));
  await tapped.close();
  await sleep(1200);
  await page.screenshot({ path: `${OUT}web-selected.png` });

  await page.click(".inspector button::-p-text(Add link)");
  await page.waitForSelector(".link-picker-reason");
  check("Web shows a reason for a suggested connection", await page.$eval(".link-picker-reason", (el) => !!el.textContent.trim()));
  await page.type('[aria-label="Search nodes to link"]', "Factorio megabase");
  const factorio = await page.waitForSelector(".link-picker-options button::-p-text(Factorio megabase blueprint book)");
  await factorio.click();
  await page.select(".link-picker-settings select", "MENTIONS");
  await page.click(".link-picker button::-p-text(Reverse direction)");
  check("link review shows direction and cross-domain visibility", await page.$eval(".link-picker-review", (el) => (
    el.textContent.includes("Factorio megabase blueprint book mentions Physics")
      && el.textContent.includes("Clients need access to both")
  )));
  await page.screenshot({ path: `${OUT}node-link-picker.png` });
  await page.click(".link-picker button::-p-text(Create link)");
  await page.waitForSelector(".inspector .link-list button::-p-text(Factorio megabase blueprint book)");
  check("manual linking creates the reversed link in Web", await page.$eval(
    ".inspector .link-list button::-p-text(Factorio megabase blueprint book)", (el) => el.closest("button").title === "Factorio megabase blueprint book MENTIONS this",
  ));
  await page.click(".toast button::-p-text(Undo)");
  await page.waitForSelector(".inspector .link-list button::-p-text(Factorio megabase blueprint book)", { hidden: true });
  check("undo removes the new link", true);

  // 3. Selection syncs to Tree.
  await page.click('.tabs button:nth-child(2)');
  await page.waitForSelector(".doc h1");
  const treeTitle = await page.$eval(".doc h1", (el) => el.textContent);
  const treeSel = await page.$eval('.leaf-row[aria-selected="true"] .label', (el) => el.textContent).catch(() => null);
  check("Tree shows the same selection", treeTitle === "Physics" && treeSel === "Physics", `${treeTitle} / ${treeSel}`);
  await page.waitForSelector(".source");
  check("Tree shows provenance and backlinks", (await page.$$(".source")).length > 0 && (await page.$$(".side-pane .link-list li")).length > 0);
  await page.click(".doc button::-p-text(Add link)");
  check("Tree opens the shared node picker with search focused", await page.waitForFunction(() => (
    document.activeElement?.getAttribute("aria-label") === "Search nodes to link"
  )).then(() => true));
  await page.keyboard.press("Escape");
  await page.waitForSelector(".link-picker[open]", { hidden: true });
  await page.screenshot({ path: `${OUT}tree.png` });

  // 4. Inline edit in Tree locks the node and offers undo.
  await page.click(".doc h1");
  await page.waitForSelector('.doc input[aria-label="Title"]');
  await page.$eval('.doc input[aria-label="Title"]', (el) => el.select());
  await page.keyboard.type("Physics (Year 12)");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".doc h1")?.textContent === "Physics (Year 12)", { timeout: 3000 }).catch(() => {});
  check("Tree inline edit saves", (await page.$eval(".doc h1", (el) => el.textContent)) === "Physics (Year 12)");
  check("edited node shows Locked", !!(await page.$(".doc .lock")));

  // 5. Chat: stream, preview diff, apply, undo.
  await page.click('.tabs button:nth-child(3)');
  await page.waitForSelector(".composer textarea");
  const toastClear = await page.evaluate(() => {
    const composer = document.querySelector(".composer")?.getBoundingClientRect();
    const toast = document.querySelector(".toasts .toast")?.getBoundingClientRect();
    return !!composer && !!toast && toast.bottom <= composer.top;
  });
  check("the property-save notice leaves Chat typing clear", toastClear);
  await page.type(".composer textarea", "merge Mod 6 Prac Report into Module 6 practical report");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".msg-ai .cursor", { timeout: 3000 }).catch(() => {});
  const sawStreaming = !!(await page.$(".msg-ai .cursor"));
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Preview", { timeout: 10000 }).catch(() => {});
  check("chat streams then shows a preview diff", sawStreaming && (await page.$eval(".diff-card .state-pill", (el) => el.textContent).catch(() => "")) === "Preview");
  check("reasoning summary and progress shown", !!(await page.$(".reasoning")) && (await page.$$(".progress li")).length >= 3);
  await page.screenshot({ path: `${OUT}chat-preview.png` });
  const nodeCount = () => page.evaluate(() => document.querySelector(".web-stats span")?.textContent);
  const before = await nodeCount();
  await page.click(".diff-card .btn.primary");
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Applied", { timeout: 5000 }).catch(() => {});
  const after = await nodeCount();
  check("apply commits the batch", (await page.$eval(".diff-card .state-pill", (el) => el.textContent)) === "Applied", `${before} -> ${after}`);
  await page.screenshot({ path: `${OUT}chat-applied.png` });
  await page.click(".diff-card footer .btn");
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Undone", { timeout: 5000 }).catch(() => {});
  const restored = await nodeCount();
  check("undo restores the graph", (await page.$eval(".diff-card .state-pill", (el) => el.textContent)) === "Undone" && restored === before, restored ?? "");

  // 6. Cancel a running stream.
  await page.type(".composer textarea", "archive Wishlist sale: 3 games discounted");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".msg-status .btn");
  await page.click(".msg-status .btn");
  await sleep(600);
  check("Stop cancels the stream", (await page.$$eval(".msg-status", (els) => els.map((e) => e.textContent))).some((t) => t?.startsWith("Stopped")));

  // 7. File edit workflow through the browser file input (demo).
  const input = await page.$('.composer input[type="file"]');
  const tmp = `${OUT}notes.md`;
  (await import("node:fs")).writeFileSync(tmp, "# Physics notes\nRange depends on draft angle.\n");
  await input.uploadFile(tmp);
  await page.waitForSelector(".attach-note");
  await page.type(".composer textarea", "replace draft angle with launch angle");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => [...document.querySelectorAll(".diff-card h4")].some((h) => h.textContent === "notes.md"), { timeout: 10000 }).catch(() => {});
  await page.waitForFunction(() => document.querySelector(".unified .add") !== null, { timeout: 5000 }).catch(() => {});
  const added = await page.$$eval(".unified .add", (els) => els.map((e) => e.textContent));
  check("file proposal shows a line diff", added.some((t) => t?.includes("launch angle")), added.join(" | "));
  const fileCard = (await page.$$(".diff-card")).at(-1);
  await (await fileCard.$(".btn.primary")).click();
  await page.waitForFunction(() => [...document.querySelectorAll(".diff-card .state-pill")].at(-1)?.textContent === "Applied", { timeout: 5000 }).catch(() => {});
  check("file write applied after explicit action", (await page.$$eval(".diff-card .state-pill", (els) => els.at(-1)?.textContent)) === "Applied");
  await page.screenshot({ path: `${OUT}chat-file.png` });

  // 8. Connectors and Access render with live data.
  await page.click('.tabs button:nth-child(4)');
  await page.waitForSelector(".conn-row");
  await sleep(800);
  check("Connectors list sources with status", (await page.$$(".conn-row")).length >= 10 && (await page.$$(".status")).length >= 10);
  await page.screenshot({ path: `${OUT}connectors.png`, fullPage: false });
  await page.click('button[aria-label="Details for School Outlook"], button[aria-label="Connect School Outlook"]');
  const signIn = await page.evaluateHandle(() => [...document.querySelectorAll(".conn-detail .btn")].find((b) => b.textContent === "Sign in to School Outlook"));
  await signIn.evaluate((el) => el.scrollIntoView({ block: "center" }));
  await signIn.click();
  await page.waitForSelector(".modal");
  await page.type("#pi-user", "pi");
  await page.type("#pi-host", "recallos-pi.example.ts.net");
  await page.click(".modal .connector-advanced summary");
  const cmd = await page.$eval(".modal .token-box code", (el) => el.textContent);
  check("sign-in shows the SSH tunnel command", cmd.includes("-L 127.0.0.1:16081:127.0.0.1:16081 -- pi@recallos-pi.example.ts.net '~/.local/bin/recallos-pi-interactive open'"), cmd);
  await page.screenshot({ path: `${OUT}connectors-signin.png` });
  const close = await page.evaluateHandle(() => [...document.querySelectorAll(".modal .btn")].find((b) => b.textContent === "Close"));
  await close.click();
  await page.waitForFunction(() => !document.querySelector(".modal"), { timeout: 3000 }).catch(() => {});
  check("Microsoft sign-in dialog closes without claiming success", !(await page.$(".modal")));

  // 8b. The connector catalog is searchable and says how each source's data arrives.
  const rowNames = () => page.$$eval(".conn-row .conn-name", (els) => els.map((e) => e.textContent));
  const totalRows = (await rowNames()).length;
  check("catalog lists built-in sources and export presets", totalRows >= 50, `${totalRows} rows`);
  await page.keyboard.press("/");
  check("slash focuses connector search", await page.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Search connectors"));
  await page.keyboard.type("csv");
  await sleep(100);
  const csvRows = await page.$$eval(".conn-row", (rows) => rows.map((r) => [r.querySelector(".conn-name")?.textContent, !!r.querySelector('.cov[data-c="export"]')]));
  check("search by file type finds exported-file presets", csvRows.length > 0 && csvRows.every(([, exp]) => exp), csvRows.map(([n]) => n).join(", "));
  await page.keyboard.press("Escape");
  await page.click('.coverage-opt[data-c="sync"]');
  await sleep(100);
  const syncOnly = await page.$$eval(".conn-row", (rows) => rows.every((r) => r.querySelector('.cov[data-c="sync"]')) && rows.length);
  check("API sync filter shows only sources that sync", syncOnly >= 6 && syncOnly < totalRows, `${syncOnly} rows`);
  await page.click('.coverage-opt[data-c="sync"]');
  await page.type('input[aria-label="Search connectors"]', "zzzz");
  await page.waitForSelector(".catalog-empty");
  await page.click(".catalog-empty .btn");
  check("empty search offers a reset that restores the catalog", (await rowNames()).length === totalRows);
  await page.type('input[aria-label="Search connectors"]', "obsidian");
  await page.click('button[aria-label="Import from Obsidian"]');
  await page.click(".connector-advanced summary");
  await page.waitForSelector(".setup-guide pre");
  const presetConfig = await page.$$eval(".setup-guide pre", (els) => els.map((e) => e.textContent).join("\n"));
  check("export preset setup uses provider_export with an absolute path",
    presetConfig.includes('"type": "provider_export"') && presetConfig.includes('"provider": "obsidian"') && presetConfig.includes('"path": "/var/lib/recallos-obsidian/inbox/notes"'));
  await page.screenshot({ path: `${OUT}connectors-preset.png` });
  await page.click('.conn-row .conn-actions .btn.ghost');
  await page.$eval('input[aria-label="Search connectors"]', (el) => el.focus());
  await page.keyboard.press("Escape");
  await page.setViewport({ width: 390, height: 844 });
  await sleep(300);
  // Any element poking past the right edge would make the page scroll sideways.
  const overflow = await page.$eval(".view", (view) =>
    Math.ceil(Math.max(view.scrollWidth - view.clientWidth, ...[...view.querySelectorAll("*")].map((el) => el.getBoundingClientRect().right - window.innerWidth))));
  check("connectors fit a 390px window without sideways scroll", overflow <= 0, `${overflow}px`);
  await page.screenshot({ path: `${OUT}connectors-390.png` });
  await page.setViewport({ width: 1440, height: 900 });
  await sleep(300);

  await page.click('.tabs button:nth-child(5)');
  await page.waitForSelector(".matrix tbody tr");
  await sleep(5500);
  const logRows = await page.$$(".log li");
  check("Access matrix and live log render", (await page.$$(".matrix tbody tr")).length >= 5 && logRows.length > 0, `${logRows.length} events`);
  const toggle = await page.$('.matrix tbody tr:nth-child(2) .grant:not([disabled])');
  if (toggle) {
    const was = await toggle.evaluate((el) => el.getAttribute("aria-checked"));
    await toggle.click();
    await sleep(300);
    check("domain grant toggles", (await toggle.evaluate((el) => el.getAttribute("aria-checked"))) !== was);
  }
  await page.screenshot({ path: `${OUT}access.png` });

  // 9. Cmd+K palette jumps to a node.
  await page.keyboard.down("Meta");
  await page.keyboard.press("k");
  await page.keyboard.up("Meta");
  await page.waitForSelector(".palette input");
  await page.type(".palette input", "depth study");
  await page.waitForFunction(() => document.querySelector('.palette [aria-selected="true"] .title')?.textContent.includes("Depth study"));
  await page.screenshot({ path: `${OUT}palette.png` });
  await page.keyboard.press("Enter");
  await page.waitForSelector(".inspector .node-title", { timeout: 3000 }).catch(() => {});
  check("Cmd+K selects a node in Web", ((await page.$eval(".inspector .node-title", (el) => el.textContent).catch(() => "")) ?? "").toLowerCase().includes("depth study"));

  check("no console errors", errors.length === 0, errors.slice(0, 3).join(" | "));

  // 10. Performance: 5,000 synthetic nodes.
  const perf = await browser.newPage();
  await perf.goto(`${base}?nodes=5000`, { waitUntil: "networkidle0" });
  await perf.waitForSelector(".web-canvas");
  await sleep(9000);
  const fps = [];
  for (let i = 0; i < 6; i++) {
    await sleep(500);
    fps.push(Number((await perf.$eval('[data-testid="fps"]', (el) => el.textContent)).split(" ")[0]));
  }
  const perfStats = await perf.$eval(".web-stats", (el) => el.textContent);
  const median = fps.sort((a, b) => a - b)[3];
  check("5,000-node graph renders", /5,0\d\d nodes/.test(perfStats), `${perfStats}; median ${median} fps (headless)`);
  await perf.screenshot({ path: `${OUT}web-5000.png` });
  await perf.click('[aria-label="Hide Personal in the web"]');
  await perf.waitForFunction(() => {
    const label = document.querySelector('.web-stats [aria-label$=" links shown"]')?.getAttribute("aria-label");
    const match = label?.match(/^(\d+) of (\d+) links shown$/);
    return match && Number(match[1]) < Number(match[2]);
  });
  check("Web count reflects links with both domains shown", true);
  await perf.click('[aria-label="Show Personal in the web"]');
  await perf.click('button[aria-label="Search"]');
  await perf.type(".palette input", "Physics");
  await perf.waitForFunction(() => document.querySelector('.palette [aria-selected="true"] .title')?.textContent === "Physics");
  await perf.keyboard.press("Enter");
  const allLinks = await perf.waitForSelector('.inspector button[aria-controls][aria-expanded="false"]');
  const expectedLinks = await allLinks.evaluate(el => Number(el.textContent.match(/\d+/)[0]));
  await allLinks.click();
  check("Inspector reveals every link for a crowded node",
    (await perf.$$(".inspector .link-list li")).length === expectedLinks && expectedLinks > 16,
    `${expectedLinks} links`);
  await perf.screenshot({ path: `${OUT}web-links-expanded.png` });
} finally {
  await browser.close();
  server.kill();
}

const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed. Screenshots in smoke-output/.`);
process.exit(failed.length ? 1 : 0);
