/**
 * `MetaRuntime.identities.launchPreview`, the preview of the mob's next
 * start (`meta/identity/launch_preview`): the call sends its method with no
 * parameter (the roster previewed is the launch's own), its answer is typed,
 * the words and reasons are closed vocabularies mirrored from the gateway's,
 * and a word this SDK does not know is kept as the gateway sent it.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { ContractMismatchError, RpcError } from "../src/errors.js";
import {
  LAUNCH_CHANGE_KINDS,
  LAUNCH_CHANGE_REASONS,
  LAUNCH_SESSION_REASONS,
  LAUNCH_SESSION_STATES,
} from "../src/identities.js";
import * as sdk from "../src/index.js";
import { runtimeConfig } from "./runtime-config.js";

const METHOD = "meta/identity/launch_preview";

type Reply = { result: unknown } | { error: Record<string, unknown> };

async function scripted(replies: Reply[]) {
  const { MetaRuntime } = await import("../src/runtime.js");
  const rt = new MetaRuntime(runtimeConfig());
  const queue = [...replies];
  const sent: Array<{ method: string; params: unknown }> = [];
  (rt as unknown as Record<string, unknown>)._running = true;
  (rt as unknown as Record<string, unknown>)._transport = {
    sendAsync: async (request: Record<string, unknown>) => {
      await Promise.resolve();
      const method = String(request.method);
      sent.push({ method, params: request.params });
      const reply = queue.shift();
      if (reply === undefined) throw new Error(`unscripted ${method}`);
      return { jsonrpc: "2.0", id: request.id, ...reply };
    },
  };
  return { identities: rt.identities, sent };
}

function agent(
  name: string,
  kind: string,
  reason: string,
  state: string,
  why: string,
  stored?: string,
): Record<string, unknown> {
  return {
    name,
    change: { kind, reason, detail: `${name}: ${reason}.` },
    role: stored === undefined ? { requested: "worker" } : { stored, requested: "worker" },
    session: { state, reason: why, detail: `${name}: ${why}.` },
  };
}

describe("launch preview: the call and its answer", () => {
  it("sends no parameter and reads each agent", async () => {
    const { identities, sent } = await scripted([
      {
        result: {
          identities: [
            agent("desk", "keep", "kept", "resumable", "durable_copy_held", "worker"),
            agent(
              "reviewer",
              "change_role",
              "role_migration_held",
              "unrestorable",
              "durable_copy_missing",
              "lead",
            ),
            agent("scout", "create", "seat_owed", "fresh", "no_stored_session"),
          ],
          revision: 4,
        },
      },
    ]);
    const preview = await identities.launchPreview();
    assert.deepEqual(sent, [{ method: METHOD, params: {} }]);
    assert.deepEqual(preview, {
      identities: [
        {
          name: "desk",
          change: { kind: "keep", reason: "kept", detail: "desk: kept." },
          role: { stored: "worker", requested: "worker" },
          session: {
            state: "resumable",
            reason: "durable_copy_held",
            detail: "desk: durable_copy_held.",
          },
        },
        {
          name: "reviewer",
          change: {
            kind: "change_role",
            reason: "role_migration_held",
            detail: "reviewer: role_migration_held.",
          },
          role: { stored: "lead", requested: "worker" },
          session: {
            state: "unrestorable",
            reason: "durable_copy_missing",
            detail: "reviewer: durable_copy_missing.",
          },
        },
        {
          name: "scout",
          change: { kind: "create", reason: "seat_owed", detail: "scout: seat_owed." },
          role: { stored: null, requested: "worker" },
          session: {
            state: "fresh",
            reason: "no_stored_session",
            detail: "scout: no_stored_session.",
          },
        },
      ],
      revision: 4,
    });
  });

  it("an answer without a revision, and words this SDK does not know", async () => {
    // A caller that is no administrator is answered no revision; a gateway
    // newer than this SDK may send a word it does not list.
    const { identities } = await scripted([
      {
        result: {
          identities: [agent("desk", "merge", "merged_by_host", "parked", "parked_by_host")],
        },
      },
      { result: { identities: [] } },
    ]);
    const preview = await identities.launchPreview();
    assert.equal(preview.revision, null);
    const [desk] = preview.identities;
    assert.equal(desk.change.kind, "merge");
    assert.equal((LAUNCH_CHANGE_KINDS as readonly string[]).includes(desk.change.kind), false);
    assert.equal(desk.change.reason, "merged_by_host");
    assert.equal(desk.session.state, "parked");
    assert.equal((LAUNCH_SESSION_STATES as readonly string[]).includes(desk.session.state), false);
    assert.equal(desk.session.reason, "parked_by_host");
    assert.equal(desk.role.stored, null);
    assert.deepEqual((await identities.launchPreview()).identities, []);
  });

  it("a malformed answer is a contract mismatch", async () => {
    const whole = agent("desk", "keep", "kept", "fresh", "no_stored_session");
    const malformed: unknown[] = [
      {},
      { identities: "desk" },
      { identities: [{ name: "desk" }] },
      { identities: [{ ...whole, name: 7 }] },
      { identities: [{ ...whole, session: null }] },
      { identities: [{ ...whole, change: { kind: "keep", reason: "kept" } }] },
      { identities: [{ ...whole, role: { stored: "worker" } }] },
    ];
    for (const result of malformed) {
      const { identities } = await scripted([{ result }]);
      await assert.rejects(
        identities.launchPreview(),
        ContractMismatchError,
        JSON.stringify(result),
      );
    }
  });

  it("a refusal of the preview rejects as the gateway sent it", async () => {
    const { identities } = await scripted([
      { error: { code: -32602, message: "unsupported parameter: roster" } },
    ]);
    await assert.rejects(identities.launchPreview(), (caught: unknown) => {
      assert.ok(caught instanceof RpcError);
      assert.equal(caught.code, -32602);
      assert.match(caught.message, /unsupported parameter: roster/);
      return true;
    });
  });

  it("the preview is exported from the package", () => {
    for (const name of [
      "LAUNCH_CHANGE_KINDS",
      "LAUNCH_CHANGE_REASONS",
      "LAUNCH_SESSION_STATES",
      "LAUNCH_SESSION_REASONS",
    ]) {
      assert.ok(name in sdk, name);
    }
  });
});

/**
 * The wire tokens of an enum the gateway serializes in snake case: its
 * variants, in declaration order, each written as serde writes it.
 */
