// Run from guided_download.py. Use the same Playwright install as forge_download.mjs.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join } from 'node:path';

const { chromium } = createRequire(new URL('../../../../../meta/console/package.json', import.meta.url))('playwright');
const [origin, output, scenario, dailyStart] = process.argv.slice(2);
const studio = scenario === 'studio' || scenario === 'local-studio';
const local = scenario === 'local' || scenario === 'local-studio';
const flow = studio ? 'prototype' : 'briefing';
const timezone = studio ? 'UTC' : 'Europe/Stockholm';
const slug = studio ? 'daily-arcade' : 'launch-desk';
const filename = slug + '.team.json';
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
        !/^\/api\/(guide\/(start|[a-f0-9-]+\/(respond|apply|local-team))|blueprint\/(import|validate))$/.test(pathname))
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
  if (studio) {
    await answer('Build me a studio that makes a new web game every day. Take ideas from GitHub issues and publish the games on itch.io.');
    await page.getByText('What makes a game ready to show you?', { exact: true }).first().waitFor();
    await answer('A new player must finish one round on a phone without instructions.');
    await page.getByText('How should the studio learn what to improve?', { exact: true }).first().waitFor();
    await page.getByRole('button', { name: /Compare two private builds/ }).click();
    await answer('Keep the test private.');
    await page.getByText('When should the daily build be ready?', { exact: true }).first().waitFor();
    await answer('Every day at 9 am in Stockholm.');
    await page.getByText('Who decides when a game goes public?', { exact: true }).first().waitFor();
    await page.getByRole('button', { name: /I approve every release/ }).click();
    await answer('Hold it overnight if I am away.');
    await page.getByText('Which repository and game page may the team use?', { exact: true }).first().waitFor();
    await answer('Only studio/ideas issues and my studio/daily game page.');
    await page.getByText('How should I hand off the team?', { exact: true }).first().waitFor();
    await answer('I am the studio owner. Give me the producer and playtester for private review in my local terminal. No shared knowledge service. Keep scheduling and public uploads pending.');
  } else {
    await answer('Give me a private launch briefing in chat. I coordinate the launch. Have a researcher collect updates and an editor flag conflicting dates and open questions.');
    await page.getByText('Which sources should the two members read?', { exact: true }).first().waitFor();
    await answer('On my Mac, run only when I ask. Keep both read-only. Have the researcher read launch-channel and hand the summary to the editor to check release-calendar. I will publish. No shared knowledge service.');
  }
  const shortcut = page.getByRole('button', { name: 'Set up this colony', exact: true });
  assert.equal(await shortcut.count(), 0);
  await page.getByRole('button', { name: 'Use this plan' }).click();
  const manual = page.locator('.setup-manual-export').filter({ hasText: 'Review team JSON' });
  await manual.waitFor();
  const dialog = page.getByRole('dialog', { name: 'Set up this colony' });
  if (local) {
    await shortcut.click();
    await dialog.waitFor();
    assert.ok(await dialog.evaluate(el => el.matches(':modal') && el.contains(document.activeElement)));
    assert.equal(await dialog.getByText('Save team JSON').count(), 0);
    assert.equal(await manual.evaluate(el => el.open), false);
    const team = await dialog.getByLabel('Colony members').innerText();
    for (const member of studio ? ['producer:main', 'tester:main'] : ['research:main', 'editor:main'])
      assert.ok(team.includes(member), team);
    assert.ok(team.includes('Start here') && !actions.some(path => path.endsWith('/local-team')));
    await page.setViewportSize({ width: 390, height: 820 });
    assert.ok(await dialog.evaluate(el => el.clientWidth >= el.scrollWidth && el.getBoundingClientRect().width <= 390));
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'hidden' });
    assert.ok(!actions.some(path => path.endsWith('/local-team')));
  }
  // Both paths must also work directly from the saved interview.
  await page.reload({ waitUntil: 'domcontentloaded' });
  if (local) {
    await shortcut.click();
  } else {
    await page.getByRole('button', { name: 'Review tools and exports' }).click();
    assert.equal(await shortcut.count(), 0);
    assert.ok(await manual.evaluate(element => element.open && element.contains(document.activeElement)));
    await manual.getByRole('button', { name: 'Review team JSON' }).click();
  }
  assert.deepEqual(downloads, []);
  const review = (local ? dialog : manual).getByLabel('Portable team definition');
  const reads = await review.getByLabel('Requested reads').innerText();
  if (studio) {
    assert.ok(reads.includes('producer:main needs to read studio-ideas'));
    assert.ok(!reads.includes('studio-daily'));
    const requests = await review.getByLabel('Build publication requests').innerText();
    for (const word of ['producer:main', 'studio-daily', 'game-release', 'build.publish', '/status RUN_ID STEP_ID', '/publish NUMBER RUN_ID STEP_ID'])
      assert.ok(requests.includes(word), requests);
  } else {
    assert.ok(reads.includes('research:main needs to read launch-channel'));
    assert.ok(reads.includes('editor:main needs to read release-calendar'));
  }
  if (local) {
    assert.ok((await review.innerText()).includes('Connect will ask you'));
    assert.equal(await review.getByText('Prepare the destination host').count(), 0);
  } else {
    await review.getByText('Prepare the destination host', { exact: true }).click();
    const instructions = await review.innerText();
    assert.ok(instructions.includes('--check --draft-startup NEW_FILE'));
    assert.ok(instructions.includes('/http') && instructions.includes('--startup-login SERVER'));
  }
  const sharing = await review.getByLabel('Workflow data sharing').innerText();
  if (studio) {
    assert.ok(sharing.includes('producer:main shares the full output of step build with tester:main.'));
    assert.ok(sharing.includes('tester:main receives all run inputs.'));
  } else {
    assert.ok(sharing.includes('research:main shares the full output of step research with editor:main.'));
    assert.ok(sharing.includes('editor:main receives all run inputs.'));
  }
  await review.getByText('Run once or every day', { exact: true }).click();
  assert.ok((await review.innerText()).includes('/daily 09:00 UTC ' + (studio ? 'prototype' : 'briefing')));
  if (studio) assert.ok((await review.innerText()).includes('A scheduled run cannot approve a release.'));
  await review.getByText('Inspect ' + filename, { exact: true }).click();
  await review.locator('pre').waitFor();
  assert.deepEqual(downloads, []);
  const open = review.getByRole('button', { name: 'Open on this computer', exact: true });
  if (local) {
    const expected = createHash('sha256').update(await review.locator('pre').textContent()).digest('hex');
    const daily = review.getByRole('checkbox', { name: 'Review a daily start time in the terminal' });
    assert.equal(await daily.isChecked(), false);
    if (dailyStart) {
      await daily.check();
      assert.ok(await open.isDisabled());
      assert.equal(await review.getByRole('combobox', { name: 'Daily workflow' }).inputValue(), flow);
      await review.getByLabel('Daily start time', { exact: true }).fill(dailyStart);
      await review.getByLabel('Daily time zone', { exact: true }).fill(timezone);
      assert.ok(await open.isEnabled());
    }
    const sent = page.waitForResponse(r => r.url().endsWith('/local-team'));
    await open.click();
    const response = await sent;
    assert.equal(response.status(), 202, await response.text());
    const selection = response.request().postDataJSON();
    assert.deepEqual(Object.keys(selection).sort(), dailyStart ? ['daily', 'sha256', 'version'] : ['sha256', 'version']);
    if (dailyStart) assert.deepEqual(selection.daily, {
      flow, time: dailyStart, timezone,
    });
    assert.equal(selection.sha256, expected);
    await review.getByText('Sent to the Forge terminal.', { exact: false }).waitFor();
    assert.ok(await open.isDisabled());
    assert.deepEqual(downloads, []);
    assert.deepEqual(actions.map(path => path.split('/').at(-1)), ['start', ...Array(studio ? 7 : 2).fill('respond'), 'apply', 'validate', 'import', 'validate', 'local-team']);
  } else {
    assert.equal(await open.count(), 0);
    const pending = page.waitForEvent('download');
    await review.getByRole('button', { name: 'Save team JSON' }).click();
    const file = join(output, filename);
    await (await pending).saveAs(file);
    const bytes = await readFile(file);
    assert.equal(await review.locator('pre').textContent(), bytes.toString('utf8'));
    assert.ok((await review.innerText()).includes(createHash('sha256').update(bytes).digest('hex')));
    const handoff = review.getByRole('textbox', { name: 'Project and SHA-256', exact: true });
    await handoff.click();
    const line = await handoff.evaluate(field => field.value.slice(field.selectionStart, field.selectionEnd));
    assert.equal(line, slug + ' ' + createHash('sha256').update(bytes).digest('hex'));
    // Simulate the operator transferring the reviewed line separately from the download.
    await writeFile(join(output, 'review.txt'), line, { flag: 'wx' });
    assert.deepEqual(downloads, [filename]);
    assert.deepEqual(actions.map(path => path.split('/').at(-1)), ['start', ...Array(studio ? 7 : 2).fill('respond'), 'apply', 'import', 'validate']);
  }
  assert.deepEqual(errors, []);
} catch (error) {
  console.error({ actions, downloads, errors }, (await page.locator('body').innerText()).slice(-2000));
  throw error;
} finally {
  await browser.close();
}
