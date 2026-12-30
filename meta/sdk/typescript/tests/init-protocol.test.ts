/**
 * meta/init: accepted, then settled (#550, part 2), against stand-in
 * gateways. Twin of the Python `test_init_protocol.py`:
 * - a legal slow startup (a callback round trip, then a settlement later than
 *   the SDK's request timeout) settles ready;
 * - a failed settlement throws the typed error carrying `durable_effects`;
 * - once the init request is written, a lost acceptance, a gateway exit, an
 *   init deadline or a foreign init id is `InitOutcomeUnknownError`, never a
 *   refusal;
 * - an older gateway's single response still connects;
 * - an `onInitProgress` handler is handed each startup phase in the gateway's
 *   order before `connect()` resolves; what it throws or returns fails
 *   nothing, and an init that settled while it held the loop past the
 *   deadline is settled.
 */

import { afterEach, describe, it, mock } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, stat, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  COMPOSITION_PROVENANCE_CODE,
  CompositionProvenanceError,
  GatewayStartupCleanupError,
  INIT_IN_PROGRESS_CODE,
  InitInProgressError,
  InitOutcomeUnknownError,
  Meta,
  MetaRuntime,
  RpcError,
  StorageResolutionError,
  isRpcError,
} from "../dist/index.js";
import type { InitProgress } from "../dist/index.js";
import { InitDeadlineExceeded, InitWatch } from "../dist/transport.js";

import { enterOwnHomes } from "./own-homes.js";

// Shared prelude: read the init request, record it, expose answer helpers.
// `steps` is an async function body using them.
const PRELUDE = `
const fs = require("node:fs");
const readline = require("node:readline");
const record = process.env.RECORD_FILE;
const log = (entry) => fs.appendFileSync(record, JSON.stringify(entry) + "\\n");
const emit = (obj) => process.stdout.write(JSON.stringify(obj) + "\\n");
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const rl = readline.createInterface({ input: process.stdin });
const lines = [];
let wake = null;
rl.on("line", (line) => { lines.push(JSON.parse(line)); if (wake) { const w = wake; wake = null; w(); } });
// The exit code when stdin ends; a scenario may set its own.
let closeCode = 0;
rl.on("close", () => process.exit(closeCode));
async function next() {
  while (lines.length === 0) await new Promise((resolve) => { wake = resolve; });
  return lines.shift();
}
async function serveShutdown() {
  for (;;) {
    const message = await next();
    log({ after_init: message });
    if (message.method === "meta/shutdown") {
      emit({ jsonrpc: "2.0", id: message.id, result: { shutdown: true, runtime_cleanup_completed: true } });
      return;
    }
  }
}
(async () => {
  const init = await next();
  log({ init });
  const initId = init.params.init_id;
  const accepted = () => emit({ jsonrpc: "2.0", id: init.id, result: {
    init_state: "accepted", init_id: initId, provider_callback_timeout_ms: 130000,
    stdio_shutdown_handshake: true, stdio_shutdown_horizon_ms: 30000 } });
  const progress = (phase, forInit) => emit({ jsonrpc: "2.0", method: "meta/init_progress",
    params: { init_id: forInit ?? initId, phase } });
  const settled = (params, forInit) => emit({ jsonrpc: "2.0", method: "meta/init_settled",
    params: { init_id: forInit ?? initId, ...params } });
  await (async () => { STEPS })();
})();
`;

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function gateway(steps: string): { bin: string; record: string } {
  const dir = mkdtempSync(join(tmpdir(), "meta-init-gateway-"));
  dirs.push(dir);
  const script = join(dir, "gateway.cjs");
  const record = join(dir, "record.jsonl");
  writeFileSync(script, PRELUDE.replace("STEPS", steps));
  const bin = join(dir, "gateway.sh");
  writeFileSync(
    bin,
    `#!/bin/sh\nRECORD_FILE="${record}" exec "${process.execPath}" "${script}" "$@"\n`,
    { mode: 0o755 },
  );
  return { bin, record };
}

