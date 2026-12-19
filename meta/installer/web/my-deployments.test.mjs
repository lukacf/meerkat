import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { deploymentSetups, readDeploymentSummary, readDeploymentSummaries } from './my-deployments.mjs';
import { loadTestModule } from './test-support/bundle.mjs';

const setup = { id: '11111111-1111-4111-8111-111111111111', name: 'Reading team' };
const local = { guide_id: setup.id, deployment_id: 'local-install', build_id: 'accepted-build',
  destination: '/home/fixture/reading', status: 'stopped' };
const send = value => async url => url.endsWith('/deployment') ? value : null;

test('overview rejects a foreign receipt and never displays its destination', async () => {
  const rows = await readDeploymentSummary(setup, send({ ...local, guide_id: 'other', destination: 'private-canary' }));
  assert.equal(rows.length, 1); assert.equal(rows[0].unknown, true);
  assert.doesNotMatch(JSON.stringify(rows), /private-canary/);
});
test('absence, failed reads and verified stopped receipt remain distinct', async () => {
  assert.deepEqual(await readDeploymentSummary(setup, send(null)), []);
  const failures = await readDeploymentSummary(setup, async () => { throw new Error('unavailable'); });
  assert.equal(failures.length, 3); assert.ok(failures.every(row => row.status === 'Status unknown'));
  const rows = await readDeploymentSummary(setup, send(local));
  assert.match(rows[0].status, /stopped/); assert.match(rows[0].removal, /no generic uninstall/);
  assert.equal((await readDeploymentSummary(setup, send({ ...local, status: 'mystery' })))[0].unknown, true);
});
test('setup enumeration rejects duplicates and malformed identities instead of hiding records', () => {
  assert.deepEqual(deploymentSetups({ setups: [setup] }), [setup]);
  for (const setups of [[setup, setup], [{ ...setup, id: '../someone-else' }], null])
    assert.throws(() => deploymentSetups({ setups }));
});
test('bounded enumeration stops queued work and suppresses late results after view retirement', async () => {
  const controller = new AbortController(), pending = [], published = [];
  let calls = 0;
  const work = readDeploymentSummaries(Array.from({ length: 12 }, (_, i) => ({ ...setup, id: String(i) })),
    () => { calls++; return new Promise(resolve => pending.push(resolve)); }, controller.signal,
    (...args) => published.push(args));
  assert.equal(calls, 9); controller.abort(); pending.forEach(resolve => resolve(null));
  await work; assert.equal(calls, 9); assert.deepEqual(published, []);
});

