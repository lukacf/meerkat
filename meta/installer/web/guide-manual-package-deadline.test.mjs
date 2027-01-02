import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createHash } from 'node:crypto';

const web = process.env.FORGE_GUIDE_PACKAGE_WEB || fileURLToPath(new URL('.', import.meta.url));
const selectedSource = process.env.FORGE_GUIDE_PACKAGE_SOURCE || join(web, 'guided.jsx');
const require = createRequire(join(web, 'package.json'));
const React = require('react'), { act } = React;
const { build } = require('esbuild');
const { JSDOM } = createRequire(resolve(web, '../../console/package.json'))('jsdom');
const { inputKey } = await import(pathToFileURL(join(web, 'wizard-state.mjs')).href);
const { GUIDE_KEY } = await import(pathToFileURL(join(web, 'guided-state.mjs')).href);
const source = await readFile(selectedSource, 'utf8');
console.log('Mounted guide source:', selectedSource, createHash('sha256').update(source).digest('hex'));
const directory = await mkdtemp(join(tmpdir(), 'forge-guide-package-deadline-'));
const modulePath = join(directory, 'guided.mjs');
after(() => rm(directory, { recursive: true, force: true }));
const built = await build({
  stdin: { contents: source, sourcefile: selectedSource, resolveDir: web, loader: 'jsx' },
  bundle: true, write: false, platform: 'node', format: 'esm', jsx: 'automatic',
  outfile: modulePath, sourcemap: 'linked', sourcesContent: true, logLevel: 'silent',
  loader: { '.css': 'empty' }, nodePaths: [join(web, 'node_modules')],
  alias: { '@console-core': resolve(web, '../../packages/console-core/src') },
  plugins: [{ name: 'shared-real-react', setup(builder) {
    builder.onResolve({ filter: /^(?:react|react-dom)(?:\/.*)?$/ }, args => ({
      path: pathToFileURL(require.resolve(args.path)).href, external: true,
    }));
    // Drawing is inert. Actual guide controls, Console transcript and parser remain mounted.
    builder.onLoad({ filter: /proposal-simulation\.jsx$/ }, () => ({
      contents: 'export const ProposalSimulation = () => null;', loader: 'js',
    }));
  } }],
});
for (const output of built.outputFiles) {
  await writeFile(output.path, output.contents);
  if (output.path.endsWith('.map') && process.env.FORGE_GUIDE_PACKAGE_MAP)
    await writeFile(process.env.FORGE_GUIDE_PACKAGE_MAP, output.contents);
  if (output.path.endsWith('.mjs') && process.env.FORGE_GUIDE_PACKAGE_BUNDLE)
    await writeFile(process.env.FORGE_GUIDE_PACKAGE_BUNDLE, output.contents);
}
const { GuidedSetup } = await import(pathToFileURL(modulePath).href);

