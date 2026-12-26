import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { reader, words, options, edit, link } from "./fixtures/instruction-origin.js";
import { describe, it } from "node:test";
import { setImmediate } from "node:timers/promises";
import {
  ContractMismatchError, MetaRuntime, PersistentTransport, RpcError,
  type InstructionArchiveRequest, type InstructionOriginArchive,
} from "../src/index.js";
import { runAsToolCallback } from "../src/decisions.js";
import { runtimeConfig } from "./runtime-config.js";

const rpc = "meta/identity/instruction_origin/";
const method = "meta/instruction_origin/archive";
const change = {
  outcome: "done", operation_id: edit.operation_id,
  agents: [{ name: "scout", state: "committed", spec_revision: 2, spec_digest: edit.spec_digest,
    instructions: { kind: "applies_at_next_run" } }],
};
const reserve = { action: "reserve", edit };
const committed = { action: "committed", link };
const complete = { action: "complete", link };
const disclose = { action: "disclose", reader, link };
const yes = () => ({ accepted: true });

// Exercise the stdio pending-request table and JSON line parser without spawning a process.
function fixture() {
  const transport = new PersistentTransport("unused", { timeout: 1000 });
  const runtime = new MetaRuntime(runtimeConfig(), transport);
  const io = transport as unknown as {
    _ensureRunning(): void;
    _handleLine(line: string): void;
    _writeLine(msg: Record<string, unknown>): void;
  };
  const sent: Record<string, unknown>[] = [];
  io._ensureRunning = () => {};
  io._writeLine = (msg) => sent.push(JSON.parse(JSON.stringify(msg)));
  Object.assign(runtime, { _running: true });
  let counter = 0;
  function request(action: string, params?: unknown): string {
    const frame = sent.shift();
    assert.ok(frame && typeof frame.id === "string");
    assert.equal(frame.method, rpc + action);
    if (params) assert.deepEqual(frame.params, params);
    return frame.id;
  }
  async function callback(scope: string, params: unknown, accepted: boolean, id = `cb-origin-${++counter}-${scope}`) {
    io._handleLine(JSON.stringify({ jsonrpc: "2.0", method, id, params }));
    await setImmediate();
    assert.deepEqual(sent.shift(), { jsonrpc: "2.0", id, result: { accepted } });
  }
  function finish(id: string, result: unknown) {
    io._handleLine(JSON.stringify({ jsonrpc: "2.0", id, result }));
  }
  return { runtime, io, sent, request, callback, finish };
}