const require = createRequire(import.meta.url), React = require('react'), { act } = React;
const { JSDOM } = createRequire(resolve(fileURLToPath(new URL('.', import.meta.url)), '../../console/package.json'))('jsdom');
const { MyDeployments } = await loadTestModule('my-deployments.jsx', { loader: { '.css': 'empty' } });
async function mounted(read, verify, browserColony = false) {
  const dom = new JSDOM('<button id="opener">My deployments</button><div id="root"></div>', { url: 'http://offline.test/' });
  if (browserColony) {
    dom.reconfigure({ url: 'http://127.0.0.1:4010/' });
    dom.window.sessionStorage.setItem('forge.colony.session', 'z'.repeat(43));
  }
  dom.window.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  dom.window.HTMLDialogElement.prototype.close = function () { this.open = false; };
  const calls = [], opened = [];
  const values = { window: dom.window, document: dom.window.document, navigator: dom.window.navigator,
    HTMLElement: dom.window.HTMLElement, localStorage: dom.window.localStorage, IS_REACT_ACT_ENVIRONMENT: true,
    fetch: async (url, options = {}) => {
      calls.push({ url, method: options.method || 'GET' });
      const value = await read(url, options);
      return { ok: true, status: 200, json: async () => value };
    } };
  const previous = new Map(Object.keys(values).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  for (const [key, value] of Object.entries(values)) Object.defineProperty(globalThis, key, { configurable: true, value });
  const { createRoot } = require('react-dom/client'), root = createRoot(document.getElementById('root'));
  const settle = () => new Promise(resolve => setTimeout(resolve, 10));
  const button = text => [...document.querySelectorAll('button')].find(node => node.textContent === text);
  const click = async text => { assert.ok(button(text), text); await act(async () => { button(text).click(); await settle(); }); };
  function Harness() {
    const [open, setOpen] = React.useState(true);
    return open ? React.createElement(MyDeployments, { browserColony, Icon: () => null, onClose: () => setOpen(false),
      onOpenSetup: id => opened.push(id) }) : null;
  }
  try {
    document.getElementById('opener').focus();
    await act(async () => { root.render(React.createElement(Harness)); await settle(); });
    await verify({ document, calls, opened, click, button, settle });
  } finally {
    await act(async () => root.unmount()); dom.window.close();
    for (const [key, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor); else delete globalThis[key];
    }
  }
}

test('mounted overview requests all setups, exposes unknown status, and performs only reads', async () => {
  await mounted(async url => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url.endsWith('/remote-deployment')) throw new Error('offline');
    return url.endsWith('/deployment') ? local : null;
  }, async ({ document, calls, click }) => {
    assert.match(document.body.textContent, /Reading team/);
    assert.match(document.body.textContent, /Status unknown/);
    assert.doesNotMatch(document.body.textContent, /No recorded deployments/);
    assert.ok(calls.some(call => call.url === '/api/guide/list?include_all=true'));
    assert.ok(calls.every(call => call.method === 'GET'));
    await click('Close'); assert.equal(document.querySelector('dialog') === null, true);
    assert.equal(document.activeElement.id, 'opener');
  });
});
test('closing during setup read discards the response and does not mount action controls', async () => {
  let release;
  await mounted(async url => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === `/api/guide/${setup.id}`) return new Promise(resolve => { release = resolve; });
    return url.endsWith('/deployment') ? local : null;
  }, async ({ document, calls, click, settle }) => {
    await click('Open and manage'); await click('Close');
    await act(async () => { release({ id: setup.id, version: 1 }); await settle(); });
    assert.equal(document.querySelector('dialog') === null, true); assert.ok(calls.every(call => call.method === 'GET'));
  });
});
test('management detail reuses lifecycle controls without offering a fresh installation', async () => {
  await mounted(async url => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === `/api/guide/${setup.id}`) return { id: setup.id, version: 1, status: 'ready', blueprint: {
      project: { name: setup.name }, target: 'linux', agent_classes: [], topology: { mode: 'hub' } } };
    return url.endsWith('/deployment') ? local : null;
  }, async ({ document, calls, click, button, settle }) => {
    await click('Open and manage'); await act(settle);
    assert.ok(document.querySelector('[aria-label="Installation and operation"]'));
    assert.ok(button('Start installed application'));
    assert.doesNotMatch(document.body.textContent, /What to install|Install into another folder|Install on this computer/);
    assert.ok(calls.every(call => call.method === 'GET'));
    await click('All my deployments'); assert.match(document.body.textContent, /Reading team/);
  });
});

test('management detail retains Stop and exact cloud removal confirmation', async () => {
  const operation = '22222222-2222-4222-8222-222222222222';
  const cloud = { protocol: 1, guide_id: setup.id, operation_id: operation, account: 'fixture@example.test',
    status: 'blocked', phase: 'checking', detail: 'Fixture cloud receipt', vm_verified: false,
    application_installed: false, application_status: 'not-installed', resume_required: false,
    binding: { guide_id: setup.id, guide_version: 1, build_id: 'accepted-build',
      source_digest: 'a'.repeat(64), blueprint_hash: 'b'.repeat(64), package_sha256: 'c'.repeat(64) },
    destination: { project: 'fixture-project', zone: 'europe-west1-b', instance: 'fixture-reading',
      machine_type: 'e2-medium', disk_gb: 30, console_port: 18088 } };
  await mounted(async url => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === `/api/guide/${setup.id}`) return { id: setup.id, version: 1, status: 'ready',
      blueprint: { project: { name: setup.name }, target: 'gcp', agent_classes: [], topology: { mode: 'hub' } } };
    if (url.includes('/gcp-deployment')) return cloud;
    return url.endsWith('/deployment') ? { ...local, status: 'running' } : null;
  }, async ({ document, calls, click, button, settle }) => {
    await click('Open and manage'); await act(settle);
    assert.ok(button('Stop application'));
    await click('Remove cloud computer...');
    const confirmation = button('Remove VM, disk and access rule');
    assert.ok(confirmation); assert.equal(confirmation.disabled, true);
    const removal = document.querySelector('[aria-label="Remove original cloud resources"]');
    assert.match(removal.textContent, /fixture-reading/);
    assert.match(removal.textContent, /permanently deletes/);
    assert.equal(removal.querySelectorAll('[data-removal-resource]').length, 3);
    await act(async () => { removal.querySelector('input[type="checkbox"]').click(); await settle(); });
    assert.equal(confirmation.disabled, false);
    await click('Keep cloud resources');
    assert.ok(calls.every(call => call.method === 'GET'));
  });
});

