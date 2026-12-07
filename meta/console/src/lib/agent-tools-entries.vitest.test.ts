// The tools of an agent one by one, as the console reads and writes them
// (lib/agent-tools.ts): the per-tool entries of the read of an agent's
// tools, the two things a person can do with a tool (add it, and hand back
// one that was added), the whole value a save sends, and the words. The
// answers below are written in the shapes of the contract the gateway's
// read and write are built to: `entries` on every unit, the page members
// `access_configured` and `removal`, the member
// `{"families": {...}, "tools": [...]}`, and a refusal at
// `set.tool_overrides.tools[i]`. They are fixtures, and no row here is
// evidence of what a gateway answers.
//
// The rows hold the screen to these rules:
//
// - A tool can be added and a tool that was added can be handed back.
//   Nothing is removed: no row, of a family or of a tool, has a control
//   that takes away what a profile gives.
// - Whether a tool may be added or handed back is the gateway's answer,
//   tool by tool, and the reason where it may not is said in one sentence
//   per reason token (lib/network.ts).
// - Where the page says that the host lists no admin, it says that nobody
//   can add a tool, and the sentence of a caller who is refused does not
//   promise that someone else can.

import { describe, expect, it } from "vitest";

import {
  TOOLS_NOBODY_CAN_ADD,
  TOOLS_NOTHING_REMOVED,
  TOOL_CHOICES_SAVED,
  TOOL_CHOICES_SAVED_NOT_COMPARED,
  TOOL_ENTRIES_UNREADABLE,
  TOOL_REASON_UNKNOWN,
  NEW_AGENT_TOOL_CHOICES_NOT_COMPARED,
  createToolOverridesMember,
  hasToolOverrides,
  noStoredToolOverrides,
  parseAgentTools,
  parseToolOverrides,
  toolAddedIn,
  toolChoiceOptions,
  toolChoicesCarriedRefusalWords,
  toolChoicesCreatedWords,
  toolChoicesDifferFromStored,
  toolChoicesHeldBack,
  toolChoicesKeptWords,
  toolChoicesSavedWords,
  toolDraftOf,
  toolEntriesSummary,
  toolEntryReasonWords,
  toolEntryShown,
  toolsAccessRefused,
  toolsAddedNotListed,
  toolsAddedNotListedWords,
  toolsCreateOf,
  toolsNotOffered,
  toolsPageStatements,
  toolsRefusalTarget,
  toolsRefusalWords,
  toolsResetEffects,
  toolsResetOffered,
  toolsSaveOf,
  toolsSection,
  toolsSentNotHeld,
  toolTitlesOf,
  toolUnitShown,
  updateToolOverridesMember,
  withToolAdded,
  withToolChoice,
  withToolHandedBack,
  withoutToolChoices,
  type AgentTools,
  type ToolEntry,
  type ToolOverrides,
  type ToolsSection,
} from "./agent-tools";
import { TOOL_REASON_TOKENS, toolReasonSentence, toolReasonTokenOf } from "./network";

type Wire = Record<string, unknown>;

const AGENT = { name: "scout" };
const DIGEST = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

/** One tool of a unit, as the contract writes it: not given by the
 * profile, not added, and one this caller may add. A hand-back reads
 * allowed, as the gateway answers it for every entry of a caller it does
 * not refuse, also one the record holds nothing for: it speaks of the
 * caller's right, not of what is stored. Its title is its name and it has
 * no description, as the gateway writes a tool for now; a row that needs a
 * title or a description of the tool's own gives one. */
function wireEntry(members: Wire = {}): Wire {
  const name = typeof members.name === "string" ? members.name : "web_search";
  return {
    name,
    title: name,
    profile: "off",
    add: { allowed: true },
    hand_back: { allowed: true },
    ...members,
  };
}

/** A tool that is added for the agent, and that this caller may hand back. */
const addedEntry = (members: Wire = {}) => wireEntry({ stored: "add", add: { allowed: false }, hand_back: { allowed: true }, ...members });

/** One unit of the read, with its tools one by one. */
function wireUnit(entries: unknown, members: Wire = {}): Wire {
  return {
    kind: "family",
    id: "builtins",
    preset: "on",
    override: "inherit",
    resolved: { state: "on" },
    active: { state: "on", source: "live" },
    usable: { state: "yes" },
    switchable: { enable: false, disable: false, reason: "tool_choices_not_taken_by_this_build" },
    entries,
    ...members,
  };
}

/** The read's answer, as the contract writes the page. */
function read(units: unknown[], members: Wire = {}, asked: { name?: string } = AGENT): AgentTools {
  const tools = parseAgentTools({
    profile: "worker",
    can_change: true,
    access_configured: true,
    removal: "not_supported",
    ...(asked.name ? { spec_digest: DIGEST } : {}),
    units,
    ...members,
  }, asked);
  if (!tools) throw new Error("the read is an answer");
  return tools;
}

/** The record's member that agrees with what the units say is stored. */
function recordOf(units: unknown[]): unknown {
  const tools = (units as Wire[]).flatMap((unit) => (Array.isArray(unit.entries) ? unit.entries as Wire[] : []))
    .filter((entry) => entry.stored === "add").map((entry) => entry.name as string);
  return tools.length ? { tools } : undefined;
}

/** The section of an agent over `units`, with a record that agrees with them unless one is given. */
function section(units: unknown[], options: { members?: Wire; record?: unknown } = {}): ToolsSection {
  const record = "record" in options ? options.record : recordOf(units);
  return toolsSection(read(units, options.members), parseToolOverrides(record), DIGEST, "worker");
}

/** The section of a read for a profile alone: a new agent's. */
function newSection(units: unknown[], members: Wire = {}): ToolsSection {
  return toolsSection(read(units, members, {}), noStoredToolOverrides());
}

const entryOf = (of: ToolsSection, name: string): ToolEntry => {
  for (const unit of of.tools.units) {
    const found = unit.entries.find((entry) => entry.name === name);
    if (found) return found;
  }
  throw new Error(`the read lists ${name}`);
};

const refusal = (kind: string, field?: string, data: Wire = {}) => ({ kind, ...(field ? { field } : {}), data });

describe("the read of an agent's tools, one by one", () => {
  it("reads each tool of a unit as the gateway writes it", () => {
    const tools = read([wireUnit([
      wireEntry(),
      addedEntry({ name: "read_file" }),
      wireEntry({ name: "list_dir", profile: "on", add: { allowed: false, reason: "tool_given_by_profile" } }),
      // A title and a description of the tool's own are read as they are written.
      wireEntry({ name: "apply_patch", title: "Apply a patch", description: "Changes files." }),
    ])]);
    // The hand-back verdict is read as it is written: the gateway allows it for every tool of a caller it does not
    // refuse, also for one that is not added.
    expect(tools.units[0].entries).toEqual([
      { name: "web_search", title: "web_search", profile: "off", stored: "none", add: { allowed: true }, handBack: { allowed: true } },
      { name: "read_file", title: "read_file", profile: "off", stored: "add", add: { allowed: false }, handBack: { allowed: true } },
      { name: "list_dir", title: "list_dir", profile: "on", stored: "none", add: { allowed: false, reason: "tool_given_by_profile" }, handBack: { allowed: true } },
      { name: "apply_patch", title: "Apply a patch", description: "Changes files.", profile: "off", stored: "none", add: { allowed: true }, handBack: { allowed: true } },
    ]);
    // No description is no member: not an empty one.
    for (const entry of tools.units[0].entries.slice(0, 3)) expect("description" in entry, entry.name).toBe(false);
    expect(tools.units[0].entriesUnreadable).toBeUndefined();
  });

  it("reads the two page members, and a member the answer leaves out as not said", () => {
    const said = read([wireUnit([])]);
    expect(said.accessConfigured).toBe("yes");
    expect(said.removal).toBe("not_supported");
    expect(read([wireUnit([])], { access_configured: false }).accessConfigured).toBe("no");
    // Only the answer's own yes or no says either.
    for (const value of [undefined, null, "false", 0, "no"]) {
      expect(read([wireUnit([])], { access_configured: value }).accessConfigured, String(value)).toBe("not_known");
    }
    expect(read([wireUnit([])], { removal: undefined }).removal).toBeUndefined();
    expect(read([wireUnit([])], { removal: null }).removal).toBeUndefined();
  });

  it("allows only what the answer allows in so many words", () => {
    const tools = read([wireUnit([
      wireEntry({ name: "a", add: { allowed: "true" }, hand_back: { allowed: 1 } }),
      wireEntry({ name: "b", add: {}, hand_back: undefined }),
      // "You may" beside a reason why not is no permission.
      wireEntry({ name: "c", add: { allowed: true, reason: "tool_grant_required" }, hand_back: { allowed: true, reason: "access_denied" } }),
      wireEntry({ name: "d", add: null, hand_back: "yes" }),
    ])]);
    for (const entry of tools.units[0].entries) {
      expect(entry.add.allowed, entry.name).toBe(false);
      expect(entry.handBack.allowed, entry.name).toBe(false);
    }
    expect(tools.units[0].entries[2].add.reason).toBe("tool_grant_required");
  });

  it("allows nothing where the answer allows and holds a reason member the console cannot read", () => {
    // A reason that is there and is no text is still a reason: "you may" beside it is no permission.
    const unreadable = [{}, 7, [], "", false, ["tool_grant_required"], { token: "access_denied" }];
    const tools = read([wireUnit(unreadable.map((reason, index) => wireEntry({
      name: `tool_${index}`, add: { allowed: true, reason }, hand_back: { allowed: true, reason },
    })))]);
    for (const entry of tools.units[0].entries) {
      expect(entry.add, entry.name).toEqual({ allowed: false });
      expect(entry.handBack, entry.name).toEqual({ allowed: false });
    }
    // No reason member, and JSON's null, are no reason: the answer's own yes stands.
    const plain = read([wireUnit([
      wireEntry({ name: "bare", add: { allowed: true }, hand_back: { allowed: true } }),
      wireEntry({ name: "null", add: { allowed: true, reason: null }, hand_back: { allowed: true, reason: null } }),
    ])]);
    for (const entry of plain.units[0].entries) {
      expect(entry.add, entry.name).toEqual({ allowed: true });
      expect(entry.handBack, entry.name).toEqual({ allowed: true });
    }
    // And such an entry has no control in a section that may be changed.
    const of = section([wireUnit([wireEntry({ add: { allowed: true, reason: {} } })])]);
    expect(toolEntryShown(of, toolDraftOf(of), entryOf(of, "web_search")).control).toBeUndefined();
    expect(withToolAdded(of, toolDraftOf(of), { name: "web_search" })).toEqual({ families: {}, rest: {} });
  });

  it("reads a title the answer leaves out as the name, and what it says of the profile and of what is stored", () => {
    const tools = read([wireUnit([
      wireEntry({ name: "bare", title: undefined, profile: undefined }),
      wireEntry({ name: "odd", stored: "add_until_idle" }),
      wireEntry({ name: "null", stored: null }),
      wireEntry({ name: "titled", title: "A title of its own" }),
    ])]);
    expect(tools.units[0].entries.map((entry) => [entry.title, entry.profile, entry.stored])).toEqual([
      ["bare", "not_known", "none"],
      ["odd", "off", "not_known"],
      ["null", "off", "none"],
      ["A title of its own", "off", "none"],
    ]);
  });

  it("lists no tool for a unit whose answer has no such member, and says where the member cannot be read", () => {
    const absent = read([wireUnit(undefined)]);
    expect(absent.units[0].entries).toEqual([]);
    expect(absent.units[0].entriesUnreadable).toBeUndefined();
    for (const entries of [null, "web_search", { web_search: wireEntry() }, [wireEntry(), "web_search"], [{ title: "No name" }]]) {
      const unreadable = read([wireUnit(entries)]);
      expect(unreadable.units[0].entries, JSON.stringify(entries)).toEqual([]);
      expect(unreadable.units[0].entriesUnreadable, JSON.stringify(entries)).toBe(true);
    }
    expect(TOOL_ENTRIES_UNREADABLE).toBe("The tools of this family could not be read one by one.");
  });

  it("changes nothing from an answer that lists one tool twice, in one unit or in two", () => {
    const twice = section([wireUnit([wireEntry({ title: "The first" }), wireEntry({ title: "Another" })])]);
    expect(twice.tools.inconsistent).toBe(true);
    expect(twice.tools.units[0].entries.map((entry) => entry.title)).toEqual(["The first"]);
    expect(twice.state).toEqual({
      mode: "read_only",
      cause: "read_inconsistent",
      why: "The gateway's answer lists one tool twice, so nothing is changed from it. The tools are shown as it first lists them.",
    });
    const across = section([wireUnit([wireEntry()]), wireUnit([wireEntry()], { id: "shell" })]);
    expect(across.tools.inconsistent).toBe(true);
    expect(across.tools.units[1].entries).toEqual([]);
    expect(withToolAdded(across, toolDraftOf(across), { name: "web_search" })).toEqual({ families: {}, rest: {} });
  });
});

