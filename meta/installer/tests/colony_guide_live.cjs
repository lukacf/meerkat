// Opt-in packaged Forge check on Linux with GIO. Use a verified companion download.
// The first home saves a dummy value without sending a message. The second uses
// the operator's real Guide binding for one paid turn. Neither deploys a colony.
'use strict';
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const fs = require('node:fs');
const net = require('node:net');
const { isAbsolute, join, resolve } = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');
const { fileURLToPath, pathToFileURL } = require('node:url');
const { createRequire } = require('node:module');
const { chromium } = createRequire(resolve(__dirname, '../../console/package.json'))('playwright');

const idea = 'Have a researcher and editor prepare a daily briefing. Ask me who it is for before designing the team.';
const marker = 'no-provider-access-local-save-check';
let stage = 'arguments';
let interrupted = false;
const step = message => { stage = message; console.log(message); };

async function choosePort() {
  const server = net.createServer();
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  await new Promise(done => server.close(done));
  return port;
}

function desktop(home) {
  // Let GIO hand off the temporary file to this browser, never the user's.
  const data = join(home, 'data'), config = join(home, 'config');
  fs.mkdirSync(join(data, 'applications'), { recursive: true });
  fs.mkdirSync(config);
  fs.writeFileSync(join(config, 'mimeapps.list'), '[Default Applications]\ntext/html=GuideCheck.desktop;\n');
  fs.writeFileSync(join(data, 'applications/GuideCheck.desktop'),
    '[Desktop Entry]\nType=Application\nName=Guide check\nMimeType=text/html;\nExec=' + home + '/receive %u\n');
  fs.writeFileSync(join(home, 'receive'), '#!/bin/sh\nset -eu\nprintf %s "$1" > "$HOME/next"\nmv "$HOME/next" "$HOME/open"\n', { mode: 0o700 });
  return { HOME: home, XDG_CONFIG_HOME: config, XDG_DATA_HOME: data, PATH: process.env.PATH,
    LANG: 'C.UTF-8', USER: process.env.USER, ...(process.env.PYTHON_BIN && { PYTHON_BIN: process.env.PYTHON_BIN }) };
}

async function open(page, home, port, child) {
  const handoff = join(home, 'open');
  for (let i = 0; !fs.existsSync(handoff); i++) {
    assert.ok(!interrupted && i < 600 && child.exitCode === null && child.signalCode === null);
    await delay(100);
  }
  const location = fs.readFileSync(handoff, 'utf8');
  fs.unlinkSync(handoff);
  const file = location.startsWith('file:') ? fileURLToPath(location) : location;
  const info = fs.lstatSync(file);
  assert.ok(file.endsWith('.html') && info.isFile() && info.uid === process.getuid() && !(info.mode & 0o077));
  await page.goto(pathToFileURL(file).href);
  await page.waitForURL('http://127.0.0.1:' + port + '/**');
}

const button = (page, name) => page.getByRole('button', { name, exact: true });
async function quit(page) {
  await button(page, 'Quit Forge').click();
  await button(page, 'Confirm quit').click();
}

async function stop(child) {
  if (!child?.pid || child.exitCode !== null || child.signalCode) return;
  const closed = once(child, 'exit');
  child.kill('SIGTERM');
  if (!await Promise.race([closed, delay(15000, null, { ref: false })])) {
    child.kill('SIGKILL');
    await closed;
  }
}

