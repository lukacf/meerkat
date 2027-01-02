import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createHash, webcrypto } from 'node:crypto';

const repository = process.env.FORGE_EXPORT_TEST_REPO_ROOT || fileURLToPath(new URL('../../', import.meta.url));
const web = join(repository, 'installer/web');
const require = createRequire(join(web, 'package.json'));
const { build } = require('esbuild');
const React = require('react');
const { act } = React;
const { JSDOM } = createRequire(join(repository, 'console/package.json'))('jsdom');
const { DRAFT_KEY } = await import(pathToFileURL(join(web, 'state.mjs')));
const { GUIDE_KEY } = await import(pathToFileURL(join(web, 'guided-state.mjs')));
const source = process.env.FORGE_EXPORT_APP_SOURCE || join(web, 'app.jsx');
const realSetTimeout = globalThis.setTimeout;
const settle = () => new Promise(resolve => realSetTimeout(resolve, 10));
const bundleDirectory = await mkdtemp(join(tmpdir(), 'forge-advanced-export-'));
const appModulePath = join(bundleDirectory, 'app.mjs');
after(() => rm(bundleDirectory, { recursive: true, force: true }));
// The actual App, guide, editor, validation and download handlers remain real.
// Only unrelated Console drawing/generated animation are replaced. No server,
// agent, archive producer, credential or deployment operation is exercised.
const bundled = await build({
  entryPoints: [join(web, 'app.jsx')], bundle: true, write: false, format: 'esm', platform: 'node',
  outfile: appModulePath, sourcemap: 'linked', sourcesContent: true,
  logLevel: 'silent', jsx: 'automatic', loader: { '.css': 'empty' }, nodePaths: [join(web, 'node_modules')],
  alias: { '@console-core': join(repository, 'packages/console-core/src') },
  plugins: [{ name: 'actual-app-inert-export', setup(builder) {
    builder.onResolve({ filter: /^(?:react|react-dom)(?:\/.*)?$/ }, args => ({
      path: pathToFileURL(require.resolve(args.path)).href, external: true,
    }));
    builder.onLoad({ filter: /\/installer\/web\/app\.jsx$/ }, async () => ({
      contents: await readFile(source, 'utf8'), loader: 'jsx', resolveDir: web,
    }));
    builder.onLoad({ filter: /console-workbench\.[tj]sx$/ }, () => ({
      contents: `import React from 'react'; export function ConsoleWorkbench(props) {
        return React.createElement('div', {'data-inert-console-drawing': true}, props.launcherHeader,
          props.launcher, props.launcherFooter, props.mainHeader, props.main, props.mainFooter,
          props.activityRailHeader, props.activityRail);
      }`, loader: 'js',
    }));
    builder.onLoad({ filter: /topology-panel\.[tj]sx$/ }, () => ({ contents: 'export const TopologyPanel = () => null;', loader: 'js' }));
    builder.onLoad({ filter: /conversation-pane\.[tj]sx$/ }, () => ({ contents: 'export const ConversationPane = () => null;', loader: 'js' }));
    builder.onLoad({ filter: /conversation-transcript\.[tj]sx$/ }, () => ({ contents: 'export const ConversationTranscript = () => null;', loader: 'js' }));
    builder.onLoad({ filter: /proposal-simulation\.jsx$/ }, () => ({
      contents: `import React from 'react'; export function ProposalSimulation(props) {
        return React.createElement('div', {'data-plan': JSON.stringify(props.plan)});
      }`, loader: 'js',
    }));
  } }],
});
for (const output of bundled.outputFiles) await writeFile(output.path, output.contents);
// Retain the exact test-bundle input map when an isolated evidence path is supplied.
if (process.env.FORGE_EXPORT_SOURCE_MAP) {
  const map = bundled.outputFiles.find(output => output.path.endsWith('.map'));
  await writeFile(process.env.FORGE_EXPORT_SOURCE_MAP, map.contents);
}
const appModuleUrl = pathToFileURL(appModulePath).href;
const plan = () => ({
  schema_version: 2, project: { name: 'Owned export draft', slug: 'owned-export-draft', description: 'Inert Advanced export ownership.' },
  provider: 'openai', model: 'gpt-6.1-sol', target: 'mac',
  agent_classes: [{ id: 'planner', name: 'Planner', description: 'Plan the job.', instructions: 'Keep the user context.',
    instances: 1, members: [], provider: 'openai', model: 'gpt-6.1-sol',
    tools: { memory: true, workspace: false, notes: 'none', mcp: [] } }],
  topology: { mode: 'manual', entrypoint: 'planner:main', edges: [] }, connections: [], flows: [],
  knowledge: { mode: 'none' }, advanced: { port: 4110 },
});
const deferred = () => {
  let resolve;
  const promise = new Promise(yes => { resolve = yes; });
  return { promise, resolve };
};
const jsonResponse = (body, status = 200) => ({ ok: status < 400, status, json: async () => body });
const validation = () => jsonResponse({ valid: true, files: [], checks: ['Inert package preview'], identities: 1 });
// A ZIP containing a single fixture.txt, with the same media type as both exporters.
const archive = Buffer.from('UEsDBBQAAAAAAAAAIQDqthhgFAAAABQAAAALAAAAZml4dHVyZS50eHRpbmVydCBwYWNrYWdlIG1hcmtlclBLAQIUAxQAAAAAAAAAIQDqthhgFAAAABQAAAALAAAAAAAAAAAAAACAAQAAAABmaXh0dXJlLnR4dFBLBQYAAAAAAQABADkAAAA9AAAAAAA=', 'base64');
const packageResponse = () => new Response(archive, { headers: { 'Content-Type': 'application/zip' } });
function fixture() {
  const guideId = 'owned-export-guide', values = new Map([[GUIDE_KEY, guideId], [DRAFT_KEY, JSON.stringify(plan())]]);
  const storage = { getItem: key => values.get(key) ?? null, setItem: (key, value) => values.set(key, value),
    removeItem: key => values.delete(key), key: index => [...values.keys()][index] ?? null, get length() { return values.size; } };
  const calls = [], unexpected = [], downloads = [], blobs = new Map();
  let validationReply = () => validation(), packageReply = () => packageResponse(), importReply;
  const fetch = async (url, options = {}) => {
    const method = options.method || 'GET';
    const raw = options.body instanceof Blob ? await options.body.text() : options.body;
    const body = raw ? JSON.parse(raw) : undefined;
    const call = { url: String(url), method, ...(body === undefined ? {} : { body }) };
    calls.push(call);
    if (method === 'POST' && url === '/api/blueprint/import')
      return importReply ? importReply(options, body) : jsonResponse({ blueprint: body });
    if (method === 'POST' && url === '/api/blueprint/validate') return await validationReply();
    if (method === 'POST' && ['/api/blueprint/package', '/api/blueprint/docker'].includes(url)) return await packageReply();
    if (method !== 'GET') { unexpected.push(call); throw Error(`Unexpected inert mutation: ${method} ${url}`); }
    if (url === '/api/workbench') return jsonResponse({ blueprint: plan(), capabilities: {}, architect: { available: false, busy: false, model: 'gpt-6.1-sol' } });
    if (url === `/api/guide/${guideId}`) return jsonResponse({
      id: guideId, version: 1, status: 'question', stage: 'purpose', completed_stages: [], answers: [], messages: [],
      proposal: null, blueprint: null, brief: { facts: {}, requirements: [] }, capabilities: { available: false, model: 'gpt-6.1-sol' },
      question: { id: 'purpose', stage: 'purpose', title: 'What should this help with?', description: 'Inert saved guide.', options: [], multiple: false, allow_text: true },
    });
    if (url === '/api/guide/new') return jsonResponse({ id: null, version: 0, status: 'question', stage: 'purpose',
      completed_stages: [], answers: [], messages: [], proposal: null, blueprint: null,
      brief: { facts: {}, requirements: [] }, capabilities: { available: false }, question: null });
    if (url === '/api/guide/list') return jsonResponse({ setups: [{ id: guideId, name: 'Owned export guide', status: 'question' }] });
    if (String(url).startsWith(`/api/guide/${guideId}/timeline?`)) return jsonResponse({ available: true, frames: [], bindings: [], exhausted: true });
    if (url === '/api/provider-settings') return jsonResponse({
      providers: ['openai', 'anthropic', 'gemini'].map(provider => ({ provider, configured: false, source: null, editable: true })),
      effective_provider: null, runtime_active: false, work_active: false, load_error: null,
      locked_provider: null, provider_binding_error: null, runtime_status: 'stopped',
    });
    if (url === '/api/architect/status') return jsonResponse({ available: false, busy: false, model: 'gpt-6.1-sol' });
    if (url === '/api/capabilities') return jsonResponse({ rehearsal: { start_request_replay: false } });
    if (url === '/api/checker-setup') return jsonResponse({ status: 'ready', can_prepare: false, detail: 'Inert checker ready.' });
    if (url === `/api/guide/${guideId}/gcp-deployment`) return jsonResponse(null);
    if (['implementation', 'deployment', 'rehearsal', 'remote-deployment'].some(path => url === `/api/guide/${guideId}/${path}`) ||
        ['deployment', 'rehearsal', 'gcp-deployment', 'remote-deployment'].some(path => url === `/api/guide/null/${path}`))
      return jsonResponse({ detail: 'No saved activity in this inert export fixture.' }, 404);
    unexpected.push(call); throw Error(`Unexpected inert read: ${method} ${url}`);
  };
  return { values, storage, calls, unexpected, downloads, blobs, fetch, guideId,
    importReply: value => { importReply = value; },
    validationReply: value => { validationReply = value; }, packageReply: value => { packageReply = value; } };
}
async function mountedApp(t, state, verify) {
  const dom = new JSDOM('<div id="test-root"></div>', { url: 'http://localhost/', pretendToBeVisual: true });
  const OriginalURL = globalThis.URL;
  class DownloadURL extends OriginalURL {}
  DownloadURL.createObjectURL = blob => { const url = `blob:inert-export-${state.blobs.size + 1}`; state.blobs.set(url, blob); return url; };
  DownloadURL.revokeObjectURL = () => {};
  const replacements = { window: dom.window, document: dom.window.document, navigator: dom.window.navigator,
    HTMLElement: dom.window.HTMLElement, requestAnimationFrame: dom.window.requestAnimationFrame.bind(dom.window),
    cancelAnimationFrame: dom.window.cancelAnimationFrame.bind(dom.window), IS_REACT_ACT_ENVIRONMENT: true, crypto: webcrypto,
    URL: DownloadURL, matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    localStorage: state.storage, sessionStorage: dom.window.sessionStorage, fetch: state.fetch };
  const prior = new Map(Object.keys(replacements).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  for (const [key, value] of Object.entries(replacements)) Object.defineProperty(globalThis, key, { configurable: true, value });
  dom.window.HTMLElement.prototype.scrollTo = function() {};
  dom.window.HTMLElement.prototype.scrollIntoView = function() {};
  dom.window.HTMLElement.prototype.focus = function() {};
  dom.window.HTMLAnchorElement.prototype.click = function() { state.downloads.push({ href: this.href, name: this.download }); };
  let root;
  try {
    const { App } = await import(appModuleUrl);
    const { createRoot } = require('react-dom/client');
    root = createRoot(dom.window.document.getElementById('test-root'));
    await act(async () => { root.render(React.createElement(App)); await settle(); });
    await act(async () => { await settle(); });
    const finish = async (waiting, value) => {
      await act(async () => { waiting.resolve(value); await settle(); });
      await act(async () => { await settle(); });
    };
    await verify({ document: dom.window.document, finish });
    assert.deepEqual(state.unexpected, [], 'Only explicitly mocked reads/import/preview/package requests are allowed');
    assert.ok(state.calls.filter(call => call.method !== 'GET').every(call =>
      ['/api/blueprint/import', '/api/blueprint/validate', '/api/blueprint/package', '/api/blueprint/docker'].includes(call.url)),
      'Export never starts a guide, model, provider, installation or native operation');
  } finally {
    if (root) await act(async () => root.unmount());
    dom.window.close();
    for (const [key, descriptor] of prior) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor); else delete globalThis[key];
    }
  }
}
function button(document, label) {
  const node = [...document.querySelectorAll('button')].find(node => node.textContent.trim() === label);
  assert.ok(node, `Missing actual control: ${label}`); return node;
}
async function click(document, label) {
  const node = button(document, label); assert.equal(node.disabled, false, `${label} is available`);
  await act(async () => { node.click(); await settle(); }); await act(async () => { await settle(); });
}
async function enterAdvanced(document) {
  await click(document, 'Advanced editor'); await click(document, 'Deploy your system');
  assert.equal(document.querySelector('.app-shell .project-switch').textContent.trim(), 'Owned export draft');
}
async function newIdenticalOwner(document) {
  await click(document, 'Back to guided setup'); await enterAdvanced(document);
}
const alerts = document => [...document.querySelectorAll('.error-banner, .setup-global-error')].map(node => node.textContent).join(' ');
const success = document => [...document.querySelectorAll('.toast')].some(node => node.textContent.includes('Your deployment package is ready.'));

