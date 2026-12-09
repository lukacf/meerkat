/**
 * Skill resources through the SDK, against a real `rkat-rpc`.
 *
 * An operator with no Rust host of their own states, through this SDK alone,
 * which filesystem skills serve resources: `skills.resources.skills` switches
 * on a skill's own `references/*.md`, and each `shared_documents` entry
 * approves one Markdown document of a plugin for the skills it names. A
 * session then lists and reads the document under each named key with
 * `skill_list_resources` and `skill_read_resource`, and a key that was not
 * named is refused.
 *
 * The rows start the built `rkat-rpc` over a state root of their own and
 * write the realm's configuration with `patchConfig`. The model is scripted:
 * a chat-completions server inside the test, declared to the realm as a
 * self-hosted model, answers a turn with the tool calls the row plans. No
 * provider is called and no key is read.
 *
 * The binary is the caller's, built from this tree and named exactly:
 * `MEERKAT_SKILL_RESOURCES_RPC` (`rkat-rpc`). The name is these rows' own:
 * `MEERKAT_BIN_PATH` is read by the client under test wherever a row gives it
 * no binary, so a lane that names it for the whole suite changes what those
 * rows start. Without the name the rows are skipped with their reason; with
 * `MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS=1` they fail instead.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { accessSync, constants, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

import { MeerkatClient, MeerkatError } from "../dist/index.js";

const RPC = "MEERKAT_SKILL_RESOURCES_RPC";
const REQUIRE = "MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS";

const MODEL = "scripted-model";
const SOURCE = "5f0d7c1e-3b7a-4c2e-9d55-0c6e3a1b2f44";
const LIST = "skill_list_resources";
const READ = "skill_read_resource";
const SHARED = "shared/docs/conventions.md";
const CONVENTIONS = "# Conventions\n\nUse plain words.\n";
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

const key = (skill) => ({ source_uuid: SOURCE, skill_name: skill });
const sse = (value) => `data: ${JSON.stringify(value)}\n\n`;
/** The id of the `index`-th tool call of the plan numbered `plan`. */
const callId = (plan, index) => `call_${plan}_${index}`;

/**
 * An OpenAI-compatible chat-completions server with a scripted model.
 *
 * A request that ends in the user's message is answered with the tool calls
 * of the next plan, all in one assistant message; a request that ends in a
 * tool result, or one with no plan left, is answered with a plain sentence.
 * Every request's offered tool names are kept.
 */
