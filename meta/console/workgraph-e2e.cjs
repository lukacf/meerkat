#!/usr/bin/env node

// WorkGraph graph-view browser e2e: boots the real console bundle in
// chromium against crates/meerkat-meta/examples/workgraph_console_reference
// (library-mode runtime, builder-wired ephemeral WorkGraph service,
// unenforced console), seeds a deterministic eight-item fixture through the
// real `POST /console/rpc` wire contract (goal/create root + 7 children,
// 7 parent edges + 1 blocks edge; one child claimed, one blocked, and one
// each completed, cancelled and failed), then asserts the panel's
// default (open work shown; the completed, the cancelled and the failed
// item hidden and counted, in the Outline and the Graph; a status chip
// narrows both), that all three are listed and drawn once finished items
// are shown, and
// the graph view (console v2 spec B2): the goal's frame holds its
// items (containment, not parent lines), the one blocks edge is drawn with
// its word, per-status classes, the glance figures, the critical path and
// its toggle, a wheel that scrolls and zooms with Ctrl, drag-pan, Fit, a
// refresh that keeps the person's pan and zoom, click-select into the
// drawer, and the focus on one item's dependencies with its way back.
//
// Then, against the same gateway, the Work orders panel as a signed-in
// person uses it: the panel is shown because the gateway's capabilities
// name the order doors and the feature; its list is empty, and says so,
// before an order is made; the panel has no offer form, so an offer is
// made as an agent's client makes it (the gateway's own method, sent by
// the harness as a signed-in person) and the order the page then shows is
// the gateway's; a reload reads it back; a withdrawal through the order's
// detail reads as withdrawn after another reload; a late withdrawal from a
// second page is refused by the gateway and shown as a refusal; an offer
// to a name no member holds, sent by the harness, is refused and leaves no
// order in what the page reads; an order a second person offered to a
// member is listed to the page's person, an operator of this open console,
// as an order it is no party of, with both parties named; an offer that
// person made to the page's person is accepted in its detail, and is then
// named by the item its acceptance created, which the panel reads by its id
// (the page never shows WorkGraph), with the item's description as the
// work; and one more is taken, given evidence and closed in its detail with
// a result, and is still named by its item once the item is finished.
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
function seedPersonToken(subject = "operator@fixture.test") {
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const signed = `${encode({ alg: "HS256", typ: "JWT", kid: "kid-current" })}.${encode({
    sub: subject,
    email: subject,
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

  // Two more items under the goal that ended otherwise: one cancelled, one
  // failed. With the completed child they are the ledger's three finished
  // items, one of each finished status. (Links first, as above.)
  const retired = await rpc(baseUrl, "meta/workgraph/create", { title: "Retired upload path" });
  const broken = await rpc(baseUrl, "meta/workgraph/create", { title: "Nightly import run" });
  for (const item of [retired.item, broken.item]) {
    await rpc(baseUrl, "meta/workgraph/link", { kind: "parent", from_id: item.id, to_id: rootId });
  }
  const cancelled = await rpc(baseUrl, "meta/workgraph/close", {
    id: retired.item.id,
    expected_revision: retired.item.revision,
    status: "cancelled",
  });
  assert.equal(cancelled.item.status, "cancelled");
  const failed = await rpc(baseUrl, "meta/workgraph/close", {
    id: broken.item.id,
    expected_revision: broken.item.revision,
    status: "failed",
  });
  assert.equal(failed.item.status, "failed");

  // Wire-level sanity before touching the browser: 8 items, 8 edges. The
  // default snapshot drops terminal rows, so opt in like the panel does.
  const snapshot = await rpc(baseUrl, "meta/workgraph/snapshot", {
    include_terminal: true,
  });
  assert.equal(snapshot.items.length, 8, "seeded item count");
  assert.equal(snapshot.edges.length, 8, "seeded edge count (7 parent + 1 blocks)");
  assert.equal(snapshot.attention.length, 1, "goal binding present");
  console.log(`workgraph e2e: seeded root ${rootId} + ${children.length + 2} children`);
  return {
    rootId,
    childIds: [...children.map((child) => child.id), retired.item.id, broken.item.id],
    claimedId: children[0].id,
    claimedRevision: claimed.item.revision,
    completedId: children[1].id,
    blockedTargetId: children[3].id,
    // The finished items, by how each ended.
    finished: { completed: children[1].id, cancelled: retired.item.id, failed: broken.item.id },
  };
}

// ── Browser assertions ───────────────────────────────────────────────────

async function runBrowserChecks(page, baseUrl, seeded) {
  await gotoConsole(page, `${baseUrl}/console`);
  await page.click('[data-testid="nav:workgraph"]');
  await page.waitForSelector('[data-testid="workgraph-panel"]', { timeout: 15_000 });

  // The operational snapshot opens the queue even on a wide display.
  const queue = page.getByTestId("workgraph-queue");
  await queue.waitFor({ timeout: 15_000 });
  assert.equal(await queue.getByTestId("workgraph-queue:current").getAttribute("aria-pressed"), "true");
  assert.equal(await queue.locator('[data-testid^="workgraph-queue-item:"]').count(), 5);
  assert.match(await queue.getByTestId("workgraph-queue:history").textContent(), /History\s*3/);
  assert.match(await queue.getByTestId("workgraph-queue:active").textContent(), /Executing\s*0/);
  assert.match(await queue.getByTestId(`workgraph-queue-item:${seeded.claimedId}`).textContent(), /Execution · Unknown/);
  assert.equal(await queue.getByRole("button", { name: "Group actions" }).count(), 0, "anonymous view has no group writes");
  await queue.getByTestId("workgraph-queue:waiting").click();
  assert.match(await queue.getByTestId(`workgraph-queue-item:${seeded.blockedTargetId}`).textContent(), /Needs Graph layout module/);
  await page.screenshot({ path: path.join(screenshotDir, "workgraph-queue.png"), fullPage: true });

  await page.click('[data-testid="workgraph-view-toggle:graph"]');
  await page.waitForSelector('[data-testid="workgraph-graph"]', { timeout: 15_000 });
  // Snapshot hydration is async; wait for the fixture to draw. The panel
  // opens on open work: the goal's header is a node, and the three finished
  // items (of the goal's children, the completed, the cancelled and the
  // failed one) are hidden, so 5 nodes.
  const nodeCount = (count) => page.waitForFunction(
    (wanted) => document.querySelectorAll('[data-testid="workgraph-graph-node"]').length === wanted,
    count,
    { timeout: 15_000 },
  );
  const finished = Object.entries(seeded.finished);
  const graphNode = (id) => page.locator(`[data-testid="workgraph-graph-node"][data-item-id="${id}"]`);
  const outlineRow = (id) => page.locator(`[data-testid="workgraph-panel-item:${id}"]`);
  await nodeCount(5);
  for (const [status, id] of finished) {
    assert.equal(
      await page.locator(`[data-testid="workgraph-graph-node"][data-status="${status}"]`).count(),
      0,
      `no ${status} item is drawn until finished items are asked for`,
    );
    assert.equal(await graphNode(id).count(), 0, `the ${status} item has no card until finished items are asked for`);
  }
  // The finished items are counted by a read of their own: wait for it.
  const hiddenLine = "5 open items · 3 finished items hidden (1 failed)";
  await page.waitForFunction(
    (wanted) => (document.querySelector('[data-testid="workgraph-scope"]')?.textContent ?? "").trim() === wanted,
    hiddenLine,
    { timeout: 10_000 },
  ).catch(() => {});
  assert.equal(
    ((await page.locator('[data-testid="workgraph-scope"]').textContent()) ?? "").trim(),
    hiddenLine,
    "the panel says how much it shows and how much it hides",
  );
  // The same default in the Outline: no finished item has a row.
  await page.click('[data-testid="workgraph-view-toggle:tree"]');
  await page.waitForSelector(`[data-testid="workgraph-panel-item:${seeded.rootId}"]`, { timeout: 5_000 });
  assert.equal(await page.locator('[data-testid^="workgraph-panel-item:"]').count(), 5, "the outline lists the open work");
  for (const [status, id] of finished) {
    assert.equal(await outlineRow(id).count(), 0, `the outline hides the ${status} item too`);
  }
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
  // Asked for, the finished items are drawn with the others, each with its
  // own status.
  await page.click('[data-testid="workgraph-show-finished"]');
  await nodeCount(8);
  for (const [status, id] of finished) {
    assert.equal(await graphNode(id).getAttribute("data-status"), status, `the ${status} item is drawn once finished items are shown`);
  }
  // The Outline lists them too, under their goal.
  await page.click('[data-testid="workgraph-view-toggle:tree"]');
  await page.waitForFunction(
    () => document.querySelectorAll('[data-testid^="workgraph-panel-item:"]').length === 8,
    null,
    { timeout: 5_000 },
  );
  for (const [status, id] of finished) {
    assert.equal(await outlineRow(id).getAttribute("data-status"), status, `the outline lists the ${status} item once finished items are shown`);
  }
  // Back in the Graph, the rest of the walk keeps the finished items in view.
  await page.click('[data-testid="workgraph-view-toggle:graph"]');
  await nodeCount(8);

  assert.equal(await page.locator('[data-testid="workgraph-graph-node"]').count(), 8);
  for (const status of ["in_progress", "completed", "blocked", "cancelled", "failed"]) {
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
  // seven children sit inside it; only the blocks edge is drawn.
  assert.equal(
    await page.locator(`[data-testid="workgraph-graph-frame:${seeded.rootId}"]`).count(),
    1,
    "the goal draws its frame",
  );
  assert.equal(
    await page.locator(`[data-testid="workgraph-graph-node"][data-goal-id="${seeded.rootId}"]`).count(),
    7,
    "the seven children carry their goal",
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
  assert.ok(/of\s*8/.test(done.text), `of eight items: ${done.text}`);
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
  await nodeCount(8);

  const screenshotPath = path.join(screenshotDir, "workgraph-graph.png");
  await page.screenshot({ path: screenshotPath, fullPage: true });
  console.log(`workgraph e2e: screenshot ${screenshotPath}`);
}

// ── Work orders through the page ────────────────────────────────────────

// The Work orders panel against this same gateway. Nothing here is a
// fixture's answer: the capabilities, the order of an offer, the lists read
// after a reload and the refusals are the crate's own, and what the page
// sends is read from the browser's own request. The page's person is signed
// in with the development token the seed claims with; the offers are the
// harness's own requests as a signed-in person, because the Console offers
// no work.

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
/** The feature the gateway names to an operator of the host: `orders/list`
 * then takes `all: true`, and lists every order of the team. */
const WORK_ORDERS_ALL_FEATURE = "work_orders.all.v1";
/** The order service's refusal: its own code is in `data.kind`. */
const ORDER_REFUSED = -32061;

/**
 * The console RPC calls a page makes, each with what the browser sent and
 * what the gateway answered. An answer is read as it arrives: the answer to
 * a document the page has since left can no longer be read, and is not
 * kept. `call(method, { since, matches })` is the first kept call of that
 * method that arrived at or after `since` (a time taken before the act that
 * causes it). `call.sent(method)` is the params of every kept call of that
 * method so far.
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
  function call(method, { since = 0, matches = () => true } = {}) {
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
  }
  call.sent = (method) => calls.filter((made) => made.sent?.method === method).map((made) => made.sent.params ?? {});
  return call;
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

/** Opens the Work orders panel of a loaded console, and waits until its list is read. */
async function showWorkOrders(page) {
  await page.waitForSelector('[data-testid="meerkat-console"]', { timeout: 30_000 });
  await page.click('[data-testid="nav:workorders"]');
  await workOrdersRead(page);
}

/** The panel has read its lists, and no read is under way. */
async function workOrdersRead(page) {
  await page.waitForSelector('[data-testid="work-orders"][aria-busy="false"]', { timeout: 15_000 });
  await page.waitForSelector('[data-testid="work-orders-loading"]', { state: "detached", timeout: 15_000 });
}

/** The rows of the list, in the order shown: each by where the caller
 * stands to it (its side, or "operator" for an order it is no party of),
 * its order id and its mark. */
async function orderRows(page) {
  return page.locator('[data-testid="work-orders-rows"] [data-testid^="work-order:"]').evaluateAll(
    (rows) => rows.map((row) => {
      const [, viewer, ...id] = row.getAttribute("data-testid").split(":");
      return { viewer, id: id.join(":"), mark: row.getAttribute("data-mark") };
    }),
  );
}

/** Opens the detail of one order of the list, beside the list. */
async function openOrder(page, viewer, orderId) {
  const detail = `[data-testid="work-order-detail:${orderId}"]`;
  if ((await page.locator(detail).count()) === 0) await page.click(`[data-testid="work-order:${viewer}:${orderId}"]`);
  await page.waitForSelector(detail, { timeout: 15_000 });
  return page.locator(detail);
}

/** What a member of the detail's "Who" section says. */
async function detailValue(detail, testId) {
  return ((await detail.locator(`[data-testid="${testId}"] dd`).textContent()) ?? "").trim();
}

async function runWorkOrderChecks(browser, baseUrl) {
  const person = seedPersonToken();
  // A second person, who never opens a page: its offers are the harness's
  // own requests, so that the page's person reads orders it did not make.
  const COLLEAGUE = "colleague@fixture.test";
  const colleague = seedPersonToken(COLLEAGUE);
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    extraHTTPHeaders: { authorization: `Bearer ${person}` },
  });
  const page = await context.newPage();
  try {
    // The gateway's own capabilities answer, as this person gets it: the
    // order doors and the feature name. The panel is shown for them. This
    // console enforces no access control, so every signed-in caller is an
    // operator of the host, and the gateway names the list of every order
    // to it.
    const capabilities = await rpc(baseUrl, "meta/capabilities", {}, person);
    for (const feature of [WORK_ORDERS_FEATURE, WORK_ORDERS_ALL_FEATURE]) {
      assert.ok(
        capabilities.feature_capabilities.includes(feature),
        `the gateway names ${feature}: ${JSON.stringify(capabilities.feature_capabilities)}`,
      );
    }
    for (const door of ORDER_DOORS) {
      assert.ok(capabilities.methods.includes(door), `the gateway lists ${door}`);
    }
    const pageCalled = watchPageCalls(page);
    const offeredList = (params) => params.mine === "offerer";
    const everyOrder = (params) => params.all === true;
    let since = Date.now();
    await page.goto(`${baseUrl}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
    await showWorkOrders(page);

    // No order was made yet: the page asked the gateway for every order of
    // the team, was answered none, and says so in the list's place.
    const first = await pageCalled("meta/workgraph/orders/list", { since, matches: everyOrder });
    assert.equal(first.sent.params.all, true, `the page asks for every order in so many words: ${JSON.stringify(first.sent.params)}`);
    assert.ok(!("mine" in first.sent.params) && !("role" in first.sent.params), "the read of every order names no side");
    assert.deepEqual(first.answer.result?.orders, [], `the gateway lists no order yet: ${JSON.stringify(first.answer)}`);
    await page.waitForSelector('[data-testid="work-orders-empty"]', { timeout: 15_000 });
    assert.deepEqual(await orderRows(page), [], "no order is listed before one is made");
    // The Console offers no work: the panel has no offer form, though the
    // gateway lists the method.
    assert.equal(await page.locator('[data-testid^="work-order-offer"], [data-testid="work-orders-panel"] form').count(), 0, "the panel has no offer form");
    assert.equal(await page.locator('[data-testid="work-orders-panel"] h2, [data-testid="work-orders-panel"] h3').count(), 1, "the panel has one heading");
    const emptyShot = path.join(screenshotDir, "work-orders-empty.png");
    await page.screenshot({ path: emptyShot, fullPage: true });
    console.log(`workgraph e2e: screenshot ${emptyShot}`);

    // An offer is made as an agent's client makes it, by the gateway's own
    // method, here as the page's person; the order the page shows after its
    // next read is the one in the gateway's answer.
    const title = "Review the release notes";
    const offer = await rpcAnswer(baseUrl, "meta/workgraph/orders/offer", {
      kind: "assign",
      acceptor: { kind: "member", member: "builder" },
      subject: { proposed: { title } },
      operation_key: `wg-e2e-offer-${crypto.randomUUID()}`,
    }, person);
    assert.equal(offer.result?.outcome, "committed", `the gateway took the offer: ${JSON.stringify(offer)}`);
    const orderId = offer.result.receipt.order_id;
    assert.ok(orderId, "the gateway's answer names the order");
    const row = `[data-testid="work-order:offerer:${orderId}"]`;
    await page.click('[data-testid="work-orders-reread"]');
    await page.waitForSelector(`${row}[data-mark="offered"]`, { timeout: 15_000 });
    assert.ok(((await page.locator(row).textContent()) ?? "").includes(title), "the row shows the offered work's title");
    assert.deepEqual(await orderRows(page), [{ viewer: "offerer", id: orderId, mark: "offered" }], "the order shown is the gateway's, once, as the caller's own");

    // After a reload the panel's own read returns that order from the gateway.
    since = Date.now();
    await page.reload({ waitUntil: "domcontentloaded", timeout: 30_000 });
    await showWorkOrders(page);
    const read = await pageCalled("meta/workgraph/orders/list", { since, matches: offeredList });
    const listed = read.answer.result.orders.map((order) => order.id);
    assert.deepEqual(listed, [orderId], `the gateway's list holds the order after a reload: ${JSON.stringify(listed)}`);
    assert.equal(read.answer.result.orders[0].state, "offered");
    await page.waitForSelector(`${row}[data-mark="offered"]`, { timeout: 15_000 });

    // A second page of the same person shows the same offer, with its
    // detail open; it is used below, once its list is out of date.
    const stale = await context.newPage();
    const staleCalled = watchPageCalls(stale);
    await stale.goto(`${baseUrl}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
    await showWorkOrders(stale);
    await stale.waitForSelector(`${row}[data-mark="offered"]`, { timeout: 15_000 });
    await openOrder(stale, "offerer", orderId);

    // The order's detail: who offered it and to whom, by name; what the
    // caller may do to its own offer.
    const detail = await openOrder(page, "offerer", orderId);
    assert.equal(await detailValue(detail, "work-order-detail-offerer"), "operator@fixture.test", "the offerer is named as it signs in");
    const builderName = await detailValue(detail, "work-order-detail-acceptor");
    assert.ok(builderName.length > 0 && !builderName.includes("mob/"), `the member it was offered to is named, never by its key: ${builderName}`);
    assert.deepEqual(
      await detail.locator('[data-testid^="work-order-action:"]').allTextContents(),
      ["Withdraw"],
      "an offer the caller made can be taken back, and nothing else",
    );

    // A withdrawal through the detail reads as withdrawn after another reload.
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
    const withdrawn = await openOrder(page, "offerer", orderId);
    assert.equal(await withdrawn.locator('[data-testid^="work-order-action:"]').count(), 0, "a withdrawn order offers no withdrawal");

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
    await stale.close();

    // An offer to a name no member holds, sent by the harness as the page's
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
    await workOrdersRead(page);
    assert.deepEqual(await orderRows(page), [{ viewer: "offerer", id: orderId, mark: "withdrawn" }], "the page shows no order of the refused offer");

    // Two orders the page's person did not make, both offered by the second
    // person: one to a member (an order the page's person is no party of),
    // one to the page's person itself.
    const between = await rpcAnswer(baseUrl, "meta/workgraph/orders/offer", {
      kind: "assign",
      acceptor: { kind: "member", member: "builder" },
      subject: { proposed: { title: "Count the vault", description: "Before the audit." } },
      operation_key: `wg-e2e-between-${crypto.randomUUID()}`,
    }, colleague);
    assert.equal(between.result?.outcome, "committed", `the gateway took the second person's offer to a member: ${JSON.stringify(between)}`);
    const betweenId = between.result.receipt.order_id;
    const asked = await rpcAnswer(baseUrl, "meta/workgraph/orders/offer", {
      kind: "assign",
      acceptor: { kind: "local", key: { kind: "principal", id: "operator@fixture.test" } },
      subject: { proposed: { title: "Sign off the release", description: "Read the notes, then sign." } },
      terms: { note: "Today, if you can." },
      operation_key: `wg-e2e-asked-${crypto.randomUUID()}`,
    }, colleague);
    assert.equal(asked.result?.outcome, "committed", `the gateway took the second person's offer to the page's person: ${JSON.stringify(asked)}`);
    const askedId = asked.result.receipt.order_id;

    // The page's next read lists both beside its own order: the offer that
    // waits for its answer first; the order between the two others as one
    // it is no party of, with both parties named.
    since = Date.now();
    await page.click('[data-testid="work-orders-reread"]');
    const every = await pageCalled("meta/workgraph/orders/list", { since, matches: everyOrder });
    assert.deepEqual(
      every.answer.result.orders.map((order) => order.id).sort(),
      [orderId, betweenId, askedId].sort(),
      "the gateway lists every order of the team to an operator",
    );
    await page.waitForSelector(`[data-testid="work-order:operator:${betweenId}"]`, { timeout: 15_000 });
    await workOrdersRead(page);
    const rows = await orderRows(page);
    assert.deepEqual(rows[0], { viewer: "acceptor", id: askedId, mark: "offered" }, `the offer that waits for the caller leads: ${JSON.stringify(rows)}`);
    assert.deepEqual(
      rows.map((listedRow) => `${listedRow.viewer}:${listedRow.id}`).sort(),
      [`acceptor:${askedId}`, `operator:${betweenId}`, `offerer:${orderId}`].sort(),
      "each order is listed once, by where the caller stands to it",
    );
    const betweenParties = ((await page.locator(`[data-testid="work-order:operator:${betweenId}"] [data-testid="work-order-parties"]`).textContent()) ?? "").trim();
    assert.equal(betweenParties, `Offered by ${COLLEAGUE} to ${builderName}`, "the row of an order between two others names who offered it and who it went to");
    assert.equal(
      ((await page.locator(`[data-testid="work-order:acceptor:${askedId}"] [data-testid="work-order-needs-answer"]`).textContent()) ?? "").trim(),
      "Needs your answer",
      "an offer that waits for the caller says so in its row",
    );
    const listShot = path.join(screenshotDir, "work-orders-list.png");
    await page.screenshot({ path: listShot, fullPage: true });
    console.log(`workgraph e2e: screenshot ${listShot}`);

    // The detail of the order between the two others: an operator reads it,
    // and answers no offer.
    const betweenDetail = await openOrder(page, "operator", betweenId);
    assert.equal(await detailValue(betweenDetail, "work-order-detail-offerer"), COLLEAGUE);
    assert.equal(await detailValue(betweenDetail, "work-order-detail-acceptor"), builderName);
    assert.ok(((await betweenDetail.textContent()) ?? "").includes("Before the audit."), "the detail shows the work that was asked for");
    assert.equal(await betweenDetail.locator('[data-testid^="work-order-action:"]').count(), 0, "an operator answers no offer between two others");

    // The offer to the page's person, accepted in its detail: the request is
    // the browser's own, and the row reads as accepted afterwards.
    const askedDetail = await openOrder(page, "acceptor", askedId);
    assert.deepEqual(await askedDetail.locator('[data-testid^="work-order-action:"]').allTextContents(), ["Accept", "Decline"]);
    since = Date.now();
    await page.click(`[data-testid="work-order-action:acceptor:${askedId}:accept"]`);
    const acceptance = await pageCalled("meta/workgraph/orders/accept", { since });
    assert.equal(acceptance.sent.params.order_id, askedId);
    assert.equal(typeof acceptance.sent.params.operation_key, "string", "the page's acceptance carries its key");
    assert.equal(acceptance.answer.result?.outcome, "committed", `the gateway took the acceptance: ${JSON.stringify(acceptance.answer)}`);
    await page.waitForSelector(`[data-testid="work-order:acceptor:${askedId}"][data-mark="accepted"]`, { timeout: 15_000 });
    await workOrdersRead(page);
    assert.equal(
      ((await page.locator(`[data-testid="work-order:acceptor:${askedId}"] [data-testid="work-order-parties"]`).textContent()) ?? "").trim(),
      `Offered by ${COLLEAGUE}, taken by you`,
      "the row says who offered the order and that the caller took it",
    );
    const acceptedSaid = ((await page.locator(`[data-testid="work-order-said-text:acceptor:${askedId}"]`).textContent()) ?? "").trim();
    assert.ok(/^Accepted\b/.test(acceptedSaid), `the detail says what came of the acceptance: ${acceptedSaid}`);
    assert.ok(
      (await page.locator(`[data-testid="work-order-detail:${askedId}"] [data-testid="work-order-step"]`).count()) >= 2,
      "the detail shows the order's history: its offer and its acceptance",
    );

    // What a row and a detail say of work that is under way. From its
    // acceptance on an order is about the item the acceptance created, and
    // its read carries neither that item's title nor its description. This
    // page never showed WorkGraph, so the app holds no item: the panel reads
    // the item of the order by its id, names the order by its title, and
    // shows its description as the work.
    const itemOf = async (id) => {
      const read = await rpcAnswer(baseUrl, "meta/workgraph/orders/get", { order_id: id }, person);
      const itemId = read.result?.subject?.item?.item_id;
      assert.ok(itemId, `an accepted order is about an item: ${JSON.stringify(read.result?.subject ?? read)}`);
      return itemId;
    };
    const titleShown = (viewer, id, text) =>
      page.waitForSelector(`[data-testid="work-order:${viewer}:${id}"] .work-orders__title:text-is("${text}")`, { timeout: 15_000 });
    const itemReads = (itemId) => pageCalled.sent("meta/workgraph/get").filter((params) => params.id === itemId).length;
    const askedItem = await itemOf(askedId);
    await titleShown("acceptor", askedId, "Sign off the release");
    const askedWork = page.locator(`[data-testid="work-order-detail:${askedId}"] [data-testid="work-order-detail-work"]`);
    await askedWork.waitFor({ timeout: 15_000 });
    assert.ok(((await askedWork.textContent()) ?? "").includes("Read the notes, then sign."), "the detail of an accepted order says what the work is, from its item");
    assert.equal(itemReads(askedItem), 1, "the item of the accepted order was read once, by its id");
    const acceptedShot = path.join(screenshotDir, "work-orders-accepted.png");
    await page.screenshot({ path: acceptedShot, fullPage: true });
    console.log(`workgraph e2e: screenshot ${acceptedShot}`);

    // An order that is closed. The second person offers one more piece of
    // work; the page's person takes it and records evidence on its item
    // (the harness's own requests as that person), and closes it in its
    // detail, naming the evidence and a result.
    const done = await rpcAnswer(baseUrl, "meta/workgraph/orders/offer", {
      kind: "assign",
      acceptor: { kind: "local", key: { kind: "principal", id: "operator@fixture.test" } },
      subject: { proposed: { title: "Write the changelog", description: "One entry for every change a user sees." } },
      operation_key: `wg-e2e-done-${crypto.randomUUID()}`,
    }, colleague);
    assert.equal(done.result?.outcome, "committed", `the gateway took the offer that will be closed: ${JSON.stringify(done)}`);
    const doneId = done.result.receipt.order_id;
    const doneOffered = await rpcAnswer(baseUrl, "meta/workgraph/orders/get", { order_id: doneId }, person);
    const taken = await rpcAnswer(baseUrl, "meta/workgraph/orders/accept", {
      order_id: doneId,
      expected_version: doneOffered.result?.version,
      operation_key: `wg-e2e-done-accept-${crypto.randomUUID()}`,
    }, person);
    assert.equal(taken.result?.outcome, "committed", `the gateway took the acceptance of the order that will be closed: ${JSON.stringify(taken)}`);
    const doneItem = await itemOf(doneId);
    const heldItem = await rpcAnswer(baseUrl, "meta/workgraph/get", { id: doneItem }, person);
    const EVIDENCE = "wg-e2e-changelog-reviewed";
    const recorded = await rpcAnswer(baseUrl, "meta/workgraph/evidence/add", {
      id: doneItem,
      expected_revision: heldItem.result?.item?.revision,
      evidence: { kind: "note", id: EVIDENCE, summary: "Reviewed against the merged changes." },
    }, person);
    assert.ok(recorded.result, `the gateway recorded the evidence on the item: ${JSON.stringify(recorded)}`);

    await page.click('[data-testid="work-orders-reread"]');
    await page.waitForSelector(`[data-testid="work-order:acceptor:${doneId}"][data-mark="accepted"]`, { timeout: 15_000 });
    await workOrdersRead(page);
    await openOrder(page, "acceptor", doneId);
    await page.click(`[data-testid="work-order-action:acceptor:${doneId}:close"]`);
    await page.fill(`[data-testid="work-order-close-evidence:acceptor:${doneId}"]`, EVIDENCE);
    const RESULT = "Written: nine entries, each with what to do on upgrade.";
    await page.fill(`[data-testid="work-order-close-result:acceptor:${doneId}"]`, RESULT);
    since = Date.now();
    await page.click(`[data-testid="work-order-close-send:acceptor:${doneId}"]`);
    const closing = await pageCalled("meta/workgraph/orders/close", { since });
    assert.equal(closing.sent.params.order_id, doneId);
    assert.equal(closing.answer.result?.outcome, "committed", `the gateway took the close: ${JSON.stringify(closing.answer)}`);
    await page.waitForSelector(`[data-testid="work-order:acceptor:${doneId}"][data-mark="closed"]`, { timeout: 15_000 });
    await workOrdersRead(page);
    // The item is finished now. The order is still named by its title, and
    // its detail shows the holder's result and what the work was.
    await titleShown("acceptor", doneId, "Write the changelog");
    const doneDetail = await openOrder(page, "acceptor", doneId);
    assert.ok(((await doneDetail.locator('[data-testid="work-order-detail-result"]').textContent()) ?? "").includes(RESULT), "the detail of a closed order shows the holder's result");
    assert.ok(
      ((await doneDetail.locator('[data-testid="work-order-detail-work"]').textContent()) ?? "").includes("One entry for every change a user sees."),
      "the detail of a closed order says what the work was, from its item",
    );
    assert.equal(await doneDetail.locator('[data-testid^="work-order-action:"]').count(), 0, "a closed order offers no action");
    assert.equal(itemReads(doneItem), 1, "the item of the closed order was read once, by its id");
    // No item was read as part of a set: this page never showed WorkGraph.
    assert.deepEqual(pageCalled.sent("meta/workgraph/snapshot"), [], "the page read no work graph");

    const screenshotPath = path.join(screenshotDir, "work-orders.png");
    await page.screenshot({ path: screenshotPath, fullPage: true });
    console.log(`workgraph e2e: work orders ${orderId} offered, read back, withdrawn; late withdrawal refused (${refusalKind}), shown as "${saidText}"; offer to nobody refused (${toNobody.error.code} ${toNobody.error.data?.kind ?? ""}); ${betweenId} between two others listed to an operator as "${betweenParties}"; ${askedId} accepted in its detail and named by its item ${askedItem}; ${doneId} closed in its detail with a result, named by its finished item ${doneItem}; the page read ${pageCalled.sent("meta/workgraph/get").length} items by id for ${(await orderRows(page)).length} listed orders`);
    console.log(`workgraph e2e: screenshot ${screenshotPath}`);
  } catch (error) {
    await page.screenshot({ path: path.join(screenshotDir, "work-orders-failure.png"), fullPage: true }).catch(() => {});
    console.error(`workgraph e2e: work orders failure screenshot ${path.join(screenshotDir, "work-orders-failure.png")}`);
    throw error;
  } finally {
    await context.close().catch(() => {});
  }
}

