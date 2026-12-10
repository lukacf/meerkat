/**
 * A host tool call that outlasts a time bound, against a real gateway.
 *
 * `host-tool-call-cut.test.ts` pins on a scripted transport what the SDK does
 * when the gateway tells it that a host tool call was cut. These rows run the
 * shipping path, TypeScript SDK -> rpc_gateway -> Meta: the SDK host gives
 * the agent it builds one tool, the agent is given a turn in which the model
 * calls the tool, and the tool's handler does not answer in time.
 *
 * The bound the cut rows wait for is the operator's: the host configuration
 * gives the tool a timeout of two seconds (`tools.tool_timeouts`), so a row
 * takes seconds. The gateway's own limit of two minutes ends a call the same
 * way, with its own reason; Meta's `gateway_host_tool_call_limit` rows wait
 * for that one.
 *
 * What the rows read is what a host reads through the SDK: the limit the
 * runtime reports, the time limit the handler was called with, and the typed
 * cut its signal was aborted with. And what the agent was given: the tool
 * timeout, after which its turn goes on.
 *
 * The tool is registered both ways a host can register one: by its session
 * builder (`buildAgent`) and by its agent customizer (`customizeBuild`).
 *
 * No provider key is used: the mob's profile runs on the self-hosted model
 * route with no credential, against a local chat-completions fake that
 * answers a turn whose text carries `CALL-TOOL token=<t>` with one call of
 * the host's tool, once for each token, and every other request with fixed
 * text.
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
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import type { Server } from "node:http";
import type { AddressInfo } from "node:net";
import { accessSync, constants, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { HOST_TOOL_CALL_CUT_REASONS, HostToolCallCutError, Meta } from "../src/index.js";
import type { HostToolCall, MetaRuntime } from "../src/index.js";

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

const MODEL = "host-tool-cut-fake";
const AGENT = "agent-a";
const TOOL = "slow_host_tool";
// What a row sends the agent to make its model call the host's tool.
const CALL = /CALL-TOOL token=([a-z0-9-]+)/g;

// The gateway's host tool call time limit, as it advertises it.
const GATEWAY_LIMIT_MS = 120_000;
// What a row says when the gateway advertises another limit, or none.
const NO_LIMIT_ADVERTISED =
  "the gateway did not advertise its host tool call time limit " +
  "(a gateway built from an older tree advertises none)";
// The operator's tool timeout of the cut rows.
const TOOL_TIMEOUT_MS = 2_000;
// How long the handler of the cut rows would work if nothing stopped it.
const HANDLER_MS = 90_000;
// How long a row waits for an observation it expects.
const WAIT_MS = 60_000;

// The whole environment of the gateway process is an allow list: the names
// below, passed on from this process when set, and the homes a row sets.
const PASSED_ON = ["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "META_GATEWAY_STDERR", "META_GATEWAY_STDERR_FILE"];
const OWN_HOMES = ["HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"];

/** Who gives the agent the host's tool, as a row's name says it. */
type Registration = "a session builder" | "an agent customizer";

const MOB_TOML = `[mob]
id = "host-tool-call-cut-typescript"

[profiles.worker]
model = "${MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
`;

