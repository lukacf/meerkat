import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";

import {
  normalizeConsoleInteractionRejectedError,
  normalizeActivityFilterPreset,
  normalizeExperienceSectionMeta,
  normalizeGatingActionRequest,
  normalizeGatingActionResult,
  normalizeGatingAuditEntry,
  normalizeIdentityInspectViewState,
  normalizeIdentitySessionRepair,
  normalizeIdentityStatusRow,
  identityStateLabel,
  normalizeReplayUnavailableError,
  normalizeResponsePhase,
  normalizeRoutingSectionView,
  normalizeSidebarWatchFields,
  normalizeToolCallAccumulatorState,
  normalizeUnobservedFacts,
  consoleMobStatus,
} from "./control-plane";
import { normalizeConsoleSidebarViewState } from "./sidebar";

// Dual-runner: meta's console gates bundle this file with esbuild and run it
// under `node --test`; an embedding desktop app picks it up with vitest
// (globals enabled). Resolve the registrar for whichever runner is active.
type TestFn = (name: string, fn: () => void | Promise<void>) => void;
const nodeTestModule = "node:test";
const test: TestFn = process.env.VITEST
  ? ((globalThis as Record<string, unknown>).test as TestFn)
  : ((await import(/* @vite-ignore */ nodeTestModule)).default as unknown as TestFn);

test("normalizeExperienceSectionMeta keeps valid poll and stream metadata", () => {
  assert.deepEqual(
    normalizeExperienceSectionMeta({
      schema_version: "1",
      refresh: { mode: "stream", topic: "identity:luka", update_semantics: "append" },
      capabilities: ["inspect", " inspect ", "", null],
    }),
    {
      schema_version: "1",
      refresh: { mode: "stream", topic: "identity:luka", update_semantics: "append" },
      capabilities: ["inspect"],
    },
  );

  assert.equal(
    normalizeExperienceSectionMeta({
      schema_version: "1",
      refresh: { mode: "poll", interval_ms: 0 },
    }),
    null,
  );
});

test("normalizeIdentityStatusRow and response phase trim data without inventing fields", () => {
  assert.deepEqual(
    normalizeIdentityStatusRow({
      identity: " identity:luka ",
      display_name: " Luka ",
      role: " operator ",
      state: " active ",
      addressability: "addressable",
      labels: { team: " console ", empty: "   ", " ": "ignored" },
      generation: 4,
    }),
    {
      identity: "identity:luka",
      display_name: "Luka",
      role: "operator",
      state: "active",
      addressability: "addressable",
      labels: { team: "console" },
      generation: 4,
    },
  );

  assert.equal(normalizeResponsePhase("tool-executing"), "tool-executing");
  assert.equal(normalizeResponsePhase("thinking"), null);
});

test("status labels keep the last trimmed value and own keys on every refresh", () => {
  const labels = { " team": "first", " __proto__ ": " value ", team: " last ", empty: " ", number: 1 };
  const input = { identity: "worker", state: "running", addressability: "addressable", labels };
  const first = normalizeIdentityStatusRow(input)!;
  assert.deepEqual(first.labels, { team: "last", ["__proto__"]: "value" });
  assert.equal(Object.getPrototypeOf(first.labels), Object.prototype);
  labels.team = "changed";
  const second = normalizeIdentityStatusRow(input)!;
  assert.equal(first.labels.team, "last");
  assert.equal(second.labels.team, "changed");
  assert.equal(labels[" team"], "first");
});

test("status refresh keeps optional key order and drops fields that become invalid", () => {
  const input = {
    identity: "worker", state: "running", addressability: "internal_only",
    display_name: "Worker", role: "lead", generation: 0, progress: {},
    session_repair: { session_id: "s", hold: "hold", diagnose_command: "check", apply_command: "repair" },
    unobserved: { reason: "refresh_pending" }, last_activity_ms: 0,
  };
  const required = ["identity", "state", "addressability", "labels"];
  assert.deepEqual(Object.keys(normalizeIdentityStatusRow(input)!), [
    ...required, "display_name", "role", "generation", "progress", "session_repair", "unobserved", "last_activity_ms",
  ]);
  const next = normalizeIdentityStatusRow({
    ...input, display_name: 1, role: " ", generation: Infinity, progress: false,
    session_repair: {}, unobserved: { reason: " " }, last_activity_ms: -1,
  });
  assert.deepEqual(Object.keys(next!), required);
});

