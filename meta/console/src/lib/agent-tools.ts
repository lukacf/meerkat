// The tool choices of one long-term agent, as the console reads and writes
// them: the `tool_overrides` member of the `meta/identity/*` family and the
// read of an agent's tool units. The console owns no meaning here. A unit
// is a tool family as the gateway lists it; what the profile says, what is
// stored for the agent, what its next build would include, what it has now
// and whether it can use it are answers of the gateway, and the console
// says each in words.
//
// These rules hold everywhere in this file.
//
// A unit reads "On" only when the gateway says that a live agent has it now
// and can use it, and "Off" only when it says that a live agent does not
// have it. A stored choice, what a next build would include, what an
// earlier build had, a choice that is not saved, and a unit that is locked,
// not offered or still connecting are each said in words, never as on or
// off now. What is not known is said as not known. A family a live agent
// has only by the single tools added for it (the profile leaves the family
// off and the record enables nothing) reads "Partly on", never "On": the
// agent has those tools and no other tool of the family. A saved choice is a
// setting of the record: it is no revoked grant and stops nothing that is
// running. One word is the console's own reading: an agent the read was
// asked for and whose state comes from a recorded build, or from none, is
// said to be "not running".
//
// Who may change an agent's tools is the gateway's answer (the read's
// `can_change` with its typed reason). The console assumes it of nobody: a
// caller who may not is shown the rows read-only, with the reason and no
// control.
//
// Nothing is changed from an answer the console cannot rely on. A stored
// value it cannot read, a read that lists a unit twice, a read and a record
// that are not of one revision of the agent (or that cannot be told to
// be), a read and a record that do not agree on what is stored, and an
// answer that says both that the caller may change and why not: each
// leaves the section read-only, with its own sentence, and no member is
// built.
//
// The guard is not by convention. What the model read and the section it
// made cannot be changed afterwards, and a read, a record or a section the
// model did not make itself is read-only whatever it says. A form is a
// plain value a caller can build by hand, so a request is built only from
// a form whose every changed choice is one its row offers.
//
// THREE THINGS THE SENTENCES OF THIS FILE SAY THAT ARE THE GATEWAY'S, NOT
// THE CONSOLE'S. Each is a working default of this code and not a settled
// decision; the gateway in this tree acts each of them
// out, and its document says them. The console repeats them and decides
// none:
//   (a) When a saved choice reaches an agent: at its next build. An agent
//       that is running keeps what it has mounted until then, working or
//       idle, and nothing is revoked at its next call. Said by the standing
//       note of the section (TOOL_CHOICE_IS_NO_REVOCATION), by the line of a
//       stored disable on a running agent and by the two choice hints "Its
//       next build ...". The gateway's outcome of a change carries no
//       member about tools, so the model reads none.
//   (b) Who may enable shared work items and team management: nobody, for
//       one agent. The gateway refuses it and says so in the read; the two
//       "It cannot be enabled here" sentences say why in the console's
//       words.
//   (c) How a choice is kept: a record without a choice has no member, a
//       create that makes none writes none, and a reset sends a value with
//       no choice in it.
// A gateway that does otherwise changes these sentences and the small
// tables behind them. The rules above do not depend on any of the three.

import { toolsAssignEntryTool } from "./access-actions";
import type { NoticeTone } from "./identity-changes";
import { toolReasonSentence, toolReasonTokenOf, type ToolReasonToken } from "./network";

type Raw = Record<string, unknown>;

function rawOf(value: unknown): Raw | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Raw : null;
}