test('Docker refusal in the preview names the field, skips the ZIP and keeps native download available', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setInterval', 'setTimeout'], now: Date.parse('2026-10-09T08:00:00Z') });
  const state = fixture();
  const reason = 'Docker reserves CONSOLE_SPACE for the host. Rename the knowledge space environment variable.';
  state.validationReply(() => jsonResponse({ valid: true, files: [], checks: [],
    package_availability: { available: true, reason: null, docker_unavailable: reason } }));
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    await click(document, 'Download Docker deployment');
    assert.ok(document.body.textContent.includes(reason));
    assert.ok(!document.querySelector('[aria-label="Docker deployment"]'));
    assert.equal(state.calls.some(call => call.url === '/api/blueprint/docker'), false);
    await click(document, 'Download native deployment');
    assert.deepEqual(state.downloads.map(item => item.name), ['owned-export-draft.zip']);
  });
});

test('Docker owns both download buttons until its ZIP arrives and labels the native preview', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = fixture(), waiting = deferred();
  state.packageReply(() => ({ ok: true, status: 200, blob: () => waiting.promise }));
  await mountedApp(t, state, async ({ document, finish }) => {
    await enterAdvanced(document);
    const before = state.calls.length;
    const docker = button(document, 'Download Docker deployment');
    const native = button(document, 'Download native deployment');
    await act(async () => { docker.click(); docker.click(); native.click(); await settle(); });
    assert.equal(docker.disabled, true);
    assert.equal(native.disabled, true);
    assert.deepEqual(state.calls.slice(before).filter(call => call.method === 'POST').map(call => call.url),
      ['/api/blueprint/validate', '/api/blueprint/docker']);
    assert.match(document.querySelector('.package-preview h2').textContent, /Native installation/);
    assert.match(document.querySelector('.run-command').textContent, /native installation/);
    assert.equal(state.downloads.length, 0);
    await finish(waiting, await packageResponse().blob());
    assert.match(document.querySelector('.toast').textContent, /Docker.*sh deploy.sh/);
    assert.deepEqual(state.downloads.map(item => item.name), ['owned-export-draft-docker.zip']);
    assert.equal(native.disabled, false);
  });
});

