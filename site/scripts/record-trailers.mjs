// Films the two product trailers from the real demo app (fictional sample workspace).
// Usage: npm run build:demo && npm run trailers      (ONLY=trailer-chat to film one)
//
// Every shot is the live app driven with real clicks and typing. The "camera" is a CSS
// crop of the app root, captions are an overlay, and frames stream from Chrome's
// screencast straight into ffmpeg at a constant 30 fps. Paused segments are cut out, so
// loading and waiting never reach the film. Sound is synthesized here from the same
// timeline, and the WebVTT descriptions use the measured cue times.
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import http from "node:http";
import puppeteer from "puppeteer-core";
import ffmpeg from "ffmpeg-static";

const site = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const demoDir = path.join(site, "demo");
const out = path.join(site, "assets");
const work = path.join(site, ".trailer-frames", "render");
const CHROME = process.env.CHROME_PATH ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const W = 1920, H = 1080, FPS = 30;
const APP_W = 1440, APP_H = 810; // the app's own layout size; shots scale it up from here
const RATE = 48000;

const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".woff2": "font/woff2" };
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

const browser = await puppeteer.launch({
  executablePath: CHROME,
  headless: true,
  args: ["--enable-gpu", "--ignore-gpu-blocklist", "--hide-scrollbars", `--window-size=${W},${H}`],
  defaultViewport: { width: W, height: H, deviceScaleFactor: 1 },
});
const markSvg = readFileSync(path.join(out, "mark.svg"), "utf8");

