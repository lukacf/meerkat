// The time limit of a host tool call, and its cut, on the host side.
//
// The gateway waits for the answer to `callback/call_tool` for a limited
// time. It says with every call what the call has left (`time_limit_ms`),
// advertises its own limit in the `accepted` answer of `meta/init`
// (`host_tool_call_time_limit_ms`), and tells the host when it stopped
// waiting at a time bound (`callback/call_tool/cut`, with the call's id, the
// reason and the bound).
//
// The SDK passes the call to a tool handler as its optional third argument,
// aborts the signal of a cut call with a typed error, writes no answer for
// it, and reports the gateway's limit on the runtime. Its own wait for a
// handler stays as the backstop, and names itself as the reason.
import assert from "node:assert/strict";
import { describe, it } from "node:test";

import * as sdk from "../src/index.js";
import { CallbackDispatcher } from "../src/agent-builder.js";
import { SessionBuildOptions } from "../src/models.js";
import { PersistentTransport } from "../src/transport.js";

const CUT_METHOD = "callback/call_tool/cut";
const GATEWAY_LIMIT = "host_tool_call_time_limit";

type Tool = (args: Record<string, unknown>, requester?: unknown, call?: any) => unknown;

/** A transport wired to a dispatcher that serves `tools` in the build scope
 * `s1`, and every line it writes to the gateway. */
async function host(
  tools: Record<string, Tool>,
): Promise<{ transport: PersistentTransport; writes: Array<Record<string, unknown>> }> {
  const dispatcher = new CallbackDispatcher();
  dispatcher.registerBuilder({
    async buildAgent(options: SessionBuildOptions): Promise<void> {
      for (const [name, handler] of Object.entries(tools)) {
        options.registerTool(name, handler as any);
      }
    },
  });
  await dispatcher.handleCallback("callback/build_agent", { options: { scope_id: "s1" } });
  const transport = new PersistentTransport("unused-test-gateway");
  const writes: Array<Record<string, unknown>> = [];
  (transport as any)._writeLine = (value: Record<string, unknown>) => {
    writes.push(value);
  };
  transport.setCallbackHandler((method, params, context) =>
    dispatcher.handleCallback(method, params, context),
  );
  return { transport, writes };
}

/** The gateway sends one `callback/call_tool`. */
function callTool(
  transport: PersistentTransport,
  callbackId: string,
  tool: string,
  extra: Record<string, unknown> = {},
): void {
  (transport as any)._handleCallback({
    jsonrpc: "2.0",
    id: callbackId,
    method: "callback/call_tool",
    params: { scope_id: "s1", tool, arguments: {}, ...extra },
  });
}

/** The gateway tells the host it stopped waiting for one call. */
function cut(
  transport: PersistentTransport,
  callbackId: string,
  tool: string,
  reason: string,
  limitMs: number,
): void {
  (transport as any)._handleCallback({
    jsonrpc: "2.0",
    method: CUT_METHOD,
    params: { callback_id: callbackId, scope_id: "s1", tool, reason, limit_ms: limitMs },
  });
}

const settle = (ms = 20): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

/** A tool that works until its call's signal aborts, then rejects with the
 * signal's reason. It keeps every call it received. */
function slowTool(seen: any[]): Tool {
  return (_args, _requester, call) => {
    seen.push(call);
    return new Promise((_resolve, reject) => {
      call.signal.addEventListener("abort", () => reject(call.signal.reason), { once: true });
    });
  };
}

