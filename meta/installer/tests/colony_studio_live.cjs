// Opt-in Linux qualification for an unpacked, verified colony companion.
// Billable Guide and workflow calls. This runs model-authored HTML on a
// disposable loopback player. Never print URLs, prompts, outputs or errors.
'use strict';

const fs = require('node:fs');
const { join, resolve, isAbsolute } = require('node:path');
const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const { once } = require('node:events');
const { createRequire } = require('node:module');
const { fileURLToPath, pathToFileURL } = require('node:url');
const { setTimeout: delay } = require('node:timers/promises');
const net = require('node:net');

const key = process.env.OPENAI_API_KEY;
delete process.env.OPENAI_API_KEY;
const config = process.env.COLONY_LIVE_CONFIG;
const provider = process.env.COLONY_STUDIO_PROVIDER || (config ? 'anthropic' : 'openai');
const model = process.env.COLONY_STUDIO_MODEL || (provider === 'anthropic' ? 'claude-opus-5-5' : 'gpt-6.1-sol');
const producer = 'producer:main', reviewer = 'tester:main';
const requestLine = 'Please review build.publish on studio-daily for game-release (producer:main).';
const digest = text => createHash('sha256').update(text).digest('hex');
const button = (scope, name) => scope.getByRole('button', { name, exact: typeof name === 'string' });
const click = (scope, name) => button(scope, name).click();
const region = (scope, name) => scope.getByRole('region', { name, exact: true });
const label = (scope, name) => scope.getByLabel(name, { exact: true });
const dropdown = (scope, name) => scope.getByRole('combobox', { name, exact: true });
const dialog = page => page.getByRole('dialog', { name: 'Set up this colony' });
const studio = page => region(page, 'Game studio');
const controls = page => region(page, 'Workflows, schedules and access');
let stage = 'preflight';
let interrupted = false;
function step(name) { stage = name; console.log(name); }
function check(ok) { if (!ok || interrupted) throw Error('Qualification failed'); }

async function portNumber() {
  const server = net.createServer();
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  await new Promise(done => server.close(done));
  return port;
}

// GIO delivers the real single-use handoff to the private test home.
function desktop(root) {
  const env = { HOME: root, PATH: process.env.PATH, USER: process.env.USER,
    LANG: 'C.UTF-8', XDG_DATA_HOME: join(root, 'data'), XDG_CONFIG_HOME: join(root, 'config'),
    PYTHON_BIN: process.env.PYTHON_BIN };
  fs.mkdirSync(join(env.XDG_DATA_HOME, 'applications'), { recursive: true });
  fs.mkdirSync(env.XDG_CONFIG_HOME);
  fs.writeFileSync(join(env.XDG_CONFIG_HOME, 'mimeapps.list'),
    '[Default Applications]\ntext/html=Studio.desktop;\n');
  fs.writeFileSync(join(env.XDG_DATA_HOME, 'applications/Studio.desktop'),
    '[Desktop Entry]\nType=Application\nName=Studio\nMimeType=text/html;\nExec=' + root + '/receive %u\n');
  fs.writeFileSync(join(root, 'receive'),
    '#!/bin/sh\nset -eu\nprintf %s "$1" > "$HOME/next"\nmv "$HOME/next" "$HOME/open"\n', { mode: 0o700 });
  return env;
}

async function enter(browser, root, home, port, child) {
  const handoff = join(root, 'open');
  for (let i = 0; !fs.existsSync(handoff); i++) {
    check(i < 900 && child.exitCode === null && !child.signalCode);
    await delay(100);
  }
  const location = fs.readFileSync(handoff, 'utf8');
  const path = location.startsWith('file:') ? fileURLToPath(location) : location;
  const info = fs.lstatSync(path);
  check(path.endsWith('.html') && info.isFile() && info.uid === process.getuid() && !(info.mode & 0o077));
  check(fs.realpathSync(join(path, '..')) === join(fs.realpathSync('/tmp'),
    'forge-' + process.getuid() + '-' + digest(home).slice(0, 32)));
  const page = await browser.newPage({ viewport: { width: 1440, height: 1024 }, acceptDownloads: false });
  page.setDefaultTimeout(60000);
  const origin = 'http://127.0.0.1:' + port;
  const [response] = await Promise.all([
    page.waitForResponse(r => r.url() === origin + '/api/colony/session' && r.request().method() === 'POST'),
    page.goto(pathToFileURL(path).href),
  ]);
  check(response.ok() && new URL(page.url()).origin === origin);
  return page;
}

