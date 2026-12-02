// Launched only on the disposable Windows CI runner after the MSI installs and starts RecallOS.
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import puppeteer from "puppeteer-core";

const browserURL = "http://127.0.0.1:19422";
let browser;
for (let i = 0; i < 80; i++) {
  try {
    browser = await puppeteer.connect({ browserURL, defaultViewport: null });
    break;
  } catch {
    await delay(250);
  }
}
assert.ok(browser, "Installed WebView2 did not start");
try {
  const target = await browser.waitForTarget(t => /^(http|https):\/\/tauri\.localhost\//.test(t.url()));
  const page = await target.page();
  assert.ok(page, "Missing packaged app page");
  await page.waitForSelector("nav[aria-label=Views] button");
  const nativeState = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("connection_info"));
  assert.equal(nativeState.status, "disconnected");
  await page.click("nav[aria-label=Views] button:nth-child(2)");
  await page.waitForSelector(".doc h1");
  await page.click("nav[aria-label=Views] button:nth-child(3)");
  await page.waitForSelector(".composer textarea");
  await page.type(".composer textarea", "merge Mod 6 Prac Report into Module 6 practical report");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Preview");
  await page.click(".diff-card .btn.primary");
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Applied");
  await page.click(".diff-card footer .btn");
  await page.waitForFunction(() => document.querySelector(".diff-card .state-pill")?.textContent === "Undone");
  console.log("MSI-installed app verified: native IPC, document navigation, streaming preview, apply and undo in the sample workspace.");
} finally {
  await browser.disconnect();
}
