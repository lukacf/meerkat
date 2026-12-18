import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const runner = fileURLToPath(new URL('./playtest.mjs', import.meta.url));
const release = readFileSync(new URL('./release_acceptance.py', import.meta.url), 'utf8');
const moon = release.match(/^HTML = """([\s\S]*?)"""$/m)[1];
const deliver = [{ tap: 'A crate of craters' }, { expect: 'Delivered!' }];

function plan(html, steps = deliver) {
  return { html, review_sha256: 'a'.repeat(64), content_sha256: createHash('sha256').update(html).digest('hex'), steps };
}

function run(input, args = []) {
  const { PATH, HOME, CHROME_EXECUTABLE } = process.env;
  const child = spawnSync(runner, args, {
    input, encoding: 'utf8', timeout: 40_000, env: { PATH, HOME, CHROME_EXECUTABLE },
  });
  assert.ifError(child.error);
  assert.equal(child.signal, null);
  assert.equal(child.stderr, '');
  return child;
}

function check(plan, reason, completed) {
  const child = run(JSON.stringify(plan));
  assert.equal(child.status, 0);
  assert.ok(child.stdout.length < 320);
  assert.deepEqual(JSON.parse(child.stdout), {
    content_sha256: plan.content_sha256, review_sha256: plan.review_sha256, completed, result: reason === 'completed' ? 'passed' : 'failed', reason,
  });
}

test('Moon Post reveals fresh native details text after each real tap', () => {
  check(plan(moon, [{ tap: 'A jar of rain' }, { expect: 'Try again.' }, ...deliver]), 'completed', 4);
});

test('inline game handles a trusted phone touch after scrolling', () => {
  const html = '<!doctype html><html><body style="padding-top:960px"><button>Launch 🚀</button>' +
    '<p>Ready</p><script>document.querySelector("button").ontouchend = event => {' +
    'if (event.isTrusted && innerWidth === 390 && innerHeight === 844 && navigator.maxTouchPoints > 0)' +
    'setTimeout(() => document.querySelector("p").textContent = "In orbit!", 80);' +
    '}</script></body></html>';
  check(plan(html, [{ tap: 'Launch 🚀' }, { expect: 'In orbit!' }]), 'completed', 2);
});

test('pre-existing text, hidden results and ambiguous taps cannot pass', () => {
  check(plan(moon, [deliver[0], { expect: 'Moon Post' }]), 'unchanged', 1);
  check(plan(moon, [{ tap: 'A jar of rain' }, deliver[1]]), 'expectation_missing', 1);
  check(plan(moon.replace('</html>', '<button>A crate of craters</button></html>')), 'tap_unavailable', 0);
  check(plan(moon.replace('<summary>A crate', '<summary style="opacity:0">A crate')), 'tap_unavailable', 0);
  const partial = '<!doctype html><html><button onclick="result.hidden=false">Tap</button>' +
    '<p id="result" hidden>Delivery <span hidden>complete</span></p></html>';
  check(plan(partial, [{ tap: 'Tap' }, { expect: 'Delivery complete' }]), 'expectation_missing', 1);
  for (const style of ['color:transparent', 'position:fixed;left:-3000px']) {
    const hidden = '<!doctype html><html><button onclick="result.hidden=false">Tap</button>' +
      '<p id="result" style="' + style + '" hidden>Done</p></html>';
    check(plan(hidden, [{ tap: 'Tap' }, { expect: 'Done' }]), 'expectation_missing', 1);
  }
});

test('browser errors and blocked requests fail even if the intended result appears', () => {
  const onTap = js => plan(moon.replace('<summary>A crate', '<summary onclick="' + js + '">A crate'));
  check(onTap("throw new Error('private error')"), 'page_error', 0);
  check(onTap("fetch('https://example.invalid/test').catch(() => {})"), 'external_request', 0);
  check(onTap("new WebSocket('wss://example.invalid/test')"), 'external_request', 0);
  check(onTap("window.open('about:blank')"), 'external_request', 0);
  check(onTap("location.hash='navigated'"), 'external_request', 0);
  const download = '<!doctype html><html><a href="data:text/plain,test" download="test">Download</a></html>';
  check(plan(download, [{ tap: 'Download' }, { expect: 'Done' }]), 'external_request', 0);
});

test('invalid bytes, pins, plans and arguments never yield a report', () => {
  const valid = plan(moon);
  const cases = [
    { ...valid, review_sha256: 'bad' }, { ...valid, html: moon + ' ' }, { ...valid, extra: true }, plan('é'.repeat(65537)),
    plan(moon, [deliver[0]]), plan(moon, Array(7).fill(deliver).flat()),
    plan(moon, [...deliver].reverse()), plan(moon, [...deliver, deliver[0]]),
    plan(moon, [{ tap: 'A', expect: 'B' }, deliver[1]]), plan(moon, [{ tap: 'a\nb' }, deliver[1]]),
    plan(moon, [deliver[0], { expect: 'a'.repeat(101) }]), plan(moon, [deliver[0], { expect: '' }]),
  ].map(value => JSON.stringify(value));
  cases.push(JSON.stringify(valid).replace('"tap":', '"tap":"other","tap":'));
  for (const raw of cases) {
    const child = run(raw);
    assert.notEqual(child.status, 0);
    assert.equal(child.stdout, '');
  }
  assert.notEqual(run(JSON.stringify(valid), ['unexpected']).status, 0);
});
