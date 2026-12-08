/**
 * Token usage on the terminal events of a member's runs on a real gateway.
 *
 * One `rpc_gateway` process, one member, built through the self-hosted model
 * route with no credential. The model is a local chat-completions fake that
 * reports a usage of its own for every request it answers, or none at all.
 *
 * A new member runs once when it is spawned, before anything is sent to it.
 * A message that carries a probe token then starts a run of two model calls:
 * the model first asks for the read-only `peers` tool and then answers with
 * text. So one member gives a run of one call and a run of several, on one
 * session.
 *
 * What the rows read is what the SDK's typed events carry: a
 * `turn_completed` for every model call, with that call's counters and the
 * provider's accounting, and a `run_completed` with the session's total to
 * date.
 *
 * The rows run when META_RPC_GATEWAY_BIN names a built rpc_gateway. They are
 * skipped only when the variable is not set; a variable that is set and
 * names no executable file fails them.
 *
 * The gateway process gets an environment built from an allow list, not this
 * process's environment with names removed: `HOME` and the four XDG homes
 * are directories of the test, and no provider key reaches the gateway
 * whatever its name.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import type { Server } from "node:http";
import type { AddressInfo } from "node:net";
import { accessSync, constants, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { Meta, isRunCompleted, isTurnCompleted } from "../src/index.js";
import type { AgentEvent, MetaRuntime } from "../src/index.js";

const gatewayBin = (process.env.META_RPC_GATEWAY_BIN ?? "").trim();
const skip =
  !gatewayBin &&
  "META_RPC_GATEWAY_BIN is not set: the rows need it to name a built rpc_gateway";

/** Whether `path` is a file this process may execute. */
function isExecutableFile(path: string): boolean {
  try {
    accessSync(path, constants.X_OK);
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

const MODEL = "usage-row-fake";
const MEMBER = "agent-1";
// What a row sends the member to make its run a run of two model calls.
const PROBE = /USAGE-PROBE ([a-z0-9-]+)/g;

// How long a run and the delivery of its events may take together.
const RUN_MS = 30_000;
// How long a subscription gets to connect before the send, where the stream
// does not replay.
const CONNECT_MS = 3_000;

// The whole environment of the gateway process is an allow list: the names
// below, passed on from this process when set, and the homes a row sets.
const PASSED_ON = ["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "META_GATEWAY_STDERR", "META_GATEWAY_STDERR_FILE"];
const OWN_HOMES = ["HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"];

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

/** What one answered request reported: its prompt and completion tokens. */
type Reported = { prompt: number; completion: number } | null;

/**
 * A chat-completions endpoint that reports its own usage per request. The
 * n-th request it answers reports `100 + n` prompt tokens and `10 + n`
 * completion tokens, so no two calls report the same counters; with
 * `reportsUsage` off it reports no usage at all. The first request after a
 * message that carries `USAGE-PROBE <token>` is answered with a call of the
 * read-only `peers` tool, every other request with text.
 */
class MeteredModel {
  /** What each answered request reported, in order. */
  readonly reported: Reported[] = [];
  /** How many requests were answered with text: one for each run. */
  textAnswers = 0;
  private readonly probed = new Set<string>();

  private constructor(
    private readonly server: Server,
    private readonly reportsUsage: boolean,
  ) {}

  static async start(options: { reportsUsage: boolean }): Promise<MeteredModel> {
    const server = createServer();
    const model = new MeteredModel(server, options.reportsUsage);
    server.on("request", (request, response) => {
      const parts: Buffer[] = [];
      request.on("data", (part: Buffer) => parts.push(part));
      request.on("end", () => {
        const body = JSON.parse(Buffer.concat(parts).toString("utf-8") || "{}") as {
          messages?: unknown;
          stream?: boolean;
        };
        const answer = model.answer(body.messages ?? []);
        const base = { id: "fake", created: 1, model: MODEL };
        const usage = answer.reported
          ? {
              prompt_tokens: answer.reported.prompt,
              completion_tokens: answer.reported.completion,
              total_tokens: answer.reported.prompt + answer.reported.completion,
            }
          : undefined;
        if (body.stream) {
          const chunk = { ...base, object: "chat.completion.chunk" };
          response.writeHead(200, { "Content-Type": "text/event-stream" });
          response.write(`data: ${JSON.stringify({
            ...chunk, choices: [{ index: 0, delta: answer.delta, finish_reason: null }],
          })}\n\n`);
          response.write(`data: ${JSON.stringify({
            ...chunk, choices: [{ index: 0, delta: {}, finish_reason: answer.finish }],
          })}\n\n`);
          if (usage) response.write(`data: ${JSON.stringify({ ...chunk, choices: [], usage })}\n\n`);
          response.end("data: [DONE]\n\n");
          return;
        }
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(JSON.stringify({
          ...base,
          object: "chat.completion",
          choices: [{ index: 0, message: answer.delta, finish_reason: answer.finish }],
          ...(usage ? { usage } : {}),
        }));
      });
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    return model;
  }

  get baseUrl(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
  }

  private answer(messages: unknown): { delta: Record<string, unknown>; finish: string; reported: Reported } {
    const probes = [...JSON.stringify(messages).matchAll(PROBE)].map((match) => match[1]);
    const number = this.reported.length + 1;
    const reported: Reported = this.reportsUsage ? { prompt: 100 + number, completion: 10 + number } : null;
    this.reported.push(reported);
    const probe = probes.at(-1);
    if (probe !== undefined && !this.probed.has(probe)) {
      this.probed.add(probe);
      return {
        delta: {
          role: "assistant",
          tool_calls: [
            { index: 0, id: `call-${probe}`, type: "function", function: { name: "peers", arguments: "{}" } },
          ],
        },
        finish: "tool_calls",
        reported,
      };
    }
    this.textAnswers += 1;
    return { delta: { role: "assistant", content: "observed" }, finish: "stop", reported };
  }

  async close(): Promise<void> {
    await new Promise<void>((resolve) => {
      this.server.close(() => resolve());
      this.server.closeAllConnections();
    });
  }
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Wait until `condition()` holds, or fail naming what was awaited. */
async function until(condition: () => boolean | Promise<boolean>, what: string): Promise<void> {
  const deadline = Date.now() + RUN_MS;
  while (!(await condition())) {
    assert.ok(Date.now() < deadline, `${what}: not observed within ${RUN_MS / 1000} s`);
    await sleep(50);
  }
}

/** Reads a subscription until the stream ends, keeping each typed event. */
class Reader {
  readonly events: AgentEvent[] = [];
  private readonly ended: Promise<void>;

  constructor(stream: AsyncIterable<{ readonly event: AgentEvent }>) {
    this.ended = (async () => {
      try {
        for await (const envelope of stream) this.events.push(envelope.event);
      } catch {
        // The stream ends with its gateway. How it ends is not what the
        // rows read.
      }
    })();
  }

  runsCompleted(): number {
    return this.events.filter(isRunCompleted).length;
  }

  /** Call once the gateway has shut down: its end of the stream ends the read. */
  async stopped(): Promise<void> {
    // A timer that is not cleared would hold the test process open.
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tooLong = new Promise<void>((resolve) => {
      timer = setTimeout(resolve, RUN_MS);
    });
    try {
      await Promise.race([this.ended, tooLong]);
    } finally {
      clearTimeout(timer);
    }
  }
}

/** Every model call the events report, in order: its stop reason and counters. */
function calls(events: AgentEvent[]): [string, [number, number] | null][] {
  return events.filter(isTurnCompleted).map((row) => [
    row.stopReason,
    row.usage ? [row.usage.inputTokens, row.usage.outputTokens] : null,
  ]);
}

/** The counters each completed run carries, in order. */
function totals(events: AgentEvent[]): ([number, number] | null)[] {
  return events
    .filter(isRunCompleted)
    .map((run) => (run.usage ? [run.usage.inputTokens, run.usage.outputTokens] : null));
}

function assertEachCallNamesItsModel(events: AgentEvent[]): void {
  for (const row of events.filter(isTurnCompleted)) {
    const usage = row.usage;
    assert.ok(usage, JSON.stringify(row));
    const accounting = usage.accounting;
    assert.ok(accounting, JSON.stringify(row));
    assert.deepEqual([accounting.provider, accounting.model], ["self_hosted", MODEL], JSON.stringify(row));
    // This route's prompt count is the whole input presented to the model.
    assert.equal(accounting.presentedTokens, usage.inputTokens, JSON.stringify(row));
    assert.ok(accounting.convention && accounting.aggregation, JSON.stringify(row));
  }
}

/**
 * One gateway with one member whose first run has finished, a reader of
 * `stream`, and the events it holds once `runs` runs completed after a probe
 * was sent. Everything it started is stopped before it returns.
 */
async function eventsOfAProbedMember(options: {
  mobId: string;
  reportsUsage: boolean;
  stream: "agent" | "mob";
  runs: number;
}): Promise<{ events: AgentEvent[]; reported: Reported[] }> {
  assert.ok(isExecutableFile(gatewayBin), `META_RPC_GATEWAY_BIN names no executable file: ${gatewayBin}`);
  const dir = mkdtempSync(join(tmpdir(), "meta-terminal-usage-"));
  const before = { ...process.env };
  // The gateway process takes this process's environment when its transport
  // is built, which happens after this point. Make that environment the
  // allow list first; what is removed here comes back in the finally block.
  for (const name of Object.keys(process.env)) {
    if (!PASSED_ON.includes(name)) delete process.env[name];
  }
  for (const name of OWN_HOMES) {
    const home = join(dir, name.toLowerCase());
    mkdirSync(home);
    process.env[name] = home;
  }
  const model = await MeteredModel.start({ reportsUsage: options.reportsUsage });
  let runtime: MetaRuntime | undefined;
  let reader: Reader | undefined;
  try {
    const mob = join(dir, "mob.toml");
    const config = join(dir, "config.toml");
    writeFileSync(mob, mobToml(options.mobId));
    writeFileSync(config, configToml(model.baseUrl));
    runtime = await Meta.builder()
      .gateway(gatewayBin)
      .mob(mob)
      .meerkatConfig(config)
      .consoleAuthRequired(false)
      .build();
    const handle = runtime.mobHandle();
    const idleAfter = async (runs: number): Promise<boolean> => {
      if (model.textAnswers < runs) return false;
      const progress = (await handle.memberStatus(MEMBER)).progress;
      return progress !== null && progress.runState === "idle" && progress.inFlightWork === 0;
    };

    await handle.ensureMember(MEMBER, "worker");
    await until(() => idleAfter(1), "the end of the member's first run");

    // The agent stream replays the member's earlier events; the mob stream
    // does not, so its reader gets time to connect before the send.
    reader = new Reader(options.stream === "agent" ? handle.subscribeAgent(MEMBER) : handle.subscribeMob());
    if (options.stream === "mob") await sleep(CONNECT_MS);
    await handle.send(MEMBER, "USAGE-PROBE two-calls");
    const read = reader;
    await until(() => read.runsCompleted() >= options.runs, `${options.runs} completed run(s) on the ${options.stream} stream`);
    await until(() => idleAfter(2), "the end of the run the send started");
    return { events: [...reader.events], reported: [...model.reported] };
  } finally {
    try {
      await runtime?.shutdown();
      await reader?.stopped();
      await model.close();
    } finally {
      for (const name of Object.keys(process.env)) delete process.env[name];
      Object.assign(process.env, before);
      rmSync(dir, { recursive: true, force: true });
    }
  }
}

describe("token usage on the terminal events of a real gateway", { skip }, () => {
  it("reports each call of a run of two model calls and the session total", { timeout: 180_000 }, async () => {
    const { events, reported } = await eventsOfAProbedMember({
      mobId: "usage-agent-stream-typescript", reportsUsage: true, stream: "agent", runs: 2,
    });
    // The model answered three requests: one in the first run, two in the
    // second (the tool call, then the text).
    assert.deepEqual(reported, [
      { prompt: 101, completion: 11 }, { prompt: 102, completion: 12 }, { prompt: 103, completion: 13 },
    ]);
    // Every call has a typed row with the counters that call reported.
    assert.deepEqual(calls(events), [
      ["end_turn", [101, 11]], ["tool_use", [102, 12]], ["end_turn", [103, 13]],
    ], JSON.stringify(events));
    assertEachCallNamesItsModel(events);
    // A completed run carries the session's total to date. After the second
    // run that is all three calls (306 in, 36 out), not the two calls of
    // that run (205 in, 25 out).
    assert.deepEqual(totals(events), [[101, 11], [306, 36]], JSON.stringify(events));
    // A total names no provider and no model.
    for (const run of events.filter(isRunCompleted)) {
      assert.ok(run.usage && !("accounting" in run.usage), JSON.stringify(run));
    }
  });

  it("carries the same typed usage on the mob stream", { timeout: 180_000 }, async () => {
    const { events, reported } = await eventsOfAProbedMember({
      mobId: "usage-mob-stream-typescript", reportsUsage: true, stream: "mob", runs: 1,
    });
    assert.deepEqual(reported, [
      { prompt: 101, completion: 11 }, { prompt: 102, completion: 12 }, { prompt: 103, completion: 13 },
    ]);
    // The mob stream does not replay: the reader sees the send's run only.
    assert.deepEqual(calls(events), [["tool_use", [102, 12]], ["end_turn", [103, 13]]], JSON.stringify(events));
    assertEachCallNamesItsModel(events);
    // The total still counts the first run's call, which this reader never saw.
    assert.deepEqual(totals(events), [[306, 36]], JSON.stringify(events));
  });

  it("leaves every call without usage when the model reports none", { timeout: 180_000 }, async () => {
    const { events, reported } = await eventsOfAProbedMember({
      mobId: "usage-not-reported-typescript", reportsUsage: false, stream: "agent", runs: 2,
    });
    assert.deepEqual(reported, [null, null, null]);
    // A call whose provider reported nothing has no usage: absent, not zero.
    assert.deepEqual(calls(events), [["end_turn", null], ["tool_use", null], ["end_turn", null]], JSON.stringify(events));
    for (const row of events.filter(isTurnCompleted)) assert.ok(!("usage" in row), JSON.stringify(row));
    // The session's total is always sent, and nothing was added to it: it is
    // the runtime's own zero, with no cache or reasoning counter reported.
    // Missing and zero are told apart on the calls, not on this total.
    const runs = events.filter(isRunCompleted);
    assert.equal(runs.length, 2);
    for (const run of runs) assert.deepEqual(run.usage, { inputTokens: 0, outputTokens: 0 }, JSON.stringify(run));
  });
});
