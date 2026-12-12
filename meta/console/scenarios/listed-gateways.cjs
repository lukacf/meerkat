"use strict";

// One console page over three scripted gateways, in a real browser on the
// built console, under the browser's own cross-origin rules.
//
// Each gateway is the recording fake the unit rows use
// (src/lib/fixtures/two-root-gateway.ts), bundled for node, behind a local
// listener that answers a listed origin as contract v0.6.0 #/listed_gateways
// says a gateway does (the preflight, the headers on every answer, the
// refusal while access control is off), and behind a sign-in front of its
// own (real-listed-gateways.cjs: a session cookie turned into the gateway's
// token) on host names of one site. No backend binary and no model.
//
// HOME is the page's own gateway and lists EAST, whose access control is on,
// and WEST, whose access control is off. What the rows hold the page to is
// the browser's: what a page of another origin is shown of an answer, which
// cookie goes to which front, and what the page makes of each answer. The
// real gateways' own answers are the subject of real-listed-gateways.cjs,
// which runs from its own file.
//
// This scenario runs from its own file too, with the tree's built console;
// the browser runner's default list does not hold it:
//   node scenarios/listed-gateways.cjs

const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const { buildSync } = require("esbuild");
const { eventually } = require("../acceptance-runtime.cjs");
const { startFront, quietFor, foreignCredentialFault, SITE, ADA } = require("./real-listed-gateways.cjs");

const consoleDir = path.join(__dirname, "..");

/** The fake gateway's module, bundled for node. */
function loadTwoRootGateway() {
  const outfile = path.join(consoleDir, ".tmp", "listed-gateways", "two-root-gateway.cjs");
  buildSync({
    entryPoints: [path.join(__dirname, "hosted-mobs-entry.ts")],
    bundle: true, platform: "node", format: "cjs", target: "node20", outfile, logLevel: "silent",
  });
  delete require.cache[require.resolve(outfile)];
  return require(outfile);
}

/** The token a front of this scenario mints for `person`, and what the door takes for a sign-in. */
const TOKEN_PREFIX = "token-for-";
const tokenFor = (person) => `${TOKEN_PREFIX}${person}`;

/**
 * A scripted gateway behind the door of contract v0.6.0 #/listed_gateways.
 *
 * - A preflight from a listed origin is answered 204 with the six headers,
 *   beside the Allow of a route that does not serve OPTIONS. It runs nothing.
 * - Any other request from a listed origin is refused 403 with the typed
 *   body while access control is off (`accessOn` false), before anything
 *   else; while it is on, its answer carries the three headers, a 401
 *   included.
 * - A request without a sign-in (the token a front mints) is answered 401.
 * - Everything else is the fake's own answer, the event stream included.
 * - `switchAccess(false)` switches access control off: every stream a listed
 *   origin holds open ends there, with no last event, and the request that
 *   opens it again is refused like any other; a stream of the gateway's own
 *   page stays open. `switchAccess(true)` switches it on again.
 *
 * `listed()` are the origins the gateway lists. `seen` records each request:
 * its method, path, origin and status.
 */
