// Called by studio_service_fixture.py with its two exact local test fixtures.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';

const { chromium } = createRequire(new URL('../../../../../meta/console/package.json', import.meta.url))('playwright');
const { address, game, visits, feed } = JSON.parse(readFileSync(0, 'utf8'));
assert.match(address, /^http:\/\/127\.0\.0\.1:\d+\/[0-9a-f]{32}$/);
const [title, answer, feedback] = game === 'moon'
  ? ['Moon Post', 'A crate of craters', 'Delivered!']
  : ['Sun Garden', 'Water', 'A green shoot!'];

const browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE || undefined });
try {
  const page = await browser.newPage({ viewport: { width: 390, height: 844 }, acceptDownloads: false });
  page.setDefaultTimeout(5000);
  const errors = [];
  const actions = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.route('**/*', route => {
    const req = route.request();
    if (req.url() === address && req.method() === 'GET') return route.continue();
    if (req.url() === new URL('/visit', address).href && req.method() === 'POST') {
      actions.push(req.postDataJSON().action);
      return route.continue();
    }
    errors.push('Unexpected request');
    return route.abort();
  });
  await page.goto(address);
  await page.locator('[data-game="moon"]').waitFor();
  assert.equal(await page.locator('[data-game]').count(), 2);
  if (process.env.CONNECT_ARCADE_SCREENSHOTS) {
    for (const width of [960, 390]) {
      await page.setViewportSize({ width, height: 844 });
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await page.screenshot({ path: join(process.env.CONNECT_ARCADE_SCREENSHOTS, 'lobby-' + width + '.png') });
    }
  }
  for (let i = 0; i < visits; i++) {
    await page.locator('[data-game="' + game + '"]').click();
    for (let round = 0; round < 3; round++) {
      if (round) await page.locator('#replay').click();
      const frame = page.frameLocator('#game');
      assert.equal(await frame.locator('h1').innerText(), title);
      assert.equal(await page.locator('#game').getAttribute('sandbox'), 'allow-scripts');
      assert.equal(await frame.locator('details[open]').count(), 0);
      await frame.getByText(answer, { exact: true }).click();
      assert.ok((await frame.locator('details[open]').innerText()).includes(feedback));
    }
    const data = JSON.parse(readFileSync(feed)).data;
    if (visits === 2 && i === 0) assert.equal(data.selected, null);
    await page.locator('#back').click();
    assert.equal(await page.locator('#game').count(), 0);
  }
  assert.deepEqual(errors, []);
  assert.deepEqual(actions, Array(visits).fill(['visit', 'replay']).flat());
  console.log('Chromium played', title, 'in', visits, 'visit(s), with two replays each.');
} finally {
  await browser.close();
}
