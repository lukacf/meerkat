import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import React, { act } from "react";
import { checkColonyStatus, openColonyConsole } from "./colony-setup.mjs";
import { startColonySession, colonyFetch } from "./colony-session.mjs";
import { loadTestModule } from "./test-support/bundle.mjs";

const { JSDOM } = createRequire(new URL("../../console/package.json", import.meta.url))("jsdom");

function browser(t, fragment = "") {
  const { window } = new JSDOM("<main></main>", { url: "http://127.0.0.1:4000/?guide=example" + fragment });
  const fetch = globalThis.fetch;
  Object.assign(globalThis, { window, document: window.document });
  t.after(() => {
    window.close();
    delete globalThis.window;
    delete globalThis.document;
    globalThis.fetch = fetch;
  });
  return window;
}

test("launcher fragment is removed before exchange, tab refresh retains the session and a refusal clears it", async t => {
  const ticket = "x".repeat(43), session = "y".repeat(43);
  const window = browser(t, "#forge-colony=" + ticket);
  const calls = [];
  globalThis.fetch = async (url, options) => {
    assert.equal(window.location.hash, "");
    assert.equal(window.location.search, "?guide=example");
    assert.equal(options.mode, "same-origin");
    assert.equal(options.credentials, "omit");
    assert.equal(options.redirect, "error");
    assert.equal(options.headers["X-Forge-Colony"], calls.length ? session : ticket);
    calls.push([url, options.method ?? "GET"]);
    if (url === "/api/colony/session") {
      assert.equal(options.body, undefined);
      return Response.json({ session });
    }
    return calls.length < 4 ? Response.json({ deployments: [] }) : new Response(null, { status: 403 });
  };
  startColonySession();
  await colonyFetch("example");
  assert.equal(window.localStorage.length, 0);
  assert.deepEqual(Object.values(window.sessionStorage), [session]);
  const refreshed = await import("./colony-session.mjs?refresh");
  refreshed.startColonySession();
  await refreshed.colonyFetch("example");
  for (let i = 0; i < 2; i++)
    await assert.rejects(refreshed.colonyFetch("example"), /Reopen Forge/);
  assert.equal(window.sessionStorage.length, 0);
  assert.deepEqual(calls, [["/api/colony/session", "POST"],
    ...Array(3).fill(["/api/guide/example/colony", "GET"])]);
});

test("the startup review must cover the compiled team and every requested read", () => {
  const read = { member: "lead:main", operation: "issues.read", resource: "work", purpose: "review" };
  const file = { portable_team_sha256: "d".repeat(64), portable_team: JSON.stringify({ requirements: { needs: [read], may_request: [] } }) };
  const status = { version: 8, sha256: file.portable_team_sha256, status: "review", review_id: "id",
    services: { required: [read] }, team: file.portable_team };
  assert.equal(checkColonyStatus(status, 8, file), status);
  for (const change of [{ version: 9 }, { sha256: "b".repeat(64) }, { status: "ok" },
    { status: "running", instance: "" }, { team: file.portable_team + " " }, { services: {} },
    { services: { required: [] } }, { services: { required: [{ ...read, member: "writer:main" }] } }])
    assert.throws(() => checkColonyStatus({ ...status, ...change }, 8, file));
  const optional = { ...read, effect: "read", review: "operator" };
  const team = JSON.stringify({ requirements: { needs: [], may_request: [optional] } });
  const optionalFile = { ...file, portable_team: team };
  assert.throws(() => checkColonyStatus({ ...status, team }, 8, optionalFile));
  const result = { ...status, team, services: { required: [], optional: [read] } };
  assert.equal(checkColonyStatus(result, 8, optionalFile), result);
});