// All control requests originate in the UI. Observe the same host replies the
// browser checks, including the exact command and confirmation being admitted.
async function action(page, name, kind, scope = dialog(page)) {
  const [response] = await Promise.all([
    page.waitForResponse(r => {
      if (r.request().method() !== 'POST' || !/\/api\/guide\/[^/]+\/colony$/.test(new URL(r.url()).pathname)) return false;
      const body = r.request().postDataJSON();
      return (body.command?.action ?? body.action) === kind;
    }),
    click(scope, name),
  ]);
  check(response.ok());
  const reply = await response.json();
  check(!reply.error && !reply.result?.error);
  return reply;
}

async function observe(page) {
  const state = await action(page, 'Refresh', 'controls', controls(page));
  check(state.runs_complete && state.studio && Object.keys(state.workflows).sort().join() === 'improve,prototype');
  return state;
}

async function confirm(page, name) {
  const receipt = await action(page, name, 'confirm', region(page, 'Host review'));
  check(receipt.message);
  return observe(page);
}

async function turn(page, send) {
  const [response] = await Promise.all([
    page.waitForResponse(r => r.request().method() === 'POST' &&
      /^\/api\/guide\/[^/]+\/respond$/.test(new URL(r.url()).pathname)),
    send(),
  ]);
  check(response.ok());
  let state = await response.json();
  if (response.status() === 202) {
    const id = state.id, request = state.operation?.request_id;
    check(id && request);
    if (state.operation.status === 'running') {
      const saved = await page.waitForResponse(async r => {
        if (new URL(r.url()).pathname !== '/api/guide/' + id) return false;
        if (!r.ok()) return true;
        const row = await r.json();
        return row.operation?.request_id === request && row.operation.status !== 'running';
      }, { timeout: 300000 });
      check(saved.ok());
      state = await saved.json();
    }
    check(state.operation?.status === 'completed');
  }
  return state;
}

function scoped(read) {
  return read.member === producer && read.operation === 'analytics.read' &&
    read.resource === 'arcade-usage' && read.purpose === 'game-improvement';
}

function publication(write) {
  return write.member === producer &&
    write.resource === 'studio-daily' && write.purpose === 'game-release';
}

function planMatches(plan) {
  if (!plan || plan.target !== 'linux' || plan.agent_classes.length !== 2 ||
      !plan.agent_classes.every(row => row.provider === provider && row.model === model && row.instances === 1) ||
      plan.project.name !== 'Lantern Cove' || plan.project.slug !== 'lantern-cove' ||
      plan.flows.length !== 2 || plan.topology.entrypoint !== producer) return false;
  const reads = plan.requirements?.[producer]?.needs;
  const writes = plan.requirements?.[producer]?.may_request;
  if (Object.keys(plan.requirements ?? {}).length !== 1 ||
      reads?.length !== 1 || reads[0].effect !== 'read' || !scoped({ ...reads[0], member: producer }) ||
      writes?.length !== 1 || writes[0].operation !== 'build.publish' || writes[0].effect !== 'write' ||
      writes[0].review !== 'operator' || !publication({ ...writes[0], member: producer })) return false;
  return ['prototype', 'improve'].every(name => {
    const flow = plan.flows.find(row => row.id === name);
    const build = flow?.steps.find(row => row.id === 'build');
    const review = flow?.steps.find(row => row.id === 'review');
    return flow?.steps.length === 2 && build?.agent === producer && review?.agent === reviewer &&
      review.depends_on.join() === 'build' && build.prompt.includes(requestLine) &&
      review.prompt.includes('APPROVE') && review.prompt.includes('Playtest') &&
      (name === 'prototype' || build.prompt.includes('studio-base') && build.prompt.includes('analytics.read'));
  });
}

