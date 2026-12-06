import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  accessSync, constants, cpSync, existsSync, mkdtempSync, mkdirSync, realpathSync,
  rmSync, statSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { Meta, PersistentTransport } from "@rkat/meta-sdk";
import type { DurableAgentSpec, GatewayTransportFactory } from "@rkat/meta-sdk";

const shouldRun =
  process.env.META_AGENT_MEMORY_REAL_API_SMOKE === "1";
const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");

function explicitGatewayBin(path: string): string {
  assert.ok(path.trim(), "META_RPC_GATEWAY_BIN must name an executable rpc_gateway file");
  const binary = realpathSync(path);
  assert.ok(statSync(binary).isFile(), "META_RPC_GATEWAY_BIN must name a file");
  accessSync(binary, constants.X_OK);
  return binary;
}

function resolveGatewayBin(): string {
  if (process.env.META_RPC_GATEWAY_BIN !== undefined) {
    return explicitGatewayBin(process.env.META_RPC_GATEWAY_BIN);
  }
  try {
    const output = execFileSync(
      join(repoRoot, "scripts", "repo-cargo"),
      ["--print-env", "CARGO_TARGET_DIR"],
      { cwd: repoRoot, encoding: "utf8" },
    );
    const targetDir = output
      .split(/\r?\n/)
      .find((line) => line.startsWith("CARGO_TARGET_DIR="))
      ?.slice("CARGO_TARGET_DIR=".length)
      .trim();
    if (targetDir) {
      return join(targetDir, "debug", "rpc_gateway");
    }
  } catch {
    // Fall back to Cargo's default target dir below; the build step will
    // produce a clearer failure if neither path contains the gateway binary.
  }
  return join(repoRoot, "target", "debug", "rpc_gateway");
}

async function consoleRpc(
  baseUrl: string,
  method: string,
  params: Record<string, unknown>,
): Promise<unknown> {
  const response = await fetch(`${baseUrl}/console/rpc`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: `${method}:${Date.now()}`,
      method,
      params,
    }),
  });
  const text = await response.text();
  assert.equal(response.ok, true, `${method} HTTP ${response.status}: ${text}`);
  const payload = JSON.parse(text) as {
    result?: unknown;
    error?: { code: number; message: string };
  };
  assert.equal(
    payload.error,
    undefined,
    payload.error && `${method} RPC ${payload.error.code}: ${payload.error.message}`,
  );
  return payload.result;
}

async function sendAndWaitForToken(
  baseUrl: string,
  idempotencyKey: string,
): Promise<string> {
  const send = await consoleRpc(baseUrl, "meta/console/send", {
    identity: "identity:memory-smoke",
    content: "Reply with only the secret smoke token from your persisted memory.",
    origin: "agent-memory-real-smoke",
    idempotency_key: idempotencyKey,
    handling_mode: "queue",
  });
  const accepted = send as { status?: string; interaction_id?: string; cursor?: string };
  assert.equal(accepted.status, "accepted");
  assert.ok(typeof accepted.interaction_id === "string" && accepted.interaction_id.length > 0);
  let after = accepted.cursor;
  const deadline = Date.now() + 180_000;
  do {
    const page = await consoleRpc(baseUrl, "meta/console/query_timeline", {
      identity: "identity:memory-smoke", mode: "since", after, limit: 80,
    }) as {
      frames: { kind?: string; source?: { kind?: string }; interaction_id?: string; payload?: { result?: unknown } }[];
      next_cursor?: string | null;
    };
    assert.ok(Array.isArray(page.frames), "expected a timeline page");
    for (const frame of page.frames) {
      if (frame.source?.kind !== "console_event" || frame.interaction_id !== accepted.interaction_id) continue;
      assert.notEqual(frame.kind, "interaction_failed", "the submitted interaction failed");
      if (frame.kind === "interaction_complete") {
        const result = frame.payload?.result;
        assert.ok(typeof result === "string", "expected the completed run's result text");
        return result;
      }
    }
    if (page.next_cursor && page.next_cursor !== after) {
      after = page.next_cursor;
    } else {
      await new Promise((resolve) => setTimeout(resolve, 2_000));
    }
  } while (Date.now() < deadline);
  throw new Error("no live completion for the submitted interaction");
}

