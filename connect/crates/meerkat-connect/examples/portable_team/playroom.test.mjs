// Exercise actual offline visits. Only the two reviewed Night mail fixtures
// from playtest_acceptance.py are eligible for the browser's game frame.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { basename, join, resolve } from 'node:path';

const { chromium } = createRequire(new URL('../../../../../meta/console/package.json', import.meta.url))('playwright');
const playroom = new URL('./playroom.html', import.meta.url).href;
const acceptance = readFileSync(new URL('./playtest_acceptance.py', import.meta.url), 'utf8');
const original = acceptance.match(/^BROKEN = """([\s\S]*?)"""$/m)[1];
const revised = original.replace("to === 'Mars'", "to === 'Moon'");
const digest = bytes => createHash('sha256').update(bytes).digest('hex');

async function inBrowser(run) {
  const browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE || undefined });
  try {
    const page = await browser.newPage({ offline: true, acceptDownloads: false });
    page.setDefaultTimeout(4000);
    const faults = [];
    page.on('pageerror', error => faults.push(error.message));
    page.on('request', request => {
      if (request.url() !== playroom) faults.push(request.url());
    });
    const report = await run(page);
    assert.deepEqual(faults, []);
    return report;
  } finally {
    await browser.close();
  }
}

async function finishVisit(page) {
  await page.locator('#finish').click();
  await page.locator('#return').waitFor();
  await noReport(page);
  assert.equal(await page.locator('#host').isVisible(), false);
  assert.equal(await page.locator('#game').count(), 0);
  assert.doesNotMatch(await page.locator('body').innerText(), /[a-f0-9]{64}/);
  await page.locator('#continue').click();
}

async function noReport(page) {
  assert.equal(await page.locator('#report').isVisible(), false);
  assert.equal(await page.locator('#totals tr').count(), 0);
  assert.equal(await page.locator('#results').isVisible(), false);
  assert.equal(await page.locator('#results').inputValue(), '');
  assert.equal(await page.locator('#copy').isVisible(), false);
}

// Identify the arm through actual game behavior, independently of the
// playroom's visit accounting. Every replay must start a fresh game.
async function play(page) {
  const frame = page.frameLocator('#game');
  await frame.locator('#start').waitFor();
  assert.equal(await frame.locator('#job').innerText(), 'Destination Moon');
  await frame.locator('#start').click();
  assert.equal(await frame.locator('#job').innerText(), 'Route parcel');
  await frame.locator('#moon').click();
  const outcome = await frame.locator('#job').innerText();
  assert.ok(['Delivered!', 'Wrong planet'].includes(outcome));
  return outcome;
}

