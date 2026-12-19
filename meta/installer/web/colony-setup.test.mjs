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

test("a stopped team with no original reads offers setup and pauses deployment while adding one", async t => {
  const window = browser(t);
  window.sessionStorage.setItem("forge.colony.session", "y".repeat(43));
  window.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  window.HTMLDialogElement.prototype.close = function () { this.open = false; };
  const { BrowserColonySetup } = await loadTestModule("colony-setup.jsx", { loader: { ".css": "empty" } });
  const { createRoot } = await import("react-dom/client");
  const member = "writer:main";
  const team = JSON.stringify({ roster: [{ identity: member }], requirements: { project: "trails", needs: [], may_request: [] } });
  const file = { portable_team: team, portable_team_sha256: "a".repeat(64) };
  const calls = [];
  globalThis.fetch = async (url, options) => {
    calls.push(options.method ?? "GET");
    return Response.json({ version: 1, status: "review", review_id: "stopped", team, sha256: file.portable_team_sha256,
      services: { authorized: true, ready: true, required: [], optional: [], saved_sources: [], servers: [],
        extend_members: [member], addition: null } });
  };
  const root = createRoot(document.querySelector("main"));
  const previous = globalThis.IS_REACT_ACT_ENVIRONMENT;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  try {
    await act(async () => root.render(React.createElement(BrowserColonySetup, { guideId: "example", version: 1,
      plan: { project: { name: "Trails", slug: "trails" } }, review: { file, ownsSelection: () => true } })));
    const button = label => [...document.querySelectorAll("button")].find(node => node.textContent === label);
    assert.equal(button("Deploy").disabled, false);
    await act(async () => button("Add a read").click());
    assert.ok(button("Deploy").disabled);
    await act(async () => button("Cancel new read").click());
    assert.equal(button("Deploy").disabled, false);
    assert.deepEqual(calls, ["GET"]);
  } finally {
    await act(async () => root.unmount());
    globalThis.IS_REACT_ACT_ENVIRONMENT = previous;
  }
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
