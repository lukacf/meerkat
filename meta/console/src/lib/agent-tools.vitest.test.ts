// The tool choices of one long-term agent, as the console reads and writes
// them (lib/agent-tools.ts): the read of an agent's tool units, the stored
// `tool_overrides`, the member a create and an update send, and the words a
// row says. The rows hold the screen to these rules:
//
// - "On" is shown only where the gateway says that a live agent has the
//   unit now and can use it, and "Off" only where it says that a live agent
//   does not have it. A saved choice is a setting, not a state of now.
// - Who may change is the gateway's answer alone, and anything the console
//   cannot read, or that contradicts itself, leaves the section read-only
//   and sends nothing.
// - Team management and shared work items are never enabled from here, and
//   messaging has no choice.

import { describe, expect, it } from "vitest";

import {
  NEW_AGENT_TOOL_CHOICES_NOT_COMPARED,
  NEW_AGENT_TOOL_CHOICES_NOT_JUDGED,
  NEW_AGENT_TOOL_CHOICES_READING,
  NEW_AGENT_TOOL_CHOICES_STORED,
  TOOLS_OF_ANOTHER_PROFILE,
  TOOLS_NEXT_BUILD_OCCASIONS,
  TOOLS_ON_THE_FORMS_PROFILE,
  TOOLS_RESET_LABEL,
  TOOLS_RESET_WITH_MOVE,
  TOOLS_RESET_WITH_MOVE_CHOSEN,
  TOOL_CHOICES_DROPPED_WITH_PROFILE,
  TOOL_CHOICES_HELD_BACK,
  TOOL_CHOICES_ONLY_RESTATE,
  TOOL_CHOICES_SAVED,
  TOOL_CHOICES_SAVED_NOT_COMPARED,
  TOOL_CHOICE_IS_NO_REVOCATION,
  TOOL_OVERRIDES_MEMBER,
  createToolOverridesMember,
  hasToolOverrides,
  noStoredToolOverrides,
  noToolOverrides,
  parseAgentTools,
  parseToolOverrides,
  toolChoiceOf,
  toolChoiceOptions,
  toolChoiceRestatesProfile,
  toolChoiceUnsaved,
  toolChoiceUnsavedNote,
  toolChoicesAsSent,
  toolChoicesCarriedRefusalWords,
  toolChoicesDifferFromStored,
  toolChoicesHeldBack,
  toolChoicesKeptWords,
  toolChoicesNotOffered,
  toolDraftOf,
  toolReasonWords,
  toolStoredChoiceWords,
  toolUnitControl,
  toolUnitHint,
  toolUnitKey,
  toolUnitShown,
  toolUnitTitle,
  toolsChangeNotHeld,
  toolsReadOutdatedBy,
  toolsRefusalTarget,
  toolsRefusalWords,
  toolsResetEffects,
  toolsResetChosenWithMove,
  toolsResetGoesWithMove,
  toolsResetOffered,
  toolChoicesCreatedWords,
  toolChoicesSavedWords,
  toolsCreateOf,
  toolsSaveOf,
  toolsSection,
  toolsSectionOfProfile,
  toolsSectionOnProfile,
  toolsSectionOfRecord,
  toolsSectionNotes,
  toolsUnreadableWords,
  updateToolOverridesMember,
  withToolChoice,
  withoutToolChoices,
  type AgentTools,
  type ToolOverrides,
  type ToolUnit,
  type ToolsSection,
} from "./agent-tools";

/** The time of a recorded build, as the rows write it. */
const at = (ms: number) => `at ${ms}`;

/** The agent the read is asked for, where it is asked for one. */
const AGENT = { name: "scout" };

/** The digest of the agent's record, as the read and the record both carry it. */
const DIGEST = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const LATER_DIGEST = "sha256:2222222222222222222222222222222222222222222222222222222222222222";

type Wire = Record<string, unknown>;

/** What the page says of the host's access configuration. Only a page that says that the host lists an admin lets a
 * sentence about a refused caller say that someone else can. Where it says that the host lists none, the sentence
 * says that nobody can; where it does not say (these fixtures' default), the sentence stops at the caller. */
const LISTS_ADMIN = { access_configured: true };
const LISTS_NO_ADMIN = { access_configured: false };
const NOBODY_CAN = "No administrator is listed in this host's access settings, so tools cannot be added or handed back here.";
/** The section's sentence of a caller the gateway takes no tool choices from, for an agent. */
const DENIED = "You can see this agent's tools but not change them.";
const DENIED_SOMEONE_CAN = `${DENIED} Only someone the host's access settings allow to change this agent's tools can.`;
/** The same on a read for a profile alone. */
const NEW_DENIED = "You can see the profile's tools but not choose them for a new agent.";
const NEW_DENIED_SOMEONE_CAN = `${NEW_DENIED} Only someone the host's access settings allow to choose a new agent's tools can.`;

/** One unit of the read, as the gateway writes it. */
function wireUnit(members: Wire = {}): Wire {
  return {
    kind: "family",
    id: "shell",
    preset: "off",
    override: "inherit",
    resolved: { state: "off" },
    active: { state: "off", source: "live" },
    usable: { state: "no" },
    switchable: { enable: true, disable: true },
    ...members,
  };
}

/** The read's answer for `units`, with `members` beside them. */
function read(units: unknown[] = [wireUnit()], members: Wire = {}, asked: { name?: string } = AGENT): AgentTools {
  // A read for an agent carries the digest of the record its stored choices were read at.
  const tools = parseAgentTools({ profile: "worker", can_change: true, ...(asked.name ? { spec_digest: DIGEST } : {}), units, ...members }, asked);
  if (!tools) throw new Error("the read is an answer");
  return tools;
}

/** The unit the console reads from `members` over a plain one. */
function unit(members: Wire = {}): ToolUnit {
  const tools = read([wireUnit(members)]);
  if (tools.units.length !== 1) throw new Error("the read holds one unit");
  return tools.units[0];
}

/** The record's member that agrees with what `units` say is stored. */
function recordOf(units: unknown[]): unknown {
  const families: Record<string, unknown> = {};
  for (const entry of units as Wire[]) {
    if (entry?.kind === "family" && typeof entry.id === "string" && typeof entry.override === "string" && entry.override !== "inherit") {
      families[entry.id] = entry.override;
    }
  }
  return Object.keys(families).length ? { families } : undefined;
}

interface SectionOptions {
  members?: Wire;
  /** The record's `tool_overrides`; by default the one that agrees with the units. */
  record?: unknown;
  asked?: { name?: string };
  /** The digest of the record the form holds; by default the one the read carries. */
  digest?: unknown;
}

/** The section over a read of `units` and the agent's record. */
function section(units: unknown[] = [wireUnit()], options: SectionOptions = {}): ToolsSection {
  const record = "record" in options ? options.record : recordOf(units);
  const digest = "digest" in options ? options.digest : DIGEST;
  return toolsSection(read(units, options.members, options.asked ?? AGENT), parseToolOverrides(record), digest as string | undefined);
}

/** A section that may be changed, over one plain unit. */
const editable = () => section();

const shown = (members: Wire = {}, options: SectionOptions = {}) => {
  const of = section([wireUnit(members)], options);
  return toolUnitShown(of, of.tools.units[0], at);
};

/** The stored choices a record's member reads as. */
function stored(record: unknown): ToolOverrides {
  const parsed = parseToolOverrides(record);
  if (parsed.state === "unreadable") throw new Error("the member is readable");
  return parsed.overrides;
}

describe("reading an agent's tools", () => {
  it("reads the units as the gateway writes them", () => {
    const tools = parseAgentTools({
      profile: "worker",
      spec_digest: "sha256:abc",
      can_change: true,
      units: [
        {
          kind: "family",
          id: "shell",
          preset: "off",
          override: "enable",
          resolved: { state: "on" },
          active: { state: "on", source: "live" },
          usable: { state: "yes" },
          switchable: { enable: true, disable: true },
          tools: ["shell", "shell_job_status"],
        },
        {
          kind: "family",
          id: "workgraph",
          preset: "on",
          override: "inherit",
          resolved: { state: "on", lock: "grant_required" },
          active: { state: "on", source: "recorded", as_of_ms: 1_762_000_000_000 },
          usable: { state: "not_known" },
          switchable: { enable: false, disable: true, reason: "grant_required" },
          grants: ["workgraph_namespace"],
        },
      ],
    }, AGENT);
    expect(tools).toEqual({
      profile: "worker",
      agent: "scout",
      specDigest: "sha256:abc",
      canChange: true,
      changeRefused: false,
      inconsistent: false,
      accessConfigured: "not_known",
      units: [
        {
          kind: "family",
          id: "shell",
          preset: "off",
          override: "enable",
          resolved: { state: "on" },
          active: { state: "on", source: "live" },
          usable: { state: "yes" },
          switchable: { enable: true, disable: true },
          grants: [],
          tools: ["shell", "shell_job_status"],
          entries: [],
        },
        {
          kind: "family",
          id: "workgraph",
          preset: "on",
          override: "inherit",
          resolved: { state: "on", lock: "grant_required" },
          active: { state: "on", source: "recorded", asOfMs: 1_762_000_000_000 },
          usable: { state: "not_known" },
          switchable: { enable: false, disable: true, reason: "grant_required" },
          grants: ["workgraph_namespace"],
          tools: [],
          entries: [],
        },
      ],
    });
  });

  it("offers a change only where the answer says true, and keeps the kind of the refusal it names", () => {
    expect(parseAgentTools({ units: [] }, {})).toEqual({ profile: "", canChange: false, changeRefused: false, inconsistent: false, accessConfigured: "not_known", units: [] });
    expect(parseAgentTools({ can_change: "yes", units: [] }, {})?.canChange).toBe(false);
    const refused = parseAgentTools({ profile: "worker", can_change: false, change_refusal: { kind: "access_denied" }, units: [] }, {});
    expect(refused).toEqual({
      profile: "worker", canChange: false, changeRefusal: "access_denied", changeRefused: true, inconsistent: false, accessConfigured: "not_known", units: [],
    });
    // A refusal the console cannot read is still a refusal.
    for (const refusal of ["access_denied", {}, { kind: 7 }, []]) {
      const unread = parseAgentTools({ can_change: true, change_refusal: refusal, units: [] }, {});
      expect(unread?.changeRefused, JSON.stringify(refusal)).toBe(true);
      expect(unread?.changeRefusal).toBeUndefined();
    }
    expect(parseAgentTools({ can_change: true, change_refusal: null, units: [] }, {})?.changeRefused).toBe(false);
  });

  it("knows whether it was asked for an agent from the call, not from the answer", () => {
    expect(parseAgentTools({ units: [] }, { name: "scout" })?.agent).toBe("scout");
    expect("agent" in (parseAgentTools({ units: [] }, {}) ?? {})).toBe(false);
    // A call that does not say what it asked gets no answer: it is never read as a profile's.
    const unasked = parseAgentTools as unknown as (value: unknown, asked?: unknown) => AgentTools | null;
    for (const asked of [undefined, null, "scout", 7]) expect(unasked({ units: [] }, asked), String(asked)).toBeNull();
    // Nor does a call whose name is there and is no name: it is no question about a profile.
    for (const name of ["", 7, null, {}, ["scout"], true]) expect(unasked({ units: [] }, { name }), JSON.stringify(name)).toBeNull();
    expect(unasked({ units: [] }, { name: undefined })).not.toBeNull();
    // An answer that names an agent does not make the call one for an agent.
    expect("agent" in (parseAgentTools({ name: "scout", agent: "scout", units: [] }, {}) ?? {})).toBe(false);
  });

  it("reads a member the answer leaves out as not known, and a choice it does not offer as not offered", () => {
    const bare = parseAgentTools({ units: [{ kind: "family", id: "memory" }] }, {});
    expect(bare?.units).toEqual([{
      kind: "family",
      id: "memory",
      preset: "not_known",
      override: "not_known",
      resolved: { state: "not_known", lockUnreadable: true },
      active: { state: "not_known", source: "not_known" },
      usable: { state: "not_known" },
      switchable: { enable: false, disable: false },
      grants: [],
      tools: [],
      entries: [],
    }]);
    // "true" as text is no offer.
    expect(unit({ switchable: { enable: "true", disable: 1 } }).switchable).toEqual({ enable: false, disable: false });
  });

  it("reads a lock or grants of the wrong type as not known, not as none", () => {
    // No lock is said by leaving it out, no grant by leaving it out or by an empty list.
    expect(unit({ resolved: { state: "off" } }).resolved).toEqual({ state: "off" });
    expect(unit({ grants: undefined }).grantsUnreadable).toBeUndefined();
    expect(unit({ grants: [] }).grantsUnreadable).toBeUndefined();
    // null says nothing: it is not "none".
    for (const lock of [null, true, 1, {}, ["profile_denies"], ""]) {
      expect(unit({ resolved: { state: "off", lock } }).resolved, JSON.stringify(lock)).toEqual({ state: "off", lockUnreadable: true });
    }
    // A resolved member that is no object says nothing of a lock either.
    expect(unit({ resolved: "off" }).resolved).toEqual({ state: "not_known", lockUnreadable: true });
    for (const grants of [null, "workgraph_namespace", { namespace: true }, 3, ["workgraph_namespace", 7], [""]]) {
      const read = unit({ grants });
      expect(read.grantsUnreadable, JSON.stringify(grants)).toBe(true);
      expect(read.grants).toEqual([]);
    }
    // The row says so, and does not read as if nothing locked it.
    const row = shown({ resolved: { state: "off", lock: true }, grants: "workgraph_namespace" });
    expect(row.mark).toBe("not_known");
    expect(row.lines).toEqual([
      "The agent does not have it now.",
      "Whether something locks it is not known.",
      "Whether it comes with a grant is not known.",
    ]);
    // What a live agent has and can use is still said as it is.
    const on = shown({ preset: "on", resolved: { state: "on", lock: 1 }, active: { state: "on", source: "live" }, usable: { state: "yes" } });
    expect(on.mark).toBe("on");
    expect(on.lines).toEqual(["The agent has it now and can use it.", "Whether something locks it is not known."]);
  });

  it("keeps a token it does not know, and drops a unit without a kind or an id", () => {
    const tools = parseAgentTools({
      units: [
        wireUnit({ kind: "bundle", id: "research", preset: "partly", usable: { state: "no", reason: "quota_spent" } }),
        { id: "nameless" },
        { kind: "family" },
        "shell",
      ],
    }, {});
    expect(tools?.units.map(toolUnitKey)).toEqual(["bundle:research"]);
    expect(tools?.units[0].preset).toBe("partly");
    expect(tools?.units[0].usable).toEqual({ state: "no", reason: "quota_spent" });
    expect(tools?.inconsistent).toBe(false);
  });

  it("keeps the first of two units of one kind and id, and says that the answer contradicts itself", () => {
    const tools = read([
      wireUnit({ id: "shell", preset: "off" }),
      wireUnit({ id: "memory" }),
      wireUnit({ id: "shell", preset: "on", override: "enable" }),
      wireUnit({ kind: "bundle", id: "shell" }),
    ]);
    expect(tools.units.map(toolUnitKey)).toEqual(["family:shell", "family:memory", "bundle:shell"]);
    expect(tools.units[0].preset).toBe("off");
    expect(tools.inconsistent).toBe(true);
    expect(read([wireUnit({ id: "shell" }), wireUnit({ kind: "bundle", id: "shell" })]).inconsistent).toBe(false);
  });

  it("answers null for what is no answer of the read, and has a sentence for it", () => {
    for (const value of [null, undefined, "tools", [], {}, { units: "none" }, { profile: "worker" }]) {
      expect(parseAgentTools(value, AGENT)).toBeNull();
    }
    expect(toolsUnreadableWords(AGENT)).toBe("This agent's tools could not be read.");
    expect(toolsUnreadableWords({})).toBe("The profile's tools could not be read.");
  });
});

describe("a unit reads On only where a live agent has it and can use it", () => {
  const ACTIVE_STATES = ["on", "off", "not_known", "partly"];
  const SOURCES = ["live", "recorded", "none", "not_known", "replayed"];
  const USABLE_STATES = ["yes", "no", "not_known", "maybe"];
  const RESOLVED = [{ state: "on" }, { state: "off" }, { state: "not_known" }, { state: "on", lock: "profile_denies" }, { state: "off", lock: "grant_required" }];
  const OVERRIDES = ["inherit", "enable", "disable"];
  const PRESETS = ["on", "off", "not_known"];

  it("holds for every combination of the four answers", () => {
    let combinations = 0;
    let on = 0;
    for (const state of ACTIVE_STATES) {
      for (const source of SOURCES) {
        for (const usable of USABLE_STATES) {
          for (const resolved of RESOLVED) {
            for (const override of OVERRIDES) {
              for (const preset of PRESETS) {
                combinations += 1;
                const said = JSON.stringify({ state, source, usable, resolved, override, preset });
                const row = shown({ preset, override, resolved, active: { state, source, as_of_ms: 5 }, usable: { state: usable } });
                const liveAndUsable = state === "on" && source === "live" && usable === "yes";
                expect(row.mark === "on", said).toBe(liveAndUsable);
                expect(row.label === "On", said).toBe(liveAndUsable);
                expect(row.tone === "ok", said).toBe(liveAndUsable);
                if (liveAndUsable) on += 1;
                // "Off" is the gateway's word of now too: a live agent that
                // does not have the unit. A stored disable and a next build
                // without the unit never say it.
                const liveAndOff = state === "off" && source === "live";
                if (row.mark === "off" || row.label === "Off") expect(liveAndOff, said).toBe(true);
                if (liveAndOff && !("lock" in resolved)) expect(row.mark, said).toBe("off");
              }
            }
          }
        }
      }
    }
    expect(combinations).toBe(4 * 5 * 4 * 5 * 3 * 3);
    // One state, one source and one answer of use, under every stored and resolved value.
    expect(on).toBe(5 * 3 * 3);
  });

  it("holds whatever reason, offer or kind the unit carries", () => {
    const reasons = [undefined, "not_offered_by_host", "source_connecting", "grant_required", "odd_new_reason"];
    for (const usableReason of reasons) {
      for (const switchReason of reasons) {
        for (const kind of ["family", "bundle"]) {
          for (const enable of [true, false]) {
            const members = (active: Wire, usable: string) => ({
              kind,
              active,
              usable: { state: usable, ...(usableReason ? { reason: usableReason } : {}) },
              switchable: { enable, disable: enable, ...(switchReason ? { reason: switchReason } : {}) },
              resolved: { state: "on" },
              override: "enable",
            });
            const said = JSON.stringify({ usableReason, switchReason, kind, enable });
            // A live agent that has it and can use it reads on, whatever is said beside it.
            expect(shown(members({ state: "on", source: "live" }, "yes")).mark, said).toBe("on");
            // Nothing else does.
            for (const [active, usable] of [
              [{ state: "on", source: "live" }, "no"],
              [{ state: "on", source: "live" }, "not_known"],
              [{ state: "on", source: "recorded" }, "yes"],
              [{ state: "off", source: "live" }, "yes"],
              [{ state: "not_known", source: "none" }, "yes"],
            ] as Array<[Wire, string]>) {
              expect(shown(members(active, usable)).mark, said).not.toBe("on");
            }
          }
        }
      }
    }
  });

  it("never reads a stored enable as on", () => {
    // Enabled and resolved on, for an agent that is not built with it yet.
    const live = shown({ override: "enable", resolved: { state: "on" }, active: { state: "off", source: "live" }, usable: { state: "no", reason: "build_pending" } });
    expect(live.mark).toBe("off");
    expect(live.lines).toEqual([
      "The agent does not have it now.",
      "Its next build includes it. Until then it keeps what it has now.",
    ]);
    // The same for an agent that is not running and has no build on record.
    const unbuilt = shown({ override: "enable", resolved: { state: "on" }, active: { state: "not_known", source: "none" }, usable: { state: "not_known" } });
    expect(unbuilt.mark).toBe("not_running");
    expect(unbuilt.label).toBe("Not running");
    expect(unbuilt.lines).toEqual(["The agent is not running, and no build of it is on record.", "Its next build includes it."]);
  });

  it("never reads what an earlier build had as on", () => {
    const row = shown({
      preset: "on",
      resolved: { state: "on" },
      active: { state: "on", source: "recorded", as_of_ms: 1_762_000_000_000 },
      usable: { state: "yes" },
    });
    expect(row.mark).toBe("not_running");
    expect(row.label).toBe("Not running");
    expect(row.lines).toEqual([
      "The agent is not running. It had this at its last build, at 1762000000000.",
      "Its next build includes it.",
    ]);
    const without = shown({ resolved: { state: "off" }, active: { state: "off", source: "recorded" }, usable: { state: "no" } });
    expect(without.mark).toBe("not_running");
    expect(without.lines).toEqual([
      "The agent is not running. It did not have this at its last build.",
      "Its next build does not include it.",
    ]);
    const unknown = shown({ preset: "on", resolved: { state: "on" },active: { state: "not_known", source: "recorded" }, usable: { state: "not_known" } });
    expect(unknown.mark).toBe("not_running");
    expect(unknown.lines[0]).toBe("The agent is not running. What it had at its last build is not known.");
  });

  it("says a locked unit as locked, with the lock in words", () => {
    const denied = shown({ override: "enable", resolved: { state: "off", lock: "profile_denies" }, active: { state: "off", source: "live" }, usable: { state: "no" } });
    expect(denied.mark).toBe("locked");
    expect(denied.label).toBe("Locked");
    expect(denied.lines).toEqual([
      "The agent does not have it now.",
      "Locked: the profile denies it. A choice made here does not lift it.",
    ]);
    const dormant = shown({ override: "enable", resolved: { state: "on", lock: "profile_read_only" }, active: { state: "on", source: "recorded" }, usable: { state: "not_known" } });
    expect(dormant.mark).toBe("locked");
    expect(dormant.lines[1]).toBe("Locked: the profile is read-only. A choice made here does not lift it.");
  });

  it("says a unit the agent has but cannot use as not usable, with the reason", () => {
    const gated = shown({ preset: "on", resolved: { state: "on" }, active: { state: "on", source: "live" }, usable: { state: "no", reason: "grant_required" } });
    expect(gated.mark).toBe("not_usable");
    expect(gated.label).toBe("Not usable");
    expect(gated.tone).toBe("warn");
    expect(gated.lines).toEqual(["The agent has it now but cannot use it: it needs a grant that has not been given."]);
    const bare = shown({ preset: "on", resolved: { state: "on" },active: { state: "on", source: "live" }, usable: { state: "no" } });
    expect(bare.lines).toEqual(["The agent has it now but cannot use it."]);
    const connecting = shown({ preset: "on", resolved: { state: "on" },active: { state: "on", source: "live" }, usable: { state: "no", reason: "source_connecting" } });
    expect(connecting.mark).toBe("connecting");
    expect(connecting.label).toBe("Connecting");
    expect(connecting.lines).toEqual(["The agent has it now but cannot use it: it is still connecting."]);
  });

  it("says what is not known as not known", () => {
    const use = shown({ preset: "on", resolved: { state: "on" },active: { state: "on", source: "live" }, usable: { state: "not_known" } });
    expect(use.mark).toBe("use_not_known");
    expect(use.label).toBe("Use not known");
    expect(use.lines).toEqual(["The agent has it now. Whether it can use it is not known."]);
    const now = shown({ preset: "on", resolved: { state: "on" },active: { state: "not_known", source: "live" }, usable: { state: "not_known" } });
    expect(now.mark).toBe("not_known");
    expect(now.label).toBe("Not known");
    expect(now.lines).toEqual(["What the agent has now is not known.", "Its next build includes it."]);
    // The profile leaves the family off and nothing is stored for it: "on" for the next build is then by
    // something the console cannot name, and the family is not said to be included, of a running agent too.
    const unexplained = { preset: "off", resolved: { state: "on" } };
    expect(shown({ ...unexplained, active: { state: "not_known", source: "live" }, usable: { state: "not_known" } }).lines)
      .toEqual(["What the agent has now is not known.", "What its next build includes of it is not known."]);
    expect(shown({ ...unexplained, active: { state: "on", source: "live" }, usable: { state: "yes" } }).lines)
      .toEqual(["The agent has it now and can use it.", "What its next build includes of it is not known. Until then it keeps what it has now."]);
    const enabled = shown({ override: "enable", resolved: { state: "on" }, active: { state: "not_known", source: "live" }, usable: { state: "not_known" } });
    expect(enabled.lines).toEqual(["What the agent has now is not known.", "Its next build includes it."]);
    const next = shown({ resolved: {}, active: { state: "off", source: "live" }, usable: { state: "no" } });
    expect(next.mark).toBe("off");
    expect(next.lines).toEqual(["The agent does not have it now.", "What its next build includes is not known."]);
    const nothing = shown({ resolved: undefined, active: undefined, usable: undefined });
    expect(nothing.mark).toBe("not_known");
    expect(nothing.lines).toEqual([
      "What the agent has now is not known.",
      "What its next build includes is not known.",
      "Whether something locks it is not known.",
    ]);
  });

  it("says a unit the host does not offer as not offered, by whichever member says so", () => {
    const all = shown({
      override: "enable",
      resolved: { state: "off", lock: "not_offered_by_host" },
      active: { state: "off", source: "live" },
      usable: { state: "no", reason: "not_offered_by_host" },
      switchable: { enable: false, disable: true, reason: "not_offered_by_host" },
    });
    expect(all.mark).toBe("not_offered");
    expect(all.label).toBe("Not offered");
    expect(all.lines).toEqual([
      "The agent does not have it now.",
      "Locked: this team does not offer it. A choice made here does not lift it.",
    ]);
    // Each member alone says it, and the row says it once.
    const byLock = shown({ resolved: { state: "off", lock: "not_offered_by_host" } });
    expect(byLock.mark).toBe("not_offered");
    expect(byLock.lines).toEqual([
      "The agent does not have it now.",
      "Locked: this team does not offer it. A choice made here does not lift it.",
    ]);
    const byUse = shown({ usable: { state: "no", reason: "not_offered_by_host" } });
    expect(byUse.mark).toBe("not_offered");
    expect(byUse.lines).toEqual(["The agent does not have it now.", "This team does not offer it."]);
    const byChoice = shown({ switchable: { enable: false, disable: false, reason: "not_offered_by_host" } });
    expect(byChoice.mark).toBe("not_offered");
    expect(byChoice.lines).toEqual(["The agent does not have it now.", "This team does not offer it."]);
    // An agent that is not running.
    const dormant = shown({ active: { state: "off", source: "recorded" }, switchable: { enable: false, disable: false, reason: "not_offered_by_host" } });
    expect(dormant.mark).toBe("not_offered");
    // A lock of another name beside it: still not offered, and the lock is said on its line.
    const both = shown({ resolved: { state: "off", lock: "profile_denies" }, switchable: { enable: false, disable: false, reason: "not_offered_by_host" } });
    expect(both.mark).toBe("not_offered");
    expect(both.lines).toEqual([
      "The agent does not have it now.",
      "Locked: the profile denies it. A choice made here does not lift it.",
      "This team does not offer it.",
    ]);
  });

  it("says a family the profile's gate mounts closed as locked by the gate, and that the team does not offer it to an enable at the choice alone", () => {
    // The gateway's answer for a family the team's definition offers to no agent's enable, and that the profile's
    // tool grant gate names: the next build mounts it, closed. "Not offered" is the reason of the switch only.
    const gated = {
      preset: "off",
      resolved: { state: "on", lock: "grant_required" },
      active: { state: "not_known", source: "none" },
      usable: { state: "no", reason: "grant_required" },
      switchable: { enable: false, disable: true, reason: "not_offered_by_host" },
    };
    expect(shown(gated)).toEqual({
      mark: "locked",
      label: "Locked",
      tone: "warn",
      lines: [
        "The agent is not running, and no build of it is on record.",
        "Locked: it needs a grant that has not been given. A choice made here does not lift it.",
      ],
    });
    // The choice says why an enable is not taken, and "as the profile says" promises no build.
    const over = section([wireUnit(gated)]);
    const choices = toolChoiceOptions(over, over.tools.units[0]);
    expect(choices.map((option) => option.offered)).toEqual([true, false]);
    expect(choices[1].why).toBe("It cannot be enabled here: this team does not offer it.");
    expect(choices[0].hint).toBe("The profile leaves it off. A lock applies to it.");
    // A running agent that has it closed: what it has comes first, and the lock is said once.
    expect(shown({ ...gated, active: { state: "on", source: "live" } })).toMatchObject({
      mark: "not_usable",
      lines: [
        "The agent has it now but cannot use it: it needs a grant that has not been given.",
        "Locked: it needs a grant that has not been given. A choice made here does not lift it.",
      ],
    });
    // A new agent of such a profile.
    expect(shown(gated, { asked: {} }).lines).toEqual([
      "There is no agent yet.",
      "Locked: it needs a grant that has not been given. A choice made here does not lift it.",
    ]);
    // Where the next build does not include the family, the switch's reason is the unit's, as before.
    const out = shown({ ...gated, override: "disable", resolved: { state: "off" }, usable: { state: "no" } });
    expect(out.mark).toBe("not_offered");
    expect(out.lines).toEqual(["The agent is not running, and no build of it is on record.", "Its next build does not include it.", "This team does not offer it."]);
    // Shared work items: an enable is refused for the family's own reason, and "not offered" is only ever the lock.
    const work = shown({ id: "workgraph", preset: "off", resolved: { state: "off", lock: "not_offered_by_host" }, active: { state: "not_known", source: "none" },
      usable: { state: "no", reason: "not_offered_by_host" }, switchable: { enable: false, disable: true, reason: "grants_authority" } });
    expect(work.mark).toBe("not_offered");
    expect(work.lines).toEqual(["The agent is not running, and no build of it is on record.", "Locked: this team does not offer it. A choice made here does not lift it."]);
  });

  it("gives what a live agent has precedence over not offered", () => {
    const reason = { enable: false, disable: true, reason: "not_offered_by_host" };
    // It has the unit and can use it: on, with the rest on a line.
    const on = shown({ preset: "on", resolved: { state: "on" },active: { state: "on", source: "live" }, usable: { state: "yes" }, switchable: reason });
    expect(on.mark).toBe("on");
    expect(on.lines).toEqual(["The agent has it now and can use it.", "This team does not offer it."]);
    // It has the unit: the mark never hides that.
    const unknown = shown({ preset: "on", resolved: { state: "on" },active: { state: "on", source: "live" }, usable: { state: "not_known" }, switchable: reason });
    expect(unknown.mark).toBe("use_not_known");
    expect(unknown.lines).toEqual(["The agent has it now. Whether it can use it is not known.", "This team does not offer it."]);
    const unusable = shown({ preset: "on", resolved: { state: "on" },active: { state: "on", source: "live" }, usable: { state: "no", reason: "not_offered_by_host" }, switchable: reason });
    expect(unusable.mark).toBe("not_usable");
    expect(unusable.lines).toEqual(["The agent has it now but cannot use it: this team does not offer it."]);
  });

  it("says what a live agent has now, and what its next build changes", () => {
    // On and usable: nothing to add.
    const on = shown({ preset: "on", resolved: { state: "on" }, active: { state: "on", source: "live" }, usable: { state: "yes" } });
    expect(on).toEqual({ mark: "on", label: "On", tone: "ok", lines: ["The agent has it now and can use it."] });
    // On now, disabled for the next build: it is still on, and the row says until when.
    const leaving = shown({ preset: "on", override: "disable", resolved: { state: "off" }, active: { state: "on", source: "live" }, usable: { state: "yes" } });
    expect(leaving.mark).toBe("on");
    expect(leaving.lines).toEqual([
      "The agent has it now and can use it.",
      "Its next build does not include it. Until then it keeps what it has now.",
      TOOL_CHOICE_IS_NO_REVOCATION,
    ]);
    // On now, locked at the next build: what the agent can do now is not said to be less.
    const lockedNext = shown({ resolved: { state: "off", lock: "profile_denies" }, active: { state: "on", source: "live" }, usable: { state: "yes" } });
    expect(lockedNext.mark).toBe("on");
    expect(lockedNext.lines).toEqual([
      "The agent has it now and can use it.",
      "Locked: the profile denies it. A choice made here does not lift it.",
    ]);
    // Off, and staying off.
    expect(shown().lines).toEqual(["The agent does not have it now."]);
  });

  it("names the grants a unit comes with", () => {
    const one = shown({ id: "workgraph", grants: ["workgraph_namespace"] });
    // The two grants the gateway names have words of their own; the token is not shown.
    expect(one.lines.at(-1)).toBe("When an agent has it, it comes with a grant: the team's shared work.");
    expect(shown({ id: "mob", grants: ["spawn_profiles"] }).lines.at(-1)).toBe("When an agent has it, it comes with a grant: creating agents of the team's profiles.");
    // A grant this console has no words for is shown as its own words, never as the token; a name every object has is one.
    const two = shown({ grants: ["workgraph_namespace", "spawn-profiles", "constructor"] });
    expect(two.lines.at(-1)).toBe("When an agent has it, it comes with grants: the team's shared work, spawn profiles, constructor.");
    // It is said of the family, mounted or not: it is no statement that the agent holds the grant now.
    expect(shown({ id: "workgraph", grants: ["workgraph_namespace"], resolved: { state: "off" } }).lines.at(-1)).toBe("When an agent has it, it comes with a grant: the team's shared work.");
  });
});

