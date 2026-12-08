// An agent's own tool choices against the scripted identity family
// (fixtures/scripted-identity-family.cjs): the read of an agent's tool
// units, and the `tool_overrides` member of a create, an update, a plan and
// the record. The family answers in the wire's own shapes; the console's
// model (lib/agent-tools.ts) reads them, makes the section and builds the
// requests. The script stands in for a gateway, and is none: the rows pin
// that the script and the model meet.
//
// EVERY ROW HERE IS A MOCK ROW, AND NO ROW HERE IS EVIDENCE OF WHAT THE
// GATEWAY DOES. A read, a save or a refusal below is the script's, and
// each group is named so. A form that saves against this script is a mock
// of a form; nothing here shows a save through a gateway. The script
// follows the gateway's read and write as this tree has them, read in
// their source. Each row that rests on something the script takes from the
// gateway says so above it, by the script's own marks [A1] to [A24]
// (listed at the head of the fixture): "source" is the gateway's source in
// this tree, "document" its document, "stated" what was described for the
// gateway's side and not read in its source, "script" the script's own,
// and "seen" what a gateway
// built from this tree answered the same request, laid beside the script's
// answer outside these rows. A row marked "seen" is still a row over the
// script: it pins that the script answers as that gateway did.
//
// Three working defaults of this code (a stored choice reaches an
// agent at its next build and nothing is revoked at the next call; nobody
// enables shared work items or team management for one agent; a record
// without a choice keeps its bytes and a reset takes the member off) are
// what the gateway in this tree does, and the rows act them out; none of
// them is these rows' to decide.

import { describe, expect, it } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import {
  createToolOverridesMember,
  noStoredToolOverrides,
  parseAgentTools,
  parseToolOverrides,
  toolChoiceOptions,
  toolDraftOf,
  toolUnitControl,
  toolUnitShown,
  toolsCreateOf,
  toolsRefusalTarget,
  toolsSection,
  updateToolOverridesMember,
  withToolChoice,
  withoutToolChoices,
  type ToolChoice,
  type ToolOverrides,
  type ToolsSection,
} from "./agent-tools";
import { identityRefusalOf, parseAgentRecord, parseChangePlan, parseIdentityOutcome } from "./identity-changes";

type Family = ReturnType<typeof createScriptedIdentityFamily>;
type Wire = Record<string, unknown>;

const at = (ms: number) => `at ${ms}`;

/** A family with one agent the team keeps at run time beside its two own. */
function family(): Family {
  const made = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
  made.seed({ name: "scout", display_name: "Scout", profile: "worker" });
  made.seed({ name: "ranger", display_name: "Ranger", profile: "worker" });
  return made;
}

/** A call's result; a refusal or a lost call fails the row. */
function result(of: Family, method: string, params: Wire = {}): Wire {
  const answer = of.handle(method, params);
  if (!answer || answer.error || answer.lost) throw new Error(`${method}: ${JSON.stringify(answer)}`);
  return answer.result as Wire;
}

/** The error a refused call is answered with. */
function refused(of: Family, method: string, params: Wire): { code: number; message: string; data: Wire } {
  const answer = of.handle(method, params);
  if (!answer?.error) throw new Error(`${method} was not refused: ${JSON.stringify(answer)}`);
  return answer.error as { code: number; message: string; data: Wire };
}

/** The section of one agent: the read of its tools and its record, read now, with the record's digest. */
function sectionOf(of: Family, name: string): ToolsSection {
  const tools = parseAgentTools(result(of, "meta/identity/tools", { name }), { name });
  if (!tools) throw new Error("the read is an answer");
  const record = result(of, "meta/identity/get", { name });
  return toolsSection(tools, parseToolOverrides(record.tool_overrides), record.spec_digest as string);
}

/** The section of a new agent of `profile`. */
function newSectionOf(of: Family, profile: string): ToolsSection {
  const tools = parseAgentTools(result(of, "meta/identity/tools", { profile }), {});
  if (!tools) throw new Error("the read is an answer");
  return toolsSection(tools, noStoredToolOverrides());
}

const unitOf = (section: ToolsSection, id: string) => {
  const found = section.tools.units.find((entry) => entry.id === id);
  if (!found) throw new Error(`the read lists ${id}`);
  return found;
};

const rowOf = (of: Family, name: string, id: string) => {
  const section = sectionOf(of, name);
  return toolUnitShown(section, unitOf(section, id), at);
};

/** The form after `choices`, from what the record holds. */
function drafted(section: ToolsSection, choices: Array<[string, ToolChoice]>): ToolOverrides {
  return choices.reduce((draft, [id, choice]) => withToolChoice(section, draft, unitOf(section, id), choice), toolDraftOf(section));
}

let requests = 0;

/** Save a form of one agent as the Edit form will: the member the model builds, at the record's digest. */
function save(of: Family, name: string, draft: ToolOverrides): Wire {
  const section = sectionOf(of, name);
  const member = updateToolOverridesMember(section, draft);
  if (!member.changed) throw new Error("the form holds a change");
  requests += 1;
  return result(of, "meta/identity/update", {
    request_id: `tools-${requests}`,
    name,
    expected_spec_digest: result(of, "meta/identity/get", { name }).spec_digest,
    set: { tool_overrides: member.value },
  });
}

/** Store a member past the model, as a request written by hand. The model builds no `disable` (no row offers
 * one); the script still takes one, and a record an earlier build wrote may hold one: the rows that need such a
 * record write it here. */
function storePast(of: Family, name: string, toolOverrides: Wire): Wire {
  requests += 1;
  return result(of, "meta/identity/update", {
    request_id: `tools-past-${requests}`,
    name,
    expected_spec_digest: result(of, "meta/identity/get", { name }).spec_digest,
    set: { tool_overrides: toolOverrides },
  });
}

/** Whether the outcome of a change says anything of the agent's tools: the gateway's outcome has no such member. */
const saysOfTools = (outcome: Wire) => "tools" in (((outcome.agents as Wire[]) ?? [])[0] ?? {});

/** The one sentence every `unsupported` refusal says, as its message and as its detail. */
const UNSUPPORTED = "The request needs something this release does not support: leave it out.";

describe("mock family: the read of an agent's tools, as the scripted family answers it", () => {
  // [A11] source, document: the read's top-level members, with the row's digest and revision; the order of the units.
  it("is an answer the model reads whole, for an agent and for a profile alone", () => {
    const of = family();
    const raw = result(of, "meta/identity/tools", { name: "scout" });
    // Stated (the contract of the page members, not read in the gateway's source): the script stands for a host whose
    // access configuration lists an admin, and says so.
    expect(Object.keys(raw)).toEqual(["profile", "spec_digest", "spec_revision", "can_change", "access_configured", "units"]);
    expect(raw.access_configured).toBe(true);
    // The read carries the agent's row: the record's own digest and revision.
    expect(raw.spec_digest).toBe(result(of, "meta/identity/get", { name: "scout" }).spec_digest);
    expect(raw.spec_revision).toBe(result(of, "meta/identity/get", { name: "scout" }).spec_revision);
    const section = sectionOf(of, "scout");
    expect(section.state).toEqual({ mode: "editable" });
    // Every family once, in the order a profile's tool configuration lists its switches.
    expect(section.tools.units.map((entry) => `${entry.kind}:${entry.id}`)).toEqual([
      "family:builtins", "family:shell", "family:comms", "family:memory", "family:workgraph", "family:mob", "family:schedule", "family:image_generation",
    ]);
    expect(section.tools.inconsistent).toBe(false);
    // A profile alone: no digest, no agent, and no word of what an agent stores, has or can use.
    const profile = result(of, "meta/identity/tools", { profile: "worker" });
    expect(Object.keys(profile)).toEqual(["profile", "can_change", "access_configured", "units"]);
    for (const entry of profile.units as Wire[]) {
      expect(Object.keys(entry).filter((key) => ["override", "active", "usable"].includes(key)), String(entry.id)).toEqual([]);
    }
    expect(newSectionOf(of, "worker").state).toEqual({ mode: "editable" });
    expect(newSectionOf(of, "worker").tools.agent).toBeUndefined();
  });

  // [A6] source: a reason with every switch a change may not store. [A5] source: what an agent's read states and a profile's does not.
  it("states what the model requires of every unit, and sends no null", () => {
    const of = family();
    of.setToolGate("worker", ["memory"]);
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "image_generation"));
    of.buildAgent("scout");
    for (const params of [{ name: "scout" }, { name: "ranger" }, { profile: "worker" }, { name: "scout", profile: "reviewer" }]) {
      const raw = result(of, "meta/identity/tools", params);
      expect(JSON.stringify(raw)).not.toMatch(/null/);
      for (const entry of raw.units as Wire[]) {
        const said = `${JSON.stringify(params)} ${entry.id}`;
        expect(entry.kind, said).toBe("family");
        expect(["on", "off", "not_known"], said).toContain(entry.preset);
        // What is stored, mounted and usable is stated for every unit of an agent, and for none of a profile alone.
        if ("name" in params) {
          expect(["inherit", "enable", "disable"], said).toContain(entry.override);
          expect(["live", "recorded", "none"], said).toContain((entry.active as Wire).source);
          expect(["yes", "no", "not_known"], said).toContain((entry.usable as Wire).state);
        } else {
          expect("override" in entry || "active" in entry || "usable" in entry, said).toBe(false);
        }
        // A switch a change may not store says why.
        const switchable = entry.switchable as Wire;
        if (!switchable.enable || !switchable.disable) {
          expect(["always_on", "grants_authority", "not_offered_by_host", "grant_required"], said).toContain(switchable.reason);
        }
        expect(["on", "off", "not_known"], said).toContain((entry.resolved as Wire).state);
        expect(typeof switchable.enable, said).toBe("boolean");
        expect(typeof switchable.disable, said).toBe("boolean");
        // No lock is said by leaving it out, no grant by leaving it out.
        if ("lock" in (entry.resolved as Wire)) expect(typeof (entry.resolved as Wire).lock, said).toBe("string");
        if ("grants" in entry) expect(Array.isArray(entry.grants), said).toBe(true);
      }
      // The model reads no lock and no grants of it as not known.
      const tools = parseAgentTools(raw, "name" in params ? { name: params.name } : {});
      expect(tools?.units.some((entry) => entry.resolved.lockUnreadable || entry.grantsUnreadable)).toBe(false);
    }
  });

  // [A5] source: source none for an agent never built. [A7] source: the grant token, listed mounted or not. [A13] source: what its next build mounts.
  it("reads as the profile gives it, for an agent that was never built", () => {
    const of = family();
    const section = sectionOf(of, "scout");
    const marks = Object.fromEntries(section.tools.units.map((entry) => [entry.id, toolUnitShown(section, entry, at).mark]));
    // Nothing reads on or off: the agent is not running.
    expect(marks).toEqual({
      builtins: "not_running", shell: "not_running", memory: "not_running", schedule: "not_running",
      image_generation: "not_running", workgraph: "not_running", mob: "not_running", comms: "not_running",
    });
    expect(toolUnitShown(section, unitOf(section, "builtins"), at).lines).toEqual([
      "The agent is not running, and no build of it is on record.",
      "Its next build includes it.",
    ]);
    expect(unitOf(section, "builtins").active).toEqual({ state: "not_known", source: "none" });
    expect(toolUnitShown(section, unitOf(section, "workgraph"), at).lines.at(-1)).toBe("When an agent has it, it comes with a grant: the team's shared work.");
  });

  // [A13] source for what a build mounts; script for what a running agent can use.
  it("reads on and off only for an agent that is running", () => {
    const of = family();
    of.buildAgent("scout");
    expect(rowOf(of, "scout", "builtins")).toEqual({ mark: "on", label: "On", tone: "ok", lines: ["The agent has it now and can use it."] });
    expect(rowOf(of, "scout", "shell")).toEqual({ mark: "off", label: "Off", tone: "neutral", lines: ["The agent does not have it now."] });
    expect(sectionOf(of, "scout").tools.units.find((entry) => entry.id === "builtins")?.tools).toEqual(["read_file", "list_files"]);
    // Stopped: the same build is a record, with its time, and its tools are still listed from it.
    of.stopAgent("scout");
    expect(rowOf(of, "scout", "builtins")).toEqual({
      mark: "not_running",
      label: "Not running",
      tone: "neutral",
      lines: ["The agent is not running. It had this at its last build, at 1762000000000.", "Its next build includes it."],
    });
    expect(sectionOf(of, "scout").tools.units.find((entry) => entry.id === "builtins")?.tools).toEqual(["read_file", "list_files"]);
    // A new agent of the profile.
    const section = newSectionOf(of, "worker");
    expect(toolUnitShown(section, unitOf(section, "builtins"), at)).toEqual({
      mark: "no_agent",
      label: "No agent yet",
      tone: "neutral",
      lines: ["There is no agent yet.", "As the profile stands, a new agent's first build includes it."],
    });
  });

  // [A13] source: a family of the profile's grant gate is mounted closed whatever the profile's switch says. [A6] source: the reasons.
  it("says a family its profile's grant gate names, a unit that is not usable and a family the host does not offer", () => {
    const of = family();
    of.setToolGate("worker", ["memory", "shell"]);
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "image_generation"));
    // Before any build: the next build mounts the gated family, locked, though the profile leaves its switch off.
    const before = sectionOf(of, "scout");
    expect(unitOf(before, "shell")).toMatchObject({ preset: "off", resolved: { state: "on", lock: "grant_required" } });
    expect(unitOf(before, "shell").switchable).toEqual({ enable: false, disable: true, reason: "grant_required" });
    const shell = toolChoiceOptions(before, unitOf(before, "shell"));
    expect(shell.map((option) => option.offered)).toEqual([true, false]);
    expect(shell[1].why).toBe("It cannot be enabled here: it needs a grant that has not been given.");
    // "As the profile says" promises no build the lock contradicts.
    expect(shell[0].hint).toBe("The profile leaves it off. A lock applies to it.");
    of.buildAgent("scout");
    expect(rowOf(of, "scout", "memory")).toEqual({
      mark: "not_usable",
      label: "Not usable",
      tone: "warn",
      lines: [
        "The agent has it now but cannot use it: it needs a grant that has not been given.",
        "Locked: it needs a grant that has not been given. A choice made here does not lift it.",
      ],
    });
    expect(rowOf(of, "scout", "image_generation")).toEqual({
      mark: "not_offered",
      label: "Not offered",
      tone: "neutral",
      lines: ["The agent does not have it now.", "Locked: this team does not offer it. A choice made here does not lift it."],
    });
    const section = sectionOf(of, "scout");
    const image = toolChoiceOptions(section, unitOf(section, "image_generation"));
    expect(image.map((option) => option.offered)).toEqual([true, false]);
    expect(image[1].why).toBe("It cannot be enabled here: this team does not offer it.");
    // What the gateway says of use beyond the lock (a source that connects, a use it cannot tell).
    of.setToolUsable("scout", "builtins", { state: "no", reason: "source_connecting" });
    expect(rowOf(of, "scout", "builtins").mark).toBe("connecting");
    of.setToolUsable("scout", "builtins", { state: "not_known" });
    expect(rowOf(of, "scout", "builtins").mark).toBe("use_not_known");
  });

  // [A15] document: the read's own refusals, their kinds and their fields.
  // [A6] [A13] source: what "not offered" means, and what a build mounts of a family the team does not offer.
  it("mounts a family the team does not offer to an enable where the profile's gate names it, closed, and says not offered of its switch alone", () => {
    const of = family();
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell" && id !== "workgraph"));
    of.setToolGate("worker", ["shell"]);
    const read = () => (result(of, "meta/identity/tools", { name: "scout" }).units as Wire[]).find((entry) => entry.id === "shell");
    // The gate mounts the family closed whatever the team offers to an enable: on, locked by the gate. An enable
    // is not taken, because the team does not offer the family; a disable is.
    expect(read()).toMatchObject({
      preset: "off", override: "inherit",
      resolved: { state: "on", lock: "grant_required" },
      usable: { state: "no", reason: "grant_required" },
      switchable: { enable: false, disable: true, reason: "not_offered_by_host" },
    });
    // The model reads it as locked, and says "not offered" at the choice alone.
    expect(rowOf(of, "scout", "shell")).toEqual({
      mark: "locked", label: "Locked", tone: "warn",
      lines: ["The agent is not running, and no build of it is on record.", "Locked: it needs a grant that has not been given. A choice made here does not lift it."],
    });
    const section = sectionOf(of, "scout");
    expect(toolChoiceOptions(section, unitOf(section, "shell"))[1].why).toBe("It cannot be enabled here: this team does not offer it.");
    // An enable written past the model is refused as not offered, at the family's field.
    requests += 1;
    const enable = refused(of, "meta/identity/update", {
      request_id: `tools-gated-${requests}`, name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    expect(enable.data).toMatchObject({ kind: "unsupported", feature: "tool_family_not_offered_by_host", field: "set.tool_overrides.families.shell" });
    // The model builds no disable, though the script's switch says one would be taken: no row offers one.
    expect(updateToolOverridesMember(section, drafted(section, [["shell", "disable"]]))).toEqual({ changed: false });
    // A disable written past the model takes the family out with its gate: stored, and the next build does not
    // mount it. What is left to say of it is that the team does not offer it.
    storePast(of, "scout", { families: { shell: "disable" } });
    expect(read()).toMatchObject({ override: "disable", resolved: { state: "off", lock: "not_offered_by_host" } });
    // Shared work items: "not offered" is only ever the lock; the switch says the family's own reason.
    const work = (result(of, "meta/identity/tools", { name: "scout" }).units as Wire[]).find((entry) => entry.id === "workgraph");
    expect(work).toMatchObject({ resolved: { state: "off", lock: "not_offered_by_host" }, switchable: { enable: false, disable: true, reason: "grants_authority" } });
    // A new agent of the profile is told the same of the shell.
    const fresh = (result(of, "meta/identity/tools", { profile: "worker" }).units as Wire[]).find((entry) => entry.id === "shell");
    expect(fresh).toMatchObject({ resolved: { state: "on", lock: "grant_required" }, switchable: { enable: false, disable: true, reason: "not_offered_by_host" } });
  });

  it("keeps a stored enable of a family the team stops offering, mounts nothing of it, and offers the family again while a profile of the team has it on", () => {
    const of = family();
    save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    const shell = () => (result(of, "meta/identity/tools", { name: "scout" }).units as Wire[]).find((entry) => entry.id === "shell");
    expect(shell()).toMatchObject({ override: "enable", resolved: { state: "on" }, switchable: { enable: true, disable: true } });
    // The team stops offering the shell: the record keeps the enable, a build takes nothing of it.
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    expect(shell()).toMatchObject({
      override: "enable", resolved: { state: "off", lock: "not_offered_by_host" }, usable: { state: "no", reason: "not_offered_by_host" },
      switchable: { enable: false, disable: true, reason: "not_offered_by_host" },
    });
    expect(result(of, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { shell: "enable" } });
    expect(rowOf(of, "scout", "shell").mark).toBe("not_offered");
    // A profile of the team that has the shell on offers it to every agent of the team: the stored enable is taken again.
    of.setProfileTools("reviewer", { ...of.profileToolsOf("reviewer"), shell: true });
    expect(shell()).toMatchObject({ override: "enable", resolved: { state: "on" }, switchable: { enable: true, disable: true } });
    expect("lock" in (shell()!.resolved as Wire)).toBe(false);
    // That is so only of the families the team's definition bounds: another family is offered as the script says.
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "schedule"));
    of.setProfileTools("reviewer", { ...of.profileToolsOf("reviewer"), schedule: true });
    const schedule = (result(of, "meta/identity/tools", { name: "scout" }).units as Wire[]).find((entry) => entry.id === "schedule");
    expect(schedule).toMatchObject({ switchable: { enable: false, disable: true, reason: "not_offered_by_host" } });
    // "Not offered" is the lock only of a family the build does not mount: one its own profile turns on is mounted,
    // with no lock, and only its switch says that an enable is not taken.
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), schedule: true });
    const mounted = (result(of, "meta/identity/tools", { name: "scout" }).units as Wire[]).find((entry) => entry.id === "schedule");
    expect(mounted).toMatchObject({ preset: "on", resolved: { state: "on" }, switchable: { enable: false, disable: true, reason: "not_offered_by_host" } });
    expect("lock" in (mounted!.resolved as Wire)).toBe(false);
  });

  // [A22] source, document: the memory tools where the host's answer for a profile keeps the agent's own memory
  // from its agents.
  it("answers the memory tools under the host's answer for a profile: no enable is taken, and the read says what a build mounts", () => {
    const memory = (of: Family, asked: Wire = { name: "scout" }) => (result(of, "meta/identity/tools", asked).units as Wire[]).find((entry) => entry.id === "memory")!;
    const NOT_TAKEN = { enable: false, disable: true, reason: "not_offered_by_host" };
    let sent = 0;
    const update = (of: Family, families: Wire) => {
      sent += 1;
      return of.handle("meta/identity/update", {
        request_id: `tools-memory-${sent}`, name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest,
        set: { tool_overrides: { families } },
      }) as { result?: Wire; error?: { data: Wire } };
    };
    // The profile turns the memory tools on, and the host gives its agents no memory of their own: the build still
    // mounts the tools (on, no lock); only the switch says that an enable is not taken.
    const on = family();
    on.setMemoryBound("worker");
    expect(memory(on)).toMatchObject({ preset: "on", override: "inherit", resolved: { state: "on" }, switchable: NOT_TAKEN });
    expect("lock" in (memory(on).resolved as Wire)).toBe(false);
    // A profile the host says nothing against is as it was, in the same team.
    expect(memory(on, { profile: "reviewer" }).switchable).toEqual({ enable: true, disable: true });
    // The profile leaves them off: off, and the lock says so, for the agent and for a new agent of the profile.
    const off = family();
    off.setProfileTools("worker", { ...off.profileToolsOf("worker"), memory: false });
    off.setMemoryBound("worker");
    expect(memory(off)).toMatchObject({ preset: "off", resolved: { state: "off", lock: "not_offered_by_host" }, usable: { state: "no", reason: "not_offered_by_host" }, switchable: NOT_TAKEN });
    expect(memory(off, { profile: "worker" })).toMatchObject({ resolved: { state: "off", lock: "not_offered_by_host" }, switchable: NOT_TAKEN });
    // An enable is refused at the family's field; nothing is written.
    expect(update(off, { memory: "enable" }).error?.data).toMatchObject({ kind: "unsupported", feature: "tool_family_not_offered_by_host", field: "set.tool_overrides.families.memory" });
    expect("tool_overrides" in result(off, "meta/identity/get", { name: "scout" })).toBe(false);
    // The record already stores the enable (written before the host's answer): the tools are mounted, on with no
    // lock, and the switch still takes no new enable. Sent again as it is beside another choice, it is carried.
    const stored = family();
    stored.setProfileTools("worker", { ...stored.profileToolsOf("worker"), memory: false });
    expect(parseIdentityOutcome(update(stored, { memory: "enable" }).result)?.outcome).toBe("done");
    stored.setMemoryBound("worker");
    expect(memory(stored)).toMatchObject({ override: "enable", resolved: { state: "on" }, switchable: NOT_TAKEN });
    expect("lock" in (memory(stored).resolved as Wire)).toBe(false);
    expect(parseIdentityOutcome(update(stored, { memory: "enable", shell: "enable" }).result)?.outcome).toBe("done");
    expect(result(stored, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { memory: "enable", shell: "enable" } });
    // A disable and a reset are taken. A stored disable where the profile turns the tools on reads off, locked.
    expect(parseIdentityOutcome(update(on, { memory: "disable" }).result)?.outcome).toBe("done");
    expect(memory(on)).toMatchObject({ override: "disable", resolved: { state: "off", lock: "not_offered_by_host" }, switchable: NOT_TAKEN });
    expect(parseIdentityOutcome(update(on, {}).result)?.outcome).toBe("done");
    expect(memory(on)).toMatchObject({ override: "inherit", resolved: { state: "on" } });
    // The host's answer taken back: the family is offered again.
    on.setMemoryBound("worker", false);
    expect(memory(on).switchable).toEqual({ enable: true, disable: true });
  });

  // [A13] source: "not offered" is the lock only of a family the build is KNOWN not to mount.
  it("gives no lock where what the profile says of a family the team does not offer is not known", () => {
    const of = family();
    // The script's profile names neither the memory tools nor image generation: what a build mounts is not known.
    of.setProfileTools("worker", { builtins: true, shell: false, schedule: false, workgraph: false, mob: false, comms: true });
    of.setMemoryBound("worker");
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "image_generation"));
    const units = result(of, "meta/identity/tools", { name: "scout" }).units as Wire[];
    for (const id of ["memory", "image_generation"]) {
      const unit = units.find((entry) => entry.id === id)!;
      expect(unit, id).toMatchObject({ preset: "not_known", resolved: { state: "not_known" }, usable: { state: "not_known" }, switchable: { enable: false, disable: true, reason: "not_offered_by_host" } });
      expect("lock" in (unit.resolved as Wire), id).toBe(false);
    }
    // The model says the host's reason of the memory tools, and no lock.
    expect(rowOf(of, "scout", "memory").lines).toEqual([
      "The agent is not running, and no build of it is on record.",
      "What its next build includes is not known.",
      "The host does not give agents of this profile a memory of their own.",
    ]);
    // A stored disable of the memory tools there: the build is known to leave them out, so the lock stands; a
    // reset leaves no stored switch, and with it no lock.
    const memory = () => (result(of, "meta/identity/tools", { name: "scout" }).units as Wire[]).find((entry) => entry.id === "memory")!;
    const write = (families: Wire, id: string) => result(of, "meta/identity/update", {
      request_id: id, name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest, set: { tool_overrides: { families } },
    });
    write({ memory: "disable" }, "tools-memory-unknown-disable");
    expect(memory()).toMatchObject({ preset: "not_known", override: "disable", resolved: { state: "off", lock: "not_offered_by_host" } });
    expect(rowOf(of, "scout", "memory").lines[1]).toBe("Locked: the host does not give agents of this profile a memory of their own.");
    write({}, "tools-memory-unknown-reset");
    expect(memory()).toMatchObject({ override: "inherit", resolved: { state: "not_known" } });
    expect("lock" in (memory().resolved as Wire)).toBe(false);
  });

  it("refuses a read that names no agent and no profile, or one the team does not have", () => {
    const of = family();
    expect(refused(of, "meta/identity/tools", {}).data).toMatchObject({ kind: "invalid_request", field: "name" });
    expect(refused(of, "meta/identity/tools", { name: "nobody" }).data).toMatchObject({ kind: "identity_unknown", field: "name" });
    expect(refused(of, "meta/identity/tools", { profile: "nothing" }).data).toMatchObject({ kind: "profile_unknown", field: "profile" });
  });
});

