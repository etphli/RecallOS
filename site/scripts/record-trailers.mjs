// Records the two product trailers from the real demo app (fictional sample data).
// Usage: npm run build:demo && npm run trailers
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import http from "node:http";
import { readFile } from "node:fs/promises";
import puppeteer from "puppeteer-core";
import ffmpeg from "ffmpeg-static";

const site = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const demoDir = path.join(site, "demo");
const out = path.join(site, "assets");
const work = path.join(site, ".trailer-frames");
const CHROME = process.env.CHROME_PATH ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const W = 1280, H = 800, FPS = 30;

// Tiny static server for site/demo.
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".woff2": "font/woff2", ".woff": "font/woff" };
const server = http.createServer(async (req, res) => {
  const p = decodeURIComponent(new URL(req.url, "http://x").pathname);
  const file = path.join(demoDir, p.endsWith("/") ? `${p}index.html` : p);
  try {
    const body = await readFile(file);
    res.writeHead(200, { "content-type": types[path.extname(file)] ?? "application/octet-stream" });
    res.end(body);
  } catch {
    res.writeHead(404).end();
  }
}).listen(4399);
const base = "http://localhost:4399/";

const browser = await puppeteer.launch({
  executablePath: CHROME,
  headless: true,
  args: ["--enable-gpu", "--ignore-gpu-blocklist", `--window-size=${W},${H}`, "--force-device-scale-factor=1.5"],
  defaultViewport: { width: W, height: H, deviceScaleFactor: 1.5 },
});

/** Records the page with CDP screencast and encodes a constant-frame-rate H.264 MP4. */
async function record(name, script) {
  const page = await browser.newPage();
  await page.goto(`${base}?pace=1.15`, { waitUntil: "networkidle0" });
  await page.waitForSelector(".web-canvas");
  await sleep(2500);
  // Clear the one-time import question so the trailer shows the workspace itself.
  await page.evaluate(() => [...document.querySelectorAll("button")].find((b) => b.textContent === "Skip")?.click());
  await injectCursor(page);
  await sleep(4000);

  const dir = path.join(work, name);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const frames = [];
  const cdp = await page.createCDPSession();
  cdp.on("Page.screencastFrame", async (f) => {
    frames.push({ data: f.data, t: f.metadata.timestamp });
    await cdp.send("Page.screencastFrameAck", { sessionId: f.sessionId }).catch(() => {});
  });
  await cdp.send("Page.startScreencast", { format: "jpeg", quality: 92, maxWidth: W * 1.5, maxHeight: H * 1.5, everyNthFrame: 1 });
  await page.mouse.move(W * 0.6, H * 0.5);
  await sleep(600);
  await script(page);
  await sleep(1200);
  await cdp.send("Page.stopScreencast");
  await page.close();

  // Hold each frame until the next one arrived, resampled to a steady 30 fps.
  const list = [];
  frames.forEach((f, i) => {
    const file = path.join(dir, `${String(i).padStart(5, "0")}.jpg`);
    writeFileSync(file, Buffer.from(f.data, "base64"));
    const next = frames[i + 1]?.t ?? f.t + 1 / FPS;
    list.push(`file '${file}'`, `duration ${Math.max(0.001, next - f.t).toFixed(4)}`);
  });
  list.push(`file '${path.join(dir, `${String(frames.length - 1).padStart(5, "0")}.jpg`)}'`);
  writeFileSync(path.join(dir, "list.txt"), list.join("\n"));
  const mp4 = path.join(out, `${name}.mp4`);
  execFileSync(ffmpeg, ["-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", path.join(dir, "list.txt"),
    "-vf", `fps=${FPS},scale=1600:-2:flags=lanczos,format=yuv420p`, "-c:v", "libx264", "-preset", "slow", "-crf", "21", "-movflags", "+faststart", mp4]);
  execFileSync(ffmpeg, ["-y", "-loglevel", "error", "-ss", "1.2", "-i", mp4, "-frames:v", "1", "-q:v", "3", path.join(out, `${name}.jpg`)]);
  const secs = frames.length ? frames.at(-1).t - frames[0].t : 0;
  console.log(`${name}: ${frames.length} frames, ${secs.toFixed(1)}s -> assets/${name}.mp4`);
}

/** A visible pointer, since headless Chrome doesn't draw one. */
async function injectCursor(page) {
  await page.evaluate(() => {
    const c = document.createElement("div");
    c.style.cssText = "position:fixed;left:0;top:0;width:18px;height:18px;z-index:99999;pointer-events:none;transition:transform 40ms linear";
    c.innerHTML = '<svg width="18" height="18" viewBox="0 0 18 18"><path d="M2 1.5 L2 14.5 L5.6 11.2 L8 16.5 L10.3 15.5 L7.9 10.3 L12.8 10.3 Z" fill="#fff" stroke="#000" stroke-width="1.1" stroke-linejoin="round"/></svg>';
    document.body.appendChild(c);
    window.addEventListener("mousemove", (e) => (c.style.transform = `translate(${e.clientX - 2}px, ${e.clientY - 1}px)`), true);
  });
}

