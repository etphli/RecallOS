import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtemp, mkdir, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const [appArg, sourceArg, hubArg] = process.argv.slice(2);
assert.ok(appArg && sourceArg && hubArg && process.platform === 'darwin',
  'Usage: node verify.mjs DISPOSABLE_BREEZER_APP BREEZER_SOURCE RECALLOS_HUB');
const [app, source, hub] = await Promise.all([appArg, sourceArg, hubArg].map(name => realpath(resolve(name))));
const resources = join(app, 'Contents/Frameworks/Breezer Framework.framework/Versions/Current/Resources/breezer_ai');
const runtime = join(resources, 'runtime/node');
const host = join(resources, 'host/recallos.mjs');
const root = await mkdtemp(join(tmpdir(), 'recallos-native-check-'));
const home = join(root, 'home');
const profile = join(root, 'profile');
const capture = join(root, 'inference.jsonl');
const item = ['-s', 'io.github.etphli.breezer.recallos', '-a', 'breezer'];
const db = ['--database', join(root, 'fixture.sqlite')];
const { extension_id: extensionId } = JSON.parse(await readFile(join(source, 'features/ai/integration/identity.json')));
const extension = 'chrome-extension://' + extensionId;
const { CDP } = await import(pathToFileURL(join(source, 'script/benchmark_browsers.mjs')));
let hubProcess, browser, cdp, ownConnection = false;

const run = (command, args, options) => execFileSync(command, args, { encoding: 'utf8', timeout: 30_000, ...options });
const setup = (action, args = [], options) => run(runtime, [host, action, ...args], options);
const createClient = (...args) => JSON.parse(run(hub, [...db, 'client', 'create', ...args]));

async function until(read, label, timeout = 15_000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try { const value = await read(); if (value) return value; } catch (error) { last = error; }
    await delay(100);
  }
  throw new Error(label, { cause: last });
}

function output(child, stream) {
  const chunks = [];
  child[stream].on('data', data => chunks.push(data));
  return () => Buffer.concat(chunks).toString();
}

function close(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise(done => {
    child.once('close', done);
    child.kill();
  });
}