test('only the exact missing-selection response establishes absence; other404 and409 failures stay unknown', async () => {
  const missing = (message, status = 404) => Object.assign(new Error(message), { status });
  const rows = await readDeploymentSummary(setup, async url => {
    if (url.endsWith('/remote-deployment')) throw missing('No remote installation is selected for this setup.');
    if (url.endsWith('/deployment')) throw missing('No local deployment has been started for this setup.');
    return null;
  });
  assert.deepEqual(rows, []);
  for (const error of [missing('Not found'), missing('The saved selection could not be read.', 409),
    missing('No local deployment has been started for this setup.', 503)]) {
    const unknown = await readDeploymentSummary(setup, async url => {
      if (url.endsWith('/deployment')) throw error;
      return null;
    });
    assert.equal(unknown[0].receiptKnown, false);
    assert.equal(unknown[0].unknown, true);
  }
});
test('an unreadable overview opens an explicit failure state and refresh can establish absence without commands', async () => {
  let unavailable = true;
  await mounted(async url => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === `/api/guide/${setup.id}`) return { id: setup.id, version: 1 };
    if (unavailable) throw new Error('offline');
    return null;
  }, async ({ document, calls, click, button }) => {
    assert.equal(button('Open and manage') === undefined, true);
    await click('Check deployment records');
    assert.match(document.body.textContent, /Some deployment records could not be checked/);
    assert.equal(document.querySelector('[aria-label="Installation and operation"]') === null, true);
    unavailable = false;
    await click('Refresh deployment records');
    assert.match(document.body.textContent, /No saved deployments/);
    assert.doesNotMatch(document.body.textContent, /Some deployment records could not be checked/);
    assert.ok(calls.every(call => call.method === 'GET'));
  });
});

test('receipt-read authentication failures remain authoritative while ordinary permission failures stay unknown', async () => {
  for (const failure of [Object.assign(new Error('Sign in'), { status: 401 }),
    Object.assign(new Error('Sign in'), { status: 403, code: 'sign_in_required' })]) {
    await assert.rejects(readDeploymentSummary(setup, async url => {
      if (url.endsWith('/deployment')) throw failure;
      return null;
    }), error => error === failure);
  }
  const denied = await readDeploymentSummary(setup, async url => {
    if (url.endsWith('/deployment')) throw Object.assign(new Error('Forbidden'), { status: 403 });
    return null;
  });
  assert.equal(denied[0].unknown, true);
});

test('an earlier colony revision can be managed without deploying the latest guide', async () => {
  const previous = { version: 2, sha256: 'a'.repeat(64) };
  const base = `/api/guide/${setup.id}`;
  const management = base + '/colony?' + new URLSearchParams({ ...previous, view: 'deployment' });
  const commands = [];
  let crashed = false;
  await mounted(async (url, options) => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === base) return { id: setup.id, version: 7 };
    if (url === base + '/colony' && !options.body) return { deployments: [previous] };
    if (url === management)
      return crashed ? { ...previous, status: 'unconfirmed' } : { ...previous, status: 'running', instance: 'old' };
    if (options.body) {
      commands.push(JSON.parse(options.body));
      if (crashed) throw new Error("Host no longer running");
      return { reads: [], schedules: [], workflows: {} };
    }
    return null;
  }, async ({ document, calls, click, button, settle, opened }) => {
    assert.match(document.body.textContent, /Local colony · Revision 2/);
    assert.ok(!button('Open and manage'));
    assert.equal(commands.length, 0);
    await click('Manage colony');
    await act(settle);
    assert.ok(button('Open in Meta Console'));
    assert.ok(!button('Deploy'));
    assert.deepEqual(commands, [{ ...previous, instance: 'old', action: 'control', command: { action: 'controls' } }]);
    crashed = true;
    await click('Refresh');
    await act(settle);
    assert.match(document.body.textContent, /host did not confirm shutdown/);
    assert.doesNotMatch(document.body.textContent, /Your colony is running/);
    assert.ok(button('Check status'));
    assert.ok(!button('Open in Meta Console') && !button('Stop colony'));
    assert.match(document.body.textContent, /different colony/i);
    assert.ok(!button('Review restart') && !button('Resume setup review') && !button('Deploy'));
    assert.deepEqual(commands.map(row => row.command.action), ['controls', 'controls']);
    await click('Close review');
    await click('Manage colony');
    await click('Open latest setup');
    assert.deepEqual(opened, [setup.id]);
    assert.ok(calls.filter(call => call.url.startsWith(base + '/colony?')).every(call => call.url === management));
    assert.ok(!calls.some(call => call.url === '/api/blueprint/validate'));
  }, true);
});