async function exercise(browser, binary, host) {
  const home = fs.mkdtempSync('/tmp/forge-guide-');
  let context, child, reopen;
  try {
    const port = await choosePort();
    const env = desktop(home);
    const args = ['serve', '--colony', '--port', String(port), ...host];
    const start = () => spawn(binary, args, { env, cwd: home, stdio: 'ignore' });
    const posts = [];
    let ended;
    async function launch() {
      context = await browser.newContext();
      context.setDefaultTimeout(20000);
      context.on('request', request => {
        const path = new URL(request.url()).pathname;
        if (request.method() === 'GET' || path.startsWith('/api/colony/session')) return;
        posts.push({ path, draft: (request.postData() || '').includes(idea) });
      });
      child = start();
      ended = once(child, 'exit').then(([code]) => code, () => -1);
    }
    async function shutdown() {
      await quit(context.pages()[0]);
      assert.equal(await Promise.race([ended, delay(30000, -1, { ref: false })]), 0);
      await context.close();
    }
    await launch();
    const page = await context.newPage();
    await open(page, home, port, child);
    const draft = page.locator('#setup-message');
    await draft.fill(idea);
    if (!host.length) {
      step('Check first-run model setup and return to the unsent idea');
      await button(page, 'Connect your guide').click();
      const form = page.getByRole('region', { name: 'Setup guide provider' });
      await form.locator('select').first().selectOption({ label: 'Anthropic' });
      await form.locator('select').last().selectOption({ label: 'claude-opus-5-5' });
      assert.ok(await button(page, 'Save locally').isDisabled());
      await form.locator('input[type=password]').fill(marker);
      await button(page, 'Save locally').click();
      await button(page, 'Continue').click();
      assert.equal(await draft.inputValue(), idea);
      await button(page, 'Send to guide').waitFor();
      assert.deepEqual(posts, [{ path: '/api/provider-settings', draft: false }]);
    } else {
      step('Verify the Guide model before sending');
      await page.getByRole('button', { name: /Guide settings/ }).click();
      const settings = page.getByRole('region', { name: 'Setup guide provider' });
      await settings.getByText('Configured by this Forge host', { exact: true }).waitFor();
      await settings.locator('.setup-provider-configured').getByText(host[3], { exact: true }).waitFor();
      await button(page, 'Continue').click();
      assert.equal(await draft.inputValue(), idea);
      assert.deepEqual(posts, []);
      step('Send the idea once and close the tab while the Guide works');
      const [receipt] = await Promise.all([
        page.waitForResponse(response => /^\/api\/guide\/[^/]+\/respond$/.test(new URL(response.url()).pathname)),
        button(page, 'Send to guide').click(),
      ]);
      assert.equal(receipt.status(), 202);
      const pending = await receipt.json();
      assert.equal(pending.operation.status, 'running');
      assert.ok(pending.id && pending.operation.request_id);
      await page.close();

      step('Reopen the running Forge and wait for the original Guide turn');
      const second = await context.newPage();
      reopen = start();
      const [result, reply] = await Promise.all([
        Promise.race([once(reopen, 'exit'), delay(60000, [-1], { ref: false })]),
        second.waitForResponse(async response => {
          if (!response.ok() || new URL(response.url()).pathname !== '/api/guide/' + pending.id) return false;
          const state = await response.json().catch(() => null);
          return ['completed', 'failed', 'interrupted'].includes(state?.operation?.status);
        }, { timeout: 240000 }),
        open(second, home, port, child),
      ]);
      assert.equal(result[0], 0);
      const state = await reply.json();
      assert.equal(state.operation.status, 'completed');
      assert.equal(state.operation.request_id, pending.operation.request_id);
      assert.equal(state.id, pending.id);
      assert.ok(state.question?.title);
      const check = async tab => {
        const question = tab.locator('.setup-current-question');
        await question.getByRole('heading', { name: state.question.title, exact: true }).waitFor();
        assert.equal(await question.getAttribute('data-guide-id'), state.id);
        assert.deepEqual(posts.filter(p => p.draft || p.path.endsWith('/respond')),
          [{ path: '/api/guide/' + state.id + '/respond', draft: true }]);
      };
      await check(second);

      step('Restart Forge and restore the saved conversation in a fresh browser profile');
      await shutdown();
      await launch();
      const fresh = await context.newPage();
      await open(fresh, home, port, child);
      await button(fresh, 'Your setups').click();
      const [saved] = await Promise.all([
        fresh.waitForResponse(response => response.ok() && new URL(response.url()).pathname === '/api/guide/' + state.id),
        fresh.locator('.setup-history-conversation').click(),
      ]);
      assert.equal((await saved.json()).operation.request_id, pending.operation.request_id);
      await check(fresh);
    }
    step('Quit Forge through the browser');
    await shutdown();
  } finally {
    try {
      const results = await Promise.allSettled([stop(reopen), stop(child), context?.close()]);
      for (const result of results) if (result.status === 'rejected') throw result.reason;
    } finally {
      fs.rmSync(home, { recursive: true, force: true });
    }
  }
}

async function main() {
  process.umask(0o077);
  const [binary, ...host] = process.argv.slice(2);
  if (!binary || host.length !== 5 || host[0] !== '--guide-host' || !isAbsolute(host[1])) {
    console.error('Usage: node colony_guide_live.cjs /path/to/meta-forge --guide-host /path/to/config PROVIDER MODEL REALM:BINDING');
    process.exitCode = 2;
    return;
  }
  if (process.platform !== 'linux' || !fs.existsSync('/usr/bin/gio') || fs.existsSync('/usr/bin/xdg-open')) {
    console.error('Use a Linux test environment with /usr/bin/gio and without /usr/bin/xdg-open.');
    process.exitCode = 2;
    return;
  }
  fs.accessSync(host[1], fs.constants.R_OK);
  fs.accessSync(binary, fs.constants.X_OK);
  const browser = await chromium.launch({
    executablePath: process.env.CHROME || undefined,
    handleSIGINT: false, handleSIGTERM: false, handleSIGHUP: false,
  });
  // Closing the browser interrupts Playwright waits and unwinds the cleanup above.
  const interrupt = () => {
    interrupted = true;
    process.exitCode = 1;
    void browser.close().catch(() => {});
  };
  const signals = ['SIGINT', 'SIGTERM', 'SIGHUP'];
  for (const signal of signals) process.on(signal, interrupt);
  try {
    step('Open an unconfigured copy of Forge');
    await exercise(browser, resolve(binary), []);
    step('Open Forge with the selected host binding');
    await exercise(browser, resolve(binary), host);
    step('Guide checks passed');
  } finally {
    for (const signal of signals) process.off(signal, interrupt);
    await browser.close();
  }
}

main().catch(error => {
  // Never include the browser URL, native settings or model output in logs.
  console.error('Guide check failed during ' + stage + ' (' + error.name + ')');
  console.error(error.stack?.match(/\.cjs:\d+:\d+/)?.[0] || '');
  process.exitCode = 1;
});
