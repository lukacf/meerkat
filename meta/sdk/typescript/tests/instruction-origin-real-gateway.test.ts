/**
 * Opt in with META_RPC_GATEWAY_BIN pointing to a local stock rpc_gateway.
 * Both launches use the demo model and the same temporary persistent state.
 * The host reopens its own records for each decision, including after restart.
 */
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  accessSync, constants, existsSync, mkdirSync, mkdtempSync, readFileSync,
  realpathSync, rmSync, statSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { isDeepStrictEqual as same } from "node:util";

import { Meta, RpcError } from "../src/index.js";
import type {
  InstructionArchiveRequest, InstructionEdit, InstructionOriginLink, MetaRuntime,
} from "../src/index.js";
import { enterOwnHomes } from "./own-homes.js";

const gateway = process.env.META_RPC_GATEWAY_BIN?.trim();
const skip = !gateway && "META_RPC_GATEWAY_BIN is not set";
const mobId = "instruction-origin-typescript";
const name = "editor";
const requester = { kind: "host", surface: "rpc" };
const person = (id: string, domain: string) => ({
  kind: "human", id, qualification: { kind: "qualified", trust_domain_id: domain },
} as const);
const reader = person("reviewer", "audit.example");
const words = "Check café labels.\nKeep the draft private.";
const source = {
  speaker: person("mira", "writers.example"),
  channel: "private/review",
  message_id: "note-417",
  message_revision: "v2",
  authored_at: "2026-09-11T13:28:05Z",
  content_sha256: "sha256:" + createHash("sha256").update(words).digest("hex"),
  body_bytes: Buffer.byteLength(words),
};

const mob = `[mob]
id = "${mobId}"

[profiles.researcher]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.researcher.tools]
comms = true

[profiles.writer]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.writer.tools]
comms = true
`;

// This fixture has one synchronous writer. Exclusive creation lets each
// transition succeed once, separately from the gateway's copy of the edit.
function hostArchive(dir: string) {
  const decisions: string[] = [];
  function record(key: string, value: unknown): boolean {
    const file = join(dir, key);
    if (existsSync(file)) return false;
    writeFileSync(file, JSON.stringify(value), { flag: "wx", mode: 0o600 });
    return true;
  }
  function read(key: string): unknown {
    return JSON.parse(readFileSync(join(dir, key), "utf8"));
  }
  function decide(event: InstructionArchiveRequest): boolean {
    if (existsSync(join(dir, "withdrawn")) || JSON.stringify(event).includes("café")) return false;
    const edit = event.action === "reserve" ? event.edit : event.link.edit;
    if (!same(read("original"), {
      source: edit.source, words, prior: edit.previous_spec_digest, reader,
      mobId: edit.mob_id, name: edit.member.identity, includeForks: true,
    })) return false;
    if (event.action === "reserve") {
      return same(event, { action: "reserve", edit }) && same(edit.requester, requester) &&
        edit.applied.key === name && record("reserve", edit);
    }
    if (!same(edit, read("reserve"))) return false;
    const { action, link } = event;
    if (action === "committed") return same(event, { action, link }) && record("committed", link);
    if (!same(link, read("committed"))) return false;
    if (action === "complete") return same(event, { action, link }) && record("complete", link);
    return same(event, { action: "disclose", link, reader }) && same(link, read("complete"));
  }
  return {
    decisions,
    select(prior: string) {
      assert.ok(record("original", { source, words, prior, reader, mobId, name, includeForks: true }));
    },
    authorize(event: InstructionArchiveRequest) {
      const accepted = decide(event);
      decisions.push(event.action + (accepted ? "+" : "-"));
      return { accepted };
    },
    completed: () => read("complete") as InstructionOriginLink,
    withdraw: () => assert.ok(record("withdrawn", true)),
  };
}

async function turn(rt: MetaRuntime, input: string) {
  const sent = await rt.send(name, input, { trackTurn: true });
  assert.ok(sent.turnTicket);
  await rt.waitForTurn(name, sent.turnTicket, { timeoutMs: 30_000 });
}

// A committed change can still be awaiting asynchronous delivery. Start
// the application turn only after this exact generation reaches the seat.
async function waitForDelivery(rt: MetaRuntime, edit: InstructionEdit) {
  const deadline = Date.now() + 10_000;
  const { namespace, key } = edit.applied;
  while (Date.now() < deadline) {
    const status = await rt.instructionStatus({ identity: name, namespace, key });
    const members = status.members as { delivery: { state: { state: string }; recorded_generation: number } }[];
    assert.equal(members.length, 1);
    const { delivery } = members[0];
    if (delivery.state.state === "current" && delivery.recorded_generation === edit.target_generation) return;
    await delay(50);
  }
  assert.fail("the committed instruction generation did not reach the seat");
}

async function refused(operation: Promise<unknown>, kind = "instruction_origin_unavailable") {
  await assert.rejects(operation, (error: unknown) => {
    assert.ok(error instanceof RpcError);
    assert.deepEqual(error.data, { kind });
    assert.doesNotMatch(error.message, /café/);
    return true;
  });
}