async function guide(page) {
  step('Configure the real Guide and select the editable local studio');
  const settings = region(page, 'Setup guide provider');
  if (config) {
    await click(page, /Guide settings/);
    await settings.getByText('Configured by this Forge host', { exact: true }).waitFor();
    await settings.locator('.setup-provider-configured').getByText(model, { exact: true }).waitFor();
  } else {
    await click(page, 'Connect your guide');
    await settings.locator('#setup-guide-provider').selectOption(provider);
    await settings.locator('#setup-guide-model').selectOption(model);
    await settings.locator('input[type=password]').fill(key);
    await click(settings, 'Save locally');
  }
  await click(settings, 'Continue');
  const initial = await turn(page, () => click(page, 'Review game studio plan'));
  check(initial.status === 'review' && initial.source === 'game_studio' && !initial.blueprint);
  await button(page, 'Use this plan').waitFor();
  const brief = 'Refine the local game studio Blueprint for me on Linux. Make it a studio for tiny original ' +
    'lantern puzzle games in a harbor. Call the project Lantern Cove, slug lantern-cove. ' +
    'Require a deterministic first round with large text buttons, no timers or random choices and an obvious ending. ' +
    'Give each button its own unique plain text label. Put feedback in its own visible element. ' +
    'Keep the full text of each answer button within 24 ASCII characters and the entire feedback for ' +
    'each outcome within 48 ASCII characters including spaces. Longer story text belongs elsewhere. ' +
    'Require a fixed literal result for each answer, native buttons with no CSS text transformation and no ' +
    'emoji or decorative characters in controls. Make the first round identical after replay. The tester ' +
    'should independently trace both outcomes and replay in the source and specify one touch test for ' +
    'the player to execute, using complete visible labels and feedback, including case and punctuation. ' +
    'Use ' + provider + ' ' + model + ' for both members. Keep both existing studio flows, the same members, ' +
    'the startup analytics.read on arcade-usage, the reviewed build.publish request and every studio format ' +
    'and evidence rule intact. Keep all work local. I approve this design scope. I will review service access, ' +
    'automatic local publishing, daily schedules and the replay-rate experiment separately in Forge. ' +
    'No other tools, services, uploads or custom application. Show the revised plan to review now.';
  for (let i = 0; i < 2; i++) {
    step(i ? 'Confirm the studio scope with the Guide' : 'Refine the game brief with the Guide');
    await page.locator('#setup-message').fill(brief);
    const revised = await turn(page, () => page.locator('#setup-send').click());
    check(revised.id === initial.id && revised.version > initial.version && revised.source === 'agent');
    if (revised.question || !planMatches(revised.proposal)) continue;
    check(revised.readiness.context_ready && !revised.readiness.decision_blockers.length);
    await click(page, 'Use this plan');
    await click(page, 'Connect services or manage colony');
    if (config) {
      await dialog(page).getByText('The local host supplies the team’s model configuration.', { exact: true }).waitFor();
    } else {
      await label(dialog(page), 'OpenAI API key').fill(key);
      await click(dialog(page), 'Save key');
      await dialog(page).getByText('Key saved for this team.', { exact: true }).waitFor();
    }
    return;
  }
  check(false);
}

async function deploy(page, root) {
  step('Check both members and approve only the destination’s local game usage report');
  const plan = await action(page, 'Review team and services', 'plan');
  check(plan.status === 'review' && digest(plan.team) === plan.sha256);
  const team = JSON.parse(plan.team);
  check(team.entrypoint === producer && team.roster.map(row => row.identity).sort().join() === [producer, reviewer].join());
  const { needs, may_request } = team.requirements;
  check(needs.length === 1 && scoped(needs[0]) && needs[0].effect === 'read');
  check(may_request.length === 1 && publication(may_request[0]) && may_request[0].operation === 'build.publish' &&
    may_request[0].effect === 'write' && may_request[0].review === 'operator');
  const { services } = plan;
  check(services.allow_studio && services.required.length === 1 &&
    scoped(services.required[0]) && !services.optional?.length);
  const path = services.studio_report_path;
  check(path === join(root, '.local/state/meerkat/portable-teams', plan.sha256, '.studio/usage.json'));
  await dropdown(region(page, 'Service setup'), 'Source').selectOption('studio');
  const prepared = await action(page, 'Review service access', 'prepare');
  const { review } = prepared.result;
  const [report] = review.startup_reports;
  check(review.startup_reports.length === 1 && scoped(report) && report.path === path &&
    report.max_age_seconds === 604800 && report.tool === services.required[0].tool);
  check(/^[a-z0-9-]+$/.test(review.project) && review.project === team.requirements.project);
  const approval = region(page, 'Service access review');
  await label(approval, 'Type ' + review.project + ' to approve this service setup').fill(review.project);
  const approved = await action(page, 'Approve service setup', 'authorize');
  check(approved.services.ready && approved.services.destination_sha256 === prepared.result.destination_sha256);
  step('Deploy the reviewed colony and check the initial workflow inventory');
  const launch = await action(page, 'Deploy', 'deploy');
  check(launch.status === 'starting' && launch.sha256 === plan.sha256);
  await button(page, 'Open in Meta Console').waitFor({ timeout: 180000 });
  const state = await observe(page);
  check(!state.studio.active && !state.schedules.length && !state.runs.length &&
    state.publications.length === 1 && publication(state.publications[0]));
  return report.tool;
}