describe("mock family: a choice saved for one agent", () => {
  // [A4] document: a stored choice reaches an agent at its next build; a running agent keeps what it has; the outcome says nothing of tools.
  it("enables a family the profile leaves off, for that agent alone, at its next build", () => {
    const of = family();
    of.buildAgent("scout");
    of.buildAgent("ranger");
    const profileBefore = JSON.stringify(of.profileToolsOf("worker"));
    const siblingBefore = JSON.stringify([result(of, "meta/identity/tools", { name: "ranger" }), result(of, "meta/identity/get", { name: "ranger" })]);
    const section = sectionOf(of, "scout");
    const outcome = save(of, "scout", drafted(section, [["shell", "enable"]]));
    // Each agent of an outcome carries the members a gateway's does: its name, its state, the digest and the
    // revision of its record, and the id of its session, which is the agent's own from its creation on. The
    // console's parser does not read the session's id, and reads the outcome all the same.
    const changed = (outcome.agents as Wire[])[0];
    expect(Object.keys(changed).sort()).toEqual(["name", "session_id", "spec_digest", "spec_revision", "state"]);
    expect(changed.session_id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
    const made = result(of, "meta/identity/create", { request_id: "tools-outcome-shape", agents: [{ name: "courier", profile: "worker" }] });
    expect(Object.keys((made.agents as Wire[])[0]).sort()).toEqual(["name", "seat", "session_id", "spec_digest", "spec_revision", "state"]);
    const renamed = result(of, "meta/identity/update", {
      request_id: "tools-outcome-shape-update", name: "courier", expected_spec_digest: result(of, "meta/identity/get", { name: "courier" }).spec_digest,
      set: { display_name: "Courier" },
    });
    expect((renamed.agents as Wire[])[0].session_id).toBe((made.agents as Wire[])[0].session_id);
    expect(changed.session_id).not.toBe((made.agents as Wire[])[0].session_id);
    // [A23] seen: the member is on agents that are committed. An agent whose host's preparation is still pending
    // was in none of a gateway's answers that were compared, and the script gives it no session.
    const prepared = result(of, "meta/identity/create", {
      request_id: "tools-outcome-shape-prepared", agents: [{ name: "porter", profile: "worker", labels: { preparation: "host" } }],
    });
    expect(prepared.outcome).toBe("pending_preparation");
    expect(Object.keys((prepared.agents as Wire[])[0]).sort()).toEqual(["name", "seat", "spec_digest", "spec_revision", "state"]);
    const parsed = parseIdentityOutcome(outcome);
    expect(parsed).toMatchObject({ outcome: "done", agents: [{ name: "scout", specDigest: changed.spec_digest }] });
    expect(JSON.stringify(parsed)).not.toContain(String(changed.session_id));
    // The answer is an outcome of the family, and it carries no member about tools.
    expect(parseIdentityOutcome(outcome)?.outcome).toBe("done");
    expect(saysOfTools(outcome)).toBe(false);
    // The record holds the choice, and the read agrees with it.
    expect(result(of, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { shell: "enable" } });
    expect(sectionOf(of, "scout").state).toEqual({ mode: "editable" });
    // Saved is not on: the running agent keeps what it has mounted, and nothing reads on until it is built again.
    expect(rowOf(of, "scout", "shell")).toEqual({
      mark: "off",
      label: "Off",
      tone: "neutral",
      lines: ["The agent does not have it now.", "Its next build includes it. Until then it keeps what it has now."],
    });
    of.buildAgent("scout");
    expect(rowOf(of, "scout", "shell").mark).toBe("on");
    // The shared profile and the sibling of the same profile are as they were.
    expect(JSON.stringify(of.profileToolsOf("worker"))).toBe(profileBefore);
    expect(JSON.stringify([result(of, "meta/identity/tools", { name: "ranger" }), result(of, "meta/identity/get", { name: "ranger" })])).toBe(siblingBefore);
    expect(rowOf(of, "ranger", "shell").mark).toBe("off");
    expect(result(of, "meta/identity/tools", { profile: "worker" }).units).toEqual(result(family(), "meta/identity/tools", { profile: "worker" }).units);
  });

  // [A4] document: a running agent keeps what it has mounted until its next build; saving revokes nothing.
  it("builds no disable of a family the profile gives; one a record holds stops nothing a running agent has, and is handed back to the profile", () => {
    const of = family();
    of.buildAgent("scout");
    // No row offers a disable, and the model builds none.
    const section = sectionOf(of, "scout");
    expect(toolChoiceOptions(section, unitOf(section, "memory")).map((option) => option.value)).toEqual(["inherit", "enable"]);
    expect(drafted(section, [["memory", "disable"]])).toEqual({ families: {}, rest: {} });
    expect(updateToolOverridesMember(section, { families: { memory: "disable" }, rest: {} })).toEqual({ changed: false });
    // A disable written past the model, as a record an earlier build wrote holds it.
    const outcome = storePast(of, "scout", { families: { memory: "disable" } });
    expect(saysOfTools(outcome)).toBe(false);
    // Still on: a saved disable takes nothing back.
    expect(rowOf(of, "scout", "memory")).toEqual({
      mark: "on",
      label: "On",
      tone: "ok",
      lines: [
        "The agent has it now and can use it.",
        "Its next build does not include it. Until then it keeps what it has now.",
        "A saved choice is a setting for the agent's next build: it takes no grant back and stops nothing the agent is doing now.",
      ],
    });
    // The model reads the stored disable, and relies on the read and the record all the same.
    const held = sectionOf(of, "scout");
    expect(held.state).toEqual({ mode: "editable" });
    expect(unitOf(held, "memory").override).toBe("disable");
    expect(toolDraftOf(held)).toEqual({ families: { memory: "disable" }, rest: {} });
    of.buildAgent("scout");
    expect(rowOf(of, "scout", "memory")).toEqual({ mark: "off", label: "Off", tone: "neutral", lines: ["The agent does not have it now."] });
    // Handing the family back to the profile is offered, and taken: the member leaves the record.
    const back = sectionOf(of, "scout");
    save(of, "scout", drafted(back, [["memory", "inherit"]]));
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
  });

  // Working default (c), as the gateway's document has it: {} returns the agent to its profile, and the member leaves the record.
  it("follows the profile again after a reset, with the digest of an agent that never chose", () => {
    const of = family();
    const digest = () => result(of, "meta/identity/get", { name: "scout" }).spec_digest;
    const never = digest();
    save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"], ["schedule", "enable"]]));
    expect(digest()).not.toBe(never);
    expect(result(of, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { schedule: "enable", shell: "enable" } });
    const section = sectionOf(of, "scout");
    const outcome = save(of, "scout", withoutToolChoices(section, toolDraftOf(section)));
    expect(parseIdentityOutcome(outcome)?.outcome).toBe("done");
    // The member leaves the record.
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
    expect(digest()).toBe(never);
    expect(sectionOf(of, "scout").state).toEqual({ mode: "editable" });
  });

  // [A13] source: a build takes the profile's current switch for a family the agent's record does not name.
  it("keeps following the profile for the families it did not choose", () => {
    const of = family();
    save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    // The shared profile changes another family, for every agent of it.
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), schedule: true });
    of.buildAgent("scout");
    of.buildAgent("ranger");
    expect(rowOf(of, "scout", "schedule").mark).toBe("on");
    expect(rowOf(of, "scout", "shell").mark).toBe("on");
    expect(rowOf(of, "ranger", "schedule").mark).toBe("on");
    expect(rowOf(of, "ranger", "shell").mark).toBe("off");
  });

  // [A10] document: the class is judged on a difference from what is stored.
  it("is no tools change where the member comes to what the record holds", () => {
    const of = family();
    save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    const digest = () => result(of, "meta/identity/get", { name: "scout" }).spec_digest;
    // Alone, it is an update that changes nothing, refused as any empty update is: not a word of tools.
    const alone = refused(of, "meta/identity/update", {
      request_id: "tools-same-value", name: "scout", expected_spec_digest: digest(), set: { tool_overrides: { families: { shell: "enable" } } },
    });
    expect(identityRefusalOf({ rpcError: alone })).toMatchObject({ kind: "invalid_request", field: "set", data: { problem: "empty" } });
    // The sentence is the kind's one sentence, as a gateway says it: its message and its detail.
    expect(alone.message).toBe("The request has nothing to act on, contradicts itself or holds a malformed value: correct the named field.");
    expect(alone.data.detail).toBe(alone.message);
    expect(toolsRefusalTarget("update", "set")).toBeNull();
    // The model never sends it: a form that holds what the record holds builds no member.
    const section = sectionOf(of, "scout");
    expect(updateToolOverridesMember(section, toolDraftOf(section))).toEqual({ changed: false });
    // Beside another change, only the other change is made.
    const beside = result(of, "meta/identity/update", {
      request_id: "tools-same-value-beside", name: "scout", expected_spec_digest: digest(),
      set: { display_name: "The scout", tool_overrides: { families: { shell: "enable" } } },
    });
    expect(parseIdentityOutcome(beside)?.outcome).toBe("done");
    expect(result(of, "meta/identity/get", { name: "scout" })).toMatchObject({ display_name: "The scout", tool_overrides: { families: { shell: "enable" } } });
    // The same for an agent that follows its profile and is sent no choice.
    const empty = refused(of, "meta/identity/update", {
      request_id: "tools-empty-for-none", name: "ranger", expected_spec_digest: result(of, "meta/identity/get", { name: "ranger" }).spec_digest, set: { tool_overrides: { families: {} } },
    });
    expect(identityRefusalOf({ rpcError: empty })).toMatchObject({ kind: "invalid_request", field: "set" });
    // A plan of it is no plan of a tools change.
    const planned = result(of, "meta/identity/plan", {
      change: "update", request_id: "tools-plan-same", name: "scout", expected_spec_digest: digest(),
      set: { display_name: "Scout again", tool_overrides: { families: { shell: "enable" } } },
    });
    expect(planned.change).toBe("descriptive");
    // An update of something else leaves the tool choices.
    result(of, "meta/identity/update", {
      request_id: "tools-not-named", name: "scout", expected_spec_digest: digest(), set: { display_name: "Scout the second" },
    });
    expect(result(of, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { shell: "enable" } });
    // The class is not judged for it either: a denied class refuses a change, not the same value beside another change.
    of.setToolsChange("deny");
    result(of, "meta/identity/update", {
      request_id: "tools-same-value-denied-class", name: "scout", expected_spec_digest: digest(),
      set: { display_name: "Scout the third", tool_overrides: { families: { shell: "enable" } } },
    });
    // A name that is no family is still refused at its field, beside a switch that is stored already.
    expect(identityRefusalOf({ rpcError: refused(of, "meta/identity/update", {
      request_id: "tools-unknown-family", name: "scout", expected_spec_digest: digest(), set: { tool_overrides: { families: { shell: "enable", web_search: "inherit" } } },
    }) })).toMatchObject({ kind: "invalid_request", field: "set.tool_overrides.families.web_search" });
  });

  // [A9] source, document: a switch that only restates what the profile gives already is not stored; the script's rule for "restates" is its own short form.
  // [A12] source: a family written with the value the record holds is no new write, in an update that does not move
  // the agent: it is carried as it is, neither judged nor left out.
  it("carries a family written as the record holds it, whatever its switch has come to, and judges only the families the update changes", () => {
    let sent = 0;
    const update = (of: Family, name: string, set: Wire) => {
      sent += 1;
      return of.handle("meta/identity/update", {
        request_id: `tools-carried-family-${sent}`, name, expected_spec_digest: result(of, "meta/identity/get", { name }).spec_digest, set,
      }) as { result?: Wire; error?: { data: Wire } };
    };
    const storing = () => {
      const of = family();
      save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
      return of;
    };
    const stored = (of: Family) => result(of, "meta/identity/get", { name: "scout" }).tool_overrides;
    const WHOLE = { tool_overrides: { families: { memory: "disable", shell: "enable" } } };
    // The team stopped offering the shell: the stored enable could not be written now. Sent again as it is beside a
    // choice for another family, it is carried, and the other choice is made.
    const dropped = storing();
    dropped.setToolsOffered(dropped.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    expect(parseIdentityOutcome(update(dropped, "scout", WHOLE).result)?.outcome).toBe("done");
    expect(stored(dropped)).toEqual({ families: { memory: "disable", shell: "enable" } });
    // The profile's gate came to name the shell: the same.
    const gated = storing();
    gated.setToolGate("worker", ["shell"]);
    expect(parseIdentityOutcome(update(gated, "scout", WHOLE).result)?.outcome).toBe("done");
    expect(stored(gated)).toEqual({ families: { memory: "disable", shell: "enable" } });
    // The profile came to give the shell itself: the stored enable now restates it, and is still not left out.
    const given = storing();
    given.setProfileTools("worker", { ...given.profileToolsOf("worker"), shell: true });
    expect(parseIdentityOutcome(update(given, "scout", WHOLE).result)?.outcome).toBe("done");
    expect(stored(given)).toEqual({ families: { memory: "disable", shell: "enable" } });
    // A NEW enable there is still refused, for an agent whose record does not hold it.
    expect(update(dropped, "ranger", { tool_overrides: { families: { shell: "enable" } } }).error?.data)
      .toMatchObject({ kind: "unsupported", feature: "tool_family_not_offered_by_host", field: "set.tool_overrides.families.shell" });
    // And a family the update changes is judged as before, also one the record holds with another value: the
    // gate names the shell, the record holds a disable of it, and an enable written over it is a new write.
    expect(update(gated, "ranger", { tool_overrides: { families: { shell: "enable" } } }).error?.data)
      .toMatchObject({ kind: "unsupported", feature: "tool_family_grant_required" });
    expect(parseIdentityOutcome(update(gated, "ranger", { tool_overrides: { families: { shell: "disable" } } }).result)?.outcome).toBe("done");
    expect(result(gated, "meta/identity/get", { name: "ranger" }).tool_overrides).toEqual({ families: { shell: "disable" } });
    expect(update(gated, "ranger", { tool_overrides: { families: { shell: "enable" } } }).error?.data)
      .toMatchObject({ kind: "unsupported", feature: "tool_family_grant_required", field: "set.tool_overrides.families.shell" });
    // The whole set written again and nothing else: an update that changes nothing, also where the stored enable
    // stands behind a definition that no longer offers the family, or behind the gate.
    for (const of of [dropped, gated]) {
      expect(update(of, "scout", { tool_overrides: stored(of) }).error?.data).toMatchObject({ kind: "invalid_request", field: "set", problem: "empty" });
    }
  });

  it("judges every family an update names, on the new profile, where the update moves the agent", () => {
    const of = family();
    save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    of.setToolGate("reviewer", ["shell"]);
    const digest = () => result(of, "meta/identity/get", { name: "scout" }).spec_digest;
    // The move restates the stored enable and adds a choice: on the new profile the gate holds the shell.
    const moved = of.handle("meta/identity/update", {
      request_id: "tools-carried-family-move", name: "scout", expected_spec_digest: digest(),
      set: { profile: "reviewer", tool_overrides: { families: { memory: "disable", shell: "enable" } } },
    }) as { error?: { data: Wire } };
    expect(moved.error?.data).toMatchObject({ kind: "unsupported", feature: "tool_family_grant_required", field: "set.tool_overrides.families.shell" });
    expect(result(of, "meta/identity/get", { name: "scout" })).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    // The same request without the move: the restated family is carried, the new one is written.
    const stayed = of.handle("meta/identity/update", {
      request_id: "tools-carried-family-stay", name: "scout", expected_spec_digest: digest(),
      set: { tool_overrides: { families: { memory: "disable", shell: "enable" } } },
    }) as { result?: Wire };
    expect(parseIdentityOutcome(stayed.result)?.outcome).toBe("done");
    // A move that names no tool choice carries the stored set unjudged, the gate of the new profile or not.
    const carried = of.handle("meta/identity/update", { request_id: "tools-carried-family-plain", name: "scout", expected_spec_digest: digest(), set: { profile: "reviewer" } }) as { result?: Wire };
    expect(parseIdentityOutcome(carried.result)?.outcome).toBe("done");
    expect(result(of, "meta/identity/get", { name: "scout" })).toMatchObject({ profile: "reviewer", tool_overrides: { families: { memory: "disable", shell: "enable" } } });
  });

  it("does not store a choice that only restates what the profile gives, and refuses it alone as an update that changes nothing", () => {
    const of = family();
    const record = () => result(of, "meta/identity/get", { name: "scout" });
    const send = (set: Wire) => ({
      request_id: `tools-restated-${(requests += 1)}`, name: "scout", expected_spec_digest: record().spec_digest, set,
    });
    // The console never drops a choice on its own judgment: the form's choice is built into the member and sent.
    const section = sectionOf(of, "scout");
    expect(unitOf(section, "builtins").preset).toBe("on");
    const member = updateToolOverridesMember(section, drafted(section, [["builtins", "enable"]]));
    expect(member).toEqual({ changed: true, value: { families: { builtins: "enable" } } });
    // Alone, the gateway leaves the switch out and nothing is left to change: the empty update, at `set`, with no word of tools.
    const before = record().spec_digest;
    for (const families of [{ schedule: "disable" }, { builtins: "enable" }, { schedule: "disable", builtins: "enable" }]) {
      const refusal = identityRefusalOf({ rpcError: refused(of, "meta/identity/update", send({ tool_overrides: { families } })) });
      expect(refusal, JSON.stringify(families)).toMatchObject({ kind: "invalid_request", field: "set", data: { problem: "empty" } });
      expect(toolsRefusalTarget("update", refusal?.field), JSON.stringify(families)).toBeNull();
    }
    expect(record().spec_digest).toBe(before);
    expect("tool_overrides" in record()).toBe(false);
    // Beside a switch that changes something, only that switch is stored.
    result(of, "meta/identity/update", send({ tool_overrides: { families: { shell: "enable", schedule: "disable" } } }));
    expect(record().tool_overrides).toEqual({ families: { shell: "enable" } });
    // The same again is then the same as what is stored: the empty update, and the digest does not move.
    const held = record().spec_digest;
    expect(identityRefusalOf({ rpcError: refused(of, "meta/identity/update", send({ tool_overrides: { families: { shell: "enable", schedule: "disable" } } })) }))
      .toMatchObject({ kind: "invalid_request", field: "set", data: { problem: "empty" } });
    expect(record().spec_digest).toBe(held);
    // Beside another change, the other change is made and the restated switch is not stored.
    result(of, "meta/identity/update", send({ display_name: "Scout the plain", tool_overrides: { families: { shell: "enable", builtins: "enable" } } }));
    expect(record()).toMatchObject({ display_name: "Scout the plain", tool_overrides: { families: { shell: "enable" } } });
    // The agent keeps following its profile in that family: a later edit of the profile reaches it.
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), schedule: true });
    of.buildAgent("scout");
    expect(rowOf(of, "scout", "schedule").mark).toBe("on");
    // One switch that looks like a restatement is none: a disable of a family the profile's grant gate names is stored.
    const gated = family();
    gated.setToolGate("worker", ["shell"]);
    expect(unitOf(sectionOf(gated, "scout"), "shell")).toMatchObject({ preset: "off", resolved: { state: "on", lock: "grant_required" } });
    storePast(gated, "scout", { families: { shell: "disable" } });
    expect(result(gated, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { shell: "disable" } });
    expect(unitOf(sectionOf(gated, "scout"), "shell").resolved).toEqual({ state: "off" });
  });

  // [A4] document: the outcome of a create carries no member about tools. [A9] a restated switch is not stored on a create either.
  it("is made with a new agent, and applied at its first build", () => {
    const of = family();
    const section = newSectionOf(of, "worker");
    const member = createToolOverridesMember(section, drafted(section, [["shell", "enable"], ["schedule", "enable"]]));
    expect(member).toEqual({ families: { schedule: "enable", shell: "enable" } });
    // What the New agent form sends is that member.
    expect(toolsCreateOf(section, drafted(section, [["shell", "enable"], ["schedule", "enable"]]))).toEqual({ kind: "member", value: member });
    // A disable is no choice of a new agent's rows: the form holds none, and no member is written for it.
    expect(createToolOverridesMember(section, drafted(section, [["builtins", "disable"]]))).toBeUndefined();
    const outcome = result(of, "meta/identity/create", { request_id: "tools-create", agents: [{ name: "courier", profile: "worker", tool_overrides: member }] });
    expect(saysOfTools(outcome)).toBe(false);
    expect(parseAgentRecord(result(of, "meta/identity/get", { name: "courier" }))?.name).toBe("courier");
    expect(result(of, "meta/identity/get", { name: "courier" }).tool_overrides).toEqual({ families: { schedule: "enable", shell: "enable" } });
    expect(sectionOf(of, "courier").state).toEqual({ mode: "editable" });
    of.buildAgent("courier");
    expect(rowOf(of, "courier", "shell").mark).toBe("on");
    expect(rowOf(of, "courier", "schedule").mark).toBe("on");
    // A family the create did not name follows the profile.
    expect(rowOf(of, "courier", "image_generation").mark).toBe("off");
    // A new agent without a choice carries no member.
    result(of, "meta/identity/create", { request_id: "tools-create-plain", agents: [{ name: "porter", profile: "worker" }] });
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "porter" })).toBe(false);
    // A new agent whose only choice restates the profile is made, and stores none: the form sends the choice all the
    // same, and what it then says is said of the record ("not stored"), not guessed.
    const restated = toolsCreateOf(section, drafted(section, [["builtins", "enable"]]));
    expect(restated).toEqual({ kind: "member", value: { families: { builtins: "enable" } } });
    result(of, "meta/identity/create", { request_id: "tools-create-restated", agents: [{ name: "runner", profile: "worker", tool_overrides: { families: { builtins: "enable" } } }] });
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "runner" })).toBe(false);
  });

  // [A1] source: the plan names the change class tools. Script: that a held tools change waits as any held change does.
  // [A17] Nothing changes here between the ask and the decision: the change is carried out as it was asked.
  it("is told beforehand what the host's rules give it, and waits where a person must decide", () => {
    const of = family();
    const record = () => result(of, "meta/identity/get", { name: "scout" });
    const planned = (rule: string) => {
      of.setToolsChange(rule);
      requests += 1;
      return result(of, "meta/identity/plan", {
        change: "update", request_id: `tools-plan-${requests}`, name: "scout", expected_spec_digest: record().spec_digest,
        set: { tool_overrides: { families: { shell: "enable" } } },
      });
    };
    expect(planned("allow")).toMatchObject({ outcome: "allow", change: "tools" });
    expect(planned("require_approval")).toMatchObject({ outcome: "require_approval", change: "tools" });
    // Sent under that rule, the change waits and nothing is written. The record names the request while it waits.
    const held = save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    expect("tool_overrides" in record()).toBe(false);
    expect(record().open_operations).toEqual([held.operation_id]);
    // [A23] seen: the decision is open four hours where the host's rules name no time of their own.
    expect(held.deadline_ms).toBe(1_762_000_000_000 + 14_400_000);
    // The record is the same record while the request waits: its digest is the one it had.
    expect(result(of, "meta/identity/tools", { name: "scout" }).spec_digest).toBe(record().spec_digest);
    expect(of.decide(String(held.decision_id))).toBe(true);
    expect(record().tool_overrides).toEqual({ families: { shell: "enable" } });
    expect("open_operations" in record()).toBe(false);
  });

  // [A17] seen: a gateway judges an approved change of tools again when it carries it out. Where the team stopped
  // offering the family between the ask and the decision, the approved enable ends refused, and nothing is stored.
  it("refuses an approved enable when it is carried out, where the team stopped offering the family after it was asked, and stores nothing", () => {
    const of = family();
    of.setToolsChange("require_approval");
    const record = () => result(of, "meta/identity/get", { name: "scout" });
    const before = record().spec_digest;
    const held = save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    // The team stops offering the shell to an enable: no profile of it has the shell on.
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    // A person approves. The change is carried out then, and refused then.
    expect(of.decide(String(held.decision_id))).toBe(true);
    const ended = result(of, "meta/identity/operation", { operation_id: held.operation_id });
    expect(ended).toEqual({
      outcome: "refused", kind: "decision_closed", state: "execution_refused", retryable: false,
      detail: "The approved change was refused when it was carried out (unsupported).",
    });
    expect(parseIdentityOutcome(ended)).toMatchObject({ outcome: "refused", refusal: { kind: "decision_closed", retryable: false, data: { state: "execution_refused" } } });
    // Nothing is stored, the record is the one it was, and it names no open request.
    expect("tool_overrides" in record()).toBe(false);
    expect("open_operations" in record()).toBe(false);
    expect(record().spec_digest).toBe(before);
    expect(result(of, "meta/identity/tools", { name: "scout" }).units).toContainEqual(expect.objectContaining({ id: "shell", override: "inherit" }));
    expect(of.decisionStatuses()).toEqual([]);
  });

  // [A17] seen: what the read of an operation answers once its decision ended without the change: the closed
  // decision with its state and its sentence, and nothing is stored.
  it("answers the read of an operation whose decision was rejected, withdrawn or left to expire with the closed decision and its state, and stores nothing", () => {
    let clock = 0;
    const waiting = () => {
      clock = 1_762_000_000_000;
      const of = createScriptedIdentityFamily({ now: () => clock });
      of.seed({ name: "scout", display_name: "Scout", profile: "worker" });
      of.setToolsChange("require_approval");
      const held = result(of, "meta/identity/update", {
        request_id: "tools-ended", name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest,
        set: { tool_overrides: { families: { shell: "enable" } } },
      });
      expect(held.outcome).toBe("pending_decision");
      return { of, held };
    };
    const read = (of: Family) => result(of, "meta/identity/operation", { request_id: "tools-ended" });
    const closed = (state: string, detail: string) => ({ outcome: "refused", kind: "decision_closed", state, retryable: false, detail });
    const nothingStored = (of: Family) => {
      const record = result(of, "meta/identity/get", { name: "scout" });
      expect("tool_overrides" in record).toBe(false);
      expect("open_operations" in record).toBe(false);
      expect(of.decisionStatuses()).toEqual([]);
    };
    // Rejected by the person who decides it.
    const rejected = waiting();
    expect(rejected.of.decide(String(rejected.held.decision_id), false)).toBe(true);
    expect(read(rejected.of)).toEqual(closed("rejected", "The change was rejected by the person who decides it."));
    nothingStored(rejected.of);
    // Withdrawn by the person who asked: the withdrawal answers the two ids, and the read then the closed decision.
    const withdrawn = waiting();
    expect(result(withdrawn.of, "meta/identity/withdraw", { request_id: "tools-ended" }))
      .toEqual({ operation_id: withdrawn.held.operation_id, decision_id: withdrawn.held.decision_id });
    expect(read(withdrawn.of)).toEqual(closed("withdrawn", "The change was withdrawn: ask again."));
    nothingStored(withdrawn.of);
    // Left undecided until its deadline. The script's clock is the one it is given: no timer runs.
    const expired = waiting();
    clock = Number(expired.held.deadline_ms) - 1;
    expect(read(expired.of)).toEqual(expired.held);
    expect(result(expired.of, "meta/identity/get", { name: "scout" }).open_operations).toEqual([expired.held.operation_id]);
    clock = Number(expired.held.deadline_ms);
    expect(read(expired.of)).toEqual(closed("expired", "Nobody decided the change before its deadline: ask again."));
    nothingStored(expired.of);
    // A later read answers the same, and a decision that ended is none to decide.
    clock += 60_000;
    expect(read(expired.of)).toEqual(closed("expired", "Nobody decided the change before its deadline: ask again."));
    expect(expired.of.decide(String(expired.held.decision_id))).toBe(false);
    // The deadline is seen by the read of the record alone, too: it names no open request after it.
    const unread = waiting();
    clock = Number(unread.held.deadline_ms);
    nothingStored(unread.of);
  });

  // [A17] seen: the gateway's present answer. It judges a request that is sent again as a new request before it
  // compares it with the one it holds, so a held enable sent again after the team stopped offering the family is
  // answered the family's refusal, while its operation still waits. While the team is unchanged, the request sent
  // again answers the held state.
  it("answers a held enable that is sent again under its request id, after the team stopped offering the family, with the family's refusal, while its operation still waits", () => {
    const of = family();
    of.setToolsChange("require_approval");
    const record = () => result(of, "meta/identity/get", { name: "scout" });
    const request = {
      request_id: "tools-held-again", name: "scout", expected_spec_digest: record().spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    };
    const held = result(of, "meta/identity/update", request);
    expect(held.outcome).toBe("pending_decision");
    // Sent again while the team is as it was: the held state, and nothing is held twice.
    expect(result(of, "meta/identity/update", request)).toEqual(held);
    expect(of.decisionStatuses()).toHaveLength(1);
    // The team stops offering the shell. The same request under the same id is now refused at the family's field.
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    const again = refused(of, "meta/identity/update", request);
    expect(again.code).toBe(of.IDENTITY_REFUSED_CODE);
    expect(again.data).toMatchObject({ kind: "unsupported", feature: "tool_family_not_offered_by_host", field: "set.tool_overrides.families.shell", retryable: false });
    // The request still waits all the same: its operation reads as it did, the record names it, one decision is open.
    expect(result(of, "meta/identity/operation", { request_id: "tools-held-again" })).toEqual(held);
    expect(record().open_operations).toEqual([held.operation_id]);
    expect(of.decisionStatuses()).toHaveLength(1);
    expect("tool_overrides" in record()).toBe(false);
    // Once the team offers the shell again, the request sent again answers the held state.
    of.setToolsOffered(of.TOOL_FAMILIES);
    expect(result(of, "meta/identity/update", request)).toEqual(held);
  });
});