// Signed-in group actions run on fresh, unrelated work. Confirm the exact
// observed revisions, the receipt, and both sides of the replacement link.
async function runDispositionChecks(browser, baseUrl) {
  const person = seedPersonToken();
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 }, extraHTTPHeaders: { authorization: `Bearer ${person}` },
  });
  const page = await context.newPage();
  try {
    const source = (await rpc(baseUrl, "meta/workgraph/create", { title: "Earlier draft" }, person)).item;
    const kept = (await rpc(baseUrl, "meta/workgraph/create", { title: "Current draft" }, person)).item;
    const later = (await rpc(baseUrl, "meta/workgraph/create", { title: "Review later", labels: ["release"] }, person)).item;
    const called = watchPageCalls(page);
    await gotoConsole(page, `${baseUrl}/console`);
    await page.getByTestId("nav:workgraph").click();
    await page.getByRole("button", { name: "Group actions" }).click();
    await page.getByLabel("Action", { exact: true }).selectOption("supersede");
    await page.getByLabel("Select Earlier draft").check();
    await page.getByLabel("Select Current draft").check();
    await page.getByLabel("Retain", { exact: true }).selectOption(kept.id);
    await page.getByLabel("Reason", { exact: true }).fill("Replaced by the reviewed draft");
    await page.getByRole("button", { name: "Review group" }).click();
    assert.equal(called.sent("meta/workgraph/dispose").length, 0, "review alone writes nothing");
    await page.screenshot({ path: path.join(screenshotDir, "workgraph-group-review.png"), fullPage: true });
    await page.getByRole("button", { name: "Apply reviewed group" }).click();
    const { sent, answer } = await called("meta/workgraph/dispose");
    assert.deepEqual(sent.params.items, [{ id: source.id, expected_revision: source.revision }]);
    assert.deepEqual(sent.params.retained, { id: kept.id, expected_revision: kept.revision });
    assert.equal(answer.result?.key, sent.params.key, "the gateway returned this group's receipt");
    await page.getByText(/Group confirmed by receipt/).waitFor();
    const snapshot = await rpc(baseUrl, "meta/workgraph/snapshot", { include_terminal: true }, person);
    assert.equal(snapshot.items.find(item => item.id === source.id)?.status, "cancelled");
    assert.equal(snapshot.items.find(item => item.id === kept.id)?.status, "open");
    assert(snapshot.edges.some(e => e.kind === "supersedes" && e.from_id === kept.id && e.to_id === source.id));
    assert.equal(called.sent("meta/workgraph/dispose").length, 1, "exactly one approved group");
    await page.getByRole("button", { name: "Close and refresh" }).click();
    await page.getByTestId("workgraph-queue:history").click();
    const old = page.getByTestId(`workgraph-queue-item:${source.id}`);
    await old.locator(":scope > summary").click();
    const history = old.getByTestId("workgraph-group-history");
    await history.locator("summary").click();
    const details = await history.innerText();
    assert(details.includes("Replaced by the reviewed draft"));
    assert(details.includes(kept.id) && details.includes(source.id) && details.includes(sent.params.key));
    await page.screenshot({ path: path.join(screenshotDir, "workgraph-group-history.png"), fullPage: true });

    await page.getByTestId("workgraph-queue:current").click();
    const planned = page.getByTestId(`workgraph-queue-item:${later.id}`);
    await planned.locator(":scope > summary").click();
    await planned.getByRole("button", { name: "Add wait note" }).click();
    await planned.getByLabel("Wait reason").fill("Waiting on a review");
    await planned.getByLabel("Resume when").fill("Feedback has arrived");
    await planned.getByLabel(/Defer until/).fill("2099-01-02T09:15");
    await planned.getByRole("button", { name: "Save note and defer" }).click();
    const update = await called("meta/workgraph/update");
    assert.equal(update.sent.params.id, later.id);
    assert.equal(update.sent.params.expected_revision, later.revision);
    assert.equal(update.answer.result?.item?.wait_note?.resume_when, "Feedback has arrived");
    await planned.locator(":scope > summary").getByText(/Feedback has arrived/).waitFor();
    const deferred = (await rpc(baseUrl, "meta/workgraph/get", { id: later.id }, person)).item;
    assert.equal(deferred.status, "open");
    assert.deepEqual(deferred.labels, ["release"]);
    assert.equal(Date.parse(deferred.snoozed_until), Date.parse(update.sent.params.snoozed_until));
    assert.deepEqual(deferred.wait_note, update.sent.params.wait_note.value);
    assert.equal(called.sent("meta/workgraph/block").length, 0, "a timed deferral never issues a manual block");
    await page.screenshot({ path: path.join(screenshotDir, "workgraph-wait-note.png"), fullPage: true });
  } catch (error) {
    await page.screenshot({ path: path.join(screenshotDir, "workgraph-group-failure.png"), fullPage: true }).catch(() => {});
    throw error;
  } finally {
    await context.close();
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
    await runDispositionChecks(browser, baseUrl);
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
