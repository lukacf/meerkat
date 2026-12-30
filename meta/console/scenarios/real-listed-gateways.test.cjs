"use strict";

// The harness parts of the listed-gateways scenario, without a gateway and
// without a browser: the sign-in front (what it passes on, what it keeps to
// itself, what it refuses and what it records), the files the gateways are
// started with, and how a roster's rows are matched to agents.

const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { test } = require("node:test");
const {
  scenarios, PLAN, GATEWAYS, ADA, OWNER, SITE,
  originOf, cookieNameOf, parseCookies, accessToml, consoleToml, changes, keyNames, keyOf, holdsTurn, holdsAnyOf, rosterFault, startFront, quietFor, foreignCredentialFault,
} = require("./real-listed-gateways.cjs");

test("the scenario is one real-backend console scenario, run from its own file: the default list does not hold it", () => {
  assert.deepEqual(scenarios.map(({ id, family, backend }) => ({ id, family, backend })),
    [{ id: "real-listed-gateways", family: "console", backend: "real" }]);
  assert.equal(typeof scenarios[0].run, "function");
  const listed = require("../browser-e2e.cjs").scenarios.map((scenario) => scenario.id);
  assert(!listed.includes("real-listed-gateways"), "the default list does not hold the scenario");
});

test("the plan names each row once, and the gateways are what the rows say of them", () => {
  const ids = PLAN.map(([id]) => id);
  assert.equal(new Set(ids).size, ids.length);
  assert(PLAN.every(([id, about]) => /^[a-z]+:[a-z-]+$/.test(id) && about.length > 20));
  // The rules row reads the turns the fixture row made, and both stand before the page's own message.
  assert.deepEqual(["fixture:earlier-turns", "east:rules-decide", "east:send"].map((id) => ids.indexOf(id)).filter((at) => at < 0), []);
  assert(ids.indexOf("fixture:earlier-turns") < ids.indexOf("east:rules-decide"));
  assert(ids.indexOf("east:rules-decide") < ids.indexOf("east:send"));
  // HOME is the page's own; it lists the two others, one with access control on and one with it off.
  assert.equal(GATEWAYS.home.listed, undefined);
  assert.deepEqual([GATEWAYS.east.access, GATEWAYS.west.access], ["on", "off"]);
  assert.deepEqual([GATEWAYS.east.listed.id, GATEWAYS.west.listed.id], ["east", "west"]);
  // EAST has an agent its rules show the person and one they do not.
  assert.equal(GATEWAYS.east.shown.length, 1);
  assert.equal(GATEWAYS.east.agents.length, 2);
  assert(GATEWAYS.east.shown.every((name) => GATEWAYS.east.agents.includes(name)));
  // No agent name is shared: a row of one gateway cannot be taken for another's.
  const names = Object.values(GATEWAYS).flatMap((gateway) => gateway.agents);
  assert.equal(new Set(names).size, names.length);
});

test("the fronts' names are host names of one site, and each front has a cookie of its own", () => {
  assert.equal(SITE, "gw.localhost");
  assert.equal(originOf("east", 8443), "http://east.gw.localhost:8443");
  assert.equal(new URL(originOf("east", 8443)).origin, originOf("east", 8443));
  assert.equal(cookieNameOf("east"), "gw_east_session");
  assert.notEqual(cookieNameOf("east"), cookieNameOf("home"));
});

test("the cookies of a request are read by name", () => {
  assert.deepEqual([...parseCookies("a=1; gw_east_session=abc; b=x=y")], [["a", "1"], ["gw_east_session", "abc"], ["b", "x=y"]]);
  assert.deepEqual([...parseCookies("a=1; a=2")], [["a", "1"]]);
  assert.deepEqual([...parseCookies("=1; nothing; ")], []);
  assert.deepEqual([...parseCookies(undefined)], []);
});

test("a request changes something unless its method is one of the three that read", () => {
  assert.deepEqual(["GET", "HEAD", "OPTIONS", "POST", "PUT", "DELETE", "PATCH"].map(changes), [false, false, false, true, true, true, true]);
});