async function status(page) {
  const panel = studio(page);
  const result = await action(page, /^(Show player link and metrics|Refresh studio)$/, 'studio_status', panel);
  check(result.active && result.policy.listen === '127.0.0.1:0' &&
    /^http:\/\/127\.0\.0\.1:[0-9]{4,5}\/#[-a-f0-9]{36}$/.test(result.url));
  const link = panel.getByRole('link', { name: 'Open private player' });
  await link.waitFor();
  check(await link.getAttribute('href') === result.url);
  return result;
}

async function startStudio(page) {
  step('Review and approve two automatic releases on loopback only');
  const panel = studio(page);
  await dropdown(panel, 'Player access').selectOption('local');
  await label(panel, 'Release limit (1–64)').fill('2');
  await label(panel, 'Visits per version (5–10,000)').fill('5');
  const { details } = await action(page, 'Review studio access', 'studio_start', panel);
  const { policy, preview } = details;
  check(details.operation === 'studio_start' && policy.listen === '127.0.0.1:0' &&
    details.days === 1 && policy.max_releases === 2 && policy.sample_per_arm === 5 &&
    policy.min_lift_bps === 1000 && policy.binding === details.deployment &&
    !details.schedules.length && !preview.games.length && !preview.experiments.length &&
    details.publications.length === 1 && publication(details.publications[0]));
  const active = await confirm(page, 'Approve and start studio');
  const initial = await status(page);
  check(initial.id === active.studio.id && initial.policy.binding === policy.binding &&
    initial.releases === 0 && !initial.games.length);
}

async function schedule(page, flow, message) {
  step(flow === 'prototype' ? 'Schedule a near-future prototype in UTC' : 'Schedule a fresh analytics-backed improvement in UTC');
  const form = region(page, 'Daily schedules');
  await click(form, 'Set up daily ' + flow);
  check(await dropdown(form, 'Workflow').inputValue() === flow);
  const due = new Date(Date.now() + 120000);
  due.setUTCSeconds(0, 0);
  const time = due.toISOString().slice(11, 16);
  await dropdown(form, 'Time zone').selectOption('UTC');
  await label(form, 'Daily start time').fill(time);
  await form.locator('textarea').fill(message);
  const { details } = await action(page, 'Review daily schedule', 'daily', form);
  check(details.operation === 'daily' && details.studio === true && details.flow === flow &&
    details.time === time && details.timezone === 'UTC' && JSON.parse(details.effective_params_json).text === message);
  const build = details.steps.find(row => row.step === 'build');
  const review = details.steps.find(row => row.step === 'review');
  check(details.steps.length === 2 && build.member === producer && !build.receives_outputs_from.length &&
    review.member === reviewer && review.receives_outputs_from.join() === 'build');
  const state = await confirm(page, 'Schedule daily run');
  const saved = state.schedules.find(row => row.flow === flow);
  check(saved.current && saved.phase === 'active' && Date.parse(saved.next_due_at_utc) === due.getTime());
  return { id: saved.id, flow, due: due.getTime() };
}

function stepsFor(run, results, base) {
  check(results.run_id === run.run_id && results.flow === run.flow && results.outputs.length === 2);
  const build = results.outputs.find(row => row.step === 'build' && row.member === producer);
  const review = results.outputs.find(row => row.step === 'review' && row.member === reviewer);
  step('Check the HTML document and publication request');
  check(typeof build?.text === 'string' && typeof review?.text === 'string');
  const suffix = '\n' + requestLine;
  const text = build.text.replace(/\n$/, '');
  check(text.endsWith(suffix));
  const html = text.slice(0, -suffix.length);
  check(html.startsWith('<!doctype html>') && html.endsWith('</html>') && Buffer.byteLength(html) <= 16384);
  check(!/(?![\n\t])\p{Cc}/u.test(html));
  const marker = '<!-- studio-base:';
  check(html.split(marker).length === (base ? 2 : 1));
  if (base) check(html.startsWith('<!doctype html>' + marker + base + ' -->'));
  step('Check the independent verdict and playtest format');
  // Match the host's two plain lines, including its support for CRLF.
  const lines = review.text.replace(/\r?\n$/, '').split(/\r?\n/);
  // Only report a fixed class. The source, review and provider output stay private.
  if (lines[0] !== 'APPROVE') {
    const category = /^REJECT (source|safety|interaction|playtest|provenance)\b/.exec(lines[0])?.[1];
    step(category ? 'Independent reviewer rejected the build for ' + category :
      'Independent reviewer did not issue a valid approval');
    if (category === 'playtest' && /\b(?:characters?|length|limit|100)\b/i.test(review.text)) {
      step('Playtest rejection mentions a text constraint');
    }
    check(category === 'interaction' || category === 'playtest');
    return { refused: category, pin: digest(html), run: run.run_id };
  }
  check(lines.length === 2);
  check(lines[1].startsWith('Playtest [') && lines[1].endsWith(']'));
  const raw = lines[1].slice('Playtest '.length);
  check(Buffer.byteLength(raw) <= 16384 && !/[\n\r]/.test(raw));
  // The host checks duplicate keys against the original JSON before delivery.
  let steps;
  try {
    steps = JSON.parse(raw);
  } catch {
    throw Error('Invalid playtest JSON');
  }
  step('Check the playtest actions and visible labels');
  check(Array.isArray(steps) && steps.length >= 2 && steps.length <= 12);
  for (const row of steps) {
    check(row && typeof row === 'object' && !Array.isArray(row) && Object.keys(row).length === 1);
    const [[action, label]] = Object.entries(row);
    check(action === 'tap' || action === 'expect');
    check(typeof label === 'string' && label.trim() && [...label].length <= 100);
    check(!/(?! )[\p{C}\p{Z}\p{Grapheme_Extend}]/u.test(label));
  }
  check(steps[0].tap && steps.at(-1).expect);
  step('Check destination delivery after independent approval');
  return { pin: digest(html), steps, run: run.run_id };
}

async function delivery(page, saved, base, previous) {
  step(base ? 'Check the independent review, usage evidence and trial delivery' :
    'Check the scheduled prototype, independent verdict and published digest');
  while (Date.now() < saved.due) {
    check(!page.isClosed());
    await delay(1000);
  }
  let result;
  while (Date.now() < saved.due + 360000) {
    const state = await observe(page);
    check(state.schedules.some(row => row.id === saved.id && row.current));
    const runs = state.runs.filter(row => row.flow === saved.flow && row.run_id !== previous?.run);
    check(runs.length <= 1);
    const [run] = runs;
    if (run?.completed_at && !result) {
      check(run.status === 'completed' && run.steps.length === 2 &&
        Date.parse(run.created_at) >= saved.due - 1000 && run.steps.every(row => row.status === 'completed'));
      const row = region(page, 'Recent workflow runs').locator('li').filter({
        has: page.getByText(run.run_id, { exact: true }),
      });
      result = stepsFor(run, await action(page, 'View results', 'run_results', row), base);
    }
    const report = await status(page);
    const receipt = report.deliveries.find(row => row.flow === saved.flow && row.run_id !== previous?.run);
    check(receipt?.outcome !== 'skipped');
    if (receipt?.outcome === 'failed' && result) {
      check(result.refused && !previous && receipt.run_id === result.run &&
        !receipt.content_sha256 && report.releases === (base ? 1 : 0) &&
        report.games.length === (base ? 1 : 0) && (!base ||
          (report.games[0].content_sha256 === base && !report.games[0].trial)));
      step('Verified the rejected build was withheld and the release budget is intact');
      return result;
    }
    if (result && receipt && receipt.outcome !== 'running') {
      check(!result.refused && result.pin !== previous?.pin);
      check(receipt.run_id === result.run && receipt.content_sha256 === result.pin &&
        receipt.outcome === (base ? 'trial' : 'delivered') && report.games.length === 1 &&
        receipt.game === report.games[0].game && report.releases === (base ? 2 : 1));
      const [game] = report.games;
      if (base) check(game.trial.control.content_sha256 === base &&
        game.trial.candidate.content_sha256 === result.pin && result.pin !== base);
      else check(game.content_sha256 === result.pin && !game.trial && !game.visits && !game.replays);
      return { ...result, url: report.url };
    }
    await delay(4000);
  }
  check(false);
}

// Use a separate cookie jar and phone viewport. The renderer sees neither the
// operator origin nor its session. No API requests are constructed by the test.
async function player(browser, url) {
  const { origin } = new URL(url);
  const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true,
    acceptDownloads: false });
  page.setDefaultTimeout(8000);
  // Playwright's worker-blocking init script reads navigator.serviceWorker
  // in every iframe. That access itself throws in the opaque game frame.
  // Require the player's native worker policy and observe the fresh context.
  let pageError = false, unexpectedRequest = false;
  page.context().on('serviceworker', () => { unexpectedRequest = true; });
  page.on('pageerror', () => { pageError = true; });
  await page.route('**/*', route => {
    const r = route.request();
    if (r.frame() === page.mainFrame() &&
        ((r.url() === origin + '/' && r.method() === 'GET') ||
         (r.url() === origin + '/play' && r.method() === 'POST'))) return route.continue();
    unexpectedRequest = true;
    return route.abort();
  });
  const response = await page.goto(url);
  check(response.ok() && response.headers()['content-security-policy']
    ?.split(';').some(rule => rule.trim() === "worker-src 'none'"));
  const tile = page.locator('#games button.tile');
  await tile.waitFor();
  check(page.url() === origin + '/' && await tile.count() === 1);
  async function play(name, control) {
    const [response] = await Promise.all([
      page.waitForResponse(r => r.url() === origin + '/play' && r.request().postDataJSON().action === name),
      control.tap(),
    ]);
    check(response.ok());
    return response.json();
  }
  return async (variants, replayPin) => {
    const { html } = await play('launch', tile);
    const pin = digest(html);
    const variant = variants.find(row => row.pin === pin);
    check(variant);
    check(!unexpectedRequest);
    check(!pageError);
    const iframe = page.locator('#game');
    check(await iframe.getAttribute('sandbox') === 'allow-scripts' &&
      await iframe.evaluate(frame => frame.contentDocument === null));
    if (!variant.tested) {
      // Only literal text locators inside the sandbox, never model-provided JS,
      // CSS selectors, destinations or host controls.
      const frame = page.frameLocator('#game');
      await frame.locator('body').waitFor();
      const visible = text => frame.getByText(text, { exact: true }).filter({ visible: true });
      for (const [index, item] of variant.steps.entries()) {
        if (item.tap) {
          const target = visible(item.tap);
          await target.first().waitFor();
          check(await target.count() === 1);
          await target.tap({ trial: true });
          for (const next of variant.steps.slice(index + 1)) {
            if (next.tap) break;
            check(await visible(next.expect).count() === 0);
          }
          await target.tap();
        } else {
          await visible(item.expect).first().waitFor({ timeout: 1800 });
        }
      }
      variant.tested = true;
    }
    if (pin === replayPin) {
      const result = await play('replay', page.locator('#replay'));
      check(result.counted);
    }
    await page.locator('#back').tap();
    await tile.waitFor();
    check(!unexpectedRequest);
    check(!pageError);
    check(page.url() === origin + '/');
    return pin;
  };
}

