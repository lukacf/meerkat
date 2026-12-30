/**
 * Tests for MetaRuntime and MobHandle with a mock RPC transport.
 */

import { describe, it, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  GatingDecision,
  Meta,
  MetaRuntime,
  MobHandle,
  ToolCaller,
  CapabilityUnavailableError,
  NotConnectedError,
  OPENAI_GPT_LIVE_PUBLIC_CLIENT_CONTEXT_PROFILE_ID,
  RpcError,
  TransportError,
  ContractMismatchError,
  KICKOFF_NOTICES,
} from "../dist/index.js";
import type { AgentEvent } from "../dist/index.js";
import { runtimeConfig } from "./runtime-config.js";

/**
 * A stand-in gateway that answers every JSON-RPC request on stdin with
 * `result` (twin of the Python `_write_echo_gateway`). The transport spawns
 * `gatewayBin` directly, so the stand-in is a `sh` wrapper around a CommonJS
 * script run by the current node binary (a shebang would break on a
 * node path containing spaces).
 */
function writeEchoGateway(dir: string, result: Record<string, unknown>): string {
  const script = join(dir, "echo_gateway.cjs");
  writeFileSync(
    script,
    [
      'const readline = require("node:readline");',
      `const RESULT = ${JSON.stringify(result)};`,
      "const rl = readline.createInterface({ input: process.stdin });",
      'rl.on("line", (line) => {',
      "  let request;",
      "  try { request = JSON.parse(line); } catch { return; }",
      '  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: RESULT }) + "\\n");',
      "});",
      'rl.on("close", () => process.exit(0));',
      "",
    ].join("\n"),
  );
  const gateway = join(dir, "echo_gateway.sh");
  writeFileSync(
    gateway,
    `#!/bin/sh\nexec "${process.execPath}" "${script}" "$@"\n`,
    { mode: 0o755 },
  );
  return gateway;
}

// ---------------------------------------------------------------------------
// Mock RPC helper
// ---------------------------------------------------------------------------

interface RpcCall {
  method: string;
  params: Record<string, unknown> | undefined;
}

function createMockRuntime(): {
  rt: MetaRuntime;
  handle: MobHandle;
  calls: RpcCall[];
  setResponse: (
    fn: (method: string, params?: Record<string, unknown>) => unknown,
  ) => void;
} {
  const config = runtimeConfig();

  const rt = new MetaRuntime(config);
  // Mark as running so MobHandle methods don't reject
  (rt as any)._running = true;

  const calls: RpcCall[] = [];
  let responseFn: (
    method: string,
    params?: Record<string, unknown>,
  ) => unknown = () => ({});

  (rt as any)._rpc = async (
    method: string,
    params?: Record<string, unknown>,
  ) => {
    calls.push({ method, params });
    return responseFn(method, params);
  };

  const handle = rt.mobHandle();

  return {
    rt,
    handle,
    calls,
    setResponse: (fn) => {
      responseFn = fn;
    },
  };
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

describe("MetaRuntime", () => {
  it("mobHandle() returns a MobHandle", () => {
    const { handle } = createMockRuntime();
    assert.ok(handle instanceof MobHandle);
  });

  it("isRunning reflects _running state", () => {
    const { rt } = createMockRuntime();
    assert.equal(rt.isRunning, true);
  });

  it("shutdown sets isRunning to false", async () => {
    const { rt } = createMockRuntime();
    await rt.shutdown();
    assert.equal(rt.isRunning, false);
  });

  it("shutdown awaits persistent transport cleanup", async () => {
    const { rt } = createMockRuntime();
    let releaseStop: (() => void) | undefined;
    let shutdownSettled = false;
    const transport = {
      stop: () =>
        new Promise<void>((resolve) => {
          releaseStop = resolve;
        }),
    };
    (rt as any)._transport = transport;

    const shutdown = rt.shutdown().then(() => {
      shutdownSettled = true;
    });
    await Promise.resolve();

    assert.equal(shutdownSettled, false);
    assert.equal(rt.isRunning, false, "RPC admission closes before the gateway drain completes");
    await assert.rejects(
      (MetaRuntime.prototype as any)._rpc.call(rt, "meta/status", {}),
      NotConnectedError,
    );
    assert.equal(
      (rt as any)._transport,
      transport,
      "the runtime keeps the transport until its stop fulfils",
    );

    assert.ok(releaseStop);
    releaseStop();
    await shutdown;

    assert.equal(shutdownSettled, true);
    assert.equal((rt as any)._transport, null);
  });

  it("coalesces concurrent shutdown and delays reconnect until drain completes", async () => {
    const { rt } = createMockRuntime();
    let releaseStop: (() => void) | undefined;
    let stopCalls = 0;
    const transport = {
      stop: () => {
        stopCalls += 1;
        return new Promise<void>((resolve) => {
          releaseStop = resolve;
        });
      },
    };
    (rt as any)._transport = transport;

    const firstShutdown = rt.shutdown();
    const secondShutdown = rt.shutdown();
    await Promise.resolve();

    assert.equal(stopCalls, 1);
    assert.equal((rt as any)._transport, transport, "kept until its stop fulfils");
    await assert.rejects(
      (MetaRuntime.prototype as any)._rpc.call(rt, "meta/status", {}),
      NotConnectedError,
    );

    let bootstrapCalls = 0;
    (rt as any)._bootstrap = async () => {
      bootstrapCalls += 1;
      (rt as any)._running = true;
    };
    const reconnect = rt.connect();
    await Promise.resolve();
    assert.equal(bootstrapCalls, 0);

    assert.ok(releaseStop);
    releaseStop();
    await Promise.all([firstShutdown, secondShutdown, reconnect]);
    assert.equal(stopCalls, 1);
    assert.equal(bootstrapCalls, 1);
    assert.equal(rt.isRunning, true);
  });

  it("coalesces concurrent connect attempts into one bootstrap", async () => {
    const { rt } = createMockRuntime();
    (rt as any)._running = false;
    (rt as any)._transport = null;

    let markStarted: (() => void) | undefined;
    const started = new Promise<void>((resolve) => {
      markStarted = resolve;
    });
    let releaseBootstrap: (() => void) | undefined;
    const bootstrapGate = new Promise<void>((resolve) => {
      releaseBootstrap = resolve;
    });
    let bootstrapCalls = 0;
    (rt as any)._bootstrap = async () => {
      bootstrapCalls += 1;
      markStarted?.();
      await bootstrapGate;
    };

    const firstConnect = rt.connect();
    const secondConnect = rt.connect();
    await started;

    assert.equal(bootstrapCalls, 1);
    releaseBootstrap?.();
    await Promise.all([firstConnect, secondConnect]);
    assert.equal(bootstrapCalls, 1);
    assert.equal(rt.isRunning, true);
  });

  it("orders shutdown behind an admitted connect and leaves the runtime stopped", async () => {
    const { rt } = createMockRuntime();
    (rt as any)._running = false;
    (rt as any)._transport = null;

    let markStarted: (() => void) | undefined;
    const started = new Promise<void>((resolve) => {
      markStarted = resolve;
    });
    let releaseBootstrap: (() => void) | undefined;
    const bootstrapGate = new Promise<void>((resolve) => {
      releaseBootstrap = resolve;
    });
    let stopCalls = 0;
    const transport = {
      stop: async () => {
        stopCalls += 1;
      },
    };
    (rt as any)._bootstrap = async () => {
      markStarted?.();
      await bootstrapGate;
      (rt as any)._transport = transport;
    };

    const connect = rt.connect();
    await started;
    let shutdownSettled = false;
    const shutdown = rt.shutdown().then(() => {
      shutdownSettled = true;
    });
    await Promise.resolve();

    assert.equal(rt.isRunning, false);
    assert.equal(shutdownSettled, false);
    releaseBootstrap?.();
    await Promise.all([connect, shutdown]);

    assert.equal(stopCalls, 1);
    assert.equal(rt.isRunning, false);
    assert.equal((rt as any)._transport, null);
  });

  it("preserves connect, shutdown, reconnect invocation order", async () => {
    const { rt } = createMockRuntime();
    (rt as any)._running = false;
    (rt as any)._transport = null;

    let markStarted: (() => void) | undefined;
    const started = new Promise<void>((resolve) => {
      markStarted = resolve;
    });
    let releaseFirstBootstrap: (() => void) | undefined;
    const firstBootstrapGate = new Promise<void>((resolve) => {
      releaseFirstBootstrap = resolve;
    });
    let bootstrapCalls = 0;
    let stopCalls = 0;
    (rt as any)._bootstrap = async () => {
      bootstrapCalls += 1;
      if (bootstrapCalls === 1) {
        markStarted?.();
        await firstBootstrapGate;
      }
      (rt as any)._transport = {
        stop: async () => {
          stopCalls += 1;
        },
      };
    };

    const firstConnect = rt.connect();
    await started;
    const shutdown = rt.shutdown();
    const reconnect = rt.connect();
    releaseFirstBootstrap?.();
    await Promise.all([firstConnect, shutdown, reconnect]);

    assert.equal(bootstrapCalls, 2);
    assert.equal(stopCalls, 1);
    assert.equal(rt.isRunning, true);
    assert.notEqual((rt as any)._transport, null);
  });

  it("preserves shutdown, reconnect, shutdown invocation order", async () => {
    const { rt } = createMockRuntime();
    let releaseFirstStop: (() => void) | undefined;
    const firstStopGate = new Promise<void>((resolve) => {
      releaseFirstStop = resolve;
    });
    let stopCalls = 0;
    (rt as any)._transport = {
      stop: async () => {
        stopCalls += 1;
        await firstStopGate;
      },
    };
    let bootstrapCalls = 0;
    (rt as any)._bootstrap = async () => {
      bootstrapCalls += 1;
      (rt as any)._transport = {
        stop: async () => {
          stopCalls += 1;
        },
      };
    };

    const firstShutdown = rt.shutdown();
    const reconnect = rt.connect();
    const finalShutdown = rt.shutdown();
    releaseFirstStop?.();
    await Promise.all([firstShutdown, reconnect, finalShutdown]);

    assert.equal(bootstrapCalls, 1);
    assert.equal(stopCalls, 2);
    assert.equal(rt.isRunning, false);
    assert.equal((rt as any)._transport, null);
  });

  it("rustHttpBaseUrl getter and setter", () => {
    const { rt } = createMockRuntime();
    assert.equal(rt.rustHttpBaseUrl, null);
    rt.setRustHttpBase("http://127.0.0.1:8081");
    assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:8081");
  });

  it("builds console_read_only runtime option", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.consoleReadOnly = true;

    const params = (rt as any)._buildInitParams();

    assert.equal(params.runtime_options.console_read_only, true);
  });

  it("builds console_allowed_origins runtime option only for a list that names an origin", () => {
    const unset = createMockRuntime();
    assert.equal("console_allowed_origins" in (unset.rt as any)._buildInitParams().runtime_options, false);

    const empty = createMockRuntime();
    (empty.rt as any)._config.consoleAllowedOrigins = [];
    assert.equal("console_allowed_origins" in (empty.rt as any)._buildInitParams().runtime_options, false);

    const { rt } = createMockRuntime();
    const origins = ["https://console.example.test", "http://127.0.0.1:8443"];
    (rt as any)._config.consoleAllowedOrigins = origins;
    const params = (rt as any)._buildInitParams();
    assert.deepEqual(params.runtime_options.console_allowed_origins, origins);
    assert.notEqual(params.runtime_options.console_allowed_origins, origins);
  });

  it("builds console_list_nested_mobs runtime option only when set", () => {
    const { rt } = createMockRuntime();

    const unset = (rt as any)._buildInitParams();
    assert.equal(
      "console_list_nested_mobs" in (unset.runtime_options ?? {}),
      false,
    );

    (rt as any)._config.consoleListNestedMobs = false;
    const params = (rt as any)._buildInitParams();

    assert.equal(params.runtime_options.console_list_nested_mobs, false);
  });

  it("builds console_log runtime option only when a retention is set", () => {
    const { rt } = createMockRuntime();

    const unset = (rt as any)._buildInitParams();
    assert.equal("console_log" in (unset.runtime_options ?? {}), false);

    (rt as any)._config.consoleLogRetentionMs = 2_592_000_000;
    const params = (rt as any)._buildInitParams();

    assert.deepEqual(params.runtime_options.console_log, {
      retention_ms: 2_592_000_000,
    });
  });

  it("builds access_config_path runtime option", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.accessConfigPath = "config/access.toml";

    const params = (rt as any)._buildInitParams();

    assert.equal(
      params.runtime_options.access_config_path,
      "config/access.toml",
    );
  });

  it("forwards an explicit access_config_path, never drops it", () => {
    // Even an empty explicit path reaches the gateway, which refuses it;
    // only an absent path is omitted.
    const { rt } = createMockRuntime();
    assert.equal(
      "access_config_path" in (rt as any)._buildInitParams().runtime_options,
      false,
    );
    (rt as any)._config.accessConfigPath = "";
    const params = (rt as any)._buildInitParams();
    assert.equal(params.runtime_options.access_config_path, "");
  });

  it("forwards an explicit gating_config_path, never drops it", () => {
    // Even an empty explicit path reaches the gateway, which refuses it;
    // only an absent path is omitted.
    const { rt } = createMockRuntime();
    assert.equal(
      "gating_config_path" in (rt as any)._buildInitParams().runtime_options,
      false,
    );
    (rt as any)._config.gatingConfigPath = "";
    const params = (rt as any)._buildInitParams();
    assert.equal(params.runtime_options.gating_config_path, "");
  });

  it("builds meerkat_config_path runtime option", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.meerkatConfigPath = "/etc/example/config.toml";

    const params = (rt as any)._buildInitParams();

    assert.equal(
      params.runtime_options.meerkat_config_path,
      "/etc/example/config.toml",
    );
  });

  it("omits meerkat_config_path runtime option when unset", () => {
    const { rt } = createMockRuntime();

    const params = (rt as any)._buildInitParams();

    assert.equal("meerkat_config_path" in params.runtime_options, false);
  });

  it("builds provider_credentials_root runtime option", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.providerCredentialsRoot =
      "/srv/meta/users/a/credentials";

    const params = (rt as any)._buildInitParams();

    assert.equal(
      params.runtime_options.provider_credentials_root,
      "/srv/meta/users/a/credentials",
    );
  });

  it("omits provider_credentials_root runtime option when unset", () => {
    const { rt } = createMockRuntime();

    const params = (rt as any)._buildInitParams();

    assert.equal("provider_credentials_root" in params.runtime_options, false);
  });

  it("builds session_identity_config_root runtime option", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.sessionIdentityConfigRoot = "/srv/meta/volume";

    const params = (rt as any)._buildInitParams();

    assert.equal(
      params.runtime_options.session_identity_config_root,
      "/srv/meta/volume",
    );
  });

  it("omits session_identity_config_root runtime option when unset", () => {
    const { rt } = createMockRuntime();

    const params = (rt as any)._buildInitParams();

    assert.equal(
      "session_identity_config_root" in params.runtime_options,
      false,
    );
  });

  it("builds native_realm and member_auth_binding runtime options", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.nativeRealm = {
      realmId: "native-team",
      contextRoot: "/srv/native/context",
      stateRoot: "/srv/native/realms",
      userConfigRoot: "/srv/native/home",
    };
    (rt as any)._config.memberAuthBinding = {
      realm: "native-team",
      binding: "b",
      origin: "configured",
    };

    const params = (rt as any)._buildInitParams();

    assert.deepEqual(params.runtime_options.native_realm, {
      realm_id: "native-team",
      context_root: "/srv/native/context",
      state_root: "/srv/native/realms",
      user_config_root: "/srv/native/home",
    });
    assert.deepEqual(params.runtime_options.member_auth_binding, {
      realm: "native-team",
      binding: "b",
      origin: "configured",
    });
  });

  it("omits native_realm and member_auth_binding runtime options when unset", () => {
    const { rt } = createMockRuntime();

    const params = (rt as any)._buildInitParams();

    assert.equal("native_realm" in params.runtime_options, false);
    assert.equal("member_auth_binding" in params.runtime_options, false);
  });

  it("builds http_listen, http_public_base_url and allow_remote runtime options", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.httpListen = "0.0.0.0:8080";
    (rt as any)._config.httpPublicBaseUrl = "https://mob.example.com";
    (rt as any)._config.allowRemote = true;

    const params = (rt as any)._buildInitParams();

    assert.equal(params.runtime_options.http_listen, "0.0.0.0:8080");
    assert.equal(
      params.runtime_options.http_public_base_url,
      "https://mob.example.com",
    );
    assert.equal(params.runtime_options.allow_remote, true);
  });

  it("transmits allow_remote=false rather than dropping it", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.allowRemote = false;

    const params = (rt as any)._buildInitParams();

    assert.equal(params.runtime_options.allow_remote, false);
  });

  it("omits the http exposure runtime options when unset", () => {
    const { rt } = createMockRuntime();

    const params = (rt as any)._buildInitParams();

    assert.equal("http_listen" in params.runtime_options, false);
    assert.equal("http_public_base_url" in params.runtime_options, false);
    assert.equal("allow_remote" in params.runtime_options, false);
  });

  it("rustHttpPublicBaseUrl prefers the advertised base and falls back to the local one", () => {
    const { rt } = createMockRuntime();
    assert.equal(rt.rustHttpPublicBaseUrl, null);
    rt.setRustHttpBase("http://127.0.0.1:8081");
    assert.equal(rt.rustHttpPublicBaseUrl, "http://127.0.0.1:8081");
    (rt as any)._rustHttpPublicBase = "https://mob.example.com";
    assert.equal(rt.rustHttpPublicBaseUrl, "https://mob.example.com");
    assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:8081");
  });

  // Twin of the Python test_connect_records_local_and_advertised_base_urls:
  // drives the real connect()/_bootstrap path against a stand-in gateway, so
  // the init-result parse block is what sets both base URLs (a test that
  // assigns _rustHttpPublicBase directly cannot notice that block vanishing).
  it("connect() records the local and advertised base URLs from the init result", async () => {
    const dir = mkdtempSync(join(tmpdir(), "meta-echo-gateway-"));
    const gateway = writeEchoGateway(dir, {
      http_base_url: "http://127.0.0.1:1",
      http_public_base_url: "https://mob.example.com",
    });
    const rt = new MetaRuntime(
      (Meta.builder().gateway(gateway) as any)._config,
    );
    try {
      await rt.connect();
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:1");
      assert.equal(rt.rustHttpPublicBaseUrl, "https://mob.example.com");
    } finally {
      await rt.shutdown();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("connect() falls back to the local base when the init result declares no advertised base", async () => {
    const dir = mkdtempSync(join(tmpdir(), "meta-echo-gateway-"));
    const gateway = writeEchoGateway(dir, {
      http_base_url: "http://127.0.0.1:1",
      http_public_base_url: null,
    });
    const rt = new MetaRuntime(
      (Meta.builder().gateway(gateway) as any)._config,
    );
    try {
      await rt.connect();
      assert.equal(rt.rustHttpBaseUrl, "http://127.0.0.1:1");
      assert.equal(rt.rustHttpPublicBaseUrl, "http://127.0.0.1:1");
    } finally {
      await rt.shutdown();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("builds agent_memory runtime option", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.agentMemoryConfig = {
      selection: "contextual",
      max_entries: 8,
      recall_timeout_ms: 1200,
      recall_failure_policy: "fail",
    };

    const params = (rt as any)._buildInitParams();

    assert.deepEqual(params.runtime_options.agent_memory, {
      selection: "contextual",
      max_entries: 8,
      recall_timeout_ms: 1200,
      recall_failure_policy: "fail",
    });
  });

  it("builds workgraph runtime option when explicitly set", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.workgraphEnabled = false;

    const params = (rt as any)._buildInitParams();

    assert.equal(params.runtime_options.workgraph, false);
  });

  it("passes a workgraph durable-store directory string through", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.workgraphEnabled = "/var/lib/mob/workgraph";

    const params = (rt as any)._buildInitParams();

    assert.equal(params.runtime_options.workgraph, "/var/lib/mob/workgraph");
  });

  it("emits the decision ingresses as runtime_options.decisions", () => {
    const { rt } = createMockRuntime();
    assert.equal((rt as any)._buildInitParams().runtime_options.decisions, undefined);
    (rt as any)._config.decisionIngresses = [
      { ingress: "chat", attests: "person", maxClockSkewMs: 5000 },
    ];

    const params = (rt as any)._buildInitParams();

    assert.deepEqual(params.runtime_options.decisions, {
      ingresses: [{ ingress: "chat", attests: "person", max_clock_skew_ms: 5000 }],
    });
  });

  it("omits workgraph runtime option when unset", () => {
    const { rt } = createMockRuntime();

    const params = (rt as any)._buildInitParams();

    assert.equal("workgraph" in params.runtime_options, false);
  });

  it("omits experimental live registration unless explicitly configured", () => {
    const { rt } = createMockRuntime();

    const params = (rt as any)._buildInitParams();

    assert.equal("experimental_live" in params.runtime_options, false);
    assert.equal("openai_live" in params.runtime_options, false);
  });

  it("builds the public openai live registration", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.openaiLiveConfig = {
      principal: "user:luka",
      realm: "example",
      authBinding: { realm: "example", binding: "openai-api-key", profile: "luka" },
      voice: "marin",
      sessionInstructions: "You are a test voice agent.",
    };

    const params = (rt as any)._buildInitParams();

    assert.deepEqual(params.runtime_options.openai_live, {
      principal: "user:luka",
      realm: "example",
      auth_binding: { realm: "example", binding: "openai-api-key", profile: "luka" },
      voice: "marin",
      session_instructions: "You are a test voice agent.",
    });
    assert.equal("experimental_live" in params.runtime_options, false);
  });

  it("builds the explicit experimental live registration", () => {
    const { rt } = createMockRuntime();
    (rt as any)._config.experimentalLiveConfig = {
      principal: "user:luka",
      realm: "example",
      factoryKind: "openai-gpt-live",
      factoryVersion: "v1",
      gate0Qualification: "gate0-v1",
      authBinding: {
        realm: "example",
        binding: "chatgpt-oauth",
        profile: "luka",
      },
      voice: "marin",
      executionProfiles: [
        {
          profileId: "example.device.open-room.v1",
          sessionInstructions: "You are a test voice agent.",
        },
      ],
    };

    const params = (rt as any)._buildInitParams();

    assert.deepEqual(params.runtime_options.experimental_live, {
      principal: "user:luka",
      realm: "example",
      factory_kind: "openai-gpt-live",
      factory_version: "v1",
      gate0_qualification: "gate0-v1",
      auth_binding: {
        realm: "example",
        binding: "chatgpt-oauth",
        profile: "luka",
      },
      voice: "marin",
      execution_profiles: [
        {
          profile_id: "example.device.open-room.v1",
          session_instructions: "You are a test voice agent.",
        },
      ],
    });
  });
});

