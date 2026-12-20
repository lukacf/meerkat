/**
 * The tools of an agent one by one in the Tools section of the Edit agent
 * form and of the New agent form: each family's tools as the read lists
 * them, with what a person can do with a tool (add it, hand back one that
 * was added), what the page says of the host, and the whole value a save
 * sends.
 *
 * EVERY ROW HERE IS A MOCK ROW. The forms run over the scripted identity
 * family (fixtures/scripted-identity-family.cjs), which stands in for a
 * gateway and answers nothing of single tools. What these rows need of
 * them is laid over its answers here, in the shapes of the contract the
 * gateway's read and write are built to: `entries` on every unit of the
 * read, the page members `access_configured` and `removal`, the record's
 * `tool_overrides.tools`, and a save that names `tools`, which the script
 * is not asked (it takes no such member) and this file answers. Two rows
 * also lay members over a family itself: what the built-in family's unit
 * says where it is on by added tools alone, and the switch of a family as a
 * person the gateway judges by a rule is answered. No row shows a read or
 * a save through a gateway.
 */
import { submitAgentEdit } from "../../fixtures/submit-agent-edit";
import React from "react";
import { cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import { CONSOLE_COMMAND_NAMES, consoleCommandMethod } from "../lib/headless";
import { IDENTITY_REFUSED_CODE } from "../lib/identity-changes";
import { useIdentityChanges, type IdentityCommand } from "../lib/use-identity-changes";
import { EditAgentForm, NewAgentForm } from "./IdentityChangePanels";

type Family = ReturnType<typeof createScriptedIdentityFamily>;
type Wire = Record<string, unknown>;

const ALL = { available: true, canCreate: true, canChange: true, canRemove: true };

function family(): Family {
  const made = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
  made.seed({ name: "scout", display_name: "Scout", profile: "worker" });
  return made;
}

function answerOf(of: Family, method: string, params: Wire) {
  const answer = of.handle(method, params);
  if (!answer) throw new Error(`${method} is no method of the scripted family`);
  return answer;
}

/** One tool of the built-in family, as the contract writes it. A hand-back reads allowed, as the gateway answers
 * it for every entry of a caller it does not refuse, also one the record holds nothing for. Its title is its name
 * and it has no description, as the gateway writes a tool for now; a row that needs a title or a description of
 * the tool's own gives one. */
function entry(name: string, members: Wire = {}): Wire {
  return { name, title: name, profile: "off", add: { allowed: true }, hand_back: { allowed: true }, ...members };
}

/** What is laid over the script: the tools of the built-in family one by one, what the agent's record adds, and
 * what the page says of the host. */
interface Laid {
  /** The tools of the built-in family. `stored`, and a hand-back that is allowed where a tool is added, are
   * filled in from `added` unless the tool says otherwise. */
  entries: Wire[];
  /** The tools the agent's record adds. */
  added: string[];
  page: Wire;
  /** The answer to the next save or create, where it is a refusal. */
  refuseNext: Refused | null;
  /** The answer to every plan, where it is a refusal. */
  planRefusal: Refused | null;
  /** The saves and the creates that named tools, as they were sent. */
  sent: Wire[];
  /** Counts the saves this file answered: the record's digest moves with each. */
  revision: number;
  /** The tools the next save that names them leaves out of what it stores: additions that restate what the
   * profile gives. The answer to that save names none of them. */
  restated: string[];
  /** Whether the read made after such a save says of a tool it left out that the profile gives it. */
  restatedSaidByRead: boolean;
  /** The tools a save left out, which the read then says the profile gives. */
  givenNow: string[];
  /** The digest the read of the tools names once a save was answered, where it is another than the record's:
   * another writer changed the agent between the two reads. */
  toolsDigestAfterSave: string | null;
  /** Members laid over the answer to a save that names tools: what a gateway does not answer, to show that the
   * form reads none of it. */
  saveAnswerMembers: Wire;
  /** Members laid over the built-in family itself: what the profile says of it, what the agent's next build
   * includes, what the agent has now and the tools it has. */
  builtins: Wire;
  /** The caller is a person the gateway judges by a rule: every family whose enable the script offers answers
   * that the enable is not taken, with `access_denied`; a family with a reason of its own keeps it. */
  underRule: boolean;
}

/** A refusal as this file answers it: the family's (`kind`, with its field and feature), or the gateway's own
 * refusal of the caller (`action`, with the gateway's code). */
interface Refused { kind: string; field?: string; feature?: string; action?: string; code?: number }

let laid: Laid;

function lay(over: Partial<Laid> = {}): Laid {
  laid = {
    entries: [
      entry("web_search"),
      entry("read_file"),
      entry("list_dir", { profile: "on", add: { allowed: false, reason: "tool_given_by_profile" } }),
    ],
    added: [],
    page: { access_configured: true, removal: "not_supported" },
    refuseNext: null,
    planRefusal: null,
    sent: [],
    revision: 0,
    restated: [],
    restatedSaidByRead: true,
    givenNow: [],
    toolsDigestAfterSave: null,
    saveAnswerMembers: {},
    builtins: {},
    underRule: false,
    ...over,
  };
  return laid;
}

/** A unit as the gateway answers it to a person it judges by a rule: an enable the script offers is not taken. */
function underRule(unit: Wire): Wire {
  if (!laid.underRule || (unit.switchable as Wire | undefined)?.enable !== true) return unit;
  return { ...unit, switchable: { enable: false, disable: false, reason: "access_denied" } };
}

/** The digest of the record as this file answers it: the script's, moved by each save answered here. */
const digestOf = (base: unknown) => (laid.revision ? `sha256:${String(laid.revision).padStart(64, "0")}` : base);

/** The read of the tools with the contract's members laid over the script's answer. */
function toolsAnswer(answer: Wire): Wire {
  const units = (answer.units as Wire[]).map((unit) => {
    if (unit.id !== "builtins") {
      // The seven families that have no table of their own tools yet.
      return { ...underRule(unit), entries: [entry(`${String(unit.id)}_tool`, { add: { allowed: false, reason: "tool_family_has_no_table" } })] };
    }
    const entries = laid.entries.map((tool) => {
      const added = laid.added.includes(tool.name as string);
      // A tool a save left out because the profile gives it: the read made after that save says so.
      const given = !added && laid.givenNow.includes(tool.name as string);
      return {
        ...tool,
        // A tool the record holds: no add, and no reason for it.
        ...(added ? { stored: "add", add: { allowed: false }, hand_back: tool.hand_back && (tool.hand_back as Wire).reason ? tool.hand_back : { allowed: true } } : {}),
        ...(given ? { profile: "on", add: { allowed: false, reason: "tool_given_by_profile" }, hand_back: { allowed: true } } : {}),
      };
    });
    return { ...underRule(unit), ...laid.builtins, entries };
  });
  const digest = laid.revision && laid.toolsDigestAfterSave ? laid.toolsDigestAfterSave : digestOf(answer.spec_digest);
  return { ...answer, ...laid.page, ...(answer.spec_digest ? { spec_digest: digest } : {}), units };
}

/** The agent's record with the tools it adds laid over the script's answer. */
function recordAnswer(answer: Wire): Wire {
  const held = (answer.tool_overrides ?? {}) as Wire;
  const overrides = laid.added.length ? { ...held, families: held.families ?? {}, tools: [...laid.added].sort() } : answer.tool_overrides;
  return { ...answer, spec_digest: digestOf(answer.spec_digest), ...(overrides ? { tool_overrides: overrides } : {}) };
}

function refusedError(refusal: Refused) {
  const data = { kind: refusal.kind, ...(refusal.field ? { field: refusal.field } : {}), ...(refusal.feature ? { feature: refusal.feature } : {}), ...(refusal.action ? { action: refusal.action } : {}) };
  const message = refusal.action ? `access denied: ${refusal.action}` : `refused: ${refusal.kind}`;
  return Object.assign(new Error(message), { rpcError: { code: refusal.code ?? IDENTITY_REFUSED_CODE, message, data } });
}

/** One command of a form: the script's answer with the contract's members laid over it, and a save or a create
 * that names tools answered here. */
function runOver(of: Family) {
  return async (command: IdentityCommand, params: Wire) => {
    const overrides = command === "updateAgent" ? (params.set as Wire | undefined)?.tool_overrides as Wire | undefined
      : command === "createAgent" ? ((params.agents as Wire[])[0]?.tool_overrides as Wire | undefined) : undefined;
    // A plan: refused where a row lays a refusal; allowed here where it names tools, which the script does not take.
    if (command === "planAgentChange") {
      if (laid.planRefusal) throw refusedError(laid.planRefusal);
      const planned = (params.set as Wire | undefined)?.tool_overrides as Wire | undefined;
      if (planned && (planned.tools !== undefined || laid.added.length)) return { outcome: "allow" };
    }
    // A save or a create a row has refused, whatever it carries.
    if ((command === "updateAgent" || command === "createAgent") && laid.refuseNext) {
      const refusal = laid.refuseNext;
      laid.refuseNext = null;
      laid.sent.push(JSON.parse(JSON.stringify(params)) as Wire);
      throw refusedError(refusal);
    }
    // A member that names tools, or that hands back the last of them: the script takes neither.
    if (overrides && (overrides.tools !== undefined || laid.added.length)) {
      laid.sent.push(JSON.parse(JSON.stringify(params)) as Wire);
      // What is stored: the tools sent, without the additions that restate the profile. The answer names none.
      const sentTools = [...((overrides.tools as string[] | undefined) ?? [])];
      const leftOut = sentTools.filter((tool) => laid.restated.includes(tool));
      laid.added = sentTools.filter((tool) => !leftOut.includes(tool));
      laid.givenNow = laid.restatedSaidByRead ? leftOut : [];
      laid.restated = [];
      laid.revision += 1;
      const name = command === "updateAgent" ? params.name : (params.agents as Wire[])[0].name;
      if (command === "createAgent") of.seed({ name, profile: (params.agents as Wire[])[0].profile });
      return { outcome: "done", operation_id: `op-${laid.revision}`, agents: [{ name, state: "active", spec_digest: digestOf(null) }], ...laid.saveAnswerMembers };
    }
    const answer = answerOf(of, consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), params);
    if (answer.lost) throw new Error("timed out");
    if (answer.error) throw Object.assign(new Error(answer.error.message), { rpcError: answer.error });
    if (command === "getAgentTools") return toolsAnswer(answer.result as Wire);
    if (command === "getAgentRecord") return recordAnswer(answer.result as Wire);
    return answer.result;
  };
}