// PersistentTransport snapshots process.env in its constructor; its `env`
// option only overlays that snapshot. Scope the replacement to that synchronous
// constructor, never to an await or another test's gateway.
function keylessTransport(root: string): GatewayTransportFactory {
  const env: NodeJS.ProcessEnv = {};
  for (const key of ["PATH", "SystemRoot", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH"]) {
    const value = process.env[key];
    if (value !== undefined) env[key] = value;
  }
  for (const key of ["HOME", "USERPROFILE", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"]) {
    const path = join(root, key.toLowerCase());
    mkdirSync(path);
    env[key] = path;
  }
  return ({ gatewayBin, timeoutMs }) => {
    const ambient = process.env;
    try {
      process.env = env;
      return new PersistentTransport(gatewayBin, { timeout: timeoutMs ?? 60_000 });
    } finally {
      process.env = ambient;
    }
  };
}

const candidateGateway = process.env.META_RPC_GATEWAY_BIN;
it("purges the SQLite revision returned by a successful record-ID forget", {
  skip: candidateGateway === undefined && "set META_RPC_GATEWAY_BIN to the candidate rpc_gateway",
  timeout: 90_000,
}, async () => {
  assert.ok(candidateGateway !== undefined, "a candidate gateway is required");
  const binary = explicitGatewayBin(candidateGateway);
  const root = mkdtempSync(join(tmpdir(), "meta-memory-receipt-"));
  const state = join(root, "state");
  const mob = join(root, "mob.toml");
  const identity = "identity:receipt";
  let runtime: Awaited<ReturnType<ReturnType<typeof Meta.builder>["build"]>> | undefined;
  try {
    writeFileSync(mob, `[mob]
id = "memory-receipt"

[profiles.reader]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.reader.tools]
comms = true
`);
    runtime = await Meta.builder()
      .gateway(binary)
      .gatewayTransport(keylessTransport(root))
      .mob(mob)
      .persistentState(state)
      .rosterProvider({
        async roster(): Promise<DurableAgentSpec[]> {
          return [{
            identity,
            profile: "reader",
            addressability: "addressable",
            displayName: null,
            labels: {},
            context: null,
            additionalInstructions: [],
            runtimeModeOverride: "turn_driven",
          }];
        },
      })
      .agentMemory({ selection: "always", maxEntries: 4 })
      .initDeadline(60_000)
      .build();
    const handle = runtime.mobHandle();
    const first = await handle.rememberAgentMemory(identity, { title: "First", body: "First revision." });
    assert.ok(statSync(join(state, "agent-memory", "default.sqlite3")).isFile());
    const edited = await handle.updateAgentMemory(identity, first.memoryId, { title: "Second", body: "Second revision." });
    assert.equal(edited.supersedes, first.memoryId);
    assert.equal(edited.recordId, first.memoryId);
    assert.notEqual(edited.memoryId, first.memoryId);
    const byRecord = { recordId: first.memoryId };
    const forgotten = await handle.forgetAgentMemory(identity, null, byRecord);
    assert.equal(forgotten.deleted, true);
    assert.equal(forgotten.recordId, first.memoryId);
    assert.equal(forgotten.memoryId, edited.memoryId);
    assert.equal((await handle.forgetAgentMemory(identity, null, byRecord)).deleted, false);
    const purged = await handle.purgeAgentMemory({ kind: "identity", key: identity }, forgotten.memoryId);
    assert.equal(purged.purged, true);
    assert.equal(purged.memoryId, edited.memoryId);
    assert.deepEqual([...purged.purgedIds].sort(), [first.memoryId, edited.memoryId].sort());
    assert.deepEqual(await handle.recallAgentMemory(identity, { selection: "always" }), []);
  } finally {
    await runtime?.shutdown();
    rmSync(root, { recursive: true, force: true });
  }
});

describe("agent memory real API smoke", { skip: !shouldRun }, () => {
  it("injects persisted identity memory into a real gateway-backed turn", { timeout: 240_000 }, async () => {
    assert.ok(
      process.env.OPENAI_API_KEY,
      "OPENAI_API_KEY is required when META_AGENT_MEMORY_REAL_API_SMOKE=1",
    );
    const root = mkdtempSync(join(tmpdir(), "mobkit-agent-memory-smoke-"));
    const configDir = join(root, "config");
    const stateWriteDir = join(root, "state-write");
    const stateRunDir = join(root, "state-run");
    mkdirSync(configDir, { recursive: true });
    mkdirSync(stateWriteDir, { recursive: true });
    mkdirSync(stateRunDir, { recursive: true });
    const gatewayBin = resolveGatewayBin();

    const mobToml = join(configDir, "mob.toml");
    writeFileSync(
      mobToml,
      `
[mob]
id = "agent-memory-smoke"

[skills.memory_smoke]
source = "inline"
content = "You are a terse smoke-test agent. Answer exactly what the user asks for."

[profiles.memory_smoke]
model = "${process.env.META_AGENT_MEMORY_SMOKE_MODEL ?? "gpt-5.5"}"
external_addressable = true
runtime_mode = "autonomous_host"
skills = ["memory_smoke"]
peer_description = "Single smoke-test identity."

[profiles.memory_smoke.tools]
builtins = true
comms = true
memory = false
`,
    );

    class SmokeRosterProvider {
      async roster(): Promise<DurableAgentSpec[]> {
        return [
          {
            identity: "identity:memory-smoke",
            profile: "memory_smoke",
            addressability: "addressable",
            displayName: null,
            labels: { topic: "smoke" },
            context: null,
            additionalInstructions: ["Keep answers to one line."],
            runtimeModeOverride: "autonomous_host",
          },
        ];
      }
    }

    let runtime: Awaited<ReturnType<ReturnType<typeof Meta.builder>["build"]>> | null = null;
    try {
      runtime = await Meta.builder()
        .mob(mobToml)
        .gateway(gatewayBin)
        .persistentState(stateWriteDir)
        .consoleAuthRequired(false)
        .rosterProvider(new SmokeRosterProvider())
        .agentMemory({
          selection: "always",
          maxEntries: 4,
          recallTimeoutMs: 5_000,
          recallFailurePolicy: "fail",
        })
        .gatewayTimeoutMs(180_000)
        .build();

      assert.ok(runtime.rustHttpBaseUrl, "gateway must expose HTTP console base URL");
      const status = await runtime.status("identity:memory-smoke");
      assert.equal(status.lifecycleState, "active");
      const token = `MEM-${randomBytes(8).toString("hex")}`;
      const expectedBody = `The secret smoke token is ${token}.`;
      const record = await runtime.mobHandle().rememberAgentMemory("identity:memory-smoke", {
        title: "Smoke token",
        body: expectedBody,
        tags: ["smoke"],
      });
      assert.equal(record.title, "Smoke token");
      assert.match(record.memoryId, /^mem-/);
      const recalled = await runtime.mobHandle().recallAgentMemory("identity:memory-smoke", {
        queryTerms: [token],
        selection: "contextual",
      });
      assert.equal(recalled.length, 1);
      assert.equal(recalled[0]!.body, expectedBody);
      const memoryDir = join(stateWriteDir, "agent-memory");
      assert.ok(statSync(join(memoryDir, "default.sqlite3")).isFile());
      assert.equal(existsSync(join(memoryDir, "default", "identity%3Amemory-smoke.md")), false);
      const firstReply = await sendAndWaitForToken(runtime.rustHttpBaseUrl, "agent-memory-real-smoke-active");
      assert.ok(firstReply.includes(token), "the writer's reply did not contain the stored token");
      await runtime.shutdown();
      const stopped = runtime.lastGatewayTermination();
      assert.equal(stopped?.state, "exited", "do not copy memory while its writer may still run");
      assert.equal(stopped?.exitCode, 0);
      assert.equal(stopped?.escalation, "none");
      runtime = null;

      // Carry the entire stopped memory directory, including SQLite sidecars.
      // Do not copy session history or the Console timeline: a reply observed
      // in the second gateway must not be a replay of the first one's reply.
      cpSync(memoryDir, join(stateRunDir, "agent-memory"), {
        recursive: true, errorOnExist: true, force: false,
      });

      runtime = await Meta.builder()
        .mob(mobToml)
        .gateway(gatewayBin)
        .persistentState(stateRunDir)
        .consoleAuthRequired(false)
        .rosterProvider(new SmokeRosterProvider())
        .agentMemory({
          selection: "always",
          maxEntries: 4,
          recallTimeoutMs: 5_000,
          recallFailurePolicy: "fail",
        })
        .gatewayTimeoutMs(180_000)
        .build();
      assert.ok(runtime.rustHttpBaseUrl, "gateway must expose HTTP console base URL");
      const runStatus = await runtime.status("identity:memory-smoke");
      assert.equal(runStatus.lifecycleState, "active");
      const restored = await runtime.mobHandle().recallAgentMemory("identity:memory-smoke", {
        selection: "always",
      });
      assert.deepEqual(restored.map(({ memoryId, body }) => [memoryId, body]), [
        [record.memoryId, expectedBody],
      ]);

      const restoredReply = await sendAndWaitForToken(runtime.rustHttpBaseUrl, "agent-memory-real-smoke-restart");
      assert.ok(restoredReply.includes(token), "the reopened gateway's reply did not contain the stored token");
      const forgotten = await runtime.mobHandle().forgetAgentMemory(
        "identity:memory-smoke",
        record.memoryId,
      );
      assert.equal(forgotten.memoryId, record.memoryId);
      assert.equal(forgotten.deleted, true);
      const afterForget = await runtime.mobHandle().recallAgentMemory("identity:memory-smoke", {
        selection: "always",
      });
      assert.equal(afterForget.length, 0);
      // Forget removes the record from recall, not necessarily from physical storage.
      assert.equal(existsSync(join(stateRunDir, "agent-memory", "default", "identity%3Amemory-smoke.md")), false);
    } finally {
      if (runtime) {
        await runtime.shutdown();
      }
      if (process.env.META_KEEP_AGENT_MEMORY_SMOKE !== "1") {
        rmSync(root, { recursive: true, force: true });
      }
    }
  });
});