test("normalizeIdentityStatusRow keeps an advisory last activity time and drops a malformed one", () => {
  const row = (last_activity_ms: unknown) => normalizeIdentityStatusRow({
    identity: "router:main",
    state: "active",
    addressability: "addressable",
    last_activity_ms,
  });

  assert.equal(row(1_700_000_000_000)?.last_activity_ms, 1_700_000_000_000);
  for (const malformed of [undefined, null, -1, Number.NaN, "1700000000000"]) {
    assert.equal(row(malformed) !== null && "last_activity_ms" in row(malformed)!, false, String(malformed));
  }
});

test("normalizeIdentityStatusRow carries the machine-owned progress projection", () => {
  const row = normalizeIdentityStatusRow({
    identity: "domain:network",
    state: "active",
    addressability: "addressable",
    labels: {},
    progress: {
      run_state: "run_open",
      in_flight_work: 2,
      last_progress_at_ms: 1752300000000,
      last_progress_event: "execution_advanced",
      health: "degraded",
    },
  });
  assert.deepEqual(row?.progress, {
    run_state: "run_open",
    in_flight_work: 2,
    last_progress_at_ms: 1752300000000,
    last_progress_event: "execution_advanced",
    health: "degraded",
  });

  // Absent on older gateways: no invented field.
  const bare = normalizeIdentityStatusRow({
    identity: "domain:network",
    state: "active",
    addressability: "addressable",
    labels: {},
  });
  assert.equal(bare && "progress" in bare, false);

  // Open vocabulary + partial shapes degrade to defaults, never null out the row.
  const partial = normalizeIdentityStatusRow({
    identity: "domain:network",
    state: "active",
    addressability: "addressable",
    labels: {},
    progress: { health: "quantum" },
  });
  assert.equal(partial?.progress?.health, "quantum");
  assert.equal(partial?.progress?.run_state, "unknown");
  assert.equal(partial?.progress?.in_flight_work, 0);
});

test("normalize sidebar watch fields and filter presets preserves the phase-0 contract", () => {
  assert.deepEqual(
    normalizeSidebarWatchFields({
      watched: true,
      alertLevel: "elevated",
      degraded: true,
      degradedReason: " lease_expired ",
    }),
    {
      watched: true,
      alertLevel: "elevated",
      degraded: true,
      degradedReason: "lease_expired",
    },
  );

  assert.deepEqual(
    normalizeActivityFilterPreset({
      id: " watched-critical ",
      label: " Critical ",
      watchedOnly: true,
      alertLevels: ["critical", "invalid", "critical"],
      eventTypeFilter: ["tool_call", "", "tool_call", "interaction_failed"],
    }),
    {
      id: "watched-critical",
      label: "Critical",
      watchedOnly: true,
      alertLevels: ["critical"],
      eventTypeFilter: ["tool_call", "interaction_failed"],
    },
  );
});

test("sidebar normalization preserves warning tone and watch fields", () => {
  const viewState = normalizeConsoleSidebarViewState({
    blocks: [
      {
        id: "agents",
        kind: "list",
        sections: [
          {
            id: "operators",
            title: "Operators",
            items: [
              {
                id: "identity:luka",
                title: "Luka",
                watched: true,
                alertLevel: "elevated",
                degraded: true,
                degradedReason: "lease_expired",
                meta: [{ id: "status", label: "elevated", tone: "warning" }],
              },
            ],
          },
        ],
      },
    ],
  });

  const item = viewState.blocks[0]?.sections?.[0]?.items?.[0];
  assert.equal(item?.watched, true);
  assert.equal(item?.alertLevel, "elevated");
  assert.equal(item?.degraded, true);
  assert.equal(item?.degradedReason, "lease_expired");
  assert.equal(item?.meta?.[0]?.tone, "warning");
});