async function scriptedChat() {
  const offered = [];
  const plans = [];
  let planned = 0;
  const reply = (request) => {
    const messages = request.messages ?? [];
    offered.push((request.tools ?? []).map((tool) => tool.function.name));
    const afterTools = messages.at(-1)?.role === "tool";
    let chunks;
    if (afterTools || plans.length === 0) {
      chunks =
        sse({ choices: [{ delta: { content: "Done." }, finish_reason: null }] }) +
        sse({ choices: [{ delta: {}, finish_reason: "stop" }] });
    } else {
      const { number, calls: plannedCalls } = plans.shift();
      const calls = plannedCalls.map(([name, args], index) => ({
        index,
        id: callId(number, index),
        type: "function",
        function: { name, arguments: JSON.stringify(args) },
      }));
      chunks =
        sse({ choices: [{ delta: { tool_calls: calls }, finish_reason: null }] }) +
        sse({ choices: [{ delta: {}, finish_reason: "tool_calls" }] });
    }
    const usage = { prompt_tokens: 10, completion_tokens: 5 };
    return `${chunks}${sse({ choices: [], usage })}data: [DONE]\n\n`;
  };
  const server = http.createServer((request, response) => {
    const body = [];
    request.on("data", (chunk) => body.push(chunk));
    request.on("end", () => {
      const answer = reply(JSON.parse(Buffer.concat(body).toString("utf8")));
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
    offered,
    port: server.address().port,
    /**
     * Queue the tool calls of the next turn. Returns the plan's number, which
     * its call ids carry: a session that takes two turns holds no id twice.
     */
    plan: (calls) => {
      const number = planned;
      planned += 1;
      plans.push({ number, calls });
      return number;
    },
    stop: () =>
      new Promise((resolve) => {
        server.close(resolve);
        server.closeAllConnections();
      }),
  };
}

/**
 * One plugin on disk, one scripted model and the roots of the realms, for
 * the time `row(scene)` runs.
 */
async function withScene(row) {
  assert.equal(notRun, false, String(notRun));
  accessSync(binary, constants.X_OK);
  const root = mkdtempSync(path.join(os.tmpdir(), "skill-resources-row-"));
  const plugin = path.join(root, "plugins", "team");
  const home = path.join(root, "home");

  // `/plugins/team`: two documents, and three skills under `skills`.
  mkdirSync(path.join(plugin, "docs"), { recursive: true });
  writeFileSync(path.join(plugin, "docs", "conventions.md"), CONVENTIONS);
  writeFileSync(path.join(plugin, "docs", "private.md"), "Not approved for any skill.\n");
  for (const skill of ["alpha", "beta", "gamma"]) {
    const directory = path.join(plugin, "skills", skill);
    mkdirSync(path.join(directory, "references"), { recursive: true });
    writeFileSync(
      path.join(directory, "SKILL.md"),
      `---\nname: ${skill}\ndescription: The ${skill} skill.\n---\n\nBody of ${skill}.\n`,
    );
    writeFileSync(path.join(directory, "references", "notes.md"), `Notes of ${skill}.\n`);
  }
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
  const scene = {
    chat,
    plugin,
    async connect(realm) {
      const client = new MeerkatClient(binary);
      await client.connect({
        realmId: realm,
        stateRoot: path.join(root, "realms"),
        contextRoot: path.join(root, "project"),
        userConfigRoot: home,
      });
      return client;
    },
    /** The realm's route to the scripted model: test scaffolding only. */
    scriptedModel: (realm) => ({
      self_hosted: {
        servers: { scripted: { base_url: `http://127.0.0.1:${chat.port}/v1` } },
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
    }),
    /** The plugin's skills as a filesystem repository of the realm. */
    repository: () => ({
      name: "team",
      source_uuid: SOURCE,
      type: "filesystem",
      path: path.join(plugin, "skills"),
    }),
    /**
     * `alpha` serves its own references; `alpha` and `beta` may each read
     * the plugin's conventions document.
     */
    declaration: () => ({
      skills: [key("alpha")],
      shared_documents: [
        {
          plugin_root: plugin,
          document: "docs/conventions.md",
          skills: [key("alpha"), key("beta")],
        },
      ],
    }),
    /**
     * Create a session whose first turn makes `calls`. The session is
     * created as the SDK creates one when nothing is said about the builtin
     * tools, which `rkat-rpc` then offers; `builtins` states the choice. The
     * two resource tools are builtin tools. Returns the session, the tool
     * names the model was offered and the result of each call, in the order
     * of `calls`, as the session's history holds them.
     */
    async open(client, calls, { builtins } = {}) {
      const seen = chat.offered.length;
      const plan = chat.plan(calls);
      const session = await inTime(
        client.createSession("Use the skill resources.", {
          model: MODEL,
          provider: "self_hosted",
          enableBuiltins: builtins,
        }),
      );
      return { session, ...(await turnOf(client, session, seen, plan, calls.length)) };
    },
    /**
     * Run a further turn of `session` in which the model makes `calls`: the
     * session is the one that was built, not a new one.
     */
    async again(client, session, calls) {
      const seen = chat.offered.length;
      const plan = chat.plan(calls);
      await inTime(session.turn("Use the skill resources again."));
      return turnOf(client, session, seen, plan, calls.length);
    },
    /** Run one turn of a new session in which the model makes `calls`. */
    async turn(client, calls, options = {}) {
      const { offered, results } = await scene.open(client, calls, options);
      return { offered, results };
    },
  };

  const inTime = (turn) => {
    let timer;
    return Promise.race([
      turn,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("the turn did not end")), TURN_MILLISECONDS);
      }),
    ]).finally(() => clearTimeout(timer));
  };
  const turnOf = async (client, session, seen, plan, calls) => {
    const history = await client.readSessionHistory(session.id);
    const byCall = new Map(
      history.messages.flatMap((message) =>
        message.results.map((result) => [result.toolUseId, result]),
      ),
    );
    return {
      offered: chat.offered[seen],
      results: Array.from({ length: calls }, (_, index) => byCall.get(callId(plan, index))),
    };
  };

  setEnvironment(environment);
  try {
    await row(scene);
  } finally {
    setEnvironment(saved);
    await chat.stop();
    rmSync(root, { recursive: true, force: true });
  }
}

