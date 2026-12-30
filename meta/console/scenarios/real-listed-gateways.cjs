"use strict";

// One console page over gateways that share nothing (contract v0.6.0,
// #/listed_gateways): three real gateways, each behind a sign-in front of
// its own, and one browser.
//
// HOME is the gateway the page is loaded from. Its console configuration
// lists two more: EAST, whose access control is on, and WEST, whose access
// control is off. EAST and WEST each list HOME's origin at launch
// (`console_allowed_origins`). The gateways do not speak to each other: the
// page asks each one from the browser.
//
// Each gateway stands behind a front, as a deployment's does. A front signs
// a person in, keeps a session cookie of its own, and turns that cookie into
// its gateway's sign-in token on every request it passes on; a request
// without a session is passed on without a token. The fronts have host names
// of one site (`home.gw.localhost`, `east.gw.localhost`, ...), so the browser
// sends a front its own cookie from another front's page and keeps each
// front's cookie from the others.
//
// What the rows show: the strip and what it says of each gateway; that the
// person signs in at EAST in EAST's own console, in a tab of its own; that
// the page then shows of EAST exactly what EAST's own console shows that
// person, and EAST's rules keep from the page what they keep from her (each
// of EAST's agents holds an earlier turn, made beside the page: she is read
// the one and nothing of the other); that a
// message sent from the page arrives at EAST as hers; that no front is sent
// another front's cookie, and none a token from the browser; that a gateway
// whose access control is off refuses the page; that a page of an origin
// EAST does not list reads nothing of EAST and changes nothing there; and
// that EAST, switched off by its administrator while the page shows it, ends
// the page's stream, refuses its reopening and is shown again once it is on.
//
// The gateways are the persistent gateway (the mcp_apps_gateway_fixture
// example, with its scripted model) started with no provider key. Each
// trusts a signing secret the harness makes at the start of the run
// (`crypto.randomBytes`), kept in memory and handed to that gateway in its
// start request alone; each front signs its sessions' tokens with its own
// gateway's secret. The person's address is synthetic, of example.test. No
// secret, session id or token is written to a file: the run looks for them
// (as text, base64 and base64url) in everything it keeps before it writes it.
//
// Run from this file, with the tree's built gateway fixture and console:
//   META_EXAMPLE_BIN_DIR=<dir of the prebuilt examples> node scenarios/real-listed-gateways.cjs

const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { randomBytes } = require("node:crypto");
const { spawn } = require("node:child_process");
const { setTimeout: delay } = require("node:timers/promises");
const { exampleBackendSpec } = require("../example-backend.cjs");
const { eventually } = require("../acceptance-runtime.cjs");
const { childEnvironment, mobToml, gatewayStdio, checkBook, stopChild } = require("./real-hosted-mobs.cjs");
const { signToken, holdersOf } = require("./real-hosted-mobs-caller-scope.cjs");

const consoleDir = path.join(__dirname, "..");
const repoRoot = path.resolve(consoleDir, "..");

/**
 * The person of the run, and the administrator EAST's access file names. No
 * page is the administrator's: the harness asks EAST as its administrator
 * beside the page, to read the frames EAST's rules keep from the person and
 * to switch EAST's access control off and on.
 */
const ADA = "ada@example.test";
const OWNER = "owner@example.test";

/** The site the fronts' host names share: one registrable domain under `localhost`. */
const SITE = "gw.localhost";

/**
 * The gateways. `listed` is how HOME's console file lists a gateway (HOME
 * itself is the page's own); `agents` are its members, `shown` those its
 * rules show ADA (all of them where no rule decides).
 */
const GATEWAYS = {
  home: { name: "home", title: "Home operations", mob: "listed-home", agents: ["home-planner"], shown: ["home-planner"] },
  east: {
    name: "east", title: "East operations", mob: "listed-east", listed: { id: "east", name: "East operations" },
    agents: ["east-visible", "east-hidden"], shown: ["east-visible"], access: "on",
  },
  west: {
    name: "west", title: "West operations", mob: "listed-west", listed: { id: "west", name: "West operations" },
    agents: ["west-agent"], shown: [], access: "off",
  },
};

/** The origin a browser knows a front by: its host name under the site, and its port. */
const originOf = (name, port) => `http://${name}.${SITE}:${port}`;

/** The session cookie of the front `name`. */
const cookieNameOf = (name) => `gw_${name}_session`;

/** The cookies of a request's `Cookie` header, by name. */
function parseCookies(header) {
  const cookies = new Map();
  if (typeof header !== "string") return cookies;
  for (const part of header.split(";")) {
    const at = part.indexOf("=");
    if (at <= 0) continue;
    const name = part.slice(0, at).trim();
    if (name && !cookies.has(name)) cookies.set(name, part.slice(at + 1).trim());
  }
  return cookies;
}

/**
 * EAST's access file: ADA views and messages the one agent `shown` names and
 * holds nothing on any other. The administrator is the file's required one.
 */
function accessToml(shown) {
  return [
    "enabled = true",
    `admins = [${JSON.stringify(OWNER)}]`,
    "",
    "[[rules]]",
    'id = "ada-works-with-the-agents-shown-to-her"',
    `subjects = [${JSON.stringify(ADA)}]`,
    'actions = ["agent.view", "agent.send"]',
    `agents = [${shown.map((name) => JSON.stringify(name)).join(", ")}]`,
    "",
  ].join("\n");
}

/** HOME's console file: its title, and the gateways it lists (`[[gateways]]`). */
function consoleToml(title, gateways) {
  const lines = [`title = ${JSON.stringify(title)}`, ""];
  for (const gateway of gateways) {
    lines.push("[[gateways]]", `id = ${JSON.stringify(gateway.id)}`, `name = ${JSON.stringify(gateway.name)}`,
      `base_url = ${JSON.stringify(gateway.base_url)}`, "");
  }
  return lines.join("\n");
}

/** Whether a request changes something, as a front judges it: any method but the three that read. */
const changes = (method) => !["GET", "HEAD", "OPTIONS"].includes(method);

/** Whether a roster key is the agent `name`: the name itself, or the name after a mob's or a kind's prefix. */
const keyNames = (key, name) => key === name || key.endsWith(`/${name}`) || key.endsWith(`:${name}`);

/** The key of the agent `name` among a roster's keys. */
const keyOf = (keys, name) => keys.find((key) => keyNames(key, name));

/** Whether `value` (frames, or a whole answer) holds a turn: the note it began with and what was answered. */
const holdsTurn = (value, turn) => {
  const text = JSON.stringify(value ?? null);
  return text.includes(turn.text) && text.includes(turn.answer);
};

/** Whether `value` holds anything of a turn: its note, or its answer. */
const holdsAnyOf = (value, turn) => {
  const text = JSON.stringify(value ?? null);
  return text.includes(turn.text) || text.includes(turn.answer);
};

/**
 * Why the keys of a roster are not exactly the agents `names`, or `null`
 * when they are: one key for each name, and no other key.
 */