describe("a saved disable is a setting, not a state of now", () => {
  it("reads on while a live agent still has the unit, and says that nothing was taken back", () => {
    const row = shown({ preset: "on", override: "disable", resolved: { state: "off" }, active: { state: "on", source: "live" }, usable: { state: "yes" } });
    expect(row.mark).toBe("on");
    expect(row.label).toBe("On");
    expect(row.lines).toEqual([
      "The agent has it now and can use it.",
      "Its next build does not include it. Until then it keeps what it has now.",
      "A saved choice is a setting for the agent's next build: it takes no grant back and stops nothing the agent is doing now.",
    ]);
    expect(row.lines.at(-1)).toBe(TOOL_CHOICE_IS_NO_REVOCATION);
    // The same where the agent has it and cannot use it for another reason.
    const gated = shown({ preset: "on", override: "disable", resolved: { state: "off" }, active: { state: "on", source: "live" }, usable: { state: "no", reason: "grant_required" } });
    expect(gated.mark).toBe("not_usable");
    expect(gated.lines.at(-1)).toBe(TOOL_CHOICE_IS_NO_REVOCATION);
  });

  it("reads off only once the gateway says that the agent does not have it", () => {
    const built = shown({ preset: "on", override: "disable", resolved: { state: "off" }, active: { state: "off", source: "live" }, usable: { state: "no" } });
    expect(built.mark).toBe("off");
    expect(built.lines).toEqual(["The agent does not have it now."]);
  });

  it("never reads off for an agent that is not running", () => {
    // Its last build had the unit: a warm revival would still have it.
    const dormant = shown({
      preset: "on", override: "disable", resolved: { state: "off" },
      active: { state: "on", source: "recorded", as_of_ms: 7 }, usable: { state: "not_known" },
    });
    expect(dormant.mark).toBe("not_running");
    expect(dormant.label).toBe("Not running");
    expect(dormant.lines).toEqual([
      "The agent is not running. It had this at its last build, at 7.",
      "Its next build does not include it.",
    ]);
    const unbuilt = shown({ preset: "on", override: "disable", resolved: { state: "off" }, active: { state: "not_known", source: "none" }, usable: { state: "not_known" } });
    expect(unbuilt.mark).toBe("not_running");
    expect(unbuilt.lines).toEqual(["The agent is not running, and no build of it is on record.", "Its next build does not include it."]);
    const unknown = shown({ preset: "on", override: "disable", resolved: { state: "off" }, active: { state: "not_known", source: "live" }, usable: { state: "not_known" } });
    expect(unknown.mark).toBe("not_known");
    expect(unknown.lines).toEqual(["What the agent has now is not known.", "Its next build does not include it."]);
  });

  it("says nothing of a taken-back grant where no disable is stored", () => {
    // The profile left the unit out since the agent was built: no choice of the agent's.
    const row = shown({ preset: "off", override: "inherit", resolved: { state: "off" }, active: { state: "on", source: "live" }, usable: { state: "yes" } });
    expect(row.mark).toBe("on");
    expect(row.lines).toEqual([
      "The agent has it now and can use it.",
      "Its next build does not include it. Until then it keeps what it has now.",
    ]);
  });
});

describe("a read for a profile alone, before there is an agent", () => {
  const NEW = { asked: {} };

  it("speaks of no agent that is running, stopped or built, whatever the answer says of one", () => {
    for (const active of [
      { state: "not_known", source: "none" },
      { state: "on", source: "live" },
      { state: "off", source: "live" },
      { state: "on", source: "recorded", as_of_ms: 9 },
      undefined,
    ]) {
      for (const usable of ["yes", "no", "not_known"]) {
        const row = shown({ preset: "on", resolved: { state: "on" }, active, usable: { state: usable } }, NEW);
        const said = JSON.stringify({ active, usable });
        expect(row.mark, said).toBe("no_agent");
        expect(row.label, said).toBe("No agent yet");
        expect(row.tone, said).toBe("neutral");
        expect(row.lines, said).toEqual(["There is no agent yet.", "As the profile stands, a new agent's first build includes it."]);
        for (const line of row.lines) expect(line).not.toMatch(/not running|last build|has it now|does not have it|keeps what/);
      }
    }
  });

  it("says what a new agent's first build includes, a lock, and what is not known", () => {
    expect(shown({ resolved: { state: "off" } }, NEW).lines).toEqual([
      "There is no agent yet.",
      "As the profile stands, a new agent's first build does not include it.",
    ]);
    expect(shown({ resolved: { state: "not_known" } }, NEW).lines).toEqual([
      "There is no agent yet.",
      "What a new agent's first build includes is not known.",
    ]);
    expect(shown({ resolved: { state: "on", lock: "profile_read_only" }, grants: ["workgraph_namespace"] }, NEW).lines).toEqual([
      "There is no agent yet.",
      "Locked: the profile is read-only. A choice made here does not lift it.",
      "When an agent has it, it comes with a grant: the team's shared work.",
    ]);
    expect(shown({ switchable: { enable: false, disable: false, reason: "not_offered_by_host" } }, NEW).lines).toEqual([
      "There is no agent yet.",
      "As the profile stands, a new agent's first build does not include it.",
      "This team does not offer it.",
    ]);
  });

  it("is keyed on the call, not on what the answer says the source is", () => {
    // The same answer, asked for an agent: an agent that is not running.
    const members = { preset: "on", resolved: { state: "on" }, active: { state: "not_known", source: "none" }, usable: { state: "not_known" } };
    expect(shown(members).mark).toBe("not_running");
    expect(shown(members, NEW).mark).toBe("no_agent");
  });

  it("says the choices, the notes and an unsaved choice without an agent that exists", () => {
    const of = section([wireUnit({ preset: "on" })], NEW);
    expect(of.state).toEqual({ mode: "editable" });
    const options = toolChoiceOptions(of, of.tools.units[0]);
    expect(options.map((option) => option.hint)).toEqual([
      "The profile turns it on: the agent's first build includes it.",
      // The profile turns it on already: an enable restates it.
      "The profile already turns it on: the host keeps this choice as following the profile.",
    ]);
    expect(toolsSectionNotes(of)).toEqual([
      "These choices are the new agent's own. The shared profile is not changed here, and other agents of the profile keep its tools.",
      "A choice made here connects the agent to no other agent. Where a tool comes with a grant, its row says so.",
    ]);
    expect(toolChoiceUnsavedNote(of, "enable")).toBe("Not created yet. Your choice is sent when you create the agent; the state shown here is the profile's.");
    // Two choices, and none that takes a family away.
    expect(options.map((option) => option.label)).toEqual(["As the profile says", "Enable for the new agent"]);
    for (const text of [...toolsSectionNotes(of), toolChoiceUnsavedNote(of, "enable"), ...options.flatMap((option) => [option.label, option.hint])]) {
      expect(text).not.toMatch(/next build|doing now|as it was read|this agent/);
    }
  });

  it("has words of its own wherever a row or the section would speak of this agent", () => {
    const texts: string[] = [];
    // A choice that is not offered, with and without a reason.
    const closed = section([
      wireUnit({ switchable: { enable: false, disable: false } }),
      wireUnit({ id: "memory", switchable: { enable: false, disable: false, reason: "profile_denies" } }),
    ], NEW);
    const [shellOptions, memoryOptions] = closed.tools.units.map((entry) => toolChoiceOptions(closed, entry));
    expect(shellOptions[1].why).toBe("It cannot be enabled for a new agent.");
    // There is no third choice to say anything of.
    expect(shellOptions).toHaveLength(2);
    expect(memoryOptions[1].why).toBe("It cannot be enabled here: the profile denies it.");
    texts.push(...shellOptions.flatMap((option) => [option.label, option.hint, option.why ?? ""]));
    // A row without a control: nothing is stored for an agent that does not exist, whatever the answer says.
    for (const override of [undefined, "inherit", "enable", "not_known"]) {
      const of = section([wireUnit({ id: "comms", preset: "on", override })], NEW);
      const control = toolUnitControl(of, of.tools.units[0]);
      expect(control, String(override)).toEqual({
        kind: "read_only",
        stored: "A new agent follows the profile. The profile turns it on.",
        why: "It cannot be switched: every build includes it.",
      });
      expect(toolStoredChoiceWords(of, of.tools.units[0])).toBe("A new agent follows the profile. The profile turns it on.");
      texts.push(control.kind === "read_only" ? control.stored : "");
    }
    // A caller who may not choose.
    const why = (members: Wire) => {
      const state = section([wireUnit()], { ...NEW, members }).state;
      if (state.mode !== "read_only") throw new Error("the section is read-only");
      texts.push(state.why);
      return state.why;
    };
    const plain = "Tool choices cannot be made for a new agent here. The profile's tools are shown as they are.";
    expect(why({ can_change: false })).toBe(plain);
    // A caller who is refused is told that someone else can only where the page says that the host lists an admin.
    expect(why({ can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN })).toBe(NEW_DENIED_SOMEONE_CAN);
    expect(why({ can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_NO_ADMIN })).toBe(`${NEW_DENIED} ${NOBODY_CAN}`);
    expect(why({ can_change: false, change_refusal: { kind: "access_denied" } })).toBe(NEW_DENIED);
    expect(why({ can_change: false, change_refusal: { kind: "change_denied" } }))
      .toBe("The host's rules do not allow tool choices for a new agent. The profile's tools are shown as they are.");
    expect(why({ can_change: false, change_refusal: { kind: "owner_read_only" } })).toBe(plain);
    expect(why({ can_change: false, change_refusal: { kind: "read_only" } })).toBe("This console is read-only. The tools are shown as they are.");
    expect(why({ can_change: true, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN })).toBe(NEW_DENIED_SOMEONE_CAN);
    for (const text of texts) expect(text).not.toMatch(/this agent/i);
  });

  it("has no record to agree with, so what the units say is stored does not close it", () => {
    // A read for a profile alone that leaves the stored choice out.
    const of = section([wireUnit({ override: undefined })], { asked: {}, record: undefined });
    expect(of.state).toEqual({ mode: "editable" });
  });
});

describe("a unit and a reason in words", () => {
  it("names each family as people read it, and a unit it has no words for by its id in words", () => {
    const title = (id: string, kind = "family") => toolUnitTitle({ kind, id });
    expect(["builtins", "shell", "memory", "schedule", "image_generation", "workgraph", "mob", "comms"].map((id) => title(id))).toEqual([
      "Built-in tools", "Shell", "Memory", "Schedules", "Image generation", "Shared work items", "Team management", "Messaging",
    ]);
    expect(title("web_search")).toBe("Web search");
    expect(title("issue-tracker", "mcp_server")).toBe("Issue tracker");
    // A unit of another kind is not a family of the same id.
    expect(title("shell", "bundle")).toBe("Shell");
    expect(toolUnitHint({ kind: "bundle", id: "shell" })).toBe("");
    expect(toolUnitHint({ kind: "family", id: "shell" })).toBe("Running commands on the host.");
    expect(toolUnitHint({ kind: "family", id: "web_search" })).toBe("");
    // A family whose id is a name every object has is a unit without words.
    expect(title("constructor")).toBe("Constructor");
    expect(toolUnitHint({ kind: "family", id: "toString" })).toBe("");
  });

  it("says each reason in words and never as its token", () => {
    const tokens = [
      "profile_denies", "profile_read_only", "grant_required", "grant_expired", "grant_revoked", "grant_unavailable",
      "not_offered_by_host", "build_pending", "source_connecting", "always_on", "grants_authority",
    ];
    for (const token of tokens) {
      const words = toolReasonWords(token);
      expect(words, token).not.toContain("_");
      expect(words, token).not.toBe(token.replace(/_/g, " "));
    }
    // A reason the console has no words for: its own words.
    expect(toolReasonWords("provider_key_missing")).toBe("provider key missing");
    expect(toolReasonWords("Not-Callable.now")).toBe("not callable now");
    expect(toolReasonWords("hasOwnProperty")).toBe("hasownproperty");
    const row = shown({ preset: "on", resolved: { state: "on" },active: { state: "on", source: "live" }, usable: { state: "no", reason: "provider_key_missing" } });
    expect(row.lines).toEqual(["The agent has it now but cannot use it: provider key missing."]);
  });

  it("writes no token of the wire into a row", () => {
    const rows = [
      shown({ override: "enable", resolved: { state: "on", lock: "grant_required" }, active: { state: "on", source: "recorded", as_of_ms: 9 }, usable: { state: "not_known" } }),
      shown({ resolved: { state: "off", lock: "odd_new_lock" }, active: { state: "off", source: "live" }, usable: { state: "no", reason: "odd_new_reason" }, grants: ["odd_new_grant"] }),
      shown({ resolved: { state: "not_known" }, active: { state: "not_known", source: "not_known" }, usable: { state: "not_known" } }),
      shown({ resolved: { state: "off", lock: "odd_new_lock" }, grants: ["odd_new_grant"] }, { asked: {} }),
    ];
    for (const row of rows) {
      for (const text of [row.label, ...row.lines]) expect(text).not.toMatch(/_/);
    }
  });
});

describe("the choices of a unit's row", () => {
  const options = (members: Wire = {}, of: SectionOptions = {}) => {
    const built = section([wireUnit(members)], of);
    return toolChoiceOptions(built, built.tools.units[0]);
  };
  const offered = (members: Wire = {}) => Object.fromEntries(options(members).map((option) => [option.value, option.offered]));

  it("lists two choices, none of them is called on, and none takes a family away", () => {
    const listed = options();
    expect(listed.map((option) => [option.value, option.label])).toEqual([
      ["inherit", "As the profile says"],
      ["enable", "Enable for this agent"],
    ]);
    for (const option of listed) expect(/\bon\b/i.test(option.label)).toBe(false);
    // No disable is listed, whatever the answer says of one, and whatever the record holds.
    for (const members of [
      { switchable: { enable: true, disable: true } },
      { switchable: { enable: false, disable: true } },
      { preset: "on", override: "disable", resolved: { state: "off" } },
    ]) {
      expect(options(members).map((option) => option.value), JSON.stringify(members)).toEqual(["inherit", "enable"]);
    }
  });

  it("says what the profile says and what the agent's next build then includes", () => {
    const hint = (preset: string) => options({ preset })[0].hint;
    expect(hint("on")).toBe("The profile turns it on: the agent's next build includes it.");
    expect(hint("off")).toBe("The profile leaves it off: the agent's next build does not include it.");
    expect(hint("not_known")).toBe("What the profile says is not known, so what the agent's next build includes is not known.");
    expect(hint("partly")).toBe("What the profile says is not known, so what the agent's next build includes is not known.");
    // The profile leaves it off here: the enable is a choice of the agent's own.
    expect(options().map((option) => option.hint).slice(1)).toEqual([
      "Its next build includes it, unless something locks it.",
    ]);
    // Where the profile turns it on, the enable restates it, and says so.
    expect(options({ preset: "on" }).map((option) => option.hint).slice(1)).toEqual([
      "The profile already turns it on: the host keeps this choice as following the profile.",
    ]);
    // Where the profile's word is not known, it restates nothing.
    expect(options({ preset: "not_known" }).map((option) => option.hint).slice(1)).toEqual([
      "Its next build includes it, unless something locks it.",
    ]);
  });

  it("does not promise a build that a lock or the host stands against when it hands a unit back", () => {
    const hint = (members: Wire) => options({ preset: "on", override: "disable", ...members })[0].hint;
    // Nothing stands against it.
    expect(hint({ resolved: { state: "off" } })).toBe("The profile turns it on: the agent's next build includes it.");
    // A lock, or a host that does not offer the unit: what the profile says, and that a lock applies. Nothing of the build.
    const caveat = "The profile turns it on. A lock applies to it.";
    expect(hint({ resolved: { state: "off", lock: "profile_denies" } })).toBe(caveat);
    expect(hint({ resolved: { state: "off", lock: "not_offered_by_host" } })).toBe(caveat);
    expect(hint({ resolved: { state: "off" }, usable: { state: "no", reason: "not_offered_by_host" } })).toBe(caveat);
    expect(hint({ resolved: { state: "off" }, switchable: { enable: false, disable: true, reason: "not_offered_by_host" } })).toBe(caveat);
    // A lock the console could not read: nothing is said of the build.
    expect(hint({ resolved: { state: "off", lock: 7 } })).toBe("The profile turns it on.");
    expect(hint({ resolved: { state: "off", lock: null } })).toBe("The profile turns it on.");
    expect(hint({ resolved: undefined })).toBe("The profile turns it on.");
    expect(options({ preset: "off", resolved: { state: "off", lock: 7 } })[0].hint).toBe("The profile leaves it off.");
    // A profile that leaves it off decides no build either where a lock stands: a family the profile's grant gate
    // names is mounted closed whatever the profile's switch says (the gateway's read answers it on, and locked).
    expect(options({ preset: "off", resolved: { state: "off", lock: "profile_denies" } })[0].hint).toBe("The profile leaves it off. A lock applies to it.");
    const gated = { preset: "off", resolved: { state: "on", lock: "grant_required" }, switchable: { enable: false, disable: true, reason: "grant_required" } };
    expect(options(gated)[0].hint).toBe("The profile leaves it off. A lock applies to it.");
    expect(options(gated)[0].hint).not.toMatch(/build/);
    expect(options({ preset: "not_known", resolved: { state: "not_known", lock: "not_offered_by_host" } })[0].hint)
      .toBe("What the profile says is not known. A lock applies to it.");
    // The row beside the caveat reads locked, and the two do not contradict each other.
    expect(shown({ preset: "on", override: "disable", resolved: { state: "off", lock: "profile_denies" } }).mark).toBe("locked");
  });

  it("offers a choice as the gateway says, with the reason where it does not", () => {
    expect(offered()).toEqual({ inherit: true, enable: true });
    const locked = options({ switchable: { enable: false, disable: true, reason: "not_offered_by_host" } });
    expect(locked.map((option) => option.offered)).toEqual([true, false]);
    expect(locked[1].why).toBe("It cannot be enabled here: this team does not offer it.");
    expect(locked[0].why).toBeUndefined();
    // What the answer says of a disable changes nothing of the two choices.
    const pinned = options({ switchable: { enable: true, disable: false } });
    expect(pinned.map((option) => option.offered)).toEqual([true, true]);
    expect(pinned.map((option) => option.why)).toEqual([undefined, undefined]);
    const refused = options({ switchable: { enable: false, disable: false } });
    expect(refused[1].why).toBe("It cannot be enabled for this agent.");
    // An answer that offers nothing offers nothing, and only `true` is an offer.
    expect(offered({ switchable: undefined })).toEqual({ inherit: true, enable: false });
    expect(offered({ switchable: { enable: "true", disable: 1 } })).toEqual({ inherit: true, enable: false });
    expect(offered({ switchable: { enable: {}, disable: "yes" } })).toEqual({ inherit: true, enable: false });
  });

  it("says why a choice is not offered in the gateway's reason, for a family it has no rule of its own for", () => {
    const authority = options({ id: "deploy", switchable: { enable: false, disable: true, reason: "grants_authority" } });
    expect(authority.map((option) => option.offered)).toEqual([true, false]);
    expect(authority[1].why).toBe("It cannot be enabled here: it gives an agent authority beyond a tool.");
    const always = options({ id: "heartbeat", switchable: { enable: false, disable: false, reason: "always_on" } });
    expect(always[1].why).toBe("It cannot be enabled here: every build includes it.");
    expect(always).toHaveLength(2);
    // The reasons the gateway sends for the three families the console has its own words for change nothing.
    expect(options({ id: "comms", preset: "on", switchable: { enable: false, disable: false, reason: "always_on" } }).map((option) => option.why))
      .toEqual(Array(2).fill("It cannot be switched: every build includes it."));
    expect(options({ id: "mob", switchable: { enable: false, disable: true, reason: "grants_authority" } })[1].why)
      .toBe("It cannot be enabled here: it lets an agent create and connect other agents, which is more than a tool.");
    expect(shown({ id: "mob", switchable: { enable: false, disable: true, reason: "grants_authority" } }).mark).toBe("off");
  });

  it("lists no choice at all where the section is read-only", () => {
    expect(options({}, { members: { can_change: false } })).toEqual([]);
    expect(options({ id: "mob" }, { members: { can_change: false } })).toEqual([]);
    expect(options({ kind: "bundle", id: "research" }, { members: { can_change: false } })).toEqual([]);
    expect(options({}, { record: "enable" })).toEqual([]);
  });

  it("never offers to enable team management or shared work items, whatever the read offers", () => {
    const mob = options({ id: "mob", switchable: { enable: true, disable: true } });
    expect(mob.map((option) => option.offered)).toEqual([true, false]);
    expect(mob[1].why).toBe("It cannot be enabled here: it lets an agent create and connect other agents, which is more than a tool.");
    const workgraph = options({ id: "workgraph", switchable: { enable: true, disable: true } });
    expect(workgraph.map((option) => option.offered)).toEqual([true, false]);
    expect(workgraph[1].why).toBe("It cannot be enabled here: it comes with a grant over the team's shared work, which is more than a tool.");
    // Nor to take one away: handing it back to the profile is all that is left.
    expect(offered({ id: "mob", switchable: { enable: false, disable: false } })).toEqual({ inherit: true, enable: false });
  });

  it("offers to hand team management or shared work items back to the profile, and says what the next build then includes", () => {
    for (const id of ["mob", "workgraph"]) {
      // A disable is stored and the profile has the family: handing it back brings it back.
      const back = options({ id, preset: "on", override: "disable", resolved: { state: "off" }, switchable: { enable: false, disable: true } });
      expect(back[0], id).toEqual({
        value: "inherit",
        label: "As the profile says",
        hint: "The profile turns it on: the agent's next build includes it.",
        offered: true,
      });
      expect(back[1].offered, id).toBe(false);
      // The profile leaves it out: handing it back says that too.
      const out = options({ id, preset: "off", override: "disable", resolved: { state: "off" } });
      expect(out[0].hint, id).toBe("The profile leaves it off: the agent's next build does not include it.");
    }
  });

  it("offers no choice for messaging, and says so of the choice, not of now", () => {
    const comms = options({ id: "comms", preset: "on", switchable: { enable: true, disable: true } });
    expect(comms.map((option) => option.offered)).toEqual([false, false]);
    expect(new Set(comms.map((option) => option.why))).toEqual(new Set(["It cannot be switched: every build includes it."]));
    for (const option of comms) expect(option.why).not.toMatch(/always on|is on\b/i);
  });

  it("takes the state of the messaging row from the read, like every other row", () => {
    const comms = (members: Wire) => shown({ id: "comms", preset: "on", resolved: { state: "on" }, ...members });
    expect(comms({ active: { state: "on", source: "live" }, usable: { state: "yes" } }).mark).toBe("on");
    expect(comms({ active: { state: "on", source: "live" }, usable: { state: "no", reason: "source_connecting" } }).mark).toBe("connecting");
    expect(comms({ active: { state: "on", source: "live" }, usable: { state: "no" } }).mark).toBe("not_usable");
    expect(comms({ active: { state: "on", source: "recorded" }, usable: { state: "not_known" } }).mark).toBe("not_running");
    expect(comms({ active: { state: "not_known", source: "none" }, usable: { state: "not_known" } }).mark).toBe("not_running");
    expect(comms({ active: { state: "off", source: "live" }, usable: { state: "no" } }).mark).toBe("off");
  });

  it("offers no choice for a kind of unit it cannot write", () => {
    const bundle = options({ kind: "bundle", id: "research" });
    expect(bundle.map((option) => option.offered)).toEqual([false, false]);
    expect(bundle[0].why).toBe("This console cannot change it.");
  });
});