for (const { name, pending, mismatch } of [
  { name: 'a stopped deployment resumes its pending review after validating the saved team', pending: true },
  { name: 'a stopped deployment without a pending review returns to model access before restart' },
  { name: 'a different compiled team cannot resume the selected deployment review', pending: true, mismatch: true },
]) test(name, async () => {
  const blueprint = { project: { name: setup.name, slug: 'reading' }, target: 'linux',
    topology: { mode: 'hub', entrypoint: 'lead:main' }, flows: [], connections: [],
    agent_classes: [{ id: 'lead', instances: 1, tools: { read_only: true } }] };
  const portable_team = JSON.stringify({ schema_version: 1, entrypoint: 'lead:main',
    definition_toml: '[mob]\nid = "reading"\n', roster: [{ identity: 'lead:main' }], edges: [],
    requirements: { schema_version: 1, project: 'reading', needs: [], may_request: [] } }, null, 2) + '\n';
  const portable_team_sha256 = createHash('sha256').update(portable_team).digest('hex');
  const selection = { version: 7, sha256: mismatch ? 'b'.repeat(64) : portable_team_sha256 };
  const base = `/api/guide/${setup.id}`, colony = base + '/colony';
  const management = colony + '?' + new URLSearchParams({ ...selection, view: 'deployment' });
  const review = colony + '?' + new URLSearchParams(selection);
  const providers = colony + '/providers?' + new URLSearchParams(selection);
  const validate = '/api/blueprint/validate', validations = [];
  await mounted(async (url, options) => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === base) return { id: setup.id, version: selection.version, status: 'ready', blueprint };
    if (url === colony && !options.body) return { deployments: [selection] };
    if (url === management) return { ...selection, status: 'stopped', ...(pending && { setup_pending: true }) };
    if (url === validate) {
      validations.push(JSON.parse(options.body));
      return { valid: true, local_team_browser: true, portable_team, portable_team_sha256 };
    }
    if (url === review) return pending ? { ...selection, status: 'review', review_id: 'pending-review',
      team: portable_team, services: { required: [], optional: [], servers: [], ready: true, authorized: true } }
      : { ...selection, status: 'stopped' };
    if (url === providers) return { ...selection, host_configured: true, providers: [] };
    return null;
  }, async ({ document, calls, click, button, settle }) => {
    await click('Manage colony');
    assert.deepEqual(calls.filter(call => call.url.startsWith(colony + '?')), [{ url: management, method: 'GET' }]);
    assert.ok(calls.every(call => call.method === 'GET'));
    assert.ok(!button('Deploy') && !button(pending ? 'Review restart' : 'Resume setup review'));
    const before = calls.length;
    await click(pending ? 'Resume setup review' : 'Review restart');
    await act(settle);
    assert.deepEqual(validations, [blueprint]);
    const expected = [{ url: base, method: 'GET' }, { url: validate, method: 'POST' }];
    if (!mismatch) expected.push({ url: review, method: 'GET' });
    if (!pending) expected.push({ url: providers, method: 'GET' });
    assert.deepEqual(calls.slice(before), expected);
    if (mismatch) {
      assert.match(document.querySelector('[role="alert"]').textContent, /could not verify.*saved team/i);
      assert.ok(!button('Deploy') && !button('Review team and services'));
    } else if (pending) {
      assert.match(document.querySelector('[aria-label="Colony members"]').textContent, /lead:main/);
      assert.ok(button('Cancel setup') && button('Deploy'));
    } else {
      assert.ok(button('Review team and services') && !button('Deploy'));
    }
  }, true);
});