describe("MobHandle.status()", () => {
  it("sends meta/status and parses the result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      contract_version: "0.6.0",
      running: true,
      loaded_modules: ["mod-a", "mod-b"],
    }));

    const result = await handle.status();
    assert.equal(calls.length, 1);
    assert.equal(calls[0].method, "meta/status");
    assert.equal(result.contractVersion, "0.6.0");
    assert.equal(result.running, true);
    assert.deepEqual(result.loadedModules, ["mod-a", "mod-b"]);
  });
});

describe("MobHandle.capabilities()", () => {
  it("sends meta/capabilities and parses the result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      contract_version: "0.6.0",
      methods: ["meta/status", "meta/capabilities"],
      loaded_modules: ["mod-a"],
    }));

    const result = await handle.capabilities();
    assert.equal(calls[0].method, "meta/capabilities");
    assert.equal(result.contractVersion, "0.6.0");
    assert.deepEqual(result.methods, ["meta/status", "meta/capabilities"]);
    assert.deepEqual(result.loadedModules, ["mod-a"]);
  });
});

describe("MobHandle.storageDoctor()", () => {
  it("sends meta/storage/doctor with snake_case params and parses the result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      state_dir: "/var/lib/meta/state",
      diagnosis: {
        findings: [
          {
            severity: "error",
            code: "file-name-twins",
            message: "2 spellings of the 'sessions' store exist side by side",
            path: "/var/lib/meta/state/sessions.db",
          },
        ],
        inventory: [{ realm: "state", root: "/var/lib/meta/state" }],
      },
      storage: { blob_durability: "persistent_disk" },
    }));

    const result = await handle.storageDoctor({
      stateDir: "/var/lib/meta/state",
      identity: "domain:security",
    });
    assert.equal(calls[0].method, "meta/storage/doctor");
    assert.deepEqual(calls[0].params, {
      state_dir: "/var/lib/meta/state",
      identity: "domain:security",
    });
    assert.equal(result.stateDir, "/var/lib/meta/state");
    assert.equal(result.findings.length, 1);
    assert.equal(result.findings[0].code, "file-name-twins");
    assert.equal(result.findings[0].severity, "error");
    assert.equal(result.findings[0].path, "/var/lib/meta/state/sessions.db");
    assert.equal(result.findings[0].realm, undefined);
    assert.equal(result.inventory.length, 1);
    assert.deepEqual(result.storage, { blob_durability: "persistent_disk" });
  });

  it("omits params left unset and maps a null storage summary", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      state_dir: "/s",
      diagnosis: { findings: [], inventory: [] },
      storage: null,
    }));

    const result = await handle.storageDoctor();
    assert.deepEqual(calls[0].params, {});
    assert.equal(result.storage, null);
    assert.deepEqual(result.findings, []);
  });
});

describe("MobHandle Rust gateway parity wrappers", () => {
  it("sends session store BigQuery RPC name", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ rows: 1 }));

    const result = await handle.sessionStoreBigQuery({ operation: "probe" });

    assert.equal(calls[0].method, "meta/session_store/bigquery");
    assert.deepEqual(calls[0].params, { operation: "probe" });
    assert.deepEqual(result, { rows: 1 });
  });

  it("sends split Meta editor catalog RPC names", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse((method) => {
      if (method === "meta/tools/catalog") {
        return {
          schema_version: "mobpack.editor.v1",
          runtime_backed: false,
          source: "meta/tool-config",
          tool_catalog: [{ id: "shell" }],
        };
      }
      if (method === "meta/skills/catalog") {
        return {
          schema_version: "mobpack.editor.v1",
          runtime_backed: false,
          source: "meta/authoring-skill-realms",
          skill_realms: [{ id: "meta/authoring" }],
        };
      }
      if (method === "meta/agent_definitions/list") {
        return {
          schema_version: "mobpack.editor.v1",
          runtime_backed: false,
          source: "meta/authoring-agent-definitions",
          agent_definitions: [{ id: "authoring:reviewer" }],
        };
      }
      if (method === "meta/mobpacks/templates") {
        return {
          schema_version: "mobpack.editor.v1",
          source: "meta/mobpack-templates",
          blank_mobpack: { document: {} },
          sample_mobpacks: [{ id: "sample" }],
          sample_agent_definitions: [{ id: "sample:reviewer" }],
          templates: { blank_mobpack: { document: {} } },
        };
      }
      return {
        schema_version: "mobpack.editor.v1",
        runtime_backed: false,
        sources: { tools: "meta/tools/catalog" },
        templates: {},
        tool_catalog: [{ id: "shell" }],
        skill_realms: [{ id: "meta/authoring" }],
        blank_mobpack: { document: {} },
        sample_mobpacks: [{ id: "sample" }],
        agent_definitions: [{ id: "authoring:reviewer" }],
        sample_agent_definitions: [{ id: "sample:reviewer" }],
        models: [],
        provider_defaults: [],
      };
    });

    assert.deepEqual((await handle.toolsCatalog()).toolCatalog, [{ id: "shell" }]);
    assert.deepEqual((await handle.skillsCatalog()).skillRealms, [{ id: "meta/authoring" }]);
    assert.deepEqual((await handle.agentDefinitions()).agentDefinitions, [{ id: "authoring:reviewer" }]);
    assert.deepEqual((await handle.mobpackTemplates()).sampleMobpacks, [{ id: "sample" }]);
    assert.deepEqual((await handle.mobpackCatalogs()).sources, { tools: "meta/tools/catalog" });
    assert.deepEqual(calls.map((call) => call.method), [
      "meta/tools/catalog",
      "meta/skills/catalog",
      "meta/agent_definitions/list",
      "meta/mobpacks/templates",
      "meta/mobpacks/catalogs",
    ]);
  });
});

describe("MobHandle mobpack authoring wrappers", () => {
  const validationPayload = {
    ok: true,
    diagnostics: [],
    display_rows: [
      { kind: "ok", glyph: "✓", head: "valid", sub: "", meta: "" },
    ],
    mob_id: "demo",
    flow_ids: ["flow_a"],
    validation_source: "meta/mobpacks/validate",
    deploy_command: "rkat mob deploy",
  };

  const draftRowPayload = (revision = 1, canUndo = false, canRedo = false) => ({
    id: "f_demo",
    name: "Demo",
    version: "mobpack.editor.v1",
    stage: "draft",
    trigger: "Meta authoring draft",
    source: "meta/mobpacks/create",
    revision,
    etag: `f_demo:${revision}`,
    updated_at_unix_ms: 1700000000000,
    document: { mob_id: "demo" },
    validation: { ok: true },
    can_undo: canUndo,
    can_redo: canRedo,
  });

  function setMobpackResponses(
    setResponse: (
      fn: (method: string, params?: Record<string, unknown>) => unknown,
    ) => void,
  ): void {
    const responses: Record<string, unknown> = {
      "meta/mobpacks/validate": validationPayload,
      "meta/mobpacks/source": {
        filename: "demo.mobpack",
        media_type: "application/vnd.meerkat.mobpack",
        mob_toml: '[mob]\nid = "demo"\n',
        source_files: [
          {
            path: "mob.toml",
            media_type: "text/x-toml",
            size_bytes: 18,
            content_base64: "W21vYl0=",
            sha256: "abc",
          },
        ],
        validation: validationPayload,
        source: "meta/mobpacks/source",
      },
      "meta/mobpacks/export": {
        filename: "demo.mobpack",
        media_type: "application/vnd.meerkat.mobpack",
        content_base64: "UEsDBA==",
        mob_toml: '[mob]\nid = "demo"\n',
        source_files: [],
        validation: validationPayload,
      },
      "meta/mobpacks/import": {
        document: { mob_id: "demo" },
        validation: validationPayload,
        source: "meta/mobpacks/import:mob.toml",
        source_label: "demo.toml",
        source_media_type: "text/x-toml",
      },
      "meta/mobpacks/list": {
        source: "meta/mobpacks/list",
        store_path: "/tmp/drafts.json",
        runtime_backed: false,
        rows: [draftRowPayload()],
      },
      "meta/mobpacks/get": {
        source: "meta/mobpacks/get",
        store_path: "/tmp/drafts.json",
        runtime_backed: false,
        row: draftRowPayload(),
      },
      "meta/mobpacks/create": {
        source: "meta/mobpacks/create",
        store_path: "/tmp/drafts.json",
        row: draftRowPayload(),
        rows: [draftRowPayload()],
      },
      "meta/mobpacks/save": {
        source: "meta/mobpacks/save",
        store_path: "/tmp/drafts.json",
        row: draftRowPayload(2),
        rows: [draftRowPayload(2)],
      },
      "meta/mobpacks/undo": {
        source: "meta/mobpacks/undo",
        store_path: "/tmp/drafts.json",
        stepped: true,
        row: draftRowPayload(3, false, true),
        rows: [draftRowPayload(3, false, true)],
      },
      "meta/mobpacks/redo": {
        source: "meta/mobpacks/redo",
        store_path: "/tmp/drafts.json",
        stepped: false,
        reason: "nothing to redo",
        row: draftRowPayload(3, false, true),
        rows: [draftRowPayload(3, false, true)],
      },
      "meta/mobpacks/delete": {
        source: "meta/mobpacks/delete",
        store_path: "/tmp/drafts.json",
        id: "f_demo",
        deleted: true,
        rows: [],
      },
      "meta/mobpacks/apply_operation": {
        source: "meta/mobpacks/apply_operation",
        operation: "add_member",
        ok: true,
        document: { mob_id: "demo", members: [{ id: "reviewer" }] },
        selection: { kind: "agent", id: "reviewer" },
        validation: validationPayload,
      },
      "meta/mobpacks/deploy_command": {
        command: "rkat mob deploy demo.mobpack",
        argv: ["rkat", "mob", "deploy", "demo.mobpack"],
        deploy_command: "rkat mob deploy",
        filename: "demo.mobpack",
        validation: validationPayload,
        source: "meerkat_meta::mobpack::deploy_argv",
      },
      "meta/mobpacks/deploy": {
        filename: "demo.mobpack",
        pack_path: "/tmp/demo.mobpack",
        pack_sha256: "deadbeef",
        command: "rkat mob deploy /tmp/demo.mobpack",
        argv: ["rkat", "mob", "deploy", "/tmp/demo.mobpack"],
        plan_trace: [{ step: "validate" }],
        executed: false,
        success: false,
        validation: validationPayload,
        display_rows: [],
      },
    };
    setResponse((method) => responses[method]);
  }

  it("sends mobpack authoring RPC names with snake_case params", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setMobpackResponses(setResponse);
    const document = { mob_id: "demo", members: [] };

    const validation = await handle.mobpackValidate(document, true);
    assert.equal(validation.ok, true);
    assert.equal(validation.deployCommand, "rkat mob deploy");
    assert.equal(validation.displayRows[0].kind, "ok");
    assert.deepEqual(validation.flowIds, ["flow_a"]);

    const source = await handle.mobpackSource(document);
    assert.equal(source.sourceFiles[0].path, "mob.toml");
    assert.equal(source.validation.ok, true);

    const exported = await handle.mobpackExport(document);
    assert.equal(exported.contentBase64, "UEsDBA==");
    assert.equal(exported.filename, "demo.mobpack");

    const imported = await handle.mobpackImport({
      mobToml: '[mob]\nid = "demo"\n',
      sourceName: "demo.toml",
    });
    assert.deepEqual(imported.document, { mob_id: "demo" });
    assert.equal(imported.source, "meta/mobpacks/import:mob.toml");

    const listed = await handle.mobpackList();
    assert.equal(listed.rows[0].id, "f_demo");
    assert.equal(listed.rows[0].revision, 1);
    assert.equal(listed.storePath, "/tmp/drafts.json");

    const got = await handle.mobpackGet("f_demo");
    assert.equal(got.row.etag, "f_demo:1");
    assert.equal(got.row.stage, "draft");

    const created = await handle.mobpackCreate({
      template: "blank",
      name: "Demo",
    });
    assert.equal(created.row.id, "f_demo");

    const saved = await handle.mobpackSave("f_demo", document, {
      stage: "draft",
      expectedRevision: 1,
      expectedEtag: "f_demo:1",
    });
    assert.equal(saved.row.revision, 2);

    const undone = await handle.mobpackUndo("f_demo", {
      expectedRevision: 2,
      expectedEtag: "f_demo:2",
    });
    assert.equal(undone.stepped, true);
    assert.equal(undone.reason, null);
    assert.equal(undone.row.revision, 3);
    assert.equal(undone.row.canUndo, false);
    assert.equal(undone.row.canRedo, true);

    const redone = await handle.mobpackRedo("f_demo");
    assert.equal(redone.stepped, false);
    assert.equal(redone.reason, "nothing to redo");
    assert.equal(redone.row.etag, "f_demo:3");

    const deleted = await handle.mobpackDelete("f_demo", 2);
    assert.equal(deleted.deleted, true);
    assert.equal(deleted.id, "f_demo");

    const applied = await handle.mobpackApplyOperation(
      document,
      { type: "add_member", member: { id: "reviewer" } },
      "snap-1",
    );
    assert.equal(applied.ok, true);
    assert.deepEqual(applied.selection, { kind: "agent", id: "reviewer" });
    assert.equal(applied.validation.ok, true);

    const preview = await handle.mobpackDeployCommand(document);
    assert.deepEqual(preview.argv, ["rkat", "mob", "deploy", "demo.mobpack"]);

    const deployed = await handle.mobpackDeploy(document, false);
    assert.equal(deployed.executed, false);
    assert.equal(deployed.packSha256, "deadbeef");

    assert.deepEqual(calls.map((call) => call.method), [
      "meta/mobpacks/validate",
      "meta/mobpacks/source",
      "meta/mobpacks/export",
      "meta/mobpacks/import",
      "meta/mobpacks/list",
      "meta/mobpacks/get",
      "meta/mobpacks/create",
      "meta/mobpacks/save",
      "meta/mobpacks/undo",
      "meta/mobpacks/redo",
      "meta/mobpacks/delete",
      "meta/mobpacks/apply_operation",
      "meta/mobpacks/deploy_command",
      "meta/mobpacks/deploy",
    ]);
    assert.deepEqual(calls[0].params, { document, rkat_validate: true });
    assert.deepEqual(calls[1].params, { document });
    assert.deepEqual(calls[2].params, { document });
    assert.deepEqual(calls[3].params, {
      mob_toml: '[mob]\nid = "demo"\n',
      source_name: "demo.toml",
    });
    assert.deepEqual(calls[4].params, {});
    assert.deepEqual(calls[5].params, { id: "f_demo" });
    assert.deepEqual(calls[6].params, { template: "blank", name: "Demo" });
    assert.deepEqual(calls[7].params, {
      id: "f_demo",
      document,
      stage: "draft",
      expected_revision: 1,
      expected_etag: "f_demo:1",
    });
    assert.deepEqual(calls[8].params, {
      id: "f_demo",
      expected_revision: 2,
      expected_etag: "f_demo:2",
    });
    assert.deepEqual(calls[9].params, { id: "f_demo" });
    assert.deepEqual(calls[10].params, { id: "f_demo", expected_revision: 2 });
    assert.deepEqual(calls[11].params, {
      document,
      operation: { type: "add_member", member: { id: "reviewer" } },
      expected_catalog_snapshot_id: "snap-1",
    });
    assert.deepEqual(calls[12].params, { document });
    assert.deepEqual(calls[13].params, { document, execute: false });
  });

  it("omits optional params when not provided", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setMobpackResponses(setResponse);

    await handle.mobpackValidate({ mob_id: "demo" });
    await handle.mobpackCreate();
    await handle.mobpackDelete("f_demo");
    await handle.mobpackUndo("f_demo");
    await handle.mobpackRedo("f_demo");
    await handle.mobpackDeploy({ mob_id: "demo" });

    assert.deepEqual(calls[0].params, { document: { mob_id: "demo" } });
    assert.deepEqual(calls[1].params, {});
    assert.deepEqual(calls[2].params, { id: "f_demo" });
    assert.deepEqual(calls[3].params, { id: "f_demo" });
    assert.deepEqual(calls[4].params, { id: "f_demo" });
    assert.deepEqual(calls[5].params, { document: { mob_id: "demo" } });
  });
});

describe("MobHandle.spawn()", () => {
  it("sends meta/spawn_member with discovery spec", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      accepted: true,
      module_id: "mod-x",
      agent_identity: "m-1",
      role: "assistant",
    }));

    const result = await handle.spawn({
      role: "assistant",
      agentIdentity: "m-1",
      labels: { role: "helper" },
    });

    assert.equal(calls[0].method, "meta/spawn_member");
    assert.equal(calls[0].params!.role, "assistant");
    assert.equal(calls[0].params!.agent_identity, "m-1");
    assert.deepEqual(calls[0].params!.labels, { role: "helper" });
    assert.equal(result.accepted, true);
    assert.equal(result.moduleId, "mod-x");
    assert.equal(result.agentIdentity, "m-1");
    assert.equal(result.role, "assistant");
  });
});

describe("MobHandle.spawnMember()", () => {
  it("sends meta/spawn_member with module_id", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      accepted: true,
      module_id: "mod-y",
      agent_identity: null,
      role: null,
    }));

    const result = await handle.spawnMember("mod-y");
    assert.equal(calls[0].method, "meta/spawn_member");
    assert.deepEqual(calls[0].params, { module_id: "mod-y" });
    assert.equal(result.accepted, true);
    assert.equal(result.moduleId, "mod-y");
    assert.equal(result.agentIdentity, null);
    assert.equal(result.role, null);
  });
});

