// A member's own kickoff record, as the console reads it.
//
// A gateway writes one frame for each record a mob keeps of a member's
// kickoff, under the member's own name. The console used to learn of a
// kickoff only from the notice a wired peer received, so a member whose
// peers were told nothing showed no kickoff, a failed one included. These
// rows hold the reading of the record itself: the same words, wherever the
// console lists events, whoever was told.

import { describe, expect, it } from "vitest";

import { mapFramesToTimelineEntries as mapCoreFramesToTimelineEntries } from "../../../packages/console-core/src/adapters";
import { MEMBER_KICKOFF_PHASES, memberKickoffPhaseLabel } from "../../../packages/console-core/src/member-kickoff";
import { createAgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import { humanizeEnum } from "../../../packages/console-components/src/panel-kit/format";
import { agentNamer, buildActivityEntries, entrySentence } from "../panels/activity/activity-model";
import { buildSignalGroupsForTest } from "../panels/activity/signals-model";
import { describeTodayFrame } from "../panels/TimelinePanel";
import type { ConsoleFrame } from "../types";
import { createActivityLedger } from "./activity-ledger";
import { mapFramesToTimelineEntries } from "./adapters";
import { summarizeFailureData } from "./failure-summary";
import { classifyFrame, failureWords, frameSentence, isProblemFrame } from "./frame-classifier";

const KIND = "member_kickoff_updated";
/** Half past a minute, so a few seconds either way stay inside it. */
const AT = Date.UTC(2026, 11, 10, 9, 0, 30);
const REASON = "the member's session could not be built: the profile names no model";

/** The keys a gateway writes into the frame's payload, and no other. */
const PAYLOAD_KEYS = ["phase", "error", "objective_id", "updated_at_ms", "mob_event_cursor", "role", "session_id"];

let cursor = 40;
/** A frame of a member's kickoff record, as a gateway writes it. */
function record(phase: string, more: Record<string, unknown> = {}, extra: Partial<ConsoleFrame> = {}): ConsoleFrame {
  cursor += 1;
  return {
    id: `member-kickoff:customer-ops:${cursor}`,
    event: KIND,
    identity: "shipping",
    timestampMs: AT,
    sourceKind: "console_event",
    sessionId: "019b2a6e-7d1c-7c53-9a0e-3f5a8c6b1e22",
    data: {
      phase,
      objective_id: "5b0c7c2e-4c61-4f2d-9d0e-2f5a8c6b1e11",
      updated_at_ms: AT,
      mob_event_cursor: cursor,
      role: "specialist",
      session_id: "019b2a6e-7d1c-7c53-9a0e-3f5a8c6b1e22",
      ...more,
    },
    ...extra,
  };
}

let serial = 0;
/** The notice of the same kickoff, as one wired peer (`receiver`) got it. */
function notice(receiver: string, phase: string, atMs: number, extra: Partial<ConsoleFrame> = {}): ConsoleFrame {
  serial += 1;
  return {
    id: `notice-${serial}`,
    event: "system_notice",
    identity: receiver,
    timestampMs: atMs,
    sourceKind: "session_history",
    data: {
      blocks: [{
        type: "comms",
        kind: "lifecycle",
        direction: "incoming",
        intent: `mob.kickoff_${phase}`,
        summary: `Peer lifecycle: mob.kickoff_${phase}`,
        peer: { display_name: "customer-ops/specialist/shipping", id: "0799c446-313b" },
        payload: { peer: "shipping", role: "specialist" },
      }],
    },
    ...extra,
  };
}

const directory = createAgentDirectory([
  { id: "shipping", label: "Shipping" },
  { id: "incident", label: "Incident" },
  { id: "dispatch", label: "Dispatch" },
]);
const asKeys = (agent: string) => agent;
const sentence = (frame: ConsoleFrame) => frameSentence(classifyFrame(frame), asKeys);

describe("a member's own kickoff record", () => {
  it("reads each phase in the kickoff's words, under the member", () => {
    for (const phase of MEMBER_KICKOFF_PHASES) {
      const words = memberKickoffPhaseLabel(phase).toLowerCase();
      const frame = record(phase);
      const classified = classifyFrame(frame);
      expect([classified.family, classified.title, sentence(frame), classified.actor, classified.snippet]).toEqual([
        "lifecycle",
        `Kickoff ${words}`,
        `shipping's kickoff ${words}`,
        "shipping",
        humanizeEnum("specialist"),
      ]);
      expect(classified.internal).toBe(false);
      expect([classified.tone, isProblemFrame(classified)]).toEqual(phase === "failed" ? ["warn", true] : ["neutral", false]);
    }
  });

  it("gives a failed kickoff's reason as the excerpt", () => {
    const failed = classifyFrame(record("failed", { error: REASON }));
    expect([failed.title, failed.severity, failed.snippet]).toEqual(["Kickoff failed", "warn", REASON]);
    // A phase that did not fail shows no error, whatever the payload holds.
    expect(classifyFrame(record("started", { error: REASON })).snippet).toBe("Specialist");
    // A record that names no role and no error has no excerpt.
    expect(classifyFrame(record("started", { role: undefined })).snippet).toBeUndefined();
  });

  it("names itself, as any kind the console has no words for, where the phase is none it knows", () => {
    // A phase a later runtime adds: the row says what the frame is, and is
    // no problem and no kickoff in words this console would have to invent.
    const later = record("handed_over");
    const classified = classifyFrame(later);
    expect([classified.family, classified.tone, classified.title, sentence(later)]).toEqual([
      "system",
      "neutral",
      "Member kickoff updated",
      "shipping: member kickoff updated",
    ]);
  });
});

describe("one kickoff, told by the member's record and by its peers' notices", () => {
  it("is one event, with a directory and without", () => {
    const copies = () => [record("started"), notice("incident", "started", AT + 3_000), notice("dispatch", "started", AT + 7_000)];
    expect(new Set(copies().map((frame) => classifyFrame(frame).eventKey)).size).toBe(1);
    expect(new Set(copies().map((frame) => classifyFrame(frame, directory).eventKey)).size).toBe(1);
    // A member the console names with its runtime's namespace is the member
    // its peers' notices name without it.
    const namespaced = createAgentDirectory([{ id: "ops/shipping", label: "Shipping", aliases: ["shipping"] }]);
    const own = record("started", {}, { identity: "ops/shipping" });
    const told = notice("ops/incident", "started", AT + 3_000);
    expect(classifyFrame(own, namespaced).eventKey).toBe(classifyFrame(told, namespaced).eventKey);
    expect(classifyFrame(own).eventKey).toBe(classifyFrame(told).eventKey);
    // Another phase, another member and another minute are other events.
    const key = classifyFrame(record("started")).eventKey;
    expect(classifyFrame(record("failed")).eventKey).not.toBe(key);
    expect(classifyFrame(record("started", {}, { identity: "dispatch" })).eventKey).not.toBe(key);
    expect(classifyFrame(record("started", {}, { timestampMs: AT + 600_000 })).eventKey).not.toBe(key);
  });

  it("lists once, by the member's record, wherever the console lists events", () => {
    const own = record("failed", { error: REASON });
    const told = [notice("incident", "failed", AT + 3_000), notice("dispatch", "failed", AT + 7_000)];
    for (const frames of [[own, ...told], [...told, own], [told[0]!, own, told[1]!]]) {
      const entries = buildActivityEntries(frames, { directory });
      expect(entries).toHaveLength(1);
      expect(entries[0]!.frame).toBe(own);
      expect(entries[0]!.frames).toHaveLength(3);
      expect([entrySentence(entries[0]!, agentNamer(directory)), entries[0]!.snippet, entries[0]!.actor]).toEqual([
        "Shipping's kickoff failed",
        REASON,
        "shipping",
      ]);
      const groups = buildSignalGroupsForTest(frames, directory);
      expect(groups).toHaveLength(1);
      expect(groups[0]!.items.map((item) => item.raw)).toEqual([own]);
    }
  });

  it("is counted once", () => {
    const ledger = createActivityLedger({ notifyMs: 0, now: () => AT + 60_000 });
    ledger.ingestMany([record("started"), notice("incident", "started", AT + 3_000), notice("dispatch", "started", AT + 7_000)]);
    expect(ledger.totals(null).events).toBe(1);
    expect(ledger.totals("shipping").events).toBe(1);
  });
});

describe("a kickoff nobody was told of", () => {
  it("shows in the activity rail, a failed one as a warning with its reason", () => {
    const failed = buildSignalGroupsForTest([record("failed", { error: REASON })], directory);
    expect(failed.map((group) => [group.title, group.severity, group.agent, group.target])).toEqual([
      ["Kickoff failed", "warning", "shipping", { kind: "agent", identity: "shipping" }],
    ]);
    expect(failed[0]!.detail).toContain("Shipping");
    expect(failed[0]!.detail).toContain("could not be built");
    const started = buildSignalGroupsForTest([record("started")], directory);
    expect(started.map((group) => [group.title, group.severity, group.detail, group.target])).toEqual([
      ["Kickoff started", "info", "Shipping (specialist)", { kind: "agent", identity: "shipping" }],
    ]);
  });

  it("reads the same in Today and in the logs", () => {
    const failed = record("failed", { error: REASON });
    const today = describeTodayFrame(failed);
    expect(today.segments.map((segment) => (typeof segment === "string" ? segment : segment.agent ?? "System")).join("")).toBe("shipping's kickoff failed");
    expect([today.tone, today.snippet]).toEqual(["warn", REASON]);
    const [entry] = buildActivityEntries([failed], { directory });
    expect(entry).toBeDefined();
    expect([entrySentence(entry!, agentNamer(directory)), entry!.family, entry!.severity, entry!.snippet]).toEqual([
      "Shipping's kickoff failed",
      "lifecycle",
      "warn",
      REASON,
    ]);
  });
});

describe("a member's own kickoff record, in the member's conversation", () => {
  const agent = { agent_id: "shipping", member_id: "shipping", label: "Shipping", kind: "identity" };
  const chip = { type: "member-kickoff", phase: "started", member: "shipping", role: "specialist", copyText: "Kickoff started: shipping" };

  it("is the kickoff's chip, once the conversation's history holds the frame", () => {
    const entries = mapFramesToTimelineEntries(agent, [record("started")]);
    expect(entries).toHaveLength(1);
    expect(entries[0]).toMatchObject({ kind: "message", variant: "rich", blocks: [chip] });
    // A failed kickoff's chip names the phase; a record of a phase this
    // console does not know is one small line, as any such kind is.
    expect(mapFramesToTimelineEntries(agent, [record("failed", { error: REASON })])[0]).toMatchObject({
      blocks: [{ type: "member-kickoff", phase: "failed", member: "shipping", copyText: "Kickoff failed: shipping" }],
    });
    expect(mapFramesToTimelineEntries(agent, [record("handed_over")])[0]).toMatchObject({ variant: "meta", text: "Member kickoff updated." });
  });

  it("reads the same through the shared conversation core", () => {
    const entries = mapCoreFramesToTimelineEntries(agent, [record("started")]);
    expect(entries).toHaveLength(1);
    expect(entries[0]).toMatchObject({ kind: "message", variant: "rich", blocks: [chip] });
  });
});

describe("a member's own kickoff record, read by a console of the release before", () => {
  // The last branch of the classifier as the release before this frame
  // existed has it: what that console says of a frame whose kind it does not
  // name. The frame names itself, and is a problem only where its payload
  // says so by `is_error` or by an error report's class.
  function readByTheReleaseBefore(event: string, data: Record<string, unknown>): { tone: string; title: string; snippet: string | undefined } {
    const { message } = summarizeFailureData(data);
    const report = data.error_report && typeof data.error_report === "object" ? data.error_report as Record<string, unknown> : {};
    const failed = data.is_error === true || Boolean(report.class);
    return {
      tone: failed ? "crit" : "neutral",
      title: humanizeEnum(event) || "Event",
      snippet: failed ? failureWords(message) : undefined,
    };
  }

  it("is a neutral line that names the frame, a failed kickoff too", () => {
    for (const frame of [record("started"), record("failed", { error: REASON })]) {
      const data = frame.data as Record<string, unknown>;
      // What that branch reads to call a frame a failure is in no payload.
      expect(Object.keys(data).filter((key) => !PAYLOAD_KEYS.includes(key))).toEqual([]);
      expect(readByTheReleaseBefore(frame.event, data)).toEqual({ tone: "neutral", title: "Member kickoff updated", snippet: undefined });
    }
  });
});
