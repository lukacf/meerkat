/**
 * The near-compaction switch through the SDK, against a real `rkat-rpc`.
 *
 * A session whose context nears a compaction is told once, by a system
 * notice that names the `memory_handover` tool. An operator with no Rust host
 * of their own switches that notice off through this SDK alone: `patchConfig`
 * writes `compaction.near_notice = false` into the realm's configuration, and
 * a session of the realm is then told nothing while it is still offered the
 * tool. A realm that states nothing is told as before.
 *
 * The rows start the built `rkat-rpc` over a state root of their own. The
 * model is scripted: a chat-completions server inside the test, declared to
 * the realm as a self-hosted model, answers every request with one sentence
 * and reports an input size close to the realm's compaction threshold. No
 * provider is called and no key is read.
 *
 * The binary is the caller's, built from this tree and named exactly. It is
 * the `rkat-rpc` the suite's other scripted-model rows drive, taken by the
 * name those rows gave it, `MEERKAT_SKILL_RESOURCES_RPC`: one built binary
 * serves both, and a lane that names it runs both. `MEERKAT_BIN_PATH` is not
 * read here: the client under test reads it wherever a row gives it no
 * binary, so a lane that names it for the whole suite changes what other
 * rows start. Without the name the rows are skipped with their reason; with
 * `MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS=1` they fail instead.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { accessSync, constants, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

import { MeerkatClient } from "../dist/index.js";

const RPC = "MEERKAT_SKILL_RESOURCES_RPC";
const REQUIRE = "MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS";

const MODEL = "scripted-model";
const HANDOVER_TOOL = "memory_handover";
// The first words of the notice a session is given when a compaction is near.
const NOTICE = "Your context is close to being compacted";
// The realm's compaction threshold, and the input size the scripted model
// reports for every request: past three quarters of the threshold, where a
// session is told, and short of the threshold, where it would compact.
const THRESHOLD_TOKENS = 100_000;
const NEAR_TOKENS = 80_000;
const TURN_MILLISECONDS = 120_000;

// Names a child process must not inherit: a provider key would give the
// session a second route, and the rows prove the scripted one.
const PROVIDER_KEYS = [
  "ANTHROPIC_API_KEY",
  "RKAT_ANTHROPIC_API_KEY",
  "OPENAI_API_KEY",
  "RKAT_OPENAI_API_KEY",
  "GEMINI_API_KEY",
  "RKAT_GEMINI_API_KEY",
  "GOOGLE_API_KEY",
  "RKAT_TEST_CLIENT",
];

const binary = process.env[RPC]?.trim() ?? "";
const notRun = binary
  ? false
  : `NOT RUN, so these rows cover nothing here: they need rkat-rpc built from this tree, named by ${RPC}`;
const required = process.env[REQUIRE]?.trim() === "1";
const options = { skip: notRun && !required ? notRun : false };

const sse = (value) => `data: ${JSON.stringify(value)}\n\n`;

/**
 * An OpenAI-compatible chat-completions server with a scripted model. Every
 * request is answered with one sentence, and its usage reports `NEAR_TOKENS`
 * input tokens. Each request is kept as it was received.
 */
async function scriptedChat() {
  const requests = [];
  const answer =
    sse({ choices: [{ delta: { content: "Done." }, finish_reason: null }] }) +
    sse({ choices: [{ delta: {}, finish_reason: "stop" }] }) +
    sse({ choices: [], usage: { prompt_tokens: NEAR_TOKENS, completion_tokens: 5 } }) +
    "data: [DONE]\n\n";
  const server = http.createServer((request, response) => {
    const body = [];
    request.on("data", (chunk) => body.push(chunk));
    request.on("end", () => {
      requests.push(JSON.parse(Buffer.concat(body).toString("utf8")));
      response.writeHead(200, {
        "content-type": "text/event-stream",
        "content-length": Buffer.byteLength(answer),
        connection: "close",
      });
      response.end(answer);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    requests,
    port: server.address().port,
    /** The tool names the model was offered in the request of that index. */
    offered: (request) => (requests[request].tools ?? []).map((tool) => tool.function.name),
    /** How often the request of that index holds the notice. */
    notices: (request) =>
      JSON.stringify(requests[request].messages ?? []).split(NOTICE).length - 1,
    stop: () =>
      new Promise((resolve) => {
        server.close(resolve);
        server.closeAllConnections();
      }),
  };
}

/** The realm's route to the scripted model: test scaffolding only. */
const scriptedModel = (realm, port) => ({
  self_hosted: {
    servers: { scripted: { base_url: `http://127.0.0.1:${port}/v1` } },
    models: { [MODEL]: { server: "scripted", remote_model: MODEL } },
  },
  realm: {
    [realm]: {
      default_binding: "scripted",
      backend: {
        scripted: { provider: "self_hosted", backend_kind: "self_hosted", server: "scripted" },
      },
      auth: {
        scripted: {
          provider: "self_hosted",
          auth_method: "none",
          source: { kind: "platform_default" },
        },
      },
      binding: { scripted: { backend_profile: "scripted", auth_profile: "scripted" } },
    },
  },
});

const inTime = (turn) => {
  let timer;
  return Promise.race([
    turn,
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error("the turn did not end")), TURN_MILLISECONDS);
    }),
  ]).finally(() => clearTimeout(timer));
};