async function serveListedGateway(gateway, { listed, accessOn }) {
  const seen = [];
  const open = new Set();
  /** The readers of the streams listed origins hold open. */
  const openForListed = new Set();
  let accessIsOn = accessOn;
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = Buffer.concat(chunks).toString("utf8");
    const url = new URL(req.url, "http://gateway.test");
    const origin = typeof req.headers.origin === "string" ? req.headers.origin : null;
    const isListed = origin !== null && listed().includes(origin);
    const readable = isListed ? { "access-control-allow-origin": origin, "access-control-allow-credentials": "true", vary: "Origin" } : {};
    const record = { method: req.method, path: url.pathname, origin, status: null };
    seen.push(record);
    const answer = (status, headers, text = "") => {
      record.status = status;
      res.writeHead(status, headers);
      res.end(text);
    };
    if (req.method === "OPTIONS") {
      if (isListed && req.headers["access-control-request-method"]) {
        answer(204, {
          ...readable, allow: "GET,HEAD",
          "access-control-allow-methods": "GET, POST", "access-control-allow-headers": "content-type, last-event-id", "access-control-max-age": "600",
          vary: "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
        });
      } else answer(405, { ...readable, allow: "GET,HEAD" });
      return;
    }
    if (isListed && !accessIsOn) {
      answer(403, { "content-type": "application/json", ...readable },
        JSON.stringify({ error: "remote_reach_refused", reason: "access_control_off", message: "This gateway's access control is off." }));
      return;
    }
    const authorization = req.headers.authorization;
    if (typeof authorization !== "string" || !authorization.startsWith(`Bearer ${TOKEN_PREFIX}`)) {
      answer(401, { "content-type": "application/json", ...readable }, JSON.stringify({ error: "unauthorized", message: "sign in" }));
      return;
    }
    const abort = new AbortController();
    res.on("close", () => abort.abort());
    try {
      const headers = Object.fromEntries(Object.entries(req.headers).filter(([, value]) => typeof value === "string"));
      const served = await gateway.fetch(`${url.pathname}${url.search}`, {
        method: req.method, headers, signal: abort.signal, ...(body ? { body } : {}),
      });
      record.status = served.status;
      res.writeHead(served.status, { ...Object.fromEntries(served.headers.entries()), ...readable });
      if (!served.body) { res.end(); return; }
      // An event stream stays open: its headers go out now, as a gateway's
      // do, and its blocks are written as the fake serves them.
      res.flushHeaders();
      const reader = served.body.getReader();
      open.add(reader);
      if (isListed) openForListed.add(reader);
      res.on("close", () => { open.delete(reader); openForListed.delete(reader); reader.cancel().catch(() => {}); });
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        res.write(value);
      }
      res.end();
    } catch (error) {
      if (!res.headersSent) res.writeHead(502, { "content-type": "text/plain" });
      res.end(String(error && error.message));
    }
  });
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
  return {
    baseUrl: `http://127.0.0.1:${server.address().port}`,
    seen,
    /** Switch access control on or off; switching it off ends the streams listed origins hold open. */
    switchAccess(on) {
      accessIsOn = on;
      if (on) return;
      for (const reader of [...openForListed]) {
        openForListed.delete(reader);
        // The read in flight answers "done": the answer ends as a stream that is over ends.
        reader.cancel().catch(() => {});
      }
    },
    async close() {
      for (const reader of open) await reader.cancel().catch(() => {});
      server.closeAllConnections?.();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

async function runListedGatewaysOnePage() {
  // Loaded here: the door above is used without a browser too.
  const { chromium } = require("playwright");
  const { createTwoRootGateway } = loadTwoRootGateway();
  const evidenceDir = path.join(process.env.META_BROWSER_EVIDENCE || path.join(consoleDir, "../output/playwright/console-acceptance"), "listed-gateways-one-page");
  fs.mkdirSync(evidenceDir, { recursive: true });
  const fronts = {};
  const servers = {};
  const fakes = {};
  let browser;
  try {
    // The fronts first: their origins are what the gateways list.
    for (const name of ["home", "east", "west"]) {
      fronts[name] = await startFront({
        name, assetsDir: path.join(consoleDir, "dist"),
        upstream: () => servers[name]?.baseUrl ?? null,
        mint: tokenFor,
        admitted: () => (name === "home" ? [fronts.home.origin] : [fronts[name].origin, fronts.home.origin]),
      });
    }
    const listedAs = (name, title) => ({ id: name, name: title, base_url: fronts[name].origin });
    fakes.home = createTwoRootGateway({
      addressing: false,
      experience: { gateways: [listedAs("east", "East operations"), listedAs("west", "West operations")] },
    });
    fakes.east = createTwoRootGateway({
      addressing: false, moreLaunchMembers: ["east-only"],
      experience: { access: { available: true, enabled: true, subject: ADA } },
    });
    fakes.west = createTwoRootGateway({ addressing: false, moreLaunchMembers: ["west-only"] });
    servers.home = await serveListedGateway(fakes.home, { listed: () => [], accessOn: true });
    servers.east = await serveListedGateway(fakes.east, { listed: () => [fronts.home.origin], accessOn: true });
    servers.west = await serveListedGateway(fakes.west, { listed: () => [fronts.home.origin], accessOn: false });

    // Chromium resolves every name under localhost to this host by itself;
    // the rule says so in so many words, whatever the build.
    browser = await chromium.launch({ headless: true, args: [`--host-resolver-rules=MAP *.${SITE} 127.0.0.1`] });
    const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
    const page = await context.newPage();
    page.setDefaultTimeout(20_000);
    const pageErrors = [];
    page.on("pageerror", (error) => pageErrors.push(error.message));
    const shot = (name, target = page) => target.screenshot({ path: path.join(evidenceDir, `${name}.png`) });
    const roster = async (target = page) => (await target.evaluate(() =>
      [...document.querySelectorAll('[data-testid^="sidebar-agent:"]')].map((node) => node.getAttribute("data-testid")))).sort();
    const strip = () => page.evaluate(() => [...document.querySelectorAll('[data-testid="console-gateway-strip"] button')].map((node) => ({
      id: node.getAttribute("data-testid"), name: node.querySelector(".meta-gateway-strip__name")?.textContent ?? null,
      says: node.querySelector(".meta-gateway-strip__state")?.textContent ?? null, state: node.getAttribute("data-state"), current: node.getAttribute("aria-current"),
    })));
    const stripState = (id) => page.getByTestId(`console-gateway-${id}`).getAttribute("data-state");
    const themeOf = (target = page) => target.getByTestId("meerkat-console").getAttribute("data-cc-theme");
    const signInAt = async (target, name) => {
      await target.goto(`${fronts[name].origin}/__front/sign-in?as=${encodeURIComponent(ADA)}`, { waitUntil: "domcontentloaded" });
      await target.getByTestId("front-signed-in").waitFor();
    };

    // 1. Signed in at HOME's front, the page shows HOME's console, and the
    // strip says what the page knows of each listed gateway: EAST's own 401
    // came back readable, WEST refuses while its access control is off.
    await signInAt(page, "home");
    await page.goto(`${fronts.home.origin}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
    await page.getByTestId("chat-composer:planner").first().waitFor({ timeout: 30_000 });
    const homeRoster = await roster();
    await page.getByTestId("console-gateway-strip").waitFor();
    await eventually(async () => (await stripState("east")) === "sign_in" && (await stripState("west")) === "refused", "the strip says what the page knows of EAST and WEST");
    assert.deepEqual(await strip(), [
      { id: "console-gateway-home", name: "Operations", says: null, state: null, current: "true" },
      { id: "console-gateway-east", name: "East operations", says: "Sign in", state: "sign_in", current: null },
      { id: "console-gateway-west", name: "West operations", says: "Access control is off there", state: "refused", current: null },
    ]);
    await shot("1-strip");

    // 2. A front that answers a request without a session by itself gives no
    // cross-origin header, so the browser shows the page nothing of the
    // answer, the status included: EAST cannot be read. Shown, it says so
    // under the strip and offers EAST's own console.
    fronts.east.answersUnsignedItself(true);
    try {
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.getByTestId("console-gateway-strip").waitFor();
      await eventually(async () => (await stripState("east")) === "unreachable", "the strip says EAST cannot be read");
      assert.equal((await strip()).find((entry) => entry.id === "console-gateway-east").says, "Cannot be read");
      await page.setViewportSize({ width: 320, height: 550 });
      await page.getByTestId("console-gateway-home").press("End");
      assert(await page.getByTestId("console-gateway-west").evaluate(node => document.activeElement === node));
      assert.equal(await page.getByTestId("console-gateway-home").getAttribute("aria-current"), "true");
      await page.getByRole("button", { name: "Find gateway" }).click();
      const search = page.getByRole("combobox", { name: "Search gateways" });
      await search.fill("east");
      await search.press("Enter");
      const unread = page.getByTestId("console-gateway-unread");
      await unread.waitFor();
      assert.ok((await unread.innerText()).includes("East operations cannot be read from this console"));
      assert.equal(await page.getByTestId("console-gateway-open").getAttribute("href"), `${fronts.east.origin}/console`);
      assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
      assert.equal(await page.getByTestId("console-gateway-east").getAttribute("aria-current"), "true", "the strip stays above the state");
      assert(await page.getByTestId("console-gateway-east").evaluate(node => {
        const rect = node.getBoundingClientRect();
        const strip = node.parentElement.getBoundingClientRect();
        return document.activeElement === node && rect.left >= strip.left - 1 && rect.right <= strip.right + 1;
      }), "the chosen gateway stays visible and focused across loading and the change of console");
      assert(await unread.evaluate(node => node.scrollWidth <= node.clientWidth));
      await page.setViewportSize({ width: 1500, height: 1000 });
      await shot("2-east-cannot-be-read");
    } finally {
      fronts.east.answersUnsignedItself(false);
    }

    // 3. Asked again, EAST's own 401 reaches the page: a sign-in is needed,
    // and the state's link opens EAST's own console in a tab of its own.
    await page.getByTestId("console-gateway-unread").getByRole("button", { name: "Try again" }).click();
    const signIn = page.getByTestId("console-sign-in");
    await signIn.waitFor();
    assert.ok((await signIn.innerText()).includes("Sign in at East operations"));
    const link = page.getByTestId("console-gateway-sign-in");
    assert.equal(await link.getAttribute("href"), `${fronts.east.origin}/console`);
    assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
    assert.deepEqual(await roster(), [], "no agent of either gateway is shown");
    await shot("3-east-sign-in");
    const opened = context.waitForEvent("page");
    await link.click();
    const eastTab = await opened;
    eastTab.on("pageerror", (error) => pageErrors.push(`east tab: ${error.message}`));
    await eastTab.waitForLoadState("domcontentloaded");
    assert.equal(new URL(eastTab.url()).origin, fronts.east.origin, "the link opens EAST's own console");
    // EAST's own console is signed out too: its own sign-in state, with no strip.
    await eastTab.getByTestId("console-sign-in").waitFor();
    assert.equal(await eastTab.getByTestId("console-gateway-sign-in").count(), 0, "EAST's own page offers its own sign-in, not a listed gateway's");

    // 4. The person signs in at EAST's front in that tab: EAST's own console.
    await signInAt(eastTab, "east");
    await eastTab.goto(`${fronts.east.origin}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
    await eastTab.getByTestId("sidebar-agent:east-only").waitFor({ timeout: 30_000 });
    const eastOwnRoster = await roster(eastTab);
    assert.equal(await eastTab.getByTestId("console-gateway-strip").count(), 0, "EAST lists no gateway: its own console has no strip");
    await shot("4-east-own-console", eastTab);

    // 5. Back in the page, asked again: EAST is shown as its own console
    // shows it, and every request to it carried her EAST session.
    await page.bringToFront();
    const eastMark = fronts.east.mark();
    await signIn.getByRole("button", { name: "Try again" }).click();
    await page.getByTestId("sidebar-agent:east-only").waitFor({ timeout: 30_000 });
    assert.deepEqual(await roster(), eastOwnRoster, "the page shows EAST's agents as EAST's own console shows them");
    assert.notDeepEqual(eastOwnRoster, homeRoster, "EAST's agents are not HOME's");
    assert.equal(await page.getByTestId("console-gateway-east").getAttribute("aria-current"), "true");
    // The doors the console opens there, each answered readably.
    const toEast = () => fronts.east.since(eastMark).filter((record) => record.origin === fronts.home.origin && record.method !== "OPTIONS");
    for (const door of ["/console/experience", "/console/modules", "/console/rpc", "/console/timeline/stream"]) {
      await eventually(() => toEast().some((record) => record.path === door && record.status === 200 && record.allow_origin === fronts.home.origin),
        `EAST answers ${door} to the page`);
    }
    assert.deepEqual(toEast().filter((record) => record.session !== ADA).map((record) => `${record.method} ${record.path}`), [],
      "every request of the page to EAST carried her EAST session");
    await shot("5-east-in-page");

    // 6. A message sent from the page goes to EAST and not to HOME, and
    // while EAST is shown HOME is asked nothing.
    const homeMark = fronts.home.mark();
    const text = `A note for EAST ${Date.now()}`;
    const composer = page.getByTestId("chat-composer:planner").first();
    await composer.fill(text);
    await composer.press("Enter");
    await eventually(() => fakes.east.calls("meta/console/send").some((call) => JSON.stringify(call.params).includes(text)), "EAST gets the message");
    assert.equal(fakes.home.calls("meta/console/send").filter((call) => JSON.stringify(call.params).includes(text)).length, 0, "HOME gets no message");
    await page.waitForTimeout(1_500);
    assert.deepEqual(fronts.home.since(homeMark).map((record) => `${record.method} ${record.path}`), [], "while EAST is shown the page asks HOME nothing");

    // 7. The look is the page's: a choice made while EAST is shown is HOME's
    // too, and frames WEST's state.
    const lookBefore = await themeOf();
    await page.getByTestId("theme-toggle").click();
    await eventually(async () => (await themeOf()) !== lookBefore, "the look changes");
    const look = await themeOf();
    await page.getByTestId("console-gateway-home").click();
    await eventually(async () => JSON.stringify(await roster()) === JSON.stringify(homeRoster), "the page shows HOME's agents again");
    assert.equal(await themeOf(), look, "HOME is shown in the look chosen while EAST was shown");
    await eventually(async () => (await stripState("east")) === "signed_in", "the strip says she is signed in at EAST");
    assert.equal((await strip()).find((entry) => entry.id === "console-gateway-east").says, `${eastOwnRoster.length} agents`);
    await shot("6-home-again");

    // 8. WEST's refusal: the state says why and shows nothing of WEST.
    await page.getByTestId("console-gateway-west").click();
    const refused = page.getByTestId("console-reach-refused");
    await refused.waitFor();
    assert.equal(await refused.getAttribute("data-reason"), "access_control_off");
    assert.ok((await refused.innerText()).includes("West operations does not answer this console"));
    assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
    assert.equal(await page.locator(".console-gateway-state").getAttribute("data-cc-theme"), look, "the state is framed in the page's look");
    const fromWest = servers.west.seen.filter((record) => record.origin === fronts.home.origin && record.method !== "OPTIONS");
    assert.ok(fromWest.length > 0 && fromWest.every((record) => record.status === 403), `WEST refused every request of the page: ${JSON.stringify(fromWest)}`);
    await shot("7-west-refused");
    await page.getByTestId("console-gateway-home").click();
    await page.getByTestId("chat-composer:planner").first().waitFor();

    // 9. EAST's access control is switched off while the page shows EAST.
    // EAST ends the page's stream and refuses its reopening, and the page
    // says so because of that: it is switched off at a moment when the page
    // has asked EAST nothing for a while (its start there is over, and its
    // own reads of EAST are a quarter of a minute apart, the first that far
    // from the moment EAST was shown), and the page says so within seconds.
    const streamOf = (record) => record.path === "/console/timeline/stream";
    const fromThePage = (mark) => fronts.east.since(mark).filter((record) => record.origin === fronts.home.origin && record.method !== "OPTIONS");
    const shownMark = fronts.east.mark();
    await page.getByTestId("console-gateway-east").click();
    await page.getByTestId("sidebar-agent:east-only").waitFor({ timeout: 30_000 });
    await eventually(() => fromThePage(shownMark).some((record) => streamOf(record) && record.status === 200), "the page has a stream open at EAST");
    await quietFor(fronts.east, fronts.home.origin, 3_000, (ms) => page.waitForTimeout(ms));
    const offMark = fronts.east.mark();
    servers.east.switchAccess(false);
    const switchedOff = page.getByTestId("console-reach-refused");
    await switchedOff.waitFor({ timeout: 5_000 });
    assert.equal(await switchedOff.getAttribute("data-reason"), "access_control_off");
    assert.ok((await switchedOff.innerText()).includes("East operations does not answer this console"));
    assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
    const reopened = fromThePage(offMark).filter(streamOf);
    assert.ok(reopened.length > 0 && reopened.every((record) => record.status === 403 && record.allow_origin === fronts.home.origin),
      `the page opened its stream at EAST again, and EAST refused that readably: ${JSON.stringify(fromThePage(offMark))}`);
    await shot("8-east-switched-off");
    // Switched on again, EAST is shown once the person asks.
    servers.east.switchAccess(true);
    await switchedOff.getByRole("button", { name: "Try again" }).click();
    await page.getByTestId("sidebar-agent:east-only").waitFor({ timeout: 30_000 });
    assert.deepEqual(await roster(), eastOwnRoster, "the page shows EAST's agents again");
    await page.getByTestId("console-gateway-home").click();
    await page.getByTestId("chat-composer:planner").first().waitFor();

    // 10. No front was sent another front's cookie, and none a token from the browser.
    const all = Object.values(fronts);
    for (const front of all) {
      assert.equal(foreignCredentialFault(front, all.filter((item) => item !== front)), null, `${front.name}'s front`);
    }
    assert.ok(fronts.east.records.some((record) => record.origin === fronts.home.origin && record.cookies.includes(fronts.east.cookieName)),
      "EAST's front was asked from HOME's page with EAST's cookie");

    assert.deepEqual(pageErrors, [], "no page raised an error");
    process.stdout.write("browser listed gateways one page ok\n");
  } finally {
    if (browser) await browser.close();
    await Promise.all([...Object.values(fronts).map((front) => front.close()), ...Object.values(servers).map((server) => server.close())]);
  }
}

module.exports = {
  scenarios: [{ id: "listed-gateways-one-page", family: "console", backend: "mock", run: runListedGatewaysOnePage }],
  serveListedGateway, tokenFor,
};
if (require.main === module) {
  require("../scenario-registry.cjs").runScenarios(module.exports.scenarios).catch((error) => {
    process.stderr.write(`${error.stack || error.message}\n`);
    process.exit(1);
  });
}