function Edit({ of }: { of: Family }) {
  const api = useIdentityChanges({ flags: ALL, readable: true, toolsReadable: true, run: runOver(of), onChanged: () => {} });
  return api ? <EditAgentForm api={api} name="scout" displayName="scout" onClose={() => {}} /> : null;
}

function New({ of }: { of: Family }) {
  const api = useIdentityChanges({ flags: ALL, readable: true, toolsReadable: true, run: runOver(of), onChanged: () => {} });
  return api ? <NewAgentForm api={api} onClose={() => {}} /> : null;
}

afterEach(() => cleanup());

async function settled(view: ReturnType<typeof render>) {
  await waitFor(() => {
    expect(view.queryByTestId("identity-tools-loading")).toBeNull();
    expect(view.queryByTestId("identity-tools-rows")).not.toBeNull();
  });
  return view.getByTestId("identity-tools");
}

/** The Edit form of scout with its Tools section open. */
async function editing(of: Family) {
  const view = render(<Edit of={of} />);
  await view.findByTestId("identity-field:display_name");
  fireEvent.click(view.getByTestId("identity-tools-open"));
  return { view, section: await settled(view) };
}

const toolRow = (section: HTMLElement, name: string) => within(section).getByTestId(`identity-tool-entry:${name}`);
const control = (section: HTMLElement, name: string) => within(section).queryByTestId(`identity-tool-entry-control:${name}`);
const press = (section: HTMLElement, name: string) => fireEvent.click(within(section).getByTestId(`identity-tool-entry-control:${name}`));
const save = (view: ReturnType<typeof render>) => submitAgentEdit(view.getByTestId("identity-edit:scout"));
const savedLines = async (view: ReturnType<typeof render>) => (await view.findAllByTestId("identity-notice-saved")).map((line) => line.textContent);

const SAVED = "Saved. Tool changes alone leave current work running. An idle agent can pick up saved choices on its next run. Check its live tools to confirm.";
const NOBODY = "No administrator is listed in this host's access settings, so tools cannot be added or handed back here.";

/** How often `text` says `sentence`. */
const timesSaid = (text: string | null | undefined, sentence: string) => (text ?? "").split(sentence).length - 1;

/** What an element says without what `selector` holds inside it. */
function textWithout(element: HTMLElement, selector: string): string {
  const copy = element.cloneNode(true) as HTMLElement;
  for (const inner of [...copy.querySelectorAll(selector)]) inner.remove();
  return copy.textContent ?? "";
}

/** The head of the Tools section: what it says above and beside the rows of the families and their tools. */
const headText = (section: HTMLElement) => textWithout(section, "[data-testid='identity-tools-rows']");

/** The lines under the head of a family's row: what the agent has now and what its next build includes. */
const familyLines = (row: HTMLElement) => [...row.querySelectorAll(".identity-tools__line")].filter((line) => line.parentElement === row).map((line) => line.textContent);

/** One choice of a family's row: its radio, and what its label says (the choice, then its hint or why not). */
const choiceOf = (section: HTMLElement, family: string, choice: "inherit" | "enable") => {
  const input = within(section).getByTestId(`identity-tool-choice:${family}:${choice}`) as HTMLInputElement;
  return { input, says: input.closest("label")?.textContent ?? "" };
};