function textOf(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function numberOf(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

/** Whether a member is there at all. JSON's null is no value. */
function present(value: unknown): boolean {
  return value !== undefined && value !== null;
}

/** A value of the wire in words, for one this console has no words for:
 * never the token. */
function plainWords(value: string): string {
  return value.replace(/[_.-]+/g, " ").replace(/\s+/g, " ").trim().toLowerCase();
}

function sentenceCase(words: string): string {
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : "";
}

/** JSON with its object keys in order: equal values write equal text. */
function stableJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stableJson).join(",")}]`;
  const record = rawOf(value);
  if (record) return `{${Object.keys(record).sort().map((key) => `${JSON.stringify(key)}:${stableJson(record[key])}`).join(",")}}`;
  return JSON.stringify(value) ?? "null";
}

/** The words of `table` for `key`, where the table has that key itself: a
 * key that is a name every object carries has no words. */
function wordsOf<T>(table: Readonly<Record<string, T>>, key: string): T | undefined {
  return Object.hasOwn(table, key) ? table[key] : undefined;
}

/** Whether `value` holds itself somewhere inside it. No answer of the wire
 * can; a value built by hand could, and it can be neither copied nor
 * written as text. `above` is what holds `value`. A value that is held in
 * two places and holds nothing above it does not hold itself. */
function holdsItself(value: unknown, above: readonly object[] = []): boolean {
  if (value === null || typeof value !== "object") return false;
  if (above.includes(value)) return true;
  const within = [...above, value];
  return Object.values(value).some((member) => holdsItself(member, within));
}

/** A copy of `value` and of every object and list inside it (the data of
 * an answer: objects, lists and plain values). It is given no value that
 * holds itself ({@link holdsItself}): the one place a caller's own value
 * comes in whole, a record's member, refuses such a value first. */
function copyOf<T>(value: T): T {
  if (Array.isArray(value)) return value.map(copyOf) as unknown as T;
  const record = rawOf(value);
  if (record) return Object.fromEntries(Object.entries(record).map(([key, member]) => [key, copyOf(member)])) as T;
  return value;
}

/** `value`, and every object and list inside it, made unchangeable. */
function frozen<T>(value: T): T {
  if (value !== null && typeof value === "object") {
    Object.freeze(value);
    for (const member of Object.values(value)) frozen(member);
  }
  return value;
}

/**
 * A copy of `value` that cannot be changed, all the way down. The copy is
 * the model's own: what the caller handed in (a record's member, the lists
 * of an answer) is left as it was and stays the caller's to change, and a
 * member that came frozen is copied like any other, so nothing inside what
 * the model keeps can be changed through it.
 */
function frozenCopy<T>(value: T): T {
  return frozen(copyOf(value));
}

/** The reads, the stored choices and the sections this module made. A
 * value that is not in its register was built somewhere else: nothing is
 * changed from it. */
const READS = new WeakSet<object>();
const STORED = new WeakSet<object>();
const SECTIONS = new WeakSet<object>();

// ---------------------------------------------------------------------------
// The stored choices
// ---------------------------------------------------------------------------

/** The member that carries an agent's tool choices: on a create's agent,
 * in an update's `set`, on a plan and on the agent's record. */
export const TOOL_OVERRIDES_MEMBER = "tool_overrides";

/** The kind of unit this console can write a choice for. */
export const TOOL_FAMILY_KIND = "family";

/** What a form chooses for one unit. `inherit` is no stored entry: the
 * agent follows its profile. `disable` is a value no row offers and the
 * gateway takes from nobody (nothing is removed from what a profile gives):
 * a record written by an earlier build may still hold it, and it is read,
 * said and handed back to the profile, never chosen. */
export type ToolChoice = "inherit" | "enable" | "disable";

const STORED_CHOICES: readonly string[] = ["enable", "disable"];

/** An agent's own tool choices as its record holds them. */
export interface ToolOverrides {
  /** A family's id and the choice stored for it (`enable`, `disable`). A
   * family that is not named follows the profile. A text value this
   * console does not know is kept as it is. A family's id may be any
   * text: it is only ever read as this object's own key. */
  families: Record<string, string>;
  /** The single tools added for the agent beyond its profile, by name, in
   * the order of their names. Absent where none is added: the member is
   * written nowhere for an agent that added none, as the gateway writes
   * it. A tool is handed back by leaving its name out. */
  tools?: string[];
  /** What the stored value holds beside the families and the tools (the
   * choices of a kind of unit this console has no rows for). An update
   * replaces the stored value whole, so they are written back as they were
   * read. A guard only: the gateway of this release holds the families and
   * the tools alone, in a record and in a request, and refuses a request
   * with another member. */
  rest: Raw;
}

/** No choice of the agent's own: every unit follows the profile. */
export function noToolOverrides(): ToolOverrides {
  return { families: {}, rest: {} };
}

/** Names in the order of their names, each once. */
function sortedNames(names: Iterable<string>): string[] {
  return [...new Set(names)].sort();
}

/** The tools a value adds, by name; none where the member is absent. */
function addedTools(overrides: Pick<ToolOverrides, "tools">): string[] {
  return overrides.tools ?? [];
}

/** `families` and `rest` with `tools` beside them, where it names any. */
function overridesOf(families: Record<string, string>, tools: Iterable<string>, rest: Raw): ToolOverrides {
  const names = sortedNames(tools);
  return { families, ...(names.length ? { tools: names } : {}), rest };
}

/** What a record's `tool_overrides` came to. */
export type StoredToolOverrides =
  /** The record has no such member: the agent has no choice of its own. */
  | { state: "absent"; overrides: ToolOverrides }
  /** The member, as the record holds it. */
  | { state: "readable"; overrides: ToolOverrides }
  /** The member is there and the console cannot read it. It is not "no
   * choice": nothing is built on it and nothing is sent over it. */
  | { state: "unreadable" };

function madeStored(stored: StoredToolOverrides): StoredToolOverrides {
  const made = frozenCopy(stored);
  STORED.add(made);
  return made;
}

/** A record without the member, and a new agent's: no choice. */
export function noStoredToolOverrides(): StoredToolOverrides {
  return madeStored({ state: "absent", overrides: noToolOverrides() });
}

/**
 * The `tool_overrides` of a record (`meta/identity/get`).
 *
 * Absent (or null) is no choice. A member that is there is read whole or
 * not at all: one that is no object, whose `families` is no object, that
 * holds a family whose choice is no text, whose `tools` is no list of
 * names, or that holds itself, is unreadable. An update
 * replaces the stored value whole, so a member read as less than it holds
 * would be erased by the next save.
 */
export function parseToolOverrides(value: unknown): StoredToolOverrides {
  if (!present(value)) return noStoredToolOverrides();
  const raw = rawOf(value);
  // A member that holds itself is no member of a record: it is not copied.
  if (!raw || holdsItself(raw)) return madeStored({ state: "unreadable" });
  const families: Array<[string, string]> = [];
  if (present(raw.families)) {
    const held = rawOf(raw.families);
    if (!held) return madeStored({ state: "unreadable" });
    for (const [family, choice] of Object.entries(held)) {
      if (typeof choice !== "string" || !choice) return madeStored({ state: "unreadable" });
      // A family that says inherit has no choice of its own.
      if (choice !== "inherit") families.push([family, choice]);
    }
  }
  const tools = present(raw.tools) ? textsOrNull(raw.tools) : [];
  if (!tools) return madeStored({ state: "unreadable" });
  return madeStored({
    state: "readable",
    overrides: overridesOf(
      Object.fromEntries(families),
      tools,
      Object.fromEntries(Object.entries(raw).filter(([key]) => key !== "families" && key !== "tools")),
    ),
  });
}

/** The families that hold a choice. An entry that says inherit holds
 * none, whoever wrote it. */
function chosenFamilies(overrides: ToolOverrides): Array<[string, string]> {
  return Object.entries(overrides.families).filter(([, choice]) => choice !== "inherit");
}

/** Whether the agent has a choice of its own for any unit. */
export function hasToolOverrides(overrides: ToolOverrides): boolean {
  return chosenFamilies(overrides).length > 0 || addedTools(overrides).length > 0 || Object.keys(overrides.rest).length > 0;
}

/** The value of the member as it is written, whole: the families that have
 * a choice, in the order of their ids, and the tools that are added, in the
 * order of their names, beside what was read with them. No entry that says
 * inherit is ever written, and `tools` is written only where it names a
 * tool: the gateway reads a member without it as no tool added, and writes
 * a record that adds none without it. A tool is handed back by a value
 * that does not name it. */
function toolOverridesValue(overrides: ToolOverrides): Raw {
  const families = Object.fromEntries(chosenFamilies(overrides).sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0)));
  const tools = sortedNames(addedTools(overrides));
  return { ...overrides.rest, families, ...(tools.length ? { tools } : {}) };
}

/** What a unit is identified by across the read and a form. */
export function toolUnitKey(unit: Pick<ToolUnit, "kind" | "id">): string {
  return `${unit.kind}:${unit.id}`;
}

/** The choice held for a unit: what is stored for it, or `inherit`. A
 * unit of a kind this console cannot write reads as the gateway says it is
 * stored. */
export function toolChoiceOf(overrides: ToolOverrides, unit: Pick<ToolUnit, "kind" | "id" | "override">): string {
  if (unit.kind !== TOOL_FAMILY_KIND) return unit.override;
  return Object.hasOwn(overrides.families, unit.id) ? overrides.families[unit.id] : "inherit";
}

// ---------------------------------------------------------------------------
// The read
// ---------------------------------------------------------------------------

/** One unit of an agent's tools as the gateway answers it. Every state is
 * a token of the wire; a token this console does not know is kept, and a
 * member the answer leaves out reads `not_known`. */
export interface ToolUnit {
  /** `family`. Advisory: another kind is shown and cannot be changed here. */
  kind: string;
  id: string;
  /** What the shared profile says: `on`, `off` or `not_known`. */
  preset: string;
  /** What is stored for the agent: `inherit`, `enable` or `disable`. */
  override: string;
  /** What the agent's next build would include (`on`, `off`), and what
   * locks it whatever is stored. No lock is said by leaving `lock` out.
   * `lockUnreadable`: the answer says something of a lock that the console
   * cannot read (null included), or says nothing of the next build at all;
   * whether something locks the unit is then not known, which is not the
   * same as no lock. */
  resolved: { state: string; lock?: string; lockUnreadable?: true };
  /** What the agent has now. `source` says where that is known from:
   * `live` (a running agent), `recorded` (the last build's record, with its
   * time) or `none` (no member). */
  active: { state: string; source: string; asOfMs?: number };
  /** Whether the agent can use it now: `yes`, `no` or `not_known`. */
  usable: { state: string; reason?: string };
  /** Whether this caller may store `enable` and `disable` for this agent. */
  switchable: { enable: boolean; disable: boolean; reason?: string };
  /** The grants that come with the unit. None is said by leaving the
   * member out or by an empty list. */
  grants: string[];
  /** The answer says something of grants that the console cannot read
   * (null included): whether the unit comes with one is not known. */
  grantsUnreadable?: true;
  /** The tool names of the unit that a build has: a live agent's, or the
   * last recorded build's of an agent that is not running. */
  tools: string[];
  /** The tools of the unit one by one, as the gateway lists them: what can
   * be added for the agent and handed back. None where the answer lists
   * none. */
  entries: ToolEntry[];
  /** The answer says something of the unit's tools one by one that the
   * console cannot read: they are not shown, and none is changed. */
  entriesUnreadable?: true;
}

/** Whether one thing may be done with a tool, as the gateway answers it,
 * and why not where it may not. Only `true` allows, and an answer that
 * allows and names a reason allows nothing. */
export interface ToolEntryVerdict {
  allowed: boolean;
  /** The reason token, where the answer names one. */
  reason?: string;
}

/** One tool of a unit as the gateway answers it. */
export interface ToolEntry {
  /** The tool's name: what a save names, and a technical detail on the
   * screen. */
  name: string;
  /** The tool as people read it. The gateway's; the name where it gives
   * none. For now the gateway writes the name itself here, and no
   * description: a row then says that text once ({@link ToolEntryShown}). */
  title: string;
  description?: string;
  /** Whether the profile gives the tool: `on`, `off` or `not_known`. */
  profile: string;
  /** What is stored for the agent: `add` (the tool was added for it),
   * `none`, or `not_known` where the answer says something else. */
  stored: "add" | "none" | "not_known";
  /** Whether this caller may add the tool for this agent. */
  add: ToolEntryVerdict;
  /** Whether this caller may hand the tool back. */
  handBack: ToolEntryVerdict;
}

export interface AgentTools {
  /** The profile the units were answered for. */
  profile: string;
  /** The agent the read was asked for. Absent on a read for a profile
   * alone, before there is an agent. It is the call's, never the answer's. */
  agent?: string;
  /** The spec digest of the agent's record the stored choices were read
   * at. Absent on a read for a profile alone. */
  specDigest?: string;
  /** Whether the answer says, in so many words, that this caller may
   * change this agent's tool choices. */
  canChange: boolean;
  /** The kind of the refusal a change would get, where the answer names
   * one the console can read. */
  changeRefusal?: string;
  /** The feature an `unsupported` refusal names, where it names one. */
  changeRefusalFeature?: string;
  /** The answer names a refusal, readable or not. */
  changeRefused: boolean;
  /** The answer listed a unit, or a tool, more than once. The first is
   * kept, and nothing is changed from such an answer. */
  inconsistent: boolean;
  /** Whether the host's access configuration lists anyone who can add a
   * tool: `no` where the answer says that it lists no admin (nobody can add
   * a tool until it does), `yes` where it says that it does, `not_known`
   * where the answer does not say. */
  accessConfigured: "yes" | "no" | "not_known";
  /** What the answer says of removing a tool from what a profile gives:
   * `not_supported`. Absent where the answer does not say. The console
   * offers no removal whatever it says. */
  removal?: string;
  units: ToolUnit[];
}

function textsOrNull(value: unknown): string[] | null {
  if (!Array.isArray(value)) return null;
  return value.every((entry) => typeof entry === "string" && entry.length > 0) ? value as string[] : null;
}

function verdictOf(value: unknown): ToolEntryVerdict {
  const raw = rawOf(value);
  const reason = textOf(raw?.reason);
  // "You may" beside a reason why not is no permission, whether or not the
  // console can read the reason: a member that is there and is no text
  // (a number, an object, an empty text) allows nothing either. JSON's null
  // is no member.
  return { allowed: raw?.allowed === true && !present(raw.reason), ...(reason ? { reason } : {}) };
}

function entryOf(value: unknown): ToolEntry | null {
  const raw = rawOf(value);
  const name = textOf(raw?.name);
  if (!raw || !name) return null;
  const description = textOf(raw.description);
  return {
    name,
    title: textOf(raw.title) ?? name,
    ...(description ? { description } : {}),
    profile: textOf(raw.profile) ?? "not_known",
    stored: raw.stored === "add" ? "add" : present(raw.stored) ? "not_known" : "none",
    add: verdictOf(raw.add),
    handBack: verdictOf(raw.hand_back),
  };
}

function unitOf(value: unknown): ToolUnit | null {
  const raw = rawOf(value);
  const kind = textOf(raw?.kind);
  const id = textOf(raw?.id);
  if (!raw || !kind || !id) return null;
  const resolved = rawOf(raw.resolved);
  const active = rawOf(raw.active);
  const usable = rawOf(raw.usable);
  const switchable = rawOf(raw.switchable);
  const lock = textOf(resolved?.lock);
  // No lock is said by a next build that names none. Anything else that is
  // no lock's name (null too), and no word of the next build at all, is
  // not known.
  const lockUnreadable = resolved ? resolved.lock !== undefined && !lock : true;
  const asOfMs = numberOf(active?.as_of_ms);
  const usableReason = textOf(usable?.reason);
  const switchReason = textOf(switchable?.reason);
  const grants = raw.grants === undefined ? [] : textsOrNull(raw.grants);
  // The tools one by one: none where the answer has no such member, not
  // readable where the member is no list or holds something that is no
  // tool.
  const listed = raw.entries === undefined ? [] : Array.isArray(raw.entries) ? raw.entries.map(entryOf) : null;
  const entries = listed && listed.every((entry) => entry !== null) ? listed as ToolEntry[] : null;
  return {
    kind,
    id,
    preset: textOf(raw.preset) ?? "not_known",
    override: textOf(raw.override) ?? "not_known",
    resolved: {
      state: textOf(resolved?.state) ?? "not_known",
      ...(lock ? { lock } : {}),
      ...(lockUnreadable ? { lockUnreadable: true as const } : {}),
    },
    active: {
      state: textOf(active?.state) ?? "not_known",
      source: textOf(active?.source) ?? "not_known",
      ...(asOfMs !== undefined ? { asOfMs } : {}),
    },
    usable: { state: textOf(usable?.state) ?? "not_known", ...(usableReason ? { reason: usableReason } : {}) },
    // A choice the answer does not offer in so many words is not offered.
    switchable: {
      enable: switchable?.enable === true,
      disable: switchable?.disable === true,
      ...(switchReason ? { reason: switchReason } : {}),
    },
    grants: grants ?? [],
    ...(grants ? {} : { grantsUnreadable: true as const }),
    tools: textsOrNull(raw.tools) ?? [],
    entries: entries ?? [],
    ...(entries ? {} : { entriesUnreadable: true as const }),
  };
}

/**
 * The answer of the read of an agent's tools. `asked` is what the read was
 * asked with, and every caller says it: a read for an agent names it, a
 * read for a profile alone names none (`{}`). It has no default: an answer
 * whose question is not known is never read as a profile's. Null for an
 * answer that lists no units, where `asked` is missing, and where it holds
 * a name that is no name (empty, or no text): it is then no answer of the
 * read ({@link toolsUnreadableWords}).
 */
export function parseAgentTools(value: unknown, asked: { name?: string }): AgentTools | null {
  const raw = rawOf(value);
  const call = rawOf(asked);
  if (!raw || !call || !Array.isArray(raw.units)) return null;
  const agent = textOf(call.name);
  // A name that is there and is no name asks for no profile.
  if (call.name !== undefined && !agent) return null;
  const specDigest = textOf(raw.spec_digest);
  const changeRefusal = textOf(rawOf(raw.change_refusal)?.kind);
  const changeRefusalFeature = textOf(rawOf(raw.change_refusal)?.feature);
  const units: ToolUnit[] = [];
  const seen = new Set<string>();
  const named = new Set<string>();
  const removal = textOf(raw.removal);
  let inconsistent = false;
  for (const entry of raw.units) {
    const unit = unitOf(entry);
    if (!unit) continue;
    const key = toolUnitKey(unit);
    if (seen.has(key)) {
      // The first is kept; which of the two is true the console cannot say.
      inconsistent = true;
      continue;
    }
    seen.add(key);
    // A save names a tool by its name alone: a name the answer lists twice,
    // in one unit or in two, is one the console cannot tell apart.
    const once = unit.entries.filter((entry) => {
      if (named.has(entry.name)) {
        inconsistent = true;
        return false;
      }
      named.add(entry.name);
      return true;
    });
    units.push(once.length === unit.entries.length ? unit : { ...unit, entries: once });
  }
  const tools: AgentTools = frozenCopy({
    profile: textOf(raw.profile) ?? "",
    ...(agent ? { agent } : {}),
    ...(specDigest ? { specDigest } : {}),
    // Only `true` offers a change.
    canChange: raw.can_change === true,
    ...(changeRefusal ? { changeRefusal } : {}),
    ...(changeRefusalFeature ? { changeRefusalFeature } : {}),
    changeRefused: present(raw.change_refusal),
    inconsistent,
    // Only the answer's own word says either: a member that is left out,
    // or is no yes or no, is not known.
    accessConfigured: raw.access_configured === true ? "yes" : raw.access_configured === false ? "no" : "not_known",
    ...(removal ? { removal } : {}),
    units,
  });
  READS.add(tools);
  return tools;
}

/** What the section says where the read gave no answer the console can
 * read. */
export function toolsUnreadableWords(asked: { name?: string }): string {
  return asked.name ? "This agent's tools could not be read." : "The profile's tools could not be read.";
}

// ---------------------------------------------------------------------------
// The section: whether anything may be changed from it
// ---------------------------------------------------------------------------

/** Why a section is read-only. */
export type ToolsReadOnlyCause =
  /** The answer does not say that this caller may change the tools. */
  | "caller"
  /** The answer says that the caller may, and names a refusal. */
  | "contradictory_answer"
  /** The answer lists a unit more than once. */
  | "read_inconsistent"
  /** The record's member is there and cannot be read. */
  | "stored_unreadable"
  /** The read and the record the form holds are not of one revision of
   * the agent, or the console cannot tell whether they are. */
  | "not_one_revision"
  /** The read and the record do not agree on what is stored. */
  | "sources_disagree"
  /** The read, the record or the section itself was not made by this
   * module. */
  | "unverified";

export type ToolsSectionState =
  /** The caller may change the agent's tool choices, and the console can
   * rely on what it read: the rows offer what the gateway offers. */
  | { mode: "editable" }
  /** Nothing may be changed: every row is read-only, the reset is absent,
   * no member is built, and the section says why. `refusal` is the kind
   * the read gave, where it gave one. One such section offers one thing,
   * a reset that goes with a move ({@link toolsResetGoesWithMove}).
   * `saysNobodyCanAdd`: `why` already holds the sentence that no
   * administrator is listed ({@link TOOLS_NOBODY_CAN_ADD}), so the page
   * does not say it a second time ({@link toolsPageStatements}). */
  | { mode: "read_only"; cause: ToolsReadOnlyCause; why: string; refusal?: string; saysNobodyCanAdd?: true };

/** The read of an agent's tools, the stored choices of its record, and
 * what the two together allow. Every row, choice and request of the
 * section is made from this one value. Only {@link toolsSection} makes
 * one that may be changed, and it cannot be changed after it is made. */
export interface ToolsSection {
  tools: AgentTools;
  stored: StoredToolOverrides;
  state: ToolsSectionState;
  /** The spec digest of the record the section was made on, where it was
   * made for an agent and handed one ({@link toolsSectionOfRecord}). */
  recordDigest?: string;
  /** The profile that record holds, where the section was handed it. A
   * read made on another profile shows the agent as a move would leave it
   * ({@link toolsResetGoesWithMove}). */
  recordProfile?: string;
}

const REFUSAL_SENTENCES: Readonly<Record<string, string>> = {
  // `access_denied` is not here: what it says depends on what the page
  // says of the host's access configuration ({@link deniedWords}).
  change_denied: "The host's rules do not allow tool choices for this agent. They are shown as they are.",
  // An agent of the host's configuration carries no tool choice of its own.
  owner_read_only: "This agent is declared in its host's configuration. That declaration decides its tools, and tool choices cannot be set for this agent on its own.",
  read_only: "This console is read-only. The tools are shown as they are.",
  candidate_launch: "This is a trial launch of the team, and a trial launch changes nothing.",
  // No sentence for `approval_unavailable`, on purpose: the section then
  // says the plain sentence below. The read's refusal carries the kind and
  // no member, and a gateway gives that kind in two cases the read does
  // not tell apart: it holds no change of tools for a person it judges by
  // their own right (an administrator's request is then sent for
  // approval), and its rule names no one person to approve, where nobody's
  // request is sent for approval. A sentence that said whose request is
  // would be untrue in one of them. A refused save names its member, and
  // has its own sentences ({@link toolsChangeNotHeld}).
};

const PLAIN_REFUSAL_SENTENCE = "This agent's tool choices cannot be changed here. They are shown as they are.";

/** The same refusals on a read for a profile alone: there is no agent. */
const NEW_AGENT_REFUSAL_SENTENCES: Readonly<Record<string, string>> = {
  change_denied: "The host's rules do not allow tool choices for a new agent. The profile's tools are shown as they are.",
  read_only: "This console is read-only. The tools are shown as they are.",
  candidate_launch: "This is a trial launch of the team, and a trial launch changes nothing.",
  // No sentence for `approval_unavailable` here either, for the reason
  // given above: the plain sentence below.
};

const NEW_AGENT_PLAIN_REFUSAL_SENTENCE = "Tool choices cannot be made for a new agent here. The profile's tools are shown as they are.";

/** The refusal kind that names a feature. The feature is a reason token of
 * the gateway's closed set, and is said in that token's one sentence
 * (lib/network.ts), followed by what the section does with it. A sentence
 * says what is and no more: of an agent its host's configuration places on
 * another host, or binds to a runtime outside this one, nothing of whether
 * or when such an agent could carry tool choices. A feature outside the set
 * has the plain sentence. No new agent is placed through the console's
 * form, so a read for a profile alone has no sentence for a placed agent. */
const UNSUPPORTED_KIND = "unsupported";
const PLACED_AGENT_FEATURE = "tool_overrides_of_a_placed_agent";
const SHOWN_AS_THEY_ARE = "The tools are shown as they are.";
const PROFILE_SHOWN_AS_IT_IS = "The profile's tools are shown as they are.";

/** The refusal kind of a caller the gateway takes no tool choices from. */
const ACCESS_DENIED_KIND = "access_denied";

/** The reason token of a host that lists no admin. */
const NO_ACCESS_CONFIGURATION: ToolReasonToken = "no_access_configuration";

/** What the page says where the answer says that the host lists no admin:
 * the gateway's reason for it, in its one sentence. */
export const TOOLS_NOBODY_CAN_ADD = toolReasonSentence(NO_ACCESS_CONFIGURATION);

/** What the page said of the host's access configuration, as a sentence
 * about a refused caller takes it: `yes` (it lists someone who can add a
 * tool), `no` (it lists no admin: nobody can), `not_known` (the page did
 * not say). Undefined where no page was read. */
export type ToolsAccessSaid = AgentTools["accessConfigured"];

/**
 * What a caller who is refused is told: `lead` says that this caller may
 * not, and what follows depends on what the page says of the host. Only a
 * page that says that the host lists an admin lets the sentence say that
 * someone else can (`promise`). Where it says that the host lists none,
 * who cannot is everybody, and the sentence says that. Where it does not
 * say, or no page was read, the sentence stops at the caller: it promises
 * nobody.
 */
function accessRefusedWords(lead: string, promise: string, access: ToolsAccessSaid | undefined): string {
  if (access === "no") return `${lead} ${TOOLS_NOBODY_CAN_ADD}`;
  return access === "yes" ? `${lead} ${promise}` : lead;
}

/** The section's sentence for a caller the gateway takes no tool choices
 * from, for an agent and for a new agent. */
function deniedWords(agent: boolean, access: ToolsAccessSaid): string {
  return agent
    ? accessRefusedWords("You can see this agent's tools but not change them.", "Only someone the host's access settings allow to change this agent's tools can.", access)
    : accessRefusedWords("You can see the profile's tools but not choose them for a new agent.", "Only someone the host's access settings allow to choose a new agent's tools can.", access);
}

/** A feature of the closed set in the section's words; undefined for any
 * other. */
function unsupportedWords(feature: string | undefined, agent: boolean): string | undefined {
  const token = toolReasonTokenOf(feature);
  if (!token || (token === PLACED_AGENT_FEATURE && !agent)) return undefined;
  return `${toolReasonSentence(token)} ${agent ? SHOWN_AS_THEY_ARE : PROFILE_SHOWN_AS_IT_IS}`;
}

const READ_ONLY_SENTENCES: Readonly<Record<Exclude<ToolsReadOnlyCause, "caller" | "contradictory_answer" | "not_one_revision" | "unverified">, string>> = {
  read_inconsistent: "The gateway's answer lists one tool twice, so nothing is changed from it. The tools are shown as it first lists them.",
  stored_unreadable: "This agent's stored tool choices could not be read; they are left as they are.",
  sources_disagree: "The agent's record and the gateway's answer do not agree on this agent's stored tool choices. Nothing is changed until they agree: read the agent again.",
};

/** The read's digest and the record's are both known, and differ. */
const NOT_ONE_REVISION_SENTENCE = "The agent's record and its tools were not read at the same revision of the agent. Nothing is changed until they are: read the agent again.";
/** One of the two digests is not known. */
const REVISION_NOT_KNOWN_SENTENCE = "The console cannot tell whether the agent's record and its tools were read at the same revision of the agent, so nothing is changed from them. Read the agent again.";

/** The state of anything this module did not make. */
const UNVERIFIED: ToolsSectionState = Object.freeze({
  mode: "read_only",
  cause: "unverified",
  why: "The console cannot tell where this section's answers came from, so nothing is changed from it.",
});

function sectionState(tools: AgentTools, stored: StoredToolOverrides, recordDigest: unknown): ToolsSectionState {
  const agent = tools.agent !== undefined;
  const sentences = agent ? REFUSAL_SENTENCES : NEW_AGENT_REFUSAL_SENTENCES;
  // The sentence of the refusal's kind; for the kind that names a feature,
  // the sentence of that feature.
  const refusalWords = (): string | undefined => {
    if (!tools.changeRefusal) return undefined;
    if (tools.changeRefusal === UNSUPPORTED_KIND) return unsupportedWords(tools.changeRefusalFeature, agent);
    // A caller who is refused: what else the sentence says is the page's.
    if (tools.changeRefusal === ACCESS_DENIED_KIND) return deniedWords(agent, tools.accessConfigured);
    return wordsOf(sentences, tools.changeRefusal);
  };
  // Whether those words hold the sentence that no administrator is listed:
  // a refused caller on a page that says the host lists none
  // ({@link accessRefusedWords}), and a refusal whose feature is that very
  // reason ({@link unsupportedWords}). Decided from the answer's members,
  // as the words are, and not read back from the words.
  const saysNobodyCanAdd = tools.changeRefusal === ACCESS_DENIED_KIND
    ? tools.accessConfigured === "no"
    : tools.changeRefusal === UNSUPPORTED_KIND && toolReasonTokenOf(tools.changeRefusalFeature) === NO_ACCESS_CONFIGURATION;
  const refused = (cause: "caller" | "contradictory_answer"): ToolsSectionState => ({
    mode: "read_only",
    cause,
    why: refusalWords() ?? (agent ? PLAIN_REFUSAL_SENTENCE : NEW_AGENT_PLAIN_REFUSAL_SENTENCE),
    ...(tools.changeRefusal ? { refusal: tools.changeRefusal } : {}),
    ...(saysNobodyCanAdd ? { saysNobodyCanAdd: true as const } : {}),
  });
  // The caller's own standing first: it is the gateway's answer, and
  // nothing else stands in for it.
  if (!tools.canChange) return refused("caller");
  // "You may" beside "you are refused" is no permission.
  if (tools.changeRefused) return refused("contradictory_answer");
  return notReliedOn(tools, stored, recordDigest) ?? { mode: "editable" };
}

/** Why the console cannot rely on a read and a record for a change, as
 * the section's state; null where it can. Asked after the caller's own
 * standing, which it never stands in for. */
function notReliedOn(tools: AgentTools, stored: StoredToolOverrides, recordDigest: unknown): ToolsSectionState | null {
  const closed = (cause: keyof typeof READ_ONLY_SENTENCES): ToolsSectionState => ({ mode: "read_only", cause, why: READ_ONLY_SENTENCES[cause] });
  if (tools.inconsistent) return closed("read_inconsistent");
  if (stored.state === "unreadable") return closed("stored_unreadable");
  // An update replaces the stored value whole, built from the record. What
  // the read says is stored must be what the record holds before anything
  // is written over it. A new agent has no record to agree with.
  if (tools.agent !== undefined) {
    // First that the two are of one revision of the agent: the read carries
    // the digest of the record its stored choices were read at, and it must
    // be the digest of the record the form holds. Where either is not
    // known the check cannot be made, and nothing is changed. It stands
    // before the comparison of the choices, which it explains, and catches
    // what that comparison cannot: a change of the agent between the two
    // reads that left every choice as it was.
    const heldAt = textOf(recordDigest);
    if (!tools.specDigest || !heldAt) return { mode: "read_only", cause: "not_one_revision", why: REVISION_NOT_KNOWN_SENTENCE };
    if (tools.specDigest !== heldAt) return { mode: "read_only", cause: "not_one_revision", why: NOT_ONE_REVISION_SENTENCE };
    const held = stored.overrides;
    if (tools.units.some((unit) => unit.kind === TOOL_FAMILY_KIND && unit.override !== toolChoiceOf(held, unit))) return closed("sources_disagree");
    // The same of the tools one by one: what the read says is added must be
    // what the record holds. A tool whose stored state the console cannot
    // read is not known to agree, and takes no change of its own
    // ({@link toolEntryControl}).
    const added = addedTools(held);
    if (tools.units.some((unit) => unit.entries.some((entry) => entry.stored !== "not_known" && (entry.stored === "add") !== added.includes(entry.name)))) return closed("sources_disagree");
  }
  return null;
}

/**
 * The section over a read and the agent's record (for a new agent,
 * {@link noStoredToolOverrides}). Whether anything may be changed is
 * decided here, once: by the read's `can_change` and by whether the
 * console can rely on what it read. No role, no flag of another read and
 * no default of the console stands in for either. A read or a record that
 * {@link parseAgentTools} and {@link parseToolOverrides} did not make
 * gives a section that is read-only.
 *
 * `recordDigest` is the spec digest of the record the stored choices were
 * taken from (`meta/identity/get`), the one the form's update is sent at.
 * A read for an agent is checked against it: the section may be changed
 * only where the read carries that same digest. A read for a profile
 * alone has no record, and the arguments are not read.
 *
 * `recordProfile` is the profile that record holds. Whether anything may
 * be changed does not depend on it. It tells the section whether its read
 * shows the agent as it is or on another profile, as a move would leave
 * it, which decides one thing only ({@link toolsResetGoesWithMove}).
 */
export function toolsSection(tools: AgentTools, stored: StoredToolOverrides, recordDigest?: string, recordProfile?: string): ToolsSection {
  const verified = READS.has(tools) && STORED.has(stored);
  // The read and the record are the model's own frozen copies already, and
  // are kept as they are: the section is the three of them, fixed, with
  // the digest and the profile of the record it was made on.
  const madeOn = tools.agent !== undefined ? textOf(recordDigest) : undefined;
  const madeOf = tools.agent !== undefined ? textOf(recordProfile) : undefined;
  const section: ToolsSection = Object.freeze({
    tools,
    stored,
    state: verified ? Object.freeze(sectionState(tools, stored, recordDigest)) : UNVERIFIED,
    ...(madeOn ? { recordDigest: madeOn } : {}),
    ...(madeOf ? { recordProfile: madeOf } : {}),
  });
  SECTIONS.add(section);
  return section;
}

/**
 * Whether a section was made on the record whose spec digest is `digest`:
 * the record a form holds. A form judges its choices only in a section of
 * the record it holds. A section whose read was begun on the record the
 * form held before (the agent was read again while the tools were being
 * read) is not one, whenever its answer comes. A section made on no
 * digest, a new agent's, and a value {@link toolsSection} did not make are
 * of no record.
 */
export function toolsSectionOfRecord(section: ToolsSection, digest: string | undefined): boolean {
  return SECTIONS.has(section) && Boolean(section.recordDigest) && section.recordDigest === digest;
}

/** The state of a section: its own where {@link toolsSection} made it,
 * read-only for a value built anywhere else, whatever it says of itself.
 * Every rule of this file reads the state through here. */
function stateOf(section: ToolsSection): ToolsSectionState {
  return SECTIONS.has(section) ? section.state : UNVERIFIED;
}

function editable(section: ToolsSection): boolean {
  return stateOf(section).mode === "editable";
}

/** Whether the section speaks of an agent that exists. */
function hasAgent(section: ToolsSection): boolean {
  return section.tools.agent !== undefined;
}

/** The build a choice reaches: an agent's next one, a new agent's first. */
function buildWord(section: ToolsSection): "next" | "first" {
  return hasAgent(section) ? "next" : "first";
}

/** The refusal kind of a class of change the host's rules do not admit. */
const CHANGE_DENIED_KIND = "change_denied";

/**
 * Whether a reset, and nothing else, may be sent from a section that is
 * read-only: the one thing such a section offers.
 *
 * The section shows the agent on another profile than its record's (the
 * form holds a move), and the gateway's answer for the agent on that
 * profile is that the host's rules allow no tool choices for it there. A
 * move that keeps the choices the record holds is then refused, for it
 * would carry them. A reset carries nothing: the gateway asks a reset for
 * the agent as it is, not as the move leaves it, so the move and the reset
 * can be one save. Whether the rules admit the reset for the agent as it
 * is is not known from this read; the gateway says it, before the save
 * (the form asks what the rules give the whole save) and at it.
 *
 * So: a section the model made, of an agent, whose read is of another
 * profile than the record's; read-only by the caller's standing with the
 * refusal of the rules, and by nothing else; where the console can rely
 * on the read and the record as it must for any change (the read lists no
 * unit twice, the record is readable, the two are of one revision and
 * agree on what is stored); and the record holds a choice to reset. Every
 * other section that is read-only offers nothing.
 */
export function toolsResetGoesWithMove(section: ToolsSection): boolean {
  if (!SECTIONS.has(section) || !hasAgent(section)) return false;
  if (!section.recordProfile || section.tools.profile === section.recordProfile) return false;
  const state = section.state;
  if (state.mode !== "read_only" || state.cause !== "caller" || state.refusal !== CHANGE_DENIED_KIND) return false;
  if (notReliedOn(section.tools, section.stored, section.recordDigest)) return false;
  return hasToolOverrides(heldOf(section)) && storedToolsMayBeHandedBack(section);
}

/** Whether the section shows the agent on the profile its record holds (or
 * was not told another): a save from it does not move the agent, and the
 * gateway then carries a choice written as the record holds it, without
 * judging it or leaving it out. In a section of the agent on another
 * profile (a move) every choice the save names is judged on that profile. */
function carriesWhatIsStored(section: ToolsSection): boolean {
  return hasAgent(section) && (!section.recordProfile || section.tools.profile === section.recordProfile);
}

/** Whether a form's choices may be reset from the section: it may be
 * changed, or the reset goes with a move. */
function resetMayBeMade(section: ToolsSection): boolean {
  return (editable(section) && storedToolsMayBeHandedBack(section)) || toolsResetGoesWithMove(section);
}

/** Whether every tool the record adds is one the gateway lets this caller
 * hand back: a reset hands each of them back, and is no way around a
 * hand-back the gateway does not offer, nor around a tool whose stored
 * state the console cannot read, nor around one the host no longer lists.
 * A record that adds none has nothing to ask. */
function storedToolsMayBeHandedBack(section: ToolsSection): boolean {
  return addedTools(heldOf(section)).every((name) => {
    const entry = entryNamed(section, name);
    return entry !== undefined && entryAnswerAllows(section, entry, "hand_back");
  });
}

/** What a section says where {@link toolsResetGoesWithMove}, before the
 * reset is made: what it is for. No promise that the reset is admitted. */
export const TOOLS_RESET_WITH_MOVE = "This agent has tool choices of its own. The host's rules do not allow tool choices for it on the profile chosen in this form, so a move that keeps them is refused. Reset them to send the reset in the same save as the move.";

/** What it says once the form holds that reset: that it goes with the
 * move, and where the answer of the host's rules for the two is shown. */
export const TOOLS_RESET_WITH_MOVE_CHOSEN = "The reset is in this form and is sent in the same save as the move. The host's rules decide it for the agent as it is now: the Profile field says what they give the move and the reset together.";

/** Whether a form holds the reset that goes with a move: it then offers to
 * take it back ({@link toolDraftOf} is the form without it). */
export function toolsResetChosenWithMove(section: ToolsSection, draft: ToolOverrides): boolean {
  return toolsResetGoesWithMove(section) && !hasToolOverrides(draft);
}

// ---------------------------------------------------------------------------
// A form's choices
// ---------------------------------------------------------------------------

/** What a form starts from: the choices the record holds. A record whose
 * choices cannot be read gives a form nothing to start from (and the
 * section is then read-only). */
export function toolDraftOf(section: ToolsSection): ToolOverrides {
  if (section.stored.state === "unreadable") return noToolOverrides();
  const { families, rest } = section.stored.overrides;
  return overridesOf({ ...families }, addedTools(section.stored.overrides), { ...rest });
}

/**
 * The form's choices with `choice` made for a unit. Only a choice the
 * unit's row offers is taken ({@link toolChoiceOptions}): in a section
 * that is read-only, for a choice the gateway does not offer, for an
 * enable of team management or of shared work items, for messaging and
 * for a unit of a kind the console cannot write, the choices come back as
 * they were given.
 */
export function withToolChoice(section: ToolsSection, draft: ToolOverrides, unit: ToolUnit, choice: ToolChoice): ToolOverrides {
  const option = toolChoiceOptions(section, unit).find((entry) => entry.value === choice);
  if (!option?.offered) return draft;
  const families = Object.entries(draft.families).filter(([family]) => family !== unit.id);
  if (choice !== "inherit") families.push([unit.id, choice]);
  return overridesOf(Object.fromEntries(families), addedTools(draft), draft.rest);
}

/** Whether the reset is offered: in a section that may be changed, or one
 * whose reset goes with a move ({@link toolsResetGoesWithMove}), for a
 * form that holds a choice of the agent's own. */
export function toolsResetOffered(section: ToolsSection, draft: ToolOverrides): boolean {
  return resetMayBeMade(section) && hasToolOverrides(draft);
}

/** Reset to profile defaults: no choice of the agent's own is left, of any
 * kind. The shared profile is not part of this value and is not touched.
 * Where the reset is not offered the choices come back as they were. */
export function withoutToolChoices(section: ToolsSection, draft: ToolOverrides): ToolOverrides {
  return toolsResetOffered(section, draft) ? noToolOverrides() : draft;
}

/** Whether a form's choice for a unit is another than the stored one: it
 * is then not saved, and nothing of it has happened. */
export function toolChoiceUnsaved(section: ToolsSection, draft: ToolOverrides, unit: Pick<ToolUnit, "kind" | "id" | "override">): boolean {
  if (section.stored.state === "unreadable") return false;
  return toolChoiceOf(section.stored.overrides, unit) !== toolChoiceOf(draft, unit);
}

/** What a row says of a choice that is the form's alone: `choice`, held
 * for its unit. In a section that may be changed it waits for the form to
 * be sent. In a section that is read-only (the tools were read again
 * since the choice was made) the row shows no choice: the note names the
 * one the form holds, and says that it cannot be sent and why, never that
 * it waits for a save. The one thing a read-only section sends is the
 * reset that goes with a move ({@link toolsResetGoesWithMove}): where
 * `draft`, the form's choices, is that reset, the row's choice waits for
 * the save as in a section that may be changed. */
export function toolChoiceUnsavedNote(section: ToolsSection, choice: string, draft?: ToolOverrides): string {
  const agent = hasAgent(section);
  const state = stateOf(section);
  if (state.mode !== "editable" && !(draft && isReset(section, draft))) {
    return `The choice made in this form (${choiceWords(choice)}) cannot be ${agent ? "saved" : "sent with the create"}. ${state.why}`;
  }
  return agent
    ? "Not saved yet. Nothing changes until you save, and the state shown here is the agent's as it was read."
    : "Not created yet. Your choice is sent when you create the agent; the state shown here is the profile's.";
}

/** A choice in words, inside a sentence. */
function choiceWords(choice: string): string {
  if (choice === "inherit") return "as the profile says";
  return STORED_CHOICES.includes(choice) ? choice : plainWords(choice);
}

// ---------------------------------------------------------------------------
// The tools one by one: add, and hand back
// ---------------------------------------------------------------------------
//
// A single tool the host makes available can be added for one agent beyond
// its profile, and a tool that was added can be handed back. Nothing can be
// removed: a tool the profile gives has no control here, and no value of a
// save takes one away. Whether a tool may be added or handed back is the
// gateway's answer, tool by tool; the console only withholds more (a
// section that is read-only, a tool whose stored state it cannot read).

/** The two things that can be done with a tool. */
export type ToolEntryAction = "add" | "hand_back";

/** The tool of the section's read that goes by `name`. */
function entryNamed(section: ToolsSection, name: string): ToolEntry | undefined {
  for (const unit of section.tools.units) {
    const found = unit.entries.find((entry) => entry.name === name);
    if (found) return found;
  }
  return undefined;
}

/**
 * Whether the read's answer lets this caller do `action` with a tool,
 * whatever the section's state: the one reading of an entry that every
 * control and the reset go through. A tool whose stored state the console
 * cannot read takes no change. Neither an add nor a hand-back is allowed
 * by an entry while the page says that the host lists no admin: there the
 * page says that nobody can add or hand back, and "you may" beside "nobody
 * can" is no permission, as "you may" beside a reason why not is none.
 */
function entryAnswerAllows(section: ToolsSection, entry: ToolEntry, action: ToolEntryAction): boolean {
  if (entry.stored === "not_known") return false;
  if (section.tools.accessConfigured === "no") return false;
  return action === "hand_back" ? entry.handBack.allowed : entry.add.allowed;
}

/** Whether the gateway lets this caller do `action` with a tool, in a
 * section that may be changed. */
function entryAllows(section: ToolsSection, entry: ToolEntry, action: ToolEntryAction): boolean {
  return editable(section) && entryAnswerAllows(section, entry, action);
}

/** Whether a form holds a tool as added. */
export function toolAddedIn(draft: ToolOverrides, entry: Pick<ToolEntry, "name">): boolean {
  return addedTools(draft).includes(entry.name);
}

/**
 * The form's choices with a tool added. Only an add its row offers is
 * taken: in a section that may be changed, for a tool of the section's own
 * read that the gateway says this caller may add. One more is taken
 * everywhere: a tool the record adds and the form handed back is put back,
 * which is the form taking its own change back. Anything else leaves the
 * choices as they were given.
 */
export function withToolAdded(section: ToolsSection, draft: ToolOverrides, entry: Pick<ToolEntry, "name">): ToolOverrides {
  const own = entryNamed(section, entry.name);
  if (!own || toolAddedIn(draft, own)) return draft;
  const held = addedTools(heldOf(section)).includes(own.name);
  if (!held && !entryAllows(section, own, "add")) return draft;
  return overridesOf(draft.families, [...addedTools(draft), own.name], draft.rest);
}

/**
 * The form's choices with a tool handed back: its name is left out. Only a
 * hand-back its row offers is taken, as for an add; and a tool the form
 * itself added, which the record does not hold, is always taken out again.
 */
export function withToolHandedBack(section: ToolsSection, draft: ToolOverrides, entry: Pick<ToolEntry, "name">): ToolOverrides {
  const own = entryNamed(section, entry.name);
  if (!own || !toolAddedIn(draft, own)) return draft;
  const held = addedTools(heldOf(section)).includes(own.name);
  if (held && !entryAllows(section, own, "hand_back")) return draft;
  return overridesOf(draft.families, addedTools(draft).filter((name) => name !== own.name), draft.rest);
}

/**
 * The tools of a form whose state is another than the record's and that
 * their row does not offer: a tool added that the gateway does not let
 * this caller add, a tool handed back that it does not let this caller
 * hand back, a tool the read does not list, and every changed tool of a
 * section that is read-only. A form that went through {@link withToolAdded}
 * and {@link withToolHandedBack} names none. A form built by hand may, and
 * no member is built from it. The reset's form names none.
 */
export function toolsNotOffered(section: ToolsSection, draft: ToolOverrides): string[] {
  if (isReset(section, draft)) return [];
  const held = addedTools(heldOf(section));
  const now = addedTools(draft);
  return sortedNames([...held, ...now]).filter((name) => {
    if (held.includes(name) === now.includes(name)) return false;
    const entry = entryNamed(section, name);
    return !(entry && entryAllows(section, entry, now.includes(name) ? "add" : "hand_back"));
  });
}

/** The tools the record adds that the read does not list: the host does
 * not list them now, so they have no row, and none can be handed back
 * here one by one. */
export function toolsAddedNotListed(section: ToolsSection): string[] {
  return addedTools(heldOf(section)).filter((name) => !entryNamed(section, name));
}

/** What the section says of {@link toolsAddedNotListed}; null where the
 * read lists every tool the record adds. */
export function toolsAddedNotListedWords(section: ToolsSection): string | null {
  const names = toolsAddedNotListed(section);
  if (names.length === 0) return null;
  return `This agent's record adds ${names.length === 1 ? "a tool" : "tools"} this host does not list now: ${listed(names)}. ${names.length === 1 ? "It has" : "They have"} no row here.`;
}

