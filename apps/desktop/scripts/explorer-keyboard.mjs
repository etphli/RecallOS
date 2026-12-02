import assert from "node:assert/strict";

const explorer = ".explorer";
const filter = `${explorer} .rail-filter`;
const school = `${explorer} .tree-domain:first-child .tree-hit`;
const eye = `${explorer} .tree-domain:first-child .eye`;
const personal = `${explorer} .tree-domain:nth-child(2) .tree-hit`;
const assignment = `${explorer} .tree-domain:first-child [role="treeitem"]:first-child > .kind-row`;
const first = `${explorer} .leaf-row[title="Assessment task 2: proof by induction"]`;
const second = `${explorer} .leaf-row[title="Cold War source analysis"]`;
const browse = ".narrow-rail";
const details = ".narrow-dock";
const inspector = ".workspace > .dock.inspector";

async function focused(page, selector, message) {
  assert.equal(await page.evaluate((sel) => document.activeElement.matches(sel), selector), true, message ?? `Focus should match ${selector}`);
}

async function press(page, key, selector, message) {
  await page.keyboard.press(key);
  await focused(page, selector, message);
}

function attr(page, selector, name) {
  return page.$eval(selector, (element, attribute) => element.getAttribute(attribute), name);
}

async function openDemo(browser, url, viewport) {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  await page.setViewport(viewport);
  await page.goto(url);
  await page.waitForSelector(".status-demo", { visible: true });
  return page;
}

export async function checkExplorerKeyboard(browser, url, output) {
  const page = await openDemo(browser, url, { width: 1440, height: 900 });
  await page.waitForSelector(first, { visible: true });
  const initialSelection = await attr(page, `${explorer} .leaf-row[aria-selected="true"]`, "title");
  await page.focus(first);
  await press(page, "ArrowDown", second, "ArrowDown from the first node should focus the next node");
  assert.equal(await attr(page, `${explorer} .leaf-row[aria-selected="true"]`, "title"), initialSelection);
  await press(page, "ArrowUp", first);
  await press(page, "ArrowLeft", assignment);
  await press(page, "ArrowLeft", assignment);
  assert.equal(await attr(page, assignment, "aria-expanded"), "false");
  assert.equal(await page.$(first), null);
  await press(page, "ArrowRight", assignment);
  assert.equal(await attr(page, assignment, "aria-expanded"), "true");
  await press(page, "ArrowRight", first);
  await press(page, "ArrowRight", first);

  await press(page, "Home", school);
  await press(page, "ArrowUp", school);
  await press(page, "ArrowLeft", school);
  await press(page, "ArrowDown", personal);
  await press(page, "ArrowUp", school);
  await press(page, "ArrowRight", school);
  await press(page, "ArrowRight", assignment);
  const last = `${explorer} .tree-domain:last-child [role="group"] > [role="treeitem"]:last-child > .kind-row`;
  await press(page, "End", last);
  await press(page, "ArrowDown", last);
  await press(page, "Home", school);
  await press(page, "Tab", eye);
  await press(page, "Space", eye);
  assert.equal(await attr(page, eye, "aria-pressed"), "false");
  await press(page, "ArrowDown", eye);
  await press(page, "Enter", eye);
  assert.equal(await attr(page, eye, "aria-pressed"), "true");

  await page.focus(filter);
  await page.keyboard.type("cold war");
  await press(page, "Home", filter);
  assert.equal(await page.$eval(filter, (input) => input.selectionStart), 0);
  await press(page, "ArrowRight", filter);
  assert.equal(await page.$eval(filter, (input) => input.selectionStart), 1);
  await press(page, "Tab", school);
  await press(page, "End", second);
  assert.equal(await page.$(first), null);
  await press(page, "ArrowLeft", assignment);
  await press(page, "ArrowLeft", school);
  await press(page, "ArrowRight", assignment);
  await press(page, "ArrowRight", second);
  await press(page, "Enter", second);
  assert.equal(await attr(page, second, "aria-selected"), "true");
  await page.waitForSelector(`${inspector}[aria-label*="Cold War source analysis"]`);
  await page.screenshot({ path: output + "explorer-keyboard.png" });
  await page.click('.tabs button:nth-child(2)');
  await page.waitForSelector(".doc h1");
  assert.equal(await page.$eval(".doc h1", (title) => title.textContent), "Cold War source analysis");
  await page.click('.tabs button:nth-child(3)');
  await page.waitForSelector(".composer textarea");
  await page.focus(second);
  await press(page, "Enter", second);
  await page.waitForSelector('.composer [aria-label="Remove Cold War source analysis"]');
  await page.close();
  console.log("PASS desktop Explorer navigation, controls, filter, selection and Chat context");

  const phone = await openDemo(browser, url, { width: 390, height: 844, hasTouch: true });
  await phone.waitForSelector(browse, { visible: true });
  await phone.tap(browse);
  await phone.waitForSelector('.workspace[data-sheet="rail"]');
  await focused(phone, explorer);
  await press(phone, "Tab", filter);
  await press(phone, "Tab", school);
  await press(phone, "ArrowRight", assignment);
  await press(phone, "ArrowRight", first);
  await press(phone, "ArrowDown", second);
  await press(phone, "Escape", browse);
  await phone.waitForSelector(explorer, { hidden: true });

  await phone.tap(browse);
  await focused(phone, explorer);
  await phone.focus(second);
  await press(phone, "Enter", inspector);
  await phone.waitForSelector(`${inspector}[aria-label*="Cold War source analysis"]`, { visible: true });
  await press(phone, "Escape", details);

  await phone.tap(browse);
  await phone.tap(second);
  await phone.waitForSelector(`${inspector}[aria-label*="Cold War source analysis"]`, { visible: true });
  await focused(phone, inspector);
  await press(phone, "Escape", details);
  console.log("PASS mobile Explorer keyboard and touch selection, sheet focus and focus restoration");
  await phone.close();
}