test("the access file shows the person the agents named and names the required administrator", () => {
  assert.equal(accessToml(["east-visible"]), [
    "enabled = true",
    `admins = ["${OWNER}"]`,
    "",
    "[[rules]]",
    'id = "ada-works-with-the-agents-shown-to-her"',
    `subjects = ["${ADA}"]`,
    'actions = ["agent.view", "agent.send"]',
    'agents = ["east-visible"]',
    "",
  ].join("\n"));
});

test("the console file lists gateways as tables of the three keys, and none when none is listed", () => {
  assert.equal(consoleToml("Home operations", [
    { id: "east", name: "East operations", base_url: "http://east.gw.localhost:8443" },
    { id: "west", name: "West operations", base_url: "http://west.gw.localhost:8444" },
  ]), [
    'title = "Home operations"', "",
    "[[gateways]]", 'id = "east"', 'name = "East operations"', 'base_url = "http://east.gw.localhost:8443"', "",
    "[[gateways]]", 'id = "west"', 'name = "West operations"', 'base_url = "http://west.gw.localhost:8444"', "",
  ].join("\n"));
  assert.equal(consoleToml("East operations", []), 'title = "East operations"\n');
});

test("a roster's rows are matched to agents by name, whatever prefix a key carries", () => {
  assert(keyNames("east-visible", "east-visible"));
  assert(keyNames("listed-east/east-visible", "east-visible"));
  assert(keyNames("identity:east-visible", "east-visible"));
  assert(!keyNames("east-visible-2", "east-visible"));
  assert(!keyNames("not-east-visible", "east-visible"));
  assert.equal(keyOf(["a", "mob/east-visible"], "east-visible"), "mob/east-visible");
  assert.equal(keyOf(["a"], "east-visible"), undefined);
  assert.equal(rosterFault(["east-visible"], ["east-visible"]), null);
  assert.equal(rosterFault(["mob/b", "a"], ["a", "b"]), null);
  assert.match(rosterFault(["east-visible", "east-hidden"], ["east-visible"]), /2 rows for 1 agents/);
  assert.match(rosterFault([], ["east-visible"]), /no single row for east-visible/);
  assert.match(rosterFault(["x/a", "y/a"], ["a"]), /no single row for a/);
});

test("a turn is held by what holds its note and its answer, and anything of it by what holds either", () => {
  const turn = { text: "An earlier note 0a1b", answer: "An earlier answer 2c3d." };
  const frames = [
    { kind: "user_input", payload: { content: "An earlier note 0a1b" } },
    { kind: "assistant_text", payload: { text: "An earlier answer 2c3d." } },
  ];
  assert.equal(holdsTurn(frames, turn), true);
  assert.equal(holdsTurn(frames.slice(0, 1), turn), false);
  assert.equal(holdsTurn(frames.slice(1), turn), false);
  assert.equal(holdsAnyOf(frames.slice(0, 1), turn), true);
  assert.equal(holdsAnyOf(frames.slice(1), turn), true);
  // An answer that names the agent and nothing of its turn holds none of it, whatever its form.
  assert.equal(holdsAnyOf({ shown: true, status: 200, json: { error: { code: -32001, message: "unknown identity: east-hidden" } } }, turn), false);
  assert.equal(holdsAnyOf({ shown: true, status: 200, json: { result: { frames: [] } } }, turn), false);
  assert.equal(holdsAnyOf([], turn), false);
  assert.equal(holdsAnyOf(null, turn), false);
  assert.equal(holdsAnyOf(undefined, turn), false);
  assert.equal(holdsTurn(undefined, turn), false);
});

