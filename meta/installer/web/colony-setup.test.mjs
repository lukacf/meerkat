import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { checkColonyStatus, openColonyConsole } from "./colony-setup.mjs";
import { startColonySession, colonyFetch } from "./colony-session.mjs";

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
