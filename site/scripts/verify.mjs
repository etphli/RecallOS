// Serves the site the way GitHub Pages will (/RecallOS/ with the demo at /RecallOS/demo/)
// and checks videos, links, the demo app and the phone layout in a real browser.
import http from "node:http";
import { readFile } from "node:fs/promises";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import puppeteer from "puppeteer-core";

const site = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const demo = process.env.DEMO_DIR ?? path.join(site, "demo");
const shots = path.join(site, ".trailer-frames", "verify");
mkdirSync(shots, { recursive: true });
const CHROME = process.env.CHROME_PATH ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".jpg": "image/jpeg", ".mp4": "video/mp4", ".vtt": "text/vtt", ".woff2": "font/woff2", ".woff": "font/woff" };
const misses = [];

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, "http://x");
  let p = decodeURIComponent(url.pathname);
  if (!p.startsWith("/RecallOS/")) return res.writeHead(404).end(), misses.push(p);
  p = p.slice("/RecallOS".length);
  const root = p.startsWith("/demo/") ? demo : site;
  const rel = p.startsWith("/demo/") ? p.slice("/demo".length) : p;
  if (!p.startsWith("/demo/") && /^\/(scripts|node_modules|package)/.test(rel)) return res.writeHead(404).end(), misses.push(p);
  const file = path.join(root, rel.endsWith("/") ? `${rel}index.html` : rel);
  try {
    const body = await readFile(file);
    const type = types[path.extname(file)] ?? "application/octet-stream";
    // Support range requests so video seeking works like it does on Pages.
    const range = req.headers.range?.match(/bytes=(\d+)-(\d*)/);
    if (range) {
      const start = Number(range[1]);
      const end = range[2] ? Number(range[2]) : body.length - 1;
      res.writeHead(206, { "content-type": type, "content-range": `bytes ${start}-${end}/${body.length}`, "accept-ranges": "bytes", "content-length": end - start + 1 });
      return res.end(body.subarray(start, end + 1));
    }
    res.writeHead(200, { "content-type": type, "accept-ranges": "bytes" });
    res.end(body);
  } catch {
    misses.push(p);
    res.writeHead(404).end();
  }
});
await new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen(0, "127.0.0.1", resolve);
});
const origin = "http://127.0.0.1:" + server.address().port;

const results = [];
const check = (name, ok, detail = "") => {
  results.push(ok);
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
};