describe("host tool call time limit", () => {
  it("aborts a cut call's signal with the typed cut and writes no answer", async () => {
    const seen: any[] = [];
    const { transport, writes } = await host({ slow: slowTool(seen) });

    callTool(transport, "cb-1", "slow", { time_limit_ms: 119_950 });
    await settle();
    const call = seen[0];
    assert.ok(call, "a tool handler receives the call as its third argument");
    assert.equal(call.tool, "slow");
    assert.equal(call.timeLimitMs, 119_950);
    assert.equal(call.signal.aborted, false);

    cut(transport, "cb-1", "slow", GATEWAY_LIMIT, 120_000);
    await settle();
    assert.equal(call.signal.aborted, true, "the cut aborts the call's signal");
    const reason = call.signal.reason;
    assert.ok(reason instanceof sdk.HostToolCallCutError, String(reason));
    assert.equal(reason.reason, GATEWAY_LIMIT);
    assert.equal(reason.limitMs, 120_000);
    assert.equal(reason.tool, "slow");
    // The gateway no longer waits: the handler's rejection is not answered.
    assert.deepEqual(writes, []);
  });

  it("writes no late answer for a cut call whose handler takes no call", async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const { transport, writes } = await host({
      slow: async () => {
        await gate;
        return "late";
      },
    });

    callTool(transport, "cb-1", "slow", { time_limit_ms: 120_000 });
    await settle();
    cut(transport, "cb-1", "slow", "tool_timeout", 2_000);
    release();
    await settle();
    assert.deepEqual(writes, [], "an answer nobody waits for is not written");
  });

  it("ends only the call a cut names", async () => {
    const seen: any[] = [];
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const answered: any[] = [];
    const { transport, writes } = await host({
      answers: async (_args, _requester, call) => {
        answered.push(call);
        await gate;
        return "done";
      },
      slow: slowTool(seen),
    });

    callTool(transport, "cb-1", "answers", { time_limit_ms: 120_000 });
    callTool(transport, "cb-2", "slow", { time_limit_ms: 120_000 });
    await settle();
    cut(transport, "cb-2", "slow", GATEWAY_LIMIT, 120_000);
    await settle();
    assert.equal(seen[0].signal.aborted, true, "the named call is cut");
    assert.equal(answered[0].signal.aborted, false, "the other call stands");

    release();
    await settle();
    assert.deepEqual(writes, [{ jsonrpc: "2.0", id: "cb-1", result: { content: "done" } }]);
  });

  it("ignores a cut for a call that already answered", async () => {
    const received: any[] = [];
    const { transport, writes } = await host({
      quick: async (_args, _requester, call) => {
        received.push(call);
        return "done";
      },
    });

    callTool(transport, "cb-1", "quick", { time_limit_ms: 120_000 });
    await settle();
    assert.deepEqual(writes, [{ jsonrpc: "2.0", id: "cb-1", result: { content: "done" } }]);
    cut(transport, "cb-1", "quick", GATEWAY_LIMIT, 120_000);
    await settle();
    assert.equal(received[0].signal.aborted, false);
    assert.equal(writes.length, 1, "nothing more is written");
  });

  it("passes a call that names no limit, and a call made outside a transport", async () => {
    const received: any[] = [];
    const quick: Tool = async (_args, _requester, call) => {
      received.push(call);
      return "done";
    };
    const { transport, writes } = await host({ quick });
    // An older gateway names no limit.
    callTool(transport, "cb-1", "quick");
    await settle();
    assert.equal(received[0].tool, "quick");
    assert.equal(received[0].timeLimitMs, null);
    assert.equal(received[0].signal.aborted, false);
    assert.deepEqual(writes[0].result, { content: "done" });

    // A host that calls the dispatcher itself.
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerBuilder({
      async buildAgent(options: SessionBuildOptions): Promise<void> {
        options.registerTool("quick", quick as any);
      },
    });
    await dispatcher.handleCallback("callback/build_agent", { options: { scope_id: "s1" } });
    const result = await dispatcher.handleCallback("callback/call_tool", {
      scope_id: "s1",
      tool: "quick",
      arguments: {},
      time_limit_ms: 5_000,
    });
    assert.deepEqual(result, { content: "done" });
    assert.equal(received[1].timeLimitMs, 5_000);
    assert.equal(received[1].signal.aborted, false);
  });

  it("keeps the SDK's own wait as the backstop, which names itself", async () => {
    const seen: any[] = [];
    const { transport, writes } = await host({ slow: slowTool(seen) });
    (transport as any)._providerCallbackCompletionMs = 10;

    callTool(transport, "cb-1", "slow");
    await settle(40);
    const reason = seen[0].signal.reason;
    assert.ok(reason instanceof sdk.HostToolCallCutError, String(reason));
    assert.equal(reason.reason, "host_completion_deadline");
    assert.equal(reason.limitMs, 10);
    // Unlike a cut the gateway made, the backstop answers: a gateway that
    // tells of no cut is still waiting.
    assert.equal(writes.length, 1);
    assert.equal(writes[0].id, "cb-1");
    assert.match(
      String((writes[0].error as Record<string, unknown>).message),
      /125s host completion deadline/,
    );
  });

  it("parses a cut and keeps a reason it does not know", () => {
    assert.deepEqual(
      sdk.parseHostToolCallCut({ callback_id: "cb-1", reason: GATEWAY_LIMIT, limit_ms: 120_000 }),
      { reason: GATEWAY_LIMIT, limitMs: 120_000 },
    );
    assert.deepEqual(sdk.parseHostToolCallCut({ reason: "a_later_reason" }), {
      reason: "a_later_reason",
      limitMs: null,
    });
    for (const raw of [undefined, null, "cut", [], {}, { reason: "" }, { reason: 7 }]) {
      assert.equal(sdk.parseHostToolCallCut(raw), undefined, JSON.stringify(raw));
    }
  });
});