function records(record: string): Array<Record<string, any>> {
  if (!existsSync(record)) return [];
  return readFileSync(record, "utf-8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line));
}

/**
 * A gateway that negotiated the shutdown handshake and then exited leaves the
 * runtime's stop nobody to ask, so that stop rejects: the startup error
 * arrives exactly, as `startupError` and `cause` of the cleanup error, the
 * stop's own record stays apart, and a retry has nothing left to clean up.
 * Returns the original startup error.
 */
async function startupErrorBehindRejectedStop(rt: MetaRuntime, exitCode: number): Promise<any> {
  let failure: unknown = null;
  await assert.rejects(rt.connect(), (error: unknown) => {
    failure = error;
    return true;
  });
  assert.ok(failure instanceof GatewayStartupCleanupError, String(failure));
  assert.equal(failure.cause, failure.startupError);
  assert.match((failure.cleanupError as Error).message, /gateway shutdown failed after bounded cleanup/);
  const record = {
    state: "exited",
    exitCode,
    signal: null,
    escalation: "none",
    nativeShutdown: "unanswered",
  };
  assert.deepEqual(failure.cleanup.lastTermination(), record);
  await failure.cleanup.shutdown();
  assert.deepEqual(rt.lastGatewayTermination(), record);
  return failure.startupError;
}

/**
 * A gateway whose init settled `failed` exits without waiting for a shutdown
 * request, so the runtime's stop makes none: it ends the gateway's input and
 * reaps it. The refusal is thrown exactly, with no cleanup error around it,
 * and the stop's record says no shutdown was asked. Returns the refusal.
 */
async function refusalOfFailedSettlement(rt: MetaRuntime, exitCode: number): Promise<any> {
  let failure: unknown = null;
  await assert.rejects(rt.connect(), (error: unknown) => {
    failure = error;
    return true;
  });
  assert.ok(!(failure instanceof GatewayStartupCleanupError), String(failure));
  assert.ok(failure instanceof RpcError, String(failure));
  assert.equal(failure.cause, undefined);
  assert.deepEqual(rt.lastGatewayTermination(), {
    state: "exited",
    exitCode,
    signal: null,
    escalation: "none",
    nativeShutdown: "not_negotiated",
  });
  return failure;
}

function runtime(bin: string, options: { timeoutMs?: number; initDeadlineMs?: number } = {}): MetaRuntime {
  const builder = Meta.builder().gateway(bin);
  if (options.timeoutMs !== undefined) builder.gatewayTimeoutMs(options.timeoutMs);
  if (options.initDeadlineMs !== undefined) builder.initDeadline(options.initDeadlineMs);
  return new MetaRuntime((builder as any)._config);
}

describe("meta/init accepted then settled", () => {
  it("settles ready after a callback round trip, later than the request timeout", async () => {
    const { bin, record } = gateway(`
      accepted();
      progress("storage");
      emit({ jsonrpc: "2.0", id: "cb-1", method: "callback/unknown_startup_probe", params: {} });
      log({ callback_answer: await next() });
      progress("restore");
      await sleep(1500);
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:9" });
      await serveShutdown();
    `);
    const rt = runtime(bin, { timeoutMs: 500 });
    try {
      await rt.connect();
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:9");
    } finally {
      await rt.shutdown();
    }
    const entries = records(record);
    assert.equal(entries[0].init.params.init_protocol, "accepted_then_settled");
    assert.match(entries[0].init.params.init_id, /^init-/);
    assert.equal(entries.find((entry) => entry.callback_answer)?.callback_answer.id, "cb-1");
  });

  for (const [code, durableEffects, errorType] of [
    [-32602, "none", RpcError],
    [-32014, "possible", StorageResolutionError],
  ] as const) {
    it(`throws the typed error with durable_effects=${durableEffects} for a failed settlement`, async () => {
      const { bin } = gateway(`
        accepted();
        progress("storage");
        settled({ outcome: "failed", code: ${code}, message: "refused for the test", durable_effects: "${durableEffects}" });
        // A gateway exits right after a failed settlement.
        closeCode = 1;
        await sleep(20);
        process.exit(1);
      `);
      const rt = runtime(bin);
      const error = await refusalOfFailedSettlement(rt, 1);
      assert.ok(error instanceof errorType);
      assert.ok(!(error instanceof InitOutcomeUnknownError));
      assert.equal(error.code, code);
      assert.equal((error.data as Record<string, unknown>).durable_effects, durableEffects);
    });
  }

  it("throws CompositionProvenanceError with its kind and fields for a failed settlement", async () => {
    const { bin } = gateway(`
      accepted();
      progress("storage");
      settled({ outcome: "failed", code: -32019,
        message: "Runtime bootstrap failed: the candidate definition differs",
        durable_effects: "none",
        data: { kind: "candidate_divergent", fields: ["profiles.lead.tools.deny"] } });
      closeCode = 1;
      await sleep(20);
      process.exit(1);
    `);
    const rt = runtime(bin);
    const error = await refusalOfFailedSettlement(rt, 1);
    assert.ok(error instanceof CompositionProvenanceError);
    assert.equal(error.code, COMPOSITION_PROVENANCE_CODE);
    assert.equal(error.kind, "candidate_divergent");
    assert.deepEqual(error.fields, ["profiles.lead.tools.deny"]);
    assert.equal((error.data as Record<string, unknown>).durable_effects, "none");
  });

  it("asks no shutdown of a gateway still running after a failed settlement", async () => {
    const { bin, record } = gateway(`
      accepted();
      progress("storage");
      settled({ outcome: "failed", code: -32019, message: "refused for the test",
        durable_effects: "possible",
        data: { kind: "divergent", fields: ["profiles.lead"] } });
      // Exits, unanswered, on anything it is sent, and when its input ends.
      closeCode = 1;
      log({ after_init: await next() });
      process.exit(1);
    `);
    const rt = runtime(bin);
    const error = await refusalOfFailedSettlement(rt, 1);
    assert.ok(error instanceof CompositionProvenanceError);
    assert.equal(error.kind, "divergent");
    assert.equal((error.data as Record<string, unknown>).durable_effects, "possible");
    assert.deepEqual(records(record).filter((entry) => "after_init" in entry), []);
  });

  it("throws CompositionProvenanceError for a refusal answered as the init's error response", async () => {
    const { bin } = gateway(`
      emit({ jsonrpc: "2.0", id: init.id, error: { code: -32019,
        message: "Runtime bootstrap failed: the composition diverged",
        data: { kind: "divergent", fields: ["profiles.default.model"],
                manifest: "/state/mob.sqlite3.composition.json" } } });
      await sleep(20);
      process.exit(1);
    `);
    const rt = runtime(bin);
    await assert.rejects(rt.connect(), (error: any) => {
      assert.ok(error instanceof CompositionProvenanceError);
      assert.equal(error.kind, "divergent");
      assert.deepEqual(error.fields, ["profiles.default.model"]);
      assert.equal((error.data as Record<string, unknown>).manifest, "/state/mob.sqlite3.composition.json");
      return true;
    });
  });

  it("reports a lost acceptance as outcome unknown", async () => {
    const { bin, record } = gateway(`await new Promise(() => {});`);
    const rt = runtime(bin, { timeoutMs: 500 });
    await assert.rejects(rt.connect(), (error: any) => {
      assert.ok(error instanceof InitOutcomeUnknownError);
      assert.equal(error.initId, records(record)[0].init.params.init_id);
      assert.equal(error.lastPhase, null);
      assert.match(error.reason, /no answer/);
      return true;
    });
  });

  it("reports a gateway exit after acceptance as outcome unknown, not a refusal", async () => {
    const { bin } = gateway(`
      accepted();
      progress("prewarm");
      await sleep(50);
      process.exit(3);
    `);
    const rt = runtime(bin);
    const error = await startupErrorBehindRejectedStop(rt, 3);
    assert.ok(error instanceof InitOutcomeUnknownError);
    assert.ok(!(error instanceof RpcError));
    assert.equal(error.lastPhase, "prewarm");
    assert.match(error.reason, /closed its stdout/);
  });

  it("reports an init deadline as outcome unknown and asks the gateway to shut down", async () => {
    const { bin, record } = gateway(`
      accepted();
      progress("prewarm");
      await serveShutdown();
    `);
    const rt = runtime(bin, { initDeadlineMs: 500 });
    await assert.rejects(rt.connect(), (error: any) => {
      assert.ok(error instanceof InitOutcomeUnknownError);
      assert.equal(error.lastPhase, "prewarm");
      assert.match(error.reason, /deadline/);
      return true;
    });
    const methods = records(record).filter((entry) => entry.after_init).map((entry) => entry.after_init.method);
    assert.deepEqual(methods, ["meta/shutdown"]);
  });

  it("does not fail an init that settled meanwhile when the deadline is noticed late", async () => {
    // The deadline is noticed on this thread. An I/O callback of the host
    // holds the thread while it passes, and a second one, answered
    // meanwhile, hands the settlement over as the transport's reader does:
    // from input that was waiting when the deadline was noticed. That
    // settlement is the init's outcome.
    const settled = { init_id: "init-late", outcome: "ready" };
    const hold = new Int32Array(new SharedArrayBuffer(4));
    const watch = new InitWatch("init-late");
    const waiting = watch.settlement(200);
    stat(tmpdir(), () => {
      stat(tmpdir(), () => watch.deliver("meta/init_settled", settled));
      Atomics.wait(hold, 0, 0, 600);
    });
    assert.deepEqual(await waiting, settled);

    // Nothing settled: the deadline, noticed just as late, still ends the wait.
    const silent = new InitWatch("init-silent");
    const unanswered = silent.settlement(200);
    stat(tmpdir(), () => {
      Atomics.wait(hold, 0, 0, 600);
    });
    await assert.rejects(unanswered, InitDeadlineExceeded);
  });

  it("ignores a settlement for another init", async () => {
    const { bin } = gateway(`
      accepted();
      settled({ outcome: "failed", code: -32603, message: "not this init", durable_effects: "possible" }, "init-someone-else");
      progress("restore", "init-someone-else");
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:7" });
      await serveShutdown();
    `);
    const rt = runtime(bin);
    try {
      await rt.connect();
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:7");
    } finally {
      await rt.shutdown();
    }
  });

  it("reports an acceptance for a different init id as outcome unknown", async () => {
    const { bin } = gateway(`
      emit({ jsonrpc: "2.0", id: init.id, result: { init_state: "accepted", init_id: "init-not-yours" } });
      await new Promise(() => {});
    `);
    const rt = runtime(bin);
    await assert.rejects(rt.connect(), (error: any) => {
      assert.ok(error instanceof InitOutcomeUnknownError);
      assert.match(error.reason, /different init_id/);
      return true;
    });
  });

  it("still connects to an older gateway that answers once", async () => {
    const { bin } = gateway(`
      emit({ jsonrpc: "2.0", id: init.id, result: { http_base_url: "http://127.0.0.1:5" } });
      await new Promise(() => {});
    `);
    const rt = runtime(bin);
    try {
      await rt.connect();
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:5");
    } finally {
      await rt.shutdown();
    }
  });

  it("settles ready after a prewarm longer than the callback bound: the SDK arms no timer", async () => {
    const dir = mkdtempSync(join(tmpdir(), "meta-init-release-"));
    dirs.push(dir);
    const release = join(dir, "release");
    const { bin } = gateway(`
      accepted();
      progress("prewarm");
      while (!fs.existsSync(${JSON.stringify(release)})) await sleep(20);
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:3" });
      await serveShutdown();
    `);
    const rt = runtime(bin);
    mock.timers.enable({ apis: ["setTimeout"] });
    let connected = false;
    const connect = rt.connect().then(() => {
      connected = true;
    });
    try {
      const yieldOnce = () => new Promise<void>((resolve) => setImmediate(resolve));
      while ((rt as any)._transport?._initWatch?.lastPhase !== "prewarm") await yieldOnce();
      // Far past the 130 s callback bound: any SDK timer would fire now.
      mock.timers.tick(600_000);
      for (let i = 0; i < 20; i++) await yieldOnce();
      assert.equal(connected, false, "connect must still be waiting for the settlement");
      mock.timers.reset();
      writeFileSync(release, "go");
      await connect;
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:3");
    } finally {
      mock.timers.reset();
      await rt.shutdown();
    }
  });

  it("validates initDeadline", () => {
    const builder = Meta.builder();
    for (const bad of [0, -1, Number.POSITIVE_INFINITY, Number.NaN]) {
      assert.throws(() => builder.initDeadline(bad), TypeError);
    }
    assert.equal((builder.initDeadline(null) as any)._config.initDeadlineMs, null);
    assert.equal((builder.initDeadline(2000) as any)._config.initDeadlineMs, 2000);
  });
});

describe("onInitProgress: the host observes the gateway's startup phases", () => {
  function observing(
    bin: string,
    handler: (progress: InitProgress) => unknown,
    options: { initDeadlineMs?: number } = {},
  ): MetaRuntime {
    const builder = Meta.builder().gateway(bin).onInitProgress(handler as (progress: InitProgress) => void);
    if (options.initDeadlineMs !== undefined) builder.initDeadline(options.initDeadlineMs);
    return new MetaRuntime((builder as any)._config);
  }

  /** The SDK's warnings about a failed handler, read from a mocked `console.warn`. */
  function handlerWarnings(warn: { mock: { calls: Array<{ arguments: unknown[] }> } }): string[] {
    return warn.mock.calls
      .map((call) => String(call.arguments[0]))
      .filter((text) => text.includes("init progress handler failed"));
  }

  it("hands every phase to the handler in order before connect resolves", async () => {
    const phases = ["storage", "owner_publication", "prepare", "restore", "serve"];
    const { bin, record } = gateway(`
      accepted();
      for (const phase of ${JSON.stringify(phases)}) progress(phase);
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:9" });
      await serveShutdown();
    `);
    const seen: InitProgress[] = [];
    const rt = observing(bin, (progress) => seen.push(progress));
    let atReturn: InitProgress[] = [];
    try {
      await rt.connect();
      atReturn = [...seen];
    } finally {
      await rt.shutdown();
    }
    const initId = records(record)[0].init.params.init_id;
    assert.deepEqual(atReturn, phases.map((phase) => ({ initId, phase })));
    assert.deepEqual(seen, atReturn, "nothing is handed over after connect() resolved");
  });

  it("goes on when the handler throws: connect resolves, later phases arrive, one warning", async () => {
    const { bin } = gateway(`
      accepted();
      progress("storage");
      progress("restore");
      progress("serve");
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:9" });
      await serveShutdown();
    `);
    const seen: string[] = [];
    const warn = mock.method(console, "warn", () => undefined);
    const rt = observing(bin, (progress) => {
      seen.push(progress.phase);
      if (progress.phase === "storage") throw new Error("the observer failed");
    });
    try {
      await rt.connect();
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:9");
    } finally {
      await rt.shutdown();
      warn.mock.restore();
    }
    assert.deepEqual(seen, ["storage", "restore", "serve"], "later phases still arrive");
    const said = handlerWarnings(warn);
    assert.equal(said.length, 1);
    assert.match(said[0], /"storage"/);
  });

  it("does not delay the gateway when the handler is slow", async () => {
    // The gateway asks for no answer to a progress line: it names its phases
    // and settles in its own time, while a handler that blocks holds up the
    // host's event loop.
    const { bin, record } = gateway(`
      accepted();
      const began = Date.now();
      progress("storage");
      progress("restore");
      progress("serve");
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:9" });
      log({ settled_after_ms: Date.now() - began });
      await serveShutdown();
    `);
    const seen: string[] = [];
    const hold = new Int32Array(new SharedArrayBuffer(4));
    const rt = observing(bin, (progress) => {
      seen.push(progress.phase);
      // Blocks this thread, and with it the event loop, for a second.
      Atomics.wait(hold, 0, 0, 1000);
    });
    const began = Date.now();
    let connectedAfterMs = 0;
    try {
      await rt.connect();
      connectedAfterMs = Date.now() - began;
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:9");
    } finally {
      await rt.shutdown();
    }
    assert.deepEqual(seen, ["storage", "restore", "serve"]);
    const settled = records(record).find((entry) => entry.settled_after_ms !== undefined);
    assert.ok(settled, "the stand-in recorded when it settled");
    // The gateway had settled before the first handler call returned ...
    assert.ok(settled.settled_after_ms < 1000, `the gateway settled after ${settled.settled_after_ms} ms`);
    // ... and connect() itself waited for the three calls on its loop.
    assert.ok(connectedAfterMs >= 3000, `connect() resolved after ${connectedAfterMs} ms`);
  });

  it("does not fail a settled init when the handler is still at work as the deadline passes", async () => {
    // The gateway settles ready 800 ms after it accepted, far inside the
    // deadline of 2 s, in a write of its own. The handler holds this thread
    // for 3 s, so the deadline passes while it is at work. The settlement
    // reached the host's pipe meanwhile: the init is settled, not of unknown
    // outcome.
    const { bin } = gateway(`
      accepted();
      await sleep(500);
      progress("storage");
      await sleep(300);
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:9" });
      await serveShutdown();
    `);
    const seen: string[] = [];
    const hold = new Int32Array(new SharedArrayBuffer(4));
    const rt = observing(
      bin,
      (progress) => {
        seen.push(progress.phase);
        Atomics.wait(hold, 0, 0, 3000);
      },
      { initDeadlineMs: 2000 },
    );
    const began = Date.now();
    let connectedAfterMs = 0;
    try {
      await rt.connect();
      connectedAfterMs = Date.now() - began;
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:9");
    } finally {
      await rt.shutdown();
    }
    assert.deepEqual(seen, ["storage"]);
    assert.ok(connectedAfterMs >= 3000, `connect() resolved after ${connectedAfterMs} ms`);
  });

  it("reports a rejected promise from an async handler and goes on", async () => {
    const { bin } = gateway(`
      accepted();
      progress("storage");
      progress("restore");
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:9" });
      await serveShutdown();
    `);
    const seen: string[] = [];
    const warn = mock.method(console, "warn", () => undefined);
    const rt = observing(bin, async (progress) => {
      seen.push(progress.phase);
      if (progress.phase === "restore") throw new Error("the observer failed later");
    });
    try {
      await rt.connect();
      // The rejection is reported in a later microtask.
      await new Promise<void>((resolve) => setImmediate(resolve));
    } finally {
      await rt.shutdown();
      warn.mock.restore();
    }
    assert.deepEqual(seen, ["storage", "restore"]);
    const said = handlerWarnings(warn);
    assert.equal(said.length, 1);
    assert.match(said[0], /"restore"/);
  });

  it("never calls the handler for an older gateway that answers once", async () => {
    const { bin } = gateway(`
      emit({ jsonrpc: "2.0", id: init.id, result: { http_base_url: "http://127.0.0.1:5" } });
      await new Promise(() => {});
    `);
    const seen: InitProgress[] = [];
    const rt = observing(bin, (progress) => seen.push(progress));
    try {
      await rt.connect();
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:5");
    } finally {
      await rt.shutdown();
    }
    assert.deepEqual(seen, []);
  });

  it("shows the handler the cleanup phase before a failed init's typed error", async () => {
    const { bin } = gateway(`
      accepted();
      progress("storage");
      progress("cleanup");
      settled({ outcome: "failed", code: -32602, message: "refused for the test", durable_effects: "none" });
      // A gateway exits right after a failed settlement.
      closeCode = 1;
      await sleep(20);
      process.exit(1);
    `);
    const seen: string[] = [];
    const rt = observing(bin, (progress) => seen.push(progress.phase));
    const error = await refusalOfFailedSettlement(rt, 1);
    assert.equal(error.code, -32602);
    assert.deepEqual(seen, ["storage", "cleanup"]);
  });

  it("names in the deadline error the last phase the handler saw, and hands nothing over afterwards", async () => {
    // The stand-in names one more phase after the SDK stopped waiting: that
    // one is neither the error's last phase nor handed to the handler.
    const { bin } = gateway(`
      accepted();
      progress("storage");
      progress("restore");
      await sleep(1200);
      progress("schedules");
      await serveShutdown();
    `);
    const seen: string[] = [];
    const rt = observing(bin, (progress) => seen.push(progress.phase), { initDeadlineMs: 500 });
    await assert.rejects(rt.connect(), (error: any) => {
      assert.ok(error instanceof InitOutcomeUnknownError);
      assert.equal(error.lastPhase, "restore");
      return true;
    });
    assert.deepEqual(seen, ["storage", "restore"]);
    await new Promise<void>((resolve) => setTimeout(resolve, 200));
    assert.deepEqual(seen, ["storage", "restore"], "nothing is handed over after connect() rejected");
  });

  it("hands over no progress line of another init or without a string phase", async () => {
    const { bin } = gateway(`
      accepted();
      progress("restore", "init-someone-else");
      emit({ jsonrpc: "2.0", method: "meta/init_progress", params: { init_id: initId, phase: 7 } });
      emit({ jsonrpc: "2.0", method: "meta/init_progress", params: { init_id: initId } });
      progress("serve");
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:7" });
      await serveShutdown();
    `);
    const seen: string[] = [];
    const rt = observing(bin, (progress) => seen.push(progress.phase));
    try {
      await rt.connect();
    } finally {
      await rt.shutdown();
    }
    assert.deepEqual(seen, ["serve"]);
  });

  it("takes a function or null", () => {
    const builder = Meta.builder();
    assert.equal((builder as any)._config.initProgressHandler, null, "no observer by default");
    const handler = (): void => undefined;
    assert.equal((builder.onInitProgress(handler) as any)._config.initProgressHandler, handler);
    for (const bad of ["storage", 5, true, {}]) {
      assert.throws(() => builder.onInitProgress(bad as any), TypeError);
    }
    assert.equal(
      (builder as any)._config.initProgressHandler,
      handler,
      "a refused value changes nothing",
    );
    assert.equal((builder.onInitProgress(null) as any)._config.initProgressHandler, null);
  });

  it("refuses a config with a bad handler before any gateway starts", async () => {
    // Were the config taken as it is, this stand-in would settle ready: the
    // row then fails at once and waits for nothing.
    const { bin, record } = gateway(`
      accepted();
      settled({ outcome: "ready", http_base_url: "http://127.0.0.1:9" });
      await serveShutdown();
    `);
    const config = (Meta.builder().gateway(bin) as any)._config;
    config.initProgressHandler = "not a function";
    const rt = new MetaRuntime(config);
    try {
      await assert.rejects(rt.connect(), TypeError);
    } finally {
      await rt.shutdown();
    }
    assert.deepEqual(records(record), [], "no gateway was started");
  });

  // Against a built rpc_gateway, when META_RPC_GATEWAY_BIN names one. No
  // model call is made: the mob has no member.
  const realGateway = process.env.META_RPC_GATEWAY_BIN;
  it(
    "is handed a real gateway's phases, storage first and serve last",
    { skip: !realGateway && "META_RPC_GATEWAY_BIN is not set" },
    async () => {
      const dir = mkdtempSync(join(tmpdir(), "meta-init-progress-real-"));
      dirs.push(dir);
      const mob = join(dir, "mob.toml");
      writeFileSync(
        mob,
        '[mob]\nid = "init-progress-typescript"\n\n[profiles.default]\nmodel = "gpt-5.5"\nexternal_addressable = true\n',
      );
      const seen: InitProgress[] = [];
      const builder = Meta.builder()
        .gateway(realGateway as string)
        .mob(mob)
        .persistentState(join(dir, "state"))
        .onInitProgress((progress) => {
          seen.push(progress);
        });
      // The gateway takes this process's environment when it is started. It
      // gets homes under the row's directory, so that it writes nothing
      // under the caller's home.
      const leaveOwnHomes = enterOwnHomes(dir);
      const rt = new MetaRuntime((builder as any)._config);
      let atReturn: InitProgress[] = [];
      try {
        await rt.connect();
        atReturn = [...seen];
      } finally {
        try {
          await rt.shutdown();
        } finally {
          leaveOwnHomes();
        }
      }
      const phases = atReturn.map((progress) => progress.phase);
      // A start that settles ready: its first durable step first, serving
      // setup last, and no failure cleanup in between.
      assert.equal(phases[0], "storage", phases.join(","));
      assert.equal(phases[phases.length - 1], "serve", phases.join(","));
      assert.ok(!phases.includes("cleanup"), phases.join(","));
      assert.equal(new Set(phases).size, phases.length, "each phase is named once");
      assert.equal(new Set(atReturn.map((progress) => progress.initId)).size, 1);
      assert.deepEqual(seen, atReturn, "nothing is handed over after connect() resolved");
    },
  );
});

describe("init in progress refusal", () => {
  it("maps -32018 to the typed InitInProgressError", async () => {
    const { bin } = gateway(`
      emit({ jsonrpc: "2.0", id: init.id, result: { http_base_url: "http://127.0.0.1:5" } });
      const request = await next();
      emit({ jsonrpc: "2.0", id: request.id, error: { code: -32018, message: "meta/status refused: meta/init has not settled yet",
        data: { kind: "init_in_progress", method: "meta/status" } } });
      await new Promise(() => {});
    `);
    const rt = runtime(bin);
    try {
      await rt.connect();
      await assert.rejects((rt as any)._rpcUnchecked("meta/status", {}), (error: any) => {
        assert.ok(error instanceof InitInProgressError);
        assert.equal(error.code, INIT_IN_PROGRESS_CODE);
        assert.equal((error.data as Record<string, unknown>).kind, "init_in_progress");
        return true;
      });
    } finally {
      await rt.shutdown();
    }
  });
});

describe("a refused start and the builder's convention files", () => {
  it("says once which convention files the builder applied", async () => {
    // A program that named no access file is refused for the one the
    // builder found in the working directory: the SDK says that it applied
    // it. A file the program named is no convention file: nothing is said.
    const { bin } = gateway(`
      emit({ jsonrpc: "2.0", id: init.id, error: { code: -32602,
        message: "runtime_options.access_config_path is invalid: refused" } });
    `);
    const dir = mkdtempSync(join(tmpdir(), "meta-convention-refusal-"));
    dirs.push(dir);
    mkdirSync(join(dir, "config"));
    writeFileSync(join(dir, "config", "access.toml"), "enabled = true\n");
    const previous = process.cwd();
    const warned: string[] = [];
    const warn = mock.method(console, "warn", (...args: unknown[]) => {
      warned.push(args.map(String).join(" "));
    });
    const said = (): string[] => warned.filter((line) => line.includes("by convention"));
    try {
      process.chdir(dir);
      const refused = await Meta.builder()
        .gateway(bin)
        .build()
        .then(() => null, (error: unknown) => error);
      assert.ok(isRpcError(refused), String(refused));
      assert.equal(said().length, 1, warned.join("\n"));
      assert.match(said()[0], /config\/access\.toml/);

      warned.length = 0;
      const named = await Meta.builder()
        .gateway(bin)
        .accessControl("config/access.toml")
        .build()
        .then(() => null, (error: unknown) => error);
      assert.ok(isRpcError(named), String(named));
      assert.deepEqual(said(), []);
    } finally {
      process.chdir(previous);
      warn.mock.restore();
    }
  });
});

describe("CompositionProvenanceError", () => {
  it("is a typed RpcError with the pinned code that passes the structural check", () => {
    const err = new CompositionProvenanceError("refused", "init:1", "meta/init", {
      kind: "divergent",
      fields: ["profiles.default.model", 7, "profiles.worker"],
    });
    assert.ok(err instanceof RpcError);
    assert.equal(err.name, "CompositionProvenanceError");
    assert.equal(COMPOSITION_PROVENANCE_CODE, -32019);
    assert.equal(err.code, COMPOSITION_PROVENANCE_CODE);
    assert.deepEqual(err.fields, ["profiles.default.model", "profiles.worker"]);
    assert.equal(isRpcError({ name: "CompositionProvenanceError", code: -32019 }), true);
  });

  it("reifies without refusal data", () => {
    const err = new CompositionProvenanceError("refused");
    assert.equal(err.kind, null);
    assert.deepEqual(err.fields, []);
  });
});
