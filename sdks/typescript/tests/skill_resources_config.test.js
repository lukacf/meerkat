/**
 * Skill resources through the configuration methods.
 *
 * A realm states which filesystem skills serve resources in its
 * `skills.resources` configuration. `skills` names the skills whose own
 * `references/*.md` files are served, and each `shared_documents` entry
 * approves one Markdown document of a plugin for the skills it names. A skill
 * is named by its key, `{ source_uuid, skill_name }`: the form `listSkills`
 * returns and the two resource tools take as arguments.
 *
 * The SDK has no method of its own for this. The declaration is a plain
 * object written with `patchConfig` or `setConfig` and read with `getConfig`.
 * These rows drive a client over the transport `rkat-rpc` is spoken through
 * (the lines written to the child's stdin and the lines the client parses)
 * and pin what is written for a declaration, what is handed back, and what a
 * refused declaration rejects with.
 */

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MeerkatClient, MeerkatError } from "../dist/index.js";

const SOURCE = "5f0d7c1e-3b7a-4c2e-9d55-0c6e3a1b2f44";
const ALPHA = { source_uuid: SOURCE, skill_name: "alpha" };
const BETA = { source_uuid: SOURCE, skill_name: "beta" };

// What an operator declares: `alpha` serves its own references, and `alpha`
// and `beta` may each read one shared document of the plugin they belong to.
const DECLARATION = {
  skills: [ALPHA],
  shared_documents: [
    {
      plugin_root: "/opt/plugins/team",
      document: "docs/conventions.md",
      skills: [ALPHA, BETA],
    },
  ],
};

/**
 * A client whose requests `answer(method, params)` answers. `answer` returns
 * the `result` or the `error` member of the response. `sent` holds every
 * request as the client wrote it.
 */
function connected(answer) {
  const client = new MeerkatClient();
  const sent = [];
  client.process = {
    stdin: {
      write(line) {
        const request = JSON.parse(line);
        sent.push(request);
        client.handleLine(
          JSON.stringify({
            jsonrpc: "2.0",
            id: request.id,
            ...answer(request.method, request.params),
          }),
        );
      },
    },
  };
  return { client, sent };
}

function envelope(config, generation) {
  return {
    config,
    generation,
    realm_id: "team",
    instance_id: null,
    backend: "sqlite",
  };
}

/** The rejection of `promise`, which must not resolve. */
function rejection(promise) {
  return promise.then(
    () => assert.fail("the write must be refused"),
    (error) => error,
  );
}