test("the host can offer roster members and return the exact requested read before it is applied", () => {
  const member = "writer:main";
  const read = { member, operation: "documents.read", resource: "learn-docs", purpose: "fact-check" };
  const team = JSON.stringify({ roster: [{ identity: member }], requirements: { needs: [], may_request: [] } });
  const file = { portable_team_sha256: "b".repeat(64), portable_team: team };
  const status = { version: 1, status: "review", review_id: "stopped", sha256: file.portable_team_sha256, team };
  const check = (patch, command) => checkColonyStatus({ ...status,
    services: { authorized: true, required: [], optional: [], extend_members: [member], ...patch } }, 1, file, command);
  const command = { action: "extend_read", ...read };
  assert.ok(check({}));
  assert.ok(check({ addition: { extension: read } }, command));
  for (const patch of [{ extend_members: ["other:main"] }, { extend_members: [member, member] }, { authorized: false },
    { required: [read] }, { optional: [read] }]) assert.throws(() => check(patch));
  assert.throws(() => check({}, command));
  assert.throws(() => check({ addition: { extension: { ...read, resource: "other" } } }, command));
});

async function withSetup(t, props, fetch, check) {
  const window = browser(t);
  window.sessionStorage.setItem("forge.colony.session", "y".repeat(43));
  window.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  window.HTMLDialogElement.prototype.close = function () { this.open = false; };
  const { BrowserColonySetup } = await loadTestModule("colony-setup.jsx", { loader: { ".css": "empty" } });
  const { createRoot } = await import("react-dom/client");
  globalThis.fetch = fetch;
  const root = createRoot(document.querySelector("main"));
  const previous = globalThis.IS_REACT_ACT_ENVIRONMENT;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  try {
    await act(async () => root.render(React.createElement(BrowserColonySetup, { guideId: "example", ...props })));
    const button = label => [...document.querySelectorAll("button")].find(node => node.textContent === label);
    await check(button, label => act(async () => button(label).click()));
  } finally {
    await act(async () => root.unmount());
    globalThis.IS_REACT_ACT_ENVIRONMENT = previous;
  }
}

for (const outcome of ["saved", "unchanged", "refused", "changed review", "planner unavailable"]) {
  test(`service approval recovery checks the selected team without replay (${outcome})`, async t => {
    const read = { member: "writer:main", operation: "map.read", resource: "trail-map", purpose: "update" };
    const team = JSON.stringify({ roster: [{ identity: read.member }], requirements: { project: "trails", needs: [read], may_request: [] } });
    const file = { portable_team: team, portable_team_sha256: "a".repeat(64) };
    const selection = { version: 1, sha256: file.portable_team_sha256 };
    const review = { ...selection, status: "review", review_id: "first", team,
      services: { authorized: false, ready: false, required: [{ ...read, tool: "map" }], servers: [] } };
    const destination_sha256 = "b".repeat(64);
    const approved = { ...review, services: { ...review.services, authorized: true, ready: true, destination_sha256 } };
    const calls = [];
    await withSetup(t, { version: 1, plan: { project: { name: "Trails", slug: "trails" } },
      review: { file, ownsSelection: () => true } }, async (url, options) => {
      const body = options.body && JSON.parse(options.body);
      calls.push(body?.command?.action ?? body?.action ?? "GET");
      if (!body) {
        assert.equal(url, "/api/guide/example/colony?" + new URLSearchParams(selection));
        if (calls.length === 1) return Response.json(review);
        if (outcome === "saved" || outcome === "planner unavailable") return Response.json(approved);
        if (outcome === "changed review") return Response.json({ ...review, review_id: "new" });
        if (calls.length === 4) return Response.json({ ...approved, version: 2 });
        return Response.json(review);
      }
      if (body.command.action === "prepare") return Response.json({ ...review, result: {
        review_id: "preview", destination_sha256, review: { project: "trails", snapshots: [
          { ...read, tool: "map", operator_reviewed: false, data: { text: "Path closed" } },
        ] },
      } });
      if (outcome === "refused") return Response.json({ detail: "Review these choices again." }, { status: 409 });
      if (outcome === "changed review") return Response.json({ ...approved, review_id: "new" });
      if (outcome === "planner unavailable") return Response.json({ detail: "Planner reply lost." }, { status: 502 });
      throw new Error("Connection lost");
    }, async (button, click) => {
      const field = selector => document.querySelector(".colony-services " + selector);
      const edit = async (selector, value) => act(async () => {
        const input = field(selector);
        Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value").set.call(input, value);
        input.dispatchEvent(new window.Event(selector === "select" ? "change" : "input", { bubbles: true }));
      });
      await edit("select", "text");
      await edit("textarea", "Path closed");
      await click("Review service access");
      await edit("input", "trails");
      await click("Approve service setup");
      assert.deepEqual(calls, ["GET", "prepare", "authorize"]);
      assert.ok(!button("Approve service setup"));
      assert.ok(button("Deploy").disabled);
      if (outcome === "refused") {
        assert.match(document.body.textContent, /Review these choices again/);
        assert.equal(field("textarea").matches(":disabled"), false);
        assert.ok(!button("Check setup status"));
        return;
      }
      assert.ok(button("Review service access").matches(":disabled"));
      await click("Check setup status");
      if (outcome === "unchanged") {
        assert.match(document.body.textContent, /could not verify this setup/);
        assert.ok(button("Deploy").disabled && field("textarea").matches(":disabled"));
        await click("Check setup status");
        assert.equal(field("textarea").value, "Path closed");
        assert.equal(field("textarea").matches(":disabled"), false);
      }
      if (outcome === "changed review") assert.ok(!field("textarea"));
      assert.ok(!button("Check setup status"));
      assert.equal(button("Deploy").disabled, outcome !== "saved" && outcome !== "planner unavailable");
      assert.deepEqual(calls, ["GET", "prepare", "authorize", "GET", ...(outcome === "unchanged" ? ["GET"] : [])]);
      if (outcome === "unchanged") {
        await click("Review service access");
        assert.ok(button("Approve service setup").disabled, "A fresh approval needs a fresh confirmation");
      }
    });
  });
}