describe("the stored choices, with the tools that are added", () => {
  it("reads the tools a record adds, in the order of their names, each once", () => {
    expect(parseToolOverrides({ tools: ["web_search", "read_file", "web_search"] })).toEqual({
      state: "readable",
      overrides: { families: {}, tools: ["read_file", "web_search"], rest: {} },
    });
    expect(parseToolOverrides({ families: { shell: "enable" }, tools: ["web_search"] })).toEqual({
      state: "readable",
      overrides: { families: { shell: "enable" }, tools: ["web_search"], rest: {} },
    });
    // A member that names no tool is no member: the value is the one of a record without it.
    expect(parseToolOverrides({ tools: [] })).toEqual({ state: "readable", overrides: { families: {}, rest: {} } });
    expect(parseToolOverrides({ families: {}, tools: null })).toEqual({ state: "readable", overrides: { families: {}, rest: {} } });
    expect(hasToolOverrides({ families: {}, tools: ["web_search"], rest: {} })).toBe(true);
    expect(hasToolOverrides({ families: {}, tools: [], rest: {} })).toBe(false);
  });

  it("reads a list of tools that is no list of names as unreadable, whole", () => {
    for (const tools of ["web_search", { web_search: "add" }, [1], [""], [null], ["web_search", { name: "read_file" }]]) {
      expect(parseToolOverrides({ families: { shell: "enable" }, tools }), JSON.stringify(tools)).toEqual({ state: "unreadable" });
    }
  });

  it("does not keep the tools among what it writes back unread", () => {
    const stored = parseToolOverrides({ tools: ["web_search"], bundles: { research: "enable" } });
    expect(stored).toEqual({ state: "readable", overrides: { families: {}, tools: ["web_search"], rest: { bundles: { research: "enable" } } } });
  });

  it("closes the section where the read and the record do not agree on what is added", () => {
    const disagree = {
      mode: "read_only",
      cause: "sources_disagree",
      why: "The agent's record and the gateway's answer do not agree on this agent's stored tool choices. Nothing is changed until they agree: read the agent again.",
    };
    // The read says added, the record holds none; and the other way round.
    expect(section([wireUnit([addedEntry()])], { record: undefined }).state).toEqual(disagree);
    expect(section([wireUnit([wireEntry()])], { record: { tools: ["web_search"] } }).state).toEqual(disagree);
    expect(section([wireUnit([addedEntry()])]).state).toEqual({ mode: "editable" });
    // A tool the record adds and the read does not list is no disagreement: it has no row.
    const unlisted = section([wireUnit([wireEntry()])], { record: { tools: ["gone_tool"] } });
    expect(unlisted.state).toEqual({ mode: "editable" });
    expect(toolsAddedNotListed(unlisted)).toEqual(["gone_tool"]);
    expect(toolsAddedNotListedWords(unlisted)).toBe("This agent's record adds a tool this host does not list now: gone_tool. It has no row here.");
    expect(toolsAddedNotListedWords(section([wireUnit([addedEntry()])]))).toBeNull();
  });
});

describe("a tool's row", () => {
  it("says whether the profile gives the tool, whether it is added, and for each of add and hand back whether it is allowed", () => {
    const of = section([wireUnit([
      wireEntry(),
      addedEntry({ name: "read_file" }),
      wireEntry({ name: "list_dir", profile: "on", add: { allowed: false, reason: "tool_given_by_profile" } }),
    ])]);
    const draft = toolDraftOf(of);
    // The answer as the contract writes it: a hand-back reads allowed for the tool that is not added too. The row
    // says what is stored, not "allowed" of nothing.
    expect(entryOf(of, "web_search").handBack).toEqual({ allowed: true });
    expect(toolEntryShown(of, draft, entryOf(of, "web_search"))).toEqual({
      title: "web_search",
      name: "web_search",
      mark: "not_added",
      label: "Not added",
      tone: "neutral",
      lines: ["The profile does not give it.", "Not added for this agent."],
      verdicts: [
        { action: "add", allowed: true, sentence: "Add: allowed." },
        { action: "hand_back", allowed: false, sentence: "Hand back: nothing is added to hand back." },
      ],
      control: { action: "add", label: "Add for this agent", undo: false },
    });
    const added = toolEntryShown(of, draft, entryOf(of, "read_file"));
    expect([added.mark, added.label, added.tone]).toEqual(["added", "Added", "ok"]);
    expect(added.lines).toEqual(["The profile does not give it.", "Added for this agent."]);
    expect(added.verdicts).toEqual([
      { action: "add", allowed: false, sentence: "Add: not allowed." },
      { action: "hand_back", allowed: true, sentence: "Hand back: allowed." },
    ]);
    expect(added.control).toEqual({ action: "hand_back", label: "Hand back", undo: false });
    // A tool the profile gives: said so, with the reason it cannot be added, and no control at all.
    const given = toolEntryShown(of, draft, entryOf(of, "list_dir"));
    expect([given.mark, given.label]).toEqual(["from_profile", "From the profile"]);
    expect(given.lines).toEqual(["The profile gives it.", "Not added for this agent."]);
    expect(given.verdicts[0]).toEqual({ action: "add", allowed: false, sentence: "Add: not allowed. The agent's profile already gives this tool.", reason: "tool_given_by_profile" });
    // Nothing is added for it either, whatever the hand-back verdict allows.
    expect(entryOf(of, "list_dir").handBack).toEqual({ allowed: true });
    expect(given.verdicts[1]).toEqual({ action: "hand_back", allowed: false, sentence: "Hand back: nothing is added to hand back." });
    expect(given.control).toBeUndefined();
    // No row says "Hand back: allowed." of a tool that is not added.
    for (const entry of of.tools.units[0].entries.filter((entry) => entry.stored === "none")) {
      expect(toolEntryShown(of, draft, entry).verdicts[1].sentence, entry.name).not.toBe("Hand back: allowed.");
    }
  });

  it("has no control that removes: a row offers add, hand back, or nothing", () => {
    const of = section([wireUnit([
      wireEntry(),
      addedEntry({ name: "read_file" }),
      wireEntry({ name: "list_dir", profile: "on", add: { allowed: false, reason: "tool_given_by_profile" } }),
      wireEntry({ name: "unknown", profile: "not_known", add: { allowed: false, reason: "tool_not_offered_by_host" } }),
    ])]);
    const draft = toolDraftOf(of);
    const actions = of.tools.units[0].entries.map((entry) => toolEntryShown(of, draft, entry).control?.action ?? null);
    expect(actions).toEqual(["add", "hand_back", null, null]);
    // And the family's own row has two choices, neither of which takes the family away.
    const unit = read([wireUnit([], { switchable: { enable: true, disable: true } })]).units[0];
    const open = toolsSection(read([wireUnit([], { switchable: { enable: true, disable: true } })]), noStoredToolOverrides(), DIGEST);
    expect(toolChoiceOptions(open, unit).map((option) => option.value)).toEqual(["inherit", "enable"]);
  });

  it("says the reason where a thing is not allowed, a reason it does not know in one fixed sentence, and never the token", () => {
    const of = section([wireUnit([
      wireEntry({ name: "a", add: { allowed: false, reason: "tool_grant_required" } }),
      addedEntry({ name: "b", hand_back: { allowed: false, reason: "access_denied" } }),
      wireEntry({ name: "c", add: { allowed: false, reason: "host_policy_window" } }),
      wireEntry({ name: "d", add: { allowed: false } }),
    ])]);
    const draft = toolDraftOf(of);
    const add = (name: string) => toolEntryShown(of, draft, entryOf(of, name)).verdicts[0];
    expect(add("a")).toEqual({ action: "add", allowed: false, sentence: "Add: not allowed. The host's access settings give you no grant for this tool.", reason: "tool_grant_required" });
    // `access_denied` on a page that names no cause of its own: the row says no cause either.
    expect(toolEntryShown(of, draft, entryOf(of, "b")).verdicts[1]).toEqual({
      action: "hand_back", allowed: false, sentence: "Hand back: not allowed. This agent's tools cannot be changed here.", reason: "access_denied",
    });
    // A token outside the set is not echoed, in its own words or otherwise: it stays a detail of the row.
    expect(add("c")).toEqual({ action: "add", allowed: false, sentence: "Add: not allowed. The host gives a reason this console has no words for.", reason: "host_policy_window" });
    expect(add("d")).toEqual({ action: "add", allowed: false, sentence: "Add: not allowed." });
    expect(toolEntryShown(of, draft, entryOf(of, "b")).control).toBeUndefined();
    expect(TOOL_REASON_UNKNOWN).toBe("The host gives a reason this console has no words for.");
    for (const token of ["constructor", "allowed_after_review", "toString", "host_policy_window"]) {
      expect(toolEntryReasonWords(token), token).toBe(TOOL_REASON_UNKNOWN);
    }
  });

  it("says a tool's text once where its title is its name, and the name as a detail under a title of the tool's own", () => {
    const of = section([wireUnit([wireEntry(), wireEntry({ name: "read_file", title: "Read a file", description: "Reads one file." })])]);
    const draft = toolDraftOf(of);
    // As the gateway writes a tool for now: the title is the name, and there is no description.
    const same = toolEntryShown(of, draft, entryOf(of, "web_search"));
    expect([same.title, same.name]).toEqual(["web_search", "web_search"]);
    expect("nameDetail" in same).toBe(false);
    expect("description" in same).toBe(false);
    // A title of the tool's own leads, and the name is the detail under it.
    const own = toolEntryShown(of, draft, entryOf(of, "read_file"));
    expect([own.title, own.name, own.nameDetail, own.description]).toEqual(["Read a file", "read_file", "read_file", "Reads one file."]);
    // A title the answer leaves out is the name: said once as well.
    const bare = section([wireUnit([wireEntry({ title: undefined })])]);
    expect("nameDetail" in toolEntryShown(bare, toolDraftOf(bare), entryOf(bare, "web_search"))).toBe(false);
  });

  it("says no reason and offers no add where the answer does not allow an add and names no reason: the record holds the tool, or enables its family", () => {
    const shell = wireUnit([wireEntry({ name: "run_command", add: { allowed: false } })], {
      id: "shell", preset: "off", override: "enable", resolved: { state: "on" }, switchable: { enable: true, disable: false },
    });
    // The record holds web_search, and enables the family of run_command.
    const of = section([wireUnit([addedEntry(), wireEntry({ name: "read_file" })]), shell], { record: { families: { shell: "enable" }, tools: ["web_search"] } });
    expect(of.state).toEqual({ mode: "editable" });
    const draft = toolDraftOf(of);
    for (const name of ["web_search", "run_command"]) {
      const shown = toolEntryShown(of, draft, entryOf(of, name));
      // No reason: not the sentence of a reason the console has no words for, no token, and no line that says nothing.
      expect(shown.verdicts[0], name).toEqual({ action: "add", allowed: false, sentence: "Add: not allowed." });
      expect("reason" in shown.verdicts[0], name).toBe(false);
      expect(shown.verdicts[0].sentence, name).not.toContain(TOOL_REASON_UNKNOWN);
      expect([...shown.lines, ...shown.verdicts.map((verdict) => verdict.sentence)].filter((line) => line.trim() === ""), name).toEqual([]);
      // No add is offered, and none is taken.
      expect(shown.control?.action, name).not.toBe("add");
      expect(withToolAdded(of, draft, { name }), name).toBe(draft);
    }
    expect(toolEntryShown(of, draft, entryOf(of, "web_search")).control).toEqual({ action: "hand_back", label: "Hand back", undo: false });
    expect(toolEntryShown(of, draft, entryOf(of, "run_command")).control).toBeUndefined();
    // A form built by hand with such an add builds no member.
    const forced: ToolOverrides = { families: { shell: "enable" }, tools: ["run_command", "web_search"], rest: {} };
    expect(toolsNotOffered(of, forced)).toEqual(["run_command"]);
    expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
    // The tool beside them, which the answer allows, is offered as ever.
    expect(toolEntryShown(of, draft, entryOf(of, "read_file")).control).toEqual({ action: "add", label: "Add for this agent", undo: false });
  });

  it("takes the sentence of an entry's access_denied from what the page says of the change: three kinds, three sentences, and no cause where the page names none", () => {
    const refused = (name: string, members: Wire = {}) => wireEntry({ name, add: { allowed: false, reason: "access_denied" }, hand_back: { allowed: false, reason: "access_denied" }, ...members });
    const units = [wireUnit([refused("web_search"), refused("read_file", { stored: "add" })])];
    const SURFACE = "The host's access settings do not allow you to do this.";
    const POLICY = "The host's rules do not allow tool choices for this agent.";
    const CONFIGURED = "This agent is declared in its host's configuration, and that declaration decides its tools.";
    const NO_CAUSE = "This agent's tools cannot be changed here.";
    const said = (page: Wire) => {
      const of = section(units, { members: page });
      return ["web_search", "read_file"].flatMap((name) => toolEntryShown(of, toolDraftOf(of), entryOf(of, name)).verdicts);
    };
    const rows = (sentence: string) => ["web_search", "read_file"].flatMap(() => [
      { action: "add", allowed: false, sentence: `Add: not allowed. ${sentence}`, reason: "access_denied" },
      { action: "hand_back", allowed: false, sentence: `Hand back: not allowed. ${sentence}`, reason: "access_denied" },
    ]);
    // (a) the surface refuses the caller; (b) the host's identity policy; (c) an agent its host configures.
    expect(said({ can_change: false, change_refusal: { kind: "access_denied" } })).toEqual(rows(SURFACE));
    expect(said({ can_change: false, change_refusal: { kind: "change_denied" } })).toEqual(rows(POLICY));
    expect(said({ can_change: false, change_refusal: { kind: "owner_read_only" } })).toEqual(rows(CONFIGURED));
    // Only the first is about the caller's access: the other two name no access and no administrator.
    for (const sentence of [POLICY, CONFIGURED, NO_CAUSE]) expect(sentence).not.toMatch(/access|admin/i);
    // The token stays the row's reason (a detail), whatever the sentence is.
    expect(new Set(said({ can_change: false, change_refusal: { kind: "change_denied" } }).map((verdict) => verdict.reason))).toEqual(new Set(["access_denied"]));
    // A page that names none of the three (no refusal, another kind, a kind that is no key): no cause is said.
    for (const page of [{}, { can_change: false }, { can_change: false, change_refusal: { kind: "read_only" } }, { can_change: false, change_refusal: { kind: "unsupported", feature: "tool_overrides_by_an_agent" } },
      { can_change: false, change_refusal: { kind: "constructor" } }, { can_change: false, change_refusal: { kind: "ACCESS_DENIED" } }]) {
      expect(said(page), JSON.stringify(page)).toEqual(rows(NO_CAUSE));
    }
    // A new agent's page: the same three kinds, in the new agent's words.
    const fresh = (page: Wire) => {
      const of = newSection([wireUnit([wireEntry({ name: "web_search", add: { allowed: false, reason: "access_denied" }, hand_back: { allowed: false, reason: "access_denied" } })])], page);
      return toolEntryShown(of, toolDraftOf(of), entryOf(of, "web_search")).verdicts[0].sentence;
    };
    expect(fresh({ can_change: false, change_refusal: { kind: "access_denied" } })).toBe(`Add: not allowed. ${SURFACE}`);
    expect(fresh({ can_change: false, change_refusal: { kind: "change_denied" } })).toBe("Add: not allowed. The host's rules do not allow tool choices for a new agent.");
    expect(fresh({})).toBe("Add: not allowed. Tools cannot be chosen for the new agent here.");
    // Every other token keeps its own sentence, whatever the page says.
    const other = section([wireUnit([wireEntry({ name: "web_search", add: { allowed: false, reason: "tool_grant_required" } })])], { members: { can_change: false, change_refusal: { kind: "owner_read_only" } } });
    expect(toolEntryShown(other, toolDraftOf(other), entryOf(other, "web_search")).verdicts[0].sentence).toBe("Add: not allowed. The host's access settings give you no grant for this tool.");
  });

  it("says the reason of a refused surface on every row: access denied, or that nobody can add where the host lists no admin", () => {
    const refused = (name: string, reason: string, members: Wire = {}) => wireEntry({ name, add: { allowed: false, reason }, hand_back: { allowed: false, reason }, ...members });
    const DENIED = "The host's access settings do not allow you to do this.";
    const denied = section(
      [wireUnit([refused("web_search", "access_denied"), refused("read_file", "access_denied", { stored: "add" })])],
      { members: { can_change: false, change_refusal: { kind: "access_denied" } } },
    );
    for (const name of ["web_search", "read_file"]) {
      const shown = toolEntryShown(denied, toolDraftOf(denied), entryOf(denied, name));
      expect(shown.verdicts, name).toEqual([
        { action: "add", allowed: false, sentence: `Add: not allowed. ${DENIED}`, reason: "access_denied" },
        { action: "hand_back", allowed: false, sentence: `Hand back: not allowed. ${DENIED}`, reason: "access_denied" },
      ]);
      expect(shown.control, name).toBeUndefined();
    }
    // No admin is listed: the entry's own reason, whatever the page says beside it.
    const NOBODY = "No administrator is listed in this host's access settings, so tools cannot be added or handed back here.";
    for (const configured of [false, undefined, true]) {
      const none = section(
        [wireUnit([refused("web_search", "no_access_configuration"), refused("read_file", "no_access_configuration", { stored: "add" })])],
        { members: { access_configured: configured } },
      );
      for (const name of ["web_search", "read_file"]) {
        const shown = toolEntryShown(none, toolDraftOf(none), entryOf(none, name));
        expect(shown.verdicts, `${name} ${String(configured)}`).toEqual([
          { action: "add", allowed: false, sentence: `Add: not allowed. ${NOBODY}`, reason: "no_access_configuration" },
          { action: "hand_back", allowed: false, sentence: `Hand back: not allowed. ${NOBODY}`, reason: "no_access_configuration" },
        ]);
        expect(shown.control, `${name} ${String(configured)}`).toBeUndefined();
      }
    }
  });

  it("offers nothing for a tool whose stored state it cannot read, and says so", () => {
    const of = section([wireUnit([wireEntry({ stored: "add_until_idle", hand_back: { allowed: true } })])]);
    const shown = toolEntryShown(of, toolDraftOf(of), entryOf(of, "web_search"));
    expect([shown.mark, shown.label]).toEqual(["not_known", "Not known"]);
    expect(shown.lines[1]).toBe("Whether it is added for this agent is not known.");
    expect(shown.control).toBeUndefined();
    expect(withToolAdded(of, toolDraftOf(of), { name: "web_search" })).toEqual({ families: {}, rest: {} });
  });

  it("offers nothing in a section that is read-only, and still says what the gateway answered", () => {
    const closed = section([wireUnit([wireEntry(), addedEntry({ name: "read_file" })])], { members: { can_change: false, change_refusal: { kind: "access_denied" } } });
    expect(closed.state.mode).toBe("read_only");
    const draft = toolDraftOf(closed);
    for (const name of ["web_search", "read_file"]) {
      const shown = toolEntryShown(closed, draft, entryOf(closed, name));
      expect(shown.control, name).toBeUndefined();
      expect(shown.verdicts).toHaveLength(2);
    }
    expect(withToolAdded(closed, draft, { name: "web_search" })).toBe(draft);
    expect(withToolHandedBack(closed, draft, { name: "read_file" })).toBe(draft);
  });

  it("speaks of a new agent where there is none yet", () => {
    const of = newSection([wireUnit([wireEntry()])]);
    const shown = toolEntryShown(of, toolDraftOf(of), entryOf(of, "web_search"));
    expect(shown.lines).toEqual(["The profile does not give it.", "Nothing is added for a new agent yet."]);
    expect(shown.control).toEqual({ action: "add", label: "Add for the new agent", undo: false });
    const added = withToolAdded(of, toolDraftOf(of), { name: "web_search" });
    expect(toolEntryShown(of, added, entryOf(of, "web_search")).unsaved).toBe("Not created yet. It is added when you create the agent.");
  });

  it("opens with how many tools a unit has and how many the form holds as added", () => {
    const of = section([wireUnit([wireEntry(), addedEntry({ name: "read_file" }), wireEntry({ name: "list_dir" })])]);
    const unit = of.tools.units[0];
    expect(toolEntriesSummary(toolDraftOf(of), unit)).toBe("3 tools one by one, 1 added");
    expect(toolEntriesSummary(withToolAdded(of, toolDraftOf(of), { name: "web_search" }), unit)).toBe("3 tools one by one, 2 added");
    expect(toolEntriesSummary({ families: {}, rest: {} }, { entries: [unit.entries[0]] })).toBe("1 tool one by one");
  });
});

