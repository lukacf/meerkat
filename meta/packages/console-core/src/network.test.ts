import assert from "node:assert/strict";
import test from "node:test";
import { callConsoleRpc as sharedRpc, fetchJson as sharedFetchJson, readConsoleBlob as sharedReadBlob, subscribeTimelineEvents as sharedSubscribe, sendConsole as sharedSend, sendConsoleMultipart as sharedMultipart } from "./network";
import { callConsoleRpc as stockRpc, fetchJson as stockFetchJson, readConsoleBlob as stockReadBlob, subscribeTimelineEvents as stockSubscribe, sendConsole as stockSend, sendConsoleMultipart as stockMultipart } from "../../../console/src/lib/network";
import { CONSOLE_CROSS_ORIGIN_REQUEST_HEADERS, CONSOLE_REMOTE_REACH_REFUSAL } from "./contract";
import { noteListedGateways } from "./listed-gateways";
import type { ConsoleTransportState } from "./timeline-subscription";
import type { ConsoleFrame } from "./runtime-types";

const encoder = new TextEncoder();
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
for (const [name, send, multipart] of [
  ["shared", sharedSend, sharedMultipart], ["stock", stockSend, stockMultipart],
] as const) {
  test(`${name}: JSON and multipart sends require an explicit owner receipt and preserve canonical alias resolution`, async () => {
    const original = globalThis.fetch;
    let receipt: unknown;
    const sent: Array<Record<string, unknown>> = [];
    globalThis.fetch = (async (_url, init) => {
      const payload = init?.body instanceof FormData
        ? JSON.parse(String(init.body.get("payload")))
        : JSON.parse(String(init?.body));
      sent.push(payload.params);
      return Response.json({ jsonrpc: "2.0", id: payload.id, result: receipt });
    }) as typeof fetch;
    const invoke = [
      () => send("", "reviewer", "Review this", "console:test", "stable-key"),
      () => multipart("", "reviewer", "Review this", [], "console:test", "stable-key"),
    ];
    try {
      for (const call of invoke) {
        for (receipt of [
          null, {}, { interaction_id: 123 }, { interaction_id: "real-id" },
          { interaction_id: 123, identity: "reviewer" },
          { interaction_id: "  ", identity: "reviewer" },
          { interaction_id: "real-id", identity: " " },
          { interaction_id: "real-id", identity: "reviewer", input_frame_id: 123 },
          { interaction_id: "real-id", identity: "reviewer", input_frame_id: " " },
        ]) await assert.rejects(call, /invalid acceptance payload/);
        receipt = { interaction_id: "owner-interaction", identity: "reviewer", input_frame_id: "owner-frame" };
        const accepted = await call();
        assert.equal(accepted.interaction_id, "owner-interaction");
        assert.equal(accepted.identity, "reviewer");
        assert.equal(accepted.input_frame_id, "owner-frame");
        receipt = { interaction_id: "canonical-interaction", identity: "mob/canonical-reviewer", input_frame_id: "canonical-frame" };
        const canonical = await call();
        assert.equal(canonical.identity, "mob/canonical-reviewer");
        assert.equal(canonical.input_frame_id, "canonical-frame");
      }
      assert.ok(sent.every(params => params.origin_kind === "operator"));
      assert.ok(sent.every(params => params.idempotency_key === "stable-key"));
    } finally { globalThis.fetch = original; }
  });
}
function block(id: number, event = "text_delta") {
  return `id: console:${id}\nevent: console_frame\ndata: ${JSON.stringify({ type: "console_frame", frame: { id: `frame:${id}`, cursor: `console:${id}`, kind: event, payload: { text: String(id) } } })}\n\n`;
}
for (const [name, subscribe] of [["shared", sharedSubscribe], ["stock", stockSubscribe]] as const) {
  test(`${name}: 25,000-frame continuous delivery preserves order through the public transport`, async () => {
    const original = globalThis.fetch;
    let cancelled = false;
    globalThis.fetch = (async () => new Response(new ReadableStream({
      start(controller) {
        for (let start = 0; start < 25_000; start += 100) {
          controller.enqueue(encoder.encode(Array.from({ length: 100 }, (_, offset) => block(start + offset)).join("")));
        }
      }, cancel() { cancelled = true; },
    }))) as typeof fetch;
    let count = 0;
    const states: ConsoleTransportState[] = [];
    let stop = () => {};
    try {
      const complete = new Promise<void>((resolve) => {
        stop = subscribe("", {}, (frame) => {
          assert.equal(frame.cursor, `console:${count++}`);
          if (count === 25_000) resolve();
        }, { onTransportState: (state) => states.push(state) });
      });
      await complete;
      stop();
      await tick();
      assert.equal(count, 25_000);
      assert.equal(cancelled, true);
      assert.equal(states.some((state) => state.phase === "live"), false, "frames alone cannot prove replay completion");
    } finally { stop(); globalThis.fetch = original; }
  });

  for (const httpStatus of [401, 403, 503]) {
    test(`${name}: HTTP ${httpStatus} reports transport state and never invents replay loss`, async () => {
      const original = globalThis.fetch;
      const frames: ConsoleFrame[] = [];
      const states: ConsoleTransportState[] = [];
      let requests = 0;
      globalThis.fetch = (async () => { requests++; return new Response("unavailable", { status: httpStatus }); }) as typeof fetch;
      const stop = subscribe("", {}, (frame) => frames.push(frame), { onTransportState: (state) => states.push(state) });
      try {
        await tick();
        assert.equal(states.at(-1)?.phase, httpStatus === 401 ? "authentication-required" : httpStatus === 403 ? "forbidden" : "retrying");
        assert.equal(states.at(-1)?.httpStatus, httpStatus);
        assert.deepEqual(frames, []);
        assert.equal(requests, 1);
      } finally { stop(); globalThis.fetch = original; }
    });
  }

  test(`${name}: accepted snapshot marker is required for live and callback throw retains accepted cursor`, async () => {
    const original = globalThis.fetch;
    let requests = 0;
    let cancelled = false;
    globalThis.fetch = (async () => {
      requests++;
      return new Response(new ReadableStream({
        start(controller) { controller.enqueue(encoder.encode(block(1) + 'id: console:2\nevent: snapshot_complete\ndata: {"cursor":"console:2"}\n\n' + block(3))); },
        cancel() { cancelled = true; },
      }));
    }) as typeof fetch;
    const states: ConsoleTransportState[] = [];
    const stop = subscribe("", {}, (frame) => {
      if (frame.event === "snapshot_complete") throw new Error("snapshot rejected");
    }, { onTransportState: (state) => states.push(state) });
    try {
      await tick();
      assert.equal(stop.cursor(), "console:1");
      assert.equal(states.at(-1)?.phase, "consumer-failed");
      assert.equal(states.some((state) => state.phase === "live"), false);
      assert.equal(cancelled, true);
      assert.equal(requests, 1);
    } finally { stop(); globalThis.fetch = original; }
  });

  test(`${name}: typed replay errors stop at the accepted cursor until the controller repairs history`, async () => {
    const original = globalThis.fetch;
    const frames: ConsoleFrame[] = [];
    let requests = 0;
    globalThis.fetch = (async () => {
      requests++;
      return new Response(JSON.stringify({ error: "replay_unavailable", requested_cursor: "console:1", latest_cursor: "console:900" }), { status: 409 });
    }) as typeof fetch;
    const stop = subscribe("", { after: "console:1" }, (frame) => frames.push(frame));
    try {
      await tick();
      assert.equal(frames[0]?.event, "replay_unavailable");
      assert.equal(stop.cursor(), "console:1");
      assert.equal(requests, 1);
    } finally { stop(); globalThis.fetch = original; }
  });

  test(`${name}: cursorless source resets remain protocol gaps`, async () => {
    const original = globalThis.fetch;
    globalThis.fetch = (async () => new Response('event: replay_unavailable\ndata: {"reason":"source_reset","source_kind":"agent"}\n\n')) as typeof fetch;
    const frames: ConsoleFrame[] = [];
    const stop = subscribe("", {}, (frame) => frames.push(frame));
    try {
      await tick();
      assert.equal(frames.length, 1);
      assert.deepEqual(frames[0].data, { reason: "source_reset", source_kind: "agent" });
    } finally { stop(); globalThis.fetch = original; }
  });

  test(`${name}: snapshot completion establishes live, terminal turn does not end a subscription`, async () => {
    const original = globalThis.fetch;
    globalThis.fetch = (async () => new Response(new ReadableStream({
      start(controller) { controller.enqueue(encoder.encode('id: console:1\nevent: snapshot_complete\ndata: {"cursor":"console:1"}\n\n' + block(2, "run_completed") + block(3))); },
    }))) as typeof fetch;
    const states: ConsoleTransportState[] = [];
    const frames: ConsoleFrame[] = [];
    const stop = subscribe("", {}, (frame) => frames.push(frame), { onTransportState: (state) => states.push(state) });
    try {
      await tick();
      assert.equal(states.at(-1)?.phase, "live");
      assert.deepEqual(frames.map((frame) => frame.event), ["snapshot_complete", "run_completed", "text_delta"]);
    } finally { stop(); globalThis.fetch = original; }
  });
}