test('editing then undoing retires an old Docker export without unlocking a newer native export', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = fixture(), stale = deferred(), current = deferred();
  await mountedApp(t, state, async ({ document, finish }) => {
    await enterAdvanced(document);
    state.packageReply(() => stale.promise);
    await click(document, 'Download Docker deployment');
    for (const label of ['Linux machine', 'Undo last change'])
      await act(async () => { document.querySelector(`button[aria-label="${label}"]`).click(); await settle(); });
    assert.deepEqual(JSON.parse(state.values.get(DRAFT_KEY)), plan());
    state.packageReply(() => current.promise);
    await click(document, 'Download native deployment');
    await finish(stale, packageResponse());
    assert.equal(state.downloads.length, 0);
    assert.equal(button(document, 'Download Docker deployment').disabled, true);
    await finish(current, packageResponse());
    assert.deepEqual(state.downloads.map(item => item.name), ['owned-export-draft.zip']);
  });
});

test('failed validation and invalid ZIP replies show an error, allow retry and never report success', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = fixture();
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    state.validationReply(() => jsonResponse({ valid: false }));
    await click(document, 'Download Docker deployment');
    assert.match(alerts(document), /could not validate/);
    assert.equal(state.calls.some(call => call.url === '/api/blueprint/docker'), false);
    assert.equal(document.querySelector('.package-preview') === null, true);
    state.validationReply(validation);
    for (const reply of [new Response(null, { status: 204 }),
      new Response('<html>Sign in</html>', { headers: { 'Content-Type': 'text/html' } }),
      new Response(archive.subarray(0, -8), { headers: { 'Content-Type': 'application/zip' } })]) {
      state.packageReply(() => reply);
      await click(document, 'Download Docker deployment');
      assert.match(alerts(document), /deployment ZIP/);
      assert.equal(document.querySelector('.toast') === null, true);
      assert.equal(state.downloads.length, 0);
    }
    state.packageReply(packageResponse);
    await click(document, 'Download native deployment');
    assert.deepEqual(state.downloads.map(item => item.name), ['owned-export-draft.zip']);
    assert.equal(alerts(document), '');
  });
});

