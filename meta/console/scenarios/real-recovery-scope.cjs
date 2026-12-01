"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const { randomUUID } = require("node:crypto");
const { chromium } = require("playwright");
const { startFixture, eventually, rpc } = require("../acceptance-runtime.cjs");
const { startScopeProxy } = require("../recovery-scope-proxy.cjs");
const { assertScopeCancellation, heldReadsBeforeSwitch, heldReadsOfLastStart, liveHeldReads } = require("../recovery-scope-oracle.cjs");
const { browserFailureMonitor } = require("./browser-failure-monitor.cjs");

const evidence = process.env.META_BROWSER_EVIDENCE || path.join(__dirname, "../../output/playwright/console-acceptance");
const identity = "router:main";

async function timeline(fixture, scope = identity) {
  const filter = scope ? `identity=${encodeURIComponent(scope)}&` : "";
  const response = await fetch(`${fixture.backendUrl}/console/timeline?${filter}mode=recent&limit=1000`);
  assert.equal(response.status, 200);
  return response.json();
}

function cursorSeq(cursor) {
  const match = /^console:(\d+)$/.exec(cursor ?? "");
  assert(match, `owner frontier ${cursor} is a console cursor`);
  return Number(match[1]);
}

async function modelRequests(fixture) {
  const response = await fetch(`${fixture.backendUrl}/__fixture/requests`);
  assert.equal(response.status, 200); return response.json();
}

async function seed(fixture, marker, turns, first = 1) {
  for (let turn = first; turn < first + turns; turn++) {
    const text = `${marker} ${turn}.`;
    await fixture.control("model", { source: text, delay_ms: 0, chunk_chars: 1024 });
    const accepted = await rpc(fixture.baseUrl, "meta/console/send", {
      identity, content: `Record ${text}`, origin: "console:scope-acceptance", origin_kind: "operator",
      idempotency_key: randomUUID(), handling_mode: "queue",
    });
    assert.equal(accepted.status, 200); assert(accepted.body.result?.input_frame_id, JSON.stringify(accepted.body));
    // The turn settles once session history has reconciled it into the log:
    // those rows land after interaction_complete and still move the frontier.
    const interaction = accepted.body.result.interaction_id;
    await eventually(async () => {
      const frames = (await timeline(fixture)).frames.filter(frame => frame.interaction_id === interaction);
      return frames.some(frame => frame.kind === "interaction_complete")
        && frames.some(frame => frame.kind === "text_complete" && frame.source?.kind === "session_history");
    }, "real owner seed completes and settles");
  }
}

function transcript(page, host) {
  return page.locator(host === "shared" ? '[data-testid="shared-pane-0"] .cc-conversation-pane__scroll' : ".conv__body").first();
}
function editor(page, host) {
  return host === "shared" ? page.getByRole("textbox", { name: "Message", exact: true }) : page.getByTestId(`chat-composer:${identity}`).first();
}
async function openConversation(page, host) {
  if (host === "stock" && await editor(page, host).count() === 0) {
    await page.locator('.agent[role="button"], .cc-sidebar-row').filter({ hasText: /router/i }).first().click();
  }
  await editor(page, host).waitFor();
}
async function quoteMarker(page, host, marker) {
  const scope = host === "shared" ? page.getByTestId("shared-pane-0") : page.locator(".conv").first();
  const source = scope.locator("[data-quote-message-id] p").filter({ hasText: marker }).first();
  await source.evaluate(node => {
    const range = document.createRange(); range.selectNodeContents(node);
    const selection = window.getSelection(); selection.removeAllRanges(); selection.addRange(range);
  });
  await scope.getByRole("button", { name: "Add to message", exact: true }).click();
  await scope.locator(".cc-context-chip").waitFor();
}