for (const [name, subscribe] of [["shared", sharedSubscribe], ["stock", stockSubscribe]] as const) {
  for (const rejected of [1, 2]) {
    test(`${name}: throw on frame ${rejected} stops retry and keeps the last accepted frontier`, async () => {
      const original = globalThis.fetch;
      const states: ConsoleTransportState[] = [];
      globalThis.fetch = (async () => new Response(block(1) + block(2) + block(3))) as typeof fetch;
      const seen: string[] = [];
      const stop = subscribe("", { after: "console:0" }, (frame) => {
        if (frame.cursor === `console:${rejected}`) throw new Error("rejected");
        seen.push(frame.cursor!);
      }, { onTransportState: (state) => states.push(state) });
      try {
        await tick();
        assert.equal(states.at(-1)?.phase, "consumer-failed");
        assert.equal(stop.cursor(), `console:${rejected - 1}`);
        assert.deepEqual(seen, rejected === 1 ? [] : ["console:1"]);
      } finally { stop(); globalThis.fetch = original; }
    });
  }

  test(`${name}: explicit retry wakes transient backoff and resumes from accepted frames`, async () => {
    const original = globalThis.fetch;
    const headers: Array<string | undefined> = [];
    let calls = 0;
    globalThis.fetch = (async (_url, init) => {
      headers.push((init?.headers as Record<string, string>)["Last-Event-ID"]);
      if (++calls === 1) return new Response(block(1));
      return new Response(new ReadableStream({ start(controller) { controller.enqueue(encoder.encode(block(2))); } }));
    }) as typeof fetch;
    const states: ConsoleTransportState[] = [];
    const seen: string[] = [];
    const stop = subscribe("", {}, (frame) => seen.push(frame.cursor!), { onTransportState: (state) => states.push(state) });
    try {
      await tick();
      assert.equal(states.at(-1)?.phase, "retrying");
      stop.retry();
      await tick();
      assert.deepEqual(headers, [undefined, "console:1"]);
      assert.deepEqual(seen, ["console:1", "console:2"]);
    } finally { stop(); globalThis.fetch = original; }
  });

  test(`${name}: offline status suspends fetches and disposal removes the online listener`, async () => {
    const originalFetch = globalThis.fetch;
    const originalNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
    const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    const events = new EventTarget();
    let online = false;
    Object.defineProperty(globalThis, "navigator", { configurable: true, value: { get onLine() { return online; } } });
    Object.defineProperty(globalThis, "window", { configurable: true, value: events });
    let calls = 0;
    globalThis.fetch = (async () => { calls++; return new Response(new ReadableStream()); }) as typeof fetch;
    const states: ConsoleTransportState[] = [];
    const stop = subscribe("", {}, () => {}, { onTransportState: (state) => states.push(state) });
    try {
      await tick();
      assert.equal(calls, 0);
      assert.equal(states.at(-1)?.phase, "offline");
      online = true;
      events.dispatchEvent(new Event("online"));
      await tick();
      assert.equal(calls, 1);
      stop();
      events.dispatchEvent(new Event("online"));
      await tick();
      assert.equal(calls, 1);
    } finally {
      stop(); globalThis.fetch = originalFetch;
      if (originalNavigator) Object.defineProperty(globalThis, "navigator", originalNavigator); else Reflect.deleteProperty(globalThis, "navigator");
      if (originalWindow) Object.defineProperty(globalThis, "window", originalWindow); else Reflect.deleteProperty(globalThis, "window");
    }
  });

  test(`${name}: caller abort cancels a pending fetch before any frames`, async () => {
    const original = globalThis.fetch;
    let requestSignal: AbortSignal | undefined;
    globalThis.fetch = (async (_url, init) => {
      requestSignal = init?.signal || undefined;
      return await new Promise<Response>((_resolve, reject) => requestSignal!.addEventListener("abort", () => reject(new Error("aborted"))));
    }) as typeof fetch;
    const caller = new AbortController();
    const states: ConsoleTransportState[] = [];
    const stop = subscribe("", {}, () => assert.fail("unexpected frame"), { signal: caller.signal, onTransportState: (state) => states.push(state) });
    try {
      caller.abort();
      await tick();
      assert.equal(requestSignal?.aborted, true);
      assert.equal(states.at(-1)?.phase, "stopped");
    } finally { stop(); globalThis.fetch = original; }
  });
}