function rosterFault(keys, names) {
  const unmatched = names.filter((name) => keys.filter((key) => keyNames(key, name)).length !== 1);
  if (unmatched.length > 0) return `no single row for ${unmatched.join(", ")} among ${JSON.stringify(keys)}`;
  if (keys.length !== names.length) return `${keys.length} rows for ${names.length} agents: ${JSON.stringify(keys)}`;
  return null;
}

/**
 * The sign-in front of one gateway.
 *
 * - `GET /__front/sign-in?as=<address>` signs the browser in: what the
 *   callback of an identity provider does. It sets the front's own session
 *   cookie, for the front's host alone.
 * - The console's page and its two assets come from `assetsDir`.
 * - Every other request goes to `upstream()`. A request with a session
 *   carries a token the front mints for the session's person (`mint`); one
 *   without goes on with none. The browser's cookies and any `Authorization`
 *   header of its own are not passed on. `Origin` is passed on, and the
 *   gateway's answer comes back with its headers as they are.
 * - A request that carries a session and changes something is admitted only
 *   from an origin of `admitted()`: the front's own, and the origins its
 *   gateway lists. Any other is answered 403 here and not passed on.
 * - `answersUnsignedItself(true)` makes the front answer a request without a
 *   session by itself, 401 with no cross-origin header: a front that does
 *   not know of the pages its gateway lists.
 *
 * `records` holds one entry per request that is not the sign-in or an asset:
 * what was asked and when (milliseconds since the front started), from which
 * origin, the names of the cookies it carried,
 * whether the browser sent an `Authorization` header, whose session it was,
 * whether it was passed on, and how it was answered. No cookie value and no
 * token is recorded.
 */