/** What a unit's row says where the answer says something of its tools
 * one by one that the console cannot read. */
export const TOOL_ENTRIES_UNREADABLE = "The tools of this family could not be read one by one.";

/** The line that opens a unit's tools one by one: how many there are, and
 * how many of them the form holds as added. */
export function toolEntriesSummary(draft: ToolOverrides, unit: Pick<ToolUnit, "entries">): string {
  const count = unit.entries.length;
  const added = unit.entries.filter((entry) => toolAddedIn(draft, entry)).length;
  return `${count === 1 ? "1 tool" : `${count} tools`} one by one${added ? `, ${added} added` : ""}`;
}

/** What a row says of a reason outside the gateway's closed set: one fixed
 * sentence. The token's own words are the wire's to choose, and are not
 * said; the token stays a detail of the row. */
export const TOOL_REASON_UNKNOWN = "The host gives a reason this console has no words for.";

/** A reason token in one sentence: the gateway's closed set has one
 * sentence each (lib/network.ts), and a token outside it the one sentence
 * that says so. */
export function toolEntryReasonWords(reason: string): string {
  const token = toolReasonTokenOf(reason);
  return token ? toolReasonSentence(token) : TOOL_REASON_UNKNOWN;
}

/** What an entry's `access_denied` says where the page names none of the
 * three whole-caller causes: that the tools cannot be changed in this
 * form, and no cause. */
export const TOOL_ENTRY_DENIED_NO_CAUSE = "This agent's tools cannot be changed here.";
export const TOOL_ENTRY_DENIED_NO_CAUSE_NEW = "Tools cannot be chosen for the new agent here.";

/**
 * The sentence of an entry whose reason is `access_denied`. That token is
 * the gateway's one word for every whole-caller reason without a token of
 * its own, and the PAGE says which it is (its change refusal's kind): the
 * surface refuses the caller (`access_denied`: the token's own sentence),
 * the host's identity policy gives the caller no tool choices
 * (`change_denied`), or the agent is one its host configures
 * (`owner_read_only`). The sentence is taken from that kind and never from
 * the token: only the first is about the caller's access. A page that
 * names none of the three says no cause.
 */
