import { describe, expect, test } from "vitest";

import {
  BACKGROUND_JOB_TERMINAL_STATUSES,
  CONTENT_BLOCK_TYPES,
  IMAGE_SOURCES,
  TOOL_CONFIG_STATUS_KINDS,
  VIDEO_SOURCES,
  EXTERNAL_TOOL_DELTA_PHASES,
  SENDER_CONTENT_TAINTS,
  SYSTEM_NOTICE_DIRECTIONS,
  SYSTEM_NOTICE_KINDS,
  TOOL_CONFIG_CHANGE_DOMAINS,
  TOOL_CONFIG_CHANGE_OPERATIONS,
  reconcileRuntimeAppendFrames,
} from "./runtime-append-projection";
import type { ConsoleFrame } from "./runtime-types";
// The Core wire schema, generated from the Rust types the gateway serializes.
import WIRE_TYPES from "../../../../artifacts/schemas/wire-types.json";

// The notices below carry the wire shape Core writes: the tool_process_interrupted
// block holds the values Core's own serialization test pins
// (crates/meerkat-core/src/tool_process.rs).
const SESSION = "01900000-0000-7000-8000-000000000001";
const RUN = "01900000-0000-7000-8000-000000000010";
const INPUT_A = "01900000-0000-7000-8000-000000000020";
const INPUT_B = "01900000-0000-7000-8000-000000000021";
const RUNTIME = "runtime-a";

function origin(inputId: string, ordinal = 0) {
  return { session_id: SESSION, run_id: RUN, input_id: inputId, append_ordinal: ordinal };
}

function recoveryNotice(inputId = INPUT_A) {
  return {
    role: "system_notice",
    kind: "tool_process_recovery",
    body: "A restart interrupted a tool process; its outcome is uncertain.",
    created_at: new Date(900).toISOString(),
    runtime_origin: origin(inputId),
    blocks: [{
      type: "tool_process_interrupted",
      run_id: RUN,
      tool_call_id: "call-1",
      spawner: { kind: "background_job", job_id: "job-1" },
      cessation: { kind: "killed_by_recovery", members: 2 },
      disposition: { kind: "inputs_settled", inputs: 2, unrestored: ["peer"] },
    }],
  };
}

function genericNotice(inputId: string, body: string) {
  return {
    role: "system_notice", kind: "generic", body, blocks: [],
    created_at: new Date(1000).toISOString(), runtime_origin: origin(inputId),
  };
}

function snapshot(notices: Array<Record<string, unknown>>,
  settled: Array<{ run_id: string; input_id: string }> = []): ConsoleFrame {
  return {
    id: "snapshot", event: "runtime_notice_snapshot", sourceKind: "session_history",
    runtimeKey: RUNTIME, sessionId: SESSION, cursor: "console:8000", timestampMs: 8000,
    data: {
      session_id: SESSION, complete: true, observed_through: "console:7000",
      notices: notices.map((message, offset) => ({ offset: offset + 3, message })),
      settled_attempts: settled,
    },
  };
}

/** A live append of one notice, observed before the snapshot's cursor. */
function liveAppend(message: Record<string, unknown>, inputId: string): ConsoleFrame {
  return {
    id: `applied-${inputId}`, event: "boundary_append_applied", sourceKind: "console_event",
    runtimeKey: RUNTIME, sessionId: SESSION, runId: RUN, cursor: "console:3000", timestampMs: 3000,
    data: {
      type: "boundary_append_applied", run_id: RUN, input_id: inputId,
      append_count: 1, transcript_start: 10, notices: [message],
    },
  };
}

function noticeKinds(frames: ConsoleFrame[]): string[] {
  return frames
    .filter(frame => frame.event === "system_notice")
    .map(frame => String(((frame.data as Record<string, unknown>).message as Record<string, unknown>).kind));
}

function noticeBodies(frames: ConsoleFrame[]): string[] {
  return frames
    .filter(frame => frame.event === "system_notice")
    .map(frame => String(((frame.data as Record<string, unknown>).message as Record<string, unknown>).body));
}

describe("a runtime notice snapshot holding a tool_process_recovery notice", () => {
  test("its notices are projected", () => {
    const frames = reconcileRuntimeAppendFrames([
      snapshot([recoveryNotice(), genericNotice(INPUT_B, "kept beside it")]),
    ]);
    expect(noticeKinds(frames)).toEqual(["tool_process_recovery", "generic"]);
  });

  test("its settled attempts are kept: a settled live append it does not hold is not shown", () => {
    const settledLive = genericNotice(INPUT_B, "settled live notice");
    const frames = reconcileRuntimeAppendFrames([
      snapshot([recoveryNotice()], [{ run_id: RUN, input_id: INPUT_B }]),
      liveAppend(settledLive, INPUT_B),
    ]);
    expect(noticeBodies(frames)).not.toContain("settled live notice");
    expect(noticeKinds(frames)).toEqual(["tool_process_recovery"]);
  });

  test("control: the same snapshot with a generic notice keeps both rules", () => {
    const settledLive = genericNotice(INPUT_B, "settled live notice");
    const frames = reconcileRuntimeAppendFrames([
      snapshot([genericNotice(INPUT_A, "plain")], [{ run_id: RUN, input_id: INPUT_B }]),
      liveAppend(settledLive, INPUT_B),
    ]);
    expect(noticeBodies(frames)).toEqual(["plain"]);
  });

  test("a notice of a kind outside the list still makes the whole snapshot unusable", () => {
    // Today's rule, pinned: the Console and the gateway are built from one tree,
    // and the guard below fails when the schema gains a kind the list lacks.
    const invented = { ...recoveryNotice(), kind: "a_kind_from_a_later_release" };
    const frames = reconcileRuntimeAppendFrames([
      snapshot([invented, genericNotice(INPUT_B, "beside it")]),
    ]);
    expect(noticeKinds(frames)).toEqual([]);
  });
});

