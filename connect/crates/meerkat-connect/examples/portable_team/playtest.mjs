#!/usr/bin/env node
// Run only operator-reviewed HTML in a dedicated disposable environment.
// Browser restrictions below are not OS isolation.
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { setTimeout as delay } from 'node:timers/promises';

const { chromium } = createRequire(new URL('../../../../../meta/console/package.json', import.meta.url))('playwright');

async function input() {
  if (process.argv.length !== 2) throw new Error();
  const chunks = [];
  let size = 0;
  for await (const chunk of process.stdin) {
    size += chunk.length;
    if (size > 1024 * 1024) throw new Error();
    chunks.push(chunk);
  }
  const raw = new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks));
  const plan = JSON.parse(raw);
  const { html, content_sha256, steps } = plan;
  if (Object.keys(plan).length !== 4 || typeof plan.review_sha256 !== 'string' ||
      !/^[a-f0-9]{64}$/.test(plan.review_sha256) || typeof html !== 'string' || !html.isWellFormed() ||
      !html.length || Buffer.byteLength(html) > 128 * 1024 ||
      createHash('sha256').update(html).digest('hex') !== content_sha256 ||
      !Array.isArray(steps) || steps.length < 2 || steps.length > 12) throw new Error();
  for (const step of steps) {
    const keys = Object.keys(step);
    const text = step[keys[0]];
    if (keys.length !== 1 || !['tap', 'expect'].includes(keys[0]) ||
        typeof text !== 'string' || !text.trim() || [...text].length > 100 ||
        /[\p{C}\p{Zl}\p{Zp}]/u.test(text)) throw new Error();
  }
  if (!steps[0].tap || !steps.at(-1).expect) throw new Error();
  // JSON.parse keeps the last duplicate. Count keys in the original valid
  // JSON too, skipping complete string literals including escaped quotes.
  const keys = raw.match(/"(?:[^"\\]|\\.)*"\s*:?/g).filter(token => token.endsWith(':'));
  if (keys.length !== 4 + steps.length) throw new Error();
  return plan;
}

const wrapper = `<!doctype html>
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline';
 style-src 'unsafe-inline'; img-src data:; media-src data:; font-src data:; frame-src about:;
 worker-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none'">
<style>body{margin:0}iframe{display:block;width:100vw;height:100vh;border:0}</style>
<iframe sandbox="allow-scripts"></iframe>`;

// An open details element can have bare text after its summary. A text
// range alone has geometry even while Chromium hides that content.
async function visible(frame, text, scroll = false) {
  const matches = frame.getByText(text, { exact: true }).or(frame.locator('details[open]')).filter({ visible: true });
  return matches.evaluateAll((nodes, { text, scroll }) => nodes.some(node => {
    if (!node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) ||
        getComputedStyle(node).webkitTextFillColor === 'rgba(0, 0, 0, 0)') return false;
    if (node instanceof HTMLDetailsElement &&
        (![...node.childNodes].some(child => child.nodeType === Node.TEXT_NODE && child.textContent.trim() === text) ||
         !node.innerText.split('\n').some(line => line.trim() === text))) return false;
    const normalize = value => value?.replace(/\s+/g, ' ').trim();
    if (!(node instanceof HTMLDetailsElement) && normalize(node.innerText) !== normalize(text))
      return false;
    // Count existing text anywhere on the page before a tap. A new result
    // must also be reachable in the phone viewport.
    if (!scroll) return true;
    node.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
    const rect = node.getBoundingClientRect();
    return rect.bottom > 0 && rect.right > 0 && rect.top < innerHeight && rect.left < innerWidth;
  }), { text, scroll });
}

async function play(browser, { html, steps, content_sha256 }) {
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true,
    offline: true, serviceWorkers: 'block', acceptDownloads: false,
  });
  let fault;
  const external = () => { fault = 'external_request'; };
  const error = () => { fault ??= 'page_error'; };
  await context.route('**/*', route => { external(); return route.abort(); });
  await context.routeWebSocket('**/*', socket => { external(); return socket.close(); });
  await context.addInitScript(() => {
    addEventListener('securitypolicyviolation', () => console.error('playtest:blocked'), true);
    addEventListener('click', event => {
      if (event.target.closest?.('a[download]')) {
        event.preventDefault();
        console.error('playtest:blocked');
      }
    }, true);
  });
  const page = await context.newPage();
  context.on('page', popup => { external(); void popup.close(); });
  page.on('download', download => { external(); void download.cancel(); });
  page.on('dialog', dialog => { error(); void dialog.dismiss(); });
  page.on('pageerror', error);
  page.on('crash', error);
  page.on('console', message => {
    if (message.type() !== 'error') return;
    if (message.text() === 'playtest:blocked' || /Content Security Policy|sandboxed/i.test(message.text())) external();
    else error();
  });
  page.setDefaultTimeout(1200);
  await page.setContent(wrapper);
  const frame = page.frames()[1];
  let loaded = false;
  page.on('framenavigated', target => {
    if (loaded || target !== frame || target.url() !== 'about:srcdoc') external();
    loaded = true;
  });
  let completed = 0;
  function report(reason) {
    const passed = reason === 'completed';
    return { content_sha256, completed: passed ? steps.length : completed,
      result: passed ? 'passed' : 'failed', reason };
  }
  try {
    await page.locator('iframe').evaluate((node, source) => { node.srcdoc = source; }, html);
    await frame.waitForURL('about:srcdoc', { waitUntil: 'load' });
    const before = new Set();
    for (const step of steps) {
      if (fault) return report(fault);
      if (step.tap) {
        const target = frame.getByText(step.tap, { exact: true }).filter({ visible: true });
        try {
          // Scroll and check actionability before recording the pre-tap state.
          await target.tap({ trial: true });
          if (!await visible(frame, step.tap)) return report('tap_unavailable');
          before.clear();
          for (const next of steps.slice(completed + 1)) {
            if (next.tap) break;
            if (await visible(frame, next.expect)) before.add(next.expect);
          }
          if (!fault) await target.tap();
        } catch {
          return report(fault ?? 'tap_unavailable');
        }
      } else {
        if (before.has(step.expect)) return report('unchanged');
        const deadline = performance.now() + 1200;
        while (!fault && !await visible(frame, step.expect, true)) {
          if (performance.now() >= deadline) return report('expectation_missing');
          await delay(40);
        }
      }
      // Drain browser notifications, including errors queued by the last tap.
      await delay(completed === steps.length - 1 ? 100 : 30);
      if (fault) return report(fault);
      completed++;
    }
    return report('completed');
  } catch {
    return report(fault ?? 'page_error');
  }
}

// Bound even a stalled renderer or an incomplete input stream.
setTimeout(() => process.exit(1), 35_000).unref();
try {
  const plan = await input();
  const browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE || undefined, timeout: 5000 });
  let result;
  try {
    result = await play(browser, plan);
    result.review_sha256 = plan.review_sha256;
  } finally {
    await browser.close();
  }
  process.stdout.write(JSON.stringify(result) + '\n');
} catch {
  // Never relay input, browser messages or stack traces to the host.
  process.exitCode = 1;
}