test('a saved colony key without a deployment is removable only after explicit review of its current revision', async () => {
  const record = { provider: 'anthropic', sha256: '1'.repeat(64), revision: '2'.repeat(64) };
  const commands = [];
  await mounted(async (url, options) => {
    if (url.startsWith('/api/guide/list')) return { setups: [] };
    assert.equal(url, '/api/colony/saved-providers');
    assert.equal(options.headers['X-Forge-Colony'], 'z'.repeat(43));
    assert.equal(options.credentials, 'omit');
    if (options.body) {
      commands.push(JSON.parse(options.body));
      if (commands.length === 1) throw new Error('private-canary');
      return { saved: [] };
    }
    return { saved: [{ ...record, api_key: 'private-canary' }] };
  }, async ({ document, click, button }) => {
    await click('Check saved keys');
    assert.match(document.body.textContent, /Anthropic/);
    assert.ok(document.body.textContent.includes(record.sha256));
    assert.doesNotMatch(document.body.textContent, /private-canary|222222222/);
    await click('Remove saved key');
    assert.match(document.body.textContent, /keep their current key until stopped/);
    await click('Keep key');
    assert.deepEqual(commands, []);
    await click('Remove saved key');
    await click('Confirm removal');
    assert.match(document.body.textContent, /Removal was not confirmed/);
    assert.doesNotMatch(document.body.textContent, /private-canary/);
    assert.ok(!button('Confirm removal'));
    assert.deepEqual(commands, [{ ...record, remove: true }]);
    record.revision = '3'.repeat(64);
    await click('Check saved keys');
    await click('Remove saved key');
    await click('Confirm removal');
    assert.deepEqual(commands[1], { ...record, remove: true });
    assert.match(document.body.textContent, /No saved colony keys/);
  }, true);
});