describe("MobHandle.spawnProfileMember()", () => {
  it("sends the member form alone when the spawn states nothing", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ accepted: true, meerkat_id: "worker-1" }));

    const result = await handle.spawnProfileMember("worker", "worker-1");

    assert.equal(calls[0].method, "meta/spawn_member");
    assert.deepEqual(calls[0].params, {
      profile: "worker",
      meerkat_id: "worker-1",
    });
    assert.deepEqual(result, { accepted: true, meerkatId: "worker-1" });
  });

  it("sends the kickoff notices it states", async () => {
    for (const stated of ["wired_peers", "off"] as const) {
      const { handle, calls, setResponse } = createMockRuntime();
      setResponse(() => ({ accepted: true, meerkat_id: "worker-1" }));

      await handle.spawnProfileMember("worker", "worker-1", {
        initialMessage: "start",
        kickoffNotices: stated,
      });

      assert.deepEqual(calls[0].params, {
        profile: "worker",
        meerkat_id: "worker-1",
        initial_message: "start",
        kickoff_notices: stated,
      });
    }
  });

  it("refuses a kickoffNotices value outside the two before anything is sent", async () => {
    for (const stated of ["OFF", "sometimes", "", true, 0]) {
      const { handle, calls } = createMockRuntime();

      await assert.rejects(
        handle.spawnProfileMember("worker", "worker-1", {
          kickoffNotices: stated as never,
        }),
        (error: unknown) =>
          error instanceof TypeError &&
          error.message.startsWith("kickoffNotices: "),
      );
      assert.equal(calls.length, 0);
    }
  });

  it("names the member the gateway seated", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({ accepted: true, meerkat_id: "seated-as" }));

    const result = await handle.spawnProfileMember("worker", "asked-for");

    assert.equal(result.meerkatId, "seated-as");
  });

  it("has two values for the option", () => {
    assert.deepEqual(KICKOFF_NOTICES, ["wired_peers", "off"]);
  });
});

describe("MobHandle.memberStatus() kickoff", () => {
  it("carries the member's kickoff state", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      status: "active",
      tokens_used: 0,
      is_final: false,
      kickoff: { phase: "started" },
    }));

    const status = await handle.memberStatus("worker-1");

    assert.equal(calls[0].method, "meta/member_status");
    assert.deepEqual(calls[0].params, { member_id: "worker-1" });
    assert.deepEqual(status.kickoff, { phase: "started" });
  });

  it("is null for a member that has no kickoff", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({ status: "active", tokens_used: 0, is_final: false }));

    assert.equal((await handle.memberStatus("worker-1")).kickoff, null);
  });
});

describe("MobHandle.reconcile()", () => {
  it("sends meta/reconcile with modules array", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      accepted: true,
      reconciled_modules: ["mod-a", "mod-b"],
      added: 2,
    }));

    const result = await handle.reconcile(["mod-a", "mod-b"]);
    assert.equal(calls[0].method, "meta/reconcile");
    assert.deepEqual(calls[0].params, { modules: ["mod-a", "mod-b"] });
    assert.equal(result.accepted, true);
    assert.deepEqual(result.reconciledModules, ["mod-a", "mod-b"]);
    assert.equal(result.added, 2);
  });
});

describe("MobHandle.subscribeEvents()", () => {
  it("sends meta/events/subscribe with scope", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      scope: "mob",
      replay_from_event_id: null,
      keep_alive: { interval_ms: 30000, event: "ping" },
      keep_alive_comment: "keep-alive",
      event_frames: ["frame-1"],
      events: [
        {
          event_id: "e-1",
          source: "system",
          timestamp_ms: 1000,
          event: { type: "test" },
        },
      ],
    }));

    const result = await handle.subscribeEvents("mob", "evt-0", "agent-1");
    assert.equal(calls[0].method, "meta/events/subscribe");
    assert.equal(calls[0].params!.scope, "mob");
    assert.equal(calls[0].params!.last_event_id, "evt-0");
    assert.equal(calls[0].params!.agent_id, "agent-1");
    assert.equal(result.scope, "mob");
    assert.equal(result.replayFromEventId, null);
    assert.equal(result.keepAlive.intervalMs, 30000);
    assert.equal(result.keepAlive.event, "ping");
    assert.equal(result.events.length, 1);
    assert.equal(result.events[0].eventId, "e-1");
  });

  it("defaults scope to mob with no optional params", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      scope: "mob",
      replay_from_event_id: null,
      keep_alive: { interval_ms: 30000, event: "ping" },
      keep_alive_comment: "",
      event_frames: [],
      events: [],
    }));

    await handle.subscribeEvents();
    assert.deepEqual(calls[0].params, { scope: "mob" });
  });
});

describe("MobHandle native review subscription compatibility", () => {
  for (const surface of ["agent", "mob"] as const) {
    for (const approvalId of [undefined, "B6503200-06B6-4157-AFC0-2A3C8D124178"]) {
      it(`${surface} subscription preserves ${approvalId ? "referenced" : "kind-only"} review feedback and subsequent events`, async () => {
        const { rt, handle, calls } = createMockRuntime();
        const memberId = "native-review-agent";
        const callId = "  native-review-call  ";
        const refusal = JSON.stringify({
          error: "review_unsatisfied",
          message: "operation review remains unsatisfied",
          data: {
            kind: approvalId ? "human_consent_required" : "denied",
            ...(approvalId === undefined ? {} : { approval_id: approvalId }),
          },
        });
        const unavailable = JSON.stringify({
          error: "review_unavailable",
          message: "operation reviewer is not installed",
          data: { kind: "reviewer_missing" },
        });
        const modelNotices = [
          { code: "REVIEW_UNSATISFIED", review: { review: "unsatisfied", kind: "denied" } },
          { code: "REVIEW_UNAVAILABLE", review: { review: "unavailable", kind: "reviewer_missing" } },
        ].map((payload) => ({
          type: "system_notice",
          message: {
            role: "system_notice", kind: "generic", body: "Review feedback",
            blocks: [{ type: "runtime_notice", category: "operation_review_required", detail: null, payload }],
          },
          future_detail: { version: 99, values: [null, "opaque"] },
        }));
        // This unknown event is deliberately not a native consent state. Its
        // label/reference must not become a decision or an execution result.
        const unknown = {
          type: "future_review_diagnostic", status: "Approved",
          approval_id: "B6503200-06B6-4157-AFC0-2A3C8D124178",
          future_detail: { values: [null, { label: "opaque" }] },
        };
        // `result` is the Meta projection of native tool content on the result
        // event; the execution fact for the same call carries no body.
        // The optional reference is fixture wire data, not proof of issuance.
        const payloads = [
          { type: "run_started", session_id: "native-review-session", prompt: "Use permitted work" },
          { type: "tool_execution_completed", id: callId, name: "write_file", is_error: true, duration_ms: 0 },
          { type: "tool_result_received", id: callId, name: "write_file",
            content: [{ type: "text", text: refusal }], result: refusal, is_error: true },
          { type: "tool_result_received", id: "unavailable-call", name: "write_file",
            content: [{ type: "text", text: unavailable }], result: unavailable, is_error: true },
          ...modelNotices,
          unknown,
          { type: "tool_execution_completed", id: "permitted-call", name: "read_file", is_error: false, duration_ms: 1 },
          { type: "tool_result_received", id: "permitted-call", name: "read_file",
            content: [{ type: "text", text: "permitted sibling" }], result: "permitted sibling", is_error: false },
          { type: "text_delta", delta: "Continuing with permitted work." },
          { type: "run_completed", session_id: "native-review-session", result: "Actual terminal packet" },
        ];
        const originalPayloads = JSON.stringify(payloads);
        const subscriptions: Array<{ scope: string; memberId?: string }> = [];
        let closedSources = 0;
        // Only the source is a fixture. Both public methods and their actual
        // agent/mob envelope parsers run; this does not exercise HTTP/native execution.
        async function* source(scope: "agent" | "mob", requestedMember?: string) {
          subscriptions.push({ scope, ...(requestedMember === undefined ? {} : { memberId: requestedMember }) });
          try {
            for (const [index, payload] of payloads.entries()) {
              yield {
                id: String(index), event: payload.type,
                data: JSON.stringify(scope === "agent" ? payload : {
                  member_id: memberId, timestamp_ms: 1700000000000 + index, payload,
                }),
              };
            }
          } finally {
            closedSources += 1;
          }
        }
        const bridge = rt.sseBridge();
        bridge.agentEvents = (id) => source("agent", id);
        bridge.mobEvents = () => source("mob");
        rt.sseBridge = () => bridge;

        const events: AgentEvent[] = [];
        const stream = surface === "agent" ? handle.subscribeAgent(memberId) : handle.subscribeMob();
        for await (const envelope of stream) {
          assert.equal("memberId" in envelope, surface === "mob");
          if ("memberId" in envelope) {
            assert.equal(envelope.memberId, memberId);
            assert.equal(envelope.timestampMs, 1700000000000 + events.length);
          } else {
            assert.equal(envelope.eventType, payloads[events.length].type);
          }
          events.push(envelope.event);
        }

        assert.deepEqual(events.map((event) => event.type), payloads.map((payload) => payload.type));
        assert.deepEqual(events[1], { type: "tool_execution_completed", id: callId, name: "write_file", isError: true, durationMs: 0 });
        const blocked = events[2];
        assert.ok("id" in blocked && "result" in blocked && "isError" in blocked);
        assert.deepEqual([blocked.id, blocked.result, blocked.isError], [callId, refusal, true]);
        const detail = JSON.parse(blocked.result).data;
        assert.equal(Object.hasOwn(detail, "approval_id"), approvalId !== undefined);
        assert.equal(detail.approval_id, approvalId);
        const unavailableResult = events[3];
        assert.ok("result" in unavailableResult && "isError" in unavailableResult);
        assert.deepEqual([unavailableResult.result, unavailableResult.isError], [unavailable, true]);
        for (const [index, notice] of [...modelNotices, unknown].entries()) {
          const projected = events[4 + index];
          assert.ok("data" in projected);
          assert.deepEqual(projected.data, notice);
        }
        assert.deepEqual(events[7], { type: "tool_execution_completed", id: "permitted-call", name: "read_file",
          isError: false, durationMs: 1 });
        assert.deepEqual(events[8], { type: "tool_result_received", id: "permitted-call", name: "read_file",
          result: "permitted sibling", isError: false });
        assert.deepEqual(events[9], { type: "text_delta", delta: "Continuing with permitted work." });
        assert.deepEqual(events[10], { type: "run_completed", sessionId: "native-review-session", result: "Actual terminal packet" });
        assert.equal(events.some((event) => event.type === "run_failed"), false);
        assert.deepEqual(subscriptions, [surface === "agent" ? { scope: "agent", memberId } : { scope: "mob" }]);
        assert.equal(closedSources, 1);
        assert.deepEqual(calls, []); // No automatic approval, retry, send or other RPC.
        assert.equal(JSON.stringify(payloads), originalPayloads);
        assert.equal(rt.isRunning, true);
      });
    }
  }
});

describe("MobHandle.send()", () => {
  it("sends meta/send_message and parses result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      accepted: true,
      member_id: "m-1",
      session_id: "sess-1",
    }));

    const result = await handle.send("m-1", "Hello!");
    assert.equal(calls[0].method, "meta/send_message");
    assert.deepEqual(calls[0].params, { member_id: "m-1", message: "Hello!" });
    assert.equal(result.accepted, true);
    assert.equal(result.memberId, "m-1");
    assert.equal(result.sessionId, "sess-1");
  });

  it("sends image content blocks with strict source shape", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      accepted: true,
      member_id: "m-1",
      session_id: "sess-1",
    }));

    await handle.send("m-1", [
      { type: "image", mediaType: "image/png", data: "abc" },
    ]);

    assert.deepEqual(calls[0].params, {
      member_id: "m-1",
      content: [
        {
          type: "image",
          media_type: "image/png",
          source: "inline",
          data: "abc",
        },
      ],
    });
  });

  it("uses multipart RPC for attachments", async () => {
    const { rt, handle } = createMockRuntime();
    rt.setRustHttpBase("http://127.0.0.1:8765");
    const originalFetch = globalThis.fetch;
    try {
      globalThis.fetch = (async (
        url: string | URL | Request,
        init?: RequestInit,
      ) => {
        assert.equal(
          String(url),
          "http://127.0.0.1:8765/console/rpc/multipart",
        );
        const form = init?.body as FormData;
        const payload = JSON.parse(String(form.get("payload"))) as Record<
          string,
          any
        >;
        assert.equal(payload.method, "meta/send_message");
        assert.deepEqual(payload.params, {
          member_id: "m-1",
          content: [
            { type: "text", text: "See attached" },
            {
              type: "image_upload",
              upload_id: "upload-1",
              media_type: "image/png",
            },
          ],
        });
        const file = form.get("file:upload-1") as Blob;
        assert.equal(file.type, "image/png");
        return new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: payload.id,
            result: { accepted: true, member_id: "m-1", session_id: "sess-1" },
          }),
          { headers: { "content-type": "application/json" } },
        );
      }) as typeof fetch;

      const result = await handle.send("m-1", "See attached", {
        attachments: [new Blob(["png"], { type: "image/png" })],
      });
      assert.equal(result.accepted, true);
      assert.equal(result.sessionId, "sess-1");
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("appends attachments after structured content and forwards handling mode", async () => {
    const { rt, handle } = createMockRuntime();
    rt.setRustHttpBase("http://127.0.0.1:8765");
    const originalFetch = globalThis.fetch;
    try {
      globalThis.fetch = (async (
        _url: string | URL | Request,
        init?: RequestInit,
      ) => {
        const form = init?.body as FormData;
        const payload = JSON.parse(String(form.get("payload"))) as Record<
          string,
          any
        >;
        assert.equal(payload.params.handling_mode, "steer");
        assert.deepEqual(payload.params.content, [
          { type: "text", text: "first" },
          {
            type: "image_upload",
            upload_id: "upload-1",
            media_type: "image/jpeg",
            alt: "photo",
          },
        ]);
        return new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: payload.id,
            result: { accepted: true, member_id: "m-1", session_id: "sess-2" },
          }),
          { headers: { "content-type": "application/json" } },
        );
      }) as typeof fetch;

      const result = await handle.send(
        "m-1",
        [{ type: "text", text: "first" }],
        {
          handlingMode: "steer",
          attachments: [
            {
              blob: new Blob(["jpg"], { type: "image/jpeg" }),
              alt: "photo",
              filename: "photo.jpg",
            },
          ],
        },
      );
      assert.equal(result.sessionId, "sess-2");
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("requires rustHttpBaseUrl before multipart send", async () => {
    const { handle } = createMockRuntime();
    await assert.rejects(
      () =>
        handle.send("m-1", "x", {
          attachments: [new Blob(["x"], { type: "image/png" })],
        }),
      NotConnectedError,
    );
  });
});

describe("MobHandle.sendMessage()", () => {
  it("is an alias for send()", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      accepted: true,
      member_id: "m-2",
      session_id: "sess-2",
    }));

    const result = await handle.sendMessage("m-2", "Hi");
    assert.equal(calls[0].method, "meta/send_message");
    assert.deepEqual(calls[0].params, { member_id: "m-2", message: "Hi" });
    assert.equal(result.accepted, true);
    assert.equal(result.memberId, "m-2");
  });
});

describe("MobHandle.uploadBlob()", () => {
  it("uploads one blob through multipart RPC", async () => {
    const { rt, handle } = createMockRuntime();
    rt.setRustHttpBase("http://127.0.0.1:8765/");
    const originalFetch = globalThis.fetch;
    try {
      globalThis.fetch = (async (
        _url: string | URL | Request,
        init?: RequestInit,
      ) => {
        const form = init?.body as FormData;
        const payload = JSON.parse(String(form.get("payload"))) as Record<
          string,
          any
        >;
        assert.equal(payload.method, "meta/blob/upload");
        assert.deepEqual(payload.params, {
          upload: {
            type: "image_upload",
            upload_id: "upload-1",
            media_type: "image/webp",
          },
        });
        return new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: payload.id,
            result: {
              blob_id: "sha256:abc",
              media_type: "image/webp",
              size: 3,
            },
          }),
          { headers: { "content-type": "application/json" } },
        );
      }) as typeof fetch;

      const result = await handle.uploadBlob(
        new Blob(["web"], { type: "image/webp" }),
      );
      assert.equal(result.blobId, "sha256:abc");
      assert.equal(result.mediaType, "image/webp");
      assert.equal(result.size, 3);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("exposes upload_blob alias", async () => {
    const { rt, handle } = createMockRuntime();
    rt.setRustHttpBase("http://127.0.0.1:8765");
    const originalFetch = globalThis.fetch;
    try {
      globalThis.fetch = (async (_url: string | URL | Request) =>
        new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: "upload",
            result: { blob_id: "sha256:def", media_type: "image/png", size: 1 },
          }),
          { headers: { "content-type": "application/json" } },
        )) as typeof fetch;

      const result = await handle.upload_blob(
        new Blob(["x"], { type: "image/png" }),
      );
      assert.equal(result.blobId, "sha256:def");
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("maps multipart JSON-RPC errors to RpcError", async () => {
    const { rt, handle } = createMockRuntime();
    rt.setRustHttpBase("http://127.0.0.1:8765");
    const originalFetch = globalThis.fetch;
    try {
      globalThis.fetch = (async (_url: string | URL | Request) =>
        new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: "upload",
            error: {
              code: -32602,
              message: "bad upload",
              data: { reason: "test" },
            },
          }),
          { headers: { "content-type": "application/json" } },
        )) as typeof fetch;

      await assert.rejects(
        () => handle.uploadBlob(new Blob(["x"], { type: "image/png" })),
        (err: unknown) =>
          err instanceof RpcError &&
          err.code === -32602 &&
          err.method === "meta/blob/upload",
      );
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("maps multipart non-JSON HTTP failures to TransportError", async () => {
    const { rt, handle } = createMockRuntime();
    rt.setRustHttpBase("http://127.0.0.1:8765");
    const originalFetch = globalThis.fetch;
    try {
      globalThis.fetch = (async () =>
        new Response("payload too large", {
          status: 413,
          statusText: "Payload Too Large",
          headers: { "content-type": "text/plain" },
        })) as typeof fetch;

      await assert.rejects(
        () => handle.uploadBlob(new Blob(["x"], { type: "image/png" })),
        (err: unknown) =>
          err instanceof TransportError &&
          err.message.includes("status=413") &&
          err.message.includes("payload too large"),
      );
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("requires rustHttpBaseUrl before upload", async () => {
    const { handle } = createMockRuntime();
    await assert.rejects(
      () => handle.uploadBlob(new Blob(["x"], { type: "image/png" })),
      NotConnectedError,
    );
  });
});

describe("MobHandle.ensureMember()", () => {
  it("sends meta/ensure_member with all options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      agent_identity: "m-1",
      role: "assistant",
      state: "active",
      wired_to: ["m-2"],
      labels: { role: "helper" },
    }));

    const result = await handle.ensureMember("m-1", "assistant", {
      labels: { role: "helper" },
      context: { foo: "bar" },
      resumeSessionId: "sess-old",
      additionalInstructions: ["Be nice"],
      runtimeMode: "turn_driven",
      backend: "external",
      binding: {
        kind: "external",
        address: "tcp://127.0.0.1:4799",
        identity: {
          kind: "ed25519_public_key",
          public_key: "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=",
        },
      },
    });

    assert.equal(calls[0].method, "meta/ensure_member");
    assert.equal(calls[0].params!.role, "assistant");
    assert.equal(calls[0].params!.agent_identity, "m-1");
    assert.deepEqual(calls[0].params!.labels, { role: "helper" });
    assert.deepEqual(calls[0].params!.context, { foo: "bar" });
    assert.equal(calls[0].params!.resume_session_id, "sess-old");
    assert.deepEqual(calls[0].params!.additional_instructions, ["Be nice"]);
    assert.equal(calls[0].params!.runtime_mode, "turn_driven");
    assert.equal(calls[0].params!.backend, "external");
    assert.deepEqual(calls[0].params!.binding, {
      kind: "external",
      address: "tcp://127.0.0.1:4799",
      identity: {
        kind: "ed25519_public_key",
        public_key: "ed25519:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=",
      },
    });
    assert.equal(result.agentIdentity, "m-1");
    assert.equal(result.role, "assistant");
    assert.equal(result.state, "active");
    assert.deepEqual(result.wiredTo, ["m-2"]);
    assert.deepEqual(result.labels, { role: "helper" });
  });

  it("sends without optional options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      agent_identity: "m-1",
      role: "assistant",
      state: "active",
      wired_to: [],
      labels: {},
    }));

    await handle.ensureMember("m-1", "assistant");
    assert.equal(calls[0].params!.role, "assistant");
    assert.equal(calls[0].params!.agent_identity, "m-1");
    assert.equal(calls[0].params!.labels, undefined);
    assert.equal(calls[0].params!.context, undefined);
  });
});