it("verifies an applied instruction after gateway restart and rechecks each private read",
  { skip, timeout: 120_000 }, async () => {
    const binary = realpathSync(gateway!);
    assert.ok(statSync(binary).isFile(), "META_RPC_GATEWAY_BIN must name a file");
    accessSync(binary, constants.X_OK);
    const cwd = process.cwd();
    const dir = mkdtempSync(join(realpathSync(tmpdir()), "meta-instruction-origin-"));
    const config = join(dir, "mob.toml");
    const state = join(dir, "state");
    const archiveDir = join(dir, "archive");
    const leave = enterOwnHomes(dir);
    async function launch(run: (rt: MetaRuntime) => Promise<void>) {
      const rt = await Meta.builder()
        .gateway(binary)
        .mob(config)
        .persistentState(state)
        .demoLlm()
        .rosterProvider({
          async roster() {
            return [{
              identity: "scout", profile: "researcher", addressability: "addressable",
              displayName: "Scout", labels: {}, context: null,
              additionalInstructions: ["Find sources."], runtimeModeOverride: "turn_driven",
            }];
          },
        })
        .identityCreation({
          enabled: true,
          approval: { rules: [{
            change: ["create", "descriptive", "capability"], requester, outcome: { kind: "allow" },
          }] },
        })
        .build();
      try {
        await run(rt);
      } finally {
        await rt.shutdown();
      }
    }

    try {
      process.chdir(dir); // Do not discover an existing deployment by convention.
      process.env.TMPDIR = dir;
      const stderr = join(dir, "gateway.stderr");
      process.env.META_GATEWAY_STDERR_FILE = stderr;
      mkdirSync(state);
      mkdirSync(archiveDir);
      writeFileSync(config, mob);

      await launch(async (rt) => {
        const api = rt.identities;
        const host = hostArchive(archiveDir);
        const created = await api.create(
          [{ name, profile: "writer", instructions: ["Edit for clarity."] }], { requestId: "create-editor" },
        );
        assert.equal(created.outcome, "done");
        const prior = created.agents[0].specDigest;
        assert.ok(prior);
        await turn(rt, "Initial turn");
        host.select(prior);

        const edit = { name, expectedSpecDigest: prior, words, includeForks: true } as const;
        await refused(api.instructionOriginReserve({
          ...edit, requestId: "wrong-revision", source: { ...source, message_revision: "v1" },
        }, host.authorize));
        // A self-consistent digest cannot stand in for the host's retained original.
        const changed = words.replace("private", "Private");
        await refused(api.instructionOriginReserve({
          ...edit, requestId: "changed-bytes", words: changed,
          source: { ...source, content_sha256: "sha256:" + createHash("sha256").update(changed).digest("hex") },
        }, host.authorize));
        assert.deepEqual(host.decisions, ["reserve-", "reserve-"]);
        assert.equal((await api.get(name)).specDigest, prior);
        const saved = await api.instructionOriginReserve({ ...edit, requestId: "save", source }, host.authorize);
        assert.equal(saved.change.outcome, "done");
        const link = saved.pending;
        assert.ok(link);
        assert.deepEqual(link.edit.source, source);
        assert.notEqual(link.edit.applied.content_sha256, source.content_sha256);
        assert.deepEqual((await api.get(name)).instructions, [words]);

        await refused(api.instructionOriginComplete(link, host.authorize));
        assert.deepEqual(host.decisions, ["reserve-", "reserve-", "reserve+", "committed+"]);
        await waitForDelivery(rt, link.edit);
        await turn(rt, "Apply the edit");
        assert.deepEqual(await api.instructionOriginComplete(link, host.authorize), { link });
        await refused(api.instructionOriginComplete(link, host.authorize));
        assert.deepEqual(host.decisions.slice(4), ["complete+", "complete-"]);
      });

      await launch(async (rt) => {
        const host = hostArchive(archiveDir);
        const link = host.completed();
        const api = rt.identities;
        const tampered = { ...link, receipt_digest: "sha256:" + "0".repeat(64) };
        await refused(api.instructionOriginVerify(reader, tampered, host.authorize));
        assert.deepEqual(host.decisions, []);
        await refused(api.instructionOriginVerify(person(reader.id, "other.example"), link, host.authorize));
        const blocked: InstructionArchiveRequest[] = [];
        await refused(api.instructionOriginVerify(reader, link, (event) => {
          blocked.push(event);
          return new Promise(() => {}); // The gateway must time out and deny this read.
        }));
        assert.deepEqual(blocked, [{ action: "disclose", reader, link }]);
        assert.deepEqual(await api.instructionOriginVerify(reader, link, host.authorize), { verified: true });
        host.withdraw();
        await refused(api.instructionOriginVerify(reader, link, host.authorize));
        assert.deepEqual(host.decisions, ["disclose-", "disclose+", "disclose-"]);

        // Superseded instructions must fail before disclosure. Existing
        // multiple sections must survive attempts to replace them via reserve.
        host.decisions.length = 0;
        const replacement = await api.update(name, {
          expectedSpecDigest: link.edit.spec_digest, requestId: "replace",
          set: { instructions: ["Check the new style guide."] },
        });
        assert.equal(replacement.outcome, "done");
        await refused(api.instructionOriginVerify(reader, link, host.authorize));
        const sections = ["Check the new style guide.", "Keep annotations."];
        const multiple = await api.update(name, {
          expectedSpecDigest: replacement.agents[0].specDigest!, requestId: "add-section",
          set: { instructions: sections },
        });
        assert.equal(multiple.outcome, "done");
        const unsupported = "instruction_origin_sections_unsupported";
        await refused(api.instructionOriginVerify(reader, link, host.authorize), unsupported);
        await refused(api.instructionOriginReserve({
          name, expectedSpecDigest: multiple.agents[0].specDigest!, requestId: "would-overwrite",
          source, words, includeForks: true,
        }, host.authorize), unsupported);
        assert.deepEqual(host.decisions, []);
        assert.deepEqual((await api.get(name)).instructions, sections);
      });
      assert.ok(!readFileSync(stderr, "utf8").includes("café"), "gateway stderr contained message text");
    } finally {
      process.chdir(cwd);
      leave();
      rmSync(dir, { recursive: true, force: true });
    }
  });