test("a front is quiet for a page once that page has asked it nothing for the time given", async () => {
  let now = 1_000;
  const home = "http://home.gw.localhost:1";
  const front = { records: [{ origin: home, at_ms: 100 }, { origin: "http://other.gw.localhost:2", at_ms: 900 }], clock: () => now };
  const pauses = [];
  const pause = async (ms) => { pauses.push(ms); now += ms; };
  // Asked from the page 900 ms ago: quiet for half a second already, with no wait.
  assert.equal(await quietFor(front, home, 500, pause), 900);
  assert.deepEqual(pauses, []);
  // Not yet quiet for three seconds: the wait goes on, in short steps, until
  // it is. What another origin asked does not count.
  assert.ok(await quietFor(front, home, 3_000, pause) >= 3_000);
  assert.ok(now - 100 >= 3_000);
  assert.ok(pauses.length > 1 && pauses.every((ms) => ms > 0 && ms <= 250));
  // A new request of the page starts the wait again.
  front.records.push({ origin: home, at_ms: now });
  const asked = now;
  await quietFor(front, home, 1_000, pause);
  assert.ok(now - asked >= 1_000);
  // A front that page never asked is quiet for it.
  assert.equal(await quietFor({ records: [], clock: () => 5_000 }, home, 3_000, pause), 5_000);
  // A page that goes on asking is an error, with what it asked last.
  const busy = { records: [{ origin: home, at_ms: now, method: "GET", path: "/console/experience" }], clock: () => now };
  const asking = async (ms) => { now += ms; busy.records.push({ origin: home, at_ms: now, method: "POST", path: "/console/rpc" }); };
  await assert.rejects(quietFor(busy, home, 3_000, asking, 2_000), /went on asking for 2000 ms, never quiet for 3000 ms; last: POST \/console\/rpc/);
});

/** A gateway stand-in: records each request and answers as `answer(request)` says. */
async function startUpstream(answer = () => ({ status: 200, headers: { "content-type": "application/json" }, body: "{}" })) {
  const seen = [];
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.on("end", () => {
      const request = { method: req.method, url: req.url, headers: req.headers, body: Buffer.concat(chunks).toString() };
      seen.push(request);
      const { status, headers, body } = answer(request);
      res.writeHead(status, headers);
      res.end(body);
    });
  });
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
  return {
    baseUrl: `http://127.0.0.1:${server.address().port}`, seen,
    close: () => new Promise((resolve) => { server.closeAllConnections?.(); server.close(resolve); }),
  };
}

/** A front named `east` over `upstream`, which mints `token-for-<person>` and admits `admitted`. */
async function eastFront(upstream, { admitted = [], assetsDir = null } = {}) {
  const front = await startFront({
    name: "east", assetsDir,
    upstream: () => upstream?.baseUrl ?? null,
    mint: (person) => `token-for-${person}`,
    admitted: () => [front.origin, ...admitted],
  });
  return front;
}

/** Sign `person` in at `front` and give the `Cookie` header a browser would send it from then on. */
async function signIn(front, person = ADA) {
  const response = await fetch(`${front.loopback}/__front/sign-in?as=${encodeURIComponent(person)}`);
  assert.equal(response.status, 200);
  const set = response.headers.get("set-cookie");
  return { set, cookie: set.split(";")[0] };
}

test("the front signs a person in with a cookie of its own, for its own host alone", async () => {
  const front = await eastFront(null);
  try {
    const { set, cookie } = await signIn(front);
    const [pair, ...attributes] = set.split(";").map((part) => part.trim());
    assert.match(pair, /^gw_east_session=[0-9a-f]{36}$/);
    // No Domain attribute: the browser sends it to this host name and no other.
    assert.deepEqual(attributes.sort(), ["HttpOnly", "Path=/", "SameSite=Lax"]);
    assert.equal(cookie, pair);
    assert.deepEqual(front.sessionIds(), [pair.split("=")[1]]);
    assert.equal((await fetch(`${front.loopback}/__front/sign-in`)).status, 400);
    // The sign-in is the front's own: it is no request to the gateway.
    assert.deepEqual(front.records, []);
  } finally { await front.close(); }
});