async function exercise(paths, controlled = false) {
  const variants = paths.map(path => digest(readFileSync(path)));
  const known = [digest(original), digest(revised)];
  assert.deepEqual([...variants].sort(), [...known].sort(), 'Expected both Night mail fixtures');
  return inBrowser(async page => {
    if (controlled) {
      // Exercise both pair orders without relying on a lucky sequence of draws.
      await page.addInitScript(() => {
        if (window !== top) return;
        const draws = [0, 1, 1];
        crypto.getRandomValues = bytes => {
          if (bytes.length !== 1 || !draws.length) throw new Error('Unexpected pair draw');
          bytes[0] = draws.shift();
          return bytes;
        };
      });
    }
    await page.goto(playroom);
    const upload = arm => page.locator('#game-' + arm);
    const trust = page.locator('#trust');
    const start = page.locator('#start');
    const results = page.locator('#results');
    await upload('a').setInputFiles(paths[0]);
    await upload('b').setInputFiles(paths[1]);
    await page.locator('#trust:enabled').waitFor();
    assert.equal(await page.locator('#pin-a').innerText(), variants[0]);
    assert.equal(await page.locator('#pin-b').innerText(), variants[1]);
    await noReport(page);
    assert.ok(await start.isDisabled());
    assert.equal(await trust.isChecked(), false);
    await trust.check();

    const played = [];
    let report;
    for (let index = 0; index < 4; index++) {
      await page.locator(index === 0 ? '#start' : '#next').click();
      await page.locator('#player').waitFor();
      assert.equal(await page.locator('#setup').isVisible(), false);
      assert.equal(await page.locator('#host').isVisible(), false);
      await noReport(page);
      const controls = await page.locator('body').innerText();
      for (const label of [...variants, ...paths.map(path => basename(path))]) assert.ok(!controls.includes(label));
      assert.doesNotMatch(controls, /\b(?:Game|Variant|Arm|Version) [AB]\b/);
      assert.equal(await page.locator('#game').getAttribute('title'), 'Game');
      const outcome = await play(page);
      played.push(outcome);
      if (index < 2) {
        for (let replay = 0; replay < 2; replay++) {
          await page.locator('#again').click();
          assert.equal(await play(page), outcome, 'Replay keeps the same game');
        }
      }
      await finishVisit(page);
      await page.locator('#host').waitFor();
      assert.equal(await page.locator('#game').count(), 0);
      if (index % 2 === 0) {
        await noReport(page);
      } else {
        assert.notEqual(played[index], played[index - 1], 'Each pair includes both games');
        await results.waitFor();
        assert.equal(await results.isEditable(), false);
        assert.ok(await page.locator('#copy').isVisible());
        report = await results.inputValue();
        assert.equal(report, JSON.stringify({ version: 1, metric: 'replay', arms: variants.map(content_sha256 =>
          ({ content_sha256, visits: (index + 1) / 2, replays: 1 })) }));
        assert.deepEqual(await page.locator('#totals tr td:last-child').allTextContents(),
          index === 1 ? ['100%', '100%'] : ['50%', '50%']);
      }
    }
    if (controlled) assert.notEqual(played[0], played[2], 'The draw selects the first game of each pair');
    await page.locator('#reset').click();
    await page.locator('#setup').waitFor();
    await noReport(page);
    assert.equal(await trust.isChecked(), false);
    assert.ok(await start.isDisabled());
    for (const arm of ['a', 'b']) assert.equal(await upload(arm).inputValue(), '');
    if (controlled) {
      // A new pair proves reset erased the counters. Only the revised game
      // earns a replay, even when it appears before the original.
      await upload('a').setInputFiles(paths[0]);
      await upload('b').setInputFiles(paths[1]);
      await trust.check();
      await start.click();
      assert.equal(await play(page), 'Delivered!');
      await page.locator('#again').click();
      assert.equal(await play(page), 'Delivered!');
      await finishVisit(page);
      await noReport(page);
      await page.locator('#next').click();
      assert.equal(await play(page), 'Wrong planet');
      await finishVisit(page);
      assert.deepEqual(JSON.parse(await results.inputValue()).arms, [
        { content_sha256: variants[0], visits: 1, replays: 0 },
        { content_sha256: variants[1], visits: 1, replays: 1 },
      ]);
    }
    assert.deepEqual(paths.map(path => digest(readFileSync(path))), variants);
    return report;
  });
}

if (process.argv[2] === '--report') {
  assert.equal(process.argv.length, 5);
  const report = await exercise(process.argv.slice(3).map(path => resolve(path)));
  process.stdout.write(report + '\n');
} else {
  const { test, after } = await import('node:test');
  const directory = mkdtempSync(join(tmpdir(), 'meerkat-playroom-'));
  after(() => rmSync(directory, { recursive: true, force: true }));
  function file(name, bytes) {
    const path = join(directory, name);
    writeFileSync(path, bytes);
    return path;
  }
  const paths = [file('first build.html', original), file('new build.html', revised)];

  test('paired visits are blind and reloading twice counts as one replay per visit', async () => {
    await exercise(paths, true);
  });

  test('an identical build under another name cannot start a visit', async () => {
    await inBrowser(async page => {
      await page.goto(playroom);
      await page.locator('#game-a').setInputFiles(paths[0]);
      await page.locator('#game-b').setInputFiles(paths[1]);
      await page.locator('#trust').check();
      assert.ok(await page.locator('#start').isEnabled());
      await page.locator('#game-b').setInputFiles(file('renamed.html', original));
      const error = page.locator('#file-error[role=alert]');
      await error.waitFor();
      assert.match(await error.innerText(), /identical contents/);
      assert.ok(await page.locator('#trust').isDisabled());
      assert.equal(await page.locator('#trust').isChecked(), false);
      assert.ok(await page.locator('#start').isDisabled());
      await noReport(page);
    });
  });

  test('invalid or oversized games cannot be acknowledged', async () => {
    await inBrowser(async page => {
      await page.goto(playroom);
      await page.locator('#game-b').setInputFiles(paths[1]);
      for (const [name, bytes, reason] of [
        ['encoding', Buffer.from([0xff]), 'UTF-8'],
        ['oversize', Buffer.alloc(128 * 1024 + 1), '128 KiB'],
        ['doctype', original.slice('<!doctype html>'.length), 'must start'],
        ['trailing', original + '\n', 'must start'],
      ]) {
        await page.locator('#game-a').setInputFiles(file(name + '.html', bytes));
        await page.locator('#file-error').filter({ hasText: reason }).waitFor();
        assert.ok(await page.locator('#trust').isDisabled());
        assert.ok(await page.locator('#start').isDisabled());
      }
    });
  });
}