// One mounted journey exercises the same existing selection owner across all
// three awaits, including a replacement owner with byte-identical blueprint.
test('Docker exports the displayed blueprint and discards responses from a previous editor', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setInterval', 'setTimeout'], now: Date.parse('2026-10-09T08:00:00Z') });
  const state = fixture();
  await mountedApp(t, state, async ({ document, finish }) => {
    await enterAdvanced(document);
    const waiting = deferred();
    state.packageReply(() => waiting.promise);
    await click(document, 'Download Docker deployment');
    assert.deepEqual(state.calls.find(call => call.url === '/api/blueprint/docker').body, plan());
    await newIdenticalOwner(document);
    await finish(waiting, packageResponse());
    assert.equal(state.downloads.length, 0);
    state.packageReply(packageResponse);
    await click(document, 'Download Docker deployment');
    assert.deepEqual(state.downloads.map(item => item.name), ['owned-export-draft-docker.zip']);
    assert.ok(!state.calls.some(call => call.url === '/api/blueprint/package'));
  });
});

test('Advanced export belongs to its exact editor and blueprint through preview, response and body awaits', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setInterval', 'setTimeout'], now: Date.parse('2026-10-09T08:00:00Z') });
  for (const scenario of ['response-owner', 'body-blueprint', 'validation-owner', 'package-error-owner', 'review-error-owner', 'current']) {
    const state = fixture();
    await mountedApp(t, state, async ({ document, finish }) => {
      await enterAdvanced(document);
      const waiting = deferred();
      if (scenario === 'response-owner') {
        state.packageReply(() => waiting.promise);
        await click(document, 'Download native deployment');
        const captured = state.calls.find(call => call.url === '/api/blueprint/package').body;
        await newIdenticalOwner(document);
        assert.deepEqual(JSON.parse(state.values.get(DRAFT_KEY)), captured, 'Replacement owner has identical blueprint bytes');
        await finish(waiting, packageResponse());
        assert.equal(state.downloads.length, 0, 'A package response for a retired Advanced owner must not download');
        assert.equal(success(document), false, 'A stale response must not toast over the new owner');
      } else if (scenario === 'body-blueprint') {
        state.packageReply(() => ({ ok: true, status: 200, blob: () => waiting.promise }));
        await click(document, 'Download native deployment');
        await act(async () => { document.querySelector('.project-switch').click(); await settle(); });
        const input = document.querySelector('.modal-body input');
        assert.ok(input);
        await act(async () => {
          Object.getOwnPropertyDescriptor(document.defaultView.HTMLInputElement.prototype, 'value').set.call(input, 'Newer export draft');
          input.dispatchEvent(new document.defaultView.Event('input', { bubbles: true })); await settle();
        });
        await click(document, 'Save project');
        assert.equal(document.querySelector('.project-switch').textContent.trim(), 'Newer export draft');
        await finish(waiting, new Blob(['old inert package marker']));
        assert.equal(state.downloads.length, 0, 'A body for an edited blueprint must not download');
        assert.equal(success(document), false); assert.equal(alerts(document), '');
        assert.equal(JSON.parse(state.values.get(DRAFT_KEY)).project.name, 'Newer export draft');
      } else if (scenario === 'validation-owner' || scenario === 'review-error-owner') {
        state.validationReply(() => waiting.promise);
        await click(document, scenario === 'review-error-owner' ? 'Review package' : 'Download native deployment');
        await newIdenticalOwner(document);
        await finish(waiting, jsonResponse({ detail: 'Old owner validation refusal.' }, 400));
        assert.equal(alerts(document), '', 'Late validation errors cannot overwrite an identical replacement owner');
        assert.equal(state.calls.filter(call => call.url === '/api/blueprint/package').length, 0);
        assert.equal(state.downloads.length, 0); assert.equal(success(document), false);
      } else if (scenario === 'package-error-owner') {
        state.packageReply(() => ({ ok: false, status: 400, json: () => waiting.promise }));
        await click(document, 'Download native deployment'); await newIdenticalOwner(document);
        await finish(waiting, { detail: 'Old owner package refusal.' });
        assert.equal(alerts(document), '', 'Late package error JSON cannot overwrite a replacement owner');
        assert.equal(state.downloads.length, 0); assert.equal(success(document), false);
      } else {
        await click(document, 'Download native deployment');
        assert.equal(state.downloads.length, 1, 'A current package still downloads exactly once');
        assert.equal(state.downloads[0].name, 'owned-export-draft.zip');
        assert.deepEqual(Buffer.from(await state.blobs.get(state.downloads[0].href).arrayBuffer()), archive);
        assert.deepEqual(state.calls.find(call => call.url === '/api/blueprint/package').body, plan());
        assert.equal(success(document), true);
        state.validationReply(() => jsonResponse({ detail: 'Current validation refusal.' }, 400));
        await click(document, 'Review package'); assert.match(alerts(document), /Current validation refusal/);
        state.validationReply(() => validation()); state.packageReply(() => jsonResponse({ detail: 'Current package refusal.' }, 400));
        await click(document, 'Download native deployment'); assert.match(alerts(document), /Current package refusal/);
        assert.equal(state.downloads.length, 1, 'Failed requests do not duplicate the successful current export');
      }
      assert.equal(state.values.get(GUIDE_KEY), state.guideId, 'The saved guide selection is preserved');
    });
  }
});

const launchRead = { operation: 'messages.history', role: 'service_connector',
  resource: 'launch-channel', effect: 'read', purpose: 'weekly-summary' };
function capabilityFixture() {
  const state = fixture(), draft = plan();
  draft.agent_classes[0].tools.read_only = true;
  draft.requirements = { 'planner:main': { needs: [launchRead], may_request: [] } };
  state.values.set(DRAFT_KEY, JSON.stringify(draft));
  return state;
}
const teamSource = (needs = [], may_request = []) => JSON.stringify({ schema_version: 1, definition_toml: "Résumé 🚀",
  entrypoint: 'planner:main', roster: [{ identity: 'planner:main' }], edges: [],
  requirements: { schema_version: 1, project: 'owned-export-draft', needs, may_request } }, null, 2) + '\n';
const reviewedTeam = teamSource([{ member: 'planner:main', ...launchRead }]);
const reviewedDigest = createHash('sha256').update(reviewedTeam).digest('hex');
const pendingPreview = portable_team => jsonResponse({ files: [], valid: true, portable_team,
  portable_team_sha256: typeof portable_team === 'string' ? createHash('sha256').update(portable_team).digest('hex') : null,
  package_availability: { available: false, reason: 'This host cannot resolve the declared operations.' } });