test("the front passes a session's request on with a token it mints, and one without a session with none", async () => {
  const upstream = await startUpstream();
  const front = await eastFront(upstream);
  try {
    const { cookie } = await signIn(front);
    await fetch(`${front.loopback}/console/experience?mobs=*`, { headers: { cookie: `${cookie}; other=1` } });
    await fetch(`${front.loopback}/console/experience`);
    assert.deepEqual(upstream.seen.map((request) => [request.url, request.headers.authorization ?? null, request.headers.cookie ?? null]), [
      ["/console/experience?mobs=*", `Bearer token-for-${ADA}`, null],
      ["/console/experience", null, null],
    ]);
    // The gateway is addressed by its own host, as a front addresses it.
    assert(upstream.seen.every((request) => request.headers.host === new URL(upstream.baseUrl).host));
    assert.deepEqual(front.records.map(({ method, path: route, session, cookies, forwarded, status }) => ({ method, route, session, cookies, forwarded, status })), [
      { method: "GET", route: "/console/experience", session: ADA, cookies: ["gw_east_session", "other"], forwarded: true, status: 200 },
      { method: "GET", route: "/console/experience", session: null, cookies: [], forwarded: true, status: 200 },
    ]);
  } finally { await front.close(); await upstream.close(); }
});

test("the front drops a token the browser sends and says that one was sent", async () => {
  const upstream = await startUpstream();
  const front = await eastFront(upstream);
  try {
    const { cookie } = await signIn(front);
    await fetch(`${front.loopback}/console/experience`, { headers: { authorization: "Bearer from-the-browser" } });
    await fetch(`${front.loopback}/console/experience`, { headers: { cookie, authorization: "Bearer from-the-browser" } });
    assert.deepEqual(upstream.seen.map((request) => request.headers.authorization ?? null), [null, `Bearer token-for-${ADA}`]);
    assert.deepEqual(front.records.map((record) => record.browser_authorization), [true, true]);
  } finally { await front.close(); await upstream.close(); }
});

test("the front passes Origin on and the gateway's cross-origin headers back, as they are", async () => {
  const page = "http://home.gw.localhost:8000";
  const upstream = await startUpstream((request) => (request.method === "OPTIONS"
    ? { status: 204, headers: { "access-control-allow-origin": request.headers.origin, "access-control-allow-credentials": "true", "access-control-allow-methods": "GET, POST", vary: "Origin, Access-Control-Request-Method, Access-Control-Request-Headers" }, body: "" }
    : { status: 401, headers: { "content-type": "application/json", "access-control-allow-origin": request.headers.origin, "access-control-allow-credentials": "true", vary: "Origin" }, body: '{"error":"unauthorized"}' }));
  const front = await eastFront(upstream, { admitted: [page] });
  try {
    const preflight = await fetch(`${front.loopback}/console/rpc`, { method: "OPTIONS", headers: { origin: page, "access-control-request-method": "POST" } });
    assert.equal(preflight.status, 204);
    assert.equal(preflight.headers.get("access-control-allow-origin"), page);
    assert.equal(preflight.headers.get("access-control-allow-methods"), "GET, POST");
    assert.equal(preflight.headers.get("vary"), "Origin, Access-Control-Request-Method, Access-Control-Request-Headers");
    // The gateway's own 401, with the headers that let the asking page read it.
    const refused = await fetch(`${front.loopback}/console/experience`, { headers: { origin: page } });
    assert.equal(refused.status, 401);
    assert.equal(refused.headers.get("access-control-allow-origin"), page);
    assert.equal(refused.headers.get("access-control-allow-credentials"), "true");
    assert.deepEqual(await refused.json(), { error: "unauthorized" });
    assert.deepEqual(upstream.seen.map((request) => [request.method, request.headers.origin]), [["OPTIONS", page], ["GET", page]]);
    assert.deepEqual(front.records.map(({ method, origin, status, allow_origin: allowed }) => ({ method, origin, status, allowed })), [
      { method: "OPTIONS", origin: page, status: 204, allowed: page },
      { method: "GET", origin: page, status: 401, allowed: page },
    ]);
  } finally { await front.close(); await upstream.close(); }
});