// ── The film layer that runs inside the page ─────────────────────────────────
function installFilm(APP_W, APP_H, markSvg) {
  const root = document.getElementById("root");
  const style = document.createElement("style");
  style.textContent = `
    html, body { background: #000 !important; overflow: hidden !important; }
    #root { position: fixed !important; left: 0; top: 0; width: ${APP_W}px !important; height: ${APP_H}px !important; transform-origin: 0 0; }
    #film { position: fixed; inset: 0; z-index: 2147483647; pointer-events: none; font-family: "Geist Variable", "Geist", system-ui, sans-serif; color: #ededed; -webkit-font-smoothing: antialiased; }
    #film .edge { position: absolute; box-shadow: inset 0 0 28px 22px #000; border-radius: 2px; }
    #film .cap { position: absolute; left: 120px; bottom: 104px; max-width: 760px; }
    #film .cap::before { content: ""; position: absolute; z-index: -1; inset: -150px -260px -110px -130px; background: radial-gradient(closest-side, rgba(0,0,0,.82), rgba(0,0,0,.6) 55%, transparent); transition: opacity 360ms ease; }
    #film .cap.out::before { opacity: 0; }
    #film .cap.right { left: auto; right: 120px; text-align: right; }
    #film .cap h1 { margin: 0; font-size: 64px; line-height: 1.06; font-weight: 560; letter-spacing: -0.035em; text-wrap: balance; }
    #film .cap p { margin: 18px 0 0; font-size: 30px; line-height: 1.3; font-weight: 400; letter-spacing: -0.012em; color: #b0b0b0; text-wrap: pretty; }
    #film .cap > * { transition: opacity 360ms ease, transform 520ms cubic-bezier(.2,.7,.2,1); }
    #film .cap.out > * { opacity: 0; transform: translateY(14px); }
    #film .cap p.in-late { transition-delay: 180ms; }
    #film .ring { position: absolute; width: 34px; height: 34px; margin: -17px 0 0 -17px; border-radius: 50%; border: 2px solid rgba(255,255,255,.85); animation: ring 620ms cubic-bezier(.2,.7,.2,1) forwards; }
    @keyframes ring { from { transform: scale(.35); opacity: 1; } to { transform: scale(1.35); opacity: 0; } }
    #film .end { position: absolute; inset: 0; background: #000; display: grid; place-content: center; justify-items: center; text-align: center; transition: opacity 600ms ease; }
    #film .end .mark { width: 112px; height: 112px; }
    #film .end .word { margin-top: 30px; font-size: 44px; font-weight: 600; letter-spacing: -0.03em; }
    #film .end h1 { margin: 26px 0 0; font-size: 72px; line-height: 1.04; font-weight: 560; letter-spacing: -0.04em; max-width: 1300px; }
    #film .end p { margin: 22px 0 0; font-size: 26px; color: #9a9a9a; letter-spacing: -0.01em; }
    #film .end .lockup { display: flex; align-items: center; gap: 22px; }
    #film .end .lockup svg { width: 76px; height: 76px; }
    #film .end .lockup span { font-size: 54px; font-weight: 600; letter-spacing: -0.035em; }
    #film .shelf { position: absolute; left: 120px; right: 120px; top: 150px; display: grid; grid-template-columns: repeat(3, 1fr); gap: 36px; align-items: start; }
    #film .shelf figure { margin: 0; opacity: 0; transform: translateY(22px); transition: opacity 600ms ease, transform 800ms cubic-bezier(.2,.7,.2,1); }
    #film .shelf figure.on { opacity: 1; transform: none; }
    #film .shelf img { width: 100%; display: block; }
    #film .shelf figcaption { margin-top: 20px; font-size: 28px; color: #b0b0b0; letter-spacing: -0.012em; }
    #film .shelf figcaption b { display: block; color: #ededed; font-weight: 560; font-size: 34px; letter-spacing: -0.025em; margin-bottom: 4px; }
    #film .fade { position: absolute; inset: 0; background: #000; opacity: 0; transition: opacity 500ms ease; }
  `;
  document.head.appendChild(style);
  const film = document.createElement("div");
  film.id = "film";
  film.innerHTML = `<div class="fade"></div><div class="edge" hidden></div><div class="cap out"><h1></h1><p></p></div>`;
  document.body.appendChild(film);
  const edge = film.querySelector(".edge");
  const cap = film.querySelector(".cap");
  const fade = film.querySelector(".fade");

  let cur = { cx: APP_W / 2, cy: APP_H / 2, w: APP_W, h: APP_H, box: [0, 0, 1920, 1080] };
  let anim = null;
  const apply = (c) => {
    const [X, Y, BW, BH] = c.box;
    const s = Math.min(BW / c.w, BH / c.h);
    const tx = X + BW / 2 - c.cx * s, ty = Y + BH / 2 - c.cy * s;
    root.style.transform = `translate(${tx}px, ${ty}px) scale(${s})`;
    // Show only the framed region (in the root's own coordinates), letterboxed in black.
    const lx = c.cx - c.w / 2, ly = c.cy - c.h / 2;
    root.style.clipPath = `inset(${ly}px ${APP_W - lx - c.w}px ${APP_H - ly - c.h}px ${lx}px)`;
    const sx = tx + lx * s, sy = ty + ly * s, sw = c.w * s, sh = c.h * s;
    edge.hidden = sx <= 1 && sy <= 1 && sw >= 1918 && sh >= 1078;
    Object.assign(edge.style, { left: `${sx - 1}px`, top: `${sy - 1}px`, width: `${sw + 2}px`, height: `${sh + 2}px` });
  };
  const ease = (t) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2);
  const lerp = (a, b, t) => a + (b - a) * t;
  const mix = (a, b, t) => ({
    cx: lerp(a.cx, b.cx, t), cy: lerp(a.cy, b.cy, t),
    w: Math.exp(lerp(Math.log(a.w), Math.log(b.w), t)), h: Math.exp(lerp(Math.log(a.h), Math.log(b.h), t)),
    box: a.box.map((v, i) => lerp(v, b.box[i], t)),
  });
  const appRect = (el) => {
    // Untransformed rect of an element in app coordinates.
    const m = new DOMMatrixReadOnly(getComputedStyle(root).transform === "none" ? undefined : getComputedStyle(root).transform);
    const r = el.getBoundingClientRect();
    const s = m.a || 1;
    return [(r.left - m.e) / s, (r.top - m.f) / s, r.width / s, r.height / s];
  };

  window.__film = {
    appRect,
    /** Frames a region of the app (app px) inside a screen box. ms=0 is a hard cut. */
    cam({ r, box = [0, 0, 1920, 1080], ms = 0, pad = 0 }) {
      const [x, y, w, h] = r;
      const target = { cx: x + w / 2, cy: y + h / 2, w: w + pad * 2, h: h + pad * 2, box };
      if (anim) cancelAnimationFrame(anim.raf);
      if (!ms) { cur = target; apply(cur); return; }
      const from = { ...cur }, t0 = performance.now();
      const step = () => {
        const t = Math.min(1, (performance.now() - t0) / ms);
        cur = mix(from, target, ease(t));
        apply(cur);
        if (t < 1) anim.raf = requestAnimationFrame(step); else anim = null;
      };
      anim = { raf: requestAnimationFrame(step) };
    },
    /** A slow, constant push toward the current framing's centre. */
    drift(factor, ms) {
      const from = { ...cur }, t0 = performance.now();
      const target = { ...cur, w: cur.w / factor, h: cur.h / factor };
      if (anim) cancelAnimationFrame(anim.raf);
      const step = () => {
        const t = Math.min(1, (performance.now() - t0) / ms);
        const k = t * (2 - t) * 0.35 + t * 0.65; // nearly linear, settles a touch at the end
        cur = mix(from, target, k);
        apply(cur);
        if (t < 1) anim.raf = requestAnimationFrame(step); else anim = null;
      };
      anim = { raf: requestAnimationFrame(step) };
    },
    say(main, sub = "", where = "left") {
      cap.className = `cap out ${where}`;
      cap.querySelector("h1").textContent = main;
      const p = cap.querySelector("p");
      p.textContent = sub;
      p.hidden = !sub;
      p.className = "in-late";
      void cap.offsetWidth;
      cap.classList.remove("out");
    },
    hush() { cap.classList.add("out"); },
    ring(x, y) {
      const r = document.createElement("div");
      r.className = "ring";
      r.style.left = `${x}px`; r.style.top = `${y}px`;
      film.appendChild(r);
      setTimeout(() => r.remove(), 700);
    },
    black(on) { fade.style.opacity = on ? "1" : "0"; },
    shelf(items) {
      const s = document.createElement("div");
      s.className = "shelf";
      s.innerHTML = items.map((it) => `<figure><img src="${it.src}" alt=""><figcaption><b>${it.title}</b>${it.note}</figcaption></figure>`).join("");
      film.insertBefore(s, cap);
      return s.querySelectorAll("figure").length;
    },
    shelfOn(i) { film.querySelectorAll(".shelf figure")[i]?.classList.add("on"); },
    end(html) {
      const e = document.createElement("div");
      e.className = "end";
      e.style.opacity = "0";
      e.innerHTML = html.replace("{mark}", markSvg);
      film.appendChild(e);
      void e.offsetWidth;
      e.style.opacity = "1";
    },
  };
}