test("normalize inspect views and typed console errors", () => {
  assert.deepEqual(
    normalizeIdentityInspectViewState({
      identity: " identity:luka ",
      display_name: " Luka ",
      role: "operator",
      state: "running",
      addressability: "addressable",
      labels: { role: " primary " },
      continuity: {
        generation: 4,
        session_id: " session-1 ",
        agent_runtime_id: " runtime-1 ",
      },
      topology_peers: [" peer-a ", "", "peer-b"],
      is_final: false,
    }),
    {
      identity: "identity:luka",
      display_name: "Luka",
      role: "operator",
      state: "running",
      addressability: "addressable",
      labels: { role: "primary" },
      continuity: {
        generation: 4,
        session_id: "session-1",
        agent_runtime_id: "runtime-1",
      },
      topology_peers: ["peer-a", "peer-b"],
      is_final: false,
    },
  );

  assert.deepEqual(
    normalizeReplayUnavailableError({
      error: "replay_unavailable",
      stream: "identity",
      requested_last_event_id: "evt-1",
      latest_event_id: "evt-99",
    }),
    {
      error: "replay_unavailable",
      stream: "identity",
      requested_last_event_id: "evt-1",
      latest_event_id: "evt-99",
    },
  );

  assert.deepEqual(
    normalizeReplayUnavailableError({
      error: "replay_unavailable",
      requested_cursor: "console:1",
      latest_cursor: "console:99",
    }),
    {
      error: "replay_unavailable",
      stream: "timeline",
      requested_last_event_id: "console:1",
      latest_event_id: "console:99",
    },
  );

  assert.deepEqual(
    normalizeReplayUnavailableError({
      type: "replay_unavailable",
      requested_cursor: "lagged:10",
      latest_cursor: "console:99",
    }),
    {
      error: "replay_unavailable",
      stream: "timeline",
      requested_last_event_id: "lagged:10",
      latest_event_id: "console:99",
    },
  );

  assert.equal(
    normalizeReplayUnavailableError({
      error: "replay_unavailable",
      requested_cursor: "bad",
    }),
    null,
  );
  assert.equal(
    normalizeReplayUnavailableError({
      error: "replay_unavailable",
      latest_cursor: "console:99",
    }),
    null,
  );
  assert.equal(normalizeReplayUnavailableError({ error: "replay_unavailable" }), null);

  assert.deepEqual(
    normalizeConsoleInteractionRejectedError({
      code: -32002,
      message: " identity not addressable ",
    }),
    {
      code: -32002,
      message: "identity not addressable",
    },
  );
});

test("gating audit classifies only exact owner evaluation allowances", () => {
  for (const outcome of ["allowed", "allowed_with_audit"]) {
    assert.equal(normalizeGatingAuditEntry({ event_type: "evaluated", outcome }).automaticAllowance, true);
  }
  for (const value of [
    { event_type: "automation_failed", outcome: "allowed" },
    { event_type: "approval_decided", outcome: "allowed" },
    { event_type: " evaluated ", outcome: "allowed" },
    { event_type: "evaluated", outcome: " allowed " },
    { event_type: "evaluated", outcome: "pending_approval" },
    { decision: "auto_approve" },
    null,
    [],
  ]) {
    assert.equal(normalizeGatingAuditEntry(value).automaticAllowance, false);
  }
});

test("gating audit preserves owner tiers and marks other values unknown", () => {
  for (const risk_tier of ["r0", "r1", "r2", "r3"]) {
    assert.equal(normalizeGatingAuditEntry({ risk_tier }).riskTier, risk_tier);
  }
  for (const risk_tier of ["low", "high", "r4", "R2", 2, undefined]) {
    assert.equal(normalizeGatingAuditEntry({ risk_tier }).riskTier, "unknown");
  }
  assert.equal(normalizeGatingAuditEntry({ risk_tier: "r4" }).recordedRiskTier, "r4");
});

test("gating audit distinguishes actor from approver and reads the recorded detail decision", () => {
  const record = normalizeGatingAuditEntry({
    audit_id: "audit-1", pending_id: "pending-1", action_id: "action-1", actor_id: "requesting-agent",
    event_type: "rejection_decided", risk_tier: "r3", outcome: "safe_draft",
    decision: "approve", actor: "wrong-actor",
    detail: { decision: "reject", approver_id: "human" },
  });
  assert.equal(record.auditId, "audit-1");
  assert.equal(record.pendingId, "pending-1");
  assert.equal(record.actorId, "requesting-agent");
  assert.equal(record.approverId, "human");
  assert.equal(record.decision, "reject");
  assert.equal(record.outcome, "safe_draft");
  assert.equal(normalizeGatingAuditEntry({ decision: "approve", detail: null }).decision, undefined);
  assert.equal(normalizeGatingAuditEntry({ outcome: "future_outcome", detail: { decision: "future_decision" } }).decision, "future_decision");
  assert.equal(normalizeGatingAuditEntry(null).riskTier, "unknown");
});