test("the front admits a session's write from its own page and the pages its gateway lists, and stops any other itself", async () => {
  const listed = "http://home.gw.localhost:8000";
  const stranger = "http://other.gw.localhost:8001";
  const upstream = await startUpstream();
  const front = await eastFront(upstream, { admitted: [listed] });
  try {
    const { cookie } = await signIn(front);
    const write = (headers) => fetch(`${front.loopback}/console/send`, { method: "POST", headers: { "content-type": "text/plain", ...headers }, body: "a write" });
    const stopped = await write({ cookie, origin: stranger });
    assert.equal(stopped.status, 403);
    assert.deepEqual(await stopped.json(), { error: "front_origin_refused" });
    // The front's refusal carries no header that would show it to that page.
    assert.equal(stopped.headers.get("access-control-allow-origin"), null);
    assert.deepEqual(upstream.seen, [], "the write did not reach the gateway");
    for (const origin of [listed, front.origin]) assert.equal((await write({ cookie, origin })).status, 200, origin);
    // A write that carries no session has no sign-in to borrow: the gateway judges it.
    assert.equal((await write({ origin: stranger })).status, 200);
    // A read is not stopped here: the gateway answers it, and the browser keeps the answer from the page.
    assert.equal((await fetch(`${front.loopback}/console/experience`, { headers: { cookie, origin: stranger } })).status, 200);
    assert.deepEqual(upstream.seen.map((request) => [request.method, request.headers.origin, request.headers.authorization ?? null]), [
      ["POST", listed, `Bearer token-for-${ADA}`],
      ["POST", front.origin, `Bearer token-for-${ADA}`],
      ["POST", stranger, null],
      ["GET", stranger, `Bearer token-for-${ADA}`],
    ]);
    assert.deepEqual(front.records.map((record) => [record.method, record.origin, record.refused_by_front, record.forwarded]), [
      ["POST", stranger, "origin", false],
      ["POST", listed, null, true],
      ["POST", front.origin, null, true],
      ["POST", stranger, null, true],
      ["GET", stranger, null, true],
    ]);
  } finally { await front.close(); await upstream.close(); }
});

test("a front that answers a request without a session by itself gives no cross-origin header, and still lets a preflight through", async () => {
  const page = "http://home.gw.localhost:8000";
  const upstream = await startUpstream((request) => ({ status: request.method === "OPTIONS" ? 204 : 200, headers: { "access-control-allow-origin": request.headers.origin ?? "none" }, body: "" }));
  const front = await eastFront(upstream, { admitted: [page] });
  try {
    front.answersUnsignedItself(true);
    const alone = await fetch(`${front.loopback}/console/experience`, { headers: { origin: page } });
    assert.equal(alone.status, 401);
    assert.equal(alone.headers.get("access-control-allow-origin"), null);
    assert.deepEqual(await alone.json(), { error: "front_sign_in_required" });
    assert.equal((await fetch(`${front.loopback}/console/rpc`, { method: "OPTIONS", headers: { origin: page, "access-control-request-method": "POST" } })).status, 204);
    const { cookie } = await signIn(front);
    assert.equal((await fetch(`${front.loopback}/console/experience`, { headers: { cookie, origin: page } })).status, 200);
    front.answersUnsignedItself(false);
    assert.equal((await fetch(`${front.loopback}/console/experience`, { headers: { origin: page } })).status, 200);
    assert.deepEqual(front.records.map((record) => [record.method, record.session, record.refused_by_front, record.forwarded, record.status]), [
      ["GET", null, "no_session", false, 401],
      ["OPTIONS", null, null, true, 204],
      ["GET", ADA, null, true, 200],
      ["GET", null, null, true, 200],
    ]);
  } finally { await front.close(); await upstream.close(); }
});