async function scopeCancellation(host, phase) {
  assert(process.env.META_EXAMPLE_BIN_DIR, "Use the coordinator's immutable prebuilt native fixture; do not build from a browser shard.");
  const name = `real-${host}-scope-cancel-${phase}`;
  const stateRoot = await fs.mkdtemp(path.join(os.tmpdir(), "meta-scope-owners-"));
  const owners = {};
  let proxy, browser, page, monitor, result;
  await fs.mkdir(evidence, { recursive: true });
  try {
    owners["scope-a"] = await startFixture({ stateDir: path.join(stateRoot, "a") });
    owners["scope-b"] = await startFixture({ stateDir: path.join(stateRoot, "b") });
    const oldMarker = `Private old authority ${randomUUID()}`;
    const replacementMarker = `Replacement authority ${randomUUID()}`;
    // Each owner numbers the rows of its own console log, where the other
    // member's startup turn lands on its own schedule and holds about as many
    // rows as two seeded turns: different history lengths alone can leave the
    // two frontiers equal. Add replacement turns until its frontier passes
    // every row of the settled old owner. Cursors only grow, so no old cursor
    // can then name a replacement position, and the transferred-cursor
    // assertions stay meaningful.
    await seed(owners["scope-a"], oldMarker, 1);
    await seed(owners["scope-b"], replacementMarker, 3);
    let replacementHistory = await timeline(owners["scope-b"]);
    for (let turn = 4; ; turn++) {
      const oldFrontier = (await timeline(owners["scope-a"], null)).latest_cursor;
      if (cursorSeq(replacementHistory.latest_cursor) > cursorSeq(oldFrontier)) break;
      assert(turn <= 6, `replacement frontier ${replacementHistory.latest_cursor} does not pass old owner frontier ${oldFrontier}`);
      await seed(owners["scope-b"], replacementMarker, 1, turn);
      replacementHistory = await timeline(owners["scope-b"]);
    }
    const before = await Promise.all(Object.values(owners).map(async owner => (await modelRequests(owner)).length));
    proxy = await startScopeProxy(owners);
    if (phase === "seed") proxy.holdHistory("scope-a", host);
    browser = await chromium.launch({ headless: true });
    page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
    page.setDefaultTimeout(20_000);
    monitor = browserFailureMonitor(page.context(), { origin: proxy.baseUrl, initializationPrefixes: ["/scope-a", "/scope-b"] });
    await monitor.during(page, "initial old-authority host", async () => {
      await page.goto(`${proxy.baseUrl}/${host === "shared" ? "shared" : "scoped"}?runtime-scope-switch=1`);
      await page.getByTestId("host-scope").waitFor();
      if (host === "stock") await page.locator('.agent[role="button"], .cc-sidebar-row').filter({ hasText: /router/i }).first().waitFor();
      if (phase === "repair") await page.locator('[data-testid="console-transport-status"][data-phase="live"]').waitFor();
      // The stock console cancels the held read of each earlier start itself:
      // the action ends once the read of its last start is held.
      else if (host === "stock") await eventually(() => heldReadsOfLastStart({ observations: proxy.observations, held: proxy.held.map(item => item.observation), scope: "scope-a" }).length > 0, "initial successful owner history of the console's last start is held");
      else await eventually(() => proxy.held.some(item => !item.observation.abortedAt), "initial successful owner history is held");
      // The seed phase holds the last start's read on purpose, so it never
      // finishes inside this action: the action ends once that read has begun.
    }, { priorRequests: () => false, initialize: ["/scope-a"], lastStartHeld: phase === "seed" });
    if (phase === "repair") {
      await page.locator('[data-testid="console-transport-status"][data-phase="live"]').waitFor();
      await openConversation(page, host);
      await transcript(page, host).getByText(`${oldMarker} 1.`, { exact: true }).waitFor();
      await editor(page, host).fill("Unsent draft owned by the old authority");
      await quoteMarker(page, host, oldMarker);
      // Only the global subscription recent page is held for stock. Per-pane
      // terminal reconciliation is separate and cannot satisfy this witness.
      proxy.holdHistory("scope-a", host);
      await owners["scope-a"].control("fault", { fault: "expired" });
      proxy.disconnect("scope-a");
      await eventually(() => proxy.observations.some(item => item.scope === "scope-a" && item.path.startsWith("/console/timeline/stream") && item.status === 409), "actual old owner returns expired replay");
    }
    const held = await heldReadsBeforeSwitch({ held: proxy.held, phase, wait: eventually, settle: async () => {
      if (host === "stock") await page.locator('.agent[role="button"], .cc-sidebar-row').filter({ hasText: /router/i }).first().waitFor();
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    } });
    const switchedAt = proxy.now();
    await monitor.during(page, "explicit host authority switch", async () => {
      await page.getByRole("button", { name: "Change host scope", exact: true }).click();
      await eventually(() => held.every(item => item.observation.abortedAt >= switchedAt), "scope switch aborts every held old history socket");
      // The list above was taken before the switch. A read that came to be
      // held after that is in the proxy's own list only; the switch cancels
      // it as well.
      await eventually(() => liveHeldReads({ held: proxy.held, scope: "scope-a" }).length === 0, "scope switch leaves no held old history socket live");
      await page.locator('[data-testid="console-transport-status"][data-phase="live"]').waitFor();
      await openConversation(page, host);
      await transcript(page, host).getByText(`${replacementMarker} 3.`, { exact: true }).waitFor();
    }, { priorRequests: request => new URL(request.url()).pathname.startsWith("/scope-a/"), initialize: ["/scope-b"] });
    proxy.releaseHistory();
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    result = {
      phase, host, authorityEvidence: "two isolated real runtime owners; no server-authenticated principal-change claim",
      oldScope: "scope-a", replacementScope: "scope-b", switchedAt, oldMarker, replacementMarker,
      held: held.map(item => item.observation), everyHeld: proxy.held.map(item => item.observation), observations: proxy.observations,
      replacementFrames: (await timeline(owners["scope-b"])).frames,
      prebrowserReplacementCursor: replacementHistory.latest_cursor,
      transcript: await transcript(page, host).innerText(),
      rows: await transcript(page, host).locator("[data-conversation-row-id]").evaluateAll(nodes => nodes.map(node => node.dataset.conversationRowId)),
      draft: await editor(page, host).inputValue(), contextCount: await page.locator(".cc-context-chip").count(),
      phaseAfter: await page.getByTestId("console-transport-status").getAttribute("data-phase"),
      errors: monitor.errors, expectedFailures: monitor.expected, failedRequests: monitor.failures,
      modelRequestCounts: { before, after: await Promise.all(Object.values(owners).map(async owner => (await modelRequests(owner)).length)) },
    };
    monitor.assertClean();
    assertScopeCancellation(result);
    await page.screenshot({ path: path.join(evidence, `${name}-replacement-1600.png`), fullPage: true });
    monitor.assertClean();
    await fs.writeFile(path.join(evidence, `${name}.json`), JSON.stringify(result, null, 2));
    monitor.assertClean();
  } catch (error) {
    if (page) await page.screenshot({ path: path.join(evidence, `${name}-failure.png`), fullPage: true }).catch(() => {});
    await fs.writeFile(path.join(evidence, `${name}-failure.json`), JSON.stringify({ error: error.stack, result,
      observations: proxy?.observations, held: proxy?.held.map(item => item.observation),
      errors: monitor?.errors, expectedFailures: monitor?.expected, failedRequests: monitor?.failures,
      ownerLogs: Object.fromEntries(Object.entries(owners).map(([scope, owner]) => [scope, owner.logs()])),
    }, null, 2)).catch(() => {});
    throw error;
  } finally {
    monitor?.stop();
    // Always attempt every owned teardown, even if a browser or proxy close
    // fails. Only these private fixture state directories are removed.
    const cleanup = [];
    if (browser) cleanup.push(browser.close());
    if (proxy) cleanup.push(proxy.close());
    const closed = await Promise.allSettled([...cleanup, ...Object.values(owners).map(owner => owner.close())]);
    await fs.rm(stateRoot, { recursive: true, force: true });
    const failures = closed.filter(item => item.status === "rejected").map(item => item.reason);
    if (failures.length) throw new AggregateError(failures, "scope acceptance owned teardown failed");
  }
}

const scenarios = ["stock", "shared"].flatMap(host => ["seed", "repair"].map(phase => ({
  id: `real-${host}-scope-cancel-${phase}`, family: "real-runtime", backend: "real",
  run: () => scopeCancellation(host, phase),
})));
module.exports = { scenarios };