// ── Recording: screencast → constant 30 fps → ffmpeg, with cuts ──────────────
class Take {
  constructor(page, name) {
    this.page = page;
    this.name = name;
    this.marks = [];
    this.cues = [];
    this.acc = 0; // seconds of film written
    this.frames = 0;
    this.last = null;
    this.lastT = 0;
    this.rolling = false;
    this.video = path.join(work, `${name}.video.mp4`);
    this.ff = spawn(ffmpeg, ["-y", "-loglevel", "error", "-f", "image2pipe", "-c:v", "mjpeg", "-framerate", String(FPS), "-i", "-",
      "-vf", `scale=${W}:${H}:flags=lanczos,format=yuv420p`, "-c:v", "libx264", "-preset", "slow", "-crf", "19", "-tune", "animation",
      "-profile:v", "high", "-level", "4.1", "-g", "60", "-r", String(FPS), this.video], { stdio: ["pipe", "inherit", "inherit"] });
    this.done = new Promise((res, rej) => this.ff.on("exit", (c) => (c === 0 ? res() : rej(new Error(`ffmpeg exited ${c}`)))));
  }
  async start() {
    this.cdp = await this.page.createCDPSession();
    this.cdp.on("Page.screencastFrame", (f) => {
      this.cdp.send("Page.screencastFrameAck", { sessionId: f.sessionId }).catch(() => {});
      this.frame(Buffer.from(f.data, "base64"), f.metadata.timestamp);
    });
    await this.cdp.send("Page.startScreencast", { format: "jpeg", quality: 94, maxWidth: W, maxHeight: H, everyNthFrame: 1 });
    await sleep(400);
  }
  emitUntil(t) {
    this.acc += t - this.lastT;
    this.lastT = t;
    const want = Math.round(this.acc * FPS);
    while (this.frames < want && this.last) {
      this.ff.stdin.write(this.last);
      this.frames++;
    }
  }
  frame(buf, t) {
    if (this.rolling) this.emitUntil(t);
    this.last = buf;
  }
  /** Film time now, in seconds. */
  now() { return this.rolling ? this.acc + (Date.now() / 1000 - this.lastT) : this.acc; }
  roll() { this.lastT = Date.now() / 1000; this.rolling = true; }
  cut() { if (this.rolling) this.emitUntil(Date.now() / 1000); this.rolling = false; }
  mark(type, data) { this.marks.push({ t: this.now(), type, data }); }
  async finish() {
    this.cut();
    await this.cdp.send("Page.stopScreencast").catch(() => {});
    this.ff.stdin.end();
    await this.done;
    return this.frames / FPS;
  }
}