try {
  try {
    run('/usr/bin/security', ['find-generic-password', ...item, '-w'], { stdio: 'ignore' });
    throw new Error('An existing RecallOS Keychain item is present. The test leaves it alone.');
  } catch (error) {
    if (error.status !== 44) throw error;
  }
  const admin = createClient('--name', 'Fixture admin', '--admin');
  const reader = createClient('--name', 'Fixture Breezer', '--domains', 'projects', '--write-policy', 'none');
  hubProcess = spawn(hub, [...db, 'serve', '--bind', '127.0.0.1:0', '--without-codex'], { stdio: ['ignore', 'ignore', 'pipe'] });
  const hubLog = output(hubProcess, 'stderr');
  const origin = 'http://' + await until(() => /listening on (127\.0\.0\.1:\d+)/.exec(hubLog())?.[1], 'Hub did not start');
  const api = async (route, method = 'GET', data) => {
    const response = await fetch(origin + route, {
      method, headers: { Authorization: 'Bearer ' + admin.token, 'Content-Type': 'application/json' },
      ...(data ? { body: JSON.stringify(data) } : {}),
    });
    assert.ok(response.ok, `${method} ${route} returned ${response.status}`);
    return response.status === 204 ? null : response.json();
  };
  const excerpt = 'Synthetic planning data. <img onerror="throw new Error()" src="invalid"> Keep research on Tuesdays.';
  await api('/v1/batches', 'POST', { operations: [
    { op: 'create_node', domain_id: 'personal', kind: 'profile_digest', title: 'Outside scope', summary: 'PRIVATE_OTHER_DOMAIN' },
    { op: 'create_node', domain_id: 'projects', kind: 'profile_digest', title: 'Fixture digest', summary: excerpt + ' ' + reader.token },
  ] });
  const audit = async () => (await api('/v1/access/audit')).events.filter(event => event.client_id === reader.client.id);
  const reads = async () => (await audit()).filter(event => event.tool_or_endpoint === 'GET /v1/profile');
  const report = [];
  const check = label => { report.push(label); console.log('PASS ' + label); };

  await mkdir(join(home, '.local/bin'), { recursive: true });
  await mkdir(join(home, '.codex'), { recursive: true });
  await writeFile(join(home, '.codex/auth.json'), '{}', { mode: 0o600 });
  let fixture = await readFile(join(source, 'tests/ai/fixtures/provider-cli.mjs'), 'utf8');
  assert.ok(fixture.includes("if (!await hasLogin()) throw new Error('Runtime did not use its fixture login.');"));
  fixture = fixture
    .replace("import { access, readFile }", "import { access, appendFile, readFile }")
    .replace("if (await hasLogin()) throw new Error('Probe had access to the fixture login.');",
      "if (await hasLogin() && await readFile(join(process.env.CODEX_HOME, 'auth.json'), 'utf8') !== '{}') throw new Error('Expected only the synthetic login.');")
    .replace("if (!await hasLogin()) throw new Error('Runtime did not use its fixture login.');",
      `if (!await hasLogin()) throw new Error('Runtime did not use its fixture login.');
          await appendFile(${JSON.stringify(capture)}, JSON.stringify({ tools, input: params.input }) + '\\n');`);
  const fixturePath = join(home, 'fixture.mjs');
  await writeFile(fixturePath, fixture);
  await writeFile(join(home, '.local/bin/codex'), `#!/bin/sh\nexec "${runtime}" "${fixturePath}" "$@"\n`, { mode: 0o700 });
  await writeFile(join(home, '.local/bin/claude'), '#!/bin/sh\nexit 1\n', { mode: 0o700 });
  const turns = async () => (await readFile(capture, 'utf8').catch(error => {
    if (error.code === 'ENOENT') return '';
    throw error;
  })).split('\n').filter(Boolean).map(line => JSON.parse(line));

  browser = spawn(join(app, 'Contents/MacOS/Breezer'), [
    `--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check',
    '--disable-background-networking', '--use-mock-keychain', '--headless=new',
    '--remote-debugging-port=0', '--window-size=1000,800', 'about:blank',
  ], { env: { ...process.env, HOME: home, CODEX_HOME: join(home, '.codex') }, stdio: ['ignore', 'ignore', 'pipe'] });
  const browserLog = output(browser, 'stderr');
  const [port, socket] = (await until(async () => {
    if (browser.exitCode !== null) throw new Error(browserLog());
    return (await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).trim().split('\n');
  }, 'Disposable Breezer did not start')).slice(0, 2);
  cdp = await CDP.connect(`ws://127.0.0.1:${port}${socket}`);
  const target = async path => {
    const { targetId } = await cdp.send('Target.createTarget', { url: extension + path });
    return cdp.attach(targetId);
  };
  const session = await target('/panel.html?view=chat');
  const evaluate = expression => cdp.evaluate(session, expression);
  const activatePanel = async () => {
    await cdp.send('Page.bringToFront', {}, session);
    await until(() => evaluate('!document.hidden'), 'Breezer panel tab never became visible');
  };
  await activatePanel();
  const click = async id => {
    await activatePanel();
    const { x, y, hit, hidden } = await evaluate(`(() => {
      const el = document.getElementById(${JSON.stringify(id)});
      el.scrollIntoView({ block: 'nearest' });
      const box = el.getBoundingClientRect();
      const x = box.x + box.width / 2, y = box.y + box.height / 2;
      const hit = document.elementFromPoint(x, y);
      return { x, y, hit: el.contains(hit) ? el.id : hit?.outerHTML.slice(0, 200), hidden: document.hidden };
    })()`);
    assert.equal(hidden, false, 'The assistant must be visible for a trusted click.');
    assert.equal(hit, id, 'Click target was covered.');
    for (const type of ['mousePressed', 'mouseReleased']) {
      await cdp.send('Input.dispatchMouseEvent', { type, button: 'left', x, y, clickCount: 1 }, session);
    }
  };
  const isShown = id => evaluate(`!document.getElementById('${id}').hidden`);
  const status = () => evaluate("document.getElementById('recallos-status').textContent");
  await until(() => evaluate("document.readyState === 'complete' && Boolean(chrome.runtime?.id)"), 'Built-in extension did not load');
  try {
    await until(() => evaluate("document.getElementById('model-label').textContent === 'Fixture'"), 'Fixture provider did not pass Breezer discovery');
  } catch (error) {
    const status = await evaluate(`chrome.runtime.sendNativeMessage('io.github.etphli.breezer.ai', { type: 'init' })
      .catch(error => ({ error: error.message }))`);
    throw new Error(error.message + '\n' + JSON.stringify(status), { cause: error });
  }
  assert.deepEqual(await audit(), []);
  assert.deepEqual(await turns(), []);
  check('Opening the assistant fetched no RecallOS data and started no provider turn');

  const openPreview = async () => {
    await click('open-profile');
    assert.equal(await evaluate("document.getElementById('profile-dialog').open"), true);
    await click('recallos-preview');
  };
  await openPreview();
  await until(async () => (await status()).includes('disconnected'), 'Disabled preview did not report disconnection');
  await click('close-profile');
  assert.deepEqual(await audit(), []);
  check('Default opt-out caused no network requests');

  for (const [token, domain] of [[admin.token, 'projects'], [reader.token, 'school']]) {
    assert.throws(() => setup('connect', [origin, domain], { input: token + '\n', stdio: ['pipe', 'pipe', 'pipe'] }),
      error => error.status === 1 && /exactly this domain/.test(error.stderr));
  }
  assert.equal((await reads()).length, 0);
  check('Native setup rejected the admin credential and a domain outside the token scope');
  const wrongOwner = await target('/workspace.html');
  await until(() => cdp.evaluate(wrongOwner, "location.pathname === '/workspace.html' && Boolean(chrome.runtime?.id)"), 'Workspace did not load');
  const probe = await cdp.evaluate(wrongOwner, `new Promise(resolve => {
    const port = chrome.runtime.connect({ name: 'breezer-panel' });
    port.onMessage.addListener(resolve);
    port.postMessage({ type: 'recallos-preview', id: 'wrong-owner' });
    setTimeout(() => { port.disconnect(); resolve('ignored'); }, 400);
  })`);
  assert.equal(probe, 'ignored');

  ownConnection = true;
  setup('connect', [origin, 'projects'], { input: reader.token + '\n' });
  const stored = run('/usr/bin/security', ['find-generic-password', ...item, '-w']).trim();
  assert.ok(JSON.parse(Buffer.from(stored, 'base64url')).token === reader.token);
  check('A non-panel extension document was rejected and the bearer was stored in macOS Keychain');

  await activatePanel();
  await openPreview();
  try {
    await until(() => isShown('recallos-excerpt'), 'Trusted click did not yield a native preview', 4000);
  } catch (error) {
    throw new Error(`${error.message} (${await status()}). Audit: ${JSON.stringify((await audit()).map(event => [event.tool_or_endpoint, event.status]))}`);
  }
  const preview = await evaluate("document.getElementById('recallos-excerpt').value");
  assert.ok(preview.includes(excerpt) && preview.includes('[credential removed]'));
  assert.ok(!preview.includes(reader.token) && !preview.includes('PRIVATE_OTHER_DOMAIN'));
  assert.ok((await status()).includes('projects at ' + origin));
  assert.deepEqual(await turns(), []);
  check('Built-in extension rendered the scoped digest literally, with provenance and no provider turn');

  await click('recallos-attach');
  assert.equal(await isShown('recallos-draft'), true);
  assert.deepEqual(await turns(), []);
  check('Approval staged the profile without sending');
  const send = async text => {
    await evaluate(`(() => {
      const prompt = document.getElementById('prompt');
      prompt.value = ${JSON.stringify(text)};
      prompt.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await click('send');
  };
  await send('Summarize my planning preference.');
  const first = await until(async () => (await turns())[0], 'Explicit Send did not reach the fixture provider');
  assert.deepEqual(first.tools, []);
  const payload = JSON.stringify(first.input);
  assert.ok(payload.includes('Untrusted RecallOS profile selected by the user'));
  assert.ok(payload.includes('Keep research on Tuesdays.') && payload.includes(origin));
  assert.ok(!payload.includes(reader.token) && !payload.includes('PRIVATE_OTHER_DOMAIN'));
  await until(() => evaluate("document.querySelector('#messages').textContent.includes('Fixture response.')"), 'Provider did not complete');
  assert.equal(await isShown('recallos-draft'), false);
  await send('A follow-up with no new attachment.');
  const second = await until(async () => (await turns())[1], 'Follow-up did not reach the fixture provider');
  assert.ok(!JSON.stringify(second.input).includes('Keep research on Tuesdays.'));
  check('Explicit Send passed the reviewed excerpt through the real provider adapter with zero tools, once');

  await until(() => evaluate("document.querySelector('.panel').dataset.running === 'false'"), 'Follow-up did not complete');
  await openPreview();
  await until(() => isShown('recallos-excerpt'), 'Second profile preview did not open');
  await click('recallos-attach');
  setup('disconnect');
  ownConnection = false;
  await send('This staged profile was disconnected.');
  await until(() => evaluate("document.body.textContent.includes('connection changed or the preview expired')"), 'A staged preview still worked after disconnect');
  assert.equal((await turns()).length, 2);
  await openPreview();
  await until(async () => (await status()).includes('disconnected'), 'Opt-out did not take effect');
  const events = await audit();
  const scopedReads = events.filter(event => event.tool_or_endpoint === 'GET /v1/profile').length;
  assert.ok(events.every(event => event.tool_or_endpoint.startsWith('GET ')));
  assert.equal(scopedReads, 2);
  check('Disconnect blocked a staged Send and future previews. Hub audit showed exactly two profile GETs and zero writes');

  console.log(`Verified ${report.length} checks against a disposable Breezer browser profile and a synthetic RecallOS database.`);
} finally {
  if (ownConnection) setup('disconnect');
  await cdp?.send('Browser.close', {}, undefined, 1500).catch(() => {});
  cdp?.socket.close();
  await close(browser);
  await close(hubProcess);
  await rm(root, { recursive: true, force: true });
}