describe("MobHandle.findMembers()", () => {
  it("sends meta/find_members and returns array", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => [
      {
        agent_identity: "m-1",
        role: "a",
        state: "active",
        wired_to: [],
        labels: {},
      },
      {
        agent_identity: "m-2",
        role: "b",
        state: "active",
        wired_to: [],
        labels: {},
      },
    ]);

    const result = await handle.findMembers("role", "helper");
    assert.equal(calls[0].method, "meta/find_members");
    assert.deepEqual(calls[0].params, {
      label_key: "role",
      label_value: "helper",
    });
    assert.equal(result.length, 2);
    assert.equal(result[0].agentIdentity, "m-1");
    assert.equal(result[1].agentIdentity, "m-2");
  });

  it("returns empty array when response is not an array", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => null);

    const result = await handle.findMembers("role", "x");
    assert.deepEqual(result, []);
  });
});

describe("MobHandle.listMembers()", () => {
  it("sends meta/list_members and returns array", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => [
      {
        agent_identity: "m-1",
        role: "a",
        state: "active",
        wired_to: [],
        labels: {},
      },
    ]);

    const result = await handle.listMembers();
    assert.equal(calls[0].method, "meta/list_members");
    assert.equal(result.length, 1);
    assert.equal(result[0].agentIdentity, "m-1");
  });

  it("returns empty array when response is not an array", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => "unexpected");

    const result = await handle.listMembers();
    assert.deepEqual(result, []);
  });
});

describe("MobHandle.getMember()", () => {
  it("sends meta/get_member and parses snapshot", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      agent_identity: "m-1",
      role: "assistant",
      state: "active",
      wired_to: ["m-2"],
      labels: { team: "alpha" },
    }));

    const result = await handle.getMember("m-1");
    assert.equal(calls[0].method, "meta/get_member");
    assert.deepEqual(calls[0].params, { member_id: "m-1" });
    assert.equal(result.agentIdentity, "m-1");
    assert.equal(result.role, "assistant");
    assert.deepEqual(result.labels, { team: "alpha" });
  });
});

describe("MobHandle.retireMember()", () => {
  it("sends meta/retire_member", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({}));

    await handle.retireMember("m-1");
    assert.equal(calls[0].method, "meta/retire_member");
    assert.deepEqual(calls[0].params, { member_id: "m-1" });
  });
});

describe("MobHandle.respawnMember()", () => {
  it("sends meta/respawn_member", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({}));

    await handle.respawnMember("m-1");
    assert.equal(calls[0].method, "meta/respawn_member");
    assert.deepEqual(calls[0].params, { member_id: "m-1" });
  });
});

describe("MobHandle.reloadMember()", () => {
  it("sends meta/reload_member and parses the typed result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      reloaded: true,
      disposition: "discarded",
      session_id: "sess-1",
      generation: 4,
      identity: "review:singleton",
      identity_first: true,
    }));

    const result = await handle.reloadMember("review:singleton");
    assert.equal(calls.length, 1, "never a second (respawn) call");
    assert.equal(calls[0].method, "meta/reload_member");
    assert.deepEqual(calls[0].params, { member_id: "review:singleton" });
    assert.deepEqual(result, {
      reloaded: true,
      disposition: "discarded",
      sessionId: "sess-1",
      generation: 4,
      identity: "review:singleton",
    });
  });

  it("degrades gracefully on a minimal not_current result", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({ reloaded: false, disposition: "not_current" }));
    const result = await handle.reloadMember("m-1");
    assert.equal(result.reloaded, false);
    assert.equal(result.disposition, "not_current");
    assert.equal(result.sessionId, null);
    assert.equal(result.generation, null);
  });
});

describe("MobHandle.memberHealth()", () => {
  for (const stage of ["actor_command_admission", "actor_command_reply"]) {
    it(`preserves ${stage} observations without inventing a fate`, async () => {
      const { handle, calls, setResponse } = createMockRuntime();
      const data = {
        kind: "mob_actor_command_timed_out",
        command_kind: "SubmitWork",
        stage,
        deadline_reached: true,
      };
      setResponse(() => ({
        identity: "x",
        state: "active",
        last_delivery_error: { class: "admission_timeout", detail: "unobserved", data, at_unix_ms: 1 },
      }));
      const health = await handle.memberHealth("x");
      assert.deepEqual(health.lastDeliveryError?.data, data);
      assert.equal("executed" in data, false);
      assert.equal("retryable" in data, false);
      calls.length = 0;
      setResponse(() => {
        throw new RpcError(-32603, "observation deadline", "request-1", "meta/send_message", data);
      });
      await assert.rejects(handle.send("x", "turn"), (error: unknown) => {
        assert.ok(error instanceof RpcError);
        assert.deepEqual(error.data, data);
        return true;
      });
      assert.deepEqual(calls.map(call => call.method), ["meta/send_message"]);
    });
  }

  it("sends meta/member_health and parses the report", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      identity: "review:singleton",
      member_id: "rt:review:singleton:4",
      state: "active",
      bootstrap_state: "active",
      materialization_in_flight: false,
      session_id: "sess-1",
      generation: 4,
      last_delivery_error: {
        class: "reload_required",
        detail: "Runtime recovery is repair-blocked",
        at_unix_ms: 1700000000000,
      },
      actor_loop: { state: "stalled", stall_id: 7, stalled_for_secs: 42 },
      open_stall_id: 7,
    }));

    const health = await handle.memberHealth("review:singleton");
    assert.equal(calls[0].method, "meta/member_health");
    assert.deepEqual(calls[0].params, { member_id: "review:singleton" });
    assert.equal(health.identity, "review:singleton");
    assert.equal(health.memberId, "rt:review:singleton:4");
    assert.equal(health.state, "active");
    assert.equal(health.bootstrapState, "active");
    assert.equal(health.materializationInFlight, false);
    assert.equal(health.sessionId, "sess-1");
    assert.equal(health.generation, 4);
    assert.equal(health.lastDeliveryError?.class, "reload_required");
    assert.equal(health.actorLoop.state, "stalled");
    assert.equal(health.openStallId, 7);
    assert.equal(health.lastReload, null);
    // Absent until the gateway can read meerkat's durability state.
    assert.equal(health.durability, null);
  });

  it("carries durability when present and degrades on a missing actor_loop", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({
      identity: "x",
      state: "dormant",
      durability: { reload_required: { operation: "completed_boundary_commit", reason: "HTTP 0" } },
    }));
    const health = await handle.memberHealth("x");
    assert.deepEqual(health.durability, {
      reload_required: { operation: "completed_boundary_commit", reason: "HTTP 0" },
    });
    assert.deepEqual(health.actorLoop, { state: "unobserved" });
    assert.equal(health.openStallId, null);
    assert.equal(health.lastDeliveryError, null);
  });
});

describe("MobHandle.resolveRouting()", () => {
  it("sends meta/routing/resolve with recipient", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      recipient: "user@example.com",
      route: { sink: "email", target_module: "mailer" },
    }));

    const result = await handle.resolveRouting("user@example.com", {
      hint: "email",
    });
    assert.equal(calls[0].method, "meta/routing/resolve");
    assert.equal(calls[0].params!.recipient, "user@example.com");
    assert.equal(calls[0].params!.hint, "email");
    assert.equal(result.recipient, "user@example.com");
    assert.deepEqual(result.route, { sink: "email", target_module: "mailer" });
  });

  it("works without options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ recipient: "r", route: {} }));

    await handle.resolveRouting("r");
    assert.deepEqual(calls[0].params, { recipient: "r" });
  });
});

describe("MobHandle.listRoutes()", () => {
  it("sends meta/routing/routes/list and parses routes", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      routes: [
        {
          route_key: "rk-1",
          recipient: "user@example.org",
          channel: "email",
          sink: "smtp",
          target_module: "mailer",
        },
      ],
    }));

    const result = await handle.listRoutes();
    assert.equal(calls[0].method, "meta/routing/routes/list");
    assert.equal(result.length, 1);
    assert.equal(result[0].routeKey, "rk-1");
    assert.equal(result[0].recipient, "user@example.org");
    assert.equal(result[0].channel, "email");
    assert.equal(result[0].sink, "smtp");
    assert.equal(result[0].targetModule, "mailer");
  });
});

describe("MobHandle.addRoute()", () => {
  it("sends meta/routing/routes/add with all params", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      route: {
        route_key: "rk-new",
        recipient: "alice",
        channel: "slack",
        sink: "webhook",
        target_module: "notifier",
      },
    }));

    const result = await handle.addRoute(
      "rk-new",
      "alice",
      "webhook",
      "notifier",
      "slack",
    );
    assert.equal(calls[0].method, "meta/routing/routes/add");
    assert.equal(calls[0].params!.route_key, "rk-new");
    assert.equal(calls[0].params!.recipient, "alice");
    assert.equal(calls[0].params!.sink, "webhook");
    assert.equal(calls[0].params!.target_module, "notifier");
    assert.equal(calls[0].params!.channel, "slack");
    assert.equal(result.routeKey, "rk-new");
    assert.equal(result.channel, "slack");
  });

  it("omits channel when not provided", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      route: {
        route_key: "rk",
        recipient: "r",
        channel: null,
        sink: "s",
        target_module: "tm",
      },
    }));

    await handle.addRoute("rk", "r", "s", "tm");
    assert.equal(calls[0].params!.channel, undefined);
  });
});

describe("MobHandle.deleteRoute()", () => {
  it("sends meta/routing/routes/delete", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      deleted: {
        route_key: "rk-del",
        recipient: "bob",
        channel: null,
        sink: "email",
        target_module: "mailer",
      },
    }));

    const result = await handle.deleteRoute("rk-del");
    assert.equal(calls[0].method, "meta/routing/routes/delete");
    assert.deepEqual(calls[0].params, { route_key: "rk-del" });
    assert.equal(result.routeKey, "rk-del");
    assert.equal(result.channel, null);
  });
});

describe("MobHandle.sendDelivery()", () => {
  it("sends meta/delivery/send with options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      status: "sent",
      receipt_contract: "adapter_receipt_v1",
      attempts: [{ attempt: 1, status: "sent", backoff_ms: 0 }],
      delivery_id: "dlv-1",
    }));

    const result = await handle.sendDelivery({
      recipient: "alice",
      payload: "hi",
    });
    assert.equal(calls[0].method, "meta/delivery/send");
    assert.deepEqual(calls[0].params, { recipient: "alice", payload: "hi" });
    assert.equal(result.status, "sent");
    assert.equal(result.deliveryId, "dlv-1");
  });
});

describe("MobHandle.deliveryHistory()", () => {
  it("sends meta/delivery/history with defaults", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      deliveries: [{ id: "dlv-1" }],
    }));

    const result = await handle.deliveryHistory();
    assert.equal(calls[0].method, "meta/delivery/history");
    assert.deepEqual(calls[0].params, { limit: 20 });
    assert.equal(result.deliveries.length, 1);
  });

  it("sends with recipient, sink, and custom limit", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ deliveries: [] }));

    await handle.deliveryHistory("alice", "email", 5);
    assert.equal(calls[0].params!.recipient, "alice");
    assert.equal(calls[0].params!.sink, "email");
    assert.equal(calls[0].params!.limit, 5);
  });
});

describe("MobHandle.memoryQuery()", () => {
  it("sends meta/memory/query", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      assertions: [{
        assertion_id: "a-1",
        entity: "foo",
        topic: "bar",
        store: "knowledge_graph",
        fact: "Fact",
        indexed_at_ms: 10,
      }],
      conflicts: [],
    }));

    const result = await handle.memoryQuery({ entity: "foo", topic: "bar", store: "main" });
    assert.equal(calls[0].method, "meta/memory/query");
    assert.equal(calls[0].params!.entity, "foo");
    assert.equal(calls[0].params!.topic, "bar");
    assert.equal(calls[0].params!.store, "main");
    assert.equal(result.assertions.length, 1);
    assert.equal(result.results.length, 1);
  });

  it("keeps legacy free-form query callers wire-compatible", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      results: [{ entity: "foo", topic: "bar" }],
    }));

    const result = await handle.memoryQuery("search term", { store: "main" });
    assert.equal(calls[0].method, "meta/memory/query");
    assert.equal(calls[0].params!.query, "search term");
    assert.equal(calls[0].params!.store, "main");
    assert.equal(result.results.length, 1);
  });
});

describe("MobHandle.memoryStores()", () => {
  it("sends meta/memory/stores and parses stores", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      stores: [
        { store: "main", record_count: 42 },
        { store: "archive", record_count: 100 },
      ],
    }));

    const result = await handle.memoryStores();
    assert.equal(calls[0].method, "meta/memory/stores");
    assert.equal(result.length, 2);
    assert.equal(result[0].store, "main");
    assert.equal(result[0].recordCount, 42);
    assert.equal(result[1].store, "archive");
    assert.equal(result[1].recordCount, 100);
  });
});

describe("MobHandle.memoryIndex()", () => {
  it("sends meta/memory/index", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      entity: "user-1",
      topic: "preferences",
      store: "main",
      assertion_id: "assert-1",
    }));

    const result = await handle.memoryIndex("user-1", "preferences", "main", {
      extra: true,
    });
    assert.equal(calls[0].method, "meta/memory/index");
    assert.equal(calls[0].params!.entity, "user-1");
    assert.equal(calls[0].params!.topic, "preferences");
    assert.equal(calls[0].params!.store, "main");
    assert.equal(calls[0].params!.extra, true);
    assert.equal(result.entity, "user-1");
    assert.equal(result.topic, "preferences");
    assert.equal(result.store, "main");
    assert.equal(result.assertionId, "assert-1");
  });
});

describe("MobHandle.rememberAgentMemory()", () => {
  it("sends meta/agent_memory/remember and parses the record", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      memory_id: "mem-1",
      title: "School pickup",
      body: "Pickup is before calendar planning.",
      tags: ["calendar", "team"],
      created_at_ms: 10,
      updated_at_ms: 20,
    }));

    const result = await handle.rememberAgentMemory("identity:luka", {
      realm: "example",
      title: "School pickup",
      body: "Pickup is before calendar planning.",
      tags: ["team", "calendar"],
    });

    assert.equal(calls[0].method, "meta/agent_memory/remember");
    assert.deepEqual(calls[0].params, {
      identity: "identity:luka",
      realm: "example",
      title: "School pickup",
      body: "Pickup is before calendar planning.",
      tags: ["team", "calendar"],
    });
    assert.equal(result.memoryId, "mem-1");
    assert.equal(result.title, "School pickup");
    assert.equal(result.body, "Pickup is before calendar planning.");
    assert.deepEqual(result.tags, ["calendar", "team"]);
    assert.equal(result.createdAtMs, 10);
    assert.equal(result.updatedAtMs, 20);
  });
});

describe("MobHandle.recallAgentMemory()", () => {
  it("sends meta/agent_memory/recall and parses records", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      records: [{
        memory_id: "mem-1",
        title: "School pickup",
        body: "Pickup is before calendar planning.",
        tags: ["calendar", "team"],
        created_at_ms: 10,
        updated_at_ms: 20,
      }],
    }));

    const result = await handle.recallAgentMemory("identity:luka", {
      realm: "example",
      selection: "contextual",
      queryText: "Where is pickup?",
      queryTerms: ["pickup"],
      maxEntries: 4,
    });

    assert.equal(calls[0].method, "meta/agent_memory/recall");
    assert.deepEqual(calls[0].params, {
      identity: "identity:luka",
      realm: "example",
      selection: "contextual",
      query_text: "Where is pickup?",
      query_terms: ["pickup"],
      max_entries: 4,
    });
    assert.equal(result.length, 1);
    assert.equal(result[0]!.memoryId, "mem-1");
    assert.equal(result[0]!.title, "School pickup");
  });
});

describe("MobHandle.forgetAgentMemory()", () => {
  it("sends meta/agent_memory/forget and parses the result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      memory_id: "mem-1",
      deleted: true,
    }));

    const result = await handle.forgetAgentMemory("identity:luka", "mem-1", {
      realm: "example",
    });

    assert.equal(calls[0].method, "meta/agent_memory/forget");
    assert.deepEqual(calls[0].params, {
      identity: "identity:luka",
      memory_id: "mem-1",
      realm: "example",
    });
    assert.equal(result.memoryId, "mem-1");
    assert.equal(result.deleted, true);
  });
});

describe("MobHandle.forgetAgentMemoryInScope()", () => {
  it("sends meta/agent_memory/forget_in_scope with the scope it names", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      memory_id: "mem-7",
      deleted: true,
    }));

    const result = await handle.forgetAgentMemoryInScope(
      { kind: "mob", key: "mob:main" },
      "mem-7",
      { realm: "example" },
    );
    await handle.forgetAgentMemoryInScope({ kind: "realm" }, "mem-7");

    assert.equal(calls[0].method, "meta/agent_memory/forget_in_scope");
    assert.deepEqual(calls[0].params, {
      scope: { kind: "mob", key: "mob:main" },
      memory_id: "mem-7",
      realm: "example",
    });
    assert.deepEqual(calls[1].params, {
      scope: { kind: "realm" },
      memory_id: "mem-7",
    });
    assert.equal(result.deleted, true);
  });

  it("does not admit an identity's scope, which the gateway refuses", () => {
    const { handle } = createMockRuntime();
    const refused = (): Promise<unknown> =>
      // @ts-expect-error an identity's record is retired with forgetAgentMemory
      handle.forgetAgentMemoryInScope({ kind: "identity", key: "identity:a" }, "mem-7");
    assert.equal(typeof refused, "function");
  });
});

describe("MobHandle.purgeAgentMemory()", () => {
  it("sends meta/agent_memory/purge and parses the blanked ids", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      memory_id: "mem-9",
      purged: true,
      purged_ids: ["mem-9", "mem-8"],
    }));

    const result = await handle.purgeAgentMemory(
      { kind: "identity", key: "identity:luka" },
      "mem-9",
      { realm: "example" },
    );
    await handle.purgeAgentMemory({ kind: "mob", key: "mob:main" }, "mem-9");

    assert.equal(calls[0].method, "meta/agent_memory/purge");
    assert.deepEqual(calls[0].params, {
      identity: "identity:luka",
      memory_id: "mem-9",
      realm: "example",
    });
    assert.deepEqual(calls[1].params, {
      memory_id: "mem-9",
      scope: { kind: "mob", key: "mob:main" },
    });
    assert.equal(result.purged, true);
    assert.deepEqual(result.purgedIds, ["mem-9", "mem-8"]);
  });
});