const browser = await puppeteer.launch({ executablePath: CHROME, headless: true, args: ["--autoplay-policy=no-user-gesture-required", "--enable-gpu"] });
try {
  const page = await browser.newPage();
  await page.setViewport({ width: 1440, height: 900 });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(origin + "/RecallOS/", { waitUntil: "networkidle2" });
  await page.screenshot({ path: path.join(shots, "site-desktop.png") });

  for (const src of ["assets/trailer-explore.mp4", "assets/trailer-chat.mp4"]) {
    const r = await page.evaluate(async (s) => {
      const v = document.querySelector(`video[src="${s}"]`);
      v.scrollIntoView();
      const captions = v.textTracks[0];
      if (captions) captions.mode = "hidden";
      if (v.readyState < 1) await new Promise((ok) => v.addEventListener("loadedmetadata", ok, { once: true }));
      await v.play();
      const t0 = v.currentTime;
      await new Promise((resolve) => {
        const finish = () => {
          clearTimeout(limit);
          v.removeEventListener("timeupdate", progress);
          resolve();
        };
        const progress = () => { if (v.currentTime - t0 >= 1) finish(); };
        const limit = setTimeout(finish, 10000);
        v.addEventListener("timeupdate", progress);
      });
      const cues = Array.from(captions?.cues ?? []);
      return {
        duration: v.duration, w: v.videoWidth, h: v.videoHeight, advanced: v.currentTime - t0, error: v.error?.message ?? null,
        timedCaptions: captions?.language === "en" && cues.length > 1 && cues.every(cue => cue.text.trim() && cue.startTime < cue.endTime && cue.endTime <= v.duration + 0.25),
        timeLabel: v.closest("figure").querySelector(".film-title span").textContent,
      };
    }, src);
    check(`${src} plays`, !r.error && r.duration > 15 && r.advanced > 0.8 && r.w >= 1280, `${r.duration.toFixed(1)}s ${r.w}x${r.h}, advanced ${r.advanced.toFixed(2)}s`);
    check(`${src} has English captions matched to the footage`, r.timedCaptions);
    const seconds = Math.round(r.duration);
    check(`${src} has the correct running time`, r.timeLabel === `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`);
  }
  check("starting the second trailer pauses the first", await page.$$eval(".film video", ([first, second]) => first.paused && !second.paused));

  const links = await page.$$eval("a[href]", (as) => as.map((a) => ({ text: a.textContent.trim(), href: a.getAttribute("href"), abs: a.href })));
  const local = links.filter((l) => l.abs.startsWith(origin + "/"));
  for (const l of local) {
    const res = await fetch(l.abs.split("#")[0]);
    check(`link "${l.text}" -> ${l.href}`, res.ok && l.abs.startsWith(origin + "/RecallOS/"), String(res.status));
  }
  const external = links.filter((l) => !l.abs.startsWith(origin + "/"));
  check("external links point at the GitHub repo and releases", external.every((l) => l.abs.startsWith("https://github.com/etphli/RecallOS")) && external.some((l) => l.abs === "https://github.com/etphli/RecallOS/releases"), [...new Set(external.map((l) => l.abs))].join(", "));

  await page.setViewport({ width: 390, height: 844 });
  await sleep(400);
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  check("no horizontal scroll at 390px", overflow <= 0, `${overflow}px`);
  await page.evaluate(() => window.scrollTo({ top: 0, behavior: "instant" }));
  const trailersLink = await page.$('nav a[href="#trailers"]');
  check("Trailers is visible in the mobile navigation", !!trailersLink && await trailersLink.isVisible());
  await trailersLink.click();
  await page.waitForFunction(() => location.hash === "#trailers" && document.querySelector("#trailers").getBoundingClientRect().top < 100);
  const films = await page.$$eval("#trailers figure", figures => figures.map(figure => ({
    title: figure.querySelector("h3")?.textContent,
    playable: !!figure.querySelector("video[controls]"),
    direct: figure.querySelector('a[href$=".mp4"]')?.href === figure.querySelector("video")?.src,
  })));
  check("both named trailers have a player and a direct MP4 link", films.length === 2 && films.every(film => film.title && film.playable && film.direct));
  await page.screenshot({ path: path.join(shots, "site-mobile.png"), fullPage: true });

  await page.click('#edit a[href*="view=chat"]');
  await page.waitForSelector('.workspace[data-view="chat"] textarea');
  check("the Chat trailer opens a working sample composer", !!(await page.$(".status-demo")));

  const app = await browser.newPage();
  await app.setViewport({ width: 1440, height: 900 });
  const appErrors = [];
  app.on("pageerror", (e) => appErrors.push(String(e)));
  await app.goto(origin + "/RecallOS/demo/", { waitUntil: "networkidle0" });
  await app.waitForSelector(".web-canvas", { timeout: 15000 });
  await sleep(3000);
  const counts = await app.$eval(".web-stats", (el) => el.textContent);
  check("demo opens the sample workspace under /RecallOS/demo/", /\d+ nodes/.test(counts) && !!(await app.$(".status-demo")), counts);
  await app.screenshot({ path: path.join(shots, "demo.png") });
  const desktopBar = await app.evaluate(() => ({
    bar: document.querySelector(".narrow-bar") ? getComputedStyle(document.querySelector(".narrow-bar")).display : "none",
    rail: !!document.querySelector(".workspace > .rail")?.offsetWidth,
    dock: !!document.querySelector(".workspace > .dock")?.offsetWidth,
  }));
  check("desktop demo keeps the rail and inspector without the narrow bar", desktopBar.bar === "none" && desktopBar.rail && desktopBar.dock, JSON.stringify(desktopBar));

  // Phone width: every view, Search and the hub menu must be reachable, and the hidden
  // rail and dock must open as sheets so node navigation and details stay usable.
  // Touch input without isMobile: mobile emulation widens the layout viewport to fit
  // overflowing content, which would hide exactly the overflow this checks for.
  await app.setViewport({ width: 390, height: 844, hasTouch: true });
  await sleep(600);
  const inView = (sel) => app.$eval(sel, (el) => {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight;
  }).catch(() => false);
  const tap = (sel) => app.tap(sel).then(() => true, () => false);
  const header = await app.evaluate(() => ({ header: document.querySelector(".titlebar").scrollWidth, page: document.documentElement.scrollWidth, vw: innerWidth }));
  check("demo has no horizontal overflow at 390px", header.vw === 390 && header.header <= 390 && header.page <= 390, JSON.stringify(header));
  check("Search and hub menu are on screen at 390px", (await inView(".search-trigger")) && (await inView(".conn")));

  const tabs = await app.$$eval(".tabs button", (bs) => bs.map((b) => b.textContent.replace(/\d+$/, "").trim()));
  for (const [i, label] of tabs.entries()) {
    const sel = `.tabs button:nth-child(${i + 1})`;
    const visible = await inView(sel);
    const tapped = await tap(sel);
    await sleep(500);
    const shown = tapped && await app.evaluate((n) => document.querySelector(`.tabs button:nth-child(${n})`).getAttribute("aria-current") === "page" && document.querySelector(".main .pane:not([hidden])")?.offsetWidth > 0, i + 1);
    check(`mobile tab "${label}" is on screen and opens its view`, visible && shown);
    await app.screenshot({ path: path.join(shots, `demo-mobile-${label.toLowerCase().replace(/\W+/g, "-")}.png`) });
    if (label === "Connectors") {
      const rows = await app.$$(".conn-row");
      const logos = await app.$$eval(".conn-row .connector-logo img", async images => {
        await Promise.all(images.map(image => image.decode()));
        return images.filter(image => image.naturalWidth > 0).length;
      });
      check("every sample connector row has a working logo", rows.length >= 61 && logos === rows.length, `${logos} logos for ${rows.length} rows`);
      const search = 'input[aria-label="Search connectors"]';
      await app.type(search, "jira");
      await app.waitForFunction(() => document.querySelectorAll(".conn-row").length === 1);
      await app.click('button[aria-label="Import from Jira"]');
      const guide = await app.$eval(".conn-detail", element => element.textContent);
      check("mobile search opens the Jira CSV setup", guide.includes("CSV") && guide.includes("provider_export") && guide.includes("jira"));
      check("expanded setup fits the phone viewport", await app.$eval(".conn-detail", el => el.getBoundingClientRect().right <= innerWidth && el.scrollWidth <= el.clientWidth + 1));
      await app.screenshot({ path: path.join(shots, "demo-mobile-connector-search.png") });
      await app.focus(search);
      await app.keyboard.press("Escape");
    }
  }

  await tap(".tabs button:nth-child(1)");
  await app.waitForSelector('.tabs button:nth-child(1)[aria-current="page"]', { timeout: 5000 });
  await tap(".search-trigger");
  let paletteOk = false;
  let searchFailure = "";
  try {
    await app.waitForFunction(() => document.activeElement?.matches(".palette input"), { timeout: 5000 });
    paletteOk = await inView(".palette");
    await app.keyboard.type("prac");
    await app.waitForFunction(() =>
      Array.from(document.querySelectorAll(".palette [role=option] .title"))
        .some(title => /prac/i.test(title.textContent)), { timeout: 5000 });
  } catch (error) {
    searchFailure = error.message;
  }
  await app.keyboard.press("Escape");
  const closed = await app.waitForSelector(".palette", { hidden: true, timeout: 5000 }).then(() => true, () => false);
  check("mobile Search opens, finds nodes and closes", paletteOk && !searchFailure && closed, searchFailure);

  await tap(".conn");
  await sleep(300);
  const hubOk = await inView(".popover");
  await app.screenshot({ path: path.join(shots, "demo-mobile-hub.png") });
  await app.keyboard.press("Escape");
  await sleep(200);
  check("mobile hub menu opens on screen and closes", hubOk && !(await app.$(".popover")));

  await tap(".narrow-rail");
  await sleep(300);
  const railOk = await inView(".workspace > .rail");
  const focusIn = (selector) => app.$eval(selector, (el) => el.contains(document.activeElement));
  check("opening Browse moves keyboard focus into the explorer", await focusIn(".workspace > .rail"));
  await app.screenshot({ path: path.join(shots, "demo-mobile-browse.png") });
  const target = !railOk ? null : await app.$$eval(".workspace > .rail .leaf-row", (rows) => {
    const i = rows.findIndex((r) => r.getAttribute("aria-selected") !== "true");
    return i < 0 ? null : { i, title: rows[i].textContent.trim() };
  });
  if (target) await (await app.$$(".workspace > .rail .leaf-row"))[target.i].tap();
  await sleep(500);
  const picked = await app.evaluate(() => ({
    railHidden: !document.querySelector(".workspace > .rail")?.offsetWidth,
    details: document.querySelector(".workspace > .dock.inspector")?.getAttribute("aria-label") ?? "",
  }));
  check("mobile Browse sheet picks a node and shows its details", railOk && !!target && picked.railHidden && picked.details.includes(target.title.slice(0, 12)), `rail ${railOk}, closed ${picked.railHidden}: ${target?.title} -> ${picked.details}`);
  check("mobile details sheet fits the screen", await inView(".workspace > .dock"));
  check("opening node details moves keyboard focus into the inspector", await focusIn(".workspace > .dock"));
  await app.screenshot({ path: path.join(shots, "demo-mobile-details.png") });
  await app.keyboard.press("Escape");
  await sleep(300);
  check("mobile details sheet closes back to the web", !(await app.$eval(".workspace > .dock", (d) => d.offsetWidth).catch(() => 0)));
  check("closing details restores focus to its toggle", await focusIn(".narrow-dock"));
  await tap(".narrow-rail");
  const currentRow = await app.waitForSelector('.workspace[data-sheet="rail"] .leaf-row[aria-selected="true"]', { visible: true, timeout: 3500 });
  await currentRow.tap();
  await app.waitForSelector('.workspace[data-sheet="dock"]', { timeout: 3500 });
  check("choosing the current node reopens its details", await focusIn(".workspace > .dock"));

  await app.setViewport({ width: 1440, height: 900 });
  await sleep(400);

  check("no 404s under /RecallOS/", misses.filter((m) => !m.endsWith("favicon.ico")).length === 0, misses.join(", "));
  check("no page errors", errors.length + appErrors.length === 0, [...errors, ...appErrors].slice(0, 3).join(" | "));
} finally {
  await browser.close();
  server.close();
}
const failed = results.filter((r) => !r).length;
console.log(`\n${results.length - failed}/${results.length} checks passed. Screenshots in site/.trailer-frames/verify/`);
process.exit(failed ? 1 : 0);
