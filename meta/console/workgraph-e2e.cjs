#!/usr/bin/env node

// WorkGraph graph-view browser e2e: boots the real console bundle in
// chromium against crates/meerkat-meta/examples/workgraph_console_reference
// (library-mode runtime, builder-wired ephemeral WorkGraph service,
// unenforced console), seeds a deterministic six-item fixture through the
// real `POST /console/rpc` wire contract (goal/create root + 5 children,
// 5 parent edges + 1 blocks edge, one claim/close/block each), then
// asserts the panel's default (open work shown, the finished item hidden
// and counted, in the Outline and the Graph; a status chip narrows both) and
// the graph view (console v2 spec B2): the goal's frame holds its five
// items (containment, not parent lines), the one blocks edge is drawn with
// its word, per-status classes, the glance figures, the critical path and
// its toggle, a wheel that scrolls and zooms with Ctrl, drag-pan, Fit, a
// refresh that keeps the person's pan and zoom, click-select into the
// drawer, and the focus on one item's dependencies with its way back.
//
// Then, against the same gateway, the Work orders panel as a signed-in
// person uses it: the panel is shown because the gateway's capabilities
// name the order doors and the feature; an offer made through the panel is
// the request the browser sent and the order shown is the gateway's; a
// reload reads it back; a withdrawal reads as withdrawn after another
// reload; a late withdrawal from a second page is refused by the gateway
// and shown as a refusal; and an offer to a name no member holds, sent by
// the harness, is refused and leaves no order in what the page reads.
//
// Structure mirrors memory-e2e.cjs / browser-e2e.cjs (spawn backend via
// repo-cargo, wait for /healthz + /console, playwright chromium, assert,
// SIGTERM/SIGKILL teardown). Screenshots always land in a mkdtemp dir
// (path printed) so a green run keeps visual evidence too.

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const crypto = require("node:crypto");
const { spawn, spawnSync } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");
const { chromium } = require("playwright");
const { exampleBackendSpec } = require("./example-backend.cjs");
const { LOOPBACK_ANY_PORT, awaitFixtureReady } = require("./fixture-ready.cjs");

const repoRoot = path.resolve(__dirname, "..");
const screenshotDir = fs.mkdtempSync(path.join(os.tmpdir(), "workgraph-e2e-"));

// ── Harness plumbing (matches browser-e2e.cjs) ──────────────────────────


async function waitForHttpOk(url, timeoutMs = 240_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url);
      if (response.ok) return;
    } catch (_) {
      // Backend is still compiling/starting.
    }
    await sleep(500);
  }
  throw new Error(`timed out waiting for ${url}`);
}

function waitForExit(child, timeoutMs = 5_000) {
  return new Promise((resolve) => {
    if (child.exitCode !== null) {
      resolve();
      return;
    }
    const timer = setTimeout(() => {
      if (child.exitCode === null) child.kill("SIGKILL");
      resolve();
    }, timeoutMs);
    child.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
  });
}

async function stopBackend(child) {
  if (!child || child.exitCode !== null) return;
  child.kill("SIGTERM");
  await waitForExit(child);
}

async function launchBrowser() {
  try {
    return await chromium.launch({ headless: true });
  } catch (launchError) {
    const npxCommand = process.platform === "win32" ? "npx.cmd" : "npx";
    const installResult = spawnSync(npxCommand, ["playwright", "install", "chromium"], {
      cwd: __dirname,
      stdio: "inherit",
    });
    if (installResult.status !== 0) {
      throw new Error(`playwright chromium install failed with status ${installResult.status}`);
    }
    return chromium.launch({ headless: true });
  }
}

async function gotoConsole(page, url) {
  await page.goto(url, { waitUntil: "domcontentloaded", timeout: 30_000 });
  await page.waitForSelector('[data-testid="meerkat-console"]', { timeout: 30_000 });
}

// ── Seed over the real console RPC wire contract ────────────────────────

// The console owns a WorkGraph claim by its signed-in caller, so the seed
// claims as a person: an HS256 token of the fixture's development issuer
// (workgraph_console_reference.rs), volunteered to its open console.
function seedPersonToken() {
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const signed = `${encode({ alg: "HS256", typ: "JWT", kid: "kid-current" })}.${encode({
    sub: "operator@fixture.test",
    email: "operator@fixture.test",
    provider: "google_oauth",
    iss: "https://trusted.meta.localhost",
    aud: "meerkat-console",
    iat: now,
    exp: now + 3600,
  })}`;
  const signature = crypto.createHmac("sha256", "phase7-trusted-current-secret").update(signed).digest("base64url");
  return `${signed}.${signature}`;
}