describe("the stored choices of a record", () => {
  it("reads a record without the member as no choice", () => {
    expect(parseToolOverrides(undefined)).toEqual({ state: "absent", overrides: { families: {}, rest: {} } });
    expect(parseToolOverrides(null)).toEqual({ state: "absent", overrides: { families: {}, rest: {} } });
    expect(noStoredToolOverrides()).toEqual({ state: "absent", overrides: { families: {}, rest: {} } });
    expect(noToolOverrides()).toEqual({ families: {}, rest: {} });
  });

  it("reads the member as the record writes it", () => {
    expect(parseToolOverrides({ families: { shell: "enable", memory: "disable" } })).toEqual({
      state: "readable",
      overrides: { families: { shell: "enable", memory: "disable" }, rest: {} },
    });
    expect(parseToolOverrides({})).toEqual({ state: "readable", overrides: { families: {}, rest: {} } });
    expect(parseToolOverrides({ families: {} })).toEqual({ state: "readable", overrides: { families: {}, rest: {} } });
    expect(parseToolOverrides({ families: null })).toEqual({ state: "readable", overrides: { families: {}, rest: {} } });
    // A family that says inherit has no choice of its own.
    expect(parseToolOverrides({ families: { shell: "inherit", memory: "disable" } })).toEqual({
      state: "readable",
      overrides: { families: { memory: "disable" }, rest: {} },
    });
    expect(hasToolOverrides(stored({ families: {} }))).toBe(false);
    expect(hasToolOverrides(stored({ families: { shell: "enable" } }))).toBe(true);
  });

  it("reads a member that is there and that it cannot read as unreadable, never as no choice", () => {
    for (const member of [
      "enable",
      7,
      true,
      [],
      [{ families: { shell: "enable" } }],
      { families: "shell" },
      { families: ["shell"] },
      { families: 3 },
      { families: { shell: 1 } },
      { families: { shell: "" } },
      { families: { shell: null } },
      { families: { shell: { choice: "enable" } } },
      { families: { shell: "enable", memory: true } },
    ]) {
      expect(parseToolOverrides(member), JSON.stringify(member)).toEqual({ state: "unreadable" });
    }
  });

  it("holds a family whose id is a name every object has as a choice of its own, and no other as one", () => {
    const record = JSON.parse('{"families":{"__proto__":"enable","constructor":"disable"}}');
    const overrides = stored(record);
    expect(Object.keys(overrides.families).sort()).toEqual(["__proto__", "constructor"]);
    const choice = (id: string, of = overrides) => toolChoiceOf(of, { kind: "family", id, override: "inherit" });
    expect(choice("__proto__")).toBe("enable");
    expect(choice("constructor")).toBe("disable");
    // No choice is stored for these: they read as none, not as what every object carries.
    for (const id of ["constructor", "toString", "hasOwnProperty", "__proto__", "valueOf"]) {
      expect(choice(id, noToolOverrides()), id).toBe("inherit");
      expect(choice(id, stored({ families: { shell: "enable" } })), id).toBe("inherit");
    }
  });
});

describe("a form's choices", () => {
  const shell = wireUnit({ id: "shell" });
  const memory = wireUnit({ id: "memory" });
  const both = () => section([shell, memory]);
  const unitOf = (of: ToolsSection, id: string) => {
    const found = of.tools.units.find((entry) => entry.id === id);
    if (!found) throw new Error(`the read lists ${id}`);
    return found;
  };

  it("starts from what the record holds", () => {
    const of = section([wireUnit({ id: "shell", override: "enable" }), memory]);
    expect(toolDraftOf(of)).toEqual({ families: { shell: "enable" }, rest: {} });
    expect(toolDraftOf(both())).toEqual({ families: {}, rest: {} });
    // A member that cannot be read gives a form nothing to start from.
    expect(toolDraftOf(section([shell], { record: "enable" }))).toEqual({ families: {}, rest: {} });
  });

  it("holds one of two choices for a family, and takes no disable", () => {
    const of = both();
    let draft = toolDraftOf(of);
    expect(toolChoiceOf(draft, unitOf(of, "shell"))).toBe("inherit");
    draft = withToolChoice(of, draft, unitOf(of, "shell"), "enable");
    expect(toolChoiceOf(draft, unitOf(of, "shell"))).toBe("enable");
    draft = withToolChoice(of, draft, unitOf(of, "memory"), "enable");
    expect(draft.families).toEqual({ shell: "enable", memory: "enable" });
    // A disable is no choice of a row: the form comes back as it was given, whatever the answer says of one.
    expect(withToolChoice(of, draft, unitOf(of, "memory"), "disable")).toBe(draft);
    expect(withToolChoice(of, toolDraftOf(of), unitOf(of, "memory"), "disable").families).toEqual({});
    draft = withToolChoice(of, draft, unitOf(of, "shell"), "inherit");
    expect(draft.families).toEqual({ memory: "enable" });
    expect(toolChoiceOf(draft, unitOf(of, "shell"))).toBe("inherit");
  });

  it("changes no choice it was given", () => {
    const of = section([wireUnit({ id: "shell", override: "enable" }), memory]);
    const start = toolDraftOf(of);
    const draft = withToolChoice(of, start, unitOf(of, "memory"), "enable");
    expect(start).toEqual({ families: { shell: "enable" }, rest: {} });
    expect(draft).not.toBe(start);
    expect(withToolChoice(of, draft, unitOf(of, "shell"), "inherit").families).toEqual({ memory: "enable" });
    expect(draft.families).toEqual({ shell: "enable", memory: "enable" });
  });

  it("takes only a choice the row offers", () => {
    // The gateway does not offer the enable.
    const closed = section([wireUnit({ switchable: { enable: false, disable: true } })]);
    const start = toolDraftOf(closed);
    expect(withToolChoice(closed, start, closed.tools.units[0], "enable")).toBe(start);
    // No row offers a disable, so none is taken, though the answer says it would be.
    expect(withToolChoice(closed, start, closed.tools.units[0], "disable")).toBe(start);
    // Team management and shared work items: never an enable, whatever the read offers; and no disable, as for every family.
    for (const id of ["mob", "workgraph"]) {
      const of = section([wireUnit({ id, switchable: { enable: true, disable: true } })]);
      const draft = toolDraftOf(of);
      expect(withToolChoice(of, draft, of.tools.units[0], "enable"), id).toBe(draft);
      expect(withToolChoice(of, draft, of.tools.units[0], "disable"), id).toBe(draft);
    }
    // Messaging: no choice of any kind.
    const comms = section([wireUnit({ id: "comms", preset: "on", switchable: { enable: true, disable: true } })]);
    for (const choice of ["inherit", "enable", "disable"] as const) {
      expect(withToolChoice(comms, toolDraftOf(comms), comms.tools.units[0], choice)).toEqual({ families: {}, rest: {} });
    }
  });

  it("takes no choice in a section that is read-only", () => {
    const refused = section([shell], { members: { can_change: false, change_refusal: { kind: "access_denied" } } });
    const start = toolDraftOf(refused);
    for (const choice of ["inherit", "enable", "disable"] as const) {
      expect(withToolChoice(refused, start, refused.tools.units[0], choice), choice).toBe(start);
    }
    const unreadable = section([shell], { record: { families: "shell" } });
    expect(withToolChoice(unreadable, toolDraftOf(unreadable), unreadable.tools.units[0], "enable")).toEqual({ families: {}, rest: {} });
  });

  it("holds a family whose id is a name every object has", () => {
    const of = section([wireUnit({ id: "__proto__" }), wireUnit({ id: "constructor" })]);
    let draft = toolDraftOf(of);
    draft = withToolChoice(of, draft, unitOf(of, "__proto__"), "enable");
    draft = withToolChoice(of, draft, unitOf(of, "constructor"), "enable");
    expect(Object.keys(draft.families).sort()).toEqual(["__proto__", "constructor"]);
    expect(toolChoiceOf(draft, unitOf(of, "__proto__"))).toBe("enable");
    expect(JSON.stringify(updateToolOverridesMember(of, draft))).toBe('{"changed":true,"value":{"families":{"__proto__":"enable","constructor":"enable"}}}');
    draft = withToolChoice(of, draft, unitOf(of, "__proto__"), "inherit");
    expect(Object.keys(draft.families)).toEqual(["constructor"]);
  });

  it("shows a unit of another kind as the gateway says it is stored, and writes none", () => {
    const of = section([wireUnit({ kind: "bundle", id: "research", override: "enable" })]);
    const draft = toolDraftOf(of);
    expect(toolChoiceOf(draft, of.tools.units[0])).toBe("enable");
    expect(withToolChoice(of, draft, of.tools.units[0], "disable")).toBe(draft);
    expect(toolChoiceOf(draft, { kind: "bundle", id: "research", override: "not_known" })).toBe("not_known");
  });

  it("knows a choice that is not saved from the stored one, and says that nothing has changed", () => {
    const of = section([wireUnit({ id: "shell", override: "enable" }), memory]);
    const start = toolDraftOf(of);
    const shellUnit = unitOf(of, "shell");
    expect(toolChoiceUnsaved(of, start, shellUnit)).toBe(false);
    // A disable is not taken: the form still holds what the record holds.
    expect(toolChoiceUnsaved(of, withToolChoice(of, start, shellUnit, "disable"), shellUnit)).toBe(false);
    expect(toolChoiceUnsaved(of, withToolChoice(of, start, shellUnit, "inherit"), shellUnit)).toBe(true);
    const other = withToolChoice(of, start, unitOf(of, "memory"), "enable");
    expect(toolChoiceUnsaved(of, other, shellUnit)).toBe(false);
    expect(toolChoiceUnsaved(of, other, unitOf(of, "memory"))).toBe(true);
    expect(toolChoiceUnsavedNote(of, "enable")).toBe("Not saved yet. Nothing changes until you save, and the state shown here is the agent's as it was read.");
  });

  it("says of a choice held in a section that is read-only that it cannot be saved, which choice it is, and why", () => {
    // The row of such a section shows no choice: the note names the one the form holds.
    const refused = section([wireUnit({ id: "shell" })], { members: { can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN } });
    expect(toolChoiceUnsavedNote(refused, "enable"))
      .toBe(`The choice made in this form (enable) cannot be saved. ${DENIED_SOMEONE_CAN}`);
    expect(toolChoiceUnsavedNote(refused, "inherit"))
      .toBe(`The choice made in this form (as the profile says) cannot be saved. ${DENIED_SOMEONE_CAN}`);
    // The reason is the section's own sentence, whatever it is: on a page that does not say whether the host lists
    // an admin it stops at the caller.
    const unsaid = section([wireUnit({ id: "shell" })], { members: { can_change: false, change_refusal: { kind: "access_denied" } } });
    expect(toolChoiceUnsavedNote(unsaid, "enable")).toBe(`The choice made in this form (enable) cannot be saved. ${DENIED}`);
    const stale = section([wireUnit({ id: "shell" })], { digest: LATER_DIGEST });
    expect(toolChoiceUnsavedNote(stale, "disable"))
      .toBe("The choice made in this form (disable) cannot be saved. The agent's record and its tools were not read at the same revision of the agent. Nothing is changed until they are: read the agent again.");
    // It does not say that the choice waits for a save.
    for (const of of [refused, stale]) expect(toolChoiceUnsavedNote(of, "enable")).not.toMatch(/Not saved yet|until you save/);
    // A new agent's: the same, of the create.
    const fresh = toolsSection(read([wireUnit({ id: "shell" })], { can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN }, {}), noStoredToolOverrides());
    expect(toolChoiceUnsavedNote(fresh, "enable"))
      .toBe(`The choice made in this form (enable) cannot be sent with the create. ${NEW_DENIED_SOMEONE_CAN}`);
    // A value that is no choice is said in plain words, never as a token; a section the model did not make is read-only.
    expect(toolChoiceUnsavedNote(refused, "switch_on")).toContain("(switch on)");
    expect(toolChoiceUnsavedNote({ ...section() }, "enable")).toMatch(/^The choice made in this form \(enable\) cannot be saved\. /);
  });

  it("shows the read's state on a row whatever the form holds for it", () => {
    // The row's state has no argument for a form's choice: section, unit, time.
    expect(toolUnitShown.length).toBe(3);
    const of = section([wireUnit({ id: "shell", override: "enable", resolved: { state: "on" }, active: { state: "off", source: "live" } })]);
    const before = toolUnitShown(of, of.tools.units[0], at);
    const draft = withToolChoice(of, toolDraftOf(of), of.tools.units[0], "inherit");
    expect(toolChoiceUnsaved(of, draft, of.tools.units[0])).toBe(true);
    expect(toolUnitShown(of, of.tools.units[0], at)).toEqual(before);
    expect(before.mark).toBe("off");
  });
});

describe("who may change an agent's tools", () => {
  const PLAIN = "This agent's tool choices cannot be changed here. They are shown as they are.";

  it("is known from the read's answer alone, and an answer that does not say so is read-only", () => {
    expect(section([wireUnit()], { members: { can_change: true } }).state).toEqual({ mode: "editable" });
    for (const said of [undefined, false, "true", 1, null, { allowed: true }]) {
      expect(section([wireUnit()], { members: { can_change: said } }).state, String(said)).toEqual({ mode: "read_only", cause: "caller", why: PLAIN });
    }
  });

  it("is told why, in the sentence for the kind the read gives", () => {
    const state = (kind: string, page: Wire = {}) => section([wireUnit()], { members: { can_change: false, change_refusal: { kind }, ...page } }).state;
    // A caller who is refused: what else the sentence says is the page's. That someone else can is said only where
    // the page says that the host lists an admin; that nobody can, where it says that it lists none; and where the
    // page does not say, nothing is promised of anybody.
    expect(state("access_denied", LISTS_ADMIN)).toEqual({ mode: "read_only", cause: "caller", why: DENIED_SOMEONE_CAN, refusal: "access_denied" });
    // The state says that its line holds the sentence of a host that lists no admin: the page says it once.
    expect(state("access_denied", LISTS_NO_ADMIN)).toEqual({ mode: "read_only", cause: "caller", why: `${DENIED} ${NOBODY_CAN}`, refusal: "access_denied", saysNobodyCanAdd: true });
    expect(state("access_denied")).toEqual({ mode: "read_only", cause: "caller", why: DENIED, refusal: "access_denied" });
    // A member that is no yes or no is not said.
    expect(state("access_denied", { access_configured: "true" })).toEqual({ mode: "read_only", cause: "caller", why: DENIED, refusal: "access_denied" });
    expect(state("change_denied")).toEqual({
      mode: "read_only", cause: "caller", why: "The host's rules do not allow tool choices for this agent. They are shown as they are.", refusal: "change_denied",
    });
    expect(state("read_only")).toEqual({
      mode: "read_only", cause: "caller", why: "This console is read-only. The tools are shown as they are.", refusal: "read_only",
    });
    expect(state("candidate_launch")).toEqual({
      mode: "read_only", cause: "caller", why: "This is a trial launch of the team, and a trial launch changes nothing.", refusal: "candidate_launch",
    });
    expect(state("odd_new_kind")).toEqual({ mode: "read_only", cause: "caller", why: PLAIN, refusal: "odd_new_kind" });
    // Unsupported without a feature the console knows has no sentence of its own.
    expect(state("unsupported")).toEqual({ mode: "read_only", cause: "caller", why: PLAIN, refusal: "unsupported" });
    // A kind that is a name every object has is a kind without a sentence.
    expect(state("constructor")).toEqual({ mode: "read_only", cause: "caller", why: PLAIN, refusal: "constructor" });
  });

  it("says of an agent its host's configuration places elsewhere that tool choices are not kept for it", () => {
    const PLACED = "This agent is placed by its host's configuration (on another host or an outside runtime). Tool choices are not kept for such an agent. The tools are shown as they are.";
    const refusal = { kind: "unsupported", feature: "tool_overrides_of_a_placed_agent" };
    // The units are listed as for any agent, and still say what each family would take.
    const of = section([wireUnit({ id: "shell" }), wireUnit({ id: "memory", preset: "on" })], { members: { can_change: false, change_refusal: refusal } });
    expect(of.state).toEqual({ mode: "read_only", cause: "caller", why: PLACED, refusal: "unsupported" });
    expect(of.tools.changeRefusalFeature).toBe("tool_overrides_of_a_placed_agent");
    for (const entry of of.tools.units) {
      expect(entry.switchable).toMatchObject({ enable: true, disable: true });
      expect(toolChoiceOptions(of, entry)).toEqual([]);
      expect(toolUnitControl(of, entry).kind).toBe("read_only");
    }
    expect(updateToolOverridesMember(of, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: false });
    // No new agent is placed through this form: on a read for a profile alone the feature has no sentence of its own.
    const NEW_PLAIN = "Tool choices cannot be made for a new agent here. The profile's tools are shown as they are.";
    const fresh = section([wireUnit({ id: "shell" })], { members: { can_change: false, change_refusal: refusal }, asked: {} });
    expect(fresh.state).toEqual({ mode: "read_only", cause: "caller", why: NEW_PLAIN, refusal: "unsupported" });
    expect(createToolOverridesMember(fresh, { families: { shell: "enable" }, rest: {} })).toBeUndefined();
    // Every feature of the gateway's closed set of reasons has its one sentence, followed by what the section does.
    const byAgent = section([wireUnit()], { members: { can_change: false, change_refusal: { kind: "unsupported", feature: "tool_overrides_by_an_agent" } } });
    expect(byAgent.state).toEqual({
      mode: "read_only",
      cause: "caller",
      why: "An agent's tool choices are made by people and by the host's operator, not by an agent. The tools are shown as they are.",
      refusal: "unsupported",
    });
    // A feature outside that set (a store that holds no choices, which no gateway of this release answers), a
    // feature that is no text, and a name every object has: the plain sentence.
    for (const feature of ["tool_overrides_in_the_identity_store", 7, null, "constructor"]) {
      const other = section([wireUnit()], { members: { can_change: false, change_refusal: { kind: "unsupported", feature } } });
      expect(other.state, String(feature)).toEqual({ mode: "read_only", cause: "caller", why: PLAIN, refusal: "unsupported" });
    }
    // The feature beside another kind changes nothing of that kind's sentence.
    const denied = section([wireUnit()], { members: { can_change: false, change_refusal: { kind: "access_denied", feature: "tool_overrides_of_a_placed_agent" }, ...LISTS_ADMIN } });
    expect(denied.state).toMatchObject({ why: DENIED_SOMEONE_CAN, refusal: "access_denied" });
    // A denied class carries the class beside its kind: the kind's sentence, as before.
    const classDenied = section([wireUnit()], { members: { can_change: false, change_refusal: { kind: "change_denied", change: "tools" } } });
    expect(classDenied.state).toMatchObject({ why: "The host's rules do not allow tool choices for this agent. They are shown as they are.", refusal: "change_denied" });
  });

  it("reads an answer that says both that the caller may change and why not as read-only", () => {
    expect(section([wireUnit()], { members: { can_change: true, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN } }).state).toEqual({
      mode: "read_only",
      cause: "contradictory_answer",
      why: DENIED_SOMEONE_CAN,
      refusal: "access_denied",
    });
    // The same answer on a page that does not say whether the host lists an admin: the sentence stops at the caller.
    expect(section([wireUnit()], { members: { can_change: true, change_refusal: { kind: "access_denied" } } }).state).toEqual({
      mode: "read_only", cause: "contradictory_answer", why: DENIED, refusal: "access_denied",
    });
    // A refusal the console cannot read beside `true` is a contradiction all the same.
    expect(section([wireUnit()], { members: { can_change: true, change_refusal: "access_denied" } }).state).toEqual({
      mode: "read_only", cause: "contradictory_answer", why: PLAIN,
    });
    expect(section([wireUnit()], { members: { can_change: true, change_refusal: null } }).state).toEqual({ mode: "editable" });
  });

  it("sees every row read-only: what is stored in words, the state as it is, and no control", () => {
    const refused = { members: { can_change: false, change_refusal: { kind: "access_denied" } } };
    for (const members of [
      {},
      { id: "mob" },
      { id: "comms", preset: "on" },
      { kind: "bundle", id: "research" },
      { switchable: { enable: true, disable: true } },
    ]) {
      const of = section([wireUnit(members)], refused);
      const control = toolUnitControl(of, of.tools.units[0]);
      expect(control.kind, JSON.stringify(members)).toBe("read_only");
      expect("options" in control).toBe(false);
      // The section says why; a row does not say it again.
      expect("why" in control).toBe(false);
      expect(toolChoiceOptions(of, of.tools.units[0])).toEqual([]);
    }
    const control = (members: Wire) => {
      const of = section([wireUnit(members)], refused);
      return toolUnitControl(of, of.tools.units[0]);
    };
    expect(control({ override: "enable" })).toEqual({ kind: "read_only", stored: "This agent's own choice: enable." });
    expect(control({ override: "disable" })).toEqual({ kind: "read_only", stored: "This agent's own choice: disable." });
    expect(control({ preset: "on" })).toEqual({ kind: "read_only", stored: "It follows the profile. The profile turns it on." });
    // The state of a row is the same for every caller.
    const members = { override: "enable", resolved: { state: "on" }, active: { state: "on", source: "live" }, usable: { state: "yes" } };
    expect(shown(members, refused)).toEqual({ mark: "on", label: "On", tone: "ok", lines: ["The agent has it now and can use it."] });
    expect(shown(members, refused)).toEqual(shown(members));
  });

  it("is offered no reset", () => {
    const units = [wireUnit({ override: "enable" })];
    const refused = section(units, { members: { can_change: false } });
    expect(toolsResetOffered(refused, toolDraftOf(refused))).toBe(false);
    expect(withoutToolChoices(refused, toolDraftOf(refused))).toEqual({ families: { shell: "enable" }, rest: {} });
    const allowed = section(units);
    expect(toolsResetOffered(allowed, toolDraftOf(allowed))).toBe(true);
    // Nothing to reset: not offered to anyone.
    expect(toolsResetOffered(editable(), toolDraftOf(editable()))).toBe(false);
    expect(TOOLS_RESET_LABEL).toBe("Reset to profile defaults");
  });
});