async function experiment(page, visit, original, candidate) {
  step('Exercise both builds with five visits per arm and candidate-only trial replays');
  const variants = [original, candidate];
  let replayed = 0;
  for (let i = 0; i < 10; i++) {
    if (await visit(variants, candidate.pin) === candidate.pin) replayed++;
  }
  check(replayed === 5 && candidate.tested);
  const sample = await status(page);
  const { control, candidate: revised } = sample.games[0].trial;
  check(control.visits === 5 && !control.replays && revised.visits === 5 && revised.replays === 5);
  step('Wait for the host’s two-minute replay window and verify promotion');
  const limit = Date.now() + 155000;
  let promoted;
  while (Date.now() < limit) {
    await delay(5000);
    const report = await status(page);
    if (!report.games[0].trial) {
      promoted = report;
      break;
    }
  }
  const [outcome] = promoted.experiments;
  const [live] = promoted.games;
  check(outcome.outcome === 'promoted' && live.content_sha256 === candidate.pin &&
    live.rollback_sha256 === original.pin && outcome.candidate.content_sha256 === candidate.pin &&
    outcome.control.content_sha256 === original.pin &&
    promoted.deliveries.some(row => row.run_id === candidate.run && row.outcome === 'promoted'));
  await visit([candidate]);
  step('Review rollback, restore the original game and check the served bytes');
  const { details } = await action(page, 'Review rollback', 'studio_rollback', studio(page));
  check(details.id === promoted.id && details.current === candidate.pin &&
    details.restore === original.pin && details.game === live.game);
  const after = await confirm(page, 'Roll back game');
  const restored = await status(page);
  check(restored.id === after.studio.id && restored.id !== promoted.id &&
    restored.games[0].content_sha256 === original.pin && !restored.games[0].trial);
  await visit([original]);
}