export function toolEntryAccessDeniedWords(section: ToolsSection): string {
  const agent = hasAgent(section);
  switch (section.tools.changeRefusal) {
    case ACCESS_DENIED_KIND:
      return toolReasonSentence("access_denied");
    case CHANGE_DENIED_KIND:
      return agent ? "The host's rules do not allow tool choices for this agent." : "The host's rules do not allow tool choices for a new agent.";
    case "owner_read_only":
      return "This agent is declared in its host's configuration, and that declaration decides its tools.";
    default:
      return agent ? TOOL_ENTRY_DENIED_NO_CAUSE : TOOL_ENTRY_DENIED_NO_CAUSE_NEW;
  }
}

/** What a tool's row says of one of the two things: whether it may be
 * done and, where not, why. */
export interface ToolEntryVerdictShown {
  action: ToolEntryAction;
  allowed: boolean;
  /** One sentence: that it may be done, or why it may not. */
  sentence: string;
  /** The reason token, for a tooltip and the technical details. */
  reason?: string;
}

/** The one control of a tool's row. `undo` says that it takes back a
 * change the form itself holds, which no answer of the gateway is asked
 * for. */
export interface ToolEntryControl {
  action: ToolEntryAction;
  label: string;
  undo: boolean;
}

/** The mark of a tool's row. */
export type ToolEntryMark = "added" | "adding" | "handing_back" | "from_profile" | "not_added" | "not_known";

export interface ToolEntryShown {
  /** The tool as people read it: it leads the row. */
  title: string;
  /** The tool's name: what a save names, and the row's key. */
  name: string;
  /** The name as the row's detail line, under the title: absent where the
   * title is the name itself, so that the row says the one text once. */
  nameDetail?: string;
  description?: string;
  mark: ToolEntryMark;
  label: string;
  tone: NoticeTone;
  /** Whether the profile gives the tool, and whether an add is stored. */
  lines: string[];
  /** Add, then hand back: each allowed or not, with the reason. */
  verdicts: ToolEntryVerdictShown[];
  /** Absent where the row offers nothing. There is no control that
   * removes a tool. */
  control?: ToolEntryControl;
  /** What the row says of a change that is the form's alone. */
  unsaved?: string;
}

const ENTRY_MARK_WORDS: Readonly<Record<ToolEntryMark, { label: string; tone: NoticeTone }>> = {
  added: { label: "Added", tone: "ok" },
  adding: { label: "To be added", tone: "warn" },
  handing_back: { label: "To be handed back", tone: "warn" },
  from_profile: { label: "From the profile", tone: "neutral" },
  not_added: { label: "Not added", tone: "neutral" },
  not_known: { label: "Not known", tone: "neutral" },
};

function entryProfileWords(profile: string): string {
  if (profile === "on") return "The profile gives it.";
  if (profile === "off") return "The profile does not give it.";
  return "Whether the profile gives it is not known.";
}

function entryStoredWords(section: ToolsSection, entry: ToolEntry): string {
  if (!hasAgent(section)) return "Nothing is added for a new agent yet.";
  if (entry.stored === "add") return "Added for this agent.";
  if (entry.stored === "none") return "Not added for this agent.";
  return "Whether it is added for this agent is not known.";
}

function entryVerdictShown(section: ToolsSection, action: ToolEntryAction, entry: ToolEntry): ToolEntryVerdictShown {
  const verdict = action === "add" ? entry.add : entry.handBack;
  const lead = action === "add" ? "Add" : "Hand back";
  // A reason the gateway names is said first, on every row: where the
  // launch or the surface refuses the caller, each tool carries that reason
  // on both verdicts, added or not.
  // `access_denied` is said by what the page says of the change, not by the token.
  if (!verdict.allowed && verdict.reason === "access_denied") return { action, allowed: false, sentence: `${lead}: not allowed. ${toolEntryAccessDeniedWords(section)}`, reason: verdict.reason };
  if (!verdict.allowed && verdict.reason) return { action, allowed: false, sentence: `${lead}: not allowed. ${toolEntryReasonWords(verdict.reason)}`, reason: verdict.reason };
  // A tool that is not added has nothing to hand back, by the answer's own
  // word of what is stored. The gateway's verdict on a hand-back speaks of
  // the caller's right and is `allowed` for such a tool too: "allowed"
  // would be said of nothing, so what is stored is said before the verdict.
  if (action === "hand_back" && entry.stored === "none") return { action, allowed: false, sentence: "Hand back: nothing is added to hand back." };
  // What the entry allows while the page says that nobody can add or hand
  // back: the page's word stands, and the row says it. No reason token is
  // given with it: the entry carried none, and the row's detail shows only
  // a token the gateway sent.
  if (verdict.allowed && section.tools.accessConfigured === "no") {
    return { action, allowed: false, sentence: `${lead}: not allowed. ${TOOLS_NOBODY_CAN_ADD}` };
  }
  if (verdict.allowed) return { action, allowed: true, sentence: `${lead}: allowed.` };
  // Not allowed, and the answer names no reason: so it answers an add of a
  // tool the record already holds, and of one whose family the agent
  // enables. The row says no reason then, the answer's or the console's:
  // not the sentence of a reason it has no words for, and no line of its
  // own.
  return { action, allowed: false, sentence: `${lead}: not allowed.` };
}

/**
 * What a tool's row shows: its title, whether the profile gives it,
 * whether an add is stored for the agent, whether it may be added and
 * handed back (with the reason where not), and the one control the row
 * offers, if any. `draft` is the form's choices. The verdicts are the
 * read's, whatever the form holds; the mark and the control follow the
 * form, and a change that is the form's alone is said as not saved.
 */
export function toolEntryShown(section: ToolsSection, draft: ToolOverrides, entry: ToolEntry): ToolEntryShown {
  const agent = hasAgent(section);
  const held = addedTools(heldOf(section)).includes(entry.name);
  const now = toolAddedIn(draft, entry);
  const mark: ToolEntryMark = now && held ? "added"
    : now ? "adding"
      : held ? "handing_back"
        : entry.stored === "not_known" ? "not_known"
          : entry.profile === "on" ? "from_profile" : "not_added";
  const state = stateOf(section);
  let control: ToolEntryControl | undefined;
  if (now && !held) control = { action: "hand_back", label: "Do not add", undo: true };
  else if (!now && held) control = { action: "add", label: "Keep it", undo: true };
  else if (now && entryAllows(section, entry, "hand_back")) control = { action: "hand_back", label: "Hand back", undo: false };
  else if (!now && entryAllows(section, entry, "add")) control = { action: "add", label: agent ? "Add for this agent" : "Add for the new agent", undo: false };
  let unsaved: string | undefined;
  if (now !== held) {
    if (state.mode !== "editable") {
      unsaved = `The change made in this form cannot be ${agent ? "saved" : "sent with the create"}. ${state.why}`;
    } else if (now) {
      unsaved = agent
        ? "Not saved yet. It is added when you save; the agent's next build then takes it."
        : "Not created yet. It is added when you create the agent.";
    } else {
      unsaved = "Not saved yet. It is handed back when you save; until its next build the agent keeps the tools it has.";
    }
  }
  return {
    title: entry.title,
    name: entry.name,
    ...(entry.title !== entry.name ? { nameDetail: entry.name } : {}),
    ...(entry.description ? { description: entry.description } : {}),
    mark,
    ...ENTRY_MARK_WORDS[mark],
    lines: [entryProfileWords(entry.profile), entryStoredWords(section, entry)],
    verdicts: [entryVerdictShown(section, "add", entry), entryVerdictShown(section, "hand_back", entry)],
    ...(control ? { control } : {}),
    ...(unsaved ? { unsaved } : {}),
  };
}

/** What the page says of the host as a whole, beside the rows: that
 * nobody can add a tool where the answer says that the host lists no
 * admin, and that nothing is removed where it says so. Each is the
 * answer's own word; an answer that says neither has neither line. The
 * first is said once at the head of the section: where the section is
 * read-only and its own line already holds that sentence, the page has no
 * second line for it. */
export interface ToolsPageStatement {
  kind: "nobody_can_add" | "nothing_removed";
  tone: NoticeTone;
  text: string;
}

/** What the page says where the answer says that removing is not
 * supported. */
export const TOOLS_NOTHING_REMOVED = "A tool the profile gives cannot be removed for one agent. A tool that was added for the agent can be handed back.";

const REMOVAL_NOT_SUPPORTED = "not_supported";