describe("MobHandle.listAgentMemoryVerdicts()", () => {
  const record = {
    record_id: "mem-1",
    memory_id: "mem-2",
    kind: "fact",
    title: "Watering day",
    description: "",
    body: "The beds are watered on Fridays.",
    tags: ["beds"],
    trust: "agent_observed",
    created_at_ms: 10,
    updated_at_ms: 20,
    usage: {
      injected_count: 3,
      turn_injections: 2,
      last_injected_at_ms: 15,
      explicit_recall_count: 1,
      last_recalled_at_ms: null,
      judged_useful_count: 0,
      last_useful_at_ms: null,
    },
    verdicts: [
      {
        run_id: "dream-1",
        verdict: "dead_weight",
        rationale: "no reply depended on it",
        created_at_ms: 30,
      },
    ],
  };

  it("sends meta/agent_memory/verdicts and parses a page whole", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ records: [record], next_cursor: "30:mem-2" }));

    const page = await handle.listAgentMemoryVerdicts("identity:desk", {
      realm: "example",
      cursor: "7:mem-0",
      limit: 8,
    });
    await handle.listAgentMemoryVerdicts("identity:desk");

    assert.equal(calls[0].method, "meta/agent_memory/verdicts");
    assert.deepEqual(calls[0].params, {
      identity: "identity:desk",
      realm: "example",
      cursor: "7:mem-0",
      limit: 8,
    });
    assert.deepEqual(calls[1].params, { identity: "identity:desk" });
    assert.equal(page.nextCursor, "30:mem-2");
    assert.equal(page.records.length, 1);
    const under = page.records[0];
    assert.equal(under.recordId, "mem-1");
    assert.equal(under.memoryId, "mem-2");
    assert.equal(under.body, "The beds are watered on Fridays.");
    assert.deepEqual(under.tags, ["beds"]);
    assert.equal(under.createdAtMs, 10);
    assert.equal(under.updatedAtMs, 20);
    assert.deepEqual(under.usage, {
      injectedCount: 3,
      turnInjections: 2,
      explicitRecallCount: 1,
      judgedUsefulCount: 0,
      lastInjectedAtMs: 15,
      lastRecalledAtMs: null,
      lastUsefulAtMs: null,
    });
    assert.deepEqual(under.verdicts, [
      {
        runId: "dream-1",
        verdict: "dead_weight",
        rationale: "no reply depended on it",
        createdAtMs: 30,
      },
    ]);
  });

  it("preserves turn counts when a revision has no readable lifetime counters", async () => {
    const { handle, setResponse } = createMockRuntime();
    for (const status of ["unmeasured", "unreadable"]) {
      const usage = { status, turn_injections: 2 };
      setResponse(() => ({ records: [{ ...record, usage }], next_cursor: null }));
      const page = await handle.listAgentMemoryVerdicts("identity:desk");
      assert.deepEqual(page.records[0].usage, {
        status,
        turnInjections: 2,
        injectedCount: null,
        explicitRecallCount: null,
        judgedUsefulCount: null,
        lastInjectedAtMs: null,
        lastRecalledAtMs: null,
        lastUsefulAtMs: null,
      });
    }
    for (const usage of [
      { status: "later", turn_injections: 2 },
      { status: "unmeasured", turn_injections: 2, injected_count: 0 },
      { status: "unreadable" },
      { turn_injections: 2 },
    ]) {
      setResponse(() => ({ records: [{ ...record, usage }], next_cursor: null }));
      await assert.rejects(handle.listAgentMemoryVerdicts("identity:desk"), /agent_memory_record_usage/);
    }
  });

  it("reads a last page without a cursor and refuses a page that is none", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({ records: [], next_cursor: null }));
    const last = await handle.listAgentMemoryVerdicts("identity:desk");
    assert.deepEqual(last.records, []);
    assert.equal(last.nextCursor, null);

    setResponse(() => ({ records: [{ record_id: "mem-1" }] }));
    await assert.rejects(handle.listAgentMemoryVerdicts("identity:desk"));
  });
});

describe("MobHandle.keepAgentMemory()", () => {
  it("sends meta/agent_memory/keep and parses the result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ record_id: "mem-1", memory_id: "mem-2", kept: true, settled: 2 }));

    const kept = await handle.keepAgentMemory("identity:desk", "mem-1", {
      reason: "still how the beds are watered",
      resolver: "member",
      realm: "example",
    });
    await handle.keepAgentMemory("identity:desk", "mem-1", { reason: "still true" });

    assert.equal(calls[0].method, "meta/agent_memory/keep");
    assert.deepEqual(calls[0].params, {
      identity: "identity:desk",
      record_id: "mem-1",
      reason: "still how the beds are watered",
      resolver: "member",
      realm: "example",
    });
    assert.deepEqual(calls[1].params, {
      identity: "identity:desk",
      record_id: "mem-1",
      reason: "still true",
    });
    assert.deepEqual(kept, { recordId: "mem-1", kept: true, settled: 2, memoryId: "mem-2" });

    setResponse(() => ({ record_id: "mem-9", kept: false, settled: 0 }));
    const missing = await handle.keepAgentMemory("identity:desk", "mem-9", { reason: "mine" });
    assert.deepEqual(missing, { recordId: "mem-9", kept: false, settled: 0 });
  });

  it("reads why a keep was not applied", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({
      record_id: "mem-1",
      memory_id: "mem-2",
      kept: false,
      settled: 0,
      not_applied: { kind: "writes_held", reason: "session tainted by an untrusted page" },
    }));
    const held = await handle.keepAgentMemory("identity:desk", "mem-1", {
      reason: "still true",
      resolver: "member",
    });
    assert.deepEqual(held, {
      recordId: "mem-1",
      kept: false,
      settled: 0,
      memoryId: "mem-2",
      notApplied: { kind: "writes_held", reason: "session tainted by an untrusted page" },
    });

    // A kind this SDK does not know is kept as it came: the keep was not
    // applied, whatever the kind.
    setResponse(() => ({
      record_id: "mem-1",
      memory_id: "mem-2",
      kept: false,
      settled: 0,
      not_applied: { kind: "a_kind_of_a_later_release", reason: "" },
    }));
    const later = await handle.keepAgentMemory("identity:desk", "mem-1", { reason: "still true" });
    assert.equal(later.kept, false);
    assert.deepEqual(later.notApplied, { kind: "a_kind_of_a_later_release", reason: "" });

    const refused: unknown[] = [
      // Applied and not applied at once.
      {
        record_id: "mem-1",
        memory_id: "mem-2",
        kept: true,
        settled: 1,
        not_applied: { kind: "writes_held", reason: "held" },
      },
      { record_id: "mem-1", kept: false, settled: 0, not_applied: "held" },
      { record_id: "mem-1", kept: false, settled: 0, not_applied: [] },
      { record_id: "mem-1", kept: false, settled: 0, not_applied: {} },
      { record_id: "mem-1", kept: false, settled: 0, not_applied: { kind: "writes_held" } },
    ];
    for (const answer of refused) {
      setResponse(() => answer);
      await assert.rejects(
        handle.keepAgentMemory("identity:desk", "mem-1", { reason: "still true" }),
      );
    }
  });
});

describe("MobHandle.updateAgentMemory()", () => {
  it("sends meta/agent_memory/update and parses the result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      memory_id: "mem-2",
      supersedes: "mem-1",
    }));

    const result = await handle.updateAgentMemory("identity:luka", "mem-1", {
      realm: "example",
      title: "School pickup",
      body: "Pickup moved to 15:30.",
      tags: ["team"],
    });

    assert.equal(calls[0].method, "meta/agent_memory/update");
    assert.deepEqual(calls[0].params, {
      identity: "identity:luka",
      memory_id: "mem-1",
      title: "School pickup",
      body: "Pickup moved to 15:30.",
      realm: "example",
      tags: ["team"],
    });
    assert.equal(result.memoryId, "mem-2");
    assert.equal(result.supersedes, "mem-1");
    assert.equal(result.recordId, undefined);
  });

  it("names a record by recordId and reads the record id an answer carries", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      memory_id: "mem-3",
      supersedes: "mem-2",
      record_id: "mem-1",
    }));

    const result = await handle.updateAgentMemory("identity:desk", null, {
      recordId: "mem-1",
      title: "School pickup",
      body: "Pickup moved to 15:30.",
    });

    assert.deepEqual(calls[0].params, {
      identity: "identity:desk",
      record_id: "mem-1",
      title: "School pickup",
      body: "Pickup moved to 15:30.",
    });
    assert.equal(result.memoryId, "mem-3");
    assert.equal(result.supersedes, "mem-2");
    assert.equal(result.recordId, "mem-1");

    setResponse(() => ({ memory_id: "mem-3", deleted: true, record_id: "mem-1" }));
    const forgotten = await handle.forgetAgentMemory("identity:desk", null, {
      recordId: "mem-1",
    });
    assert.deepEqual(calls[1].params, { identity: "identity:desk", record_id: "mem-1" });
    assert.equal(forgotten.deleted, true);
    assert.equal(forgotten.recordId, "mem-1");
    assert.equal(forgotten.memoryId, "mem-3");

    setResponse(() => ({ memory_id: "mem-3", purged: true, purged_ids: ["mem-3", "mem-2", "mem-1"] }));
    const purged = await handle.purgeAgentMemory({ kind: "identity", key: "identity:desk" }, forgotten.memoryId);
    assert.equal(calls[2].method, "meta/agent_memory/purge");
    assert.deepEqual(calls[2].params, { identity: "identity:desk", memory_id: "mem-3" });
    assert.equal(purged.purged, true);

    // A call that names neither id is refused before anything is sent.
    await assert.rejects(handle.forgetAgentMemory("identity:desk", null));
    await assert.rejects(
      handle.updateAgentMemory("identity:desk", null, { title: "T", body: "B" }),
    );
    assert.equal(calls.length, 3);
  });
});

describe("a review-by time on the agent memory calls", () => {
  // A review-by time in milliseconds since the Unix epoch, and a later one.
  const reviewByMs = 1_935_878_399_999;
  const laterReviewByMs = 1_956_528_000_000;
  const record = {
    memory_id: "mem-1",
    title: "Harbour rota",
    body: "The harbour rota changes in May.",
    tags: [],
    created_at_ms: 1,
    updated_at_ms: 1,
    record_id: "mem-1",
  };

  it("leaves only when the call names it, and is read where answered", async () => {
    const { handle, calls, setResponse } = createMockRuntime();

    setResponse(() => ({ ...record, review_by_ms: reviewByMs }));
    const remembered = await handle.rememberAgentMemory("identity:desk", {
      title: "Harbour rota",
      body: "The harbour rota changes in May.",
      reviewByMs,
    });
    assert.deepEqual(calls[0].params, {
      identity: "identity:desk",
      title: "Harbour rota",
      body: "The harbour rota changes in May.",
      review_by_ms: reviewByMs,
    });
    assert.equal(remembered.reviewByMs, reviewByMs);
    assert.equal(remembered.reviewByNotStored, undefined);

    setResponse(() => ({
      memory_id: "mem-2",
      supersedes: "mem-1",
      record_id: "mem-1",
      review_by_ms: laterReviewByMs,
    }));
    const moved = await handle.updateAgentMemory("identity:desk", null, {
      recordId: "mem-1",
      title: "Harbour rota",
      body: "The harbour rota changes in June.",
      reviewByMs: laterReviewByMs,
    });
    assert.deepEqual(calls[1].params, {
      identity: "identity:desk",
      record_id: "mem-1",
      title: "Harbour rota",
      body: "The harbour rota changes in June.",
      review_by_ms: laterReviewByMs,
    });
    assert.equal(moved.reviewByMs, laterReviewByMs);

    setResponse(() => ({
      records: [{ ...record, memory_id: "mem-2", review_by_ms: laterReviewByMs }],
    }));
    const recalled = await handle.recallAgentMemory("identity:desk", { recordId: "mem-1" });
    assert.equal(recalled[0]!.reviewByMs, laterReviewByMs);

    setResponse(() => ({
      records: [
        { id: "mem-9", kind: "fact", title: "Harbour office", age_days: 0 },
        {
          id: "mem-2",
          kind: "fact",
          title: "Harbour rota",
          age_days: 0,
          record_id: "mem-1",
          review_by_ms: laterReviewByMs,
        },
      ],
    }));
    const manifest = await handle.manifestAgentMemory("identity:desk", { tier: "full" });
    // A row of a record that holds no time carries no member of one.
    assert.equal("reviewByMs" in manifest[0]!, false);
    assert.equal(manifest[1]!.reviewByMs, laterReviewByMs);
  });

  it("is kept by an update that names none, cleared by null, and reported when not stored", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    const edit = { title: "T", body: "B" };

    // Kept: no member of a time leaves, and the answer carries none.
    setResponse(() => ({ memory_id: "mem-2", supersedes: "mem-1" }));
    const kept = await handle.updateAgentMemory("identity:desk", "mem-1", edit);
    assert.deepEqual(calls[0].params, {
      identity: "identity:desk",
      memory_id: "mem-1",
      title: "T",
      body: "B",
    });
    assert.equal("reviewByMs" in kept, false);
    assert.equal("reviewByNotStored" in kept, false);

    // Cleared: null leaves, and the answer's null is the record holding no time.
    setResponse(() => ({ memory_id: "mem-3", supersedes: "mem-2", review_by_ms: null }));
    const cleared = await handle.updateAgentMemory("identity:desk", "mem-2", {
      ...edit,
      reviewByMs: null,
    });
    assert.deepEqual(calls[1].params, {
      identity: "identity:desk",
      memory_id: "mem-2",
      title: "T",
      body: "B",
      review_by_ms: null,
    });
    assert.equal(cleared.reviewByMs, null);

    // Not stored: the update stands and the answer says why its time does
    // not, in words and as a token.
    setResponse(() => ({
      memory_id: "mem-4",
      supersedes: "mem-3",
      review_by_not_stored: "agent memory unsupported operation: no times",
      review_by_not_stored_kind: "not_supported",
    }));
    const notStored = await handle.updateAgentMemory("identity:desk", "mem-3", {
      ...edit,
      reviewByMs,
    });
    assert.equal(notStored.memoryId, "mem-4");
    assert.equal("reviewByMs" in notStored, false);
    assert.equal(
      notStored.reviewByNotStored,
      "agent memory unsupported operation: no times",
    );
    assert.equal(notStored.reviewByNotStoredKind, "not_supported");

    // A storage of a later version than the gateway knows: the same form,
    // on a remember as on an update. A token this SDK does not know is kept.
    setResponse(() => ({
      ...record,
      memory_id: "mem-5",
      review_by_not_stored: "the storage is of version 2, later than version 1",
      review_by_not_stored_kind: "storage_of_a_later_version",
    }));
    const later = await handle.rememberAgentMemory("identity:desk", {
      title: "T",
      body: "B",
      reviewByMs,
    });
    assert.equal("reviewByMs" in later, false);
    assert.equal(later.reviewByNotStoredKind, "storage_of_a_later_version");
    setResponse(() => ({
      memory_id: "mem-6",
      supersedes: "mem-5",
      review_by_not_stored: "a reason of a later gateway",
      review_by_not_stored_kind: "a_token_of_a_later_gateway",
    }));
    const unknown = await handle.updateAgentMemory("identity:desk", "mem-5", {
      ...edit,
      reviewByMs,
    });
    assert.equal(unknown.reviewByNotStoredKind, "a_token_of_a_later_gateway");
  });

  it("is not read from an answer whose review_by_ms is no time", async () => {
    const { handle, setResponse } = createMockRuntime();
    for (const noTime of ["2031-05-06", 1.5, -5, true]) {
      setResponse(() => ({ ...record, review_by_ms: noTime }));
      await assert.rejects(
        handle.rememberAgentMemory("identity:desk", { title: "T", body: "B" }),
        /review_by_ms/,
      );
      setResponse(() => ({ memory_id: "mem-2", supersedes: "mem-1", review_by_ms: noTime }));
      await assert.rejects(
        handle.updateAgentMemory("identity:desk", "mem-1", { title: "T", body: "B" }),
        /review_by_ms/,
      );
      setResponse(() => ({
        records: [{ id: "mem-1", kind: "fact", title: "T", age_days: 0, review_by_ms: noTime }],
      }));
      await assert.rejects(handle.manifestAgentMemory("identity:desk"), /review_by_ms/);
    }
    setResponse(() => ({ memory_id: "mem-2", supersedes: "mem-1", review_by_not_stored: 7 }));
    await assert.rejects(
      handle.updateAgentMemory("identity:desk", "mem-1", { title: "T", body: "B" }),
      /review_by_not_stored/,
    );
    setResponse(() => ({
      memory_id: "mem-2",
      supersedes: "mem-1",
      review_by_not_stored_kind: 7,
    }));
    await assert.rejects(
      handle.updateAgentMemory("identity:desk", "mem-1", { title: "T", body: "B" }),
      /review_by_not_stored_kind/,
    );
  });
});

describe("MobHandle.manifestAgentMemory()", () => {
  it("sends meta/agent_memory/manifest and parses record metas", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      records: [{
        id: "mem-2",
        kind: "fact",
        title: "School pickup",
        description: "When planning the family calendar",
        age_days: 3,
        rank: 1,
      }],
    }));

    const result = await handle.manifestAgentMemory("identity:luka", {
      realm: "example",
      tier: "working_set",
      k: 4,
    });

    assert.equal(calls[0].method, "meta/agent_memory/manifest");
    assert.deepEqual(calls[0].params, {
      identity: "identity:luka",
      realm: "example",
      tier: "working_set",
      k: 4,
    });
    assert.equal(result.length, 1);
    assert.equal(result[0]!.id, "mem-2");
    assert.equal(result[0]!.kind, "fact");
    assert.equal(result[0]!.ageDays, 3);
    assert.equal(result[0]!.rank, 1);
  });

  it("omits optional params and parses rank-less rows", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      records: [{
        id: "mem-3",
        kind: "gotcha",
        title: "Unranked",
        age_days: 0,
      }],
    }));

    const result = await handle.manifestAgentMemory("identity:luka");

    assert.equal(calls[0].method, "meta/agent_memory/manifest");
    assert.deepEqual(calls[0].params, { identity: "identity:luka" });
    assert.equal(result[0]!.rank, null);
    assert.equal(result[0]!.description, "");
  });
});

describe("MobHandle.pendingAgentMemoryPromotions()", () => {
  it("sends meta/agent_memory/pending_promotions and parses the promotions that wait", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      realm: "example",
      promotions: [
        {
          pending_id: "gate-pending-v2-abc-000001",
          record_id: "mem-7",
          scope_kind: "mob",
          scope_key: "front-desk",
          rationale: "every agent hands requests to that desk",
          created_at_ms: 1_700_000_000_000,
          gate: {
            requested_approver: "archivist",
            deadline_at_ms: 1_700_000_060_000,
            added_later: 1,
          },
          source: {
            form: "record",
            scope_kind: "identity",
            scope_key: "clerk",
            owner: "clerk",
            kind: "fact",
            title: "The archive desk closes at noon on Fridays",
            description: "",
            body: "Requests handed in later wait until Monday.",
            quarantine_reason: "llm_writes=quarantined policy",
          },
          added_later: true,
        },
        // A promotion whose gate has ended and whose source is gone.
        {
          pending_id: "gate-pending-v2-abc-000004",
          record_id: "prop-2",
          scope_kind: "mob",
          scope_key: "front-desk",
          rationale: null,
          created_at_ms: 1_700_000_000_500,
          gate: null,
          source: null,
        },
      ],
    }));

    const waiting = await handle.pendingAgentMemoryPromotions({ realm: "example" });
    await handle.pendingAgentMemoryPromotions();

    assert.equal(calls[0].method, "meta/agent_memory/pending_promotions");
    assert.deepEqual(calls[0].params, { realm: "example" });
    assert.deepEqual(calls[1].params, {});
    assert.deepEqual(waiting, [
      {
        pendingId: "gate-pending-v2-abc-000001",
        recordId: "mem-7",
        scopeKind: "mob",
        scopeKey: "front-desk",
        rationale: "every agent hands requests to that desk",
        createdAtMs: 1_700_000_000_000,
        gate: { requestedApprover: "archivist", deadlineAtMs: 1_700_000_060_000 },
        source: {
          form: "record",
          scopeKind: "identity",
          scopeKey: "clerk",
          owner: "clerk",
          kind: "fact",
          title: "The archive desk closes at noon on Fridays",
          description: "",
          body: "Requests handed in later wait until Monday.",
          quarantineReason: "llm_writes=quarantined policy",
        },
      },
      {
        pendingId: "gate-pending-v2-abc-000004",
        recordId: "prop-2",
        scopeKind: "mob",
        scopeKey: "front-desk",
        rationale: null,
        createdAtMs: 1_700_000_000_500,
        gate: null,
        source: null,
      },
    ]);
  });
});

describe("MobHandle.callTool()", () => {
  it("sends meta/call_tool with args", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      module_id: "google-workspace",
      tool: "gmail_search",
      result: { messages: ["msg-1"] },
    }));

    const result = await handle.callTool("google-workspace", "gmail_search", {
      query: "is:unread",
    });
    assert.equal(calls[0].method, "meta/call_tool");
    assert.equal(calls[0].params!.module_id, "google-workspace");
    assert.equal(calls[0].params!.tool, "gmail_search");
    assert.deepEqual(calls[0].params!.arguments, { query: "is:unread" });
    assert.equal(result.moduleId, "google-workspace");
    assert.equal(result.tool, "gmail_search");
    assert.deepEqual(result.result, { messages: ["msg-1"] });
  });

  it("omits arguments when not provided", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ module_id: "m", tool: "t", result: null }));

    await handle.callTool("m", "t");
    assert.equal(calls[0].params!.arguments, undefined);
  });
});

