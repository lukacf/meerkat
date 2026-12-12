/**
 * The bounded event log, from the SDK's side. Twin of the Python
 * `test_event_log_retention.py`:
 * - the event log declaration names how much the log keeps (`maxEvents`,
 *   `maxBytes`, `unbounded`) and sends exactly what was named;
 * - a launch that names one of them is refused, typed, by a gateway that
 *   does not list the `event_log_retention` feature capability: such a
 *   gateway ignores the key and keeps every event;
 * - `queryEvents` sends `require_complete` only when asked, and the
 *   gateway's refusal of a cursor (`-32063`) is thrown typed, for both of
 *   its kinds, with the cursor to read on with.
 *
 * The stand-in gateways are tiny scripts that speak the stdio protocol. The
 * last row runs against a built `rpc_gateway` and a local stand-in model:
 * it runs when META_RPC_GATEWAY_BIN names one, and is skipped only when the
 * variable is not set.
 */

import { afterEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import type { Server } from "node:http";
import type { AddressInfo } from "node:net";
import {
  accessSync,
  constants,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  CapabilityUnavailableError,
  EVENT_LOG_CURSOR_AHEAD_KIND,
  EVENT_LOG_CURSOR_REFUSED_CODE,
  EVENT_LOG_HISTORY_TRIMMED_KIND,
  EVENT_LOG_RETENTION,
  EventLogCursorAheadError,
  EventLogCursorRefusedError,
  EventLogHistoryTrimmedError,
  Meta,
  MetaRuntime,
  PersistentTransport,
  RpcError,
  eventLog,
  isEventLogCursorAheadError,
  isEventLogCursorRefusedError,
  isEventLogHistoryTrimmedError,
  isRpcError,
  supportsEventLogRetention,
} from "../dist/index.js";
import type { MobHandle, PersistedEvent } from "../dist/index.js";

// A stand-in gateway: it settles its init ready, lists FEATURES and answers
// `meta/query_events` with the first of ANSWERS (a `result` or an `error`
// member each), and every later query with the next one while there is one.
const STAND_IN = `
const fs = require("node:fs");
const readline = require("node:readline");
const record = process.env.RECORD_FILE;
const answers = ANSWERS;
const log = (entry) => fs.appendFileSync(record, JSON.stringify(entry) + "\\n");
const emit = (obj) => process.stdout.write(JSON.stringify(obj) + "\\n");
const rl = readline.createInterface({ input: process.stdin });
const lines = [];
let wake = null;
rl.on("line", (line) => { lines.push(JSON.parse(line)); if (wake) { const w = wake; wake = null; w(); } });
rl.on("close", () => process.exit(0));
async function next() {
  while (lines.length === 0) await new Promise((resolve) => { wake = resolve; });
  return lines.shift();
}
(async () => {
  const init = await next();
  log({ init });
  const initId = init.params.init_id;
  emit({ jsonrpc: "2.0", id: init.id, result: {
    init_state: "accepted", init_id: initId, provider_callback_timeout_ms: 130000,
    stdio_shutdown_handshake: true, stdio_shutdown_horizon_ms: 30000 } });
  emit({ jsonrpc: "2.0", method: "meta/init_settled",
    params: { init_id: initId, outcome: "ready", http_base_url: "http://127.0.0.1:7" } });
  for (;;) {
    const message = await next();
    log({ after_init: message });
    if (message.method === "meta/shutdown") {
      emit({ jsonrpc: "2.0", id: message.id, result: { shutdown: true, runtime_cleanup_completed: true } });
      return;
    }
    if (message.method === "meta/capabilities") {
      emit({ jsonrpc: "2.0", id: message.id, result: { feature_capabilities: FEATURES } });
    } else if (message.method === "meta/query_events") {
      const answer = answers.length > 1 ? answers.shift() : answers[0];
      emit({ jsonrpc: "2.0", id: message.id, ...answer });
    }
  }
})();
`;

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function standIn(
  features: readonly string[],
  answer: Record<string, unknown> = { result: [] },
  then?: Record<string, unknown>,
): { bin: string; record: string } {
  const dir = mkdtempSync(join(tmpdir(), "meta-event-log-gateway-"));
  dirs.push(dir);
  const script = join(dir, "gateway.cjs");
  const record = join(dir, "record.jsonl");
  writeFileSync(
    script,
    STAND_IN.replace("FEATURES", JSON.stringify(features)).replace(
      "ANSWERS",
      JSON.stringify(then === undefined ? [answer] : [answer, then]),
    ),
  );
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
  return readFileSync(record, "utf-8")
    .trim()
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

function methodsAfterInit(record: string): string[] {
  return records(record)
    .filter((entry) => entry.after_init)
    .map((entry) => entry.after_init.method);
}

function queryParams(record: string): Array<Record<string, unknown>> {
  return records(record)
    .filter((entry) => entry.after_init?.method === "meta/query_events")
    .map((entry) => entry.after_init.params ?? {});
}

function runtimeOf(builder: unknown): MetaRuntime {
  return new MetaRuntime((builder as any)._config);
}

function initParams(builder: unknown): Record<string, any> {
  return (runtimeOf(builder) as any)._buildInitParams();
}

function refusal(kind: string, data: Record<string, number | null>): Record<string, unknown> {
  return {
    error: {
      code: EVENT_LOG_CURSOR_REFUSED_CODE,
      message: `refused: ${kind}`,
      data: { kind, ...data },
    },
  };
}

describe("the event log declaration", () => {
  it("sends the limits that were named", () => {
    assert.deepEqual(eventLog.memory().toDict(), { storage: "memory" });
    assert.deepEqual(eventLog.memory({ maxEvents: 20_000 }).toDict(), {
      storage: "memory",
      max_events: 20_000,
    });
    assert.deepEqual(eventLog.memory({ maxEvents: 5, maxBytes: 4096, batchSize: 2 }).toDict(), {
      storage: "memory",
      batch_size: 2,
      max_events: 5,
      max_bytes: 4096,
    });
    assert.deepEqual(eventLog.memory({ unbounded: true }).toDict(), {
      storage: "memory",
      unbounded: true,
    });
    // `unbounded: false` says what leaving it out says: nothing is sent.
    assert.deepEqual(eventLog.memory({ unbounded: false }).toDict(), { storage: "memory" });
  });

  it("refuses a limit the gateway would refuse", () => {
    assert.throws(() => eventLog.memory({ maxEvents: 0 }), /maxEvents/);
    assert.throws(() => eventLog.memory({ maxEvents: -3 }), /maxEvents/);
    assert.throws(() => eventLog.memory({ maxEvents: 2.5 }), /maxEvents/);
    assert.throws(() => eventLog.memory({ maxEvents: Number.NaN }), /maxEvents/);
    assert.throws(() => eventLog.memory({ maxBytes: 0 }), /maxBytes/);
    assert.throws(() => eventLog.memory({ maxBytes: "64MiB" as unknown as number }), /maxBytes/);
    assert.throws(() => eventLog.memory({ unbounded: "yes" as unknown as boolean }), /unbounded/);
    assert.throws(
      () => eventLog.memory({ unbounded: true, maxEvents: 10 }),
      /cannot be combined/,
    );
    assert.throws(() => eventLog.memory({ unbounded: true, maxBytes: 10 }), /cannot be combined/);
  });

  it("is carried by the builder in both of its forms", () => {
    const typed = Meta.builder().eventLog(eventLog.memory({ maxEvents: 7, maxBytes: 9000 }));
    assert.deepEqual(initParams(typed).runtime_options.event_log, {
      storage: "memory",
      max_events: 7,
      max_bytes: 9000,
    });
    const raw = Meta.builder().eventLog({ storage: "memory", unbounded: true });
    assert.deepEqual(initParams(raw).runtime_options.event_log, {
      storage: "memory",
      unbounded: true,
    });
  });

  it("names the capability a gateway lists when it reads the limits", () => {
    assert.equal(EVENT_LOG_RETENTION, "event_log_retention");
    assert.equal(supportsEventLogRetention(["mob_addressing", "event_log_retention"]), true);
    assert.equal(supportsEventLogRetention(["mob_addressing"]), false);
  });
});

describe("a gateway that does not read the limits", () => {
  const declared: Array<[string, unknown, string]> = [
    ["maxEvents", eventLog.memory({ maxEvents: 1000 }), "max_events"],
    ["maxBytes", eventLog.memory({ maxBytes: 1 << 20 }), "max_bytes"],
    ["unbounded", eventLog.memory({ unbounded: true }), "unbounded"],
    [
      "the raw form",
      { storage: "memory", max_events: 1000, max_bytes: 4096 },
      "max_events, max_bytes",
    ],
  ];
  for (const [what, declaration, named] of declared) {
    it(`refuses a launch that names ${what}`, async () => {
      const { bin, record } = standIn(["mob_addressing"]);
      const rt = runtimeOf(Meta.builder().gateway(bin).eventLog(declaration as any));
      await assert.rejects(rt.connect(), (error: any) => {
        assert.ok(error instanceof CapabilityUnavailableError, String(error));
        assert.deepEqual(error.data, { capability: "event_log_retention" });
        assert.equal(error.method, "meta/init");
        assert.ok(
          error.message.includes(`does not read ${named} in the event log declaration`),
          error.message,
        );
        assert.ok(error.message.includes("would keep every event"), error.message);
        return true;
      });
      // The gateway was asked what it serves, and then stopped.
      assert.deepEqual(methodsAfterInit(record), ["meta/capabilities", "meta/shutdown"]);
      assert.equal(rt.isRunning, false);
    });
  }

  it("starts a launch that names a limit on a gateway that reads it", async () => {
    const { bin, record } = standIn(["mob_addressing", "event_log_retention"]);
    const rt = runtimeOf(
      Meta.builder().gateway(bin).eventLog(eventLog.memory({ maxEvents: 1000 })),
    );
    try {
      await rt.connect();
      assert.equal(rt.isRunning, true);
      assert.deepEqual(records(record)[0].init.params.runtime_options.event_log, {
        storage: "memory",
        max_events: 1000,
      });
    } finally {
      await rt.shutdown();
    }
  });

  it("asks the gateway nothing for a declaration that names no limit", async () => {
    const { bin, record } = standIn([]);
    const rt = runtimeOf(Meta.builder().gateway(bin).eventLog(eventLog.memory({ batchSize: 8 })));
    try {
      await rt.connect();
      assert.equal(rt.isRunning, true);
    } finally {
      await rt.shutdown();
    }
    assert.deepEqual(methodsAfterInit(record), ["meta/shutdown"]);
  });
});

describe("queryEvents on a bounded event log", () => {
  it("sends require_complete only when asked", async () => {
    const { bin, record } = standIn(["event_log_retention"]);
    const rt = runtimeOf(Meta.builder().gateway(bin));
    try {
      await rt.connect();
      const handle = rt.mobHandle();
      assert.deepEqual(await handle.queryEvents({ afterSeq: 4, limit: 2 }), []);
      assert.deepEqual(
        await handle.queryEvents({ memberId: "desk:0" }, { requireComplete: true }),
        [],
      );
      assert.deepEqual(await handle.queryEvents(undefined, { requireComplete: false }), []);
      await assert.rejects(
        handle.queryEvents({}, { requireComplete: "yes" as unknown as boolean }),
        /requireComplete must be a boolean/,
      );
    } finally {
      await rt.shutdown();
    }
    assert.deepEqual(queryParams(record), [
      { limit: 2, after_seq: 4 },
      { member_id: "desk:0", require_complete: true },
      {},
    ]);
  });

  it("tells a reader behind the rows kept where to read on", async () => {
    const { bin } = standIn(
      ["event_log_retention"],
      refusal("event_log_history_trimmed", {
        after_seq: 2,
        earliest_retained_seq: 7,
        latest_seq: 10,
        resume_after_seq: 6,
      }),
    );
    const rt = runtimeOf(Meta.builder().gateway(bin));
    let refused: any = null;
    try {
      await rt.connect();
      await assert.rejects(rt.mobHandle().queryEvents({ afterSeq: 2 }), (error: unknown) => {
        refused = error;
        return true;
      });
    } finally {
      await rt.shutdown();
    }
    assert.ok(refused instanceof EventLogHistoryTrimmedError, String(refused));
    assert.ok(refused instanceof EventLogCursorRefusedError);
    assert.ok(refused instanceof RpcError);
    assert.equal(refused.name, "EventLogHistoryTrimmedError");
    assert.equal(refused.code, EVENT_LOG_CURSOR_REFUSED_CODE);
    assert.equal(refused.code, -32063);
    assert.deepEqual(
      [refused.afterSeq, refused.earliestRetainedSeq, refused.latestSeq],
      [2, 7, 10],
    );
    assert.equal(refused.resumeAfterSeq, 6);
    assert.equal(refused.method, "meta/query_events");
    assert.equal((refused.data as { kind: string }).kind, EVENT_LOG_HISTORY_TRIMMED_KIND);
    assert.equal(isEventLogHistoryTrimmedError(refused), true);
    assert.equal(isEventLogCursorRefusedError(refused), true);
    assert.equal(isEventLogCursorAheadError(refused), false);
    assert.equal(isRpcError(refused), true);
  });

  it("tells a cursor that is not of this log where to read on", async () => {
    const { bin } = standIn(
      ["event_log_retention"],
      refusal("event_log_cursor_ahead", {
        after_seq: 5000,
        earliest_retained_seq: 31,
        latest_seq: 40,
        resume_after_seq: 30,
      }),
    );
    const rt = runtimeOf(Meta.builder().gateway(bin));
    let refused: any = null;
    try {
      await rt.connect();
      await assert.rejects(rt.mobHandle().queryEvents({ afterSeq: 5000 }), (error: unknown) => {
        refused = error;
        return true;
      });
    } finally {
      await rt.shutdown();
    }
    assert.ok(refused instanceof EventLogCursorAheadError, String(refused));
    assert.ok(refused instanceof EventLogCursorRefusedError);
    assert.equal(refused.name, "EventLogCursorAheadError");
    assert.deepEqual(
      [refused.afterSeq, refused.earliestRetainedSeq, refused.latestSeq],
      [5000, 31, 40],
    );
    assert.equal(refused.resumeAfterSeq, 30);
    assert.equal((refused.data as { kind: string }).kind, EVENT_LOG_CURSOR_AHEAD_KIND);
    assert.equal(isEventLogCursorAheadError(refused), true);
    assert.equal(isEventLogCursorRefusedError(refused), true);
    assert.equal(isEventLogHistoryTrimmedError(refused), false);
  });

  const oneBranch: Array<[string, Record<string, unknown>, Record<string, unknown>]> = [
    [
      "rows are missing: read on from the oldest row kept",
      refusal("event_log_history_trimmed", {
        after_seq: 2,
        earliest_retained_seq: 7,
        latest_seq: 10,
        resume_after_seq: 6,
      }),
      { after_seq: 6 },
    ],
    [
      "the cursor is not of this log, which holds rows",
      refusal("event_log_cursor_ahead", {
        after_seq: 2,
        earliest_retained_seq: 1,
        latest_seq: 1,
        resume_after_seq: 0,
      }),
      { after_seq: 0 },
    ],
    [
      "the cursor is not of this log, which holds no row: no cursor is sent",
      refusal("event_log_cursor_ahead", {
        after_seq: 2,
        earliest_retained_seq: 0,
        latest_seq: 0,
        resume_after_seq: null,
      }),
      {},
    ],
  ];
  for (const [what, refused, sentNext] of oneBranch) {
    it(`handles both refusals in one branch: ${what}`, async () => {
      const { bin, record } = standIn(["event_log_retention"], refused, { result: [] });
      const rt = runtimeOf(Meta.builder().gateway(bin));
      try {
        await rt.connect();
        const handle = rt.mobHandle();
        let cursor: number | undefined = 2;
        let rows;
        try {
          rows = await handle.queryEvents({ afterSeq: cursor });
        } catch (error) {
          if (!isEventLogCursorRefusedError(error)) throw error;
          // One branch for both kinds: rows are missing, read on where the
          // gateway says.
          cursor = error.resumeAfterSeq;
          rows = await handle.queryEvents({ afterSeq: cursor });
        }
        assert.deepEqual(rows, []);
      } finally {
        await rt.shutdown();
      }
      assert.deepEqual(queryParams(record), [{ after_seq: 2 }, sentNext]);
    });
  }

  it("reifies the refusal by its kind and leaves an unknown kind plain", () => {
    const of = (data: unknown) =>
      EventLogCursorRefusedError.fromRpcError(
        new RpcError(-32063, "refused", "r-1", "meta/query_events", data),
      );
    const trimmed = of({
      kind: "event_log_history_trimmed",
      after_seq: 0,
      earliest_retained_seq: 1,
      latest_seq: 9,
      resume_after_seq: 0,
    });
    assert.ok(trimmed instanceof EventLogHistoryTrimmedError);
    // The oldest row kept is the log's first: reading on starts at it.
    assert.equal(trimmed.resumeAfterSeq, 0);
    const ahead = of({
      kind: "event_log_cursor_ahead",
      after_seq: 3,
      earliest_retained_seq: 0,
      latest_seq: 0,
      resume_after_seq: null,
    });
    assert.ok(ahead instanceof EventLogCursorAheadError);
    assert.deepEqual([ahead.earliestRetainedSeq, ahead.latestSeq], [0, 0]);
    assert.equal(ahead.resumeAfterSeq, undefined);

    // The cursor is the gateway's to name: a sequence number far above 2**32
    // is carried as it is.
    const large = 1_884_000_000_000_007;
    const numberedHigh = of({
      kind: "event_log_history_trimmed",
      after_seq: 12,
      earliest_retained_seq: large,
      latest_seq: large + 3,
      resume_after_seq: large - 1,
    });
    assert.equal(numberedHigh?.resumeAfterSeq, large - 1);
    assert.equal(numberedHigh?.earliestRetainedSeq, large);
    assert.equal(Number.isSafeInteger(large + 3), true);

    // Data without the member names what the gateway would name: one below
    // the oldest row kept, or no cursor for a log that holds no row. So does
    // a member that is no sequence number.
    const without = (data: Record<string, unknown>) =>
      of({ kind: "event_log_history_trimmed", after_seq: 2, latest_seq: 10, ...data })
        ?.resumeAfterSeq;
    assert.equal(without({ earliest_retained_seq: 7 }), 6);
    assert.equal(without({ earliest_retained_seq: 0 }), undefined);
    for (const notASeq of ["6", true, -1, 6.5]) {
      assert.equal(without({ earliest_retained_seq: 7, resume_after_seq: notASeq }), 6);
    }

    assert.equal(of({ kind: "event_log_some_later_kind", after_seq: 3 }), null);
    assert.equal(of(undefined), null);
  });

  it("leaves a kind this SDK does not list the plain error", async () => {
    const { bin } = standIn(
      ["event_log_retention"],
      refusal("event_log_some_later_kind", { after_seq: 3 }),
    );
    const rt = runtimeOf(Meta.builder().gateway(bin));
    let refused: any = null;
    try {
      await rt.connect();
      await assert.rejects(rt.mobHandle().queryEvents({ afterSeq: 3 }), (error: unknown) => {
        refused = error;
        return true;
      });
    } finally {
      await rt.shutdown();
    }
    assert.equal(refused.name, "RpcError");
    assert.equal(refused.code, -32063);
    assert.deepEqual(refused.data, { kind: "event_log_some_later_kind", after_seq: 3 });
    assert.equal(isEventLogCursorRefusedError(refused), false);
  });
});

// ---------------------------------------------------------------------------
// A built gateway
// ---------------------------------------------------------------------------

const namedGateway = process.env.META_RPC_GATEWAY_BIN;
const skip =
  namedGateway === undefined &&
  "META_RPC_GATEWAY_BIN is not set: the row needs it to name a built rpc_gateway";

/** Check and launch the same file, even if the override was a bare name. */
function selectedGatewayBin(): string {
  assert.ok(
    namedGateway !== undefined && namedGateway.trim().length > 0,
    "META_RPC_GATEWAY_BIN must name an executable rpc_gateway file",
  );
  const path = realpathSync(namedGateway);
  assert.ok(statSync(path).isFile(), "META_RPC_GATEWAY_BIN must name a file");
  accessSync(path, constants.X_OK);
  return path;
}

const MODEL = "event-log-retention-fake";
// The whole environment of the gateway process is an allow list: the names
// below, passed on from this process when set, and the homes the row sets.
const PASSED_ON = [
  "PATH",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "TMPDIR",
  "META_GATEWAY_STDERR",
  "META_GATEWAY_STDERR_FILE",
];
const OWN_HOMES = [
  "HOME",
  "USERPROFILE",
  "XDG_STATE_HOME",
  "XDG_CONFIG_HOME",
  "XDG_CACHE_HOME",
  "XDG_DATA_HOME",
];

function mobToml(mobId: string): string {
  return `[mob]
id = "${mobId}"

[profiles.worker]
model = "${MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true

[profiles.worker.tools]
comms = true
`;
}

function configToml(baseUrl: string): string {
  return `[self_hosted]
default_model = "${MODEL}"

[self_hosted.servers.local]
transport = "openai_compatible"
base_url = "${baseUrl}"
api_style = "chat_completions"

[self_hosted.models.${MODEL}]
server = "local"
remote_model = "${MODEL}"

[realm.global]
default_binding = "local"

[realm.global.backend.local]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "local"

[realm.global.auth.local_auth]
provider = "self_hosted"
auth_method = "none"
source = { kind = "platform_default" }

[realm.global.binding.local]
backend_profile = "local"
auth_profile = "local_auth"
`;
}

/**
 * A chat-completions endpoint that answers every request with `deltas` text
 * deltas, a few milliseconds apart.
 */
class StreamingModel {
  completed = 0;

  private constructor(private readonly server: Server) {}

  static async start(deltas: number): Promise<StreamingModel> {
    const server = createServer();
    const model = new StreamingModel(server);
    const words = Array.from({ length: deltas }, (_, index) => `word-${index} `);
    const usage = { prompt_tokens: 3, completion_tokens: deltas, total_tokens: 3 + deltas };
    const base = { id: "fake", object: "chat.completion.chunk", created: 1, model: MODEL };
    server.on("request", (request, response) => {
      const parts: Buffer[] = [];
      request.on("data", (part: Buffer) => parts.push(part));
      request.on("end", () => {
        const body = JSON.parse(Buffer.concat(parts).toString("utf-8") || "{}") as {
          stream?: boolean;
        };
        if (!body.stream) {
          response.writeHead(200, { "Content-Type": "application/json" });
          response.end(
            JSON.stringify({
              id: "fake",
              object: "chat.completion",
              created: 1,
              model: MODEL,
              choices: [
                {
                  index: 0,
                  message: { role: "assistant", content: words.join("") },
                  finish_reason: "stop",
                },
              ],
              usage,
            }),
          );
          model.completed += 1;
          return;
        }
        response.writeHead(200, { "Content-Type": "text/event-stream" });
        let index = 0;
        const tick = () => {
          if (index < words.length) {
            const delta: Record<string, unknown> = { content: words[index] };
            if (index === 0) delta.role = "assistant";
            const chunk = { ...base, choices: [{ index: 0, delta, finish_reason: null }] };
            response.write(`data: ${JSON.stringify(chunk)}\n\n`);
            index += 1;
            setTimeout(tick, 5);
            return;
          }
          const done = { ...base, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] };
          response.write(`data: ${JSON.stringify(done)}\n\n`);
          response.write(`data: ${JSON.stringify({ ...base, choices: [], usage })}\n\n`);
          response.end("data: [DONE]\n\n");
          model.completed += 1;
        };
        tick();
      });
    });
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => {
        server.off("error", reject);
        resolve();
      });
    });
    return model;
  }

  get baseUrl(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
  }

  async close(): Promise<void> {
    await new Promise<void>((resolve) => {
      this.server.close(() => resolve());
      this.server.closeAllConnections();
    });
  }
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/**
 * The rows the log holds once the model has answered `answered` requests,
 * the newest row closes a run and the log has stopped moving.
 */
