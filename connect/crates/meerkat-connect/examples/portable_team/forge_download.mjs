// Run from forge_acceptance.py. Use the console's existing browser test dependency.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { DRAFT_KEY } from '../../../../../meta/installer/web/state.mjs';

const { chromium } = createRequire(new URL('../../../../../meta/console/package.json', import.meta.url))('playwright');
const [origin, output] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const blueprint = new URL('../../../../../meta/installer/examples/capability-requirements/blueprint.json', import.meta.url);
const browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE || undefined });
try {
  for (const variant of ['mixed', 'optional', 'startup', 'briefing']) {
    const source = variant === 'briefing' ? new URL('team-of-two/briefing.json', blueprint) : blueprint;
    const draft = JSON.parse(await readFile(source, 'utf8'));
    const reads = draft.requirements['researcher:main'];
    if (variant === 'optional') reads.needs = [];
    if (variant === 'startup') reads.may_request = [];

    const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
    page.setDefaultTimeout(10000);
    await page.route('**/*', route => new URL(route.request().url()).origin === origin
      ? route.continue() : route.abort());
    await page.addInitScript(({ key, draft }) => localStorage.setItem(key, JSON.stringify(draft)),
      { key: DRAFT_KEY, draft });
    await page.goto(origin, { waitUntil: 'networkidle' });
    for (const name of ['Advanced editor', 'Deploy your system', 'Review package', 'Prepare the destination host']) {
      await page.getByText(name, { exact: true }).filter({ visible: true }).first().click();
    }
    const handoff = page.getByLabel('Portable team definition');
    const text = await handoff.innerText();
    assert.equal(text.includes('Configure every startup read'), variant !== 'optional');
    assert.equal(text.includes('/prepare-read NEW_FILE'), variant === 'mixed' || variant === 'optional');
    assert.equal(text.includes('Workflow data sharing'), variant === 'briefing');
    if (variant === 'briefing') {
      assert.ok(text.includes('research:main shares the full output of step research with editor:main.'));
      assert.ok(text.includes('editor:main receives all run inputs.'));
    }
    const pending = page.waitForEvent('download');
    await handoff.getByText('Save team JSON', { exact: true }).click();
    const file = join(output, variant + '.json');
    await (await pending).saveAs(file);
    const digest = createHash('sha256').update(await readFile(file)).digest('hex');
    assert.ok(text.includes(digest), 'The review must show the digest of the downloaded bytes');
    await page.close();
  }
} finally {
  await browser.close();
}