let rpcSeq = 0;
async function rpc(baseUrl, method, params, bearer) {
  rpcSeq += 1;
  const response = await fetch(`${baseUrl}/console/rpc`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      ...(bearer ? { authorization: `Bearer ${bearer}` } : {}),
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: `wg-e2e-${rpcSeq}`, method, params }),
  });
  assert.ok(response.ok, `${method}: http ${response.status}`);
  const body = await response.json();
  if (body.error) {
    // -32041 unavailable / -32042 conflict / -32030 denied are all fatal
    // fixture bugs here - the reference runtime runs unenforced.
    throw new Error(`${method} failed: ${JSON.stringify(body.error)}`);
  }
  return body.result;
}

async function seedWorkGraph(baseUrl) {
  // Root via goal/create so the graph carries an attention binding too.
  const goal = await rpc(baseUrl, "meta/workgraph/goal/create", {
    title: "Ship 0.8.13",
    target: { kind: "identity", identity: "planner" },
  });
  const rootId = goal.item.id;
  assert.ok(rootId, "goal/create must return the goal work item");
  assert.equal(goal.attention.status.state, "active");

  const childTitles = [
    "Graph layout module",
    "Graph view component",
    "Panel toggle wiring",
    "Browser e2e lane",
    "Console docs note",
  ];
  const children = [];
  for (const title of childTitles) {
    const created = await rpc(baseUrl, "meta/workgraph/create", { title });
    assert.ok(created.item.id, `create '${title}' returned an item id`);
    children.push(created.item);
  }

  // Edges first (links never bump item revisions, so the create-time CAS
  // tokens below stay valid). Parent edges run child→parent.
  for (const child of children) {
    await rpc(baseUrl, "meta/workgraph/link", {
      kind: "parent",
      from_id: child.id,
      to_id: rootId,
    });
  }
  await rpc(baseUrl, "meta/workgraph/link", {
    kind: "blocks",
    from_id: children[0].id,
    to_id: children[3].id,
  });

  // One child each: in_progress / completed / blocked. Every mutation
  // threads the item's latest returned revision.
  const claimed = await rpc(baseUrl, "meta/workgraph/claim", {
    id: children[0].id,
    expected_revision: children[0].revision,
  }, seedPersonToken());
  assert.equal(claimed.item.status, "in_progress");
  const closed = await rpc(baseUrl, "meta/workgraph/close", {
    id: children[1].id,
    expected_revision: children[1].revision,
  });
  assert.equal(closed.item.status, "completed");
  const blocked = await rpc(baseUrl, "meta/workgraph/block", {
    id: children[2].id,
    expected_revision: children[2].revision,
  });
  assert.equal(blocked.item.status, "blocked");

  // Wire-level sanity before touching the browser: 6 items, 6 edges. The
  // default snapshot drops terminal rows, so opt in like the panel does.
  const snapshot = await rpc(baseUrl, "meta/workgraph/snapshot", {
    include_terminal: true,
  });
  assert.equal(snapshot.items.length, 6, "seeded item count");
  assert.equal(snapshot.edges.length, 6, "seeded edge count (5 parent + 1 blocks)");
  assert.equal(snapshot.attention.length, 1, "goal binding present");
  console.log(`workgraph e2e: seeded root ${rootId} + ${children.length} children`);
  return {
    rootId,
    childIds: children.map((child) => child.id),
    claimedId: children[0].id,
    claimedRevision: claimed.item.revision,
    completedId: children[1].id,
    blockedTargetId: children[3].id,
  };
}

// ── Browser assertions ───────────────────────────────────────────────────