async function removeSchedule(page, saved) {
  const row = region(page, 'Daily schedules').locator('li').filter({ has: page.getByText(saved.id, { exact: true }) });
  const removal = await action(page, 'Review removal', 'unschedule', row);
  check(removal.details.id === saved.id);
  const removed = await confirm(page, 'Remove schedule');
  check(!removed.schedules.some(item => item.id === saved.id));
}

async function exerciseSchedule(page, flow, message, base) {
  const initial = await schedule(page, flow, message);
  const first = await delivery(page, initial, base);
  if (!first.refused) return { saved: initial, result: first };
  // The optional second occurrence is a fresh scheduled build with its own
  // review. Never pass through reviewer text, reuse the rejected HTML, or
  // allow an extra release. A second refusal ends the exercise.
  check(process.env.COLONY_STUDIO_REVISE_ONCE === '1');
  step('Remove the old schedule and review a different build for the next occurrence');
  await removeSchedule(page, initial);
  const change = first.refused === 'interaction'
    ? 'Use distinct controls, a clear clue, and visibly different consequences. Check the replay path.'
    : 'Use plain text buttons with one visible label each and a separate line of predictable feedback.';
  const saved = await schedule(page, flow, message + ' Submit a different build for independent review. ' + change);
  check(saved.id !== initial.id);
  return { saved, result: await delivery(page, saved, base, first), replaced: true };
}