describe("MobHandle.toolCaller()", () => {
  it("returns a ToolCaller that calls the right module", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      module_id: "ws",
      tool: "search",
      result: { items: [1, 2] },
    }));

    const caller = handle.toolCaller("ws");
    assert.ok(caller instanceof ToolCaller);

    const result = await caller.call("search", { q: "test" });
    assert.equal(calls[0].method, "meta/call_tool");
    assert.equal(calls[0].params!.module_id, "ws");
    assert.equal(calls[0].params!.tool, "search");
    assert.deepEqual(calls[0].params!.arguments, { q: "test" });
    // ToolCaller.call returns result.result, not the full CallToolResult
    assert.deepEqual(result, { items: [1, 2] });
  });
});

describe("MobHandle.gatingEvaluate()", () => {
  it("sends meta/gating/evaluate", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      action_id: "act-1",
      action: "delete_account",
      actor_id: "user-1",
      risk_tier: "high",
      outcome: "pending",
      pending_id: "pend-1",
    }));

    const result = await handle.gatingEvaluate("delete_account", "user-1", {
      context: "admin",
    });
    assert.equal(calls[0].method, "meta/gating/evaluate");
    assert.equal(calls[0].params!.action, "delete_account");
    assert.equal(calls[0].params!.actor_id, "user-1");
    assert.equal(calls[0].params!.context, "admin");
    assert.equal(result.actionId, "act-1");
    assert.equal(result.action, "delete_account");
    assert.equal(result.actorId, "user-1");
    assert.equal(result.riskTier, "high");
    assert.equal(result.outcome, "pending");
    assert.equal(result.pendingId, "pend-1");
  });
});

describe("MobHandle.gatingPending()", () => {
  it("sends meta/gating/pending and parses entries", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      pending: [
        {
          pending_id: "p-1",
          action_id: "a-1",
          action: "delete",
          actor_id: "u-1",
          risk_tier: "high",
          created_at_ms: 1000,
        },
      ],
    }));

    const result = await handle.gatingPending();
    assert.equal(calls[0].method, "meta/gating/pending");
    assert.equal(result.length, 1);
    assert.equal(result[0].pendingId, "p-1");
    assert.equal(result[0].actionId, "a-1");
    assert.equal(result[0].action, "delete");
    assert.equal(result[0].actorId, "u-1");
    assert.equal(result[0].riskTier, "high");
    assert.equal(result[0].createdAtMs, 1000);
  });
});

describe("MobHandle.gatingWithdraw()", () => {
  it("sends the pending id and reason and returns the withdrawal", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      pending_id: "p-1",
      action_id: "a-1",
      actor_id: "identity:developer",
      outcome: "safe_draft",
      withdrawn_at_ms: 1700000000000,
      withdrawn_by: "host",
      reason: "obsolete",
    }));

    const result = await handle.gatingWithdraw("p-1", "obsolete");
    assert.deepEqual(calls, [{
      method: "meta/gating/withdraw",
      params: { pending_id: "p-1", reason: "obsolete" },
    }]);
    assert.deepEqual(result, {
      pendingId: "p-1",
      actionId: "a-1",
      actorId: "identity:developer",
      withdrawnBy: "host",
      outcome: "safe_draft",
      withdrawnAtMs: 1700000000000,
      reason: "obsolete",
    });
  });

  it("omits an absent reason", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ pending_id: "p-1", action_id: "a-1", actor_id: "x", withdrawn_by: "host" }));
    await handle.gatingWithdraw("p-1");
    assert.deepEqual(calls, [{ method: "meta/gating/withdraw", params: { pending_id: "p-1" } }]);
  });
});

describe("MobHandle.gatingDecide()", () => {
  it("exports the decision vocabulary and sends its wire value", async () => {
    assert.deepEqual(GatingDecision, {
      Approve: "approve",
      Reject: "reject",
      Escalate: "escalate",
    });
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ pending_id: "p-2", action_id: "a-2", decision: "reject" }));
    await handle.gatingDecide("p-2", GatingDecision.Reject, "admin-1");
    assert.deepEqual(calls, [{
      method: "meta/gating/decide",
      params: { pending_id: "p-2", decision: "reject", approver_id: "admin-1" },
    }]);
  });

  for (const [decision, outcome, nextPendingId] of [
    ["approve", "allowed", null],
    ["reject", "safe_draft", null],
    ["escalate", "pending_approval", "p-2"],
  ] as const) {
    it(`returns the ${decision} result without automatic follow-up`, async () => {
      const { handle, calls, setResponse } = createMockRuntime();
      setResponse(() => ({
        pending_id: "p-1",
        action_id: "a-1",
        decision,
        approver_id: "admin-1",
        outcome,
        decided_at_ms: 1700000000000,
        reason: "Reviewed action",
        next_pending_id: nextPendingId,
      }));

      const result = await handle.gatingDecide("p-1", decision, "admin-1", {
        reason: "Reviewed action",
      });
      assert.deepEqual(calls, [{
        method: "meta/gating/decide",
        params: {
          pending_id: "p-1",
          decision,
          approver_id: "admin-1",
          reason: "Reviewed action",
        },
      }]);
      assert.deepEqual(result, {
        pendingId: "p-1",
        actionId: "a-1",
        decision,
        approverId: "admin-1",
        outcome,
        decidedAtMs: 1700000000000,
        reason: "Reviewed action",
        nextPendingId,
      });
    });
  }

  it("returns an unknown outcome without making another RPC", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      pending_id: "p-1",
      action_id: "a-1",
      decision: "approve",
      outcome: "future_outcome",
    }));

    const result = await handle.gatingDecide("p-1", "approve", "admin-1");
    assert.deepEqual(calls, [{
      method: "meta/gating/decide",
      params: {
        pending_id: "p-1",
        decision: "approve",
        approver_id: "admin-1",
      },
    }]);
    assert.equal(result.outcome, "future_outcome");
    assert.equal(result.approverId, null);
    assert.equal(result.decidedAtMs, null);
    assert.equal(result.reason, null);
    assert.equal(result.nextPendingId, null);
  });
});

describe("MobHandle.gatingAudit()", () => {
  it("sends meta/gating/audit with default limit", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      entries: [
        {
          audit_id: "aud-1",
          timestamp_ms: 2000,
          event_type: "decision",
          action_id: "a-1",
          actor_id: "u-1",
          risk_tier: "medium",
          outcome: "approved",
        },
      ],
    }));

    const result = await handle.gatingAudit();
    assert.equal(calls[0].method, "meta/gating/audit");
    assert.deepEqual(calls[0].params, { limit: 100 });
    assert.equal(result.length, 1);
    assert.equal(result[0].auditId, "aud-1");
    assert.equal(result[0].timestampMs, 2000);
    assert.equal(result[0].eventType, "decision");
    assert.equal(result[0].riskTier, "medium");
  });

  it("sends with custom limit", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ entries: [] }));

    await handle.gatingAudit(10);
    assert.deepEqual(calls[0].params, { limit: 10 });
  });
});

describe("MobHandle question sets", () => {
  const pendingId = `decision:${"a".repeat(64)}`;
  const digest = `sha256:${"b".repeat(64)}`;
  const wire = {
    pending_id: pendingId,
    origin: { identity: "identity:release-planner" },
    title: "Release plan",
    questions: [
      {
        id: "q1",
        prompt: "Which region goes first?",
        choices: [{ id: "eu", label: "Europe" }, { id: "us", label: "United States" }],
        recommended: "eu",
      },
      {
        id: "q2",
        prompt: "When should it start?",
        choices: [{ id: "now", label: "Now" }, { id: "night", label: "Tonight" }],
        allow_free_text: true,
      },
    ],
    created_at_ms: 1720000000000,
    deadline_at_ms: 1720003600000,
    subject_digest: digest,
  };

  it("gatingQuestions() sends meta/gating/questions and parses the open sets", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      question_sets: [
        { ...wire, later_field: { ignored: true } },
        {
          pending_id: `decision:${"c".repeat(64)}`,
          questions: [{
            id: "q1",
            prompt: "Proceed?",
            choices: [{ id: "y", label: "Yes" }, { id: "n", label: "No" }],
          }],
          subject_digest: `sha256:${"d".repeat(64)}`,
        },
      ],
    }));

    const sets = await handle.gatingQuestions();
    assert.deepEqual(calls, [{ method: "meta/gating/questions", params: undefined }]);
    assert.deepEqual(sets[0], {
      pendingId,
      origin: { identity: "identity:release-planner", conversationId: null, interactionId: null },
      title: "Release plan",
      questions: [
        {
          id: "q1",
          prompt: "Which region goes first?",
          choices: [{ id: "eu", label: "Europe" }, { id: "us", label: "United States" }],
          allowFreeText: false,
          recommended: "eu",
        },
        {
          id: "q2",
          prompt: "When should it start?",
          choices: [{ id: "now", label: "Now" }, { id: "night", label: "Tonight" }],
          allowFreeText: true,
          recommended: null,
        },
      ],
      createdAtMs: 1720000000000,
      deadlineAtMs: 1720003600000,
      subjectDigest: digest,
    });
    // Optional fields absent: no title, no origin, no times, no free text.
    assert.equal(sets[1].title, null);
    assert.equal(sets[1].origin, null);
    assert.equal(sets[1].createdAtMs, null);
    assert.equal(sets[1].deadlineAtMs, null);
    assert.equal(sets[1].questions[0].allowFreeText, false);
    assert.equal(sets[1].questions[0].recommended, null);
  });

  it("gatingQuestions() reads an answer without sets as empty", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({}));
    assert.deepEqual(await handle.gatingQuestions(), []);
    assert.equal(calls[0].method, "meta/gating/questions");
  });

  it("gatingAnswer() sends the answers through meta/gating/decide", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      pending_id: pendingId,
      kind: "question_set",
      outcome: "answered",
      decided_at_ms: 1720000000123,
    }));

    const result = await handle.gatingAnswer(pendingId, {
      approverId: "operator",
      presentedDigest: digest,
      answers: [
        { questionId: "q1", answer: { kind: "choice", choiceId: "us" } },
        { questionId: "q2", answer: { kind: "free_text", text: "After the 16:00 freeze" } },
      ],
    });
    assert.deepEqual(calls, [{
      method: "meta/gating/decide",
      params: {
        pending_id: pendingId,
        decision: "approve",
        approver_id: "operator",
        presented_digest: digest,
        answers: [
          { question_id: "q1", answer: { kind: "choice", choice_id: "us" } },
          { question_id: "q2", answer: { kind: "free_text", text: "After the 16:00 freeze" } },
        ],
      },
    }]);
    assert.deepEqual(result, {
      pendingId,
      kind: "question_set",
      outcome: "answered",
      decidedAtMs: 1720000000123,
    });
  });

  it("gatingAnswer() needs at least one answer and sends nothing without", async () => {
    const { handle, calls } = createMockRuntime();
    await assert.rejects(
      () => handle.gatingAnswer(pendingId, { approverId: "operator", presentedDigest: digest, answers: [] }),
      /at least one answer/,
    );
    assert.deepEqual(calls, []);
  });

  it("gatingDismiss() rejects the set with the presented digest", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ pending_id: pendingId, kind: "question_set", outcome: "dismissed" }));

    const result = await handle.gatingDismiss(pendingId, {
      approverId: "operator",
      presentedDigest: digest,
    });
    assert.deepEqual(calls, [{
      method: "meta/gating/decide",
      params: {
        pending_id: pendingId,
        decision: "reject",
        approver_id: "operator",
        presented_digest: digest,
      },
    }]);
    assert.deepEqual(result, {
      pendingId,
      kind: "question_set",
      outcome: "dismissed",
      decidedAtMs: null,
    });
  });
});

describe("MobHandle.rediscover()", () => {
  it("returns RediscoverReport on normal response", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      spawned: ["mod-a"],
      edges: {
        desired_edges: [],
        wired_edges: [{ from: "a", to: "b" }],
        unwired_edges: [],
        retained_edges: [],
        preexisting_edges: [],
        skipped_missing_members: [],
        pruned_stale_managed_edges: [],
        failures: [],
      },
    }));

    const result = await handle.rediscover();
    assert.equal(calls[0].method, "meta/rediscover");
    assert.notEqual(result, null);
    assert.deepEqual(result!.spawned, ["mod-a"]);
    assert.equal(result!.edges.wiredEdges.length, 1);
    assert.equal(result!.edges.isComplete, true);
  });

  it("returns null when status response", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({ status: "no_discovery_configured" }));

    const result = await handle.rediscover();
    assert.equal(result, null);
  });
});

describe("MobHandle.reconcileEdges()", () => {
  it("sends meta/reconcile_edges and parses report", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      desired_edges: [{ from: "a", to: "b" }],
      wired_edges: [{ from: "a", to: "b" }],
      unwired_edges: [],
      retained_edges: [],
      preexisting_edges: [],
      skipped_missing_members: [],
      pruned_stale_managed_edges: [],
      failures: [],
    }));

    const result = await handle.reconcileEdges();
    assert.equal(calls[0].method, "meta/reconcile_edges");
    assert.equal(result.desiredEdges.length, 1);
    assert.equal(result.wiredEdges.length, 1);
    assert.equal(result.isComplete, true);
  });

  it("isComplete is false when there are failures", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({
      desired_edges: [],
      wired_edges: [],
      unwired_edges: [],
      retained_edges: [],
      preexisting_edges: [],
      skipped_missing_members: [],
      pruned_stale_managed_edges: [],
      failures: [{ error: "some error" }],
    }));

    const result = await handle.reconcileEdges();
    assert.equal(result.isComplete, false);
  });
});

describe("MobHandle.queryEvents()", () => {
  it("sends meta/query_events and returns parsed events", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => [
      {
        id: "evt-1",
        seq: 1,
        timestamp_ms: 5000,
        member_id: "m-1",
        event: { Agent: { agent_id: "a-1", event_type: "run_started" } },
      },
      {
        id: "evt-2",
        seq: 2,
        timestamp_ms: 6000,
        member_id: null,
        event: {
          Module: { module: "mod-x", event_type: "loaded", payload: {} },
        },
      },
    ]);

    const result = await handle.queryEvents({ sinceMs: 1000, limit: 50 });
    assert.equal(calls[0].method, "meta/query_events");
    assert.equal(calls[0].params!.since_ms, 1000);
    assert.equal(calls[0].params!.limit, 50);
    assert.equal(result.length, 2);
    assert.equal(result[0].id, "evt-1");
    assert.equal(result[0].seq, 1);
    assert.equal(result[0].memberId, "m-1");
    assert.equal(result[0].event.kind, "agent");
    assert.equal(result[1].event.kind, "module");
  });

  it("returns empty array when no query is passed", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => []);

    const result = await handle.queryEvents();
    assert.equal(calls[0].method, "meta/query_events");
    assert.deepEqual(calls[0].params, {});
    assert.deepEqual(result, []);
  });

  it("returns fallback events when no_event_log_configured includes events", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({
      status: "no_event_log_configured",
      events: [
        {
          id: "evt-9",
          seq: 9,
          timestamp_ms: 9000,
          member_id: "m-9",
          event: {
            Agent: {
              agent_id: "a-9",
              event_type: "text_delta",
              payload: { delta: "hi" },
            },
          },
        },
      ],
    }));

    const result = await handle.queryEvents({ limit: 10 });
    assert.equal(result.length, 1);
    assert.equal(result[0].id, "evt-9");
    assert.equal(result[0].event.kind, "agent");
  });

  it("returns empty array when no_event_log_configured omits events", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({ status: "no_event_log_configured" }));

    const result = await handle.queryEvents({ limit: 10 });
    assert.deepEqual(result, []);
  });

  it("returns empty array when response is not an array and not status", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse(() => ({ something: "else" }));

    const result = await handle.queryEvents();
    assert.deepEqual(result, []);
  });
});

// ---------------------------------------------------------------------------
// WorkGraph
// ---------------------------------------------------------------------------

const WG_ITEM_WIRE = {
  id: "work_1",
  realm_id: "realm-1",
  namespace: "default",
  title: "Ship the thing",
  status: "open",
  completion_policy: { kind: "self_attest" },
  priority: "medium",
  labels: ["a"],
  machine_state: { lifecycle_phase: "open", revision: 1 },
  revision: 1,
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
};

const WG_EDGE_WIRE = {
  realm_id: "realm-1",
  namespace: "default",
  kind: "blocks",
  from_id: "work_1",
  to_id: "work_2",
  created_at: "2026-01-01T00:00:00Z",
};

const WG_ATTENTION_WIRE = {
  binding_id: "attention_1",
  work_ref: { item_id: "work_1", realm_id: "realm-1", namespace: "default" },
  target: { kind: "session", session_id: "sess-1" },
  mode: "pursue",
  status: { state: "active" },
  delegated_authority: "add_evidence",
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
};

describe("MobHandle.workgraphSnapshot()", () => {
  it("sends meta/workgraph/snapshot with converted filter params", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      realm_id: "realm-1",
      namespace: "default",
      all_namespaces: false,
      captured_at: "2026-01-01T00:00:00Z",
      items: [WG_ITEM_WIRE],
      edges: [WG_EDGE_WIRE],
      attention: [WG_ATTENTION_WIRE],
      ready_item_ids: ["work_1"],
    }));

    const result = await handle.workgraphSnapshot({
      namespace: "default",
      allNamespaces: false,
      statuses: ["open"],
      includeTerminal: true,
      limit: 50,
    });
    assert.equal(calls[0].method, "meta/workgraph/snapshot");
    assert.deepEqual(calls[0].params, {
      namespace: "default",
      all_namespaces: false,
      statuses: ["open"],
      include_terminal: true,
      limit: 50,
    });
    assert.equal(result.realmId, "realm-1");
    assert.equal(result.items.length, 1);
    assert.equal(result.edges.length, 1);
    assert.equal(result.attention.length, 1);
    assert.deepEqual(result.readyItemIds, ["work_1"]);
  });

  it("sends empty params when no options given", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ realm_id: "r", all_namespaces: true, captured_at: "t" }));
    await handle.workgraphSnapshot();
    assert.deepEqual(calls[0].params, {});
  });
});

describe("MobHandle.workgraphList()", () => {
  it("sends meta/workgraph/list and returns unwrapped items", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ items: [WG_ITEM_WIRE] }));

    const result = await handle.workgraphList({ labels: ["a"] });
    assert.equal(calls[0].method, "meta/workgraph/list");
    assert.deepEqual(calls[0].params, { labels: ["a"] });
    assert.equal(result.length, 1);
    assert.equal(result[0].id, "work_1");
  });
});

describe("MobHandle.workgraphGet()", () => {
  it("sends id/namespace and unwraps item", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    const result = await handle.workgraphGet("work_1", { namespace: "default" });
    assert.equal(calls[0].method, "meta/workgraph/get");
    assert.deepEqual(calls[0].params, { id: "work_1", namespace: "default" });
    assert.equal(result.id, "work_1");
  });
});

describe("MobHandle.workgraphReady()", () => {
  it("sends meta/workgraph/ready with converted options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ items: [WG_ITEM_WIRE] }));

    const result = await handle.workgraphReady({ labels: ["urgent"], limit: 5 });
    assert.equal(calls[0].method, "meta/workgraph/ready");
    assert.deepEqual(calls[0].params, { labels: ["urgent"], limit: 5 });
    assert.equal(result.length, 1);
  });
});

describe("MobHandle.workgraphEvents()", () => {
  it("sends meta/workgraph/events and unwraps events array", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      events: [
        {
          seq: 1,
          realm_id: "realm-1",
          namespace: "default",
          item_id: "work_1",
          kind: "created",
          at: "2026-01-01T00:00:00Z",
          payload: {},
        },
      ],
    }));

    const result = await handle.workgraphEvents({ afterSeq: 0, limit: 20 });
    assert.equal(calls[0].method, "meta/workgraph/events");
    assert.deepEqual(calls[0].params, { after_seq: 0, limit: 20 });
    assert.equal(result.length, 1);
    assert.equal(result[0].kind, "created");
  });
});

describe("MobHandle.workgraphAttentionList()", () => {
  it("sends meta/workgraph/attention/list and unwraps attention array", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ attention: [WG_ATTENTION_WIRE] }));

    const result = await handle.workgraphAttentionList({ status: "active" });
    assert.equal(calls[0].method, "meta/workgraph/attention/list");
    assert.deepEqual(calls[0].params, { status: "active" });
    assert.equal(result.length, 1);
    assert.equal(result[0].bindingId, "attention_1");
  });
});