test("gating audit reads the decider, the binding and the assurance a decision recorded", () => {
  const record = normalizeGatingAuditEntry({
    event_type: "approval_decided", risk_tier: "r3", outcome: "allowed",
    detail: {
      decision: "approve", approver_id: "release-manager", deciding_principal: " alice@example.test ",
      approver_binding: "held", deciding_assurance: "person_authenticated",
    },
  });
  assert.equal(record.decidingPrincipal, "alice@example.test");
  assert.equal(record.approverId, "release-manager");
  assert.equal(record.approverBinding, "held");
  assert.equal(record.deciderAssurance, "person_authenticated");
  const unnamed = normalizeGatingAuditEntry({ detail: { decision: "approve", approver_id: "human", deciding_principal: null } });
  assert.equal(unnamed.decidingPrincipal, undefined);
  assert.equal(unnamed.approverBinding, undefined);
  assert.equal(unnamed.deciderAssurance, undefined);
});

test("normalize gating and routing payloads for the shared control-plane contract", () => {
  // A console decision names no approver: one a caller supplies is dropped,
  // since the gateway decides as the signed-in person.
  assert.deepEqual(
    normalizeGatingActionRequest({
      pending_id: " pending-1 ",
      approver_id: " approver-1 ",
      decision: "escalate",
      reason: " needs higher approval ",
    }),
    {
      pending_id: "pending-1",
      decision: "escalate",
      reason: "needs higher approval",
    },
  );
  assert.equal(normalizeGatingActionRequest({ pending_id: "pending-1", decision: "approve" })?.pending_id, "pending-1");

  assert.deepEqual(
    normalizeGatingActionResult({
      pending_id: "pending-1",
      action_id: "action-1",
      approver_id: "approver-1",
      decision: "escalate",
      outcome: "pending_approval",
      decided_at_ms: 1717171717,
      next_pending_id: " pending-2 ",
    }),
    {
      pending_id: "pending-1",
      action_id: "action-1",
      approver_id: "approver-1",
      decision: "escalate",
      outcome: "pending_approval",
      decided_at_ms: 1717171717,
      next_pending_id: "pending-2",
    },
  );

  assert.deepEqual(
    normalizeRoutingSectionView({
      routes: [
        {
          route_key: " route:1 ",
          recipient: " ops ",
          sink: "slack",
          target_module: "routing",
          channel: " approvals ",
        },
      ],
      deliveries: [
        {
          delivery_id: " delivery-1 ",
          route_id: " route-1 ",
          recipient: "ops",
          sink: "slack",
          target_module: "routing",
          receipt_contract: "adapter_receipt_v1",
          status: "sent",
          first_attempt_ms: 1,
          final_attempt_ms: 2,
          attempts: [
            { attempt: 1, status: "sent", backoff_ms: 0 },
          ],
        },
      ],
    }),
    {
      routes: [
        {
          route_key: "route:1",
          recipient: "ops",
          sink: "slack",
          target_module: "routing",
          channel: "approvals",
        },
      ],
      deliveries: [
        {
          delivery_id: "delivery-1",
          route_id: "route-1",
          recipient: "ops",
          sink: "slack",
          target_module: "routing",
          receipt_contract: "adapter_receipt_v1",
          status: "sent",
          first_attempt_ms: 1,
          final_attempt_ms: 2,
          attempts: [
            { attempt: 1, status: "sent", backoff_ms: 0 },
          ],
        },
      ],
    },
  );
});

test("routing never presents legacy or unsupported delivery attempts as acceptance", () => {
  const wire = {
    delivery_id: "d", route_id: "r", recipient: "ops", sink: "mail",
    target_module: "delivery", first_attempt_ms: 1, final_attempt_ms: 1,
    status: "sent", attempts: [{ status: "sent", attempt: 1, backoff_ms: 0 }],
    sink_adapter: "webhook",
  };
  const view = normalizeRoutingSectionView({
    deliveries: [
      wire,
      { ...wire, receipt_contract: "other" },
      { ...wire, receipt_contract: "adapter_receipt_v1", status: "failed" },
      { ...wire, receipt_contract: "adapter_receipt_v1" },
    ],
  });
  assert.deepEqual(view?.deliveries.map((row) => row.status), [
    "unconfirmed", "unconfirmed", "unconfirmed", "sent",
  ]);
  for (const row of view!.deliveries.slice(0, 3)) {
    assert.deepEqual(row.attempts, []);
    assert.equal(row.sink_adapter, undefined);
  }
  assert.deepEqual(normalizeRoutingSectionView(view), view);
});