describe("adding a tool, and handing one back", () => {
  const units = () => [wireUnit([
    wireEntry(),
    addedEntry({ name: "read_file" }),
    wireEntry({ name: "list_dir", profile: "on", add: { allowed: false, reason: "tool_given_by_profile" } }),
    addedEntry({ name: "kept_tool", hand_back: { allowed: false, reason: "access_denied" } }),
  ])];

  it("adds a tool its row offers, and marks it as the form's alone until it is saved", () => {
    const of = section(units());
    const start = toolDraftOf(of);
    expect(start).toEqual({ families: {}, tools: ["kept_tool", "read_file"], rest: {} });
    const draft = withToolAdded(of, start, { name: "web_search" });
    expect(draft).toEqual({ families: {}, tools: ["kept_tool", "read_file", "web_search"], rest: {} });
    // The choices it was given are not changed.
    expect(start.tools).toEqual(["kept_tool", "read_file"]);
    expect(toolAddedIn(draft, { name: "web_search" })).toBe(true);
    const shown = toolEntryShown(of, draft, entryOf(of, "web_search"));
    expect([shown.mark, shown.label, shown.tone]).toEqual(["adding", "To be added", "warn"]);
    expect(shown.unsaved).toBe("Not saved yet. It is added when you save; the agent's next build then takes it.");
    // The form's own change can always be taken back.
    expect(shown.control).toEqual({ action: "hand_back", label: "Do not add", undo: true });
    expect(withToolHandedBack(of, draft, { name: "web_search" })).toEqual(start);
    expect(toolChoicesDifferFromStored(of.stored, draft)).toBe(true);
    expect(toolChoicesDifferFromStored(of.stored, withToolHandedBack(of, draft, { name: "web_search" }))).toBe(false);
  });

  it("hands back a tool its row offers, and puts it back where the form takes that back", () => {
    const of = section(units());
    const draft = withToolHandedBack(of, toolDraftOf(of), { name: "read_file" });
    expect(draft).toEqual({ families: {}, tools: ["kept_tool"], rest: {} });
    const shown = toolEntryShown(of, draft, entryOf(of, "read_file"));
    expect([shown.mark, shown.label]).toEqual(["handing_back", "To be handed back"]);
    expect(shown.unsaved).toBe("Not saved yet. It is handed back when you save; until its next build the agent keeps the tools it has.");
    expect(shown.control).toEqual({ action: "add", label: "Keep it", undo: true });
    expect(withToolAdded(of, draft, { name: "read_file" })).toEqual(toolDraftOf(of));
  });

  it("takes only what a row offers: no add the gateway does not allow, no hand-back it does not allow, no tool it does not list", () => {
    const of = section(units());
    const start = toolDraftOf(of);
    expect(withToolAdded(of, start, { name: "list_dir" })).toBe(start);
    expect(withToolHandedBack(of, start, { name: "kept_tool" })).toBe(start);
    expect(withToolAdded(of, start, { name: "not_listed" })).toBe(start);
    expect(withToolHandedBack(of, start, { name: "not_listed" })).toBe(start);
    // Adding what is added, and handing back what is not, change nothing.
    expect(withToolAdded(of, start, { name: "read_file" })).toBe(start);
    expect(withToolHandedBack(of, start, { name: "web_search" })).toBe(start);
  });

  it("builds no member from a form that holds a change no row offers", () => {
    const of = section(units());
    const forced: ToolOverrides[] = [
      { families: {}, tools: ["kept_tool", "list_dir", "read_file"], rest: {} },
      { families: {}, tools: ["read_file"], rest: {} },
      { families: {}, tools: ["kept_tool", "not_listed", "read_file"], rest: {} },
    ];
    expect(forced.map((draft) => toolsNotOffered(of, draft))).toEqual([["list_dir"], ["kept_tool"], ["not_listed"]]);
    for (const draft of forced) {
      expect(updateToolOverridesMember(of, draft)).toEqual({ changed: false });
      expect(toolsSaveOf(of, draft)).toEqual({ kind: "blocked", why: "The tool choices made in this form are not saved: one of them is a choice its row does not offer." });
    }
    expect(toolsNotOffered(of, withToolAdded(of, toolDraftOf(of), { name: "web_search" }))).toEqual([]);
  });

  it("says of a change the form holds that it cannot be saved, once the section is read-only", () => {
    const open = section(units());
    const draft = withToolAdded(open, toolDraftOf(open), { name: "web_search" });
    // The tools were read again, and the caller may no longer change them.
    const closed = section(units(), { members: { can_change: false, change_refusal: { kind: "access_denied" } } });
    expect(toolChoicesHeldBack(closed, draft)).toBe(true);
    expect(toolsNotOffered(closed, draft)).toEqual(["web_search"]);
    const shown = toolEntryShown(closed, draft, entryOf(closed, "web_search"));
    expect(shown.unsaved).toBe("The change made in this form cannot be saved. You can see this agent's tools but not change them. Only someone the host's access settings allow to change this agent's tools can.");
    // The form's own change can still be dropped.
    expect(shown.control).toEqual({ action: "hand_back", label: "Do not add", undo: true });
    expect(toolsSaveOf(closed, draft).kind).toBe("blocked");
  });
});