test("a stopped team with no original reads offers setup and pauses deployment while adding one", async t => {
  const member = "writer:main";
  const team = JSON.stringify({ roster: [{ identity: member }], requirements: { project: "trails", needs: [], may_request: [] } });
  const file = { portable_team: team, portable_team_sha256: "a".repeat(64) };
  const calls = [];
  await withSetup(t, { version: 1, plan: { project: { name: "Trails", slug: "trails" } },
    review: { file, ownsSelection: () => true } }, async (url, options) => {
    calls.push(options.method ?? "GET");
    return Response.json({ version: 1, status: "review", review_id: "stopped", team, sha256: file.portable_team_sha256,
      services: { authorized: true, ready: true, required: [], optional: [], saved_sources: [], servers: [],
        extend_members: [member], addition: null } });
  }, async (button, click) => {
    assert.equal(button("Deploy").disabled, false);
    await click("Add a read");
    assert.ok(button("Deploy").disabled);
    await click("Cancel new read");
    assert.equal(button("Deploy").disabled, false);
    assert.deepEqual(calls, ["GET"]);
  });
});

for (const [name, readyAt, expected, checkMs = 80] of [
  ["fast", 120, [250]],
  ["warm", 800, [250, 1500]],
  ["cold", 3900, [250, 1500, 3080, 4660]],
  ["slow status", 1700, [250], 2000],
]) {
  test(`a ${name} launch gets one early status check and keeps the ordinary poll schedule`, async t => {
    const team = JSON.stringify({ roster: [], requirements: { project: "trails", needs: [], may_request: [] } });
    const file = { portable_team: team, portable_team_sha256: "a".repeat(64) };
    const selection = { version: 1, sha256: file.portable_team_sha256 };
    const calls = [], polls = [];
    let now = 0;
    await withSetup(t, { version: 1, plan: { project: { name: "Trails", slug: "trails" } },
      review: { file, ownsSelection: () => true } }, async (_, options) => {
      const body = options.body && JSON.parse(options.body);
      if (body) {
        calls.push(body.action);
        if (body.action === "deploy") return Response.json({ ...selection, status: "starting" });
        return Response.json({ reads: [], schedules: [], workflows: {} });
      }
      if (!calls.length) return Response.json({ ...selection, status: "review", review_id: "first", team,
        services: { ready: true, required: [] } });
      polls.push(now);
      // Each check takes time to verify and run the native helper.
      await new Promise(resolve => setTimeout(resolve, checkMs));
      return Response.json(now >= readyAt ? { ...selection, status: "running", instance: "host" }
        : { ...selection, status: "starting" });
    }, async (button, click) => {
      t.mock.timers.enable({ apis: ["setTimeout"] });
      t.mock.method(performance, "now", () => now);
      const tick = async ms => act(async () => { now += ms; t.mock.timers.tick(ms); });
      await click("Deploy");
      for (const due of expected) {
        await tick(due - now - 1);
        assert.ok(!button("Open in Meta Console"));
        await tick(1);
        assert.equal(polls.at(-1), due);
        assert.ok(!button("Open in Meta Console"));
        await tick(checkMs);
      }
      assert.ok(button("Open in Meta Console"));
      await tick(6000);
      assert.deepEqual(polls, expected);
      assert.deepEqual(calls, ["deploy", "control"]);
    });
  });
}

