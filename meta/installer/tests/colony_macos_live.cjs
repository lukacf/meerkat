// Run only on an ephemeral host with an authenticated, unpacked candidate.
// The Actions workflow verifies the exact build and prepares the macOS test viewer.
// Linux rehearsal uses a private GIO desktop, as in colony_guide_live.cjs.
// On Linux, COLONY_LIVE_CONFIG can select an existing Anthropic team config.
// COLONY_GUIDE_CONFIG defaults to the same file and COLONY_GUIDE_BINDING to
// global:live. The host alone interprets those files and resolves credentials.
// Never record URLs, request bodies, page text, screenshots or exception data.
'use strict';

const fs = require('node:fs');
const { join, resolve, isAbsolute } = require('node:path');
const { spawn, execFileSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { once } = require('node:events');
const { createRequire } = require('node:module');
const { fileURLToPath, pathToFileURL } = require('node:url');
const { setTimeout: delay } = require('node:timers/promises');
const net = require('node:net');

const key = process.env.OPENAI_API_KEY;
delete process.env.OPENAI_API_KEY;
const runningAddition = process.env.COLONY_RUNNING_ADDITION === '1';
// Opt into three more paid turns on hosts with running Finder support.
const runningFinder = process.env.COLONY_RUNNING_FINDER === '1';
const slackSetup = process.env.COLONY_RUNNING_SLACK_SETUP === '1';
const config = process.platform === 'linux' && !process.env.GITHUB_ACTIONS && process.env.COLONY_LIVE_CONFIG;
const provider = config ? 'anthropic' : 'openai';
const model = config ? 'claude-opus-5-5' : 'gpt-6.1-sol';
const endpoint = 'https://learn.microsoft.com/api/mcp';
const operation = 'microsoft_docs_search';
// Same reviewed tool as test_colony_native.py. A changed definition needs human review.
const definition = '3a459423980a2de9e2ab05f526450ac53d56a3516cc0747f37f4bc9a16af325a';
const query = 'AzureFunctions';
const mac = process.platform === 'darwin';
const brief = `Design a local ${mac ? 'macOS' : 'Linux'} colony for me, a developer. I want a private Azure Functions
briefing in Meta Console with local history. Before proposing a plan ask me exactly one question about the format.`;
const refine = `A two-sentence brief with a Microsoft Learn source link. Make this a portable read-only team
for this computer, project learn-brief. Use exactly two fixed members, a researcher and an editor, both
on ${provider} ${model}. One plain workflow, briefing, with two steps: the researcher must use its connected
Microsoft Learn read on every run to check Azure Functions, then the editor must verify the researcher's
evidence and draft the brief with its link. If unavailable report missing evidence. I alone will set up
the daily schedule after deployment. The researcher has exactly one optional operator-reviewed service
read (may_request, documents.read, resource microsoft-learn, purpose check-docs). I will configure and
grant it separately. No required services, other tools, publishing, external communications or writes.
I confirm these choices. Please give me the final plan to review now.`;

let stage = 'preflight';
function step(name) {
  stage = name;
  console.log(name);
}
function check(ok) {
  if (!ok) throw Error('Check did not pass');
}
const button = (scope, name) => scope.getByRole('button', { name, exact: typeof name === 'string' });
const click = (scope, name) => button(scope, name).click();
const region = (page, name) => page.getByRole('region', { name, exact: true });
const label = (scope, name) => scope.getByLabel(name, { exact: true });
const dropdown = (scope, name) => scope.getByRole('combobox', { name, exact: true });
const dialog = page => page.getByRole('dialog', { name: 'Set up this colony' });

async function choosePort() {
  const server = net.createServer();
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  await new Promise(done => server.close(done));
  return port;
}

function desktop(root) {
  const env = { HOME: root, PATH: process.env.PATH, USER: process.env.USER,
    PYTHON_BIN: process.env.PYTHON_BIN, LANG: 'en_US.UTF-8' };
  if (mac) {
    check(process.arch === 'arm64' && process.env.GITHUB_ACTIONS === 'true');
    return { env, opened: join(process.env.RUNNER_TEMP, 'colony-opener/open') };
  }
  check(process.platform === 'linux');
  env.XDG_DATA_HOME = join(root, 'data');
  env.XDG_CONFIG_HOME = join(root, 'config');
  fs.mkdirSync(join(env.XDG_DATA_HOME, 'applications'), { recursive: true });
  fs.mkdirSync(env.XDG_CONFIG_HOME);
  fs.writeFileSync(join(env.XDG_CONFIG_HOME, 'mimeapps.list'),
    '[Default Applications]\ntext/html=Colony.desktop;\n');
  fs.writeFileSync(join(env.XDG_DATA_HOME, 'applications/Colony.desktop'),
    '[Desktop Entry]\nType=Application\nName=Colony\nMimeType=text/html;\nExec=' + root + '/receive %u\n');
  fs.writeFileSync(join(root, 'receive'),
    '#!/bin/sh\nset -eu\nprintf %s "$1" > "$HOME/next"\nmv "$HOME/next" "$HOME/open"\n', { mode: 0o700 });
  return { env, opened: join(root, 'open') };
}

async function enter(browser, home, port, opened, child) {
  for (let i = 0; !fs.existsSync(opened); i++) {
    check(i < 900 && child.exitCode === null && !child.signalCode);
    await delay(100);
  }
  const location = fs.readFileSync(opened, 'utf8');
  fs.unlinkSync(opened);
  const path = location.startsWith('file:') ? fileURLToPath(location) : location;
  const hash = createHash('sha256').update(home).digest('hex').slice(0, 32);
  const dir = join(fs.realpathSync('/tmp'), 'forge-' + process.getuid() + '-' + hash);
  const stat = fs.lstatSync(path);
  check(stat.isFile() && stat.uid === process.getuid() && !(stat.mode & 0o077));
  check(path.endsWith('.html') && fs.realpathSync(join(path, '..')) === dir);
  const page = await browser.newPage({ viewport: { width: 1440, height: 1024 } });
  page.setDefaultTimeout(60000);
  const origin = 'http://127.0.0.1:' + port;
  const [response] = await Promise.all([
    page.waitForResponse(r => r.url() === origin + '/api/colony/session' && r.request().method() === 'POST'),
    page.goto(pathToFileURL(path).href),
  ]);
  check(response.ok() && new URL(page.url()).origin === origin);
  return page;
}

// Only observe the replies caused by user controls. No synthetic API requests.
async function action(page, name, kind, scope = dialog(page)) {
  const [response] = await Promise.all([
    page.waitForResponse(r => {
      if (r.request().method() !== 'POST' || !/\/api\/guide\/[^/]+\/colony$/.test(new URL(r.url()).pathname)) return false;
      const body = r.request().postDataJSON();
      return (body.command?.action ?? body.action) === kind;
    }, { timeout: kind === 'finder_query' ? 120000 : 60000 }),
    click(scope, name),
  ]);
  if (!response.ok()) console.log('Colony HTTP', response.status());
  check(response.ok());
  const value = await response.json();
  check(!value.error && !value.result?.error);
  // Only a successful response verifies that the request's instance was current.
  if (kind === 'controls') {
    const { instance, sha256 } = response.request().postDataJSON();
    check(instance && sha256);
    return { ...value, instance, sha256 };
  }
  return value;
}

async function guide(page) {
  step(config ? 'Verify the host-selected Guide model' : 'Configure the Guide with a separate local key');
  const draft = page.locator('#setup-message');
  await draft.fill(brief);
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
  check(await draft.inputValue() === brief);
  // Bound paid Guide turns, even if it keeps asking follow-up questions.
  for (let turn = 0; turn < 3; turn++) {
    step(turn ? 'Refine the plan and verify the proposed scope' : 'Describe the briefing and wait for the Guide');
    if (turn) await draft.fill(refine);
    const [accepted] = await Promise.all([
      page.waitForResponse(r => /^\/api\/guide\/[^/]+\/respond$/.test(new URL(r.url()).pathname)),
      page.locator('#setup-send').click(),
    ]);
    console.log('Guide HTTP', accepted.status());
    check([200, 202].includes(accepted.status()));
    let state = await accepted.json();
    // A synchronous 200 is the saved state without an operation receipt.
    // For a 202 wait for the browser's own poll of the same request.
    if (accepted.status() === 202) {
      const id = state.id, request = state.operation?.request_id;
      check(id && request);
      if (state.operation.status === 'running') {
        console.log('Guide operation running');
        const reply = await page.waitForResponse(async r => {
          if (new URL(r.url()).pathname !== '/api/guide/' + id) return false;
          if (!r.ok()) return true;
          const observed = await r.json();
          return observed.operation?.request_id === request && observed.operation.status !== 'running';
        }, { timeout: 300000 });
        console.log('Guide poll HTTP', reply.status());
        check(reply.ok());
        state = await reply.json();
      }
      if (['completed', 'failed', 'interrupted'].includes(state.operation?.status))
        console.log('Guide operation', state.operation.status);
      check(state.operation?.status === 'completed');
    }
    check(state.id && Number.isSafeInteger(state.version));
    if (!turn || !state.proposal || state.question ||
        !(state.status === 'review' || (state.status === 'refining' && state.readiness?.context_ready &&
          state.readiness?.decision_blockers?.length === 0))) continue;
    const plan = state.proposal;
    if (plan.agent_classes?.length !== 2 || plan.flows?.length !== 1 || plan.flows[0].steps.length !== 2 ||
        !plan.agent_classes.every(a => a.provider === provider && a.model === model && a.tools.read_only)) continue;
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

async function services(page) {
  step('Review the two members and the single optional read');
  const plan = await action(page, 'Review team and services', 'plan');
  const team = JSON.parse(plan.team);
  check(plan.status === 'review' && team.roster.length === 2 && !team.requirements.needs.length);
  check(team.requirements.may_request.length === 1 && team.requirements.may_request[0].effect === 'read');
  check(plan.services.required.length === 0 && plan.services.optional.length === 1);
  const read = plan.services.optional[0];
  check(read.resource === 'microsoft-learn' && read.operation === 'documents.read');
  if (runningAddition) {
    step('Leave the optional read unconfigured until after deployment');
    const skipped = await action(page, 'Continue without optional sources', 'skip');
    check(skipped.services.ready && !skipped.services.destination_sha256);
    return { team, read, digest: plan.sha256, pin: null };
  }
  const setup = region(page, 'Service setup');
  await dropdown(setup, 'Source').selectOption('public');
  await label(setup, 'Public HTTPS MCP endpoint').fill(endpoint);
  await inspectRead(page, setup);
  const prepared = await action(page, 'Review service access', 'prepare');
  const { review } = prepared.result;
  check(review.http_reads.length === 1 && !review.startup_http_reads?.length);
  const source = review.http_reads[0];
  check(source.member === read.member && source.url === endpoint && source.raw_operation === operation &&
    source.public_definition_sha256 === definition && !source.account && !source.public_search &&
    Object.keys(source.public_arguments).length === 1 && source.public_arguments.query === query);
  check(/^[a-z0-9-]+$/.test(review.project));
  const approval = region(page, 'Service access review');
  await label(approval, 'Type ' + review.project + ' to approve this service setup').fill(review.project);
  step('Approve only the fixed public read source');
  const approved = await action(page, 'Approve service setup', 'authorize');
  check(approved.services.ready && approved.services.destination_sha256 === prepared.result.destination_sha256);
  return { team, read, digest: plan.sha256, pin: approved.services.destination_sha256 };
}

async function askFinder(page, setup, name, kind, need, verify) {
  step('Review Finder disclosure for ' + kind);
  const panel = region(setup, name);
  await click(panel, name);
  await label(panel, 'Public request').fill(need);
  await dropdown(panel, 'Finder model').selectOption(model);
  const { finder } = await action(page, 'Review Finder request', kind, panel);
  check(finder.need === need && finder.model === model && finder.provider === provider && verify(finder));
  const review = region(panel, 'Finder request review');
  await review.getByText(need, { exact: true }).waitFor();
  return action(page, 'Send to model', 'finder_query', review);
}

async function inspectRead(page, setup) {
  await label(setup, 'Type inspect learn.microsoft.com to allow this connection').fill('inspect learn.microsoft.com');
  step('List Microsoft Learn tools and verify the reviewed search definition');
  const listing = await action(page, 'List tools at learn.microsoft.com', 'discover');
  const need = 'Search Microsoft Learn documentation for the exact query AzureFunctions';
  if (runningFinder) {
    const { lead } = await askFinder(page, setup, 'Help me choose an operation', 'finder_select', need,
      row => row.mode === 'select' && row.url === endpoint && listing.operations.includes(operation) &&
        JSON.stringify(row.operations) === JSON.stringify(listing.operations));
    check(lead.operation === operation);
    await click(setup, 'Copy operation name');
    check(await dropdown(setup, 'Operation reported by the server').inputValue() === operation);
  } else await dropdown(setup, 'Operation reported by the server').selectOption(operation);
  const reply = await action(page, runningAddition ? 'Preview tool definition' : 'Review tool definition', 'inspect');
  const result = runningAddition ? reply : reply.result;
  check(result.url === endpoint && result.operation === operation && result.definition_sha256 === definition);
  if (runningFinder) {
    const reply = await askFinder(page, setup, 'Help me draft arguments', 'finder_draft', need,
      row => row.mode === 'draft' && row.operation === operation && row.definition_sha256 === definition &&
        JSON.stringify(JSON.parse(row.input_schema_json)) === JSON.stringify(result.input_schema));
    check(JSON.stringify(reply.public_arguments) === JSON.stringify({ query }));
    await click(setup, 'Fill public arguments');
    check(await label(setup, 'Name').inputValue() === 'query' && await label(setup, 'Value').inputValue() === query);
  } else {
    await click(setup, 'Add argument');
    await label(setup, 'Name').fill('query');
    await label(setup, 'Value').fill(query);
  }
  await setup.getByRole('checkbox', { name: /I verified that this operation is read-only/ }).check();
}

// The running host must keep the original instance. Only the exact registry
// listing, reviewed definition and fixed argument may enter a separate grant.
async function addRunningRead(page, read, before) {
  step('Find the Microsoft Learn server for the missing read on the running host');
  check(before.live_public_reads && before.missing_reads.length === 1 && !before.reads.length);
  const setup = region(page, 'Optional reads awaiting setup');
  if (runningFinder) {
    check(before.finder_models.includes(model) && before.finder_providers[model] === provider);
    const { keywords } = await askFinder(page, setup, 'Suggest registry keywords', 'finder_preview',
      'Find the Microsoft Learn documentation server', row => row.mode === 'keywords');
    check(keywords.includes('microsoft-learn'));
    await click(setup, 'Copy “microsoft-learn” to registry search');
    check(await label(setup, 'Public keyword').inputValue() === 'microsoft-learn');
  } else {
    await setup.getByText('Find a public server or package', { exact: true }).click();
    await label(setup, 'Public keyword').fill('microsoft-learn');
  }
  const listing = await action(page, /^Search public registry for /, 'registry', setup);
  check(listing.listings.some(row => row.name === 'com.microsoft/microsoft-learn-mcp' && row.endpoint === endpoint));
  const entry = setup.locator('div').filter({ has: page.getByText('com.microsoft/microsoft-learn-mcp', { exact: true }) });
  await entry.getByText(endpoint, { exact: true }).waitFor();
  await click(entry, 'Keep for setup');
  await setup.getByText('Inspect tools and add a public read', { exact: true }).click();
  await inspectRead(page, setup);
  const { details } = await action(page, 'Review public read for ' + read.member, 'add_public_read', setup);
  check(details.operation === 'add_public_read' && details.member === read.member &&
    details.read_operation === read.operation && details.resource === read.resource && details.purpose === read.purpose &&
    details.url === endpoint && details.raw_operation === operation && details.definition_sha256 === definition &&
    details.arguments_json === JSON.stringify({ query }) && details.result_kib === '16' && details.tool);
  const current = await confirm(page, 'Add public read');
  check(current.instance === before.instance && current.reads[0].tool === details.tool && !current.reads[0].active.length);
  return current;
}

// Exercise an additional scope from a real workflow result. This disposable
// registration never receives a secret, opens a login or contacts Slack.
async function checkNewSlackRead(page, prior) {
  step('Configure a new Slack scope from the completed workflow without signing in');
  check(prior.live_account_reads && prior.live_slack_available && prior.reads.length === 1);
  const output = await action(page, 'View results', 'run_results', region(page, 'Recent workflow runs'));
  // A structured request has its own review. Use a plain result for the
  // operator's independent addition, without interpreting model prose.
  const plain = output.outputs.find(row => !row.access_request && !row.proposed_read && !row.missing_read);
  check(plain && plain.member);
  const { member } = plain;
  const panel = dialog(page).getByRole('group', { name: 'Services for ' + member, exact: true });
  await panel.locator(':scope > summary').click();
  await label(panel, 'Operation').fill('messages.read');
  await label(panel, 'Resource').fill('release-updates');
  await label(panel, 'Purpose').fill('check-dates');
  await panel.locator("summary").filter({ hasText: /^Find a public server/ }).click();
  await label(panel, 'Public keyword').fill('slack');
  await click(panel, 'Use built-in Slack channel history');
  const form = panel.locator('details[aria-label="Account service setup"]');
  check(await dropdown(form, 'Source').inputValue() === 'slack');
  for (const [name, value] of [
    ['Registered callback port', '3118'], ['Slack app ID', 'AEXAMPLE'], ['Slack client ID', '123.456'],
    ['Slack workspace ID', 'TWORK'], ['Your Slack member ID', 'UREADER'],
    ['Public Slack channel ID', 'CNEWS'], ['Message limit (1–100)', '30'],
  ]) await label(form, name).fill(value);
  await form.getByRole('checkbox', { name: /I verified the app, account and callback URL/ }).check();
  const { details } = await action(page, 'Review account read for ' + member, 'add_account_read', form);
  check(details.member === member && details.url === 'https://mcp.slack.com/mcp' &&
    details.raw_operation === 'slack_read_channel' && details.slack.browser_prompt &&
    details.account === 'TWORK:UREADER' && details.arguments_json === '{"channel_id":"CNEWS","limit":30}');
  const review = region(page, 'Host review');
  await review.getByText('http://127.0.0.1:3118/mcp/oauth/callback', { exact: true }).waitFor();
  await review.getByText('channels:history', { exact: true }).waitFor();
  const saved = await action(page, 'Add account read', 'confirm', review);
  check(saved.message.includes('Review Slack secret setup'));
  async function signedOut() {
    const state = await action(page, 'Refresh', 'controls', region(page, 'Workflows, schedules and access'));
    const slack = state.reads.find(row => row.tool === details.tool);
    check(state.reads.length === 2 && state.reads.every(row => !row.active.length) &&
      slack.identity === member && slack.resource === 'release-updates' && slack.live_account &&
      slack.account_phase === 'authorization_required' && slack.can_set_slack && slack.slack_prompt);
    await button(page, 'Review Slack secret setup').waitFor();
    return state.instance;
  }
  check(await signedOut() === prior.instance);
  step('Restart with the additional scope and verify the protected setup is still pending');
  await stop(page);
  // The first restart returned from My deployments to the verified team.
  // Stopping again already shows the team's model and service controls.
  const restart = await action(page, 'Review team and services', 'plan');
  const [live] = restart.services.live_reads;
  check(restart.sha256 === prior.sha256 && restart.services.ready && restart.services.live_reads.length === 1 &&
    live.member === member && live.tool === details.tool && live.operation === 'messages.read' &&
    live.resource === 'release-updates' && live.purpose === 'check-dates' &&
    restart.services.optional.length === 1 && restart.services.optional[0].resource === 'microsoft-learn');
  const launch = await action(page, 'Deploy', 'deploy');
  check(launch.status === 'starting');
  await button(page, 'Open in Meta Console').waitFor({ timeout: 180000 });
  check(await signedOut() !== prior.instance);
}

async function observe(page) {
  const state = await action(page, 'Refresh', 'controls', region(page, 'Workflows, schedules and access'));
  check((runningAddition && state.reads.length === 0 && state.missing_reads?.length === 1) ||
    (state.reads.length === 1 && state.reads[0].complete && state.reads[0].gated));
  check(state.runs_complete && Object.keys(state.workflows).length === 1);
  return state;
}

async function deploy(page) {
  const launch = await action(page, 'Deploy', 'deploy');
  check(launch.status === 'starting');
  await button(page, 'Open in Meta Console').waitFor({ timeout: 180000 });
  return observe(page);
}

async function stop(page) {
  await click(page, 'Stop colony');
  const stop = await action(page, 'Confirm stop', 'stop');
  check(stop.status === 'stopping');
  await dialog(page).getByText('This colony is stopped.', { exact: true }).waitFor({ timeout: 120000 });
}

async function manage(page) {
  await click(page, 'My deployments');
  await click(page, 'Manage colony');
  await button(page, 'Open in Meta Console').waitFor();
  return observe(page);
}

async function confirm(page, name) {
  const reply = await action(page, name, 'confirm', region(page, 'Host review'));
  check(reply.message);
  return observe(page);
}

async function grantAndSchedule(page, read, before) {
  step('Review and grant this member ten minutes of public access');
  const access = before.reads[0];
  check(!access.active.length && access.identity === read.member && access.tool === read.tool);
  check(access.public_read.url === endpoint && access.public_read.raw_operation === operation &&
    access.public_read.public_definition_sha256 === definition && access.public_read.public_arguments.query === query);
  check(!before.runs.length && !before.schedules.length);
  const offer = await action(page, 'Review 10-minute grant', 'review');
  check(offer.details.operation === 'grant' && !offer.details.grant_window &&
    offer.details.read.identity === read.member && offer.details.read.tool === read.tool);
  const start = Date.now();
  const granted = await confirm(page, 'Grant access');
  const [grant] = granted.reads[0].active;
  check(granted.reads[0].active.length === 1 && grant.grant_id &&
    grant.expires_at_ms >= start + 599000 && grant.expires_at_ms <= Date.now() + 601000);

  step('Schedule the two-step workflow using the host UTC review');
  const form = region(page, 'Daily schedules');
  const due = new Date(Date.now() + 150000);
  due.setUTCSeconds(0, 0);
  const time = due.toISOString().slice(11, 16);
  await dropdown(form, 'Time zone').selectOption('UTC');
  await label(form, 'Daily start time').fill(time);
  const message = `Researcher, call ${read.tool} with no arguments now. Editor, cite a returned learn.microsoft.com link.`;
  await form.locator('textarea').fill(message);
  const { details } = await action(page, 'Review daily schedule', 'daily');
  check(details.operation === 'daily' && details.time === time && details.timezone === 'UTC');
  check(JSON.parse(details.effective_params_json).text === message);
  // The host returns steps in definition order. Follow the dependency,
  // even if the editor sorts before the researcher.
  check(details.steps.length === 2);
  const researcher = details.steps.find(s => s.member === read.member);
  const editor = details.steps.find(s => s.member !== read.member);
  check(researcher && editor && researcher.receives_outputs_from.length === 0);
  check(editor.receives_outputs_from.length === 1 && editor.receives_outputs_from[0] === researcher.step);
  const scheduled = await confirm(page, 'Schedule daily run');
  const [schedule] = scheduled.schedules;
  check(scheduled.schedules.length === 1 && schedule.current && schedule.phase === 'active' &&
    Date.parse(schedule.next_due_at_utc) === due.getTime() && !scheduled.runs.length);
  return { grant, schedule, due };
}

async function results(page, saved) {
  step('Verify the scheduled run, both member replies and a successful public read');
  for (;;) {
    const current = await observe(page);
    check(current.runs.length <= 1 && current.schedules[0].id === saved.schedule.id);
    const [run] = current.runs;
    if (run?.completed_at) {
      check(run.status === 'completed' && run.flow === saved.schedule.flow &&
        Date.parse(run.created_at) >= saved.due.getTime() - 1000);
      const result = await action(page, 'View results', 'run_results', region(page, 'Recent workflow runs'));
      check(result.run_id === run.run_id && result.outputs.length === 2 && result.outputs.every(row => row.text.trim()));
      check(result.outputs.some(row => /https:\/\/learn\.microsoft\.com\//.test(row.text)));
      await button(page, 'Hide results').waitFor();
      const history = await action(page, 'Check recent reads', 'recent_public_reads');
      check(history.reads.some(item => item.tool === current.reads[0].tool && item.returned_bytes > 0));
      await region(page, 'Recent public reads').getByText(/UTF-8 bytes/).first().waitFor();
      return run.run_id;
    }
    check(Date.now() < saved.grant.expires_at_ms - 90000);
    await delay(4000);
  }
}

async function shutdown(page, exited) {
  await click(page, 'Quit Forge');
  await click(page, 'Confirm quit');
  check(await Promise.race([exited, delay(45000, -1, { ref: false })]) === 0);
  await page.close();
}

async function exercise(browser, binary, root) {
  const home = join(root, 'forge');
  const { env, opened } = desktop(root);
  const port = await choosePort();
  const args = ['serve', '--colony', '--port', String(port), '--home', home];
  if (config) {
    const guideFile = process.env.COLONY_GUIDE_CONFIG || config;
    check(isAbsolute(guideFile));
    args.push('--guide-host', guideFile, provider, model, process.env.COLONY_GUIDE_BINDING || 'global:live',
      '--colony-config', config);
  }
  const launch = () => {
    if (!mac) return spawn(binary, args, { env, cwd: root, stdio: 'ignore' });
    const viewer = resolve(__dirname, '../../scripts/colony-macos-live.py');
    return spawn(env.PYTHON_BIN, ['-I', '-B', '-S', viewer, 'launch', binary, ...args], {
      env: { ...env, RUNNER_ENVIRONMENT: process.env.RUNNER_ENVIRONMENT,
        GITHUB_REPOSITORY: process.env.GITHUB_REPOSITORY, RUNNER_TEMP: process.env.RUNNER_TEMP },
      cwd: root, stdio: 'ignore',
    });
  };
  let child, exited, page;
  async function start() {
    child = launch();
    exited = once(child, 'exit').then(([code]) => code, () => -1);
    page = await enter(browser, home, port, opened, child);
  }
  try {
    step('Launch the packaged Forge browser');
    await start();
    await guide(page);
    const reviewed = await services(page);
    step('Approve startup and verify the running host');
    const before = await deploy(page);
    step('Open the live Meta Console and verify both roster entries');
    const [admission] = await Promise.all([
      page.waitForResponse(r => r.request().method() === 'POST' && new URL(r.url()).pathname === '/admit'),
      click(page, 'Open in Meta Console'),
    ]);
    check(admission.status() >= 200 && admission.status() < 400);
    await page.waitForURL(url => url.hostname === '127.0.0.1' && url.port !== String(port) && url.pathname !== '/admit');
    check(new Set(reviewed.team.roster.map(member => member.identity)).size === 2);
    for (const member of reviewed.team.roster) {
      await page.getByTestId('sidebar-agent:' + member.identity).waitFor();
    }
    await page.close();

    step('Reopen Forge and reattach to the running colony');
    const reopened = launch();
    const exit = once(reopened, 'exit');
    page = await enter(browser, home, port, opened, child);
    check((await exit)[0] === 0);
    const attached = await manage(page);
    check(attached.instance === before.instance && attached.sha256 === reviewed.digest);
    const ready = runningAddition ? await addRunningRead(page, reviewed.read, attached) : attached;
    const read = runningAddition ? { ...reviewed.read, tool: ready.reads[0].tool } : reviewed.read;
    const saved = await grantAndSchedule(page, read, ready);

    step('Quit Forge before the scheduled occurrence and leave the host running');
    await click(page, 'Close review');
    await click(page.getByRole('dialog'), 'Close');
    await shutdown(page, exited);
    check(Date.now() < saved.due.getTime());
    await delay(saved.due.getTime() + 20000 - Date.now());
    const reopenedAt = Date.now();
    await start();
    const afterQuit = await manage(page);
    // A catch-up after reopening Forge is not evidence of background scheduling.
    check(afterQuit.runs.length === 1 && Date.parse(afterQuit.runs[0].created_at) < reopenedAt);
    check(afterQuit.instance === before.instance && afterQuit.reads[0].active[0].grant_id === saved.grant.grant_id);
    const run = await results(page, saved);

    step('Stop and restart the colony from the same reviewed team and service selection');
    await stop(page);
    await click(page, 'Review restart');
    const restart = await action(page, 'Review team and services', 'plan');
    check(restart.sha256 === reviewed.digest && restart.services.ready && restart.services.destination_sha256 === reviewed.pin);
    const restored = await deploy(page);
    check(restored.instance !== before.instance && restored.sha256 === reviewed.digest);
    check(restored.schedules.length === 1 && restored.schedules[0].id === saved.schedule.id &&
      restored.runs.length === 1 && restored.runs[0].run_id === run);
    check(restored.reads[0].active.length === 1 && restored.reads[0].active[0].grant_id === saved.grant.grant_id);

    step('Revoke the exact active Core grant and remove the restored schedule');
    const revoke = await action(page, /^Review revocation of grant /, 'review');
    check(revoke.details.operation === 'revoke' && revoke.details.grant_id === saved.grant.grant_id);
    const revoked = await confirm(page, /^Revoke access for grant /);
    check(!revoked.reads[0].active.length && Date.now() < saved.grant.expires_at_ms);
    const removal = await action(page, 'Review removal', 'unschedule');
    check(removal.details.id === saved.schedule.id);
    const removed = await confirm(page, 'Remove schedule');
    check(!removed.schedules.length && !removed.reads[0].active.length);
    if (slackSetup) await checkNewSlackRead(page, removed);
    step('Stop the colony and close Forge');
    await stop(page);
    if (!config) {
      await click(page, 'Remove key');
      await click(page, 'Confirm removal');
      await dialog(page).getByText('No key detected.', { exact: true }).waitFor();
    }
    await click(page, 'Close review');
    await click(page.getByRole('dialog'), 'Close');
    await shutdown(page, exited);
  } finally {
    if (child?.exitCode === null && !child.signalCode) {
      child.kill('SIGTERM');
      await Promise.race([exited, delay(20000, null, { ref: false })]);
      if (child.exitCode === null && !child.signalCode) child.kill('SIGKILL');
    }
  }
}

async function main() {
  const [flag, binary] = process.argv.slice(2);
  check(!(runningFinder || slackSetup) || runningAddition);
  check(process.argv.length === 4 && flag === '--paid' && (config ? isAbsolute(config) : key?.trim()) && isAbsolute(binary));
  process.umask(0o077);
  const { chromium } = createRequire(resolve(__dirname, '../../console/package.json'))('playwright');
  const root = fs.realpathSync(fs.mkdtempSync('/tmp/forge-colony-live-'));
  let browser;
  try {
    browser = await chromium.launch({ headless: true, executablePath: mac ? undefined : process.env.CHROME });
    await exercise(browser, fs.realpathSync(binary), root);
  } finally {
    await browser?.close();
    // On failure a detached host may outlive Forge. Only target a native
    // browser host launched with this random, private state directory.
    const processes = execFileSync('/bin/ps', ['-axww', '-o', 'pid=,command='], { encoding: 'utf8' });
    for (const row of processes.split('\n')) {
      const match = row.match(/^\s*(\d+) .*\/meerkat-colony browser-host /);
      if (match && row.includes('--state-dir ' + root + '/.local/state/meerkat/portable-teams/')) {
        const pid = Number(match[1]);
        try {
          process.kill(pid, 'SIGTERM');
          for (let i = 0; i < 200; i++) {
            await delay(100);
            process.kill(pid, 0);
          }
          throw Error('Host did not exit before cleanup');
        } catch (error) {
          if (error.code !== 'ESRCH') throw error;
        }
      }
    }
    fs.rmSync(root, { recursive: true, force: true });
  }
  step('Verified the real scheduled briefing, restart and revocation');
}

main().catch(error => {
  console.error('Live colony check failed during ' + stage + '. Private diagnostics suppressed.');
  const frames = error.stack?.match(/colony_macos_live[.]cjs:[0-9]+:[0-9]+/g);
  if (frames) console.error(frames.slice(0, 4).join(' '));
  process.exitCode = 1;
});