for (const [name, subscribe] of [["shared", sharedSubscribe], ["stock", stockSubscribe]] as const) {
  test(`${name}: typed cursor loss with no latest frontier still reaches the repair owner`, async () => {
    const original = globalThis.fetch;
    globalThis.fetch = (async () => new Response(JSON.stringify({ error: "replay_unavailable", requested_cursor: "console:4", latest_cursor: null }), { status: 409 })) as typeof fetch;
    const frames: ConsoleFrame[] = [];
    const stop = subscribe("", { after: "console:4" }, (frame) => frames.push(frame));
    try {
      await tick();
      assert.equal(frames[0]?.event, "replay_unavailable");
      assert.equal(stop.cursor(), "console:4");
    } finally { stop(); globalThis.fetch = original; }
  });
}

for (const [name, rpc] of [["shared", sharedRpc], ["stock", stockRpc]] as const) {
  test(`${name}: typed JSON-RPC errors keep the owner's structured data for checked access saves`, async () => {
    const original = globalThis.fetch;
    const errors = [
      { code: -32004, message: "Access changes are temporarily unavailable.", data: { kind: "access_mutation_unavailable" } },
      { code: -32602, message: "Invalid access configuration.", data: { kind: "invalid_access_config" } },
      { code: -32602, message: "invalid access config: missing field" },
    ];
    try {
      for (const error of errors) {
        globalThis.fetch = (async (_url, init) => Response.json({
          jsonrpc: "2.0", id: JSON.parse(String(init?.body)).id, error,
        })) as typeof fetch;
        await assert.rejects(rpc("", "meta/access/set", { checked_v1: {} }), (thrown: unknown) => {
          assert.deepEqual((thrown as { rpcError?: unknown }).rpcError, error);
          return true;
        });
      }
    } finally { globalThis.fetch = original; }
  });
}