async function manualExportRecovery(kind, scenario = null) {
  const portable = kind === 'portable';
  const browser = scenario?.startsWith('browser');
  const docker = kind === 'docker';
  const withoutGuide = scenario?.startsWith('browser-reopen-without-guide');
  const reopen = scenario === 'browser-reopen' || withoutGuide;
  const guideStatus = withoutGuide ? { available: false, status: 'unavailable', startup_retry_required: false } : { available: true, status: 'ready' };
  const unsupportedColony = scenario === 'terminal-unsupported';
  const plainColony = scenario === 'terminal-plain' || scenario === 'browser-plain' || unsupportedColony || docker;
  const localFinder = scenario === 'terminal-finder';
  const localSetup = plainColony || localFinder || browser;
  const terminal = scenario?.startsWith('terminal');
  const offers = [];
  const checkedApplication = kind === 'checked-application' || portable;
  const plan = name => ({ schema_version: 2, target: 'mac', provider: 'openai', model: 'gpt-6.1-sol',
    project: { name, slug: name.toLowerCase().replaceAll(' ', '-'), description: 'Prepare a useful workshop handover.' },
    agent_classes: [{ id: 'lead', name: 'Workshop owner', description: 'Keep the supplied workshop context.',
      instructions: 'Use the supplied evidence.', instances: 1, members: [], provider: 'openai', model: 'gpt-6.1-sol',
      tools: { memory: true, workspace: false, notes: 'none', mcp: [] } }],
    topology: { mode: 'manual', entrypoint: 'lead:main', edges: [] }, connections: [], flows: [],
    knowledge: { mode: 'none' }, advanced: { port: 4110 } });
  const guide = (id, name) => ({ id, version: 8, status: 'ready', stage: 'ready', completed_stages: [], answers: [],
    blueprint: plan(name), proposal: null, question: null, operation: null,
    brief: { facts: { outcome: { summary: 'Prepare workshop handovers.', status: 'confirmed', source_message_ids: ['real-user'] } }, requirements: [] },
    messages: [{ id: 'real-user', role: 'user', text: 'Prepare workshop handovers for our coordinators.' }],
    readiness: { ready: true, decision_blockers: [] }, capabilities: { available: true } });
  const a = guide('manual-export-a', 'Workshop A'), b = guide('manual-export-b', 'Workshop B');
  if (withoutGuide && scenario.endsWith('-edit')) {
    const status = scenario.endsWith('-failed-edit') ? 'failed' : 'interrupted';
    a.operation = { status, version: a.version, request_id: 'e'.repeat(64),
      request: { action: 'chat', version: a.version, text: 'Add a reviewer.', selected: [] },
      detail: 'The proposed edit did not finish.' };
  }
  const serviceHold = scenario === 'service-hold';
  if (serviceHold) {
    a.status = a.stage = 'review';
    a.proposal = structuredClone(a.blueprint);
    a.readiness = { ready: false, context_ready: true, decision_blockers: [], implementation_blockers: ['Check the issue tracker.'] };
    a.service_preparation = { status: 'unavailable', guide_id: a.id, guide_version: a.version,
      detail: 'Service checks are unavailable.', required_operations: [
        { id: 'ideas', service: 'Issue tracker', capability: 'read', operation: 'Read ideas', resource: 'studio-ideas' },
      ] };
  }
  const selectedPlan = a.proposal || a.blueprint;
  if (portable) {
    a.package_availability = { guide_id: a.id, guide_version: a.version, blueprint_hash: 'f'.repeat(64),
      source: a.proposal ? 'proposal' : 'blueprint', available: false, reason: 'Native package unavailable.' };
    selectedPlan.agent_classes[0].tools.read_only = true;
    selectedPlan.agent_classes.push({ ...structuredClone(selectedPlan.agent_classes[0]), id: 'editor', name: 'Editor' });
    selectedPlan.flows = [{ id: 'briefing', name: 'Launch briefing', steps: [
      { id: 'research', agent: 'lead:main', prompt: 'Review the launch notes 🚀.' },
      { id: 'check', agent: 'editor:main', prompt: 'Check dates.', depends_on: ['research'] },
      { id: 'edit', agent: 'editor:main', prompt: 'Draft a brief.', depends_on: ['research', 'check'] },
    ] }];
    if (scenario === 'terminal-daily') selectedPlan.flows.push({
      id: 'prototype', name: 'Prototype', steps: [{ id: 'draft', agent: 'lead:main', prompt: 'Draft a game.' }],
    });
    if (scenario === 'terminal-no-flow') selectedPlan.flows = [];
  }
  const need = { role: 'service_connector', operation: 'issues.read', effect: 'read', resource: 'studio-ideas', purpose: 'game-design' };
  if (scenario) selectedPlan.requirements = { 'lead:main': { needs: [need] } };
  if (localSetup) {
    if (plainColony) delete selectedPlan.requirements;
    delete a.package_availability;
    if (unsupportedColony) selectedPlan.agent_classes[0].tools.read_only = false;
  }
  if (docker) {
    a.blueprint.target = 'linux';
    a.package_availability = { guide_id: a.id, guide_version: a.version, blueprint_hash: 'f'.repeat(64),
      source: 'blueprint', available: true, reason: null, agent_team: { available: true, reason: null } };
    if (scenario === 'browser-docker-blocked')
      a.package_availability.agent_team.docker_unavailable = 'Docker reserves CONSOLE_SPACE for the host.';
  }
  const publication = ['publication', 'omitted-publication', 'reassigned-publication'].includes(scenario) &&
    { role: 'service_connector', operation: 'build.publish',
    effect: 'write', review: 'operator', resource: 'daily-build', purpose: 'studio-preview' };
  if (publication) {
    if (!portable) selectedPlan.agent_classes.push({ ...structuredClone(selectedPlan.agent_classes[0]), id: 'editor', name: 'Editor' });
    selectedPlan.agent_classes[1].tools.read_only = false;
    selectedPlan.requirements['editor:main'] = { may_request: [publication] };
  }
  const build = owner => ({ guide_id: owner.id, guide_version: owner.version, current: true, status: 'completed',
    build_id: `accepted-${owner.id}`, source_digest: (owner.id === a.id ? 'a' : 'b').repeat(64),
    package_sha256: (owner.id === a.id ? 'c' : 'd').repeat(64), ready_to_package: true,
    source_verified: true, worker_stop_confirmed: true, cleanup_pending: false,
    acceptance_current: true, acceptance_trusted: true,
    acceptance: { issuer: 'mobkit-launch-acceptance-host', source_digest: (owner.id === a.id ? 'a' : 'b').repeat(64),
      status: 'pass', tests_run: 1, requirements: [], counterexamples: [], summary: 'Inert accepted application source.' },
    files: [], checks: [], progress: [] });
  const packageUrl = docker ? '/api/blueprint/docker' : checkedApplication
    ? `/api/guide/${a.id}/implementation/package?build_id=${build(a).build_id}` : '/api/blueprint/package';
  const validationUrl = '/api/blueprint/validate';
  const validation = { valid: true, package_availability: { available: true }, files: [], checks: [] };
  if (scenario && !docker) {
    validation.valid = scenario !== 'invalid';
    validation.package_availability = { available: false, reason: 'This host cannot package the requested operations.' };
    validation.resolved = { requirements: { schema_version: 1,
      project: scenario === 'wrong-project' ? b.blueprint.project.slug : selectedPlan.project.slug,
      needs: scenario === 'empty' || plainColony ? [] : [{ member: 'lead:main', ...need }], may_request: [] } };
  }
  if (publication && scenario !== 'omitted-publication') {
    const member = scenario === 'reassigned-publication' ? 'lead:main' : 'editor:main';
    validation.resolved.requirements.may_request.push({ member, ...publication });
  }
  if (portable && scenario !== 'unsupported') {
    validation.portable_team = JSON.stringify({ schema_version: publication ? 2 : 1, entrypoint: 'lead:main',
      definition_toml: '[mob]\nid = "workshop-a"\n' +
        selectedPlan.flows.map(flow => '[flows.' + flow.id + ']\ndescription = "' + flow.name + ' 🚀"\n').join(''),
      roster: [{ identity: 'lead:main' }, { identity: 'editor:main' }], edges: [],
      requirements: validation.resolved.requirements }, null, 2) + '\n';
    validation.portable_team_sha256 = scenario === 'bad-digest' ? '0'.repeat(64)
      : createHash('sha256').update(validation.portable_team).digest('hex');
  }
  if (unsupportedColony) {
    delete validation.portable_team;
    delete validation.portable_team_sha256;
    validation.local_team_unavailable = 'Every member without a build.publish request must declare read_only.';
  } else if (terminal || serviceHold) validation.local_team_terminal = true;
  if (localFinder || scenario === 'terminal-daily') validation.local_team_finder = 'exa';
  if (browser) validation.local_team_browser = true;
  if (scenario === 'valid') validation.local_team_terminal = 'true';
  const finalContent = checkedApplication ? 'exact checked Workshop A package' : 'exact Workshop A native package';
  const noteA = '  Ask about the next workshop step.\nKeep my exact context \u00e5\u{1f9ed}.  ';
  const noteB = '  This observing idea belongs only to B.  ';
  const inputA = { key: inputKey(a), draft: noteA, selected: [], mode: 'chat' };
  const inputB = { key: inputKey(b), draft: noteB, selected: [], mode: 'chat' };
  const values = new Map([[GUIDE_KEY, a.id], ...[inputA, inputB].map(input => [input.key, JSON.stringify(input)])]);
  const storage = { getItem: key => values.get(key) ?? null, setItem: (key, value) => values.set(key, value),
    removeItem: key => values.delete(key), key: index => [...values.keys()][index] ?? null, get length() { return values.size; } };
  const dom = new JSDOM('<div id="root"></div>', { url: 'http://offline.test/', pretendToBeVisual: true });
  const session = 'x'.repeat(43);
  if (browser) {
    dom.reconfigure({ url: 'http://127.0.0.1:4000/' });
    dom.window.sessionStorage.setItem('forge.colony.session', session);
  }
  if (localSetup) {
    // JSDOM has no modal dialog methods. Chromium covers the native modal.
    dom.window.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
    dom.window.HTMLDialogElement.prototype.close = function () { this.open = false; };
  }
  const document = dom.window.document, calls = [], downloads = [], urls = new Map(), revoked = new Set();
  const deadlines = new Map(), held = [];
  const realSetTimeout = globalThis.setTimeout, realClearTimeout = globalThis.clearTimeout;
  const settle = () => new Promise(resolve => realSetTimeout(resolve, 10));
  let packageReads = 0, validationReads = 0, root;
  function hold(stage, options) {
    let resolve;
    const pending = new Promise(done => { resolve = done; });
    const read = { resolve, started: stage === 'headers', signal: options.signal, stage }; held.push(read);
    if (stage === 'headers') return pending;
    return { ok: true, status: 200, [stage === 'validation' ? 'json' : 'blob']: async () => {
      read.started = true; return pending;
    } };
  }
  const selection = { version: a.version, sha256: validation.portable_team_sha256 };
  const colony = `/api/guide/${a.id}/colony`;
  const commands = [];
  const scope = { ...need, member: 'lead:main', tool: 'issues' };
  const review = { ...selection, status: 'review', review_id: 'review-1', team: validation.portable_team,
    services: { required: plainColony ? [] : [scope], servers: [], ready: plainColony, authorized: plainColony } };
  const destination = 'c'.repeat(64), settings = [];
  const modelSettings = configured => Response.json({ ...selection, host_configured: plainColony,
    providers: plainColony ? [] : [{ provider: 'openai', source: configured ? 'saved' : null, editable: true, configured }] });
  let host = { ...selection, status: 'idle' };
  const replacements = { window: dom.window, document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement,
    requestAnimationFrame: dom.window.requestAnimationFrame.bind(dom.window),
    cancelAnimationFrame: dom.window.cancelAnimationFrame.bind(dom.window), IS_REACT_ACT_ENVIRONMENT: true,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    localStorage: storage, sessionStorage: dom.window.sessionStorage,
    // Accelerate only the export-read deadline. Actual metadata/polling timers keep their delays.
    setTimeout(callback, delay, ...args) {
      if (delay !== 60000) return realSetTimeout(callback, delay, ...args);
      const token = {}; deadlines.set(token, () => callback(...args)); return token;
    },
    clearTimeout(token) { if (!deadlines.delete(token)) realClearTimeout(token); },
    async fetch(url, options = {}) {
      const method = options.method || 'GET'; calls.push({ url, method });
      if (browser && url.startsWith(colony)) {
        assert.equal(options.headers['X-Forge-Colony'], session);
        assert.equal(options.credentials, 'omit');
        assert.equal(options.redirect, 'error');
        if (url === colony + '/providers?' + new URLSearchParams(selection))
          return modelSettings(false);
        if (url === colony + '/providers') {
          const data = JSON.parse(options.body);
          settings.push(data);
          return modelSettings(!data.remove);
        }
        if (method === 'GET') {
          assert.equal(url, colony + '?' + new URLSearchParams(selection));
          return Response.json(host);
        }
        const body = JSON.parse(options.body);
        commands.push(body);
        switch (body.action) {
          case 'plan': return Response.json(host = review);
          case 'cancel': return Response.json(host = { ...selection, status: 'idle' });
          case 'setup':
            if (body.command.action === 'prepare') return Response.json({ ...review, result: {
              destination_sha256: destination, review_id: 'sources', review: { project: 'workshop-a',
                snapshots: [{ ...scope, operator_reviewed: false, data: { text: 'Region\tUnits\n001\t12\n029\t18\n' } }] },
            } });
            return Response.json({ ...review, services: { ...review.services, ready: true, authorized: true,
              destination_sha256: destination }, result: {} });
          case 'deploy':
            host = { ...selection, status: 'running', instance: 'host-1' };
            throw new Error('Lost deployment response');
          case 'control': return Response.json({ reads: [], schedules: [], workflows: {} });
          case 'stop': return Response.json(host = { ...selection, status: 'unconfirmed', detail: 'No host is responding.' });
        }
        assert.fail('Unexpected operation');
      }
      if (terminal && url === `/api/guide/${a.id}/local-team`) {
        return new Promise(resolve => offers.push({ options, resolve }));
      }
      if (method !== 'GET') {
        if (checkedApplication) assert.ok(scenario && url === validationUrl, 'A declaration export may request only plan validation');
        assert.equal(method, 'POST');
        assert.ok([validationUrl, packageUrl].includes(url), 'Only deliberate pure validation/export POSTs are allowed');
        assert.deepEqual(JSON.parse(options.body), selectedPlan, 'Export reads use the exact selected plan');
        assert.equal(options.headers?.['Content-Type'], 'application/json');
        if (url === validationUrl) {
          validationReads++;
          if (scenario && !docker) return hold('validation', options);
          if (kind === 'native-validation' && validationReads <= 2) return hold('validation', options);
          assert.ok(validationReads <= 3, 'Validation is not automatically retried');
          return { ok: true, status: 200, json: async () => structuredClone(validation) };
        }
      }
      if (url === packageUrl) {
        assert.equal(method, checkedApplication ? 'GET' : 'POST', 'Native export remains an exact-plan POST and checked application remains GET-only');
        packageReads++;
        if (docker) return hold('body', options);
        if (kind !== 'native-validation' && packageReads <= 2) return hold(kind === 'native-headers' ? 'headers' : 'body', options);
        assert.equal(packageReads, kind === 'native-validation' ? 1 : 3, 'Only explicit retries may obtain another ZIP');
        return { ok: true, status: 200, blob: async () => new Blob([finalContent]) };
      }
      let result;
      if (url === `/api/guide/${a.id}`) result = structuredClone(a);
      else if (url === `/api/guide/${b.id}`) result = structuredClone(b);
      else if (url === '/api/guide/list') result = { setups: [a, b].map(owner => ({ id: owner.id, name: owner.blueprint.project.name, status: owner.status })) };
      else if (url === '/api/architect/status') result = withoutGuide ? guideStatus : { ...guideStatus, busy: false, model: 'gpt-6.1-sol' };
      else if (url === '/api/capabilities') result = { capabilities: {} };
      else if (url === '/api/checker-setup') result = { status: 'ready', can_prepare: false, detail: 'Inert ready checker' };
      else {
        for (const owner of [a, b]) {
          const base = `/api/guide/${owner.id}`;
          if (url === `${base}/implementation`) result = serviceHold || localSetup ? null : build(owner);
          else if (url.startsWith(`${base}/implementation/timeline?`)) result = { build_id: build(owner).build_id, frames: [], next_cursor: null, has_more: false };
          else if (withoutGuide && url.startsWith(`${base}/timeline?`)) throw new Error('Guide offline');
          else if (url.startsWith(`${base}/timeline?`)) result = { available: true, frames: [], bindings: [], next_cursor: null, latest_cursor: null, exhausted: true };
          else if (url === `${base}/gcp-deployment`) result = null;
        }
      }
      if (result !== undefined) return { ok: true, status: 200, json: async () => result };
      // Exact inert observation refusals for source paths with no installed/trial artifact.
      assert.match(url, /^\/api\/guide\/manual-export-[ab]\/(?:deployment(?:\/options\?.*)?|remote-deployment|rehearsal)$/,
        `Unexpected observation: ${url}`);
      return { ok: false, status: 404, json: async () => ({ detail: 'No inert installed or trial artifact.' }) };
    } };
  const previous = new Map(Object.keys(replacements).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  const createUrl = URL.createObjectURL, revokeUrl = URL.revokeObjectURL;
  for (const [key, value] of Object.entries(replacements)) Object.defineProperty(globalThis, key, { configurable: true, value });
  URL.createObjectURL = blob => { const url = `blob:manual-export-${urls.size}`; urls.set(url, blob); return url; };
  URL.revokeObjectURL = url => revoked.add(url);
  dom.window.HTMLAnchorElement.prototype.click = function() { downloads.push({ filename: this.download, blob: urls.get(this.href) }); };
  dom.window.HTMLElement.prototype.scrollTo = function() {};
  dom.window.HTMLElement.prototype.scrollIntoView = function() {};
  const composer = () => document.querySelector('#setup-message');
  const send = () => document.querySelector('#setup-send');
  const manual = () => document.querySelector(checkedApplication ? '.setup-manual-export' : '.setup-team-package');
  const download = () => [...manual().querySelectorAll('button')].find(button =>
    (checkedApplication ? /Download checked application|Preparing package/ : /Download agent team package|Preparing package/).test(button.textContent));
  const named = label => {
    const node = [...document.querySelectorAll('button')].find(button => button.textContent.trim() === label || button.querySelector('span')?.textContent === label);
    assert.ok(node, `Missing actual guide control: ${label}`); return node;
  };
  const click = node => act(async () => { node.click(); await settle(); });
  const setField = (node, value) => act(async () => {
    const select = node.tagName === 'SELECT';
    const proto = Object.getPrototypeOf(node);
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(node, value);
    node.dispatchEvent(new dom.window.Event(select ? 'change' : 'input', { bubbles: true }));
    await settle();
  });
  async function observeRead(index) {
    // Observe only the fake read already requested by the user's click, after existing fingerprints settle.
    for (let tries = 0; tries < 30 && !held[index]?.started; tries++) await act(settle);
    assert.equal(held[index]?.started, true, 'The explicit click must reach its selected export read');
  }
  async function finish(read, content) {
    assert.equal(read.started, true);
    const result = read.stage === 'validation' ? structuredClone(validation)
      : read.stage === 'headers' ? { ok: true, status: 200, blob: async () => new Blob([content]) } : new Blob([content]);
    await act(async () => { read.resolve(result); await settle(); });
    await act(settle);
  }
  try {
    const { createRoot } = require('react-dom/client');
    root = createRoot(document.getElementById('root'));
    await act(async () => { root.render(React.createElement(GuidedSetup, { active: true, bp: null, Icon: () => null,
      onBlueprint() {}, onSave() {}, config: { local_team_terminal: localSetup, local_team_browser: browser === true, architect: guideStatus } })); await settle(); });
    await act(settle);
    if (browser) {
      const entry = document.querySelector('[aria-label="Local colony setup"]');
      assert.match(entry.textContent, /Review access or reopen Meta Console/);
      assert.match(document.querySelector('.setup-visually-hidden[role="status"]').textContent,
        docker && !a.package_availability.agent_team.docker_unavailable ? /Plan saved\. Download the Docker deployment/ : /Plan saved\. Connect services or manage an existing colony/);
      assert.equal(entry.querySelectorAll('button').length, 1);
      assert.equal(calls.some(call => call.url.startsWith(colony)), false, 'Opening a saved plan does not poll the host');
      if (docker) {
        const buttons = [...document.querySelectorAll('button')].filter(button => button.textContent.includes('Download Docker deployment'));
        if (scenario === 'browser-docker-blocked') {
          assert.equal(buttons.length, 0);
          assert.match(manual().textContent, /Docker reserves CONSOLE_SPACE/);
          assert.equal(named('Download agent team package').disabled, false);
          assert.equal(named('Connect services or manage colony').disabled, false);
          return;
        }
        assert.equal(buttons.length, 1);
        assert.ok(buttons[0].classList.contains('primary'));
        assert.ok(!buttons[0].closest('details:not([open])'), 'The server default must be visible before expanding extra options');
        assert.ok(buttons[0].compareDocumentPosition(entry) & dom.window.Node.DOCUMENT_POSITION_FOLLOWING);
        const actions = buttons[0].closest('.setup-server-actions');
        assert.ok(actions.contains(entry));
        const instructions = actions.nextElementSibling;
        assert.ok(instructions.matches('details:not([open])'));
        assert.match(instructions.querySelector('summary').textContent, /existing Docker host/);
        assert.match(entry.textContent, /on this computer/);
        assert.match(instructions.textContent, /localhost refers to the container/);
        assert.match(instructions.textContent, /sh deploy.sh/);
        await click(buttons[0]);
        await observeRead(0);
        assert.equal(named('Preparing Docker deployment…').disabled, true);
        assert.equal(named('Connect services or manage colony').disabled, true);
        assert.equal(named('Download agent team package').disabled, true);
        assert.doesNotMatch(document.body.textContent, /Preparing package|Docker download started/);
        await finish(held[0], finalContent);
        assert.equal(named('Download Docker deployment').disabled, false);
        assert.equal(named('Connect services or manage colony').disabled, false);
        assert.match(actions.querySelector('[role="status"]').textContent, /Docker download started/);
        assert.doesNotMatch(manual().textContent, /Package download started/);
        assert.deepEqual(downloads.map(item => item.filename), ['workshop-a-docker.zip']);
        assert.deepEqual(calls.filter(call => call.method !== 'GET').map(call => call.url), [validationUrl, packageUrl]);
        assert.ok(named('Connect services or manage colony'));
        assert.equal(calls.some(call => call.url.startsWith(colony)), false);
        return;
      }
      if (withoutGuide) {
        if (a.operation) assert.match(document.querySelector('.setup-operation-failure').textContent, /Add a reviewer/);
        const guideSettingsButton = document.querySelector('.setup-provider-model').closest('button');
        assert.equal(guideSettingsButton.disabled, false);
        assert.equal(guideSettingsButton.getAttribute('aria-expanded'), 'false');
        assert.ok(!document.querySelector('[aria-label="Setup guide provider"]'));
        const notice = document.querySelector('.setup-native-chat [role="status"]');
        assert.match(notice?.textContent ?? '', /Guide unavailable.*Reconnect to edit this plan/);
        assert.ok(notice.classList.contains('setup-saved-guide-status'));
        assert.equal(notice.querySelector('button').textContent, 'Check guide status');
        assert.ok(!notice.querySelector('button').disabled);
      }
      if (reopen) host = { ...selection, status: 'running', instance: 'existing' };
      await click(named('Connect services or manage colony'));
      await observeRead(0);
      assert.equal(calls.some(call => call.url.startsWith(colony)), false, 'Check the exact plan first');
      await finish(held[0]);
      const modal = document.querySelector('dialog[aria-label="Set up this colony"]');
      assert.ok(modal);
      if (reopen) {
        await act(settle);
        assert.match(modal.textContent, /Your colony is running/);
        assert.equal(named('Open in Meta Console').disabled, false);
        assert.deepEqual(commands, [{ ...selection, action: 'control', instance: 'existing', command: { action: 'controls' } }]);
        assert.equal(calls.filter(call => call.url.startsWith(colony) && call.method === 'GET').length, 1);
        return;
      }
      assert.deepEqual(commands, [], 'No startup plan before provider settings review');
      if (!plainColony) {
        const key = modal.querySelector('input[type="password"]');
        await setField(key, 'fixture-key');
        assert.equal(named('Review team and services').disabled, true);
        await click(named('Save key'));
        assert.equal(key.value, '');
        assert.deepEqual(settings, [{ ...selection, provider: 'openai', api_key: 'fixture-key' }]);
        assert.doesNotMatch(JSON.stringify([...values.values(), ...Object.values(dom.window.sessionStorage)]), /fixture-key/);
        await click(named('Remove key'));
        assert.equal(settings.length, 1);
        await click(named('Confirm removal'));
        assert.deepEqual(settings.at(-1), { ...selection, provider: 'openai', remove: true });
      }
      await click(named('Review team and services'));
      assert.match(modal.textContent, /shares the full output/);
      assert.doesNotMatch(modal.textContent, /terminal|\/daily|\/run |\/status|Save team JSON/i);
      assert.deepEqual(commands, [{ ...selection, action: 'plan' }]);
      if (!plainColony) {
        assert.equal(named('Deploy').disabled, true, 'Required services block startup');
        await setField(modal.querySelector('.colony-services select'), 'text');
        await setField(modal.querySelector('.colony-services textarea'), 'Region\tUnits\n001\t12\n029\t18\n');
        await click(named('Review service access'));
        assert.deepEqual(commands.at(-1), { ...selection, action: 'setup', review_id: 'review-1',
          command: { action: 'prepare', bindings: [{ kind: 'text', text: 'Region\tUnits\n001\t12\n029\t18\n' }] } });
        assert.equal(named('Deploy').disabled, true, 'Preparing sources does not grant access');
        await setField(modal.querySelector('.colony-services input'), 'workshop-a');
        await click(named('Approve service setup'));
        assert.deepEqual(commands.at(-1), { ...selection, action: 'setup', review_id: 'review-1',
          command: { action: 'authorize', review_id: 'sources', destination_sha256: destination, confirm: 'workshop-a' } });
        assert.equal(named('Deploy').disabled, false, 'Deployment is a separate decision');
        await click(named('Cancel setup'));
        assert.ok(!document.querySelector('dialog'));
        assert.deepEqual(commands.at(-1), { ...selection, action: 'cancel', review_id: 'review-1' });
        return;
      }
      assert.equal(named('Deploy').disabled, false);
      await click(named('Deploy'));
      assert.deepEqual(commands.at(-1), { ...selection, action: 'deploy', review_id: 'review-1' });
      assert.match(modal.textContent, /could not confirm/);
      await click(named('Check status'));
      await act(settle);
      assert.deepEqual(commands.at(-1), { ...selection, action: 'control', command: { action: 'controls' }, instance: 'host-1' });
      assert.equal(commands.filter(c => c.action === 'deploy').length, 1);
      assert.equal(named('Open in Meta Console').disabled, false);
      await click(named('Stop colony'));
      assert.equal(commands.at(-1).action, 'control');
      await click(named('Confirm stop'));
      assert.deepEqual(commands.at(-1), { ...selection, action: 'stop', instance: 'host-1' });
      assert.match(modal.textContent, /did not confirm shutdown/);
      assert.doesNotMatch(modal.textContent, /This colony is stopped/);
      assert.equal(named('Review team and services').disabled, false);
      host = { ...selection, status: 'running', instance: 'host-1', detail: 'Shutdown failed. Try again.' };
      await click(named('Check status'));
      assert.match(modal.textContent, /Shutdown failed/);
      assert.equal(commands.filter(c => c.action === 'stop').length, 1);
      await click(named('Stop colony'));
      await click(named('Confirm stop'));
      host = { ...selection, status: 'stopped' };
      await click(named('Check status'));
      assert.match(modal.textContent, /This colony is stopped/);
      assert.equal(downloads.length, 0);
      assert.equal(composer().value, noteA);
      return;
    }
    if (localSetup) {
      const button = named('Set up this colony');
      assert.equal(button.disabled, false);
      await click(button);
      await observeRead(0);
      await finish(held[0]);
      if (unsupportedColony) {
        await act(settle);
        assert.match(document.querySelector('.setup-error')?.textContent || '', /must declare read_only/);
        assert.equal(document.querySelector('dialog') === null, true);
        assert.equal(offers.length, 0);
        assert.equal(downloads.length, 0);
        return;
      }
      for (let tries = 0; tries < 30 && !document.querySelector('dialog'); tries++) await act(settle);
      assert.ok(document.querySelector('dialog[aria-label="Set up this colony"]'));
      assert.ok(named('Open on this computer'));
      assert.equal(offers.length, 0);
      assert.equal(downloads.length, 0);
      if (localFinder) {
        const review = document.querySelector('dialog');
        assert.match(review.textContent, /\/find.*Exa for one search/);
        assert.doesNotMatch(review.textContent, /\/connect N/);
        assert.equal(review.querySelector('pre').textContent, validation.portable_team);
        await click(named('Open on this computer'));
        assert.equal(offers.length, 1);
        assert.deepEqual(JSON.parse(offers[0].options.body), { version: a.version, sha256: validation.portable_team_sha256 });
        await act(async () => {
          offers[0].resolve({ status: 202, json: async () => ({ status: 'sent_to_terminal' }) });
          await settle();
        });
      }
      return;
    }
    if (scenario) {
      const container = serviceHold
        ? [...document.querySelectorAll('[aria-label="Application build"] .implementation-warning')]
          .find(node => node.textContent.includes(a.service_preparation.detail))
        : manual();
      assert.ok(container, 'The actual tool plan export surface is mounted');
      if (serviceHold) {
        for (const details of document.querySelectorAll('details')) if (details.contains(container)) details.open = true;
      } else {
        container.open = true;
        assert.equal(download().disabled, false, 'Workshop A also has a checked application package');
      }
      const action = label => [...container.querySelectorAll('button')].find(node => node.textContent.trim() === label);
      const save = action('Save tool plan');
      assert.ok(save && !save.disabled, 'The selected plan has an available tool plan export');
      assert.ok(!action('Save team JSON'));
      await click(portable ? action('Review team JSON') : save); await observeRead(0);
      assert.equal(downloads.length, 0, 'Wait for the compiler result');
      if (scenario === 'departed' || scenario === 'reopened') {
        await click(named('Your setups')); await click(named('Workshop B')); await act(settle);
        assert.equal(values.get(GUIDE_KEY), b.id);
        if (scenario === 'reopened') {
          await click(named('Your setups')); await click(named('Workshop A')); await act(settle);
          assert.equal(values.get(GUIDE_KEY), a.id);
        }
      }
      await finish(held[0]);
      if (portable) {
        const preview = () => document.querySelector('[aria-label="Portable team definition"]');
        assert.equal(downloads.length, 0, 'Review must never download a file automatically');
        if (terminal) {
          for (let tries = 0; tries < 30 && !preview(); tries++) await act(settle);
          const open = action('Open on this computer');
          assert.ok(open && !open.disabled && action('Save team JSON'));
          assert.match(preview().textContent, /terminal for review/);
          assert.doesNotMatch(preview().textContent, /\/find|Exa for one search/);
          const toggle = () => preview().querySelector('.portable-team-daily input[type="checkbox"]');
          const fields = () => preview().querySelector('.portable-daily-fields');
          if (scenario === 'terminal-no-flow') assert.ok(!toggle());
          else {
            assert.equal(toggle().checked, false);
            assert.match(preview().textContent, /Reopening a team resumes its saved schedules/);
          }
          assert.ok(!fields());
          if (scenario === 'terminal') {
            await click(toggle());
            assert.ok(open.disabled);
            await click(toggle());
            assert.ok(!open.disabled && !fields(), 'Dropping the timing restores the team-only handoff');
          }
          const expected = { version: a.version, sha256: validation.portable_team_sha256 };
          const daily = scenario === 'terminal-daily' || scenario === 'terminal-departed';
          if (daily) {
            await click(toggle());
            assert.ok(open.disabled);
            assert.match(preview().textContent, /no inputs/);
            assert.match(preview().textContent, /Approve the schedule separately in the terminal/);
            assert.match(preview().textContent, /Publication still needs its own approval/);
            assert.match(preview().textContent, /saved team and JSON export unchanged/);
            const flow = fields().querySelector('select');
            const time = fields().querySelector('input[type="time"]');
            const zone = fields().querySelector('input[type="text"]');
            assert.equal(time.value, '');
            assert.equal(zone.value, Intl.DateTimeFormat().resolvedOptions().timeZone);
            assert.ok([...zone.list.options].some(item => item.value === 'Europe/Stockholm'));
            await setField(time, '09:00');
            if (scenario === 'terminal-daily') {
              assert.equal(flow.value, '');
              assert.ok(open.disabled, 'Choose one of the reviewed workflows');
              await setField(flow, 'prototype');
              assert.ok(!open.disabled);
              await setField(time, '09:00:10');
              assert.ok(open.disabled, 'Only exact minute start times are valid');
              await setField(time, '09:00');
              for (const invalid of ['', '+01:00', 'Unknown/Zone']) {
                await setField(zone, invalid);
                assert.ok(open.disabled);
                await click(open);
              }
            } else assert.equal(flow.value, 'briefing');
            await setField(zone, 'Europe/Stockholm');
            assert.ok(!open.disabled);
            expected.daily = { flow: scenario === 'terminal-daily' ? 'prototype' : 'briefing',
              time: '09:00', timezone: 'Europe/Stockholm' };
          }
          assert.equal(offers.length, 0);
          await act(async () => { open.click(); open.click(); await settle(); });
          assert.equal(offers.length, 1);
          assert.ok(open.disabled);
          const { options } = offers[0];
          assert.equal(options.method, 'POST');
          assert.equal(options.mode, 'same-origin');
          assert.equal(options.redirect, 'error');
          assert.equal(options.headers['Content-Type'], 'application/json');
          assert.deepEqual(JSON.parse(options.body), expected);
          const locked = () => [...preview().querySelectorAll('.portable-team-daily :is(input, select)')].every(input => input.disabled);
          if (daily) assert.ok(locked(), 'Timing stays locked while sending');
          const reply = async (status, body = 'sent_to_terminal') => act(async () => {
            offers.at(-1).resolve({ status, json: async () => ({ status: body }) });
            await settle();
          });
          if (scenario === 'terminal-departed') {
            await click(named('Your setups')); await click(named('Workshop B')); await act(settle);
            await click(named('Your setups')); await click(named('Workshop A')); await act(settle);
            manual().open = true;
            await click(named('Review team JSON')); await observeRead(1); await finish(held[1]);
            for (let tries = 0; tries < 30 && !preview(); tries++) await act(settle);
            await reply(202);
            assert.doesNotMatch(preview().textContent, /Sent to the Forge terminal/);
            assert.equal(named('Open on this computer').disabled, false);
            assert.equal(toggle().checked, false);
            assert.ok(!fields());
            assert.equal(offers.length, 1);
          } else if (scenario === 'terminal-daily') {
            await reply(202);
            assert.ok(open.disabled && locked(), 'The sent timing remains visible but locked');
            await click(action('Save team JSON'));
            assert.equal(downloads.length, 1);
            assert.equal(await downloads[0].blob.text(), validation.portable_team);
            await click(action('Review team JSON')); await observeRead(1); await finish(held[1]);
            for (let tries = 0; tries < 30 && !preview(); tries++) await act(settle);
            assert.equal(toggle().checked, false, 'Even reviewing the same file starts fresh');
            assert.equal(offers.length, 1);
          } else {
            await reply(409);
            assert.match(preview().textContent, /latest saved plan/);
            for (const [code, status] of [[200, 'sent_to_terminal'], [202, 'unexpected']]) {
              assert.equal(open.disabled, false);
              await click(open); await reply(code, status);
              assert.match(preview().textContent, /Delivery could not be confirmed/);
            }
            await click(open); await reply(202);
            assert.match(preview().textContent, /Sent to the Forge terminal\. Review the team there/);
            assert.ok(open.disabled);
            await click(open);
            assert.equal(offers.length, 4);
          }
          assert.equal(downloads.length, scenario === 'terminal-daily' ? 1 : 0);
          assert.equal(packageReads, 0);
          return;
        }
        if (scenario === 'valid' || serviceHold || publication) {
          for (let tries = 0; tries < 30 && !preview(); tries++) await act(settle);
          assert.ok(!action('Open on this computer'), 'The terminal requires both opt-in and an accepted guide');
          assert.ok(!preview().querySelector('.portable-team-daily'));
          assert.equal(preview().querySelector('pre').textContent, validation.portable_team);
          assert.equal(preview().querySelector('.portable-team-pin').textContent, validation.portable_team_sha256);
          if (publication) {
            const reads = preview().querySelector('[aria-label="Requested reads"]');
            assert.match(reads.textContent, /lead:main.*studio-ideas/);
            assert.doesNotMatch(reads.textContent, /editor:main|build\.publish|daily-build/);
            const requests = preview().querySelector('[aria-label="Build publication requests"]');
            assert.match(requests.textContent, /editor:main.*daily-build.*build\.publish.*studio-preview/);
            assert.doesNotMatch(preview().textContent, /\/prepare-read/);
          }
          const sharing = preview().querySelector('[aria-label="Workflow data sharing"]').textContent;
          assert.equal(sharing.match(/receives all run inputs/g).length, 3);
          assert.equal(sharing.match(/lead:main shares the full output of step research with editor:main/g).length, 2);
          assert.match(sharing, /editor:main also receives its own full output from step check/);
          assert.match(sharing, /Saving this file starts no workflow/);
          assert.match(preview().textContent, /grants no access/);
          const before = calls.length;
          await click(action('Save team JSON'));
          assert.equal(calls.length, before, 'Saving uses only the file the operator reviewed');
          assert.equal(downloads.length, 1);
          assert.equal(downloads[0].filename, 'workshop-a.team.json');
          assert.deepEqual(Buffer.from(await downloads[0].blob.arrayBuffer()), Buffer.from(validation.portable_team));
          await click(named('Your setups')); await click(named('Workshop B')); await act(settle);
          assert.ok(!preview());
          await click(named('Your setups')); await click(named('Workshop A')); await act(settle);
          assert.ok(!preview(), 'Returning to the same setup requires another review');
        } else {
          if (scenario !== 'departed' && scenario !== 'reopened') {
            for (let tries = 0; tries < 30 && !document.querySelector('.setup-error'); tries++) await act(settle);
            assert.match(document.querySelector('.setup-error')?.textContent || '', /could not verify portable team JSON/i);
          }
          assert.ok(!preview());
          assert.ok(!action('Save team JSON'));
          assert.equal(downloads.length, 0, 'Unsupported and stale reviews never fall back to another export');
        }
      } else if (scenario === 'valid' || serviceHold) {
        for (let tries = 0; tries < 30 && !downloads.length; tries++) await act(settle);
        assert.equal(downloads.length, 1);
        assert.equal(downloads[0].filename, 'workshop-a.requirements.json');
        assert.equal(downloads[0].blob.type, 'application/json');
        assert.deepEqual(JSON.parse(await downloads[0].blob.text()), validation.resolved.requirements);
      } else {
        if (scenario !== 'departed') {
          for (let tries = 0; tries < 30 && !document.querySelector('.setup-error'); tries++) await act(settle);
          assert.match(document.querySelector('.setup-error')?.textContent || '', /could not verify the tool plan/i);
        }
        assert.equal(downloads.length, 0, 'An invalid, unrelated or stale response cannot become a tool plan');
      }
      assert.deepEqual(calls.filter(call => call.method !== 'GET'), [{ url: validationUrl, method: 'POST' }]);
      assert.ok(!calls.some(call => /\/package(?:\?|$)/.test(call.url)), 'No application or native ZIP request');
      assert.equal(composer().value, scenario === 'departed' ? noteB : noteA);
      return;
    }
    assert.ok(manual(), 'The current ready setup has the actual selected export section');
    manual().open = true;
    assert.equal(download().disabled, false); assert.equal(send().disabled, false);
    assert.equal(composer().value, noteA);
    const originalA = structuredClone(a), originalB = structuredClone(b);
    await click(download()); await observeRead(0);
    assert.equal(packageReads, kind === 'native-validation' ? 0 : 1); assert.equal(held[0].started, true);
    const firstReads = { validationReads, packageReads };
    assert.equal(download().disabled, true); assert.equal(send().disabled, true);
    assert.equal(composer().disabled, true, 'The selected export excludes edits until its owned read settles');
    // Every fake transport ignores AbortSignal, so the real helper must release the UI itself.
    await act(async () => { for (const callback of [...deadlines.values()]) callback(); await settle(); });
    await act(settle);
    assert.equal(download().disabled, false, 'A held pure export read must release the actual retry button');
    assert.equal(send().disabled, false, 'A metadata-only export must release the guide composer after the read deadline');
    assert.equal(composer().disabled, false, 'The original editor becomes editable after the deadline');
    assert.match(document.querySelector('.setup-error')?.textContent || '', /taking too long.*Try again/);
    assert.equal(held[0].signal?.aborted, true); assert.equal(deadlines.size, 0);
    assert.deepEqual({ validationReads, packageReads }, firstReads, 'Timeout does not retry or export automatically'); assert.equal(downloads.length, 0);
    assert.equal(composer().value, noteA); assert.equal(JSON.parse(values.get(inputA.key)).draft, noteA);
    await finish(held[0], 'obsolete timed-out ZIP');
    assert.equal(downloads.length, 0);
    assert.deepEqual({ validationReads, packageReads }, firstReads, 'A late validation cannot start export and late bytes cannot retry');

    await click(download()); await observeRead(1);
    assert.equal(packageReads, kind === 'native-validation' ? 0 : 2); assert.equal(held[1].started, true);
    const departedReads = { validationReads, packageReads };
    await click(named('Your setups')); await click(named('Workshop B')); await act(settle);
    assert.equal(values.get(GUIDE_KEY), b.id); assert.equal(composer().value, noteB);
    await finish(held[1], 'late ZIP belonging to departed Workshop A');
    assert.equal(downloads.length, 0, 'A ZIP for the departed owner is never downloaded into B');
    assert.deepEqual({ validationReads, packageReads }, departedReads, 'A departed validation does not advance to package export');
    assert.equal(deadlines.size, 0); assert.equal(composer().value, noteB); assert.equal(composer().disabled, false);
    assert.equal(JSON.parse(values.get(inputA.key)).draft, noteA); assert.equal(JSON.parse(values.get(inputB.key)).draft, noteB);
    await click(named('Your setups')); await click(named('Workshop A')); await act(settle);
    manual().open = true;
    assert.equal(composer().value, noteA); assert.equal(download().disabled, false);
    await click(download());
    for (let tries = 0; tries < 30 && downloads.length === 0; tries++) await act(settle);
    assert.equal(packageReads, kind === 'native-validation' ? 1 : 3); assert.equal(downloads.length, 1);
    assert.equal(downloads[0].filename, checkedApplication ? 'workshop-a-application.zip' : 'workshop-a.zip');
    assert.equal(await downloads[0].blob.text(), finalContent);
    assert.equal(send().disabled, false); assert.equal(composer().value, noteA); assert.equal(composer().disabled, false); assert.equal(deadlines.size, 0);
    assert.deepEqual(a, originalA); assert.deepEqual(b, originalB);
    assert.ok(calls.every(call => call.method === 'GET' || !checkedApplication && call.method === 'POST' &&
      [validationUrl, packageUrl].includes(call.url)), 'No guide, build or installation command is admitted');
    assert.equal(validationReads, checkedApplication ? 0 : 3, 'Only three deliberate clicks validate the native plan');
    assert.equal(calls.filter(call => call.url === packageUrl).length, kind === 'native-validation' ? 1 : 3);
  } finally {
    if (root) await act(async () => root.unmount());
    URL.createObjectURL = createUrl; URL.revokeObjectURL = revokeUrl;
    dom.window.close();
    for (const [key, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor); else delete globalThis[key];
    }
  }
}

test('manual checked-application export recovers a held ZIP body without losing the guide draft or downloading a departed owner',
  () => manualExportRecovery('checked-application'));
test('the browser offers Docker first for a Linux server team and keeps local management available',
  () => manualExportRecovery('docker', 'browser-linux'));
test('the browser skips the Docker recommendation for a blocked Linux team and keeps both native actions',
  () => manualExportRecovery('docker', 'browser-docker-blocked'));
for (const [scenario, outcome] of [
  ['browser-plain', 'deploys the reviewed revision once, recovers a lost reply and confirms stop'],
  ['browser-reopen-without-guide', 'manages an accepted team without opening Guide settings when the Guide is offline'],
  ['browser-reopen-without-guide-failed-edit', 'keeps the saved colony accessible after a failed Guide edit'],
  ['browser-reopen-without-guide-interrupted-edit', 'keeps the saved colony accessible after an interrupted Guide edit'],
  ['browser-reopen', 'offers management from a saved plan and reopens an existing colony without starting it again'],
  ['browser-service', 'requires startup services and allows canceling the review before deploy'],
  ['terminal-unsupported', 'shows the compiler reason when a local team cannot run'],
  ['terminal-plain', 'offers local setup even without a missing tool or a pending package'],
  ['terminal-finder', 'displays the validated local finder without forwarding it to the terminal'],
  ['terminal', 'sends one explicit saved version and digest to the terminal, with retry after refusal'],
  ['terminal-daily', 'sends an optional daily workflow start for terminal review without changing the file'],
  ['terminal-no-flow', 'offers no daily start for a team without workflows'],
  ['terminal-departed', 'ignores a late terminal acknowledgement after reopening a guide'],
  ['valid', 'reviews workflow transfers before saving exact compiler bytes without a ZIP'],
  ['publication', 'keeps optional build publication separate from startup reads and saves v2 JSON'],
  ['service-hold', 'reviews the visible proposal with service checks unavailable'],
  ['bad-digest', 'rejects a mismatched compiler digest'],
  ['wrong-project', 'rejects a different team even with a correct digest'],
  ['unsupported', 'does not substitute a tool plan or package for unsupported JSON'],
  ['departed', 'drops a late validation after switching guides'],
  ['reopened', 'drops an earlier validation even after reopening the same setup'],
]) {
  test('guided portable export ' + outcome, () => manualExportRecovery('portable', scenario));
}
for (const [scenario, outcome] of [
  ['valid', 'saves only the resolved requirements even when packaging is unavailable'],
  ['service-hold', 'saves the visible proposal when required service checks are unavailable'],
  ['invalid', 'rejects failed validation even with a requirements result'],
  ['wrong-project', 'rejects requirements for a different project'],
  ['empty', 'rejects an empty compiler result'],
  ['omitted-publication', 'rejects a tool plan keeping the read but dropping a publication'],
  ['reassigned-publication', 'rejects a publication moved to another member of the same team'],
  ['departed', 'discards validation after switching to another guide'],
]) {
  test(`guided tool plan export ${outcome}`, () => manualExportRecovery('checked-application', scenario));
}
for (const [kind, stage] of [['native-validation', 'validation JSON'], ['native-headers', 'package response headers'], ['native-body', 'ZIP body']]) {
  test(`native-team export recovers held ${stage} without losing its draft, replaying work or downloading a departed owner`,
    () => manualExportRecovery(kind));
}