const showsExport = document => !!document.querySelector('[aria-label="Portable team definition"]');
const handoff = document => document.querySelector('.portable-team-handoff input');

test('Advanced saves the exact reviewed definition without offering installation or fetching a package', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = capabilityFixture();
  state.validationReply(() => pendingPreview(reviewedTeam));
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    assert.equal(button(document, 'Download native deployment').disabled, true);
    assert.equal(showsExport(document), false);
    await click(document, 'Review package');
    const preview = document.querySelector('.package-preview');
    assert.match(preview.textContent, /cannot resolve the declared operations/);
    assert.match(document.querySelector('.app-shell .capability-requirements').textContent,
      /planner:main.*messages\.history.*launch-channel/);
    assert.match(preview.textContent, /contains no installer and grants no access/);
    assert.match(preview.textContent, /Prepare the destination host/);
    assert.match(preview.textContent, /Configure every startup read before launch/);
    assert.match(preview.textContent, /--check --draft-startup NEW_FILE/);
    assert.match(preview.textContent, /type \/http to choose a live service/);
    assert.match(preview.textContent, /--startup-login SERVER/);
    assert.match(preview.textContent, /Fixed excerpts never refresh/);
    const reads = preview.querySelector('[aria-label="Requested reads"]');
    assert.match(reads.textContent, /Required at startup.*planner:main needs to read launch-channel.*messages\.history/);
    assert.doesNotMatch(reads.textContent, /may ask to read/);
    assert.doesNotMatch(preview.textContent, /\/prepare-read/);
    assert.doesNotMatch(preview.textContent, /asks for an optional read/);
    assert.equal(preview.querySelector('.portable-team-pin').textContent, reviewedDigest);
    assert.match(preview.textContent, /meerkat-colony open FILE/);
    const field = handoff(preview);
    assert.equal(field.readOnly, true);
    assert.equal(field.value, `owned-export-draft ${reviewedDigest}`);
    field.click();
    assert.equal(field.value.slice(field.selectionStart, field.selectionEnd), field.value);
    assert.deepEqual(state.downloads, []);
    assert.doesNotMatch(preview.textContent, /Validated|install\.sh/);
    assert.equal(preview.querySelector('pre').textContent, reviewedTeam);
    assert.equal(button(document, 'Download native deployment').disabled, true);
    const callsBeforeSave = state.calls.length;
    await click(document, 'Save team JSON');
    assert.equal(state.calls.length, callsBeforeSave);
    assert.equal(state.calls.some(call => call.url === '/api/blueprint/package'), false);
    assert.equal(state.downloads.length, 1);
    const [{ name, href }] = state.downloads;
    assert.equal(name, 'owned-export-draft.team.json');
    const file = state.blobs.get(href);
    assert.equal(file.type, 'application/json');
    assert.deepEqual(Buffer.from(await file.arrayBuffer()), Buffer.from(reviewedTeam, 'utf8'));
    assert.equal(success(document), false);
  });
});

test('Advanced lists each publication separately and downloads only the reviewed v2 bytes', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = fixture(), draft = plan();
  draft.agent_classes[0].tools.read_only = false;
  draft.agent_classes.push({ ...structuredClone(draft.agent_classes[0]), id: 'editor', name: 'Editor' });
  const request = (resource, purpose) => ({ operation: 'build.publish', role: 'service_connector',
    effect: 'write', review: 'operator', resource, purpose });
  draft.requirements = {
    'planner:main': { may_request: [request('preview', 'daily-preview')] },
    'editor:main': { may_request: [request('final', 'release')] },
  };
  state.values.set(DRAFT_KEY, JSON.stringify(draft));
  const team = JSON.parse(teamSource());
  team.schema_version = 2;
  team.roster.push({ identity: 'editor:main' });
  team.requirements.may_request = Object.entries(draft.requirements)
    .map(([member, rows]) => ({ member, ...rows.may_request[0] })).reverse();
  const reply = () => {
    const portable_team = JSON.stringify(team, null, 2) + '\n';
    return { valid: true, files: [], portable_team, portable_team_sha256: createHash('sha256').update(portable_team).digest('hex'),
      package_availability: { available: false, reason: 'Resolve requirements on the destination.' } };
  };
  state.validationReply(() => jsonResponse(reply()));
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    await click(document, 'Review package');
    const preview = document.querySelector('[aria-label="Portable team definition"]');
    const publications = preview.querySelector('[aria-label="Build publication requests"]');
    const rows = publications.querySelectorAll('li');
    assert.equal(rows.length, 2);
    assert.match(rows[0].textContent, /editor:main.*final.*build\.publish.*write.*release/);
    assert.match(rows[1].textContent, /planner:main.*preview.*build\.publish.*write.*daily-preview/);
    assert.match(publications.textContent, /person must review and approve each exact HTML build on the destination/);
    assert.match(publications.textContent, /Chat messages and file downloads cannot publish/);
    assert.equal(preview.querySelector('[aria-label="Requested reads"]') === null, true);
    assert.doesNotMatch(preview.textContent, /may ask to read|\/prepare-read|draft-startup/);
    assert.equal(button(document, 'Download native deployment').disabled, true);
    assert.equal(preview.querySelector('pre').textContent, reply().portable_team);
    assert.equal(handoff(preview).value, `owned-export-draft ${reply().portable_team_sha256}`);
    assert.deepEqual(state.downloads, []);
    const before = state.calls.length;
    await click(document, 'Save team JSON');
    assert.equal(state.calls.length, before);
    assert.equal(state.downloads.length, 1);
    const [{ name, href }] = state.downloads;
    assert.equal(name, 'owned-export-draft.team.json');
    assert.deepEqual(Buffer.from(await state.blobs.get(href).arrayBuffer()), Buffer.from(reply().portable_team));
    team.requirements.may_request[0].resource = 'elsewhere';
    await click(document, 'Review package');
    assert.equal(showsExport(document), false, 'A fresh digest cannot authorize a different publication');
    assert.equal(button(document, 'Download native deployment').disabled, true);
    assert.equal(state.calls.some(call => call.url === '/api/blueprint/package'), false);
  });
});