/**
 * A client of `realm` over the built `rkat-rpc`, and the scripted model the
 * realm is routed to, for the time `row(client, chat)` runs.
 */
async function withRealm(realm, row) {
  assert.equal(notRun, false, String(notRun));
  accessSync(binary, constants.X_OK);
  const root = mkdtempSync(path.join(os.tmpdir(), "near-notice-row-"));
  const home = path.join(root, "home");
  for (const directory of [home, path.join(root, "project"), path.join(root, "realms")]) {
    mkdirSync(directory, { recursive: true });
  }

  // The child inherits this process's environment: keep what it writes for
  // its user inside the row's own directory, and give it no provider key.
  const environment = {
    HOME: home,
    XDG_CONFIG_HOME: path.join(home, "config"),
    XDG_STATE_HOME: path.join(home, "state"),
    XDG_CACHE_HOME: path.join(home, "cache"),
    ...Object.fromEntries(PROVIDER_KEYS.map((name) => [name, undefined])),
  };
  const saved = Object.fromEntries(
    Object.keys(environment).map((name) => [name, process.env[name]]),
  );
  const setEnvironment = (values) => {
    for (const [name, value] of Object.entries(values)) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
  };

  const chat = await scriptedChat();
  setEnvironment(environment);
  const client = new MeerkatClient(binary);
  try {
    await client.connect({
      realmId: realm,
      stateRoot: path.join(root, "realms"),
      contextRoot: path.join(root, "project"),
      userConfigRoot: home,
    });
    await client.patchConfig(scriptedModel(realm, chat.port));
    await row(client, chat);
  } finally {
    await client.close();
    setEnvironment(saved);
    await chat.stop();
    rmSync(root, { recursive: true, force: true });
  }
}

/**
 * Three turns of a new session. The model's answer to each reports a context
 * close to the threshold, so the second turn is the first that can be told,
 * and the third shows whether it is told a second time.
 */
async function threeTurns(client) {
  const session = await inTime(
    client.createSession("First turn.", { model: MODEL, provider: "self_hosted" }),
  );
  await inTime(session.turn("Second turn."));
  await inTime(session.turn("Third turn."));
}

describe("the near-compaction switch through the SDK", () => {
  it("a realm that switches the notice off tells no session", options, async () => {
    // The switch is written through the SDK. The write hands it back, and a
    // session of the realm whose context nears a compaction is told nothing
    // while it is still offered the handover tool. Every unmet fact is
    // reported, so one run shows all of them.
    const unmet = [];
    await withRealm("notice-off", async (client, chat) => {
      const written = await client.patchConfig({
        compaction: { auto_compact_threshold: THRESHOLD_TOKENS, near_notice: false },
      });
      const read = await client.getConfig();
      await threeTurns(client);

      for (const [name, answer] of [
        ["patchConfig", written],
        ["getConfig", read],
      ]) {
        const stored = answer.config.compaction;
        if (stored.near_notice !== false) {
          unmet.push(`${name} does not hand the switch back: ${JSON.stringify(stored)}`);
        }
      }
      assert.equal(chat.requests.length, 3, "setup: one model request per turn");
      for (let request = 0; request < 3; request += 1) {
        if (!chat.offered(request).includes(HANDOVER_TOOL)) {
          unmet.push(
            `request ${request + 1} does not offer ${HANDOVER_TOOL}: ${chat.offered(request)}`,
          );
        }
        if (chat.notices(request) !== 0) {
          unmet.push(
            `request ${request + 1} holds the notice although the realm switches it off`,
          );
        }
      }
    });
    assert.deepEqual(unmet, []);
  });

  it("a realm that states nothing tells its session once", options, async () => {
    // The default, with the same turns: the session is told at the first
    // turn whose context is close, and not a second time.
    await withRealm("notice-default", async (client, chat) => {
      const written = await client.patchConfig({
        compaction: { auto_compact_threshold: THRESHOLD_TOKENS },
      });
      await threeTurns(client);

      assert.equal("near_notice" in written.config.compaction, false);
      assert.equal(chat.requests.length, 3, "setup: one model request per turn");
      for (let request = 0; request < 3; request += 1) {
        assert.ok(chat.offered(request).includes(HANDOVER_TOOL), `request ${request + 1}`);
      }
      assert.deepEqual(
        [0, 1, 2].map((request) => chat.notices(request)),
        [0, 1, 1],
        "the second turn is told, and the third holds that one notice only",
      );
    });
  });
});