const glide = async (page, x, y, ms = 700) => page.mouse.move(x, y, { steps: Math.max(8, Math.round(ms / 16)) });
const at = (page, sel) => page.$eval(sel, (el) => { const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; });
const byText = (page, sel, text) => page.evaluate((s, t) => { const el = [...document.querySelectorAll(s)].find((e) => e.textContent?.trim().startsWith(t)); if (!el) return null; el.scrollIntoView({ block: "nearest" }); const r = el.getBoundingClientRect(); return [r.left + Math.min(r.width / 2, 80), r.top + r.height / 2]; }, sel, text);
async function clickAt(page, p, ms = 650) {
  if (!p) return;
  await glide(page, p[0], p[1], ms);
  await sleep(180);
  await page.mouse.click(p[0], p[1]);
}
const nodePos = (page, id) => page.evaluate((i) => window.__recallos?.scene?.screenPosition(i), id);

try {
  mkdirSync(out, { recursive: true });

  const only = process.env.ONLY;
  if (!only || only === "trailer-explore") await record("trailer-explore", async (page) => {
    // Orbit the web.
    await glide(page, 760, 470, 500);
    await page.mouse.down();
    await glide(page, 560, 430, 1800);
    await page.mouse.up();
    await sleep(700);
    // Zoom toward school.
    for (let i = 0; i < 6; i++) {
      await page.mouse.wheel({ deltaY: -60 });
      await sleep(70);
    }
    await sleep(900);
    // Pick a subject in 3D.
    await clickAt(page, await nodePos(page, "sub-phys"), 900);
    await sleep(1800);
    // Follow a link from the inspector.
    await clickAt(page, await byText(page, ".inspector .link-list button", "Depth study"), 900);
    await sleep(2000);
    // Sources are right there.
    await glide(page, 1180, 640, 900);
    await sleep(1400);
    // Hide and show a domain from the explorer.
    const eye = await page.evaluate(() => { const rows = [...document.querySelectorAll(".domain-row")]; const r = rows.find((x) => x.textContent?.includes("Personal")); const b = r?.querySelector(".eye"); const q = b?.getBoundingClientRect(); return q ? [q.left + q.width / 2, q.top + q.height / 2] : null; });
    await page.keyboard.press("Escape");
    await sleep(500);
    await clickAt(page, eye, 900);
    await sleep(1500);
    await page.mouse.click(eye[0], eye[1]);
    await sleep(1500);
    // Jump anywhere with the command bar.
    await page.keyboard.down("Meta");
    await page.keyboard.press("k");
    await page.keyboard.up("Meta");
    await sleep(500);
    await page.keyboard.type("trial exams", { delay: 75 });
    await sleep(600);
    await page.keyboard.press("Enter");
    await sleep(2200);
    // Open it as a document in Tree.
    await clickAt(page, await byText(page, ".tabs button", "Tree"), 800);
    await sleep(2400);
  });

  if (!only || only === "trailer-chat") await record("trailer-chat", async (page) => {
    await clickAt(page, await byText(page, ".tabs button", "Chat"), 700);
    await sleep(900);
    await clickAt(page, await at(page, ".composer textarea"), 700);
    await page.keyboard.type("merge Mod 6 Prac Report into Module 6 practical report", { delay: 38 });
    await sleep(400);
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Preview", { timeout: 15000 });
    await sleep(1400);
    await glide(page, 700, 420, 900);
    await sleep(900);
    await clickAt(page, await at(page, ".diff-card .btn.primary"), 900);
    await sleep(2200);
    await clickAt(page, await byText(page, ".diff-card footer .btn", "Undo"), 900);
    await sleep(2200);
    // A file edit: attach, ask, review the diff, write, undo.
    const tmp = path.join(work, "Physics notes.md");
    writeFileSync(tmp, "# Physics notes\n\nRange depends on draft angle and launch speed.\nAir resistance is ignored for the first model.\n");
    const input = await page.$('.composer input[type="file"]');
    await clickAt(page, await byText(page, ".composer .btn", "Attach"), 800);
    await input.uploadFile(tmp);
    await sleep(1200);
    await clickAt(page, await at(page, ".composer textarea"), 500);
    await page.keyboard.type("replace draft angle with launch angle", { delay: 40 });
    await sleep(300);
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => [...document.querySelectorAll(".diff-card .state-pill")].at(-1)?.textContent === "Preview", { timeout: 15000 });
    await page.evaluate(() => document.querySelector(".chat-scroll")?.scrollTo({ top: 99999, behavior: "smooth" }));
    await sleep(1800);
    const write = (await page.$$(".diff-card .btn.primary")).at(-1);
    const wb = await write.boundingBox();
    await glide(page, wb.x + wb.width / 2, wb.y + wb.height / 2, 900);
    await sleep(250);
    await write.click();
    await page.waitForFunction(() => [...document.querySelectorAll(".diff-card .state-pill")].at(-1)?.textContent === "Applied", { timeout: 5000 });
    await sleep(1800);
    const undo = await page.evaluateHandle(() => [...document.querySelectorAll(".diff-card footer .btn")].filter((b) => b.textContent === "Undo").at(-1));
    const ub = await undo.boundingBox();
    await glide(page, ub.x + ub.width / 2, ub.y + ub.height / 2, 800);
    await sleep(250);
    await undo.click();
    await page.waitForFunction(() => [...document.querySelectorAll(".diff-card .state-pill")].at(-1)?.textContent === "Undone", { timeout: 5000 });
    await sleep(1800);
  });
} finally {
  await browser.close();
  server.close();
  rmSync(work, { recursive: true, force: true });
}