test("normalize tool-call accumulator state for pending and out-of-order results", () => {
  assert.deepEqual(
    normalizeToolCallAccumulatorState({
      timeoutMs: 60000,
      toolCalls: {
        " tool-1 ": {
          type: "tool-call",
          name: "search",
          arguments: " {\"q\":\"test\"} ",
          status: "pending",
        },
      },
      pendingResults: {
        " tool-2 ": " result before call ",
      },
    }),
    {
      timeoutMs: 60000,
      toolCalls: {
        "tool-1": {
          type: "tool-call",
          toolCallId: "tool-1",
          name: "search",
          arguments: "{\"q\":\"test\"}",
          status: "pending",
        },
      },
      pendingResults: {
        "tool-2": "result before call",
      },
    },
  );
});

test("session_repair hold rides the status row and the inspect view and wins the state label", () => {
  const hold = {
    session_id: " 01a000bb-b69e-7570-933d-ffd5d61d51ee ",
    hold: "audited_endpoint_divergence",
    diagnose_command:
      "rkat --state-root /srv/state --realm meta session repair-wholeblob 01a000bb-b69e-7570-933d-ffd5d61d51ee --json",
    apply_command:
      "rkat --state-root /srv/state --realm meta session repair-wholeblob 01a000bb-b69e-7570-933d-ffd5d61d51ee --apply --json",
    detail: "session needs the sanctioned audited-endpoint repair",
  };
  const row = normalizeIdentityStatusRow({
    identity: "domain:security",
    state: "broken",
    addressability: "addressable",
    labels: {},
    session_repair: hold,
  });
  assert.equal(row?.session_repair?.session_id, "01a000bb-b69e-7570-933d-ffd5d61d51ee");
  assert.equal(row?.session_repair?.hold, "audited_endpoint_divergence");
  assert.equal(identityStateLabel(row!), "needs repair");

  const inspect = normalizeIdentityInspectViewState({
    identity: "domain:security",
    state: "broken",
    addressability: "addressable",
    labels: {},
    continuity: {},
    session_repair: hold,
  });
  assert.equal(inspect?.session_repair?.apply_command, hold.apply_command);
  assert.equal(inspect?.session_repair?.diagnose_command, hold.diagnose_command);
  assert.equal(identityStateLabel(inspect!), "needs repair");

  // A Broken member without the hold keeps its raw state; a hold missing one
  // of the two commands is not a hold.
  assert.equal(
    identityStateLabel(normalizeIdentityStatusRow({ identity: "x", state: "broken", addressability: "addressable", labels: {} })!),
    "broken",
  );
  assert.equal(normalizeIdentitySessionRepair({ ...hold, apply_command: "" }), null);
  assert.equal(normalizeIdentitySessionRepair(null), null);
});

// 0.9.4: Meta keeps no continuity copy and holds no leases, so the identity
// rows lost checkpoint_version, continuity_health, lease_healthy and lease.
// A 0.9.4 gateway first sends them as JSON null and later not at all; a 0.9.3
// gateway still sends values. The mirror reads all three shapes the same way.
const DEAD_IDENTITY_KEYS = ["checkpoint_version", "continuity_health", "lease_healthy", "lease"];
const STATUS_ROW = {
  identity: "identity:luka",
  state: "active",
  addressability: "addressable",
  labels: {},
  generation: 4,
};
const DEAD_KEY_SHAPES: Array<[string, Record<string, unknown>]> = [
  ["null", { checkpoint_version: null, continuity_health: null, lease_healthy: null, lease: null }],
  ["absent", {}],
  [
    "0.9.3 values",
    {
      checkpoint_version: 8,
      continuity_health: { store_reachable: true },
      lease_healthy: true,
      lease: { fencing_token: 12, ttl_remaining_ms: 9000, healthy: true },
    },
  ],
];

for (const [shape, deadKeys] of DEAD_KEY_SHAPES) {
  test(`identity status row reads the removed keys sent as ${shape}`, () => {
    const row = normalizeIdentityStatusRow({ ...STATUS_ROW, ...deadKeys });
    assert.deepEqual(row, STATUS_ROW);
  });

  test(`identity inspect view reads the removed keys sent as ${shape}`, () => {
    const continuityDead = shape === "absent" ? {} : { checkpoint_version: deadKeys.checkpoint_version };
    const view = normalizeIdentityInspectViewState({
      ...STATUS_ROW,
      ...deadKeys,
      continuity: { generation: 4, session_id: "s-1", agent_runtime_id: "rt-1", ...continuityDead },
    });
    assert.deepEqual(view, {
      ...STATUS_ROW,
      continuity: { generation: 4, session_id: "s-1", agent_runtime_id: "rt-1" },
    });
  });
}