async function initialized(result: Record<string, unknown>): Promise<PersistentTransport> {
  const transport = new PersistentTransport("unused-test-gateway");
  (transport as any)._sendAsyncWithTimeout = async () => ({ jsonrpc: "2.0", id: "init", result });
  await transport.sendAsync({ jsonrpc: "2.0", id: "init", method: "meta/init", params: {} });
  return transport;
}

function runtimeWith(transport?: PersistentTransport): sdk.MetaRuntime {
  return new sdk.MetaRuntime((sdk.Meta.builder() as any)._config, transport as any);
}

describe("gateway host tool call time limit", () => {
  it("reports the limit the gateway advertised, and nothing invalid", async () => {
    const cases: Array<[Record<string, unknown>, number | null]> = [
      [{ init_state: "accepted", host_tool_call_time_limit_ms: 120_000 }, 120_000],
      [{ init_state: "accepted", host_tool_call_time_limit_ms: 45_000 }, 45_000],
      [{ init_state: "accepted", host_tool_call_time_limit_ms: "120000" }, null],
      [{ init_state: "accepted", host_tool_call_time_limit_ms: 0 }, null],
      [{ init_state: "accepted", host_tool_call_time_limit_ms: 1.5 }, null],
      [{ init_state: "accepted" }, null],
    ];
    for (const [result, expected] of cases) {
      const runtime = runtimeWith(await initialized(result));
      assert.equal((runtime as any).hostToolCallTimeLimitMs, expected, JSON.stringify(result));
    }
  });

  it("reports no limit before a gateway is negotiated, and a replacement inherits none", async () => {
    assert.equal((runtimeWith() as any).hostToolCallTimeLimitMs, null);
    assert.equal(
      (runtimeWith(new PersistentTransport("unused-test-gateway")) as any).hostToolCallTimeLimitMs,
      null,
    );
    const transport = await initialized({
      init_state: "accepted",
      host_tool_call_time_limit_ms: 120_000,
    });
    assert.equal((runtimeWith(transport) as any).hostToolCallTimeLimitMs, 120_000);
    // The replacement child has negotiated nothing yet (this one cannot start).
    transport.start();
    assert.equal((runtimeWith(transport) as any).hostToolCallTimeLimitMs, null);
    await settle(50);
  });
});