// A gateway the host lists (contract v0.6.0, #/listed_gateways). These tests
// run outside a page, so no origin is the page's own.
const LISTED = "https://east.example.test";
const UNLISTED = "https://elsewhere.example.test";
const LISTED_GATEWAY = { id: "east", name: "East operations", baseUrl: LISTED };
const ACCEPTED = { interaction_id: "owner-interaction", identity: "reviewer", input_frame_id: "owner-frame" };

for (const [name, fetchJson, rpc, multipart, readBlob, subscribe] of [
  ["shared", sharedFetchJson, sharedRpc, sharedMultipart, sharedReadBlob, sharedSubscribe],
  ["stock", stockFetchJson, stockRpc, stockMultipart, stockReadBlob, stockSubscribe],
] as const) {
  test(`${name}: every request to a gateway the host lists carries the browser's credentials, and no other request does`, async () => {
    const original = globalThis.fetch;
    const seen: Array<{ url: string; credentials: unknown; headers: string[] }> = [];
    globalThis.fetch = (async (url, init) => {
      seen.push({
        url: String(url),
        credentials: init?.credentials,
        headers: Object.keys((init?.headers ?? {}) as Record<string, string>).map((header) => header.toLowerCase()),
      });
      const target = String(url);
      if (target.includes("/blobs/")) return new Response(new Uint8Array([1, 2, 3]), { status: 200, headers: { "content-type": "image/png" } });
      if (target.includes("/console/timeline/stream")) return new Response("", { status: 200, headers: { "content-type": "text/event-stream" } });
      if (target.endsWith("/console/experience")) return Response.json({ contract_version: "0.6.0" });
      return Response.json({ jsonrpc: "2.0", id: "1", result: ACCEPTED });
    }) as typeof fetch;
    // Each door of the transport once, for one gateway.
    const everyDoor = async (baseUrl: string) => {
      const before = seen.length;
      await fetchJson(baseUrl, "/console/experience");
      await rpc(baseUrl, "meta/console/whoami", {});
      await multipart(baseUrl, "reviewer", "Review this", [], "console:test", "stable-key");
      await readBlob(baseUrl, "b1");
      // The stream resumes from a cursor, so that it sends its resume header.
      const stop = subscribe(baseUrl, { after: "console:1" }, () => undefined);
      try {
        for (let waited = 0; seen.length < before + 5 && waited < 200; waited += 1) await tick();
      } finally { stop(); }
      return seen.slice(before, before + 5);
    };
    try {
      noteListedGateways([LISTED_GATEWAY]);
      const listed = await everyDoor(LISTED);
      assert.deepEqual(listed.map((request) => request.url.replace(/\?.*$/, "")), [
        `${LISTED}/console/experience`, `${LISTED}/console/rpc`, `${LISTED}/console/rpc/multipart`, `${LISTED}/blobs/b1`, `${LISTED}/console/timeline/stream`,
      ]);
      assert.deepEqual(listed.map((request) => request.credentials), ["include", "include", "include", "include", "include"]);
      // The request headers the transport sets itself are exactly the ones
      // a gateway's cross-origin answer allows: none more, and none of the
      // allowed ones unused.
      assert.deepEqual(
        [...new Set(listed.flatMap((request) => request.headers))].sort(),
        [...CONSOLE_CROSS_ORIGIN_REQUEST_HEADERS].sort(),
      );
      // A gateway the host did not list is asked as before: the blob read
      // with what its caller set, every other request with nothing set.
      const unlisted = await everyDoor(UNLISTED);
      assert.deepEqual(unlisted.map((request) => request.credentials), [undefined, undefined, undefined, "same-origin", undefined]);
      // Once the list is empty the gateway that was listed is asked as before too.
      noteListedGateways([]);
      const afterwards = await everyDoor(LISTED);
      assert.deepEqual(afterwards.map((request) => request.credentials), [undefined, undefined, undefined, "same-origin", undefined]);
    } finally { noteListedGateways([]); globalThis.fetch = original; }
  });

  test(`${name}: a listed gateway's refusal while its access control is off is typed on every door, and no other 403 is`, async () => {
    const original = globalThis.fetch;
    const refusal = { error: CONSOLE_REMOTE_REACH_REFUSAL.error, reason: CONSOLE_REMOTE_REACH_REFUSAL.reason, message: "words for a person" };
    const marked = (thrown: unknown) => {
      const failure = thrown as { httpStatus?: number; remoteReachRefused?: boolean };
      assert.equal(failure.httpStatus, 403);
      assert.equal(failure.remoteReachRefused, true);
      return true;
    };
    const unmarked = (thrown: unknown) => {
      const failure = thrown as { httpStatus?: number; remoteReachRefused?: boolean };
      assert.equal(failure.httpStatus, 403);
      assert.equal(failure.remoteReachRefused, undefined);
      return true;
    };
    const streamFailure = async (): Promise<{ phase?: string; error?: unknown }> => {
      const states: ConsoleTransportState[] = [];
      const stop = subscribe(LISTED, {}, () => assert.fail("unexpected frame"), { onTransportState: (state) => states.push(state) });
      try {
        for (let waited = 0; !states.some((state) => state.error) && waited < 200; waited += 1) await tick();
      } finally { stop(); }
      return states.find((state) => state.error) ?? {};
    };
    try {
      globalThis.fetch = (async () => new Response(JSON.stringify(refusal), { status: 403, headers: { "content-type": "application/json" } })) as typeof fetch;
      await assert.rejects(fetchJson(LISTED, "/console/experience"), marked);
      await assert.rejects(rpc(LISTED, "meta/console/whoami", {}), marked);
      await assert.rejects(multipart(LISTED, "reviewer", "Review this", [], "console:test", "stable-key"), marked);
      const refusedStream = await streamFailure();
      assert.equal(refusedStream.phase, "forbidden");
      assert.equal((refusedStream.error as { remoteReachRefused?: boolean }).remoteReachRefused, true);

      // Another 403, the same words in a message included, is not the refusal.
      for (const other of [
        { error: "access_denied", message: "remote_reach_refused access_control_off" },
        { error: CONSOLE_REMOTE_REACH_REFUSAL.error, reason: "another_reason" },
      ]) {
        globalThis.fetch = (async () => new Response(JSON.stringify(other), { status: 403, headers: { "content-type": "application/json" } })) as typeof fetch;
        await assert.rejects(fetchJson(LISTED, "/console/experience"), unmarked);
        await assert.rejects(rpc(LISTED, "meta/console/whoami", {}), unmarked);
        const otherStream = await streamFailure();
        assert.equal(otherStream.phase, "forbidden");
        assert.equal((otherStream.error as { remoteReachRefused?: boolean }).remoteReachRefused, undefined);
      }
    } finally { globalThis.fetch = original; }
  });
}