async function runBrowserChecks(page, baseUrl, seeded) {
  await gotoConsole(page, `${baseUrl}/console`);
  await page.click('[data-testid="nav:workgraph"]');
  await page.waitForSelector('[data-testid="workgraph-panel"]', { timeout: 15_000 });

  await page.click('[data-testid="workgraph-view-toggle:graph"]');
  await page.waitForSelector('[data-testid="workgraph-graph"]', { timeout: 15_000 });
  // Snapshot hydration is async; wait for the fixture to draw. The panel
  // opens on open work: the goal's header is a node, and the completed child
  // is hidden, so 5 nodes.
  const nodeCount = (count) => page.waitForFunction(
    (wanted) => document.querySelectorAll('[data-testid="workgraph-graph-node"]').length === wanted,
    count,
    { timeout: 15_000 },
  );
  await nodeCount(5);
  assert.equal(
    await page.locator('[data-testid="workgraph-graph-node"][data-status="completed"]').count(),
    0,
    "a finished item is hidden until asked for",
  );
  assert.equal(
    ((await page.locator('[data-testid="workgraph-scope"]').textContent()) ?? "").trim(),
    "5 open items · 1 finished item hidden",
    "the panel says how much it shows and how much it hides",
  );
  // The same default in the Outline: the completed child has no row.
  await page.click('[data-testid="workgraph-view-toggle:tree"]');
  await page.waitForSelector(`[data-testid="workgraph-panel-item:${seeded.rootId}"]`, { timeout: 5_000 });
  assert.equal(await page.locator('[data-testid^="workgraph-panel-item:"]').count(), 5, "the outline lists the open work");
  assert.equal(
    await page.locator(`[data-testid="workgraph-panel-item:${seeded.completedId}"]`).count(),
    0,
    "the outline hides the finished item too",
  );
  // A status chip narrows both views; its goal stays as context.
  await page.click('[data-testid="workgraph-filter:blocked"]');
  await page.waitForFunction(
    () => document.querySelectorAll('[data-testid^="workgraph-panel-item:"]').length === 2,
    null,
    { timeout: 5_000 },
  );
  assert.equal(
    await page.locator(`[data-testid="workgraph-panel-item:${seeded.rootId}"]`).getAttribute("data-context"),
    "true",
    "the goal of the one blocked item stays as context",
  );
  await page.click('[data-testid="workgraph-filters-clear"]');
  await page.click('[data-testid="workgraph-view-toggle:graph"]');
  await nodeCount(5);
  // Asked for, the finished item is drawn with the others; the rest of the
  // walk keeps it in view.
  await page.click('[data-testid="workgraph-show-finished"]');
  await nodeCount(6);

  assert.equal(await page.locator('[data-testid="workgraph-graph-node"]').count(), 6);
  for (const status of ["in_progress", "completed", "blocked"]) {
    const count = await page
      .locator(`[data-testid="workgraph-graph-node"][data-status="${status}"]`)
      .count();
    assert.equal(count, 1, `exactly one ${status} node`);
    const classes = (await page
      .locator(`[data-testid="workgraph-graph-node"][data-status="${status}"]`)
      .getAttribute("class")) ?? "";
    assert.ok(classes.includes(`is-${status}`), `node carries is-${status}: ${classes}`);
  }

  // Containment, not parent lines: the goal heads its own frame and the
  // five children sit inside it; only the blocks edge is drawn.
  assert.equal(
    await page.locator(`[data-testid="workgraph-graph-frame:${seeded.rootId}"]`).count(),
    1,
    "the goal draws its frame",
  );
  assert.equal(
    await page.locator(`[data-testid="workgraph-graph-node"][data-goal-id="${seeded.rootId}"]`).count(),
    5,
    "the five children carry their goal",
  );
  const frameBox = await page.locator(`[data-testid="workgraph-graph-frame:${seeded.rootId}"]`).boundingBox();
  assert.ok(frameBox, "the goal frame has a box");
  for (const childId of seeded.childIds) {
    const box = await page.locator(`[data-testid="workgraph-graph-node"][data-item-id="${childId}"]`).boundingBox();
    assert.ok(box, `child ${childId} is drawn`);
    assert.ok(
      box.x >= frameBox.x - 1 && box.y >= frameBox.y - 1
        && box.x + box.width <= frameBox.x + frameBox.width + 1
        && box.y + box.height <= frameBox.y + frameBox.height + 1,
      `child ${childId} sits inside its goal's frame`,
    );
  }
  assert.equal(await page.locator('[data-testid="workgraph-graph-edge"]').count(), 1);
  assert.equal(
    await page.locator('[data-testid="workgraph-graph-edge"][data-kind="parent"]').count(),
    0,
    "parent membership is containment, not a line",
  );
  assert.equal(
    await page.locator('[data-testid="workgraph-graph-edge"][data-kind="blocks"]').count(),
    1,
  );

  // Label legibility: the graph opts out of the global icon stroke (which
  // used to outline every glyph), and titles render at a real pixel size
  // instead of shrinking with a viewBox fit.
  const titleStyle = await page.evaluate(() => {
    const title = document.querySelector(".workgraph-graph__node-title");
    const style = getComputedStyle(title);
    return {
      stroke: style.stroke,
      fontFamily: style.fontFamily,
      renderedHeight: title.getBoundingClientRect().height,
      consoleFont: getComputedStyle(document.querySelector('[data-testid="workgraph-graph-frame"]'))
        .fontFamily,
    };
  });
  assert.equal(titleStyle.stroke, "none", "graph titles carry no inherited stroke");
  assert.ok(
    titleStyle.renderedHeight >= 10,
    `graph titles render legibly at fit: ${titleStyle.renderedHeight}px`,
  );
  assert.equal(titleStyle.fontFamily, titleStyle.consoleFont, "titles use the console font stack");
  assert.equal(
    await page.locator('[data-testid="workgraph-graph-edge-label"]').count(),
    1,
    "the blocks edge carries its label",
  );

  // The glance strip answers the first question with the seeded numbers:
  // each tile's figure is its value element (the foot holds other numbers).
  const figure = async (key) => {
    const tile = page.locator(`[data-testid="workgraph-glance:${key}"]`);
    const text = ((await tile.textContent()) ?? "").replace(/\s+/g, " ");
    const value = Number(((await tile.locator(".cc-figure__value").first().textContent()) ?? "").trim());
    return { text, value };
  };
  const done = await figure("done");
  assert.equal(done.value, 1, `one item is done: ${done.text}`);
  assert.ok(/of\s*6/.test(done.text), `of six items: ${done.text}`);
  assert.equal((await figure("in_progress")).value, 1, "one item in progress");
  assert.equal((await figure("blocked")).value, 1, "one item blocked");
  const toFinish = await figure("to_finish");
  assert.equal(toFinish.value, 2, `the critical path has two steps: ${toFinish.text}`);

  // The critical path (the claimed item, then the item it blocks) is on by
  // default for a chain of two, drawn in the accent; the toggle turns it off.
  const criticalToggle = page.locator('[data-testid="workgraph-critical-path"]');
  assert.equal(await criticalToggle.getAttribute("aria-pressed"), "true", "the critical path is on by default");
  const accentNodes = () => page.locator('[data-testid="workgraph-graph-node"].is-accent').evaluateAll(
    (nodes) => nodes.map((node) => node.getAttribute("data-item-id")).sort(),
  );
  assert.deepEqual(await accentNodes(), [seeded.claimedId, seeded.blockedTargetId].sort(), "the chain is drawn in the accent");
  await criticalToggle.click();
  assert.equal(await criticalToggle.getAttribute("aria-pressed"), "false");
  assert.deepEqual(await accentNodes(), [], "the toggle turns the highlight off");
  await criticalToggle.click();
  assert.equal(await criticalToggle.getAttribute("aria-pressed"), "true");

  // Scroll, zoom and pan smoke: each gesture must move the viewport
  // transform. The picture reads top to bottom, so a plain wheel scrolls it
  // (the zoom stays) and the wheel with Ctrl held zooms.
  const viewport = page.locator('[data-testid="workgraph-graph-viewport"]');
  const initialTransform = await viewport.getAttribute("transform");
  assert.ok(initialTransform, "viewport carries a transform");
  const box = await page.locator('[data-testid="workgraph-graph"]').boundingBox();
  assert.ok(box, "graph svg has a bounding box");
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  const scaleOf = (transform) => Number(/scale\(([\d.]+)\)/.exec(transform ?? "")?.[1] ?? "1");
  const moved = (previous) => page.waitForFunction(
    (before) =>
      document
        .querySelector('[data-testid="workgraph-graph-viewport"]')
        ?.getAttribute("transform") !== before,
    previous,
    { timeout: 5_000 },
  );

  await page.mouse.move(cx, cy);
  await page.mouse.wheel(0, 120);
  await moved(initialTransform);
  const scrolledTransform = await viewport.getAttribute("transform");
  assert.equal(scaleOf(scrolledTransform), scaleOf(initialTransform), "a plain wheel scrolls and leaves the zoom alone");

  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -240);
  await page.keyboard.up("Control");
  await moved(scrolledTransform);
  const zoomedTransform = await viewport.getAttribute("transform");
  assert.ok(scaleOf(zoomedTransform) > scaleOf(scrolledTransform), "the wheel with Ctrl held zooms in");

  // Drag from a corner of the canvas (background, not a node label).
  const panStartX = box.x + box.width - 30;
  const panStartY = box.y + box.height - 30;
  await page.mouse.move(panStartX, panStartY);
  await page.mouse.down();
  await page.mouse.move(panStartX - 70, panStartY - 40, { steps: 5 });
  await page.mouse.up();
  // pointermove is a continuous-priority React event: wait for the state
  // flush to land in the DOM (same settle the zoom assertion gets) instead
  // of racing the CDP round-trip.
  await page.waitForFunction(
    (previous) =>
      document
        .querySelector('[data-testid="workgraph-graph-viewport"]')
        ?.getAttribute("transform") !== previous,
    zoomedTransform,
    { timeout: 5_000 },
  );
  const pannedTransform = await viewport.getAttribute("transform");
  assert.notEqual(pannedTransform, zoomedTransform, "drag pan changes the transform");

  // A refresh never resets the person's pan and zoom, even when the data
  // changed under it (spec B2): close the blocked item's blocker on the
  // server, refresh, and the moved view stays where it was.
  await rpc(baseUrl, "meta/workgraph/close", {
    id: seeded.claimedId,
    expected_revision: seeded.claimedRevision,
  });
  const refreshed = page.waitForResponse((response) => {
    if (!response.url().endsWith("/console/rpc") || response.request().method() !== "POST") return false;
    try {
      return response.request().postDataJSON()?.method === "meta/workgraph/snapshot";
    } catch {
      return false;
    }
  }, { timeout: 10_000 });
  await page.getByTestId("workgraph-panel-refresh").click();
  await refreshed;
  await page.waitForFunction(
    (id) => document.querySelector(`[data-testid="workgraph-graph-node"][data-item-id="${id}"]`)?.getAttribute("data-status") === "completed",
    seeded.claimedId,
    { timeout: 10_000 },
  );
  assert.equal(await viewport.getAttribute("transform"), pannedTransform, "a refresh keeps the moved view");

  // Fit returns to a fitted view and resumes following the data.
  await page.click('[data-testid="workgraph-graph-fit"]');
  await page.waitForFunction(
    (previous) =>
      document
        .querySelector('[data-testid="workgraph-graph-viewport"]')
        ?.getAttribute("transform") !== previous,
    pannedTransform,
    { timeout: 5_000 },
  );

  // Click-select: the drawer names the selected item, its status and id.
  await page.click(`[data-testid="workgraph-graph-node"][data-item-id="${seeded.blockedTargetId}"]`);
  const detail = page.locator('[data-testid="workgraph-graph-detail"]');
  await detail.waitFor({ timeout: 5_000 });
  const detailText = (await detail.textContent()) ?? "";
  assert.ok(detailText.includes(seeded.blockedTargetId), `drawer names the item: ${detailText}`);
  assert.ok(/Open|Blocked/.test(detailText), `drawer carries the readable status: ${detailText}`);
  assert.equal(await detail.getByRole("heading").count(), 1, "the drawer has one heading");
  assert.equal(await detail.locator("[data-status]").count(), 1, "the drawer has one status");

  // The item's dependencies on their own: the item it waits on and itself,
  // and the way back to all work. A pane of this width cannot hold the
  // item's drawer beside the picture, so the drawer gives way to it.
  await page.click('[data-testid="workgraph-focus-item"]');
  const focusBar = page.locator('[data-testid="workgraph-focus"]');
  await focusBar.waitFor({ timeout: 5_000 });
  await detail.waitFor({ state: "detached", timeout: 5_000 });
  await nodeCount(2);
  assert.ok(((await focusBar.textContent()) ?? "").includes("1 before it"), "the focus says what comes before the item");
  // Both cards of the picture lie where a person can reach them: nothing
  // is drawn under a drawer.
  const focusCards = page.locator('[data-testid="workgraph-graph-node"]');
  for (let index = 0; index < 2; index += 1) {
    await focusCards.nth(index).click({ trial: true, timeout: 5_000 });
  }
  await page.click('[data-testid="workgraph-focus-exit"]');
  await focusBar.waitFor({ state: "detached", timeout: 5_000 });
  await nodeCount(6);

  const screenshotPath = path.join(screenshotDir, "workgraph-graph.png");
  await page.screenshot({ path: screenshotPath, fullPage: true });
  console.log(`workgraph e2e: screenshot ${screenshotPath}`);
}