function configToml(baseUrl: string, operatorConfig: string): string {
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
${operatorConfig}`;
}

/** The host configuration's bound for the host's tool. */
const OPERATOR_TOOL_TIMEOUT = `
[tools.tool_timeouts]
${TOOL} = "${TOOL_TIMEOUT_MS / 1000}s"
`;

/** The text of one chat-completions message content. */
function textOf(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .map((part) =>
      part !== null && typeof part === "object" && typeof (part as { text?: unknown }).text === "string"
        ? (part as { text: string }).text
        : "",
    )
    .join("");
}

/**
 * A chat-completions endpoint scripted to call the host's tool. A request
 * whose messages carry `CALL-TOOL token=<t>` is answered with one call of the
 * tool, once for each token; every other request is answered with fixed
 * text. `toolResults` keeps what the model was given as the answer of each
 * tool call.
 */
class ToolCallingModel {
  readonly toolResults: string[] = [];
  private readonly called = new Set<string>();

  private constructor(private readonly server: Server) {}

  static async start(): Promise<ToolCallingModel> {
    const server = createServer();
    const model = new ToolCallingModel(server);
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
        const usage = { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 };
        if (body.stream) {
          const chunk = { ...base, object: "chat.completion.chunk" };
          response.writeHead(200, { "Content-Type": "text/event-stream" });
          response.write(`data: ${JSON.stringify({
            ...chunk, choices: [{ index: 0, delta: answer.delta, finish_reason: null }],
          })}\n\n`);
          response.write(`data: ${JSON.stringify({
            ...chunk, choices: [{ index: 0, delta: {}, finish_reason: answer.finish }],
          })}\n\n`);
          response.write(`data: ${JSON.stringify({ ...chunk, choices: [], usage })}\n\n`);
          response.end("data: [DONE]\n\n");
          return;
        }
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(JSON.stringify({
          ...base,
          object: "chat.completion",
          choices: [{ index: 0, message: answer.delta, finish_reason: answer.finish }],
          usage,
        }));
      });
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    return model;
  }

  get baseUrl(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
  }

  private answer(messages: unknown): { delta: Record<string, unknown>; finish: string } {
    const token = [...JSON.stringify(messages).matchAll(CALL)].map((match) => match[1]).at(-1);
    if (token !== undefined && !this.called.has(token)) {
      this.called.add(token);
      return {
        delta: {
          role: "assistant",
          tool_calls: [
            { index: 0, id: `call-${token}`, type: "function", function: { name: TOOL, arguments: "{}" } },
          ],
        },
        finish: "tool_calls",
      };
    }
    const last: unknown = Array.isArray(messages) ? messages.at(-1) : undefined;
    if (last !== null && typeof last === "object" && (last as { role?: unknown }).role === "tool") {
      this.toolResults.push(textOf((last as { content?: unknown }).content));
    }
    return { delta: { role: "assistant", content: "observed" }, finish: "stop" };
  }

  async close(): Promise<void> {
    await new Promise<void>((resolve) => {
      this.server.close(() => resolve());
      this.server.closeAllConnections();
    });
  }
}

/**
 * The host's tool. Its handler keeps the call it was given and how it ended,
 * and works for `workMs` before it answers, unless the call's signal aborts
 * first.
 */
class HostTool {
  readonly calls: (HostToolCall | undefined)[] = [];
  readonly ended: string[] = [];

  constructor(private readonly workMs: number) {}

  readonly serve = async (
    _args: Record<string, unknown>,
    _requester: unknown,
    call?: HostToolCall,
  ): Promise<unknown> => {
    this.calls.push(call);
    const signal = call?.signal;
    await new Promise<void>((resolve) => {
      const timer = setTimeout(resolve, this.workMs);
      signal?.addEventListener(
        "abort",
        () => {
          clearTimeout(timer);
          resolve();
        },
        { once: true },
      );
    });
    if (signal?.aborted) {
      this.ended.push("aborted");
      throw signal.reason;
    }
    this.ended.push("answered");
    return "the slow work is done";
  };
}

const TOOL_OPTIONS = {
  description: "Do slow work on the host.",
  inputSchema: { type: "object", properties: {} },
};

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Wait until `condition()` holds, or fail naming what was awaited. */
async function until(condition: () => boolean, what: string): Promise<void> {
  const deadline = Date.now() + WAIT_MS;
  while (!condition()) {
    assert.ok(Date.now() < deadline, `${what}: not observed within ${WAIT_MS / 1000} s`);
    await sleep(50);
  }
}

/**
 * One gateway with one long-term agent that is given the host's tool by
 * `registration`, sent one turn in which the model calls the tool. Returns
 * what the host and the model observed once the turn's tool call was
 * answered for the agent and the handler ended. Everything it started is
 * stopped before it returns.
 */
async function aTurnThatCallsTheHostTool(options: {
  registration: Registration;
  tool: HostTool;
  operatorConfig: string;
}): Promise<{ advertisedLimitMs: number | null; toolResults: string[] }> {
  assert.ok(isExecutableFile(gatewayBin), `META_RPC_GATEWAY_BIN names no executable file: ${gatewayBin}`);
  const dir = mkdtempSync(join(tmpdir(), "meta-host-tool-cut-"));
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
  const model = await ToolCallingModel.start();
  let runtime: MetaRuntime | undefined;
  try {
    const mob = join(dir, "mob.toml");
    const config = join(dir, "config.toml");
    writeFileSync(mob, MOB_TOML);
    writeFileSync(config, configToml(model.baseUrl, options.operatorConfig));
    const { tool } = options;
    let builder = Meta.builder()
      .gateway(gatewayBin)
      .mob(mob)
      .meerkatConfig(config)
      .persistentState(join(dir, "state"))
      .rosterProvider({
        // The launch's roster: one long-term agent, of the profile worker.
        roster: async () => [
          {
            identity: AGENT,
            profile: "worker",
            addressability: "addressable",
            displayName: null,
            labels: {},
            context: null,
            additionalInstructions: [],
          },
        ],
      });
    builder =
      options.registration === "a session builder"
        ? builder.sessionService({
            buildAgent: async (opts) => {
              opts.registerTool(TOOL, tool.serve, TOOL_OPTIONS);
            },
          })
        : builder.agentCustomizer({
            customizeBuild: async (_context, _spec, draft) => {
              draft.registerTool(TOOL, tool.serve, TOOL_OPTIONS);
            },
          });
    runtime = await builder.build();
    // The gateway's own limit is readable before any call.
    const advertisedLimitMs = runtime.hostToolCallTimeLimitMs;

    await runtime.send(AGENT, "CALL-TOOL token=one");
    // The turn goes on after the tool call: the model is given the call's
    // answer and replies. The SDK ends the handler when it is told of a cut;
    // that word and the agent's answer travel apart.
    await until(() => model.toolResults.length >= 1, "the answer of the tool call for the agent");
    await until(() => tool.ended.length >= 1, "the end of the tool's handler");
    return { advertisedLimitMs, toolResults: [...model.toolResults] };
  } finally {
    try {
      await runtime?.shutdown();
      await model.close();
    } finally {
      for (const name of Object.keys(process.env)) delete process.env[name];
      Object.assign(process.env, before);
      rmSync(dir, { recursive: true, force: true });
    }
  }
}

const REGISTRATIONS: Registration[] = ["a session builder", "an agent customizer"];

/**
 * Core's digest of one tool call: the lowercase hex SHA-256 of its domain
 * prefix, the tool's name and the call's canonical arguments, each followed
 * by a zero byte but the last.
 */
function coreCallDigest(tool: string, canonicalArguments: string): string {
  return createHash("sha256")
    .update("meerkat.tool_call_digest.v1\0", "utf-8")
    .update(tool, "utf-8")
    .update("\0", "utf-8")
    .update(canonicalArguments, "utf-8")
    .digest("hex");
}

describe("a host tool call that outlasts a time bound on a real gateway", { skip }, () => {
  for (const registration of REGISTRATIONS) {
    it(
      `aborts the signal of ${registration}'s tool with a typed cut at the operator's tool timeout`,
      { timeout: 180_000 },
      async () => {
        const tool = new HostTool(HANDLER_MS);
        const { advertisedLimitMs, toolResults } = await aTurnThatCallsTheHostTool({
          registration,
          tool,
          operatorConfig: OPERATOR_TOOL_TIMEOUT,
        });
        assert.equal(advertisedLimitMs, GATEWAY_LIMIT_MS, NO_LIMIT_ADVERTISED);
        // The handler was called once, with the call: its tool, and what the
        // call had left, which is the operator's bound less what the dispatch
        // had used.
        assert.equal(tool.calls.length, 1);
        const call = tool.calls[0];
        assert.ok(call, "the handler was not given the call");
        assert.equal(call.tool, TOOL);
        assert.ok(
          call.timeLimitMs !== null && call.timeLimitMs > 0 && call.timeLimitMs <= TOOL_TIMEOUT_MS,
          `timeLimitMs ${call.timeLimitMs}`,
        );
        // It was ended, not answered, and the cut says whose bound ended it.
        assert.deepEqual(tool.ended, ["aborted"]);
        assert.ok(call.signal.aborted);
        const cut: unknown = call.signal.reason;
        assert.ok(cut instanceof HostToolCallCutError, String(cut));
        assert.equal(cut.reason, HOST_TOOL_CALL_CUT_REASONS.toolTimeout);
        assert.equal(cut.limitMs, TOOL_TIMEOUT_MS);
        assert.equal(cut.tool, TOOL);
        // The agent was given the tool timeout of that bound.
        assert.equal(toolResults.length, 1, JSON.stringify(toolResults));
        assert.deepEqual(JSON.parse(toolResults[0]), {
          error: "timeout",
          message: `Tool '${TOOL}' timed out after ${TOOL_TIMEOUT_MS}ms`,
        });
      },
    );

    it(
      `names the time limit of an answered call of ${registration}'s tool and aborts nothing`,
      { timeout: 180_000 },
      async () => {
        const tool = new HostTool(0);
        const { advertisedLimitMs, toolResults } = await aTurnThatCallsTheHostTool({
          registration,
          tool,
          operatorConfig: "",
        });
        assert.equal(advertisedLimitMs, GATEWAY_LIMIT_MS, NO_LIMIT_ADVERTISED);
        assert.equal(tool.calls.length, 1);
        const call = tool.calls[0];
        assert.ok(call, "the handler was not given the call");
        assert.equal(call.tool, TOOL);
        // What the dispatch used before the call reached the host is little.
        assert.ok(
          call.timeLimitMs !== null &&
            call.timeLimitMs >= GATEWAY_LIMIT_MS - 5_000 &&
            call.timeLimitMs <= GATEWAY_LIMIT_MS,
          `timeLimitMs ${call.timeLimitMs}`,
        );
        assert.deepEqual(tool.ended, ["answered"]);
        assert.equal(call.signal.aborted, false);
        assert.deepEqual(toolResults, ["the slow work is done"]);
      },
    );

    it(
      `hands the dedupe key of a run's call to ${registration}'s tool`,
      { timeout: 180_000 },
      async () => {
        // A call an agent's run makes carries the call's dedupe key, and the
        // handler reads it typed on its call: the run, the round, the call's
        // id as the model gave it, and Core's digest of the tool and its
        // arguments. A run that is resumed after a restart sends the call
        // again under the same key, so a tool whose effect must not happen
        // twice deduplicates on it.
        const tool = new HostTool(0);
        await aTurnThatCallsTheHostTool({ registration, tool, operatorConfig: "" });
        assert.equal(tool.calls.length, 1);
        const call = tool.calls[0];
        assert.ok(call, "the handler was not given the call");
        const key = call.dedupeKey;
        assert.ok(
          key,
          "the call carries no dedupe key (a gateway built from an older tree sends none)",
        );
        assert.ok(key.runId.length > 0, JSON.stringify(key));
        assert.ok(Number.isInteger(key.round) && key.round >= 0, JSON.stringify(key));
        assert.equal(key.callId, "call-one");
        assert.equal(key.callDigest, coreCallDigest(TOOL, "{}"));
      },
    );
  }
});
