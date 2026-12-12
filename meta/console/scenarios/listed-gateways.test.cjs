"use strict";

// The harness parts of the listed-gateways browser scenario, without a
// browser: the door a scripted gateway stands behind answers a listed origin
// as contract v0.6.0 #/listed_gateways says a gateway does, and the scenario
// is one that runs from its own file.

const assert = require("node:assert/strict");
const { test } = require("node:test");
const { scenarios, serveListedGateway, tokenFor } = require("./listed-gateways.cjs");

const LISTED = "http://home.gw.localhost:8000";
const OTHER = "http://other.gw.localhost:8001";

/** A stand-in for the scripted gateway: answers JSON, or an event stream that says nothing yet. */
function fakeGateway() {
  const asked = [];
  return {
    asked,
    async fetch(route, init) {
      asked.push({ route, method: init.method, authorization: init.headers.authorization ?? null });
      if (route.startsWith("/console/timeline/stream")) {
        const quiet = new ReadableStream({ start() { /* no event yet */ } });
        return new Response(quiet, { status: 200, headers: { "content-type": "text/event-stream" } });
      }
      return new Response(JSON.stringify({ route }), { status: 200, headers: { "content-type": "application/json", vary: "Accept" } });
    },
  };
}

async function withDoor(options, body) {
  const gateway = fakeGateway();
  const door = await serveListedGateway(gateway, options);
  try { await body(door, gateway); } finally { await door.close(); }
}

const signedIn = { authorization: `Bearer ${tokenFor("ada@example.test")}` };

test("the scenario is one mock-backend console scenario, run from its own file: the default list does not hold it", () => {
  assert.deepEqual(scenarios.map(({ id, family, backend }) => ({ id, family, backend })),
    [{ id: "listed-gateways-one-page", family: "console", backend: "mock" }]);
  assert.equal(typeof scenarios[0].run, "function");
  const listed = require("../browser-e2e.cjs").scenarios.map((scenario) => scenario.id);
  assert(!listed.includes("listed-gateways-one-page"), "the default list does not hold the scenario");
});

test("the door answers a listed origin's preflight with the six headers beside the route's Allow, and runs nothing", async () => {
  await withDoor({ listed: () => [LISTED], accessOn: false }, async (door, gateway) => {
    const answered = await fetch(`${door.baseUrl}/console/rpc`, { method: "OPTIONS", headers: { origin: LISTED, "access-control-request-method": "POST" } });
    assert.equal(answered.status, 204);
    assert.deepEqual(Object.fromEntries(["access-control-allow-origin", "access-control-allow-credentials", "access-control-allow-methods",
      "access-control-allow-headers", "access-control-max-age", "vary", "allow"].map((name) => [name, answered.headers.get(name)])), {
      "access-control-allow-origin": LISTED,
      "access-control-allow-credentials": "true",
      "access-control-allow-methods": "GET, POST",
      "access-control-allow-headers": "content-type, last-event-id",
      "access-control-max-age": "600",
      vary: "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
      allow: "GET,HEAD",
    });
    // An OPTIONS request that asks for no method is no preflight, and no other origin's preflight is answered.
    for (const headers of [{ origin: LISTED }, { origin: OTHER, "access-control-request-method": "POST" }]) {
      const refused = await fetch(`${door.baseUrl}/console/rpc`, { method: "OPTIONS", headers });
      assert.equal(refused.status, 405, JSON.stringify(headers));
      assert.equal(refused.headers.get("access-control-allow-methods"), null, JSON.stringify(headers));
    }
    assert.deepEqual(gateway.asked, [], "no route ran");
  });
});

test("while access control is off the door refuses a listed origin before anything else, readably", async () => {
  await withDoor({ listed: () => [LISTED], accessOn: false }, async (door, gateway) => {
    for (const headers of [{ origin: LISTED }, { origin: LISTED, ...signedIn }]) {
      const refused = await fetch(`${door.baseUrl}/console/experience`, { headers });
      assert.equal(refused.status, 403);
      assert.equal(refused.headers.get("access-control-allow-origin"), LISTED);
      assert.equal(refused.headers.get("access-control-allow-credentials"), "true");
      const body = await refused.json();
      assert.deepEqual([body.error, body.reason, typeof body.message], ["remote_reach_refused", "access_control_off", "string"]);
    }
    // The request doors answer the same form, not a JSON-RPC error.
    const rpc = await fetch(`${door.baseUrl}/console/rpc`, { method: "POST", headers: { origin: LISTED, "content-type": "application/json", ...signedIn }, body: "{}" });
    assert.equal(rpc.status, 403);
    assert.equal((await rpc.json()).error, "remote_reach_refused");
    assert.deepEqual(gateway.asked, [], "no route ran");
    // A request that names no listed origin is not refused for it.
    const own = await fetch(`${door.baseUrl}/console/experience`, { headers: signedIn });
    assert.equal(own.status, 200);
    assert.equal(own.headers.get("access-control-allow-origin"), null);
    assert.deepEqual(gateway.asked.map((asked) => asked.route), ["/console/experience"]);
  });
});