describe("MobHandle.workgraphGoalStatus()", () => {
  it("sends binding_id/namespace and parses item+attention", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE, attention: WG_ATTENTION_WIRE }));

    const result = await handle.workgraphGoalStatus("attention_1", {
      namespace: "default",
    });
    assert.equal(calls[0].method, "meta/workgraph/goal/status");
    assert.deepEqual(calls[0].params, {
      binding_id: "attention_1",
      namespace: "default",
    });
    assert.equal(result.item.id, "work_1");
    assert.equal(result.attention.bindingId, "attention_1");
  });
});

describe("MobHandle.workgraphCreate()", () => {
  it("sends title plus converted options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    const result = await handle.workgraphCreate("Ship the thing", {
      priority: "high",
      labels: ["backend"],
      status: "blocked",
    });
    assert.equal(calls[0].method, "meta/workgraph/create");
    assert.deepEqual(calls[0].params, {
      title: "Ship the thing",
      priority: "high",
      labels: ["backend"],
      status: "blocked",
    });
    assert.equal(result.id, "work_1");
  });

  it("sends bare title when no options given", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));
    await handle.workgraphCreate("Minimal");
    assert.deepEqual(calls[0].params, { title: "Minimal" });
  });
});

describe("MobHandle.workgraphUpdate()", () => {
  it("finish-by update sends exact tags and returns the gateway field", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    const value = "2030-01-02T03:04:05Z";
    setResponse(() => ({ item: { ...WG_ITEM_WIRE, finish_by: value } }));
    const set = await handle.workgraphUpdate("work_1", 3, { finishBy: { op: "set", value } });
    assert.equal(set.finishBy, value);
    assert.deepEqual(calls[0], { method: "meta/workgraph/update", params: { id: "work_1", expected_revision: 3, finish_by: { op: "set", value } } });
    setResponse(() => ({ item: WG_ITEM_WIRE }));
    const cleared = await handle.workgraphUpdate("work_1", 4, { finishBy: { op: "clear" } });
    assert.equal(cleared.finishBy, null);
    assert.deepEqual(calls[1].params, { id: "work_1", expected_revision: 4, finish_by: { op: "clear" } });
    // A legacy gateway's ignored mutation must not look successful.
    await assert.rejects(handle.workgraphUpdate("work_1", 5, { finishBy: { op: "set", value } }), ContractMismatchError);
  });

  it("sends id/expected_revision plus converted options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    const result = await handle.workgraphUpdate("work_1", 3, {
      title: "New title",
      labels: [],
    });
    assert.equal(calls[0].method, "meta/workgraph/update");
    assert.deepEqual(calls[0].params, {
      id: "work_1",
      expected_revision: 3,
      title: "New title",
      labels: [],
    });
    assert.equal(result.id, "work_1");
  });
});

describe("MobHandle finish-by verification", () => {
  for (const operation of ["create", "goal-create", "set", "clear", "malformed"] as const) {
    it(`finish-by ${operation} mismatch preserves the returned item for read recovery`, async () => {
      const { handle, calls, setResponse } = createMockRuntime();
      const value = "2030-01-02T03:04:05Z";
      const returned = { ...WG_ITEM_WIRE, id: "work_returned", revision: 9, finish_by: operation === "clear" ? value : null };
      setResponse(() => ({ item: returned, attention: WG_ATTENTION_WIRE }));
      const result = operation === "create"
        ? handle.workgraphCreate("Target", { finishBy: value })
        : operation === "goal-create"
          ? handle.workgraphGoalCreate("Target", { kind: "session", sessionId: "session_1" }, { finishBy: value })
          : handle.workgraphUpdate("work_requested", 1, { finishBy: operation === "set" ? { op: "set", value } : operation === "clear" ? { op: "clear" } : { op: "clear", value: null } as never });
      let mismatch: unknown;
      await assert.rejects(result, (error: unknown) => {
        assert.ok(error instanceof ContractMismatchError);
        assert.match(error.message, /may already have committed/);
        mismatch = error;
        return true;
      });
      assert.ok(mismatch instanceof ContractMismatchError);
      assert.equal(mismatch.returnedItemId, "work_returned");
      assert.equal(mismatch.returnedItemRevision, 9);
      assert.equal(calls.length, 1);
      const recovered = await handle.workgraphGet(mismatch.returnedItemId!);
      assert.equal(recovered.id, mismatch.returnedItemId);
      assert.equal(recovered.revision, mismatch.returnedItemRevision);
      const method = operation === "goal-create" ? "goal/create" : operation === "create" ? "create" : "update";
      assert.deepEqual(calls.map((call) => call.method), [`meta/workgraph/${method}`, "meta/workgraph/get"]);
      assert.deepEqual(calls[1].params, { id: "work_returned" });
    });
  }

  for (const operation of ["create", "goal-create"] as const) {
    it(`a host that drops finish-by on ${operation} answers the committed item without it`, async () => {
      // A gateway of an earlier release reads past the member: it commits the
      // item and answers it with no finish_by key. The caller learns that
      // from the answer of its one call, which names the committed item. A
      // read by that id shows the item without the target, and the create is
      // sent once.
      const { handle, calls, setResponse } = createMockRuntime();
      const value = "2030-01-02T03:04:05Z";
      const committed = { ...WG_ITEM_WIRE, id: "work_committed", revision: 1 };
      assert.equal("finish_by" in committed, false);
      setResponse(() => ({ item: committed, attention: WG_ATTENTION_WIRE }));
      const result = operation === "create"
        ? handle.workgraphCreate("Target", { finishBy: value })
        : handle.workgraphGoalCreate("Target", { kind: "session", sessionId: "session_1" }, { finishBy: value });
      let mismatch: unknown;
      await assert.rejects(result, (error: unknown) => {
        assert.ok(error instanceof ContractMismatchError);
        assert.match(error.message, /may already have committed/);
        mismatch = error;
        return true;
      });
      assert.ok(mismatch instanceof ContractMismatchError);
      const method = `meta/workgraph/${operation === "create" ? "create" : "goal/create"}`;
      assert.equal(calls.length, 1);
      assert.equal(calls[0].method, method);
      assert.equal((calls[0].params as Record<string, unknown>).finish_by, value);
      assert.equal(mismatch.returnedItemId, "work_committed");
      assert.equal(mismatch.returnedItemRevision, 1);
      const recovered = await handle.workgraphGet(mismatch.returnedItemId!);
      assert.equal(recovered.id, "work_committed");
      assert.equal(recovered.revision, 1);
      assert.equal(recovered.finishBy, null);
      assert.deepEqual(calls.map((call) => call.method), [method, "meta/workgraph/get"]);
    });
  }

  it("finish-by mismatch never invents or coerces a recovery identity", async () => {
    for (const item of [
      null, [], {}, { id: 42, revision: 9 }, { id: "", revision: 9 }, { id: " ", revision: 9 },
      ...[null, "9", true, 1.5, -1, Number.MAX_SAFE_INTEGER + 1, NaN, Infinity]
        .map((revision) => ({ id: "work_returned", revision })),
    ]) {
      const { handle, calls, setResponse } = createMockRuntime();
      setResponse(() => ({ item }));
      await assert.rejects(handle.workgraphCreate("Target", { finishBy: "2030-01-02T03:04:05Z" }), (error: unknown) => {
        assert.ok(error instanceof ContractMismatchError);
        assert.equal(error.returnedItemId, undefined);
        assert.equal(error.returnedItemRevision, undefined);
        return true;
      });
      assert.equal(calls.length, 1);
    }
  });

  for (const operation of ["create", "goal-create", "set", "clear"] as const) {
    it(`finish-by ${operation} raises when the gateway ignores it`, async () => {
      const { handle, calls, setResponse } = createMockRuntime();
      const value = "2030-01-02T03:04:05.123456789Z";
      setResponse(() => ({ item: { ...WG_ITEM_WIRE, finish_by: operation === "clear" ? value : null }, attention: WG_ATTENTION_WIRE }));
      const result = operation === "create"
        ? handle.workgraphCreate("Target", { finishBy: value })
        : operation === "goal-create"
          ? handle.workgraphGoalCreate("Target", { kind: "session", sessionId: "session_1" }, { finishBy: value })
          : handle.workgraphUpdate("work_1", 1, { finishBy: operation === "clear" ? { op: "clear" } : { op: "set", value } });
      await assert.rejects(result, ContractMismatchError);
      assert.equal(calls.length, 1);
    });
  }

  it("finish-by is confirmed by presence and type; no timestamp text is read", async () => {
    const { handle, setResponse } = createMockRuntime();
    for (const [value, echoed] of [
      // The gateway's own form of the same target.
      ["2030-01-02T04:04:05.123456789+01:00", "2030-01-02T03:04:05.123456789Z"],
      // Text the SDK has no reader for: the returned target still confirms.
      ["server-accepted-spelling", "2030-01-02T03:04:05Z"],
      ["2030-01-02T03:04:05Z", "gateway-form-the-sdk-does-not-read"],
    ]) {
      setResponse(() => ({ item: { ...WG_ITEM_WIRE, title: "Concurrent title", revision: 99, finish_by: echoed }, attention: WG_ATTENTION_WIRE }));
      assert.equal((await handle.workgraphCreate("Target", { finishBy: value })).finishBy, echoed);
      assert.equal((await handle.workgraphGoalCreate("Target", { kind: "session", sessionId: "session_1" }, { finishBy: value })).item.finishBy, echoed);
      assert.equal((await handle.workgraphUpdate("work_1", 1, { finishBy: { op: "set", value } })).finishBy, echoed);
    }
    // A member of another kind is not a target, after a set or after a clear.
    setResponse(() => ({ item: { ...WG_ITEM_WIRE, finish_by: 42 }, attention: WG_ATTENTION_WIRE }));
    const value = "2030-01-02T03:04:05Z";
    await assert.rejects(handle.workgraphCreate("Target", { finishBy: value }), ContractMismatchError);
    await assert.rejects(handle.workgraphGoalCreate("Target", { kind: "session", sessionId: "session_1" }, { finishBy: value }), ContractMismatchError);
    await assert.rejects(handle.workgraphUpdate("work_1", 1, { finishBy: { op: "set", value } }), ContractMismatchError);
    await assert.rejects(handle.workgraphUpdate("work_1", 1, { finishBy: { op: "clear" } }), ContractMismatchError);
  });

  it("finish-by absence and null Keep do not assert an unrequested target", async () => {
    const { handle, setResponse } = createMockRuntime();
    const value = "2030-01-02T03:04:05Z";
    setResponse(() => ({ item: { ...WG_ITEM_WIRE, finish_by: value } }));
    assert.equal((await handle.workgraphUpdate("work_1", 1)).finishBy, value);
    assert.equal((await handle.workgraphUpdate("work_1", 2, { finishBy: null })).finishBy, value);
  });
});

describe("MobHandle.workgraphClaim()", () => {
  it("sends id/expected_revision/owner plus options", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    const result = await handle.workgraphClaim(
      "work_1",
      1,
      { kind: "agent", id: "agent-1", displayName: "Agent One" },
      { leaseSeconds: 60 },
    );
    assert.equal(calls[0].method, "meta/workgraph/claim");
    assert.deepEqual(calls[0].params, {
      id: "work_1",
      expected_revision: 1,
      owner: { kind: "agent", id: "agent-1", display_name: "Agent One" },
      lease_seconds: 60,
    });
    assert.equal(result.id, "work_1");
  });
});

describe("MobHandle.workgraphRelease()", () => {
  it("sends id/expected_revision/namespace", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    await handle.workgraphRelease("work_1", 2, { namespace: "default" });
    assert.equal(calls[0].method, "meta/workgraph/release");
    assert.deepEqual(calls[0].params, {
      id: "work_1",
      expected_revision: 2,
      namespace: "default",
    });
  });
});

describe("MobHandle.workgraphClose()", () => {
  it("sends id/expected_revision plus status option", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    await handle.workgraphClose("work_1", 4, { status: "cancelled" });
    assert.equal(calls[0].method, "meta/workgraph/close");
    assert.deepEqual(calls[0].params, {
      id: "work_1",
      expected_revision: 4,
      status: "cancelled",
    });
  });

  it("omits status when not given (server defaults to completed)", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));
    await handle.workgraphClose("work_1", 4);
    assert.deepEqual(calls[0].params, { id: "work_1", expected_revision: 4 });
  });
});

describe("MobHandle.workgraphBlock()", () => {
  it("sends id/expected_revision/namespace", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    await handle.workgraphBlock("work_1", 1);
    assert.equal(calls[0].method, "meta/workgraph/block");
    assert.deepEqual(calls[0].params, { id: "work_1", expected_revision: 1 });
  });
});

describe("MobHandle.workgraphUnblock()", () => {
  it("sends the blocked revision and returns the reopened item", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: { ...WG_ITEM_WIRE, revision: 3 } }));

    const item = await handle.workgraphUnblock("work_1", 2);
    assert.deepEqual(calls, [{
      method: "meta/workgraph/unblock",
      params: { id: "work_1", expected_revision: 2 },
    }]);
    assert.equal(item.status, "open");
    assert.equal(item.revision, 3);
    assert.equal(item.targetsNotRead, undefined);
  });

  it("forwards only namespace and preserves a committed write when targets cannot be read", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    const options = { namespace: "planning", waitNote: "pending review" };
    const targets = { cause: "read_failed_after_write" };
    setResponse(() => ({
      item: { ...WG_ITEM_WIRE, namespace: options.namespace, revision: 3 },
      targets_not_read: targets,
    }));

    const item = await handle.workgraphUnblock("work_1", 2, options);
    assert.deepEqual(calls, [{
      method: "meta/workgraph/unblock",
      params: { id: "work_1", expected_revision: 2, namespace: "planning" },
    }]);
    assert.deepEqual(item.targetsNotRead, targets);
    assert.equal(item.revision, 3);
  });
});

describe("MobHandle.workgraphLink()", () => {
  it("sends kind/from_id/to_id and parses the {edge} wrapped result", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ edge: WG_EDGE_WIRE }));

    const result = await handle.workgraphLink("blocks", "work_1", "work_2");
    assert.equal(calls[0].method, "meta/workgraph/link");
    assert.deepEqual(calls[0].params, {
      kind: "blocks",
      from_id: "work_1",
      to_id: "work_2",
    });
    assert.equal(result.kind, "blocks");
    assert.equal(result.fromId, "work_1");
    assert.equal(result.toId, "work_2");
  });

  it("sends namespace when given", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ edge: WG_EDGE_WIRE }));

    await handle.workgraphLink("parent", "work_0", "work_1", {
      namespace: "default",
    });
    assert.deepEqual(calls[0].params, {
      kind: "parent",
      from_id: "work_0",
      to_id: "work_1",
      namespace: "default",
    });
  });
});

describe("MobHandle.workgraphAddEvidence()", () => {
  it("sends id/expected_revision/evidence", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    await handle.workgraphAddEvidence("work_1", 2, {
      kind: "self_attest",
      id: "ev-1",
      summary: "done",
    });
    assert.equal(calls[0].method, "meta/workgraph/evidence/add");
    assert.deepEqual(calls[0].params, {
      id: "work_1",
      expected_revision: 2,
      evidence: { kind: "self_attest", id: "ev-1", summary: "done" },
    });
  });

  it("sends the ids the evidence withdraws", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    await handle.workgraphAddEvidence("work_1", 3, {
      kind: "note",
      id: "ev-2",
      withdraws: ["ev-1"],
    });
    assert.equal(calls[0].method, "meta/workgraph/evidence/add");
    assert.deepEqual(calls[0].params, {
      id: "work_1",
      expected_revision: 3,
      evidence: { kind: "note", id: "ev-2", withdraws: ["ev-1"] },
    });
  });
});

describe("MobHandle.workgraphEscalatePolicy()", () => {
  it("sends binding_id/id/expected_revision/completion_policy", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE }));

    await handle.workgraphEscalatePolicy("attention_1", "work_1", 1, {
      kind: "host_confirmed",
    });
    assert.equal(calls[0].method, "meta/workgraph/policy/escalate");
    assert.deepEqual(calls[0].params, {
      binding_id: "attention_1",
      id: "work_1",
      expected_revision: 1,
      completion_policy: { kind: "host_confirmed" },
    });
  });
});

describe("MobHandle.workgraphGoalCreate()", () => {
  it("sends title/target plus options (session target)", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE, attention: WG_ATTENTION_WIRE }));

    const result = await handle.workgraphGoalCreate(
      "Track the migration",
      { kind: "session", sessionId: "sess-1" },
      { mode: "review" },
    );
    assert.equal(calls[0].method, "meta/workgraph/goal/create");
    assert.deepEqual(calls[0].params, {
      title: "Track the migration",
      target: { kind: "session", session_id: "sess-1" },
      mode: "review",
    });
    assert.equal(result.item.id, "work_1");
    assert.equal(result.attention.bindingId, "attention_1");
  });

  it("sends an identity target", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE, attention: WG_ATTENTION_WIRE }));

    await handle.workgraphGoalCreate("Track it", {
      kind: "identity",
      identity: "identity:luka",
    });
    assert.deepEqual(calls[0].params!.target, {
      kind: "identity",
      identity: "identity:luka",
    });
  });

  it("sends an owner target", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE, attention: WG_ATTENTION_WIRE }));

    await handle.workgraphGoalCreate("Track it", {
      kind: "owner",
      ownerKey: { kind: "mob", id: "mob-1" },
    });
    assert.deepEqual(calls[0].params!.target, {
      kind: "owner",
      owner_key: { kind: "mob", id: "mob-1" },
    });
  });
});

describe("MobHandle.workgraphGoalConfirm()", () => {
  it("sends binding_id/expected_revision/evidence", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE, attention: WG_ATTENTION_WIRE }));

    const result = await handle.workgraphGoalConfirm("attention_1", 2, {
      evidence: { kind: "self_attest", id: "ev-1" },
    });
    assert.equal(calls[0].method, "meta/workgraph/goal/confirm");
    assert.deepEqual(calls[0].params, {
      binding_id: "attention_1",
      expected_revision: 2,
      evidence: { kind: "self_attest", id: "ev-1" },
    });
    assert.equal(result.item.id, "work_1");
  });
});

describe("MobHandle.workgraphGoalRequestClose()", () => {
  it("sends binding_id/expected_revision plus status option", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ item: WG_ITEM_WIRE, attention: WG_ATTENTION_WIRE }));

    await handle.workgraphGoalRequestClose("attention_1", 3, {
      status: "failed",
    });
    assert.equal(calls[0].method, "meta/workgraph/goal/request_close");
    assert.deepEqual(calls[0].params, {
      binding_id: "attention_1",
      expected_revision: 3,
      status: "failed",
    });
  });
});

describe("MobHandle.workgraphAttentionPause()", () => {
  it("sends binding_id/expected_revision plus until option", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ attention: WG_ATTENTION_WIRE }));

    const result = await handle.workgraphAttentionPause("attention_1", 1, {
      until: "2026-03-01T00:00:00Z",
    });
    assert.equal(calls[0].method, "meta/workgraph/attention/pause");
    assert.deepEqual(calls[0].params, {
      binding_id: "attention_1",
      expected_revision: 1,
      until: "2026-03-01T00:00:00Z",
    });
    assert.equal(result.bindingId, "attention_1");
  });
});

describe("MobHandle.workgraphAttentionResume()", () => {
  it("sends binding_id/expected_revision/namespace", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ attention: WG_ATTENTION_WIRE }));

    const result = await handle.workgraphAttentionResume("attention_1", 2, {
      namespace: "default",
    });
    assert.equal(calls[0].method, "meta/workgraph/attention/resume");
    assert.deepEqual(calls[0].params, {
      binding_id: "attention_1",
      expected_revision: 2,
      namespace: "default",
    });
    assert.equal(result.bindingId, "attention_1");
  });
});

describe("MobHandle.workgraphAttentionReassign()", () => {
  it("sends binding_id/expected_revision/target and parses previous+attention", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    const previous = { ...WG_ATTENTION_WIRE, binding_id: "attention_0" };
    setResponse(() => ({ previous, attention: WG_ATTENTION_WIRE }));

    const result = await handle.workgraphAttentionReassign(
      "attention_1",
      3,
      { kind: "session", sessionId: "sess-2" },
    );
    assert.equal(calls[0].method, "meta/workgraph/attention/reassign");
    assert.deepEqual(calls[0].params, {
      binding_id: "attention_1",
      expected_revision: 3,
      target: { kind: "session", session_id: "sess-2" },
    });
    assert.equal(result.previous.bindingId, "attention_0");
    assert.equal(result.attention.bindingId, "attention_1");
  });
});

