/**
 * The near-compaction switch through the configuration methods.
 *
 * A session whose context nears a compaction is told once, by a system
 * notice that names the `memory_handover` tool. A host that asks for the
 * handover itself switches the notice off in the realm's configuration:
 * `compaction.near_notice` (a boolean, told when the key is absent). The
 * handover tool stays offered, and what a session records with it is carried
 * through a compaction either way.
 *
 * The SDK has no method of its own for this. The switch is a plain object
 * written with `patchConfig` or `setConfig` and read with `getConfig`. These
 * rows drive a client over the transport `rkat-rpc` is spoken through (the
 * lines written to the child's stdin and the lines the client parses) and
 * pin what is written for the switch and what is handed back. What the
 * server does with the key is pinned by the server's own rows.
 */

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MeerkatClient } from "../dist/index.js";

/**
 * A client whose requests `answer(method, params)` answers. `answer` returns
 * the `result` member of the response. `sent` holds every request as the
 * client wrote it.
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

describe("the near-compaction switch through the configuration methods", () => {
  for (const told of [false, true]) {
    it(`patchConfig writes the switch as given (${told})`, async () => {
      const patch = { compaction: { near_notice: told } };
      const written = envelope({ compaction: { near_notice: told } }, 5);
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
      assert.equal(result.config.compaction.near_notice, told);
    });
  }

  it("setConfig writes a read config with the switch added", async () => {
    const stored = { agent: { model: "example-model" }, compaction: { recent_turn_budget: 6 } };
    const switchedOff = structuredClone(stored);
    switchedOff.compaction.near_notice = false;
    const { client, sent } = connected((method) =>
      method === "config/get"
        ? { result: envelope(stored, 4) }
        : { result: envelope(switchedOff, 5) },
    );

    const read = await client.getConfig();
    const config = structuredClone(read.config);
    config.compaction.near_notice = false;
    const result = await client.setConfig(config, { expectedGeneration: read.generation });

    assert.deepEqual(
      sent.map((request) => [request.method, request.params]),
      [
        ["config/get", {}],
        ["config/set", { config: switchedOff, expected_generation: 4 }],
      ],
    );
    assert.equal(result.generation, 5);
    assert.deepEqual(result.config.compaction, { recent_turn_budget: 6, near_notice: false });
  });

  it("getConfig returns a stored switch unchanged", async () => {
    const stored = envelope({ compaction: { near_notice: false } }, 7);
    const { client, sent } = connected(() => ({ result: stored }));

    const read = await client.getConfig();

    assert.deepEqual(
      sent.map((request) => [request.method, request.params]),
      [["config/get", {}]],
    );
    assert.deepEqual(read, stored);
    assert.equal(read.config.compaction.near_notice, false);
  });

  it("a null in a patch is written as null and takes the statement back", async () => {
    // `patchConfig` is a JSON merge patch: a `null` member removes the key.
    // A realm whose key is removed states nothing again, and the answer
    // holds no switch.
    const patch = { compaction: { near_notice: null } };
    const written = envelope({ compaction: { recent_turn_budget: 6 } }, 6);
    const { client, sent } = connected(() => ({ result: written }));

    const result = await client.patchConfig(structuredClone(patch));

    assert.deepEqual(
      sent.map((request) => request.params),
      [{ patch }],
    );
    assert.equal("near_notice" in result.config.compaction, false);
  });
});