test("while access control is on every answer to a listed origin carries the three headers, a 401 included, and no other origin's does", async () => {
  await withDoor({ listed: () => [LISTED], accessOn: true }, async (door, gateway) => {
    const unsigned = await fetch(`${door.baseUrl}/console/experience`, { headers: { origin: LISTED } });
    assert.equal(unsigned.status, 401);
    assert.equal(unsigned.headers.get("access-control-allow-origin"), LISTED);
    assert.equal(unsigned.headers.get("access-control-allow-credentials"), "true");
    assert.equal(unsigned.headers.get("vary"), "Origin");
    const answered = await fetch(`${door.baseUrl}/console/experience?mobs=*`, { headers: { origin: LISTED, ...signedIn } });
    assert.equal(answered.status, 200);
    assert.equal(answered.headers.get("access-control-allow-origin"), LISTED);
    assert.deepEqual(await answered.json(), { route: "/console/experience?mobs=*" });
    for (const headers of [{ origin: OTHER }, { origin: OTHER, ...signedIn }, {}, signedIn]) {
      const other = await fetch(`${door.baseUrl}/console/experience`, { headers });
      assert.equal(other.status, headers.authorization ? 200 : 401, JSON.stringify(headers));
      assert.equal(other.headers.get("access-control-allow-origin"), null, JSON.stringify(headers));
      assert.equal(other.headers.get("access-control-allow-credentials"), null, JSON.stringify(headers));
    }
    assert.deepEqual(gateway.asked.map((asked) => asked.route), ["/console/experience?mobs=*", "/console/experience", "/console/experience"]);
    assert.deepEqual(door.seen.map((record) => [record.origin, record.status]), [
      [LISTED, 401], [LISTED, 200], [OTHER, 401], [OTHER, 200], [null, 401], [null, 200],
    ]);
  });
});

test("the door sends an event stream's headers before its first event", async () => {
  await withDoor({ listed: () => [LISTED], accessOn: true }, async (door) => {
    const abort = new AbortController();
    const opened = await Promise.race([
      fetch(`${door.baseUrl}/console/timeline/stream`, { headers: { origin: LISTED, ...signedIn }, signal: abort.signal }),
      new Promise((resolve) => setTimeout(() => resolve(null), 5_000)),
    ]);
    assert.ok(opened, "the stream's headers arrive though it has said nothing yet");
    assert.equal(opened.status, 200);
    assert.equal(opened.headers.get("content-type"), "text/event-stream");
    assert.equal(opened.headers.get("access-control-allow-origin"), LISTED);
    abort.abort();
  });
});

test("switching access control off ends the streams listed origins hold open, with no last event, and refuses their reopening", async () => {
  await withDoor({ listed: () => [LISTED], accessOn: true }, async (door) => {
    const abort = new AbortController();
    const stream = `${door.baseUrl}/console/timeline/stream`;
    const listed = await fetch(stream, { headers: { origin: LISTED, ...signedIn }, signal: abort.signal });
    const own = await fetch(stream, { headers: signedIn, signal: abort.signal });
    assert.deepEqual([listed.status, own.status], [200, 200]);
    const listedReader = listed.body.getReader();
    const ownReader = own.body.getReader();
    const ownRead = ownReader.read().then(() => "ended", () => "ended");

    door.switchAccess(false);
    // The listed origin's stream is over, and it said nothing before it ended.
    const end = await Promise.race([listedReader.read(), new Promise((resolve) => setTimeout(() => resolve(null), 5_000))]);
    assert.deepEqual(end, { done: true, value: undefined }, "the listed origin's stream ended with no event");
    // The request that opens it again is refused like any other.
    const again = await fetch(stream, { headers: { origin: LISTED, ...signedIn } });
    assert.equal(again.status, 403);
    assert.equal(again.headers.get("access-control-allow-origin"), LISTED);
    assert.equal((await again.json()).error, "remote_reach_refused");
    // The stream of the gateway's own page stays open.
    assert.equal(await Promise.race([ownRead, new Promise((resolve) => setTimeout(() => resolve("open"), 300))]), "open");

    // Switched on again, a listed origin's stream opens as before.
    door.switchAccess(true);
    const reopened = await fetch(stream, { headers: { origin: LISTED, ...signedIn }, signal: abort.signal });
    assert.equal(reopened.status, 200);
    abort.abort();
  });
});
