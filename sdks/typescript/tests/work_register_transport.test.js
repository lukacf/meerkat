// One authenticated connection, used by the three public register methods.
// The token line is private to these fixtures, outside the JSON-RPC protocol.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { it } from "node:test";
import { MeerkatClient, MeerkatError, WorkRegisterClient, workRegisterRefusal } from "../dist/index.js";

// The test issues one call at a time on its own connection.
async function connect(t, { address, token }) {
  const [host, port] = address.split(":");
  assert.equal(host, "127.0.0.1");
  const socket = createConnection({ host, port: Number(port) });
  t.after(() => socket.destroy());
  await once(socket, "connect");
  socket.setTimeout(10_000, () => socket.destroy());
  const lines = createInterface({ input: socket })[Symbol.asyncIterator]();
  socket.write(token + "\n");
  let next = 0;
  const register = MeerkatClient.forWorkRegister(async (method, params) => {
    const id = ++next;
    socket.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    const { done, value } = await lines.next();
    assert.equal(done, false, "register host closed before replying");
    const reply = JSON.parse(value);
    assert.equal(reply.jsonrpc, "2.0");
    assert.equal(reply.id, id);
    if (reply.error) {
      const { code, message, data } = reply.error;
      throw new MeerkatError(String(code), message, data);
    }
    return reply.result;
  });
  return { register, socket };
}

it("uses a host-bound loopback connection without stdio and preserves typed refusals", { timeout: 15_000 }, async (t) => {
  const token = randomUUID();
  const calls = [];
  const server = createServer((socket) => {
    const lines = createInterface({ input: socket });
    let authenticated = false;
    lines.on("line", (line) => {
      if (!authenticated) {
        if (line !== token) return socket.destroy();
        authenticated = true;
        return;
      }
      const { id, method, params } = JSON.parse(line);
      calls.push([method, params]);
      const reply = { jsonrpc: "2.0", id };
      if (calls.length === 1) {
        reply.result = { outcome: "committed", receipt: {
          step: "open", responsibility_id: "resp-1", responsibility_version: 1,
          at: "2026-12-12T08:00:00Z",
          identity: { key: "open-release", request_digest: "v1:sha256:" + "1".repeat(64) },
        } };
      } else {
        reply.error = { code: -32602, message: "refused", data: { work_register_refusal: { code: "actor_required" } } };
      }
      socket.write(JSON.stringify(reply) + "\n");
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const { register } = await connect(t, { address: "127.0.0.1:" + server.address().port, token });
  assert.ok(register instanceof WorkRegisterClient);
  assert.equal(register.connect, undefined);
  const open = { input_key: "open-release", input: { step: "open", work_id: "work-1" } };
  const committed = await register.submitWorkGraphRegisterInput(open);
  assert.equal(committed.outcome, "committed");
  const responsibility_id = committed.receipt.responsibility_id;
  const citation = {
    responsibility_id, work_id: "work-1", topic: "release.cut",
    proposal_id: "proposal-1", ruling_id: "ruling-1", namespace: "ops", key: "notes",
  };
  const denied = (error) => workRegisterRefusal(error)?.code === "actor_required";
  await assert.rejects(register.readWorkGraphRegister({ responsibilityId: responsibility_id }), denied);
  await assert.rejects(register.citeWorkGraphInstruction(citation), denied);
  await assert.rejects(register.submitWorkGraphRegisterInput(open), denied);
  assert.deepEqual(calls, [
    ["workgraph/register/input", open],
    ["workgraph/register/read", { responsibility_id }],
    ["workgraph/register/cite", citation],
    ["workgraph/register/input", open],
  ]);
});

const fixture = process.env.MEERKAT_REGISTER_RPC_FIXTURE;
it("reads, writes and replays through the Rust register server as a consulted participant", {
  skip: !fixture && "set MEERKAT_REGISTER_RPC_FIXTURE to the meerkat-rpc test binary",
  timeout: 30_000,
}, async (t) => {
  const home = mkdtempSync(join(tmpdir(), "rkat-register-test-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const child = spawn(fixture, [
    "--ignored", "--exact", "handlers::workgraph::register_read_rows::register_input_sdk_fixture", "--nocapture",
  ], { env: { PATH: process.env.PATH, HOME: home }, stdio: ["ignore", "pipe", "inherit"] });
  t.after(() => { if (child.exitCode === null) child.kill(); });
  await once(child, "spawn");
  const exited = once(child, "close");
  let ready;
  for await (const line of createInterface({ input: child.stdout })) {
    if (line.startsWith("REGISTER_FIXTURE ")) {
      ready = JSON.parse(line.slice("REGISTER_FIXTURE ".length));
      break;
    }
  }
  assert.ok(ready, "the test binary must contain the SDK fixture");
  const { register, socket } = await connect(t, ready);
  const snapshot = await register.readWorkGraphRegister({ workId: ready.work_id });
  assert.equal(snapshot.reader_role, "consulted");
  assert.equal(snapshot.responsibility.id, ready.responsibility_id);
  assert.equal(snapshot.responsibility.version, ready.version);
  const base = { responsibility_id: ready.responsibility_id, expected_version: ready.version };
  const proposal = {
    input_key: "sdk-review", input: { step: "propose", ...base, scope: ["release.cut"], question: "Release on Friday?" },
  };
  const first = await register.submitWorkGraphRegisterInput(proposal);
  assert.equal(first.outcome, "committed");
  assert.deepEqual(await register.submitWorkGraphRegisterInput(proposal), { outcome: "replayed", receipt: first.receipt });
  const changed = { ...proposal, input: { ...proposal.input, question: "Release on Monday?" } };
  assert.equal((await register.submitWorkGraphRegisterInput(changed)).outcome, "conflict");
  await assert.rejects(register.submitWorkGraphRegisterInput({ ...changed, input_key: "stale" }),
    (error) => workRegisterRefusal(error)?.code === "stale_register_version");
  await assert.rejects(register.submitWorkGraphRegisterInput({
    input_key: "sdk-rule", input: {
      step: "rule", responsibility_id: ready.responsibility_id, expected_version: first.receipt.responsibility_version,
      proposal_id: first.receipt.proposal_id, verdict: "approved", statement: "Release.",
    },
  }), (error) => workRegisterRefusal(error)?.code === "not_the_decider");
  // The server exits when the test connection closes.
  socket.end();
  assert.deepEqual(await exited, [0, null]);
});