async function settledRows(
  handle: MobHandle,
  fake: StreamingModel,
  answered = 1,
): Promise<PersistedEvent[]> {
  const deadline = Date.now() + 90_000;
  let previous = "";
  for (;;) {
    const completed = fake.completed;
    const rows = await handle.queryEvents();
    const newest = rows.length > 0 ? rows[rows.length - 1] : null;
    const now = `${completed}:${newest?.seq ?? 0}`;
    if (
      newest !== null &&
      completed >= answered &&
      newest.event.eventType === "run_completed" &&
      previous === now
    ) {
      return rows;
    }
    previous = now;
    assert.ok(Date.now() < deadline, "the member's run did not settle in the event log");
    await sleep(500);
  }
}

describe("a bounded event log on a built gateway", { skip }, () => {
  it("refuses a reader behind its rows and lets it read on", async () => {
    // Two runs of sixty text deltas each (the run a member makes when it is
    // created, and one for a message) into a log that keeps eight events.
    const gatewayBin = selectedGatewayBin();
    const dir = mkdtempSync(join(tmpdir(), "meta-event-log-retention-"));
    let fake: StreamingModel | undefined;
    let runtime: MetaRuntime | undefined;
    try {
      const env: NodeJS.ProcessEnv = {};
      for (const name of PASSED_ON) {
        const value = process.env[name];
        if (value !== undefined) env[name] = value;
      }
      for (const name of OWN_HOMES) {
        const home = join(dir, name.toLowerCase());
        mkdirSync(home);
        env[name] = home;
      }
      fake = await StreamingModel.start(60);
      const mob = join(dir, "mob.toml");
      const config = join(dir, "config.toml");
      writeFileSync(mob, mobToml("event-log-retention"));
      writeFileSync(config, configToml(fake.baseUrl));
      runtime = await Meta.builder()
        .gateway(gatewayBin)
        .gatewayTransport(({ gatewayBin: binary, timeoutMs }) => {
          // The real transport snapshots process.env synchronously. Do not
          // replace it across a listen, build, row or shutdown await.
          const ambient = process.env;
          try {
            process.env = env;
            return new PersistentTransport(binary, { timeout: timeoutMs });
          } finally {
            process.env = ambient;
          }
        })
        .mob(mob)
        .meerkatConfig(config)
        .eventLog(eventLog.memory({ maxEvents: 8, flushIntervalMs: 20 }))
        .build();
      const handle = runtime.mobHandle();
      assert.equal(supportsEventLogRetention(await handle.capabilities()), true);
      await handle.ensureMember("alice", "worker");
      // A cursor this log handed out, from before the rows after it are
      // dropped: a row of the member's first run.
      const early = (await settledRows(handle, fake, 1))[0].seq;
      await handle.send("alice", "say sixty words");

      const rows = await settledRows(handle, fake, 2);
      const seqs = rows.map((row) => row.seq);
      assert.equal(seqs.length, 8, JSON.stringify(seqs));
      const earliest = seqs[0];
      const latest = seqs[seqs.length - 1];
      assert.ok(
        early < earliest - 1,
        "the second run left rows of the first in an eight-row log",
      );

      let behind: any = null;
      await assert.rejects(handle.queryEvents({ afterSeq: early }), (error: unknown) => {
        behind = error;
        return true;
      });
      assert.ok(behind instanceof EventLogHistoryTrimmedError, String(behind));
      assert.deepEqual(
        [behind.afterSeq, behind.earliestRetainedSeq, behind.latestSeq],
        [early, earliest, latest],
      );
      const readOn = await handle.queryEvents({ afterSeq: behind.resumeAfterSeq });
      assert.deepEqual(
        readOn.map((row) => row.seq),
        seqs,
      );
      // The lowest cursor there is lies behind the rows kept too.
      let lowest: any = null;
      await assert.rejects(handle.queryEvents({ afterSeq: 1 }), (error: unknown) => {
        lowest = error;
        return true;
      });
      assert.ok(lowest instanceof EventLogHistoryTrimmedError, String(lowest));
      assert.equal(lowest.resumeAfterSeq, earliest - 1);

      let incomplete: any = null;
      await assert.rejects(
        handle.queryEvents(undefined, { requireComplete: true }),
        (error: unknown) => {
          incomplete = error;
          return true;
        },
      );
      assert.ok(incomplete instanceof EventLogHistoryTrimmedError, String(incomplete));
      assert.equal(incomplete.afterSeq, 0);
      assert.equal(incomplete.earliestRetainedSeq, earliest);
      // The cursor the refusal names is answered, with the key too.
      assert.equal(incomplete.resumeAfterSeq, earliest - 1);
      const fromThere = await handle.queryEvents(
        { afterSeq: incomplete.resumeAfterSeq },
        { requireComplete: true },
      );
      assert.deepEqual(
        fromThere.map((row) => row.seq),
        seqs,
      );

      let ahead: any = null;
      await assert.rejects(handle.queryEvents({ afterSeq: latest + 1 }), (error: unknown) => {
        ahead = error;
        return true;
      });
      assert.ok(ahead instanceof EventLogCursorAheadError, String(ahead));
      assert.deepEqual([ahead.afterSeq, ahead.latestSeq], [latest + 1, latest]);
      // A cursor that is not of this log is told the same thing: where the
      // rows this log holds start.
      assert.equal(ahead.resumeAfterSeq, earliest - 1);
      const fromTheStart = await handle.queryEvents({ afterSeq: ahead.resumeAfterSeq });
      assert.deepEqual(
        fromTheStart.map((row) => row.seq),
        seqs,
      );

      assert.deepEqual(await handle.queryEvents({ afterSeq: latest }), []);
      // A member that logged nothing lost nothing: its reader is answered at
      // the cursor the reader of every member was refused at.
      assert.deepEqual(await handle.queryEvents({ afterSeq: early, memberId: "nobody:0" }), []);
    } finally {
      try {
        await runtime?.shutdown();
      } finally {
        try {
          await fake?.close();
        } finally {
          rmSync(dir, { recursive: true, force: true });
        }
      }
    }
  });
});