describe("mock: the tools of a family one by one, in the Edit agent form", () => {
  it("mock: lists each tool with its title first, what the profile gives, what is added, and whether it may be added and handed back", async () => {
    lay({ added: ["read_file"] });
    const { section } = await editing(family());
    const list = within(section).getByTestId("identity-tool-entries:builtins");
    expect(list.querySelector("summary")?.textContent).toBe("3 tools one by one, 1 added");
    const search = toolRow(section, "web_search");
    expect(search.getAttribute("data-mark")).toBe("not_added");
    expect(search.querySelector(".identity-tools__entry-title")?.textContent).toBe("web_search");
    expect(within(search).getByTestId("identity-tool-entry-state").textContent).toBe("Not added");
    expect(within(search).getByText("The profile does not give it.")).toBeTruthy();
    expect(within(search).getByText("Not added for this agent.")).toBeTruthy();
    expect(within(search).getByTestId("identity-tool-entry-add:web_search").textContent).toBe("Add: allowed.");
    expect(within(search).getByTestId("identity-tool-entry-hand_back:web_search").textContent).toBe("Hand back: nothing is added to hand back.");
    const added = toolRow(section, "read_file");
    expect(added.getAttribute("data-mark")).toBe("added");
    expect(within(added).getByText("Added for this agent.")).toBeTruthy();
    expect(within(added).getByTestId("identity-tool-entry-hand_back:read_file").textContent).toBe("Hand back: allowed.");
    // A tool the profile gives: the reason in one sentence, with the token as a detail only.
    const given = toolRow(section, "list_dir");
    expect(given.getAttribute("data-mark")).toBe("from_profile");
    const why = within(given).getByTestId("identity-tool-entry-add:list_dir");
    expect(why.textContent).toBe("Add: not allowed. The agent's profile already gives this tool.");
    expect(why.getAttribute("data-reason")).toBe("tool_given_by_profile");
    expect(why.textContent).not.toContain("tool_given_by_profile");
  });

  it("mock: says a tool's text once where its title is its name, and its name as a detail under a title of the tool's own", async () => {
    lay({ entries: [entry("web_search"), entry("read_file", { title: "Read a file", description: "Reads one file." })] });
    const { section } = await editing(family());
    // As the gateway writes a tool for now: the title is the name. It leads the row, and is not said again under it.
    const same = toolRow(section, "web_search");
    expect(same.querySelector(".identity-tools__entry-title")?.textContent).toBe("web_search");
    expect(same.querySelector(".identity-tools__entry-name")).toBeNull();
    expect((same.textContent ?? "").split("web_search").length - 1).toBe(1);
    // And no description: no line for one.
    expect(same.querySelector(".identity-tools__hint")).toBeNull();
    // A title of the tool's own leads, with the name after it as a technical detail, and its description.
    const own = toolRow(section, "read_file");
    expect(own.querySelector(".identity-tools__entry-title")?.textContent).toBe("Read a file");
    expect(own.querySelector(".identity-tools__entry-name")?.getAttribute("title")).toBe("read_file");
    expect(own.querySelector(".identity-tools__hint")?.textContent).toBe("Reads one file.");
    expect(own.textContent?.indexOf("Read a file")).toBeLessThan(own.textContent?.indexOf("read_file") ?? -1);
  });

  it("mock: says no reason and offers no Add for a tool the record already holds, and for one the answer does not allow without a reason", async () => {
    // read_file is held by the record; list_dir is not allowed, and the answer names no reason (its family is
    // enabled for the agent).
    lay({ added: ["read_file"], entries: [entry("web_search"), entry("read_file"), entry("list_dir", { add: { allowed: false } })] });
    const { section } = await editing(family());
    for (const name of ["read_file", "list_dir"]) {
      const row = toolRow(section, name);
      const add = within(row).getByTestId(`identity-tool-entry-add:${name}`);
      // The verdict alone: no reason sentence, not the one for a reason the console has no words for, no token.
      expect(add.textContent, name).toBe("Add: not allowed.");
      expect(add.getAttribute("data-allowed"), name).toBe("false");
      expect(add.getAttribute("data-reason"), name).toBeNull();
      expect(add.getAttribute("title"), name).toBeNull();
      expect(row.textContent, name).not.toContain("The host gives a reason this console has no words for.");
      // No line of the row says nothing.
      expect([...row.querySelectorAll(".identity-tools__line")].filter((line) => (line.textContent ?? "").trim() === ""), name).toEqual([]);
      // No Add.
      expect(control(section, name)?.getAttribute("data-action") ?? null, name).not.toBe("add");
    }
    expect(control(section, "read_file")?.textContent).toBe("Hand back");
    expect(control(section, "list_dir")).toBeNull();
    // The one tool the answer allows is the one Add of the section.
    expect([...section.querySelectorAll("[data-testid^='identity-tool-entry-control:'][data-action='add']")].map((element) => element.getAttribute("data-testid")))
      .toEqual(["identity-tool-entry-control:web_search"]);
  });

  it("mock: says an entry's access_denied in the sentence of what the page says of the change: the host's rules, or an agent its host configures", async () => {
    const refused = (name: string) => entry(name, { add: { allowed: false, reason: "access_denied" }, hand_back: { allowed: false, reason: "access_denied" } });
    const line = (section: HTMLElement, name: string, action: "add" | "hand_back") => within(section).getByTestId(`identity-tool-entry-${action}:${name}`);
    for (const [kind, sentence] of [
      ["change_denied", "The host's rules do not allow tool choices for this agent."],
      ["owner_read_only", "This agent is declared in its host's configuration, and that declaration decides its tools."],
    ]) {
      lay({
        added: ["read_file"],
        entries: [refused("web_search"), refused("read_file")],
        page: { access_configured: true, removal: "not_supported", can_change: false, change_refusal: { kind } },
      });
      const { section } = await editing(family());
      expect(line(section, "web_search", "add").textContent, kind).toBe(`Add: not allowed. ${sentence}`);
      expect(line(section, "read_file", "hand_back").textContent, kind).toBe(`Hand back: not allowed. ${sentence}`);
      // The token is the row's detail; the sentence speaks of no access and no administrator.
      expect(line(section, "web_search", "add").getAttribute("data-reason"), kind).toBe("access_denied");
      expect(line(section, "web_search", "add").textContent, kind).not.toMatch(/access|admin/i);
      cleanup();
    }
  });

  it("mock: says on every row the reason of a refused surface: access denied, or that nobody can add where the host lists no admin", async () => {
    const DENIED = "The host's access settings do not allow you to do this.";
    const refused = (name: string, reason: string) => entry(name, { add: { allowed: false, reason }, hand_back: { allowed: false, reason } });
    lay({
      added: ["read_file"],
      entries: [refused("web_search", "access_denied"), refused("read_file", "access_denied")],
      page: { access_configured: true, removal: "not_supported", can_change: false, change_refusal: { kind: "access_denied" } },
    });
    const first = await editing(family());
    const lines = (section: HTMLElement, name: string, action: "add" | "hand_back") => within(section).getByTestId(`identity-tool-entry-${action}:${name}`);
    expect(lines(first.section, "web_search", "add").textContent).toBe(`Add: not allowed. ${DENIED}`);
    expect(lines(first.section, "web_search", "add").getAttribute("data-reason")).toBe("access_denied");
    expect(lines(first.section, "web_search", "hand_back").textContent).toBe(`Hand back: not allowed. ${DENIED}`);
    expect(lines(first.section, "read_file", "hand_back").textContent).toBe(`Hand back: not allowed. ${DENIED}`);
    expect(lines(first.section, "read_file", "hand_back").getAttribute("data-reason")).toBe("access_denied");
    expect(first.section.querySelectorAll("[data-testid^='identity-tool-entry-control:']")).toHaveLength(0);
    expect(first.section.textContent).not.toContain("access_denied");
    cleanup();
    // No admin is listed: each entry says so, and so does the page.
    lay({
      page: { access_configured: false, removal: "not_supported" },
      added: ["read_file"],
      entries: [refused("web_search", "no_access_configuration"), refused("read_file", "no_access_configuration")],
    });
    const second = await editing(family());
    expect(lines(second.section, "web_search", "add").textContent).toBe(`Add: not allowed. ${NOBODY}`);
    expect(lines(second.section, "web_search", "add").getAttribute("data-reason")).toBe("no_access_configuration");
    expect(lines(second.section, "read_file", "hand_back").textContent).toBe(`Hand back: not allowed. ${NOBODY}`);
    expect(lines(second.section, "read_file", "hand_back").getAttribute("data-reason")).toBe("no_access_configuration");
    expect(second.section.querySelectorAll("[data-testid^='identity-tool-entry-control:']")).toHaveLength(0);
    expect(second.section.textContent).not.toContain("no_access_configuration");
  });

  it("mock: offers Add for a tool that may be added, Hand back for one that was added, and no control that removes anything", async () => {
    lay({ added: ["read_file"] });
    const { section } = await editing(family());
    expect(control(section, "web_search")?.textContent).toBe("Add for this agent");
    expect(control(section, "web_search")?.getAttribute("data-action")).toBe("add");
    expect(control(section, "read_file")?.textContent).toBe("Hand back");
    expect(control(section, "read_file")?.getAttribute("data-action")).toBe("hand_back");
    // A tool the profile gives has no control at all.
    expect(control(section, "list_dir")).toBeNull();
    // Nothing in the section removes or disables: no such radio, no such button, no such word on a control.
    expect(section.querySelector("[data-testid$=':disable']")).toBeNull();
    const labels = [...section.querySelectorAll("button, label")].map((element) => element.textContent ?? "");
    expect(labels.filter((label) => /remove|disable|take away|revoke/i.test(label))).toEqual([]);
    const actions = [...section.querySelectorAll("[data-testid^='identity-tool-entry-control:']")].map((element) => element.getAttribute("data-action"));
    expect(new Set(actions)).toEqual(new Set(["add", "hand_back"]));
  });

  it("mock: says of the families that have no table that their tools cannot be added one by one, and offers nothing for them", async () => {
    lay();
    const { section } = await editing(family());
    for (const id of ["shell", "memory", "schedule", "comms"]) {
      const why = within(section).getByTestId(`identity-tool-entry-add:${id}_tool`);
      expect(why.textContent, id).toBe("Add: not allowed. The tools of this family cannot be added one by one in this version.");
      expect(why.getAttribute("data-reason"), id).toBe("tool_family_has_no_table");
      expect(control(section, `${id}_tool`), id).toBeNull();
      // Nothing to do in them: their list is closed until a person opens it.
      expect((within(section).getByTestId(`identity-tool-entries:${id}`) as HTMLDetailsElement).open, id).toBe(false);
    }
    expect((within(section).getByTestId("identity-tool-entries:builtins") as HTMLDetailsElement).open).toBe(true);
  });

  it("mock: adds a tool, says that it is not saved yet, and sends the whole choice in the save", async () => {
    lay({ added: ["read_file"] });
    const of = family();
    const { view, section } = await editing(of);
    press(section, "web_search");
    const row = toolRow(section, "web_search");
    expect(row.getAttribute("data-mark")).toBe("adding");
    expect(within(row).getByTestId("identity-tool-entry-state").textContent).toBe("To be added");
    expect(within(row).getByTestId("identity-tool-entry-unsaved:web_search").textContent).toBe("Not saved yet. Save to add this tool, then check its availability after the agent runs.");
    expect(control(section, "web_search")?.textContent).toBe("Do not add");
    expect(within(section).getByTestId("identity-tool-entries:builtins").querySelector("summary")?.textContent).toBe("3 tools one by one, 2 added");
    expect(laid.sent).toEqual([]);
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    // The whole choice: the tool the record already adds, and the new one, in the order of their names.
    expect((laid.sent[0].set as Wire).tool_overrides).toEqual({ families: {}, tools: ["read_file", "web_search"] });
    expect(await savedLines(view)).toEqual([SAVED]);
  });

  /** How often the tools of an agent were read from the script. */
  const toolsReads = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/tools").length;

  it("mock: says of an addition the save left out what the read made after the save says of it, and nothing the save's answer says", async () => {
    // The record adds read_file, and the profile has come to give it: the save carries it in the whole value, and
    // the gateway leaves it out of what it stores. Its answer names no such thing; here it even says otherwise.
    lay({ added: ["read_file"], restated: ["read_file"], saveAnswerMembers: { tools_stored: ["read_file", "web_search"], tool_overrides: { tools: ["read_file", "web_search"] } } });
    const of = family();
    const { view, section } = await editing(of);
    press(section, "web_search");
    const readsBefore = toolsReads(of);
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    expect((laid.sent[0].set as Wire).tool_overrides).toEqual({ families: {}, tools: ["read_file", "web_search"] });
    // Said of the record read after the save, and of the tools read after it: one more read of the tools.
    expect(await savedLines(view)).toEqual([
      "Saved. The record holds the added tool web_search. Tool changes alone leave current work running. An idle agent can pick up saved choices on its next run.",
      "read_file: no longer stored as an added tool. The agent's profile already gives this tool.",
    ]);
    expect(toolsReads(of)).toBe(readsBefore + 1);
    expect(view.getByTestId("identity-notice").textContent).not.toContain("takes these choices");
  });

  it("mock: affirms nothing of an addition the save left out where the read made after the save does not say that the profile gives it", async () => {
    lay({ added: ["read_file"], restated: ["read_file"], restatedSaidByRead: false, saveAnswerMembers: { tools_stored: ["read_file", "web_search"] } });
    const of = family();
    const { view, section } = await editing(of);
    press(section, "web_search");
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    expect(await savedLines(view)).toEqual(["Saved. Read the agent again to see which tool choices the record holds."]);
  });

  it("mock: affirms nothing of an addition the save left out where the tools were read at another revision than the save made", async () => {
    // The read of the tools says that the profile gives the tool, of an agent that was changed again since.
    lay({ added: ["read_file"], restated: ["read_file"], toolsDigestAfterSave: `sha256:${"9".repeat(64)}` });
    const of = family();
    const { view, section } = await editing(of);
    press(section, "web_search");
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    expect(await savedLines(view)).toEqual(["Saved. Read the agent again to see which tool choices the record holds."]);
  });

  it("mock: reads the tools no second time after a save whose every tool the record holds", async () => {
    lay({ added: ["read_file"] });
    const of = family();
    const { view, section } = await editing(of);
    press(section, "web_search");
    const readsBefore = toolsReads(of);
    save(view);
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(toolsReads(of)).toBe(readsBefore);
  });

  it("mock: hands a tool back by sending the set without its name, and the last one by a value that names no tool", async () => {
    lay({ added: ["read_file", "web_search"] });
    const { view, section } = await editing(family());
    press(section, "read_file");
    const row = toolRow(section, "read_file");
    expect(row.getAttribute("data-mark")).toBe("handing_back");
    expect(within(row).getByTestId("identity-tool-entry-unsaved:read_file").textContent).toBe("Not saved yet. Save to hand this tool back. Tool changes alone leave current work running.");
    expect(control(section, "read_file")?.textContent).toBe("Keep it");
    press(section, "web_search");
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    expect((laid.sent[0].set as Wire).tool_overrides).toEqual({ families: {} });
    expect(await savedLines(view)).toEqual([SAVED]);
  });

  it("mock: takes back a change of its own before it is saved, and then sends nothing of tools", async () => {
    lay({ added: ["read_file"] });
    const of = family();
    const { view, section } = await editing(of);
    press(section, "web_search");
    press(section, "web_search");
    expect(toolRow(section, "web_search").getAttribute("data-mark")).toBe("not_added");
    press(section, "read_file");
    press(section, "read_file");
    expect(toolRow(section, "read_file").getAttribute("data-mark")).toBe("added");
    save(view);
    await waitFor(() => expect(view.getByTestId("identity-notice").textContent).toBe("Nothing is changed yet."));
    expect(laid.sent).toEqual([]);
    expect(of.calls.filter((call: { method: string }) => call.method === "meta/identity/update")).toEqual([]);
  });

  it("mock: offers no hand-back the gateway does not allow, says why, and offers no reset around it", async () => {
    lay({
      added: ["read_file"],
      entries: [entry("read_file", { hand_back: { allowed: false, reason: "access_denied" } }), entry("web_search")],
    });
    const { section } = await editing(family());
    expect(control(section, "read_file")).toBeNull();
    const why = within(section).getByTestId("identity-tool-entry-hand_back:read_file");
    // The page names no cause of its own for this one refusal: the row says none.
    expect(why.textContent).toBe("Hand back: not allowed. This agent's tools cannot be changed here.");
    expect(why.getAttribute("data-reason")).toBe("access_denied");
    expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
    // Adding another is still offered.
    expect(control(section, "web_search")?.textContent).toBe("Add for this agent");
  });

  it("finds a tool past the first page without changing the draft and follows a refusal back to it", async () => {
    lay({ entries: Array.from({ length: 520 }, (_, i) => entry(`tool_${i + 1}`, { title: `Delivery ${i + 1}` })) });
    const { view, section } = await editing(family());
    const rows = within(section);
    const familyTools = rows.getByTestId("identity-tool-entries:builtins") as HTMLDetailsElement;
    const visible = () => familyTools.querySelectorAll(".identity-tools__entry").length;
    expect(visible()).toBe(12);
    expect(control(section, "tool_520")).toBeNull();
    const find = (text: string) => {
      fireEvent.click(rows.getByRole("button", { name: "Find a tool" }));
      const input = view.getByRole("combobox", { name: "Search tools" });
      fireEvent.change(input, { target: { value: text } });
      fireEvent.keyDown(input, { key: "Enter" });
    };
    find("tool_520");
    expect(document.activeElement === toolRow(section, "tool_520")).toBe(true);
    expect(visible()).toBe(4);
    expect(laid.sent.length).toBe(0);
    press(section, "tool_520");
    const range = rows.getByRole("combobox", { name: "Select range of Built-in tools" });
    fireEvent.change(range, { target: { value: "0" } });
    expect(visible()).toBe(12);
    expect(control(section, "tool_520")).toBeNull();
    // Repeating the same search must still navigate.
    find("Delivery 520");
    expect(rows.getByTestId("identity-tool-entry-unsaved:tool_520").textContent).toContain("Not saved yet");
    fireEvent.change(range, { target: { value: "0" } });
    fireEvent.click(familyTools.querySelector("summary")!);
    expect(familyTools.open).toBe(false);
    laid.refuseNext = { kind: "unsupported", field: "set.tool_overrides.tools[0]", feature: "tool_grant_required" };
    save(view);
    const refused = await rows.findByTestId("identity-tool-entry-error:tool_520");
    expect(familyTools.open).toBe(true);
    expect(refused.textContent).toContain("no grant");
    expect(document.activeElement === control(section, "tool_520")).toBe(true);
    expect((laid.sent[0].set as Wire).tool_overrides).toEqual({ families: {}, tools: ["tool_520"] });
    fireEvent.change(range, { target: { value: "0" } });
    fireEvent.click(rows.getByRole("button", { name: /Review Delivery 520/ }));
    expect(rows.getByTestId("identity-tool-entry-error:tool_520").textContent).toContain("no grant");
  });

  it("opens a read-only family on the matching tool without submitting the form", async () => {
    lay({ entries: Array.from({ length: 25 }, (_, i) => entry(`lookup_${i}`, { add: { allowed: false } })) });
    const { view, section } = await editing(family());
    const details = within(section).getByTestId("identity-tool-entries:builtins") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(details.querySelectorAll(".identity-tools__entry").length).toBe(0);
    fireEvent.click(within(section).getByRole("button", { name: "Find a tool" }));
    const input = view.getByRole("combobox", { name: "Search tools" });
    fireEvent.change(input, { target: { value: "lookup_24" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(details.open).toBe(true);
    expect(document.activeElement === toolRow(section, "lookup_24")).toBe(true);
    expect(control(section, "lookup_24")).toBeNull();
    expect(laid.sent.length).toBe(0);
  });

  it("mock: shows a refusal that names one tool at that tool's row, in the reason's one sentence", async () => {
    lay();
    const { view, section } = await editing(family());
    press(section, "read_file");
    press(section, "web_search");
    laid.refuseNext = { kind: "unsupported", field: "set.tool_overrides.tools[1]", feature: "tool_grant_required" };
    save(view);
    const at = await within(section).findByTestId("identity-tool-entry-error:web_search");
    expect(at.textContent).toBe("The host's access settings give you no grant for this tool. Nothing was changed.");
    expect(toolRow(section, "web_search").getAttribute("data-invalid")).toBe("true");
    expect(toolRow(section, "read_file").getAttribute("data-invalid")).toBeNull();
    // Not said twice: the section's head has no error of its own.
    expect(within(section).queryByTestId("identity-tools-error")).toBeNull();
    // The form keeps what was chosen.
    expect(toolRow(section, "web_search").getAttribute("data-mark")).toBe("adding");
  });
});

describe("mock: where a refusal of the tools is shown, in the Edit agent form", () => {
  it("mock: shows a planned refusal that names one tool at that tool's row, before the save", async () => {
    lay();
    const view = render(<Edit of={family()} />);
    await view.findByTestId("identity-field:display_name");
    // A move, with a tool added on the rows of the profile moved to: the plan is asked of the two together.
    fireEvent.click(view.getByTestId("identity-profile:reviewer"));
    fireEvent.click(view.getByTestId("identity-tools-open"));
    const section = await settled(view);
    laid.planRefusal = { kind: "unsupported", field: "set.tool_overrides.tools[0]", feature: "tool_grant_required" };
    press(section, "web_search");
    const at = await within(section).findByTestId("identity-tool-entry-error:web_search");
    expect(at.textContent).toBe("The host's access settings give you no grant for this tool. Nothing was changed.");
    expect(toolRow(section, "web_search").getAttribute("data-invalid")).toBe("true");
    expect(within(section).queryByTestId("identity-tools-error")).toBeNull();
    // Nothing was sent: the refusal is the plan's.
    expect(laid.sent).toEqual([]);
  });

  it("mock: shows a refusal that names a tool the read has no row for at the section's head, and says which tools have no row", async () => {
    // The record adds a tool the host no longer lists: it has no row, and stays in the whole value.
    lay({ added: ["gone_tool"] });
    const { view, section } = await editing(family());
    expect(within(section).getByTestId("identity-tools-added-not-listed").textContent)
      .toBe("This agent's record adds a tool this host does not list now: gone_tool. It has no row here.");
    expect(within(section).queryByTestId("identity-tool-entry:gone_tool")).toBeNull();
    press(section, "web_search");
    laid.refuseNext = { kind: "unsupported", field: "set.tool_overrides.tools[0]", feature: "tool_not_offered_by_host" };
    save(view);
    const head = await within(section).findByTestId("identity-tools-error");
    expect(head.textContent).toBe("gone_tool: This host does not offer this tool. Nothing was changed.");
    expect((laid.sent[0].set as Wire).tool_overrides).toEqual({ families: {}, tools: ["gone_tool", "web_search"] });
    // No row carries it: the row of the tool that was added is not marked.
    expect(section.querySelector("[data-testid^='identity-tool-entry-error:']")).toBeNull();
    expect(toolRow(section, "web_search").getAttribute("data-invalid")).toBeNull();
  });

  it("mock: leads with the tool's title where the refused tool has one and its row is not on the screen", async () => {
    lay();
    const { view, section } = await editing(family());
    press(section, "web_search");
    // The save is refused at the tool; the read made after it lists the tool no more.
    laid.refuseNext = { kind: "unsupported", field: "set.tool_overrides.tools[0]", feature: "tool_not_offered_by_host" };
    save(view);
    await within(section).findByTestId("identity-tool-entry-error:web_search");
    laid.entries = [entry("read_file")];
    fireEvent.click(view.getByTestId("identity-tools-reread"));
    const head = await within(section).findByTestId("identity-tools-error");
    expect(head.textContent).toBe("web_search: This host does not offer this tool. Nothing was changed.");
  });

  it("mock: carries a disable an earlier build stored, unchanged, beside a tool that is added", async () => {
    lay();
    const of = family();
    // Written past the form: no form offers a disable, the script still takes one.
    const digest = (answerOf(of, "meta/identity/get", { name: "scout" }).result as Wire).spec_digest;
    const stored = answerOf(of, "meta/identity/update", { request_id: "entries-held-disable", name: "scout", expected_spec_digest: digest, set: { tool_overrides: { families: { memory: "disable" } } } });
    expect(stored.error).toBeUndefined();
    const { view, section } = await editing(of);
    // The stored disable is said, and its row has no disable to choose.
    expect(within(section).getByTestId("identity-tool:memory").textContent).toContain("This agent's own choice: disable.");
    expect(section.querySelector("[data-testid$=':disable']")).toBeNull();
    press(section, "web_search");
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    expect((laid.sent[0].set as Wire).tool_overrides).toEqual({ families: { memory: "disable" }, tools: ["web_search"] });
  });
});

describe("mock: what the page says of the host, in the Edit agent form", () => {
  it("mock: says plainly that nobody can add a tool until the host lists an admin, and offers no add", async () => {
    lay({
      page: { access_configured: false, removal: "not_supported" },
      entries: [entry("web_search", { add: { allowed: false, reason: "no_access_configuration" } })],
    });
    const { section } = await editing(family());
    expect(within(section).getByTestId("identity-tools-page:nobody_can_add").textContent).toBe(NOBODY);
    expect(within(section).getByTestId("identity-tool-entry-add:web_search").textContent).toBe(`Add: not allowed. ${NOBODY}`);
    expect(control(section, "web_search")).toBeNull();
    expect(within(section).getByTestId("identity-tools-page:nothing_removed").textContent)
      .toBe("A tool the profile gives cannot be removed for one agent. A tool that was added for the agent can be handed back.");
  });

  it("mock: does not promise a caller who is refused that someone else can, while the page says nobody can", async () => {
    lay({ page: { access_configured: false, removal: "not_supported", can_change: false, change_refusal: { kind: "access_denied" } } });
    const { section } = await editing(family());
    const why = within(section).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(`You can see this agent's tools but not change them. ${NOBODY}`);
    expect(section.textContent).not.toContain("Only someone the host's access settings allow");
    // The read-only line holds the sentence: the page has no second line for it.
    expect(within(section).queryByTestId("identity-tools-page:nobody_can_add")).toBeNull();
    expect(section.querySelectorAll("[data-testid^='identity-tool-entry-control:']")).toHaveLength(0);
  });

  it("mock: says once, at the head of the Tools section, that no administrator is listed", async () => {
    // A host without an access configuration, as a person there is answered: the change is refused, the page says
    // that the host lists no admin, and every tool carries that reason for its add and its hand-back.
    const refused = { access_configured: false, removal: "not_supported", can_change: false, change_refusal: { kind: "access_denied" } };
    lay({
      page: refused,
      entries: [entry("web_search", { add: { allowed: false, reason: "no_access_configuration" }, hand_back: { allowed: false, reason: "no_access_configuration" } })],
    });
    const { section } = await editing(family());
    expect(within(section).getByTestId("identity-tools-state-why").textContent).toBe(`You can see this agent's tools but not change them. ${NOBODY}`);
    expect(within(section).queryByTestId("identity-tools-page:nobody_can_add")).toBeNull();
    expect(timesSaid(headText(section), NOBODY)).toBe(1);
    // The page's other line stays, and the tool's own row still says why it cannot be added.
    expect(within(section).getByTestId("identity-tools-page:nothing_removed").textContent)
      .toBe("A tool the profile gives cannot be removed for one agent. A tool that was added for the agent can be handed back.");
    expect(within(section).getByTestId("identity-tool-entry-add:web_search").textContent).toBe(`Add: not allowed. ${NOBODY}`);
    cleanup();
    // Where no tool's row says it, the whole section says it once.
    lay({ page: refused, entries: [] });
    const bare = await editing(family());
    expect(timesSaid(bare.section.textContent, NOBODY)).toBe(1);
    cleanup();
    // A section that may be changed has no read-only line: the page's line says it, once.
    lay({ page: { access_configured: false, removal: "not_supported" }, entries: [] });
    const open = await editing(family());
    expect(within(open.section).queryByTestId("identity-tools-state-why")).toBeNull();
    expect(within(open.section).getByTestId("identity-tools-page:nobody_can_add").textContent).toBe(NOBODY);
    expect(timesSaid(open.section.textContent, NOBODY)).toBe(1);
    cleanup();
    // A section that is read-only for another reason does not say it in its own line: the page's line says it, once.
    lay({ page: { access_configured: false, removal: "not_supported", can_change: false, change_refusal: { kind: "change_denied" } }, entries: [] });
    const ruled = await editing(family());
    expect(within(ruled.section).getByTestId("identity-tools-state-why").textContent).toBe("The host's rules do not allow tool choices for this agent. They are shown as they are.");
    expect(within(ruled.section).getByTestId("identity-tools-page:nobody_can_add").textContent).toBe(NOBODY);
    expect(timesSaid(ruled.section.textContent, NOBODY)).toBe(1);
  });

  it("mock: keeps the sentence of a refused caller as it was where the host lists an admin", async () => {
    lay({ page: { access_configured: true, removal: "not_supported", can_change: false, change_refusal: { kind: "access_denied" } } });
    const { section } = await editing(family());
    expect(within(section).getByTestId("identity-tools-state-why").textContent)
      .toBe("You can see this agent's tools but not change them. Only someone the host's access settings allow to change this agent's tools can.");
    expect(within(section).queryByTestId("identity-tools-page:nobody_can_add")).toBeNull();
  });

  it("mock: offers no Add, no Hand back and no reset while the page says that nobody can add or hand back, whatever a tool's own answer allows", async () => {
    // The page says that the host lists no admin, and (a gateway at fault, or a change since) a tool still says
    // that it may be added, and one that is added that it may be handed back. The page's word stands: no control,
    // and each row says why.
    lay({ page: { access_configured: false, removal: "not_supported" }, added: ["read_file"] });
    const { section } = await editing(family());
    expect(within(section).getByTestId("identity-tools-page:nobody_can_add").textContent).toBe(NOBODY);
    expect(control(section, "web_search")).toBeNull();
    const why = within(section).getByTestId("identity-tool-entry-add:web_search");
    expect(why.textContent).toBe(`Add: not allowed. ${NOBODY}`);
    expect(why.getAttribute("data-allowed")).toBe("false");
    // The row's detail is a token the gateway sent: the entry sent none, so none is shown.
    expect(why.getAttribute("data-reason")).toBeNull();
    // The tool that is added: no Hand back beside a head that says nothing can be handed back.
    const back = within(section).getByTestId("identity-tool-entry-hand_back:read_file");
    expect(back.textContent).toBe(`Hand back: not allowed. ${NOBODY}`);
    expect(back.getAttribute("data-allowed")).toBe("false");
    expect(back.getAttribute("data-reason")).toBeNull();
    expect(control(section, "read_file")).toBeNull();
    expect(section.querySelectorAll("[data-testid^='identity-tool-entry-control:']")).toHaveLength(0);
    // And no reset, which would hand the added tool back.
    expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
    cleanup();
    // The same answers under a page that says an admin is listed: the add, the hand-back and the reset are offered.
    lay({ added: ["read_file"] });
    const listed = await editing(family());
    expect(control(listed.section, "web_search")?.textContent).toBe("Add for this agent");
    expect(control(listed.section, "read_file")?.textContent).toBe("Hand back");
    expect(within(listed.section).queryByTestId("identity-tools-reset")).not.toBeNull();
  });

  /** A tool choice of the form's own on a page that says nobody can add or hand back: the enable of a family the
   * script offers. No row of a tool offers anything there. */
  const enableShell = (section: HTMLElement) => fireEvent.click(choiceOf(section, "shell", "enable").input);

  it("mock: says of a save the gateway refuses the caller that nobody can, where the page said so", async () => {
    lay({ page: { access_configured: false, removal: "not_supported" }, added: ["read_file"] });
    const { view, section } = await editing(family());
    enableShell(section);
    laid.refuseNext = { kind: "access_denied", action: "agent.tool_grants.manage", code: -32030 };
    save(view);
    const error = await within(section).findByTestId("identity-tools-error");
    expect(error.textContent).toBe(`You may not change this agent's tools. Nothing was changed. ${NOBODY}`);
    expect(error.textContent).not.toContain("Only someone");
  });

  it("mock: says of a refused caller only that this caller may not, where the page does not say whether the host lists an admin", async () => {
    lay({ page: { removal: "not_supported", access_configured: undefined, can_change: false, change_refusal: { kind: "access_denied" } } });
    const { section } = await editing(family());
    expect(within(section).getByTestId("identity-tools-state-why").textContent).toBe("You can see this agent's tools but not change them.");
    expect(section.textContent).not.toMatch(/Only someone|Nobody can/);
  });

  it("mock: names no administrator in the sentence of a save that is not put to a decision, on a host that lists none", async () => {
    lay({ page: { access_configured: false, removal: "not_supported" }, added: ["read_file"] });
    const { view, section } = await editing(family());
    enableShell(section);
    laid.refuseNext = { kind: "approval_unavailable", field: "set.tool_overrides" };
    save(view);
    const error = await within(section).findByTestId("identity-tools-error");
    expect(error.textContent).toBe(`This host requires a person's approval for this change, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. ${NOBODY}`);
    // It says that no administrator is listed, and promises none.
    expect(error.textContent).not.toMatch(/\ban administrator\b|administrator can/i);
  });

  const CARRIED = "The agent has tool choices of its own, and this change would carry them: you would have to be allowed to change this agent's tools both as it is now and as this change would leave it, and you are not. Nothing was changed.";

  /** The Edit form of scout, moved to the reviewer profile, with the Tools section of that move open. The record
   * adds a tool, and the form changes nothing of tools: the move would carry it. */
  async function movingWithAddedTool() {
    const view = render(<Edit of={family()} />);
    await view.findByTestId("identity-field:display_name");
    fireEvent.click(view.getByTestId("identity-profile:reviewer"));
    fireEvent.click(view.getByTestId("identity-tools-open"));
    await settled(view);
    return view;
  }

  it("mock: says of a planned move that would carry the added tools, refused the caller, that nobody can", async () => {
    lay({ page: { access_configured: false, removal: "not_supported" }, added: ["read_file"] });
    laid.planRefusal = { kind: "access_denied", action: "agent.tool_grants.manage", code: -32030 };
    const view = await movingWithAddedTool();
    // At the profile, before any save: the plan's refusal, with what the open page says of the host.
    await waitFor(() => expect(view.container.textContent).toContain(`${CARRIED} ${NOBODY}`));
    expect(view.container.textContent).not.toMatch(/Someone who may change/);
    expect(laid.sent).toEqual([]);
  });

  it("mock: says of a saved move that would carry the added tools, refused the caller, that nobody can", async () => {
    lay({ page: { access_configured: false, removal: "not_supported" }, added: ["read_file"] });
    const view = await movingWithAddedTool();
    // The plan is not refused: nothing on the screen says the sentence before the save.
    expect(view.container.textContent).not.toContain(CARRIED);
    laid.refuseNext = { kind: "access_denied", action: "agent.tool_grants.manage", code: -32030 };
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    // The save carried no tool choice of the form's own.
    expect((laid.sent[0].set as Wire).tool_overrides).toBeUndefined();
    await waitFor(() => expect(view.container.textContent).toContain(`${CARRIED} ${NOBODY}`));
    expect(view.container.textContent).not.toMatch(/Someone who may change/);
  });

  it("mock: says of a planned move with a tool choice of the form's own, refused the caller, that nobody can", async () => {
    lay({ page: { access_configured: false, removal: "not_supported" }, added: ["read_file"] });
    const view = render(<Edit of={family()} />);
    await view.findByTestId("identity-field:display_name");
    fireEvent.click(view.getByTestId("identity-profile:reviewer"));
    fireEvent.click(view.getByTestId("identity-tools-open"));
    const section = await settled(view);
    laid.planRefusal = { kind: "access_denied", action: "agent.tool_grants.manage", code: -32030 };
    enableShell(section);
    await waitFor(() => expect(view.container.textContent).toContain(`You may not change this agent's tools. Nothing was changed. ${NOBODY}`));
    expect(view.container.textContent).not.toContain("Only someone");
    // And a plan refused at the tool choices themselves, not put to a decision: no administrator is named.
    laid.planRefusal = { kind: "approval_unavailable", field: "set.tool_overrides" };
    // The form may have drawn its section again after the refused plan: each press finds the choice as the
    // page stands then, and waits for it, so the row does not depend on when that happens.
    await settled(view);
    fireEvent.click(await view.findByTestId("identity-tool-choice:shell:inherit"));
    fireEvent.click(await view.findByTestId("identity-tool-choice:shell:enable"));
    const error = await view.findByTestId("identity-tools-error");
    await waitFor(() => expect(error.textContent).toBe(`This host requires a person's approval for this change, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. ${NOBODY}`));
  });

  it("mock: says neither line where the answer says neither, and lists no tools where it lists none", async () => {
    lay({ page: {}, entries: [] });
    const { section } = await editing(family());
    expect(within(section).queryByTestId("identity-tools-page:nobody_can_add")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-page:nothing_removed")).toBeNull();
    expect(within(section).queryByTestId("identity-tool-entries:builtins")).toBeNull();
  });
});

describe("mock: a family that is on only by the single tools added for the agent, in the Edit agent form", () => {
  const PARTLY_HINT = "The profile leaves it off: the agent's next build includes only the tools added below.";
  const TOOLS = [entry("task_list"), entry("read_file"), entry("list_dir")];
  /** The built-in family on a profile that leaves it off, in the agent's next build by the added tools. */
  const OFF_BY_PROFILE = { preset: "off", resolved: { state: "on" } };
  const builtinsRow = (section: HTMLElement) => within(section).getByTestId("identity-tool:builtins");

  it("mock: says after the build that the agent has the added tool and no other, not that it has the family", async () => {
    // The record adds one tool of a family the profile leaves off, and the agent was built with it.
    lay({ entries: TOOLS, added: ["task_list"], builtins: { ...OFF_BY_PROFILE, active: { state: "on", source: "live" }, usable: { state: "yes" }, tools: ["task_list"] } });
    const { section } = await editing(family());
    const row = builtinsRow(section);
    expect(row.getAttribute("data-mark")).toBe("partly_on");
    expect(within(row).getByTestId("identity-tool-state").textContent).toBe("Partly on");
    expect(familyLines(row)).toEqual(["The agent has the 1 added tool of it now and no other."]);
    expect(row.textContent).not.toContain("The agent has it now");
    // Following the profile keeps the added tool: its hint does not say that the next build leaves the family out.
    const inherit = choiceOf(section, "builtins", "inherit");
    expect(inherit.input.checked).toBe(true);
    expect(inherit.says).toBe(`As the profile says${PARTLY_HINT}`);
    expect(textWithout(row, "[data-testid='identity-tool-entries:builtins']")).not.toContain("does not include it");
    expect(choiceOf(section, "builtins", "enable").says).toBe("Enable for this agentIts next build includes it, unless something locks it.");
    // The tool itself is in its own row under the family, as added.
    expect(toolRow(section, "task_list").getAttribute("data-mark")).toBe("added");
    expect(within(section).getByTestId("identity-tool-entries:builtins").querySelector("summary")?.textContent).toBe("3 tools one by one, 1 added");
  });

  it("mock: says before the build that the next build includes the added tools only", async () => {
    // A running agent that was built before the two tools were added.
    lay({ entries: TOOLS, added: ["task_list", "read_file"], builtins: { ...OFF_BY_PROFILE, active: { state: "off", source: "live" }, usable: { state: "no" } } });
    const running = await editing(family());
    const row = builtinsRow(running.section);
    expect(row.getAttribute("data-mark")).toBe("off");
    expect(within(row).getByTestId("identity-tool-state").textContent).toBe("Off");
    expect(familyLines(row)).toEqual(["The agent does not have it now.", "Its next build includes the 2 added tools only."]);
    expect(choiceOf(running.section, "builtins", "inherit").says).toBe(`As the profile says${PARTLY_HINT}`);
    expect(row.textContent).not.toContain("Its next build includes it.");
    cleanup();
    // An agent that is not running, with one tool added.
    lay({ entries: TOOLS, added: ["task_list"], builtins: OFF_BY_PROFILE });
    const idle = await editing(family());
    const idleRow = builtinsRow(idle.section);
    expect(idleRow.getAttribute("data-mark")).toBe("not_running");
    expect(familyLines(idleRow)).toEqual(["The agent is not running, and no build of it is on record.", "Its next build includes the 1 added tool only."]);
    expect(choiceOf(idle.section, "builtins", "inherit").says).toBe(`As the profile says${PARTLY_HINT}`);
  });

  it("mock: keeps the plain On and Off heads of a family the profile gives and of one that is off with nothing added", async () => {
    // The profile gives the family, and a live agent has it: On, as before.
    lay({ entries: TOOLS, builtins: { active: { state: "on", source: "live" }, usable: { state: "yes" }, tools: ["task_list", "read_file", "list_dir"] } });
    const given = await editing(family());
    const on = builtinsRow(given.section);
    expect(on.getAttribute("data-mark")).toBe("on");
    expect(within(on).getByTestId("identity-tool-state").textContent).toBe("On");
    expect(familyLines(on)).toEqual(["The agent has it now and can use it."]);
    expect(choiceOf(given.section, "builtins", "inherit").says).toBe("As the profile saysThe profile turns it on: the agent's next build includes it.");
    cleanup();
    // The profile leaves it off, nothing is added, and a live agent does not have it: Off, as before.
    lay({ entries: TOOLS, builtins: { preset: "off", resolved: { state: "off" }, active: { state: "off", source: "live" }, usable: { state: "no" } } });
    const left = await editing(family());
    const off = builtinsRow(left.section);
    expect(off.getAttribute("data-mark")).toBe("off");
    expect(within(off).getByTestId("identity-tool-state").textContent).toBe("Off");
    expect(familyLines(off)).toEqual(["The agent does not have it now."]);
    expect(choiceOf(left.section, "builtins", "inherit").says).toBe("As the profile saysThe profile leaves it off: the agent's next build does not include it.");
  });
});

describe("mock: the enable of a whole family for a person the host judges by a rule, in the Edit agent form", () => {
  const BY_ADMIN = "It cannot be enabled here: a whole family is given by an administrator of this host's access settings or by the host itself.";
  const NO_ADMIN = "It cannot be enabled here: no administrator is listed in this host's access settings.";
  /** The families whose enable the script offers scout: the ones a person under a rule is refused. */
  const OFFERED_BY_SCRIPT = ["builtins", "shell", "memory", "schedule", "image_generation"];

  it("mock: says who gives a whole family and offers no enable, while a single tool can still be added", async () => {
    lay({ underRule: true });
    const of = family();
    const units = (answerOf(of, "meta/identity/tools", { name: "scout" }).result as Wire).units as Wire[];
    expect(units.filter((unit) => (unit.switchable as Wire).enable === true).map((unit) => unit.id)).toEqual(OFFERED_BY_SCRIPT);
    const { view, section } = await editing(of);
    for (const id of OFFERED_BY_SCRIPT) {
      const enable = choiceOf(section, id, "enable");
      expect(enable.input.disabled, id).toBe(true);
      expect(enable.input.checked, id).toBe(false);
      expect(enable.says, id).toBe(`Enable for this agent${BY_ADMIN}`);
      // Following the profile stays the family's one choice.
      const inherit = choiceOf(section, id, "inherit");
      expect(inherit.input.disabled, id).toBe(false);
      expect(inherit.input.checked, id).toBe(true);
    }
    // No enable can be chosen anywhere, and the token's own words are nowhere.
    expect([...section.querySelectorAll<HTMLInputElement>("input[data-testid$=':enable']")].filter((input) => !input.disabled)).toEqual([]);
    expect(section.textContent).not.toMatch(/access denied|access_denied/);
    // A family with a reason of its own keeps it.
    expect(within(section).getByTestId("identity-tool-why:comms").textContent).toBe("It cannot be switched: every build includes it.");
    expect(choiceOf(section, "mob", "enable").says).toBe("Enable for this agentIt cannot be enabled here: it lets an agent create and connect other agents, which is more than a tool.");
    // A single tool is still the person's to add: the save carries the tool and no family.
    press(section, "web_search");
    save(view);
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    expect((laid.sent[0].set as Wire).tool_overrides).toEqual({ families: {}, tools: ["web_search"] });
  });

  it("mock: names no administrator on a host whose page says that none is listed", async () => {
    lay({ underRule: true, page: { access_configured: false, removal: "not_supported" } });
    const { section } = await editing(family());
    for (const id of OFFERED_BY_SCRIPT) {
      const enable = choiceOf(section, id, "enable");
      expect(enable.input.disabled, id).toBe(true);
      expect(enable.says, id).toBe(`Enable for this agent${NO_ADMIN}`);
    }
    // No sentence of the section promises an administrator.
    expect(section.textContent).not.toMatch(/\ban administrator\b|administrator can/i);
  });
});

describe("mock: the tools one by one, in the New agent form", () => {
  it("mock: adds a tool for the new agent and sends it with the create, in the whole value", async () => {
    lay();
    const of = family();
    const view = render(<New of={of} />);
    await view.findByTestId("identity-field:profile");
    fireEvent.click(view.getByTestId("identity-profile:worker"));
    fireEvent.change(view.getByTestId("identity-field:name"), { target: { value: "ranger" } });
    fireEvent.click(view.getByTestId("identity-tools-open"));
    const section = await settled(view);
    expect(within(toolRow(section, "web_search")).getByText("Nothing is added for a new agent yet.")).toBeTruthy();
    expect(control(section, "web_search")?.textContent).toBe("Add for the new agent");
    press(section, "web_search");
    expect(within(section).getByTestId("identity-tool-entry-unsaved:web_search").textContent).toBe("Not created yet. It is added when you create the agent.");
    fireEvent.submit(view.getByTestId("identity-new-agent"));
    await waitFor(() => expect(laid.sent).toHaveLength(1));
    expect((laid.sent[0].agents as Wire[])[0].tool_overrides).toEqual({ families: {}, tools: ["web_search"] });
  });

  /** The New agent form on the worker profile, named, with its Tools section open. */
  async function creating(of: Family) {
    const view = render(<New of={of} />);
    await view.findByTestId("identity-field:profile");
    fireEvent.click(view.getByTestId("identity-profile:worker"));
    fireEvent.change(view.getByTestId("identity-field:name"), { target: { value: "ranger" } });
    fireEvent.click(view.getByTestId("identity-tools-open"));
    return { view, section: await settled(view) };
  }

  it("mock: shows a refusal of the create that names one tool at that tool's row, and creates nothing", async () => {
    lay();
    const of = family();
    const { view, section } = await creating(of);
    press(section, "read_file");
    press(section, "web_search");
    laid.refuseNext = { kind: "unsupported", field: "agents[0].tool_overrides.tools[1]", feature: "tool_not_offered_by_host" };
    fireEvent.submit(view.getByTestId("identity-new-agent"));
    const at = await within(section).findByTestId("identity-tool-entry-error:web_search");
    expect(at.textContent).toBe("This host does not offer this tool. The agent was not created.");
    expect(toolRow(section, "web_search").getAttribute("data-invalid")).toBe("true");
    expect(toolRow(section, "read_file").getAttribute("data-invalid")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-error")).toBeNull();
    expect((laid.sent[0].agents as Wire[])[0].tool_overrides).toEqual({ families: {}, tools: ["read_file", "web_search"] });
    expect(answerOf(of, "meta/identity/get", { name: "ranger" }).error).toBeTruthy();
  });

  it("mock: says of a create the gateway refuses the caller what the open page says of the host: someone can, or nobody", async () => {
    const DENIED = "You may not choose this new agent's tools. The agent was not created.";
    // A host that lists an admin: the sentence says that someone else can.
    lay({ page: { access_configured: true, removal: "not_supported" } });
    const first = await creating(family());
    press(first.section, "web_search");
    laid.refuseNext = { kind: "access_denied", action: "agent.tools.assign", code: -32030 };
    fireEvent.submit(first.view.getByTestId("identity-new-agent"));
    expect((await within(first.section).findByTestId("identity-tools-error")).textContent)
      .toBe(`${DENIED} Only someone the host's access settings allow to choose them can.`);
    cleanup();
    // A page that does not say: the sentence stops at the caller.
    lay({ page: { access_configured: undefined, removal: "not_supported" } });
    const second = await creating(family());
    press(second.section, "web_search");
    laid.refuseNext = { kind: "access_denied", action: "agent.tools.assign", code: -32030 };
    fireEvent.submit(second.view.getByTestId("identity-new-agent"));
    expect((await within(second.section).findByTestId("identity-tools-error")).textContent).toBe(DENIED);
  });

  it("mock: says once, at the head of the Tools section, that no administrator is listed", async () => {
    // A caller who is refused on a host that lists no admin: the read-only line holds the sentence, and the page
    // has no second line for it.
    lay({ page: { access_configured: false, removal: "not_supported", can_change: false, change_refusal: { kind: "access_denied" } }, entries: [] });
    const refused = await creating(family());
    expect(within(refused.section).getByTestId("identity-tools-state-why").textContent)
      .toBe(`You can see the profile's tools but not choose them for a new agent. ${NOBODY}`);
    expect(within(refused.section).queryByTestId("identity-tools-page:nobody_can_add")).toBeNull();
    expect(timesSaid(headText(refused.section), NOBODY)).toBe(1);
    expect(timesSaid(refused.section.textContent, NOBODY)).toBe(1);
    cleanup();
    // A section that may be changed: the page's line says it, once.
    lay({ page: { access_configured: false, removal: "not_supported" }, entries: [] });
    const open = await creating(family());
    expect(within(open.section).queryByTestId("identity-tools-state-why")).toBeNull();
    expect(within(open.section).getByTestId("identity-tools-page:nobody_can_add").textContent).toBe(NOBODY);
    expect(timesSaid(open.section.textContent, NOBODY)).toBe(1);
  });
});
