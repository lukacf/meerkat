// The dedupe key of a host tool call, on the host side.
//
// A call an agent's run makes in a tool round has a dedupe key: the run, the
// round, the call's id, and a digest of the tool's name and the call's
// arguments. Delivery is at least once: a run that is resumed after a
// restart sends the calls of a round whose results were not committed again,
// under the same key. The gateway sends the key with `callback/call_tool` as
// `dedupe_key`.
//
// The SDK hands it to a tool handler on the call, its optional third
// argument, typed, as `dedupeKey`. A call without a key (one made outside a
// tool round, or one sent by a gateway that sends none) has no `dedupeKey`,
// and neither has a call whose key is not complete: the key is advisory and
// never fails a call. A handler that takes no call is served as before.
import assert from "node:assert/strict";
import { describe, it } from "node:test";

import * as sdk from "../src/index.js";
import { CallbackDispatcher } from "../src/agent-builder.js";
import { SessionBuildOptions } from "../src/models.js";
import { PersistentTransport } from "../src/transport.js";

const WIRE_KEY = {
  run_id: "0199f3a2-5c1d-7e4b-9a10-3f6d2b8c4e71",
  round: 2,
  call_id: "toolu_01JX4PQ8V2",
  call_digest: "e979128b57a17e7b86ca9fb7cc3fef6e145fefecccb9cfdd01ff1de0736f8403",
};

const KEY: sdk.ToolCallDedupeKey = {
  runId: WIRE_KEY.run_id,
  round: 2,
  callId: WIRE_KEY.call_id,
  callDigest: WIRE_KEY.call_digest,
};

type Tool = (
  args: Record<string, unknown>,
  requester?: unknown,
  call?: sdk.HostToolCall,
) => unknown;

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

const settle = (ms = 20): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

/** A tool that keeps the call it was given and answers. */
function keeping(calls: Array<sdk.HostToolCall | undefined>): Tool {
  return (_args, _requester, call) => {
    calls.push(call);
    return "done";
  };
}

describe("host tool call dedupe key", () => {
  it("hands the call's dedupe key to a tool handler on its call", async () => {
    const calls: Array<sdk.HostToolCall | undefined> = [];
    const { transport, writes } = await host({ charge: keeping(calls) });

    callTool(transport, "cb-1", "charge", { dedupe_key: WIRE_KEY, time_limit_ms: 119_950 });
    await settle();

    assert.equal(calls.length, 1);
    assert.deepEqual(calls[0]?.dedupeKey, KEY);
    // The call's other facts are as before, and the handler's answer is sent.
    assert.equal(calls[0]?.tool, "charge");
    assert.equal(calls[0]?.timeLimitMs, 119_950);
    assert.equal(writes.length, 1);
    assert.equal(writes[0]?.id, "cb-1");
    assert.equal(writes[0]?.error, undefined);
  });

  it("gives a call that is sent again a key equal to the first", async () => {
    // The gateway sends a call again after a restart as a new request with
    // the same key: a host that records the key with the effect finds it.
    const calls: Array<sdk.HostToolCall | undefined> = [];
    const { transport, writes } = await host({ charge: keeping(calls) });

    callTool(transport, "cb-1", "charge", { dedupe_key: WIRE_KEY });
    callTool(transport, "cb-7", "charge", { dedupe_key: { ...WIRE_KEY } });
    await settle();

    assert.equal(writes.length, 2);
    assert.ok(calls[0]?.dedupeKey, "the first call carries its key");
    assert.deepEqual(calls[1]?.dedupeKey, calls[0]?.dedupeKey);
  });

  it("gives a call without a key no dedupeKey", async () => {
    const calls: Array<sdk.HostToolCall | undefined> = [];
    const { transport, writes } = await host({ charge: keeping(calls) });

    callTool(transport, "cb-1", "charge");
    await settle();

    const call = calls[0];
    assert.ok(call, "the handler receives the call");
    assert.equal(call.dedupeKey, undefined);
    // No member at all, not a member that holds undefined.
    assert.equal("dedupeKey" in call, false, "the call has no dedupeKey member");
    assert.equal(writes[0]?.error, undefined);
  });

  it("reads a key that is not complete as absent, and the call runs", async () => {
    const incomplete: unknown[] = [
      "0199f3a2",
      {},
      [WIRE_KEY],
      { ...WIRE_KEY, run_id: undefined },
      { ...WIRE_KEY, call_digest: undefined },
      { ...WIRE_KEY, run_id: 7 },
      { ...WIRE_KEY, round: "2" },
      { ...WIRE_KEY, round: -1 },
      { ...WIRE_KEY, round: 1.5 },
      { ...WIRE_KEY, call_id: null },
      { ...WIRE_KEY, call_digest: 5 },
    ];
    for (const key of incomplete) {
      const calls: Array<sdk.HostToolCall | undefined> = [];
      const { transport, writes } = await host({ charge: keeping(calls) });

      callTool(transport, "cb-1", "charge", { dedupe_key: key });
      await settle();

      const call = calls[0];
      assert.ok(call, `the handler receives the call: ${JSON.stringify(key)}`);
      assert.equal(call.dedupeKey, undefined, JSON.stringify(key));
      // Left out, as for a call without a key: no member that holds undefined.
      assert.equal("dedupeKey" in call, false, JSON.stringify(key));
      assert.equal(writes[0]?.error, undefined, JSON.stringify(key));
    }
  });

  it("ignores members a newer gateway adds to a key", async () => {
    const calls: Array<sdk.HostToolCall | undefined> = [];
    const { transport } = await host({ charge: keeping(calls) });

    callTool(transport, "cb-1", "charge", { dedupe_key: { ...WIRE_KEY, attempt: 3 } });
    await settle();

    assert.deepEqual(calls[0]?.dedupeKey, KEY);
  });

  it("parses a wire key with the exported function", () => {
    assert.deepEqual(sdk.parseToolCallDedupeKey(WIRE_KEY), KEY);
    assert.equal(sdk.parseToolCallDedupeKey(undefined), undefined);
    assert.equal(sdk.parseToolCallDedupeKey({ ...WIRE_KEY, round: true }), undefined);
  });

  it("serves a handler that takes no call when the request carries a key", async () => {
    // A host written before the key existed: its handler takes the arguments
    // only, and a request that carries a key is served the same.
    const seen: Array<Record<string, unknown>> = [];
    const { transport, writes } = await host({
      charge: (args) => {
        seen.push(args);
        return "charged";
      },
    });

    callTool(transport, "cb-1", "charge", { dedupe_key: WIRE_KEY });
    await settle();

    assert.deepEqual(seen, [{}]);
    assert.equal(writes.length, 1);
    assert.equal(writes[0]?.id, "cb-1");
    assert.equal(writes[0]?.error, undefined);
  });
});
