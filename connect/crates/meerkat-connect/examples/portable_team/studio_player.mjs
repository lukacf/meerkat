// Run by studio::tests::chromium_plays_both_variants. The Rust host supplies
// the private address over stdin. Only the test fixtures enter this browser.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';

const {chromium} = createRequire(new URL('../../../../../meta/console/package.json', import.meta.url))('playwright');
const {url, phase} = JSON.parse(readFileSync(0, 'utf8'));
assert.match(url, /^http:\/\/127\.0\.0\.1:\d+\/#[-a-f0-9]{36}$/);
const {origin} = new URL(url);
const browser = await chromium.launch({executablePath: process.env.CHROME_EXECUTABLE || undefined});
try {
  const page = await browser.newPage({viewport: {width: 390, height: 844}, acceptDownloads: false});
  const errors = [];
  const actions = [];
  page.setDefaultTimeout(5000);
  page.on('pageerror', error => errors.push(error.message));
  await page.route('**/*', route => {
    const request = route.request();
    if (request.url() === origin + '/' && request.method() === 'GET') return route.continue();
    if (request.url() === origin + '/play' && request.method() === 'POST') {
      actions.push(request.postDataJSON().action);
      return route.continue();
    }
    errors.push('Unexpected request');
    return route.abort();
  });
  await page.goto(url);
  const visits = phase === 'trial' ? 10 : 1;
  let candidates = 0;
  for (let i = 0; i < visits; i++) {
    await page.getByText('Rainbow', {exact: true}).click();
    assert.equal(page.url(), origin + '/');
    const frame = page.frameLocator('#game');
    const button = frame.getByRole('button');
    const label = await button.innerText();
    assert.equal(await page.locator('#game').evaluate(f => f.contentDocument), null);
    assert.equal(await page.locator('#game').getAttribute('sandbox'), 'allow-scripts');
    await button.click();
    await frame.getByText('Done', {exact: true}).waitFor();
    if (label === 'Jump') {
      candidates++;
      const recorded = page.waitForResponse(response =>
        response.url() === origin + '/play' && response.request().postDataJSON().action === 'replay');
      await page.locator('#replay').click();
      assert.equal((await recorded).status(), 200);
      assert.equal(await button.innerText(), label);
      await page.locator('#replay').click();
    } else {
      assert.equal(label, 'Tap');
    }
    await page.locator('#back').click();
    await page.getByText('Rainbow', {exact: true}).waitFor();
  }
  assert.equal(candidates, {control: 0, trial: 5, promoted: 1}[phase]);
  assert.equal(actions.filter(a => a === 'launch').length, visits);
  assert.equal(actions.filter(a => a === 'replay').length, candidates);
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