describe("an agent that its host's configuration declares", () => {
  const units = [
    wireUnit({ id: "shell", preset: "on", resolved: { state: "on" }, active: { state: "on", source: "live" }, usable: { state: "yes" }, switchable: { enable: false, disable: false } }),
    wireUnit({ id: "memory", switchable: { enable: false, disable: false } }),
    wireUnit({ id: "mob", switchable: { enable: false, disable: false } }),
  ];
  const roster = () => section(units, { members: { can_change: false, change_refusal: { kind: "owner_read_only" } } });

  it("says that the declaration decides its tools and that none can be set for it alone", () => {
    expect(roster().state).toEqual({
      mode: "read_only",
      cause: "caller",
      why: "This agent is declared in its host's configuration. That declaration decides its tools, and tool choices cannot be set for this agent on its own.",
      refusal: "owner_read_only",
    });
    expect(roster().state).not.toMatchObject({ why: expect.stringMatching(/changed there|change it/i) });
  });

  it("shows its tools as they are, with no choice, no reset and nothing to send", () => {
    const of = roster();
    for (const entry of of.tools.units) {
      expect(toolChoiceOptions(of, entry), entry.id).toEqual([]);
      expect(toolUnitControl(of, entry), entry.id).toEqual({ kind: "read_only", stored: `It follows the profile. ${entry.preset === "on" ? "The profile turns it on." : "The profile leaves it off."}` });
      for (const choice of ["inherit", "enable", "disable"] as const) {
        expect(withToolChoice(of, toolDraftOf(of), entry, choice)).toEqual({ families: {}, rest: {} });
      }
    }
    expect(toolUnitShown(of, of.tools.units[0], at).mark).toBe("on");
    expect(toolsResetOffered(of, toolDraftOf(of))).toBe(false);
    // A form that holds a choice all the same builds no member.
    const forced: ToolOverrides = { families: { shell: "disable" }, rest: {} };
    expect(createToolOverridesMember(of, forced)).toBeUndefined();
    expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
  });
});

describe("a record the console cannot read, or that the read contradicts", () => {
  const UNREADABLE = "This agent's stored tool choices could not be read; they are left as they are.";
  const DISAGREE = "The agent's record and the gateway's answer do not agree on this agent's stored tool choices. Nothing is changed until they agree: read the agent again.";

  it("leaves the section read-only where the stored choices cannot be read, offers nothing and sends no member", () => {
    for (const record of ["enable", [], { families: "shell" }, { families: { shell: 1 } }]) {
      const of = section([wireUnit({ override: "enable" }), wireUnit({ id: "memory" })], { record });
      expect(of.state, JSON.stringify(record)).toEqual({ mode: "read_only", cause: "stored_unreadable", why: UNREADABLE });
      for (const entry of of.tools.units) {
        expect(toolChoiceOptions(of, entry)).toEqual([]);
        expect(toolUnitControl(of, entry).kind).toBe("read_only");
      }
      expect(toolsResetOffered(of, toolDraftOf(of))).toBe(false);
      // No form can be built on it, and one that is handed in sends nothing.
      const forced: ToolOverrides = { families: { memory: "disable" }, rest: {} };
      expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
      expect(createToolOverridesMember(of, forced)).toBeUndefined();
      expect(withoutToolChoices(of, forced)).toBe(forced);
    }
  });

  it("does not erase what a record held by saving one family over a member it could not read", () => {
    // What the old reading did: every family read "as the profile says", and one save replaced the value whole.
    const of = section([wireUnit({ id: "shell" }), wireUnit({ id: "memory" })], { record: { families: { shell: "enable", memory: 7 } } });
    expect(of.state.mode).toBe("read_only");
    const draft = withToolChoice(of, toolDraftOf(of), of.tools.units[0], "disable");
    expect(updateToolOverridesMember(of, draft)).toEqual({ changed: false });
  });

  it("leaves the section read-only where the read and the record do not agree on what is stored", () => {
    const state = (units: unknown[], record: unknown) => section(units, { record }).state;
    const disagree = { mode: "read_only", cause: "sources_disagree", why: DISAGREE };
    // The read says a choice is stored and the record holds none.
    expect(state([wireUnit({ override: "enable" })], undefined)).toEqual(disagree);
    // The record holds a choice the read does not report.
    expect(state([wireUnit({ override: "inherit" })], { families: { shell: "enable" } })).toEqual(disagree);
    // They hold different choices.
    expect(state([wireUnit({ override: "disable" })], { families: { shell: "enable" } })).toEqual(disagree);
    // The read does not say what is stored.
    expect(state([wireUnit({ override: undefined })], undefined)).toEqual(disagree);
    // One family of several.
    expect(state([wireUnit({ override: "enable" }), wireUnit({ id: "memory", override: "disable" })], { families: { shell: "enable" } })).toEqual(disagree);
    // They agree.
    expect(state([wireUnit({ override: "enable" }), wireUnit({ id: "memory" })], { families: { shell: "enable" } })).toEqual({ mode: "editable" });
    expect(state([wireUnit({ override: "enable_until_idle" })], { families: { shell: "enable_until_idle" } })).toEqual({ mode: "editable" });
    // A unit of a kind the console cannot write is not compared: the record's member for it is not read.
    expect(state([wireUnit({ kind: "bundle", id: "research", override: "enable" })], undefined)).toEqual({ mode: "editable" });
  });

  it("sends nothing where they do not agree", () => {
    const of = section([wireUnit({ override: "inherit" }), wireUnit({ id: "memory" })], { record: { families: { shell: "enable" } } });
    expect(toolChoiceOptions(of, of.tools.units[1])).toEqual([]);
    const forced: ToolOverrides = { families: { shell: "enable", memory: "disable" }, rest: {} };
    expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
    expect(toolsResetOffered(of, forced)).toBe(false);
  });

  it("leaves the section read-only where the read lists one unit twice", () => {
    const of = section([wireUnit({ id: "shell" }), wireUnit({ id: "shell", preset: "on" })]);
    expect(of.state).toEqual({
      mode: "read_only",
      cause: "read_inconsistent",
      why: "The gateway's answer lists one tool twice, so nothing is changed from it. The tools are shown as it first lists them.",
    });
    expect(toolChoiceOptions(of, of.tools.units[0])).toEqual([]);
    expect(updateToolOverridesMember(of, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: false });
  });

  it("says that the answer contradicts itself before that the stored choices cannot be read", () => {
    const of = section([wireUnit({ id: "shell" }), wireUnit({ id: "shell" })], { record: "enable" });
    expect(of.state).toMatchObject({ mode: "read_only", cause: "read_inconsistent" });
  });

  it("calls no choice unsaved where the stored choices cannot be read", () => {
    const of = section([wireUnit({ override: "enable" })], { record: { families: "shell" } });
    expect(toolChoiceUnsaved(of, { families: { shell: "disable" }, rest: {} }, of.tools.units[0])).toBe(false);
    expect(toolChoiceUnsaved(of, toolDraftOf(of), of.tools.units[0])).toBe(false);
  });

  it("closes the section where the read and the record are not of one revision", () => {
    const READ_AGAIN = "The agent's record and its tools were not read at the same revision of the agent. Nothing is changed until they are: read the agent again.";
    const CANNOT_TELL = "The console cannot tell whether the agent's record and its tools were read at the same revision of the agent, so nothing is changed from them. Read the agent again.";
    const units = [wireUnit({ id: "shell", override: "enable" }), wireUnit({ id: "memory" })];
    // Every stored choice agrees: the comparison of the choices alone does not catch it.
    const of = section(units, { digest: LATER_DIGEST });
    expect(of.state).toEqual({ mode: "read_only", cause: "not_one_revision", why: READ_AGAIN });
    for (const entry of of.tools.units) {
      expect(toolChoiceOptions(of, entry)).toEqual([]);
      expect(toolUnitControl(of, entry).kind).toBe("read_only");
    }
    expect(toolsResetOffered(of, toolDraftOf(of))).toBe(false);
    expect(updateToolOverridesMember(of, { families: { shell: "enable", memory: "disable" }, rest: {} })).toEqual({ changed: false });
    expect(updateToolOverridesMember(of, { families: {}, rest: {} })).toEqual({ changed: false });
    // The same read and record at one digest may be changed.
    expect(section(units).state).toEqual({ mode: "editable" });
    expect(section(units, { members: { spec_digest: LATER_DIGEST }, digest: LATER_DIGEST }).state).toEqual({ mode: "editable" });
    // A read without a digest, a record without one, a digest that is no text: the check cannot be made.
    const blind = { mode: "read_only", cause: "not_one_revision", why: CANNOT_TELL };
    for (const said of [undefined, null, "", 7, { digest: DIGEST }]) {
      expect(section(units, { members: { spec_digest: said } }).state, `the read: ${String(said)}`).toEqual(blind);
      expect(section(units, { digest: said }).state, `the record: ${String(said)}`).toEqual(blind);
    }
    expect(section(units, { members: { spec_digest: undefined }, digest: undefined }).state).toEqual(blind);
    // It is said before a disagreement on the choices, which it explains.
    expect(section(units, { record: undefined, digest: LATER_DIGEST }).state).toEqual({ mode: "read_only", cause: "not_one_revision", why: READ_AGAIN });
    // And after the caller's standing and a record that cannot be read.
    expect(section(units, { members: { can_change: false }, digest: LATER_DIGEST }).state).toMatchObject({ cause: "caller" });
    expect(section(units, { record: "enable", digest: LATER_DIGEST }).state).toMatchObject({ cause: "stored_unreadable" });
  });

  it("does not ask a read for a profile alone for a revision: there is no record", () => {
    const fresh = [wireUnit({ id: "shell" })];
    expect(toolsSection(read(fresh, {}, {}), noStoredToolOverrides()).state).toEqual({ mode: "editable" });
    // Whatever digest a caller hands in beside it is not read.
    expect(toolsSection(read(fresh, {}, {}), noStoredToolOverrides(), LATER_DIGEST).state).toEqual({ mode: "editable" });
    expect(toolsSection(read(fresh, { spec_digest: DIGEST }, {}), noStoredToolOverrides(), LATER_DIGEST).state).toEqual({ mode: "editable" });
  });

  it("says the caller's own reason first", () => {
    const of = section([wireUnit({ id: "shell" }), wireUnit({ id: "shell" })], {
      members: { can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN },
      record: "enable",
    });
    expect(of.state).toEqual({ mode: "read_only", cause: "caller", why: DENIED_SOMEONE_CAN, refusal: "access_denied" });
  });
});

describe("a section or a form that the model did not make", () => {
  const units = [wireUnit({ id: "shell" }), wireUnit({ id: "mob", switchable: { enable: true, disable: true } })];
  const UNVERIFIED = {
    mode: "read_only",
    cause: "unverified",
    why: "The console cannot tell where this section's answers came from, so nothing is changed from it.",
  };

  it("cannot be changed after it is made", () => {
    const of = section(units);
    expect(Object.isFrozen(of)).toBe(true);
    expect(Object.isFrozen(of.state)).toBe(true);
    expect(Object.isFrozen(of.tools)).toBe(true);
    expect(Object.isFrozen(of.tools.units)).toBe(true);
    expect(Object.isFrozen(of.tools.units[0].switchable)).toBe(true);
    expect(Object.isFrozen(of.stored)).toBe(true);
    const refused = section(units, { members: { can_change: false } });
    expect(() => { (refused as { state: unknown }).state = { mode: "editable" }; }).toThrow();
    expect(() => { (refused.tools as { canChange: boolean }).canChange = true; }).toThrow();
    expect(refused.state.mode).toBe("read_only");
  });

  it("freezes a copy of its own, not what it was handed", () => {
    // The record's member stays the caller's to change, and what the model keeps does not follow it.
    const record = { families: { shell: "enable" }, bundles: { research: { mode: "enable" } } };
    const kept = parseToolOverrides(record);
    expect(Object.isFrozen(record)).toBe(false);
    expect(Object.isFrozen(record.families)).toBe(false);
    expect(Object.isFrozen(record.bundles)).toBe(false);
    expect(Object.isFrozen(record.bundles.research)).toBe(false);
    record.bundles.research.mode = "disable";
    record.families.shell = "disable";
    expect(kept).toEqual({ state: "readable", overrides: { families: { shell: "enable" }, rest: { bundles: { research: { mode: "enable" } } } } });
    // The same for the read's answer and the lists inside it.
    const grants = ["workgraph_namespace"];
    const names = ["shell"];
    const answer = { profile: "worker", can_change: true, units: [wireUnit({ override: "enable", grants, tools: names })] };
    const tools = parseAgentTools(answer, AGENT);
    expect(Object.isFrozen(answer)).toBe(false);
    expect(Object.isFrozen(answer.units)).toBe(false);
    expect(Object.isFrozen(grants)).toBe(false);
    expect(Object.isFrozen(names)).toBe(false);
    grants.push("spawn_profiles");
    names.push("shell_job_status");
    expect(tools?.units[0].grants).toEqual(["workgraph_namespace"]);
    expect(tools?.units[0].tools).toEqual(["shell"]);
    expect(Object.isFrozen(tools?.units[0].grants)).toBe(true);
    // A member that came frozen is frozen all the way down in what the model keeps.
    const inner = { mode: "enable" };
    const outer = Object.freeze({ research: inner });
    const made = parseToolOverrides({ families: {}, bundles: outer });
    if (made.state !== "readable") throw new Error("the member is readable");
    const bundles = made.overrides.rest.bundles as { research: { mode: string } };
    expect(Object.isFrozen(bundles)).toBe(true);
    expect(Object.isFrozen(bundles.research)).toBe(true);
    expect(Object.isFrozen(inner)).toBe(false);
    inner.mode = "disable";
    expect(bundles.research.mode).toBe("enable");
  });

  it("reads a member that holds itself as unreadable, and answers", () => {
    // No answer of the wire holds itself. A record built by hand could: it is not copied, and nothing is built on it.
    const loop: Record<string, unknown> = { families: { shell: "enable" } };
    loop.bundles = { research: { again: loop } };
    expect(parseToolOverrides(loop)).toEqual({ state: "unreadable" });
    const list: unknown[] = [];
    list.push([list]);
    expect(parseToolOverrides({ families: {}, bundles: list })).toEqual({ state: "unreadable" });
    const of = toolsSection(read(units), parseToolOverrides(loop), DIGEST);
    expect(of.state).toMatchObject({ mode: "read_only", cause: "stored_unreadable" });
    expect(updateToolOverridesMember(of, { families: { shell: "disable" }, rest: {} })).toEqual({ changed: false });
    // A value that is held twice and holds nothing above it is read, each place a copy of its own.
    const twice = { mode: "enable" };
    const made = parseToolOverrides({ families: {}, first: twice, second: { inner: twice } });
    expect(made).toEqual({ state: "readable", overrides: { families: {}, rest: { first: { mode: "enable" }, second: { inner: { mode: "enable" } } } } });
  });

  it("builds no member from a form whose other members hold themselves, and answers", () => {
    const of = section(units);
    const rest: Record<string, unknown> = {};
    rest.bundles = { research: rest };
    const looped: ToolOverrides = { families: { shell: "enable" }, rest };
    expect(updateToolOverridesMember(of, looped)).toEqual({ changed: false });
    expect(createToolOverridesMember(section(units, { asked: {} }), looped)).toBeUndefined();
    // The same choice without them is sent.
    expect(updateToolOverridesMember(of, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: true, value: { families: { shell: "enable" } } });
  });

  it("reads a section built by hand as read-only, whatever it says of itself", () => {
    const made = section(units);
    const byHand: ToolsSection = { tools: made.tools, stored: made.stored, state: { mode: "editable" } };
    const copy: ToolsSection = { ...made };
    for (const of of [byHand, copy]) {
      for (const entry of of.tools.units) {
        expect(toolChoiceOptions(of, entry)).toEqual([]);
        expect(toolUnitControl(of, entry).kind).toBe("read_only");
        expect(withToolChoice(of, toolDraftOf(of), entry, "disable")).toEqual({ families: {}, rest: {} });
      }
      const forced: ToolOverrides = { families: { shell: "enable" }, rest: {} };
      expect(toolsResetOffered(of, forced)).toBe(false);
      expect(withoutToolChoices(of, forced)).toBe(forced);
      expect(toolsResetEffects(of, forced)).toEqual([]);
      expect(createToolOverridesMember(of, forced)).toBeUndefined();
      expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
    }
    // The same form in the section the model made is sent.
    expect(updateToolOverridesMember(made, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: true, value: { families: { shell: "enable" } } });
  });

  it("makes a read-only section from a read or a record it did not read itself", () => {
    const made = section(units);
    expect(toolsSection({ ...made.tools, canChange: true }, made.stored, DIGEST).state).toEqual(UNVERIFIED);
    const refused = read(units, { can_change: false });
    expect(toolsSection({ ...refused, canChange: true }, parseToolOverrides(undefined)).state).toEqual(UNVERIFIED);
    expect(toolsSection(made.tools, { state: "absent", overrides: { families: {}, rest: {} } }, DIGEST).state).toEqual(UNVERIFIED);
    expect(toolsSection(made.tools, parseToolOverrides(undefined), DIGEST).state).toEqual({ mode: "editable" });
    expect(toolsSection(made.tools, noStoredToolOverrides(), DIGEST).state).toEqual({ mode: "editable" });
  });

  it("builds no member from a form that holds a choice its row does not offer", () => {
    const of = section(units);
    // Team management enabled by hand: no row offers it.
    const mob: ToolOverrides = { families: { mob: "enable" }, rest: {} };
    expect(toolChoicesNotOffered(of, mob)).toEqual(["mob"]);
    expect(updateToolOverridesMember(of, mob)).toEqual({ changed: false });
    expect(createToolOverridesMember(section(units, { asked: {} }), mob)).toBeUndefined();
    // Beside a choice that is offered: nothing is sent, not a part of it.
    const mixed: ToolOverrides = { families: { mob: "enable", shell: "enable" }, rest: {} };
    expect(toolChoicesNotOffered(of, mixed)).toEqual(["mob"]);
    expect(updateToolOverridesMember(of, mixed)).toEqual({ changed: false });
    // A choice the gateway does not offer, a family the read does not list, a token that is no choice.
    const closed = section([wireUnit({ switchable: { enable: false, disable: true } })]);
    expect(updateToolOverridesMember(closed, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: false });
    // A disable is a choice no row offers, whatever the answer says of one: none is built, in any section.
    expect(toolChoicesNotOffered(closed, { families: { shell: "disable" }, rest: {} })).toEqual(["shell"]);
    expect(updateToolOverridesMember(closed, { families: { shell: "disable" }, rest: {} })).toEqual({ changed: false });
    expect(toolChoicesNotOffered(of, { families: { mob: "disable" }, rest: {} })).toEqual(["mob"]);
    expect(updateToolOverridesMember(of, { families: { mob: "disable" }, rest: {} })).toEqual({ changed: false });
    expect(toolChoicesNotOffered(of, { families: { unlisted: "disable" }, rest: {} })).toEqual(["unlisted"]);
    expect(updateToolOverridesMember(of, { families: { unlisted: "disable" }, rest: {} })).toEqual({ changed: false });
    expect(updateToolOverridesMember(of, { families: { shell: "enable_forever" }, rest: {} })).toEqual({ changed: false });
    // Messaging by hand.
    const comms = section([wireUnit({ id: "comms", preset: "on", switchable: { enable: true, disable: true } })]);
    expect(updateToolOverridesMember(comms, { families: { comms: "disable" }, rest: {} })).toEqual({ changed: false });
    // What the form took through its rows is offered, and is sent.
    const taken = withToolChoice(of, toolDraftOf(of), of.tools.units[0], "enable");
    expect(toolChoicesNotOffered(of, taken)).toEqual([]);
    expect(updateToolOverridesMember(of, taken)).toEqual({ changed: true, value: { families: { shell: "enable" } } });
  });

  it("builds no member from a form that changes what it cannot show", () => {
    const record = { families: { shell: "enable", retired: "disable" }, bundles: { research: "enable" } };
    const of = section([wireUnit({ id: "shell", override: "enable" }), wireUnit({ id: "memory" })], { record });
    // A family the read does not list, dropped by hand.
    expect(updateToolOverridesMember(of, { families: { shell: "enable" }, rest: { bundles: { research: "enable" } } })).toEqual({ changed: false });
    // The members beside the families, changed by hand.
    expect(updateToolOverridesMember(of, { families: { shell: "enable", retired: "disable" }, rest: {} })).toEqual({ changed: false });
    expect(updateToolOverridesMember(of, { families: { shell: "enable", retired: "disable" }, rest: { bundles: { research: "disable" } } })).toEqual({ changed: false });
    // The reset clears them, and says so before.
    const reset = withoutToolChoices(of, toolDraftOf(of));
    expect(toolChoicesNotOffered(of, reset)).toEqual([]);
    expect(updateToolOverridesMember(of, reset)).toEqual({ changed: true, value: { families: {} } });
  });

  it("writes no inherit entry, whatever form it is handed", () => {
    const of = section([wireUnit({ id: "shell", override: "enable" }), wireUnit({ id: "memory" })]);
    // The same as the record, with an entry that says inherit: nothing to send.
    expect(updateToolOverridesMember(of, { families: { shell: "enable", memory: "inherit" }, rest: {} })).toEqual({ changed: false });
    // A family handed back by writing inherit: left out of the value.
    const sent = updateToolOverridesMember(of, { families: { shell: "inherit", memory: "enable" }, rest: {} });
    expect(sent).toEqual({ changed: true, value: { families: { memory: "enable" } } });
    expect(JSON.stringify(sent)).not.toMatch(/inherit/);
    const created = section([wireUnit({ id: "shell" }), wireUnit({ id: "memory" })], { asked: {} });
    expect(createToolOverridesMember(created, { families: { shell: "inherit" }, rest: {} })).toBeUndefined();
    expect(JSON.stringify(createToolOverridesMember(created, { families: { shell: "inherit", memory: "enable" }, rest: {} }))).toBe('{"families":{"memory":"enable"}}');
    expect(hasToolOverrides({ families: { shell: "inherit" }, rest: {} })).toBe(false);
  });
});

describe("the control of a row in a section that may be changed", () => {
  const control = (members: Wire) => {
    const of = section([wireUnit(members)]);
    return toolUnitControl(of, of.tools.units[0]);
  };

  it("is the two choices, as the gateway offers them", () => {
    const row = control({ switchable: { enable: false, disable: true, reason: "profile_denies" } });
    expect(row.kind).toBe("choices");
    if (row.kind !== "choices") throw new Error("the row has choices");
    expect(row.options.map((option) => [option.value, option.offered])).toEqual([["inherit", true], ["enable", false]]);
    expect(row.options[1].why).toBe("It cannot be enabled here: the profile denies it.");
  });

  it("is none where no choice can be made, with the row's own reason", () => {
    expect(control({ id: "comms", preset: "on" })).toEqual({
      kind: "read_only",
      stored: "It follows the profile. The profile turns it on.",
      why: "It cannot be switched: every build includes it.",
    });
    expect(control({ kind: "bundle", id: "research", override: "enable" })).toEqual({
      kind: "read_only",
      stored: "This agent's own choice: enable.",
      why: "This console cannot change it.",
    });
  });

  it("says what is stored as a statement of the record, never of what the agent has", () => {
    const words = (members: Wire) => {
      const of = section([wireUnit(members)], { members: { can_change: false } });
      return toolStoredChoiceWords(of, of.tools.units[0]);
    };
    expect(words({ preset: "off", override: "inherit" })).toBe("It follows the profile. The profile leaves it off.");
    expect(words({ preset: "not_known", override: "inherit" })).toBe("It follows the profile. What the profile says is not known.");
    expect(words({ preset: "on", override: "enable_until_idle" })).toBe("This agent's own choice: enable until idle.");
    // A read that does not say what is stored is not read as "follows the profile".
    expect(words({ preset: "on", override: "not_known" })).toBe("What is stored for this agent is not known.");
    expect(words({ preset: "on", override: undefined })).toBe("What is stored for this agent is not known.");
    expect(words({ preset: "on", override: null })).toBe("What is stored for this agent is not known.");
    for (const override of ["inherit", "enable", "disable", "not_known"]) {
      for (const preset of ["on", "off", "not_known"]) {
        const said = words({ preset, override });
        expect(said).not.toMatch(/\b(is|It is|now) (on|off)\b/i);
        expect(said).not.toMatch(/_/);
      }
    }
  });
});