test("a pending colony status check blocks retries and stopping keeps its normal cadence", async t => {
  const selection = { version: 1, sha256: "a".repeat(64) };
  const review = { title: "Trails", file: { portable_team_sha256: selection.sha256 }, currentVersion: 1, ownsSelection: () => true };
  let reads = 0, release;
  t.mock.timers.enable({ apis: ["setTimeout"] });
  await withSetup(t, { version: 1, review }, async (_, options) => {
    assert.ok(!options.body);
    reads++;
    if (reads === 2) await new Promise(resolve => { release = resolve; });
    return Response.json({ ...selection, status: reads === 1 ? "starting" : "stopping" });
  }, async () => {
    await act(async () => t.mock.timers.tick(1499));
    assert.equal(reads, 1, "reopening a previous deployment keeps ordinary polling");
    await act(async () => t.mock.timers.tick(1));
    assert.equal(reads, 2);
    await act(async () => t.mock.timers.tick(6000));
    assert.equal(reads, 2);
    await act(async () => release());
    await act(async () => t.mock.timers.tick(1499));
    assert.equal(reads, 2);
    await act(async () => t.mock.timers.tick(1));
    assert.equal(reads, 3);
  });
  t.mock.timers.tick(6000);
  assert.equal(reads, 3, "unmount cancels the scheduled read");
});

for (const [currentVersion, historical] of [[7, true], [2, false]]) {
  test(`stop review ${historical ? "warns before stopping a historical deployment" : "keeps restart available for the current deployment"}`, async t => {
    const selection = { version: 2, sha256: "a".repeat(64) };
    const review = { title: "Trails", file: { portable_team_sha256: selection.sha256 }, currentVersion, ownsSelection: () => true };
    const calls = [];
    await withSetup(t, { version: selection.version, review, onOpenLatest() {} }, async (url, options) => {
      if (url === "/api/guide/example") return Response.json({ id: "example", version: currentVersion });
      if (!options.body) return Response.json({ ...selection, status: "running", instance: "host-2" });
      const body = JSON.parse(options.body);
      calls.push(body);
      if (body.action === "stop") return Response.json({ ...selection, status: "stopped" });
      return Response.json({ reads: [], schedules: [], workflows: {}, workflow_activity: { pending: 0, running: 1 } });
    }, async (button, click) => {
      await click("Stop colony");
      const question = document.querySelector('[aria-label="Review colony stop"]');
      assert.equal(document.activeElement === question, true);
      assert.match(question.textContent, /1 running/);
      if (historical) {
        assert.match(question.querySelector('[role="alert"]').textContent, /cannot restart revision 2.*revision 7.*separate state/);
      } else {
        assert.doesNotMatch(question.textContent, /cannot restart|could not check/);
        assert.match(question.textContent, /after this check/);
      }
      await click("Keep running");
      assert.ok(button("Stop colony") && !button("Confirm stop"));
      await click("Stop colony");
      assert.deepEqual(calls, [{ ...selection, action: "control", instance: "host-2", command: { action: "controls" } }]);
      await click("Confirm stop");
      assert.equal(calls.length, 2);
      assert.deepEqual(calls[1], { ...selection, action: "stop", instance: "host-2" });
      assert.ok(button("Open latest setup"));
      assert.equal(!!button("Review restart"), !historical);
      if (historical) assert.match(document.body.textContent, /cannot restart revision 2/);
    });
  });
}