export function toolsPageStatements(section: ToolsSection): ToolsPageStatement[] {
  const statements: ToolsPageStatement[] = [];
  const state = stateOf(section);
  const saidByState = state.mode === "read_only" && state.saysNobodyCanAdd === true;
  if (section.tools.accessConfigured === "no" && !saidByState) statements.push({ kind: "nobody_can_add", tone: "warn", text: TOOLS_NOBODY_CAN_ADD });
  if (section.tools.removal === REMOVAL_NOT_SUPPORTED) statements.push({ kind: "nothing_removed", tone: "neutral", text: TOOLS_NOTHING_REMOVED });
  return statements;
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

/** What the record holds, as the base a form is judged against. */
function heldOf(section: ToolsSection): ToolOverrides {
  return section.stored.state === "unreadable" ? noToolOverrides() : section.stored.overrides;
}

/** The reset's own form, in a section where a reset may be made: no
 * choice of any kind. */
function isReset(section: ToolsSection, draft: ToolOverrides): boolean {
  return resetMayBeMade(section) && !hasToolOverrides(draft);
}

/**
 * The families of a form whose choice is another than the stored one and
 * that their row does not offer: an enable the gateway does not offer, an
 * enable of team management or of shared work items, any choice for
 * messaging, a family the read does not list, a value that is no choice,
 * and every changed family of a section that is read-only. A form that
 * went through {@link withToolChoice} names none. A form built by hand
 * may, and no member is built from it. The reset's form names none: it
 * clears every choice, and says so before ({@link toolsResetEffects}).
 */
export function toolChoicesNotOffered(section: ToolsSection, draft: ToolOverrides): string[] {
  if (isReset(section, draft)) return [];
  const held = heldOf(section);
  const ids = [...new Set([...Object.keys(held.families), ...Object.keys(draft.families)])].sort();
  return ids.filter((id) => {
    const family = { kind: TOOL_FAMILY_KIND, id, override: "inherit" };
    const now = toolChoiceOf(draft, family);
    if (toolChoiceOf(held, family) === now) return false;
    const unit = section.tools.units.find((entry) => entry.kind === TOOL_FAMILY_KIND && entry.id === id);
    return !(unit && toolChoiceOptions(section, unit).some((option) => option.value === now && option.offered));
  });
}

/** Whether a form holds choices that the section, read-only as it is now,
 * cannot send: choices made while it could be changed, and a read since
 * that closed it. The form says so when it is sent; the section says it
 * too, and offers to drop them ({@link toolDraftOf} is the form without
 * them), so a person is not left with a form that cannot be sent. */
export function toolChoicesHeldBack(section: ToolsSection, draft: ToolOverrides): boolean {
  return !editable(section) && (toolChoicesNotOffered(section, draft).length > 0 || toolsNotOffered(section, draft).length > 0);
}

/** What the section says where {@link toolChoicesHeldBack}. */
export const TOOL_CHOICES_HELD_BACK = "This form holds tool choices that cannot be sent from this section as it is now.";

/** Whether a member may be built from a form: the section may be changed,
 * every choice the form changes is one its row offers, and what the form
 * holds beside the families is what the record holds. From a section that
 * is read-only only the reset that goes with a move is built
 * ({@link toolsResetGoesWithMove}). */
function formMayBeSent(section: ToolsSection, draft: ToolOverrides): boolean {
  if (section.stored.state === "unreadable") return false;
  if (isReset(section, draft)) return true;
  if (!editable(section)) return false;
  // What the record holds never holds itself: a form whose other members
  // do is not the record's, and is not written as text to find that out.
  if (holdsItself(draft.rest)) return false;
  return stableJson(draft.rest) === stableJson(heldOf(section).rest)
    && toolChoicesNotOffered(section, draft).length === 0
    && toolsNotOffered(section, draft).length === 0;
}

/** The member of a create's agent: only where the form made a choice, and
 * only from a section that may be changed and a form whose choices its
 * rows offer. A form that left every unit to the profile writes no
 * member. The gateway judges the request all the same. */
export function createToolOverridesMember(section: ToolsSection, draft: ToolOverrides): Raw | undefined {
  if (!formMayBeSent(section, draft)) return undefined;
  return hasToolOverrides(draft) ? toolOverridesValue(draft) : undefined;
}

export type UpdateToolOverrides =
  /** No member is sent, and the stored choices stay as they are: the form
   * holds what the record holds, or nothing may be changed from this
   * section, or the form holds a choice its row does not offer
   * ({@link toolChoicesNotOffered}). */
  | { changed: false }
  /** The member of an update's `set`. It replaces the stored value whole;
   * a value without a choice resets the agent to its profile. */
  | { changed: true; value: Raw };

/** The member of an update's `set`, against the record the section was
 * made on. The stored value is replaced whole, so the member carries every
 * choice the form holds, not only the ones that changed. A section that
 * is read-only, for whatever cause, builds none. The gateway judges the
 * request all the same. */
export function updateToolOverridesMember(section: ToolsSection, draft: ToolOverrides): UpdateToolOverrides {
  if (!formMayBeSent(section, draft)) return { changed: false };
  const value = toolOverridesValue(draft);
  if (stableJson(toolOverridesValue(heldOf(section))) === stableJson(value)) return { changed: false };
  return { changed: true, value };
}

/** What a form's tool choices come to when the form is saved. */
export type ToolsSave =
  /** The form holds what the record holds: nothing of tools is sent. */
  | { kind: "unchanged" }
  /** The form's only change of tools is a choice that restates what the
   * profile gives ({@link toolChoiceRestatesProfile}): saved, the gateway
   * would store nothing new. `value` is the member as the form holds it,
   * whole: the console drops no choice on its own judgment, so a save that
   * changes something else sends it, and a save that changes nothing else
   * is not sent. */
  | { kind: "restates_profile"; value: Raw }
  /** The form holds a choice that cannot be saved from it: the section is
   * read-only now, or the choice is one no row offers. It is said, never
   * left out in silence. */
  | { kind: "blocked"; why: string }
  /** The member of the update's `set`: the whole value. */
  | { kind: "member"; value: Raw };

/** How a form says that it holds a choice it cannot send: of a save, and
 * of a create. What follows is the reason. */
const SAVE_BLOCKED = "The tool choices made in this form are not saved";
const CREATE_BLOCKED = "The agent is not created. The tool choices made in this form cannot be sent with it";

/** What a save of the form sends for the agent's tool choices. */
export function toolsSaveOf(section: ToolsSection, draft: ToolOverrides): ToolsSave {
  return judgedSave(section, draft, SAVE_BLOCKED);
}

/** What a New agent form's tool choices come to when the agent is created. */
export type ToolsCreate =
  /** The form made no choice: the create carries no member, and the new
   * agent follows its profile. */
  | { kind: "none" }
  /** The form holds a choice that cannot be sent from it. It is said, and
   * the agent is not created without it in silence. */
  | { kind: "blocked"; why: string }
  /** The member of the create's agent: the choices as the form holds them,
   * whole. A choice that only restates the profile goes with the create
   * all the same: the console drops no choice on its own judgment. What
   * the host stored of them is said afterwards, of the new agent's record
   * ({@link toolChoicesCreatedWords}). */
  | { kind: "member"; value: Raw };

/** What a create of the form sends for the new agent's tool choices,
 * judged in the section of a read for a profile alone. */
export function toolsCreateOf(section: ToolsSection, draft: ToolOverrides): ToolsCreate {
  // A section of an agent that exists is no new agent's.
  if (hasAgent(section)) return { kind: "blocked", why: `${CREATE_BLOCKED}: they were made on an agent that exists.` };
  const save = judgedSave(section, draft, CREATE_BLOCKED);
  if (save.kind === "unchanged") return { kind: "none" };
  if (save.kind === "blocked") return save;
  return { kind: "member", value: save.value };
}

function judgedSave(section: ToolsSection, draft: ToolOverrides, lead: string): ToolsSave {
  const held = heldOf(section);
  const blocked = (why: string): ToolsSave => ({ kind: "blocked", why });
  if (holdsItself(draft.rest)) return blocked(`${lead}: the form holds something the console cannot send.`);
  if (stableJson(toolOverridesValue(held)) === stableJson(toolOverridesValue(draft))) return { kind: "unchanged" };
  const state = stateOf(section);
  // A section that is read-only sends nothing, but for the reset that goes
  // with a move.
  if (state.mode !== "editable" && !isReset(section, draft)) return blocked(`${lead}. ${state.why}`);
  const member = updateToolOverridesMember(section, draft);
  if (!member.changed) return blocked(`${lead}: one of them is a choice its row does not offer.`);
  // What the gateway would store: the form's choices without the ones that
  // only restate the profile. Where that is what the record holds, the save
  // would change nothing of tools. A choice the record already holds is no
  // new write where the save does not move the agent: the gateway carries
  // it as it is, also where the profile has come to give the same.
  const carried = carriesWhatIsStored(section);
  const kept = chosenFamilies(draft).filter(([family, choice]) => {
    if (carried && Object.hasOwn(held.families, family) && held.families[family] === choice) return true;
    const unit = section.tools.units.find((entry) => entry.kind === TOOL_FAMILY_KIND && entry.id === family);
    return !(unit && (choice === "enable" || choice === "disable") && toolChoiceRestatesProfile(unit, choice));
  });
  const sameAsHeld = stableJson(toolOverridesValue(overridesOf(Object.fromEntries(kept), addedTools(draft), draft.rest))) === stableJson(toolOverridesValue(held));
  return sameAsHeld ? { kind: "restates_profile", value: member.value } : { kind: "member", value: member.value };
}

/** What holds between a save and the agent's next build, said wherever a
 * sentence says what that build does: a saved choice rebuilds no running
 * agent. */
const UNTIL_NEXT_BUILD = "until then it keeps the tools it has, and nothing it is doing now is stopped.";

/** What a form says after a save that carried tool choices was committed:
 * one fixed sentence. The gateway's outcome of a change says nothing of
 * tools; this is its documented rule (a stored choice takes effect at the
 * agent's next build, and a running agent keeps what it has mounted until
 * then). It says of no tool that it is on or off now. */
export const TOOL_CHOICES_SAVED = `Saved. The agent's next build takes these choices; ${UNTIL_NEXT_BUILD}`;

/** What a form says between a committed save that carried tool choices and
 * the answer of the read of the agent's record that follows it. */
export const TOOL_CHOICES_SAVED_READING = "Reading what the agent's record now holds of the tool choices.";

/** What a form says after a save that carried tool choices, where it
 * cannot compare what it sent with what the agent's record holds: it
 * affirms nothing of the choices. */
export const TOOL_CHOICES_SAVED_NOT_COMPARED = "Saved. Read the agent again to see which tool choices the record holds.";

/** A tool as people read it, by its name: its title where one is at hand
 * ({@link toolTitlesOf}), the name where none is. */
export type ToolTitles = (name: string) => string;

const nameItself: ToolTitles = (name) => name;

/** The titles of the tools a section's read lists, by name: what a
 * sentence says of a tool. A tool the read does not list, and a section
 * that is none, read as the name. */
export function toolTitlesOf(section: ToolsSection | null | undefined): ToolTitles {
  return (name) => (section ? entryNamed(section, name)?.title ?? name : name);
}

/** Names in a sentence: "A", "A and B", "A, B and C". */
function listed(names: string[]): string {
  return names.length <= 1 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** The reason a tool's entry gives where the profile gives the tool. */
const GIVEN_BY_PROFILE: ToolReasonToken = "tool_given_by_profile";

/**
 * What a form says of the tool choices after a save that carried them was
 * committed, line by line: a statement of what the agent's RECORD holds,
 * read after the save, and never of what the form sent. `sent` is the
 * member the save carried (the whole value); `held` is the record's member
 * as {@link parseToolOverrides} read it after the save, null where the
 * record was not read, or is not the record this save made; `before` is
 * the member of the record the save was made on.
 *
 * - The record holds every choice sent, and no other: the one fixed
 *   sentence ({@link TOOL_CHOICES_SAVED}).
 * - A choice sent that the record does not hold: the gateway does not
 *   store a switch that only restates what the profile gives, and it
 *   decides what restates. Each family has its line then, and the
 *   sentence that a build takes the choices is said only of the families
 *   the record holds:
 *   - a family the record held a choice for before and holds none for now
 *     (the save took the stored choice back: by a choice that restates the
 *     profile, or by handing the family back to the profile): that the
 *     stored choice is taken back, that the next build follows the profile
 *     for it, and what holds until then. It is not said to "keep" following
 *     a profile it did not follow, and a stored choice the save only
 *     carried along is not said to be a choice made now;
 *   - a family the record held no choice for: that the choice is not
 *     stored, and that the agent keeps following its profile for it.
 * - Anything else (the record was not read, its member cannot be read, it
 *   holds another choice than the one sent or one the save did not carry,
 *   the record before the save is not the model's own read): nothing is
 *   affirmed ({@link TOOL_CHOICES_SAVED_NOT_COMPARED}).
 *
 * The tools one by one are said the same way, of the record and of the
 * read made after the save, and of nothing the save's answer says: the
 * gateway leaves an addition that restates what the profile gives out of
 * what it stores, and its answer to the save names none. A tool the save
 * carried and the record does not hold is said only where `after`, the
 * read of the agent's tools made after the save (at the record's
 * revision; null where there is none), says of that tool that it cannot
 * be added because the profile gives it: then the line says that it is
 * not stored, in that reason's sentence. Without such a read, or where it
 * says anything else of the tool, nothing is affirmed.
 */
export function toolChoicesSavedWords(
  sent: unknown,
  held: StoredToolOverrides | null,
  before: StoredToolOverrides,
  titleOf: ToolTitles = nameItself,
  after: AgentTools | null = null,
): string[] {
  const carried = parseToolOverrides(sent);
  if (!held || !STORED.has(held) || held.state === "unreadable" || carried.state === "unreadable") return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  if (!STORED.has(before) || before.state === "unreadable") return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  const wanted = new Map(chosenFamilies(carried.overrides));
  const kept = new Map(chosenFamilies(held.overrides));
  const was = new Map(chosenFamilies(before.overrides));
  // What the record holds must be what was sent: a family it holds that
  // was not sent, or holds otherwise, is not this save's.
  for (const [family, choice] of kept) if (wanted.get(family) !== choice) return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  // The tools one by one: a tool the record holds that was not sent is not
  // this save's. A tool that was sent and that the record does not hold
  // was left out, and only the read after the save says why.
  const tools = sortedNames(addedTools(held.overrides));
  const leftOut = toolsSentNotHeld(sent, held);
  if (tools.some((name) => !addedTools(carried.overrides).includes(name))) return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  if (leftOut.some((name) => !saidGivenByProfile(after, name))) return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  const title = (family: string) => toolUnitTitle({ kind: TOOL_FAMILY_KIND, id: family });
  const families = [...wanted.keys()].sort();
  const stored = families.filter((family) => kept.has(family));
  const dropped = families.filter((family) => !kept.has(family));
  if (dropped.length === 0 && leftOut.length === 0) return [TOOL_CHOICES_SAVED];
  const lines = stored.length
    ? [`The agent's next build takes the ${stored.length === 1 ? "choice" : "choices"} for ${listed(stored.map(title))}; ${UNTIL_NEXT_BUILD}`]
    : [];
  // What the save took back: a family the record held a choice for, and
  // holds none for now.
  for (const family of [...was.keys()].sort()) {
    if (kept.has(family)) continue;
    const held = was.get(family) ?? "";
    const now = wanted.get(family);
    // What the save sent for the family: nothing (it was handed back to
    // the profile); the stored choice itself, carried along in the whole
    // value (the person made no choice for it: the profile has come to
    // give it since it was stored); or another choice, made now.
    const sentWords = !now ? "" : now === held
      ? " It is what the profile gives now, and is no longer stored."
      : ` The choice made now (${choiceWords(now)}) is what the profile already gives, and is not stored.`;
    lines.push(`${title(family)}: the stored choice (${choiceWords(held)}) is taken back, so the agent's next build follows its profile for it; ${UNTIL_NEXT_BUILD}${sentWords}`);
  }
  for (const family of dropped) {
    if (!was.has(family)) lines.push(`${title(family)}: not stored, because it is what the profile already gives; the agent keeps following its profile for it.`);
  }
  // The tools one by one, where the save changed them: said of the record.
  if (stableJson(tools) !== stableJson(sortedNames(addedTools(before.overrides)))) {
    lines.push(tools.length
      ? `The record holds the added ${tools.length === 1 ? "tool" : "tools"} ${listed(tools.map(titleOf))}; the agent's next build takes ${tools.length === 1 ? "it" : "them"}, and ${UNTIL_NEXT_BUILD}`
      : `The record holds no added tool now; ${UNTIL_NEXT_BUILD}`);
  }
  // A tool the save carried that the record does not hold: what the read
  // after the save says of it, in that reason's own sentence. One the
  // record held before is said as no longer stored.
  const heldBefore = addedTools(before.overrides);
  for (const name of leftOut) {
    lines.push(`${titleOf(name)}: ${heldBefore.includes(name) ? "no longer stored" : "not stored"} as an added tool. ${toolReasonSentence(GIVEN_BY_PROFILE)}`);
  }
  return lines.map((line, index) => (index === 0 ? `Saved. ${line}` : line));
}

/**
 * The tools a save carried as added that the record, read after it, does
 * not hold, in the order of their names: the gateway left them out of what
 * it stores. None where either value cannot be read. A form that finds any
 * reads the agent's tools once more, and says of them what that read says
 * ({@link toolChoicesSavedWords}).
 */
export function toolsSentNotHeld(sent: unknown, held: StoredToolOverrides | null): string[] {
  const carried = parseToolOverrides(sent);
  if (!held || held.state === "unreadable" || carried.state === "unreadable") return [];
  const kept = addedTools(held.overrides);
  return sortedNames(addedTools(carried.overrides)).filter((name) => !kept.includes(name));
}

/** Whether a read of an agent's tools says of the tool `name` that it
 * cannot be added because the profile gives it: the answer's own verdict
 * and its own reason token, and nothing less. A value that is no read of
 * the model's, a read that lists a tool twice, and a tool the read does not
 * list say nothing. */
function saidGivenByProfile(after: AgentTools | null, name: string): boolean {
  if (!after || !READS.has(after) || after.inconsistent) return false;
  for (const unit of after.units) {
    const entry = unit.entries.find((candidate) => candidate.name === name);
    if (entry) return !entry.add.allowed && entry.add.reason === GIVEN_BY_PROFILE;
  }
  return false;
}

/** What a form says where it holds tool choices and there is no read of
 * the agent's tools to judge them in (the tools are being read again, or
 * the read gave no answer): the choices are not saved, and nothing of the
 * form is sent without them. */
export const TOOL_CHOICES_NOT_JUDGED = "The tool choices made in this form are not saved: the agent's tools are not read at the moment. Read the tools again, then save.";

/** What a form says where its only change is a tool choice that restates
 * the profile: nothing is sent, and this is why. */
export const TOOL_CHOICES_ONLY_RESTATE = "Nothing is changed: the tool choices you made are what the profile already gives, so the agent keeps the choices it has.";

/** What the Tools section of an Edit form says where the form names
 * another profile than the agent's record holds (a move, once the form is
 * saved): what its rows say of the profile and of the agent's next build
 * is of that profile, read so from the gateway. What a row says the agent
 * has now, and what its record stores, hold now, whatever the form names:
 * the sentence says which is which. */
export const TOOLS_ON_THE_FORMS_PROFILE = "These rows show what the agent's next build would include on the profile chosen in this form, once the form is saved. What the agent has now and what is stored for it are as they are.";

/**
 * Whether a section shows an agent's tools as they stand on `profile`: the
 * profile the Edit form names (the record's own, or the one a move names).
 * A read's answer names the profile it was made on. The form judges its
 * choices only in a section of the record it holds
 * ({@link toolsSectionOfRecord}) and on the profile it names. A new
 * agent's section, and a value {@link toolsSection} did not make, are no
 * agent's.
 */
export function toolsSectionOnProfile(section: ToolsSection, profile: string | undefined): boolean {
  return SECTIONS.has(section) && hasAgent(section) && Boolean(profile) && section.tools.profile === profile;
}

/** Whether a form's tool choices are another value than the record holds:
 * choices that are the form's alone. A form that made none holds the
 * record's (`null`). A record whose member cannot be read has no value to
 * differ from: its section is read-only, and no choice is made in it. */
export function toolChoicesDifferFromStored(stored: StoredToolOverrides, draft: ToolOverrides | null): boolean {
  if (!draft || stored.state === "unreadable") return false;
  // What a record holds never holds itself: a form that does is not the
  // record's value, and is not written as text to find that out.
  if (holdsItself(draft.rest)) return true;
  return stableJson(toolOverridesValue(stored.overrides)) !== stableJson(toolOverridesValue(draft));
}

/** A form's tool choices as an update would carry them: the whole value,
 * as the member is written everywhere. For a question about the save that
 * is asked before it (what the host's rules give the whole update); the
 * save itself builds its member in the section that judges it
 * ({@link toolsSaveOf}). Null for a form that holds itself. */
export function toolChoicesAsSent(draft: ToolOverrides): Raw | null {
  return holdsItself(draft.rest) ? null : toolOverridesValue(draft);
}

/** Whether a record holds a tool choice of the agent's own. */
export function hasStoredToolChoices(stored: StoredToolOverrides): boolean {
  return stored.state !== "unreadable" && hasToolOverrides(stored.overrides);
}

/**
 * What an Edit form says of the agent's stored tool choices after a move
 * (a change of profile) that named none of them was committed: the
 * gateway keeps the stored choices through such a move as they are. Said
 * of what the agent's RECORD holds, read after the move: `before` is the
 * member of the record the move was made on, `held` the record's member
 * after it, null where the record was not read or is not the record this
 * move made. Nothing is said for an agent that stored no choice. Where
 * the record cannot be compared, or holds another value than before,
 * nothing is affirmed ({@link TOOL_CHOICES_SAVED_NOT_COMPARED}). The line
 * says what is stored and where to see what a build includes: on the new
 * profile a lock may hold whatever a choice says, and the section says
 * that, family by family.
 */
export function toolChoicesKeptWords(before: StoredToolOverrides, held: StoredToolOverrides | null, titleOf: ToolTitles = nameItself): string[] {
  if (!STORED.has(before) || before.state === "unreadable") return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  const was = chosenFamilies(before.overrides).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  if (was.length === 0 && addedTools(before.overrides).length === 0) return [];
  if (!held || !STORED.has(held) || held.state === "unreadable") return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  if (stableJson(toolOverridesValue(before.overrides)) !== stableJson(toolOverridesValue(held.overrides))) return [TOOL_CHOICES_SAVED_NOT_COMPARED];
  const named = [
    ...was.map(([family, choice]) => `${toolUnitTitle({ kind: TOOL_FAMILY_KIND, id: family })} (${choiceWords(choice)})`),
    ...sortedNames(addedTools(before.overrides)).map((name) => `${titleOf(name)} (added)`),
  ];
  return [`Saved. This agent's own tool choices are kept through the move: ${listed(named)}. Open the agent's tools to see what its next build includes on the new profile.`];
}

/** What a New agent form says where it holds tool choices and there is no
 * read of the profile's tools to judge them in (the tools are being read
 * again, or the read gave no answer): the agent is not created without
 * them in silence. */
export const NEW_AGENT_TOOL_CHOICES_NOT_JUDGED = "The agent is not created. The tool choices made in this form cannot be sent with it: the profile's tools are not read at the moment. Read the tools again, then create the agent.";

/** What a New agent form says where a person changed the profile after
 * making tool choices: choices are made on one profile's tools as they
 * were read, and are not carried over a change of profile. The sentence
 * names no profile as "the one before": it is true of a profile chosen
 * for the first time and of one chosen again. */
export const TOOL_CHOICES_DROPPED_WITH_PROFILE = "The tool choices made before the profile was changed are dropped. Choose again on the profile chosen now.";

/** What the section says where the gateway's answer to the read of a
 * profile's tools is not for the profile asked: it names another profile,
 * or none at all (the model reads a missing profile as an empty one). An
 * answer, and not the one that was asked for: nothing of it is shown under
 * the profile asked, and no choice is judged in it. The sentence is true of
 * both, so it does not call the answer "another profile's". */
export const TOOLS_OF_ANOTHER_PROFILE = "The gateway's answer is not for the profile asked for. Its tools are not shown. Read the tools again.";

/** When a new agent is first built, said wherever a sentence says what
 * that build does. A create with a first message builds the agent at the
 * create itself; a create without one seats the agent dormant until its
 * first wake. The words are true of both: they do not say that the build
 * is still to come. */
const AT_FIRST_BUILD = "Its first build, at its first message or delivery,";

/** What a New agent form says after a create that carried tool choices was
 * committed, where the new agent's record holds every one of them: one
 * fixed sentence. The gateway's outcome of a create says nothing of tools;
 * this is said of the record read after it, by the gateway's documented
 * rule (a stored choice takes effect at the agent's build). It says of no
 * tool that the agent has it. */
export const NEW_AGENT_TOOL_CHOICES_STORED = `The tool choices made in this form are stored for the new agent. ${AT_FIRST_BUILD} takes them.`;

/** The same where the new agent's record cannot be compared with what the
 * create sent: nothing is affirmed of the choices. */
export const NEW_AGENT_TOOL_CHOICES_NOT_COMPARED = "Open the new agent to see which tool choices its record holds.";

/** What a New agent form says between a committed create that carried tool
 * choices and the answer of the read of the new agent's record. */
export const NEW_AGENT_TOOL_CHOICES_READING = "Reading what the new agent's record holds of the tool choices.";

/**
 * What a New agent form says of the tool choices after a create that
 * carried them was committed, line by line: a statement of what the new
 * agent's RECORD holds, read after the create, and never of what the form
 * sent. `sent` is the member the create carried; `held` is the record's
 * member as {@link parseToolOverrides} read it, null where the record was
 * not read or is not the record this create made.
 *
 * - The record holds every choice sent, and no other: the one fixed
 *   sentence ({@link NEW_AGENT_TOOL_CHOICES_STORED}).
 * - A choice sent that the record does not hold (the gateway stores no
 *   switch that only restates the profile, and decides what restates): it
 *   is said by family, and that the first build takes the choices is said
 *   only of the families the record holds.
 * - Anything else: nothing is affirmed
 *   ({@link NEW_AGENT_TOOL_CHOICES_NOT_COMPARED}).
 */
export function toolChoicesCreatedWords(sent: unknown, held: StoredToolOverrides | null, titleOf: ToolTitles = nameItself): string[] {
  const carried = parseToolOverrides(sent);
  if (!held || !STORED.has(held) || held.state === "unreadable" || carried.state === "unreadable") return [NEW_AGENT_TOOL_CHOICES_NOT_COMPARED];
  const wanted = new Map(chosenFamilies(carried.overrides));
  const kept = new Map(chosenFamilies(held.overrides));
  for (const [family, choice] of kept) if (wanted.get(family) !== choice) return [NEW_AGENT_TOOL_CHOICES_NOT_COMPARED];
  // The tools one by one are stored as they were sent, or nothing is said.
  const tools = sortedNames(addedTools(held.overrides));
  if (stableJson(sortedNames(addedTools(carried.overrides))) !== stableJson(tools)) return [NEW_AGENT_TOOL_CHOICES_NOT_COMPARED];
  const title = (family: string) => toolUnitTitle({ kind: TOOL_FAMILY_KIND, id: family });
  const families = [...wanted.keys()].sort();
  const stored = families.filter((family) => kept.has(family));
  const dropped = families.filter((family) => !kept.has(family));
  if (dropped.length === 0) return [NEW_AGENT_TOOL_CHOICES_STORED];
  const lines = stored.length
    ? [`The ${stored.length === 1 ? "choice" : "choices"} for ${listed(stored.map(title))} ${stored.length === 1 ? "is" : "are"} stored for the new agent. ${AT_FIRST_BUILD} takes ${stored.length === 1 ? "it" : "them"}.`]
    : [];
  for (const family of dropped) lines.push(`${title(family)}: not stored, because it is what the profile already gives; the new agent follows its profile for it.`);
  if (tools.length) lines.push(`The added ${tools.length === 1 ? "tool" : "tools"} ${listed(tools.map(titleOf))} ${tools.length === 1 ? "is" : "are"} stored for the new agent. ${AT_FIRST_BUILD} takes ${tools.length === 1 ? "it" : "them"}.`);
  return lines;
}

/**
 * Whether a section was read for `profile` alone: the profile a New agent
 * form holds. Such a form judges its choices only in a section of the
 * profile it holds; the answer to a read begun on the profile chosen
 * before is none, whenever it comes. An agent's section, and a value
 * {@link toolsSection} did not make, are of no profile.
 */
export function toolsSectionOfProfile(section: ToolsSection, profile: string | undefined): boolean {
  return SECTIONS.has(section) && !hasAgent(section) && Boolean(profile) && section.tools.profile === profile;
}

// ---------------------------------------------------------------------------
// Words: a unit's name
// ---------------------------------------------------------------------------

interface UnitWords {
  title: string;
  hint: string;
}

const FAMILY_WORDS: Readonly<Record<string, UnitWords>> = {
  builtins: { title: "Built-in tools", hint: "The standard tools, such as reading files." },
  shell: { title: "Shell", hint: "Running commands on the host." },
  // Two things go by the name memory. This unit is the memory tools; the
  // agent's own memory is its host's to give, and no choice of this form.
  memory: { title: "Memory", hint: "The memory tools: searching what was remembered. The agent's own memory is given by its host, not chosen here." },
  schedule: { title: "Schedules", hint: "Creating and changing schedules." },
  image_generation: { title: "Image generation", hint: "Making images." },
  workgraph: { title: "Shared work items", hint: "Reading and changing the team's shared work items." },
  mob: { title: "Team management", hint: "Creating, retiring and connecting agents." },
  comms: { title: "Messaging", hint: "Messaging the agents it is connected to." },
};

function familyWords(unit: Pick<ToolUnit, "kind" | "id">): UnitWords | undefined {
  return unit.kind === TOOL_FAMILY_KIND ? wordsOf(FAMILY_WORDS, unit.id) : undefined;
}

/** A unit as people read it. Its id stays a tooltip and a technical
 * detail; a unit this console has no words for reads as its id in words. */
export function toolUnitTitle(unit: Pick<ToolUnit, "kind" | "id">): string {
  return familyWords(unit)?.title ?? sentenceCase(plainWords(unit.id));
}

/** What a unit is for, in one line; empty for one this console has no
 * words for. */
export function toolUnitHint(unit: Pick<ToolUnit, "kind" | "id">): string {
  return familyWords(unit)?.hint ?? "";
}

// ---------------------------------------------------------------------------
// Words: reasons
// ---------------------------------------------------------------------------

const REASON_WORDS: Readonly<Record<string, string>> = {
  profile_denies: "the profile denies it",
  profile_read_only: "the profile is read-only",
  grant_required: "it needs a grant that has not been given",
  grant_expired: "its grant has expired",
  grant_revoked: "its grant was taken back",
  grant_unavailable: "its grant cannot be given now",
  // The token names the host; what decides is the team's definition, which
  // the host composes the family from. "This team" is true of both.
  not_offered_by_host: "this team does not offer it",
  build_pending: "the agent has not been built with it yet",
  source_connecting: "it is still connecting",
  // Why a choice is not offered, as the gateway says it.
  always_on: "every build includes it",
  grants_authority: "it gives an agent authority beyond a tool",
};

const NOT_OFFERED = "not_offered_by_host";
const CONNECTING = "source_connecting";

/** The family of the memory tools. */
const MEMORY_FAMILY = "memory";

function isMemory(unit: Pick<ToolUnit, "kind" | "id">): boolean {
  return unit.kind === TOOL_FAMILY_KIND && unit.id === MEMORY_FAMILY;
}

/** Why the memory tools take no enable where the gateway says "not
 * offered" of them. For every other family that reason is the team's
 * definition; for the memory tools it is the host's answer for the
 * agent's profile: the host gives the agents of that profile no memory of
 * their own, and an enable of the memory tools would mount tools over a
 * memory that stays withheld. The console tells the two apart by the unit
 * (the family is memory), never by words. The gateway's token is one and
 * the same for every family: that it is the host's answer here is read
 * from the family alone. */
const MEMORY_NOT_GIVEN = "the host does not give agents of this profile a memory of their own";

/** What stays withheld where the memory tools are in a build all the same
 * (the profile turns them on, or the record already stores the enable). */
const MEMORY_WITHHELD = "The agent's own memory stays withheld: the host does not give it to agents of this profile.";

/** A lock's or a reason's token in words for one unit. */
function reasonWordsOf(unit: Pick<ToolUnit, "kind" | "id">, reason: string): string {
  return reason === NOT_OFFERED && isMemory(unit) ? MEMORY_NOT_GIVEN : toolReasonWords(reason);
}

/** Whether the memory tools are in the next build while the switch says
 * that an enable is not taken: the tools are mounted, and the agent's own
 * memory is withheld. */
function memoryWithheld(unit: ToolUnit): boolean {
  return isMemory(unit) && unit.switchable.reason === NOT_OFFERED && unit.resolved.state === "on" && !unit.resolved.lock && !unit.resolved.lockUnreadable;
}

/** A lock's or a reason's token in words, as the end of a sentence. A
 * token this console does not know reads as its own words, never as the
 * token. */
export function toolReasonWords(reason: string): string {
  return wordsOf(REASON_WORDS, reason) ?? plainWords(reason);
}

// ---------------------------------------------------------------------------
// Words: what a unit's row shows
// ---------------------------------------------------------------------------

/** The one mark of a row. `on` is the only one that says the agent has
 * the unit and can use it, and `off` the only one that says it does not
 * have it. `partly_on` says that a live agent has, and can use, the single
 * tools added for it of a family its profile leaves off, and no other tool
 * of that family ({@link hasAddedAlone}). Where the read does not list
 * which tools of such a family the agent has, the mark is `not_known`:
 * neither `on` nor `partly_on` is known ({@link addedAloneNotListed}). */
export type ToolUnitMark =
  | "on"
  | "partly_on"
  | "off"
  | "not_usable"
  | "connecting"
  | "use_not_known"
  | "locked"
  | "not_offered"
  | "not_running"
  | "no_agent"
  | "not_known";

export interface ToolUnitShown {
  mark: ToolUnitMark;
  /** The mark in words. */
  label: string;
  tone: NoticeTone;
  /** What the agent has now, what its next build includes, and why. */
  lines: string[];
}

const MARK_WORDS: Readonly<Record<ToolUnitMark, { label: string; tone: NoticeTone }>> = {
  on: { label: "On", tone: "ok" },
  partly_on: { label: "Partly on", tone: "ok" },
  off: { label: "Off", tone: "neutral" },
  not_usable: { label: "Not usable", tone: "warn" },
  connecting: { label: "Connecting", tone: "warn" },
  use_not_known: { label: "Use not known", tone: "neutral" },
  locked: { label: "Locked", tone: "warn" },
  not_offered: { label: "Not offered", tone: "neutral" },
  not_running: { label: "Not running", tone: "neutral" },
  no_agent: { label: "No agent yet", tone: "neutral" },
  not_known: { label: "Not known", tone: "neutral" },
};

/**
 * Whether the unit is one the team does not offer: its lock or its use
 * says so, or its switch does.
 *
 * The switch's reason alone is not always the unit's. The gateway gives
 * it where the team offers the family to no agent's enable, and a family
 * may be in the agent's next build all the same: the profile's tool grant
 * gate mounts it closed, whatever the team offers to an enable. The
 * answer is then "on at the next build, locked by the gate", with "not
 * offered" as the reason of the switch. Such a unit is locked, not
 * withheld: its row follows the lock, and that an enable is not taken is
 * said at the choice ({@link toolChoiceOptions}).
 */
function notOffered(unit: ToolUnit): boolean {
  if (unit.resolved.lock === NOT_OFFERED || unit.usable.reason === NOT_OFFERED) return true;
  if (unit.switchable.reason !== NOT_OFFERED) return false;
  // The memory tools in the next build: the unit is not withheld, the
  // agent's own memory is, and that is said on a line of its own.
  if (isMemory(unit) && unit.resolved.state === "on") return false;
  return !(unit.resolved.state === "on" && Boolean(unit.resolved.lock));
}

/**
 * The tools added for the agent of a family that is in a build ONLY by
 * them, by name; null where that is not so, or cannot be told.
 *
 * A family is in a build because the profile gives it, because the record
 * enables it, or, tool by tool, because single tools of it were added for
 * the agent. The last is the case here, and it is read from typed members
 * of the unit alone: the profile leaves the family off (`preset` is
 * `off`), the record stores no choice for the family (`override` is
 * `inherit`: no enable), and at least one of the unit's tools is stored as
 * added (`stored` is `add`). Nothing is claimed where the unit is no
 * family, where its tools could not be read one by one (the unit then
 * lists none), or where the stored state of any of them is not known: such
 * a unit keeps the plain head. A family the profile gives, and one the
 * record enables, are never this case, whatever tools are added beside.
 */
function addedAlone(unit: ToolUnit): string[] | null {
  if (unit.kind !== TOOL_FAMILY_KIND || unit.preset !== "off" || unit.override !== "inherit") return null;
  if (unit.entries.some((entry) => entry.stored === "not_known")) return null;
  const added = unit.entries.filter((entry) => entry.stored === "add").map((entry) => entry.name);
  return added.length ? added : null;
}

/**
 * How many tools of such a family the agent has in its build, where every
 * one of them is a tool added for it; null otherwise. Asked only of a unit
 * that a build has: a live agent's, or the last recorded one of an agent
 * that is not running. What the build has is the read's list of the unit's
 * tools (`tools`), not what is stored: a tool added since that build is
 * not in it. Where that list names no tool, or names one that is not
 * stored as added (the agent was built under another choice and keeps
 * what it has until its next build), the console cannot say that the
 * agent has the added tools and no other, and does not.
 */
function hasAddedAlone(unit: ToolUnit): number | null {
  const added = addedAlone(unit);
  if (!added) return null;
  const has = new Set(unit.tools);
  if (has.size === 0 || [...has].some((name) => !added.includes(name))) return null;
  return has.size;
}

/**
 * Whether such a family is one whose tools the read does not list for the
 * agent: the typed members say that it is in a build only by the tools
 * added for the agent, and the read names no tool that build has (the
 * list is empty or left out, which the gateway writes for neither a live
 * agent nor a recorded build, and which is not read as the whole family
 * where it occurs). The console then knows that the agent has, or had,
 * tools of the family, and not which: it says that and no more, neither
 * that the agent has the whole family nor that it has the added tools and
 * no other. A list that names a tool that is not an added one is another
 * case: the agent was built under another choice, and the plain head
 * stands.
 */
function addedAloneNotListed(unit: ToolUnit): boolean {
  return addedAlone(unit) !== null && unit.tools.length === 0;
}

/** A count of added tools in words: "the 1 added tool", "the 2 added
 * tools". */
function addedToolsWords(count: number): string {
  return `the ${count} added ${count === 1 ? "tool" : "tools"}`;
}

function markOf(unit: ToolUnit): ToolUnitMark {
  const { state, source } = unit.active;
  const live = source === "live";
  const has = live && state === "on";
  // The one way to "on": a live agent has it, and can use it. Where what it
  // has is the tools added for it alone, the mark says "partly"; where the
  // read does not list which tools of such a family it has, the mark claims
  // neither.
  if (has && unit.usable.state === "yes") {
    if (hasAddedAlone(unit) !== null) return "partly_on";
    return addedAloneNotListed(unit) ? "not_known" : "on";
  }
  // What a live agent has comes first: no reason beside it hides that.
  if (has && unit.usable.state === "no") return unit.usable.reason === CONNECTING ? "connecting" : "not_usable";
  if (has) return "use_not_known";
  if (notOffered(unit)) return "not_offered";
  if (unit.resolved.lock) return "locked";
  // A lock the console could not read is not "no lock".
  if (unit.resolved.lockUnreadable) return "not_known";
  // "Off" is said of now, as "On" is: only a live agent's answer says it. A
  // stored disable, and a next build that leaves the unit out, do not.
  if (live) return state === "off" ? "off" : "not_known";
  // An agent that is not running, whatever is stored for it and whatever
  // its next build includes.
  return source === "recorded" || source === "none" ? "not_running" : "not_known";
}

/** What is said of a family that is in a build only by the tools added
 * for the agent, where the read does not list the tools the agent has
 * ({@link addedAloneNotListed}). */
const TOOLS_OF_IT_NOW = "The agent has tools of it now";
const NOT_LISTED_WHICH = "which ones is not known";

/** What the agent has now, as the gateway says it. */
function nowLine(unit: ToolUnit, formatTime: (ms: number) => string): string {
  const { state, source, asOfMs } = unit.active;
  if (source === "live") {
    if (state === "on") {
      // A family that is on by the tools added for the agent alone: the
      // agent has those tools, not the family, and the line says so.
      const added = hasAddedAlone(unit);
      // The same family where the read lists no tool the agent has: it has
      // tools of it, and which is not said.
      if (added === null && addedAloneNotListed(unit)) {
        if (unit.usable.state === "yes") return `${TOOLS_OF_IT_NOW}; ${NOT_LISTED_WHICH}.`;
        if (unit.usable.state === "no") {
          const lead = `${TOOLS_OF_IT_NOW} but cannot use them`;
          return `${unit.usable.reason ? `${lead}: ${reasonWordsOf(unit, unit.usable.reason)}` : lead}. ${sentenceCase(NOT_LISTED_WHICH)}.`;
        }
        return `${TOOLS_OF_IT_NOW}; ${NOT_LISTED_WHICH}. Whether it can use them is not known.`;
      }
      const has = added !== null ? `The agent has ${addedToolsWords(added)} of it now and no other` : null;
      const them = added !== null && added > 1 ? "them" : "it";
      if (unit.usable.state === "yes") return has ? `${has}.` : "The agent has it now and can use it.";
      if (unit.usable.state === "no") {
        const lead = has ? `${has}, but cannot use ${them}` : "The agent has it now but cannot use it";
        return unit.usable.reason ? `${lead}: ${reasonWordsOf(unit, unit.usable.reason)}.` : `${lead}.`;
      }
      return has ? `${has}. Whether it can use ${them} is not known.` : "The agent has it now. Whether it can use it is not known.";
    }
    return state === "off" ? "The agent does not have it now." : "What the agent has now is not known.";
  }
  if (source === "recorded") {
    const when = asOfMs !== undefined ? `, ${formatTime(asOfMs)}` : "";
    if (state === "on") {
      // A family that was in the last build only by the tools added for
      // the agent: the read lists the tools of that build, and the line
      // says them, not the family. Where it lists none, the line says that
      // the agent had tools of the family and not which.
      const added = hasAddedAlone(unit);
      if (added !== null) return `The agent is not running. It had ${addedToolsWords(added)} of it and no other at its last build${when}.`;
      if (addedAloneNotListed(unit)) return `The agent is not running. It had tools of this at its last build${when}; ${NOT_LISTED_WHICH}.`;
      return `The agent is not running. It had this at its last build${when}.`;
    }
    if (state === "off") return `The agent is not running. It did not have this at its last build${when}.`;
    return "The agent is not running. What it had at its last build is not known.";
  }
  if (source === "none") return "The agent is not running, and no build of it is on record.";
  return "What the agent has now is not known.";
}

/** Whether handing the unit back to its profile lifts its lock: one lock
 * does. The memory tools are locked "not offered" where a build is known
 * to leave them out and the host gives the profile's agents no memory of
 * their own. Where the profile leaves the tools off, no choice mounts
 * them. Where it does not (it turns them on, or what it says is not
 * known), they are out because the record stores a disable: no enable
 * mounts them, but handing the disable back to the profile leaves no
 * stored switch, and the lock is gone with it. */
function resetLiftsLock(unit: ToolUnit): boolean {
  return isMemory(unit) && unit.resolved.lock === NOT_OFFERED && unit.preset !== "off";
}

function lockLine(unit: ToolUnit, lock: string): string {
  const locked = `Locked: ${reasonWordsOf(unit, lock)}.`;
  // The line says that no choice lifts the lock only where none does.
  if (resetLiftsLock(unit)) return locked;
  return `${locked} A choice made here does not lift it.`;
}

/** Whether "on" for a family's next build is something the console cannot
 * say of the family: a family is said to be included only where the record
 * enables it, or the profile turns it on and nothing is stored for it.
 * Every other family that `resolved` calls "on" is on by something the
 * console cannot name (tools added for the agent that cannot be read one by
 * one or that stand beside a stored disable, a profile or a stored word
 * that is not known, or nothing the typed members explain), and the family
 * is not said to be included from `resolved` alone. A unit that is no
 * family keeps the plain sentence. A family whose added tools are readable
 * is not asked: the line names those tools ({@link addedAlone}). */
function nextBuildNotSaid(unit: ToolUnit): boolean {
  if (unit.kind !== TOOL_FAMILY_KIND) return false;
  return !(unit.override === "enable" || (unit.preset === "on" && unit.override === "inherit"));
}

const NEXT_BUILD_OF_IT_NOT_KNOWN = "What its next build includes of it is not known.";

/** What the agent's next build includes, where that says more than what
 * it has now: always for an agent that is not running, and for a running
 * one where the two differ. Null where there is nothing to add. A family
 * that is in the next build by the tools added for the agent alone
 * ({@link addedAlone}) is not said to be included: the line says that the
 * build includes those tools only, with their count as the read stores
 * them, and it is said of a running agent too unless what the agent has
 * now is exactly those tools. Where a family is "on" by nothing the
 * console can name ({@link nextBuildNotSaid}), the line says that what the
 * build includes of it is not known, of a running agent too: what such an
 * agent has now cannot be shown to be what its next build includes. */
function nextBuildLine(unit: ToolUnit): string | null {
  const live = unit.active.source === "live";
  const { state, lock } = unit.resolved;
  if (lock) return lockLine(unit, lock);
  if (state !== "on" && state !== "off") return "What its next build includes is not known.";
  const added = state === "on" ? addedAlone(unit) : null;
  const notSaid = state === "on" && !added && nextBuildNotSaid(unit);
  if (live && unit.active.state === state && !notSaid && (!added || hasAddedAlone(unit) === added.length)) return null;
  const line = state === "off" ? "Its next build does not include it."
    : added ? `Its next build includes ${addedToolsWords(added.length)} only.`
    : notSaid ? NEXT_BUILD_OF_IT_NOT_KNOWN : "Its next build includes it.";
  // A running agent keeps its set until it is built again.
  return live && (unit.active.state === "on" || unit.active.state === "off") ? `${line} Until then it keeps what it has now.` : line;
}

/** What a new agent's first build includes, as the profile stands. */
function firstBuildLine(unit: ToolUnit): string {
  const { state, lock } = unit.resolved;
  if (lock) return lockLine(unit, lock);
  if (state === "on") return "As the profile stands, a new agent's first build includes it.";
  if (state === "off") return "As the profile stands, a new agent's first build does not include it.";
  return "What a new agent's first build includes is not known.";
}

/** A saved choice is a setting of the agent's record. It is no revoked
 * grant, and it does not reach an agent that is running. */
export const TOOL_CHOICE_IS_NO_REVOCATION =
  "A saved choice is a setting for the agent's next build: it takes no grant back and stops nothing the agent is doing now.";

/**
 * What a unit's row shows: one mark and the lines under it. `formatTime`
 * writes the time of a recorded build. The row is the read's: no form's
 * choice is an argument of it.
 *
 * The mark is "On" only where a live agent has the unit and can use it,
 * and "Off" only where a live agent does not have it: both are said of
 * now, and only the gateway's word of now says them. A unit that a live
 * agent has keeps the mark of what the agent has, whatever is stored,
 * locked or not offered for its next build; the rest is on lines of its
 * own. What the agent can do now is never said to be less than it is.
 * Nor more: a family that is on only by the single tools added for the
 * agent (its profile leaves it off, its record enables nothing) reads
 * "Partly on", with a line that says which the agent has, and its next
 * build is said to include those tools only ({@link addedAlone}).
 *
 * On a read for a profile alone there is no agent: the row says so, and
 * says what a new agent's first build includes. Whatever such an answer
 * says of an agent's state is not read.
 */
export function toolUnitShown(section: ToolsSection, unit: ToolUnit, formatTime: (ms: number) => string): ToolUnitShown {
  const agent = hasAgent(section);
  const mark = agent ? markOf(unit) : "no_agent";
  const lines = agent ? [nowLine(unit, formatTime)] : ["There is no agent yet."];
  // The memory tools in a build while the agent's own memory is withheld:
  // said whole for an agent, whatever it has now; for a new agent, beside
  // what its first build includes.
  const withheld = memoryWithheld(unit);
  const build = withheld && agent ? `Its next build includes the memory tools. ${MEMORY_WITHHELD}` : agent ? nextBuildLine(unit) : firstBuildLine(unit);
  if (build) lines.push(build);
  if (withheld && !agent) lines.push(MEMORY_WITHHELD);
  if (unit.resolved.lockUnreadable) lines.push("Whether something locks it is not known.");
  // Said once: the lock's line, or the line of what the agent cannot use,
  // may have said it already.
  const has = agent && unit.active.source === "live" && unit.active.state === "on";
  const said = unit.resolved.lock === NOT_OFFERED || (has && unit.usable.state === "no" && unit.usable.reason === NOT_OFFERED);
  if (notOffered(unit) && !said) lines.push(`${sentenceCase(reasonWordsOf(unit, NOT_OFFERED))}.`);
  // A disable that is stored while the agent still has the unit.
  if (has && unit.override === "disable") lines.push(TOOL_CHOICE_IS_NO_REVOCATION);
  if (unit.grantsUnreadable) lines.push("Whether it comes with a grant is not known.");
  else if (unit.grants.length) {
    // Said of the family: the gateway lists a family's grants whether it
    // is mounted or not, so this is no statement that the agent holds one.
    lines.push(`When an agent has it, it comes with ${unit.grants.length === 1 ? "a grant" : "grants"}: ${unit.grants.map(grantWords).join(", ")}.`);
  }
  return { mark, ...MARK_WORDS[mark], lines };
}

// ---------------------------------------------------------------------------
// Words: the choices of a row
// ---------------------------------------------------------------------------

/** One choice of a unit's row. */
export interface ToolChoiceOption {
  value: ToolChoice;
  label: string;
  hint: string;
  /** Whether the choice can be made here. A choice that cannot is shown
   * disabled with `why`; the stored choice stays shown as it is. */
  offered: boolean;
  why?: string;
}

/** The families that are more than a tool: one gives the agent authority
 * over other agents, the other over the team's shared work. This section
 * never stores an enable for one, whatever the read offers. It does offer
 * to hand one back to the profile, as for every family: that is no enable
 * of the agent's own, and the choice says what the agent's next build
 * then includes. */
const AUTHORITY_FAMILY_WORDS: Readonly<Record<string, string>> = {
  mob: "It cannot be enabled here: it lets an agent create and connect other agents, which is more than a tool.",
  workgraph: "It cannot be enabled here: it comes with a grant over the team's shared work, which is more than a tool.",
};

/** Messaging has no choice. This is said of the choice, not of what the
 * agent has now: the row's mark is the read's, as for every unit. */
const COMMS_WORDS = "It cannot be switched: every build includes it.";

/** The grants the gateway names, in words. */
const GRANT_WORDS: Readonly<Record<string, string>> = {
  workgraph_namespace: "the team's shared work",
  spawn_profiles: "creating agents of the team's profiles",
};

/** A grant in words: the console's own for the ones it knows, the token's
 * own words for another. */
function grantWords(grant: string): string {
  return wordsOf(GRANT_WORDS, grant) ?? plainWords(grant);
}

/** What the profile says of a unit. */
function profileWords(preset: string): string {
  if (preset === "on") return "The profile turns it on.";
  if (preset === "off") return "The profile leaves it off.";
  return "What the profile says is not known.";
}

/**
 * What following the profile means for the agent's build: said with the
 * choice, so that handing a unit back to the profile is never silent
 * about what comes back with it. The profile's word alone does not decide
 * a build: where a lock stands, or the host does not offer the unit, the
 * sentence says what the profile says and that a lock applies, and
 * nothing of the build (a family the profile's grant gate names is
 * mounted closed whatever the profile's switch says, so "the profile
 * leaves it off" predicts no build of it). It does not say that the lock
 * holds whatever is chosen: a disable takes such a family out with its
 * gate. Where the console could not
 * read whether something locks the unit it says what the profile says and
 * nothing more.
 *
 * `added` says that the sentence stands beside the unit's tools one by
 * one, as a choice of a row does: where the profile leaves the family off
 * and tools of it are added for the agent ({@link addedAlone}), following
 * the profile does not take them out of the agent's next build, and the
 * sentence does not say that the build leaves the family out. A reset
 * hands the added tools back with the families, and says the profile's
 * word alone.
 */
function inheritHint(unit: ToolUnit, build: "next" | "first", added: "kept" | "handed_back"): string {
  if (unit.resolved.lockUnreadable) return profileWords(unit.preset);
  // A choice's hint never says that a lock applies to the choice that
  // lifts it: there it says what the profile gives, as where nothing locks.
  if ((unit.resolved.lock || notOffered(unit)) && !resetLiftsLock(unit)) return `${profileWords(unit.preset)} A lock applies to it.`;
  if (unit.preset === "on") return `The profile turns it on: the agent's ${build} build includes it.`;
  if (unit.preset === "off") {
    if (added === "kept" && build === "next" && unit.resolved.state === "on" && addedAlone(unit)) {
      return "The profile leaves it off: the agent's next build includes only the tools added below.";
    }
    return `The profile leaves it off: the agent's ${build} build does not include it.`;
  }
  return `What the profile says is not known, so what the agent's ${build} build includes is not known.`;
}

/** The switch's reason where the gateway takes a whole family's enable
 * from an administrator or from the host itself, and this caller is a
 * person it judges by a rule: the same token as an entry's, on the unit's
 * switch. */
const SWITCH_ACCESS_DENIED = "access_denied";

/** Who gives a whole family, said where a person under a rule is refused
 * its enable: an administrator the host's access settings list, and the
 * host's own caller. It says who gives one by the gateway's rule, and
 * promises nobody: it is said also where the page does not say whether an
 * administrator is listed. */
const FAMILY_GIVEN_BY = "a whole family is given by an administrator of this host's access settings or by the host itself";

/** The same on a host whose page says that it lists no administrator: the
 * sentence names none and promises none. */
const FAMILY_NO_ADMINISTRATOR = "no administrator is listed in this host's access settings";

/**
 * Why an enable is not offered, in one sentence. The switch's reason is
 * said in its own words. One reason has a sentence of its own:
 * `access_denied` on the switch is the gateway's answer to a person who
 * holds single tools by a rule and asks for a whole family, and the
 * sentence says who gives one (an administrator, or the host itself), or,
 * where the page says that the host lists none, that none is listed.
 * Every other reason reads as it did.
 */
function refusedChoice(verb: "enabled", unit: ToolUnit, agent: boolean, access: ToolsAccessSaid): string {
  const reason = unit.switchable.reason;
  if (reason === SWITCH_ACCESS_DENIED) return `It cannot be ${verb} here: ${access === "no" ? FAMILY_NO_ADMINISTRATOR : FAMILY_GIVEN_BY}.`;
  if (reason) return `It cannot be ${verb} here: ${reasonWordsOf(unit, reason)}.`;
  return agent ? `It cannot be ${verb} for this agent.` : `It cannot be ${verb} for a new agent.`;
}

/**
 * The two choices of a unit's row, each with whether it can be made here
 * and, where it cannot, why: as the profile says, and enable. There is no
 * third: nothing is removed from what a profile gives, so no row has a
 * control that takes a family away, whatever the answer says of one. A
 * record an earlier build wrote may still hold a `disable`; its row says
 * so, and offers to hand the family back to the profile. Whether a choice
 * can be made is the gateway's answer (the section's state and the unit's
 * `switchable`); the console only withholds more: a kind of unit it cannot
 * write, messaging, and an enable of the two families that are more than a
 * tool. "As the profile says" is offered for every family the section may
 * change. A section that is read-only has no choice at all.
 */
export function toolChoiceOptions(section: ToolsSection, unit: ToolUnit): ToolChoiceOption[] {
  if (!editable(section)) return [];
  const agent = hasAgent(section);
  const build = buildWord(section);
  const whom = agent ? "this agent" : "the new agent";
  const options: ToolChoiceOption[] = [
    { value: "inherit", label: "As the profile says", hint: inheritHint(unit, build, "kept"), offered: true },
    { value: "enable", label: `Enable for ${whom}`, hint: `Its ${build} build includes it, unless something locks it.`, offered: unit.switchable.enable },
  ];
  if (unit.kind !== TOOL_FAMILY_KIND) {
    return options.map((option) => ({ ...option, offered: false, why: "This console cannot change it." }));
  }
  if (unit.id === "comms") return options.map((option) => ({ ...option, offered: false, why: COMMS_WORDS }));
  // A choice that only restates what the profile gives is still a choice a
  // person can make; its hint says that the profile gives this already. The
  // choice the record already holds is another matter where the save does
  // not move the agent: the host keeps it stored, and the hint says that.
  const restated = (option: ToolChoiceOption): ToolChoiceOption => {
    if (!toolChoiceRestatesProfile(unit, option.value)) return option;
    if (carriesWhatIsStored(section) && unit.override === option.value) {
      return { ...option, hint: "This agent's own choice, as stored. The profile gives the same now." };
    }
    return { ...option, hint: `The profile already ${unit.preset === "on" ? "turns it on" : "leaves it off"}: the host keeps this choice as following the profile.` };
  };
  return options.map((option) => {
    if (option.value === "enable") {
      const authority = wordsOf(AUTHORITY_FAMILY_WORDS, unit.id);
      if (authority) return { ...option, offered: false, why: authority };
      return option.offered ? restated(option) : { ...option, why: refusedChoice("enabled", unit, agent, section.tools.accessConfigured) };
    }
    return option;
  });
}

/**
 * Whether `choice` for `unit` only restates what the agent's profile gives
 * already: an enable of a family the profile turns on, a disable of one it
 * leaves off. The gateway does not store such a choice (the agent keeps
 * following its profile in that family), and it decides what restates by
 * the build's own rule. This is the console's reading of the same facts of
 * the read, used to say so beside the choice and to not send a save that
 * would change nothing. It is never used to drop a choice from a save.
 * Under a lock the console does not say it: a disable of a family of the
 * profile's grant gate is stored (it takes the family out with its gate),
 * and what a lock does to another choice is the gateway's to say.
 */
export function toolChoiceRestatesProfile(unit: ToolUnit, choice: ToolChoice): boolean {
  if (unit.kind !== TOOL_FAMILY_KIND) return false;
  if (unit.resolved.lock || unit.resolved.lockUnreadable || notOffered(unit)) return false;
  return (choice === "enable" && unit.preset === "on") || (choice === "disable" && unit.preset === "off");
}

/** What is stored for a unit, in words: a statement of the record, never
 * of what the agent has. A read that does not say what is stored is not
 * read as "it follows the profile". On a read for a profile alone nothing
 * is stored for anyone: a new agent follows the profile, whatever the
 * answer says of a stored choice. */
export function toolStoredChoiceWords(section: ToolsSection, unit: Pick<ToolUnit, "preset" | "override">): string {
  if (!hasAgent(section)) return `A new agent follows the profile. ${profileWords(unit.preset)}`;
  if (unit.override === "inherit") return `It follows the profile. ${profileWords(unit.preset)}`;
  if (!unit.override || unit.override === "not_known") return "What is stored for this agent is not known.";
  return `This agent's own choice: ${STORED_CHOICES.includes(unit.override) ? unit.override : plainWords(unit.override)}.`;
}

/** What a unit's row offers beside its state. */
export type ToolUnitControl =
  /** The three choices, each offered or not. */
  | { kind: "choices"; options: ToolChoiceOption[] }
  /** No control: what is stored, in words, and why this row has no
   * choice where the reason is the row's own (the section says its own). */
  | { kind: "read_only"; stored: string; why?: string };

/**
 * The control of a unit's row. In a section that is read-only a row has
 * none: it says what is stored and shows nothing that looks like a choice.
 * So does a row no choice can be made for (messaging, a kind of unit this
 * console cannot write).
 */
export function toolUnitControl(section: ToolsSection, unit: ToolUnit): ToolUnitControl {
  const stored = toolStoredChoiceWords(section, unit);
  const options = toolChoiceOptions(section, unit);
  if (options.some((option) => option.offered)) return { kind: "choices", options };
  const why = options.find((option) => option.why)?.why;
  return { kind: "read_only", stored, ...(why ? { why } : {}) };
}

// ---------------------------------------------------------------------------
// Words: the section
// ---------------------------------------------------------------------------

/** When an agent is built anew, said once in the section of an agent: the
 * rows and the sentences after a save say "next build" and no more. The
 * occasions are the gateway's reference's: an operator builds a member
 * anew by archiving and unarchiving the agent (it is built the next time
 * it runs) and by restarting the gateway; the runtime does on occasions of
 * its own, among them a wake from dormancy, a respawn or a resume, and a
 * run after a move to another profile, and a reload that has to rebuild a
 * member. The reference names them "among" the occasions, so the sentence
 * opens as an example and does not read as the whole list. It names
 * occasions and promises no moment. */
export const TOOLS_NEXT_BUILD_OCCASIONS = "For example, an agent is built anew when it next wakes or is resumed, when it next runs after a move to another profile or after it is archived and unarchived, and when its gateway restarts. Until then a running agent keeps the tools it has.";

/** Said at the head of the section, always. */
export function toolsSectionNotes(section: ToolsSection): string[] {
  const grants = "A choice made here connects the agent to no other agent. Where a tool comes with a grant, its row says so.";
  if (!hasAgent(section)) {
    return [
      "These choices are the new agent's own. The shared profile is not changed here, and other agents of the profile keep its tools.",
      grants,
    ];
  }
  return [
    "These choices are this agent's own. The shared profile is not changed here, and other agents of the profile keep its tools.",
    grants,
    TOOL_CHOICE_IS_NO_REVOCATION,
    TOOLS_NEXT_BUILD_OCCASIONS,
  ];
}

/** What the reset says it does. */
export const TOOLS_RESET_LABEL = "Reset to profile defaults";

/**
 * What a reset hands back, said before it is made: each family that goes
 * back to the profile with what the agent's build then includes, and that
 * choices the console has no row for are cleared too. Empty where no
 * reset is offered.
 */
export function toolsResetEffects(section: ToolsSection, draft: ToolOverrides): string[] {
  if (!toolsResetOffered(section, draft)) return [];
  const build = buildWord(section);
  const lines: string[] = [];
  let unlisted = 0;
  const families = new Set(Object.keys(draft.families));
  for (const unit of section.tools.units) {
    if (unit.kind !== TOOL_FAMILY_KIND || !families.delete(unit.id)) continue;
    lines.push(`${toolUnitTitle(unit)} goes back to the profile. ${inheritHint(unit, build, "handed_back")}`);
  }
  unlisted = families.size;
  if (unlisted === 1) lines.push("1 more stored choice, for a tool this agent's host did not list, is cleared too.");
  else if (unlisted > 1) lines.push(`${unlisted} more stored choices, for tools this agent's host did not list, are cleared too.`);
  const added = addedTools(draft);
  if (added.length) {
    const titles = added.map((name) => entryNamed(section, name)?.title ?? name);
    lines.push(`${added.length === 1 ? "The added tool is" : "The added tools are"} handed back: ${listed(titles)}.`);
  }
  if (Object.keys(draft.rest).length) lines.push("Stored choices of a kind this console cannot show are cleared too.");
  return lines;
}

// ---------------------------------------------------------------------------
// Where a refusal belongs
// ---------------------------------------------------------------------------

/** The unit a refusal names, or the single tool, where it names one; a
 * refusal of the member as a whole names neither. */
export interface ToolsRefusalTarget {
  unit?: { kind: string; id: string };
  /** The place of the tool in the list the request sent, and its name
   * where the caller handed the member that was sent. */
  tool?: { index: number; name?: string };
}

/**
 * Whether a refusal's `field` (a path into the request the form wrote) is
 * the tool choices, and which unit or tool of them. `agents[0].tool_overrides`
 * on a create and `set.tool_overrides` on an update are the member; a path
 * that goes on to `.families.<family>` names that family's row (the id is
 * everything after `families.`), and one that goes on to `.tools[i]` names
 * the tool at that place of the list that was sent. `sent` is the member
 * the request carried: the tool's name is read from it, and from nothing
 * else. Null for every other path: the refusal then belongs to another
 * field.
 */
export function toolsRefusalTarget(change: "create" | "update", path: string | undefined, sent?: unknown): ToolsRefusalTarget | null {
  if (!path) return null;
  const member = change === "create" ? `agents[0].${TOOL_OVERRIDES_MEMBER}` : `set.${TOOL_OVERRIDES_MEMBER}`;
  if (path === member) return {};
  if (!path.startsWith(`${member}.`)) return null;
  const inner = path.slice(member.length + 1);
  const family = /^families\.(.+)$/.exec(inner);
  if (family) return { unit: { kind: TOOL_FAMILY_KIND, id: family[1] } };
  const tool = /^tools\[(\d+)\]$/.exec(inner);
  if (!tool) return {};
  const index = Number(tool[1]);
  const names = rawOf(sent)?.tools;
  const name = Array.isArray(names) ? textOf(names[index]) : undefined;
  return { tool: { index, ...(name ? { name } : {}) } };
}

/** The features a refused switch of one family names, in words. What was
 * not done (nothing changed; the agent not created) follows each. */
const FAMILY_REFUSAL_WORDS: Readonly<Record<string, string>> = {
  tool_family_always_on: "Messaging cannot be switched for one agent: every agent has it.",
  tool_family_grants_authority: "This gives an agent authority beyond a tool, and it cannot be enabled for one agent.",
  tool_family_not_offered_by_host: "This team does not offer that tool, so it cannot be enabled.",
  tool_family_grant_required: "This tool needs a grant that has not been given, and a choice made here gives none.",
};

/** The actions the gateway names where it takes no tool choices from the
 * caller: its own refusal, and not one of the family of agent changes. A
 * hand-back, a change that carries stored choices, and an add of a single
 * tool need the first; an add also needs the second for that tool, which a
 * rule writes per tool (`agent.tools.assign:<tool name>`), so a refusal
 * may name the action that way. */
const TOOLS_ACCESS_ACTIONS: readonly unknown[] = ["agent.tool_grants.manage", "agent.tools.assign"];

/**
 * Whether a refusal is the gateway's own refusal of a caller it takes no
 * tool choices from. The gateway answers so a change that names tool
 * choices, a change that would carry the choices an agent's record holds,
 * and the plan of either: asked of a plan, it is the gateway's judgment of
 * the change as planned, and is kept as the refusal it is. Told by the
 * refusal's kind and the action it names, never by its words.
 */
export function toolsAccessRefused(refusal: { kind: string; data?: Raw }): boolean {
  if (refusal.kind !== "access_denied") return false;
  const action = (refusal.data ?? {}).action;
  return TOOLS_ACCESS_ACTIONS.includes(action) || (typeof action === "string" && toolsAssignEntryTool(action) !== null);
}

/**
 * Whether a refused save or create leaves the Tools section the form has
 * open unfit to choose in: the gateway refused this person (for the tools,
 * or for the change itself), so what the section read of this person's
 * standing before the save is not known to stand any more. The form then
 * has the section read again, and what it offers is what the gateway says
 * now ({@link toolsAccessRefused} says where the refusal itself is shown).
 * A refusal by the host's rules, or of the request, says nothing of the
 * person, and the section stays as it was read. Told by the refusal's
 * kind, never by its words.
 */
export function toolsReadOutdatedBy(refusal: { kind: string; field?: string }): boolean {
  return refusal.kind === "access_denied" || toolsChangeNotHeld(refusal);
}

/** The members of a request at which the gateway asks a person's right on
 * an agent's tools: the one that names tool choices (of an update, and of
 * an agent a create makes), and the ones through which an update carries
 * the choices an agent's record holds (a move, a change of its labels). */
const TOOLS_RIGHT_MEMBERS = /^(?:set\.(?:tool_overrides|profile|labels|labels_remove)|agents\[\d+\]\.tool_overrides)$/;

/**
 * Whether a refusal is the gateway's refusal of a change of tools that it
 * does not put to a person's decision for the caller: the host's rules
 * would have a person decide the request, and the gateway holds no change
 * of an agent's tools that a person asked under their own right on the
 * agent (someone it judges nothing of, an administrator, is held as ever).
 * Nothing was held and nothing written. Told by the refusal's kind
 * together with the member it names ({@link TOOLS_RIGHT_MEMBERS}), never
 * by its words: the same kind with no member named is the team's own
 * (nobody can be asked; the decision could not be recorded), which keeps
 * the kind's own sentence. A READ that says the kind is NOT told as this
 * case: its refusal carries no member, and the gateway gives the read the
 * same kind where nobody's request is sent for approval. The read-only
 * section therefore says its plain sentence ({@link toolsSection}).
 */
export function toolsChangeNotHeld(refusal: { kind: string; field?: string }): boolean {
  return refusal.kind === "approval_unavailable" && typeof refusal.field === "string" && TOOLS_RIGHT_MEMBERS.test(refusal.field);
}

/** What the console says of {@link toolsChangeNotHeld}: of a save that
 * named tool choices, of a save that would carry stored ones, and of a
 * create. Each says that this host requires a person's approval for the
 * change, that a change of tools this person makes cannot be sent for
 * approval (the gateway holds none for a decision), that nothing was
 * made, and who can ask for it: under the rule the sentence states a
 * person decides the change, so nobody can make it at once, and an
 * administrator's request is itself sent for approval.
 *
 * These three sentences are the only ones of the form that name a role.
 * The refusal they say, the kind WITH its member, is by the gateway's
 * contract exactly the case of a caller who is no administrator, and the
 * gateway's own detail names the administrator. The read-only section
 * names no role: its read does not say which case it is.
 * Every other sentence of the form names no role, and none says that only
 * administrators may change tools: who may is the host's access settings'
 * to say. */
const NOT_HELD_SAVE_WORDS = "This host requires a person's approval for this change, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed.";
const NOT_HELD_CARRIED_WORDS = "This agent has tool choices of its own, and this change would carry them. This host requires a person's approval for it, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed.";
const NOT_HELD_CREATE_WORDS = "This host requires a person's approval for this new agent, and a new agent's tool choices that you make cannot be sent for approval. The agent was not created.";
const NOT_HELD_ASK = "An administrator of this host can ask for it, and that request is sent for approval.";
const NOT_HELD_CREATE_ASK = "An administrator of this host can ask to create it with them, and that request is sent for approval.";

/** One of those sentences whole. Who can ask is said as the gateway's
 * contract has it, but for one case: where the page the form read says
 * that the host lists no admin, there is no administrator to name, and the
 * sentence says that nobody can.
 *
 * Where the page does not say whether an administrator is listed, or no
 * page was read (the Tools section was never opened), this sentence still
 * names the administrator, while the sentence of a caller the surface
 * refuses ({@link accessRefusedWords}) stops at the caller. The two differ
 * on purpose. That sentence would promise that someone else is allowed,
 * which only the page can say. This one repeats what the refusal itself
 * says: the kind with its member is the gateway's answer to a caller who
 * is no administrator on a host where an administrator's request is sent
 * for approval, so the refusal is the word that one can ask. */
function notHeldWords(lead: string, ask: string, access: ToolsAccessSaid | undefined): string {
  return `${lead} ${access === "no" ? TOOLS_NOBODY_CAN_ADD : ask}`;
}

/** A refused switch of one family in words: the family's feature, and for
 * an enable of the memory tools that is "not offered" the host's reason
 * (see {@link MEMORY_NOT_GIVEN}). */
function familyRefusalWords(feature: string, unit: { kind: string; id: string }): string | undefined {
  if (feature === "tool_family_not_offered_by_host" && isMemory(unit)) {
    return `${sentenceCase(MEMORY_NOT_GIVEN)}, so the memory tools cannot be enabled.`;
  }
  return wordsOf(FAMILY_REFUSAL_WORDS, feature);
}

/** A feature of the gateway's closed set of reasons in its one sentence
 * (lib/network.ts): what a refusal of a single tool, or of the tool choices
 * as a whole, names. Undefined for a feature outside the set. */
function reasonRefusalWords(feature: string): string | undefined {
  const token = toolReasonTokenOf(feature);
  return token ? toolReasonSentence(token) : undefined;
}


const TOOLS_NOT_READ_WORDS = "The team could not read the tool choices as they were sent. Nothing was changed; read the agent again and make the choice once more.";
const NEW_AGENT_TOOLS_NOT_READ_WORDS = "The team could not read the tool choices as they were sent. The agent was not created; read the profile's tools again and make the choice once more.";

/**
 * The console's sentence for a refused save that carried tool choices,
 * where the refusal is of them; null for a refusal of something else and
 * for one this console has no words for (the form then says the refusal's
 * own kind as for every other change). `onlyTools` says that the save
 * carried nothing but tool choices: two refusals name no field of them (an
 * update that changes nothing; the request parser's) and are said of the
 * tool choices only then. Every sentence says that nothing was changed:
 * each of these refusals is answered before anything is written. The
 * refusal's token is never in the sentence; the gateway's own words are
 * under Details.
 *
 * `create` says that the refused request was the New agent form's create:
 * the sentences then say that the agent was not created, and only a
 * refusal at the create's own member is read as one of its tool choices.
 *
 * `reset` says that the tool choices the save carried were a reset (no
 * choice of the agent's own is left): the host's rules refuse it as a
 * change of the agent's tool choices as it is, and the sentence says that
 * a reset is one.
 */
export function toolsRefusalWords(
  refusal: { kind: string; field?: string; data?: Raw },
  sent: { onlyTools: boolean; create?: boolean; reset?: boolean; access?: ToolsAccessSaid },
): string | null {
  if (sent.create) return createRefusalWords(refusal, sent.access);
  const data = refusal.data ?? {};
  const target = toolsRefusalTarget("update", refusal.field) ?? toolsRefusalTarget("create", refusal.field);
  // Not put to a decision: said here where the refusal is at the tool
  // choices the save named. At a move or a change of labels it is the
  // sentence of a change that would carry stored choices
  // ({@link toolChoicesCarriedRefusalWords}).
  if (toolsChangeNotHeld(refusal)) return target ? notHeldWords(NOT_HELD_SAVE_WORDS, NOT_HELD_ASK, sent.access) : null;
  if (refusal.kind === "unsupported") {
    const feature = textOf(data.feature);
    if (!feature || !target) return null;
    // A single tool, or the tool choices as a whole: the reason's sentence.
    const said = target.unit ? familyRefusalWords(feature, target.unit) ?? reasonRefusalWords(feature) : reasonRefusalWords(feature);
    return said ? `${said} Nothing was changed.` : null;
  }
  if (refusal.kind === "invalid_request") {
    const problem = textOf(data.problem);
    if (target?.unit) return "The team does not know this tool, or this choice for it. Nothing was changed; read the agent again.";
    if (target) return problem === "malformed" ? TOOLS_NOT_READ_WORDS : null;
    if (!sent.onlyTools) return null;
    if (problem === "empty" && refusal.field === "set") {
      return "Nothing was changed: the tool choices you made are what the profile already gives, so the agent keeps the choices it has.";
    }
    return problem === "malformed" && !refusal.field ? TOOLS_NOT_READ_WORDS : null;
  }
  if (refusal.kind === "change_denied") {
    if (refusal.field || data.change !== "tools") return null;
    if (sent.reset) {
      return "The host's rules do not allow a change of this agent's tool choices as it is now, and a reset is one. Nothing was changed, and asking again changes nothing.";
    }
    // What was refused, and no more. The host's rules select an agent by
    // what it is, and an update is asked for the agent as it is and as the
    // update leaves it: the same choices may be allowed after another
    // change, or without the one this save makes beside them. So the
    // sentence says neither that the rules allow no tool choices to any
    // agent, nor that asking again changes nothing.
    return sent.onlyTools
      ? "The host's rules do not allow these tool choices. Nothing was changed."
      : "The host's rules do not allow these tool choices with this change. Nothing was changed.";
  }
  if (refusal.kind === "access_denied") {
    return toolsAccessRefused(refusal)
      ? accessRefusedWords("You may not change this agent's tools. Nothing was changed.", "Only someone the host's access settings allow to change them can.", sent.access)
      : null;
  }
  return null;
}

/**
 * The console's sentence for a refused save that carried NO tool choice,
 * of an agent whose record holds some: a change that would carry the
 * stored choices onto what it makes of the agent (a move to another
 * profile, for one) is a change of tools too, and is refused as one, with
 * no field. The refusal's own kind says only that the change is not
 * allowed; the stored tool choices are the reason, and the sentence says
 * so, that nothing was changed, and what makes the change possible. It does
 * not say that asking again changes nothing: asking again with the choices
 * reset does. Null for every other refusal. The caller hands it a refusal
 * only for a save that carried no tool choice of an agent that stores some.
 * `save.relabel` says that the save changed the agent's labels, with a
 * move or without one: the sentence then says what a reset in the same
 * save does, and what it leaves to the host's rules. `save.access` is
 * what the page the form read says of the host's access configuration: a
 * caller who is refused is told that someone else can ask only where the
 * page says that the host lists an admin, and that nobody can where it
 * says that it lists none.
 */
export function toolChoicesCarriedRefusalWords(
  refusal: { kind: string; field?: string; data?: Raw },
  save: { relabel?: boolean; access?: ToolsAccessSaid } = {},
): string | null {
  // Not put to a decision: the one refusal of a carried set that names a
  // member, the move or the labels the change was sent in.
  if (toolsChangeNotHeld(refusal)) return /^set\.(?:profile|labels|labels_remove)$/.test(refusal.field ?? "") ? notHeldWords(NOT_HELD_CARRIED_WORDS, NOT_HELD_ASK, save.access) : null;
  if (refusal.field) return null;
  const data = refusal.data ?? {};
  if (refusal.kind === "change_denied" && data.change === "tools") {
    // A save that changed the agent's labels, whether or not it also moved
    // it. With a
    // reset in the same save the stored choices are no longer a reason to
    // refuse it, and that is all the reset does: the host's rules then
    // decide the change of the labels itself. By the host they make it,
    // hold it for a person's decision, or refuse it. So the sentence names
    // all three, promises none, and does not say that the change can then
    // be made.
    if (save.relabel) {
      return "The agent has tool choices of its own, and the host's rules do not allow them for the agent as this change would leave it. Nothing was changed. With its tool choices reset to its profile's in the same save, they no longer stand in the way: the host's rules then decide the change of its labels, and may make it, send it for a person's approval, or refuse it.";
    }
    return "The agent has tool choices of its own, and the host's rules do not allow them for the agent as this change would leave it. Nothing was changed. With its tool choices reset to its profile's in the same save, the change can be made.";
  }
  if (toolsAccessRefused(refusal)) {
    return accessRefusedWords(
      "The agent has tool choices of its own, and this change would carry them: you would have to be allowed to change this agent's tools both as it is now and as this change would leave it, and you are not. Nothing was changed.",
      "Someone who may change this agent's tools can ask for this change, or first for a reset of its tool choices, and the host's rules then decide what they ask.",
      save.access,
    );
  }
  return null;
}

/** The same for the New agent form's create. No agent is placed from that
 * form, and a create is never one that changes nothing: neither has a
 * sentence here. */
function createRefusalWords(refusal: { kind: string; field?: string; data?: Raw }, access?: ToolsAccessSaid): string | null {
  const data = refusal.data ?? {};
  const target = toolsRefusalTarget("create", refusal.field);
  if (toolsChangeNotHeld(refusal)) return target ? notHeldWords(NOT_HELD_CREATE_WORDS, NOT_HELD_CREATE_ASK, access) : null;
  if (refusal.kind === "unsupported") {
    const feature = textOf(data.feature);
    if (!feature || !target) return null;
    // No agent is placed from the New agent form.
    const reason = feature === PLACED_AGENT_FEATURE ? undefined : reasonRefusalWords(feature);
    const said = target.unit ? familyRefusalWords(feature, target.unit) ?? reason : reason;
    return said ? `${said} The agent was not created.` : null;
  }
  if (refusal.kind === "invalid_request") {
    if (target?.unit) return "The team does not know this tool, or this choice for it. The agent was not created; read the profile's tools again.";
    return target && textOf(data.problem) === "malformed" ? NEW_AGENT_TOOLS_NOT_READ_WORDS : null;
  }
  if (refusal.kind === "change_denied") {
    return !refusal.field && data.change === "tools"
      ? "The host's rules do not allow these tool choices for the new agent. The agent was not created."
      : null;
  }
  if (refusal.kind === "access_denied") {
    return toolsAccessRefused(refusal)
      ? accessRefusedWords("You may not choose this new agent's tools. The agent was not created.", "Only someone the host's access settings allow to choose them can.", access)
      : null;
  }
  return null;
}