describe("the member a create and an update send", () => {
  const shell = wireUnit({ id: "shell" });
  const memory = wireUnit({ id: "memory" });
  const schedule = wireUnit({ id: "schedule" });
  const unitOf = (of: ToolsSection, id: string) => {
    const found = of.tools.units.find((entry) => entry.id === id);
    if (!found) throw new Error(`the read lists ${id}`);
    return found;
  };
  /** The form after `choices`, from what the record holds. */
  const drafted = (of: ToolsSection, choices: Array<[string, "inherit" | "enable" | "disable"]>) =>
    choices.reduce((draft, [id, choice]) => withToolChoice(of, draft, unitOf(of, id), choice), toolDraftOf(of));

  it("is named tool_overrides", () => {
    expect(TOOL_OVERRIDES_MEMBER).toBe("tool_overrides");
  });

  it("writes a create's member only where the form made a choice", () => {
    const of = section([shell, memory], { asked: {} });
    expect(createToolOverridesMember(of, toolDraftOf(of))).toBeUndefined();
    expect(createToolOverridesMember(of, drafted(of, [["shell", "enable"], ["memory", "enable"]]))).toEqual({ families: { memory: "enable", shell: "enable" } });
    // A disable is no choice a row takes: the form holds none, and no member is written for it.
    expect(createToolOverridesMember(of, drafted(of, [["memory", "disable"]]))).toBeUndefined();
    // A choice made and taken back is no choice.
    expect(createToolOverridesMember(of, drafted(of, [["shell", "enable"], ["shell", "inherit"]]))).toBeUndefined();
  });

  it("names no family that follows the profile, and writes the families in the order of their ids", () => {
    const of = section([shell, memory, schedule], { asked: {} });
    expect(JSON.stringify(createToolOverridesMember(of, drafted(of, [["shell", "enable"], ["memory", "inherit"]])))).toBe('{"families":{"shell":"enable"}}');
    expect(JSON.stringify(createToolOverridesMember(of, drafted(of, [["shell", "enable"], ["memory", "enable"], ["schedule", "enable"]]))))
      .toBe('{"families":{"memory":"enable","schedule":"enable","shell":"enable"}}');
    expect(JSON.stringify(createToolOverridesMember(of, drafted(of, [["schedule", "enable"], ["memory", "enable"], ["shell", "enable"]]))))
      .toBe('{"families":{"memory":"enable","schedule":"enable","shell":"enable"}}');
  });

  it("sends no member on an update that holds what the record holds", () => {
    const of = section([wireUnit({ id: "shell", override: "enable" }), wireUnit({ id: "memory", override: "disable" }), schedule]);
    expect(updateToolOverridesMember(of, toolDraftOf(of))).toEqual({ changed: false });
    // The same choices in another order, and a choice made and taken back.
    expect(updateToolOverridesMember(of, { families: { memory: "disable", shell: "enable" }, rest: {} })).toEqual({ changed: false });
    expect(updateToolOverridesMember(of, drafted(of, [["schedule", "enable"], ["schedule", "inherit"]]))).toEqual({ changed: false });
    expect(updateToolOverridesMember(editable(), toolDraftOf(editable()))).toEqual({ changed: false });
  });

  it("sends the whole value on an update, not only what changed", () => {
    const of = section([wireUnit({ id: "shell", override: "enable" }), wireUnit({ id: "memory", override: "disable" }), schedule]);
    const sent = updateToolOverridesMember(of, drafted(of, [["schedule", "enable"]]));
    expect(sent).toEqual({ changed: true, value: { families: { memory: "disable", schedule: "enable", shell: "enable" } } });
    expect(JSON.stringify(sent)).toBe('{"changed":true,"value":{"families":{"memory":"disable","schedule":"enable","shell":"enable"}}}');
    // A family handed back to the profile is left out of the value.
    expect(updateToolOverridesMember(of, drafted(of, [["shell", "inherit"]]))).toEqual({ changed: true, value: { families: { memory: "disable" } } });
  });

  it("resets with a value that holds no choice, and names nothing of the profile", () => {
    const of = section([wireUnit({ id: "shell", override: "enable" }), wireUnit({ id: "memory", override: "disable" })]);
    const reset = withoutToolChoices(of, toolDraftOf(of));
    expect(reset).toEqual({ families: {}, rest: {} });
    expect(hasToolOverrides(reset)).toBe(false);
    const sent = updateToolOverridesMember(of, reset);
    expect(sent).toEqual({ changed: true, value: { families: {} } });
    expect(JSON.stringify(sent)).not.toMatch(/profile|preset/);
    // A reset of an agent without a choice sends nothing.
    expect(updateToolOverridesMember(editable(), withoutToolChoices(editable(), toolDraftOf(editable())))).toEqual({ changed: false });
  });

  it("writes back what it read beside the families, and a reset clears that too", () => {
    const record = { families: { shell: "enable" }, bundles: { research: "enable" } };
    const of = section([wireUnit({ id: "shell", override: "enable" }), memory], { record });
    expect(toolDraftOf(of).rest).toEqual({ bundles: { research: "enable" } });
    expect(hasToolOverrides(stored({ bundles: { research: "enable" } }))).toBe(true);
    expect(updateToolOverridesMember(of, drafted(of, [["memory", "enable"]]))).toEqual({
      changed: true,
      value: { bundles: { research: "enable" }, families: { memory: "enable", shell: "enable" } },
    });
    // Every family handed back one by one leaves the rest as it was.
    expect(updateToolOverridesMember(of, drafted(of, [["shell", "inherit"]]))).toEqual({
      changed: true,
      value: { bundles: { research: "enable" }, families: {} },
    });
    expect(updateToolOverridesMember(of, withoutToolChoices(of, toolDraftOf(of)))).toEqual({ changed: true, value: { families: {} } });
  });

  it("keeps a stored value it does not know as it is", () => {
    const of = section([wireUnit({ id: "shell", override: "enable_until_idle" }), memory]);
    expect(toolChoiceOf(toolDraftOf(of), unitOf(of, "shell"))).toBe("enable_until_idle");
    expect(updateToolOverridesMember(of, toolDraftOf(of))).toEqual({ changed: false });
    expect(updateToolOverridesMember(of, drafted(of, [["memory", "enable"]]))).toEqual({
      changed: true,
      value: { families: { memory: "enable", shell: "enable_until_idle" } },
    });
  });

  it("writes back a stored enable of a family it never enables itself", () => {
    // An enable of shared work items stored by another surface: another edit carries it as it is.
    const of = section([wireUnit({ id: "workgraph", override: "enable", switchable: { enable: true, disable: true } }), memory]);
    expect(updateToolOverridesMember(of, drafted(of, [["memory", "enable"]]))).toEqual({
      changed: true,
      value: { families: { memory: "enable", workgraph: "enable" } },
    });
  });

  it("builds no member for a section that is read-only, whatever the form holds", () => {
    const forced: ToolOverrides = { families: { shell: "enable", memory: "enable" }, rest: {} };
    for (const options of [
      { members: { can_change: false } },
      { members: { can_change: false, change_refusal: { kind: "access_denied" } } },
      { members: { can_change: true, change_refusal: { kind: "access_denied" } } },
      { record: "enable" },
      { record: { families: { shell: "disable" } } },
    ] as SectionOptions[]) {
      const of = section([shell, memory], options);
      expect(of.state.mode, JSON.stringify(options)).toBe("read_only");
      expect(createToolOverridesMember(of, forced), JSON.stringify(options)).toBeUndefined();
      expect(updateToolOverridesMember(of, forced), JSON.stringify(options)).toEqual({ changed: false });
      expect(updateToolOverridesMember(of, noToolOverrides()), JSON.stringify(options)).toEqual({ changed: false });
    }
    // The same form in a section that may be changed is sent.
    expect(updateToolOverridesMember(section([shell, memory]), forced)).toEqual({ changed: true, value: { families: { memory: "enable", shell: "enable" } } });
    // A form that holds a disable of its own is not, there either: no row offers one.
    expect(updateToolOverridesMember(section([shell, memory]), { families: { shell: "enable", memory: "disable" }, rest: {} })).toEqual({ changed: false });
  });
});

describe("a reset says what it hands back", () => {
  it("names each family that goes back to the profile and what the agent's next build then includes", () => {
    const of = section([
      wireUnit({ id: "mob", preset: "on", override: "disable", resolved: { state: "off" } }),
      wireUnit({ id: "shell", preset: "off", override: "enable", resolved: { state: "on" } }),
      wireUnit({ id: "memory", preset: "not_known", override: "disable" }),
      wireUnit({ id: "schedule", preset: "on" }),
    ]);
    expect(toolsResetOffered(of, toolDraftOf(of))).toBe(true);
    expect(toolsResetEffects(of, toolDraftOf(of))).toEqual([
      "Team management goes back to the profile. The profile turns it on: the agent's next build includes it.",
      "Shell goes back to the profile. The profile leaves it off: the agent's next build does not include it.",
      "Memory goes back to the profile. What the profile says is not known, so what the agent's next build includes is not known.",
    ]);
  });

  it("says that it clears choices the console cannot show", () => {
    const record = { families: { shell: "enable", retired_family: "disable", other_one: "enable" }, bundles: { research: "enable" } };
    const of = section([wireUnit({ id: "shell", override: "enable" })], { record });
    expect(toolsResetEffects(of, toolDraftOf(of))).toEqual([
      "Shell goes back to the profile. The profile leaves it off: the agent's next build does not include it.",
      "2 more stored choices, for tools this agent's host did not list, are cleared too.",
      "Stored choices of a kind this console cannot show are cleared too.",
    ]);
    const one = section([], { record: { families: { retired_family: "disable" } } });
    expect(toolsResetEffects(one, toolDraftOf(one))).toEqual(["1 more stored choice, for a tool this agent's host did not list, is cleared too."]);
    expect(toolsResetEffects(editable(), toolDraftOf(editable()))).toEqual([]);
  });

  it("does not promise a build that a lock stands against", () => {
    const of = section([
      wireUnit({ id: "shell", preset: "on", override: "disable", resolved: { state: "off", lock: "profile_denies" } }),
      wireUnit({ id: "memory", preset: "on", override: "disable", resolved: { state: "off", lock: true } }),
    ]);
    expect(toolsResetEffects(of, toolDraftOf(of))).toEqual([
      "Shell goes back to the profile. The profile turns it on. A lock applies to it.",
      "Memory goes back to the profile. The profile turns it on.",
    ]);
  });

  it("names a family by its own row, not by a unit of another kind with the same id", () => {
    const of = section([wireUnit({ kind: "bundle", id: "shell", preset: "on" }), wireUnit({ id: "shell", preset: "off", override: "enable" })]);
    expect(toolsResetEffects(of, toolDraftOf(of))).toEqual([
      "Shell goes back to the profile. The profile leaves it off: the agent's next build does not include it.",
    ]);
  });

  it("says nothing where no reset is offered", () => {
    const refused = section([wireUnit({ override: "enable" })], { members: { can_change: false } });
    expect(toolsResetEffects(refused, toolDraftOf(refused))).toEqual([]);
  });
});

describe("the section in words", () => {
  it("says that the shared profile is not changed here, and that a saved choice takes nothing back", () => {
    expect(toolsSectionNotes(editable())).toEqual([
      "These choices are this agent's own. The shared profile is not changed here, and other agents of the profile keep its tools.",
      "A choice made here connects the agent to no other agent. Where a tool comes with a grant, its row says so.",
      "A saved choice is a setting for the agent's next build: it takes no grant back and stops nothing the agent is doing now.",
      "For example, an agent is built anew when it next wakes or is resumed, when it next runs after a move to another profile or after it is archived and unarchived, and when its gateway restarts. Until then a running agent keeps the tools it has.",
    ]);
    // The same for a caller who may not change them.
    expect(toolsSectionNotes(section([wireUnit()], { members: { can_change: false } }))).toEqual(toolsSectionNotes(editable()));
  });

  it("says once when an agent is built anew, and promises no moment", () => {
    const note = toolsSectionNotes(editable()).at(-1)!;
    expect(note).toBe(TOOLS_NEXT_BUILD_OCCASIONS);
    // The occasions the gateway's reference names: a wake or a resume, a run after a move, a run after an archive
    // and unarchive, a restart of the gateway.
    for (const occasion of ["wakes", "resumed", "after a move to another profile", "archived and unarchived", "gateway restarts"]) {
      expect(note).toContain(occasion);
    }
    // It does not read as the whole list: the reference names these among the occasions.
    expect(note.startsWith("For example, ")).toBe(true);
    // Nothing of now, and no promise of when.
    expect(note).not.toMatch(/\b(now on|is on|is off|at once|immediately|will be)\b/i);
    // A new agent has no build to wait for: its note is the profile's, and its first build is said at its rows.
    const fresh = toolsSectionNotes(section([wireUnit()], { asked: {} }));
    expect(fresh).toHaveLength(2);
    expect(fresh.join(" ")).not.toContain("built anew");
  });
});

describe("what a form saves of its tool choices", () => {
  const units = [
    wireUnit({ id: "shell", preset: "off" }),
    wireUnit({ id: "memory", preset: "on", resolved: { state: "on" } }),
    // A family of the profile's grant gate: mounted closed whatever its switch says; a disable takes it out.
    wireUnit({ id: "schedule", preset: "off", resolved: { state: "on", lock: "grant_required" }, switchable: { enable: false, disable: true, reason: "grant_required" } }),
    wireUnit({ id: "image_generation", preset: "off", resolved: { state: "off", lock: "not_offered_by_host" }, switchable: { enable: false, disable: true, reason: "not_offered_by_host" } }),
  ];
  const unitOf = (of: ToolsSection, id: string) => of.tools.units.find((entry) => entry.id === id)!;
  const form = (families: Record<string, string>): ToolOverrides => ({ families, rest: {} });

  it("says that a choice only restates the profile from what the read says of the family, and of no family under a lock", () => {
    const of = section(units);
    expect(toolChoiceRestatesProfile(unitOf(of, "shell"), "disable")).toBe(true);
    expect(toolChoiceRestatesProfile(unitOf(of, "shell"), "enable")).toBe(false);
    expect(toolChoiceRestatesProfile(unitOf(of, "memory"), "enable")).toBe(true);
    expect(toolChoiceRestatesProfile(unitOf(of, "memory"), "disable")).toBe(false);
    // Following the profile restates nothing: it is no choice of the agent's own.
    expect(toolChoiceRestatesProfile(unitOf(of, "shell"), "inherit")).toBe(false);
    // Under a lock the console does not say it: a disable of a gated family is stored, and what a lock does to another is the gateway's to say.
    expect(toolChoiceRestatesProfile(unitOf(of, "schedule"), "disable")).toBe(false);
    expect(toolChoiceRestatesProfile(unitOf(of, "image_generation"), "disable")).toBe(false);
    // Nor where the lock or the profile's word could not be read, nor of a unit that is no family.
    expect(toolChoiceRestatesProfile(unit({ preset: "off", resolved: { state: "off", lock: 7 } }), "disable")).toBe(false);
    expect(toolChoiceRestatesProfile(unit({ preset: "not_known" }), "disable")).toBe(false);
    expect(toolChoiceRestatesProfile(unit({ kind: "bundle", preset: "off" }), "disable")).toBe(false);
  });

  it("says so in the hint of such a choice, which stays a choice a person can make", () => {
    const of = section(units);
    const shell = toolChoiceOptions(of, unitOf(of, "shell"));
    expect(shell.map((option) => option.offered)).toEqual([true, true]);
    // The profile leaves the shell off: its enable is a choice of the agent's own.
    expect(shell[1].hint).toBe("Its next build includes it, unless something locks it.");
    const memory = toolChoiceOptions(of, unitOf(of, "memory"));
    expect(memory.map((option) => option.offered)).toEqual([true, true]);
    expect(memory[1].hint).toBe("The profile already turns it on: the host keeps this choice as following the profile.");
    // A gated family takes no enable, and its row has no choice that takes it out.
    expect(toolChoiceOptions(of, unitOf(of, "schedule")).map((option) => [option.value, option.offered])).toEqual([["inherit", true], ["enable", false]]);
    // A new agent: the same, of its first build.
    const fresh = section(units, { asked: {} });
    expect(toolChoiceOptions(fresh, unitOf(fresh, "memory"))[1].hint).toBe("The profile already turns it on: the host keeps this choice as following the profile.");
    expect(toolChoiceOptions(fresh, unitOf(fresh, "shell"))[1].hint).toBe("Its first build includes it, unless something locks it.");
  });

  it("builds the member of a form that changes a choice, and says where the form holds what the record holds", () => {
    const of = section(units);
    expect(toolsSaveOf(of, toolDraftOf(of))).toEqual({ kind: "unchanged" });
    expect(toolsSaveOf(of, form({ shell: "enable" }))).toEqual({ kind: "member", value: { families: { shell: "enable" } } });
    expect(toolsSaveOf(of, form({ memory: "enable", shell: "enable" }))).toEqual({ kind: "member", value: { families: { memory: "enable", shell: "enable" } } });
    // A reset of an agent that holds a choice is a change: the whole value, with no choice in it.
    const held = section([wireUnit({ id: "shell", preset: "off", override: "enable" }), wireUnit({ id: "memory", preset: "on" })]);
    expect(toolsSaveOf(held, toolDraftOf(held))).toEqual({ kind: "unchanged" });
    expect(toolsSaveOf(held, form({}))).toEqual({ kind: "member", value: { families: {} } });
    // A disable a record still holds (an earlier build wrote it) is carried as it is beside another change, and
    // handing it back to the profile is a change like any other.
    const legacy = section([wireUnit({ id: "shell", preset: "off" }), wireUnit({ id: "memory", preset: "on", override: "disable", resolved: { state: "off" } })]);
    expect(toolsSaveOf(legacy, toolDraftOf(legacy))).toEqual({ kind: "unchanged" });
    expect(toolsSaveOf(legacy, withToolChoice(legacy, toolDraftOf(legacy), unitOf(legacy, "shell"), "enable")))
      .toEqual({ kind: "member", value: { families: { memory: "disable", shell: "enable" } } });
    expect(toolsSaveOf(legacy, withToolChoice(legacy, toolDraftOf(legacy), unitOf(legacy, "memory"), "inherit")))
      .toEqual({ kind: "member", value: { families: {} } });
  });

  it("says where the only change of a form is a choice that restates the profile, and still hands over what was chosen", () => {
    const of = section(units);
    // The console drops no choice on its own judgment: the value is the form's, whole. Whether it is sent is the form's rule.
    expect(toolsSaveOf(of, form({ memory: "enable" }))).toEqual({ kind: "restates_profile", value: { families: { memory: "enable" } } });
    const given = section([wireUnit({ id: "shell", preset: "on", resolved: { state: "on" } }), wireUnit({ id: "memory", preset: "on", resolved: { state: "on" } })]);
    expect(toolsSaveOf(given, form({ memory: "enable", shell: "enable" }))).toEqual({ kind: "restates_profile", value: { families: { memory: "enable", shell: "enable" } } });
    // Beside a choice that changes something it is a change, and the value carries both.
    expect(toolsSaveOf(of, form({ memory: "enable", shell: "enable" }))).toEqual({ kind: "member", value: { families: { memory: "enable", shell: "enable" } } });
    // A disable is no restatement and no change: no row offers one, for any family, and a form that holds one is not saved.
    const notOffered = { kind: "blocked", why: "The tool choices made in this form are not saved: one of them is a choice its row does not offer." };
    for (const id of ["shell", "memory", "schedule", "image_generation"]) expect(toolsSaveOf(of, form({ [id]: "disable" })), id).toEqual(notOffered);
    // Over a stored choice: handing the family back to the profile is a change, and a disable in its place is not saved.
    const held = section([wireUnit({ id: "shell", preset: "off", override: "enable" })]);
    expect(toolsSaveOf(held, form({ shell: "disable" }))).toEqual(notOffered);
    expect(toolsSaveOf(held, withToolChoice(held, toolDraftOf(held), unitOf(held, "shell"), "inherit"))).toEqual({ kind: "member", value: { families: {} } });
    // And a stored choice kept beside a restating one changes nothing.
    const two = section([wireUnit({ id: "shell", preset: "off", override: "enable" }), wireUnit({ id: "memory", preset: "on" })]);
    expect(toolsSaveOf(two, form({ shell: "enable", memory: "enable" }))).toEqual({ kind: "restates_profile", value: { families: { memory: "enable", shell: "enable" } } });
  });

  it("does not lose in silence a choice that cannot be saved: it says that it is not saved, and why", () => {
    // The form made a choice, and the section is read-only now (the agent changed since the form read it).
    const stale = section(units, { digest: LATER_DIGEST });
    expect(toolsSaveOf(stale, form({ shell: "enable" }))).toEqual({
      kind: "blocked",
      why: "The tool choices made in this form are not saved. The agent's record and its tools were not read at the same revision of the agent. Nothing is changed until they are: read the agent again.",
    });
    const refused = section(units, { members: { can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN } });
    expect(toolsSaveOf(refused, form({ shell: "enable" }))).toEqual({
      kind: "blocked", why: `The tool choices made in this form are not saved. ${DENIED_SOMEONE_CAN}`,
    });
    // On a host that lists no admin the reason says that nobody can, and promises nobody.
    const nobody = section(units, { members: { can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_NO_ADMIN } });
    expect(toolsSaveOf(nobody, form({ shell: "enable" }))).toEqual({
      kind: "blocked", why: `The tool choices made in this form are not saved. ${DENIED} ${NOBODY_CAN}`,
    });
    // A read-only section whose form holds what the record holds blocks nothing: there is nothing of tools to save.
    expect(toolsSaveOf(stale, toolDraftOf(stale))).toEqual({ kind: "unchanged" });
    // A choice no row offers, built by hand.
    const of = section(units);
    expect(toolsSaveOf(of, form({ schedule: "enable" }))).toEqual({
      kind: "blocked", why: "The tool choices made in this form are not saved: one of them is a choice its row does not offer.",
    });
    // A form whose other members hold themselves, and a section the model did not make.
    const rest: Record<string, unknown> = {};
    rest.again = rest;
    expect(toolsSaveOf(of, { families: { shell: "enable" }, rest }).kind).toBe("blocked");
    expect(toolsSaveOf({ ...of }, form({ shell: "enable" })).kind).toBe("blocked");
  });

  it("says where a form holds choices that a section, read-only now, cannot send, and what the form is without them", () => {
    const refused = section(units, { members: { can_change: false, change_refusal: { kind: "access_denied" } } });
    expect(toolChoicesHeldBack(refused, form({ shell: "enable" }))).toBe(true);
    // What the record holds is held back by nothing, and neither is anything in a section that may be changed.
    expect(toolChoicesHeldBack(refused, toolDraftOf(refused))).toBe(false);
    expect(toolChoicesHeldBack(section(units), form({ shell: "enable" }))).toBe(false);
    // A choice no row offers, in a section that may be changed, is not held back by the section: the save says of it what it is.
    expect(toolChoicesHeldBack(section(units), form({ schedule: "enable" }))).toBe(false);
    // Over a stored choice: the form without what it changed is the record's, not an empty one.
    const held = section([wireUnit({ id: "shell", preset: "off", override: "enable" })], { members: { can_change: false } });
    expect(toolChoicesHeldBack(held, form({}))).toBe(true);
    expect(toolChoicesHeldBack(held, toolDraftOf(held))).toBe(false);
    expect(toolsSaveOf(held, toolDraftOf(held))).toEqual({ kind: "unchanged" });
    // A new agent's section.
    const fresh = toolsSection(read(units, { can_change: false }, {}), noStoredToolOverrides());
    expect(toolChoicesHeldBack(fresh, form({ shell: "enable" }))).toBe(true);
    expect(toolChoicesHeldBack(fresh, toolDraftOf(fresh))).toBe(false);
    expect(TOOL_CHOICES_HELD_BACK).toBe("This form holds tool choices that cannot be sent from this section as it is now.");
  });

  it("says one fixed sentence after a save that carried tool choices was committed", () => {
    expect(TOOL_CHOICES_SAVED).toBe("Saved. The agent's next build takes these choices; until then it keeps the tools it has, and nothing it is doing now is stopped.");
    // It says nothing is on or off now, and nothing of a grant taken back.
    expect(TOOL_CHOICES_SAVED).not.toMatch(/\b(now on|now off|is on|is off|at once|immediately|revoked)\b/i);
  });
});