describe("the member a save sends, with the tools", () => {
  const units = () => [
    wireUnit([wireEntry(), addedEntry({ name: "read_file" }), wireEntry({ name: "apply_patch" })]),
    wireUnit([], { id: "shell", preset: "off", resolved: { state: "off" }, active: { state: "off", source: "live" }, usable: { state: "no" }, switchable: { enable: true, disable: false } }),
  ];

  it("sends the whole choice: every tool that is added, in the order of their names, beside the families", () => {
    const of = section(units());
    let draft = withToolAdded(of, toolDraftOf(of), { name: "web_search" });
    draft = withToolAdded(of, draft, { name: "apply_patch" });
    expect(updateToolOverridesMember(of, draft)).toEqual({ changed: true, value: { families: {}, tools: ["apply_patch", "read_file", "web_search"] } });
    expect(JSON.stringify(toolsSaveOf(of, draft))).toBe('{"kind":"member","value":{"families":{},"tools":["apply_patch","read_file","web_search"]}}');
    // A family chosen in the same form goes in the same value, and keeps the tools.
    const both = withToolChoice(of, draft, of.tools.units[1], "enable");
    expect(updateToolOverridesMember(of, both)).toEqual({ changed: true, value: { families: { shell: "enable" }, tools: ["apply_patch", "read_file", "web_search"] } });
  });

  it("hands a tool back by sending the set without its name", () => {
    const of = section([wireUnit([addedEntry({ name: "read_file" }), addedEntry({ name: "web_search" })])]);
    const one = withToolHandedBack(of, toolDraftOf(of), { name: "read_file" });
    expect(updateToolOverridesMember(of, one)).toEqual({ changed: true, value: { families: {}, tools: ["web_search"] } });
    // The last one handed back: a value that names no tool.
    const none = withToolHandedBack(of, one, { name: "web_search" });
    expect(updateToolOverridesMember(of, none)).toEqual({ changed: true, value: { families: {} } });
    expect(toolsSaveOf(of, none)).toEqual({ kind: "member", value: { families: {} } });
  });

  it("sends nothing where the form holds what the record holds", () => {
    const of = section(units());
    expect(updateToolOverridesMember(of, toolDraftOf(of))).toEqual({ changed: false });
    expect(toolsSaveOf(of, toolDraftOf(of))).toEqual({ kind: "unchanged" });
    const back = withToolHandedBack(of, withToolAdded(of, toolDraftOf(of), { name: "web_search" }), { name: "web_search" });
    expect(toolsSaveOf(of, back)).toEqual({ kind: "unchanged" });
  });

  it("writes a create's member with the tools added for the new agent", () => {
    const of = newSection([wireUnit([wireEntry(), wireEntry({ name: "apply_patch" })])]);
    expect(createToolOverridesMember(of, toolDraftOf(of))).toBeUndefined();
    expect(toolsCreateOf(of, toolDraftOf(of))).toEqual({ kind: "none" });
    const draft = withToolAdded(of, toolDraftOf(of), { name: "web_search" });
    expect(createToolOverridesMember(of, draft)).toEqual({ families: {}, tools: ["web_search"] });
    expect(toolsCreateOf(of, draft)).toEqual({ kind: "member", value: { families: {}, tools: ["web_search"] } });
  });

  it("resets by handing back every added tool, and only where each may be handed back", () => {
    const of = section([wireUnit([addedEntry({ name: "read_file", title: "Read a file" }), addedEntry({ name: "web_search", title: "Web search" })])]);
    const draft = toolDraftOf(of);
    expect(toolsResetOffered(of, draft)).toBe(true);
    expect(toolsResetEffects(of, draft)).toEqual(["The added tools are handed back: Read a file and Web search."]);
    expect(withoutToolChoices(of, draft)).toEqual({ families: {}, rest: {} });
    expect(toolsSaveOf(of, withoutToolChoices(of, draft))).toEqual({ kind: "member", value: { families: {} } });
    // A reset is no way around a hand-back the gateway does not offer.
    const held = section([wireUnit([addedEntry({ name: "read_file" }), addedEntry({ name: "kept_tool", hand_back: { allowed: false, reason: "access_denied" } })])]);
    expect(toolsResetOffered(held, toolDraftOf(held))).toBe(false);
    expect(withoutToolChoices(held, toolDraftOf(held))).toEqual(toolDraftOf(held));
    expect(updateToolOverridesMember(held, { families: {}, rest: {} })).toEqual({ changed: false });
    // Nor around a tool the host no longer lists.
    const gone = section([wireUnit([wireEntry()])], { record: { tools: ["gone_tool"] } });
    expect(toolsResetOffered(gone, toolDraftOf(gone))).toBe(false);
  });

  it("offers no reset while the stored state of a tool the record adds is not known, whatever the answer allows", () => {
    // The record holds the tool; the read says something of what is stored that the console cannot read, and
    // that it may be handed back.
    const units = [wireUnit([
      addedEntry({ name: "read_file" }),
      wireEntry({ name: "web_search", stored: "add_until_idle", add: { allowed: false }, hand_back: { allowed: true } }),
    ])];
    const of = section(units, { record: { tools: ["read_file", "web_search"] } });
    expect(of.state).toEqual({ mode: "editable" });
    const draft = toolDraftOf(of);
    // The row offers nothing for it, and the reset is no way around the row.
    expect(toolEntryShown(of, draft, entryOf(of, "web_search")).control).toBeUndefined();
    expect(toolsResetOffered(of, draft)).toBe(false);
    expect(toolsResetEffects(of, draft)).toEqual([]);
    expect(withoutToolChoices(of, draft)).toEqual(draft);
    // A form built by hand that drops everything builds no member.
    expect(updateToolOverridesMember(of, { families: {}, rest: {} })).toEqual({ changed: false });
    expect(toolsNotOffered(of, { families: {}, rest: {} })).toEqual(["web_search"]);
    // The tool whose state is known is still handed back one by one.
    expect(updateToolOverridesMember(of, withToolHandedBack(of, draft, { name: "read_file" }))).toEqual({ changed: true, value: { families: {}, tools: ["web_search"] } });
    // With every stored state known, the reset is offered.
    const known = section([wireUnit([addedEntry({ name: "read_file" }), addedEntry({ name: "web_search" })])]);
    expect(toolsResetOffered(known, toolDraftOf(known))).toBe(true);
  });

  it("carries a disable an earlier build stored, unchanged, beside a tool that is added", () => {
    const shell = wireUnit([], { id: "shell", preset: "on", override: "disable", resolved: { state: "off" }, active: { state: "off", source: "live" }, usable: { state: "no" }, switchable: { enable: false, disable: false, reason: "not_removed_per_agent" } });
    const of = section([wireUnit([wireEntry()]), shell], { record: { families: { shell: "disable" } } });
    expect(of.state).toEqual({ mode: "editable" });
    const draft = withToolAdded(of, toolDraftOf(of), { name: "web_search" });
    // The whole value: the stored disable as the record holds it, and the tool.
    expect(updateToolOverridesMember(of, draft)).toEqual({ changed: true, value: { families: { shell: "disable" }, tools: ["web_search"] } });
    expect(toolsSaveOf(of, draft)).toEqual({ kind: "member", value: { families: { shell: "disable" }, tools: ["web_search"] } });
    // No row offers a disable, and a new one beside the tool builds nothing.
    expect(toolChoiceOptions(of, of.tools.units[1]).map((option) => option.value)).toEqual(["inherit", "enable"]);
    const forced: ToolOverrides = { families: { shell: "disable", builtins: "disable" }, tools: ["web_search"], rest: {} };
    expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
  });
});