async function shutdown(page, schedules) {
  step('Revoke automatic publishing, remove both schedules and stop the colony');
  const { details } = await action(page, 'Review studio stop', 'studio_stop', studio(page));
  check(details.operation === 'studio_stop' && details.id);
  const stopped = await confirm(page, 'Stop studio');
  check(!stopped.studio.active && stopped.schedules.length === schedules.length);
  for (const { saved } of schedules) await removeSchedule(page, saved);
  const final = await observe(page);
  check(!final.schedules.length && !final.studio.active && final.runs.length === 2 + schedules.filter(s => s.replaced).length);
  await click(page, 'Stop colony');
  check((await action(page, 'Confirm stop', 'stop')).status === 'stopping');
  await dialog(page).getByText('This colony is stopped.', { exact: true }).waitFor({ timeout: 120000 });
  await click(page, 'Close review');
  await click(page, 'Quit Forge');
  await click(page, 'Confirm quit');
}

async function exercise(browser, binary, root) {
  const home = join(root, 'forge');
  const port = await portNumber();
  const args = ['serve', '--colony', '--port', String(port), '--home', home];
  if (config) args.push('--guide-host', process.env.COLONY_GUIDE_CONFIG || config, provider, model,
    process.env.COLONY_GUIDE_BINDING || 'global:live', '--colony-config', config);
  const child = spawn(binary, args, { cwd: root, env: desktop(root), stdio: 'ignore' });
  const exited = once(child, 'exit').then(([code]) => code, () => -1);
  try {
    step('Open the packaged Forge browser in a private Linux desktop');
    const page = await enter(browser, root, home, port, child);
    await guide(page);
    const tool = await deploy(page, root);
    await startStudio(page);
    const prototype = await exerciseSchedule(page, 'prototype',
      'Make one tiny original harbor lantern game. Use large visible text buttons and deterministic feedback. ' +
      'Design one round that fits without scrolling, with a visible clue and two genuinely different choices. ' +
      'Use one tap to answer. Limit each unique plain ASCII button label to 24 characters. ' +
      'Limit each complete feedback string to 48 ASCII characters including spaces. Avoid nested spans. ' +
      'Show persistent feedback in one separate line using a fixed string for each answer. ' +
      'Show both answers initially. After either answer, hide both and show the result and replay button. ' +
      'Replay restores the original choices. ' +
      'Check that replay restores the initial state. Follow your own build or independent review instructions exactly.');
    const original = prototype.result;
    step('Play the approved game on a phone viewport and verify aggregate usage');
    const visit = await player(browser, original.url);
    await visit([original], original.pin);
    await visit([original]);
    const usage = await status(page);
    check(original.tested && usage.games[0].visits === 2 && usage.games[0].replays === 1);
    const improve = await exerciseSchedule(page, 'improve',
      'Producer, call your approved tool ' + tool + ' now with no arguments. Use the selected source and fresh ' +
      'counts to make one small gameplay improvement. Keep the original title and deterministic interaction. ' +
      'Reviewer, check the game and its source marker independently. The host verifies the tool receipt. ' +
      'Both follow your exact workflow output formats.', original.pin);
    const candidate = improve.result;
    check(candidate.url === original.url);
    await experiment(page, visit, original, candidate);
    await shutdown(page, [prototype, improve]);
    check(await Promise.race([exited, delay(45000, -1, { ref: false })]) === 0);
  } finally {
    if (child.exitCode === null && !child.signalCode && child.pid) {
      child.kill('SIGTERM');
      await Promise.race([exited, delay(20000, null, { ref: false })]);
      if (child.exitCode === null && !child.signalCode) child.kill('SIGKILL');
    }
  }
}