describe("private stdio instruction origins", () => {
  it("runs concurrent archive decisions in each initiating host's async context", async () => {
    const { runtime, request, callback, finish } = fixture();
    const activeReader = new AsyncLocalStorage<string>();
    const authorize: InstructionOriginArchive = async (event) => {
      await setImmediate();
      return { accepted: event.action === "disclose" && event.reader.id === activeReader.getStore() };
    };
    const other = { ...reader, id: "another-reader" };
    const start = (who: typeof reader) => activeReader.run(who.id, () =>
      runtime.identities.instructionOriginVerify(who, link, authorize));
    const first = start(reader);
    const a = request("verify");
    const second = start(other);
    const b = request("verify");
    await callback(b, { ...disclose, reader: other }, true);
    await callback(a, disclose, true);
    finish(b, { verified: true });
    finish(a, { verified: true });
    await Promise.all([first, second]);
  });

  it("reserves the exact edit, records its fresh commit and checks each read separately", async () => {
    const { runtime, sent, request, callback, finish } = fixture();
    const events: InstructionArchiveRequest[] = [];
    const archive: InstructionOriginArchive = async (event) => {
      events.push(event);
      return { accepted: true };
    };
    const saving = runtime.identities.instructionOriginReserve(options, archive);
    const save = request("reserve", {
      name: "scout", request_id: "req.1", expected_spec_digest: options.expectedSpecDigest,
      source: options.source, words, include_forks: true,
    });
    await callback(save, reserve, true);
    await callback(save, committed, true);
    finish(save, { change, pending: link });
    const saved = await saving;
    assert.deepEqual(saved.pending, link);
    assert.equal(saved.change.agents[0].specDigest, edit.spec_digest);
    const completing = runtime.identities.instructionOriginComplete(link, archive);
    const done = request("complete", { pending: link });
    await callback(done, complete, true);
    finish(done, { link });
    assert.deepEqual(await completing, { link });
    for (let i = 0; i < 2; i++) {
      const verifying = runtime.identities.instructionOriginVerify(reader, link, archive);
      const read = request("verify", { reader, link });
      await callback(read, disclose, true);
      finish(read, { verified: true });
      assert.deepEqual(await verifying, { verified: true });
    }
    assert.deepEqual(events, [reserve, committed, complete, disclose, disclose]);
    assert.deepEqual(sent, []);
  });

  it("reports a committed change without claiming a pending link or retrying", async () => {
    const { runtime, sent, request, callback, finish } = fixture();
    const saving = runtime.identities.instructionOriginReserve(options, (event) => ({ accepted: event.action === "reserve" }));
    const id = request("reserve");
    await callback(id, reserve, true);
    await callback(id, committed, false);
    finish(id, { change, pending: null });
    const saved = await saving;
    assert.equal(saved.pending, null);
    assert.equal(saved.change.outcome, "done");
    assert.deepEqual(sent, []);
  });

  it("reports a later committed revision only as an unattributed change", async () => {
    // Two intervening writes restore the starting digest at a later revision.
    const later = edit.spec_revision + 2;
    for (const [revision, pending] of [
      [later, null], [later, link], [edit.previous_spec_revision, null], [2 ** 53, null],
    ] as const) {
      const { runtime, request, callback, finish } = fixture();
      const saving = runtime.identities.instructionOriginReserve(options, yes);
      const id = request("reserve");
      await callback(id, reserve, true);
      if (pending) await callback(id, committed, true);
      finish(id, {
        change: { ...change, agents: [{ ...change.agents[0], spec_revision: revision }] },
        pending,
      });
      if (revision === later && !pending) {
        const saved = await saving;
        assert.equal(saved.change.agents[0].specRevision, later);
        assert.equal(saved.pending, null);
      } else {
        await assert.rejects(saving, ContractMismatchError);
      }
    }
  });

  it("requires a fresh callback ID for the commit and rejects a mismatched completion", async () => {
    const { runtime, request, callback, finish } = fixture();
    const saving = runtime.identities.instructionOriginReserve(options, yes);
    const id = request("reserve");
    const reused = `cb-origin-1-${id}`;
    await callback(id, reserve, true, reused);
    await callback(id, committed, false, reused);
    finish(id, { change, pending: link });
    await assert.rejects(saving, ContractMismatchError);
    const completing = runtime.identities.instructionOriginComplete(link, yes);
    const done = request("complete");
    await callback(done, complete, true);
    finish(done, { link: { ...link, receipt_digest: edit.spec_digest } });
    await assert.rejects(completing, ContractMismatchError);
  });

  it("denies an archive decision that settles after its enclosing request", async () => {
    const { runtime, request, callback, finish } = fixture();
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    const verifying = runtime.identities.instructionOriginVerify(reader, link, async () => {
      await gate;
      return yes();
    });
    const id = request("verify");
    const late = callback(id, disclose, false);
    finish(id, { verified: true });
    await assert.rejects(verifying, ContractMismatchError);
    release();
    await late;
  });

  it("never forwards unsolicited, expired, duplicate or mismatched disclosure calls", async () => {
    const { runtime, request, callback, finish } = fixture();
    let calls = 0;
    const first = runtime.identities.instructionOriginVerify(reader, link, () => { calls++; return yes(); });
    const a = request("verify");
    const second = runtime.identities.instructionOriginVerify({ ...reader, id: "other" }, link, () => { calls++; return yes(); });
    const b = request("verify");
    await callback("expired", disclose, false);
    await callback(b, disclose, false);
    await callback(a, disclose, true);
    await callback(a, disclose, false);
    finish(a, { verified: true });
    assert.deepEqual(await first, { verified: true });
    await callback(a, disclose, false);
    finish(b, { verified: true });
    await assert.rejects(second, ContractMismatchError);
    assert.equal(calls, 1);
  });

  it("keeps thrown errors and extra archive fields off the wire", async () => {
    for (const handler of [
      () => { throw new Error(words); }, async () => { throw new Error(words); },
      () => ({ accepted: true, words }), () => true, () => ({ accepted: 1 }),
    ]) {
      const { runtime, request, callback, io } = fixture();
      const verifying = runtime.identities.instructionOriginVerify(reader, link, handler as InstructionOriginArchive);
      const id = request("verify");
      await callback(id, disclose, false);
      io._handleLine(JSON.stringify({
        jsonrpc: "2.0", id, error: { code: -32004, message: words, data: { kind: "instruction_origin_unavailable", words } },
      }));
      await assert.rejects(verifying, (error) => {
        assert.ok(error instanceof RpcError);
        assert.deepEqual(error.data, { kind: "instruction_origin_unavailable" });
        assert.ok(!error.message.includes(words));
        return true;
      });
    }
  });

  it("rejects malformed, cross-request and unsafe native callback records before invoking the host", async () => {
    for (const bad of [
      { ...edit, words }, { ...edit, operation_id: edit.operation_id + "2" },
      { ...edit, life: "unknown" }, { ...edit, applied: { ...edit.applied, key: "other" } },
      { ...edit, source: { ...edit.source, words } }, { ...edit, requester: { kind: "host", surface: "console" } },
      { ...edit, target_generation: JSON.parse("18446744073709551615") },
      { ...edit, member: { ...edit.member, generation: JSON.parse("9007199254740993") } },
      { ...edit, applied: { ...edit.applied, revision: 2 ** 53 } },
    ]) {
      const { runtime, request, callback, finish } = fixture();
      let called = false;
      const operation = runtime.identities.instructionOriginReserve(options, () => { called = true; return yes(); });
      const id = request("reserve");
      await callback(id, { action: "reserve", edit: bad }, false);
      assert.equal(called, false);
      finish(id, { change, pending: null });
      await assert.rejects(operation, ContractMismatchError);
    }
  });

  it("rejects extra, mismatched or unacknowledged results without disclosing words", async () => {
    for (const result of [
      { pending: link, change }, { pending: null, change, words },
      { change: { ...change, agents: [] }, pending: null },
      { change: { ...change, operation_id: "unrelated" }, pending: null },
      { change: { ...change, agents: [{ ...change.agents[0], words }] }, pending: null },
    ]) {
      const { runtime, request, callback, finish } = fixture();
      const operation = runtime.identities.instructionOriginReserve(options, yes);
      const id = request("reserve");
      await callback(id, reserve, true);
      finish(id, result);
      await assert.rejects(operation, ContractMismatchError);
    }
    for (const result of [{ verified: 1 }, { verified: true, words }, null]) {
      const { runtime, request, callback, finish } = fixture();
      const operation = runtime.identities.instructionOriginVerify(reader, link, yes);
      const id = request("verify");
      await callback(id, disclose, true);
      finish(id, result);
      await assert.rejects(operation, ContractMismatchError);
    }
  });

  it("requires explicit opt-in, the exact words, a qualified reader and safe integers before writing", async () => {
    const { runtime, sent } = fixture();
    await assert.rejects(runtime.identities.instructionOriginReserve(options, undefined!), ContractMismatchError);
    await assert.rejects(runtime.identities.instructionOriginReserve({ ...options, words: words.trim() }, yes), ContractMismatchError);
    await assert.rejects(runtime.identities.instructionOriginReserve({ ...options, includeForks: false as true }, yes), ContractMismatchError);
    await assert.rejects(runtime.identities.instructionOriginVerify({ ...reader, id: "" }, link, yes), ContractMismatchError);
    await assert.rejects(runtime.identities.instructionOriginVerify(undefined!, link, yes), ContractMismatchError);
    const rounded = { ...link, edit: { ...edit, target_generation: JSON.parse("9007199254740993") } };
    await assert.rejects(runtime.identities.instructionOriginComplete(rounded, yes), ContractMismatchError);
    await assert.rejects(runtime.identities.instructionOriginVerify(reader, rounded, yes), ContractMismatchError);
    await assert.rejects(runAsToolCallback(() => runtime.identities.instructionOriginVerify(reader, link, yes)), ContractMismatchError);
    assert.deepEqual(sent, []);
  });
});
