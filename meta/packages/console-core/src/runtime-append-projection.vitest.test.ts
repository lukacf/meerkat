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
 * member's properties. Every member must carry one, so a member whose tag is
 * written another way (an enum, a bare $ref) fails here instead of being
 * left out. */
function tags(members: unknown, tag: string): Set<string> {
  expect(Array.isArray(members), `oneOf members tagged by ${tag}`).toBe(true);
  const found = new Set<string>();
  for (const member of members as unknown[]) {
    const value = (member as { properties?: Record<string, { const?: unknown }> }).properties?.[tag]?.const;
    expect(typeof value, `${tag} const of ${JSON.stringify(member).slice(0, 120)}`).toBe("string");
    found.add(value as string);
  }
  return found;
}

/** The definition named `name`, which must be the same wherever the schema
 * defines it. */
function definition(name: string): Record<string, unknown> {
  const found: Record<string, unknown>[] = [];
  const walk = (node: unknown) => {
    if (!node || typeof node !== "object") return;
    if (Array.isArray(node)) { node.forEach(walk); return; }
    const object = node as Record<string, unknown>;
    const defs = object.$defs as Record<string, Record<string, unknown>> | undefined;
    if (defs && defs[name]) found.push(defs[name]);
    for (const value of Object.values(object)) walk(value);
  };
  walk(WIRE_TYPES);
  expect(found.length, `schema definition ${name}`).toBeGreaterThan(0);
  for (const each of found) expect(each, `every place ${name} is defined`).toEqual(found[0]);
  return found[0];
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

// The guards above hold each list to the schema; the rows below hold each use
// site to its list, so a decision that stops consulting its list (a literal, or
// a filter in front of a table) fails here.
const SKILL_SOURCE = "01900000-0000-7000-8000-0000000000aa";
const CONTENT_SAMPLES: Record<string, Array<Record<string, unknown>>> = {
  text: [{ type: "text", text: "t" }],
  image: IMAGE_SOURCES.map(source => ({ type: "image", media_type: "image/png", source,
    ...(source === "inline" ? { data: "AA==" } : source === "blob" ? { blob_id: "blob-1" } : {}) })),
  video: VIDEO_SOURCES.map(source => ({ type: "video", media_type: "video/mp4", duration_ms: 1, source,
    ...(source === "inline" ? { data: "AA==" } : source === "uri" ? { uri: "https://example.invalid/v" } : {}) })),
  structured: [{ type: "structured", data: { any: true } }],
  skill_context: [{ type: "skill_context", text: "t",
    skill_key: { source_uuid: SKILL_SOURCE, skill_name: "a-skill" } }],
};
const STATUS_SAMPLES: Record<string, Record<string, unknown>> = {
  boundary_applied: { kind: "boundary_applied", base_changed: true, visible_changed: false, revision: 1 },
  deferred_catalog_delta: { kind: "deferred_catalog_delta", added_hidden_count: 0,
    removed_hidden_count: 0, pending_source_count: 0 },
  warning_failed_closed: { kind: "warning_failed_closed", error: "e" },
  external_tool_delta: { kind: "external_tool_delta", phase: "applied" },
};

const comms = (extra: Record<string, unknown> = {}) =>
  ({ type: "comms", kind: "message", direction: "incoming", ...extra });
const externalEvent = (extra: Record<string, unknown> = {}) =>
  ({ type: "external_event", source: "s", event_type: "e", ...extra });
const toolConfig = (payload: Record<string, unknown> = {}) => ({
  type: "tool_config",
  payload: { operation: "add", target: "tool", settled: true, status_info: STATUS_SAMPLES.warning_failed_closed,
    ...payload },
});

/** Whether a snapshot holding one notice of `kind` with `blocks` is projected. */
function projected(blocks: Array<Record<string, unknown>>, kind = "generic"): boolean {
  const notice = { ...genericNotice(INPUT_A, "sample"), kind, blocks };
  return noticeKinds(reconcileRuntimeAppendFrames([snapshot([notice])])).length === 1;
}

describe("every value of every list is accepted where the projection decides by it", () => {
  test("the samples cover exactly the tables' tags", () => {
    expect(Object.keys(CONTENT_SAMPLES).sort()).toEqual([...CONTENT_BLOCK_TYPES].sort());
    expect(Object.keys(STATUS_SAMPLES).sort()).toEqual([...TOOL_CONFIG_STATUS_KINDS].sort());
  });

  const cases: Array<[string, Array<Record<string, unknown>>, string?]> = [
    ...SYSTEM_NOTICE_KINDS.map(kind => [`kind ${kind}`, [], kind] as [string, never[], string]),
    ...SYSTEM_NOTICE_DIRECTIONS.map(direction =>
      [`comms direction ${direction}`, [comms({ direction })]] as [string, Array<Record<string, unknown>>]),
    ...SENDER_CONTENT_TAINTS.map(sender_taint =>
      [`comms sender_taint ${sender_taint}`, [comms({ sender_taint })]] as [string, Array<Record<string, unknown>>]),
    ...BACKGROUND_JOB_TERMINAL_STATUSES.map(status =>
      [`background_job status ${status}`, [{ type: "background_job", job_id: "job", status }]] as
        [string, Array<Record<string, unknown>>]),
    ...TOOL_CONFIG_CHANGE_OPERATIONS.flatMap(operation => [
      [`tool_config operation ${operation}`, [toolConfig({ operation })]],
      [`mcp operation ${operation}`, [{ type: "mcp", operation }]],
    ] as Array<[string, Array<Record<string, unknown>>]>),
    ...EXTERNAL_TOOL_DELTA_PHASES.flatMap(phase => [
      [`mcp phase ${phase}`, [{ type: "mcp", phase }]],
      [`external_tool_delta phase ${phase}`,
        [toolConfig({ status_info: { kind: "external_tool_delta", phase } })]],
    ] as Array<[string, Array<Record<string, unknown>>]>),
    ...TOOL_CONFIG_CHANGE_DOMAINS.map(domain =>
      [`tool_config domain ${domain}`, [toolConfig({ domain })]] as [string, Array<Record<string, unknown>>]),
    ...TOOL_CONFIG_STATUS_KINDS.map(kind =>
      [`tool_config status ${kind}`, [toolConfig({ status_info: STATUS_SAMPLES[kind] })]] as
        [string, Array<Record<string, unknown>>]),
    ...Object.values(CONTENT_SAMPLES).flat().map(block =>
      [`comms content ${block.type}${block.source ? `[${block.source}]` : ""}`, [comms({ content: [block] })]] as
        [string, Array<Record<string, unknown>>]),
    ...Object.values(CONTENT_SAMPLES).flat().map(block =>
      [`external_event content ${block.type}${block.source ? `[${block.source}]` : ""}`,
        [externalEvent({ content: [block] })]] as [string, Array<Record<string, unknown>>]),
  ];
  for (const [name, blocks, kind] of cases) {
    test(name, () => expect(projected(blocks, kind)).toBe(true));
  }
});

describe("one refused element refuses its whole list", () => {
  // Each list is tried with the refused element last and first, so a check of
  // one end of the list alone cannot pass for a check of every element.
  const refused = { type: "image", media_type: "image/png", source: "inline" };
  const refusedBlock = { type: "background_job", job_id: "job", status: "not_a_status" };
  test("a comms content list", () => {
    expect(projected([comms({ content: [CONTENT_SAMPLES.text[0], refused] })]), "refused last").toBe(false);
    expect(projected([comms({ content: [refused, CONTENT_SAMPLES.text[0]] })]), "refused first").toBe(false);
  });
  test("an external event's content list", () => {
    expect(projected([externalEvent({ content: [CONTENT_SAMPLES.text[0], refused] })]), "refused last").toBe(false);
    expect(projected([externalEvent({ content: [refused, CONTENT_SAMPLES.text[0]] })]), "refused first").toBe(false);
  });
  test("a notice's block list", () => {
    expect(projected([comms(), refusedBlock]), "refused last").toBe(false);
    expect(projected([refusedBlock, comms()]), "refused first").toBe(false);
  });
});

describe("what the wire schema admits is projected", () => {
  // The wire schema's content lists carry no minItems and an inline source's
  // data no minLength: an empty list and empty inline data are valid values.
  test("an empty content list", () => {
    expect(projected([comms({ content: [] })]), "comms").toBe(true);
    expect(projected([externalEvent({ content: [] })]), "external event").toBe(true);
  });
  test("inline media with empty data", () => {
    const image = { ...CONTENT_SAMPLES.image.find(block => block.source === "inline")!, data: "" };
    const video = { ...CONTENT_SAMPLES.video.find(block => block.source === "inline")!, data: "" };
    expect(projected([comms({ content: [image] })]), "image").toBe(true);
    expect(projected([comms({ content: [video] })]), "video").toBe(true);
  });
});

describe("a tag is an own key of its table, never an inherited name", () => {
  for (const inherited of ["constructor", "__proto__", "toString", "hasOwnProperty"]) {
    test(inherited, () => {
      expect(projected([comms({ content: [{ type: inherited, text: "t" }] })]), "content type").toBe(false);
      expect(projected([comms({ content: [{ ...CONTENT_SAMPLES.image[0], source: inherited }] })]),
        "image source").toBe(false);
      expect(projected([comms({ content: [{ ...CONTENT_SAMPLES.video[0], source: inherited }] })]),
        "video source").toBe(false);
      expect(projected([toolConfig({ status_info: { kind: inherited, error: "e" } })]), "status kind").toBe(false);
      expect(projected([externalEvent({ content: [{ type: inherited, text: "t" }] })]),
        "external event content type").toBe(false);
    });
  }
});

describe("source order on ordinary history pages", () => {
  const row = (id: string, offset: string): ConsoleFrame => ({
    id, event: "text_complete", sourceKind: "session_history", runtimeKey: RUNTIME,
    sessionId: SESSION, sourceCursor: `${SESSION}:${offset}`, data: {},
  });

  test("returns a fresh array and keeps each occurrence at equal offsets", () => {
    const a = row("a", "2"), b = row("b", "02"), c = row("c", "10");
    const page = Object.freeze([a, b, a, c]);
    const ordered = reconcileRuntimeAppendFrames(page);
    expect(ordered).not.toBe(page);
    page.forEach((frame, i) => expect(ordered[i]).toBe(frame));
  });

  test("a late inversion or subposition still reorders the complete page", () => {
    const a = row("a", "8"), b = row("b", "10"), c = row("c", "9");
    expect(reconcileRuntimeAppendFrames([a, b, c])).toEqual([a, c, b]);
    const d = row("d", "8:part:2"), e = row("e", "8:part:1");
    expect(reconcileRuntimeAppendFrames([a, d, e, b])).toEqual([a, e, d, b]);
  });

  test("a trailing position image takes precedence over ascending source offsets", () => {
    const a = { ...row("a", "2"), cursor: "console:1" };
    const b = { ...row("b", "3"), cursor: "console:2" };
    const image = snapshot([]);
    image.data = { ...image.data as object, history_positions: [
      { frame_id: "a", source_cursor: `${SESSION}:4` },
      { frame_id: "b", source_cursor: `${SESSION}:1` },
    ] };
    expect(reconcileRuntimeAppendFrames([a, b, image])).toEqual([b, a]);
  });
});