describe("what the page says of the host", () => {
  it("says plainly that nobody can add a tool until the host lists an admin, where the answer says so", () => {
    const none = section([wireUnit([wireEntry({ add: { allowed: false, reason: "no_access_configuration" } })])], { members: { access_configured: false } });
    expect(toolsPageStatements(none)).toEqual([
      { kind: "nobody_can_add", tone: "warn", text: "No administrator is listed in this host's access settings, so tools cannot be added or handed back here." },
      { kind: "nothing_removed", tone: "neutral", text: TOOLS_NOTHING_REMOVED },
    ]);
    expect(TOOLS_NOBODY_CAN_ADD).toBe("No administrator is listed in this host's access settings, so tools cannot be added or handed back here.");
    // The tool's own row says the same, in the same sentence.
    expect(toolEntryShown(none, toolDraftOf(none), entryOf(none, "web_search")).verdicts[0].sentence).toBe("Add: not allowed. No administrator is listed in this host's access settings, so tools cannot be added or handed back here.");
  });

  it("offers no add, no hand-back and no reset while the page says that nobody can add or hand back, whatever a tool's own answer allows", () => {
    // A gateway at fault, or a change since: the page says that the host lists no admin, and a tool says "you may".
    const units = [wireUnit([wireEntry(), addedEntry({ name: "read_file" })])];
    const NOBODY = "No administrator is listed in this host's access settings, so tools cannot be added or handed back here.";
    const of = section(units, { members: { access_configured: false } });
    expect(of.state).toEqual({ mode: "editable" });
    const draft = toolDraftOf(of);
    const shown = toolEntryShown(of, draft, entryOf(of, "web_search"));
    expect(shown.control).toBeUndefined();
    // The add says the page's word, not the entry's yes. No reason token is given: the entry carried none. The
    // tool is not added, so its hand-back says that, as on any page.
    expect(shown.verdicts).toEqual([
      { action: "add", allowed: false, sentence: `Add: not allowed. ${NOBODY}` },
      { action: "hand_back", allowed: false, sentence: "Hand back: nothing is added to hand back." },
    ]);
    for (const verdict of shown.verdicts) expect("reason" in verdict, verdict.action).toBe(false);
    expect(withToolAdded(of, draft, { name: "web_search" })).toBe(draft);
    // A form built by hand with the add builds no member.
    const forced: ToolOverrides = { families: {}, tools: ["read_file", "web_search"], rest: {} };
    expect(toolsNotOffered(of, forced)).toEqual(["web_search"]);
    expect(updateToolOverridesMember(of, forced)).toEqual({ changed: false });
    // The tool that is added: its entry allows the hand-back, the page says that nobody can hand back. The page's
    // word stands: the row says it, offers no hand-back, and none is taken.
    expect(entryOf(of, "read_file").handBack).toEqual({ allowed: true });
    const added = toolEntryShown(of, draft, entryOf(of, "read_file"));
    expect(added.verdicts[1]).toEqual({ action: "hand_back", allowed: false, sentence: `Hand back: not allowed. ${NOBODY}` });
    expect(added.control).toBeUndefined();
    expect(withToolHandedBack(of, draft, { name: "read_file" })).toBe(draft);
    // The reset hands every added tool back, and is no way around the page: none is offered, and a form built by
    // hand that drops the tool builds no member.
    expect(toolsResetOffered(of, draft)).toBe(false);
    expect(toolsResetEffects(of, draft)).toEqual([]);
    expect(withoutToolChoices(of, draft)).toEqual(draft);
    expect(updateToolOverridesMember(of, { families: {}, rest: {} })).toEqual({ changed: false });
    // The same answers on a page that says an admin is listed, or says nothing, offer the add, the hand-back and
    // the reset.
    for (const configured of [true, undefined]) {
      const open = section(units, { members: { access_configured: configured } });
      expect(toolEntryShown(open, toolDraftOf(open), entryOf(open, "web_search")).control, String(configured)).toEqual({ action: "add", label: "Add for this agent", undo: false });
      expect(toolEntryShown(open, toolDraftOf(open), entryOf(open, "read_file")).control, String(configured)).toEqual({ action: "hand_back", label: "Hand back", undo: false });
      expect(toolEntryShown(open, toolDraftOf(open), entryOf(open, "read_file")).verdicts[1], String(configured)).toEqual({ action: "hand_back", allowed: true, sentence: "Hand back: allowed." });
      expect(toolsResetOffered(open, toolDraftOf(open)), String(configured)).toBe(true);
    }
  });

  it("says that nothing is removed where the answer says so, and neither line where the answer says neither", () => {
    expect(TOOLS_NOTHING_REMOVED).toBe("A tool the profile gives cannot be removed for one agent. A tool that was added for the agent can be handed back.");
    expect(toolsPageStatements(section([wireUnit([])]))).toEqual([{ kind: "nothing_removed", tone: "neutral", text: TOOLS_NOTHING_REMOVED }]);
    expect(toolsPageStatements(section([wireUnit([])], { members: { access_configured: undefined, removal: undefined } }))).toEqual([]);
    // Another word of removal is not read as an offer of it.
    const other = section([wireUnit([], { switchable: { enable: true, disable: true } })], { members: { removal: "supported" } });
    expect(toolsPageStatements(other)).toEqual([]);
    expect(toolChoiceOptions(other, other.tools.units[0]).map((option) => option.value)).toEqual(["inherit", "enable"]);
  });

  it("does not promise a caller who is refused that someone else can, while the page says nobody can", () => {
    const PROMISE = "Only someone the host's access settings allow";
    const denied = { can_change: false, change_refusal: { kind: "access_denied" } };
    const nobody = section([wireUnit([])], { members: { ...denied, access_configured: false } });
    expect(nobody.state).toEqual({
      mode: "read_only",
      cause: "caller",
      why: "You can see this agent's tools but not change them. No administrator is listed in this host's access settings, so tools cannot be added or handed back here.",
      refusal: "access_denied",
      saysNobodyCanAdd: true,
    });
    const fresh = newSection([wireUnit([])], { ...denied, access_configured: false });
    expect(fresh.state.mode === "read_only" && fresh.state.why).toBe("You can see the profile's tools but not choose them for a new agent. No administrator is listed in this host's access settings, so tools cannot be added or handed back here.");
    for (const of of [nobody, fresh]) expect(of.state.mode === "read_only" && of.state.why).not.toContain(PROMISE);
    // Only a page that says that the host lists an admin lets the sentence say that someone else can.
    const someone = section([wireUnit([])], { members: { ...denied, access_configured: true } });
    expect(someone.state.mode === "read_only" && someone.state.why).toBe("You can see this agent's tools but not change them. Only someone the host's access settings allow to change this agent's tools can.");
    // A page that does not say: the sentence stops at the caller, and promises nobody.
    for (const configured of [undefined, null, "yes", 1]) {
      const unsaid = section([wireUnit([])], { members: { ...denied, access_configured: configured } });
      expect(unsaid.state.mode === "read_only" && unsaid.state.why, String(configured)).toBe("You can see this agent's tools but not change them.");
      const unsaidNew = newSection([wireUnit([])], { ...denied, access_configured: configured });
      expect(unsaidNew.state.mode === "read_only" && unsaidNew.state.why, String(configured)).toBe("You can see the profile's tools but not choose them for a new agent.");
    }
  });

  it("says the same of a save the gateway refuses the caller: nobody can, where the page said so", () => {
    const denied = refusal("access_denied", undefined, { action: "agent.tools.assign", resource: "scout" });
    expect(toolsAccessRefused(denied)).toBe(true);
    expect(toolsAccessRefused(refusal("access_denied", undefined, { action: "agent.tool_grants.manage" }))).toBe(true);
    expect(toolsAccessRefused(refusal("access_denied", undefined, { action: "agent.view" }))).toBe(false);
    // The permission for one tool, as a rule writes it: the text after the colon as it stands, whatever it is. An
    // entry with nothing after the colon is none.
    for (const action of ["agent.tools.assign:web_search", "agent.tools.assign: web_search", "agent.tools.assign:  "]) {
      expect(toolsAccessRefused(refusal("access_denied", undefined, { action, resource: "scout" })), action).toBe(true);
    }
    for (const action of ["agent.tools.assign:", "agent.view:web_search", "agent.tools.assign.web_search", 7, null, undefined]) {
      expect(toolsAccessRefused(refusal("access_denied", undefined, { action })), String(action)).toBe(false);
    }
    expect(toolsAccessRefused(refusal("unsupported", undefined, { action: "agent.tools.assign:web_search" }))).toBe(false);
    const SAVE = "You may not change this agent's tools. Nothing was changed.";
    const CREATE = "You may not choose this new agent's tools. The agent was not created.";
    expect(toolsRefusalWords(denied, { onlyTools: true, access: "yes" })).toBe(`${SAVE} Only someone the host's access settings allow to change them can.`);
    expect(toolsRefusalWords(denied, { onlyTools: true, access: "no" })).toBe(`${SAVE} No administrator is listed in this host's access settings, so tools cannot be added or handed back here.`);
    expect(toolsRefusalWords(denied, { onlyTools: false, create: true, access: "yes" })).toBe(`${CREATE} Only someone the host's access settings allow to choose them can.`);
    expect(toolsRefusalWords(denied, { onlyTools: false, create: true, access: "no" })).toBe(`${CREATE} No administrator is listed in this host's access settings, so tools cannot be added or handed back here.`);
    // No page read, or a page that does not say: the sentence stops at the caller.
    for (const access of [undefined, "not_known"] as const) {
      expect(toolsRefusalWords(denied, { onlyTools: true, access }), String(access)).toBe(SAVE);
      expect(toolsRefusalWords(denied, { onlyTools: false, create: true, access }), String(access)).toBe(CREATE);
    }
    // A change that would carry the stored choices, refused the same way.
    const carried = refusal("access_denied", undefined, { action: "agent.tool_grants.manage", resource: "scout" });
    const CARRIED = "The agent has tool choices of its own, and this change would carry them: you would have to be allowed to change this agent's tools both as it is now and as this change would leave it, and you are not. Nothing was changed.";
    expect(toolChoicesCarriedRefusalWords(carried, { access: "yes" })).toBe(`${CARRIED} Someone who may change this agent's tools can ask for this change, or first for a reset of its tool choices, and the host's rules then decide what they ask.`);
    expect(toolChoicesCarriedRefusalWords(carried, { access: "no" })).toBe(`${CARRIED} No administrator is listed in this host's access settings, so tools cannot be added or handed back here.`);
    expect(toolChoicesCarriedRefusalWords(carried, { access: "no" })).not.toMatch(/someone/i);
    expect(toolChoicesCarriedRefusalWords(carried)).toBe(CARRIED);
    expect(toolChoicesCarriedRefusalWords(carried, { access: "not_known" })).toBe(CARRIED);
  });

  it("names no administrator in the sentence of a change that is not put to a decision, on a host that lists none", () => {
    const NOBODY = "No administrator is listed in this host's access settings, so tools cannot be added or handed back here.";
    const save = refusal("approval_unavailable", "set.tool_overrides");
    const create = refusal("approval_unavailable", "agents[0].tool_overrides");
    const carried = refusal("approval_unavailable", "set.profile");
    const said = [
      toolsRefusalWords(save, { onlyTools: true, access: "no" }),
      toolsRefusalWords(create, { onlyTools: false, create: true, access: "no" }),
      toolChoicesCarriedRefusalWords(carried, { access: "no" }),
    ];
    expect(said).toEqual([
      `This host requires a person's approval for this change, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. ${NOBODY}`,
      `This host requires a person's approval for this new agent, and a new agent's tool choices that you make cannot be sent for approval. The agent was not created. ${NOBODY}`,
      `This agent has tool choices of its own, and this change would carry them. This host requires a person's approval for it, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. ${NOBODY}`,
    ]);
    // The sentence says that no administrator is listed; it promises none ("an administrator can ...") and nobody else.
    for (const sentence of said) expect(sentence).not.toMatch(/\ban administrator\b|administrator can|someone/i);
    // Where the page says that an admin is listed, or does not say, or no page was read, the administrator is named
    // as the gateway's contract has it. The sentence of a caller the surface refuses stops at the caller on a page
    // that does not say; this one does not, on purpose: the refusal itself, the kind with its member, is the
    // gateway's word that an administrator can ask.
    for (const access of ["yes", "not_known", undefined] as const) {
      expect(toolsRefusalWords(save, { onlyTools: true, access }), String(access)).toBe(
        "This host requires a person's approval for this change, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. An administrator of this host can ask for it, and that request is sent for approval.",
      );
    }
    const denied = refusal("access_denied", undefined, { action: "agent.tools.assign", resource: "scout" });
    expect(toolsRefusalWords(denied, { onlyTools: true, access: "not_known" })).toBe("You may not change this agent's tools. Nothing was changed.");
  });

  it("says a reason of the closed set where the read refuses the change as a whole", () => {
    const of = (feature: string, asked: "agent" | "new" = "agent") => {
      const members = { can_change: false, change_refusal: { kind: "unsupported", feature } };
      return asked === "agent" ? section([wireUnit([])], { members }) : newSection([wireUnit([])], members);
    };
    const why = (made: ToolsSection) => (made.state.mode === "read_only" ? made.state.why : null);
    expect(why(of("tool_choices_not_taken_by_this_build"))).toBe("This host takes no tool choices for an agent in this build. The tools are shown as they are.");
    expect(why(of("no_access_configuration"))).toBe("No administrator is listed in this host's access settings, so tools cannot be added or handed back here. The tools are shown as they are.");
    expect(why(of("no_access_configuration", "new"))).toBe("No administrator is listed in this host's access settings, so tools cannot be added or handed back here. The profile's tools are shown as they are.");
    // A feature outside the set has the plain sentence.
    expect(why(of("tool_overrides_in_the_identity_store"))).toBe("This agent's tool choices cannot be changed here. They are shown as they are.");
  });

  it("says that no administrator is listed once at the head: the page has no second line where the section's read-only line already holds the sentence", () => {
    const NOBODY = "No administrator is listed in this host's access settings, so tools cannot be added or handed back here.";
    const kinds = (made: ToolsSection) => toolsPageStatements(made).map((statement) => statement.kind);
    // How often the head of the section says the sentence: its read-only line, and the lines the page adds.
    const times = (made: ToolsSection) => [made.state.mode === "read_only" ? made.state.why : "", ...toolsPageStatements(made).map((statement) => statement.text)]
      .join("\n").split(NOBODY).length - 1;
    // A caller who is refused on a host that lists no admin: the read-only line ends with the sentence, for an
    // agent and for a new agent, and the page does not say it again.
    const denied = { can_change: false, change_refusal: { kind: "access_denied" }, access_configured: false };
    const agent = section([wireUnit([])], { members: denied });
    const fresh = newSection([wireUnit([])], denied);
    expect(agent.state.mode === "read_only" && agent.state.why).toBe(`You can see this agent's tools but not change them. ${NOBODY}`);
    expect(fresh.state.mode === "read_only" && fresh.state.why).toBe(`You can see the profile's tools but not choose them for a new agent. ${NOBODY}`);
    for (const made of [agent, fresh]) {
      expect(kinds(made)).toEqual(["nothing_removed"]);
      expect(times(made)).toBe(1);
    }
    // The same answer that says both "you may" and "you are refused": the line holds the sentence all the same.
    const both = section([wireUnit([])], { members: { ...denied, can_change: true } });
    expect(both.state).toMatchObject({ cause: "contradictory_answer", saysNobodyCanAdd: true });
    expect(kinds(both)).toEqual(["nothing_removed"]);
    expect(times(both)).toBe(1);
    // A read that refuses the change with that very reason: its line opens with the sentence.
    const reason = { can_change: false, change_refusal: { kind: "unsupported", feature: "no_access_configuration" }, access_configured: false };
    const byReason = section([wireUnit([])], { members: reason });
    expect(byReason.state).toEqual({ mode: "read_only", cause: "caller", why: `${NOBODY} The tools are shown as they are.`, refusal: "unsupported", saysNobodyCanAdd: true });
    expect(kinds(byReason)).toEqual(["nothing_removed"]);
    expect(times(byReason)).toBe(1);
    expect(times(newSection([wireUnit([])], reason))).toBe(1);
    // A section that may be changed has no line of its own: the page says it.
    const open = section([wireUnit([])], { members: { access_configured: false } });
    expect(open.state).toEqual({ mode: "editable" });
    expect(kinds(open)).toEqual(["nobody_can_add", "nothing_removed"]);
    expect(times(open)).toBe(1);
    // A section that is read-only for another reason does not say it in its own line: the page says it.
    const others: Array<[string, ToolsSection]> = [
      ["no kind", section([wireUnit([])], { members: { can_change: false, access_configured: false } })],
      ["change_denied", section([wireUnit([])], { members: { can_change: false, change_refusal: { kind: "change_denied" }, access_configured: false } })],
      ["read_only", section([wireUnit([])], { members: { can_change: false, change_refusal: { kind: "read_only" }, access_configured: false } })],
      ["another feature", section([wireUnit([])], { members: { can_change: false, change_refusal: { kind: "unsupported", feature: "tool_choices_not_taken_by_this_build" }, access_configured: false } })],
      ["a record that cannot be read", section([wireUnit([])], { members: { access_configured: false }, record: 7 })],
    ];
    for (const [label, made] of others) {
      expect(made.state.mode, label).toBe("read_only");
      expect(made.state.mode === "read_only" && made.state.saysNobodyCanAdd, label).toBeUndefined();
      expect(kinds(made), label).toEqual(["nobody_can_add", "nothing_removed"]);
      expect(times(made), label).toBe(1);
    }
    // A refused caller on a host that lists an admin, or on a page that does not say: the sentence is nowhere.
    for (const configured of [true, undefined]) {
      const made = section([wireUnit([])], { members: { ...denied, access_configured: configured } });
      expect(made.state.mode === "read_only" && made.state.saysNobodyCanAdd, String(configured)).toBeUndefined();
      expect(times(made), String(configured)).toBe(0);
    }
    // A section this model did not make says nothing for itself: the page's line stays.
    expect(kinds({ ...agent })).toEqual(["nobody_can_add", "nothing_removed"]);
  });
});