test("the front serves the console's page and assets itself, and says so when it has no gateway", async () => {
  const assetsDir = fs.mkdtempSync(path.join(os.tmpdir(), "listed-gateways-assets-"));
  for (const [name, text] of [["index.html", "<!doctype html>page"], ["console-app.js", "app()"], ["console-app.css", "body{}"]]) {
    fs.writeFileSync(path.join(assetsDir, name), text);
  }
  const front = await eastFront(null, { assetsDir });
  try {
    for (const [route, text, type] of [
      ["/console", "<!doctype html>page", "text/html; charset=utf-8"], ["/console/", "<!doctype html>page", "text/html; charset=utf-8"],
      ["/console/assets/console-app.js", "app()", "text/javascript"], ["/console/assets/console-app.css", "body{}", "text/css"],
    ]) {
      const response = await fetch(`${front.loopback}${route}`);
      assert.equal(response.status, 200, route);
      assert.equal(response.headers.get("content-type"), type, route);
      assert.equal(await response.text(), text, route);
    }
    assert.deepEqual(front.records, [], "an asset is no request to the gateway");
    const none = await fetch(`${front.loopback}/console/experience`);
    assert.equal(none.status, 503);
    assert.deepEqual(front.records.map((record) => [record.refused_by_front, record.forwarded, record.status]), [["no_gateway", false, 503]]);
  } finally {
    await front.close();
    fs.rmSync(assetsDir, { recursive: true, force: true });
  }
});

test("the front passes an event stream's headers on before its first event", async () => {
  // A gateway answers a stream with its headers at once and its events later.
  const quiet = http.createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/event-stream", "access-control-allow-origin": req.headers.origin ?? "none" });
    res.flushHeaders();
  });
  await new Promise((resolve, reject) => { quiet.once("error", reject); quiet.listen(0, "127.0.0.1", resolve); });
  const front = await eastFront({ baseUrl: `http://127.0.0.1:${quiet.address().port}` });
  const abort = new AbortController();
  try {
    const opened = await Promise.race([
      fetch(`${front.loopback}/console/timeline/stream`, { headers: { origin: "http://home.gw.localhost:8000" }, signal: abort.signal }),
      new Promise((resolve) => setTimeout(() => resolve(null), 5_000)),
    ]);
    assert.ok(opened, "the page is told the stream is open though no event came yet");
    assert.equal(opened.status, 200);
    assert.equal(opened.headers.get("content-type"), "text/event-stream");
    assert.equal(opened.headers.get("access-control-allow-origin"), "http://home.gw.localhost:8000");
    assert.deepEqual(front.records.map((record) => [record.path, record.status, record.allow_origin]),
      [["/console/timeline/stream", 200, "http://home.gw.localhost:8000"]]);
  } finally {
    abort.abort();
    await front.close();
    quiet.closeAllConnections?.();
    await new Promise((resolve) => quiet.close(resolve));
  }
});

test("what a front records holds no cookie value and no token", async () => {
  const upstream = await startUpstream();
  const front = await eastFront(upstream);
  try {
    const { cookie } = await signIn(front);
    await fetch(`${front.loopback}/console/experience`, { headers: { cookie: `${cookie}; gw_home_session=a-home-session`, authorization: "Bearer from-the-browser" } });
    const kept = JSON.stringify(front.records);
    assert(!kept.includes(cookie.split("=")[1]), "no session id");
    assert(!kept.includes("a-home-session"), "no value of another cookie");
    assert(!kept.includes("token-for-") && !kept.includes("from-the-browser"), "no token");
    // The names are kept: they are what the isolation row reads.
    assert.deepEqual(front.records[0].cookies, ["gw_east_session", "gw_home_session"]);
    assert.deepEqual(front.since(front.mark()), []);
    assert.equal(front.since(0).length, 1);
  } finally { await front.close(); await upstream.close(); }
});

test("a front's records show a cookie of another front, or a token from the browser, by the request that carried it", () => {
  const home = { cookieName: "gw_home_session" };
  const west = { cookieName: "gw_west_session" };
  const record = (cookies, browserAuthorization = false) => ({ seq: 4, method: "GET", path: "/console/experience", cookies, browser_authorization: browserAuthorization });
  assert.equal(foreignCredentialFault({ records: [record(["gw_east_session"]), record([])] }, [home, west]), null);
  assert.equal(foreignCredentialFault({ records: [] }, [home, west]), null);
  assert.match(foreignCredentialFault({ records: [record(["gw_east_session", "gw_home_session"])] }, [home, west]),
    /request 4 \(GET \/console\/experience\) carried gw_home_session/);
  assert.match(foreignCredentialFault({ records: [record(["gw_east_session"], true)] }, [home, west]),
    /carried an Authorization header from the browser/);
});