/** Synthesizes a restrained score from the take's marks: a low bed, soft cut ticks, UI clicks and two chimes. */
function score(take, secs, file) {
  const n = Math.ceil((secs + 0.5) * RATE);
  const buf = new Float32Array(n);
  const add = (t0, dur, fn) => {
    const a = Math.max(0, Math.floor(t0 * RATE)), b = Math.min(n, Math.floor((t0 + dur) * RATE));
    for (let i = a; i < b; i++) buf[i] += fn((i - a) / RATE);
  };
  let seed = 7;
  const rnd = () => ((seed = (seed * 16807) % 2147483647) / 2147483647) * 2 - 1;
  // Bed: two quiet low partials with a slow swell, fading in and out with the film.
  const root = take.name === "trailer-chat" ? 73.42 : 65.41; // D2 or C2
  add(0, secs, (t) => {
    const env = Math.min(1, t / 2.5) * Math.min(1, (secs - t) / 2.2);
    const lfo = 0.75 + 0.25 * Math.sin(2 * Math.PI * 0.07 * t);
    return env * lfo * (0.034 * Math.sin(2 * Math.PI * root * t) + 0.018 * Math.sin(2 * Math.PI * root * 1.5 * t + 0.6) + 0.008 * Math.sin(2 * Math.PI * root * 3.01 * t));
  });
  const tone = (t, f, amp, decay, dur = 1.6) => add(t, dur, (x) => amp * Math.exp(-x / decay) * Math.min(1, x * 400) * Math.sin(2 * Math.PI * f * x));
  for (const m of take.marks) {
    if (m.type === "cut") { // a felt, filtered tick
      let lp = 0;
      add(m.t, 0.09, (x) => { lp += 0.18 * (rnd() - lp); return 0.16 * Math.exp(-x / 0.018) * lp + 0.05 * Math.exp(-x / 0.03) * Math.sin(2 * Math.PI * 110 * x); });
    } else if (m.type === "click") {
      tone(m.t, 1760, 0.05, 0.009, 0.06);
      tone(m.t, 880, 0.03, 0.02, 0.08);
    } else if (m.type === "key") {
      let lp = 0;
      add(m.t, 0.03, (x) => { lp += 0.5 * (rnd() - lp); return 0.035 * Math.exp(-x / 0.006) * lp; });
    } else if (m.type === "ok") { // a fifth, soft
      tone(m.t, 659.25, 0.06, 0.45); tone(m.t + 0.07, 987.77, 0.04, 0.5);
    } else if (m.type === "deny") { // a low muted knock
      tone(m.t, 98, 0.12, 0.12, 0.5); tone(m.t, 196, 0.03, 0.06, 0.3);
    } else if (m.type === "whoosh") { // camera travel: filtered noise swell
      const d = m.data ?? 0.9;
      let lp = 0;
      add(m.t, d, (x) => { lp += 0.04 * (rnd() - lp); return 0.22 * Math.sin(Math.PI * x / d) ** 2 * lp; });
    } else if (m.type === "end") { // resolving chord
      for (const [f, a, dl] of [[root * 4, 0.05, 0], [root * 6, 0.035, 0.05], [root * 8, 0.03, 0.1], [root * 10, 0.018, 0.16]]) tone(m.t + dl, f, a, 1.6, 4.5);
    }
  }
  const pcm = Buffer.alloc(44 + n * 2);
  pcm.write("RIFF", 0); pcm.writeUInt32LE(36 + n * 2, 4); pcm.write("WAVEfmt ", 8);
  pcm.writeUInt32LE(16, 16); pcm.writeUInt16LE(1, 20); pcm.writeUInt16LE(1, 22); pcm.writeUInt32LE(RATE, 24);
  pcm.writeUInt32LE(RATE * 2, 28); pcm.writeUInt16LE(2, 32); pcm.writeUInt16LE(16, 34); pcm.write("data", 36); pcm.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) pcm.writeInt16LE(Math.round(Math.tanh(buf[i] * 1.4) * 0.72 * 32767), 44 + i * 2);
  writeFileSync(file, pcm);
}