function snakeCaseTokens(source: string, enumName: string): string[] {
  const head = `#[serde(rename_all = "snake_case")]\n#[non_exhaustive]\npub enum ${enumName} {\n`;
  const declared = source.split(head);
  assert.equal(declared.length, 2, `${enumName} is not declared once as a snake_case enum`);
  const body = declared[1].split("\n}\n")[0];
  const variants = [...body.matchAll(/^ {4}([A-Z][A-Za-z]+),$/gm)].map((match) => match[1]);
  assert.ok(variants.length > 0, `${enumName} lists no variant`);
  const tokens = variants.map((variant) =>
    variant.replace(/(?<!^)(?=[A-Z])/g, "_").toLowerCase(),
  );
  assert.equal(new Set(tokens).size, tokens.length, `${enumName}: a token is listed twice`);
  return tokens;
}

describe("launch preview: the closed vocabularies are the gateway's", () => {
  it("the reader of a snake_case enum reads its variants as serde writes them", () => {
    const listing =
      "#[derive(Debug, Serialize)]\n" +
      '#[serde(rename_all = "snake_case")]\n' +
      "#[non_exhaustive]\n" +
      "pub enum Kind {\n" +
      "    /// One.\n" +
      "    One,\n" +
      "    /// Two words, on\n" +
      "    /// two lines.\n" +
      "    TwoWords,\n" +
      "}\n";
    assert.deepEqual(snakeCaseTokens(listing, "Kind"), ["one", "two_words"]);
    assert.throws(() => snakeCaseTokens(listing, "Other"), /is not declared once/);
  });

  it("the words and the reasons are the gateway's", () => {
    const source = readFileSync(
      new URL(
        "../../../crates/meerkat-meta/src/identity_first/runtime/launch_preview.rs",
        import.meta.url,
      ),
      "utf-8",
    );
    assert.deepEqual(
      [...LAUNCH_CHANGE_KINDS].sort(),
      snakeCaseTokens(source, "LaunchChangeKind").sort(),
    );
    assert.deepEqual(
      [...LAUNCH_CHANGE_KINDS].sort(),
      ["change_role", "create", "keep", "refused", "unknown"],
    );
    assert.deepEqual(
      [...LAUNCH_CHANGE_REASONS].sort(),
      snakeCaseTokens(source, "LaunchChangeReason").sort(),
      "LAUNCH_CHANGE_REASONS and LaunchChangeReason differ: a reason is added or removed " +
        "in both, and the change is Breaking",
    );
    assert.equal(LAUNCH_CHANGE_REASONS.length, 20);
    assert.deepEqual(
      [...LAUNCH_SESSION_STATES].sort(),
      snakeCaseTokens(source, "LaunchSessionState").sort(),
    );
    assert.deepEqual(
      [...LAUNCH_SESSION_STATES].sort(),
      ["fresh", "resumable", "unknown_until_launch", "unrestorable"],
    );
    assert.deepEqual(
      [...LAUNCH_SESSION_REASONS].sort(),
      snakeCaseTokens(source, "LaunchSessionReason").sort(),
    );
    assert.equal(LAUNCH_SESSION_REASONS.length, 10);
  });
});