test('Advanced reviews activation inputs and every cross-member output before saving workflows', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = capabilityFixture(), draft = JSON.parse(state.values.get(DRAFT_KEY));
  draft.agent_classes.push({ ...structuredClone(draft.agent_classes[0]), id: 'editor', name: 'Editor' });
  draft.flows = [{ id: 'briefing', name: 'Launch briefing', steps: [
    { id: 'research', agent: 'planner:main', prompt: 'Read the latest launch notes.', depends_on: [] },
    { id: 'edit', agent: 'editor:main', prompt: 'Check the date and summarize.', depends_on: ['research'] },
  ] }];
  state.values.set(DRAFT_KEY, JSON.stringify(draft));
  const file = JSON.parse(reviewedTeam);
  file.definition_toml = '[mob]\nid = "owned-export-draft"\n[flows.briefing]\ndescription = "Launch briefing"\n';
  file.roster.push({ identity: 'editor:main' });
  const source = JSON.stringify(file, null, 2) + '\n';
  state.validationReply(() => jsonResponse({ valid: true, files: [], portable_team: source,
    portable_team_sha256: createHash('sha256').update(source).digest('hex'),
    package_availability: { available: false, reason: 'Resolve service reads on the destination.' } }));
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    await click(document, 'Review package');
    const sharing = document.querySelector('[aria-label="Workflow data sharing"]');
    assert.match(document.body.textContent, /\/daily 09:00 UTC briefing/);
    assert.match(document.body.textContent, /\/unschedule ID/);
    assert.match(sharing.textContent, /planner:main receives all run inputs/);
    assert.match(sharing.textContent, /editor:main receives all run inputs/);
    assert.ok(sharing.textContent.includes('/run briefing'));
    assert.ok(sharing.textContent.includes('/status RUN_ID'));
    assert.match(sharing.textContent, /planner:main shares the full output of step research with editor:main/);
    assert.match(sharing.textContent, /Check the date and summarize/);
    assert.equal(state.downloads.length, 0);
    await click(document, 'Save team JSON');
    assert.equal(await state.blobs.get(state.downloads[0].href).text(), source);
    assert.ok(!state.calls.some(call => call.url === '/api/blueprint/package'));
  });
});

test('Fixed teams without service requests retain both reviewed JSON and their ordinary ZIP', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = fixture(), draft = plan();
  const reviewedTeam = teamSource();
  const reviewedDigest = createHash('sha256').update(reviewedTeam).digest('hex');
  draft.agent_classes[0].tools.read_only = true;
  state.values.set(DRAFT_KEY, JSON.stringify(draft));
  const ready = digest => jsonResponse({ valid: true, files: [{ path: 'README.md', content: 'Install the team.' }],
    package_availability: { available: true }, portable_team: reviewedTeam, portable_team_sha256: digest });
  state.validationReply(() => ready(reviewedDigest));
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    await click(document, 'Review package');
    const preview = document.querySelector('[aria-label="Portable team definition"]');
    assert.match(preview.textContent, /A person must review/);
    assert.equal(preview.querySelector('.portable-team-pin').textContent, reviewedDigest);
    assert.equal(handoff(preview).value, `owned-export-draft ${reviewedDigest}`);
    assert.match(document.querySelector('.file-browser').textContent, /Install the team/);
    await click(document, 'Save team JSON');
    const bytes = Buffer.from(await state.blobs.get(state.downloads[0].href).arrayBuffer());
    assert.equal(createHash('sha256').update(bytes).digest('hex'), reviewedDigest);
    assert.equal(state.calls.some(call => call.url === '/api/blueprint/package'), false);
    await click(document, 'Download native deployment');
    assert.deepEqual(state.downloads.map(d => d.name), ['owned-export-draft.team.json', 'owned-export-draft.zip']);
    await act(async () => { document.querySelector('button[aria-label="Linux machine"]').click(); await settle(); });
    assert.equal(showsExport(document), false);
    assert.equal(document.body.textContent.includes(reviewedDigest), false);
    for (const digest of [undefined, 'incomplete', [reviewedDigest], '0'.repeat(64)]) {
      state.validationReply(() => ready(digest));
      await click(document, 'Review package');
      assert.equal(showsExport(document), false);
      assert.equal(Boolean(handoff(document)), false);
      assert.equal(button(document, 'Download native deployment').disabled, false);
    }
  });
});

test('Advanced rejects stale team previews after edits, retry or replacement by an identical editor', async t => {
  const state = capabilityFixture();
  state.validationReply(() => pendingPreview(reviewedTeam));
  await mountedApp(t, state, async ({ document, finish }) => {
    await enterAdvanced(document);
    await click(document, 'Review package');
    assert.ok(showsExport(document));
    await newIdenticalOwner(document);
    assert.equal(showsExport(document), false);
    assert.equal(Boolean(handoff(document)), false);
    await click(document, 'Review package');
    assert.ok(showsExport(document));
    const waiting = deferred();
    state.validationReply(() => waiting.promise);
    await click(document, 'Review package');
    assert.equal(showsExport(document), false);
    assert.equal(Boolean(handoff(document)), false);
    await newIdenticalOwner(document);
    await finish(waiting, pendingPreview(reviewedTeam));
    assert.equal(showsExport(document), false);
    assert.equal(Boolean(handoff(document)), false);
    state.validationReply(() => pendingPreview(reviewedTeam));
    await click(document, 'Review package');
    assert.ok(showsExport(document));
    assert.equal(handoff(document).value, `owned-export-draft ${reviewedDigest}`);
    await act(async () => { document.querySelector('button[aria-label="Linux machine"]').click(); await settle(); });
    assert.equal(showsExport(document), false);
    assert.equal(Boolean(handoff(document)), false);
    assert.equal(button(document, 'Download native deployment').disabled, true);
    for (const invalid of [undefined, '  ', { stale: true }]) {
      state.validationReply(() => pendingPreview(invalid));
      await click(document, 'Review package');
      assert.equal(showsExport(document), false);
    }
    assert.deepEqual(state.downloads, []);
  });
});