test("no console source names a removed identity key", () => {
  const root = path.basename(process.cwd()) === "console"
    ? path.resolve(process.cwd(), "..")
    : process.cwd();
  const sourceDirs = [
    ...fs.readdirSync(path.join(root, "packages"), { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => path.join(root, "packages", entry.name, "src")),
    path.join(root, "console", "src"),
  ].filter((dir) => fs.existsSync(dir));
  assert.ok(sourceDirs.length >= 3, `found only ${sourceDirs.join(", ")}`);
  const sourceFiles = (dir: string): string[] =>
    fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const fullPath = path.join(dir, entry.name);
      if (entry.isDirectory()) return sourceFiles(fullPath);
      return /\.(ts|tsx)$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [fullPath] : [];
    });
  // The removed identity fields, and the vocabulary of the removed
  // continuity store and lease provider.
  const removed = new RegExp(
    `\\b(${DEAD_IDENTITY_KEYS.filter((key) => key !== "lease").join("|")}|fencing_token|ttl_remaining_ms)\\b`
      + "|continuity[ _-]?store|lease[ _-]?provider|request[ _-]?continuity[ _-]?repair|checkpoint[ _-]?version",
    "i",
  );
  const hits = sourceDirs.flatMap(sourceFiles).flatMap((file) =>
    fs.readFileSync(file, "utf8").split("\n").flatMap((line, index) =>
      removed.test(line) ? [`${path.relative(root, file)}:${index + 1}: ${line.trim()}`] : []));
  assert.deepEqual(hits, []);
});

test("normalizeIdentityStatusRow carries the unobserved marker of a pending row", () => {
  const row = normalizeIdentityStatusRow({
    identity: "voice-keeper",
    state: "unknown",
    addressability: "internal_only",
    labels: { agent_identity: "voice-keeper" },
    session_id: "successor-session",
    unobserved: {
      reason: "refresh_pending",
      fields: ["state", " role ", "", 7, "labels"],
    },
  });
  assert.deepEqual(row?.unobserved, {
    reason: "refresh_pending",
    fields: ["state", "role", "labels"],
  });
  assert.equal(row?.state, "unknown");

  assert.equal(normalizeUnobservedFacts(null), null);
  assert.equal(normalizeUnobservedFacts({ fields: ["state"] }), null, "a reason is required");
  assert.deepEqual(
    normalizeUnobservedFacts({ reason: "not_observed" }),
    { reason: "not_observed", fields: [] },
    "an unrecognized reason is kept, not dropped",
  );
  assert.equal(
    normalizeIdentityStatusRow({
      identity: "voice-keeper",
      state: "active",
      addressability: "addressable",
      labels: {},
    })?.unobserved,
    undefined,
    "an observed row carries no marker",
  );
});

test("consoleMobStatus is running or stopped only on an observed answer", () => {
  assert.equal(consoleMobStatus({ running: true }), "running");
  assert.equal(consoleMobStatus({ running: false }), "stopped");
  assert.equal(consoleMobStatus({ running: null }), "unknown", "null is no answer");
  assert.equal(consoleMobStatus({}), "unknown", "absence is no answer either");
  assert.equal(consoleMobStatus(undefined), "unknown");
  assert.equal(
    consoleMobStatus({
      running: null,
      unobserved: { reason: "not_observed", fields: ["running"] },
    }),
    "unknown",
  );
  assert.equal(
    consoleMobStatus({
      running: false,
      unobserved: { reason: "not_observed", fields: ["running"] },
    }),
    "unknown",
    "a marker naming running outranks any value beside it",
  );
  assert.equal(
    consoleMobStatus({
      running: true,
      unobserved: { reason: "refresh_pending", fields: ["state"] },
    }),
    "running",
    "a marker on other facts leaves running answered",
  );
});

test("status labels remain own data properties after trimming and resolving collisions", () => {
  const labels = Object.freeze(JSON.parse(
    '{" team ":" East "," __proto__ ":"one","team":"West","constructor":" A ","__proto__":" two ","empty":" ","ignored":false}',
  ));
  const row = normalizeIdentityStatusRow({ identity: "a", state: "running", addressability: "addressable", labels });
  assert.ok(row);
  assert.equal(Object.getPrototypeOf(row.labels), Object.prototype);
  assert.deepEqual(Object.entries(row.labels), [["team", "West"], ["__proto__", "two"], ["constructor", "A"]]);
  assert.deepEqual(Object.getOwnPropertyDescriptor(row.labels, "__proto__"), {
    value: "two", writable: true, enumerable: true, configurable: true,
  });
});