describe("the memory tools, where the host gives the agents of a profile no memory of their own", () => {
  // The gateway's answer for the memory family under such a profile: the switch takes no enable, with the reason
  // "not offered". That reason is the host's answer for the profile, not the team's definition: the console tells
  // it by the unit (the family is memory), and says so in its own words.
  const NOT_OFFERED = { enable: false, disable: true, reason: "not_offered_by_host" };
  const DORMANT = { state: "not_known", source: "none" };
  const NOW = "The agent is not running, and no build of it is on record.";
  const memory = (members: Wire) => ({ id: "memory", active: DORMANT, switchable: NOT_OFFERED, ...members });
  const choices = (members: Wire) => {
    const of = section([wireUnit(members)]);
    return toolChoiceOptions(of, of.tools.units[0]);
  };

  it("says of memory tools that are not mounted that the host does not give the profile's agents a memory of their own", () => {
    const off = memory({ preset: "off", resolved: { state: "off", lock: "not_offered_by_host" }, usable: { state: "no", reason: "not_offered_by_host" } });
    expect(shown(off)).toEqual({ mark: "not_offered", label: "Not offered", tone: "neutral", lines: [NOW, "Locked: the host does not give agents of this profile a memory of their own. A choice made here does not lift it."] });
    // Where an enable is not taken.
    const options = choices(off);
    expect(options.map((option) => option.offered)).toEqual([true, false]);
    expect(options[1].why).toBe("It cannot be enabled here: the host does not give agents of this profile a memory of their own.");
    // Nothing of it says that the team does not offer the tools.
    expect([...shown(off).lines, options[1].why].join(" ")).not.toMatch(/team does not offer/);
    // A new agent of such a profile.
    expect(shown(off, { asked: {} }).lines).toEqual(["There is no agent yet.", "Locked: the host does not give agents of this profile a memory of their own. A choice made here does not lift it."]);
  });

  it("says of memory tools the next build includes that the agent's own memory stays withheld", () => {
    // The record already stores the enable: the memory tools are mounted, and the switch still takes no new enable.
    const stored = memory({ preset: "off", override: "enable", resolved: { state: "on" }, usable: { state: "not_known" } });
    expect(shown(stored)).toEqual({ mark: "not_running", label: "Not running", tone: "neutral", lines: [NOW, "Its next build includes the memory tools. The agent's own memory stays withheld: the host does not give it to agents of this profile."] });
    // The profile's own switch is on, with no stored choice: the same.
    const given = memory({ preset: "on", resolved: { state: "on" }, usable: { state: "not_known" } });
    expect(shown(given).lines).toEqual([NOW, "Its next build includes the memory tools. The agent's own memory stays withheld: the host does not give it to agents of this profile."]);
    expect(shown(given).mark).toBe("not_running");
    // A running agent that has them and can use them: what it has comes first, and the rest is on its line.
    const live = shown({ ...stored, active: { state: "on", source: "live" }, usable: { state: "yes" } });
    expect(live.mark).toBe("on");
    expect(live.lines).toEqual(["The agent has it now and can use it.", "Its next build includes the memory tools. The agent's own memory stays withheld: the host does not give it to agents of this profile."]);
    // A new agent of a profile that turns them on.
    expect(shown(given, { asked: {} }).lines).toEqual([
      "There is no agent yet.",
      "As the profile stands, a new agent's first build includes it.",
      "The agent's own memory stays withheld: the host does not give it to agents of this profile.",
    ]);
    for (const row of [shown(stored), shown(given), live]) expect(row.lines.join(" ")).not.toMatch(/team does not offer/);
  });

  it("does not say that no choice lifts the lock where handing a stored disable back to the profile mounts the memory tools", () => {
    // The profile turns the memory tools on and the record stores a disable: the next build leaves them out, and
    // no enable mounts them. A reset of that disable does, so the lock's line does not say that no choice lifts it.
    const disabled = memory({ preset: "on", override: "disable", resolved: { state: "off", lock: "not_offered_by_host" }, usable: { state: "no", reason: "not_offered_by_host" } });
    expect(shown(disabled).lines).toEqual([NOW, "Locked: the host does not give agents of this profile a memory of their own."]);
    // The choice that lifts the lock does not say that a lock applies to it: it says what the profile gives.
    expect(choices(disabled)[0]).toMatchObject({ value: "inherit", offered: true, hint: "The profile turns it on: the agent's next build includes it." });
  });

  it("does not say that no choice lifts the lock where the record stores a disable and what the profile says is not known", () => {
    // A profile whose switch the gateway's read does not have: the record stores a disable, the build is known to
    // leave the tools out, and a reset leaves no stored switch, so no lock. The line does not say that no choice
    // lifts it, and the choice that lifts it promises no build.
    const unknown = memory({ preset: "not_known", override: "disable", resolved: { state: "off", lock: "not_offered_by_host" }, usable: { state: "no", reason: "not_offered_by_host" } });
    expect(shown(unknown).lines).toEqual([NOW, "Locked: the host does not give agents of this profile a memory of their own."]);
    expect(choices(unknown)[0]).toMatchObject({ value: "inherit", offered: true, hint: "What the profile says is not known, so what the agent's next build includes is not known." });
  });

  it("keeps the end of the lock's line, and the caveat at the choice, where no choice lifts the lock", () => {
    // Where the profile leaves the memory tools off, no choice mounts them: the line keeps its end, and "as the
    // profile says" says that a lock applies.
    const off = memory({ preset: "off", resolved: { state: "off", lock: "not_offered_by_host" }, usable: { state: "no", reason: "not_offered_by_host" } });
    expect(shown(off).lines[1]).toBe("Locked: the host does not give agents of this profile a memory of their own. A choice made here does not lift it.");
    expect(choices(off)[0].hint).toBe("The profile leaves it off. A lock applies to it.");
    // Every other lock keeps the caveat at "as the profile says": handing a family back to the profile does not
    // lift the profile's gate, its deny list or the team's definition.
    for (const lock of ["grant_required", "profile_denies", "profile_read_only"]) {
      expect(choices({ id: "shell", preset: "on", override: "disable", resolved: { state: "off", lock } })[0].hint, lock).toBe("The profile turns it on. A lock applies to it.");
    }
    expect(choices({ id: "shell", preset: "on", override: "disable", resolved: { state: "off", lock: "not_offered_by_host" } })[0].hint).toBe("The profile turns it on. A lock applies to it.");
    // Another lock of the memory tools is no lock a choice lifts: the profile turns them on behind its gate.
    const gatedOn = memory({ preset: "on", resolved: { state: "on", lock: "grant_required" }, usable: { state: "no", reason: "grant_required" } });
    expect(shown(gatedOn).lines[1]).toBe("Locked: it needs a grant that has not been given. A choice made here does not lift it.");
    expect(choices(gatedOn)[0].hint).toBe("The profile turns it on. A lock applies to it.");
  });

  it("gives no lock, and the host's reason, where what the profile says of the memory tools is not known", () => {
    const unknown = memory({ preset: "not_known", resolved: { state: "not_known" }, usable: { state: "not_known" } });
    expect(shown(unknown).lines).toEqual([
      NOW,
      "What its next build includes is not known.",
      "The host does not give agents of this profile a memory of their own.",
    ]);
    expect(shown(unknown).mark).toBe("not_offered");
    expect(choices(unknown)[1].why).toBe("It cannot be enabled here: the host does not give agents of this profile a memory of their own.");
  });

  it("keeps the words of every other family, and tells the memory tools from the agent's own memory in the row's hint", () => {
    expect(toolUnitHint({ kind: "family", id: "memory" })).toBe("The memory tools: searching what was remembered. The agent's own memory is given by its host, not chosen here.");
    // Another family in the same state reads as it did.
    const shell = { id: "shell", active: DORMANT, switchable: NOT_OFFERED, preset: "off", resolved: { state: "off", lock: "not_offered_by_host" }, usable: { state: "no", reason: "not_offered_by_host" } };
    expect(shown(shell).lines).toEqual([NOW, "Locked: this team does not offer it. A choice made here does not lift it."]);
    expect(choices(shell)[1].why).toBe("It cannot be enabled here: this team does not offer it.");
    // Its lock's line keeps its end whatever the profile and the record say: only the memory tools have a lock
    // that handing a choice back lifts.
    expect(shown({ ...shell, preset: "on", override: "disable" }).lines).toEqual([NOW, "Locked: this team does not offer it. A choice made here does not lift it."]);
    // The memory tools behind the profile's gate: locked by the gate, as any family; the host's reason is said
    // where an enable is not taken, and nothing says that the agent's own memory is all that is withheld.
    const gated = memory({ preset: "off", resolved: { state: "on", lock: "grant_required" }, usable: { state: "no", reason: "grant_required" } });
    expect(shown(gated)).toMatchObject({ mark: "locked", lines: [NOW, "Locked: it needs a grant that has not been given. A choice made here does not lift it."] });
    expect(choices(gated)[1].why).toBe("It cannot be enabled here: the host does not give agents of this profile a memory of their own.");
    // The memory tools of a profile whose agents the host does give a memory of their own (the switch takes an
    // enable): nothing is said to be withheld.
    const plain = shown({ id: "memory", active: DORMANT, preset: "on", resolved: { state: "on" }, usable: { state: "not_known" } });
    expect(plain.lines).toEqual([NOW, "Its next build includes it."]);
    expect(plain.mark).toBe("not_running");
    // A unit of another kind that is called memory is no memory family: its lock reads as any unit's.
    expect(shown({ ...shell, kind: "bundle", id: "memory" }).lines).toEqual([NOW, "Locked: this team does not offer it. A choice made here does not lift it."]);
    expect(toolUnitHint({ kind: "bundle", id: "memory" })).toBe("");
  });

  it("says of a refused enable of the memory tools that the host is the reason, at a save and at a create", () => {
    const refused = (field: string) => ({ kind: "unsupported", field, data: { feature: "tool_family_not_offered_by_host" } });
    expect(toolsRefusalWords(refused("set.tool_overrides.families.memory"), { onlyTools: true }))
      .toBe("The host does not give agents of this profile a memory of their own, so the memory tools cannot be enabled. Nothing was changed.");
    expect(toolsRefusalWords(refused("agents[0].tool_overrides.families.memory"), { onlyTools: false, create: true }))
      .toBe("The host does not give agents of this profile a memory of their own, so the memory tools cannot be enabled. The agent was not created.");
    // Another family keeps its sentence.
    expect(toolsRefusalWords(refused("set.tool_overrides.families.shell"), { onlyTools: true }))
      .toBe("This team does not offer that tool, so it cannot be enabled. Nothing was changed.");
    // Another feature at the memory family keeps its own.
    expect(toolsRefusalWords({ kind: "unsupported", field: "set.tool_overrides.families.memory", data: { feature: "tool_family_grant_required" } }, { onlyTools: true }))
      .toBe("This tool needs a grant that has not been given, and a choice made here gives none. Nothing was changed.");
  });
});

describe("a save whose tool choices would change nothing", () => {
  it("says that nothing is changed and that the agent keeps the choices it has, of its own and of its profile", () => {
    // The notice is said of an agent that may hold a choice of its own (shown on its row as stored): it does not
    // say that the agent follows its profile.
    expect(TOOL_CHOICES_ONLY_RESTATE).toBe("Nothing is changed: the tool choices you made are what the profile already gives, so the agent keeps the choices it has.");
    expect(TOOL_CHOICES_ONLY_RESTATE).not.toMatch(/following its profile/);
  });
});

describe("a choice the record already holds, where the profile has come to give the same", () => {
  // The record stores an enable of schedules; the shared profile was edited afterwards and turns them on itself.
  const units = [
    wireUnit({ id: "schedule", preset: "on", override: "enable", resolved: { state: "on" } }),
    wireUnit({ id: "builtins", preset: "on", resolved: { state: "on" } }),
    wireUnit({ id: "shell", preset: "off" }),
  ];
  const asItIs = () => toolsSection(read(units), parseToolOverrides(recordOf(units)), DIGEST, "worker");
  const moved = () => toolsSection(read(units, { profile: "reviewer" }), parseToolOverrides(recordOf(units)), DIGEST, "worker");
  const withChoice = (of: ToolsSection, id: string, choice: "enable" | "disable") =>
    withToolChoice(of, toolDraftOf(of), of.tools.units.find((entry) => entry.id === id)!, choice);

  it("counts a choice equal to the record's as stored, not as one that only restates the profile, in a section of the agent as it is", () => {
    const of = asItIs();
    // The form adds only a choice that restates the profile. The gateway carries the stored choice as it is and
    // stores nothing of the new one: the save would change nothing, and is not one to send alone.
    const restating = withChoice(of, "builtins", "enable");
    expect(toolsSaveOf(of, restating)).toEqual({ kind: "restates_profile", value: { families: { builtins: "enable", schedule: "enable" } } });
    // A section that was not told the record's profile is the agent as it is: the same.
    const untold = toolsSection(read(units), parseToolOverrides(recordOf(units)), DIGEST);
    expect(toolsSaveOf(untold, withChoice(untold, "builtins", "enable"))).toMatchObject({ kind: "restates_profile" });
    // A choice that is no restatement beside it is a change, sent whole.
    expect(toolsSaveOf(of, withChoice(of, "shell", "enable"))).toEqual({ kind: "member", value: { families: { schedule: "enable", shell: "enable" } } });
    // The stored choice handed back to the profile is a change of the record too.
    const back = withToolChoice(of, toolDraftOf(of), of.tools.units[0], "inherit");
    expect(toolsSaveOf(of, back)).toEqual({ kind: "member", value: { families: {} } });
  });

  it("judges every choice on the new profile in a section that shows the agent as a move would leave it", () => {
    // In a move the gateway judges every family the update names on the new profile: the stored choice that
    // restates it there is left out, so the save does change what the record holds.
    const of = moved();
    expect(toolsSaveOf(of, withChoice(of, "builtins", "enable"))).toEqual({ kind: "member", value: { families: { builtins: "enable", schedule: "enable" } } });
  });

  it("says of the stored choice that it is stored and that the profile gives the same now, not that the host will keep it as following the profile", () => {
    const of = asItIs();
    const stored = toolChoiceOptions(of, of.tools.units[0]).find((option) => option.value === "enable")!;
    expect(stored.offered).toBe(true);
    expect(stored.hint).toBe("This agent's own choice, as stored. The profile gives the same now.");
    // A choice the record does not hold, that restates the profile, keeps the hint it had.
    const fresh = toolChoiceOptions(of, of.tools.units[1]).find((option) => option.value === "enable")!;
    expect(fresh.hint).toBe("The profile already turns it on: the host keeps this choice as following the profile.");
    // In a section of the agent on another profile the stored choice is judged there if the form sends tool choices.
    const there = moved();
    expect(toolChoiceOptions(there, there.tools.units[0]).find((option) => option.value === "enable")!.hint)
      .toBe("The profile already turns it on: the host keeps this choice as following the profile.");
  });
});

describe("what a form says after a save that carried tool choices, by what the record then holds", () => {
  /** What is said of a save that sent `families`, over a record that held `before` and holds `after` once it is read
   * again (null: it was not read). */
  const said = (families: Record<string, string>, after: unknown, before: unknown = undefined) =>
    toolChoicesSavedWords({ families }, after === null ? null : parseToolOverrides(after), parseToolOverrides(before));
  const NOT_STORED = "not stored, because it is what the profile already gives; the agent keeps following its profile for it.";
  const UNTIL_THEN = "until then it keeps the tools it has, and nothing it is doing now is stopped.";

  it("says the fixed sentence where the record holds every choice the save carried", () => {
    expect(said({ shell: "enable" }, { families: { shell: "enable" } })).toEqual([TOOL_CHOICES_SAVED]);
    expect(said({ memory: "disable", shell: "enable" }, { families: { shell: "enable", memory: "disable" } })).toEqual([TOOL_CHOICES_SAVED]);
    // A reset: the save carried no choice, and the record holds none.
    expect(said({}, undefined)).toEqual([TOOL_CHOICES_SAVED]);
    expect(said({}, { families: {} }, { families: { shell: "enable" } })).toEqual([TOOL_CHOICES_SAVED]);
    // Over a record that held choices: one kept, one changed, one handed back to the profile. Every choice sent is held.
    expect(said({ memory: "enable", shell: "enable" }, { families: { memory: "enable", shell: "enable" } }, { families: { memory: "disable", schedule: "disable", shell: "enable" } }))
      .toEqual([TOOL_CHOICES_SAVED]);
  });

  it("says of a choice the record does not hold, and held none of before, that it is not stored, by the family's plain name", () => {
    // A family the host does not offer, the profile leaves it off, disabled for the agent.
    expect(said({ image_generation: "disable" }, undefined)).toEqual([`Saved. Image generation: ${NOT_STORED}`]);
    // The same of a family under a lock, and of a family this console has no words for.
    expect(said({ schedule: "disable" }, { families: {} })).toEqual([`Saved. Schedules: ${NOT_STORED}`]);
    expect(said({ web_search: "enable" }, undefined)).toEqual([`Saved. Web search: ${NOT_STORED}`]);
    // Two: "Saved." is said once, and each family has its line, in the order of their ids.
    expect(said({ schedule: "disable", builtins: "enable" }, undefined)).toEqual([`Saved. Built-in tools: ${NOT_STORED}`, `Schedules: ${NOT_STORED}`]);
    for (const line of said({ image_generation: "disable" }, undefined)) {
      expect(line).not.toContain("next build takes");
      expect(line).not.toMatch(/image_generation/);
    }
  });

  it("says of a stored choice the save took back that it is taken back, what the next build then does, and that the agent keeps its tools until then", () => {
    // The record held an enable for a family the profile leaves off (the agent as built has the tool). "Disable" is
    // what the profile already gives: the gateway stores none of it, and takes the stored enable back with the save.
    expect(said({ shell: "disable" }, undefined, { families: { shell: "enable" } })).toEqual([
      `Saved. Shell: the stored choice (enable) is taken back, so the agent's next build follows its profile for it; ${UNTIL_THEN} `
      + "The choice made now (disable) is what the profile already gives, and is not stored.",
    ]);
    // It does not say that the agent keeps following its profile (it did not follow it), and it does say what holds until the next build.
    const line = said({ shell: "disable" }, undefined, { families: { shell: "enable" } })[0];
    expect(line).not.toMatch(/keeps following/);
    expect(line).toContain("until then it keeps the tools it has");
    expect(line).not.toMatch(/\b(is off now|now off|at once|immediately)\b/i);
    // The other way round, over a stored disable.
    expect(said({ memory: "enable" }, { families: {} }, { families: { memory: "disable" } })).toEqual([
      `Saved. Memory: the stored choice (disable) is taken back, so the agent's next build follows its profile for it; ${UNTIL_THEN} `
      + "The choice made now (enable) is what the profile already gives, and is not stored.",
    ]);
  });

  it("does not call a stored choice the save carried along a choice made now", () => {
    // The record held an enable that the profile has come to give since (the profile was edited). The person changes
    // another family; the form sends the whole value, the stored enable with it, and the gateway leaves it out as a
    // restatement. The person made no choice for that family in this form.
    expect(said({ memory: "disable", shell: "enable" }, { families: { memory: "disable" } }, { families: { shell: "enable" } })).toEqual([
      `Saved. The agent's next build takes the choice for Memory; ${UNTIL_THEN}`,
      `Shell: the stored choice (enable) is taken back, so the agent's next build follows its profile for it; ${UNTIL_THEN} `
      + "It is what the profile gives now, and is no longer stored.",
    ]);
    const lines = said({ memory: "disable", shell: "enable" }, { families: { memory: "disable" } }, { families: { shell: "enable" } });
    expect(lines.join(" ")).not.toContain("The choice made now");
    // A choice that IS made now, over another stored one, is still said as made now.
    expect(said({ shell: "disable" }, undefined, { families: { shell: "enable" } })[0]).toContain("The choice made now (disable) is what the profile already gives, and is not stored.");
  });

  it("names a choice handed back to the profile in the same save as a choice that is not stored", () => {
    // Stored: memory disabled. The form hands Memory back to the profile and disables a family the host does not
    // offer. Sent: that one disable. The record then holds nothing: the next build changes Memory, and a line says so.
    expect(said({ image_generation: "disable" }, undefined, { families: { memory: "disable" } })).toEqual([
      `Saved. Memory: the stored choice (disable) is taken back, so the agent's next build follows its profile for it; ${UNTIL_THEN}`,
      `Image generation: ${NOT_STORED}`,
    ]);
  });

  it("says of a save of which the record holds some choices and not others which is which", () => {
    expect(said({ image_generation: "disable", shell: "enable" }, { families: { shell: "enable" } })).toEqual([
      `Saved. The agent's next build takes the choice for Shell; ${UNTIL_THEN}`,
      `Image generation: ${NOT_STORED}`,
    ]);
    expect(said({ builtins: "enable", memory: "disable", schedule: "disable", shell: "enable" }, { families: { memory: "disable", shell: "enable" } })).toEqual([
      `Saved. The agent's next build takes the choices for Memory and Shell; ${UNTIL_THEN}`,
      `Built-in tools: ${NOT_STORED}`,
      `Schedules: ${NOT_STORED}`,
    ]);
    expect(said(
      { image_generation: "disable", memory: "disable", schedule: "disable", shell: "enable" },
      { families: { memory: "disable", schedule: "disable", shell: "enable" } },
    )[0]).toBe(`Saved. The agent's next build takes the choices for Memory, Schedules and Shell; ${UNTIL_THEN}`);
    // The fixed sentence, which speaks of every choice, is not said of such a save.
    expect(said({ image_generation: "disable", shell: "enable" }, { families: { shell: "enable" } })).not.toContain(TOOL_CHOICES_SAVED);
    // Every kind in one save, each in its line: stored first, then what was taken back, then what was not stored.
    expect(said(
      { image_generation: "disable", schedule: "disable", shell: "enable" },
      { families: { shell: "enable" } },
      // As the record wrote them, in no order: the lines are in the order of the families' ids.
      { families: { shell: "enable", schedule: "enable", memory: "disable" } },
    )).toEqual([
      `Saved. The agent's next build takes the choice for Shell; ${UNTIL_THEN}`,
      `Memory: the stored choice (disable) is taken back, so the agent's next build follows its profile for it; ${UNTIL_THEN}`,
      `Schedules: the stored choice (enable) is taken back, so the agent's next build follows its profile for it; ${UNTIL_THEN} `
      + "The choice made now (disable) is what the profile already gives, and is not stored.",
      `Image generation: ${NOT_STORED}`,
    ]);
  });

  it("affirms nothing where the record cannot be compared with what was sent", () => {
    const UNKNOWN = "Saved. Read the agent again to see which tool choices the record holds.";
    expect(TOOL_CHOICES_SAVED_NOT_COMPARED).toBe(UNKNOWN);
    // The record was not read after the save.
    expect(said({ shell: "enable" }, null)).toEqual([UNKNOWN]);
    // Its member cannot be read.
    expect(said({ shell: "enable" }, "shell")).toEqual([UNKNOWN]);
    // It holds another choice than the one sent, or a choice the save did not carry: not what this save made.
    expect(said({ shell: "enable" }, { families: { shell: "disable" } })).toEqual([UNKNOWN]);
    expect(said({ shell: "enable" }, { families: { shell: "enable", memory: "disable" } })).toEqual([UNKNOWN]);
    expect(said({}, { families: { memory: "disable" } })).toEqual([UNKNOWN]);
    // What was sent cannot be read as tool choices.
    expect(toolChoicesSavedWords("shell", parseToolOverrides(undefined), parseToolOverrides(undefined))).toEqual([UNKNOWN]);
    // A record the model did not read, after the save or before it; and a record whose member could not be read before it.
    const byHand = { state: "readable" as const, overrides: { families: { shell: "enable" }, rest: {} } };
    expect(toolChoicesSavedWords({ families: { shell: "enable" } }, byHand, parseToolOverrides(undefined))).toEqual([UNKNOWN]);
    expect(toolChoicesSavedWords({ families: { shell: "enable" } }, parseToolOverrides({ families: { shell: "enable" } }), byHand)).toEqual([UNKNOWN]);
    expect(said({ shell: "enable" }, { families: { shell: "enable" } }, "shell")).toEqual([UNKNOWN]);
  });
});

describe("the record a section was made on", () => {
  it("is the one whose digest the section was handed, and no other", () => {
    const of = section();
    expect(toolsSectionOfRecord(of, DIGEST)).toBe(true);
    // The form holds another record now (the agent was read again): the section is not of it, whatever it says of itself.
    expect(toolsSectionOfRecord(of, LATER_DIGEST)).toBe(false);
    expect(toolsSectionOfRecord(of, "")).toBe(false);
    expect(toolsSectionOfRecord(of, undefined)).toBe(false);
    // A section that is read-only because the read was of another revision is still the one made on its record.
    expect(toolsSectionOfRecord(section([wireUnit()], { digest: LATER_DIGEST }), LATER_DIGEST)).toBe(true);
    // A section made on no digest is of no record, and neither is one the model did not make.
    expect(toolsSectionOfRecord(section([wireUnit()], { digest: undefined }), undefined)).toBe(false);
    expect(toolsSectionOfRecord({ ...of }, DIGEST)).toBe(false);
    expect(toolsSectionOfRecord({ ...of, recordDigest: LATER_DIGEST } as ToolsSection, LATER_DIGEST)).toBe(false);
    // A new agent's section is of no record, whatever digest it is handed.
    expect(toolsSectionOfRecord(toolsSection(read([wireUnit()], {}, {}), noStoredToolOverrides()), DIGEST)).toBe(false);
    expect(toolsSectionOfRecord(toolsSection(read([wireUnit()], {}, {}), noStoredToolOverrides(), DIGEST), DIGEST)).toBe(false);
  });
});