/** Every string a schema definition admits: its enum values and the consts
 * of its oneOf/anyOf members, at any depth. */
function admitted(node: unknown, into = new Set<string>()): Set<string> {
  if (Array.isArray(node)) {
    for (const value of node) admitted(value, into);
    return into;
  }
  if (!node || typeof node !== "object") return into;
  const object = node as Record<string, unknown>;
  if (Array.isArray(object.enum)) for (const value of object.enum) if (typeof value === "string") into.add(value);
  if (typeof object.const === "string") into.add(object.const);
  for (const key of ["oneOf", "anyOf"]) if (object[key]) admitted(object[key], into);
  return into;
}

/** The definition named `name` wherever the schema defines it (each
 * definition must be the same wherever it appears). */
function schemaDomain(name: string): Set<string> {
  const found: Set<string>[] = [];
  const walk = (node: unknown) => {
    if (!node || typeof node !== "object") return;
    if (Array.isArray(node)) { node.forEach(walk); return; }
    const object = node as Record<string, unknown>;
    const defs = object.$defs as Record<string, unknown> | undefined;
    if (defs && defs[name]) found.push(admitted(defs[name]));
    for (const value of Object.values(object)) walk(value);
  };
  walk(WIRE_TYPES);
  expect(found.length, `schema definition ${name}`).toBeGreaterThan(0);
  for (const domain of found) expect([...domain].sort()).toEqual([...found[0]].sort());
  return found[0];
}

describe("the projection's vocabularies equal the Core wire schema's", () => {
  for (const [name, list] of [
    ["SystemNoticeKind", SYSTEM_NOTICE_KINDS],
    ["SystemNoticeDirection", SYSTEM_NOTICE_DIRECTIONS],
    ["SenderContentTaint", SENDER_CONTENT_TAINTS],
    ["BackgroundJobTerminalStatus", BACKGROUND_JOB_TERMINAL_STATUSES],
    ["ToolConfigChangeOperation", TOOL_CONFIG_CHANGE_OPERATIONS],
    ["ExternalToolDeltaPhase", EXTERNAL_TOOL_DELTA_PHASES],
    ["ToolConfigChangeDomain", TOOL_CONFIG_CHANGE_DOMAINS],
  ] as const) {
    test(name, () => {
      expect(list, `${name} list`).toBeDefined();
      expect([...(list ?? [])].sort()).toEqual([...schemaDomain(name)].sort());
    });
  }
});

/** The tag values of a tagged union: the const of `tag` under each oneOf
 * member's properties. */
function tags(members: unknown, tag: string): Set<string> {
  const found = new Set<string>();
  for (const member of Array.isArray(members) ? members : []) {
    const value = (member as { properties?: Record<string, { const?: unknown }> }).properties?.[tag]?.const;
    if (typeof value === "string") found.add(value);
  }
  return found;
}

/** The definition named `name` (the first place the schema defines it). */
function definition(name: string): Record<string, unknown> {
  let found: Record<string, unknown> | undefined;
  const walk = (node: unknown) => {
    if (found || !node || typeof node !== "object") return;
    if (Array.isArray(node)) { node.forEach(walk); return; }
    const object = node as Record<string, unknown>;
    const defs = object.$defs as Record<string, Record<string, unknown>> | undefined;
    if (defs && defs[name]) { found = defs[name]; return; }
    for (const value of Object.values(object)) walk(value);
  };
  walk(WIRE_TYPES);
  expect(found, `schema definition ${name}`).toBeDefined();
  return found!;
}

/** The nested source tags of one ContentBlock member (image or video). */
function contentSources(type: string): Set<string> {
  const members = definition("ContentBlock").oneOf as Array<Record<string, unknown>>;
  const member = members.find(entry =>
    (entry.properties as Record<string, { const?: unknown }> | undefined)?.type?.const === type);
  expect(member, `ContentBlock member ${type}`).toBeDefined();
  return tags(member!.oneOf, "source");
}

describe("the projection's tagged unions accept exactly the Core wire schema's tags", () => {
  for (const [name, list, schema] of [
    ["ContentBlock[type]", CONTENT_BLOCK_TYPES, () => tags(definition("ContentBlock").oneOf, "type")],
    ["ToolConfigChangeStatus[kind]", TOOL_CONFIG_STATUS_KINDS,
      () => tags(definition("ToolConfigChangeStatus").oneOf, "kind")],
    ["ContentBlock image[source]", IMAGE_SOURCES, () => contentSources("image")],
    ["ContentBlock video[source]", VIDEO_SOURCES, () => contentSources("video")],
  ] as const) {
    test(name, () => {
      const expected = schema();
      expect(expected.size, `${name} in the schema`).toBeGreaterThan(0);
      expect([...list].sort()).toEqual([...expected].sort());
    });
  }
});