describe("MobHandle.workgraphAttentionPrune()", () => {
  it("sends updated_before and returns the pruned count", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ pruned: 3 }));

    const pruned = await handle.workgraphAttentionPrune({
      updatedBefore: "2026-07-01T00:00:00Z",
    });
    assert.equal(calls[0].method, "meta/workgraph/attention/prune");
    assert.deepEqual(calls[0].params, {
      updated_before: "2026-07-01T00:00:00Z",
    });
    assert.equal(pruned, 3);
  });

  it("sends an empty filter and tolerates a malformed count", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({}));

    const pruned = await handle.workgraphAttentionPrune();
    assert.deepEqual(calls[0].params, {});
    assert.equal(pruned, 0);
  });
});


describe("MobHandle live methods", () => {
  it("sends identity + options and parses the bootstrap", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      channel_id: "ch-1",
      transport: { type: "websocket", url: "ws://x/live/ws", token: "t" },
    }));

    const opened = await handle.liveOpen("robot", {
      model: "gpt-realtime-2",
      instructions: "Use the current room voice.",
    });
    assert.equal(calls[0].method, "meta/live/open");
    assert.deepEqual(calls[0].params, {
      identity: "robot",
      model: "gpt-realtime-2",
      instructions: "Use the current room voice.",
    });
    assert.equal((opened.transport as Record<string, unknown>).type, "websocket");

    setResponse(() => ({ open: true }));
    await handle.liveStatus("robot");
    assert.equal(calls[1].method, "meta/live/status");

    setResponse(() => ({ closed: true }));
    await handle.liveClose("live-channel-1");
    assert.equal(calls[2].method, "meta/live/close");
    assert.deepEqual(calls[2].params, { channel_id: "live-channel-1" });

    setResponse(() => ({ refreshed: true }));
    await handle.liveRefresh("robot");
    assert.equal(calls[3].method, "meta/live/refresh");

    setResponse(() => ({ accepted: true }));
    await handle.liveSendInputImage("robot", "frame-0001", "image/jpeg", "aGVsbG8=");
    assert.equal(calls[4].method, "meta/live/send_input");
    assert.deepEqual(calls[4].params, {
      identity: "robot",
      chunk: {
        kind: "image",
        idempotency_key: "frame-0001",
        mime: "image/jpeg",
        data: "aGVsbG8=",
      },
    });

    setResponse(() => ({ status: "truncated" }));
    const active = {
      channelId: "chan-1",
      targetIdentity: "identity:robot",
      executionMode: "function_bridge" as const,
      activationReceipt: "active-receipt",
    };
    await handle.liveTruncate(
      active,
      { channelId: "chan-1", outputId: "opaque-output-1", contentIndex: 0 },
      1200,
    );
    assert.equal(calls[5].method, "meta/live/truncate");
    assert.deepEqual(calls[5].params, {
      identity: "identity:robot",
      channel_id: "chan-1",
      activation_receipt: "active-receipt",
      output_id: "opaque-output-1",
      audio_played_ms: 1200,
    });
  });

  it("leaves the ordinary typed open transport to the gateway", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    const fixture = new URL("../../../crates/meerkat-meta/tests/fixtures/live_contracts_v1.json", import.meta.url);
    const channel = JSON.parse(readFileSync(fixture, "utf8")).channel_handle;
    setResponse(() => channel);
    const opened = await handle.liveOpenTyped("identity:example");
    assert.equal(opened.transport.transport, "websocket");
    assert.deepEqual(calls, [{ method: "meta/live/open", params: { identity: "identity:example" } }]);
  });

  it("serializes v1 execution identity and returns a typed handle", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse((method) => method === "meta/capabilities" ? {
      contract_version: "0.6.0",
      methods: ["meta/live/open"],
      loaded_modules: [],
      feature_capabilities: [
        "live.execution_identity.v1",
        "live.execution.function_bridge.v1",
      ],
    } : ({
      channel_id: "ch-typed",
      target_identity: "identity:robot",
      execution_mode: "function_bridge",
      pending_receipt: "pending-receipt",
      transport: { transport: "webrtc", token: "t", answer_method: "live/webrtc/answer" },
      capabilities: {
        audio_in: true,
        audio_out: true,
        text_in: true,
        text_out: true,
        image_in: false,
        video_in: false,
        transcript_supported: true,
        barge_in_supported: true,
        provider_native_resume: false,
      },
      continuity: { mode: "transcript_only" },
    }));

    const opened = await handle.liveOpenTyped("identity:robot", {
      profileId: "example.device.open-room.v1",
    });

    assert.equal(opened.channelId, "ch-typed");
    assert.equal(opened.targetIdentity, "identity:robot");
    assert.equal(calls[0].method, "meta/capabilities");
    assert.deepEqual(calls[1].params, {
      identity: "identity:robot",
      transport: "webrtc",
      execution_identity: {
        version: "v1",
        profile_id: "example.device.open-room.v1",
      },
    });
  });

  it("refuses to redirect a strict open through options before any RPC", async () => {
    const { handle, calls } = createMockRuntime();
    for (const identity of ["identity:other", "", null, undefined]) {
      await assert.rejects(
        handle.liveOpenTyped(
          "identity:robot",
          { profileId: OPENAI_GPT_LIVE_PUBLIC_CLIENT_CONTEXT_PROFILE_ID },
          { identity },
        ),
        /target identity/,
      );
    }
    assert.deepEqual(calls, []);
  });

  it("rejects invalid strict transports before any RPC", async () => {
    const { handle, calls } = createMockRuntime();
    for (const transport of ["websocket", "", null, false, undefined]) {
      await assert.rejects(
        handle.liveOpenTyped(
          "identity:robot",
          { profileId: "example.device.open-room.v1" },
          { transport },
        ),
        /transport/,
      );
    }
    assert.deepEqual(calls, []);
  });

  it("refuses execution identity before opening against an old gateway", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({
      contract_version: "0.6.0",
      methods: ["meta/live/open"],
      loaded_modules: [],
    }));

    await assert.rejects(
      handle.liveOpenTyped("identity:robot", {
        profileId: "example.device.open-room.v1",
      }),
      CapabilityUnavailableError,
    );
    assert.deepEqual(calls.map((call) => call.method), ["meta/capabilities"]);
  });

  it("rejects catalog and Responses bridge overrides before strict open", async () => {
    for (const [field, value] of [
      ["execution_mode", "responses"],
      ["profile_id", "gpt-live-function-bridge-v1"],
      ["responses_model", "gpt-5.5"],
      ["responses_tools", []],
      ["responses_instructions", "delegate"],
      ["auth_binding", { realm: "example", binding: "other" }],
      ["self_hosted_server_id", "server"],
      ["provider_params", {}],
      ["tools", []],
      ["instructions", "delegate"],
    ] as const) {
      const { handle, calls } = createMockRuntime();
      await assert.rejects(
        handle.liveOpenTyped(
          "identity:robot",
          {
            profileId: "example.device.open-room.v1",
          },
          { [field]: value },
        ),
        (error: unknown) => {
          assert.match(
            String(error),
            /experimental live\/open does not accept/,
            `expected ${field} to be rejected before capability discovery`,
          );
          return true;
        },
      );
      assert.deepEqual(calls, []);
    }
  });

  it("refuses a strict open response missing canonical target identity", async () => {
    const { handle, setResponse } = createMockRuntime();
    setResponse((method) => method === "meta/capabilities" ? {
      contract_version: "0.6.0",
      methods: ["meta/live/open"],
      loaded_modules: [],
      feature_capabilities: ["live.execution_identity.v1"],
    } : ({
      channel_id: "ch-typed",
      transport: { transport: "webrtc", token: "t", answer_method: "live/webrtc/answer" },
      capabilities: {
        audio_in: true, audio_out: true, text_in: true, text_out: true,
        image_in: false, video_in: false, transcript_supported: true,
        barge_in_supported: true, provider_native_resume: false,
      },
      continuity: { mode: "transcript_only" },
    }));
    await assert.rejects(
      handle.liveOpenTyped("caller-alias", {
        profileId: "example.device.open-room.v1",
      }),
      /unknown field|non-empty string/,
    );
  });

  it("answers the WebRTC bootstrap through the advertised method", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ answer_sdp: "v=0\r\nanswer" }));
    const answer = await handle.liveWebrtcAnswer(
      "chan-1",
      "token-1",
      "v=0\r\noffer",
    );
    assert.equal(answer, "v=0\r\nanswer");
    assert.deepEqual(calls[0], {
      method: "live/webrtc/answer",
      params: {
        channel_id: "chan-1",
        token: "token-1",
        offer_sdp: "v=0\r\noffer",
      },
    });
  });

  it("never falls back to an ordinary open when liveConnect lacks a profile", async () => {
    const { handle, calls } = createMockRuntime();
    await assert.rejects(
      // @ts-expect-error JavaScript callers may omit the required profile.
      handle.liveConnect("identity:robot", undefined, {
        async prepare() { return "offer"; },
        async acceptAnswer() {},
        async activate() {},
        async abort() {},
      }),
      /executionIdentity/,
    );
    assert.deepEqual(calls, []);
  });

  it("connects only after owner readiness, answer, and active authority", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    const events: string[] = [];
    setResponse((method) => {
      if (method === "meta/capabilities") return {
        contract_version: "0.6.0",
        methods: [],
        loaded_modules: [],
        feature_capabilities: [
          "live.execution_identity.v1",
          "live.execution.client_context.v1",
        ],
      };
      if (method === "meta/live/open") return {
        channel_id: "chan-1",
        target_identity: "identity:robot",
        execution_mode: "client_context",
        pending_receipt: "pending-receipt",
        transport: {
          transport: "webrtc",
          token: "token-1",
          answer_method: "live/webrtc/answer",
        },
        capabilities: {
          audio_in: true,
          audio_out: true,
          text_in: false,
          text_out: true,
          image_in: false,
          video_in: false,
          transcript_supported: true,
          barge_in_supported: true,
          provider_native_resume: false,
        },
        continuity: { mode: "transcript_only" },
      };
      if (method === "meta/live/playback_owner/register") return {
        channel_id: "chan-1",
        readiness_receipt: "ready-receipt",
      };
      if (method === "live/webrtc/answer") return { answer_sdp: "v=0\r\nanswer" };
      if (method === "meta/live/status") return {
        phase: "active",
        handle: {
          channel_id: "chan-1",
          target_identity: "identity:robot",
          execution_mode: "client_context",
          activation_receipt: "active-receipt",
        },
      };
      if (method === "meta/live/playback_owner/revoke") return {
        phase: "revoked",
      };
      throw new Error(`unexpected method ${method}`);
    });

    const active = await handle.liveConnect(
      "identity:robot",
      {
        profileId: OPENAI_GPT_LIVE_PUBLIC_CLIENT_CONTEXT_PROFILE_ID,
      },
      {
        async prepare(pending) {
          events.push(`prepare:${pending.pendingReceipt}`);
          return "v=0\r\noffer";
        },
        async acceptAnswer(answerSdp) {
          events.push(`answer:${answerSdp}`);
        },
        async activate(activated) {
          events.push(`activate:${activated.activationReceipt}`);
        },
        async abort() {
          events.push("abort");
        },
      },
      { activationPollIntervalMs: 0 },
    );

    assert.equal(active.activationReceipt, "active-receipt");
    assert.equal(active.pendingReceipt, "pending-receipt");
    assert.equal(active.readinessReceipt, "ready-receipt");
    assert.deepEqual(events, [
      "prepare:pending-receipt",
      "answer:v=0\r\nanswer",
      "activate:active-receipt",
    ]);
    assert.deepEqual(calls.map((call) => call.method), [
      "meta/capabilities",
      "meta/live/open",
      "meta/live/playback_owner/register",
      "live/webrtc/answer",
      "meta/live/status",
    ]);
    assert.deepEqual(calls[1].params, {
      identity: "identity:robot",
      transport: "webrtc",
      execution_identity: {
        version: "v1",
        profile_id: OPENAI_GPT_LIVE_PUBLIC_CLIENT_CONTEXT_PROFILE_ID,
      },
    });
    assert.deepEqual(calls[2].params, {
      identity: "identity:robot",
      channel_id: "chan-1",
      pending_receipt: "pending-receipt",
    });
    assert.equal(calls[3].params?.readiness_receipt, "ready-receipt");
    assert.deepEqual(calls[4].params, {
      identity: "identity:robot",
      channel_id: "chan-1",
      pending_receipt: "pending-receipt",
    });
    assert.equal((await active.ownerLost()).phase, "revoked");
    assert.equal(events.at(-1), "abort");
    assert.deepEqual(calls.at(-1), {
      method: "meta/live/playback_owner/revoke",
      params: {
        identity: "identity:robot",
        channel_id: "chan-1",
        pending_receipt: "pending-receipt",
        readiness_receipt: "ready-receipt",
        activation_receipt: "active-receipt",
      },
    });
  });

  it("aborts and closes the pending channel when owner authority is revoked", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    const events: string[] = [];
    const options = { activationPollIntervalMs: 0, transport: "webrtc", identity: "identity:robot" };
    setResponse((method) => {
      if (method === "meta/capabilities") return {
        contract_version: "0.6.0",
        methods: [],
        loaded_modules: [],
        feature_capabilities: [
          "live.execution_identity.v1",
          "live.execution.function_bridge.v1",
        ],
      };
      if (method === "meta/live/open") return {
        channel_id: "chan-1",
        target_identity: "identity:robot",
        execution_mode: "function_bridge",
        pending_receipt: "pending-receipt",
        transport: {
          transport: "webrtc",
          token: "token-1",
          answer_method: "live/webrtc/answer",
        },
        capabilities: {
          audio_in: true,
          audio_out: true,
          text_in: false,
          text_out: true,
          image_in: false,
          video_in: false,
          transcript_supported: true,
          barge_in_supported: true,
          provider_native_resume: false,
        },
        continuity: { mode: "transcript_only" },
      };
      if (method === "meta/live/playback_owner/register") return {
        channel_id: "chan-1",
        readiness_receipt: "ready-receipt",
      };
      if (method === "live/webrtc/answer") return { answer_sdp: "v=0\r\nanswer" };
      if (method === "meta/live/status") return { phase: "revoked" };
      if (method === "meta/live/close") return { closed: true };
      throw new Error(`unexpected method ${method}`);
    });

    await assert.rejects(
      handle.liveConnect(
        "identity:robot",
        {
          profileId: "example.device.open-room.v1",
        },
        {
          async prepare() {
            events.push("prepare");
            return "v=0\r\noffer";
          },
          async acceptAnswer() {
            events.push("answer");
          },
          async activate() {
            events.push("activate");
          },
          async abort() {
            events.push("abort");
          },
        },
        options,
      ),
      /revoked before activation/,
    );

    assert.equal(calls[1].params?.identity, "identity:robot");
    assert.equal(calls[1].params?.transport, "webrtc");
    assert.deepEqual(events, ["prepare", "answer", "abort"]);
    assert.deepEqual(calls.map((call) => call.method), [
      "meta/capabilities",
      "meta/live/open",
      "meta/live/playback_owner/register",
      "live/webrtc/answer",
      "meta/live/status",
      "meta/live/close",
    ]);
    assert.deepEqual(calls.at(-1)?.params, {
      identity: "identity:robot",
      channel_id: "chan-1",
      pending_receipt: "pending-receipt",
    });
  });

  it("rejects pending handles before active provider operations", async () => {
    const { handle, calls } = createMockRuntime();
    const pending = {
      channelId: "chan-1",
      targetIdentity: "identity:robot",
      executionMode: "function_bridge" as const,
      pendingReceipt: "pending-receipt",
      transport: {
        transport: "webrtc" as const,
        token: "token-1",
        answerMethod: "live/webrtc/answer",
      },
      capabilities: {
        audioIn: true,
        audioOut: true,
        textIn: false,
        textOut: true,
        imageIn: false,
        videoIn: false,
        transcriptSupported: true,
        bargeInSupported: true,
        providerNativeResume: false,
      },
      continuity: { mode: "transcript_only" as const },
    };
    await assert.rejects(
      handle.liveInterruptActive(pending as never),
      /activationReceipt must be a non-empty string/,
    );
    assert.deepEqual(calls, []);
  });

  it("pulls replacement signaling under active channel authority", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ required: false }));
    const active = {
      channelId: "chan-1",
      targetIdentity: "identity:robot",
      executionMode: "function_bridge" as const,
      activationReceipt: "active-receipt",
    };
    const result = await handle.liveReplacementRequired(active);
    assert.deepEqual(result, { required: false });
    assert.deepEqual(calls[0], {
      method: "meta/live/replacement_required",
      params: {
        identity: "identity:robot",
        channel_id: "chan-1",
        activation_receipt: "active-receipt",
      },
    });
  });

  it("reports playback completion without caller interaction identity", async () => {
    const { handle, calls, setResponse } = createMockRuntime();
    setResponse(() => ({ status: "completed" }));
    const active = {
      channelId: "chan-1",
      targetIdentity: "identity:robot",
      executionMode: "function_bridge" as const,
      activationReceipt: "active-receipt",
    };
    const result = await handle.livePlaybackComplete(active, {
      channelId: "chan-1",
      outputId: "opaque-output-1",
      contentIndex: 0,
    });
    assert.deepEqual(result, { status: "completed" });
    assert.deepEqual(calls[0], {
      method: "meta/live/playback_complete",
      params: {
        identity: "identity:robot",
        channel_id: "chan-1",
        activation_receipt: "active-receipt",
        output_id: "opaque-output-1",
      },
    });
  });

  it("streams an acknowledged output to playback completion and closes on teardown", async () => {
    const { rt, handle, calls, setResponse } = createMockRuntime();
    setResponse((method) => method === "meta/live/playback_complete"
      ? { status: "completed" }
      : { status: "closed" });
    const active = {
      channelId: "chan-1",
      targetIdentity: "identity:robot",
      executionMode: "function_bridge" as const,
      activationReceipt: "active-receipt",
    };
    const outputs = handle.liveOutputs(active, { capacity: 1 });
    const nextOutput = outputs.next();
    await Promise.resolve();

    const accepted = await (rt as any)._dispatcher.handleCallback(
      "meta/live/assistant_output_available",
      {
        channel_id: "chan-1",
        output_id: "opaque-output-1",
        content_index: 0,
      },
    );
    assert.deepEqual(accepted, { accepted: true });
    const output = await nextOutput;
    assert.equal(output.done, false);
    assert.equal(output.value?.outputId, "opaque-output-1");
    assert.deepEqual(
      await handle.livePlaybackComplete(active, output.value!),
      { status: "completed" },
    );
    await outputs.return();

    assert.deepEqual(calls, [
      {
        method: "meta/live/playback_complete",
        params: {
          identity: "identity:robot",
          channel_id: "chan-1",
          activation_receipt: "active-receipt",
          output_id: "opaque-output-1",
        },
      },
      {
        method: "meta/live/close",
        params: {
          identity: "identity:robot",
          channel_id: "chan-1",
          activation_receipt: "active-receipt",
        },
      },
    ]);
  });

  it("rejects output queue overflow and consumer teardown", async () => {
    const { rt, handle, setResponse } = createMockRuntime();
    setResponse(() => ({ status: "closed" }));
    const outputs = handle.liveOutputs({
      channelId: "chan-1",
      targetIdentity: "identity:robot",
      executionMode: "function_bridge",
      activationReceipt: "active-receipt",
    }, { capacity: 1 });
    const first = outputs.next();
    await Promise.resolve();
    const dispatch = (outputId: string) => (rt as any)._dispatcher.handleCallback(
      "meta/live/assistant_output_available",
      {
        channel_id: "chan-1",
        output_id: outputId,
        content_index: 0,
      },
    );

    await dispatch("opaque-output-1");
    await first;
    await dispatch("opaque-output-2");
    await assert.rejects(
      dispatch("opaque-output-3"),
      /live output consumer queue is full/,
    );
    await outputs.return();
    await assert.rejects(
      dispatch("opaque-output-4"),
      /no live output consumer registered/,
    );
  });
});