const vttTime = (s) => {
  const ms = Math.max(0, Math.round(s * 1000));
  const h = Math.floor(ms / 3600000), m = Math.floor(ms / 60000) % 60, sec = Math.floor(ms / 1000) % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}.${String(ms % 1000).padStart(3, "0")}`;
};

// ── Directing helpers ────────────────────────────────────────────────────────
async function open(name) {
  const page = await browser.newPage();
  // Lets the WebGL web render at 2x so it stays sharp when a shot scales it up.
  await page.evaluateOnNewDocument(() => Object.defineProperty(window, "devicePixelRatio", { get: () => 2 }));
  await page.goto("http://localhost:4399/", { waitUntil: "networkidle0" });
  await page.waitForSelector(".web-canvas");
  await page.evaluate(installFilm, APP_W, APP_H, markSvg);
  await sleep(1500);
  await page.evaluate(() => [...document.querySelectorAll("button")].find((b) => b.textContent === "Skip")?.click());
  await page.evaluate(() => document.fonts.ready);
  await sleep(1500);
  const take = new Take(page, name);
  await take.start();
  return take;
}

const cam = (take, opts) => take.page.evaluate((o) => window.__film.cam(o), opts);
const say = (take, main, sub = "", desc = "", where = "left") => {
  take.cues.push({ t: take.now(), main, sub, desc });
  return take.page.evaluate((a, b, c) => window.__film.say(a, b, c), main, sub, where);
};
const hush = (take) => take.page.evaluate(() => window.__film.hush());
/** App-coordinate rect of the first element matching a selector (optionally by text). */
const rect = (take, sel, text) => take.page.evaluate((s, t) => {
  const el = [...document.querySelectorAll(s)].find((e) => !t || e.textContent?.trim().startsWith(t));
  return el ? window.__film.appRect(el) : null;
}, sel, text);
const union = (...rs) => {
  const x = Math.min(...rs.map((r) => r[0])), y = Math.min(...rs.map((r) => r[1]));
  return [x, y, Math.max(...rs.map((r) => r[0] + r[2])) - x, Math.max(...rs.map((r) => r[1] + r[3])) - y];
};
const grow = ([x, y, w, h], px, py = px) => [x - px, y - py, w + px * 2, h + py * 2];
/** A 16:9 region of `w` app px centred on a rect. */
const around = (r, w, dx = 0, dy = 0) => { const h = (w * 9) / 16; return [r[0] + r[2] / 2 - w / 2 + dx, r[1] + r[3] / 2 - h / 2 + dy, w, h]; };

/** Real click at an element's on-screen centre, with a brief ring so the viewer sees where. */
async function click(take, sel, text, { ring = true, sound = true } = {}) {
  const p = await take.page.evaluate((s, t) => {
    const el = [...document.querySelectorAll(s)].find((e) => !t || e.textContent?.trim().startsWith(t));
    if (!el) return null;
    const r = el.getBoundingClientRect();
    const x = r.left + r.width / 2, y = r.top + r.height / 2;
    const hit = document.elementFromPoint(x, y);
    if (hit && el.contains(hit)) return [x, y];
    el.click(); // outside the shot: press it without moving the pointer
    return "dom";
  }, sel, text);
  if (!p) throw new Error(`Nothing to click: ${sel} ${text ?? ""}`);
  if (sound) take.mark("click");
  if (p === "dom") return;
  await take.page.mouse.move(p[0], p[1], { steps: 4 });
  if (ring) await take.page.evaluate((x, y) => window.__film.ring(x, y), p[0], p[1]);
  await take.page.mouse.click(p[0], p[1]);
  await take.page.mouse.move(4, 4, { steps: 2 });
}
async function type(take, text, delay = 62) {
  for (const ch of text) {
    take.mark("key");
    await take.page.keyboard.type(ch);
    await sleep(delay + (ch === " " ? 40 : 0) + Math.round(Math.sin(take.marks.length * 1.7) * 14));
  }
}
/** Cut: stop the film, rearrange the shot off-camera, then roll again. */
async function cutTo(take, setup, { settle = 450, tick = true } = {}) {
  take.cut();
  await setup();
  await sleep(settle);
  take.roll();
  if (tick) take.mark("cut");
}

async function wrap(take, poster) {
  const secs = await take.finish();
  await take.page.close();
  const wav = path.join(work, `${take.name}.wav`);
  score(take, secs, wav);
  const mp4 = path.join(out, `${take.name}.mp4`);
  execFileSync(ffmpeg, ["-y", "-loglevel", "error", "-i", take.video, "-i", wav, "-map", "0:v", "-map", "1:a", "-c:v", "copy",
    "-c:a", "aac", "-b:a", "96k", "-ac", "1", "-shortest", "-movflags", "+faststart", mp4]);
  execFileSync(ffmpeg, ["-y", "-loglevel", "error", "-ss", poster.toFixed(2), "-i", mp4, "-frames:v", "1", "-q:v", "2", path.join(out, `${take.name}.jpg`)]);

  // WebVTT: captions as shown, plus descriptions of the action between them.
  const cues = take.cues.slice().sort((a, b) => a.t - b.t);
  const lines = ["WEBVTT", ""];
  cues.forEach((c, i) => {
    const end = Math.min(secs, (cues[i + 1]?.t ?? secs) - 0.05);
    if (end - c.t < 0.3) return;
    lines.push(`${vttTime(c.t)} --> ${vttTime(end)}`);
    lines.push([c.main, c.sub, c.desc && `[${c.desc}]`].filter(Boolean).join("\n"));
    lines.push("");
  });
  writeFileSync(path.join(out, `${take.name}.vtt`), lines.join("\n"));
  console.log(`\n${take.name}: ${secs.toFixed(2)}s, poster at ${poster.toFixed(2)}s`);
  for (const c of cues) console.log(`  ${c.t.toFixed(2).padStart(6)}  ${c.main}${c.sub ? ` / ${c.sub}` : ""}`);
  return secs;
}

// ── Film one: Follow the thread ──────────────────────────────────────────────
async function explore() {
  const take = await open("trailer-explore");
  const { page } = take;
  const canvasR = await rect(take, ".web-canvas");
  const webR = around(canvasR, canvasR[2] - 24);
  const toScreen = (x, y) => page.evaluate((x, y) => { const m = new DOMMatrixReadOnly(getComputedStyle(document.getElementById("root")).transform); return [m.a * x + m.e, m.d * y + m.f]; }, x, y);
  const sourceShot = async (desc) => {
    // Open the full source, then frame the whole card.
    await page.evaluate(() => [...document.querySelectorAll(".inspector .source button")].find((b) => b.textContent === "Show full source")?.click());
    await sleep(300);
    const src = await rect(take, ".inspector .source");
    await cam(take, { r: grow(src, 14, 14), box: [820, 90, 980, 900] });
    await sleep(400);
    return shoot(take, ".inspector .source");
  };

  // 1. The whole web, turning slowly.
  await cutTo(take, async () => {
    await page.keyboard.press("Escape");
    await sleep(300);
    await page.evaluate(() => window.__recallos.scene.fit());
    await sleep(1000);
    await cam(take, { r: webR });
    const c = await toScreen(canvasR[0] + canvasR[2] / 2, canvasR[1] + canvasR[3] / 2);
    await page.mouse.move(c[0], c[1]);
    for (let i = 0; i < 4; i++) { await page.mouse.wheel({ deltaY: -70 }); await sleep(60); }
    await sleep(900);
  }, { tick: false });
  await say(take, "Everything you keep, in one web.", "School, projects and home, gathered from ten apps.",
    "A slowly turning 3D web of glowing nodes in three colour clusters labelled School, Personal and Projects.");
  const c = await toScreen(canvasR[0] + canvasR[2] * 0.62, canvasR[1] + canvasR[3] * 0.85);
  await page.mouse.move(c[0], c[1]);
  await page.mouse.down();
  await page.mouse.move(c[0] - 300, c[1] + 10, { steps: 170 });
  await page.mouse.up();
  await page.mouse.move(4, 4);
  await sleep(1300);

  // 2. Find one assignment by name.
  await cutTo(take, async () => {
    await hush(take);
    await page.keyboard.down("Meta"); await page.keyboard.press("k"); await page.keyboard.up("Meta");
    await page.waitForSelector(".palette input");
    await sleep(700);
    const pr = await rect(take, ".palette");
    await cam(take, { r: [pr[0] - 30, pr[1] - 24, pr[2] + 60, 300], box: [120, 50, 1680, 740] });
  });
  await say(take, "Find anything by name.", "Press Command-K and start typing.",
    "The search box opens. Typing “depth study” lists an assignment, an email and a data file.");
  await sleep(500);
  await type(take, "depth study", 95);
  await page.waitForFunction(() => [...document.querySelectorAll(".palette [role=option]")].some((o) => o.textContent.includes("projectile motion")));
  await sleep(1300);
  take.mark("click");
  await page.keyboard.press("Enter");
  await sleep(200);
  await cam(take, { r: webR, ms: 800 });
  take.mark("whoosh", 1);
  await sleep(1500);

  // 3. The assignment itself.
  await cutTo(take, async () => {
    const t = await rect(take, ".inspector .node-title");
    const props = await rect(take, ".inspector .props");
    await cam(take, { r: grow(union(t, props), 18, 18), box: [860, 110, 960, 800] });
  });
  await say(take, "One assignment.", "Due in nine days, worth 30 percent.",
    "Details for Depth study: projectile motion. Due Friday, December 11. Status in progress. Weighting 30%.");
  await page.evaluate(() => window.__film.drift(1.04, 3200));
  await sleep(3000);

  // 4. What it links to, then follow the email.
  await cutTo(take, async () => {
    const links = await rect(take, ".inspector .link-list");
    await cam(take, { r: grow(links, 16, 14), box: [860, 220, 960, 580] });
  });
  await say(take, "Linked to everything around it.", "The teacher's email, the notes, the data file.",
    "Its links: Physics, Kinematics and projectile notes, the email Depth study groups confirmed, and Depth study data.csv.");
  await sleep(2400);
  await click(take, ".inspector .link-list button", "Depth study groups confirmed");
  await sleep(160);
  await cutTo(take, () => cam(take, { r: webR }), { settle: 120 });
  take.mark("whoosh", 0.9);
  await say(take, "Follow a link.", "The web flies to the email from Ms Okafor.",
    "The camera flies through the web to the email node.");
  await sleep(1900);
  let emailShot;
  await cutTo(take, async () => { emailShot = await sourceShot(); });
  await say(take, "Read where it came from.", "The original message: bring your raw CSV.",
    "The email's source card from Outlook: Ms R. Okafor says the data checkpoint is next Thursday in S3. Bring your raw CSV.");
  await sleep(3300);

  // 5. Back along the thread to the file it asked for.
  await cutTo(take, async () => {
    await hush(take);
    await cam(take, { r: webR });
  });
  await click(take, ".inspector .link-list button", "Depth study: projectile motion");
  take.mark("whoosh", 0.9);
  await sleep(1250);
  await click(take, ".inspector .link-list button", "Depth study data.csv");
  take.mark("whoosh", 0.9);
  await say(take, "Then to the file it asked for.", "The CSV on your Mac, 42 trials.",
    "The web hops back to the assignment, then on to the data file.");
  await sleep(1900);
  let fileShot;
  await cutTo(take, async () => { fileShot = await sourceShot(); });
  await say(take, "Every fact keeps its source.", "Even the raw rows it was read from.",
    "The file's source card from the Mac: its path and the raw rows angle, range and trial.");
  await sleep(3200);

  // The assignment's own source for the closing shelf, captured off-camera.
  take.cut();
  await click(take, ".inspector .link-list button", "Depth study: projectile motion", { ring: false, sound: false });
  await sleep(900);
  const taskShot = await sourceShot();

  // 6. The thread, side by side.
  await cutTo(take, async () => {
    await hush(take);
    await page.evaluate(() => window.__film.black(true));
    await page.evaluate((items) => window.__film.shelf(items), [
      { src: taskShot, title: "Organato", note: "set the assignment" },
      { src: emailShot, title: "Outlook", note: "set the checkpoint" },
      { src: fileShot, title: "Your Mac", note: "holds the data" },
    ]);
    await page.evaluate(() => window.__film.shelfOn(0));
  });
  for (let i = 1; i < 3; i++) { await page.evaluate((k) => window.__film.shelfOn(k), i); take.mark("click"); await sleep(480); }
  await say(take, "Three apps. One thread.", "",
    "The three source cards side by side: Organato set the assignment, Outlook set the checkpoint, your Mac holds the data.");
  const poster = take.now() + 1.2;
  await sleep(3200);

  // 7. End.
  await cutTo(take, async () => {
    await hush(take);
    await page.evaluate(() => window.__film.end(`<div class="lockup">{mark}<span>RecallOS</span></div><h1>Follow anything back to its source.</h1><p>Sample workspace for a fictional student.</p>`));
  }, { settle: 700, tick: false });
  take.mark("end");
  take.cues.push({ t: take.now(), main: "RecallOS", sub: "Follow anything back to its source.", desc: "End card with the RecallOS mark. Sample workspace for a fictional student." });
  await sleep(3800);
  return wrap(take, poster);
}

// ── Film two: Nothing changes without you ────────────────────────────────────
async function chat() {
  const take = await open("trailer-chat");
  const { page } = take;
  const tab = (name) => page.evaluate((t) => [...document.querySelectorAll(".tabs button")].find((b) => b.textContent.trim().startsWith(t))?.click(), name);
  const logRow = (pred) => page.evaluate((src) => {
    const li = [...document.querySelectorAll(".log ol li")].find(new Function("li", `return ${src}`));
    return li ? window.__film.appRect(li) : null;
  }, pred);

  // 1. Who can see what.
  await cutTo(take, async () => {
    await tab("AI & Access");
    await page.waitForSelector("table.matrix tbody tr:nth-child(3)");
    await sleep(600);
    const t = await rect(take, "table.matrix");
    await cam(take, { r: grow([t[0], t[1], 590, t[3]], 12, 12), box: [700, 70, 1140, 940] });
    // Hold until the next scripted request is the one study-buddy isn't allowed to make.
    await page.waitForFunction(() => document.querySelector(".log ol li .mono")?.textContent === "mcp:recall_entity", { timeout: 40000 });
  }, { tick: false, settle: 300 });
  await say(take, "Each AI app sees only what you grant.", "School, Personal and Projects are switched on per app.",
    "The AI & Access grid: rows for claude, study-buddy, t3-code and others, with a switch per domain. study-buddy can read School only.");
  await page.evaluate(() => window.__film.drift(1.035, 3600));
  await sleep(3400);

  // 2. A request beyond its grant, refused live.
  await cutTo(take, async () => {
    await hush(take);
    const top = await logRow("true");
    await cam(take, { r: [top[0], top[1] - 6, top[2], top[3] * 3.1], box: [760, 150, 1040, 600] });
  });
  await say(take, "Every request is logged as it happens.", "Which app, which tool, which domain.",
    "The live access log: requests from t3-code, breezer and claude, each with its domain and what was returned.");
  await page.waitForFunction(() => document.querySelector(".log ol li")?.classList.contains("denied"), { timeout: 15000 });
  take.mark("deny");
  const poster = take.now() + 1.6;
  await say(take, "Ask for more, and the hub refuses.", "study-buddy tried to read Personal. Blocked and logged.",
    "A new row lands in the live access log in red: study-buddy, status 403, Personal, blocked: no grant for this domain.");
  await sleep(3400);

  // 3. Claude asks to change something.
  await cutTo(take, async () => {
    await hush(take);
    await click(take, ".log header .btn", "Pause", { ring: false, sound: false });
    await sleep(300);
    const r = await logRow(`li.textContent.includes("recall_write_fact")`);
    await cam(take, { r: grow(r, 10, 14), box: [760, 300, 1040, 330] });
  });
  await say(take, "When Claude wants to edit, it asks.", "Its change is held as a proposal, not written.",
    "A log row: claude called recall_write_fact, status 202. Proposed a change to 1 node, waiting for review.");
  await sleep(3200);

  // 4. Review the proposal.
  await cutTo(take, async () => {
    await hush(take);
    await tab("Chat");
    await page.waitForSelector(".proposal .btn.primary");
    await sleep(500);
    const r = await rect(take, ".chat-side .dock-section");
    await cam(take, { r: grow(r, 12, 12), box: [820, 170, 980, 560] });
  });
  await say(take, "You see exactly what would change.", "Cold War source analysis: not started becomes researching.",
    "The review queue: claude proposes changing the working status of Cold War source analysis from not_started to researching.");
  await sleep(2900);
  await click(take, ".proposal .btn.primary", "Apply");
  take.mark("ok");
  await sleep(500);
  await say(take, "Then you apply it.", "Or reject it. Either way, it was your call.",
    "Apply is pressed. The queue empties: nothing pending.");
  await sleep(2400);

  // 5. Your own edit, in plain words.
  await cutTo(take, async () => {
    await hush(take);
    const r = await rect(take, ".composer-inner");
    await cam(take, { r: [r[0] - 10, r[1] - 10, 560, r[3] + 20], box: [120, 300, 1680, 420] });
    await page.focus(".composer textarea");
  });
  await say(take, "Ask for an edit in plain words.", "",
    "The chat box. Typed: set status of Depth study: projectile motion to drafting.");
  await sleep(400);
  await type(take, "set status of Depth study: projectile motion to drafting", 48);
  await sleep(500);
  take.mark("click");
  await page.keyboard.press("Enter");
  await sleep(300);

  // 6. Preview, apply, undo.
  take.cut();
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Preview", { timeout: 20000 });
  await page.evaluate(() => document.querySelector(".chat-scroll")?.scrollTo({ top: 99999 }));
  await sleep(500);
  const card = await rect(take, ".diff-card");
  const cardShot = { r: grow(card, 14, 14), box: [120, 150, 1680, 600] };
  await cutTo(take, async () => { await hush(take); await cam(take, cardShot); });
  await say(take, "Preview it before anything is written.", "Nothing has changed yet.",
    "A graph edit card marked Preview for Depth study: projectile motion. Sync lock goes from Unlocked to Locked and status is set to drafting.");
  await sleep(3000);
  await click(take, ".diff-card .btn.primary", "Apply edit");
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Applied", { timeout: 8000 });
  take.mark("ok");
  await cam(take, { r: grow(await rect(take, ".diff-card"), 14, 14), box: cardShot.box, ms: 400 });
  await say(take, "Apply it as one batch.", "",
    "The card turns Applied: applied as one batch. Undo restores the exact previous state.");
  await sleep(2300);
  await click(take, ".diff-card footer .btn", "Undo");
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Undone", { timeout: 8000 });
  take.mark("ok");
  await cam(take, { r: grow(await rect(take, ".diff-card"), 14, 14), box: cardShot.box, ms: 400 });
  await say(take, "Or take it back, exactly.", "",
    "Undo is pressed. The card reads Undone: the graph is back to how it was.");
  await sleep(2800);

  // 7. End.
  await cutTo(take, async () => {
    await hush(take);
    await page.evaluate(() => window.__film.end(`<div class="lockup">{mark}<span>RecallOS</span></div><h1>Nothing changes without you.</h1><p>Sample workspace for a fictional student.</p>`));
  }, { settle: 700, tick: false });
  take.mark("end");
  take.cues.push({ t: take.now(), main: "RecallOS", sub: "Nothing changes without you.", desc: "End card with the RecallOS mark. Sample workspace for a fictional student." });
  await sleep(3800);
  return wrap(take, poster);
}

/** Captures one element as it currently looks, as a PNG data URL for the closing shelf. */
async function shoot(take, sel) {
  const el = await take.page.$(sel);
  const b = await el.boundingBox();
  const png = await take.page.screenshot({ clip: { x: b.x, y: b.y, width: b.width, height: b.height }, encoding: "base64" });
  return `data:image/png;base64,${png}`;
}

try {
  mkdirSync(work, { recursive: true });
  const only = process.env.ONLY;
  if (!only || only === "trailer-explore") await explore();
  if (!only || only === "trailer-chat") await chat();
} catch (e) {
  if (process.env.DEBUG_SHOT) for (const p of await browser.pages()) await p.screenshot({ path: process.env.DEBUG_SHOT }).catch(() => {});
  throw e;
} finally {
  await browser.close();
  server.close();
  rmSync(work, { recursive: true, force: true });
}