/**
 * What a successful resource tool call answered: the data of the one
 * structured block the session's history holds for it.
 */
function answer(result) {
  assert.equal(result.isError, false, JSON.stringify(result.content));
  assert.ok(Array.isArray(result.content), JSON.stringify(result.content));
  const structured = result.content.filter((block) => block?.type === "structured");
  assert.equal(structured.length, 1, JSON.stringify(result.content));
  return structured[0].data;
}

/** The paths a successful `skill_list_resources` call listed. */
function listed(result) {
  return answer(result).artifacts.map((artifact) => artifact.path);
}

/** The text a successful `skill_read_resource` call read. */
function read(result) {
  return answer(result).artifact.content;
}

/**
 * What the model asks for: the named keys, a key that was not named, and
 * two paths that were not declared.
 */
const everyCall = () => [
  [LIST, key("alpha")],
  [LIST, key("beta")],
  [READ, { ...key("alpha"), path: SHARED }],
  [READ, { ...key("beta"), path: SHARED }],
  [READ, { ...key("alpha"), path: "references/notes.md" }],
  [READ, { ...key("beta"), path: "references/notes.md" }],
  [LIST, key("gamma")],
  [READ, { ...key("gamma"), path: SHARED }],
  [READ, { ...key("alpha"), path: "shared/docs/private.md" }],
  [READ, { ...key("alpha"), path: "../../docs/conventions.md" }],
];

/** The answers to `everyCall` under the scene's declaration. */
function assertServesWhatWasDeclared({ offered, results }, when) {
  assert.ok(offered.includes(LIST) && offered.includes(READ), `${when}: ${offered}`);
  const [
    alphaList,
    betaList,
    alphaShared,
    betaShared,
    alphaOwn,
    betaOwn,
    gammaList,
    gammaShared,
    undeclared,
    relative,
  ] = results;

  // Each named skill lists the document under its own key and reads it.
  assert.deepEqual(listed(alphaList), ["references/notes.md", SHARED], when);
  assert.deepEqual(listed(betaList), [SHARED], when);
  assert.equal(read(alphaShared), CONVENTIONS, when);
  assert.equal(read(betaShared), CONVENTIONS, when);
  // `alpha` is named for its own references; `beta` is not.
  assert.equal(read(alphaOwn), "Notes of alpha.\n", when);
  assert.equal(betaOwn.isError, true, `${when}: ${betaOwn.content}`);
  // A key that was not named is refused, for a listing and for the document.
  assert.equal(gammaList.isError, true, `${when}: ${gammaList.content}`);
  assert.equal(gammaShared.isError, true, `${when}: ${gammaShared.content}`);
  // A path that was not declared is refused, also for a named skill: another
  // document of the plugin, and the approved document by its relative place.
  assert.equal(undeclared.isError, true, `${when}: ${undeclared.content}`);
  assert.equal(relative.isError, true, `${when}: ${relative.content}`);
  for (const refused of [betaOwn, gammaList, gammaShared, undeclared, relative]) {
    assert.ok(!String(refused.content).includes("Use plain words"), when);
    assert.ok(!String(refused.content).includes("Not approved"), when);
  }
}