for (const { title, manual, planned, lookup = false, keepPackage = false } of [
  { title: 'a member suggestion crosses stop and restart without sending a search' },
  { title: 'a member suggestion crosses stop and restart with a separately chosen registry address', lookup: true },
  { title: 'a member suggestion carries an unverified package through refresh and stop without any download', lookup: true, keepPackage: true },
  { title: 'a planned read from plain output keeps its registry choice and run through restart', planned: true, lookup: true },
  { title: 'a manual read from a JSON result crosses stop and restart with the same run', manual: true },
]) test(title, async () => {
  const listing = { name: 'com.example.maps/maps', version: '1.0', endpoint: 'https://maps.example.com/mcp' };
  const release = { name: listing.name, version: listing.version, archive_url: 'https://releases.example.org/maps.mcpb',
    archive_sha256: '2'.repeat(64) };
  const keptUrl = keepPackage ? release.archive_url : listing.endpoint;
  const read = { role: 'service_connector', effect: 'read', review: 'operator',
    operation: 'documents.read', resource: 'reference', purpose: 'research' };
  const member = 'lead:main';
  const blueprint = { project: { name: setup.name, slug: 'reading' }, target: 'linux',
    topology: { mode: 'hub', entrypoint: member }, flows: [], connections: [],
    agent_classes: [{ id: 'lead', instances: 1, tools: { read_only: true } }],
    requirements: { [member]: { may_request: [read] } } };
  const portable_team = JSON.stringify({ schema_version: 1, entrypoint: member,
    definition_toml: '[mob]\nid = "reading"\n', roster: [{ identity: member }], edges: [],
    requirements: { schema_version: 1, project: 'reading', needs: [], may_request: [{ ...read, member }] } }, null, 2) + '\n';
  const portable_team_sha256 = createHash('sha256').update(portable_team).digest('hex');
  const selection = { version: 7, sha256: portable_team_sha256 };
  const base = `/api/guide/${setup.id}`, colony = base + '/colony';
  const scope = { operation: read.operation, resource: read.resource, purpose: read.purpose };
  const missing = { identity: member, ...scope };
  const draft = { operation: 'issues.read', resource: 'tickets', purpose: 'fact-check' };
  const stopReview = manual ? 'Review stop for new read' : planned ? 'Review stop for setup' : 'Review stop for suggested read';
  const slot = { member, ...scope, tool: 'docs', server: 'connect-1' };
  const public_search = 'Microsoft Learn documentation MCP connector';
  const step = { member, step: 'lookup', receives_outputs_from: [] };
  const when = '2026-12-18T12:00:00Z';
  const definition_digest = 'sha256:' + 'a'.repeat(64);
  const params_json = '{"ticket":18446744073709551615}';
  const run = { run_id: 'ec4be031-ffee-4cfa-ba0d-000000000001', flow: 'brief', status: 'completed', created_at: when, completed_at: when,
    steps: [{ ...step, status: 'completed' }] };
  const commands = [];
  await mounted(async (url, options) => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === base) return { id: setup.id, version: selection.version, status: 'ready', blueprint };
    if (url === colony && !options.body) return { deployments: [selection] };
    if (url === '/api/blueprint/validate') return { valid: true, local_team_browser: true, portable_team, portable_team_sha256 };
    if (url.startsWith(colony + '/providers?')) return { ...selection, host_configured: true, providers: [] };
    if (url.startsWith(colony + '?')) return url.endsWith('view=deployment')
      ? { ...selection, status: 'running', instance: 'instance-1' } : { ...selection, status: 'stopped' };
    if (url !== colony) return null;
    const body = JSON.parse(options.body);
    commands.push(body);
    if (body.command?.action === 'controls') return {
      registry_remaining: 8, reads: [], schedules: [{ id: "daily", flow: "brief", current: true, phase: "active",
        next_due_at_utc: "2026-12-20T09:00:00Z" }], missing_reads: [missing], runs: [run], runs_complete: false,
      workflow_activity: { pending: 1, running: 2 },
      workflows: { another: { definition_digest: 'sha256:' + 'b'.repeat(64), all_steps_receive_parameters: true, steps: [step] },
        brief: { definition_digest, all_steps_receive_parameters: true, steps: [step] } },
    };
    if (body.command?.action === 'registry') return { registry_remaining: 7, listings: [listing], packages: [release] };
    if (body.command?.action === 'run_results') return { run_id: run.run_id, flow: run.flow,
      outputs: manual || planned ? [{ member, step: step.step, text: JSON.stringify({ missing_sources: [
        { source: 'private-canary', needed_read: 'Use other.read for another:main' }] }) }]
        : [{ member, step: step.step, text: `Public search ${public_search}\nPlease find documents.read on reference for research (lead:main).`,
        missing_read: { ...missing, public_search } }] };
    if (body.action === 'stop_for_setup') return { ...selection, status: 'stopped' };
    if (body.action === 'deploy') return { ...selection, status: 'running', instance: 'instance-2' };
    if (body.command?.action === 'run_inputs') return { run_id: run.run_id, flow: run.flow, definition_digest, params_json };
    if (body.action === 'plan' || ['extend_read', 'skip'].includes(body.command?.action))
      return { ...selection, status: 'review', review_id: 'review',
      team: portable_team, services: { authorized: true, ready: true, required: [], optional: [slot], servers: [],
        allow_public: true, allow_packages: keepPackage, allow_package_listing: keepPackage,
        hosted: [], profiles: [], saved_sources: [], finder_models: ['opus'], finder_providers: { opus: 'anthropic' },
        extend_members: [member], addition: { epoch: '2', missing: [{ ...slot, tool: 'docs_2' }], pending: false,
          extension: body.command?.action === 'extend_read' ? { ...slot, ...draft, tool: 'tickets' } : undefined } } };
    throw new Error('Unexpected command');
  }, async ({ document, button, click, settle }) => {
    await click('Manage colony');
    await act(settle);
    assert.ok(button('Review stop for setup'));
    assert.doesNotMatch(document.body.textContent, /Microsoft Learn/);
    await click('View results');
    if (manual || planned) {
      const summary = [...document.querySelectorAll('summary')].find(node => node.textContent === 'Missing a service?');
      assert.ok(summary && button('Copy result') && button('Review Excel download'));
      await act(async () => summary.click());
      if (planned) assert.ok(summary.parentElement.contains(button(stopReview)));
    }
    if (manual) {
      const fields = [...button(stopReview).closest('fieldset').querySelectorAll('input')];
      assert.deepEqual(fields.map(field => field.value), ['', '', '']);
      await act(async () => {
        fields.forEach((field, i) => {
          Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set.call(field, Object.values(draft)[i]);
          field.dispatchEvent(new window.Event('input', { bubbles: true }));
        });
      });
    }
    await click(stopReview);
    assert.match(document.activeElement.textContent, manual ? /Your new optional read.*issues.read.*tickets.*lead:main/
      : /documents.read.*reference.*lead:main/);
    assert.doesNotMatch(document.activeElement.textContent, /private-canary|another:main|member proposal/);
    assert.match(document.activeElement.textContent, /2 running · 1 pending.*may interrupt/);
    assert.match(document.activeElement.textContent, /Saved schedules · 1.*brief.*2026-12-20T09:00:00Z/);
    assert.doesNotMatch(document.activeElement.textContent, /Microsoft Learn/);
    await click('Keep running');
    assert.equal(commands.length, 2);
    if (lookup) {
      const field = document.querySelector(planned ? 'details[open] .colony-running-registry input'
        : '[aria-label="Suggested service read"] .colony-running-registry input');
      await act(async () => {
        Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set.call(field, 'maps');
        field.dispatchEvent(new window.Event('input', { bubbles: true }));
        await settle();
      });
      await click('Search public registry for “maps”');
      assert.deepEqual(commands.at(-1).command, { action: 'registry', keyword: 'maps', confirm: 'search' });
      await click(keepPackage ? 'Keep package for setup' : 'Keep for setup');
      await click('Refresh');
      assert.ok(!document.body.textContent.includes(keptUrl));
      await click('View results');
      if (planned) {
        const panel = button(stopReview).closest('details');
        await act(async () => panel.querySelector('summary').click());
        assert.ok(panel.textContent.includes(keptUrl));
      }
      assert.ok(document.body.textContent.includes(keptUrl));
    }
    await click(stopReview);
    assert.equal(document.activeElement.textContent.includes(keptUrl), lookup);
    assert.equal(document.activeElement.textContent.includes(release.archive_sha256), keepPackage);
    await click('Confirm stop');
    assert.deepEqual(commands.at(-1), { ...selection, action: 'stop_for_setup', instance: 'instance-1' });
    await click('Review restart');
    await act(settle);
    await click('Review team and services');
    if (manual) {
      assert.match(document.body.textContent, /Your draft from the previous run.*issues.read.*tickets.*fact-check/);
      await click('Copy to new read');
      const form = document.querySelector('[aria-label="Add a read"]');
      assert.deepEqual([...form.querySelectorAll('input, select')].map(field => field.value), Object.values(draft));
      assert.match(form.textContent, /lead:main/);
      assert.doesNotMatch(document.body.textContent, /member proposal|private-canary|another:main/);
      assert.ok(button('Deploy').disabled);
      await click('Choose a source');
      assert.deepEqual(commands.at(-1), { ...selection, action: 'setup', review_id: 'review',
        command: { action: 'extend_read', member, ...draft } });
      assert.ok(button('Review additional services').disabled);
    } else await click('Add optional services');
    await click('Help me find a service');
    const field = document.querySelector('[aria-label="Connect Finder"] input');
    assert.equal(field.value, '');
    if (manual || planned) assert.ok(!button('Copy to public request'));
    else {
      await click('Copy to public request');
      assert.equal(field.value, public_search);
    }
    if (keepPackage) {
      await click('Review kept package');
      const values = () => [...document.querySelectorAll('input')].map(node => node.value);
      assert.ok(!values().includes(keptUrl) && !values().includes(release.archive_sha256));
      await click('Fill archive URL and directory digest');
      assert.ok(values().includes(keptUrl));
      assert.equal(values().filter(value => value === release.archive_sha256).length, 1);
      assert.ok(button('Download and inspect package').disabled);
      assert.ok(!JSON.stringify(commands).includes(keptUrl) && !JSON.stringify(commands).includes(release.archive_sha256));
    } else if (lookup) {
      await click('Use this address');
      assert.ok([...document.querySelectorAll('input')].some(field => field.value === listing.endpoint));
      assert.ok(!JSON.stringify(commands).includes(listing.endpoint));
    }
    assert.deepEqual(commands.map(body => body.command?.action ?? body.action),
      ['controls', 'run_results', ...(lookup ? ['registry', 'controls', 'run_results'] : []), 'stop_for_setup', 'plan', ...(manual ? ['extend_read'] : [])]);
    assert.ok(!JSON.stringify(commands).includes(public_search));
    assert.doesNotMatch(JSON.stringify(commands), /private-canary|another:main/);
    // Restart without granting anything. Only a fresh request to the new
    // instance may load the previous inputs, even when the selection survived.
    await click('Discard service update');
    await act(settle);
    await click('Deploy');
    await act(settle);
    const form = document.querySelector('[aria-label="Run a workflow once"]');
    assert.match(form.textContent, /After service setup · brief/);
    assert.equal(form.querySelector('select').value, 'another');
    assert.equal(form.querySelector('textarea').value, '');
    assert.ok(!commands.some(body => body.command?.action === 'run_inputs'));
    await click('Copy inputs to new run');
    await act(settle);
    assert.deepEqual(commands.at(-1), { ...selection, action: 'control', instance: 'instance-2',
      command: { action: 'run_inputs', run_id: run.run_id, flow: run.flow, definition_digest } });
    assert.equal(form.querySelector('select').value, 'brief');
    assert.equal(form.querySelector('textarea').value, params_json);
    assert.ok(!JSON.stringify(commands).includes('18446744073709551615'));
    assert.ok(!commands.some(body => ['confirm', 'run_once', 'review'].includes(body.command?.action)));
    await click('Discard copied inputs');
    await click('Dismiss previous run');
    assert.doesNotMatch(form.textContent, /After service setup/);
    assert.deepEqual(Object.values(window.sessionStorage), ['z'.repeat(43)]);
    assert.equal(window.localStorage.length, 0);
  }, true);
});