describe("what a New agent form sends of its tool choices", () => {
  const units = [
    wireUnit({ id: "shell", preset: "off" }),
    wireUnit({ id: "memory", preset: "on", resolved: { state: "on" } }),
    wireUnit({ id: "schedule", preset: "off", resolved: { state: "on", lock: "grant_required" }, switchable: { enable: false, disable: true, reason: "grant_required" } }),
  ];
  const fresh = (members: Wire = {}) => toolsSection(read(units, members, {}), noStoredToolOverrides());
  const form = (families: Record<string, string>): ToolOverrides => ({ families, rest: {} });

  it("sends no member for a form that made no choice", () => {
    const of = fresh();
    expect(toolsCreateOf(of, toolDraftOf(of))).toEqual({ kind: "none" });
    expect(toolsCreateOf(of, form({}))).toEqual({ kind: "none" });
    // A choice made and taken back is no choice.
    const back = withToolChoice(of, withToolChoice(of, toolDraftOf(of), of.tools.units[0], "enable"), of.tools.units[0], "inherit");
    expect(toolsCreateOf(of, back)).toEqual({ kind: "none" });
  });

  it("sends the member of the choices made, whole, and judges nothing of what the host stores of them", () => {
    const of = fresh();
    expect(toolsCreateOf(of, form({ shell: "enable" }))).toEqual({ kind: "member", value: { families: { shell: "enable" } } });
    expect(toolsCreateOf(of, form({ memory: "enable", shell: "enable" }))).toEqual({ kind: "member", value: { families: { memory: "enable", shell: "enable" } } });
    // The member is the create's own, as the model writes it everywhere.
    expect(toolsCreateOf(of, form({ shell: "enable" }))).toMatchObject({ value: createToolOverridesMember(of, form({ shell: "enable" })) });
    // A choice that only restates the profile goes with the create as the form holds it: the console drops no choice on its
    // own judgment. What the host stores of it is said afterwards, of the new agent's record, and not guessed here.
    expect(toolsCreateOf(of, form({ memory: "enable" }))).toEqual({ kind: "member", value: { families: { memory: "enable" } } });
    // A disable is no choice of a new agent's form: no row offers one, and the agent is not created with it.
    const notOffered = { kind: "blocked", why: "The agent is not created. The tool choices made in this form cannot be sent with it: one of them is a choice its row does not offer." };
    for (const id of ["shell", "memory", "schedule"]) expect(toolsCreateOf(of, form({ [id]: "disable" })), id).toEqual(notOffered);
    expect(toolsCreateOf(of, form({ memory: "enable", shell: "disable" }))).toEqual(notOffered);
  });

  it("does not lose in silence a choice that cannot be sent: it says that the agent is not created, and why", () => {
    // The form made a choice, and the section is read-only now (read again, the gateway no longer lets the caller choose).
    const refused = fresh({ can_change: false, change_refusal: { kind: "access_denied" }, ...LISTS_ADMIN });
    expect(toolsCreateOf(refused, form({ shell: "enable" }))).toEqual({
      kind: "blocked",
      why: `The agent is not created. The tool choices made in this form cannot be sent with it. ${NEW_DENIED_SOMEONE_CAN}`,
    });
    // The reason is the section's sentence: on a page that does not say whether the host lists an admin it stops at
    // the caller.
    const unsaid = fresh({ can_change: false, change_refusal: { kind: "access_denied" } });
    expect(toolsCreateOf(unsaid, form({ shell: "enable" }))).toEqual({
      kind: "blocked",
      why: `The agent is not created. The tool choices made in this form cannot be sent with it. ${NEW_DENIED}`,
    });
    // A read-only section whose form made no choice blocks nothing.
    expect(toolsCreateOf(refused, form({}))).toEqual({ kind: "none" });
    // A choice no row offers, built by hand.
    expect(toolsCreateOf(fresh(), form({ schedule: "enable" }))).toEqual({
      kind: "blocked",
      why: "The agent is not created. The tool choices made in this form cannot be sent with it: one of them is a choice its row does not offer.",
    });
    // A form whose other members hold themselves, and a section the model did not make.
    const rest: Record<string, unknown> = {};
    rest.again = rest;
    expect(toolsCreateOf(fresh(), { families: { shell: "enable" }, rest })).toEqual({
      kind: "blocked",
      why: "The agent is not created. The tool choices made in this form cannot be sent with it: the form holds something the console cannot send.",
    });
    expect(toolsCreateOf({ ...fresh() }, form({ shell: "enable" })).kind).toBe("blocked");
    // A section read for an agent that exists is no new agent's, whatever the form holds.
    expect(toolsCreateOf(section(units), form({ shell: "enable" }))).toEqual({
      kind: "blocked",
      why: "The agent is not created. The tool choices made in this form cannot be sent with it: they were made on an agent that exists.",
    });
    expect(toolsCreateOf(section(units), form({})).kind).toBe("blocked");
  });

  it("says its own fixed sentences: where the choices have no read to be judged in, and where another profile dropped them", () => {
    expect(NEW_AGENT_TOOL_CHOICES_NOT_JUDGED)
      .toBe("The agent is not created. The tool choices made in this form cannot be sent with it: the profile's tools are not read at the moment. Read the tools again, then create the agent.");
    // True of a profile chosen for the first time and of one chosen again: it names no profile as "the one before".
    expect(TOOL_CHOICES_DROPPED_WITH_PROFILE).toBe("The tool choices made before the profile was changed are dropped. Choose again on the profile chosen now.");
    // True of an answer for another profile and of one that names no profile at all.
    expect(TOOLS_OF_ANOTHER_PROFILE).toBe("The gateway's answer is not for the profile asked for. Its tools are not shown. Read the tools again.");
    expect(TOOLS_OF_ANOTHER_PROFILE).not.toMatch(/another profile/);
  });

  it("judges only in a section read for the profile the form holds", () => {
    const of = fresh();
    expect(toolsSectionOfProfile(of, "worker")).toBe(true);
    // The form holds another profile now, or none: the section is not of it.
    expect(toolsSectionOfProfile(of, "analyst")).toBe(false);
    expect(toolsSectionOfProfile(of, "")).toBe(false);
    expect(toolsSectionOfProfile(of, undefined)).toBe(false);
    // An agent's section is of no profile for a new agent, and neither is one the model did not make.
    expect(toolsSectionOfProfile(section(units), "worker")).toBe(false);
    expect(toolsSectionOfProfile({ ...of }, "worker")).toBe(false);
  });
});

describe("what a New agent form says after a create that carried tool choices, by what the new agent's record holds", () => {
  const said = (families: Record<string, string>, after: unknown) =>
    toolChoicesCreatedWords({ families }, after === null ? null : parseToolOverrides(after));
  const NOT_STORED = "not stored, because it is what the profile already gives; the new agent follows its profile for it.";

  it("says the fixed sentence where the record holds every choice the create carried", () => {
    // True of a create with a first message (the create itself builds the agent) and of one without (the agent is
    // seated dormant until its first wake): it does not say that the build is still to come.
    expect(NEW_AGENT_TOOL_CHOICES_STORED).toBe("The tool choices made in this form are stored for the new agent. Its first build, at its first message or delivery, takes them.");
    expect(said({ shell: "enable" }, { families: { shell: "enable" } })).toEqual([NEW_AGENT_TOOL_CHOICES_STORED]);
    expect(said({ memory: "disable", shell: "enable" }, { families: { shell: "enable", memory: "disable" } })).toEqual([NEW_AGENT_TOOL_CHOICES_STORED]);
    // It says of no tool that the agent has it, or that it is on or off.
    expect(NEW_AGENT_TOOL_CHOICES_STORED).not.toMatch(/\b(now on|now off|is on|is off|at once|immediately|has)\b/i);
  });

  it("says of a choice the record does not hold that it is not stored, by the family's plain name, and never the fixed sentence", () => {
    expect(said({ schedule: "disable" }, undefined)).toEqual([`Schedules: ${NOT_STORED}`]);
    expect(said({ schedule: "disable", builtins: "enable" }, { families: {} })).toEqual([`Built-in tools: ${NOT_STORED}`, `Schedules: ${NOT_STORED}`]);
    expect(said({ web_search: "enable" }, undefined)).toEqual([`Web search: ${NOT_STORED}`]);
    for (const line of said({ image_generation: "disable" }, undefined)) {
      expect(line).not.toContain("first build takes");
      expect(line).not.toMatch(/image_generation|Saved/);
    }
  });

  it("says of a create of which the record holds some choices and not others which is which", () => {
    expect(said({ schedule: "disable", shell: "enable" }, { families: { shell: "enable" } })).toEqual([
      "The choice for Shell is stored for the new agent. Its first build, at its first message or delivery, takes it.",
      `Schedules: ${NOT_STORED}`,
    ]);
    expect(said({ builtins: "enable", memory: "disable", shell: "enable" }, { families: { memory: "disable", shell: "enable" } })).toEqual([
      "The choices for Memory and Shell are stored for the new agent. Its first build, at its first message or delivery, takes them.",
      `Built-in tools: ${NOT_STORED}`,
    ]);
    expect(said({ schedule: "disable", shell: "enable" }, { families: { shell: "enable" } })).not.toContain(NEW_AGENT_TOOL_CHOICES_STORED);
  });

  it("affirms nothing where the record cannot be compared with what was sent, and says while it reads that it reads", () => {
    const UNKNOWN = "Open the new agent to see which tool choices its record holds.";
    expect(NEW_AGENT_TOOL_CHOICES_NOT_COMPARED).toBe(UNKNOWN);
    expect(NEW_AGENT_TOOL_CHOICES_READING).toBe("Reading what the new agent's record holds of the tool choices.");
    // The record was not read; its member cannot be read; it holds another choice than sent, or one the create did not carry.
    expect(said({ shell: "enable" }, null)).toEqual([UNKNOWN]);
    expect(said({ shell: "enable" }, "shell")).toEqual([UNKNOWN]);
    expect(said({ shell: "enable" }, { families: { shell: "disable" } })).toEqual([UNKNOWN]);
    expect(said({ shell: "enable" }, { families: { shell: "enable", memory: "disable" } })).toEqual([UNKNOWN]);
    // What was sent cannot be read as tool choices, or a record the model did not read.
    expect(toolChoicesCreatedWords("shell", parseToolOverrides(undefined))).toEqual([UNKNOWN]);
    expect(toolChoicesCreatedWords({ families: { shell: "enable" } }, { state: "readable", overrides: { families: { shell: "enable" }, rest: {} } })).toEqual([UNKNOWN]);
  });
});

describe("a change of the agent's profile in the form (a move)", () => {
  const units = [wireUnit({ id: "shell", preset: "off" }), wireUnit({ id: "memory", preset: "on", resolved: { state: "on" } })];

  it("judges only in a section that shows the agent on the profile the form names", () => {
    // The read's answer names the profile it was made on: the agent's own, or the one a move names.
    const own = section(units);
    expect(toolsSectionOnProfile(own, "worker")).toBe(true);
    expect(toolsSectionOnProfile(own, "reviewer")).toBe(false);
    expect(toolsSectionOnProfile(own, "")).toBe(false);
    expect(toolsSectionOnProfile(own, undefined)).toBe(false);
    const moved = toolsSection(read(units, { profile: "reviewer" }), parseToolOverrides(undefined), DIGEST);
    expect(toolsSectionOnProfile(moved, "reviewer")).toBe(true);
    expect(toolsSectionOnProfile(moved, "worker")).toBe(false);
    // Still a section of the record it was made on.
    expect(toolsSectionOfRecord(moved, DIGEST)).toBe(true);
    // A new agent's section is no agent's, and neither is one the model did not make.
    expect(toolsSectionOnProfile(toolsSection(read(units, {}, {}), noStoredToolOverrides()), "worker")).toBe(false);
    expect(toolsSectionOnProfile({ ...own }, "worker")).toBe(false);
  });

  it("knows whether the form's choices are another value than the record holds", () => {
    const stored = parseToolOverrides({ families: { shell: "enable" } });
    expect(toolChoicesDifferFromStored(stored, null)).toBe(false);
    expect(toolChoicesDifferFromStored(stored, { families: { shell: "enable" }, rest: {} })).toBe(false);
    expect(toolChoicesDifferFromStored(stored, { families: { shell: "disable" }, rest: {} })).toBe(true);
    expect(toolChoicesDifferFromStored(stored, { families: {}, rest: {} })).toBe(true);
    expect(toolChoicesDifferFromStored(parseToolOverrides(undefined), { families: {}, rest: {} })).toBe(false);
    expect(toolChoicesDifferFromStored(parseToolOverrides(undefined), { families: { memory: "disable" }, rest: {} })).toBe(true);
    // A record whose member cannot be read has no value to differ from: its section is read-only, and no choice is made in it.
    expect(toolChoicesDifferFromStored(parseToolOverrides("shell"), { families: { shell: "enable" }, rest: {} })).toBe(false);
    // A form whose other members hold themselves is not the record's value, and is not written as text to find that out.
    const rest: Record<string, unknown> = {};
    rest.again = rest;
    expect(toolChoicesDifferFromStored(stored, { families: { shell: "enable" }, rest })).toBe(true);
  });

  it("writes the form's tool choices as a plan of the whole save names them", () => {
    // The member as an update carries it: the whole value, the families in the order of their ids, no entry that follows the profile.
    expect(toolChoicesAsSent({ families: { shell: "enable", memory: "disable", schedule: "inherit" }, rest: {} })).toEqual({ families: { memory: "disable", shell: "enable" } });
    expect(JSON.stringify(toolChoicesAsSent({ families: { shell: "enable", memory: "disable" }, rest: {} }))).toBe('{"families":{"memory":"disable","shell":"enable"}}');
    expect(toolChoicesAsSent({ families: {}, rest: {} })).toEqual({ families: {} });
    // A form that holds itself has no value to send.
    const looped: Record<string, unknown> = {};
    looped.again = looped;
    expect(toolChoicesAsSent({ families: { shell: "enable" }, rest: looped })).toBeNull();
  });

  it("says after a move that named no tool choice that the stored choices are kept, by what the record holds", () => {
    const kept = (before: unknown, after: unknown) => toolChoicesKeptWords(parseToolOverrides(before), after === null ? null : parseToolOverrides(after));
    expect(kept({ families: { shell: "enable" } }, { families: { shell: "enable" } })).toEqual([
      "Saved. This agent's own tool choices are kept through the move: Shell (enable). Open the agent's tools to see what its next build includes on the new profile.",
    ]);
    expect(kept({ families: { shell: "enable", memory: "disable", image_generation: "disable" } }, { families: { memory: "disable", image_generation: "disable", shell: "enable" } })).toEqual([
      "Saved. This agent's own tool choices are kept through the move: Image generation (disable), Memory (disable) and Shell (enable). Open the agent's tools to see what its next build includes on the new profile.",
    ]);
    // It says of no tool that the agent has it, and no token of a family.
    expect(kept({ families: { image_generation: "disable" } }, { families: { image_generation: "disable" } })[0]).not.toMatch(/image_generation|\b(is on|is off|has it)\b/);
    // An agent that stored no choice: nothing to say.
    expect(kept(undefined, undefined)).toEqual([]);
    expect(kept({ families: {} }, undefined)).toEqual([]);
    // The record was not read, cannot be read, or holds another value than before the move: nothing is affirmed.
    const UNKNOWN = "Saved. Read the agent again to see which tool choices the record holds.";
    expect(kept({ families: { shell: "enable" } }, null)).toEqual([UNKNOWN]);
    expect(kept({ families: { shell: "enable" } }, "shell")).toEqual([UNKNOWN]);
    expect(kept({ families: { shell: "enable" } }, undefined)).toEqual([UNKNOWN]);
    expect(kept({ families: { shell: "enable" } }, { families: { shell: "disable" } })).toEqual([UNKNOWN]);
    expect(kept({ families: { shell: "enable" } }, { families: { shell: "enable", memory: "disable" } })).toEqual([UNKNOWN]);
    // A record the model did not read, before or after.
    const byHand = { state: "readable" as const, overrides: { families: { shell: "enable" }, rest: {} } };
    expect(toolChoicesKeptWords(byHand, parseToolOverrides({ families: { shell: "enable" } }))).toEqual([UNKNOWN]);
    expect(toolChoicesKeptWords(parseToolOverrides({ families: { shell: "enable" } }), byHand)).toEqual([UNKNOWN]);
    expect(kept("shell", { families: { shell: "enable" } })).toEqual([UNKNOWN]);
  });

  it("says of a save that carried no tool choice and is refused for the agent's stored ones that they are the reason", () => {
    const refusal = (kind: string, field: string | undefined, data: Record<string, unknown> = {}) => ({ kind, field, data });
    // The class tools denied, with no field: the change would carry the stored choices onto what it makes of the agent.
    expect(toolChoicesCarriedRefusalWords(refusal("change_denied", undefined, { change: "tools" }))).toBe("The agent has tool choices of its own, and the host's rules do not allow them for the agent as this change would leave it. Nothing was changed. With its tool choices reset to its profile's in the same save, the change can be made.");
    // A caller the console does not take tool choices from. That someone else can ask is said only where the page
    // the form read says that the host lists an admin; where it says that the host lists none the sentence says
    // that nobody can; and with no page read, or one that does not say, it stops at the caller.
    const carriedDenied = refusal("access_denied", undefined, { action: "agent.tool_grants.manage", resource: "scout" });
    const CARRIED_DENIED = "The agent has tool choices of its own, and this change would carry them: you would have to be allowed to change this agent's tools both as it is now and as this change would leave it, and you are not. Nothing was changed.";
    expect(toolChoicesCarriedRefusalWords(carriedDenied, { access: "yes" })).toBe(`${CARRIED_DENIED} Someone who may change this agent's tools can ask for this change, or first for a reset of its tool choices, and the host's rules then decide what they ask.`);
    expect(toolChoicesCarriedRefusalWords(carriedDenied, { access: "no" })).toBe(`${CARRIED_DENIED} ${NOBODY_CAN}`);
    expect(toolChoicesCarriedRefusalWords(carriedDenied, { access: "not_known" })).toBe(CARRIED_DENIED);
    expect(toolChoicesCarriedRefusalWords(carriedDenied)).toBe(CARRIED_DENIED);
    // A save that changed the agent's labels, with a move or without one. A reset in the same save takes the stored choices
    // out of the way, and no more: the host's rules still decide the change of the labels themselves. By the host,
    // they make it, hold it for a person, or refuse it: the sentence names all three and promises none, and does
    // not say that the change can then be made.
    const relabel = toolChoicesCarriedRefusalWords(refusal("change_denied", undefined, { change: "tools" }), { relabel: true });
    expect(relabel).toBe("The agent has tool choices of its own, and the host's rules do not allow them for the agent as this change would leave it. Nothing was changed. With its tool choices reset to its profile's in the same save, they no longer stand in the way: the host's rules then decide the change of its labels, and may make it, send it for a person's approval, or refuse it.");
    expect(relabel).toMatch(/may make it, send it for a person's approval, or refuse it\.$/);
    expect(relabel).not.toContain("the change can be made");
    // The caller's refusal is said the same of either save.
    expect(toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" }), { relabel: true }))
      .toBe(toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" })));
    expect(toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" }), { relabel: true, access: "yes" }))
      .toBe(toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" }), { access: "yes" }));
    // Neither says that asking again changes nothing: asking again with the choices reset does.
    for (const said of [
      toolChoicesCarriedRefusalWords(refusal("change_denied", undefined, { change: "tools" })),
      relabel,
      toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" })),
      toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" }), { access: "yes" }),
      toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" }), { access: "no" }),
    ]) {
      expect(said).not.toMatch(/asking again changes nothing/);
      expect(said).toContain("Nothing was changed.");
      expect(said).not.toMatch(/change_denied|access_denied|tool_grants|_/);
    }
    // Another class, another action, a refusal at a field, another kind: not of the stored tool choices.
    expect(toolChoicesCarriedRefusalWords(refusal("change_denied", undefined, { change: "profile" }))).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refusal("change_denied", undefined, { change: "authority" }), { relabel: true })).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refusal("change_denied", "set.profile", { change: "tools" }))).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refusal("access_denied", undefined, { action: "agent.identity.manage" }))).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refusal("access_denied", "name", { action: "agent.tool_grants.manage" }))).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refusal("unsupported", "set.profile", { feature: "move_into_prepared_profile" }))).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refusal("stale_spec", "expected_spec_digest"))).toBeNull();
  });

  it("says in the section that its rows are the agent on the form's profile", () => {
    expect(TOOLS_ON_THE_FORMS_PROFILE)
      .toBe("These rows show what the agent's next build would include on the profile chosen in this form, once the form is saved. What the agent has now and what is stored for it are as they are.");
    // It does not say that nothing of the rows holds: what the agent has now and what is stored hold now.
    expect(TOOLS_ON_THE_FORMS_PROFILE).not.toMatch(/Nothing of it holds/);
  });
});

describe("a reset that goes with a move, in a section the host's rules close on the profile moved to", () => {
  // The agent's record is of the profile "worker" and stores an enable of the shell. The form names "reviewer", and the
  // read of the agent on that profile says that the host's rules allow no tool choices for it there.
  const units = [wireUnit({ id: "shell", preset: "off", override: "enable" }), wireUnit({ id: "memory", preset: "on", resolved: { state: "on" } })];
  const DENIED = { profile: "reviewer", can_change: false, change_refusal: { kind: "change_denied", change: "tools" } };
  /** Such a section; each of its four inputs can be named, and one that is named is taken as it is given. */
  const closed = (given: { members?: Wire; record?: unknown; recordProfile?: string; units?: unknown[] } = {}) => {
    const of = given.units ?? units;
    return toolsSection(
      read(of, given.members ?? DENIED),
      parseToolOverrides("record" in given ? given.record : recordOf(of)),
      DIGEST,
      "recordProfile" in given ? given.recordProfile : "worker",
    );
  };

  it("offers the reset, and nothing else, where the rules close the section for the profile moved to and the record holds choices", () => {
    const of = closed();
    // The section is read-only as before: its sentence, no choice on any row.
    expect(of.state).toMatchObject({ mode: "read_only", cause: "caller", refusal: "change_denied" });
    for (const entry of of.tools.units) expect(toolChoiceOptions(of, entry)).toEqual([]);
    expect(toolUnitControl(of, of.tools.units[0]).kind).toBe("read_only");
    expect(withToolChoice(of, toolDraftOf(of), of.tools.units[1], "disable")).toEqual(toolDraftOf(of));
    // The reset goes with the move: it is offered, and says what goes back, on the rows of the profile moved to.
    expect(toolsResetGoesWithMove(of)).toBe(true);
    expect(toolsResetOffered(of, toolDraftOf(of))).toBe(true);
    expect(toolsResetEffects(of, toolDraftOf(of))).toEqual(["Shell goes back to the profile. The profile leaves it off: the agent's next build does not include it."]);
    const reset = withoutToolChoices(of, toolDraftOf(of));
    expect(reset).toEqual({ families: {}, rest: {} });
    // Made, it is the form's and is offered no more.
    expect(toolsResetOffered(of, reset)).toBe(false);
    expect(toolsResetChosenWithMove(of, reset)).toBe(true);
    expect(toolsResetChosenWithMove(of, toolDraftOf(of))).toBe(false);
  });

  it("sends the reset from such a section as the whole member, and holds nothing back", () => {
    const of = closed();
    const reset = withoutToolChoices(of, toolDraftOf(of));
    expect(toolsSaveOf(of, reset)).toEqual({ kind: "member", value: { families: {} } });
    expect(updateToolOverridesMember(of, reset)).toEqual({ changed: true, value: { families: {} } });
    expect(toolChoicesNotOffered(of, reset)).toEqual([]);
    expect(toolChoicesHeldBack(of, reset)).toBe(false);
    // The row of the stored choice says that the reset is not saved yet, not that it cannot be saved.
    expect(toolChoiceUnsaved(of, reset, of.tools.units[0])).toBe(true);
    expect(toolChoiceUnsavedNote(of, "inherit", reset)).toBe("Not saved yet. Nothing changes until you save, and the state shown here is the agent's as it was read.");
  });

  it("sends nothing but the reset from such a section", () => {
    const of = closed();
    // A choice of the form's own is not sent, and is said as one that cannot be saved.
    const own: ToolOverrides = { families: { shell: "enable", memory: "disable" }, rest: {} };
    expect(toolsSaveOf(of, own)).toMatchObject({ kind: "blocked" });
    expect(updateToolOverridesMember(of, own)).toEqual({ changed: false });
    expect(toolChoicesHeldBack(of, own)).toBe(true);
    expect(toolChoiceUnsavedNote(of, "disable", own)).toBe(`The choice made in this form (disable) cannot be saved. ${(of.state as { why: string }).why}`);
    // One stored choice handed back and another kept is no reset.
    const two = [wireUnit({ id: "shell", preset: "off", override: "enable" }), wireUnit({ id: "memory", preset: "on", override: "disable", resolved: { state: "off" } })];
    const both = closed({ units: two });
    const part: ToolOverrides = { families: { memory: "disable" }, rest: {} };
    expect(toolsSaveOf(both, part)).toMatchObject({ kind: "blocked" });
    expect(toolChoiceUnsavedNote(both, "inherit", part)).toContain("cannot be saved");
    expect(toolsResetChosenWithMove(both, part)).toBe(false);
    // Without the form's choices the note of a section that is read-only is as it was.
    expect(toolChoiceUnsavedNote(of, "inherit")).toContain("cannot be saved");
  });

  it("offers no reset from a section that is read-only for any other reason", () => {
    const none = (of: ToolsSection) => {
      expect(toolsResetGoesWithMove(of)).toBe(false);
      expect(toolsResetOffered(of, toolDraftOf(of))).toBe(false);
      expect(withoutToolChoices(of, toolDraftOf(of))).toEqual(toolDraftOf(of));
      const forced: ToolOverrides = { families: {}, rest: {} };
      expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
      expect(toolsResetChosenWithMove(of, forced)).toBe(false);
      if (toolChoicesDifferFromStored(of.stored, forced)) expect(toolsSaveOf(of, forced)).toMatchObject({ kind: "blocked" });
    };
    // The agent on its own profile: the rules close it as it is, and a reset is a change of tools as it is.
    none(closed({ members: { ...DENIED, profile: "worker" } }));
    // The profile of the record is not known to the section: it is not handed one, or one that is no text.
    none(toolsSection(read(units, DENIED), parseToolOverrides(recordOf(units)), DIGEST));
    none(closed({ recordProfile: "" }));
    none(closed({ recordProfile: undefined }));
    none(toolsSection(read(units, DENIED), parseToolOverrides(recordOf(units)), DIGEST, 7 as unknown as string));
    // Another refusal than the rules': the caller's access, an agent of the host's configuration, a placed agent, a
    // refusal the console cannot read, no refusal at all.
    none(closed({ members: { ...DENIED, change_refusal: { kind: "access_denied" } } }));
    none(closed({ members: { ...DENIED, change_refusal: { kind: "owner_read_only" } } }));
    none(closed({ members: { ...DENIED, change_refusal: { kind: "unsupported", feature: "tool_overrides_of_a_placed_agent" } } }));
    none(closed({ members: { ...DENIED, change_refusal: { kind: 7 } } }));
    none(closed({ members: { profile: "reviewer", can_change: false } }));
    // "You may" beside the refusal is no such section.
    none(closed({ members: { ...DENIED, can_change: true } }));
    // The record holds no choice: there is nothing to reset. Nothing else closes this one.
    const plain = closed({ units: [wireUnit({ id: "shell", preset: "off" })] });
    expect(plain.state).toMatchObject({ mode: "read_only", cause: "caller", refusal: "change_denied" });
    expect(plain.stored.state).toBe("absent");
    none(plain);
    // The console cannot rely on what it read: the read lists a unit twice; the record cannot be read; the read and
    // the record are not of one revision; they do not agree on what is stored.
    none(closed({ record: recordOf(units), units: [...units, wireUnit({ id: "shell", preset: "off", override: "enable" })] }));
    none(closed({ record: "shell" }));
    none(toolsSection(read(units, DENIED), parseToolOverrides(recordOf(units)), LATER_DIGEST, "worker"));
    none(toolsSection(read(units, DENIED), parseToolOverrides(recordOf(units)), undefined, "worker"));
    none(closed({ record: { families: { shell: "disable" } } }));
    // A new agent has no record, and a value the model did not make is no section.
    none(toolsSection(read([wireUnit()], DENIED, {}), noStoredToolOverrides(), undefined, "worker"));
    none({ ...closed() });
  });

  it("says before the reset what it is for, and after it that it goes with the move", () => {
    expect(TOOLS_RESET_WITH_MOVE)
      .toBe("This agent has tool choices of its own. The host's rules do not allow tool choices for it on the profile chosen in this form, so a move that keeps them is refused. Reset them to send the reset in the same save as the move.");
    expect(TOOLS_RESET_WITH_MOVE_CHOSEN)
      .toBe("The reset is in this form and is sent in the same save as the move. The host's rules decide it for the agent as it is now: the Profile field says what they give the move and the reset together.");
    for (const said of [TOOLS_RESET_WITH_MOVE, TOOLS_RESET_WITH_MOVE_CHOSEN]) {
      // No promise that the reset is allowed, and nothing of now.
      expect(said).not.toMatch(/can be made|will be|is allowed|admin|operator|owner/i);
    }
  });

  it("says of a refused reset that a reset is a change of the agent's tool choices too", () => {
    const denied = { kind: "change_denied", field: undefined, data: { change: "tools" } };
    expect(toolsRefusalWords(denied, { onlyTools: false, reset: true }))
      .toBe("The host's rules do not allow a change of this agent's tool choices as it is now, and a reset is one. Nothing was changed, and asking again changes nothing.");
    expect(toolsRefusalWords(denied, { onlyTools: true, reset: true })).toContain("and a reset is one");
    // A save that named choices beside another change, and one that carried nothing but choices.
    expect(toolsRefusalWords(denied, { onlyTools: false })).toBe("The host's rules do not allow these tool choices with this change. Nothing was changed.");
    expect(toolsRefusalWords(denied, { onlyTools: true })).toBe("The host's rules do not allow these tool choices. Nothing was changed.");
    // Another class, or a field: not the reset's.
    expect(toolsRefusalWords({ kind: "change_denied", field: undefined, data: { change: "profile" } }, { onlyTools: false, reset: true })).toBeNull();
    expect(toolsRefusalWords({ kind: "change_denied", field: "set.profile", data: { change: "tools" } }, { onlyTools: false, reset: true })).toBeNull();
  });
});