// ── Work orders through the page ────────────────────────────────────────

// The Work orders panel against this same gateway. Nothing here is a
// fixture's answer: the capabilities, the order of an offer, the lists read
// after a reload and the refusals are the crate's own, and what the page
// sends is read from the browser's own request. The page's person is signed
// in (an offer is made as the caller) with the development token the seed
// claims with.

const ORDER_DOORS = [
  "meta/workgraph/orders/get",
  "meta/workgraph/orders/list",
  "meta/workgraph/orders/pending",
  "meta/workgraph/orders/offer",
  "meta/workgraph/orders/withdraw",
  "meta/workgraph/orders/accept",
  "meta/workgraph/orders/decline",
  "meta/workgraph/orders/close",
  "meta/workgraph/orders/sever",
];
const WORK_ORDERS_FEATURE = "work_orders.v1";
/** The order service's refusal: its own code is in `data.kind`. */
const ORDER_REFUSED = -32061;

/**
 * The console RPC calls a page makes, each with what the browser sent and
 * what the gateway answered. An answer is read as it arrives: the answer to
 * a document the page has since left can no longer be read, and is not
 * kept. `call(method, { since, matches })` is the first kept call of that
 * method that arrived at or after `since` (a time taken before the act that
 * causes it).
 */
function watchPageCalls(page) {
  const calls = [];
  const waiting = new Set();
  page.on("response", async (response) => {
    if (!response.url().endsWith("/console/rpc") || response.request().method() !== "POST") return;
    const at = Date.now();
    try {
      const sent = response.request().postDataJSON();
      const answer = await response.json();
      const made = { sent, answer, at };
      calls.push(made);
      for (const told of [...waiting]) told(made);
    } catch {
      // The page left the document before the answer was read.
    }
  });
  return function call(method, { since = 0, matches = () => true } = {}) {
    const wanted = (made) => made.sent?.method === method && made.at >= since && matches(made.sent.params ?? {});
    const kept = calls.find(wanted);
    if (kept) return Promise.resolve(kept);
    // Not arrived yet: the call is handed over as its answer is read.
    return new Promise((resolve, reject) => {
      const told = (made) => {
        if (!wanted(made)) return;
        clearTimeout(late);
        waiting.delete(told);
        resolve(made);
      };
      const late = setTimeout(() => {
        waiting.delete(told);
        reject(new Error(`the page made no ${method} call in time`));
      }, 15_000);
      waiting.add(told);
    });
  };
}