async function startFront({ name, assetsDir, upstream, mint, admitted }) {
  const cookieName = cookieNameOf(name);
  const sessions = new Map();
  const records = [];
  const started = Date.now();
  let unsignedAnsweredHere = false;
  const assets = new Map(assetsDir ? [
    ["/console", ["index.html", "text/html; charset=utf-8"]],
    ["/console/", ["index.html", "text/html; charset=utf-8"]],
    ["/console/assets/console-app.js", ["console-app.js", "text/javascript"]],
    ["/console/assets/console-app.css", ["console-app.css", "text/css"]],
  ].map(([url, [file, type]]) => [url, { type, bytes: fs.readFileSync(path.join(assetsDir, file)) }]) : []);
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, "http://front.test");
    const cookies = parseCookies(req.headers.cookie);
    const person = sessions.get(cookies.get(cookieName)) ?? null;
    if (req.method === "GET" && url.pathname === "/__front/sign-in") {
      const as = url.searchParams.get("as");
      if (!as) { res.writeHead(400); res.end(); return; }
      const session = randomBytes(18).toString("hex");
      sessions.set(session, as);
      res.writeHead(200, {
        "content-type": "text/html; charset=utf-8", "cache-control": "no-store",
        "set-cookie": `${cookieName}=${session}; Path=/; HttpOnly; SameSite=Lax`,
      });
      res.end(`<!doctype html><title>${name}</title><p data-testid="front-signed-in">Signed in at ${name}.</p>`);
      return;
    }
    const asset = req.method === "GET" ? assets.get(url.pathname) : undefined;
    if (asset) {
      res.writeHead(200, { "content-type": asset.type, "cache-control": "no-store" });
      res.end(asset.bytes);
      return;
    }
    const record = {
      seq: records.length, at_ms: Date.now() - started, front: name, method: req.method, path: url.pathname,
      origin: typeof req.headers.origin === "string" ? req.headers.origin : null,
      cookies: [...cookies.keys()].sort(), browser_authorization: typeof req.headers.authorization === "string",
      session: person, forwarded: false, refused_by_front: null, status: null, allow_origin: null,
    };
    records.push(record);
    const answerHere = (status, reason, body) => {
      record.refused_by_front = reason;
      record.status = status;
      req.resume();
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(body));
    };
    if (changes(req.method) && person && record.origin !== null && !admitted().includes(record.origin)) {
      answerHere(403, "origin", { error: "front_origin_refused" });
      return;
    }
    if (unsignedAnsweredHere && !person && req.method !== "OPTIONS") {
      answerHere(401, "no_session", { error: "front_sign_in_required" });
      return;
    }
    const base = upstream();
    if (!base) { answerHere(503, "no_gateway", { error: "front_has_no_gateway" }); return; }
    const target = new URL(req.url, base);
    const headers = { ...req.headers, host: target.host };
    delete headers.cookie;
    delete headers.authorization;
    if (person) headers.authorization = `Bearer ${mint(person)}`;
    record.forwarded = true;
    const outgoing = http.request(target, { method: req.method, headers }, (incoming) => {
      record.status = incoming.statusCode;
      const allowed = incoming.headers["access-control-allow-origin"];
      record.allow_origin = typeof allowed === "string" ? allowed : null;
      res.writeHead(incoming.statusCode, incoming.headers);
      // An event stream's answer is its headers first and its events later:
      // the page is told the stream is open before the first event.
      res.flushHeaders();
      incoming.on("error", (error) => res.destroy(error));
      res.on("close", () => incoming.destroy());
      incoming.pipe(res);
    });
    outgoing.on("error", () => { if (!res.headersSent) res.writeHead(502); res.end(); });
    req.pipe(outgoing);
  });
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
  const port = server.address().port;
  return {
    name, cookieName, port,
    /** The origin a browser knows the front by. */
    origin: originOf(name, port),
    /** The front's address for the harness itself, which resolves no name. */
    loopback: `http://127.0.0.1:${port}`,
    records,
    /** The ids of the front's sessions: looked for in what the run keeps. */
    sessionIds: () => [...sessions.keys()],
    answersUnsignedItself(on) { unsignedAnsweredHere = on; },
    mark: () => records.length,
    since: (mark) => records.slice(mark),
    /** Milliseconds since the front started: the clock its records are kept by. */
    clock: () => Date.now() - started,
    async close() {
      server.closeAllConnections?.();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

/**
 * Wait until `front` has been asked nothing from `origin` for `ms`: a page
 * of that origin has finished starting there, and asks again only on its
 * timers. `pause(ms)` waits that long. Answers how long the front had been
 * quiet when the wait ended; a page that goes on asking for `limitMs` is an
 * error that names what it asked last.
 */
async function quietFor(front, origin, ms, pause, limitMs = 60_000) {
  const began = front.clock();
  for (;;) {
    const last = front.records.filter((record) => record.origin === origin).at(-1);
    const idle = front.clock() - (last ? last.at_ms : 0);
    if (idle >= ms) return idle;
    if (front.clock() - began >= limitMs) {
      throw new Error(`${origin} went on asking for ${limitMs} ms, never quiet for ${ms} ms; last: ${last.method} ${last.path}`);
    }
    await pause(Math.min(ms - idle + 10, 250));
  }
}

/**
 * Why a front's records show a cookie or a token that is not the front's
 * own, or `null` when they show none: a cookie under another front's name,
 * or an `Authorization` header sent by the browser.
 */
function foreignCredentialFault(front, others) {
  const foreign = others.map((other) => other.cookieName);
  for (const record of front.records) {
    const carried = record.cookies.filter((cookie) => foreign.includes(cookie));
    if (carried.length > 0) return `request ${record.seq} (${record.method} ${record.path}) carried ${carried.join(", ")}`;
    if (record.browser_authorization) return `request ${record.seq} (${record.method} ${record.path}) carried an Authorization header from the browser`;
  }
  return null;
}

/** The rows of the result, in the order they run. */
const PLAN = [
  ["fixture:no-credential", "the gateways start with no provider key, each with a home directory of its own"],
  ["fixture:three-gateways", "HOME lists EAST and WEST, each of which lists HOME's origin; every gateway has its own mob, members, state and signing secret"],
  ["fixture:secrets-apart", "a sign-in token of one gateway is refused by the two others"],
  ["fixture:earlier-turns", "each of EAST's agents holds an earlier turn, made beside the page, and EAST reads its administrator both"],
  ["home:own-gateway", "signed in at HOME's front, the page shows HOME's agents and names the person"],
  ["home:strip", "the strip names HOME first, EAST as waiting for a sign-in and WEST as refusing while its access control is off"],
  ["east:front-answers-alone", "while EAST's front answers a request without a session by itself, with no cross-origin header, the page can only say that EAST cannot be read, and offers EAST's own console"],
  ["east:sign-in-state", "shown before a sign-in there, EAST is a sign-in state with a link to EAST's own console and nothing of EAST"],
  ["east:own-console", "the person signs in at EAST's front in a tab of its own, and EAST's own console shows her the agent EAST's rules show her and not the other"],
  ["east:shown", "back in the page, EAST shows exactly the agents its own console shows her, and names her"],
  ["east:rules-decide", "asked from the page with her EAST sign-in, EAST reads her the earlier turn of the agent its rules show her and no frame of the one they do not"],
  ["east:send", "a message sent from the page arrives at EAST as hers, its answer is shown, and HOME is asked nothing for it"],
  ["isolation:fronts", "no front was sent another front's cookie, and none a token from the browser"],
  ["isolation:home", "while EAST is shown HOME is asked nothing, and going back shows HOME's agents"],
  ["west:refused", "WEST, whose access control is off, answers the page the typed refusal, and shown it says so and nothing of WEST"],
  ["unlisted:read", "a page of an origin EAST does not list is shown nothing of EAST's answer to a read with her sign-in"],
  ["unlisted:write", "the same page's write with her sign-in is stopped by EAST's front and does not reach EAST"],
  ["unlisted:preflight", "the same page's request that needs the browser's permission is never sent: EAST gives none"],
  ["east:switched-off", "when EAST's administrator switches its access control off while EAST is shown, EAST ends the page's stream and refuses its reopening, the page says so and shows nothing of EAST, and shows EAST again once it is switched on"],
  ["fixture:secret-unretained", "no signing secret, session id or token is in anything the run keeps"],
];

async function runListedGateways() {
  assert(process.env.META_EXAMPLE_BIN_DIR, "Set META_EXAMPLE_BIN_DIR to the prebuilt native backend examples; this scenario never starts Cargo.");
  // Loaded here: the helpers above are used without a browser too.
  const { chromium } = require("playwright");
  const evidenceDir = path.join(process.env.META_BROWSER_EVIDENCE || path.join(consoleDir, "../output/playwright/console-acceptance"), "real-listed-gateways");
  fs.mkdirSync(evidenceDir, { recursive: true });
  const stateRoot = fs.mkdtempSync(path.join(os.tmpdir(), "meta-console-listed-gateways-"));
  const assetsDir = path.join(consoleDir, "dist");

  const book = checkBook(PLAN, []);
  const evidence = { origins: {}, experiences: {}, rosters: {}, answers: [] };
  /** Each gateway's process, stdio door, address, secret and log. */
  const running = {};
  const fronts = {};
  /** The server of the page of an origin no gateway lists. */
  let otherServer = null;
  let browser = null;
  let page = null;
  const pageErrors = [];

  /** A sign-in token of `name`'s gateway for `email`, as its front mints one per request. */
  const mintFor = (name) => (email) => signToken(running[name].secret, email, Math.floor(Date.now() / 1000), 120);
  /**
   * What must be in nothing the run keeps: the signing secrets, the fronts'
   * session ids, and the head every sign-in token begins with.
   */
  const unkept = () => [
    ...Object.values(running).map((gateway) => gateway.secret),
    ...Object.values(fronts).flatMap((front) => front.sessionIds()),
    signToken("any", ADA).split(".")[0],
  ];

  try {
    // -- the fronts first: their origins go into the gateways' launches ------
    for (const name of Object.keys(GATEWAYS)) {
      running[name] = { secret: randomBytes(32).toString("hex"), child: null, gateway: null, baseUrl: null, logs: "", env: null };
      fronts[name] = await startFront({
        name, assetsDir,
        upstream: () => running[name].baseUrl,
        mint: mintFor(name),
        // A front admits a session's writes from its own page, and from the
        // pages its gateway lists: HOME's page, for EAST and WEST.
        admitted: () => (name === "home" ? [fronts.home.origin] : [fronts[name].origin, fronts.home.origin]),
      });
      evidence.origins[name] = fronts[name].origin;
    }
    // A page of an origin no gateway lists, of the same site as the fronts.
    otherServer = http.createServer((req, res) => {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end("<!doctype html><title>another page</title><p>A page of an origin no gateway lists.</p>");
    });
    await new Promise((resolve, reject) => { otherServer.once("error", reject); otherServer.listen(0, "127.0.0.1", resolve); });
    const otherOrigin = originOf("other", otherServer.address().port);
    evidence.origins.other = otherOrigin;

    // -- the gateways ---------------------------------------------------------
    const start = async (name) => {
      const spec = GATEWAYS[name];
      const root = path.join(stateRoot, name);
      const home = path.join(root, "home");
      for (const dir of ["config", "state", "data", "cache", "tmp"]) fs.mkdirSync(path.join(home, dir), { recursive: true });
      const stateDir = path.join(root, "gateway-state");
      fs.mkdirSync(stateDir);
      const options = {
        auth_config: { provider: "jwt", shared_secret: running[name].secret, accounts: "personal", email_allowlist: [ADA, OWNER] },
      };
      if (name === "home") {
        const consolePath = path.join(root, "console.toml");
        fs.writeFileSync(consolePath, consoleToml(spec.title, ["east", "west"].map((listed) => ({
          ...GATEWAYS[listed].listed, base_url: fronts[listed].origin,
        }))));
        options.console_config_path = consolePath;
      } else {
        options.console_allowed_origins = [fronts.home.origin];
        const consolePath = path.join(root, "console.toml");
        fs.writeFileSync(consolePath, consoleToml(spec.title, []));
        options.console_config_path = consolePath;
      }
      if (spec.access === "on") {
        const accessPath = path.join(root, "access.toml");
        fs.writeFileSync(accessPath, accessToml(spec.shown));
        options.access_config_path = accessPath;
      }
      const env = childEnvironment(process.env, home);
      running[name].env = env;
      const backend = exampleBackendSpec(repoRoot, "mcp_apps_gateway_fixture");
      const child = spawn(backend.command, backend.args, { cwd: repoRoot, stdio: ["pipe", "pipe", "pipe"], env });
      running[name].child = child;
      for (const output of [child.stdout, child.stderr]) output.on("data", (chunk) => { running[name].logs = (running[name].logs + chunk).slice(-60_000); });
      const gateway = gatewayStdio(child);
      running[name].gateway = gateway;
      const init = await gateway.request("meta/init", { mob_config: mobToml(spec.mob), persistent_state: stateDir, runtime_options: options }, 120_000);
      assert.equal(typeof init.http_base_url, "string", `${name}: meta/init answers the gateway's address: ${JSON.stringify(Object.keys(init || {}))}`);
      running[name].baseUrl = init.http_base_url;
      for (const agent of spec.agents) await gateway.request("meta/spawn_member", { profile: "agent", meerkat_id: agent });
      await eventually(async () => {
        const ready = await gateway.request("meta/wait_ready", { timeout_ms: 1000 });
        return ready?.timeout === false && ready.ready?.length === spec.agents.length;
      }, `the members of ${name} finish their start`, 60_000);
    };
    await book.run("fixture:no-credential", async () => {
      for (const name of Object.keys(GATEWAYS)) await start(name);
      const variables = {};
      for (const name of Object.keys(GATEWAYS)) {
        const names = Object.keys(running[name].env).sort();
        assert.deepEqual(names.filter((variable) => /KEY|TOKEN|SECRET|CREDENTIAL/i.test(variable)), [], `${name}: no variable that names a key or a token`);
        variables[name] = names;
      }
      assert.equal(new Set(Object.values(running).map((gateway) => gateway.env.HOME)).size, 3, "each gateway's home is its own");
      return variables;
    });

    /** `path` of `name`'s gateway, asked beside the page with a token the harness signs for `email` with `secretOf`'s secret. */
    const direct = async (name, route, { email = ADA, secretOf = name, method = "GET", headers = {}, body } = {}) => {
      const token = signToken(running[secretOf].secret, email);
      const response = await fetch(`${running[name].baseUrl}${route}`, {
        method, headers: { authorization: `Bearer ${token}`, ...headers }, body,
      });
      return { status: response.status, headers: response.headers, json: await response.json().catch(() => null) };
    };
    /** The agents an experience document lists, by name. */
    const agentsOf = (document) => (document?.agent_sidebar?.live_snapshot?.agents ?? [])
      .filter((agent) => agent?.kind !== "module_agent")
      .map((agent) => agent.member_id ?? agent.identity ?? agent.agent_id).sort();
    /** A JSON-RPC request on `name`'s console door, beside the page, as ADA. */
    const directRpc = async (name, method, params, email = ADA) => (await direct(name, "/console/rpc", {
      email, method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
    })).json;
    /** The frames `name`'s gateway keeps of `identity`, as `email` is read them beside the page. */
    const framesOf = async (name, identity, email = ADA) =>
      (await directRpc(name, "meta/console/query_timeline", { identity, mode: "recent", limit: 200 }, email))?.result?.frames ?? [];

    await book.run("fixture:three-gateways", async () => {
      const read = {};
      for (const name of Object.keys(GATEWAYS)) {
        // A gateway's console lists a member a moment after the member is
        // ready: its document is read until it lists the agents it shows
        // the person, and the read that stands is judged below either way.
        const listedToHer = GATEWAYS[name].access === "on" ? GATEWAYS[name].shown : GATEWAYS[name].agents;
        const lists = async () => {
          const answered = await direct(name, "/console/experience");
          return answered.status === 200 && rosterFault(agentsOf(answered.json), listedToHer) === null ? answered : null;
        };
        const answer = await eventually(lists, `${name}'s experience lists the agents it shows her`, 30_000)
          .catch(() => direct(name, "/console/experience"));
        assert.equal(answer.status, 200, `${name}: its own caller reads its experience: HTTP ${answer.status}`);
        read[name] = {
          runtime_id: answer.json.runtime_id ?? null,
          gateways: answer.json.gateways ?? null,
          agents: agentsOf(answer.json),
          access: answer.json.access ?? null,
        };
      }
      evidence.experiences = read;
      assert.deepEqual(read.home.gateways, ["east", "west"].map((name) => ({ ...GATEWAYS[name].listed, base_url: fronts[name].origin })),
        "HOME's experience lists EAST and WEST by their fronts' origins");
      assert.equal(read.east.gateways, null, "EAST lists no gateway");
      assert.equal(read.west.gateways, null, "WEST lists no gateway");
      assert.equal(rosterFault(read.home.agents, GATEWAYS.home.agents), null);
      assert.equal(rosterFault(read.east.agents, GATEWAYS.east.shown), null, "EAST shows ADA the agents its rules show her");
      assert.equal(rosterFault(read.west.agents, GATEWAYS.west.agents), null);
      assert.equal(read.east.access?.enabled, true, "EAST's access control is on");
      assert.notEqual(read.west.access?.enabled, true, "WEST's access control is off");
      return read;
    });
    await book.run("fixture:secrets-apart", async () => {
      const statuses = {};
      for (const name of Object.keys(GATEWAYS)) {
        for (const signer of Object.keys(GATEWAYS)) {
          if (signer === name) continue;
          const answer = await direct(name, "/console/experience", { secretOf: signer });
          statuses[`${signer}->${name}`] = answer.status;
          assert.equal(answer.status, 401, `${name} refuses a token signed with ${signer}'s secret`);
        }
      }
      return statuses;
    });
    /** The earlier turn of each of EAST's agents, by agent: the note it was sent and what it answered. */
    const earlier = {};
    await book.run("fixture:earlier-turns", async () => {
      const kept = {};
      for (const agent of GATEWAYS.east.agents) {
        // Neither text names its agent: an answer that only spells the
        // agent's name back holds nothing of its turn.
        const turn = { text: `An earlier note ${randomBytes(8).toString("hex")}`, answer: `An earlier answer ${randomBytes(8).toString("hex")}.` };
        const planned = await fetch(`${running.east.baseUrl}/host/__fixture/model`, {
          method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ source: turn.answer, delay_ms: 0, chunk_chars: 1024 }),
        });
        assert.equal(planned.status, 200, `EAST's scripted model takes its plan: HTTP ${planned.status}`);
        await running.east.gateway.request("meta/send_message", { member_id: agent, message: turn.text });
        await eventually(async () => holdsTurn(await framesOf("east", agent, OWNER), turn),
          `EAST reads its administrator the earlier turn of ${agent}`, 60_000);
        earlier[agent] = turn;
        kept[agent] = (await framesOf("east", agent, OWNER)).length;
      }
      // Each agent's frames hold its own turn and nothing of the other's.
      for (const agent of GATEWAYS.east.agents) {
        const frames = await framesOf("east", agent, OWNER);
        for (const other of GATEWAYS.east.agents) {
          assert.equal(holdsAnyOf(frames, earlier[other]), other === agent, `${agent}'s frames and the earlier turn of ${other}`);
        }
      }
      return { frames_read_to_the_administrator: kept };
    });

    // -- the browser ----------------------------------------------------------
    // Chromium resolves every name under localhost to this host by itself;
    // the rule says so in so many words, whatever the build.
    browser = await chromium.launch({ headless: true, args: [`--host-resolver-rules=MAP *.${SITE} 127.0.0.1`] });
    const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
    page = await context.newPage();
    page.setDefaultTimeout(20_000);
    page.on("pageerror", (error) => pageErrors.push(error.message));
    const shot = (name, target = page) => target.screenshot({ path: path.join(evidenceDir, `${name}.png`) });
    /** The agents a page's roster shows, by name. */
    const rosterOf = async (target = page) => (await target.evaluate(() =>
      [...document.querySelectorAll('[data-testid^="sidebar-agent:"]')].map((node) => node.getAttribute("data-testid"))))
      .map((id) => id.slice("sidebar-agent:".length)).sort();
    const stripEntry = (id) => page.getByTestId(`console-gateway-${id}`);
    const stripState = (id) => stripEntry(id).getAttribute("data-state");
    /** The strip as the page shows it: each entry's name, what it says of the gateway, and whether it is the one shown. */
    const stripEntries = () => page.evaluate(() => [...document.querySelectorAll('[data-testid="console-gateway-strip"] button')].map((node) => ({
      id: node.getAttribute("data-testid"),
      name: node.querySelector(".meta-gateway-strip__name")?.textContent ?? null,
      says: node.querySelector(".meta-gateway-strip__state")?.textContent ?? null,
      current: node.getAttribute("aria-current"),
    })));
    /** The page's own fetch of `url`, with the browser's credentials: what a page of its origin is shown. */
    const pageFetch = (target, url, init = {}) => target.evaluate(async ([address, options]) => {
      try {
        const response = await fetch(address, { credentials: "include", ...options });
        const text = await response.text();
        let json = null;
        try { json = JSON.parse(text); } catch { /* not JSON */ }
        return { shown: true, status: response.status, json };
      } catch (error) {
        return { shown: false, error: String((error && error.message) || error) };
      }
    }, [url, init]);

    await book.run("home:own-gateway", async () => {
      await page.goto(`${fronts.home.origin}/__front/sign-in?as=${encodeURIComponent(ADA)}`, { waitUntil: "domcontentloaded" });
      await page.getByTestId("front-signed-in").waitFor();
      await page.goto(`${fronts.home.origin}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
      await eventually(async () => rosterFault(await rosterOf(), GATEWAYS.home.agents) === null, "the page lists HOME's agents", 30_000);
      const chip = await page.getByTestId("identity-chip").innerText();
      assert(chip.toLowerCase().includes("ada"), `the page names the person at HOME: ${chip}`);
      evidence.rosters.home = await rosterOf();
      await shot("1-home");
      return { agents: evidence.rosters.home, chip };
    });

    await book.run("home:strip", async () => {
      await page.getByTestId("console-gateway-strip").waitFor();
      await eventually(async () => (await stripState("east")) === "sign_in" && (await stripState("west")) === "refused",
        "the strip says what the page knows of EAST and WEST", 30_000);
      const entries = await stripEntries();
      assert.deepEqual(entries, [
        { id: "console-gateway-home", name: GATEWAYS.home.title, says: null, current: "true" },
        { id: "console-gateway-east", name: GATEWAYS.east.title, says: "Sign in", current: null },
        { id: "console-gateway-west", name: GATEWAYS.west.title, says: "Access control is off there", current: null },
      ]);
      // What EAST answered the page so far: its own 401, with the headers
      // that let the page read it. No session of EAST exists yet.
      const asked = fronts.east.records.filter((record) => record.path === "/console/experience" && record.origin === fronts.home.origin);
      assert(asked.length > 0, "the page asked EAST for its experience");
      assert(asked.every((record) => record.session === null && record.forwarded && record.status === 401 && record.allow_origin === fronts.home.origin),
        `EAST's own 401 came back with the cross-origin headers: ${JSON.stringify(asked)}`);
      await shot("2-strip");
      return entries;
    });

    await book.run("east:front-answers-alone", async () => {
      fronts.east.answersUnsignedItself(true);
      try {
        await page.reload({ waitUntil: "domcontentloaded" });
        await page.getByTestId("console-gateway-strip").waitFor();
        await eventually(async () => (await stripState("east")) === "unreachable", "the strip says EAST cannot be read", 30_000);
        assert.equal((await stripEntries()).find((entry) => entry.id === "console-gateway-east")?.says, "Cannot be read");
        await stripEntry("east").click();
        const state = page.getByTestId("console-gateway-unread");
        await state.waitFor();
        assert((await state.innerText()).includes(`${GATEWAYS.east.title} cannot be read from this console`));
        assert.equal(await page.getByTestId("console-gateway-open").getAttribute("href"), `${fronts.east.origin}/console`);
        assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
        await page.getByTestId("console-gateway-strip").waitFor();
        await shot("3-east-cannot-be-read");
      } finally {
        fronts.east.answersUnsignedItself(false);
      }
      return { answered_by_front: fronts.east.records.filter((record) => record.refused_by_front === "no_session").length };
    });

    let eastTab = null;
    await book.run("east:sign-in-state", async () => {
      // The front passes a request without a session on again: asked again,
      // EAST's own 401 tells the page that a sign-in is needed.
      await page.getByTestId("console-gateway-unread").getByRole("button", { name: "Try again" }).click();
      const state = page.getByTestId("console-sign-in");
      await state.waitFor();
      assert((await state.innerText()).includes(`Sign in at ${GATEWAYS.east.title}`));
      const link = page.getByTestId("console-gateway-sign-in");
      assert.equal(await link.getAttribute("href"), `${fronts.east.origin}/console`);
      assert.equal(await link.getAttribute("target"), "_blank");
      assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
      assert.deepEqual(await rosterOf(), [], "no agent of either gateway is shown");
      await shot("4-east-sign-in");
      const opened = context.waitForEvent("page");
      await link.click();
      eastTab = await opened;
      eastTab.on("pageerror", (error) => pageErrors.push(`east tab: ${error.message}`));
      await eastTab.waitForLoadState("domcontentloaded");
      assert.equal(new URL(eastTab.url()).origin, fronts.east.origin, "the link opens EAST's own console");
      return { opened: eastTab.url() };
    });

    await book.run("east:own-console", async () => {
      // The harness plays the identity provider: EAST's front signs her in.
      await eastTab.goto(`${fronts.east.origin}/__front/sign-in?as=${encodeURIComponent(ADA)}`, { waitUntil: "domcontentloaded" });
      await eastTab.getByTestId("front-signed-in").waitFor();
      await eastTab.goto(`${fronts.east.origin}/console`, { waitUntil: "domcontentloaded", timeout: 30_000 });
      await eventually(async () => (await rosterOf(eastTab)).length > 0, "EAST's own console lists agents", 30_000);
      evidence.rosters.east_own_console = await rosterOf(eastTab);
      assert.equal(rosterFault(evidence.rosters.east_own_console, GATEWAYS.east.shown), null, "EAST's own console shows her the agent its rules show her, and not the other");
      await shot("5-east-own-console", eastTab);
      return evidence.rosters.east_own_console;
    });

    await book.run("east:shown", async () => {
      await page.bringToFront();
      await page.getByTestId("console-sign-in").getByRole("button", { name: "Try again" }).click();
      await eventually(async () => JSON.stringify(await rosterOf()) === JSON.stringify(evidence.rosters.east_own_console),
        "the page shows EAST's agents as EAST's own console shows them", 30_000);
      evidence.rosters.east_in_page = await rosterOf();
      assert.equal(await stripEntry("east").getAttribute("aria-current"), "true");
      const chip = await page.getByTestId("identity-chip").innerText();
      assert(chip.toLowerCase().includes("ada"), `the page names the person at EAST: ${chip}`);
      const whoami = await pageFetch(page, `${fronts.east.origin}/console/rpc`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "meta/console/whoami", params: {} }),
      });
      assert.equal(whoami.shown, true, `the page is shown EAST's answer: ${JSON.stringify(whoami)}`);
      assert.equal(whoami.json?.result?.actor?.principal, ADA, `EAST names her as the caller: ${JSON.stringify(whoami.json)}`);
      await shot("6-east-in-page");
      return { agents: evidence.rosters.east_in_page, chip, actor: whoami.json.result.actor };
    });

    await book.run("east:rules-decide", async () => {
      const frames = (identity) => pageFetch(page, `${fronts.east.origin}/console/rpc`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "meta/console/query_timeline", params: { identity, mode: "recent", limit: 200 } }),
      });
      const [shown] = GATEWAYS.east.shown;
      const hidden = GATEWAYS.east.agents.find((name) => !GATEWAYS.east.shown.includes(name));
      const granted = await frames(shown);
      const withheld = await frames(hidden);
      evidence.answers.push({ row: "east:rules-decide", granted, withheld });
      // The agent EAST's rules show her: her page is read its earlier turn.
      assert(granted.shown && Array.isArray(granted.json?.result?.frames), `EAST reads her the frames of ${shown}: ${JSON.stringify(granted).slice(0, 2_000)}`);
      assert(holdsTurn(granted.json.result.frames, earlier[shown]), `the frames EAST reads her of ${shown} hold its earlier turn`);
      // The agent they do not: EAST answers her page (an answer the page is
      // shown, whatever its form), with no frame, and with nothing of the
      // turn EAST keeps of that agent, nor of the other's under its name.
      assert.equal(withheld.shown, true, `the page is shown EAST's answer for ${hidden}: ${JSON.stringify(withheld).slice(0, 2_000)}`);
      assert.deepEqual(withheld.json?.result?.frames ?? [], [], `EAST reads her no frame of ${hidden}`);
      for (const agent of GATEWAYS.east.agents) {
        assert.equal(holdsAnyOf(withheld, earlier[agent]), false, `EAST's answer for ${hidden} holds nothing of the earlier turn of ${agent}`);
      }
      // The turn is there to keep from her: EAST reads it to its administrator, beside the page.
      const kept = await framesOf("east", hidden, OWNER);
      assert(holdsTurn(kept, earlier[hidden]), `EAST keeps the earlier turn of ${hidden}, and reads it to its administrator`);
      // Asked beside the page as her, EAST decides the same: the rules are EAST's, whatever page asks.
      const beside = await directRpc("east", "meta/console/query_timeline", { identity: hidden, mode: "recent", limit: 200 });
      assert.deepEqual(beside?.result?.frames ?? [], [], `asked beside the page as her, EAST reads no frame of ${hidden}`);
      assert.equal(holdsAnyOf(beside, earlier[hidden]), false);
      return {
        granted: { frames: granted.json.result.frames.length },
        withheld: { status: withheld.status, error: withheld.json?.error ?? null, frames: 0 },
        kept_for_the_administrator: kept.length,
      };
    });

    let homeMark = null;
    await book.run("east:send", async () => {
      const [agent] = GATEWAYS.east.shown;
      const text = `A note for ${agent} ${randomBytes(6).toString("hex")}`;
      const answer = `East answers ${randomBytes(6).toString("hex")}.`;
      const planned = await fetch(`${running.east.baseUrl}/host/__fixture/model`, {
        method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ source: answer, delay_ms: 0, chunk_chars: 1024 }),
      });
      assert.equal(planned.status, 200, `EAST's scripted model takes its plan: HTTP ${planned.status}`);
      homeMark = fronts.home.mark();
      const key = keyOf(await rosterOf(), agent);
      assert(key, `the page lists ${agent}`);
      await page.getByTestId(`sidebar-agent:${key}`).click();
      const pane = page.getByTestId(`chat-pane:${key}`);
      await pane.waitFor({ timeout: 15_000 });
      const composer = page.getByTestId(`chat-composer:${key}`);
      await composer.fill(text);
      await composer.press("Enter");
      await eventually(async () => (await pane.innerText()).includes(answer), "the agent's answer is shown in the page", 60_000);
      // At EAST, beside the page: the message is hers, and EAST's model was asked it.
      const kept = await directRpc("east", "meta/console/query_timeline", { identity: agent, mode: "recent", limit: 200 });
      const sent = (kept?.result?.frames ?? []).filter((frame) => JSON.stringify(frame).includes(text));
      assert(sent.length > 0, "EAST keeps a frame of the message");
      assert(sent.some((frame) => JSON.stringify(frame).includes(ADA)), `EAST's frame of the message names her as its sender: ${JSON.stringify(sent).slice(0, 2_000)}`);
      const asked = await (await fetch(`${running.east.baseUrl}/host/__fixture/requests`)).json();
      assert(JSON.stringify(asked).includes(text), "EAST's model was asked the message");
      // HOME: neither its front nor its model saw the message.
      const homeModel = await (await fetch(`${running.home.baseUrl}/host/__fixture/requests`)).json();
      assert(!JSON.stringify(homeModel).includes(text), "HOME's model was not asked the message");
      const homeKept = await directRpc("home", "meta/console/query_timeline", { identity: GATEWAYS.home.agents[0], mode: "recent", limit: 200 });
      assert(!JSON.stringify(homeKept?.result ?? null).includes(text), "HOME keeps no frame of the message");
      await shot("7-east-answered");
      return { text, answer, frames_at_east: sent.length };
    });

    await book.run("isolation:fronts", async () => {
      const all = Object.values(fronts);
      const faults = {};
      for (const front of all) {
        faults[front.name] = foreignCredentialFault(front, all.filter((item) => item !== front));
        assert.equal(faults[front.name], null, `${front.name}'s front: ${faults[front.name]}`);
      }
      // The rows above are not empty-handed: EAST's front was asked with her
      // EAST session from HOME's page, and each front saw its own cookie.
      assert(fronts.east.records.some((record) => record.origin === fronts.home.origin && record.session === ADA && record.cookies.includes(fronts.east.cookieName)),
        "EAST's front was asked from HOME's page with her EAST session");
      assert(fronts.home.records.some((record) => record.session === ADA && record.cookies.includes(fronts.home.cookieName)),
        "HOME's front was asked with her HOME session");
      return { requests: Object.fromEntries(all.map((front) => [front.name, front.records.length])) };
    });

    await book.run("isolation:home", async () => {
      await delay(2_000);
      const since = fronts.home.since(homeMark);
      assert.deepEqual(since.map((record) => `${record.method} ${record.path}`), [], "while EAST is shown the page asks HOME nothing");
      await stripEntry("home").click();
      await eventually(async () => JSON.stringify(await rosterOf()) === JSON.stringify(evidence.rosters.home), "the page shows HOME's agents again", 30_000);
      assert.equal(await stripEntry("home").getAttribute("aria-current"), "true");
      await eventually(async () => (await stripState("east")) === "signed_in", "the strip says she is signed in at EAST", 30_000);
      assert.equal((await stripEntries()).find((entry) => entry.id === "console-gateway-east")?.says,
        GATEWAYS.east.shown.length === 1 ? "1 agent" : `${GATEWAYS.east.shown.length} agents`);
      return { home_agents: await rosterOf() };
    });

    await book.run("west:refused", async () => {
      const answered = await pageFetch(page, `${fronts.west.origin}/console/experience`);
      evidence.answers.push({ row: "west:refused", answered });
      assert.deepEqual({ shown: answered.shown, status: answered.status, error: answered.json?.error, reason: answered.json?.reason },
        { shown: true, status: 403, error: "remote_reach_refused", reason: "access_control_off" }, "WEST answers the page the typed refusal");
      const asked = fronts.west.records.filter((record) => record.origin === fronts.home.origin && record.method !== "OPTIONS");
      assert(asked.length > 0 && asked.every((record) => record.status === 403 && record.allow_origin === fronts.home.origin),
        `every request of the page was refused by WEST, readably: ${JSON.stringify(asked)}`);
      await stripEntry("west").click();
      const state = page.getByTestId("console-reach-refused");
      await state.waitFor();
      assert.equal(await state.getAttribute("data-reason"), "access_control_off");
      assert((await state.innerText()).includes(`${GATEWAYS.west.title} does not answer this console`));
      assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
      assert.deepEqual(await rosterOf(), [], "no agent of WEST is shown");
      await shot("8-west-refused");
      await stripEntry("home").click();
      await eventually(async () => JSON.stringify(await rosterOf()) === JSON.stringify(evidence.rosters.home), "the page shows HOME's agents again", 30_000);
      return { requests_refused: asked.length };
    });

    // -- a page of an origin EAST does not list, in the same browser ---------
    const stranger = await context.newPage();
    stranger.on("pageerror", (error) => pageErrors.push(`other page: ${error.message}`));
    await stranger.goto(`${otherOrigin}/`, { waitUntil: "domcontentloaded" });
    await book.run("unlisted:read", async () => {
      const mark = fronts.east.mark();
      const answered = await pageFetch(stranger, `${fronts.east.origin}/console/experience`);
      evidence.answers.push({ row: "unlisted:read", answered });
      assert.equal(answered.shown, false, `the page is shown nothing: ${JSON.stringify(answered)}`);
      // The browser did ask, with her session (the fronts are one site), and
      // EAST answered as it answers a request that names no listed origin:
      // without a header that would show the answer to that page.
      const asked = fronts.east.since(mark).filter((record) => record.path === "/console/experience");
      assert.equal(asked.length, 1, JSON.stringify(asked));
      assert.deepEqual({ origin: asked[0].origin, session: asked[0].session, forwarded: asked[0].forwarded, status: asked[0].status, allow_origin: asked[0].allow_origin },
        { origin: otherOrigin, session: ADA, forwarded: true, status: 200, allow_origin: null });
      return asked[0];
    });
    await book.run("unlisted:write", async () => {
      const mark = fronts.east.mark();
      const before = await directRpc("east", "meta/console/query_timeline", { identity: GATEWAYS.east.shown[0], mode: "recent", limit: 200 });
      const text = `A write from another page ${randomBytes(6).toString("hex")}`;
      // A request a browser sends without asking first: a plain-text body.
      const answered = await pageFetch(stranger, `${fronts.east.origin}/console/send`, {
        method: "POST", headers: { "content-type": "text/plain" }, body: JSON.stringify({ identity: GATEWAYS.east.shown[0], text }),
      });
      evidence.answers.push({ row: "unlisted:write", answered });
      assert.equal(answered.shown, false, `the page is shown nothing: ${JSON.stringify(answered)}`);
      const asked = fronts.east.since(mark);
      assert.equal(asked.length, 1, JSON.stringify(asked));
      assert.deepEqual({ method: asked[0].method, origin: asked[0].origin, session: asked[0].session, refused_by_front: asked[0].refused_by_front, forwarded: asked[0].forwarded, status: asked[0].status },
        { method: "POST", origin: otherOrigin, session: ADA, refused_by_front: "origin", forwarded: false, status: 403 });
      const after = await directRpc("east", "meta/console/query_timeline", { identity: GATEWAYS.east.shown[0], mode: "recent", limit: 200 });
      assert.equal(after?.result?.frames?.length, before?.result?.frames?.length, "EAST keeps no new frame");
      assert(!JSON.stringify(after?.result ?? null).includes(text), "EAST holds nothing of the write");
      return asked[0];
    });
    await book.run("unlisted:preflight", async () => {
      const mark = fronts.east.mark();
      const answered = await pageFetch(stranger, `${fronts.east.origin}/console/rpc`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "meta/console/whoami", params: {} }),
      });
      evidence.answers.push({ row: "unlisted:preflight", answered });
      assert.equal(answered.shown, false, `the page is shown nothing: ${JSON.stringify(answered)}`);
      const asked = fronts.east.since(mark);
      assert.deepEqual(asked.map((record) => ({ method: record.method, origin: record.origin, session: record.session, allow_origin: record.allow_origin })),
        [{ method: "OPTIONS", origin: otherOrigin, session: null, allow_origin: null }],
        "the browser asked EAST's permission, got none, and sent nothing else");
      return asked[0];
    });
    await stranger.close();

    await book.run("east:switched-off", async () => {
      const listedName = GATEWAYS.east.listed.name;
      const streamOf = (record) => record.origin === fronts.home.origin && record.path === "/console/timeline/stream";
      /** EAST's administrator switches EAST's access control, beside the page, as its console's own editor does. */
      const switchAccess = async (enabled) => {
        const read = await directRpc("east", "meta/access/get", {}, OWNER);
        assert(typeof read?.result?.owner_instance === "string" && Number.isInteger(read.result.revision),
          `EAST reads its administrator its access configuration: ${JSON.stringify(read?.error ?? Object.keys(read?.result ?? {}))}`);
        const switched = await directRpc("east", "meta/access/enable", {
          checked_v1: { enabled, owner_instance: read.result.owner_instance, expected_revision: read.result.revision },
        }, OWNER);
        assert(Number.isInteger(switched?.result?.revision), `EAST takes its administrator's switch to ${enabled}: ${JSON.stringify(switched)}`);
        return switched.result.revision;
      };
      // EAST is shown again, with a stream of the page open there.
      const shownMark = fronts.east.mark();
      await stripEntry("east").click();
      await eventually(async () => JSON.stringify(await rosterOf()) === JSON.stringify(evidence.rosters.east_in_page), "the page shows EAST's agents again", 30_000);
      await eventually(() => fronts.east.since(shownMark).some((record) => streamOf(record) && record.status === 200), "the page has a stream open at EAST", 30_000);
      // EAST is switched off at a moment when the page has asked it nothing
      // for a while: its start there is over, and its own reads of EAST are
      // a quarter of a minute apart, the first that far from the moment EAST
      // was shown. What the page does in the next seconds, it does because
      // EAST ended its stream.
      await quietFor(fronts.east, fronts.home.origin, 3_000, delay);

      const offMark = fronts.east.mark();
      const revisionOff = await switchAccess(false);
      // EAST ends the stream and refuses its reopening; the page says so,
      // and shows nothing of EAST.
      const state = page.getByTestId("console-reach-refused");
      await state.waitFor({ timeout: 5_000 });
      const reopened = fronts.east.since(offMark).filter(streamOf);
      assert(reopened.length > 0, "the page opened its stream at EAST again after EAST ended it");
      assert(reopened.every((record) => record.status === 403 && record.allow_origin === fronts.home.origin),
        `EAST refused each reopening of the stream, readably: ${JSON.stringify(reopened)}`);
      assert.equal(await state.getAttribute("data-reason"), "access_control_off");
      assert((await state.innerText()).includes(`${listedName} does not answer this console`));
      assert.equal(await page.getByTestId("meerkat-console").count(), 0, "nothing of a console is shown");
      assert.deepEqual(await rosterOf(), [], "no agent of EAST is shown");
      const answered = await pageFetch(page, `${fronts.east.origin}/console/experience`);
      evidence.answers.push({ row: "east:switched-off", answered });
      assert.deepEqual({ shown: answered.shown, status: answered.status, error: answered.json?.error, reason: answered.json?.reason },
        { shown: true, status: 403, error: "remote_reach_refused", reason: "access_control_off" }, "EAST answers the page the typed refusal");
      await shot("9-east-switched-off");

      // Switched on again, EAST is shown once the person asks.
      const revisionOn = await switchAccess(true);
      await state.getByRole("button", { name: "Try again" }).click();
      await eventually(async () => JSON.stringify(await rosterOf()) === JSON.stringify(evidence.rosters.east_in_page), "the page shows EAST's agents once its access control is on again", 30_000);
      assert.equal(await page.getByTestId("console-reach-refused").count(), 0);
      await stripEntry("home").click();
      await eventually(async () => JSON.stringify(await rosterOf()) === JSON.stringify(evidence.rosters.home), "the page shows HOME's agents again", 30_000);
      return { stream_reopenings_refused: reopened.length, revisions: { off: revisionOff, on: revisionOn } };
    });

    await book.run("fixture:secret-unretained", async () => {
      const secrets = unkept();
      const kept = {
        result: JSON.stringify({ rows: book.rows, evidence }),
        ...Object.fromEntries(Object.values(fronts).map((front) => [`front:${front.name}`, JSON.stringify(front.records)])),
        ...Object.fromEntries(Object.entries(running).map(([name, gateway]) => [`log:${name}`, gateway.logs])),
      };
      const holders = holdersOf(kept, secrets);
      assert.deepEqual(holders, [], "what the run keeps holds no secret, session id or token");
      return { looked_in: Object.keys(kept).sort(), secrets: secrets.length };
    });

    assert.deepEqual(book.failed(), [], `every row passed; the parts: ${JSON.stringify(book.sections)}`);
    assert.deepEqual(pageErrors, [], "no page raised an error");
    assert.deepEqual(book.rows.filter((row) => row.verdict === "not reached").map((row) => row.id), [], "every row ran");
    process.stdout.write("browser real listed gateways ok\n");
  } catch (error) {
    if (page && !page.isClosed()) await page.screenshot({ path: path.join(evidenceDir, "failure.png"), fullPage: true }).catch(() => {});
    throw error;
  } finally {
    const secrets = unkept();
    const texts = {
      "result.json": JSON.stringify({ scenario: "real-listed-gateways", rows: book.rows, page_errors: pageErrors, evidence }, null, 2),
      ...Object.fromEntries(Object.values(fronts).map((front) => [`front-${front.name}.json`, JSON.stringify(front.records, null, 2)])),
      ...Object.fromEntries(Object.entries(running).map(([name, gateway]) => [`gateway-${name}.log`, gateway.logs])),
    };
    // A text that holds a secret is not written: its name is, in result.json.
    const withheld = holdersOf(texts, secrets);
    for (const [name, text] of Object.entries(texts)) {
      if (!withheld.includes(name)) fs.writeFileSync(path.join(evidenceDir, name), text);
    }
    if (withheld.length > 0) fs.writeFileSync(path.join(evidenceDir, "withheld.json"), JSON.stringify(withheld));
    const closed = await Promise.allSettled([
      browser?.close(),
      ...Object.values(fronts).map((front) => front.close()),
      otherServer ? new Promise((resolve) => { otherServer.closeAllConnections?.(); otherServer.close(resolve); }) : undefined,
      ...Object.values(running).map((gateway) => stopChild(gateway.child)),
    ]);
    fs.rmSync(stateRoot, { recursive: true, force: true });
    const failures = closed.filter((item) => item.status === "rejected").map((item) => item.reason);
    if (failures.length) throw new AggregateError(failures, "real listed gateways teardown failed");
  }
}

module.exports = {
  scenarios: [{ id: "real-listed-gateways", family: "console", backend: "real", run: runListedGateways }],
  PLAN, GATEWAYS, ADA, OWNER, SITE,
  originOf, cookieNameOf, parseCookies, accessToml, consoleToml, changes, keyNames, keyOf, holdsTurn, holdsAnyOf, rosterFault, startFront, quietFor, foreignCredentialFault,
};
if (require.main === module) {
  require("../scenario-registry.cjs").runScenarios(module.exports.scenarios).catch((error) => {
    process.stderr.write(`${error.stack || error.message}\n`);
    process.exit(1);
  });
}