for (const fromGuide of [false, true]) {
  test(`a Guide edit in another tab is visible before stopping from ${fromGuide ? "the Guide" : "My deployments"}`, async t => {
    const selection = { version: 2, sha256: "b".repeat(64) };
    const review = { title: "Trails", file: { portable_team_sha256: selection.sha256 }, currentVersion: 2, ownsSelection: () => true };
    const calls = [];
    let edit;
    const source = fromGuide ? { plan: { project: { name: "Trails" } } } : { onOpenLatest() {} };
    await withSetup(t, { version: 2, review, ...source }, async (url, options) => {
      if (url === "/api/guide/example") {
        calls.push(options.cache);
        return new Promise(resolve => { edit = () => resolve(Response.json({ id: "example", version: 3 })); });
      }
      if (!options.body) return Response.json({ ...selection, status: "running", instance: "host-2" });
      const body = JSON.parse(options.body);
      calls.push(body.command?.action ?? body.action);
      if (body.action === "stop") return Response.json({ ...selection, status: "stopped" });
      return Response.json({ reads: [], schedules: [], workflows: {} });
    }, async (button, click) => {
      await click("Stop colony");
      assert.ok(button("Confirm stop").disabled);
      await click("Confirm stop");
      assert.deepEqual(calls, ["controls", "no-store"]);
      await act(async () => edit());
      assert.match(document.activeElement.textContent, /cannot restart revision 2.*revision 3.*separate state/);
      assert.equal(button("Confirm stop").disabled, false);
      await click("Confirm stop");
      assert.deepEqual(calls, ["controls", "no-store", "stop"]);
      assert.ok(!button("Review restart") && !button("Review team and services"));
      assert.equal(!!button("Open latest setup"), !fromGuide);
      assert.match(document.body.textContent, /cannot restart revision 2/);
    });
  });
}

test("cancelled checks cannot change a later review and unverified revisions still allow an explicit stop", async t => {
  const selection = { version: 2, sha256: "c".repeat(64) };
  const review = { title: "Trails", file: { portable_team_sha256: selection.sha256 }, currentVersion: 2, ownsSelection: () => true };
  const calls = [];
  let late;
  await withSetup(t, { version: 2, review }, async (url, options) => {
    if (url === "/api/guide/example") {
      if (late) return Response.json({ id: "other", version: 5 });
      return new Promise(resolve => { late = () => resolve(Response.json({ id: "example", version: 4 })); });
    }
    if (!options.body) return Response.json({ ...selection, status: "running", instance: "host-2" });
    const body = JSON.parse(options.body);
    calls.push(body.command?.action ?? body.action);
    if (body.action === "stop") return Response.json({ ...selection, status: "stopped" });
    return Response.json({ reads: [], schedules: [], workflows: {} });
  }, async (button, click) => {
    await click("Stop colony");
    await click("Keep running");
    await click("Stop colony");
    await act(async () => late());
    assert.match(document.activeElement.textContent, /could not check the saved revision/);
    assert.doesNotMatch(document.activeElement.textContent, /revision [45]/);
    assert.deepEqual(calls, ["controls"]);
    await click("Confirm stop");
    assert.deepEqual(calls, ["controls", "stop"]);
  });
});