/**
 * The Console's own work order model, built from its source: a sentence the
 * page must show is read from where the product keeps it, not written a
 * second time here.
 */
function loadWorkOrderModel() {
  const built = require("esbuild").buildSync({
    entryPoints: [path.join(__dirname, "src", "lib", "work-orders.ts")],
    bundle: true,
    format: "cjs",
    platform: "node",
    write: false,
    logLevel: "silent",
  });
  const file = path.join(screenshotDir, "work-orders-model.cjs");
  fs.writeFileSync(file, built.outputFiles[0].text);
  return require(file);
}

/** A console RPC call of the harness itself whose answer may be a refusal. */
async function rpcAnswer(baseUrl, method, params, bearer) {
  rpcSeq += 1;
  const response = await fetch(`${baseUrl}/console/rpc`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${bearer}` },
    body: JSON.stringify({ jsonrpc: "2.0", id: `wg-e2e-${rpcSeq}`, method, params }),
  });
  assert.ok(response.ok, `${method}: http ${response.status}`);
  return response.json();
}

/** Opens the Work orders panel of a loaded console. */
async function showWorkOrders(page) {
  await page.waitForSelector('[data-testid="meerkat-console"]', { timeout: 30_000 });
  await page.click('[data-testid="nav:workorders"]');
  await page.waitForSelector('[data-testid="work-orders"]', { timeout: 15_000 });
}

/** The order rows of the "offered by me" list, by order id. */
async function offeredRows(page) {
  return page.locator('[data-testid="work-orders:offered"] [data-testid^="work-order:offerer:"]').evaluateAll(
    (rows) => rows.map((row) => ({
      id: row.getAttribute("data-testid").slice("work-order:offerer:".length),
      mark: row.getAttribute("data-mark"),
    })),
  );
}

async function runWorkOrderChecks(browser, baseUrl) {
  const person = seedPersonToken();
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    extraHTTPHeaders: { authorization: `Bearer ${person}` },
  });
  const page = await context.newPage();
  try {
    // The gateway's own capabilities answer, as this person gets it: the
    // nine order doors and the feature name. The panel is shown for them.
    const capabilities = await rpc(baseUrl, "meta/capabilities", {}, person);
    assert.ok(
      capabilities.feature_capabilities.includes(WORK_ORDERS_FEATURE),
      `the gateway names ${WORK_ORDERS_FEATURE}: ${JSON.stringify(capabilities.feature_capabilities)}`,
    );
    for (const door of ORDER_DOORS) {
      assert.ok(capabilities.methods.includes(door), `the gateway lists ${door}`);
    }
    const pageCalled = watchPageCalls(page);
    const offeredList = (params) => params.mine === "offerer";
    await page.goto(`${baseUrl}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
    await showWorkOrders(page);
    assert.deepEqual(await offeredRows(page), [], "no work was offered before the page offers some");

    // An offer made through the panel: the request is the one the browser
    // sent, and the order shown is the one in the gateway's answer.
    const title = "Review the release notes";
    await page.fill('[data-testid="work-order-offer-title"]', title);
    await page.selectOption('[data-testid="work-order-offer-acceptor"]', "builder");
    let since = Date.now();
    await page.click('[data-testid="work-order-offer-send"]');
    const offer = await pageCalled("meta/workgraph/orders/offer", { since });
    assert.equal(offer.sent.params.kind, "assign", `the page offers new work: ${JSON.stringify(offer.sent.params)}`);
    assert.deepEqual(offer.sent.params.acceptor, { kind: "member", member: "builder" });
    assert.deepEqual(offer.sent.params.subject, { proposed: { title } });
    assert.equal(typeof offer.sent.params.operation_key, "string", "the page's offer carries its key");
    assert.equal(offer.answer.result?.outcome, "committed", `the gateway took the offer: ${JSON.stringify(offer.answer)}`);
    const orderId = offer.answer.result.receipt.order_id;
    assert.ok(orderId, "the gateway's answer names the order");
    const row = `[data-testid="work-order:offerer:${orderId}"]`;
    await page.waitForSelector(`${row}[data-mark="offered"]`, { timeout: 15_000 });
    assert.ok(((await page.locator(row).textContent()) ?? "").includes(title), "the row shows the offered work's title");
    assert.deepEqual(await offeredRows(page), [{ id: orderId, mark: "offered" }], "the order shown is the gateway's");

    // After a reload the panel's own read returns that order from the gateway.
    since = Date.now();
    await page.reload({ waitUntil: "domcontentloaded", timeout: 30_000 });
    await showWorkOrders(page);
    const read = await pageCalled("meta/workgraph/orders/list", { since, matches: offeredList });
    const listed = read.answer.result.orders.map((order) => order.id);
    assert.deepEqual(listed, [orderId], `the gateway's list holds the order after a reload: ${JSON.stringify(listed)}`);
    assert.equal(read.answer.result.orders[0].state, "offered");
    await page.waitForSelector(`${row}[data-mark="offered"]`, { timeout: 15_000 });

    // A second page of the same person shows the same offer; it is used
    // below, once its list is out of date.
    const stale = await context.newPage();
    const staleCalled = watchPageCalls(stale);
    await stale.goto(`${baseUrl}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
    await showWorkOrders(stale);
    await stale.waitForSelector(`${row}[data-mark="offered"]`, { timeout: 15_000 });

    // A withdrawal through the panel reads as withdrawn after another reload.
    since = Date.now();
    await page.click(`[data-testid="work-order-action:offerer:${orderId}:withdraw"]`);
    const withdrawal = await pageCalled("meta/workgraph/orders/withdraw", { since });
    assert.equal(withdrawal.sent.params.order_id, orderId);
    assert.equal(withdrawal.sent.params.expected_version, read.answer.result.orders[0].version, "the page withdraws at the version it read");
    assert.equal(withdrawal.answer.result?.outcome, "committed", `the gateway took the withdrawal: ${JSON.stringify(withdrawal.answer)}`);
    assert.equal(withdrawal.answer.result.receipt.state, "withdrawn");
    // The page reads its lists again after the answer; the reload waits for that read.
    await page.waitForSelector(`${row}[data-mark="withdrawn"]`, { timeout: 15_000 });
    since = Date.now();
    await page.reload({ waitUntil: "domcontentloaded", timeout: 30_000 });
    await showWorkOrders(page);
    const withdrawnRead = await pageCalled("meta/workgraph/orders/list", { since, matches: offeredList });
    assert.deepEqual(
      withdrawnRead.answer.result.orders.map((order) => [order.id, order.state]),
      [[orderId, "withdrawn"]],
      "the gateway's list reads the order as withdrawn after a reload",
    );
    await page.waitForSelector(`${row}[data-mark="withdrawn"]`, { timeout: 15_000 });
    assert.equal(await page.locator(`[data-testid="work-order-action:offerer:${orderId}:withdraw"]`).count(), 0, "a withdrawn order offers no withdrawal");

    // A refusal the crate answers, shown as a refusal: the second page still
    // shows the offer and withdraws it at the version it read.
    since = Date.now();
    await stale.click(`[data-testid="work-order-action:offerer:${orderId}:withdraw"]`);
    const refused = await staleCalled("meta/workgraph/orders/withdraw", { since });
    assert.equal(refused.answer.error?.code, ORDER_REFUSED, `the gateway refuses the late withdrawal: ${JSON.stringify(refused.answer)}`);
    const refusalKind = refused.answer.error.data?.kind;
    assert.ok(["stale_order_version", "order_state_mismatch"].includes(refusalKind), `the refusal is the order service's own: ${refusalKind}`);
    const said = stale.locator(`[data-testid="work-order-said-text:offerer:${orderId}"]`);
    await said.waitFor({ timeout: 15_000 });
    const saidText = (await said.textContent()) ?? "";
    // The page says the Console's own sentence for this refusal of a
    // withdrawal: the one its model maps the gateway's answer to.
    const model = loadWorkOrderModel();
    const refusalSentence = model.workOrderRefusalWords(model.workOrderRefusalOf({ rpcError: refused.answer.error }), "withdraw");
    assert.ok(refusalSentence.length > 0, "the Console has a sentence for the refusal");
    assert.ok(
      typeof model.UNKNOWN_REFUSAL_WORDS === "string" && model.UNKNOWN_REFUSAL_WORDS.length > 0,
      "the Console's model names its sentence for a refusal it has no words for",
    );
    assert.notEqual(refusalSentence, model.UNKNOWN_REFUSAL_WORDS, `the refusal ${refusalKind} has a sentence of its own`);
    assert.equal(saidText, refusalSentence, "the page shows the Console's sentence for the gateway's refusal");
    // Not from the Console's own model: whatever the model maps this refusal
    // to, the page does not say that the refused withdrawal was done.
    assert.ok(!/^Withdrawn\b/.test(saidText), `the page does not say the refused withdrawal was done: ${saidText}`);
    assert.ok(!saidText.includes(refusalKind), `the refusal is said in words, not by its code: ${saidText}`);
    await stale.waitForSelector(`${row}[data-mark="withdrawn"]`, { timeout: 15_000 });

    // An offer to a name no member holds. The panel's form offers only the
    // team's members, so the harness sends this one itself, as the page's
    // person: the crate refuses it, writes nothing, and the page's own read
    // shows no order of it.
    const toNobody = await rpcAnswer(baseUrl, "meta/workgraph/orders/offer", {
      kind: "assign",
      acceptor: { kind: "member", member: "no-member-holds-this-name" },
      subject: { proposed: { title: "Work for nobody" } },
      operation_key: `wg-e2e-nobody-${crypto.randomUUID()}`,
    }, person);
    assert.equal(toNobody.error?.code, ORDER_REFUSED, `the gateway refuses an offer to a name no member holds: ${JSON.stringify(toNobody)}`);
    since = Date.now();
    await page.click('[data-testid="work-orders-reread"]');
    const afterRefusal = await pageCalled("meta/workgraph/orders/list", { since, matches: offeredList });
    assert.deepEqual(
      afterRefusal.answer.result.orders.map((order) => order.id),
      [orderId],
      "the refused offer left no order in the gateway's list",
    );
    assert.deepEqual(await offeredRows(page), [{ id: orderId, mark: "withdrawn" }], "the page shows no order of the refused offer");

    const screenshotPath = path.join(screenshotDir, "work-orders.png");
    await page.screenshot({ path: screenshotPath, fullPage: true });
    console.log(`workgraph e2e: work orders ${orderId} offered, read back, withdrawn; late withdrawal refused (${refusalKind}), shown as "${saidText}"; offer to nobody refused (${toNobody.error.code} ${toNobody.error.data?.kind ?? ""})`);
    console.log(`workgraph e2e: screenshot ${screenshotPath}`);
  } catch (error) {
    await page.screenshot({ path: path.join(screenshotDir, "work-orders-failure.png"), fullPage: true }).catch(() => {});
    console.error(`workgraph e2e: work orders failure screenshot ${path.join(screenshotDir, "work-orders-failure.png")}`);
    throw error;
  } finally {
    await context.close().catch(() => {});
  }
}

// ── Main ─────────────────────────────────────────────────────────────────

async function main() {
  const backendSpec = exampleBackendSpec(repoRoot, "workgraph_console_reference");
  const backend = spawn(
    backendSpec.command,
    backendSpec.args,
    {
      cwd: repoRoot,
      env: {
        ...process.env,
        // Guards the known rustc incremental-build ICE (same as the CI
        // flow-editor job).
        CARGO_INCREMENTAL: "0",
        META_WORKGRAPH_E2E_ADDR: LOOPBACK_ANY_PORT,
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  backend.stderr.on("data", (chunk) => process.stderr.write(chunk));
  backend.stdout.on("data", (chunk) => process.stdout.write(chunk));

  let browser = null;
  let page = null;
  let baseUrl;
  try {
    ({ baseUrl } = await awaitFixtureReady(backend, {
      label: "workgraph e2e fixture",
      timeoutMs: backendSpec.prebuilt ? 60_000 : 240_000,
    }));
    await waitForHttpOk(`${baseUrl}/healthz`);
    await waitForHttpOk(`${baseUrl}/console`);
    const seeded = await seedWorkGraph(baseUrl);

    browser = await launchBrowser();
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    page = await context.newPage();
    await runBrowserChecks(page, baseUrl, seeded);
    await runWorkOrderChecks(browser, baseUrl);
    console.log("workgraph e2e: PASS");
  } catch (error) {
    if (page) {
      const failurePath = path.join(screenshotDir, "workgraph-failure.png");
      await page.screenshot({ path: failurePath, fullPage: true }).catch(() => {});
      console.error(`workgraph e2e: failure screenshot ${failurePath}`);
    }
    throw error;
  } finally {
    if (browser) await browser.close().catch(() => {});
    await stopBackend(backend);
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