describe("a family that is on only by the single tools added for the agent", () => {
  const at = (ms: number) => `at ${ms}`;
  const TEN = ["task_list", "task_get", "task_create", "task_update", "read_file", "list_dir", "web_search", "apply_patch", "grep", "glob"];
  const PARTLY_HINT = "The profile leaves it off: the agent's next build includes only the tools added below.";
  const OFF_HINT = "The profile leaves it off: the agent's next build does not include it.";

  /** The built-in family of a profile that leaves it off, with ten tools of which `added` are stored as added
   * for the agent and `has` are the ones a live agent has now (none where the agent does not have the family). */
  function unitWith(added: string[], has: string[] | null, members: Wire = {}): Wire {
    return wireUnit(TEN.map((name) => (added.includes(name) ? addedEntry({ name }) : wireEntry({ name }))), {
      preset: "off",
      override: "inherit",
      resolved: { state: added.length ? "on" : "off" },
      active: { state: has ? "on" : "off", source: "live" },
      usable: has ? { state: "yes" } : { state: "no" },
      switchable: { enable: true, disable: false },
      ...(has ? { tools: has } : {}),
      ...members,
    });
  }

  const shown = (unit: Wire, options: { members?: Wire; record?: unknown } = {}) => {
    const of = section([unit], options);
    return toolUnitShown(of, of.tools.units[0], at);
  };
  const hint = (unit: Wire, options: { members?: Wire; record?: unknown } = {}) => {
    const of = section([unit], options);
    expect(of.state).toEqual({ mode: "editable" });
    return toolChoiceOptions(of, of.tools.units[0])[0].hint;
  };

  it("says after the build that the agent has the added tools and no other, never that it has the family", () => {
    // The record {"tools": ["task_list"]} on a profile with the built-in tools off, after the agent's build.
    const one = unitWith(["task_list"], ["task_list"]);
    expect(shown(one)).toEqual({ mark: "partly_on", label: "Partly on", tone: "ok", lines: ["The agent has the 1 added tool of it now and no other."] });
    expect(hint(one)).toBe(PARTLY_HINT);
    // Two: the count reads right.
    const two = unitWith(["task_list", "read_file"], ["read_file", "task_list"]);
    expect(shown(two)).toEqual({ mark: "partly_on", label: "Partly on", tone: "ok", lines: ["The agent has the 2 added tools of it now and no other."] });
    expect(hint(two)).toBe(PARTLY_HINT);
    for (const unit of [one, two]) {
      expect(shown(unit).lines.join(" ")).not.toContain("The agent has it now");
      expect(shown(unit).label).not.toBe("On");
    }
    // The enable keeps its own hint.
    const of = section([one]);
    expect(toolChoiceOptions(of, of.tools.units[0])[1]).toEqual({ value: "enable", label: "Enable for this agent", hint: "Its next build includes it, unless something locks it.", offered: true });
  });

  it("says before the build that the next build includes the added tools only, and not that it includes the family", () => {
    // A running agent that was built before the tool was added.
    const live = unitWith(["task_list"], null);
    expect(shown(live)).toEqual({
      mark: "off", label: "Off", tone: "neutral",
      lines: ["The agent does not have it now.", "Its next build includes the 1 added tool only. Until then it keeps what it has now."],
    });
    expect(hint(live)).toBe(PARTLY_HINT);
    // An agent that is not running.
    const idle = unitWith(["task_list", "read_file"], null, { active: { state: "not_known", source: "none" }, usable: { state: "not_known" } });
    expect(shown(idle)).toEqual({
      mark: "not_running", label: "Not running", tone: "neutral",
      lines: ["The agent is not running, and no build of it is on record.", "Its next build includes the 2 added tools only."],
    });
    const recorded = unitWith(["task_list"], null, { active: { state: "off", source: "recorded", as_of_ms: 7 }, usable: { state: "not_known" } });
    expect(shown(recorded).lines).toEqual(["The agent is not running. It did not have this at its last build, at 7.", "Its next build includes the 1 added tool only."]);
    for (const unit of [live, idle, recorded]) expect(shown(unit).lines.join(" ")).not.toContain("Its next build includes it.");
  });

  it("counts what the agent has now from the tools the read lists for it, and what its next build includes from what is stored", () => {
    // A second tool was added since the build: the agent has one, its next build includes two.
    const grown = unitWith(["task_list", "read_file"], ["task_list"]);
    expect(shown(grown)).toEqual({
      mark: "partly_on", label: "Partly on", tone: "ok",
      lines: ["The agent has the 1 added tool of it now and no other.", "Its next build includes the 2 added tools only. Until then it keeps what it has now."],
    });
    // A tool the read lists twice is one tool.
    expect(shown(unitWith(["task_list"], ["task_list", "task_list"])).lines).toEqual(["The agent has the 1 added tool of it now and no other."]);
  });

  it("says the added tools where the agent cannot use them, or where that is not known", () => {
    const connecting = unitWith(["task_list"], ["task_list"], { usable: { state: "no", reason: "source_connecting" } });
    expect(shown(connecting)).toEqual({ mark: "connecting", label: "Connecting", tone: "warn", lines: ["The agent has the 1 added tool of it now and no other, but cannot use it: it is still connecting."] });
    const unusable = unitWith(["task_list", "read_file"], ["task_list", "read_file"], { usable: { state: "no" } });
    expect(shown(unusable)).toEqual({ mark: "not_usable", label: "Not usable", tone: "warn", lines: ["The agent has the 2 added tools of it now and no other, but cannot use them."] });
    const unknown = unitWith(["task_list"], ["task_list"], { usable: {} });
    expect(shown(unknown)).toEqual({ mark: "use_not_known", label: "Use not known", tone: "neutral", lines: ["The agent has the 1 added tool of it now and no other. Whether it can use it is not known."] });
    const unknownTwo = unitWith(["task_list", "read_file"], ["task_list", "read_file"], { usable: {} });
    expect(shown(unknownTwo).lines).toEqual(["The agent has the 2 added tools of it now and no other. Whether it can use them is not known."]);
  });

  it("keeps the plain heads of a family the profile gives, of one the record enables, and of one that is off", () => {
    const ON = { mark: "on", label: "On", tone: "ok", lines: ["The agent has it now and can use it."] };
    // The profile gives the family: on, as before, whatever is added beside.
    const given = unitWith(["task_list"], TEN, { preset: "on" });
    expect(shown(given)).toEqual(ON);
    expect(hint(given)).toBe("The profile turns it on: the agent's next build includes it.");
    expect(shown(unitWith([], TEN, { preset: "on", resolved: { state: "on" } }))).toEqual(ON);
    // The record enables the family: on, as before, whatever is added beside.
    const record = { families: { builtins: "enable" }, tools: ["task_list"] };
    const enabled = unitWith(["task_list"], TEN, { override: "enable" });
    expect(shown(enabled, { record })).toEqual(ON);
    expect(hint(enabled, { record })).toBe(OFF_HINT);
    const enabledIdle = unitWith(["task_list"], null, { override: "enable", active: { state: "not_known", source: "none" }, usable: { state: "not_known" } });
    expect(shown(enabledIdle, { record }).lines).toEqual(["The agent is not running, and no build of it is on record.", "Its next build includes it."]);
    // Off, and nothing added: off, as before.
    const off = unitWith([], null);
    expect(shown(off)).toEqual({ mark: "off", label: "Off", tone: "neutral", lines: ["The agent does not have it now."] });
    expect(hint(off)).toBe(OFF_HINT);
    // A stored disable beside an added tool is no "inherit": the plain lines.
    const disabled = unitWith(["task_list"], null, { override: "disable", resolved: { state: "off" } });
    expect(shown(disabled, { record: { families: { builtins: "disable" }, tools: ["task_list"] } }).lines).toEqual(["The agent does not have it now."]);
  });

  it("reads a family that is off as off also where the agent's own tool list names a tool no family lists", () => {
    // The handover tool a build mounts by itself is in an agent's tool list and in no family's table. A listed
    // tool with no entry is outside the family's judgment: `hasAddedAlone` and `addedAloneNotListed` read a
    // unit's `tools` only against the family's added entries, and would have to skip such a name once a
    // family that holds it gets a table.
    const off = unitWith([], null, { tools: ["memory_handover"] });
    expect(shown(off)).toEqual({ mark: "off", label: "Off", tone: "neutral", lines: ["The agent does not have it now."] });
    // The same unit of an agent that is not running, with a build on record.
    const recorded = unitWith([], null, { tools: ["memory_handover"], active: { state: "off", source: "recorded", as_of_ms: 7 }, usable: { state: "not_known" } });
    expect(shown(recorded).lines).toEqual(["The agent is not running. It did not have this at its last build, at 7.", "Its next build does not include it."]);
  });

  it("claims nothing where it cannot tell: tools that cannot be read one by one, a stored state that is not known, a profile or a stored choice that is not known", () => {
    const ON = { mark: "on", label: "On", tone: "ok", lines: ["The agent has it now and can use it."] };
    const NEXT = "Its next build includes it.";
    // A family is said to be included only where the profile turns it on or the record enables it. Where
    // neither does and its added tools cannot be named, "on" for the next build is by something the console
    // cannot say of the family, and the family is not said to be included.
    const NEXT_NOT_KNOWN = "What its next build includes of it is not known.";
    const KEEPS = `${NEXT_NOT_KNOWN} Until then it keeps what it has now.`;
    // A running agent that has it: what it has now cannot be shown to be what its next build includes, so
    // the line is said of it too.
    const ON_NEXT_NOT_KNOWN = { ...ON, lines: [...ON.lines, KEEPS] };
    const idle = { active: { state: "not_known", source: "none" }, usable: { state: "not_known" } };
    // The tools could not be read one by one.
    expect(shown(unitWith(["task_list"], ["task_list"], { entries: "ten" }), { record: undefined })).toEqual(ON_NEXT_NOT_KNOWN);
    expect(shown(unitWith(["task_list"], null, { entries: [7], ...idle }), { record: undefined }).lines[1]).toBe(NEXT_NOT_KNOWN);
    // No tool is listed at all.
    expect(shown(unitWith([], null, { entries: [], resolved: { state: "on" }, ...idle }), { record: undefined }).lines[1]).toBe(NEXT_NOT_KNOWN);
    // A running agent that does not have it: the same word, and it keeps what it has.
    expect(shown(unitWith(["task_list"], null, { entries: [7], active: { state: "off", source: "live" } }), { record: undefined }).lines[1]).toBe(KEEPS);
    // The stored state of one tool is not known, beside one that is stored as added.
    const unsure = wireUnit([addedEntry({ name: "task_list" }), wireEntry({ name: "read_file", stored: "maybe" })], {
      preset: "off", resolved: { state: "on" }, active: { state: "on", source: "live" }, tools: ["task_list"], switchable: { enable: true, disable: false },
    });
    expect(shown(unsure)).toEqual(ON_NEXT_NOT_KNOWN);
    expect(hint(unsure)).toBe(OFF_HINT);
    expect(shown({ ...unsure, ...idle, tools: undefined }).lines[1]).toBe(NEXT_NOT_KNOWN);
    // Every tool is readable and none is added: nothing typed explains the "on".
    expect(shown(unitWith([], null, { resolved: { state: "on" }, ...idle })).lines[1]).toBe(NEXT_NOT_KNOWN);
    expect(shown(unitWith([], TEN, { resolved: { state: "on" } }))).toEqual(ON_NEXT_NOT_KNOWN);
    // What the profile says, or what is stored for the family, is not known.
    for (const members of [{ preset: undefined }, { preset: "maybe" }, { override: undefined }, { override: "maybe" }]) {
      expect(shown(unitWith(["task_list"], ["task_list"], members)), JSON.stringify(members)).toEqual(ON_NEXT_NOT_KNOWN);
      expect(shown(unitWith(["task_list"], null, { ...members, ...idle })).lines[1], JSON.stringify(members)).toBe(NEXT_NOT_KNOWN);
    }
    // A stored disable is no enable: the same word (a running agent's row says of the stored choice besides).
    expect(shown(unitWith(["task_list"], ["task_list"], { override: "disable" })).lines.slice(0, 2)).toEqual(ON_NEXT_NOT_KNOWN.lines);
    expect(shown(unitWith(["task_list"], null, { override: "disable", ...idle })).lines[1]).toBe(NEXT_NOT_KNOWN);
    // The profile turns the family on, but a disable or a word that is not known is stored for it: "on" is
    // then not the profile's, and the family is not said to be included.
    for (const override of ["disable", "maybe", undefined]) {
      expect(shown(unitWith(["task_list"], null, { preset: "on", override, ...idle })).lines[1], String(override)).toBe(NEXT_NOT_KNOWN);
    }
    // The profile turns the family on and nothing is stored, or the record enables it: the family is
    // included, whatever can be read of its tools; and a unit that is no family keeps the plain sentence.
    for (const members of [{ preset: "on" }, { override: "enable" }, { kind: "server" }]) {
      expect(shown(unitWith(["task_list"], ["task_list"], { entries: [7], ...members }), { record: undefined }), JSON.stringify(members)).toEqual(ON);
      expect(shown(unitWith(["task_list"], null, { entries: [7], ...members, ...idle }), { record: undefined }).lines[1], JSON.stringify(members)).toBe(NEXT);
    }
    // A unit that is no family keeps the plain sentence also where its tools are readable and one of them is
    // stored as added: the added tools are said of a family only.
    expect(shown(unitWith(["task_list"], ["task_list"], { kind: "server" }))).toEqual(ON);
    expect(shown(unitWith(["task_list"], null, { kind: "server", ...idle })).lines[1]).toBe(NEXT);
    // What the agent has now is not the added tools alone (it was built under another choice): the head stays
    // plain, and the next build is still said as it is.
    const KEPT = "Its next build includes the 1 added tool only. Until then it keeps what it has now.";
    expect(shown(unitWith(["task_list"], ["task_list", "read_file"]))).toEqual({ mark: "on", label: "On", tone: "ok", lines: ["The agent has it now and can use it.", KEPT] });
    // A next build that leaves the family out, or one that is locked, is said as before.
    expect(shown(unitWith(["task_list"], null, { resolved: { state: "off" } })).lines).toEqual(["The agent does not have it now."]);
    expect(hint(unitWith(["task_list"], null, { resolved: { state: "off" } }))).toBe(OFF_HINT);
    expect(shown(unitWith(["task_list"], null, { resolved: { state: "on", lock: "grant_required" } })).lines[1]).toBe("Locked: it needs a grant that has not been given. A choice made here does not lift it.");
  });

  it("says that the agent has tools of the family, and not which, where the read does not list them: never that it has the whole family", () => {
    const KEPT = "Its next build includes the 1 added tool only. Until then it keeps what it has now.";
    const NOT_LISTED = "The agent has tools of it now; which ones is not known.";
    // A live agent that has the family by the typed members, with a list that is empty, or left out.
    for (const unit of [unitWith(["task_list"], []), unitWith(["task_list"], ["task_list"], { tools: undefined })]) {
      expect(shown(unit)).toEqual({ mark: "not_known", label: "Not known", tone: "neutral", lines: [NOT_LISTED, KEPT] });
      // Neither the larger claim nor the smaller one.
      expect(shown(unit).label).not.toMatch(/^(On|Partly on)$/);
      expect(shown(unit).lines.join(" ")).not.toMatch(/The agent has it now|and no other/);
    }
    // Where it cannot use them, or that is not known: the mark is the use's, and the line still names no family.
    expect(shown(unitWith(["task_list"], [], { usable: { state: "no", reason: "source_connecting" } }))).toEqual({
      mark: "connecting", label: "Connecting", tone: "warn",
      lines: ["The agent has tools of it now but cannot use them: it is still connecting. Which ones is not known.", KEPT],
    });
    expect(shown(unitWith(["task_list"], [], { usable: { state: "no" } })).lines[0]).toBe("The agent has tools of it now but cannot use them. Which ones is not known.");
    expect(shown(unitWith(["task_list"], [], { usable: {} }))).toEqual({
      mark: "use_not_known", label: "Use not known", tone: "neutral",
      lines: ["The agent has tools of it now; which ones is not known. Whether it can use them is not known.", KEPT],
    });
    // An agent that is not running, whose last build had the family. The read lists the tools of that build: where
    // they are the added ones, the line says them and no family.
    const idle = (tools: string[] | undefined, members: Wire = {}) => unitWith(["task_list"], null, { active: { state: "on", source: "recorded", as_of_ms: 7 }, usable: { state: "not_known" }, ...(tools ? { tools } : {}), ...members });
    expect(shown(idle(["task_list"]))).toEqual({
      mark: "not_running", label: "Not running", tone: "neutral",
      lines: ["The agent is not running. It had the 1 added tool of it and no other at its last build, at 7.", "Its next build includes the 1 added tool only."],
    });
    // Where the read lists none of that build, it had tools of the family, and which is not said.
    for (const tools of [[], undefined]) {
      expect(shown(idle(tools)).lines, String(tools)).toEqual(["The agent is not running. It had tools of this at its last build, at 7; which ones is not known.", "Its next build includes the 1 added tool only."]);
    }
    expect(shown(unitWith(["task_list"], null, { active: { state: "on", source: "recorded" }, usable: { state: "not_known" } })).lines[0])
      .toBe("The agent is not running. It had tools of this at its last build; which ones is not known.");
    // A last build under another choice (it has a tool that is not an added one) had the family, as before.
    expect(shown(idle(["task_list", "read_file"])).lines[0]).toBe("The agent is not running. It had this at its last build, at 7.");
    // A family the profile gives, and one the record enables, keep the plain lines whatever the read lists.
    expect(shown(unitWith(["task_list"], [], { preset: "on" }))).toEqual({ mark: "on", label: "On", tone: "ok", lines: ["The agent has it now and can use it."] });
    const record = { families: { builtins: "enable" }, tools: ["task_list"] };
    expect(shown(unitWith(["task_list"], [], { override: "enable" }), { record }).lines[0]).toBe("The agent has it now and can use it.");
    expect(shown(idle(["task_list"], { preset: "on" })).lines[0]).toBe("The agent is not running. It had this at its last build, at 7.");
    expect(shown(idle(undefined, { preset: "on" })).lines[0]).toBe("The agent is not running. It had this at its last build, at 7.");
  });

  it("says nothing of added tools for a new agent, and hands them back with a reset in the profile's own words", () => {
    // A read for a profile alone: nothing is stored for anyone, whatever the answer says.
    const fresh = newSection([unitWith(["task_list"], null)]);
    expect(toolUnitShown(fresh, fresh.tools.units[0], at)).toEqual({ mark: "no_agent", label: "No agent yet", tone: "neutral", lines: ["There is no agent yet.", "As the profile stands, a new agent's first build includes it."] });
    expect(toolChoiceOptions(fresh, fresh.tools.units[0])[0].hint).toBe("The profile leaves it off: the agent's first build does not include it.");
    // A reset hands the added tools back too: the family's line does not say that the build keeps them.
    const of = section([unitWith(["task_list"], ["task_list"])]);
    const draft = withToolChoice(of, toolDraftOf(of), of.tools.units[0], "enable");
    expect(draft.families).toEqual({ builtins: "enable" });
    expect(toolsResetEffects(of, draft)).toEqual([
      "Built-in tools goes back to the profile. The profile leaves it off: the agent's next build does not include it.",
      "The added tool is handed back: task_list.",
    ]);
  });
});