// A failed UI check can leave a detached host. Match its exact binary mode
// and private state directory before signaling it. Never delete a running home.
function ownedHost(pid, root) {
  const dir = '/proc/' + pid;
  try {
    if (fs.statSync(dir).uid !== process.getuid()) return false;
    if (!/\/meerkat-colony(?:-[a-f0-9]{64})?$/.test(fs.readlinkSync(join(dir, 'exe')))) return false;
    const args = fs.readFileSync(join(dir, 'cmdline'), 'utf8').split('\0');
    const index = args.indexOf('--state-dir');
    return args[1] === 'browser-host' &&
      index > 1 && args[index + 1]?.startsWith(join(root, '.local/state/meerkat/portable-teams') + '/');
  } catch (error) {
    if (['ENOENT', 'ESRCH', 'EACCES'].includes(error.code)) return false;
    throw error;
  }
}

async function cleanup(root) {
  for (const entry of fs.readdirSync('/proc')) {
    if (!/^[1-9]\d*$/.test(entry) || !ownedHost(entry, root)) continue;
    try {
      process.kill(Number(entry), 'SIGTERM');
      for (let i = 0; i < 200 && ownedHost(entry, root); i++) await delay(100);
      if (ownedHost(entry, root)) throw Error('Detached host did not exit');
    } catch (error) {
      if (error.code !== 'ESRCH') throw error;
    }
  }
  fs.rmSync(root, { recursive: true, force: true });
}

async function main() {
  const [flag, binary] = process.argv.slice(2);
  check(process.argv.length === 4 && flag === '--paid' && isAbsolute(binary));
  check(process.platform === 'linux' && fs.existsSync('/usr/bin/gio') && !fs.existsSync('/usr/bin/xdg-open'));
  check(!process.env.DEBUG && !process.env.PWDEBUG && !process.env.NODE_DEBUG && !process.env.PLAYWRIGHT_TRACE);
  check(['openai', 'anthropic'].includes(provider) && /^[A-Za-z0-9._:/-]{1,100}$/.test(model));
  check(config ? isAbsolute(config) && isAbsolute(process.env.COLONY_GUIDE_CONFIG || config)
    : provider === 'openai' && key?.trim());
  fs.accessSync(binary, fs.constants.X_OK);
  if (config) {
    fs.accessSync(config, fs.constants.R_OK);
    fs.accessSync(process.env.COLONY_GUIDE_CONFIG || config, fs.constants.R_OK);
  }
  process.umask(0o077);
  const { chromium } = createRequire(resolve(__dirname, '../../console/package.json'))('playwright');
  const root = fs.realpathSync(fs.mkdtempSync('/tmp/forge-studio-live-'));
  let browser;
  const interrupt = () => {
    interrupted = true;
    process.exitCode = 1;
    void browser?.close().catch(() => {});
  };
  const signals = ['SIGINT', 'SIGTERM', 'SIGHUP'];
  for (const signal of signals) process.on(signal, interrupt);
  const timeout = setTimeout(interrupt, 35 * 60 * 1000);
  try {
    browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME || undefined,
      handleSIGINT: false, handleSIGTERM: false, handleSIGHUP: false,
      env: { HOME: root, PATH: process.env.PATH, LANG: 'C.UTF-8' } });
    check(!interrupted);
    await exercise(browser, fs.realpathSync(binary), root);
  } finally {
    clearTimeout(timeout);
    try {
      await browser?.close();
    } finally {
      await cleanup(root);
      for (const signal of signals) process.off(signal, interrupt);
    }
  }
  step('Verified scheduled production, improvement, A/B promotion, rollback and manual shutdown');
}

main().catch(error => {
  console.error('Studio qualification failed during ' + stage + '. Private diagnostics suppressed.');
  const frames = error.stack?.match(/colony_studio_live[.]cjs:[0-9]+:[0-9]+/g);
  if (frames) console.error(frames.slice(0, 4).join(' '));
  process.exitCode = 1;
});