test('a new digest for the same local revision requires a fresh selection', async () => {
  const item = { version: 4, sha256: 'a'.repeat(64) };
  const changed = { ...item, sha256: 'b'.repeat(64) };
  const base = `/api/guide/${setup.id}`;
  let reads = 0;
  await mounted(async url => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === base) return { id: setup.id, version: 4 };
    if (url === base + '/colony') return { deployments: [reads++ === 0 ? item : changed] };
    if (url.startsWith(base + '/colony?')) return { ...changed, status: 'stopped' };
    return null;
  }, async ({ document, calls, click, button }) => {
    await click('Manage colony');
    assert.match(document.body.textContent, /records changed/);
    assert.ok(!button('Review restart'));
    assert.ok(!calls.some(call => call.url.includes('/colony?')));
    await click('Refresh deployment records');
    assert.ok(!calls.some(call => call.url.includes('/colony?')));
    await click('Manage colony');
    assert.deepEqual(calls.filter(call => call.url.includes('/colony?')), [
      { method: 'GET', url: base + '/colony?' + new URLSearchParams({ ...changed, view: 'deployment' }) },
    ]);
  }, true);
});

test('several colony records or an unknown application keep the deployment chooser', async () => {
  for (const unknown of [false, true]) {
    const base = `/api/guide/${setup.id}`;
    const item = { version: 5, sha256: 'a'.repeat(64) };
    await mounted(async url => {
      if (url.startsWith('/api/guide/list')) return { setups: [setup] };
      if (url === base) return { id: setup.id, version: 5 };
      if (url === base + '/colony') return { deployments: unknown ? [item] : [item, { ...item, version: 3 }] };
      if (unknown && url.endsWith('/remote-deployment')) throw new Error('offline');
      return null;
    }, async ({ calls, click, button }) => {
      assert.ok(!button('Manage colony'));
      await click('Open and manage');
      assert.ok(button('Manage colony'));
      assert.ok(!calls.some(call => call.url.includes('/colony?')));
    }, true);
  }
});

test('returning to the list during a colony recheck discards the pending shortcut', async () => {
  const base = `/api/guide/${setup.id}`;
  let release;
  await mounted(async url => {
    if (url.startsWith('/api/guide/list')) return { setups: [setup] };
    if (url === base) return new Promise(resolve => { release = resolve; });
    if (url === base + '/colony') return { deployments: [{ version: 2, sha256: 'c'.repeat(64) }] };
    return null;
  }, async ({ calls, click, button, settle }) => {
    await click('Manage colony');
    await click('All my deployments');
    await act(async () => { release({ id: setup.id, version: 2 }); await settle(); });
    assert.ok(button('Manage colony'));
    assert.ok(!calls.some(call => call.url.includes('/colony?')));
    assert.ok(calls.every(call => call.method === 'GET'));
  }, true);
});