async function upload(document, text) {
  const input = document.querySelector('.app-shell input[type="file"][accept="application/json,.json"]');
  const file = new File([text], 'source.json', { type: 'text/plain' });
  Object.defineProperty(input, 'files', { configurable: true, value: [file] });
  await act(async () => {
    input.dispatchEvent(new document.defaultView.Event('change', { bubbles: true }));
    await settle();
  });
}

async function editSource(document, source) {
  const editor = document.querySelector('textarea[aria-label="Blueprint JSON"]');
  await act(async () => {
    Object.getOwnPropertyDescriptor(document.defaultView.HTMLTextAreaElement.prototype, 'value').set.call(editor, source);
    editor.dispatchEvent(new document.defaultView.Event('input', { bubbles: true }));
    await settle();
  });
}

test('Advanced sends the exact uploaded bytes and editor JSON so duplicate fields reach the validator', async t => {
  const state = fixture();
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    const raw = '{\r\n  "project": {"slug":"café 🚀", "slug":"last"}, "requirements": {}, "requirements": {}\r\n}\r\n';
    const received = [];
    state.importReply(options => {
      received.push(options);
      return jsonResponse({ detail: 'Duplicate fields rejected.' }, 422);
    });
    await upload(document, raw);
    assert.equal(received.length, 1);
    assert.equal(received[0].headers['Content-Type'], 'application/json');
    assert.deepEqual(Buffer.from(await received[0].body.arrayBuffer()), Buffer.from(raw));
    assert.match(alerts(document), /Duplicate fields rejected/);
    await click(document, 'Source');
    const editorText = raw.replaceAll('\r\n', '\n');
    await editSource(document, editorText);
    await click(document, 'Apply blueprint');
    assert.equal(received.length, 2);
    assert.equal(received[1].body, editorText);
    assert.equal(received[1].headers['Content-Type'], 'application/json');
    assert.match(document.querySelector('[aria-label="Blueprint source"]').textContent, /Duplicate fields rejected/);
    assert.deepEqual(JSON.parse(state.values.get(DRAFT_KEY)), plan());
  });
});

test('a superseded import cannot apply a blueprint or report an error to a new owner or draft', async t => {
  const state = fixture();
  await mountedApp(t, state, async ({ document, finish }) => {
    const original = plan(), obsolete = plan(), latest = plan();
    obsolete.project.name = 'Old import';
    latest.project.name = 'Later import';
    await enterAdvanced(document);
    for (const scenario of ['editor', 'edit', 'import']) {
      for (const failed of [false, true]) {
        const waiting = deferred();
        state.importReply((options, body) => body.project.name === obsolete.project.name
          ? waiting.promise : jsonResponse({ blueprint: body }));
        await upload(document, JSON.stringify(obsolete));
        if (scenario === 'editor') await newIdenticalOwner(document);
        if (scenario === 'edit') {
          await act(async () => {
            document.querySelector('button[aria-label="Linux machine"]').click();
            await settle();
          });
          await act(async () => {
            document.querySelector('button[aria-label="Undo last change"]').click();
            await settle();
          });
        }
        if (scenario === 'import') await upload(document, JSON.stringify(latest));
        await finish(waiting, failed ? jsonResponse({ detail: 'Old import refusal.' }, 422)
          : jsonResponse({ blueprint: obsolete }));
        assert.equal(alerts(document), '');
        assert.deepEqual(JSON.parse(state.values.get(DRAFT_KEY)), scenario === 'import' ? latest : original);
      }
    }
  });
});

test('opening Source keeps the reviewed requirements when an earlier file import finishes', async t => {
  const state = capabilityFixture();
  state.validationReply(() => pendingPreview(reviewedTeam));
  await mountedApp(t, state, async ({ document, finish }) => {
    await enterAdvanced(document);
    await click(document, 'Review package');
    const original = JSON.parse(state.values.get(DRAFT_KEY));
    const obsolete = structuredClone(original);
    obsolete.requirements['planner:main'].needs[0].resource = 'other-channel';
    const waiting = deferred();
    state.importReply(() => waiting.promise);
    await upload(document, JSON.stringify(obsolete));
    await click(document, 'Source');
    await finish(waiting, jsonResponse({ blueprint: obsolete }));
    const editor = document.querySelector('textarea[aria-label="Blueprint JSON"]');
    assert.deepEqual(JSON.parse(editor.value), original);
    assert.deepEqual(JSON.parse(state.values.get(DRAFT_KEY)), original);
    await click(document, 'Cancel');
    assert.ok(showsExport(document));
  });
});

test('editing or dismissing the JSON source retires a pending import', async t => {
  const state = fixture();
  await mountedApp(t, state, async ({ document, finish }) => {
    await enterAdvanced(document);
    const obsolete = plan();
    obsolete.project.name = 'Old JSON';
    await click(document, 'Source');
    for (const scenario of ['edit', 'close']) {
      const waiting = deferred();
      state.importReply(() => waiting.promise);
      await editSource(document, JSON.stringify(obsolete));
      await click(document, 'Apply blueprint');
      if (scenario === 'edit') await editSource(document, JSON.stringify(plan()));
      else await click(document, 'Cancel');
      await finish(waiting, jsonResponse({ blueprint: obsolete }));
      assert.deepEqual(JSON.parse(state.values.get(DRAFT_KEY)), plan());
      assert.equal(!!document.querySelector('[aria-label="Blueprint source"]'), scenario === 'edit');
    }
  });
});

