#!/usr/bin/env node

const assert = require("node:assert/strict");

const results = [];
const EXPECTED_CONTRACT_VERSION = "0.6.0";

async function check(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
  } catch (error) {
    results.push({
      name,
      ok: false,
      error: String(error && error.message ? error.message : error),
    });
  }
}

function assertDeepEqual(actual, expected, label) {
  try {
    assert.deepStrictEqual(actual, expected);
  } catch (_error) {
    throw new Error(`${label}: observed=${JSON.stringify(actual)} expected=${JSON.stringify(expected)}`);
  }
}

// Run just the built SDK's keyless gateway checks, without installing or building anything:
// META_RPC_GATEWAY_BIN=/path/to/rpc_gateway node scripts/productization.cjs --gateway-cases
function runGatewayCases() {
  const { spawnSync } = require("node:child_process");
  const { accessSync, constants, mkdtempSync, realpathSync, rmdirSync, statSync } = require("node:fs");
  const { tmpdir } = require("node:os");
  const { join, resolve } = require("node:path");
  const sdk = resolve(__dirname, "..");
  const candidate = process.env.META_RPC_GATEWAY_BIN;
  assert.ok(candidate?.trim(), "META_RPC_GATEWAY_BIN must name the candidate rpc_gateway executable");
  // Resolve relative to the caller, before changing the test child's working directory.
  const binary = realpathSync(candidate);
  assert.ok(statSync(binary).isFile(), "META_RPC_GATEWAY_BIN must name a file");
  accessSync(binary, constants.X_OK);
  for (const input of ["dist/index.js", "node_modules/tsx/package.json"]) {
    assert.ok(statSync(join(sdk, input), { throwIfNoEntry: false })?.isFile(), `missing local SDK input: ${input}`);
  }

  const env = { META_RPC_GATEWAY_BIN: binary, META_FILES_LARGE_GATEWAY: "1" };
  for (const key of ["PATH", "SystemRoot", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH"]) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  const tempRoot = realpathSync(tmpdir());
  const home = mkdtempSync(join(tempRoot, "meta-sdk-gateway-home-"));
  let output;
  let left = null;
  try {
    output = spawnSync(process.execPath, [
      "--import", "tsx", "--test", "--test-concurrency=1", "--test-reporter=tap",
      "tests/agent-memory-real-smoke.test.ts", "tests/work-orders-real-gateway.test.ts",
      "tests/files-real-gateway.test.ts",
      "tests/decision-presentations-real-gateway.test.ts",
      "tests/question-opens-while-host-is-connected-real-gateway.test.ts",
      "tests/workgraph-finish-by-real-gateway.test.ts",
      "tests/terminal-usage-real-gateway.test.ts",
      // One row of this file: the bounded event log on a built gateway. Its
      // other rows play the gateway themselves and need none.
      "tests/event-log-retention.test.ts",
      "tests/host-tool-call-cut-real-gateway.test.ts",
      "tests/init-protocol.test.ts",
      "tests/identities-real-gateway.test.ts",
      "tests/instruction-origin-real-gateway.test.ts",
      "tests/mob-announcements.test.ts",
      "tests/schedule-fire-real-gateway.test.ts",
      // Three rows that each wait out the minute between two occurrences of
      // a stored schedule (tests/stored-occurrence.ts).
      "tests/schedule-fire-restart-real-gateway.test.ts",
      "tests/schedule-fire-gated-real-gateway.test.ts",
      "tests/session-identity-config-root-real-gateway.test.ts",
      "tests/console-allowed-origins-real-gateway.test.ts",
      "tests/console-mcp-real-gateway.test.ts",
      "tests/delivery-real-gateway.test.ts",
      // Three of this file's rows. Its other twenty-seven need an rkat built from
      // the tree, which this check does not name, and are skipped here.
      "tests/mob-hosts-real-gateway.test.ts",
    ], {
      cwd: sdk, encoding: "utf8",
      env: { ...env, HOME: home, USERPROFILE: home, TMPDIR: tempRoot, TMP: tempRoot, TEMP: tempRoot },
    });
  } finally {
    // Preserve unexpected files without hiding the outcome of the tests.
    try {
      rmdirSync(home);
    } catch (error) {
      if (error.code !== "ENOENT") {
        left = error.code;
        console.error(`could not remove SDK runner home ${home}: ${error.code}`);
      }
    }
  }
  if (output.error) throw output.error;
  assert.equal(output.status, 0, `gateway tests failed (${output.signal ?? output.status}):\n${output.stdout}\n${output.stderr}`);
  // A gateway writes under the home it is given: each session's comms key
  // pair goes under the state home. A file of this check gives its gateway
  // homes of its own (tests/own-homes.ts); one that does not leaves the
  // gateway's files in this home, and the check fails.
  assert.equal(left, null,
    `the gateway tests left files in the runner's home ${home} (${left}): a test file gives its gateway homes of its own`);

  const cases = [
    "host file versions, handoff, grants and replay survive gateway replacement",
    "real file transfer, exact ranges and SDK memory across growing files",
    "purges the SQLite revision returned by a successful record-ID forget",
    "the host declares, reads, offers, is refused by code and accepts",
    "an apply and the read say that this run declared the table",
    "an order between two mobs of one gateway, and the refusals that tell nothing",
    "the same declaration applied again leaves the receiving half as it was",
    "the offerer reads the result the other side closed with",
    "a member whose name is no member id is offered work by its name",
    "a colleague offers work to a member by the key of its name",
    "an offer by an agent key that holds a name alone reaches the member",
    "an offer by an agent key that holds a name nobody holds is refused as the member form is",
    "a member offered work by its member id is the member its name names",
    "an offer to a name no member holds is refused and writes nothing",
    "a declaration by a member's name holds the member until an apply reaches its seat",
    "a declaration by the member id holds the member until an apply reaches its seat",
    "a declaration by a member's name holds a member of a hosted mob",
    "a declaration by the member id holds a member of a hosted mob",
    "a presentation given as a record is recorded by the gateway",
    "a typed presentation built from the rendering is recorded by the gateway",
    "a typed presentation that shows nothing is refused incomplete by the gateway",
    "the typed value rules are the gateway's own and no stricter",
    "is noticed, read and answered by the host, and the agent receives the answer",
    "a gateway value that names no executable file fails by name",
    "is created, read, set and cleared",
    "holds back neither the create nor a claim when it has passed",
    "reads the same after a restart on the same state directory",
    "reports each call of a run of two model calls and the session total",
    "carries the same typed usage on the mob stream",
    "leaves every call without usage when the model reports none",
    "refuses a reader behind its rows and lets it read on",
    "aborts the signal of a session builder's tool with a typed cut at the operator's tool timeout",
    "names the time limit of an answered call of a session builder's tool and aborts nothing",
    "hands the dedupe key of a run's call to a session builder's tool",
    "aborts the signal of an agent customizer's tool with a typed cut at the operator's tool timeout",
    "names the time limit of an answered call of an agent customizer's tool and aborts nothing",
    "hands the dedupe key of a run's call to an agent customizer's tool",
    "is handed a real gateway's phases, storage first and serve last",
    "list names every agent the same way",
    "an agent without a display name has none",
    "get reads one agent in full",
    "adopt releases a configured agent, and replays",
    "operation reads a change by either name",
    "create commits a dormant agent",
    "update changes an agent and says when instructions apply",
    "a display group is the label group wherever the agent is read",
    "the Console's listing names every agent as its status does",
    "archive and unarchive keep the agent",
    "remove retires the name for good",
    "changesHold refuses every change until released",
    "withdraw refuses an operation no decision is held for",
    "a change a person must decide is held, read and withdrawn",
    "a create and an update set who reaches an agent and how it runs",
    "a change that stops or restores an agent says what became of its schedules",
    "the host settles the preparation of an agent it created",
    "an agent that waits for its host says so and names its create",
    "an archived agent says so on its status",
    "a held change of an agent is one of its open operations",
    "a status says when the roster lists an agent served from its record",
    "get, list, the directory and a plan say when the roster lists an agent",
    "a declared agent's changed labels are read the same everywhere after a restart",
    "directory lists what a change may name",
    "a model choice stays with one sibling across restart",
    "a withdrawn model choice refuses plan and create before either agent",
    "the directory says why a profile is refused and who asks",
    "plan answers the outcome and writes nothing",
    "a policy the gateway cannot read refuses the launch",
    "a launch without the policy refuses every change",
    "a disabled policy refuses every change",
    "a policy without a matching rule denies the change",
    "params the gateway cannot read are the family's refusal",
    "announcement_sources_round_trip",
    "verifies an applied instruction after gateway restart and rechecks each private read",
    "records a declared runnable with no handler as delivery_failed/runtime_rejected",
    "records an undeclared runnable as misfired/target_missing without an SDK callback",
    "handles an existing schedule due while down after a fresh-process build with registered handlers",
    "records delivery_failed before runtime-only registration can occur",
    "completes with builder registration while the SDK init return is gated",
    "keeps the agent's key pair under the root the builder names",
    "answers a listed origin's preflight and refuses its request while access control is off",
    "a launch that lists a value that is no origin is refused by the gateway",
    "a gateway launched with the option serves the Console's MCP door",
    "a gateway launched without the option has no MCP door",
    "reads delivery receipts and the audit cursor from the gateway",
    "a mob without hosts lists none",
    "a bind that reaches no host leaves a requested host that a revoke clears",
    "a mob this gateway does not serve is refused before any bind",
  ];
  // Match TAP results, not '# Subtest:' headings. A skipped suite, a TODO or
  // a repeated result must not produce a pass receipt, even on exit zero.
  const points = output.stdout.split(/\r?\n/).map((line) => /^\s*(ok|not ok) \d+ - (.+)$/.exec(line)).filter(Boolean);
  for (const name of cases) {
    const matches = points.filter(([, , label]) => label === name || label.startsWith(`${name} #`));
    assert.ok(matches.length === 1 && matches[0][1] === "ok" && matches[0][2] === name,
      `expected exactly one passing gateway case named ${JSON.stringify(name)}:\n${output.stdout}`);
  }
  console.log(`TypeScript gateway acceptance: ${cases.length} named cases passed`);
}

async function run() {
  if (process.argv.length !== 2) {
    if (process.argv.length === 3 && process.argv[2] === "--gateway-cases") return runGatewayCases();
    throw new Error("usage: node scripts/productization.cjs [--gateway-cases]");
  }
  const {
    MetaAsyncClient, MetaRpcError, buildConsoleRoute, buildConsoleModulesRoute,
    buildConsoleExperienceRoute, buildConsoleRoutes, defineModuleSpec, decorateModuleSpec,
    defineModuleTool, defineModule,
  } = require("../dist/index.cjs");
  const gatewayBin = process.env.META_RPC_GATEWAY_BIN;

  const asyncTransport = async (request) => {
    if (!request || request.jsonrpc !== "2.0" || typeof request.id !== "string") {
      throw new Error("invalid JSON-RPC request");
    }

    const params = request.params || {};

    if (request.method === "meta/status") {
      return {
        jsonrpc: "2.0",
        id: request.id,
        result: {
          contract_version: EXPECTED_CONTRACT_VERSION,
          running: true,
          loaded_modules: ["routing", "delivery"],
        },
      };
    }

    if (request.method === "meta/capabilities") {
      return {
        jsonrpc: "2.0",
        id: request.id,
        result: {
          contract_version: EXPECTED_CONTRACT_VERSION,
          methods: [
            "meta/status",
            "meta/capabilities",
            "meta/reconcile",
            "meta/spawn_member",
            "meta/events/subscribe",
          ],
          loaded_modules: ["routing", "delivery"],
        },
      };
    }

    if (request.method === "meta/reconcile") {
      const modules = Array.isArray(params.modules) ? params.modules.filter((item) => typeof item === "string") : [];
      return {
        jsonrpc: "2.0",
        id: request.id,
        result: {
          accepted: true,
          reconciled_modules: modules,
          added: modules.includes("delivery") ? 1 : 0,
        },
      };
    }

    if (request.method === "meta/spawn_member") {
      const moduleId = typeof params.module_id === "string" ? params.module_id.trim() : "";
      if (!moduleId) {
        return {
          jsonrpc: "2.0",
          id: request.id,
          error: {
            code: -32602,
            message: "Invalid params: module_id required",
          },
        };
      }

      return {
        jsonrpc: "2.0",
        id: request.id,
        result: {
          accepted: true,
          module_id: moduleId,
        },
      };
    }

    if (request.method === "meta/events/subscribe") {
      const scope = params.scope === "agent" || params.scope === "interaction" ? params.scope : "mob";
      if (scope === "agent" && typeof params.agent_id !== "string") {
        return {
          jsonrpc: "2.0",
          id: request.id,
          error: {
            code: -32602,
            message: "Invalid params: scope=agent requires non-empty agent_id",
          },
        };
      }
      return {
        jsonrpc: "2.0",
        id: request.id,
        result: {
          scope,
          replay_from_event_id: params.last_event_id || null,
          keep_alive: {
            interval_ms: 15000,
            event: "keep-alive",
          },
          keep_alive_comment: ": keep-alive\n\n",
          event_frames: [
            "id: evt-routing\nevent: ready\ndata: {\"kind\":\"module\"}\n\n",
          ],
          events: [
            {
              event_id: "evt-routing",
              source: "module",
              timestamp_ms: 101,
              event: {
                kind: "module",
                module: "routing",
                event_type: "ready",
                payload: { ok: true },
              },
            },
          ],
        },
      };
    }

    return {
      jsonrpc: "2.0",
      id: request.id,
      error: {
        code: -32601,
        message: `Method not found: ${request.method}`,
      },
    };
  };

  const client = new MetaAsyncClient(asyncTransport);

  await check("async client status typed result", async () => {
    const status = await client.status("ts-prod-status");
    assertDeepEqual(status, {
      contract_version: EXPECTED_CONTRACT_VERSION,
      running: true,
      loaded_modules: ["routing", "delivery"],
    }, "unexpected status");
  });

  await check("async client capabilities typed result", async () => {
    const caps = await client.capabilities("ts-prod-caps");
    if (!caps.methods.includes("meta/events/subscribe")) {
      throw new Error(`missing events subscribe capability: ${JSON.stringify(caps.methods)}`);
    }
    if (!caps.methods.includes("meta/reconcile") || !caps.methods.includes("meta/spawn_member")) {
      throw new Error(`missing key methods: ${JSON.stringify(caps.methods)}`);
    }
  });

  await check("async client reconcile typed result", async () => {
    const reconcile = await client.reconcile(["routing", "delivery"], "ts-prod-reconcile");
    assertDeepEqual(reconcile, {
      accepted: true,
      reconciled_modules: ["routing", "delivery"],
      added: 1,
    }, "unexpected reconcile");
  });

  await check("async client spawn_member typed result", async () => {
    const spawned = await client.spawnMember("delivery", "ts-prod-spawn");
    assertDeepEqual(spawned, {
      accepted: true,
      module_id: "delivery",
    }, "unexpected spawn_member");
  });

  await check("async client events subscribe typed shape", async () => {
    const subscribed = await client.subscribeEvents({ scope: "mob" }, "ts-prod-events");
    if (subscribed.scope !== "mob") {
      throw new Error(`unexpected scope: ${subscribed.scope}`);
    }
    if (!Array.isArray(subscribed.event_frames) || subscribed.event_frames.length !== 1) {
      throw new Error(`unexpected event frames: ${JSON.stringify(subscribed.event_frames)}`);
    }
    if (!Array.isArray(subscribed.events) || subscribed.events.length !== 1) {
      throw new Error(`unexpected events: ${JSON.stringify(subscribed.events)}`);
    }
  });

  await check("async client rpc errors surface typed metadata", async () => {
    let observed = null;
    try {
      await client.spawnMember("", "ts-prod-invalid-spawn");
    } catch (error) {
      observed = error;
    }
    if (!(observed instanceof MetaRpcError)) {
      throw new Error(`expected MetaRpcError, got ${String(observed)}`);
    }
    if (observed.code !== -32602 || observed.method !== "meta/spawn_member") {
      throw new Error(`unexpected rpc error metadata: ${JSON.stringify({
        code: observed.code,
        method: observed.method,
        requestId: observed.requestId,
      })}`);
    }
  });

  await check("async factory fromGatewayBin status success", async () => {
    if (!gatewayBin) {
      throw new Error("META_RPC_GATEWAY_BIN must be set for fromGatewayBin checks");
    }

    const factoryClient = MetaAsyncClient.fromGatewayBin(gatewayBin);
    const status = await factoryClient.status("ts-prod-factory-gateway-status");
    assertDeepEqual(status, {
      contract_version: EXPECTED_CONTRACT_VERSION,
      running: true,
      loaded_modules: ["routing"],
    }, "unexpected fromGatewayBin status");
  });

  await check("async factory fromGatewayBin transport errors surface", async () => {
    const factoryClient = MetaAsyncClient.fromGatewayBin("/__meta__/missing/sdk-test-gateway");
    let observed = null;
    try {
      await factoryClient.status("ts-prod-factory-gateway-missing");
    } catch (error) {
      observed = error;
    }
    if (!(observed instanceof Error)) {
      throw new Error(`expected Error, got ${String(observed)}`);
    }
    const message = String(observed.message || observed);
    if (!message.includes("ENOENT") && !message.toLowerCase().includes("spawn")) {
      throw new Error(`unexpected transport error message: ${message}`);
    }
  });

  await check("async factory fromHttp status success", async () => {
    let observedCall = null;
    const factoryClient = MetaAsyncClient.fromHttp("https://meta.local/rpc", {
      headers: { "x-sdk-productization": "true" },
      fetchImpl: async (url, init = {}) => {
        observedCall = { url, init };
        const payload = JSON.parse(String(init.body || "{}"));
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({
            jsonrpc: "2.0",
            id: payload.id,
            result: {
              contract_version: EXPECTED_CONTRACT_VERSION,
              running: true,
              loaded_modules: ["routing", "delivery"],
            },
          }),
        };
      },
    });

    const status = await factoryClient.status("ts-prod-factory-http-status");
    assertDeepEqual(status, {
      contract_version: EXPECTED_CONTRACT_VERSION,
      running: true,
      loaded_modules: ["routing", "delivery"],
    }, "unexpected fromHttp status");

    if (!observedCall || observedCall.url !== "https://meta.local/rpc") {
      throw new Error(`unexpected fromHttp endpoint: ${JSON.stringify(observedCall)}`);
    }
    if (!observedCall.init || observedCall.init.method !== "POST") {
      throw new Error(`unexpected fromHttp request method: ${JSON.stringify(observedCall)}`);
    }
    const headers = observedCall.init.headers || {};
    if ((headers["x-sdk-productization"] || headers["X-Sdk-Productization"]) !== "true") {
      throw new Error(`missing custom header in fromHttp request: ${JSON.stringify(headers)}`);
    }
    const payload = JSON.parse(String(observedCall.init.body || "{}"));
    if (payload.method !== "meta/status") {
      throw new Error(`unexpected fromHttp rpc payload: ${JSON.stringify(payload)}`);
    }
  });

  await check("async factory fromHttp transport errors surface", async () => {
    const factoryClient = MetaAsyncClient.fromHttp("https://meta.local/rpc", {
      fetchImpl: async () => ({
        ok: false,
        status: 503,
        text: async () => "service unavailable",
      }),
    });

    let observed = null;
    try {
      await factoryClient.status("ts-prod-factory-http-error");
    } catch (error) {
      observed = error;
    }
    if (!(observed instanceof Error)) {
      throw new Error(`expected Error, got ${String(observed)}`);
    }
    const message = String(observed.message || observed);
    if (!message.includes("status=503") || !message.includes("service unavailable")) {
      throw new Error(`unexpected transport error message: ${message}`);
    }
  });

  await check("console route helpers expose modules and experience routes", async () => {
    const modules = buildConsoleModulesRoute("token+/=?");
    const experience = buildConsoleExperienceRoute("token+/=?");
    const routes = buildConsoleRoutes("token+/=?");
    const explicit = buildConsoleRoute("/console/modules", "token+/=?");

    if (modules !== "/console/modules?auth_token=token%2B%2F%3D%3F") {
      throw new Error(`unexpected modules route: ${modules}`);
    }
    if (experience !== "/console/experience?auth_token=token%2B%2F%3D%3F") {
      throw new Error(`unexpected experience route: ${experience}`);
    }
    if (explicit !== modules) {
      throw new Error(`explicit route helper mismatch: ${explicit} vs ${modules}`);
    }
    assertDeepEqual(routes, { modules, experience }, "unexpected route map");
  });

  await check("module authoring helpers support base structures and decorators", async () => {
    const baseSpec = defineModuleSpec({
      id: "routing",
      command: "node",
      args: ["routing.js"],
      restartPolicy: "never",
      boundary: "mcp",
    });

    const decoratedSpec = decorateModuleSpec(
      baseSpec,
      (spec) => ({ ...spec, restart_policy: "on_failure" }),
      (spec) => ({ ...spec, args: [...spec.args, "--prod"] }),
    );

    const tool = defineModuleTool({
      name: "health",
      description: "returns module health",
      decorators: [
        (next) => async (input, context) => {
          const result = await next(input, context);
          return { ...result, decorated: true };
        },
      ],
      handler: async (input, context) => ({
        moduleId: context.moduleId,
        requestId: context.requestId,
        probe: input.probe,
      }),
    });

    const moduleDefinition = defineModule({
      spec: decoratedSpec,
      description: "routing module",
      tools: [tool],
    });

    const toolResult = await moduleDefinition.tools[0].handler(
      { probe: "ready" },
      { moduleId: "routing", requestId: "tool-1" },
    );

    assertDeepEqual(moduleDefinition.spec, {
      id: "routing",
      command: "node",
      args: ["routing.js", "--prod"],
      restart_policy: "on_failure",
      boundary: "mcp",
    }, "unexpected decorated spec");

    assertDeepEqual(toolResult, {
      moduleId: "routing",
      requestId: "tool-1",
      probe: "ready",
      decorated: true,
    }, "unexpected decorated tool result");
  });

  const failed = results.filter((item) => !item.ok).length;
  const passed = results.length - failed;
  const summary = {
    sdk: "typescript",
    suite: "productization",
    passed,
    failed,
    checks: results,
  };

  process.stdout.write(JSON.stringify(summary));
  process.exit(failed === 0 ? 0 : 1);
}

run().catch((error) => {
  const message = String(error && error.stack ? error.stack : error);
  process.stderr.write(`${message}\n`);
  process.exit(1);
});