test("committed local reads require ordered distinct updates, optional saved sources and the original declarations", () => {
  const member = "lead:main";
  const declared = { member, operation: "map.read", resource: "trails", purpose: "update", effect: "read" };
  const team = JSON.stringify({ roster: [{ identity: member }], requirements: { needs: [], may_request: [declared] } });
  const file = { portable_team_sha256: "b".repeat(64), portable_team: team };
  const first = { member, operation: "documents.read", resource: "learn-docs", purpose: "fact-check", sha256: "d".repeat(64) };
  const second = { ...first, resource: "maps", sha256: "e".repeat(64) };
  const local_reads = [first, second];
  const saved_sources = local_reads.map(({ sha256, ...read }) =>
    ({ ...read, tool: read.resource, kind: "excerpt", operator_reviewed: true }));
  const services = { required: [], authorized: true, saved_sources, local_reads, optional: [declared, ...saved_sources],
    additions_sha256: [first.sha256, "a".repeat(64), second.sha256] };
  const check = patch => checkColonyStatus({ version: 1, status: "review", review_id: "stopped",
    sha256: file.portable_team_sha256, team, services: { ...services, ...patch } }, 1, file);
  assert.ok(check({}));
  for (const patch of [{ local_reads: [] }, { optional: saved_sources }, { optional: [declared] }, { required: [first] },
    { local_reads: [second, first] }, { additions_sha256: [second.sha256] }, { additions_sha256: [first.sha256, first.sha256] },
    { local_reads: [{ ...first, extra: true }, second] },
    { saved_sources: [] }, { saved_sources: [{ ...saved_sources[0], operator_reviewed: false }, saved_sources[1]] },
    { saved_sources: [{ ...saved_sources[0], purpose: "other" }, saved_sources[1]] }]) assert.throws(() => check(patch));
  for (const bad of [{ ...first, member: "other:main" }, { ...first, sha256: second.sha256 },
    { ...first, operation: declared.operation, resource: declared.resource }]) {
    assert.throws(() => check({ local_reads: [bad, second], optional: [declared, bad, second],
      saved_sources: [{ ...saved_sources[0], ...bad }, saved_sources[1]] }));
  }
});

test("Console receives one transient POST field at the host's local admission endpoint", t => {
  const window = browser(t);
  const submitted = [];
  window.HTMLFormElement.prototype.submit = function() {
    assert.ok(this.isConnected);
    submitted.push([this.action, this.method, [...new window.FormData(this)]]);
  };
  const ticket = "console-admission", action = "http://127.0.0.1:4315/admit";
  for (const bad of ["/admit", "https://example.com/admit", action + "?a=b", action + "#tag",
    "http://127.0.0.1:4000/admit", "http://user@127.0.0.1:4315/admit", "http://127.0.0.1:4315/console"])
    assert.throws(() => openColonyConsole({ action: bad, ticket }));
  openColonyConsole({ action, ticket });
  assert.deepEqual(submitted, [[action, "post", [["ticket", ticket]]]]);
  assert.ok(!document.querySelector("form"));
  assert.equal(window.sessionStorage.length + window.localStorage.length, 0);
});

test("Quit waits for every pending write, including a slow response body and a failed raw request", async t => {
  const { changesPending, request, trackedFetch, watchChanges } = await import("./state.mjs");
  const fetch = globalThis.fetch;
  const changes = [], release = watchChanges(() => changes.push(changesPending()));
  t.after(() => { release(); globalThis.fetch = fetch; });
  let finish, fail;
  globalThis.fetch = async url => url === "/trial"
    ? new Promise((resolve, reject) => { fail = reject; })
    : { ok: true, json: () => new Promise(resolve => { finish = resolve; }) };
  const slow = request("/save", { method: "POST", body: {} });
  const raw = trackedFetch("/trial", { method: "POST" });
  assert.equal(changesPending(), true);
  fail(new Error("not confirmed"));
  await assert.rejects(raw, /not confirmed/);
  assert.equal(changesPending(), true);
  finish({});
  await slow;
  assert.equal(changesPending(), false);
  assert.deepEqual(changes, [true, true, true, false]);
});