describe("the enable of a whole family, for a person the host judges by a rule", () => {
  // Who gives a whole family: an administrator the host's access settings list, and the host itself (its own caller).
  const BY_ADMIN = "It cannot be enabled here: a whole family is given by an administrator of this host's access settings or by the host itself.";
  const NO_ADMIN = "It cannot be enabled here: no administrator is listed in this host's access settings.";

  /** A family whose enable the gateway takes from an administrator alone, as it answers a person who holds
   * single tools by a rule: the switch says no, with `access_denied`. The tools one by one stay the person's. */
  const refusedUnit = (members: Wire = {}) => wireUnit([wireEntry()], {
    id: "shell",
    preset: "off",
    resolved: { state: "off" },
    active: { state: "off", source: "live" },
    usable: { state: "no" },
    switchable: { enable: false, disable: false, reason: "access_denied" },
    ...members,
  });
  const enableOf = (of: ToolsSection) => toolChoiceOptions(of, of.tools.units[0])[1];

  it("says who gives a whole family, and offers no enable", () => {
    const of = section([refusedUnit()]);
    expect(of.state).toEqual({ mode: "editable" });
    expect(enableOf(of)).toEqual({ value: "enable", label: "Enable for this agent", hint: "Its next build includes it, unless something locks it.", offered: false, why: BY_ADMIN });
    // Not the token's own words.
    expect(enableOf(of).why).not.toMatch(/access denied|access_denied/);
    // The choice cannot be made, and a form built by hand with it builds no member.
    const draft = toolDraftOf(of);
    expect(withToolChoice(of, draft, of.tools.units[0], "enable")).toBe(draft);
    expect(updateToolOverridesMember(of, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: false });
    // The tools one by one are the person's as the read answers them.
    expect(toolEntryShown(of, draft, entryOf(of, "web_search")).control).toEqual({ action: "add", label: "Add for this agent", undo: false });
    // The same for a new agent, and on a page that does not say whether the host lists an administrator.
    const fresh = newSection([refusedUnit()]);
    expect(enableOf(fresh)).toEqual({ value: "enable", label: "Enable for the new agent", hint: "Its first build includes it, unless something locks it.", offered: false, why: BY_ADMIN });
    expect(enableOf(section([refusedUnit()], { members: { access_configured: undefined } })).why).toBe(BY_ADMIN);
  });

  it("names no administrator on a host whose page says that none is listed", () => {
    for (const of of [section([refusedUnit()], { members: { access_configured: false } }), newSection([refusedUnit()], { access_configured: false })]) {
      expect(of.state).toEqual({ mode: "editable" });
      const enable = enableOf(of);
      expect(enable.offered).toBe(false);
      expect(enable.why).toBe(NO_ADMIN);
      // One sentence, and no promise of an administrator or of anybody else.
      expect(enable.why).not.toMatch(/\ban administrator\b|administrator can|someone/i);
      expect(enable.why?.split(".").length).toBe(2);
    }
  });

  it("offers an enable only where the switch says yes in so many words, and keeps every other reason as it reads", () => {
    // Only `true` offers.
    for (const enable of ["true", 1, null, undefined, {}]) {
      const of = section([refusedUnit({ switchable: { enable, reason: "access_denied" } })]);
      expect(enableOf(of).offered, String(enable)).toBe(false);
      expect(enableOf(of).why, String(enable)).toBe(BY_ADMIN);
    }
    // A yes beside the reason is the gateway's yes: the choice is offered, and no reason is said.
    const offered = enableOf(section([refusedUnit({ switchable: { enable: true, reason: "access_denied" } })]));
    expect(offered.offered).toBe(true);
    expect(offered.why).toBeUndefined();
    // A unit with a reason of its own keeps it.
    const why = (members: Wire) => enableOf(section([refusedUnit(members)])).why;
    expect(why({ switchable: { enable: false, reason: "grant_required" } })).toBe("It cannot be enabled here: it needs a grant that has not been given.");
    expect(why({ switchable: { enable: false, reason: "not_offered_by_host" }, resolved: { state: "off", lock: "not_offered_by_host" } })).toBe("It cannot be enabled here: this team does not offer it.");
    expect(why({ switchable: { enable: false, reason: "profile_denies" } })).toBe("It cannot be enabled here: the profile denies it.");
    // A token this console does not know is kept and said in its own words, in the same fixed sentence.
    expect(why({ switchable: { enable: false, reason: "odd_new_reason" } })).toBe("It cannot be enabled here: odd new reason.");
    expect(why({ switchable: { enable: false } })).toBe("It cannot be enabled for this agent.");
    // The two families that are more than a tool keep their own sentence, whatever the switch's reason.
    expect(why({ id: "mob" })).toBe("It cannot be enabled here: it lets an agent create and connect other agents, which is more than a tool.");
    expect(why({ id: "workgraph" })).toBe("It cannot be enabled here: it comes with a grant over the team's shared work, which is more than a tool.");
  });
});