describe("mock family: a move of an agent that stores tool choices", () => {
  let moves = 0;
  /** A move of `name` to `profile`, with `set` beside it, as a request written by hand. */
  const moveOf = (of: Family, name: string, profile: string, set: Wire = {}) => {
    moves += 1;
    return of.handle("meta/identity/update", {
      request_id: `tools-move-${moves}`, name, expected_spec_digest: result(of, "meta/identity/get", { name }).spec_digest,
      set: { profile, ...set },
    }) as { result?: Wire; error?: { data: Wire } };
  };
  /** A family whose agent "scout" stores an enable of the shell. */
  const stored = () => {
    const of = family();
    result(of, "meta/identity/update", {
      request_id: "tools-move-seed", name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    return of;
  };
  const record = (of: Family) => result(of, "meta/identity/get", { name: "scout" });

  // [A18] source: a move that names no tool choice, of an agent whose record holds some, is also a change of tools on the
  // profile it moves to; a class no rule admits is refused change_denied for tools with no field.
  it("is refused as a change of tools where the host's rules deny tool choices, and nothing is written", () => {
    const of = stored();
    of.setToolsChange("deny");
    const answer = moveOf(of, "scout", "reviewer");
    expect(answer.error?.data).toMatchObject({ kind: "change_denied", change: "tools" });
    expect("field" in (answer.error?.data ?? {})).toBe(false);
    expect(record(of)).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    // The plan of the same move answers the same refusal.
    const planned = of.handle("meta/identity/plan", {
      change: "update", request_id: "tools-move-plan", name: "scout", expected_spec_digest: record(of).spec_digest, set: { profile: "reviewer" },
    }) as { error?: { data: Wire } };
    expect(planned.error?.data).toMatchObject({ kind: "change_denied", change: "tools" });
    // An agent that stores no choice is moved under the same rules: nothing of tools is carried.
    const plain = family();
    plain.setToolsChange("deny");
    expect(parseIdentityOutcome(moveOf(plain, "scout", "reviewer").result)?.outcome).toBe("done");
  });

  it("waits for a person where the host's rules have a change of tools decided, and keeps the stored choices where they allow it", () => {
    const of = stored();
    of.setToolsChange("require_approval");
    const held = moveOf(of, "scout", "reviewer").result as Wire;
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    expect(record(of).profile).toBe("worker");
    expect(of.decide(String(held.decision_id))).toBe(true);
    expect(record(of)).toMatchObject({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    // Allowed: the move is made at once and the stored choices are kept as they are.
    const allowed = stored();
    expect(parseIdentityOutcome(moveOf(allowed, "scout", "reviewer").result)?.outcome).toBe("done");
    expect(record(allowed)).toMatchObject({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
  });

  /** A family like {@link stored} whose rules for a change of tools are `rules`, by the profile an agent is of. */
  const ruled = (rules: Record<string, string>) => {
    const of = stored();
    for (const [profile, rule] of Object.entries(rules)) of.setToolsChange(rule, { profile });
    return of;
  };
  const deniedForTools = (answer: { error?: { data: Wire } }) => {
    expect(answer.error?.data).toMatchObject({ kind: "change_denied", change: "tools" });
    expect("field" in (answer.error?.data ?? {})).toBe(false);
  };

  // [A19] source: a reset of the tool choices leaves the agent holding none, so the class tools is asked for the agent
  // AS IT IS only (the profile it is of before the move), and a move with a reset is one step.
  it("asks a reset in the same request as the move for the agent as it is, and for nothing on the profile moved to", () => {
    // The rules deny tool choices on the profile moved to: the reset is not asked there, and the move is made.
    const there = ruled({ reviewer: "deny" });
    expect(parseIdentityOutcome(moveOf(there, "scout", "reviewer", { tool_overrides: {} }).result)?.outcome).toBe("done");
    expect(record(there).profile).toBe("reviewer");
    expect("tool_overrides" in record(there)).toBe(false);
    // They deny tool choices on the profile the agent is of: the reset is a change of tools there, and is refused.
    const here = ruled({ worker: "deny" });
    deniedForTools(moveOf(here, "scout", "reviewer", { tool_overrides: {} }));
    expect(record(here)).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    // They deny them everywhere: refused, for the agent as it is.
    const everywhere = stored();
    everywhere.setToolsChange("deny");
    deniedForTools(moveOf(everywhere, "scout", "reviewer", { tool_overrides: {} }));
    // The plan of the same step answers as the step does.
    const planOf = (of: Family) => of.handle("meta/identity/plan", {
      change: "update", request_id: "tools-move-reset-plan", name: "scout", expected_spec_digest: record(of).spec_digest,
      set: { profile: "reviewer", tool_overrides: {} },
    }) as { result?: Wire; error?: { data: Wire } };
    // The plan of the step names the move's class, as the move alone would be named, and says beside it what the
    // rules for tool choices give the reset by themselves.
    expect(planOf(ruled({ reviewer: "deny" })).result).toMatchObject({ outcome: "allow", change: "profile", tools_outcome: "allow", timeout_ms: 14_400_000 });
    deniedForTools(planOf(ruled({ worker: "deny" })));
    // A person decides a change of tools on the profile the agent is of: the step waits, and is made whole.
    const decided = ruled({ worker: "require_approval", reviewer: "deny" });
    const held = moveOf(decided, "scout", "reviewer", { tool_overrides: {} }).result as Wire;
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    expect(record(decided)).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    expect(decided.decide(String(held.decision_id))).toBe(true);
    expect(record(decided).profile).toBe("reviewer");
    expect("tool_overrides" in record(decided)).toBe(false);
  });

  // A plan names a class of the update: the first, in the order the classes are asked in, of those that got their
  // strictest answer. The rules for tool choices are the host's own beside the classes: they never change the class a
  // plan names, and what they give by themselves is said beside it (`tools_outcome`) wherever the update touches a
  // class and changes or carries tool choices. The plan's outcome is the stricter of the two.
  it("names in a plan the class the same update without tools is named with, and says beside it what the rules for tool choices give", () => {
    let plans = 0;
    const planOf = (of: Family, set: Wire) => {
      plans += 1;
      return result(of, "meta/identity/plan", {
        change: "update", request_id: `tools-plan-class-${plans}`, name: "scout", expected_spec_digest: record(of).spec_digest, set,
      });
    };
    // A move alone: the move. The time a decision of it would be open is the gateway's own. It has no tools in it,
    // and the plan says nothing of them.
    const alone = planOf(family(), { profile: "reviewer" });
    expect(alone).toMatchObject({ outcome: "allow", change: "profile", timeout_ms: 14_400_000 });
    expect("tools_outcome" in alone).toBe(false);
    // A move with a reset, both allowed: the move, and the tools rules' own answer beside it.
    expect(planOf(stored(), { profile: "reviewer", tool_overrides: {} })).toMatchObject({ outcome: "allow", change: "profile", tools_outcome: "allow" });
    // A move that carries a stored set, both allowed: the same.
    expect(planOf(stored(), { profile: "reviewer" })).toMatchObject({ outcome: "allow", change: "profile", tools_outcome: "allow" });
    // Beside a new display name, all allowed: the agent's text comes first of all.
    expect(planOf(stored(), { profile: "reviewer", display_name: "Scout the second", tool_overrides: {} })).toMatchObject({ outcome: "allow", change: "descriptive", tools_outcome: "allow" });
    // A person decides the move, and the rules allow the reset: the strictest answer is the move's.
    const decided = stored();
    decided.setProfileChange("reviewer", "require_approval");
    expect(planOf(decided, { profile: "reviewer", tool_overrides: {} })).toMatchObject({ outcome: "require_approval", change: "profile", tools_outcome: "allow" });
    // A person decides the set the move carries, and the rules allow the move: the plan gets the stricter answer,
    // still names the move, and says that the answer is the tools rules'.
    const carried = stored();
    carried.setToolsChange("require_approval", { profile: "reviewer" });
    expect(planOf(carried, { profile: "reviewer" })).toMatchObject({ outcome: "require_approval", change: "profile", tools_outcome: "require_approval" });
    // Tool choices alone: the plan's class is tool choices, its outcome is the tools rules' own answer, and it has
    // no second member for them.
    const only = planOf(family(), { tool_overrides: { families: { shell: "enable" } } });
    expect(only).toMatchObject({ outcome: "allow", change: "tools" });
    expect("tools_outcome" in only).toBe(false);
  });

  // The plan of a create that names tool choices is a create's, with what the rules for tool choices give by
  // themselves beside it. The time a decision is open is that of whichever decided: the tools rules' where they
  // alone have a person decide, the create's otherwise.
  it("plans a create that names tool choices as a create, with the tools rules' own answer beside it", () => {
    const SHELL = { families: { shell: "enable" } };
    let plans = 0;
    const planOf = (of: Family, agents: Wire[]) => {
      plans += 1;
      return result(of, "meta/identity/plan", { change: "create", request_id: `tools-plan-create-${plans}`, agents });
    };
    // Without tool choices: a create, and nothing of tools.
    const plain = planOf(family(), [{ name: "porter", profile: "worker" }]);
    expect(plain).toMatchObject({ outcome: "allow", change: "create", timeout_ms: 86_400_000 });
    expect("tools_outcome" in plain).toBe(false);
    // With tool choices, both allowed.
    expect(planOf(family(), [{ name: "courier", profile: "worker", tool_overrides: SHELL }]))
      .toMatchObject({ outcome: "allow", change: "create", tools_outcome: "allow", timeout_ms: 86_400_000 });
    // A person decides the tool choices, and the rules allow the create: the plan gets the stricter answer, is still
    // a create's, and the decision is open as long as one of tool choices is.
    const held = family();
    held.setToolsChange("require_approval");
    expect(planOf(held, [{ name: "courier", profile: "worker", tool_overrides: SHELL }]))
      .toMatchObject({ outcome: "require_approval", change: "create", tools_outcome: "require_approval", approver_id: "owner", timeout_ms: 14_400_000 });
    // A member that names a family the profile gives already is tool choices of the request all the same: the
    // request is read before the profile is. The plan says what the tools rules give it, though the agent's record
    // will store nothing. A member that names no family is none.
    const RESTATED = { families: { builtins: "enable" } };
    expect(planOf(family(), [{ name: "runner", profile: "worker", tool_overrides: RESTATED }])).toMatchObject({ outcome: "allow", change: "create", tools_outcome: "allow" });
    expect(planOf(held, [{ name: "runner", profile: "worker", tool_overrides: RESTATED }])).toMatchObject({ outcome: "require_approval", change: "create", tools_outcome: "require_approval" });
    expect("tools_outcome" in planOf(held, [{ name: "runner", profile: "worker", tool_overrides: { families: {} } }])).toBe(false);
  });

  // [A23] seen: the plan of an update of an agent that the host's configuration still lists, while the agent runs
  // from its own record, says so, as the agent's record does. A plan of any other agent has no such member.
  it("says in the plan of an update that the host's configuration still lists the agent, where its record says so, and nothing of it otherwise", () => {
    const of = family();
    of.seed({ name: "adopted", display_name: "Adopted", profile: "worker", roster_listing_superseded: true });
    const planned = (name: string) => result(of, "meta/identity/plan", {
      change: "update", request_id: `tools-plan-listed-${name}`, name, expected_spec_digest: result(of, "meta/identity/get", { name }).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    expect(result(of, "meta/identity/get", { name: "adopted" }).roster_listing_superseded).toBe(true);
    expect(planned("adopted")).toMatchObject({ outcome: "allow", change: "tools", roster_listing_superseded: true });
    expect(Object.keys(planned("adopted")).sort()).toEqual(["change", "outcome", "rendering", "request_digest", "roster_listing_superseded", "subject_digest", "timeout_ms"]);
    expect("roster_listing_superseded" in planned("scout")).toBe(false);
    // The console's plan reads the outcome all the same, and nothing of the member.
    expect(parseChangePlan(planned("adopted"))).toEqual({ outcome: "allow" });
  });

  // [A19] source: a reset that is no part of a move has one target, the agent as it is.
  it("asks a reset that is no part of a move for the agent as it is", () => {
    const resetOf = (of: Family) => of.handle("meta/identity/update", {
      request_id: "tools-reset-alone", name: "scout", expected_spec_digest: record(of).spec_digest, set: { tool_overrides: {} },
    }) as { result?: Wire; error?: { data: Wire } };
    deniedForTools(resetOf(ruled({ worker: "deny" })));
    const elsewhere = ruled({ reviewer: "deny" });
    expect(parseIdentityOutcome(resetOf(elsewhere).result)?.outcome).toBe("done");
    expect("tool_overrides" in record(elsewhere)).toBe(false);
  });

  // [A18] source: a move that names no tool choice carries the stored ones, and the class tools is asked for the agent
  // AS THE MOVE LEAVES IT only. A member that comes to what the record holds names nothing new, and is carried too.
  it("asks a move that names no tool choice for the agent as the move leaves it, and for nothing on the profile it is of", () => {
    const here = ruled({ worker: "deny" });
    expect(parseIdentityOutcome(moveOf(here, "scout", "reviewer").result)?.outcome).toBe("done");
    expect(record(here)).toMatchObject({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    deniedForTools(moveOf(ruled({ reviewer: "deny" }), "scout", "reviewer"));
    // The stored choices written again beside the move are no change of them: carried, and asked the same way.
    const again = { tool_overrides: { families: { shell: "enable" } } };
    deniedForTools(moveOf(ruled({ reviewer: "deny" }), "scout", "reviewer", again));
    expect(parseIdentityOutcome(moveOf(ruled({ worker: "deny" }), "scout", "reviewer", again).result)?.outcome).toBe("done");
  });

  // [A19] source: an update that names choices of its own is asked for both, the agent as it is and as it leaves it.
  it("asks a move that names tool choices of its own for the agent as it is and as the move leaves it", () => {
    const named = { tool_overrides: { families: { memory: "disable" } } };
    deniedForTools(moveOf(ruled({ reviewer: "deny" }), "scout", "reviewer", named));
    deniedForTools(moveOf(ruled({ worker: "deny" }), "scout", "reviewer", named));
    // A person decides on one of the two: the move waits. Refused on the other: refused.
    const waits = ruled({ reviewer: "require_approval" });
    expect(parseIdentityOutcome(moveOf(waits, "scout", "reviewer", named).result)?.outcome).toBe("pending_decision");
    deniedForTools(moveOf(ruled({ worker: "require_approval", reviewer: "deny" }), "scout", "reviewer", named));
    // A rule for agents of a third profile takes no part: the agent is of it neither before nor after.
    const third = ruled({ operator: "deny" });
    expect(parseIdentityOutcome(moveOf(third, "scout", "reviewer", named).result)?.outcome).toBe("done");
    expect(record(third)).toMatchObject({ profile: "reviewer", tool_overrides: { families: { memory: "disable" } } });
    const allowed = stored();
    expect(parseIdentityOutcome(moveOf(allowed, "scout", "reviewer", named).result)?.outcome).toBe("done");
  });

  // [A21] source: the host's rules are asked class by class: the classes an update names, tool choices before the
  // move itself, and after them a class it only carries; and a move into a profile the host prepares is refused
  // after everything else, the host's rules among them.
  it("names the tool choices an update names before the move, the move before a set it only carries, and refuses a move into a profile the host prepares last of all", () => {
    const PREPARED = { kind: "unsupported", feature: "move_into_prepared_profile", field: "set.profile" };
    const prepared = (rules: Record<string, string> = {}) => {
      const of = ruled(rules);
      of.setProfileChange("reviewer", "prepared");
      return of;
    };
    const planOf = (of: Family, set: Wire) => of.handle("meta/identity/plan", {
      change: "update", request_id: "tools-order-plan", name: "scout", expected_spec_digest: record(of).spec_digest, set,
    }) as { result?: Wire; error?: { data: Wire } };
    // Nothing else stands against the move: the profile's own refusal, at the move and at its plan.
    expect(moveOf(prepared(), "scout", "reviewer").error?.data).toMatchObject(PREPARED);
    expect(planOf(prepared(), { profile: "reviewer" }).error?.data).toMatchObject(PREPARED);
    // The rules deny tool choices on the profile moved to. The stored choice the move would carry is refused
    // first, and so are choices the update names: which answer wins is the refusal of tools.
    deniedForTools(moveOf(prepared({ reviewer: "deny" }), "scout", "reviewer"));
    deniedForTools(planOf(prepared({ reviewer: "deny" }), { profile: "reviewer" }));
    deniedForTools(moveOf(prepared({ reviewer: "deny" }), "scout", "reviewer", { tool_overrides: { families: { memory: "disable" } } }));
    // A choice refused at its family's own field is answered before the profile's refusal too.
    expect(moveOf(prepared(), "scout", "reviewer", { tool_overrides: { families: { mob: "enable" } } }).error?.data)
      .toMatchObject({ kind: "unsupported", feature: "tool_family_grants_authority", field: "set.tool_overrides.families.mob" });
    // Rules that would have a person decide the tools do not hold such a move: it is refused, and nothing waits.
    const decided = prepared({ reviewer: "require_approval" });
    expect(moveOf(decided, "scout", "reviewer").error?.data).toMatchObject(PREPARED);
    expect(decided.decisionStatuses()).toEqual([]);
    // With a reset the rules allow, what is left is the profile's refusal.
    expect(moveOf(prepared({ reviewer: "deny" }), "scout", "reviewer", { tool_overrides: {} }).error?.data).toMatchObject(PREPARED);
    expect(record(prepared())).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    // The move itself denied by a rule, beside tool choices a rule denies. Which of the two the refusal names
    // goes by the order the rules are asked in: the classes the update names first, tool choices before the move,
    // and a class it only carries after them.
    const both = () => {
      const of = ruled({ reviewer: "deny" });
      of.setProfileChange("reviewer", "deny");
      return of;
    };
    const deniedMove = (answer: { error?: { data: Wire } }) => {
      expect(answer.error?.data).toMatchObject({ kind: "change_denied", change: "profile" });
      // The refusal of a class names no field, the move's as the tool choices'.
      expect("field" in (answer.error?.data ?? {})).toBe(false);
    };
    // Tool choices the update NAMES: the refusal names the tool choices.
    deniedForTools(moveOf(both(), "scout", "reviewer", { tool_overrides: { families: { memory: "disable" } } }));
    // A set the update only CARRIES: the refusal names the move.
    deniedMove(moveOf(both(), "scout", "reviewer"));
    // Each alone is named as it is: a carried set the rules deny, and a move they allow; a move they deny, and
    // tool choices they allow.
    deniedForTools(moveOf(ruled({ reviewer: "deny" }), "scout", "reviewer"));
    const move = stored();
    move.setProfileChange("reviewer", "deny");
    deniedMove(moveOf(move, "scout", "reviewer"));
    expect(record(move)).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    // The plan of a denied move answers the same, with no field.
    deniedMove(planOf(move, { profile: "reviewer" }));
  });

  // [A21] source: only a rule that names the class admits a change of tools. Where no rule governs it the gateway
  // refuses as soon as it reaches the class, whatever else the rules deny: a set an update only carries is reached
  // last, and is still the one named.
  it("names the tool choices at once where the host never ruled on them, also for a carried set beside a move its rules deny", () => {
    const deniedMove = (answer: { error?: { data: Wire } }) => {
      expect(answer.error?.data).toMatchObject({ kind: "change_denied", change: "profile" });
      expect("field" in (answer.error?.data ?? {})).toBe(false);
    };
    /** A family whose agent stores a choice, written while the rules allowed it, and whose host then has no rule for tool choices. */
    const unruled = () => {
      const of = stored();
      of.setToolsChange("unruled");
      return of;
    };
    const named = { tool_overrides: { families: { memory: "disable" } } };
    // No rule names the class: a carried set, named choices and a reset are each refused as a change of tools.
    deniedForTools(moveOf(unruled(), "scout", "reviewer"));
    deniedForTools(moveOf(unruled(), "scout", "reviewer", named));
    deniedForTools(moveOf(unruled(), "scout", "reviewer", { tool_overrides: {} }));
    // Beside a move the rules deny, the carried set is still the one named: the gateway refuses it on reaching it.
    const both = unruled();
    both.setProfileChange("reviewer", "deny");
    deniedForTools(moveOf(both, "scout", "reviewer"));
    deniedForTools(moveOf(both, "scout", "reviewer", named));
    // A host RULE that denies tool choices is another case: beside a move the rules deny, a carried set leaves the
    // move to be named, and named choices are named themselves.
    const ruled = stored();
    ruled.setToolsChange("deny");
    ruled.setProfileChange("reviewer", "deny");
    deniedMove(moveOf(ruled, "scout", "reviewer"));
    deniedForTools(moveOf(ruled, "scout", "reviewer", named));
    // Never ruled for every agent, and a rule that selects the agent as the move leaves it: the carried set is
    // admitted there; choices the update names are asked for the agent as it is too, where no rule governs them.
    const partly = unruled();
    partly.setToolsChange("allow", { profile: "reviewer" });
    expect(parseIdentityOutcome(moveOf(partly, "scout", "reviewer").result)?.outcome).toBe("done");
    const partlyNamed = unruled();
    partlyNamed.setToolsChange("allow", { profile: "reviewer" });
    deniedForTools(moveOf(partlyNamed, "scout", "reviewer", named));
    // The read says the same of a host that never ruled as of one whose rule denies: no change is admitted.
    expect(result(unruled(), "meta/identity/tools", { name: "scout" })).toMatchObject({ can_change: false, change_refusal: { kind: "change_denied", change: "tools" } });
    // An agent that stores no choice is moved all the same: nothing of tools is carried.
    const plain = family();
    plain.setToolsChange("unruled");
    expect(parseIdentityOutcome(moveOf(plain, "scout", "reviewer").result)?.outcome).toBe("done");
    // "Never ruled" is said of every agent: a rule that selects some agents is a rule.
    expect(() => plain.setToolsChange("unruled", { profile: "reviewer" })).toThrow();
  });

  // [A3] source: the read of an agent beside a profile says whether a change of tools is admitted for the agent on
  // that profile.
  it("is told by the read of the agent on the profile moved to whether tool choices may be changed there", () => {
    const of = ruled({ reviewer: "deny" });
    expect(result(of, "meta/identity/tools", { name: "scout" })).toMatchObject({ can_change: true });
    expect(result(of, "meta/identity/tools", { name: "scout", profile: "reviewer" })).toMatchObject({
      profile: "reviewer", can_change: false, change_refusal: { kind: "change_denied", change: "tools" },
    });
    // A new agent of that profile is told the same.
    expect(result(of, "meta/identity/tools", { profile: "reviewer" })).toMatchObject({ can_change: false, change_refusal: { kind: "change_denied" } });
    expect(result(of, "meta/identity/tools", { profile: "worker" })).toMatchObject({ can_change: true });
  });
});

describe("mock family: a change of the labels the host's rules select an agent by, of an agent that stores tool choices", () => {
  let changes = 0;
  /** An update of "scout" with `set`, as a request written by hand. */
  const changeOf = (of: Family, set: Wire) => {
    changes += 1;
    return of.handle("meta/identity/update", {
      request_id: `tools-labels-${changes}`, name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest, set,
    }) as { result?: Wire; error?: { data: Wire } };
  };
  const record = (of: Family) => result(of, "meta/identity/get", { name: "scout" });
  /**
   * A family whose host's rules select an agent by its label "tier": tool choices are allowed for an agent whose tier
   * is "trusted" and denied for every other. "scout" is trusted, carries a label the rules do not select by
   * ("desk"), and stores an enable of the shell; "ranger" has no tier.
   */
  const tiered = (rules: { trusted?: string; others?: string; label?: string; byDefault?: string } = {}) => {
    const of = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
    of.seed({ name: "scout", display_name: "Scout", profile: "worker", labels: { tier: "trusted", desk: "north" } });
    of.seed({ name: "ranger", display_name: "Ranger", profile: "worker" });
    of.setAuthorityLabels(["tier"]);
    // The change of such a label is a class of its own, which the host's rules hold for a person here; `label` is
    // another answer of theirs ("deny": a rule denies it; "unruled": no rule names the class, and what the host's
    // rules give a change no rule names decides, `byDefault`: deny where the script is told nothing).
    of.setAuthorityChange(rules.label ?? "require_approval");
    if (rules.byDefault) of.setChangeDefault(rules.byDefault);
    result(of, "meta/identity/update", {
      request_id: "tools-labels-seed", name: "scout", expected_spec_digest: record(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    of.setToolsChange(rules.others ?? "deny");
    of.setToolsChange(rules.trusted ?? "allow", { label: ["tier", "trusted"] });
    return of;
  };
  const deniedForTools = (answer: { error?: { data: Wire } }) => {
    expect(answer.error?.data).toMatchObject({ kind: "change_denied", change: "tools" });
    expect("field" in (answer.error?.data ?? {})).toBe(false);
  };
  const SHELL = { tool_overrides: { families: { shell: "enable" } } };

  // [A20] source: a change of the labels a rule selects by, that names no tool choice, carries the stored ones: it is
  // also a change of tools, asked for the agent AS THE CHANGE LEAVES IT only.
  it("is refused as a change of tools where the rules deny tool choices for the agent as the change of labels leaves it, and nothing is written", () => {
    // The label taken off: the agent is no longer one the rules allow tool choices for.
    const removed = tiered();
    deniedForTools(changeOf(removed, { labels_remove: ["tier"] }));
    expect(record(removed)).toMatchObject({ labels: { tier: "trusted", desk: "north" }, ...SHELL });
    // The label set to another value: the same.
    deniedForTools(changeOf(tiered(), { labels: { tier: "guest" } }));
    // The label set on an agent that did not carry it: a change of what the rules select by too. Here the agent
    // comes to be one the rules deny tool choices for.
    const gained = tiered({ trusted: "deny", others: "allow" });
    const ranger = () => result(gained, "meta/identity/get", { name: "ranger" });
    result(gained, "meta/identity/update", { request_id: "tools-labels-gain-seed", name: "ranger", expected_spec_digest: ranger().spec_digest, set: SHELL });
    const set = gained.handle("meta/identity/update", {
      request_id: "tools-labels-gain", name: "ranger", expected_spec_digest: ranger().spec_digest, set: { labels: { tier: "trusted" } },
    }) as { error?: { data: Wire } };
    deniedForTools(set);
    expect("tier" in (ranger().labels as Wire)).toBe(false);
    // The plan of the same change answers the same refusal.
    const planned = tiered();
    const plan = planned.handle("meta/identity/plan", {
      change: "update", request_id: "tools-labels-plan", name: "scout", expected_spec_digest: record(planned).spec_digest, set: { labels_remove: ["tier"] },
    }) as { error?: { data: Wire } };
    deniedForTools(plan);
    // It is asked for the agent as the change leaves it alone: denied for the agent as it is and allowed as it
    // leaves, the carried choice is no reason to refuse. What is left is the change of the label itself, which
    // waits for a person; once decided it is made, and the stored choice is kept.
    const leaves = tiered({ trusted: "deny", others: "allow" });
    const held = changeOf(leaves, { labels_remove: ["tier"] }).result as Wire;
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    expect(leaves.decide(String(held.decision_id))).toBe(true);
    expect(record(leaves)).toMatchObject({ labels: { desk: "north" }, ...SHELL });
    expect("tier" in (record(leaves).labels as Wire)).toBe(false);
  });

  // [A20] source, seen: the change of a label the rules select by is a change of the class authority. A gateway
  // answered a label taken off with a reset of the tool choices, in one request, with a decision to wait for where
  // a rule holds the class for a person, and with the refusal of the class where no rule names it. Nowhere was it
  // made at once.
  it("holds the change of such a label for a person, or refuses it where no rule lets a person change it: never made at once, also with a reset of the tool choices in the same request", () => {
    const off = { labels_remove: ["tier"], tool_overrides: { families: {} } };
    const deniedLabel = (answer: { error?: { data: Wire } }) => {
      expect(answer.error?.data).toMatchObject({ kind: "change_denied", change: "authority", retryable: false });
      // The refusal of a class names no field.
      expect("field" in (answer.error?.data ?? {})).toBe(false);
    };
    // A rule holds the class for a person. The reset is asked for the agent as it is, where the rules allow it; the
    // request waits, and until it is decided the record keeps the label and the stored choice, and names the request.
    const of = tiered();
    const held = changeOf(of, off).result as Wire;
    expect(Object.keys(held).sort()).toEqual(["deadline_ms", "decision_id", "operation_id", "outcome"]);
    expect(held.outcome).toBe("pending_decision");
    expect(record(of)).toMatchObject({ labels: { tier: "trusted", desk: "north" }, ...SHELL, open_operations: [held.operation_id] });
    expect(result(of, "meta/identity/operation", { operation_id: held.operation_id })).toMatchObject({ outcome: "pending_decision" });
    // Decided, it is made whole: the record has neither the label nor a choice, and names no open request.
    expect(of.decide(String(held.decision_id))).toBe(true);
    expect(result(of, "meta/identity/operation", { operation_id: held.operation_id })).toMatchObject({ outcome: "done", agents: [{ name: "scout", state: "committed" }] });
    expect(record(of).labels).toEqual({ desk: "north" });
    expect("tool_overrides" in record(of)).toBe(false);
    expect("open_operations" in record(of)).toBe(false);
    // No rule lets a person change the label: the same request is refused as a change of the label, and nothing is written.
    const closed = tiered({ label: "deny" });
    deniedLabel(changeOf(closed, off));
    expect(record(closed)).toMatchObject({ labels: { tier: "trusted", desk: "north" }, ...SHELL });
    expect("open_operations" in record(closed)).toBe(false);
    // The label alone, of an agent that stores no choice: the same two answers.
    const ranger = (team: Family) => result(team, "meta/identity/get", { name: "ranger" });
    const plain = (team: Family) => team.handle("meta/identity/update", {
      request_id: "tools-labels-authority-plain", name: "ranger", expected_spec_digest: ranger(team).spec_digest, set: { labels: { tier: "guest" } },
    }) as { result?: Wire; error?: { data: Wire } };
    expect(parseIdentityOutcome(plain(tiered()).result)?.outcome).toBe("pending_decision");
    deniedLabel(plain(tiered({ label: "deny" })));
    // Which class a refusal names goes by the order the rules are asked in [A21]: tool choices the update names
    // come before the label, the label before a set the update only carries where a RULE denies that set, and a
    // carried set no rule names is refused as soon as it is reached.
    deniedForTools(changeOf(tiered({ label: "deny" }), { labels_remove: ["tier"], tool_overrides: { families: { memory: "disable" } } }));
    deniedLabel(changeOf(tiered({ label: "deny" }), { labels_remove: ["tier"] }));
    deniedForTools(changeOf(tiered({ label: "deny", others: "unruled" }), { labels_remove: ["tier"] }));
    // The plan answers as the change does, and names the class that decides.
    const planOf = (team: Family, set: Wire) => team.handle("meta/identity/plan", {
      change: "update", request_id: "tools-labels-authority-plan", name: "scout", expected_spec_digest: record(team).spec_digest, set,
    }) as { result?: Wire; error?: { data: Wire } };
    expect(planOf(tiered(), off).result).toMatchObject({ outcome: "require_approval", change: "authority" });
    deniedLabel(planOf(tiered({ label: "deny" }), off));
    // A rule that would let the change through without a person is none a gateway starts with.
    expect(() => tiered({ label: "allow" })).toThrow(/without a person/);
  });

  // [A20] seen: a host whose rules name no rule for the change of such a label, and ALLOW what no rule of theirs
  // names. A label TAKEN OFF is then made at once; a label SET is refused, since only a person's decision sets one.
  it("under a host that allows what no rule names: makes a label taken off at once, alone or with a reset, and refuses a label that is set", () => {
    const permissive = () => {
      const of = tiered({ label: "unruled", byDefault: "allow" });
      // An agent that carries the label and stores no tool choice.
      of.seed({ name: "marked", display_name: "Marked", profile: "worker", labels: { tier: "trusted" } });
      return of;
    };
    let asks = 0;
    const ask = (of: Family, method: string, name: string, set: Wire) => {
      asks += 1;
      return of.handle(method, {
        ...(method === "meta/identity/plan" ? { change: "update" } : {}),
        request_id: `tools-labels-default-${asks}`, name, expected_spec_digest: result(of, "meta/identity/get", { name }).spec_digest, set,
      }) as { result?: Wire; error?: { message: string; data: Wire } };
    };
    const NEEDS = { kind: "authority_field_needs_approval", key: "tier", retryable: false };
    const SENTENCE = "This label is an authority field, which only a human decision sets: leave it out, or ask under a rule that requires approval.";
    const needsAPerson = (answer: { error?: { message: string; data: Wire } }) => {
      expect(answer.error?.data).toMatchObject(NEEDS);
      expect("field" in (answer.error?.data ?? {})).toBe(false);
      expect(answer.error?.message).toBe(SENTENCE);
    };
    // Taken off an agent that stores no tool choice: planned as allowed, by the class of the label, and made at once.
    const alone = permissive();
    expect(ask(alone, "meta/identity/plan", "marked", { labels_remove: ["tier"] }).result).toMatchObject({ outcome: "allow", change: "authority", timeout_ms: 14_400_000 });
    expect(ask(alone, "meta/identity/update", "marked", { labels_remove: ["tier"] }).result).toMatchObject({ outcome: "done", agents: [{ name: "marked", state: "committed", spec_revision: 2 }] });
    expect(result(alone, "meta/identity/get", { name: "marked" }).labels).toEqual({});
    // Taken off with a reset of stored choices in the same request: planned by the class of the label, with the tools
    // rules' own answer beside it, and made at once.
    const withReset = permissive();
    const off = { labels_remove: ["tier"], tool_overrides: { families: {} } };
    expect(ask(withReset, "meta/identity/plan", "scout", off).result).toMatchObject({ outcome: "allow", change: "authority", tools_outcome: "allow" });
    expect(ask(withReset, "meta/identity/update", "scout", off).result).toMatchObject({ outcome: "done" });
    expect(record(withReset).labels).toEqual({ desk: "north" });
    expect("tool_overrides" in record(withReset)).toBe(false);
    // Taken off alone, of an agent that stores a choice: still refused over the choice it would carry. A change of
    // tools needs a rule of its own, whatever the host's rules give what no rule names.
    for (const others of ["deny", "unruled"]) {
      const carried = tiered({ label: "unruled", byDefault: "allow", others });
      deniedForTools(ask(carried, "meta/identity/update", "scout", { labels_remove: ["tier"] }));
      expect(record(carried)).toMatchObject({ labels: { tier: "trusted", desk: "north" }, ...SHELL });
    }
    // SET on an agent that did not carry it: refused, and its plan with it. Nothing is written.
    const set = permissive();
    needsAPerson(ask(set, "meta/identity/plan", "ranger", { labels: { tier: "trusted" } }));
    needsAPerson(ask(set, "meta/identity/update", "ranger", { labels: { tier: "trusted" } }));
    expect(result(set, "meta/identity/get", { name: "ranger" }).labels).toEqual({});
    // A new agent with it: the same refusal, as under every host.
    needsAPerson(set.handle("meta/identity/create", { request_id: "tools-labels-default-create", agents: [{ name: "courier", profile: "worker", labels: { tier: "trusted" } }] }) as { error?: { message: string; data: Wire } });
    // Seen: set to another value, the agent still carries such a label after the change, so the change is
    // refused the same (a gateway answered so, and the same for one of two such labels taken off).
    needsAPerson(ask(permissive(), "meta/identity/update", "marked", { labels: { tier: "guest" } }));
    // Seen: one of two such labels taken off leaves the agent carrying the other, and is refused naming the one it
    // would still carry; both taken off are made at once.
    const two = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
    two.seed({ name: "marked", display_name: "Marked", profile: "worker", labels: { team: "core", tier: "gold" } });
    two.setAuthorityLabels(["team", "tier"]);
    two.setChangeDefault("allow");
    const one = ask(two, "meta/identity/update", "marked", { labels_remove: ["tier"] });
    expect(one.error?.data).toMatchObject({ kind: "authority_field_needs_approval", key: "team", retryable: false });
    expect("field" in (one.error?.data ?? {})).toBe(false);
    expect(result(two, "meta/identity/get", { name: "marked" }).labels).toEqual({ team: "core", tier: "gold" });
    expect(ask(two, "meta/identity/plan", "marked", { labels_remove: ["team", "tier"] }).result).toMatchObject({ outcome: "allow", change: "authority" });
    expect(ask(two, "meta/identity/update", "marked", { labels_remove: ["team", "tier"] }).result).toMatchObject({ outcome: "done" });
    expect(result(two, "meta/identity/get", { name: "marked" }).labels).toEqual({});
    // A label the rules do not select by is set at once, as under every host.
    expect(ask(permissive(), "meta/identity/update", "ranger", { labels: { desk: "south" } }).result).toMatchObject({ outcome: "done" });
    // The same three requests under a host that DENIES what no rule names (the script, told nothing): the label
    // taken off and the label set are both refused as a change of the label.
    const strict = () => {
      const of = tiered({ label: "unruled" });
      of.seed({ name: "marked", display_name: "Marked", profile: "worker", labels: { tier: "trusted" } });
      return of;
    };
    for (const [name, change] of [["marked", { labels_remove: ["tier"] }], ["ranger", { labels: { tier: "trusted" } }]] as const) {
      const answer = ask(strict(), "meta/identity/update", name, change);
      expect(answer.error?.data).toMatchObject({ kind: "change_denied", change: "authority" });
      expect("field" in (answer.error?.data ?? {})).toBe(false);
    }
    // And where a rule holds the class for a person, the label set waits, and is made once decided.
    const ruled = tiered();
    const held = ask(ruled, "meta/identity/update", "ranger", { labels: { tier: "trusted" } }).result as Wire;
    expect(held.outcome).toBe("pending_decision");
    expect(ruled.decide(String(held.decision_id))).toBe(true);
    expect(result(ruled, "meta/identity/get", { name: "ranger" }).labels).toEqual({ tier: "trusted" });
    // The host's answer for what no rule names is to deny or to allow.
    expect(() => tiered({ byDefault: "require_approval" })).toThrow(/deny or allow/);
    // A script told only that the host allows what no rule names, and nothing of a rule for the label: no rule
    // names the class, so that answer decides.
    const told = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
    told.seed({ name: "marked", display_name: "Marked", profile: "worker", labels: { tier: "trusted" } });
    told.setAuthorityLabels(["tier"]);
    told.setChangeDefault("allow");
    expect(ask(told, "meta/identity/update", "marked", { labels_remove: ["tier"] }).result).toMatchObject({ outcome: "done" });
  });

  it("carries nothing where the change is of a label the rules do not select by, where the label stays as it is, and for an agent that stores no choice", () => {
    // The rules deny tool choices for every agent; none of these is a change of tools.
    const everywhere = () => tiered({ trusted: "deny" });
    const desk = everywhere();
    expect(parseIdentityOutcome(changeOf(desk, { labels: { desk: "south" } }).result)?.outcome).toBe("done");
    expect(record(desk)).toMatchObject({ labels: { tier: "trusted", desk: "south" }, ...SHELL });
    expect(parseIdentityOutcome(changeOf(everywhere(), { labels_remove: ["desk"] }).result)?.outcome).toBe("done");
    // The selecting label written again with the value it has changes nothing the rules select by.
    expect(parseIdentityOutcome(changeOf(everywhere(), { labels: { tier: "trusted", desk: "south" } }).result)?.outcome).toBe("done");
    // An agent that stores no choice: nothing of tools is asked. The change of the label waits for a person, as
    // that class does, and is made once decided.
    const plain = everywhere();
    const ranger = result(plain, "meta/identity/get", { name: "ranger" });
    const answer = plain.handle("meta/identity/update", {
      request_id: "tools-labels-plain", name: "ranger", expected_spec_digest: ranger.spec_digest, set: { labels: { tier: "guest" } },
    }) as { result?: Wire };
    expect(parseIdentityOutcome(answer.result)?.outcome).toBe("pending_decision");
    expect(plain.decide(String(answer.result?.decision_id))).toBe(true);
    expect(result(plain, "meta/identity/get", { name: "ranger" }).labels).toEqual({ tier: "guest" });
  });

  // [A19] source: a reset is asked for the agent as it is alone, so with a reset the stored choices are no reason to
  // refuse the change of the label. [A20] seen: the change of the label itself still waits for a person.
  it("asks a reset in the same request as the change of the label for the agent as it is, and for nothing as the change leaves it", () => {
    const of = tiered();
    const held = changeOf(of, { labels_remove: ["tier"], tool_overrides: {} }).result as Wire;
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    expect(of.decide(String(held.decision_id))).toBe(true);
    expect(record(of).labels).toEqual({ desk: "north" });
    expect("tool_overrides" in record(of)).toBe(false);
    // Denied for the agent as it is, the step is refused, whatever the rules give the agent as it leaves.
    const here = tiered({ trusted: "deny", others: "allow" });
    deniedForTools(changeOf(here, { labels_remove: ["tier"], tool_overrides: {} }));
    expect(record(here)).toMatchObject({ labels: { tier: "trusted", desk: "north" }, ...SHELL });
  });

  it("asks tool choices named beside a change of labels for the agent as it is and as the change leaves it", () => {
    const named = { labels_remove: ["tier"], tool_overrides: { families: { memory: "disable" } } };
    deniedForTools(changeOf(tiered(), named));
    deniedForTools(changeOf(tiered({ trusted: "deny", others: "allow" }), named));
    // Allowed for both: what is left is the change of the label, which waits for a person and is then made whole.
    const allowed = tiered({ others: "allow" });
    const held = changeOf(allowed, named).result as Wire;
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    expect(allowed.decide(String(held.decision_id))).toBe(true);
    expect(record(allowed)).toMatchObject({ labels: { desk: "north" }, tool_overrides: { families: { memory: "disable" } } });
  });

  it("waits for a person where the rules have a change of tools decided for the agent as the change of labels leaves it", () => {
    const of = tiered({ others: "require_approval" });
    const held = changeOf(of, { labels_remove: ["tier"] }).result as Wire;
    expect(parseIdentityOutcome(held)?.outcome).toBe("pending_decision");
    expect(record(of).labels).toEqual({ tier: "trusted", desk: "north" });
    expect(of.decide(String(held.decision_id))).toBe(true);
    expect(record(of)).toMatchObject({ labels: { desk: "north" }, ...SHELL });
  });

  // [A3] source: the read asks the class for the agent with the labels it has.
  it("is told by the read whether tool choices may be changed for the agent with the labels it has", () => {
    const of = tiered();
    expect(result(of, "meta/identity/tools", { name: "scout" })).toMatchObject({ can_change: true });
    expect(result(of, "meta/identity/tools", { name: "ranger" })).toMatchObject({ can_change: false, change_refusal: { kind: "change_denied", change: "tools" } });
    // Two rules that both select the agent: the strictest answer is the agent's.
    const both = tiered();
    both.setToolsChange("deny", { profile: "worker" });
    expect(result(both, "meta/identity/tools", { name: "scout" })).toMatchObject({ can_change: false });
    // A rule named again replaces the one before.
    const again = tiered();
    again.setToolsChange("deny", { label: ["tier", "trusted"] });
    expect(result(again, "meta/identity/tools", { name: "scout" })).toMatchObject({ can_change: false });
    again.setToolsChange("allow", { label: ["tier", "trusted"] });
    expect(result(again, "meta/identity/tools", { name: "scout" })).toMatchObject({ can_change: true });
  });

  // [A20] seen: a NEW agent with a label the rules select by is never made at once. What decides it is what the
  // rules give the CREATE, not the class of a label's change: where nothing holds the create for a person it is
  // refused, and its plan with it; where a rule holds the create of an agent so labelled, it waits.
  it("never makes a new agent with such a label at once: refused where nothing holds its create for a person, held where a rule does; and asks its tool choices for the agent with the labels it is made with", () => {
    const labelled = { name: "courier", profile: "worker", labels: { tier: "trusted" } };
    const NEEDS = { kind: "authority_field_needs_approval", key: "tier", retryable: false };
    const SENTENCE = "This label is an authority field, which only a human decision sets: leave it out, or ask under a rule that requires approval.";
    const noAgent = (of: Family, name: string) => expect(refused(of, "meta/identity/get", { name }).data).toMatchObject({ kind: "identity_unknown", field: "name" });
    // The create itself is allowed. Whatever the rules give the CHANGE of such a label, the create is refused.
    for (const label of ["deny", "require_approval"]) {
      const of = tiered({ label });
      const answer = refused(of, "meta/identity/create", { request_id: "tools-labels-create", agents: [labelled] });
      expect(answer.code).toBe(of.IDENTITY_REFUSED_CODE);
      expect(answer.data).toMatchObject(NEEDS);
      expect("field" in answer.data).toBe(false);
      expect(answer.message).toBe(SENTENCE);
      // The plan of the same create is refused the same.
      const planned = refused(of, "meta/identity/plan", { change: "create", request_id: "tools-labels-create-plan", agents: [labelled] });
      expect(planned.data).toMatchObject(NEEDS);
      expect("field" in planned.data).toBe(false);
      // No agent, and nothing waits under the request's id.
      noAgent(of, "courier");
      expect(result(of, "meta/identity/operation", { request_id: "tools-labels-create" })).toMatchObject({ outcome: "unknown" });
    }
    // A rule holds the create of an agent so labelled for a person: its plan says so, and the create waits. Its
    // tool choices are asked for the agent with the labels it is made with, where the rules allow them.
    const of = tiered();
    of.setCreateChange("require_approval", { label: ["tier", "trusted"] });
    expect(result(of, "meta/identity/plan", { change: "create", request_id: "tools-labels-held-plan", agents: [labelled] }))
      .toMatchObject({ outcome: "require_approval", change: "create", approver_id: "owner", timeout_ms: 86_400_000 });
    const held = result(of, "meta/identity/create", { request_id: "tools-labels-held", agents: [{ ...labelled, ...SHELL }] });
    expect(Object.keys(held).sort()).toEqual(["deadline_ms", "decision_id", "operation_id", "outcome"]);
    expect(held.outcome).toBe("pending_decision");
    // The decision of a new agent is open a day where the host's rules name no time of their own.
    expect(held.deadline_ms).toBe(1_762_000_000_000 + 86_400_000);
    // While it waits there is no agent.
    noAgent(of, "courier");
    expect(result(of, "meta/identity/operation", { request_id: "tools-labels-held" })).toMatchObject({ outcome: "pending_decision" });
    // Decided, the agent is made with the label and its tool choices, and its record says that a person decided it.
    expect(of.decide(String(held.decision_id))).toBe(true);
    expect(result(of, "meta/identity/operation", { request_id: "tools-labels-held" }))
      .toMatchObject({ outcome: "done", agents: [{ name: "courier", seat: "seated", state: "committed", spec_revision: 1 }] });
    expect(result(of, "meta/identity/get", { name: "courier" }))
      .toMatchObject({ labels: { tier: "trusted" }, ...SHELL, provenance: { entered: "created", consent: { form: "decided" } } });
    // A new agent with no label, or with a label the rules do not select by, is made at once, under a rule's consent.
    const plain = tiered();
    expect(result(plain, "meta/identity/plan", { change: "create", request_id: "tools-labels-plain-plan", agents: [{ name: "porter", profile: "worker" }] }))
      .toMatchObject({ outcome: "allow", change: "create", timeout_ms: 86_400_000 });
    expect(result(plain, "meta/identity/create", { request_id: "tools-labels-plain", agents: [{ name: "porter", profile: "worker" }] }).outcome).toBe("done");
    expect(result(plain, "meta/identity/create", { request_id: "tools-labels-desk", agents: [{ name: "clerk", profile: "worker", labels: { desk: "north" } }] }).outcome).toBe("done");
    expect(result(plain, "meta/identity/get", { name: "clerk" })).toMatchObject({ labels: { desk: "north" }, provenance: { consent: { form: "allowed" } } });
    // A rule that holds the create of an agent so labelled holds no other create.
    const other = tiered();
    other.setCreateChange("require_approval", { label: ["tier", "trusted"] });
    expect(result(other, "meta/identity/create", { request_id: "tools-labels-other", agents: [{ name: "porter", profile: "worker" }] }).outcome).toBe("done");
    // The tool choices of a new agent that carries no such label are asked for an agent without it: refused.
    const denied = tiered().handle("meta/identity/create", {
      request_id: "tools-labels-create-plain", agents: [{ name: "porter", profile: "worker", ...SHELL }],
    }) as { error?: { data: Wire } };
    deniedForTools(denied);
  });

  // [A18] source: an update that names the profile the agent is of already is no move, and carries nothing.
  it("is no move, and carries nothing, where the update names the profile the agent is of", () => {
    const of = tiered({ trusted: "deny" });
    expect(parseIdentityOutcome(changeOf(of, { profile: "worker", display_name: "Scout the same" }).result)?.outcome).toBe("done");
    expect(record(of)).toMatchObject({ profile: "worker", display_name: "Scout the same", ...SHELL });
  });
});

describe("mock family: a change the scripted gateway refuses", () => {
  /** An update of one agent's tool choices, written by hand past the model. */
  const byHand = (of: Family, name: string, families: Wire) => {
    requests += 1;
    return refused(of, "meta/identity/update", {
      request_id: `tools-refused-${requests}`,
      name,
      expected_spec_digest: result(of, "meta/identity/get", { name }).spec_digest,
      set: { tool_overrides: { families } },
    });
  };

  // [A1] source, document: the kinds, the features, the fields and the one sentence. [A8] document: a value that is no object, at the member; stated: the parser's refusal, with no field.
  it("is refused at the family's own row, and nothing is written", () => {
    const of = family();
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "image_generation"));
    of.setToolGate("worker", ["memory"]);
    const cases: Array<[Wire, string, string, string?]> = [
      [{ mob: "enable" }, "unsupported", "mob", "tool_family_grants_authority"],
      [{ workgraph: "enable" }, "unsupported", "workgraph", "tool_family_grants_authority"],
      [{ comms: "disable" }, "unsupported", "comms", "tool_family_always_on"],
      [{ comms: "enable" }, "unsupported", "comms", "tool_family_always_on"],
      [{ image_generation: "enable" }, "unsupported", "image_generation", "tool_family_not_offered_by_host"],
      [{ memory: "enable" }, "unsupported", "memory", "tool_family_grant_required"],
      [{ shell: "inherit" }, "invalid_request", "shell"],
      [{ shell: "on" }, "invalid_request", "shell"],
      [{ web_search: "enable" }, "invalid_request", "web_search"],
      // A switch the family does not take is said before a name that is no family, whatever their order.
      [{ another: "enable", comms: "disable" }, "unsupported", "comms", "tool_family_always_on"],
    ];
    for (const [families, kind, id, feature] of cases) {
      const error = byHand(of, "scout", families);
      const refusal = identityRefusalOf({ rpcError: error });
      expect(refusal?.kind, JSON.stringify(families)).toBe(kind);
      expect(refusal?.data.feature, JSON.stringify(families)).toBe(feature);
      // Every unsupported refusal says the kind's one sentence, as its message and as its detail.
      if (kind === "unsupported") {
        expect(error.message, JSON.stringify(families)).toBe(UNSUPPORTED);
        expect(error.data.detail, JSON.stringify(families)).toBe(UNSUPPORTED);
      }
      expect(toolsRefusalTarget("update", refusal?.field), JSON.stringify(families)).toEqual({ unit: { kind: "family", id } });
      expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
    }
    const sent = (value: unknown) => identityRefusalOf({ rpcError: refused(of, "meta/identity/update", {
      request_id: `tools-malformed-${(requests += 1)}`, name: "scout",
      expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest, set: { tool_overrides: value },
    }) });
    // A value that is no JSON object is refused at the member: the Tools field, and no row of it.
    for (const value of ["enable", [], 7]) {
      const refusal = sent(value);
      expect(refusal, JSON.stringify(value)).toMatchObject({ kind: "invalid_request", field: "set.tool_overrides", data: { problem: "malformed" } });
      expect(toolsRefusalTarget("update", refusal?.field), JSON.stringify(value)).toEqual({});
    }
    // A member the request does not take, and families that are no object, are refused when the request is parsed:
    // the refusal names no field, so it is no row's and not the section's: it is the form's own notice.
    for (const value of [{ families: "shell" }, { bundles: { research: "enable" } }, { families: { shell: "enable" }, bundles: {} }]) {
      const refusal = sent(value);
      expect(refusal?.kind, JSON.stringify(value)).toBe("invalid_request");
      expect(refusal?.field, JSON.stringify(value)).toBeUndefined();
      expect(toolsRefusalTarget("update", refusal?.field), JSON.stringify(value)).toBeNull();
    }
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
    // The same on a create.
    const created = refused(of, "meta/identity/create", { request_id: "tools-create-mob", agents: [{ name: "courier", profile: "worker", tool_overrides: { families: { mob: "enable" } } }] });
    expect(toolsRefusalTarget("create", identityRefusalOf({ rpcError: created })?.field)).toEqual({ unit: { kind: "family", id: "mob" } });
    expect(of.agents.has("courier")).toBe(false);
  });

  // [A1] [A6] source: what a change may store for a family.
  it("is never built by the model for the choices the family refuses", () => {
    const of = family();
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), mob: true });
    const section = sectionOf(of, "scout");
    // The rows offer neither, and a form that holds one by hand builds no member.
    expect(drafted(section, [["mob", "enable"], ["comms", "disable"]])).toEqual({ families: {}, rest: {} });
    expect(updateToolOverridesMember(section, { families: { mob: "enable" }, rest: {} })).toEqual({ changed: false });
    expect(updateToolOverridesMember(section, { families: { comms: "disable" }, rest: {} })).toEqual({ changed: false });
    expect(toolUnitControl(section, unitOf(section, "comms"))).toEqual({
      kind: "read_only",
      stored: "It follows the profile. The profile turns it on.",
      why: "It cannot be switched: every build includes it.",
    });
    // Team management disabled, for an agent whose profile gives it: the script's switch would take it, and the
    // model builds none, as for every family.
    expect(unitOf(section, "mob").switchable).toMatchObject({ enable: false, disable: true });
    expect(drafted(section, [["mob", "disable"]])).toEqual({ families: {}, rest: {} });
    expect(updateToolOverridesMember(section, { families: { mob: "disable" }, rest: {} })).toEqual({ changed: false });
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
  });

  // [A2] stated, document: -32030 by presence, before the parse. [A3] source: the read's refusal. [A6] source: switchable says what a change may store, whoever asks.
  it("tells a caller the console does not let change tools so in the read, and refuses a change sent all the same", () => {
    const of = family();
    of.setToolsCaller({ can_change: false });
    const section = sectionOf(of, "scout");
    expect(section.state).toEqual({ mode: "read_only", cause: "caller", why: "You can see this agent's tools but not change them. Only someone the host's access settings allow to change this agent's tools can.", refusal: "access_denied" });
    // The units still say what a change may store for each family; the section offers nothing all the same.
    expect(unitOf(section, "shell").switchable).toEqual({ enable: true, disable: true });
    for (const entry of section.tools.units) {
      expect(toolChoiceOptions(section, entry)).toEqual([]);
      expect(toolUnitControl(section, entry).kind).toBe("read_only");
    }
    expect(updateToolOverridesMember(section, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: false });
    // Sent past the model: the console's own refusal, not one of the family, and nothing written.
    const error = byHand(of, "scout", { shell: "enable" });
    expect(error).toEqual({
      code: of.ACCESS_DENIED_CODE,
      // The gateway's own sentence names the permission.
      message: "access denied: agent.tool_grants.manage",
      data: { kind: "access_denied", action: "agent.tool_grants.manage", resource: "scout" },
    });
    expect(identityRefusalOf({ rpcError: error })).toBeNull();
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
    // Whatever the member holds: a disable, a reset, a choice the family would refuse, a name that is no family.
    for (const families of [{ memory: "disable" }, {}, { mob: "enable" }, { web_search: "enable" }]) {
      expect(byHand(of, "scout", families).code, JSON.stringify(families)).toBe(of.ACCESS_DENIED_CODE);
    }
    // Also a member of a wrong shape: the console asks only whether it is there, before the request is parsed.
    for (const value of ["enable", [], { families: "shell" }, { bundles: {} }]) {
      requests += 1;
      const wrong = refused(of, "meta/identity/update", {
        request_id: `tools-caller-shape-${requests}`, name: "scout",
        expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest, set: { tool_overrides: value },
      });
      expect(wrong.code, JSON.stringify(value)).toBe(of.ACCESS_DENIED_CODE);
    }
    // And before the agent is looked up: a name no agent holds, a digest that is not the record's.
    expect(refused(of, "meta/identity/update", { request_id: "tools-caller-nobody", name: "nobody", expected_spec_digest: "sha256:0", set: { tool_overrides: { families: {} } } }).code)
      .toBe(of.ACCESS_DENIED_CODE);
    // [A14] stated: a member that is null is no member, so this caller is not refused over it: the update is of something else, and is made.
    result(of, "meta/identity/update", {
      request_id: "tools-caller-null", name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest,
      set: { tool_overrides: null, display_name: "Scout the first" },
    });
    // On a create there is no agent to name.
    const created = refused(of, "meta/identity/create", { request_id: "tools-caller-create", agents: [{ name: "courier", profile: "worker", tool_overrides: { families: { shell: "enable" } } }] });
    expect(created.data).toEqual({ kind: "access_denied", action: "agent.tool_grants.manage", resource: null });
    expect(of.agents.has("courier")).toBe(false);
    // The same caller may still change what is no tool choice.
    result(of, "meta/identity/update", {
      request_id: "tools-caller-other", name: "scout", expected_spec_digest: result(of, "meta/identity/get", { name: "scout" }).spec_digest, set: { display_name: "The scout" },
    });
  });

  // [A6] source: the reasons. [A1] source: nobody enables shared work items or team management for one agent.
  // [A2] source: a caller the console takes no tool choices from cannot carry one either. A move, or a change of
  // the labels the rules select by, of an agent whose record holds choices, and the plan of either, are answered
  // the console's own refusal, for the agent the update names.
  it("refuses a caller the console takes no tool choices from a change that would carry an agent's stored choices, and its plan", () => {
    const of = family();
    of.setAuthorityLabels(["tier"]);
    const record = () => result(of, "meta/identity/get", { name: "scout" });
    result(of, "meta/identity/update", { request_id: "tools-carried-seed", name: "scout", expected_spec_digest: record().spec_digest, set: { tool_overrides: { families: { shell: "enable" } } } });
    of.setToolsCaller({ can_change: false });
    const DENIED = { code: of.ACCESS_DENIED_CODE, message: "access denied: agent.tool_grants.manage", data: { kind: "access_denied", action: "agent.tool_grants.manage", resource: "scout" } };
    let sent = 0;
    const update = (set: Wire) => {
      sent += 1;
      return of.handle("meta/identity/update", { request_id: `tools-carried-${sent}`, name: "scout", expected_spec_digest: record().spec_digest, set }) as { result?: Wire; error?: Wire };
    };
    const plan = (set: Wire) => {
      sent += 1;
      return of.handle("meta/identity/plan", { change: "update", request_id: `tools-carried-plan-${sent}`, name: "scout", expected_spec_digest: record().spec_digest, set }) as { result?: Wire; error?: Wire };
    };
    // A move, and a change of a label the rules select by: each would carry the stored choice.
    for (const set of [{ profile: "reviewer" }, { labels: { tier: "trusted" } }, { profile: "reviewer", display_name: "Scout the moved" }]) {
      expect(update(set).error, JSON.stringify(set)).toEqual(DENIED);
      expect(plan(set).error, JSON.stringify(set)).toEqual(DENIED);
      expect(identityRefusalOf({ rpcError: update(set).error })).toBeNull();
    }
    expect(record()).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    // It cannot reset first either: the reset is a member of tool choices.
    expect(update({ profile: "reviewer", tool_overrides: {} }).error).toEqual(DENIED);
    expect(plan({ profile: "reviewer", tool_overrides: {} }).error).toEqual(DENIED);
    // What carries nothing is not refused so: a change of something else, of a label the rules do not select by,
    // an update that names the profile the agent is of.
    for (const set of [{ display_name: "The scout" }, { labels: { desk: "north" } }, { profile: "worker", display_name: "Scout" }]) {
      expect(parseIdentityOutcome(update(set).result)?.outcome, JSON.stringify(set)).toBe("done");
    }
    // An agent that stores no choice is moved by the same caller: there is nothing to carry.
    const ranger = result(of, "meta/identity/get", { name: "ranger" });
    const moved = of.handle("meta/identity/update", { request_id: "tools-carried-plain", name: "ranger", expected_spec_digest: ranger.spec_digest, set: { profile: "reviewer" } }) as { result?: Wire };
    expect(parseIdentityOutcome(moved.result)?.outcome).toBe("done");
    // The request's own faults are answered before the caller's standing is asked for a carried set: a profile the
    // team does not have, a record that changed since.
    expect((update({ profile: "nobody" }).error as { data: Wire }).data).toMatchObject({ kind: "profile_unknown" });
    const stale = of.handle("meta/identity/update", { request_id: "tools-carried-stale", name: "scout", expected_spec_digest: "sha256:0", set: { profile: "reviewer" } }) as { error?: { data: Wire } };
    expect(stale.error?.data).toMatchObject({ kind: "stale_spec" });
    // And the standing is asked before the host's rules: a move the rules deny is answered the caller's refusal.
    of.setProfileChange("reviewer", "deny");
    expect(update({ profile: "reviewer" }).error).toEqual(DENIED);
  });

  // [A21] source: the gateway fits the tool choices before all of the request's later checks.
  it("answers a switch a family does not take before a profile or a peer the team does not have, and before a record that changed since", () => {
    const of = family();
    const digest = () => result(of, "meta/identity/get", { name: "scout" }).spec_digest;
    let sent = 0;
    const update = (params: Wire) => {
      sent += 1;
      return of.handle("meta/identity/update", { request_id: `tools-fit-first-${sent}`, name: "scout", expected_spec_digest: digest(), ...params }) as { result?: Wire; error?: { data: Wire } };
    };
    const AUTHORITY = { kind: "unsupported", feature: "tool_family_grants_authority", field: "set.tool_overrides.families.mob" };
    const mob = { tool_overrides: { families: { mob: "enable" } } };
    // Beside a profile the team does not have: the switch.
    expect(update({ set: { profile: "nobody", ...mob } }).error?.data).toMatchObject(AUTHORITY);
    // Beside a peer the team does not have: the switch.
    expect(update({ set: mob, peers_add: ["nobody"] }).error?.data).toMatchObject(AUTHORITY);
    // Beside a record that changed since: the switch.
    expect(update({ set: mob, expected_spec_digest: "sha256:0" }).error?.data).toMatchObject(AUTHORITY);
    // Without the switch each of them is answered as it was.
    expect(update({ set: { profile: "nobody" } }).error?.data).toMatchObject({ kind: "profile_unknown", field: "set.profile" });
    expect(update({ set: { display_name: "Scout" }, peers_add: ["nobody"] }).error?.data).toMatchObject({ kind: "peer_unknown" });
    expect(update({ set: { display_name: "Scout" }, expected_spec_digest: "sha256:0" }).error?.data).toMatchObject({ kind: "stale_spec" });
    // What the request itself says wrongly of its labels is read before the choices are fitted.
    expect(update({ set: { labels: { desk: "north" }, labels_remove: ["desk"], ...mob } }).error?.data)
      .toMatchObject({ kind: "invalid_request", field: "set.labels_remove", problem: "conflicting" });
    // A name that is no family is no matter of the fit: it is answered after a record that changed since, and
    // before a profile or a peer the team does not have.
    const unknown = { tool_overrides: { families: { web_search: "enable" } } };
    const NO_FAMILY = { kind: "invalid_request", field: "set.tool_overrides.families.web_search", problem: "malformed" };
    expect(update({ set: unknown, expected_spec_digest: "sha256:0" }).error?.data).toMatchObject({ kind: "stale_spec" });
    expect(update({ set: { profile: "nobody", ...unknown } }).error?.data).toMatchObject(NO_FAMILY);
    expect(update({ set: unknown, peers_add: ["nobody"] }).error?.data).toMatchObject(NO_FAMILY);
    // Nothing was written by any of it.
    expect(result(of, "meta/identity/get", { name: "scout" })).toMatchObject({ profile: "worker" });
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
  });

  it("is told by the read why a choice is not offered, for the families nobody enables for one agent", () => {
    const of = family();
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), workgraph: true });
    const section = sectionOf(of, "scout");
    expect(unitOf(section, "workgraph").switchable).toEqual({ enable: false, disable: true, reason: "grants_authority" });
    expect(unitOf(section, "mob").switchable).toEqual({ enable: false, disable: true, reason: "grants_authority" });
    expect(unitOf(section, "comms").switchable).toEqual({ enable: false, disable: false, reason: "always_on" });
    // The console offers the enable of neither, says why in its own words, and lists no disable of either.
    for (const id of ["workgraph", "mob"]) {
      const options = toolChoiceOptions(section, unitOf(section, id));
      expect(options.map((option) => [option.value, option.offered]), id).toEqual([["inherit", true], ["enable", false]]);
      expect(options[1].why, id).toMatch(/^It cannot be enabled here: /);
    }
    // A disable a record holds (written past the model) is read, and its family can be handed back.
    storePast(of, "scout", { families: { workgraph: "disable" } });
    expect(result(of, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { workgraph: "disable" } });
    // Handing it back to the profile is offered, and taken.
    const after = sectionOf(of, "scout");
    save(of, "scout", drafted(after, [["workgraph", "inherit"]]));
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
  });

  // [A3] [A16] source: owner_read_only in the read, before the host's rules. [A16] stated: on a write, after the family's field refusals and the class.
  it("says of an agent of the host's configuration that its declaration decides", () => {
    const of = family();
    const raw = result(of, "meta/identity/tools", { name: "helper" });
    expect(raw.can_change).toBe(false);
    expect(raw.change_refusal).toEqual({ kind: "owner_read_only" });
    const section = sectionOf(of, "helper");
    expect(section.state).toEqual({
      mode: "read_only",
      cause: "caller",
      why: "This agent is declared in its host's configuration. That declaration decides its tools, and tool choices cannot be set for this agent on its own.",
      refusal: "owner_read_only",
    });
    // Sent past the model: the agent's declaration, at its name.
    expect(identityRefusalOf({ rpcError: byHand(of, "helper", { shell: "enable" }) })).toMatchObject({ kind: "owner_read_only", field: "name" });
    // A switch the family does not take is said before it, and so is a class the host's rules deny.
    expect(identityRefusalOf({ rpcError: byHand(of, "helper", { comms: "disable" }) })).toMatchObject({ kind: "unsupported", field: "set.tool_overrides.families.comms" });
    of.setToolsChange("deny");
    expect(identityRefusalOf({ rpcError: byHand(of, "helper", { shell: "enable" }) })?.kind).toBe("change_denied");
    // The read says the declaration first all the same.
    expect(result(of, "meta/identity/tools", { name: "helper" }).change_refusal).toEqual({ kind: "owner_read_only" });
  });

  // [A3] source: the read's refusal of a placed agent, after an agent its host configures and before the host's rules. [A1] source: the write's refusal, at the member, before the family's.
  it("says of an agent its host's configuration places elsewhere that tool choices are not kept for it", () => {
    const of = family();
    of.setAgentPlaced("scout");
    const raw = result(of, "meta/identity/tools", { name: "scout" });
    expect(raw.can_change).toBe(false);
    expect(raw.change_refusal).toEqual({ kind: "unsupported", feature: "tool_overrides_of_a_placed_agent" });
    const section = sectionOf(of, "scout");
    expect(section.state).toEqual({
      mode: "read_only",
      cause: "caller",
      why: "This agent is placed by its host's configuration (on another host or an outside runtime). Tool choices are not kept for such an agent. The tools are shown as they are.",
      refusal: "unsupported",
    });
    // Its units are listed as for any agent and still say what each family would take; the section offers nothing.
    expect(section.tools.units).toHaveLength(8);
    expect(unitOf(section, "shell").switchable).toEqual({ enable: true, disable: true });
    for (const entry of section.tools.units) expect(toolChoiceOptions(section, entry)).toEqual([]);
    expect(updateToolOverridesMember(section, { families: { shell: "enable" }, rest: {} })).toEqual({ changed: false });
    // Sent past the model: refused at the member, the Tools field and no row of it, before any family is judged.
    for (const families of [{ shell: "enable" }, { comms: "disable" }, { web_search: "enable" }]) {
      const error = byHand(of, "scout", families);
      const refusal = identityRefusalOf({ rpcError: error });
      expect(refusal, JSON.stringify(families)).toMatchObject({ kind: "unsupported", field: "set.tool_overrides", data: { feature: "tool_overrides_of_a_placed_agent" } });
      expect(error.message).toBe(UNSUPPORTED);
      expect(toolsRefusalTarget("update", refusal?.field)).toEqual({});
    }
    // An empty value names no family: it is not refused for the placement, and stores nothing.
    expect(identityRefusalOf({ rpcError: byHand(of, "scout", {}) })).toMatchObject({ kind: "invalid_request", field: "set", data: { problem: "empty" } });
    expect("tool_overrides" in result(of, "meta/identity/get", { name: "scout" })).toBe(false);
    // A class the host's rules deny is said after the placement; an agent its host configures before it.
    of.setToolsChange("deny");
    expect(result(of, "meta/identity/tools", { name: "scout" }).change_refusal).toEqual({ kind: "unsupported", feature: "tool_overrides_of_a_placed_agent" });
    of.setAgentPlaced("helper");
    expect(result(of, "meta/identity/tools", { name: "helper" }).change_refusal).toEqual({ kind: "owner_read_only" });
    // No new agent is placed through a create: a read for a profile alone says nothing of it.
    const fresh = family();
    fresh.setAgentPlaced("scout");
    expect(result(fresh, "meta/identity/tools", { profile: "worker" }).can_change).toBe(true);
  });

  // [A1] source, document: change_denied for the class, with the class and no field. [A3] source: the same in the read. [A12] source: the family's refusal first.
  it("says where the host's rules do not allow tool choices at all", () => {
    const of = family();
    of.setToolsChange("deny");
    expect(result(of, "meta/identity/tools", { name: "scout" }).change_refusal).toEqual({ kind: "change_denied", change: "tools" });
    expect(sectionOf(of, "scout").state).toEqual({
      mode: "read_only",
      cause: "caller",
      why: "The host's rules do not allow tool choices for this agent. They are shown as they are.",
      refusal: "change_denied",
    });
    // The refusal of the class names no field: it is the form's own notice.
    const error = byHand(of, "scout", { shell: "enable" });
    const refusal = identityRefusalOf({ rpcError: error });
    expect(refusal).toMatchObject({ kind: "change_denied", data: { change: "tools" } });
    expect(refusal?.field).toBeUndefined();
    expect(toolsRefusalTarget("update", refusal?.field)).toBeNull();
    // A family the family does not take is refused before the class is.
    expect(identityRefusalOf({ rpcError: byHand(of, "scout", { mob: "enable" }) })).toMatchObject({ kind: "unsupported", field: "set.tool_overrides.families.mob" });
  });
});

describe("mock family: a record without a tool choice", () => {
  // Working default (c), and a fact of this script only: a
  // record that holds no choice is written exactly as it was before the
  // family served tools. The member lists and the digests below are the
  // script's own at the commit before tools (e56cdc98d6), taken from it.
  it("has the members and the digest it had before the family served tools", () => {
    const of = createScriptedIdentityFamily();
    const helper = result(of, "meta/identity/get", { name: "helper" });
    expect(Object.keys(helper)).toEqual([
      "name", "display_name", "profile", "spec_digest", "spec_revision", "archived", "readiness", "instructions", "labels", "peers",
    ]);
    expect(helper.spec_digest).toBe("sha256:7dad7a3f428e8d42714e570aab202c80b34077a354f4814b41fa9980d3cb7417");
    const warden = result(of, "meta/identity/get", { name: "warden" });
    expect(Object.keys(warden)).toEqual([
      "name", "display_name", "profile", "spec_digest", "spec_revision", "archived", "readiness", "provenance", "instructions", "labels", "peers",
    ]);
    expect(warden.spec_digest).toBe("sha256:c6ef4560c5d7de9b02279191892e6663776cf7b93775f4c13a24aafe6aac8381");
    // The same after a choice was made and reset.
    requests += 1;
    const sent = (families: Wire) => result(of, "meta/identity/update", {
      request_id: `tools-bytes-${(requests += 1)}`, name: "warden", expected_spec_digest: result(of, "meta/identity/get", { name: "warden" }).spec_digest,
      set: { tool_overrides: { families } },
    });
    sent({ shell: "enable" });
    expect(Object.keys(result(of, "meta/identity/get", { name: "warden" }))).toContain("tool_overrides");
    sent({});
    const after = result(of, "meta/identity/get", { name: "warden" });
    expect(Object.keys(after)).toEqual(Object.keys(warden));
    expect(after.spec_digest).toBe(warden.spec_digest);
    // The list read carries no word of tools for either.
    expect(JSON.stringify(result(of, "meta/identity/list", {}))).not.toMatch(/tool/);
  });
});

describe("mock family: a read and a record that are not of one moment", () => {
  // [A11] source, document: the read carries the agent's row's digest, the one the record carries, and a change of anything moves it.
  it("closes the section where a change landed between the two", () => {
    const of = family();
    // The read, then another surface's change, then the record.
    const tools = parseAgentTools(result(of, "meta/identity/tools", { name: "scout" }), { name: "scout" });
    if (!tools) throw new Error("the read is an answer");
    save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    const record = result(of, "meta/identity/get", { name: "scout" });
    const stale = toolsSection(tools, parseToolOverrides(record.tool_overrides), record.spec_digest as string);
    expect(stale.state).toMatchObject({ mode: "read_only", cause: "not_one_revision" });
    expect(updateToolOverridesMember(stale, { families: { memory: "disable" }, rest: {} })).toEqual({ changed: false });
    // A change that is no tools change, between the two: every stored choice agrees, and the section is closed all the same.
    const before = parseAgentTools(result(of, "meta/identity/tools", { name: "scout" }), { name: "scout" });
    if (!before) throw new Error("the read is an answer");
    result(of, "meta/identity/update", {
      request_id: "tools-between", name: "scout", expected_spec_digest: record.spec_digest, set: { display_name: "Scout the second" },
    });
    const after = result(of, "meta/identity/get", { name: "scout" });
    expect(after.tool_overrides).toEqual(record.tool_overrides);
    expect(toolsSection(before, parseToolOverrides(after.tool_overrides), after.spec_digest as string).state).toMatchObject({ mode: "read_only", cause: "not_one_revision" });
    // Read again, the two agree.
    expect(sectionOf(of, "scout").state).toEqual({ mode: "editable" });
  });

  // [A11] document: a saved choice moves the record's digest, so a save made at the digest before it is refused (stale_spec, the family's refusal as it was before tools).
  it("refuses a save made on a record that changed since", () => {
    const of = family();
    const before = result(of, "meta/identity/get", { name: "scout" }).spec_digest;
    save(of, "scout", drafted(sectionOf(of, "scout"), [["shell", "enable"]]));
    const error = refused(of, "meta/identity/update", {
      request_id: "tools-stale", name: "scout", expected_spec_digest: before, set: { tool_overrides: { families: { memory: "disable" } } },
    });
    expect(error.data).toMatchObject({ kind: "stale_spec" });
    expect(result(of, "meta/identity/get", { name: "scout" }).tool_overrides).toEqual({ families: { shell: "enable" } });
  });
});

// [A24] SEEN IN PART. Every row of this group acts what the gateway's source in this tree says of a signed-in person
// who is no administrator, on a Console whose access rules are enforced: such a person changes the tools of the agents
// the rules give them, and no other's. SEEN (one pass on a gateway built from this tree, its access rules enforced, the same requests laid beside the mock's):
// the read's right per agent, by a name and by a label, and for a caller who may only view; an update that names tool
// choices made or refused, its plan, another field's change and a reset; an update's own right first; a change of a
// label of an agent that stores choices, and of one that stores none; a change that is not held (the read, for an agent
// and for a profile alone; an update and its plan at set.tool_overrides; a create where the rule for tool choices would
// hold it), and an administrator's held and carried out; the read of a profile alone (selectors, a rule that selects
// none, and the corner with a deny by profile); the tools right of the agent a create would make.
// BY SOURCE STILL, where a row holds it: a right GIVEN by a profile, a rule of several selectors, and rules adding up;
// the read that names another profile for the agent; a move that carries stored choices, a reset beside a move, a label
// taken off; the member refused before the family's own refusals; a create's own right, a create of several agents,
// a new agent's labels; the refusal that is not held at set.profile, set.labels and set.labels_remove, and where the
// profile's own rule or another class would hold the request; the two older answers of the last row.
describe("mock family: a caller the console's access rules give the tools of some agents (seen on a gateway in part: the group's head says what)", () => {
  const TOOLS_DENIED = (of: Family, resource: string | null) => ({
    code: of.ACCESS_DENIED_CODE,
    message: "access denied: agent.tool_grants.manage",
    data: { kind: "access_denied", action: "agent.tool_grants.manage", resource },
  });
  /**
   * A team with two profiles a person may create from at once, an agent of each, and a caller the access rules give
   * the tools of the agents `rights` select (each rule by an agent's name, its profile, one label, or all of them).
   */
  const team = (rights: Wire[]) => {
    const of = createScriptedIdentityFamily({
      now: () => 1_762_000_000_000,
      profiles: [{ profile: "worker", verdict: "allowed" }, { profile: "analyst", verdict: "allowed" }],
    });
    of.seed({ name: "scout", display_name: "Scout", profile: "worker", labels: { desk: "north" } });
    of.seed({ name: "drafter", display_name: "Drafter", profile: "analyst" });
    of.setToolsRight(rights);
    return of;
  };
  const record = (of: Family, name: string) => result(of, "meta/identity/get", { name });
  let asks = 0;
  const ask = (of: Family, method: string, name: string, set: Wire) => {
    asks += 1;
    return of.handle(method, {
      ...(method === "meta/identity/plan" ? { change: "update" } : {}),
      request_id: `tools-right-${asks}`, name, expected_spec_digest: record(of, name).spec_digest, set,
    }) as { result?: Wire; error?: { code: number; message: string; data: Wire } };
  };
  const SHELL = { tool_overrides: { families: { shell: "enable" } } };

  it("says in the read, agent by agent, whether the caller may change that agent's tools", () => {
    const of = team([{ profile: "worker" }]);
    const mine = result(of, "meta/identity/tools", { name: "scout" });
    expect(mine.can_change).toBe(true);
    expect("change_refusal" in mine).toBe(false);
    const theirs = result(of, "meta/identity/tools", { name: "drafter" });
    expect(theirs.can_change).toBe(false);
    expect(theirs.change_refusal).toEqual({ kind: "access_denied" });
    // The units say what a change may store for each family, whoever asks: the same for both.
    expect((theirs.units as Wire[]).find((unit) => unit.id === "shell")).toMatchObject({ switchable: { enable: true, disable: true } });
    // The model makes the one section editable and the other read-only, by that member alone.
    expect(sectionOf(of, "scout").state).toEqual({ mode: "editable" });
    expect(sectionOf(of, "drafter").state).toMatchObject({ mode: "read_only", cause: "caller", refusal: "access_denied" });
    // The right is said of the agent as its record stands, also where the read names another profile for it.
    expect(result(of, "meta/identity/tools", { name: "scout", profile: "analyst" }).can_change).toBe(true);
    expect(result(of, "meta/identity/tools", { name: "drafter", profile: "worker" }).can_change).toBe(false);
    // A rule selects by an agent's name, or by a label it carries, as well.
    expect(result(team([{ agent: "drafter" }]), "meta/identity/tools", { name: "drafter" }).can_change).toBe(true);
    expect(result(team([{ agent: "drafter" }]), "meta/identity/tools", { name: "scout" }).can_change).toBe(false);
    expect(result(team([{ label: ["desk", "north"] }]), "meta/identity/tools", { name: "scout" }).can_change).toBe(true);
    expect(result(team([{ label: ["desk", "north"] }]), "meta/identity/tools", { name: "drafter" }).can_change).toBe(false);
    // Every selector of one rule must hold; rules add up; no rule gives nothing.
    expect(result(team([{ profile: "worker", label: ["desk", "south"] }]), "meta/identity/tools", { name: "scout" }).can_change).toBe(false);
    expect(result(team([{ agent: "drafter" }, { profile: "worker" }]), "meta/identity/tools", { name: "scout" }).can_change).toBe(true);
    expect(result(team([]), "meta/identity/tools", { name: "scout" }).change_refusal).toEqual({ kind: "access_denied" });
    // A read of a profile alone names no agent. It says that the caller may choose a new agent's tools only where
    // the caller may create an agent AND is given the tools of every agent, by a rule that selects none. A right given
    // by a selector reads access_denied there, for the profile it selects too, though a create of an agent the
    // selector gives would pass: the right on a new agent's tools is judged at the create.
    expect(result(of, "meta/identity/tools", { profile: "analyst" })).toMatchObject({ can_change: false, change_refusal: { kind: "access_denied" } });
    expect(result(of, "meta/identity/tools", { profile: "worker" })).toMatchObject({ can_change: false, change_refusal: { kind: "access_denied" } });
    const every = team([{ every: true }]);
    expect(result(every, "meta/identity/tools", { profile: "analyst" }).can_change).toBe(true);
    expect("change_refusal" in result(every, "meta/identity/tools", { profile: "analyst" })).toBe(false);
    expect(result(every, "meta/identity/tools", { name: "drafter" }).can_change).toBe(true);
    every.setCreateRight(false);
    expect(result(every, "meta/identity/tools", { profile: "worker" })).toMatchObject({ can_change: false, change_refusal: { kind: "access_denied" } });
    // The one corner that is left: a rule that selects none beside one that DENIES by a selector. A rule with a
    // selector cannot answer a question that names no agent, so the read of a profile says yes; the read of an agent
    // the deny names says no.
    const corner = team([{ every: true }, { deny: true, profile: "analyst" }]);
    expect(result(corner, "meta/identity/tools", { profile: "analyst" }).can_change).toBe(true);
    expect(result(corner, "meta/identity/tools", { name: "drafter" }).change_refusal).toEqual({ kind: "access_denied" });
    expect(result(corner, "meta/identity/tools", { name: "scout" }).can_change).toBe(true);
  });

  it("changes the tools of an agent the rules give the caller, and is refused another's with the console's own refusal before the request is read", () => {
    const of = team([{ profile: "worker" }]);
    expect(ask(of, "meta/identity/update", "scout", SHELL).result).toMatchObject({ outcome: "done" });
    expect(record(of, "scout").tool_overrides).toEqual({ families: { shell: "enable" } });
    // Another agent's: the console's own refusal, for the agent the update names, and nothing written.
    const refusedOne = ask(of, "meta/identity/update", "drafter", SHELL);
    expect(refusedOne.error).toEqual(TOOLS_DENIED(of, "drafter"));
    expect(identityRefusalOf({ rpcError: refusedOne.error })).toBeNull();
    expect("tool_overrides" in record(of, "drafter")).toBe(false);
    // Whatever the member holds, also what the family would refuse or cannot read: the console asks whether the member
    // is there, of the agent the update names, before the family reads the request.
    for (const value of [{ families: { memory: "disable" } }, { families: {} }, { families: { comms: "disable" } }, { families: { web_search: "enable" } }, "enable", { bundles: {} }]) {
      expect(ask(of, "meta/identity/update", "drafter", { tool_overrides: value }).error, JSON.stringify(value)).toEqual(TOOLS_DENIED(of, "drafter"));
    }
    // Before a record that changed since, too.
    const stale = of.handle("meta/identity/update", { request_id: "tools-right-stale", name: "drafter", expected_spec_digest: "sha256:0", set: SHELL }) as { error?: Wire };
    expect(stale.error).toEqual(TOOLS_DENIED(of, "drafter"));
    // The plan of such a change is refused the same.
    expect(ask(of, "meta/identity/plan", "drafter", SHELL).error).toEqual(TOOLS_DENIED(of, "drafter"));
    expect(ask(of, "meta/identity/plan", "scout", { tool_overrides: { families: { memory: "disable" } } }).result).toMatchObject({ outcome: "allow", change: "tools" });
    // A change of the same agent that names no tool choice is made: the right on its tools is not asked.
    expect(ask(of, "meta/identity/update", "drafter", { display_name: "The drafter" }).result).toMatchObject({ outcome: "done" });
    // A member that is null is no member.
    expect(ask(of, "meta/identity/update", "drafter", { display_name: "Drafter again", tool_overrides: null }).result).toMatchObject({ outcome: "done" });
    // Passing here admits nothing by itself: the host's rules for tool choices are still asked.
    of.setToolsChange("deny");
    expect(ask(of, "meta/identity/update", "scout", { tool_overrides: { families: { memory: "disable" } } }).error?.data).toMatchObject({ kind: "change_denied", change: "tools" });
  });

  it("asks the right for the agent as the update leaves it too, where it names tool choices or carries stored ones, and for the agent as it is alone with a reset", () => {
    const stored = (rights: Wire[]) => {
      const of = team([{ profile: "worker" }, { profile: "analyst" }]);
      expect(ask(of, "meta/identity/update", "scout", SHELL).result).toMatchObject({ outcome: "done" });
      of.setToolsRight(rights);
      return of;
    };
    // A move that names no tool choice carries the stored ones onto a profile the caller has no right on: refused,
    // for the agent the update names, and nothing is moved.
    const carried = stored([{ profile: "worker" }]);
    expect(ask(carried, "meta/identity/update", "scout", { profile: "analyst" }).error).toEqual(TOOLS_DENIED(carried, "scout"));
    expect(ask(carried, "meta/identity/plan", "scout", { profile: "analyst" }).error).toEqual(TOOLS_DENIED(carried, "scout"));
    expect(record(carried, "scout")).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    // The same move that names tool choices of its own: refused the same.
    expect(ask(carried, "meta/identity/update", "scout", { profile: "analyst", tool_overrides: { families: { memory: "disable" } } }).error).toEqual(TOOLS_DENIED(carried, "scout"));
    // With a reset in the same request no set is left to stand anywhere: the right is asked for the agent as it is
    // alone, and the move is made.
    expect(ask(carried, "meta/identity/update", "scout", { profile: "analyst", tool_overrides: { families: {} } }).result).toMatchObject({ outcome: "done" });
    expect(record(carried, "scout").profile).toBe("analyst");
    expect("tool_overrides" in record(carried, "scout")).toBe(false);
    // A right on both: the move is made and the stored choice kept.
    const both = stored([{ profile: "worker" }, { profile: "analyst" }]);
    expect(ask(both, "meta/identity/update", "scout", { profile: "analyst" }).result).toMatchObject({ outcome: "done" });
    expect(record(both, "scout")).toMatchObject({ profile: "analyst", tool_overrides: { families: { shell: "enable" } } });
    // A right on the agent as it leaves and none as it is: a move that carries is refused, and so is its reset.
    const there = stored([{ profile: "analyst" }]);
    expect(ask(there, "meta/identity/update", "scout", { profile: "analyst" }).error).toEqual(TOOLS_DENIED(there, "scout"));
    expect(ask(there, "meta/identity/update", "scout", { profile: "analyst", tool_overrides: { families: {} } }).error).toEqual(TOOLS_DENIED(there, "scout"));
    // The request's own faults are answered before the right on the agent as it leaves: a profile the team does not have.
    expect(ask(stored([{ profile: "worker" }]), "meta/identity/update", "scout", { profile: "nowhere" }).error?.data).toMatchObject({ kind: "profile_unknown", field: "set.profile" });
    // A right given by a label: the agent as the update leaves it is the agent with the labels it then has.
    const labelled = stored([{ label: ["desk", "north"] }]);
    expect(ask(labelled, "meta/identity/update", "scout", { labels: { desk: "south" }, tool_overrides: { families: { memory: "disable" } } }).error).toEqual(TOOLS_DENIED(labelled, "scout"));
    // ANY change of the labels of an agent that stores tool choices is asked the right for the agent as it is and as
    // the change leaves it, whichever label it is and though the update names no tool choice: a caller neither takes
    // an agent out from under the rule that gives it, nor leaves a set standing where they have no right.
    expect(ask(labelled, "meta/identity/update", "scout", { labels: { desk: "south" } }).error).toEqual(TOOLS_DENIED(labelled, "scout"));
    expect(ask(labelled, "meta/identity/plan", "scout", { labels: { desk: "south" } }).error).toEqual(TOOLS_DENIED(labelled, "scout"));
    expect(ask(labelled, "meta/identity/update", "scout", { labels_remove: ["desk"] }).error).toEqual(TOOLS_DENIED(labelled, "scout"));
    expect(record(labelled, "scout").labels).toEqual({ desk: "north" });
    // A label set that leaves the right standing is made: the labels an update names are set, the others kept.
    expect(ask(labelled, "meta/identity/update", "scout", { labels: { shift: "late" } }).result).toMatchObject({ outcome: "done" });
    expect(record(labelled, "scout").labels).toEqual({ desk: "north", shift: "late" });
    // A right on the agent as the change leaves it and none as it is: refused too.
    const arriving = stored([{ label: ["desk", "south"] }]);
    expect(ask(arriving, "meta/identity/update", "scout", { labels: { desk: "south" } }).error).toEqual(TOOLS_DENIED(arriving, "scout"));
    // With a reset in the same request no set is left to stand: asked for the agent as it is alone, and made.
    const reset = stored([{ label: ["desk", "north"] }]);
    expect(ask(reset, "meta/identity/update", "scout", { labels: { desk: "south" }, tool_overrides: { families: {} } }).result).toMatchObject({ outcome: "done" });
    expect(record(reset, "scout").labels).toEqual({ desk: "south" });
    // An agent that stores NO tool choice is asked nothing for a change of its labels: it is made, and the caller
    // then has no right on the agent it changed.
    const plain = team([{ label: ["desk", "north"] }]);
    expect(ask(plain, "meta/identity/update", "scout", { labels: { desk: "south" } }).result).toMatchObject({ outcome: "done" });
    expect(result(plain, "meta/identity/tools", { name: "scout" }).change_refusal).toEqual({ kind: "access_denied" });
  });

  it("asks an update's own right first: a caller who may not change the agent at all is refused for that, with tool choices or without", () => {
    const of = team([{ profile: "worker" }, { profile: "analyst" }]);
    of.setManageRight([{ agent: "scout" }]);
    const CHANGE_DENIED = { code: of.ACCESS_DENIED_CODE, message: "access denied: agent.identity.manage", data: { kind: "access_denied", action: "agent.identity.manage", resource: "drafter" } };
    expect(ask(of, "meta/identity/update", "drafter", { display_name: "The drafter" }).error).toEqual(CHANGE_DENIED);
    expect(ask(of, "meta/identity/update", "drafter", SHELL).error).toEqual(CHANGE_DENIED);
    expect(ask(of, "meta/identity/plan", "drafter", SHELL).error).toEqual(CHANGE_DENIED);
    // The read says of such an agent that the caller may not change its tools: a change of them would be refused.
    expect(result(of, "meta/identity/tools", { name: "drafter" }).change_refusal).toEqual({ kind: "access_denied" });
    // The agent the caller may change is changed, tools and all.
    expect(ask(of, "meta/identity/update", "scout", SHELL).result).toMatchObject({ outcome: "done" });
    // With neither right, the update's own is the one named.
    const neither = team([]);
    neither.setManageRight([]);
    expect(ask(neither, "meta/identity/update", "scout", SHELL).error?.data).toEqual({ kind: "access_denied", action: "agent.identity.manage", resource: "scout" });
  });

  it("asks the right of a create for each agent it would make with tool choices, and of none it makes without", () => {
    const create = (of: Family, agents: Wire[], method = "meta/identity/create") => {
      asks += 1;
      return of.handle(method, { ...(method === "meta/identity/plan" ? { change: "create" } : {}), request_id: `tools-right-create-${asks}`, agents }) as { result?: Wire; error?: Wire };
    };
    const of = team([{ profile: "worker" }]);
    // An agent the rules would give the caller: made, with its choices.
    expect(create(of, [{ name: "courier", profile: "worker", ...SHELL }]).result).toMatchObject({ outcome: "done" });
    expect(record(of, "courier").tool_overrides).toEqual({ families: { shell: "enable" } });
    // One they would not: the console's own refusal, naming no agent, and no agent is made. Its plan the same.
    expect(create(of, [{ name: "porter", profile: "analyst", ...SHELL }]).error).toEqual(TOOLS_DENIED(of, null));
    expect(create(of, [{ name: "porter", profile: "analyst", ...SHELL }], "meta/identity/plan").error).toEqual(TOOLS_DENIED(of, null));
    expect(of.agents.has("porter")).toBe(false);
    // It is asked before the family reads the create: a name that is none is not what is answered.
    expect(create(of, [{ name: "Not A Name", profile: "analyst", ...SHELL }]).error).toEqual(TOOLS_DENIED(of, null));
    // One agent of several the caller has no right on refuses the whole create.
    expect(create(of, [{ name: "runner", profile: "worker", ...SHELL }, { name: "porter", profile: "analyst", ...SHELL }]).error).toEqual(TOOLS_DENIED(of, null));
    expect(of.agents.has("runner")).toBe(false);
    // An agent made WITHOUT tool choices is asked no right on its tools, whatever its profile.
    expect(create(of, [{ name: "porter", profile: "analyst" }]).result).toMatchObject({ outcome: "done" });
    expect(create(of, [{ name: "clerk", profile: "analyst", tool_overrides: null }]).result).toMatchObject({ outcome: "done" });
    // A right given by a label is asked of the labels the new agent is made with.
    const labelled = team([{ label: ["desk", "north"] }]);
    expect(create(labelled, [{ name: "courier", profile: "analyst", labels: { desk: "north" }, ...SHELL }]).result).toMatchObject({ outcome: "done" });
    expect(create(labelled, [{ name: "porter", profile: "analyst", labels: { desk: "south" }, ...SHELL }]).error).toEqual(TOOLS_DENIED(labelled, null));
    // The corner the read of a profile leaves: a rule that selects none beside one that denies by a selector. The
    // create of an agent the deny names is refused, of another made.
    const corner = team([{ every: true }, { deny: true, profile: "analyst" }]);
    expect(create(corner, [{ name: "porter", profile: "analyst", ...SHELL }]).error).toEqual(TOOLS_DENIED(corner, null));
    expect(create(corner, [{ name: "runner", profile: "worker", ...SHELL }]).result).toMatchObject({ outcome: "done" });
    // A caller who may create no agent is refused for that first, with tool choices or without.
    of.setCreateRight(false);
    const NO_CREATE = { code: of.ACCESS_DENIED_CODE, message: "access denied: agent.identity.create", data: { kind: "access_denied", action: "agent.identity.create", resource: null } };
    expect(create(of, [{ name: "runner", profile: "worker" }]).error).toEqual(NO_CREATE);
    expect(create(of, [{ name: "runner", profile: "analyst", ...SHELL }]).error).toEqual(NO_CREATE);
  });

  it("holds no change of tools for a caller it judges by right: where the host's rules would have a person decide, the change and its plan are refused approval_unavailable at the member that names or carries the choices, and nothing is held", () => {
    const NOT_HELD = (field: string) => ({ kind: "approval_unavailable", field, retryable: false });
    const DETAIL = "The host's rules hold this change for a person's decision, and a change of an agent's tools asked under your own right on the agent is not held: nothing was written. An administrator can ask it.";
    const of = team([{ profile: "worker" }, { profile: "analyst" }]);
    of.setToolsChange("require_approval");
    // An update that names tool choices: refused at the member, by the family's own refusal, and no decision is open.
    const named = ask(of, "meta/identity/update", "scout", SHELL);
    expect(named.error?.data).toMatchObject(NOT_HELD("set.tool_overrides"));
    expect(named.error?.message).toBe(DETAIL);
    expect(identityRefusalOf({ rpcError: named.error })).toMatchObject({ kind: "approval_unavailable", field: "set.tool_overrides", retryable: false, detail: DETAIL });
    expect("tool_overrides" in record(of, "scout")).toBe(false);
    expect("open_operations" in record(of, "scout")).toBe(false);
    // Its plan answers the same, and no plan says that a person would be asked.
    expect(ask(of, "meta/identity/plan", "scout", SHELL).error?.data).toMatchObject(NOT_HELD("set.tool_overrides"));
    // A change that names no tool choice, of the same agent, is no change of tools: made.
    expect(ask(of, "meta/identity/update", "scout", { display_name: "The scout" }).result).toMatchObject({ outcome: "done" });
    // The refusals of the judging stand before it: a class the rules deny is refused as that.
    of.setToolsChange("deny");
    expect(ask(of, "meta/identity/update", "scout", SHELL).error?.data).toMatchObject({ kind: "change_denied", change: "tools" });
    // Where the rules allow the change at once, it is made under the right just asked.
    of.setToolsChange("allow");
    expect(ask(of, "meta/identity/update", "scout", SHELL).result).toMatchObject({ outcome: "done" });
    // The agent now stores a choice. A move that names none carries it: where the rules would have a person decide
    // the set as the move leaves it, the move is refused at the move, and so is its plan.
    of.setToolsChange("require_approval");
    expect(ask(of, "meta/identity/update", "scout", { profile: "analyst" }).error?.data).toMatchObject(NOT_HELD("set.profile"));
    expect(ask(of, "meta/identity/plan", "scout", { profile: "analyst" }).error?.data).toMatchObject(NOT_HELD("set.profile"));
    expect(record(of, "scout")).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    expect("open_operations" in record(of, "scout")).toBe(false);
    // The request as a WHOLE is what would be held, whichever class asks for the person: a change of how the agent
    // runs that the rules hold, beside a change of its labels, is refused at the labels, for the agent stores a set.
    of.setToolsChange("allow");
    of.setCapabilityChange("require_approval");
    expect(ask(of, "meta/identity/update", "scout", { labels: { shift: "late" }, runtime_mode_override: "turn_driven" }).error?.data).toMatchObject(NOT_HELD("set.labels"));
    expect(ask(of, "meta/identity/update", "scout", { labels_remove: ["desk"], runtime_mode_override: "turn_driven" }).error?.data).toMatchObject(NOT_HELD("set.labels_remove"));
    // The same change of an agent that stores no choice asked no right on its tools, and is held as every such change is.
    expect(ask(of, "meta/identity/update", "drafter", { labels: { shift: "late" }, runtime_mode_override: "turn_driven" }).result).toMatchObject({ outcome: "pending_decision" });
  });

  it("says in the read that a caller it judges by right may not change tools the host's rules would have a person decide, and holds an administrator's change as before", () => {
    const of = team([{ every: true }]);
    of.setToolsChange("require_approval");
    expect(result(of, "meta/identity/tools", { name: "scout" })).toMatchObject({ can_change: false, change_refusal: { kind: "approval_unavailable" } });
    expect(result(of, "meta/identity/tools", { profile: "analyst" })).toMatchObject({ can_change: false, change_refusal: { kind: "approval_unavailable" } });
    expect(sectionOf(of, "scout").state).toMatchObject({ mode: "read_only", cause: "caller", refusal: "approval_unavailable" });
    // The caller's own standing is said first: no right on the agent is access_denied, whatever the rules would do.
    const some = team([{ profile: "worker" }]);
    some.setToolsChange("require_approval");
    expect(result(some, "meta/identity/tools", { name: "drafter" }).change_refusal).toEqual({ kind: "access_denied" });
    expect(result(some, "meta/identity/tools", { name: "scout" }).change_refusal).toEqual({ kind: "approval_unavailable" });
    // A rule that denies the class is said as that, before this.
    some.setToolsChange("deny");
    expect(result(some, "meta/identity/tools", { name: "scout" }).change_refusal).toMatchObject({ kind: "change_denied" });
    // An administrator (the script told nothing of the caller) reads that they may, and their change is held and
    // carried out on its decision, as before.
    const admin = team([]);
    admin.setToolsCaller({ can_change: true });
    admin.setToolsChange("require_approval");
    expect(result(admin, "meta/identity/tools", { name: "scout" }).can_change).toBe(true);
    const held = ask(admin, "meta/identity/update", "scout", SHELL).result as Wire;
    expect(held.outcome).toBe("pending_decision");
    expect(admin.decide(String(held.decision_id))).toBe(true);
    expect(record(admin, "scout").tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("holds no create that names tool choices for a caller it judges by right, whichever class would have a person decide, and holds one that names none", () => {
    const create = (of: Family, agents: Wire[], method = "meta/identity/create") => {
      asks += 1;
      return of.handle(method, { ...(method === "meta/identity/plan" ? { change: "create" } : {}), request_id: `tools-right-not-held-${asks}`, agents }) as { result?: Wire; error?: { data: Wire } };
    };
    const of = createScriptedIdentityFamily({
      now: () => 1_762_000_000_000,
      profiles: [{ profile: "worker", verdict: "allowed" }, { profile: "reviewer", verdict: "needs_decision" }],
    });
    of.setToolsRight([{ every: true }]);
    // A profile whose new agents a person decides: the create that names tool choices is refused at them, its plan
    // the same, and no agent or decision is made.
    expect(create(of, [{ name: "porter", profile: "reviewer", ...SHELL }]).error?.data).toMatchObject({ kind: "approval_unavailable", field: "agents[0].tool_overrides", retryable: false });
    expect(create(of, [{ name: "porter", profile: "reviewer", ...SHELL }], "meta/identity/plan").error?.data).toMatchObject({ kind: "approval_unavailable", field: "agents[0].tool_overrides" });
    expect(of.agents.has("porter")).toBe(false);
    // The first agent of the request that names tool choices is the one named.
    expect(create(of, [{ name: "clerk", profile: "worker" }, { name: "porter", profile: "reviewer", ...SHELL }]).error?.data).toMatchObject({ field: "agents[1].tool_overrides" });
    // The same create without tool choices is held for the person, as every such create is.
    expect(create(of, [{ name: "porter", profile: "reviewer" }]).result).toMatchObject({ outcome: "pending_decision" });
    // And one the rules allow at once is made with its choices.
    expect(create(of, [{ name: "courier", profile: "worker", ...SHELL }]).result).toMatchObject({ outcome: "done" });
  });

  it("keeps its two other answers: a caller the console judges nothing of, and one it refuses every change of tools", () => {
    // Told nothing: the family alone judges, for every agent.
    const whole = team([]);
    whole.setToolsCaller({ can_change: true });
    expect(result(whole, "meta/identity/tools", { name: "drafter" }).can_change).toBe(true);
    expect(ask(whole, "meta/identity/update", "drafter", SHELL).result).toMatchObject({ outcome: "done" });
    // Refused every change: whatever rights were named before.
    const none = team([{ profile: "worker" }]);
    none.setToolsCaller({ can_change: false });
    expect(result(none, "meta/identity/tools", { name: "scout" }).change_refusal).toEqual({ kind: "access_denied" });
    expect(ask(none, "meta/identity/update", "scout", SHELL).error).toEqual(TOOLS_DENIED(none, "scout"));
    // A rule that names nothing it selects by, and a selector the script does not know, are refused when they are set.
    expect(() => team([{ role: "worker" }])).toThrow(/agent, profile or label/);
    expect(() => team([{}])).toThrow(/agent, profile or label/);
    // A rule that selects none says so in so many words, names no selector beside it, and is no deny.
    expect(() => team([{ every: true, profile: "worker" }])).toThrow(/agent, profile or label/);
    expect(() => team([{ every: true, deny: true }])).toThrow(/agent, profile or label/);
    expect(() => team([{ deny: true }])).toThrow(/agent, profile or label/);
  });
});