describe("skill resources through the configuration methods", () => {
  it("patchConfig writes the declaration as given", async () => {
    const patch = { skills: { resources: DECLARATION } };
    const written = envelope({ skills: { enabled: true, resources: DECLARATION } }, 5);
    const { client, sent } = connected(() => ({ result: written }));

    const result = await client.patchConfig(structuredClone(patch), {
      expectedGeneration: 4,
    });

    assert.deepEqual(sent, [
      {
        jsonrpc: "2.0",
        id: 1,
        method: "config/patch",
        params: { patch, expected_generation: 4 },
      },
    ]);
    assert.deepEqual(result, written, "the write result is handed back as the server sent it");
  });

  it("setConfig writes a read config with the declaration added", async () => {
    const stored = { agent: { model: "example-model" }, skills: { enabled: true } };
    const withResources = structuredClone(stored);
    withResources.skills.resources = DECLARATION;
    const { client, sent } = connected((method) =>
      method === "config/get"
        ? { result: envelope(stored, 4) }
        : { result: envelope(withResources, 5) },
    );

    const read = await client.getConfig();
    const config = structuredClone(read.config);
    config.skills.resources = structuredClone(DECLARATION);
    const result = await client.setConfig(config, { expectedGeneration: read.generation });

    assert.deepEqual(
      sent.map((request) => [request.method, request.params]),
      [
        ["config/get", {}],
        ["config/set", { config: withResources, expected_generation: 4 }],
      ],
    );
    assert.equal(result.generation, 5);
    assert.deepEqual(result.config.skills.resources, DECLARATION);
  });

  it("getConfig returns a stored declaration unchanged", async () => {
    const stored = envelope({ skills: { enabled: true, resources: DECLARATION } }, 7);
    const { client, sent } = connected(() => ({ result: stored }));

    const read = await client.getConfig();

    assert.deepEqual(
      sent.map((request) => [request.method, request.params]),
      [["config/get", {}]],
    );
    assert.deepEqual(read, stored);
    assert.deepEqual(read.config.skills.resources.shared_documents[0].skills, [ALPHA, BETA]);
  });

  it("a listed skill key spells the declaration", async () => {
    const entry = (name) => ({
      key: { source_uuid: SOURCE, skill_name: name },
      name,
      description: `The ${name} skill.`,
      scope: "project",
      source: {
        source_uuid: SOURCE,
        display_name: "team",
        transport_kind: "filesystem",
        fingerprint: "repo-0000000000000000",
      },
      is_active: true,
    });
    const { client, sent } = connected((method) =>
      method === "skills/list"
        ? { result: { skills: [entry("alpha"), entry("beta"), entry("gamma")] } }
        : { result: envelope({}, 2) },
    );

    const keys = Object.fromEntries(
      (await client.listSkills()).map((listed) => [listed.key.skill_name, listed.key]),
    );
    await client.patchConfig({
      skills: {
        resources: {
          skills: [keys.alpha],
          shared_documents: [
            {
              plugin_root: "/opt/plugins/team",
              document: "docs/conventions.md",
              skills: [keys.alpha, keys.beta],
            },
          ],
        },
      },
    });

    assert.equal(sent[1].method, "config/patch");
    assert.deepEqual(sent[1].params, { patch: { skills: { resources: DECLARATION } } });
  });

  it("a refused declaration rejects with its typed refusal", async () => {
    // A declaration the server refuses is an invalid-params error whose
    // data names the refused entry and the reason. The data reaches the
    // caller as the error's `details`, member for member, so a caller
    // branches on the reason and never on the sentence. Nothing is retried
    // and nothing else is sent.
    const sentence =
      "Invalid config: skills.resources.shared_documents[0]: " +
      "plugin root 'plugins/team' is not an absolute path (plugin_root_not_absolute)";
    const data = {
      type: "skill_resource_declaration_refused",
      key: "skills.resources.shared_documents[0]",
      reason: "plugin_root_not_absolute",
    };
    const wrong = structuredClone(DECLARATION);
    wrong.shared_documents[0].plugin_root = "plugins/team";
    const { client, sent } = connected(() => ({
      error: { code: -32602, message: sentence, data },
    }));

    const error = await rejection(
      client.patchConfig({ skills: { resources: wrong } }, { expectedGeneration: 4 }),
    );

    assert.ok(error instanceof MeerkatError);
    assert.equal(error.code, "-32602");
    assert.equal(error.message, sentence);
    assert.deepEqual(error.details, data);
    assert.equal(error.details.reason, "plugin_root_not_absolute");
    assert.deepEqual(
      sent.map((request) => request.method),
      ["config/patch"],
    );
  });

  it("a reason this SDK does not know is kept as sent", async () => {
    // The reasons are the server's and their list can grow: the SDK checks
    // none of them and hands every member of the data on.
    const data = {
      type: "skill_resource_declaration_refused",
      key: "skills.resources.shared_documents[3]",
      reason: "a_reason_of_a_later_server",
      a_member_of_a_later_server: 7,
    };
    const { client } = connected(() => ({
      error: { code: -32602, message: "Invalid config", data },
    }));

    const error = await rejection(client.setConfig({ skills: { resources: DECLARATION } }));

    assert.ok(error instanceof MeerkatError);
    assert.equal(error.code, "-32602");
    assert.deepEqual(error.details, data);
  });

  it("a write the server cannot read rejects with its sentence only", async () => {
    // A write that never became a declaration (a member the section does
    // not hold, a key that is no key) is refused with no data: the error
    // holds the code and the server's sentence.
    const sentence = "Invalid config: skills.resources: unknown field `skill`";
    const { client } = connected(() => ({ error: { code: -32602, message: sentence } }));

    const error = await rejection(client.patchConfig({ skills: { resources: { skill: [] } } }));

    assert.ok(error instanceof MeerkatError);
    assert.equal(error.code, "-32602");
    assert.equal(error.message, sentence);
    assert.equal(error.details, undefined);
  });
});
