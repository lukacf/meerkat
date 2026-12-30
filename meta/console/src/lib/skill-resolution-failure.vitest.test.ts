// A `skill_resolution_failed` event in every place the console shows it: the
// shared classifier (the activity rail, the logs and the Today story read
// it) and the conversation's transcript. The payloads are typed by the
// generated agent event types, so a row cannot feed a shape the runtime does
// not send, and a reason added there has no words here until a row is added.

import { describe, expect, it } from "vitest";

import type {
  AgentEvent,
  SkillResolutionFailureReason,
} from "../../../../sdks/typescript/src/generated/event_types";
import { mapFramesToTimelineEntries as mapCoreFramesToTimelineEntries } from "../../../packages/console-core/src/adapters";
import { runtimeEventFromFrame, runtimeEventText } from "../../../packages/console-core/src/transcript-source";
import { createAgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import { agentNamer, buildActivityEntries, entrySentence } from "../panels/activity/activity-model";
import { buildSignalGroupsForTest } from "../panels/activity/signals-model";
import { describeTodayFrame } from "../panels/TimelinePanel";
import type { ConsoleFrame } from "../types";
import { mapFramesToTimelineEntries } from "./adapters";
import { classifyFrame, frameSentence, isProblemFrame } from "./frame-classifier";

type SkillResolutionFailed = Extract<AgentEvent, { type: "skill_resolution_failed" }>;
type ReasonType = SkillResolutionFailureReason["reason_type"];

const SOURCE = "0190d6c3-7a1b-7c3e-8f2a-5b6c7d8e9f01";
const OTHER_SOURCE = "0190d6c3-7a1b-7c3e-8f2a-5b6c7d8e9f02";
const KEY = { skill_name: "release-notes", source_uuid: SOURCE };

const notFound = {
  type: "skill_resolution_failed",
  skill_key: KEY,
  reason: { reason_type: "not_found", key: KEY },
} satisfies SkillResolutionFailed;

const loadFailed = {
  type: "skill_resolution_failed",
  skill_key: KEY,
  reason: { reason_type: "load", message: "the skill file is not valid UTF-8" },
} satisfies SkillResolutionFailed;

/** Every reason the runtime can send, with the words the console gives it. */
const EVERY_REASON: { [K in ReasonType]: { reason: Extract<SkillResolutionFailureReason, { reason_type: K }>; says: string } } = {
  not_found: {
    reason: { reason_type: "not_found", key: KEY },
    says: `not found in source ${SOURCE}`,
  },
  capability_unavailable: {
    reason: { reason_type: "capability_unavailable", key: KEY, capability: "shell" },
    says: "it needs the capability shell, which is not available",
  },
  load: {
    reason: { reason_type: "load", message: "the skill file is not valid UTF-8" },
    says: "the skill file is not valid UTF-8",
  },
  parse: {
    reason: { reason_type: "parse", message: "missing front matter" },
    says: "its definition did not parse (missing front matter)",
  },
  source_uuid_collision: {
    reason: { reason_type: "source_uuid_collision", source_uuid: SOURCE, existing_fingerprint: "aaa111", new_fingerprint: "bbb222" },
    says: `source ${SOURCE} is registered with two different contents (aaa111 and bbb222)`,
  },
  source_uuid_mutation_without_lineage: {
    reason: { reason_type: "source_uuid_mutation_without_lineage", fingerprint: "aaa111", existing_source_uuid: SOURCE, mutated_source_uuid: OTHER_SOURCE },
    says: `a source changed its id from ${SOURCE} to ${OTHER_SOURCE} without a lineage record`,
  },
  missing_skill_remaps: {
    reason: { reason_type: "missing_skill_remaps", event_id: "lineage-7", event_kind: "split" },
    says: "lineage event lineage-7 (split) needs a remap entry for each skill",
  },
  remap_without_lineage: {
    reason: { reason_type: "remap_without_lineage", from_source_uuid: SOURCE, from_skill_name: "release-notes", to_source_uuid: OTHER_SOURCE, to_skill_name: "notes" },
    says: `a remap from ${SOURCE}/release-notes to ${OTHER_SOURCE}/notes is not allowed by lineage`,
  },
  unknown_skill_alias: {
    reason: { reason_type: "unknown_skill_alias", alias: "notes" },
    says: "no skill is known by the alias notes",
  },
  remap_cycle: {
    reason: { reason_type: "remap_cycle", source_uuid: SOURCE, skill_name: "release-notes" },
    says: `its remaps form a cycle (source ${SOURCE})`,
  },
  no_skill_engine: {
    reason: { reason_type: "no_skill_engine", requested: [KEY, { skill_name: "triage", source_uuid: SOURCE }] },
    says: "this agent was built without a skill engine",
  },
  unknown: {
    reason: { reason_type: "unknown", message: "duplicate alias notes" },
    says: "duplicate alias notes",
  },
};

let serial = 0;
function frame(data: unknown, extra: Partial<ConsoleFrame> = {}): ConsoleFrame {
  serial += 1;
  return {
    id: `skill-${serial}`,
    event: "skill_resolution_failed",
    identity: "domain:billing",
    timestampMs: Date.now() - serial,
    data: data as Record<string, unknown>,
    ...extra,
  };
}

const asKeys = (agent: string) => agent;
const sentence = (f: ConsoleFrame) => frameSentence(classifyFrame(f), asKeys);
const directory = createAgentDirectory([{ id: "domain:billing", label: "Billing" }]);

describe("a skill that did not resolve, in the classifier", () => {
  it("names the skill and says a missing skill was not found in its source", () => {
    const f = frame(notFound);
    const classified = classifyFrame(f);
    expect(classified.family).toBe("system");
    expect(classified.tone).toBe("warn");
    expect(isProblemFrame(classified)).toBe(true);
    expect(classified.title).toBe("Skill resolution failed");
    expect(classified.verb).toBe("could not load the skill release-notes");
    expect(sentence(f)).toBe("domain:billing could not load the skill release-notes");
    expect(classified.snippet).toBe(`not found in source ${SOURCE}`);
  });

  it("names the skill and gives the loader's message when loading failed", () => {
    const f = frame(loadFailed);
    expect(sentence(f)).toBe("domain:billing could not load the skill release-notes");
    expect(classifyFrame(f).snippet).toBe("the skill file is not valid UTF-8");
  });

  it("has words for every reason the generated event types name", () => {
    for (const [reasonType, { reason, says }] of Object.entries(EVERY_REASON)) {
      const event = { type: "skill_resolution_failed", skill_key: KEY, reason } satisfies SkillResolutionFailed;
      const classified = classifyFrame(frame(event));
      expect(classified.snippet, reasonType).toBe(says);
      expect(frameSentence(classified, asKeys), reasonType).toContain("release-notes");
    }
  });

  it("names the skill from the reason when the event carries no key of its own", () => {
    const event = { type: "skill_resolution_failed", reason: { reason_type: "not_found", key: KEY } } satisfies SkillResolutionFailed;
    expect(sentence(frame(event))).toBe("domain:billing could not load the skill release-notes");
    const cycle = { type: "skill_resolution_failed", reason: EVERY_REASON.remap_cycle.reason } satisfies SkillResolutionFailed;
    expect(sentence(frame(cycle))).toBe("domain:billing could not load the skill release-notes");
  });

  it("names every skill that was asked for when the agent has no skill engine", () => {
    const event = { type: "skill_resolution_failed", skill_key: KEY, reason: EVERY_REASON.no_skill_engine.reason } satisfies SkillResolutionFailed;
    expect(sentence(frame(event))).toBe("domain:billing could not load the skills release-notes and triage");
  });

  it("says a skill could not be loaded when the event names none", () => {
    const event = { type: "skill_resolution_failed", reason: { reason_type: "load", message: "source index unreachable" } } satisfies SkillResolutionFailed;
    const f = frame(event);
    expect(classifyFrame(f).verb).toBe("could not load a skill");
    expect(sentence(f)).toBe("domain:billing could not load a skill");
    expect(classifyFrame(f).snippet).toBe("source index unreachable");
  });

  it("still shows a row with the skill for a reason it has no words for", () => {
    // A reason a later runtime adds: the row names the skill and gives the
    // reason's own name in plain words, with its message when it has one.
    const bare = frame({ type: "skill_resolution_failed", skill_key: KEY, reason: { reason_type: "signature_expired", expires_at: 12 } });
    expect(sentence(bare)).toBe("domain:billing could not load the skill release-notes");
    expect(classifyFrame(bare).snippet).toBe("signature expired");
    const worded = frame({ type: "skill_resolution_failed", skill_key: KEY, reason: { reason_type: "signature_expired", message: "signed 400 days ago" } });
    expect(classifyFrame(worded).snippet).toBe("signature expired (signed 400 days ago)");
    // No reason at all: the row and the skill, and no excerpt made of an object.
    const none = frame({ type: "skill_resolution_failed", skill_key: KEY });
    expect(sentence(none)).toBe("domain:billing could not load the skill release-notes");
    expect(classifyFrame(none).snippet).toBeUndefined();
  });
});

describe("a skill that did not resolve, where the console lists events", () => {
  it("reads the same in the Today story", () => {
    for (const event of [notFound, loadFailed]) {
      const f = frame(event);
      const today = describeTodayFrame(f);
      const todaySentence = today.segments.map((segment) => (typeof segment === "string" ? segment : segment.agent ?? "System")).join("");
      expect(todaySentence).toBe("domain:billing could not load the skill release-notes");
      expect(today.snippet).toBe(classifyFrame(f).snippet);
      expect(today.tone).toBe("warn");
    }
  });

  it("names the skill and the reason in the activity rail", () => {
    const groups = buildSignalGroupsForTest([frame(notFound)], directory);
    expect(groups.map((group) => group.title)).toEqual(["Skill resolution failed"]);
    expect(groups[0]?.detail).toContain("Billing could not load the skill release-notes · not found in source");
    const loading = buildSignalGroupsForTest([frame(loadFailed)], directory);
    expect(loading[0]?.detail).toBe("Billing could not load the skill release-notes · the skill file is not valid UTF-8");
  });

  it("names the skill and the reason in the logs", () => {
    const [entry] = buildActivityEntries([frame(loadFailed)], { directory });
    expect(entry).toBeDefined();
    expect(entrySentence(entry!, agentNamer(directory))).toBe("Billing could not load the skill release-notes");
    expect(entry!.snippet).toBe("the skill file is not valid UTF-8");
  });
});

describe("a skill that did not resolve, in a conversation's transcript", () => {
  const agent = { agent_id: "domain:billing", member_id: "domain:billing", label: "Billing", kind: "identity" };

  it("is one small line that names the skill and the reason", () => {
    const saved = (data: unknown) => frame(data, { sourceKind: "session_history" });
    const lines = (data: unknown) => mapFramesToTimelineEntries(agent, [saved(data)]).map((entry) => (entry.kind === "message" ? entry.text : null));
    expect(lines(notFound)).toEqual([`Could not load the skill release-notes: not found in source ${SOURCE}.`]);
    expect(lines(loadFailed)).toEqual(["Could not load the skill release-notes: the skill file is not valid UTF-8."]);
    expect(lines({ type: "skill_resolution_failed", skill_key: KEY, reason: { reason_type: "signature_expired" } }))
      .toEqual(["Could not load the skill release-notes: signature expired."]);
    expect(lines({ type: "skill_resolution_failed", skill_key: KEY })).toEqual(["Could not load the skill release-notes."]);
  });

  it("reads the same through the shared conversation core", () => {
    const entries = mapCoreFramesToTimelineEntries(agent, [frame(notFound, { sourceKind: "session_history" })]);
    expect(entries.map((entry) => (entry.kind === "message" ? entry.text : null)))
      .toEqual([`Could not load the skill release-notes: not found in source ${SOURCE}.`]);
    expect(runtimeEventText(runtimeEventFromFrame("skill_resolution_failed", loadFailed)))
      .toBe("Could not load the skill release-notes: the skill file is not valid UTF-8.");
  });
});
