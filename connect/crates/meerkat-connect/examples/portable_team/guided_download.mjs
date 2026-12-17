// Run from guided_download.py. Use the same Playwright install as forge_download.mjs.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join } from 'node:path';

const { chromium } = createRequire(new URL('../../../../../meta/console/package.json', import.meta.url))('playwright');
const [origin, output] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE || undefined });
const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
page.setDefaultTimeout(10000);
const actions = [], downloads = [], errors = [];
page.on('download', download => downloads.push(download.suggestedFilename()));
page.on('pageerror', error => errors.push(error.message));
page.on('response', response => {
  if (response.status() >= 500) errors.push(response.status() + ' ' + new URL(response.url()).pathname);
});
await page.route('**/*', route => {
  const request = route.request();
  const { origin: host, pathname } = new URL(request.url());
  // The scripted model has no native agent timeline or animation renderer.
  // Leave both offline, including on reload, to avoid starting native workers.
  if (host !== origin || pathname.startsWith('/api/visualization-intents/') ||
      /^\/api\/guide\/[a-f0-9-]+\/timeline$/.test(pathname)) return route.abort();
  if (request.method() !== 'GET') {
    actions.push(pathname);
    if (request.method() !== 'POST' ||
        !/^\/api\/(guide\/(start|[a-f0-9-]+\/(respond|apply))|blueprint\/(import|validate))$/.test(pathname))
      return route.abort();
  }
  return route.continue();
});

async function answer(text) {
  await page.locator('#setup-message').fill(text);
  await page.locator('#setup-send').click();
}
try {
  await page.goto(origin, { waitUntil: 'networkidle' });
  await answer('Give me a private launch briefing in chat. I coordinate the launch. Have a researcher collect updates and an editor flag conflicting dates and open questions.');
  await page.getByText('Which sources should the two members read?', { exact: true }).first().waitFor();
  await answer('On my Mac, run only when I ask. Keep both read-only. Have the researcher read launch-channel and hand the summary to the editor to check release-calendar. I will publish. No shared knowledge service.');
  await page.getByRole('button', { name: 'Use this plan' }).click();
  const manual = page.locator('.setup-manual-export').filter({ hasText: 'Review team JSON' });
  await manual.waitFor();
  // Reopen from the server's saved interview before asking for compiler bytes.
  await page.reload({ waitUntil: 'domcontentloaded' });
  await page.getByRole('button', { name: 'Review tools and exports' }).click();
  assert.ok(await manual.evaluate(element => element.open && element.contains(document.activeElement)));
  assert.deepEqual(downloads, []);
  await manual.getByRole('button', { name: 'Review team JSON' }).click();
  const review = manual.getByLabel('Portable team definition');
  const reads = await review.getByLabel('Requested reads').innerText();
  assert.ok(reads.includes('research:main needs to read launch-channel'));
  assert.ok(reads.includes('editor:main needs to read release-calendar'));
  await review.getByText('Prepare the destination host', { exact: true }).click();
  const instructions = await review.innerText();
  assert.ok(instructions.includes('--check --draft-startup NEW_FILE'));
  assert.ok(instructions.includes('/http') && instructions.includes('--startup-login SERVER'));
  const sharing = await review.getByLabel('Workflow data sharing').innerText();
  assert.ok(sharing.includes('research:main shares the full output of step research with editor:main.'));
  assert.ok(sharing.includes('editor:main receives all run inputs.'));
  await review.getByText('Inspect launch-desk.team.json', { exact: true }).click();
  await review.locator('pre').waitFor();
  assert.deepEqual(downloads, []);
  const pending = page.waitForEvent('download');
  await review.getByRole('button', { name: 'Save team JSON' }).click();
  const file = join(output, 'launch-desk.team.json');
  await (await pending).saveAs(file);
  const bytes = await readFile(file);
  assert.equal(await review.locator('pre').textContent(), bytes.toString('utf8'));
  assert.ok((await review.innerText()).includes(createHash('sha256').update(bytes).digest('hex')));
  const handoff = review.getByRole('textbox', { name: 'Project and SHA-256', exact: true });
  await handoff.click();
  const line = await handoff.evaluate(field => field.value.slice(field.selectionStart, field.selectionEnd));
  assert.equal(line, 'launch-desk ' + createHash('sha256').update(bytes).digest('hex'));
  // Simulate the operator transferring the reviewed line separately from the download.
  await writeFile(join(output, 'review.txt'), line, { flag: 'wx' });
  assert.deepEqual(downloads, ['launch-desk.team.json']);
  assert.deepEqual(actions.map(path => path.split('/').at(-1)), ['start', 'respond', 'respond', 'apply', 'import', 'validate']);
  assert.deepEqual(errors, []);
} catch (error) {
  console.error({ actions, downloads, errors }, (await page.locator('body').innerText()).slice(-2000));
  throw error;
} finally {
  await browser.close();
}