async function fillRequirement(document, fields) {
  const form = document.querySelector('#read-requirement');
  assert.ok(form);
  await act(async () => {
    for (const [name, value] of Object.entries(fields)) {
      const input = form.elements.namedItem(name);
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value').set.call(input, value);
      input.dispatchEvent(new document.defaultView.Event(input.tagName === 'SELECT' ? 'change' : 'input', { bubbles: true }));
    }
  });
}

test('Advanced authors, reviews and saves service reads, then invalidates the review on change', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = fixture(), draft = plan();
  draft.agent_classes[0].tools.read_only = true;
  state.values.set(DRAFT_KEY, JSON.stringify(draft));
  state.validationReply(() => pendingPreview(reviewedTeam));
  await mountedApp(t, state, async ({ document }) => {
    const requirements = () => JSON.parse(state.values.get(DRAFT_KEY)).requirements;
    const action = async label => act(async () => {
      const node = document.querySelector('button[aria-label="' + label + '"]');
      assert.ok(node && !node.disabled, label);
      node.click();
      await settle();
    });
    await enterAdvanced(document);
    await click(document, 'Connections');
    await click(document, 'Add read requirement');
    const fields = { operation: 'messages.history', resource: 'launch-channel', purpose: 'weekly-summary' };
    await fillRequirement(document, fields);
    await click(document, 'Add requirement');
    const startup = { role: 'service_connector', effect: 'read', ...fields };
    assert.deepEqual(requirements()['planner:main'].needs, [startup]);
    await click(document, 'Add read requirement');
    await fillRequirement(document, { ...fields, group: 'may_request' });
    await click(document, 'Add requirement');
    assert.match(document.querySelector('.requirement-error[role=alert]').textContent, /already has/);
    await click(document, 'Cancel');
    await click(document, 'Review team');
    assert.ok(showsExport(document));
    assert.deepEqual(state.calls.findLast(call => call.url === '/api/blueprint/validate').body,
      { ...draft, requirements: requirements() });
    await click(document, 'Save team JSON');
    assert.equal(await state.blobs.get(state.downloads[0].href).text(), reviewedTeam);
    await click(document, 'Connections');
    const row = 'messages.history on launch-channel for planner:main';
    await action('Edit ' + row);
    await fillRequirement(document, { group: 'may_request', purpose: 'extra-context' });
    await click(document, 'Save changes');
    const optional = { ...startup, purpose: 'extra-context', review: 'operator' };
    assert.deepEqual(requirements()['planner:main'], { needs: [], may_request: [optional] });
    await click(document, 'Deployment');
    assert.equal(showsExport(document), false);
    assert.equal(button(document, 'Download native deployment').disabled, true);
    await click(document, 'Review package');
    assert.equal(showsExport(document), false, 'A fresh digest for the old startup read cannot replace the optional request');
    state.validationReply(() => pendingPreview(teamSource([], [{ member: 'planner:main', ...optional }])));
    await click(document, 'Review package');
    const handoff = document.querySelector('[aria-label="Portable team definition"]');
    assert.match(handoff.textContent, /member asks for an optional read in a reply/);
    assert.doesNotMatch(handoff.textContent, /Configure every startup read/);
    assert.match(handoff.textContent, /optional reads still missing/);
    assert.match(handoff.textContent, /\/prepare-read NEW_FILE/);
    assert.match(handoff.textContent, /restarts the idle team/);
    assert.match(handoff.textContent, /member, operation, resource and purpose/);
    assert.match(handoff.textContent, /in chat leaves the tool closed/);
    await click(document, 'Connections');
    await action('Undo last change');
    assert.deepEqual(requirements()['planner:main'].needs, [startup]);
    await action('Redo last change');
    assert.deepEqual(requirements()['planner:main'].may_request, [optional]);
    await action('Remove ' + row);
    assert.equal(requirements(), undefined);
    await action('Undo last change');
    assert.deepEqual(requirements()['planner:main'].may_request, [optional]);
    assert.equal(state.calls.some(call => call.url === '/api/blueprint/package'), false);
  });
});

test('A mixed plan can go to Connect without exporting the team or installing anything', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = capabilityFixture();
  const draft = JSON.parse(state.values.get(DRAFT_KEY));
  draft.agent_classes[0].tools.read_only = false;
  const member = 'planner:main', rows = draft.requirements[member];
  const upload = { operation: 'build.publish', role: 'service_connector', resource: 'studio-daily',
    effect: 'write', purpose: 'game-release', review: 'operator' };
  rows.may_request.push(upload);
  state.values.set(DRAFT_KEY, JSON.stringify(draft));
  const requirements = { schema_version: 1, project: draft.project.slug,
    needs: [{ ...rows.needs[0], member }], may_request: [{ ...upload, member }] };
  const previewFor = result => jsonResponse({ valid: true, files: [], resolved: { requirements: result },
    package_availability: { available: false, reason: 'This host cannot resolve the declared operations.' } });
  await mountedApp(t, state, async ({ document }) => {
    await enterAdvanced(document);
    for (const may_request of [[], [{ ...upload, member: 'editor:main' }], [{ ...upload, member, effect: 'read' }]]) {
      state.validationReply(() => previewFor({ ...requirements, may_request }));
      await click(document, 'Review package');
      assert.equal(document.querySelector('[aria-label="Connect tool plan"]') === null, true);
      assert.equal(button(document, 'Download native deployment').disabled, true);
      assert.deepEqual(state.downloads, []);
    }
    state.validationReply(() => previewFor(requirements));
    await click(document, 'Review package');
    assert.equal(showsExport(document), false);
    assert.equal(button(document, 'Download native deployment').disabled, true);
    const preview = document.querySelector('[aria-label="Connect tool plan"]');
    assert.deepEqual(JSON.parse(preview.querySelector('pre').textContent), requirements);
    const before = state.calls.length;
    await click(document, 'Save tool plan');
    assert.equal(state.calls.length, before);
    assert.equal(state.downloads.length, 1);
    const [{ name, href }] = state.downloads;
    assert.equal(name, 'owned-export-draft.requirements.json');
    assert.deepEqual(JSON.parse(await state.blobs.get(href).text()), requirements);
  });
});