test("restart checks new live reads against the roster and saved tool without changing declared or pinned scopes", () => {
  const member = "reader:main";
  const declared = { member, operation: "docs.read", resource: "release", purpose: "dates", effect: "read" };
  const team = JSON.stringify({ roster: [{ identity: member }], requirements: { needs: [], may_request: [declared] } });
  const file = { portable_team_sha256: "b".repeat(64), portable_team: team };
  const pinned = { member, operation: "docs.read", resource: "local", purpose: "dates", sha256: "a".repeat(64) };
  const live = { member, operation: "docs.read", resource: "announcements", purpose: "updates", tool: "slack_2" };
  const source = { ...live, operator_reviewed: true, kind: "account", origin: "https://mcp.slack.com" };
  const saved = { ...pinned, operator_reviewed: true, kind: "excerpt", tool: "local_data" };
  const services = { authorized: true, required: [], optional: [declared, pinned], local_reads: [pinned],
    live_reads: [live], additions_sha256: [pinned.sha256], saved_sources: [saved, source] };
  const check = patch => checkColonyStatus({ version: 1, status: "review", review_id: "stopped",
    sha256: file.portable_team_sha256, team, services: { ...services, ...patch } }, 1, file);
  assert.ok(check({}));
  assert.ok(check({ local_reads: [], additions_sha256: [], optional: [declared], saved_sources: [source] }));
  for (const patch of [{ live_reads: null }, { live_reads: [null] }, { live_reads: [live, live] },
    { authorized: false }, { optional: [declared, pinned, live] }, { saved_sources: [saved] },
    { live_reads: [{ ...live, extra: true }] }, { live_reads: [{ ...live, tool: "other" }] },
    { saved_sources: [saved, { ...source, purpose: "changed" }] },
    { saved_sources: [saved, { ...source, operator_reviewed: false }] }]) assert.throws(() => check(patch));
  for (const change of [{ member: "other:main" }, { resource: declared.resource }, { resource: pinned.resource }])
    assert.throws(() => check({ live_reads: [{ ...live, ...change }], saved_sources: [saved, { ...source, ...change }] }));
});


test("a running studio is scoped to the current instance and its link is cleared by colony stop review", async t => {
  const selection = { version: 2, sha256: "f".repeat(64) };
  const review = { title: "Arcade", file: { portable_team_sha256: selection.sha256 }, currentVersion: 2, ownsSelection: () => true };
  const studio = { active: true, id: "70b8a1e5-ff74-43a7-b5a7-d04bcf88de65" };
  const player = "http://127.0.0.1:4032/#370a9d5b-904c-44b0-ab66-e5b82150621f";
  const calls = [];
  await withSetup(t, { version: 2, review }, async (url, options) => {
    if (url === "/api/guide/example") return Response.json({ id: "example", version: 2 });
    if (!options.body) return Response.json({ ...selection, status: "running", instance: "host-2" });
    const body = JSON.parse(options.body);
    calls.push(body);
    if (body.command.action === "controls") return Response.json({ studio, reads: [], schedules: [], workflows: {} });
    return Response.json({ ...studio, url: player, games: [], releases: 0, deliveries: [], experiments: [],
      policy: { listen: "127.0.0.1:0", max_releases: 2, sample_per_arm: 40, min_lift_bps: 1000,
        binding: "a".repeat(64), expires_unix: 1900000000 } });
  }, async (button, click) => {
    await click("Show player link and metrics");
    const link = () => document.querySelector('[aria-label="Game studio"] a');
    assert.equal(link().href, player);
    assert.deepEqual(calls[1], { ...selection, action: "control", instance: "host-2", command: { action: "studio_status" } });
    await click("Stop colony");
    assert.ok(!link());
    assert.match(document.querySelector('[aria-label="Review colony stop"]').textContent, /ends studio approval/);
    await click("Keep running");
    assert.equal(calls.length, 2);
    assert.ok(button("Show player link and metrics") && !link());
    assert.ok(!JSON.stringify(window.sessionStorage).includes(player));
  });
});

test("only a confirmed quit ends the page's connection to the local host", async t => {
  const window = browser(t, "#forge-colony=" + "x".repeat(43));
  for (const [name, response] of [
    ["refused", new Response(null, { status: 403 })],
    ["unconfirmed", Response.json({ quitting: false })],
    ["confirmed", Response.json({ quitting: true })],
  ]) {
    const page = await import(`./colony-session.mjs?quit-${name}`);
    window.sessionStorage.setItem("forge.colony.session", "y".repeat(43));
    globalThis.fetch = async () => response;
    assert.equal(page.hostShutdown.aborted, false);
    if (name === "confirmed") await page.quitForge();
    else await assert.rejects(page.quitForge());
    assert.equal(page.hostShutdown.aborted, name === "confirmed");
  }
});