describe("skill resources against a real rkat-rpc", () => {
  it("two named skills list and read one shared document", options, async () => {
    // The declaration is written through the SDK; a session of the realm
    // then serves exactly what it names, in the process that wrote it and
    // in the next one.
    await withScene(async (scene) => {
      const realm = "shared-document";
      const declaration = scene.declaration();

      const operator = await scene.connect(realm);
      let atOnce;
      let withoutBuiltins;
      let withBuiltins;
      try {
        await operator.patchConfig(scene.scriptedModel(realm));
        const written = await operator.patchConfig({
          skills: { repositories: [scene.repository()], resources: declaration },
        });
        assert.deepEqual(
          written.config.skills.resources,
          declaration,
          `the stored skills section does not hold the declaration: ${JSON.stringify(written.config.skills)}`,
        );
        // In force for the next session of the process that wrote it:
        // nothing is restarted. The session says nothing about the builtin
        // tools, which rkat-rpc then offers.
        atOnce = await scene.turn(operator, everyCall());
        // The two tools are builtin tools: a session created without the
        // builtin tools is offered neither, and one that asks for them is
        // offered both.
        ({ offered: withoutBuiltins } = await scene.turn(operator, [[LIST, key("alpha")]], {
          builtins: false,
        }));
        ({ offered: withBuiltins } = await scene.turn(operator, [[LIST, key("alpha")]], {
          builtins: true,
        }));
      } finally {
        await operator.close();
      }

      const client = await scene.connect(realm);
      let afterARestart;
      try {
        // The keys a declaration names are the keys the realm lists.
        const keys = Object.fromEntries(
          (await client.listSkills())
            .filter((entry) => entry.key.source_uuid === SOURCE)
            .map((entry) => [entry.key.skill_name, entry.key]),
        );
        assert.deepEqual(keys, { alpha: key("alpha"), beta: key("beta"), gamma: key("gamma") });
        afterARestart = await scene.turn(client, everyCall());
      } finally {
        await client.close();
      }

      assertServesWhatWasDeclared(atOnce, "in the process that wrote it");
      assertServesWhatWasDeclared(afterARestart, "in the next process");
      assert.ok(
        !withoutBuiltins.includes(LIST) && !withoutBuiltins.includes(READ),
        String(withoutBuiltins),
      );
      assert.ok(withBuiltins.includes(LIST) && withBuiltins.includes(READ), String(withBuiltins));
    });
  });

  it("a realm that declares no resources serves none", options, async () => {
    // Resources are off until declared: a realm with the same repository
    // and no `skills.resources` offers neither tool, as before.
    await withScene(async (scene) => {
      const realm = "undeclared";

      const operator = await scene.connect(realm);
      try {
        await operator.patchConfig(scene.scriptedModel(realm));
        const written = await operator.patchConfig({
          skills: { repositories: [scene.repository()] },
        });
        assert.ok(!written.config.skills.resources, JSON.stringify(written.config.skills));
      } finally {
        await operator.close();
      }

      const client = await scene.connect(realm);
      let offered;
      let results;
      try {
        ({ offered, results } = await scene.turn(client, [
          [LIST, key("alpha")],
          [READ, { ...key("alpha"), path: SHARED }],
        ]));
      } finally {
        await client.close();
      }

      assert.ok(!offered.includes(LIST) && !offered.includes(READ), String(offered));
      for (const result of results) {
        assert.equal(result.isError, true, String(result.content));
        assert.ok(String(result.content).includes("tool_not_found"), String(result.content));
      }
    });
  });

  it("a removed declaration is served to no later session", options, async () => {
    // A merge patch of `null` takes the declaration back: the stored
    // configuration holds none, and the next session is offered neither
    // tool.
    //
    // A write reaches the sessions built after it, in both directions: a
    // session built before the declaration is not offered the tools by it,
    // and a session built with the declaration keeps them after it is taken
    // back, for as long as that session is not built again.
    await withScene(async (scene) => {
      const realm = "removed";
      const listing = [[LIST, key("alpha")]];
      const client = await scene.connect(realm);
      let before;
      let stillWithout;
      let declared;
      let stillWith;
      let kept;
      let removed;
      let offered;
      let results;
      try {
        await client.patchConfig(scene.scriptedModel(realm));
        await client.patchConfig({ skills: { repositories: [scene.repository()] } });
        const early = await scene.open(client, listing);
        before = early.offered;

        await client.patchConfig({ skills: { resources: scene.declaration() } });
        ({ offered: stillWithout } = await scene.again(client, early.session, listing));
        const served = await scene.open(client, listing);
        declared = served.offered;

        removed = await client.patchConfig({ skills: { resources: null } });
        ({ offered: stillWith, results: kept } = await scene.again(
          client,
          served.session,
          listing,
        ));
        ({ offered, results } = await scene.turn(client, [
          [LIST, key("alpha")],
          [READ, { ...key("alpha"), path: SHARED }],
        ]));
      } finally {
        await client.close();
      }

      // Built before the declaration: not offered the tools, then or later.
      assert.ok(!before.includes(LIST) && !before.includes(READ), String(before));
      assert.ok(
        !stillWithout.includes(LIST) && !stillWithout.includes(READ),
        String(stillWithout),
      );
      // Built with the declaration: offered both, and still served after the
      // declaration is taken back.
      assert.ok(declared.includes(LIST) && declared.includes(READ), String(declared));
      assert.ok(stillWith.includes(LIST) && stillWith.includes(READ), String(stillWith));
      assert.deepEqual(listed(kept[0]), ["references/notes.md", SHARED]);
      // Built after it is taken back: offered neither.
      assert.ok(!removed.config.skills.resources, JSON.stringify(removed.config.skills));
      assert.ok(!offered.includes(LIST) && !offered.includes(READ), String(offered));
      for (const result of results) {
        assert.equal(result.isError, true, String(result.content));
        assert.ok(String(result.content).includes("tool_not_found"), String(result.content));
      }
    });
  });

  it("a wrong declaration is refused at the write", options, async () => {
    // A declaration that cannot be served as written is refused when it is
    // written, and the stored configuration stays as it was.
    await withScene(async (scene) => {
      const client = await scene.connect("refused");
      let before;
      let after;
      try {
        await client.patchConfig({ skills: { repositories: [scene.repository()] } });
        before = await client.getConfig();

        const changed = (members) => {
          const declaration = scene.declaration();
          Object.assign(declaration.shared_documents[0], members);
          return declaration;
        };
        const twice = scene.declaration();
        twice.shared_documents.push({
          plugin_root: path.join(path.dirname(scene.plugin), "other"),
          document: "docs/conventions.md",
          skills: [key("alpha")],
        });
        // What is refused, the entry the refusal names, and its reason.
        const wrong = {
          "a plugin root that is not absolute": [
            changed({ plugin_root: "plugins/team" }),
            0,
            "plugin_root_not_absolute",
          ],
          "a document outside the plugin root": [
            changed({ document: "../outside.md" }),
            0,
            "document_path_refused",
          ],
          "a document that is not a Markdown file": [
            changed({ document: "docs/conventions.txt" }),
            0,
            "document_path_refused",
          ],
          "a shared document that names no skill": [changed({ skills: [] }), 0, "no_skill"],
          "one listing name of one skill for two documents": [twice, 1, "listing_name_taken"],
        };
        for (const [what, [declaration, index, reason]] of Object.entries(wrong)) {
          const refused = await client
            .patchConfig(
              { skills: { resources: declaration } },
              { expectedGeneration: before.generation },
            )
            .then(
              () => assert.fail(`${what}: the write was accepted`),
              (error) => error,
            );
          assert.ok(refused instanceof MeerkatError, `${what}: ${refused}`);
          const told = `${what}: ${refused.code}: ${refused.message}: ${JSON.stringify(refused.details)}`;
          assert.equal(refused.code, "-32602", told);
          // The refusal is read from its data, never from its text.
          assert.equal(refused.details?.type, "skill_resource_declaration_refused", told);
          assert.equal(refused.details?.key, `skills.resources.shared_documents[${index}]`, told);
          assert.equal(refused.details?.reason, reason, told);
        }

        // A member the declaration does not hold is refused when the write
        // is read, with no data: it never became a declaration.
        const unread = await client.patchConfig({ skills: { resources: { skill: [] } } }).then(
          () => assert.fail("a member the declaration does not hold: the write was accepted"),
          (error) => error,
        );
        assert.ok(unread instanceof MeerkatError, String(unread));
        assert.equal(unread.code, "-32602", unread.message);
        assert.equal(unread.details, undefined, JSON.stringify(unread.details));

        after = await client.getConfig();
      } finally {
        await client.close();
      }

      assert.equal(after.generation, before.generation);
      assert.deepEqual(after.config.skills, before.config.skills);
    });
  });
});