describe("what a form says after a save that carried tools", () => {
  it("says the one sentence where the record holds what was sent", () => {
    const before = parseToolOverrides(undefined);
    const sent = { families: {}, tools: ["web_search"] };
    expect(toolChoicesSavedWords(sent, parseToolOverrides({ tools: ["web_search"] }), before)).toEqual([TOOL_CHOICES_SAVED]);
    // Handed back: the record holds none, as sent.
    expect(toolChoicesSavedWords({ families: {} }, parseToolOverrides(undefined), parseToolOverrides({ tools: ["web_search"] }))).toEqual([TOOL_CHOICES_SAVED]);
  });

  it("affirms nothing where the record does not hold the tools that were sent, and no read made after the save says why", () => {
    const before = parseToolOverrides(undefined);
    const sent = { families: {}, tools: ["read_file", "web_search"] };
    for (const held of [undefined, { tools: ["web_search"] }, { tools: ["read_file", "web_search", "more"] }]) {
      expect(toolChoicesSavedWords(sent, parseToolOverrides(held), before), JSON.stringify(held)).toEqual([TOOL_CHOICES_SAVED_NOT_COMPARED]);
    }
    expect(toolsSentNotHeld(sent, parseToolOverrides({ tools: ["web_search"] }))).toEqual(["read_file"]);
    expect(toolsSentNotHeld(sent, parseToolOverrides({ tools: ["read_file", "web_search", "more"] }))).toEqual([]);
    expect(toolsSentNotHeld(sent, parseToolOverrides(undefined))).toEqual(["read_file", "web_search"]);
    expect(toolsSentNotHeld(sent, null)).toEqual([]);
    expect(toolsSentNotHeld({ tools: "web_search" }, parseToolOverrides(undefined))).toEqual([]);
    expect(toolChoicesCreatedWords(sent, parseToolOverrides({ tools: ["web_search"] }))).toEqual([NEW_AGENT_TOOL_CHOICES_NOT_COMPARED]);
  });

  it("says of a tool the save carried and the record does not hold what the read made after the save says of it", () => {
    const UNTIL = "until then it keeps the tools it has, and nothing it is doing now is stopped.";
    const GIVEN = "The agent's profile already gives this tool.";
    const given = (name: string, members: Wire = {}) => wireEntry({ name, profile: "on", add: { allowed: false, reason: "tool_given_by_profile" }, ...members });
    // The record held read_file; the save carried it beside two more; the record then holds one of the three.
    const before = parseToolOverrides({ tools: ["read_file"] });
    const sent = { families: {}, tools: ["list_dir", "read_file", "web_search"] };
    const held = parseToolOverrides({ tools: ["web_search"] });
    // The read after the save: the two the record does not hold cannot be added, because the profile gives them.
    const after = read([wireUnit([given("list_dir"), given("read_file", { title: "Read a file" }), addedEntry({ name: "web_search" })])]);
    expect(toolChoicesSavedWords(sent, held, before, undefined, after)).toEqual([
      `Saved. The record holds the added tool web_search; the agent's next build takes it, and ${UNTIL}`,
      `list_dir: not stored as an added tool. ${GIVEN}`,
      `read_file: no longer stored as an added tool. ${GIVEN}`,
    ]);
    // A tool is named by its title where one is at hand.
    const titled = toolChoicesSavedWords(sent, held, before, toolTitlesOf(toolsSection(after, held, DIGEST, "worker")), after);
    expect(titled[2]).toBe(`Read a file: no longer stored as an added tool. ${GIVEN}`);
    // The only tool sent is left out: the one line, and no sentence that a build takes the choices.
    const only = toolChoicesSavedWords({ families: {}, tools: ["list_dir"] }, parseToolOverrides(undefined), parseToolOverrides(undefined), undefined, after);
    expect(only).toEqual([`Saved. list_dir: not stored as an added tool. ${GIVEN}`]);
    // Beside a family the record does not hold.
    expect(toolChoicesSavedWords({ families: { memory: "enable" }, tools: ["list_dir"] }, parseToolOverrides(undefined), parseToolOverrides(undefined), undefined, after)).toEqual([
      "Saved. Memory: not stored, because it is what the profile already gives; the agent keeps following its profile for it.",
      `list_dir: not stored as an added tool. ${GIVEN}`,
    ]);
    // Nothing is said without that read, or from a value that is not the model's own read of it.
    for (const none of [null, undefined, { ...after }, JSON.parse(JSON.stringify(after)) as AgentTools]) {
      expect(toolChoicesSavedWords(sent, held, before, undefined, none)).toEqual([TOOL_CHOICES_SAVED_NOT_COMPARED]);
    }
    // Nor where that read says anything else of a tool the record does not hold, or does not list it.
    const others: Wire[] = [
      wireEntry({ name: "read_file" }),
      wireEntry({ name: "read_file", profile: "on", add: { allowed: false } }),
      wireEntry({ name: "read_file", profile: "on", add: { allowed: false, reason: "tool_grant_required" } }),
      wireEntry({ name: "read_file", profile: "on", add: { allowed: false, reason: "tool_given_by_profile_now" } }),
      wireEntry({ name: "another_tool" }),
    ];
    for (const other of others) {
      const says = read([wireUnit([given("list_dir"), other, addedEntry({ name: "web_search" })])]);
      expect(toolChoicesSavedWords(sent, held, before, undefined, says), JSON.stringify(other)).toEqual([TOOL_CHOICES_SAVED_NOT_COMPARED]);
    }
    // A read that lists a tool twice says nothing.
    const twice = read([wireUnit([given("list_dir"), given("read_file"), given("read_file"), addedEntry({ name: "web_search" })])]);
    expect(twice.inconsistent).toBe(true);
    expect(toolChoicesSavedWords(sent, held, before, undefined, twice)).toEqual([TOOL_CHOICES_SAVED_NOT_COMPARED]);
    // A tool the record holds that the save did not carry is not this save's, whatever that read says.
    expect(toolChoicesSavedWords(sent, parseToolOverrides({ tools: ["more", "web_search"] }), before, undefined, after)).toEqual([TOOL_CHOICES_SAVED_NOT_COMPARED]);
    // The record holds all that was sent: the one sentence, with that read or without it.
    expect(toolChoicesSavedWords(sent, parseToolOverrides({ tools: ["list_dir", "read_file", "web_search"] }), before, undefined, after)).toEqual([TOOL_CHOICES_SAVED]);
  });

  it("names the added tools beside a family the record does not hold", () => {
    // The enable of a family the profile gives is not stored; the tool is.
    const lines = toolChoicesSavedWords(
      { families: { memory: "enable" }, tools: ["web_search"] },
      parseToolOverrides({ tools: ["web_search"] }),
      parseToolOverrides(undefined),
    );
    expect(lines).toEqual([
      "Saved. Memory: not stored, because it is what the profile already gives; the agent keeps following its profile for it.",
      "The record holds the added tool web_search; the agent's next build takes it, and until then it keeps the tools it has, and nothing it is doing now is stopped.",
    ]);
    expect(toolChoicesCreatedWords({ families: { memory: "enable" }, tools: ["read_file", "web_search"] }, parseToolOverrides({ tools: ["read_file", "web_search"] }))).toEqual([
      "Memory: not stored, because it is what the profile already gives; the new agent follows its profile for it.",
      "The added tools read_file and web_search are stored for the new agent. Its first build, at its first message or delivery, takes them.",
    ]);
  });

  it("names a tool by its title wherever the section has one, and by its name where it has none", () => {
    const of = section([wireUnit([addedEntry({ name: "web_search", title: "Web search" }), wireEntry({ name: "read_file", title: "Read a file" })])]);
    const titles = toolTitlesOf(of);
    expect([titles("web_search"), titles("read_file"), titles("gone_tool")]).toEqual(["Web search", "Read a file", "gone_tool"]);
    expect(toolTitlesOf(null)("web_search")).toBe("web_search");
    expect(toolChoicesSavedWords(
      { families: { memory: "enable" }, tools: ["read_file", "web_search"] },
      parseToolOverrides({ tools: ["read_file", "web_search"] }),
      parseToolOverrides({ tools: ["web_search"] }),
      titles,
    )[1]).toBe("The record holds the added tools Read a file and Web search; the agent's next build takes them, and until then it keeps the tools it has, and nothing it is doing now is stopped.");
    expect(toolChoicesCreatedWords({ families: { memory: "enable" }, tools: ["web_search"] }, parseToolOverrides({ tools: ["web_search"] }), titles)[1])
      .toBe("The added tool Web search is stored for the new agent. Its first build, at its first message or delivery, takes it.");
    const kept = parseToolOverrides({ tools: ["gone_tool", "web_search"] });
    expect(toolChoicesKeptWords(kept, parseToolOverrides({ tools: ["gone_tool", "web_search"] }), titles)).toEqual([
      "Saved. This agent's own tool choices are kept through the move: gone_tool (added) and Web search (added). Open the agent's tools to see what its next build includes on the new profile.",
    ]);
  });

  it("says of a move that named no tool choice that the added tools are kept", () => {
    const before = parseToolOverrides({ families: { shell: "enable" }, tools: ["web_search"] });
    expect(toolChoicesKeptWords(before, parseToolOverrides({ families: { shell: "enable" }, tools: ["web_search"] }))).toEqual([
      "Saved. This agent's own tool choices are kept through the move: Shell (enable) and web_search (added). Open the agent's tools to see what its next build includes on the new profile.",
    ]);
    expect(toolChoicesKeptWords(parseToolOverrides({ tools: ["web_search"] }), parseToolOverrides(undefined))).toEqual([TOOL_CHOICES_SAVED_NOT_COMPARED]);
  });
});

describe("a refused save that names one tool", () => {
  const SENT = { families: {}, tools: ["apply_patch", "read_file", "web_search"] };

  it("finds the tool the refusal names in the list that was sent", () => {
    expect(toolsRefusalTarget("update", "set.tool_overrides.tools[2]", SENT)).toEqual({ tool: { index: 2, name: "web_search" } });
    expect(toolsRefusalTarget("create", "agents[0].tool_overrides.tools[0]", SENT)).toEqual({ tool: { index: 0, name: "apply_patch" } });
    // A place the list does not have, and a member that was not handed over, name no tool by name.
    expect(toolsRefusalTarget("update", "set.tool_overrides.tools[7]", SENT)).toEqual({ tool: { index: 7 } });
    expect(toolsRefusalTarget("update", "set.tool_overrides.tools[1]")).toEqual({ tool: { index: 1 } });
    // The member itself, a family, and another field are what they were.
    expect(toolsRefusalTarget("update", "set.tool_overrides", SENT)).toEqual({});
    expect(toolsRefusalTarget("update", "set.tool_overrides.families.shell", SENT)).toEqual({ unit: { kind: "family", id: "shell" } });
    expect(toolsRefusalTarget("update", "set.tool_overrides.tools", SENT)).toEqual({});
    expect(toolsRefusalTarget("update", "set.profile", SENT)).toBeNull();
    // Another agent of a create is not the form's.
    expect(toolsRefusalTarget("create", "agents[1].tool_overrides.tools[0]", SENT)).toBeNull();
  });

  it("says each reason of the closed set in its one sentence, and that nothing was changed", () => {
    for (const token of TOOL_REASON_TOKENS) {
      const at = refusal("unsupported", "set.tool_overrides.tools[0]", { feature: token });
      expect(toolsRefusalWords(at, { onlyTools: true }), token).toBe(`${toolReasonSentence(token)} Nothing was changed.`);
    }
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.tools[1]", { feature: "tool_grant_required" }), { onlyTools: false }))
      .toBe("The host's access settings give you no grant for this tool. Nothing was changed.");
    expect(toolsRefusalWords(refusal("unsupported", "agents[0].tool_overrides.tools[0]", { feature: "tool_not_offered_by_host" }), { onlyTools: false, create: true }))
      .toBe("This host does not offer this tool. The agent was not created.");
    // A feature outside the set has no sentence of the console's.
    expect(toolsRefusalWords(refusal("unsupported", "set.tool_overrides.tools[0]", { feature: "tool_of_another_kind" }), { onlyTools: true })).toBeNull();
  });
});

describe("the reason tokens: one arm each", () => {
  const CONTRACT = [
    "tool_choices_not_taken_by_this_build",
    "access_denied",
    "no_access_configuration",
    "tool_grant_required",
    "tool_family_has_no_table",
    "tool_given_by_profile",
    "tool_not_offered_by_host",
    "tool_held_by_a_member",
    "tool_overrides_of_a_placed_agent",
    "tool_overrides_by_an_agent",
  ];

  it("is the closed set of the contract, each read as itself and nothing else as one", () => {
    expect([...TOOL_REASON_TOKENS]).toEqual(CONTRACT);
    for (const token of CONTRACT) expect(toolReasonTokenOf(token), token).toBe(token);
    for (const other of ["", "tool_family_always_on", "constructor", "toString", 7, null, undefined, { token: "access_denied" }]) {
      expect(toolReasonTokenOf(other), String(other)).toBeNull();
    }
  });

  it("has exactly one arm for every token in the source, and no arm for anything else", async () => {
    // The module's own text, through the bundler's raw import. The test
    // files are type-checked without Node's types and without the
    // bundler's client types, so the import is named as a plain string and
    // its answer is given its type here.
    const raw: { default: string } = await import("./network.ts?raw" as string);
    const source = raw.default;
    expect(typeof source).toBe("string");
    const start = source.indexOf("export function toolReasonSentence(");
    expect(start).toBeGreaterThan(0);
    const body = source.slice(start);
    const arms = [...body.matchAll(/^\s*case "([^"]+)":/gm)].map((match) => match[1]);
    expect(arms).toEqual(CONTRACT);
    // And nowhere else in the file is a token given words.
    for (const token of CONTRACT) expect(source.split(`case "${token}":`).length - 1, token).toBe(1);
  });

  it("says each token in one sentence of its own, without the token, and promises nothing of anyone else", () => {
    const sentences = CONTRACT.map((token) => toolReasonSentence(token as (typeof TOOL_REASON_TOKENS)[number]));
    expect(new Set(sentences).size).toBe(CONTRACT.length);
    sentences.forEach((sentence, index) => {
      expect(sentence, CONTRACT[index]).toMatch(/^[A-Z].*\.$/);
      expect(sentence, CONTRACT[index]).not.toContain("_");
      expect(sentence, CONTRACT[index]).not.toMatch(/someone|an admin can|administrator can/i);
      expect(toolEntryReasonWords(CONTRACT[index])).toBe(sentence);
    });
    expect(toolReasonSentence("access_denied")).toBe("The host's access settings do not allow you to do this.");
    expect(toolReasonSentence("tool_family_has_no_table")).toBe("The tools of this family cannot be added one by one in this version.");
    expect(toolReasonSentence("tool_held_by_a_member")).toBe("This tool cannot be handed back while a running helper of this agent still holds it. Try again when it has finished.");
  });
});