describe("a refused save of tool choices, in the console's words", () => {
  const refusal = (kind: string, field: string | undefined, data: Record<string, unknown> = {}) => ({ kind, field, data });
  const BOTH = { onlyTools: false };
  const CREATE = { onlyTools: false, create: true };

  it("says of a refused create that the agent was not created, where an update says that nothing was changed", () => {
    const at = "agents[0].tool_overrides.families.shell";
    expect(toolsRefusalWords(refusal("unsupported", "agents[0].tool_overrides.families.comms", { feature: "tool_family_always_on" }), CREATE))
      .toBe("Messaging cannot be switched for one agent: every agent has it. The agent was not created.");
    expect(toolsRefusalWords(refusal("unsupported", "agents[0].tool_overrides.families.mob", { feature: "tool_family_grants_authority" }), CREATE))
      .toBe("This gives an agent authority beyond a tool, and it cannot be enabled for one agent. The agent was not created.");
    expect(toolsRefusalWords(refusal("unsupported", at, { feature: "tool_family_not_offered_by_host" }), CREATE))
      .toBe("This team does not offer that tool, so it cannot be enabled. The agent was not created.");
    expect(toolsRefusalWords(refusal("unsupported", at, { feature: "tool_family_grant_required" }), CREATE))
      .toBe("This tool needs a grant that has not been given, and a choice made here gives none. The agent was not created.");
    expect(toolsRefusalWords(refusal("invalid_request", at, { problem: "malformed" }), CREATE))
      .toBe("The team does not know this tool, or this choice for it. The agent was not created; read the profile's tools again.");
    expect(toolsRefusalWords(refusal("invalid_request", "agents[0].tool_overrides", { problem: "malformed" }), CREATE))
      .toBe("The team could not read the tool choices as they were sent. The agent was not created; read the profile's tools again and make the choice once more.");
    const deniedCreate = toolsRefusalWords(refusal("change_denied", undefined, { change: "tools" }), CREATE);
    expect(deniedCreate).toBe("The host's rules do not allow these tool choices for the new agent. The agent was not created.");
    // What the function returns says what was refused and no more: not that the rules allow no tool choices to any
    // agent, and not that asking again changes nothing (other choices, or another profile, may be allowed).
    expect(deniedCreate).not.toBeNull();
    expect(deniedCreate).not.toMatch(/for its agents|asking again/);
    // The console's own refusal of the caller: that someone else can is said only where the page the form read says
    // that the host lists an admin.
    const deniedCaller = refusal("access_denied", undefined, { action: "agent.tool_grants.manage" });
    expect(toolsRefusalWords(deniedCaller, { ...CREATE, access: "yes" }))
      .toBe("You may not choose this new agent's tools. The agent was not created. Only someone the host's access settings allow to choose them can.");
    expect(toolsRefusalWords(deniedCaller, { ...CREATE, access: "no" })).toBe(`You may not choose this new agent's tools. The agent was not created. ${NOBODY_CAN}`);
    expect(toolsRefusalWords(deniedCaller, { ...CREATE, access: "not_known" })).toBe("You may not choose this new agent's tools. The agent was not created.");
    // No page read (the Tools section was not open): nothing is promised of anybody.
    expect(toolsRefusalWords(deniedCaller, CREATE)).toBe("You may not choose this new agent's tools. The agent was not created.");
    // A create has no sentence for what only an update is refused: a path of an update's `set`, a save that changes nothing,
    // an agent placed elsewhere (no agent is placed from this form).
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.families.shell", { feature: "tool_family_grant_required" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("invalid_request", "set", { problem: "empty" }), { onlyTools: true, create: true })).toBeNull();
    expect(toolsRefusalWords(refusal("unsupported", "agents[0].tool_overrides", { feature: "tool_overrides_of_a_placed_agent" }), CREATE)).toBeNull();
    // A refusal of another field of the create, and one of the create's own class, is not of the tool choices.
    expect(toolsRefusalWords(refusal("name_taken", "agents[0].name", { by: "identity" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("change_denied", "agents[0].profile", { change: "create" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("access_denied", undefined, { action: "agent.identity.create" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("change_denied", undefined, { change: "create" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("change_denied", "agents[0].profile", { change: "tools" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("invalid_request", "agents[0].name", { problem: "malformed" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("invalid_request", undefined, { problem: "malformed" }), CREATE)).toBeNull();
    // A feature of one family's switch at the tool choices as a whole or at another field, and a feature that is no feature.
    expect(toolsRefusalWords(refusal("unsupported", "agents[0].tool_overrides", { feature: "tool_family_always_on" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("unsupported", "agents[0].profile", { feature: "tool_family_always_on" }), CREATE)).toBeNull();
    expect(toolsRefusalWords(refusal("unsupported", at, { feature: "constructor" }), CREATE)).toBeNull();
  });

  it("says each refusal of one family in a sentence of its own, with that nothing was changed", () => {
    const at = "set.tool_overrides.families.shell";
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.families.comms", { feature: "tool_family_always_on" }), BOTH))
      .toBe("Messaging cannot be switched for one agent: every agent has it. Nothing was changed.");
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.families.mob", { feature: "tool_family_grants_authority" }), BOTH))
      .toBe("This gives an agent authority beyond a tool, and it cannot be enabled for one agent. Nothing was changed.");
    expect(toolsRefusalWords(refusal("unsupported", at, { feature: "tool_family_not_offered_by_host" }), BOTH))
      .toBe("This team does not offer that tool, so it cannot be enabled. Nothing was changed.");
    expect(toolsRefusalWords(refusal("unsupported", at, { feature: "tool_family_grant_required" }), BOTH))
      .toBe("This tool needs a grant that has not been given, and a choice made here gives none. Nothing was changed.");
    expect(toolsRefusalWords(refusal("invalid_request", at, { problem: "malformed" }), BOTH))
      .toBe("The team does not know this tool, or this choice for it. Nothing was changed; read the agent again.");
    // The same on a create.
    expect(toolsRefusalWords(refusal("unsupported", "agents[0].tool_overrides.families.comms", { feature: "tool_family_always_on" }), BOTH))
      .toBe("Messaging cannot be switched for one agent: every agent has it. Nothing was changed.");
  });

  it("says a refusal of the tool choices as a whole, and of the change's class", () => {
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides", { feature: "tool_overrides_of_a_placed_agent" }), BOTH))
      .toBe("This agent is placed by its host's configuration (on another host or an outside runtime). Tool choices are not kept for such an agent. Nothing was changed.");
    expect(toolsRefusalWords(refusal("invalid_request", "set.tool_overrides", { problem: "malformed" }), BOTH))
      .toBe("The team could not read the tool choices as they were sent. Nothing was changed; read the agent again and make the choice once more.");
    // A denied class names the class and no field: the form's own notice. The sentence says what was refused, these
    // choices with this change (or these choices, where the save carried nothing else), and no more: under rules that
    // select an agent by what it is, the same choices may be allowed for the agent after another change, so it says
    // neither that the rules allow no tool choices to any agent nor that asking again changes nothing.
    const deniedTools = refusal("change_denied", undefined, { change: "tools" });
    expect(toolsRefusalWords(deniedTools, BOTH)).toBe("The host's rules do not allow these tool choices with this change. Nothing was changed.");
    expect(toolsRefusalWords(deniedTools, { onlyTools: true })).toBe("The host's rules do not allow these tool choices. Nothing was changed.");
    for (const sent of [BOTH, { onlyTools: true }]) {
      expect(toolsRefusalWords(deniedTools, sent)).not.toMatch(/for its agents|asking again/);
    }
    // The console's own refusal of a caller it does not let change tool choices.
    // That someone else can is said only where the page the form read says that the host lists an admin.
    const deniedCaller = refusal("access_denied", undefined, { action: "agent.tool_grants.manage", resource: "scout" });
    expect(toolsRefusalWords(deniedCaller, { ...BOTH, access: "yes" }))
      .toBe("You may not change this agent's tools. Nothing was changed. Only someone the host's access settings allow to change them can.");
    expect(toolsRefusalWords(deniedCaller, { ...BOTH, access: "no" })).toBe(`You may not change this agent's tools. Nothing was changed. ${NOBODY_CAN}`);
    expect(toolsRefusalWords(deniedCaller, { ...BOTH, access: "not_known" })).toBe("You may not change this agent's tools. Nothing was changed.");
    // No page read (the Tools section was not open): nothing is promised of anybody.
    expect(toolsRefusalWords(deniedCaller, BOTH)).toBe("You may not change this agent's tools. Nothing was changed.");
  });

  it("says of a save that carried only tool choices and changed nothing that the choices are what the profile already gives", () => {
    const empty = refusal("invalid_request", "set", { problem: "empty" });
    expect(toolsRefusalWords(empty, { onlyTools: true }))
      .toBe("Nothing was changed: the tool choices you made are what the profile already gives, so the agent keeps the choices it has.");
    // Beside another change the refusal is not about the tool choices alone, and has no sentence here.
    expect(toolsRefusalWords(empty, BOTH)).toBeNull();
    // The parser's refusal names no field: it is said of the tool choices only where nothing else was sent.
    const parser = refusal("invalid_request", undefined, { problem: "malformed" });
    expect(toolsRefusalWords(parser, { onlyTools: true }))
      .toBe("The team could not read the tool choices as they were sent. Nothing was changed; read the agent again and make the choice once more.");
    expect(toolsRefusalWords(parser, BOTH)).toBeNull();
  });

  it("has no sentence for a refusal that is not of the tool choices, or that it does not know", () => {
    expect(toolsRefusalWords(refusal("change_denied", "set.profile", { change: "profile" }), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("change_denied", undefined, { change: "profile" }), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("access_denied", undefined, { action: "agent.identity.manage" }), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("stale_spec", "expected_spec_digest"), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides", { feature: "tool_overrides_in_the_identity_store" }), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.families.shell", { feature: "constructor" }), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides", { feature: "constructor" }), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("unsupported", "set.profile", { feature: "tool_family_always_on" }), BOTH)).toBeNull();
    expect(toolsRefusalWords(refusal("owner_read_only", "name"), BOTH)).toBeNull();
    // A feature of one family's switch at the tool choices as a whole is no refusal this console knows.
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides", { feature: "tool_family_always_on" }), BOTH)).toBeNull();
    // A reason of the gateway's closed set at a field that is not the tool choices is another field's.
    expect(toolsRefusalWords(refusal("unsupported", "set.profile", { feature: "tool_overrides_by_an_agent" }), BOTH)).toBeNull();
  });

  it("says a reason of the gateway's closed set in its one sentence, at the tool choices as a whole and at one family", () => {
    const BY_AGENT = "An agent's tool choices are made by people and by the host's operator, not by an agent. Nothing was changed.";
    const PLACED = "This agent is placed by its host's configuration (on another host or an outside runtime). Tool choices are not kept for such an agent. Nothing was changed.";
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides", { feature: "tool_overrides_by_an_agent" }), BOTH)).toBe(BY_AGENT);
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides", { feature: "tool_overrides_of_a_placed_agent" }), BOTH)).toBe(PLACED);
    // Named at one family, a reason of the set that is no feature of a family's switch is said the same.
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.families.shell", { feature: "tool_overrides_of_a_placed_agent" }), BOTH)).toBe(PLACED);
    // A family's own feature keeps its own sentence there.
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.families.comms", { feature: "tool_family_always_on" }), BOTH))
      .toBe("Messaging cannot be switched for one agent: every agent has it. Nothing was changed.");
  });

  it("never says in a sentence a person reads the token of the refusal", () => {
    const said = [
      toolsRefusalWords(refusal("unsupported", "set.tool_overrides.families.shell", { feature: "tool_family_grant_required" }), BOTH),
      toolsRefusalWords(refusal("unsupported", "set.tool_overrides", { feature: "tool_overrides_of_a_placed_agent" }), BOTH),
      toolsRefusalWords(refusal("change_denied", undefined, { change: "tools" }), BOTH),
      toolsRefusalWords(refusal("invalid_request", "set", { problem: "empty" }), { onlyTools: true }),
    ];
    for (const sentence of said) expect(sentence).not.toMatch(/unsupported|invalid_request|change_denied|tool_overrides|tool_family|_/);
  });
});

describe("where a refusal belongs", () => {
  it("finds the tool choices and the family a refusal's field names", () => {
    expect(toolsRefusalTarget("update", "set.tool_overrides")).toEqual({});
    expect(toolsRefusalTarget("update", "set.tool_overrides.families")).toEqual({});
    expect(toolsRefusalTarget("update", "set.tool_overrides.families.shell")).toEqual({ unit: { kind: "family", id: "shell" } });
    expect(toolsRefusalTarget("update", "set.tool_overrides.families.image_generation")).toEqual({ unit: { kind: "family", id: "image_generation" } });
    expect(toolsRefusalTarget("create", "agents[0].tool_overrides")).toEqual({});
    expect(toolsRefusalTarget("create", "agents[0].tool_overrides.families.memory")).toEqual({ unit: { kind: "family", id: "memory" } });
    // A member of the value the console has no rows for belongs to the section.
    expect(toolsRefusalTarget("update", "set.tool_overrides.bundles.research")).toEqual({});
    // A family's id is everything after `families.`: an id may hold a dot.
    expect(toolsRefusalTarget("update", "set.tool_overrides.families.issue.tracker")).toEqual({ unit: { kind: "family", id: "issue.tracker" } });
  });

  it("leaves every other path to its own field", () => {
    for (const path of [undefined, "", "set.profile", "set.tool_overrides_remove", "set.tool_overridesx.families.shell", "tool_overrides", "agents[1].tool_overrides", "agents[0].name"]) {
      expect(toolsRefusalTarget("update", path), String(path)).toBeNull();
    }
    expect(toolsRefusalTarget("create", "set.tool_overrides")).toBeNull();
    expect(toolsRefusalTarget("update", "agents[0].tool_overrides")).toBeNull();
  });
});

describe("a refusal after which a section read before it is read again", () => {
  it("is the gateway's refusal of the person, for the tools or for the change itself, by its kind", () => {
    expect(toolsReadOutdatedBy({ kind: "access_denied", data: { action: "agent.tool_grants.manage", resource: "scout" } } as { kind: string })).toBe(true);
    expect(toolsReadOutdatedBy({ kind: "access_denied", data: { action: "agent.identity.manage" } } as { kind: string })).toBe(true);
    expect(toolsReadOutdatedBy({ kind: "access_denied", data: { action: "agent.identity.create" } } as { kind: string })).toBe(true);
    expect(toolsReadOutdatedBy({ kind: "access_denied" })).toBe(true);
  });

  it("is no refusal by the host's rules or of the request, and none told by its words", () => {
    for (const kind of ["change_denied", "authority_field_needs_approval", "spec_changed", "invalid_request", "decision_closed", "unsupported", "Access_denied", "access denied", ""]) {
      expect(toolsReadOutdatedBy({ kind }), kind).toBe(false);
    }
    expect(toolsReadOutdatedBy({ kind: "change_denied", message: "access_denied" } as { kind: string })).toBe(false);
  });

  it("is also the refusal of a change of tools that is not put to a decision for this person, and no other refusal of that kind", () => {
    for (const field of ["set.tool_overrides", "set.profile", "set.labels", "set.labels_remove", "agents[0].tool_overrides"]) {
      expect(toolsReadOutdatedBy({ kind: "approval_unavailable", field }), field).toBe(true);
    }
    // The kind with no member named is the team's own: nobody can be asked, or the decision could not be recorded.
    expect(toolsReadOutdatedBy({ kind: "approval_unavailable" })).toBe(false);
    expect(toolsReadOutdatedBy({ kind: "approval_unavailable", field: "request" })).toBe(false);
  });
});

describe("a change of tools that is not put to a decision for the person who asked it", () => {
  const PLAIN_READ = "This agent's tool choices cannot be changed here. They are shown as they are.";
  const PLAIN_READ_NEW = "Tool choices cannot be made for a new agent here. The profile's tools are shown as they are.";
  const NOT_HELD_SAVE = "This host requires a person's approval for this change, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. An administrator of this host can ask for it, and that request is sent for approval.";
  const NOT_HELD_CARRIED = "This agent has tool choices of its own, and this change would carry them. This host requires a person's approval for it, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. An administrator of this host can ask for it, and that request is sent for approval.";
  const NOT_HELD_CREATE = "This host requires a person's approval for this new agent, and a new agent's tool choices that you make cannot be sent for approval. The agent was not created. An administrator of this host can ask to create it with them, and that request is sent for approval.";
  const refused = (field?: string) => ({ kind: "approval_unavailable", ...(field ? { field } : {}), data: {} });

  it("is told by the refusal's kind together with the member it names, never by its words", () => {
    for (const field of ["set.tool_overrides", "set.profile", "set.labels", "set.labels_remove", "agents[0].tool_overrides", "agents[3].tool_overrides"]) {
      expect(toolsChangeNotHeld(refused(field)), field).toBe(true);
    }
    // The kind that names no member, or another, is not this.
    for (const field of [undefined, "request", "set", "set.display_name", "agents[0].labels", "agents[0]", "set.tool_overrides.families.shell", "name"]) {
      expect(toolsChangeNotHeld(refused(field)), String(field)).toBe(false);
    }
    // Another kind at the same member is not this, whatever its detail says.
    expect(toolsChangeNotHeld({ kind: "change_denied", field: "set.tool_overrides" })).toBe(false);
    expect(toolsChangeNotHeld({ kind: "access_denied", field: "set.profile", detail: "approval_unavailable" } as { kind: string; field?: string })).toBe(false);
  });

  it("says the plain sentence in the read-only section where the read gives the kind alone, of an agent and of a profile, and claims nothing of whose request would be sent for approval", () => {
    // The read's refusal carries the kind and no member. A gateway gives it where it does not hold this person's
    // change, and equally where nobody's request can be sent for approval, an administrator's neither. The section
    // cannot tell the two apart, so it says only that the tools cannot be changed here.
    const of = section([wireUnit()], { members: { can_change: false, change_refusal: { kind: "approval_unavailable" } } }).state;
    expect(of).toEqual({ mode: "read_only", cause: "caller", why: PLAIN_READ, refusal: "approval_unavailable" });
    const profile = section([wireUnit()], { asked: {}, members: { can_change: false, change_refusal: { kind: "approval_unavailable" } } }).state;
    expect(profile).toEqual({ mode: "read_only", cause: "caller", why: PLAIN_READ_NEW, refusal: "approval_unavailable" });
    for (const sentence of [of, profile].map((state) => (state.mode === "read_only" ? state.why : ""))) {
      expect(sentence).not.toMatch(/approval|administrator|ask|request/i);
    }
    // No sentence of the refused save names a code, and none says that nobody can be asked.
    for (const sentence of [NOT_HELD_SAVE, NOT_HELD_CARRIED, NOT_HELD_CREATE]) {
      expect(sentence).not.toMatch(/approval_unavailable|tool_grants|nobody|no one/i);
    }
  });

  it("never says that an administrator can make the change: they can ask for it, and that request is sent for approval", () => {
    // What the code says, not what a row holds: each of the three sentences as the model gives it. They are the
    // sentences of a refusal that names its member; the read-only section, whose read names none, has none of them.
    const said = [
      toolsRefusalWords(refused("set.tool_overrides"), { onlyTools: true }),
      toolChoicesCarriedRefusalWords(refused("set.profile")),
      toolsRefusalWords(refused("agents[0].tool_overrides"), { onlyTools: false, create: true }),
    ];
    for (const sentence of said) {
      // Under the rule the sentence itself states a person decides the change: nobody can make it at once.
      expect(sentence).not.toMatch(/can (make|create)/);
      expect(sentence).toMatch(/An administrator of this host can ask (for it|for them|to create it with them), and that request is sent for approval\.$/);
      // One phrase for who can ask, the short one, and no second.
      expect(sentence).not.toMatch(/Someone the host's access settings allow as an administrator/);
    }
    expect(said).toHaveLength(3);
  });

  it("is said of a save that names tool choices, of a create, and of a change that would carry stored choices, each in its own sentence", () => {
    expect(toolsRefusalWords(refused("set.tool_overrides"), { onlyTools: true })).toBe(NOT_HELD_SAVE);
    expect(toolsRefusalWords(refused("set.tool_overrides"), { onlyTools: false })).toBe(NOT_HELD_SAVE);
    expect(toolsRefusalWords(refused("set.tool_overrides"), { onlyTools: false, reset: true })).toBe(NOT_HELD_SAVE);
    expect(toolsRefusalWords(refused("agents[0].tool_overrides"), { onlyTools: false, create: true })).toBe(NOT_HELD_CREATE);
    for (const field of ["set.profile", "set.labels", "set.labels_remove"]) {
      expect(toolChoicesCarriedRefusalWords(refused(field)), field).toBe(NOT_HELD_CARRIED);
      expect(toolChoicesCarriedRefusalWords(refused(field), { relabel: true }), field).toBe(NOT_HELD_CARRIED);
      // It is no refusal of tool choices the save named.
      expect(toolsRefusalWords(refused(field), { onlyTools: false }), field).toBeNull();
    }
    // Who can ask is named as the gateway's contract has it whatever else the page says, but for one case: where the
    // page says that the host lists no admin there is no administrator to name, and each sentence says that nobody can.
    for (const access of ["yes", "not_known"] as const) {
      expect(toolsRefusalWords(refused("set.tool_overrides"), { onlyTools: true, access }), access).toBe(NOT_HELD_SAVE);
      expect(toolsRefusalWords(refused("agents[0].tool_overrides"), { onlyTools: false, create: true, access }), access).toBe(NOT_HELD_CREATE);
      expect(toolChoicesCarriedRefusalWords(refused("set.profile"), { access }), access).toBe(NOT_HELD_CARRIED);
    }
    const withoutAsk = (sentence: string) => sentence.replace(/ An administrator of this host can ask [^.]*\.$/, "");
    expect(toolsRefusalWords(refused("set.tool_overrides"), { onlyTools: true, access: "no" })).toBe(`${withoutAsk(NOT_HELD_SAVE)} ${NOBODY_CAN}`);
    expect(toolsRefusalWords(refused("agents[0].tool_overrides"), { onlyTools: false, create: true, access: "no" })).toBe(`${withoutAsk(NOT_HELD_CREATE)} ${NOBODY_CAN}`);
    expect(toolChoicesCarriedRefusalWords(refused("set.labels"), { access: "no" })).toBe(`${withoutAsk(NOT_HELD_CARRIED)} ${NOBODY_CAN}`);
    for (const sentence of [NOT_HELD_SAVE, NOT_HELD_CARRIED, NOT_HELD_CREATE]) {
      expect(withoutAsk(sentence)).not.toBe(sentence);
      expect(withoutAsk(sentence)).toMatch(/(Nothing was changed|The agent was not created)\.$/);
    }
    // The kind that names no member keeps the team's own sentence: none of these.
    expect(toolsRefusalWords(refused(), { onlyTools: true })).toBeNull();
    expect(toolsRefusalWords(refused(), { onlyTools: false, create: true })).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refused())).toBeNull();
    expect(toolChoicesCarriedRefusalWords(refused("set.tool_overrides"))).toBeNull();
  });
});
