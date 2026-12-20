/**
 * The Tools section of the Edit agent form: what the agent has now, what
 * its next build includes and what its record stores, family by family, as
 * the gateway's read answers it; and, where the gateway lets the caller,
 * the agent's own choice per family, saved with the form.
 *
 * EVERY ROW HERE IS A MOCK ROW. The form runs over the scripted identity
 * family (fixtures/scripted-identity-family.cjs), which stands in for a
 * gateway. No row shows a read or a save through a gateway: a save below
 * is a save into the script, and the form is a mock of a form until a save
 * through a gateway has been read back.
 */
import { submitAgentEdit } from "../../fixtures/submit-agent-edit";
import React from "react";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import { CONSOLE_COMMAND_NAMES, consoleCommandMethod } from "../lib/headless";
import { parseAgentRecord } from "../lib/identity-changes";
import { useIdentityChanges, type IdentityCommand } from "../lib/use-identity-changes";
import { AgentToolsField } from "./AgentToolsField";
import { EditAgentForm } from "./IdentityChangePanels";

type Family = ReturnType<typeof createScriptedIdentityFamily>;

const ALL = { available: true, canCreate: true, canChange: true, canRemove: true };

/** A family with one agent the team keeps at run time beside its two own. */
function family(): Family {
  const made = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
  made.seed({ name: "scout", display_name: "Scout", profile: "worker" });
  return made;
}

/** One call of the family; a method it does not serve fails the row. */
function answerOf(of: Family, method: string, params: Record<string, unknown>) {
  const answer = of.handle(method, params);
  if (!answer) throw new Error(`${method} is no method of the scripted family`);
  return answer;
}

/** Where a row sets it, the read of the tools waits for it: a read that is under way. */
let toolsReadGate: Promise<void> | null = null;
/** The same for the read of the agent's record. */
let recordReadGate: Promise<void> | null = null;
/** Where a row sets it, a read of the agent's tools that names a profile is answered for THIS profile: a gateway at fault. */
let toolsAnsweredFor: string | null = null;
/** Where a row sets it, a plan waits for it: a plan that is being asked. */
let planGate: Promise<void> | null = null;
/** The changes of the form last rendered, as the page holds them: a row has the page read its waiting requests again through it. */
let pageChanges: ReturnType<typeof useIdentityChanges> = null;
/** Where a row sets it, the answer to a read of an agent's tools passes through it on the way to the console: a gateway
 * that says less than the scripted family does, or says it in another shape. `asked` is what the read named. */
let toolsAnswerAs: ((answer: Record<string, unknown>, asked: Record<string, unknown>) => unknown) | null = null;

/** The Edit form of one agent over the scripted family. `served` is whether the gateway says it serves the read of
 * tools. `unsent` is a console that does not send the read (its transport finds that the gateway's list does not
 * offer the method): the call ends in the console's own refusal, and the family is not asked. */
function Form({ of, name = "scout", served = true, unsent = false }: { of: Family; name?: string; served?: boolean; unsent?: boolean }) {
  const run = async (command: IdentityCommand, params: Record<string, unknown>) => {
    if (command === "getAgentTools" && unsent) throw Object.assign(new Error("The gateway does not offer this method."), { kind: "console-capability-unavailable" });
    if (command === "getAgentRecord" && recordReadGate) await recordReadGate;
    if (command === "planAgentChange" && planGate) await planGate;
    if (command === "getAgentTools" && toolsReadGate) await toolsReadGate;
    const sent = command === "getAgentTools" && toolsAnsweredFor && params.profile ? { ...params, profile: toolsAnsweredFor } : params;
    const answer = answerOf(of, consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), sent);
    if (answer.lost) throw new Error("timed out");
    if (answer.error) throw Object.assign(new Error(answer.error.message), { rpcError: answer.error });
    if (command === "getAgentTools" && toolsAnswerAs) return toolsAnswerAs(answer.result as Record<string, unknown>, params);
    return answer.result;
  };
  const api = useIdentityChanges({ flags: ALL, readable: true, toolsReadable: served, run, onChanged: () => {} });
  pageChanges = api;
  return api ? <EditAgentForm api={api} name={name} displayName={name} onClose={() => {}} /> : null;
}

/** The section alone, opened in the commit that first shows it: the click is made from a layout effect of its
 * parent, which runs before any effect of the section's own first render. */
function OpenedAtOnce({ of }: { of: Family }) {
  const run = async (command: IdentityCommand, params: Record<string, unknown>) => {
    const answer = answerOf(of, consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), params);
    if (answer.error) throw Object.assign(new Error(answer.error.message), { rpcError: answer.error });
    return answer.result;
  };
  const api = useIdentityChanges({ flags: ALL, readable: true, toolsReadable: true, run, onChanged: () => {} });
  const [record] = React.useState(() => parseAgentRecord(answerOf(of, "meta/identity/get", { name: "scout" }).result));
  const box = React.useRef<HTMLDivElement>(null);
  React.useLayoutEffect(() => {
    box.current?.querySelector<HTMLElement>("[data-testid='identity-tools-open']")?.click();
  }, []);
  if (!api?.loadTools || !record) return null;
  return (
    <div ref={box}>
      <AgentToolsField loadTools={api.loadTools} subject={{ kind: "agent", name: "scout", record, profile: record.profile, visit: 0 }} draft={null} onDraft={() => {}} onSection={() => {}} onReloadAgent={() => {}} />
    </div>
  );
}

const toolsCalls = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/tools");

/** The form, once its record is read. */
async function opened(of: Family, props: { name?: string; served?: boolean; unsent?: boolean } = {}) {
  const view = render(<Form of={of} {...props} />);
  await view.findByTestId("identity-field:display_name");
  return view;
}

/** The section once a read of it has come to something: its rows, a refusal, or that the tools could not be read. */
async function settled(view: ReturnType<typeof render>) {
  await waitFor(() => {
    expect(view.queryByTestId("identity-tools-loading")).toBeNull();
    expect(view.queryByTestId("identity-tools-rows") ?? view.queryByTestId("identity-tools-refused") ?? view.queryByTestId("identity-tools-unread")).not.toBeNull();
  });
  return view.getByTestId("identity-tools");
}

/** Open the Tools section and wait for what it reads. */
async function showTools(view: ReturnType<typeof render>) {
  fireEvent.click(view.getByTestId("identity-tools-open"));
  return settled(view);
}

/** Read the tools again and wait for the answer: one more call of the read, then what the section shows of it. */
async function readToolsAgain(view: ReturnType<typeof render>, of: Family) {
  const before = toolsCalls(of).length;
  fireEvent.click(view.getByTestId("identity-tools-reread"));
  await waitFor(() => expect(toolsCalls(of)).toHaveLength(before + 1));
  return settled(view);
}

const rowOf = (section: HTMLElement, id: string) => within(section).getByTestId(`identity-tool:${id}`);

afterEach(() => {
  toolsReadGate = null;
  recordReadGate = null;
  toolsAnsweredFor = null;
  planGate = null;
  pageChanges = null;
  toolsAnswerAs = null;
  cleanup();
});

/** The last update the form sent, as the script got it. */
const lastUpdate = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/update").at(-1) as
  { params: { name: string; expected_spec_digest: string; set: Record<string, unknown> } } | undefined;
const updates = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/update").length;
const recordOf = (of: Family, name = "scout") => answerOf(of, "meta/identity/get", { name }).result as Record<string, unknown>;

/** Choose another profile for the agent in the form: a move, once the form is saved. */
const chooseMove = (view: ReturnType<typeof render>, profile: string) => fireEvent.click(view.getByTestId(`identity-profile:${profile}`));

/** The plans the form asked of the scripted family, as it got them. */
const plans = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/plan") as { params: { set: Record<string, unknown> } }[];

/** Choose `value` for the family `id` in the opened section. A row has these two choices and no other. */
function choose(section: HTMLElement, id: string, value: "inherit" | "enable") {
  fireEvent.click(within(section).getByTestId(`identity-tool-choice:${id}:${value}`));
}

/** Write an agent's tool choices past the form, as the script takes them: a `disable` among them. No form offers a
 * disable (nothing is removed from what a profile gives); the script still takes one, and a record an earlier build
 * wrote may hold one: the rows that need such a record write it here. */
function storePast(of: Family, requestId: string, toolOverrides: Record<string, unknown>, name = "scout") {
  const answer = answerOf(of, "meta/identity/update", {
    request_id: requestId, name, expected_spec_digest: (answerOf(of, "meta/identity/get", { name }).result as Record<string, unknown>).spec_digest,
    set: { tool_overrides: toolOverrides },
  });
  if (answer.error || answer.lost) throw new Error(`the script did not take the choices: ${JSON.stringify(answer)}`);
}

/** A gateway whose answer does not say whether something locks the family `id`: its `lock` is there and is no
 * lock's name. The console then does not judge whether a choice for the family restates the profile; the script
 * judges as ever. */
function lockNotSaidOf(id: string) {
  toolsAnswerAs = (answer) => ({
    ...answer,
    units: (answer.units as Record<string, unknown>[]).map((unit) => (unit.id === id ? { ...unit, resolved: { ...(unit.resolved as Record<string, unknown>), lock: null } } : unit)),
  });
}

const SAVED = "Saved. Tool changes alone leave current work running. An idle agent can pick up saved choices on its next run. Check its live tools to confirm.";
const NOT_STORED = "not stored, because it is what the profile already gives; the agent keeps following its profile for it.";
const CARRIED_DENIED = "The agent has tool choices of its own, and the host's rules do not allow them for the agent as this change would leave it. Nothing was changed. With its tool choices reset to its profile's in the same save, the change can be made.";
const CARRIED_DENIED_BY_LABELS = "The agent has tool choices of its own, and the host's rules do not allow them for the agent as this change would leave it. Nothing was changed. With its tool choices reset to its profile's in the same save, they no longer stand in the way: the host's rules then decide the change of its labels, and may make it, send it for a person's approval, or refuse it.";
const CHANGE_DENIED = "The host's rules do not allow you this change. It was not made, and asking again changes nothing.";
/** A move, or a change of labels, that would carry stored choices, refused the caller. Who else can ask is said only
 * where the Tools section a person has open says that the host lists an admin (the script's read says so); with no
 * section open the form has no page to go by, and the sentence stops at the caller. */
const CARRIED_NO_ACCESS_ALONE = "The agent has tool choices of its own, and this change would carry them: you would have to be allowed to change this agent's tools both as it is now and as this change would leave it, and you are not. Nothing was changed.";
const CARRIED_SOMEONE_CAN_ASK = "Someone who may change this agent's tools can ask for this change, or first for a reset of its tool choices, and the host's rules then decide what they ask.";
const CARRIED_NO_ACCESS = `${CARRIED_NO_ACCESS_ALONE} ${CARRIED_SOMEONE_CAN_ASK}`;
const TOOL_TIMING = "Tool changes alone leave current work running. An idle agent can pick up saved choices on its next run.";
const NOT_COMPARED = "Saved. Read the agent again to see which tool choices the record holds.";
const RESET_WITH_MOVE = "This agent has tool choices of its own. The host's rules do not allow tool choices for it on the profile chosen in this form, so a move that keeps them is refused. Reset them to send the reset in the same save as the move.";
const RESET_CHOSEN = "The reset is in this form and is sent in the same save as the move. The host's rules decide it for the agent as it is now: the Profile field says what they give the move and the reset together.";
const RESET_DENIED = "The host's rules do not allow a change of this agent's tool choices as it is now, and a reset is one. Nothing was changed, and asking again changes nothing.";
const NO_TOOLS_ACCESS = "You may not change this agent's tools. Nothing was changed. Only someone the host's access settings allow to change them can.";
const TOOLS_DENIED = "The host's rules do not allow these tool choices with this change. Nothing was changed.";

/** What the notice says of the tool choices of the save, line by line, once it says anything of them. */
const savedLines = async (view: ReturnType<typeof render>) => (await view.findAllByTestId("identity-notice-saved")).map((line) => line.textContent);
/** How often the agent's record was read. */
const recordReads = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/get").length;

describe("mock: the Tools section of the Edit agent form", () => {
  it("mock: reads nothing of tools until a person opens the section, and then this agent's", async () => {
    const of = family();
    const view = await opened(of);
    // The field is there, closed, and nothing was asked.
    expect(view.getByTestId("identity-tools")).toBeTruthy();
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    expect(toolsCalls(of)).toEqual([]);
    const section = await showTools(view);
    expect(toolsCalls(of).map((call: { params: unknown }) => call.params)).toEqual([{ name: "scout" }]);
    expect(within(section).getByTestId("identity-tools-rows")).toBeTruthy();
    // Opened once, it is not read again on its own.
    await act(async () => { await Promise.resolve(); });
    expect(toolsCalls(of)).toHaveLength(1);
  });

  it("mock: stays open for a person who opens it the moment it shows, and shows what it read", async () => {
    // Nothing of the section's own may close it again after the click: not an effect of its first render either.
    const of = family();
    const view = render(<OpenedAtOnce of={of} />);
    const section = await settled(view);
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(section).queryByTestId("identity-tools-open")).toBeNull();
    expect(toolsCalls(of)).toHaveLength(1);
  });

  it("mock: shows each family by its plain name, in the gateway's order, with its state in words and what is stored", async () => {
    const of = family();
    of.buildAgent("scout");
    const view = await opened(of);
    const section = await showTools(view);
    const rows = within(section).getAllByTestId(/^identity-tool:/);
    expect(rows.map((row) => row.querySelector(".identity-tools__title")?.textContent)).toEqual([
      "Built-in tools", "Shell", "Messaging", "Memory", "Shared work items", "Team management", "Schedules", "Image generation",
    ]);
    // A family the running agent has and can use reads On; one it does not have reads Off.
    const builtins = rowOf(section, "builtins");
    expect(builtins.getAttribute("data-mark")).toBe("on");
    expect(within(builtins).getByTestId("identity-tool-state").textContent).toBe("On");
    expect(builtins.textContent).toContain("The agent has it now and can use it.");
    expect(builtins.textContent).toContain("It follows the profile. The profile turns it on.");
    const shell = rowOf(section, "shell");
    expect(shell.getAttribute("data-mark")).toBe("off");
    expect(within(shell).getByTestId("identity-tool-state").textContent).toBe("Off");
    expect(shell.textContent).toContain("Running commands on the host.");
    expect(shell.textContent).toContain("It follows the profile. The profile leaves it off.");
    // A grant is said in its row.
    expect(rowOf(section, "workgraph").textContent).toContain("When an agent has it, it comes with a grant: the team's shared work.");
    // Names and plain words first: no row's text carries a family's id. The ids are under Details.
    for (const row of rows) expect(row.textContent).not.toMatch(/image_generation|workgraph|builtins|\bmob\b|\bcomms\b/);
    expect(within(section).getByTestId("identity-tools-details").textContent).toContain("image_generation");
  });

  it("mock: says a stored choice as stored, and never as on or off now", async () => {
    const of = family();
    of.buildAgent("scout");
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-stored", name: "scout", expected_spec_digest: answerOf(of, "meta/identity/get", { name: "scout" }).result.spec_digest,
      set: { tool_overrides: { families: { shell: "enable", memory: "disable" } } },
    });
    const view = await opened(of);
    const section = await showTools(view);
    // Enabled in the record, and the running agent does not have it: Off, with what its next build includes.
    const shell = rowOf(section, "shell");
    expect(within(shell).getByTestId("identity-tool-state").textContent).toBe("Off");
    expect(shell.textContent).toContain("Its next build includes it.");
    expect(shell.textContent).toContain("This agent's own choice: enable.");
    // Disabled in the record, and the running agent still has it: On, and the save took nothing back.
    const memory = rowOf(section, "memory");
    expect(within(memory).getByTestId("identity-tool-state").textContent).toBe("On");
    expect(memory.textContent).toContain("Its next build does not include it.");
    expect(memory.textContent).toContain("This agent's own choice: disable.");
    // The record the form holds carries the same choices, so the section is not closed over a disagreement.
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
  });

  it("mock: offers each family's choice as the gateway offers it, and none where nothing may be changed", async () => {
    const of = family();
    of.setToolGate("worker", ["memory"]);
    const view = await opened(of);
    const section = await showTools(view);
    // The standing notes of a section that may be changed.
    expect(within(section).getByTestId("identity-tools-notes").textContent).toContain("The shared profile is not changed here");
    // The section says once when an agent is built anew.
    expect(within(section).getByTestId("identity-tools-notes").textContent).toContain("An idle agent can pick up saved choices on its next run. Otherwise, choices wait for a later build. For example, the agent can reload when it wakes or is resumed, when it runs after a move to another profile or after being archived and unarchived, or when its gateway restarts.");
    // A family with nothing in its way: two choices, the stored one chosen.
    const pick = (id: string, value: string) => within(section).getByTestId(`identity-tool-choice:${id}:${value}`) as HTMLInputElement;
    expect(within(rowOf(section, "shell")).getAllByTestId(/^identity-tool-choice:shell:/).map((radio) => (radio as HTMLInputElement).value)).toEqual(["inherit", "enable"]);
    expect([pick("shell", "inherit").checked, pick("shell", "enable").checked]).toEqual([true, false]);
    expect([pick("shell", "inherit").disabled, pick("shell", "enable").disabled]).toEqual([false, false]);
    // The labels are words, not tokens.
    expect(rowOf(section, "shell").textContent).toContain("As the profile says");
    expect(rowOf(section, "shell").textContent).toContain("Enable for this agent");
    // No row has a choice that takes a family away from what the profile gives, whatever the script says of one.
    expect(within(section).queryByTestId(/^identity-tool-choice:[^:]+:disable$/)).toBeNull();
    expect(section.textContent).not.toMatch(/Disable for/);
    // Team management and shared work items: no enable, and the row says why; handing it back to the profile is offered.
    expect(pick("mob", "enable").disabled).toBe(true);
    expect(pick("mob", "inherit").disabled).toBe(false);
    expect(rowOf(section, "mob").textContent).toContain("It cannot be enabled here: it lets an agent create and connect other agents, which is more than a tool.");
    // A family of the profile's grant gate: no enable, with the gateway's reason in words.
    expect(pick("memory", "enable").disabled).toBe(true);
    expect(rowOf(section, "memory").textContent).toContain("It cannot be enabled here: it needs a grant that has not been given.");
    // Messaging has no choice at all, and says why.
    expect(within(section).queryByTestId("identity-tool-choice:comms:inherit")).toBeNull();
    expect(within(section).getByTestId("identity-tool-why:comms").textContent).toBe("It cannot be switched: every build includes it.");
    // No reset while the agent has no choice of its own.
    expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
    cleanup();
    // A section in which nothing may be changed has no choice, no reset and no note about choices.
    const refused = family();
    refused.setToolsCaller({ can_change: false });
    const closed = await showTools(await opened(refused));
    expect(closed.querySelectorAll("input, select, textarea, [role='radiogroup'], [role='switch'], [role='checkbox']")).toHaveLength(0);
    expect(within(closed).queryByTestId("identity-tools-reset")).toBeNull();
    expect(within(closed).queryByTestId("identity-tools-notes")).toBeNull();
  });

  it("mock: shows a family the profile's gate mounts closed as locked, and says at its choice alone that the team does not offer it", async () => {
    // The team offers the shell to no agent's enable, and the profile's tool grant gate names it: the scripted family
    // answers it on at the next build, locked by the gate, with "not offered" as the reason of the switch (the
    // gateway's answer as its source in this tree has it, and as a gateway built from this tree answered the same
    // read; the form itself was not run through one).
    const of = family();
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    of.setToolGate("worker", ["shell"]);
    const view = await opened(of);
    const section = await showTools(view);
    const row = rowOf(section, "shell");
    expect(row.getAttribute("data-mark")).toBe("locked");
    expect(within(row).getByTestId("identity-tool-state").textContent).toBe("Locked");
    expect(row.textContent).toContain("Locked: it needs a grant that has not been given. A choice made here does not lift it.");
    // Not said of the family as a whole: its next build has it. Said where an enable is not taken.
    expect(row.textContent).not.toContain("This team does not offer it.");
    const enable = within(row).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement;
    expect(enable.disabled).toBe(true);
    expect(enable.closest("label")!.textContent).toContain("It cannot be enabled here: this team does not offer it.");
    // The row has no choice that takes the family out, and following the profile stays offered.
    expect(within(row).queryByTestId("identity-tool-choice:shell:disable")).toBeNull();
    expect((within(row).getByTestId("identity-tool-choice:shell:inherit") as HTMLInputElement).disabled).toBe(false);
  });

  it("mock: says of the memory tools, where the host gives the profile's agents no memory of their own, that the host is the reason, and never that the team does not offer them", async () => {
    // The scripted family's answer for such a profile, as the gateway's source in this tree has it. NOT CONFIRMED
    // AGAINST A GATEWAY: the state of this row (a profile the team defines itself, with the memory tools off, whose
    // host answers that its agents get no memory of their own) is one only a host written in Rust can give, and
    // the gateway that was run takes no such answer at its start. Its other bound, a profile bound to a realm
    // profile, was run and agrees with the script for the three reads and the refused enable.
    const of = family();
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), memory: false });
    of.setMemoryBound("worker");
    const view = await opened(of);
    const row = rowOf(await showTools(view), "memory");
    // The hint tells the memory tools from the agent's own memory.
    expect(row.textContent).toContain("The memory tools: searching what was remembered. The agent's own memory is given by its host, not chosen here.");
    expect(row.textContent).toContain("Locked: the host does not give agents of this profile a memory of their own. A choice made here does not lift it.");
    const enable = within(row).getByTestId("identity-tool-choice:memory:enable") as HTMLInputElement;
    expect(enable.disabled).toBe(true);
    expect(enable.closest("label")!.textContent).toContain("It cannot be enabled here: the host does not give agents of this profile a memory of their own.");
    expect(row.textContent).not.toMatch(/team does not offer/i);
    cleanup();
    // The record already stores the enable: the next build has the memory tools, and the row says what stays withheld.
    const stored = family();
    stored.setProfileTools("worker", { ...stored.profileToolsOf("worker"), memory: false });
    answerOf(stored, "meta/identity/update", {
      request_id: "tools-field-memory-seed", name: "scout", expected_spec_digest: recordOf(stored).spec_digest,
      set: { tool_overrides: { families: { memory: "enable" } } },
    });
    stored.setMemoryBound("worker");
    const second = await opened(stored);
    const held = rowOf(await showTools(second), "memory");
    expect(held.getAttribute("data-mark")).toBe("not_running");
    expect(held.textContent).toContain("Its next build includes the memory tools. The agent's own memory stays withheld: the host does not give it to agents of this profile.");
    expect((within(held).getByTestId("identity-tool-choice:memory:enable") as HTMLInputElement).checked).toBe(true);
    expect(held.textContent).not.toMatch(/team does not offer/i);
  });

  it("mock: a save of something else sends nothing of tools", async () => {
    const of = family();
    const view = await opened(of);
    await showTools(view);
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the first" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the first"));
    expect(Object.keys(lastUpdate(of)!.params.set)).toEqual(["display_name"]);
    // And the notice says nothing of tools.
    expect(view.getByTestId("identity-notice").textContent).not.toContain("tools");
    // The record is not read again for a save that carried no tool choice: once, when the form opened.
    await act(async () => { await Promise.resolve(); });
    expect(recordReads(of)).toBe(1);
    expect(view.queryByTestId("identity-notice-saved")).toBeNull();
  });

  it("mock: saves a choice with the form, at the record's digest, and says the one sentence after it", async () => {
    const of = family();
    of.buildAgent("scout");
    const digest = recordOf(of).spec_digest;
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    // Chosen, and not saved: the row says so, and its state is still the agent's as it was read.
    expect((within(section).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    expect(within(section).getByTestId("identity-tool-unsaved:shell").textContent)
      .toBe("Not saved yet. Nothing changes until you save, and the state shown here is the agent's as it was read.");
    expect(within(rowOf(section, "shell")).getByTestId("identity-tool-state").textContent).toBe("Off");
    expect(updates(of)).toBe(0);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } }));
    // The whole value, at the digest of the record the form read.
    expect(lastUpdate(of)!.params).toMatchObject({ name: "scout", expected_spec_digest: digest, set: { tool_overrides: { families: { shell: "enable" } } } });
    expect(Object.keys(lastUpdate(of)!.params.set)).toEqual(["tool_overrides"]);
    // One fixed sentence, said once the record was read again and holds the choice; and no word that the tool is on now.
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(view.getByTestId("identity-notice").textContent).not.toMatch(/is on now|now on|enabled now/i);
  });

  it("mock: keeps what a person chose when the tools are read again, and sends the whole value", async () => {
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    choose(section, "schedule", "enable");
    const again = await readToolsAgain(view, of);
    expect((within(again).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    expect((within(again).getByTestId("identity-tool-choice:schedule:enable") as HTMLInputElement).checked).toBe(true);
    // A choice taken back is no choice.
    choose(again, "schedule", "inherit");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } }));
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { shell: "enable" } } });
  });

  it("mock: resets the agent's own choices to the profile's, saying first what goes back", async () => {
    const of = family();
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-reset-seed", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable", builtins: "disable" } } },
    });
    const view = await opened(of);
    const section = await showTools(view);
    expect((within(section).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    const reset = within(section).getByTestId("identity-tools-reset");
    expect(reset.textContent).toBe("Reset to profile defaults");
    // An ordinary reset: it is not said to go with a move.
    expect(within(section).queryByTestId("identity-tools-reset-with-move")).toBeNull();
    expect(within(section).getByTestId("identity-tools-reset-effects").textContent)
      .toContain("Shell goes back to the profile. The profile leaves it off: the agent's next build does not include it.");
    fireEvent.click(reset);
    // Nothing is sent by the reset: it is the form's until the form is saved.
    expect((within(section).getByTestId("identity-tool-choice:shell:inherit") as HTMLInputElement).checked).toBe(true);
    expect((within(section).getByTestId("identity-tool-choice:builtins:inherit") as HTMLInputElement).checked).toBe(true);
    expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
    expect(updates(of)).toBe(1);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect("tool_overrides" in recordOf(of)).toBe(false));
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: {} } });
    expect(await savedLines(view)).toEqual([SAVED]);
  });

  it("mock: says of a choice that only restates the profile that it does, and sends no save whose only content it is", async () => {
    const of = family();
    const view = await opened(of);
    const save = () => view.getByTestId("identity-review") as HTMLButtonElement;
    const section = await showTools(view);
    // The choice stays one a person can make, and its hint says what the host does with it.
    expect(rowOf(section, "memory").textContent).toContain("The profile already turns it on: the host keeps this choice as following the profile.");
    choose(section, "memory", "enable");
    choose(section, "builtins", "enable");
    // The save stays a button a person can press, as for a form that changed nothing: pressed, it is answered, and nothing is sent.
    expect(save().disabled).toBe(false);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain("Nothing is changed: the tool choices you made are what the profile already gives, so the agent keeps the choices it has.");
    expect(updates(of)).toBe(0);
    // The form is still open with the choices as the person made them.
    expect((within(view.getByTestId("identity-tools")).getByTestId("identity-tool-choice:memory:enable") as HTMLInputElement).checked).toBe(true);
    expect((within(view.getByTestId("identity-tools")).getByTestId("identity-tool-choice:builtins:enable") as HTMLInputElement).checked).toBe(true);
    expect(save().disabled).toBe(false);
    // With another change the form is sent, and the choice goes with it: the console drops nothing on its own judgment.
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the plain"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain", tool_overrides: { families: { builtins: "enable", memory: "enable" } } });
    // The scripted gateway stores none of it, and the form says so of each, by what the record holds: never that a build takes them.
    expect(await savedLines(view)).toEqual([`Saved. Built-in tools: ${NOT_STORED}`, `Memory: ${NOT_STORED}`]);
    expect(view.getByTestId("identity-notice").textContent).not.toContain("next build takes");
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: says of a choice the scripted gateway did not store, saved with another change, that it is not stored", async () => {
    // The profile turns the built-in tools on, and the gateway's answer does not say whether something locks them.
    // Where that is not known the console does not call an enable a restatement; the script does, and stores nothing of it.
    const of = family();
    lockNotSaidOf("builtins");
    const view = await opened(of);
    const section = await showTools(view);
    expect(rowOf(section, "builtins").textContent).toContain("Whether something locks it is not known.");
    expect(rowOf(section, "builtins").textContent).not.toContain("The profile already turns it on");
    choose(section, "builtins", "enable");
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the plain"));
    // The choice went with the save, and the record does not hold it.
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain", tool_overrides: { families: { builtins: "enable" } } });
    expect(await savedLines(view)).toEqual([`Saved. Built-in tools: ${NOT_STORED}`]);
    // The sentence that a build takes the choices is not said of a choice the record does not hold.
    expect(view.getByTestId("identity-notice").textContent).not.toContain("next build takes");
    expect(view.getByTestId("identity-notice").textContent).not.toMatch(/builtins/);
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: offers no disable under a lock; one a record holds is said, carried whole with another choice, and the one sentence is said because the record holds both", async () => {
    // A family of the profile's grant gate, which the profile leaves off: a disable takes it out with its gate, and
    // the script stores one. No form makes it: it is written past the form, as a record an earlier build wrote holds it.
    const of = family();
    of.setToolGate("worker", ["schedule"]);
    storePast(of, "tools-field-gated-disable", { families: { schedule: "disable" } });
    const view = await opened(of);
    const section = await showTools(view);
    // The row says what the record holds, has no choice that takes the family out, and offers to hand it back.
    const row = rowOf(section, "schedule");
    expect(row.textContent).toContain("This agent's own choice: disable.");
    expect(within(row).queryByTestId("identity-tool-choice:schedule:disable")).toBeNull();
    expect(within(row).getAllByTestId(/^identity-tool-choice:schedule:/).map((radio) => (radio as HTMLInputElement).checked)).toEqual([false, false]);
    expect((within(row).getByTestId("identity-tool-choice:schedule:inherit") as HTMLInputElement).disabled).toBe(false);
    // Another family is changed: the whole value goes with the save, the stored disable with it, untouched.
    choose(section, "shell", "enable");
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain", tool_overrides: { families: { schedule: "disable", shell: "enable" } } });
    expect(recordOf(of).tool_overrides).toEqual({ families: { schedule: "disable", shell: "enable" } });
  });

  it("mock: says of a save of which the record holds one choice and not another which is which", async () => {
    // An enable of a family the profile leaves off, beside an enable of one it turns on: the save carries both, and
    // the script stores the first and nothing of the second.
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    choose(section, "memory", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([
      "Saved. The agent's next build takes the choice for Shell. Tool changes alone leave current work running. An idle agent can pick up saved choices on its next run.",
      `Memory: ${NOT_STORED}`,
    ]);
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { memory: "enable", shell: "enable" } } });
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: affirms nothing of the tool choices where the record cannot be read after the save", async () => {
    const of = family();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    // The read of the record that follows the save is lost.
    of.scriptNext("meta/identity/get", { fail: "before" });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual(["Saved. Read the agent again to see which tool choices the record holds."]);
    // The read ended, by failing: the line that said the record is being read is gone.
    expect(view.queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(view.getByTestId("identity-notice").textContent).not.toContain("next build takes");
    // The save itself was made: the notice says so as for any change.
    expect(view.getByTestId("identity-notice").querySelector("[data-outcome='done']")).not.toBeNull();
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: says nothing of the tool choices before the record was read after the save", async () => {
    const of = family();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    expect(recordReads(of)).toBe(1);
    // The read of the record that follows the save is held open.
    let release = () => {};
    recordReadGate = new Promise<void>((resolve) => { release = resolve; });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The notice shows the change's own outcome, and nothing of tool choices: the record was not read yet.
    const notice = await view.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='done']")).not.toBeNull();
    expect(within(notice).queryByTestId("identity-notice-saved")).toBeNull();
    expect(notice.textContent).not.toContain("next build takes");
    expect(recordReads(of)).toBe(1);
    // It says that it is reading what the record holds, so a read that takes long is not silence.
    expect(within(notice).getByTestId("identity-notice-saved-reading").textContent).toBe("Reading what the agent's record now holds of the tool choices.");
    // The record read, it says the one sentence: one read of the record for it, of this agent.
    recordReadGate = null;
    await act(async () => { release(); });
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(view.queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(recordReads(of)).toBe(2);
    expect(of.calls.filter((call: { method: string }) => call.method === "meta/identity/get").at(-1)).toMatchObject({ params: { name: "scout" } });
  });

  it("mock: says of a stored choice the save took back that it is taken back, and that current work continues", async () => {
    // The agent's record holds a disable of a family its profile turns on (written past the form, as a record an
    // earlier build wrote holds it), and the agent is built without it.
    const of = family();
    storePast(of, "tools-field-held-disable-built", { families: { memory: "disable" } });
    of.buildAgent("scout");
    const view = await opened(of);
    const section = await showTools(view);
    expect(rowOf(section, "memory").textContent).toContain("This agent's own choice: disable.");
    expect(within(rowOf(section, "memory")).queryByTestId("identity-tool-choice:memory:disable")).toBeNull();
    // "Enable for this agent" is what the profile already gives. The scripted gateway stores none of it, and takes
    // the stored disable back with the save.
    choose(section, "memory", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([
      `Saved. Memory: the stored choice (disable) is taken back, so the agent's next build follows its profile for it. ${TOOL_TIMING} `
      + "The choice made now (enable) is what the profile already gives, and is not stored.",
    ]);
    // Not that the agent keeps following its profile (it had the disable), and not that the tool is on or off now.
    const notice = view.getByTestId("identity-notice");
    expect(notice.textContent).not.toMatch(/keeps following/);
    expect(notice.textContent).not.toMatch(/\b(is on now|now on|is off now|now off|at once)\b/i);
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { memory: "enable" } } });
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: does not call a stored choice the profile has come to give a choice made now", async () => {
    // The agent's record holds an enable; the shared profile is edited afterwards and gives the family itself.
    const of = family();
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-held-then-given", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), shell: true });
    const view = await opened(of);
    // The person changes another family and leaves that one as it is stored.
    choose(await showTools(view), "schedule", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The whole value went with the save, the stored enable with it. The scripted family carries a family written
    // as the record holds it, also where it has come to restate the profile: the record holds both, and the notice
    // says the one sentence. Nothing is called taken back, and nothing a choice made now.
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(view.getByTestId("identity-notice").textContent).not.toContain("The choice made now");
    expect(view.getByTestId("identity-notice").textContent).not.toContain("taken back");
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { schedule: "enable", shell: "enable" } } });
    expect(recordOf(of).tool_overrides).toEqual({ families: { schedule: "enable", shell: "enable" } });
  });

  it("mock: saves a choice for one tool of an agent whose record holds an enable the team no longer offers, and is not refused", async () => {
    // The record holds an enable of the shell; the team then stops offering the shell. The form sends the whole
    // value, the stored enable with it, untouched: the scripted family carries it and makes the other choice.
    const of = storing();
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    const view = await opened(of);
    const section = await showTools(view);
    // The row of the stored enable says what the record holds and that the team does not offer it.
    expect(rowOf(section, "shell").getAttribute("data-mark")).toBe("not_offered");
    choose(section, "schedule", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    // Nothing was refused at the stored enable, or anywhere: the save is made, and the notice says no refusal.
    expect(view.queryByTestId("identity-tool-error:shell")).toBeNull();
    expect(view.getByTestId("identity-notice").textContent).not.toContain("cannot be enabled");
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { schedule: "enable", shell: "enable" } } });
    expect(recordOf(of).tool_overrides).toEqual({ families: { schedule: "enable", shell: "enable" } });
  });

  it("mock: sends no save whose only content is a restating choice beside a stored choice the profile has come to give", async () => {
    // The record holds an enable of the shell; the profile is edited afterwards and gives the shell itself. The
    // person adds only a choice that restates the profile. The gateway would carry the stored choice and store
    // nothing of the new one: an update that changes nothing. The form does not send it, and says so.
    const of = storing();
    of.setProfileTools("worker", { ...of.profileToolsOf("worker"), shell: true });
    const view = await opened(of);
    const section = await showTools(view);
    expect(rowOf(section, "shell").textContent).toContain("This agent's own choice, as stored. The profile gives the same now.");
    choose(section, "memory", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain("Nothing is changed: the tool choices you made are what the profile already gives, so the agent keeps the choices it has.");
    expect(updates(of)).toBe(1);
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: names a choice handed back to the profile in the same save as a choice the scripted gateway did not store", async () => {
    // The record holds a disable (written past the form, as a record an earlier build wrote holds it). The person
    // hands it back to the profile and, beside it, enables a family the profile turns on.
    const of = family();
    storePast(of, "tools-field-held-disable", { families: { memory: "disable" } });
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "memory", "inherit");
    choose(section, "builtins", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([
      `Saved. Memory: the stored choice (disable) is taken back, so the agent's next build follows its profile for it. ${TOOL_TIMING}`,
      `Built-in tools: ${NOT_STORED}`,
    ]);
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { builtins: "enable" } } });
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: affirms nothing of the tool choices where the record read after the save is not the one the save made", async () => {
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    choose(section, "memory", "enable");
    // The read of the record that follows the save is held open, and another writer changes the agent meanwhile:
    // it takes the stored enable back.
    let release = () => {};
    recordReadGate = new Promise<void>((resolve) => { release = resolve; });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } }));
    await view.findByTestId("identity-notice-saved-reading");
    answerOf(of, "meta/identity/update", { request_id: "tools-field-other-writer", name: "scout", expected_spec_digest: recordOf(of).spec_digest, set: { tool_overrides: {} } });
    expect("tool_overrides" in recordOf(of)).toBe(false);
    recordReadGate = null;
    await act(async () => { release(); });
    // The record now read is another revision than the save's outcome names. What it holds is not said as this
    // save's doing: not "Shell: not stored, because it is what the profile already gives", a cause the console did not read.
    expect(await savedLines(view)).toEqual([NOT_COMPARED]);
    expect(view.getByTestId("identity-notice").textContent).not.toContain("not stored");
    expect(view.getByTestId("identity-notice").textContent).not.toContain("next build takes");
  });

  it("mock: says nothing of the tool choices, and reads no record for them, while a change of them waits for a person's decision", async () => {
    const of = family();
    of.setToolsChange("require_approval");
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='pending_decision']")).not.toBeNull();
    await act(async () => { await Promise.resolve(); });
    // Nothing is stored until a person decides: nothing is said of the choices, and the record is not read for them.
    expect(within(notice).queryByTestId("identity-notice-saved")).toBeNull();
    expect(recordReads(of)).toBe(1);
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: says of a change of tool choices that was approved and then refused when the scripted gateway carried it out that it was, and that nothing was changed", async () => {
    // As a gateway built from this tree answered the same requests (the form itself was not run through one): the team stopped
    // offering the family between the ask and the decision, and the approved enable ended refused, with nothing stored.
    const of = family();
    of.setToolsChange("require_approval");
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const waiting = await view.findByTestId("identity-notice");
    expect(waiting.querySelector("[data-outcome='pending_decision']")).not.toBeNull();
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    expect(of.decide(of.decisionStatuses()[0].decision_id)).toBe(true);
    // The page reads its waiting requests again, and the notice says what became of this one.
    await act(async () => { await pageChanges!.refreshPending(); });
    await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='refused_when_carried_out']")).not.toBeNull());
    const ended = view.getByTestId("identity-notice");
    expect(ended.getAttribute("role")).toBe("alert");
    expect(ended.textContent).toContain("This change was approved, and then refused when it was carried out");
    expect(ended.textContent).toContain("Nothing was changed.");
    // The notice of a request that only stopped waiting (its line is about the roster) is not shown in its place, and
    // the change is not said to be saved or to reach a next build.
    expect(ended.textContent).not.toContain("The roster shows the team as it is now");
    expect(ended.textContent).not.toMatch(/Saved|next build|decision_closed|execution_refused/);
    // The gateway's own words are under Details.
    expect(within(ended).getByTestId("identity-refusal-details").textContent).toContain("The approved change was refused when it was carried out (unsupported).");
    expect("tool_overrides" in recordOf(of)).toBe(false);
    cleanup();
    // Approved and carried out: the notice says only that the request waits no longer, as before.
    const made = family();
    made.setToolsChange("require_approval");
    const second = await opened(made);
    choose(await showTools(second), "shell", "enable");
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    await second.findByTestId("identity-notice");
    expect(made.decide(made.decisionStatuses()[0].decision_id)).toBe(true);
    await act(async () => { await pageChanges!.refreshPending(); });
    await waitFor(() => expect(second.getByTestId("identity-notice").querySelector("[data-outcome='done']")?.textContent).toContain("is updated"));
    expect(second.getByTestId("identity-notice").textContent).not.toContain("refused");
    expect(recordOf(made).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: still says that a change of tool choices waits for a person's decision where the same request, sent again after its answer was lost, is refused because the team has changed", async () => {
    // The scripted gateway answers the request that is sent again with the gateway's present answer: it judges a
    // request that is sent again anew before it compares it with the one it holds, so the request is refused for
    // the family while its operation still waits. The form reads the operation, and says what the operation says;
    // it says the same where a request sent again answers the held state itself.
    const of = family();
    of.setToolsChange("require_approval");
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    // The save is held for a person, and its answer is lost: the form knows of no decision.
    of.scriptNext("meta/identity/update", { fail: "after" });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='failed']")).not.toBeNull());
    expect(of.decisionStatuses()).toHaveLength(1);
    expect(pageChanges!.pending).toEqual([]);
    // The team stops offering the shell, and the person tries again: the same request under the same id.
    of.setToolsOffered(of.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    fireEvent.click(view.getByTestId("identity-retry"));
    await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='pending_decision']")).not.toBeNull());
    const sent = of.calls.filter((call: { method: string }) => call.method === "meta/identity/update") as { params: { request_id: string } }[];
    expect(sent).toHaveLength(2);
    expect(sent[1].params.request_id).toBe(sent[0].params.request_id);
    // The request sent again was refused, and the form does not say the refusal: the request waits, and that is
    // what it says, with the way to withdraw it. Nothing says that nothing was changed for good, or that the tool
    // cannot be enabled, beside a decision that is still open.
    const notice = view.getByTestId("identity-notice");
    expect(notice.textContent).toContain("This change is waiting for approval");
    expect(notice.textContent).toContain("Nothing has changed yet.");
    expect(within(notice).getByTestId("identity-withdraw")).not.toBeNull();
    expect(view.queryByTestId("identity-tools-error")).toBeNull();
    expect(view.queryByTestId("identity-tool-error:shell")).toBeNull();
    expect(view.container.textContent).not.toContain("Nothing was changed");
    // The page lists the request as waiting, once: one decision is open, and nothing is stored.
    expect(pageChanges!.pending).toHaveLength(1);
    expect(of.decisionStatuses()).toHaveLength(1);
    expect(recordOf(of).open_operations).toHaveLength(1);
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: says that a change of tool choices was saved where the same request, sent again after its answer was lost, is refused although the change was made", async () => {
    // The first try is carried out and its answer lost. The request sent again is refused (scripted: what a gateway
    // answers a request that was carried out and is sent again after the team changed was not seen). The refusal's
    // sentence would end "Nothing was changed.", and the change was made: the form reads the operation, which says so.
    const of = family();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    of.scriptNext("meta/identity/update", { fail: "after" });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='failed']")).not.toBeNull());
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
    of.scriptNext("meta/identity/update", { refuse: { kind: "unsupported", field: "set.tool_overrides.families.shell", feature: "tool_family_not_offered_by_host" } });
    fireEvent.click(view.getByTestId("identity-retry"));
    // The notice says that the change was made, and of the tool choices what the record then holds.
    expect(await savedLines(view)).toEqual([SAVED]);
    const notice = view.getByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='done']")).not.toBeNull();
    // The refusal of the request sent again is said nowhere: not at the tool, not at the section, not in the notice.
    expect(view.queryByTestId("identity-tools-error")).toBeNull();
    expect(view.queryByTestId("identity-tool-error:shell")).toBeNull();
    expect(view.container.textContent).not.toContain("Nothing was changed");
    expect(updates(of)).toBe(2);
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: says of a change of tool choices that waited for a person's decision what became of it where the decision ended without the change: rejected, left undecided until its deadline, or withdrawn elsewhere", async () => {
    // What the scripted gateway answers the read of each such operation is what a gateway built from this tree
    // answered (the form itself was not run through one): the closed decision, with its state.
    let clock = 1_762_000_000_000;
    /** A form whose save of an enable of the shell waits for a person's decision. */
    const waiting = async () => {
      clock = 1_762_000_000_000;
      const of = createScriptedIdentityFamily({ now: () => clock });
      of.seed({ name: "scout", display_name: "Scout", profile: "worker" });
      of.setToolsChange("require_approval");
      const view = await opened(of);
      choose(await showTools(view), "shell", "enable");
      submitAgentEdit(view.getByTestId("identity-edit:scout"));
      await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='pending_decision']")).not.toBeNull());
      return { of, view };
    };
    /** The notice once the page has read its waiting requests again. */
    const ended = async (view: ReturnType<typeof render>, outcome: string) => {
      await act(async () => { await pageChanges!.refreshPending(); });
      await waitFor(() => expect(view.getByTestId("identity-notice").querySelector(`[data-outcome='${outcome}']`)).not.toBeNull());
      const notice = view.getByTestId("identity-notice");
      // Whatever became of it, it is not said to be saved or to reach a next build, and the notice of a request that
      // only stopped waiting (its line is about the roster) is not shown in its place.
      expect(notice.textContent).not.toMatch(/Saved|next build|The roster shows the team as it is now|decision_closed/);
      return notice;
    };
    // Rejected by the person who decides it.
    const rejected = await waiting();
    expect(rejected.of.decide(rejected.of.decisionStatuses()[0].decision_id, false)).toBe(true);
    const refusedBy = await ended(rejected.view, "rejected");
    expect(refusedBy.textContent).toContain("This change was declined");
    expect(refusedBy.textContent).toContain("Nothing was changed.");
    expect(within(refusedBy).getByTestId("identity-refusal-details").textContent).toContain("The change was rejected by the person who decides it.");
    expect("tool_overrides" in recordOf(rejected.of)).toBe(false);
    cleanup();
    // Nobody decided it before its deadline.
    const late = await waiting();
    clock = Number(late.of.decisionStatuses()[0].deadline_at_ms);
    const expired = await ended(late.view, "expired");
    expect(expired.textContent).toContain("Nobody approved or declined this change before its deadline");
    expect(expired.textContent).toContain("Nothing was changed. Ask again if the change is still wanted.");
    expect(within(expired).getByTestId("identity-refusal-details").textContent).toContain("Nobody decided the change before its deadline: ask again.");
    expect("tool_overrides" in recordOf(late.of)).toBe(false);
    expect("open_operations" in recordOf(late.of)).toBe(false);
    cleanup();
    // Withdrawn, and not from this notice (from the page's list of waiting requests, or another window).
    const elsewhere = await waiting();
    answerOf(elsewhere.of, "meta/identity/withdraw", { request_id: (lastUpdate(elsewhere.of) as unknown as { params: { request_id: string } }).params.request_id });
    const withdrawn = await ended(elsewhere.view, "withdrawn");
    expect(withdrawn.textContent).toContain("The request is withdrawn");
    expect(withdrawn.textContent).toContain("Nothing changed.");
    expect("tool_overrides" in recordOf(elsewhere.of)).toBe(false);
  });

  it("mock: says where the scripted gateway refuses a save that carried only such a choice all the same", async () => {
    const of = family();
    lockNotSaidOf("builtins");
    const view = await opened(of);
    const section = await showTools(view);
    // Where the answer does not say whether something locks a family, the console does not call a choice for it a
    // restatement; the script does, and refuses the save as one that changes nothing.
    choose(section, "builtins", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    await waitFor(() => expect(updates(of)).toBe(1));
    expect(notice.textContent).toContain("Nothing was changed: the tool choices you made are what the profile already gives, so the agent keeps the choices it has.");
    expect(notice.textContent).not.toMatch(/invalid_request|empty/);
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("keeps a refusal visible when the gateway stops listing the affected family", async () => {
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    of.scriptNext("meta/identity/update", { refuse: { kind: "unsupported", field: "set.tool_overrides.families.shell", feature: "tool_family_grant_required" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await within(section).findByTestId("identity-tool-error:shell");
    toolsAnswerAs = answer => ({
      ...answer,
      units: (answer.units as { id: string }[]).filter(unit => unit.id !== "shell"),
    });
    await readToolsAgain(view, of);
    expect(within(section).queryByTestId("identity-tool:shell")).toBeNull();
    expect(within(section).getByTestId("identity-tools-error").textContent).toContain("Shell: This tool needs a grant");
  });

  it("mock: shows a refusal of one family at that family's row, and of the tool choices at the section", async () => {
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    // The scripted gateway refuses the next save at the family's field.
    of.scriptNext("meta/identity/update", { refuse: { kind: "unsupported", field: "set.tool_overrides.families.shell", feature: "tool_family_grant_required" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const rowError = await within(view.getByTestId("identity-tools")).findByTestId("identity-tool-error:shell");
    expect(rowError.textContent).toBe("This tool needs a grant that has not been given, and a choice made here gives none. Nothing was changed.");
    expect(rowOf(view.getByTestId("identity-tools"), "shell").getAttribute("data-invalid")).toBe("true");
    // At that row and at no other.
    expect(within(view.getByTestId("identity-tools")).getAllByTestId(/^identity-tool-error:/)).toHaveLength(1);
    // The tools read again and the read lost: the rows are gone, and the refusal stays, at the section's head, with
    // the family's plain name.
    of.scriptNext("meta/identity/tools", { fail: "before" });
    await readToolsAgain(view, of);
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-error").textContent)
      .toBe("Shell: This tool needs a grant that has not been given, and a choice made here gives none. Nothing was changed.");
    await readToolsAgain(view, of);
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-error")).toBeNull();
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tool-error:shell")).toBeTruthy();
    expect(rowOf(view.getByTestId("identity-tools"), "memory").getAttribute("data-invalid")).toBeNull();
    // The refusal is at its row, not in the form's notice, and the form stays open.
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect((within(view.getByTestId("identity-tools")).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    // A refusal of the tool choices as a whole shows at the section's head, and takes the row's place.
    of.scriptNext("meta/identity/update", { refuse: { kind: "unsupported", field: "set.tool_overrides", feature: "tool_overrides_of_a_placed_agent" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const sectionError = await within(view.getByTestId("identity-tools")).findByTestId("identity-tools-error");
    expect(sectionError.textContent).toBe("This agent is placed by its host's configuration (on another host or an outside runtime). Tool choices are not kept for such an agent. Nothing was changed.");
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tool-error:shell")).toBeNull();
    // Making another choice takes the refusal away: it was of the save before.
    choose(view.getByTestId("identity-tools"), "shell", "inherit");
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-error")).toBeNull();
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: says a refusal that names no field of the tool choices in the form's own notice, in the console's words", async () => {
    // A class the host's rules deny, met at the save (the read allowed the change).
    const of = family();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    of.setToolsChange("deny");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain("The host's rules do not allow these tool choices. Nothing was changed.");
    expect(notice.textContent).not.toMatch(/asking again/);
    expect(notice.textContent).not.toMatch(/change_denied/);
    expect("tool_overrides" in recordOf(of)).toBe(false);
    cleanup();
    // The console's own refusal of the caller, met at the save: a right this person had when the section was read
    // and has no longer. It is said at the Tools field, where the choice was made, with the gateway's own words under
    // Details, and not in a notice under the form.
    const refused = family();
    const second = await opened(refused);
    choose(await showTools(second), "shell", "enable");
    refused.setToolsCaller({ can_change: false });
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    const said = await second.findByTestId("identity-tools-error");
    expect(said.textContent).toBe("You may not change this agent's tools. Nothing was changed. Only someone the host's access settings allow to change them can.");
    expect(second.getByTestId("identity-tools-error-details").textContent).toContain("access denied: agent.tool_grants.manage");
    expect(second.queryByTestId("identity-notice")).toBeNull();
    expect("tool_overrides" in recordOf(refused)).toBe(false);
  });

  it("mock: does not lose in silence a choice that can no longer be saved", async () => {
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    // Another surface changes the agent, and the tools are read again: the section is read-only now.
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-under-form", name: "scout", expected_spec_digest: recordOf(of).spec_digest, set: { display_name: "Scout the second" },
    });
    const before = updates(of);
    fireEvent.click(within(section).getByTestId("identity-tools-reread"));
    await waitFor(() => expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-state")).not.toBeNull());
    // The row shows no choice now. It names the one the form holds, and says that it cannot be saved and why: not
    // that it waits for a save.
    const held = within(view.getByTestId("identity-tools")).getByTestId("identity-tool-unsaved:shell");
    expect(held.textContent).toBe(
      "The choice made in this form (enable) cannot be saved. The agent's record and its tools were not read at the same revision of the agent. Nothing is changed until they are: read the agent again.",
    );
    expect(view.getByTestId("identity-tools").textContent).not.toMatch(/Not saved yet|until you save/);
    // Beside the offer to read the agent again, in a line a person sees: what that drops.
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-reload-says").textContent)
      .toBe("Reading the agent again replaces what you changed in this form, your tool choices included, with what the agent's record holds.");
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-reload-agent").getAttribute("title")).toBeNull();
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain("The tool choices made in this form are not saved. The agent's record and its tools were not read at the same revision of the agent.");
    // Nothing was sent: not the tool choices, and not the rest of the form without them.
    expect(updates(of)).toBe(before);
    // Reading the agent again takes the record as it is now: the choice made against the record before is gone with it.
    fireEvent.click(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-reload-agent"));
    await waitFor(() => expect((view.getByTestId("identity-field:display_name") as HTMLInputElement).value).toBe("Scout the second"));
    const again = await showTools(view);
    expect(within(again).queryByTestId("identity-tools-state")).toBeNull();
    expect((within(again).getByTestId("identity-tool-choice:shell:inherit") as HTMLInputElement).checked).toBe(true);
    expect(within(again).queryByTestId("identity-tool-unsaved:shell")).toBeNull();
  });

  it("mock: lets a person drop choices the section can no longer send, and then saves the rest of the form", async () => {
    const of = family();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    // While the section may be changed it says nothing of choices held back.
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-held-back")).toBeNull();
    // Read again, the gateway no longer lets the caller change tool choices: the section is read-only, and the form holds the choice still.
    of.setToolsCaller({ can_change: false });
    const section = await readToolsAgain(view, of);
    expect(within(section).getByTestId("identity-tools-held-back").textContent).toContain("This form holds tool choices that cannot be sent from this section as it is now.");
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect((await view.findByTestId("identity-notice")).textContent).toContain("The tool choices made in this form are not saved. You can see this agent's tools but not change them. Only someone the host's access settings allow to change this agent's tools can.");
    expect(updates(of)).toBe(0);
    // Dropped by the person, the form holds what the record holds of tools, and the other change is saved without them.
    fireEvent.click(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-drop"));
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-held-back")).toBeNull();
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tool-unsaved:shell")).toBeNull();
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the plain"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain" });
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: does not drop a choice where the tools are not read at the moment of the save", async () => {
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    // The tools are read again and the call is lost: the section has nothing to judge the choice in.
    of.scriptNext("meta/identity/tools", { fail: "before" });
    await readToolsAgain(view, of);
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-unread")).toBeTruthy();
    // Saved with another change, the form says that the tool choices are not saved, and sends nothing: not the
    // other change without them either.
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the first" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain("The tool choices made in this form are not saved: the agent's tools are not read at the moment. Read the tools again, then save.");
    expect(updates(of)).toBe(0);
    // Read again and answered, the choice is still the form's, and the save carries both.
    await readToolsAgain(view, of);
    expect((within(view.getByTestId("identity-tools")).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } }));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the first", tool_overrides: { families: { shell: "enable" } } });
  });

  it("mock: does not save a choice while the tools are being read again", async () => {
    const of = family();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    // The tools are read again, and the read is under way: there is no section to judge the choice in.
    let release = () => {};
    toolsReadGate = new Promise<void>((resolve) => { release = resolve; });
    fireEvent.click(view.getByTestId("identity-tools-reread"));
    await waitFor(() => expect(view.queryByTestId("identity-tools-loading")).not.toBeNull());
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the first" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect((await view.findByTestId("identity-notice")).textContent)
      .toContain("The tool choices made in this form are not saved: the agent's tools are not read at the moment. Read the tools again, then save.");
    expect(updates(of)).toBe(0);
    // The read comes back: the choice is the form's still, and the save carries it.
    await act(async () => { release(); });
    await settled(view);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } }));
  });

  // THE MOVE CASE (a change of the agent's profile in this form), over the mock. The rule these rows act out is the
  // gateway's as its reference states it: a move that names no tool choice keeps the stored choices as they are; a
  // move that names them is judged on the profile the agent moves to. The scripted family does both. None of it has
  // been seen through a gateway.
  it("mock: shows the agent's tools as they would stand on the profile the form names, once that is another than the record's", async () => {
    const of = family();
    of.setProfileTools("reviewer", { ...of.profileToolsOf("reviewer"), shell: true });
    const view = await opened(of);
    await showTools(view);
    expect(toolsCalls(of).map((call: { params: unknown }) => call.params)).toEqual([{ name: "scout" }]);
    expect(view.queryByTestId("identity-tools-move-note")).toBeNull();
    // Another profile in the form: the section is that profile's view of the agent, closed until it is opened.
    chooseMove(view, "reviewer");
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    const moved = await showTools(view);
    expect(toolsCalls(of).map((call: { params: unknown }) => call.params)).toEqual([{ name: "scout" }, { name: "scout", profile: "reviewer" }]);
    expect(within(moved).getByTestId("identity-tools-move-note").textContent)
      .toBe("These rows show what the agent's next build would include on the profile chosen in this form, once the form is saved. What the agent has now and what is stored for it are as they are.");
    // The rows are the new profile's: it turns the shell on, where the agent's own profile leaves it off.
    expect(rowOf(moved, "shell").textContent).toContain("It follows the profile. The profile turns it on.");
    expect(within(moved).getByTestId("identity-tools-details").textContent).toContain("reviewer");
    // Back on the record's own profile: a section of its own again, closed, and read for the agent alone.
    chooseMove(view, "worker");
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    const back = await showTools(view);
    expect(toolsCalls(of).at(-1)).toMatchObject({ params: { name: "scout" } });
    expect((toolsCalls(of).at(-1) as { params: Record<string, unknown> }).params.profile).toBeUndefined();
    expect(within(back).queryByTestId("identity-tools-move-note")).toBeNull();
    expect(rowOf(back, "shell").textContent).toContain("It follows the profile. The profile leaves it off.");
    // A profile named again without the other having been opened: what was read on the earlier choosing is not shown
    // as if it were read now. The section is closed, and the form judges in what a person sees.
    const calls = toolsCalls(of).length;
    chooseMove(view, "reviewer");
    chooseMove(view, "worker");
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    expect(view.getByTestId("identity-tools-open")).toBeTruthy();
    expect(toolsCalls(of)).toHaveLength(calls);
    choose(await showTools(view), "shell", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } }));
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { shell: "enable" } } });
  });

  it("mock: drops tool choices made before the profile was changed in the form, and says so", async () => {
    const of = family();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    chooseMove(view, "reviewer");
    // The choice was made on the rows of the agent's own profile: it is not carried to another, and that is said.
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-dropped").textContent)
      .toBe("The tool choices made before the profile was changed are dropped. Choose again on the profile chosen now.");
    const section = await showTools(view);
    expect((within(section).getByTestId("identity-tool-choice:shell:inherit") as HTMLInputElement).checked).toBe(true);
    expect(within(section).queryByTestId("identity-tool-unsaved:shell")).toBeNull();
    // Saved, the move goes alone: nothing of the dropped choice is sent.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").profile).toBe("reviewer"));
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer" });
    expect("tool_overrides" in recordOf(of)).toBe(false);
    cleanup();
    // A profile changed with no choice made drops nothing and says nothing.
    const plain = family();
    const second = await opened(plain);
    await showTools(second);
    chooseMove(second, "reviewer");
    expect(within(second.getByTestId("identity-tools")).queryByTestId("identity-tools-dropped")).toBeNull();
    // A choice made after a drop takes the line away: it was of the choices before.
    choose(await showTools(second), "shell", "enable");
    chooseMove(second, "worker");
    expect(within(second.getByTestId("identity-tools")).getByTestId("identity-tools-dropped")).toBeTruthy();
    choose(await showTools(second), "schedule", "enable");
    expect(within(second.getByTestId("identity-tools")).queryByTestId("identity-tools-dropped")).toBeNull();
    cleanup();
    // Reading the agent again takes the record as it is and the form with it: the line of an earlier drop is gone.
    const reread = family();
    const third = await opened(reread);
    choose(await showTools(third), "shell", "enable");
    chooseMove(third, "reviewer");
    expect(within(third.getByTestId("identity-tools")).getByTestId("identity-tools-dropped")).toBeTruthy();
    answerOf(reread, "meta/identity/update", { request_id: "tools-field-drop-reread", name: "scout", expected_spec_digest: recordOf(reread).spec_digest, set: { display_name: "Scout the second" } });
    submitAgentEdit(third.getByTestId("identity-edit:scout"));
    fireEvent.click(await third.findByTestId("identity-reload"));
    await waitFor(() => expect((third.getByTestId("identity-field:display_name") as HTMLInputElement).value).toBe("Scout the second"));
    expect(within(third.getByTestId("identity-tools")).queryByTestId("identity-tools-dropped")).toBeNull();
    expect((third.getByTestId("identity-profile:worker") as HTMLInputElement).checked).toBe(true);
  });

  it("mock: saves a move and tool choices made on the new profile's rows in one save, and says what the record then holds", async () => {
    const of = family();
    const view = await opened(of);
    chooseMove(view, "reviewer");
    choose(await showTools(view), "shell", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    // One update carries both; the scripted family judges the choices on the profile the agent moves to.
    expect(updates(of)).toBe(1);
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    expect(of.agents.get("scout").profile).toBe("reviewer");
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: says by the record what a move with tool choices left stored, where the new profile already gives a stored choice", async () => {
    // The agent's record holds an enable of the shell; the profile it moves to turns the shell on itself.
    const of = family();
    of.setProfileTools("reviewer", { ...of.profileToolsOf("reviewer"), shell: true });
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-move-held", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    const section = await showTools(view);
    // The stored choice is shown as stored, on the new profile's row.
    expect(rowOf(section, "shell").textContent).toContain("This agent's own choice: enable.");
    choose(section, "schedule", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([
      `Saved. The agent's next build takes the choice for Schedules. ${TOOL_TIMING}`,
      `Shell: the stored choice (enable) is taken back, so the agent's next build follows its profile for it. `
      + "It is what the profile gives now, and is no longer stored.",
    ]);
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: { schedule: "enable", shell: "enable" } } });
    expect(recordOf(of).tool_overrides).toEqual({ families: { schedule: "enable" } });
  });

  it("mock: a move that names no tool choice keeps the agent's stored choices, and says so by the record", async () => {
    const of = family();
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-move-kept", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { memory: "disable", shell: "enable" } } },
    });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The move is sent alone. The form reads the record once more and says what it holds of the stored choices.
    expect(await savedLines(view)).toEqual([
      "Saved. This agent's own tool choices are kept through the move: Memory (disable) and Shell (enable). "
      + "Open the agent's tools to see what its next build includes on the new profile.",
    ]);
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer" });
    expect(view.getByTestId("identity-notice").textContent).not.toMatch(/\b(is on|is off|now has)\b/i);
    expect(recordOf(of).tool_overrides).toEqual({ families: { memory: "disable", shell: "enable" } });
    expect(of.agents.get("scout").profile).toBe("reviewer");
    cleanup();
    // An agent that stores no choice: the move says nothing of tools, and the record is not read for them.
    const plain = family();
    const second = await opened(plain);
    chooseMove(second, "reviewer");
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(plain.agents.get("scout").profile).toBe("reviewer"));
    await act(async () => { await Promise.resolve(); });
    expect(second.queryByTestId("identity-notice-saved")).toBeNull();
    expect(second.queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(recordReads(plain)).toBe(1);
    cleanup();
    // A save that is no move, of an agent that stores a choice: nothing is said of the stored choices either.
    const stays = family();
    answerOf(stays, "meta/identity/update", {
      request_id: "tools-field-no-move", name: "scout", expected_spec_digest: recordOf(stays).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    const third = await opened(stays);
    const before = recordReads(stays);
    fireEvent.change(third.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(third.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(stays.agents.get("scout").display_name).toBe("Scout the plain"));
    await act(async () => { await Promise.resolve(); });
    expect(third.queryByTestId("identity-notice-saved")).toBeNull();
    expect(recordReads(stays)).toBe(before);
  });

  it("mock: affirms nothing of the stored choices after a move where the record then read is not the move's", async () => {
    const of = family();
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-move-other", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    let release = () => {};
    recordReadGate = new Promise<void>((resolve) => { release = resolve; });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await view.findByTestId("identity-notice-saved-reading");
    // While the record is read nothing is said of the stored choices: not that they are kept either.
    expect(view.queryByTestId("identity-notice-saved")).toBeNull();
    // Another writer changes the agent between the move and the read (its display name: the stored choices are as
    // they were). The record then read is another revision than the move's outcome names: it is compared with nothing.
    answerOf(of, "meta/identity/update", { request_id: "tools-field-move-writer", name: "scout", expected_spec_digest: recordOf(of).spec_digest, set: { display_name: "Scout the second" } });
    recordReadGate = null;
    await act(async () => { release(); });
    expect(await savedLines(view)).toEqual([NOT_COMPARED]);
    expect(view.getByTestId("identity-notice").textContent).not.toContain("are kept");
  });

  it("mock: says of a move refused over the agent's stored tool choices that they are the reason, before the save and after it", async () => {
    // The agent stores an enable of the shell; the host's rules deny tool choices. A move that names no tool choice
    // would carry the stored one onto the new profile: the scripted gateway refuses it as a change of tools, with no
    // field (the gateway's rule as its source in this tree has it; a gateway built from this tree answered such a
    // move and its plan with this refusal; the form itself was not run through one).
    const of = family();
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-move-denied", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    of.setToolsChange("deny");
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // Before the save, at the profile: the plan of the move is refused, and the line says why and what makes it possible.
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(view.container.textContent).toContain(CARRIED_DENIED);
    expect(view.container.textContent).not.toContain("asking again changes nothing");
    // Saved all the same, the notice says the same; nothing was moved and the stored choice is as it was.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(CARRIED_DENIED);
    expect(notice.textContent).not.toContain("The host's rules do not allow you this change.");
    expect(of.agents.get("scout").profile).toBe("worker");
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer" });
    cleanup();
    // An agent that stores no choice, refused for another class: the form's own sentence for that kind, as before.
    const plain = family();
    plain.setProfileChange("reviewer", "deny");
    const second = await opened(plain);
    chooseMove(second, "reviewer");
    await waitFor(() => expect(second.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(second.container.textContent).toContain("The host's rules do not allow you this change. It was not made, and asking again changes nothing.");
    expect(second.container.textContent).not.toContain("tool choices of its own");
    cleanup();
    // The same refusal of the plan of a move of an agent that stores NO choice (scripted: the family gives it for no
    // such agent) is not said of stored tool choices: there are none.
    const none = family();
    none.scriptNext("meta/identity/plan", { refuse: { kind: "change_denied", change: "tools" } });
    const third = await opened(none);
    chooseMove(third, "reviewer");
    await waitFor(() => expect(third.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(third.container.textContent).not.toContain("tool choices of its own");
    // Nor of tool choices of the form's own: the form holds none. It is said as the refusal's kind says it.
    expect(third.container.textContent).toContain("The host's rules do not allow you this change. It was not made, and asking again changes nothing.");
    expect(third.container.textContent).not.toContain("do not allow tool choices");
  });

  it("mock: a move over stored tool choices waits for a decision where the host's rules have a change of tools decided", async () => {
    const of = family();
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-move-held", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    of.setToolsChange("require_approval");
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // The line beside the profile says that a person decides, before the save.
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("require_approval"));
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='pending_decision']")).not.toBeNull();
    // Nothing is moved until a person decides, and nothing is said of the stored choices as kept.
    await act(async () => { await Promise.resolve(); });
    expect(of.agents.get("scout").profile).toBe("worker");
    expect(view.queryByTestId("identity-notice-saved")).toBeNull();
  });

  /** A family whose agent "scout" (of the profile "worker") stores an enable of the shell. */
  const storing = () => {
    const of = family();
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-reset-move-seed", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    return of;
  };

  // The tool choices go with a save only when the person changed one. The gateway asks the caller's standing for a
  // change of tools whenever the member is named, also where every family is as the record holds it, and under a move
  // it judges a named set on the new profile while a move that names none carries the stored set. So a save that
  // changes no tool choice leaves the member out, and a save that changes one sends the whole value.
  it("mock: an edit of another field of an agent that stores tool choices sends no member of them, also from a caller the console takes no tool choices from", async () => {
    const of = storing();
    const view = await opened(of);
    // The section is read and shows the stored choice; nothing is touched in it.
    const section = await showTools(view);
    expect((within(section).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the first" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the first"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the first" });
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
    cleanup();
    // A caller the console takes no tool choices from: the same edit names no tool choice, and is made.
    const closed = storing();
    closed.setToolsCaller({ can_change: false });
    const second = await opened(closed);
    await showTools(second);
    fireEvent.change(second.getByTestId("identity-field:display_name"), { target: { value: "Scout the second" } });
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(closed.agents.get("scout").display_name).toBe("Scout the second"));
    expect(lastUpdate(closed)!.params.set).toEqual({ display_name: "Scout the second" });
    expect(second.queryByTestId("identity-notice")?.textContent ?? "").not.toContain("may not change this agent's tools");
  });

  it("mock: a move of an agent that stores tool choices, with no tool choice touched, sends no member, and its plan is asked without one", async () => {
    const of = storing();
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // The section of the agent on the new profile is read; nothing is touched in it.
    await showTools(view);
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    expect(plans(of).every((plan) => !("tool_overrides" in plan.params.set))).toBe(true);
    expect(view.queryByTestId("identity-profile-plan-covers")).toBeNull();
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the moved" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").profile).toBe("reviewer"));
    // The move and the other change, and no member of tool choices: the stored set is carried as it is.
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the moved", profile: "reviewer" });
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: one tool choice changed sends the whole value, the untouched stored choices with it", async () => {
    const of = storing();
    const view = await opened(of);
    choose(await showTools(view), "schedule", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    // The whole value: the choice made now and the one the record held, which the person did not touch.
    expect(lastUpdate(of)!.params.set).toEqual({ tool_overrides: { families: { schedule: "enable", shell: "enable" } } });
    expect(recordOf(of).tool_overrides).toEqual({ families: { schedule: "enable", shell: "enable" } });
  });

  it("mock: a reset made beside a move goes in ONE save with the member, from a section that may be changed too", async () => {
    // The rules allow tool choices on both profiles: the section of the agent on the new profile may be changed, and
    // its ordinary reset is a change of tool choices the person made.
    const of = storing();
    const view = await opened(of);
    chooseMove(view, "reviewer");
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-reset-with-move")).toBeNull();
    fireEvent.click(within(section).getByTestId("identity-tools-reset"));
    await waitFor(() => expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: {} } }));
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(updates(of)).toBe(2);
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: {} } });
    expect(of.agents.get("scout").profile).toBe("reviewer");
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: offers the reset in a section the host's rules close on the profile moved to, and saves the move and the reset in ONE save", async () => {
    // The host's rules allow tool choices for the agents of the profile the agent is of, and deny them for the agents
    // of the profile the form moves it to (the scripted family's rules select by profile; the gateway's rule as its
    // source in this tree has it, and a gateway built from this tree made a move with a reset in one request where
    // it refused the move alone; the form itself was not run through one).
    const of = storing();
    of.setToolsChange("deny", { profile: "reviewer" });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // The move alone would carry the stored choice, and its plan is refused: the line at the profile says so.
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(view.container.textContent).toContain(CARRIED_DENIED);
    // The section of the agent on that profile is read-only: its sentence, and no choice on any row.
    const section = await showTools(view);
    expect(within(section).getByTestId("identity-tools-state-why").textContent).toBe("The host's rules do not allow tool choices for this agent. They are shown as they are.");
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    // It offers one thing: the reset, with what it is for and what goes back.
    expect(within(section).getByTestId("identity-tools-reset-with-move").textContent).toBe(RESET_WITH_MOVE);
    expect(within(section).getByTestId("identity-tools-reset").textContent).toBe("Reset to profile defaults");
    expect(within(section).getByTestId("identity-tools-reset-effects").textContent)
      .toContain("Shell goes back to the profile. The profile leaves it off: the agent's next build does not include it.");
    expect(within(section).queryByTestId("identity-tools-reset-chosen")).toBeNull();
    fireEvent.click(within(section).getByTestId("identity-tools-reset"));
    // Nothing is sent by the reset. The form holds it, says so, and holds nothing back.
    expect(updates(of)).toBe(1);
    expect(within(section).getByTestId("identity-tools-reset-chosen").textContent).toContain(RESET_CHOSEN);
    expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-held-back")).toBeNull();
    expect(within(section).getByTestId("identity-tool-unsaved:shell").textContent)
      .toBe("Not saved yet. Nothing changes until you save, and the state shown here is the agent's as it was read.");
    // The plan is asked again for what the save will send, the move and the reset, and the rules allow the two.
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: {} } });
    expect(view.getByTestId("identity-profile-plan-covers").textContent).toBe("Asked for the move together with the reset of this agent's own tool choices.");
    expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBeNull();
    expect(view.container.textContent).not.toContain(CARRIED_DENIED);
    // ONE save carries both, and the scripted family makes both.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(updates(of)).toBe(2);
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: {} } });
    expect(of.agents.get("scout").profile).toBe("reviewer");
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: lets a person take the reset back, and the form then holds the move alone", async () => {
    const of = storing();
    of.setToolsChange("deny", { profile: "reviewer" });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    const section = await showTools(view);
    fireEvent.click(within(section).getByTestId("identity-tools-reset"));
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    const undo = within(section).getByTestId("identity-tools-reset-undo");
    expect(undo.textContent).toBe("Keep the stored choices");
    fireEvent.click(undo);
    // The form holds what the record holds again: the move alone is planned, and is refused over the stored choice.
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer" });
    expect(view.container.textContent).toContain(CARRIED_DENIED);
    expect(within(section).queryByTestId("identity-tools-reset-chosen")).toBeNull();
    expect(within(section).queryByTestId("identity-tool-unsaved:shell")).toBeNull();
    expect(within(section).getByTestId("identity-tools-reset")).not.toBeNull();
    expect(updates(of)).toBe(1);
  });

  it("mock: offers no reset in a section that is read-only for another reason, or of an agent that stores no choice", async () => {
    const closedWithoutReset = async (view: ReturnType<typeof render>) => {
      const section = await showTools(view);
      expect(within(section).getByTestId("identity-tools-state")).not.toBeNull();
      expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
      expect(within(section).queryByTestId("identity-tools-reset-with-move")).toBeNull();
      cleanup();
    };
    // The agent as it is, where the rules deny tool choices for it: a reset is a change of its tools as it is.
    const asItIs = storing();
    asItIs.setToolsChange("deny");
    await closedWithoutReset(await opened(asItIs));
    // A move of an agent that stores no choice: there is nothing to reset, and the move carries nothing.
    const plain = family();
    plain.setToolsChange("deny", { profile: "reviewer" });
    const moved = await opened(plain);
    chooseMove(moved, "reviewer");
    await closedWithoutReset(moved);
    // A caller the console takes no tool choices from: the refusal is the caller's, on any profile.
    const caller = storing();
    caller.setToolsCaller({ can_change: false });
    const refused = await opened(caller);
    chooseMove(refused, "reviewer");
    await closedWithoutReset(refused);
  });

  it("mock: says of a move with a reset that the host's rules refuse for the agent as it is the same thing before the save and after it", async () => {
    // The rules deny tool choices for every agent: the move alone is refused for the agent as it would be, and the
    // reset beside it for the agent as it is.
    const of = storing();
    of.setToolsChange("deny");
    const view = await opened(of);
    chooseMove(view, "reviewer");
    const section = await showTools(view);
    fireEvent.click(within(section).getByTestId("identity-tools-reset"));
    // Before the save, at the profile: the plan of the move and the reset is refused, in the sentence of a reset.
    await waitFor(() => expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: {} } }));
    await waitFor(() => expect(view.container.textContent).toContain(RESET_DENIED));
    expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true");
    expect(view.container.textContent).not.toContain("The host's rules do not allow you this change.");
    expect(view.container.textContent).not.toContain(CARRIED_DENIED);
    // Saved all the same: one update, refused, and the notice says the same sentence.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(RESET_DENIED);
    expect(notice.textContent).not.toContain("The host's rules do not allow you this change.");
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: {} } });
    expect(of.agents.get("scout").profile).toBe("worker");
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: says of a move with tool choices of the form's own that the host's rules refuse as a change of tools the same thing before the save and after it", async () => {
    // The rules deny tool choices for the agents of the profile the agent is of, and allow them on the profile moved
    // to: the section of the agent on that profile may be changed, and a choice made in it is refused with the move,
    // as a change of tools, with no field.
    const of = family();
    of.setToolsChange("deny", { profile: "worker" });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    choose(await showTools(view), "shell", "enable");
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    expect(view.container.textContent).toContain(TOOLS_DENIED);
    expect(view.container.textContent).not.toContain("The host's rules do not allow you this change.");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(TOOLS_DENIED);
    expect(notice.textContent).not.toContain("The host's rules do not allow you this change.");
    expect(of.agents.get("scout").profile).toBe("worker");
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  /**
   * A family whose host's rules select an agent by its label "tier": tool choices are allowed for an agent whose tier
   * is "trusted", and no rule names them for any other. "scout" is trusted and stores an enable of the shell. The
   * change of such a label is a class of its own: `label` is what the host's rules give it, a person's decision
   * ("require_approval") or a refusal ("deny": no rule lets a person change it). This is the team and the two
   * answers a gateway built from this tree gave the same requests; the form itself was not run through a gateway.
   */
  const tiered = (label = "require_approval", byDefault?: string) => {
    const of = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
    of.seed({ name: "scout", display_name: "Scout", profile: "worker", labels: { tier: "trusted" } });
    of.setAuthorityLabels(["tier"]);
    of.setAuthorityChange(label);
    // `byDefault`: what the host's rules give a change no rule of theirs names ("unruled" is such a change of a label).
    if (byDefault) of.setChangeDefault(byDefault);
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-label-seed", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    of.setToolsChange("unruled");
    of.setToolsChange("allow", { label: ["tier", "trusted"] });
    return of;
  };

  it("mock: says of a label taken off that is refused over the agent's stored tool choices that they are the reason, and not that a reset makes the change", async () => {
    // Three hosts: one whose rules have a person decide the change of the label, one whose rules deny it, and one
    // that names no rule for it and allows what no rule names. The save is refused the same under each.
    const hosts: Array<[string, string?]> = [["require_approval"], ["deny"], ["unruled", "allow"]];
    for (const [label, byDefault] of hosts) {
      const of = tiered(label, byDefault);
      const view = await opened(of);
      // The label the rules select by is taken off in the form, and nothing of tools is touched.
      fireEvent.click(view.getByTestId("identity-label-remove:0"));
      submitAgentEdit(view.getByTestId("identity-edit:scout"));
      // Without the label the agent is one no rule allows tool choices for, and the change would carry the stored
      // one: refused as a change of tools, with no field, whatever the rules give the change of the label itself.
      // The notice says that the stored choices are the reason. It does not say that the change can be made with
      // a reset: with one, the host's rules still decide the change of the label.
      const notice = await view.findByTestId("identity-notice");
      expect(notice.textContent).toContain(CARRIED_DENIED_BY_LABELS);
      expect(notice.textContent).not.toContain("the change can be made");
      expect(notice.textContent).not.toContain("The host's rules do not allow you this change.");
      expect(view.queryByTestId("identity-field-error:labels")).toBeNull();
      expect(lastUpdate(of)!.params.set).toEqual({ labels_remove: ["tier"] });
      expect(recordOf(of)).toMatchObject({ labels: { tier: "trusted" }, tool_overrides: { families: { shell: "enable" } } });
      cleanup();
    }
  });

  it("mock: says of a label taken off with a reset of the tool choices, in ONE save, that a person must decide it, and changes nothing until it is decided", async () => {
    const of = tiered();
    const view = await opened(of);
    fireEvent.click(view.getByTestId("identity-label-remove:0"));
    // The section shows the agent as it is, with the label: it may be changed, and offers the ordinary reset.
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-reset-with-move")).toBeNull();
    fireEvent.click(within(section).getByTestId("identity-tools-reset"));
    expect(updates(of)).toBe(1);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // ONE save carries both. It is not made at once: the change of the label waits for a person, and the reset with it.
    const notice = await view.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='pending_decision']")).not.toBeNull();
    expect(notice.textContent).toContain("This change is waiting for approval");
    expect(notice.textContent).toContain("Nothing has changed yet.");
    await act(async () => { await Promise.resolve(); });
    expect(updates(of)).toBe(2);
    expect(lastUpdate(of)!.params.set).toEqual({ labels_remove: ["tier"], tool_overrides: { families: {} } });
    // Nothing is said of the tool choices as saved, and nothing of a next build.
    expect(view.queryByTestId("identity-notice-saved")).toBeNull();
    expect(notice.textContent).not.toMatch(/Saved|next build/);
    // Until it is decided the record keeps the label and the stored choice, and names the request that waits.
    expect(recordOf(of)).toMatchObject({ labels: { tier: "trusted" }, tool_overrides: { families: { shell: "enable" } } });
    expect(recordOf(of).open_operations).toHaveLength(1);
    // Decided, the two are made together.
    expect(of.decide(of.decisionStatuses()[0].decision_id)).toBe(true);
    expect(recordOf(of).labels).toEqual({});
    expect("tool_overrides" in recordOf(of)).toBe(false);
    expect("open_operations" in recordOf(of)).toBe(false);
    // The page reads its waiting requests again: the notice stops saying that the request waits.
    await act(async () => { await pageChanges!.refreshPending(); });
    await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='done']")?.textContent).toContain("is updated"));
  });

  it("mock: says a label taken off as saved under a host that allows what no rule names, with a reset of the tool choices and alone", async () => {
    // As a gateway built from this tree answered the same saves (the form itself was not run through one): such a
    // host's rules make the change of the label at once.
    const of = tiered("unruled", "allow");
    of.seed({ name: "marked", display_name: "Marked", profile: "worker", labels: { tier: "trusted" } });
    // With a reset, of the agent that stores a choice: ONE save, made at once, and the notice says of the tool
    // choices what the record then holds.
    const view = await opened(of);
    fireEvent.click(view.getByTestId("identity-label-remove:0"));
    fireEvent.click(within(await showTools(view)).getByTestId("identity-tools-reset"));
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(view.getByTestId("identity-notice").querySelector("[data-outcome='done']")).not.toBeNull();
    expect(lastUpdate(of)!.params.set).toEqual({ labels_remove: ["tier"], tool_overrides: { families: {} } });
    expect(recordOf(of).labels).toEqual({});
    expect("tool_overrides" in recordOf(of)).toBe(false);
    expect("open_operations" in recordOf(of)).toBe(false);
    cleanup();
    // Alone, of an agent that stores no choice: made at once, and nothing is said of tool choices.
    const second = await opened(of, { name: "marked" });
    fireEvent.click(second.getByTestId("identity-label-remove:0"));
    submitAgentEdit(second.getByTestId("identity-edit:marked"));
    const notice = await second.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='done']")).not.toBeNull();
    expect(second.queryByTestId("identity-notice-saved")).toBeNull();
    expect(second.queryByTestId("identity-field-error:labels")).toBeNull();
    expect(lastUpdate(of)!.params.set).toEqual({ labels_remove: ["tier"] });
    expect(recordOf(of, "marked").labels).toEqual({});
  });

  it("mock: says of a label set on an agent, where only a person's decision sets it, the console's sentence for that refusal at the Labels field, with the gateway's under Details", async () => {
    // The Edit form can reach this refusal: it has a field for labels. Under a host that allows what no rule names,
    // a gateway built from this tree refused such a label set on an existing agent so, naming the label's key and
    // no field (the form itself was not run through one).
    const of = tiered("unruled", "allow");
    of.seed({ name: "plain", display_name: "Plain", profile: "worker" });
    const view = await opened(of, { name: "plain" });
    fireEvent.click(view.getByTestId("identity-label-add"));
    fireEvent.change(view.getByTestId("identity-label-key:0"), { target: { value: "tier" } });
    fireEvent.change(view.getByTestId("identity-label-value:0"), { target: { value: "trusted" } });
    submitAgentEdit(view.getByTestId("identity-edit:plain"));
    // The refusal names a label and no field. It is said at the Labels field, where the person wrote the label, as
    // the other refusal of a label's change is, and not in a notice under the form. The sentence names the label
    // the gateway named, as one the agent would carry after the save, and gives no advice.
    const said = await view.findByTestId("identity-field-error:labels");
    expect(said.textContent).toBe("This save changes labels that are set only with a person's approval: after it the agent would carry \"tier\". Nothing was changed.");
    expect(said.textContent).not.toMatch(/[Ll]eave it out/);
    const field = said.closest("[data-field='labels']") as HTMLElement;
    expect(within(field).getByTestId("identity-refusal-details").textContent)
      .toContain("This label is an authority field, which only a human decision sets: leave it out, or ask under a rule that requires approval.");
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect(field.textContent).not.toMatch(/authority_field|tool choices/);
    expect(lastUpdate(of)!.params.set).toEqual({ labels: { tier: "trusted" } });
    // Nothing was changed, and the form stays open with the label as the person wrote it.
    expect(recordOf(of, "plain").labels).toEqual({});
    expect((view.getByTestId("identity-label-key:0") as HTMLInputElement).value).toBe("tier");
    cleanup();
    // The same refusal of a save that changed no label (scripted: the family gives it for none) is not placed at
    // the labels: the form's notice says it.
    const other = family();
    other.scriptNext("meta/identity/update", { refuse: { kind: "authority_field_needs_approval", key: "tier" } });
    const second = await opened(other);
    fireEvent.change(second.getByTestId("identity-field:display_name"), { target: { value: "Scout the first" } });
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    const notice = await second.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")?.textContent).toBe("This label is one that is set only with a person's approval. Leave it out.");
    expect(second.queryByTestId("identity-field-error:labels")).toBeNull();
  });

  it("mock: says the one sentence, with the label the gateway named, of every refused change of labels that only a person's decision makes: one of two taken off, a second added, a value changed", async () => {
    // The label a gateway names in this refusal is one the agent would carry AFTER the save, which need not be one
    // the person touched. A gateway built from this tree answered so where one of two such labels is taken off:
    // it named the one that stays (the form itself was not run through one). So the sentence says what the refusal
    // says, that the agent would carry the named label, and never to leave a label out.
    const two = () => {
      const of = createScriptedIdentityFamily({ now: () => 1_762_000_000_000 });
      of.seed({ name: "marked", display_name: "Marked", profile: "worker", labels: { team: "core", tier: "gold" } });
      of.seed({ name: "single", display_name: "Single", profile: "worker", labels: { team: "core" } });
      of.setAuthorityLabels(["team", "tier"]);
      of.setChangeDefault("allow");
      return of;
    };
    const NAMED = "This save changes labels that are set only with a person's approval: after it the agent would carry \"team\". Nothing was changed.";
    const DETAIL = "This label is an authority field, which only a human decision sets: leave it out, or ask under a rule that requires approval.";
    /** What the Labels field says, and that the gateway's own words are under Details there and nowhere a notice. */
    const saidAt = async (view: ReturnType<typeof render>) => {
      const said = await view.findByTestId("identity-field-error:labels");
      const field = said.closest("[data-field='labels']") as HTMLElement;
      expect(within(field).getByTestId("identity-refusal-details").textContent).toContain(DETAIL);
      expect(view.queryByTestId("identity-notice")).toBeNull();
      return said.textContent;
    };
    // One of two taken off: the refusal names the other, which the person did not touch.
    const of = two();
    const view = await opened(of, { name: "marked" });
    expect((view.getByTestId("identity-label-key:1") as HTMLInputElement).value).toBe("tier");
    fireEvent.click(view.getByTestId("identity-label-remove:1"));
    submitAgentEdit(view.getByTestId("identity-edit:marked"));
    const offOne = await saidAt(view);
    expect(offOne).toBe(NAMED);
    expect(offOne).not.toMatch(/[Ll]eave it out|tier/);
    expect(lastUpdate(of)!.params.set).toEqual({ labels_remove: ["tier"] });
    expect(recordOf(of, "marked").labels).toEqual({ team: "core", tier: "gold" });
    cleanup();
    // A second such label added to an agent that carries one whose name comes first: the refusal names the one the
    // agent carried already, not the one the person wrote (seen: a gateway built from this tree answered so).
    const added = two();
    const second = await opened(added, { name: "single" });
    fireEvent.click(second.getByTestId("identity-label-add"));
    fireEvent.change(second.getByTestId("identity-label-key:1"), { target: { value: "tier" } });
    fireEvent.change(second.getByTestId("identity-label-value:1"), { target: { value: "gold" } });
    submitAgentEdit(second.getByTestId("identity-edit:single"));
    expect(await saidAt(second)).toBe(NAMED);
    expect(lastUpdate(added)!.params.set).toEqual({ labels: { tier: "gold" } });
    expect(recordOf(added, "single").labels).toEqual({ team: "core" });
    cleanup();
    // The value of the named label itself changed: the same sentence, and not an advice to leave the label out,
    // which the person did not add (seen, also with a second such label left untouched beside it: the gateway names
    // the first of the labels the agent would carry).
    const changed = two();
    const third = await opened(changed, { name: "single" });
    fireEvent.change(third.getByTestId("identity-label-value:0"), { target: { value: "field" } });
    submitAgentEdit(third.getByTestId("identity-edit:single"));
    const valueChanged = await saidAt(third);
    expect(valueChanged).toBe(NAMED);
    expect(valueChanged).not.toMatch(/[Ll]eave it out/);
    expect(lastUpdate(changed)!.params.set).toEqual({ labels: { team: "field" } });
    expect(recordOf(changed, "single").labels).toEqual({ team: "core" });
    cleanup();
    // A refusal of the kind that names no label (scripted) says the family's sentence, at the same field.
    const unnamed = two();
    unnamed.scriptNext("meta/identity/update", { refuse: { kind: "authority_field_needs_approval" } });
    const fourth = await opened(unnamed, { name: "single" });
    fireEvent.change(fourth.getByTestId("identity-label-value:0"), { target: { value: "field" } });
    submitAgentEdit(fourth.getByTestId("identity-edit:single"));
    expect((await fourth.findByTestId("identity-field-error:labels")).textContent).toBe("This label is one that is set only with a person's approval. Leave it out.");
  });

  it("mock: says the same of a save that moves the agent AND takes such a label off, refused over the agent's stored tool choices: not that a reset makes the change", async () => {
    const of = tiered();
    const view = await opened(of);
    fireEvent.click(view.getByTestId("identity-label-remove:0"));
    chooseMove(view, "reviewer");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The save would carry the stored choice onto an agent no rule allows tool choices for. With a reset the move
    // could be made, but the change of the label would still be the host's rules' to decide: the notice says so.
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(CARRIED_DENIED_BY_LABELS);
    expect(notice.textContent).not.toContain("the change can be made");
    expect(lastUpdate(of)!.params.set).toEqual({ labels_remove: ["tier"], profile: "reviewer" });
    expect(recordOf(of)).toMatchObject({ profile: "worker", labels: { tier: "trusted" }, tool_overrides: { families: { shell: "enable" } } });
  });

  it("mock: says at the labels that the host's rules refuse a label taken off with a reset of the tool choices, where they let nobody change that label, and changes nothing", async () => {
    const of = tiered("deny");
    const view = await opened(of);
    fireEvent.click(view.getByTestId("identity-label-remove:0"));
    fireEvent.click(within(await showTools(view)).getByTestId("identity-tools-reset"));
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The refusal names the change of the label as its class, and no field. It is said at the Labels field, where
    // the person made that change, and never of the tool choices: the reset is not what was refused.
    const said = await view.findByTestId("identity-field-error:labels");
    expect(said.textContent).toBe(CHANGE_DENIED);
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect(view.container.textContent).not.toContain(RESET_DENIED);
    expect(view.container.textContent).not.toContain(TOOLS_DENIED);
    expect(view.container.textContent).not.toContain(CARRIED_DENIED_BY_LABELS);
    expect(lastUpdate(of)!.params.set).toEqual({ labels_remove: ["tier"], tool_overrides: { families: {} } });
    // Nothing was changed: the record keeps the label and the stored choice, and no request waits.
    expect(recordOf(of)).toMatchObject({ labels: { tier: "trusted" }, tool_overrides: { families: { shell: "enable" } } });
    expect("open_operations" in recordOf(of)).toBe(false);
    cleanup();
    // The same refusal of a save that changed no label (scripted: the family gives it for none) is not placed at
    // the labels: the form's notice says it.
    const plain = family();
    plain.scriptNext("meta/identity/update", { refuse: { kind: "change_denied", change: "authority" } });
    const second = await opened(plain);
    fireEvent.change(second.getByTestId("identity-field:display_name"), { target: { value: "Scout the first" } });
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    const notice = await second.findByTestId("identity-notice");
    expect(notice.textContent).toContain(CHANGE_DENIED);
    expect(second.queryByTestId("identity-field-error:labels")).toBeNull();
  });

  it("mock: says of a move a caller the console takes no tool choices from cannot make, because it would carry stored ones, so before the save and after it", async () => {
    // The scripted family refuses such a caller a move that would carry the agent's stored choices, and the plan of
    // it, by the console's own refusal (the gateway's rule as its source in this tree has it; a gateway built from
    // this tree answered such a caller's move and its plan so; the form itself was not run through one).
    const of = storing();
    of.setToolsCaller({ can_change: false });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // Before the save, at the profile: the plan is answered that refusal, and it is shown as the refusal it is. The
    // Tools section is not open, so the form has read no page that says whether the host lists an admin: the sentence
    // stops at the caller, and promises nobody.
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(view.container.textContent).toContain(CARRIED_NO_ACCESS_ALONE);
    expect(view.container.textContent).not.toContain(CARRIED_SOMEONE_CAN_ASK);
    expect(view.container.textContent).not.toContain("You do not have access to this.");
    expect(view.queryByTestId("identity-profile-plan")).toBeNull();
    // Saved all the same, the notice says the same; nothing was moved.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(CARRIED_NO_ACCESS_ALONE);
    expect(notice.textContent).not.toContain(CARRIED_SOMEONE_CAN_ASK);
    expect(notice.textContent).not.toContain("You do not have access to this.");
    // The gateway's own words are under Details, as the gateway says them.
    expect(within(notice).getByTestId("identity-refusal-details").textContent).toContain("access denied: agent.tool_grants.manage");
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer" });
    expect(of.agents.get("scout").profile).toBe("worker");
    // With the Tools section open, its page says that the host lists an admin (the script's read does): the line at
    // the profile and the notice of the save then say who else can ask.
    await showTools(view);
    await waitFor(() => expect(view.container.textContent).toContain(CARRIED_NO_ACCESS));
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(view.getByTestId("identity-notice").textContent).toContain(CARRIED_NO_ACCESS));
    expect(of.agents.get("scout").profile).toBe("worker");
    cleanup();
    // The same caller moves an agent that stores no choice: the plan is answered, and nothing is refused.
    const free = family();
    free.setToolsCaller({ can_change: false });
    const moving = await opened(free);
    chooseMove(moving, "reviewer");
    await waitFor(() => expect(moving.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    expect(moving.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBeNull();
    cleanup();
    // The same refusal of a save by an agent that stores no choice is not said of tool choices.
    const plain = family();
    const second = await opened(plain);
    chooseMove(second, "reviewer");
    plain.scriptNext("meta/identity/update", { error: { code: -32030, message: "access denied: agent.tool_grants.manage", data: { kind: "access_denied", action: "agent.tool_grants.manage", resource: "scout" } } });
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    const plainNotice = await second.findByTestId("identity-notice");
    expect(plainNotice.textContent).not.toContain("tool choices of its own");
  });

  it("mock: says of tool choices of the form's own that the console no longer takes from the caller so before the save, in the words of the save's notice", async () => {
    // The section was read while the caller could change tools; the caller then lost that. The plan of the move with
    // the choice the form holds is answered the console's own refusal.
    const of = family();
    const view = await opened(of);
    chooseMove(view, "reviewer");
    const section = await showTools(view);
    of.setToolsCaller({ can_change: false });
    choose(section, "shell", "enable");
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    expect(view.container.textContent).toContain(NO_TOOLS_ACCESS);
    expect(view.container.textContent).not.toContain("tool choices of its own");
    // The refusal of the plan is the gateway's of this person: the form reads the open section again itself, before
    // anything is saved. It offers nothing now, and the choice the form holds is said as held back.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(again).getByTestId("identity-tools-held-back")).toBeTruthy();
    // Saved all the same, nothing is sent: the form says that its tool choices cannot be saved.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect((await view.findByTestId("identity-notice")).textContent).toContain("The tool choices made in this form are not saved.");
    expect(updates(of)).toBe(0);
    expect(of.agents.get("scout").profile).toBe("worker");
  });

  it("mock: asks what the host's rules give the whole save: the move, and the tool choices the form holds with it", async () => {
    // The host's rules allow a move at once, and have a person decide a change of tools.
    const of = family();
    of.setToolsChange("require_approval");
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // The move alone is asked, and the line beside the profile speaks of it.
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer" });
    expect(view.queryByTestId("identity-profile-plan-covers")).toBeNull();
    // A tool choice on the new profile's rows: the save will carry it, so the plan is asked again for the whole
    // update, and the line says that it speaks of both. While that plan is being asked, the answer for the move
    // alone is not shown as if it were the answer for both.
    const rows = await showTools(view);
    let release = () => {};
    planGate = new Promise<void>((resolve) => { release = resolve; });
    choose(rows, "shell", "enable");
    await act(async () => { await Promise.resolve(); });
    expect(view.queryByTestId("identity-profile-plan")).toBeNull();
    planGate = null;
    await act(async () => { release(); });
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("require_approval"));
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    expect(view.getByTestId("identity-profile-plan").textContent).toContain("A person must approve this change before it is made.");
    expect(view.getByTestId("identity-profile-plan-covers").textContent).toBe("Asked for the move together with the tool choices this form holds.");
    // The save is what the line said: it waits for a decision.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='pending_decision']")).not.toBeNull();
    expect(lastUpdate(of)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    cleanup();
    // The choice taken back, the form holds the move alone again, and the line speaks of the move alone.
    const again = family();
    again.setToolsChange("require_approval");
    const second = await opened(again);
    chooseMove(second, "reviewer");
    const section = await showTools(second);
    choose(section, "shell", "enable");
    await waitFor(() => expect(second.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("require_approval"));
    choose(section, "shell", "inherit");
    await waitFor(() => expect(second.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    expect(plans(again).at(-1)!.params.set).toEqual({ profile: "reviewer" });
    expect(second.queryByTestId("identity-profile-plan-covers")).toBeNull();
  });

  it("mock: shows a planned refusal of the tool choices at the tools, not at the profile", async () => {
    const of = family();
    const view = await opened(of);
    chooseMove(view, "reviewer");
    const section = await showTools(view);
    // After the read the new profile's grant gate comes to name the shell: the plan of the whole save is refused
    // at that family's field.
    of.setToolGate("reviewer", ["shell"]);
    choose(section, "shell", "enable");
    const rowError = await within(view.getByTestId("identity-tools")).findByTestId("identity-tool-error:shell");
    expect(rowError.textContent).toBe("This tool needs a grant that has not been given, and a choice made here gives none. Nothing was changed.");
    // It is the tools' refusal: the profile is not marked, and no line says what the rules give the change.
    expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBeNull();
    expect(view.queryByTestId("identity-profile-plan")).toBeNull();
    expect(updates(of)).toBe(0);
    // The choice taken back, the planned refusal is gone with it.
    choose(view.getByTestId("identity-tools"), "shell", "inherit");
    await waitFor(() => expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tool-error:shell")).toBeNull());
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    // A planned refusal of the move itself is the profile's, also while the form holds a tool choice beside it.
    of.setToolGate("reviewer", []);
    of.setProfileChange("reviewer", "deny");
    choose(view.getByTestId("identity-tools"), "schedule", "enable");
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "reviewer", tool_overrides: { families: { schedule: "enable" } } });
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-error")).toBeNull();
    expect(within(view.getByTestId("identity-tools")).queryByTestId(/^identity-tool-error:/)).toBeNull();
  });

  it("mock: says a move the host's rules deny, which names no field, at the Profile field, before the save and after it", async () => {
    // The scripted family refuses the move as the gateway does: the class of the change, and no field.
    const DENIED = "The host's rules do not allow you this change. It was not made, and asking again changes nothing.";
    const profileField = (view: ReturnType<typeof render>) => view.getByTestId("identity-field:profile").closest("[data-field='profile']")!;
    const of = family();
    of.setProfileChange("reviewer", "deny");
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // Before the save the plan's refusal is the profile's: the form asked the plan for the move.
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(profileField(view).textContent).toContain(DENIED);
    cleanup();
    // After the save too, where the plan had allowed the move and the rules changed before the save: the refusal
    // names the class of the move and no field, and the form puts it at the field the person changed, by that
    // class. The form stays open on the field; no notice takes its place.
    const late = family();
    const second = await opened(late);
    chooseMove(second, "reviewer");
    await waitFor(() => expect(second.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    late.setProfileChange("reviewer", "deny");
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(updates(late)).toBe(1));
    await waitFor(() => expect(profileField(second).getAttribute("data-invalid")).toBe("true"));
    expect(profileField(second).textContent).toContain(DENIED);
    expect(profileField(second).textContent).not.toMatch(/change_denied/);
    expect(second.queryByTestId("identity-notice")).toBeNull();
    expect(lastUpdate(late)!.params.set).toEqual({ profile: "reviewer" });
    expect(late.agents.get("scout").profile).toBe("worker");
    cleanup();
    // A refusal that names another class and no field is no refusal of the move: it stays the form's notice.
    const other = family();
    const third = await opened(other);
    chooseMove(third, "reviewer");
    await waitFor(() => expect(third.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    other.scriptNext("meta/identity/update", { refuse: { kind: "change_denied", change: "capability" } });
    submitAgentEdit(third.getByTestId("identity-edit:scout"));
    const notice = await third.findByTestId("identity-notice");
    expect(notice.textContent).toContain(DENIED);
    cleanup();
    // So does a refusal of another kind that happens to carry the same datum: only the refusal of a class is
    // placed by the class it names.
    const odd = family();
    const fourth = await opened(odd);
    chooseMove(fourth, "reviewer");
    await waitFor(() => expect(fourth.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    odd.scriptNext("meta/identity/update", { refuse: { kind: "approval_unavailable", change: "profile" } });
    submitAgentEdit(fourth.getByTestId("identity-edit:scout"));
    expect(await fourth.findByTestId("identity-notice")).not.toBeNull();
    expect(fourth.queryByTestId("identity-field:profile")?.getAttribute("aria-invalid") ?? null).toBeNull();
  });

  it("mock: a choice made and taken back is no tool change, also with no read to judge it in", async () => {
    const of = family();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    choose(section, "shell", "inherit");
    // The tools are read again and the call is lost: there is no section to judge a choice in, and the form holds none.
    of.scriptNext("meta/identity/tools", { fail: "before" });
    await readToolsAgain(view, of);
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-unread")).toBeTruthy();
    // Saved with nothing else changed, it is a form that changed nothing: not one whose tool choices are not saved.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect((await view.findByTestId("identity-notice")).textContent).toBe("Nothing is changed yet.");
    // Saved with another change, that change is sent, and nothing of tools.
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the plain"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain" });
    expect(view.getByTestId("identity-notice").textContent).not.toContain("not saved");
  });

  it("mock: shows nothing of an answer that is not for the profile the form names", async () => {
    const of = family();
    of.setProfileTools("reviewer", { ...of.profileToolsOf("reviewer"), shell: true });
    const view = await opened(of);
    chooseMove(view, "reviewer");
    // The gateway answers the read of the agent on "reviewer" with the agent on its own profile.
    toolsAnsweredFor = "worker";
    fireEvent.click(view.getByTestId("identity-tools-open"));
    const other = await within(view.getByTestId("identity-tools")).findByTestId("identity-tools-other-profile");
    expect(other.textContent).toBe("The gateway's answer is not for the profile asked for. Its tools are not shown. Read the tools again.");
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    toolsAnsweredFor = null;
    const section = await readToolsAgain(view, of);
    expect(rowOf(section, "shell").textContent).toContain("The profile turns it on.");
  });

  it("mock: says in the section's own sentence why nothing may be changed here", async () => {
    // A caller the console does not let change tool choices.
    const refused = family();
    refused.setToolsCaller({ can_change: false });
    let section = await showTools(await opened(refused));
    expect(within(section).getByTestId("identity-tools-state").textContent).toContain("You can see this agent's tools but not change them. Only someone the host's access settings allow to change this agent's tools can.");
    // Reading the agent again would change nothing of this: it is not offered, and nothing is said of what it would drop.
    expect(within(section).queryByTestId("identity-tools-reload-agent")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-reload-says")).toBeNull();
    cleanup();
    // An agent its host's configuration declares.
    section = await showTools(await opened(family(), { name: "helper" }));
    expect(within(section).getByTestId("identity-tools-state").textContent)
      .toContain("This agent is declared in its host's configuration. That declaration decides its tools, and tool choices cannot be set for this agent on its own.");
    cleanup();
    // An agent its host's configuration places elsewhere.
    const placed = family();
    placed.setAgentPlaced("scout");
    section = await showTools(await opened(placed));
    const state = within(section).getByTestId("identity-tools-state");
    expect(state.textContent).toContain("This agent is placed by its host's configuration (on another host or an outside runtime). Tool choices are not kept for such an agent. The tools are shown as they are.");
    // The refusal's kind is not in the sentence a person reads.
    expect(state.textContent).not.toMatch(/unsupported|tool_overrides/);
    // The rows are shown all the same, and reading the agent again is not offered: it would change nothing of this.
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(section).queryByTestId("identity-tools-reload-agent")).toBeNull();
  });

  it("mock: says a refusal of the family as a refusal, in the family's sentence for a refused read", async () => {
    const of = family();
    // The scripted family answers the read with its own refusal: no agent of this name (which is also what a
    // caller who may not see the agent is told).
    of.scriptNext("meta/identity/tools", { refuse: { kind: "identity_unknown", field: "name" } });
    const view = await opened(of);
    const section = await showTools(view);
    const refused = within(section).getByTestId("identity-tools-refused");
    expect(within(refused).getByTestId("identity-tools-refused-sentence").textContent).toBe("This team has no agent of this name. It may have been removed.");
    expect(within(refused).getByTestId("identity-tools-refused-sentence").getAttribute("data-origin")).toBe("family");
    // It is not said as a read that failed, and the refusal's kind is in no sentence a person reads.
    expect(within(section).queryByTestId("identity-tools-unread")).toBeNull();
    expect(section.textContent).not.toContain("could not be read");
    expect(within(refused).getByTestId("identity-tools-refused-sentence").textContent).not.toMatch(/identity_unknown/);
    // The gateway's own sentence is under Details.
    expect(within(refused).getByTestId("identity-tools-refusal-details").textContent).toContain("No agent has this name: list the agents and name one.");
    expect(within(section).queryByTestId("identity-tools-rows")).toBeNull();
  });

  it("mock: says a refusal that is the gateway's own in a plain sentence of its own, not in the family's words", async () => {
    const of = family();
    // The gateway's own refusal of a caller who may not view the agent: no refusal of the family.
    of.scriptNext("meta/identity/tools", { error: { code: -32030, message: "access denied", data: { kind: "access_denied", action: "agent.view" } } });
    const view = await opened(of);
    const section = await showTools(view);
    const refused = within(section).getByTestId("identity-tools-refused");
    const sentence = within(refused).getByTestId("identity-tools-refused-sentence");
    expect(sentence.textContent).toBe("The gateway answered, and did not show this agent's tools.");
    // The sentence is true of any answer that is no tools: it does not say that the gateway refused.
    expect(sentence.textContent).not.toMatch(/refused/);
    expect(sentence.getAttribute("data-origin")).toBe("gateway");
    // None of the family's sentences, not a failed read, and no token.
    expect(section.textContent).not.toContain("could not be read");
    expect(section.textContent).not.toContain("This team has no agent of this name");
    expect(section.textContent).not.toContain("The request was refused, and nothing was changed.");
    expect(sentence.textContent).not.toMatch(/access_denied|agent\.view/);
    expect(within(refused).getByTestId("identity-tools-refusal-details").textContent).toContain("access denied");
    // Asked again, and answered: the rows.
    const again = await readToolsAgain(view, of);
    expect(within(again).queryByTestId("identity-tools-refused")).toBeNull();
    expect(within(again).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
  });

  it("mock: says of a read the console did not send that it did not ask, in a sentence of its own", async () => {
    // The console's transport does not send a method the gateway's list does not offer: nothing reaches the family.
    const of = family();
    const view = await opened(of, { unsent: true });
    const section = await showTools(view);
    const refused = within(section).getByTestId("identity-tools-refused");
    const sentence = within(refused).getByTestId("identity-tools-refused-sentence");
    expect(sentence.textContent).toBe("The console did not ask for this agent's tools.");
    expect(sentence.getAttribute("data-origin")).toBe("console");
    expect(toolsCalls(of)).toEqual([]);
    // Not the gateway's sentence, not the family's, not a read that failed; and nothing under Details where the answer has no words.
    expect(section.textContent).not.toContain("The gateway answered");
    expect(section.textContent).not.toContain("could not be read");
    expect(within(section).queryByTestId("identity-tools-unread")).toBeNull();
    expect(within(refused).queryByTestId("identity-tools-refusal-details")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-rows")).toBeNull();
  });

  it("mock: says so where the tools could not be read, and reads them again when asked", async () => {
    const of = family();
    of.scriptNext("meta/identity/tools", { fail: "before" });
    const view = await opened(of);
    const section = await showTools(view);
    expect(within(section).getByTestId("identity-tools-unread").textContent).toContain("This agent's tools could not be read.");
    // A call that was lost is no refusal: nothing says that the gateway refused.
    expect(within(section).queryByTestId("identity-tools-refused")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-rows")).toBeNull();
    fireEvent.click(within(section).getByTestId("identity-tools-reread"));
    await waitFor(() => expect(within(section).queryByTestId("identity-tools-rows")).not.toBeNull());
    expect(within(section).queryByTestId("identity-tools-unread")).toBeNull();
    expect(toolsCalls(of)).toHaveLength(2);
  });

  it("mock: says nothing may be changed where the tools and the record are not of one revision, and reads the agent again when asked", async () => {
    const of = family();
    const view = await opened(of);
    // Another surface changes the agent after the form read its record.
    answerOf(of, "meta/identity/update", {
      request_id: "tools-field-between", name: "scout", expected_spec_digest: answerOf(of, "meta/identity/get", { name: "scout" }).result.spec_digest,
      set: { display_name: "Scout the second" },
    });
    const section = await showTools(view);
    const state = within(section).getByTestId("identity-tools-state");
    expect(within(state).getByTestId("identity-tools-state-why").getAttribute("data-cause")).toBe("not_one_revision");
    expect(state.textContent).toContain("The agent's record and its tools were not read at the same revision of the agent.");
    // Reading the agent again reads its record, and the section is closed until it is opened on that record.
    fireEvent.click(within(section).getByTestId("identity-tools-reload-agent"));
    await waitFor(() => expect((view.getByTestId("identity-field:display_name") as HTMLInputElement).value).toBe("Scout the second"));
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    const again = await showTools(view);
    expect(within(again).queryByTestId("identity-tools-state")).toBeNull();
    expect(within(again).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
  });

  it("mock: judges no save in a section read for the record the form held before, where its answer comes after the agent was read again", async () => {
    const of = family();
    const view = await opened(of);
    const first = recordOf(of).spec_digest;
    // Another surface changes the agent; the form's save is refused as made on a record that changed since.
    answerOf(of, "meta/identity/update", { request_id: "tools-field-across", name: "scout", expected_spec_digest: first, set: { display_name: "Scout the second" } });
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the first" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await view.findByTestId("identity-reload");
    // The tools are read, on the record the form still holds, and the read is under way.
    let release = () => {};
    toolsReadGate = new Promise<void>((resolve) => { release = resolve; });
    fireEvent.click(view.getByTestId("identity-tools-open"));
    await waitFor(() => expect(view.queryByTestId("identity-tools-loading")).not.toBeNull());
    // The agent is read again while it is: the form holds the record as it is now.
    fireEvent.click(view.getByTestId("identity-reload"));
    await waitFor(() => expect((view.getByTestId("identity-field:display_name") as HTMLInputElement).value).toBe("Scout the second"));
    const second = recordOf(of).spec_digest;
    expect(second).not.toBe(first);
    // The answer to the earlier read comes now. It is no section of the record the form holds: the section is closed.
    toolsReadGate = null;
    await act(async () => { release(); });
    await act(async () => { await Promise.resolve(); });
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    expect(view.getByTestId("identity-tools-open")).toBeTruthy();
    // Opened on the record the form holds now, it may be changed, and a choice is saved at that record's digest.
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
    choose(section, "shell", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } }));
    expect(lastUpdate(of)!.params).toMatchObject({ expected_spec_digest: second, set: { tool_overrides: { families: { shell: "enable" } } } });
  });

  it("mock: has no Tools section where the gateway does not say that it serves the read", async () => {
    const of = family();
    const view = await opened(of, { served: false });
    expect(view.queryByTestId("identity-tools")).toBeNull();
    expect(view.queryByTestId("identity-tools-open")).toBeNull();
    expect(toolsCalls(of)).toEqual([]);
  });
});

// What the scripted family answers a person the access rules give the tools of some agents (the fixture's [A24]) was
// SEEN IN PART on a gateway (one pass on a gateway built from this tree, its access rules enforced, the same requests laid beside the mock's).
// The FORM was not run against that gateway: every row here is a MOCK row.
// SEEN, of the scripted answers these rows rest on: the read's right per agent, and for a caller who may only view; a
// save that names tool choices made, or refused for the right on the agent, and its plan; a save refused for the
// change itself; a change of a label of an agent that stores choices refused for the right; the read that says a change
// is not held, and a save refused so at set.tool_overrides.
// BY SOURCE STILL: that a PROFILE gives the right (this group's person; a gateway was asked by a name and by a label);
// a move that carries stored choices, by the right as the agent stands and as it leaves; the refusal that is not held
// at the move (set.profile) and at the labels (set.labels); the same kind where nobody's request is sent for approval.
// The rows that alter an answer on its way to the console show the form, not a gateway.
describe("mock: the Tools section for a person the access rules give the tools of some agents (the scripted answers seen on a gateway in part: the group's head says what)", () => {
  const READ_ONLY = "You can see this agent's tools but not change them. Only someone the host's access settings allow to change this agent's tools can.";
  const LOST = "You may not change this agent's tools. Nothing was changed. Only someone the host's access settings allow to change them can.";
  const PLAIN = "This agent's tool choices cannot be changed here. They are shown as they are.";
  const HELD_BACK = "This form holds tool choices that cannot be sent from this section as it is now.";
  const NOT_JUDGED = "The tool choices made in this form are not saved: the agent's tools are not read at the moment. Read the tools again, then save.";
  const NOT_HELD_SAVE = "This host requires a person's approval for this change, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. An administrator of this host can ask for it, and that request is sent for approval.";
  const NOT_HELD_CARRIED = "This agent has tool choices of its own, and this change would carry them. This host requires a person's approval for it, and a change to an agent's tools that you make cannot be sent for approval. Nothing was changed. An administrator of this host can ask for it, and that request is sent for approval.";
  /** A team as `team()`, whose agent "scout" stores a tool choice and carries `labels`; this person is given the tools by `rights`. */
  const storing = (rights: Record<string, unknown>[], labels: Record<string, string> = {}) => {
    const of = createScriptedIdentityFamily({
      now: () => 1_762_000_000_000,
      profiles: [{ profile: "worker", verdict: "allowed" }, { profile: "analyst", verdict: "allowed" }],
    });
    of.seed({ name: "scout", display_name: "Scout", profile: "worker", labels });
    of.seed({ name: "drafter", display_name: "Drafter", profile: "analyst" });
    answerOf(of, "meta/identity/update", {
      request_id: "tools-right-stored-seed", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    of.setToolsRight(rights);
    return of;
  };
  /** A team with an agent of each of two profiles; the access rules give this person the tools of the agents of "worker". */
  const team = () => {
    const of = createScriptedIdentityFamily({
      now: () => 1_762_000_000_000,
      profiles: [{ profile: "worker", verdict: "allowed" }, { profile: "analyst", verdict: "allowed" }],
    });
    of.seed({ name: "scout", display_name: "Scout", profile: "worker" });
    of.seed({ name: "drafter", display_name: "Drafter", profile: "analyst" });
    of.setToolsRight([{ profile: "worker" }]);
    return of;
  };

  it("mock: offers the choices for an agent the scripted gateway says this person may change, saves one and reads it back, and shows another agent's tools read-only, saying who can change them", async () => {
    const of = team();
    // An agent whose tools this person may change: the choices are offered, and a choice is saved with the form.
    const view = await opened(of);
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
    expect((within(section).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).disabled).toBe(false);
    choose(section, "shell", "enable");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect(await savedLines(view)).toEqual([SAVED]);
    expect(recordOf(of).tool_overrides).toEqual({ families: { shell: "enable" } });
    cleanup();
    // Another agent of the same team, the same person: the tools are shown, nothing is offered, and the section says
    // why and who can change them. Nothing in the sentence is a role's name or a code.
    const other = await opened(of, { name: "drafter" });
    const closed = await showTools(other);
    const why = within(closed).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(READ_ONLY);
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(why.textContent).not.toMatch(/admin|operator|access_denied|tool_grants/i);
    expect(within(closed).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(closed).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(closed).queryByTestId("identity-tools-reset")).toBeNull();
    // What the form reads is the gateway's word for THIS agent: the two reads differ in that one member.
    const reads = toolsCalls(of) as { params: { name: string } }[];
    expect(reads.map((call) => call.params.name)).toEqual(["scout", "drafter"]);
    // Another field of that agent is this person's to change: the save names no tool choice, and is made.
    fireEvent.change(other.getByTestId("identity-field:display_name"), { target: { value: "The drafter" } });
    submitAgentEdit(other.getByTestId("identity-edit:drafter"));
    await waitFor(() => expect(of.agents.get("drafter").display_name).toBe("The drafter"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "The drafter" });
  });

  it("mock: says at the Tools field that this person may no longer change the agent's tools, where the right was lost after the tools were read, and reads the tools again itself: read-only, the choice said as held back and not dropped", async () => {
    const of = team();
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    // The right is taken from this person while the form is open.
    of.setToolsRight([]);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The scripted gateway refuses the write. The refusal is said at the Tools field, where the choice was made, in the
    // console's words, with the gateway's own under Details; no notice under the form says it, and nothing was changed.
    const said = await view.findByTestId("identity-tools-error");
    expect(said.textContent).toBe(LOST);
    expect(view.getByTestId("identity-tools-error-details").textContent).toContain("access denied: agent.tool_grants.manage");
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect("tool_overrides" in recordOf(of)).toBe(false);
    // The form reads the tools again itself, with no click: one more read of this agent's tools. The section is then
    // what the gateway says now of this person and this agent: read-only, with who can change them, and no choice.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect((toolsCalls(of) as { params: { name: string } }[]).map((call) => call.params.name)).toEqual(["scout", "scout"]);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(READ_ONLY);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    // The refusal stays at the Tools field over that read.
    expect(view.getByTestId("identity-tools-error").textContent).toBe(LOST);
    expect(view.getByTestId("identity-tools").getAttribute("data-invalid")).toBe("true");
    // The choice the person made is not dropped in silence: the section says that the form holds it and cannot send
    // it, and the row says which choice and why.
    expect(within(again).getByTestId("identity-tools-held-back").textContent).toContain(HELD_BACK);
    expect(within(again).getByTestId("identity-tool-unsaved:shell").textContent).toBe(`The choice made in this form (enable) cannot be saved. ${READ_ONLY}`);
    // Nothing of the form is sent without it either: another change saved beside it is held with it.
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect((await view.findByTestId("identity-notice")).textContent).toContain("The tool choices made in this form are not saved.");
    expect(updates(of)).toBe(1);
    // Dropped by the person, the other change is saved without a tool choice.
    fireEvent.click(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-drop"));
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-held-back")).toBeNull();
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the plain"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain" });
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: offers no choice where the read the form makes after such a refusal is lost, keeps the refusal at the Tools field, and sends nothing of the form without the choice", async () => {
    const of = team();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    of.setToolsRight([]);
    // The read the form will make after the refusal is lost on its way.
    of.scriptNext("meta/identity/tools", { fail: "before" });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect((await view.findByTestId("identity-tools-error")).textContent).toBe(LOST);
    await waitFor(() => expect(view.queryByTestId("identity-tools-unread")).not.toBeNull());
    // No answer is no permission: the rows the person chose in are gone, and nothing is offered.
    const field = view.getByTestId("identity-tools");
    expect(within(field).getByTestId("identity-tools-unread").textContent).toContain("This agent's tools could not be read.");
    expect(within(field).queryByTestId("identity-tools-rows")).toBeNull();
    expect(within(field).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(view.getByTestId("identity-tools-error").textContent).toBe(LOST);
    // Saved again, the form says that the choice has no read to be judged in, and sends nothing.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    expect((await view.findByTestId("identity-notice")).textContent).toContain(NOT_JUDGED);
    expect(updates(of)).toBe(1);
    expect("tool_overrides" in recordOf(of)).toBe(false);
  });

  it("mock: reads the tools again itself where a move that would carry the agent's stored choices is refused for this person's right on its tools: the open section is read-only", async () => {
    const of = team();
    of.setToolsRight([{ profile: "worker" }, { profile: "analyst" }]);
    answerOf(of, "meta/identity/update", {
      request_id: "tools-right-carried-seed", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
      set: { tool_overrides: { families: { shell: "enable" } } },
    });
    const view = await opened(of);
    chooseMove(view, "analyst");
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
    expect(within(section).queryAllByTestId(/^identity-tool-choice:/).length).toBeGreaterThan(0);
    // The right on this agent's tools is taken from this person while the form is open. The form holds no tool choice
    // of its own: the move would carry the stored one.
    of.setToolsRight([]);
    const before = toolsCalls(of).length;
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(CARRIED_NO_ACCESS);
    // The refusal is of this person's right on this agent's tools: the section open in the form is read again by the
    // form itself, and offers nothing now.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(before + 1));
    const again = await settled(view);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(READ_ONLY);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(recordOf(of)).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
  });

  it("mock: reads no tools after a refusal that is not the gateway's refusal of this person, and none where no one opened the section", async () => {
    // A refusal by the host's rules for the tool choices says nothing of this person's right: the section stays as read.
    const ruled = team();
    const view = await opened(ruled);
    choose(await showTools(view), "shell", "enable");
    ruled.setToolsChange("deny");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await view.findByTestId("identity-notice");
    expect(toolsCalls(ruled)).toHaveLength(1);
    expect((within(view.getByTestId("identity-tools")).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    cleanup();
    // A section no one opened is not read by the form: a save refused for this person's right on the agent reads nothing.
    const of = team();
    const closed = await opened(of);
    of.setManageRight([]);
    fireEvent.change(closed.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(closed.getByTestId("identity-edit:scout"));
    await closed.findByTestId("identity-notice");
    expect(toolsCalls(of)).toEqual([]);
    expect(closed.getByTestId("identity-tools-open")).toBeTruthy();
  });

  it("mock: shows an agent's tools read-only, in the plain sentence, where the host's rules would have a person decide a change of them: the read does not say whose request would be sent for approval", async () => {
    const of = team();
    of.setToolsChange("require_approval");
    const view = await opened(of);
    const section = await showTools(view);
    const why = within(section).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(PLAIN);
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(why.textContent).not.toMatch(/approval|administrator|tool_grants|nobody/i);
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    // Another field of the agent is this person's to change, and names no tool choice.
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the plain"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain" });
  });

  it("mock: says at the Tools field that this person's change of tools is not put to a decision, where the host's rules came to have a person decide it after the tools were read, holds nothing, and reads the tools again itself", async () => {
    const of = team();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    // While the form is open the host's rules come to have a person decide a change of this agent's tools.
    of.setToolsChange("require_approval");
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // Refused, at the Tools field, in the console's words for this case and not in the sentence of a team with nobody
    // to ask; the gateway's own words under Details. No notice says that the change waits: nothing is held.
    const said = await view.findByTestId("identity-tools-error");
    expect(said.textContent).toBe(NOT_HELD_SAVE);
    expect(said.textContent).not.toMatch(/could not be arranged/);
    expect(view.getByTestId("identity-tools-error-details").textContent).toContain("is not held");
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect("tool_overrides" in recordOf(of)).toBe(false);
    expect("open_operations" in recordOf(of)).toBe(false);
    // The form reads the tools again itself: read-only now, in the section's plain sentence (the read does not say
    // whose request would be sent for approval; the refusal at the Tools field does), and the choice said as held back.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(PLAIN);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(view.getByTestId("identity-tools-error").textContent).toBe(NOT_HELD_SAVE);
    expect(within(again).getByTestId("identity-tools-held-back").textContent).toContain(HELD_BACK);
    expect(within(again).getByTestId("identity-tool-unsaved:shell").textContent).toBe(`The choice made in this form (enable) cannot be saved. ${PLAIN}`);
  });

  it("mock: says at the Profile field, before the save and after it, that a move of an agent that stores tool choices is not put to a decision for this person, and holds nothing", async () => {
    const of = storing([{ profile: "worker" }, { profile: "analyst" }]);
    of.setToolsChange("require_approval");
    const view = await opened(of);
    chooseMove(view, "analyst");
    // Before the save: the plan of the move is refused at the move, and the Profile field says why and who can ask for it.
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(view.getByTestId("identity-field-error:profile").textContent).toBe(NOT_HELD_CARRIED);
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "analyst" });
    // Saved all the same: the same sentence at the same field, the gateway's words under Details there, no notice
    // that anything waits, nothing moved and no decision open.
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(updates(of)).toBe(2));
    const said = await view.findByTestId("identity-field-error:profile");
    expect(said.textContent).toBe(NOT_HELD_CARRIED);
    expect(within(said.closest("[data-field='profile']") as HTMLElement).getByTestId("identity-refusal-details").textContent).toContain("is not held");
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect(recordOf(of)).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    expect("open_operations" in recordOf(of)).toBe(false);
  });

  it("mock: says at the Labels field that a change of the labels of an agent that stores tool choices is not put to a decision for this person, where the host's rules would have a person decide it", async () => {
    const of = storing([{ every: true }], { team: "core" });
    of.setAuthorityLabels(["team"]);
    of.setAuthorityChange("require_approval");
    const view = await opened(of);
    fireEvent.change(view.getByTestId("identity-label-value:0"), { target: { value: "field" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const said = await view.findByTestId("identity-field-error:labels");
    expect(said.textContent).toBe(NOT_HELD_CARRIED);
    expect(within(said.closest("[data-field='labels']") as HTMLElement).getByTestId("identity-refusal-details").textContent).toContain("is not held");
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect(lastUpdate(of)!.params.set).toEqual({ labels: { team: "field" } });
    expect(recordOf(of).labels).toEqual({ team: "core" });
    expect("open_operations" in recordOf(of)).toBe(false);
  });

  it("mock: refuses a change of a label of an agent that stores tool choices where this person has no right on the agent as the change leaves it, says so in the notice, and reads the open section again", async () => {
    // The access rules give this person the tools of the agents of the desk "north". The label is none the host's
    // rules select by: with no tool choice stored, a change of it would be made.
    const of = storing([{ label: ["desk", "north"] }], { desk: "north" });
    const view = await opened(of);
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
    fireEvent.change(view.getByTestId("identity-label-value:0"), { target: { value: "south" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The gateway refuses it for the tools right: the change would leave the stored choices on an agent this person
    // has no right on. The notice says that the stored choices are the reason, and nothing was changed.
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(CARRIED_NO_ACCESS);
    expect(within(notice).getByTestId("identity-refusal-details").textContent).toContain("access denied: agent.tool_grants.manage");
    expect(lastUpdate(of)!.params.set).toEqual({ labels: { desk: "south" } });
    expect(recordOf(of).labels).toEqual({ desk: "north" });
    // It is the gateway's refusal of this person: the open section is read again by the form. The read is of the
    // agent as its record stands, where this person still has the right: the section stays one to choose in.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect(within(again).queryByTestId("identity-tools-state")).toBeNull();
    expect(within(again).queryAllByTestId(/^identity-tool-choice:/).length).toBeGreaterThan(0);
  });

  it("mock: reads the tools again itself where the plan of a move with tool choices is refused for this person's right: the open section is read-only before anything is saved", async () => {
    const of = team();
    of.setToolsRight([{ profile: "worker" }, { profile: "analyst" }]);
    const view = await opened(of);
    chooseMove(view, "analyst");
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
    // The right is taken from this person while the form is open. A choice made now has the form ask the plan of the
    // move with it, and the gateway refuses that plan for this person.
    of.setToolsRight([]);
    const before = toolsCalls(of).length;
    choose(section, "shell", "enable");
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(view.getByTestId("identity-field-error:profile").textContent).toBe(LOST);
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "analyst", tool_overrides: { families: { shell: "enable" } } });
    // Nothing was saved. The refusal is the gateway's of this person, so the open section is read again by the form
    // itself, and offers nothing now; the choice is said as held back.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(before + 1));
    const again = await settled(view);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(READ_ONLY);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(again).getByTestId("identity-tools-held-back").textContent).toContain(HELD_BACK);
    expect(updates(of)).toBe(0);
  });

  it("mock: says the plain sentence, and nothing of an administrator, where the read gives that kind to a person the gateway judges nothing of: there nobody's request is sent for approval", async () => {
    // The scripted family is told nothing of the caller: an administrator, to whom it says that they may change the
    // tools. A gateway whose rule for tool choices names no one person to approve gives every caller, an
    // administrator too, the same answer as a person judged by right gets: the kind, and no member. The scripted
    // family has no such rule, so the answer is given that shape on its way to the console.
    const of = team();
    of.setToolsCaller({ can_change: true });
    toolsAnswerAs = (answer) => ({ ...answer, can_change: false, change_refusal: { kind: "approval_unavailable" } });
    const view = await opened(of);
    const section = await showTools(view);
    const why = within(section).getByTestId("identity-tools-state-why");
    // The section says that the tools cannot be changed here, and no more: not that an administrator can ask, which
    // would be untrue of this host, and not that a person's approval is what is missing.
    expect(why.textContent).toBe(PLAIN);
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(why.textContent).not.toMatch(/approval|administrator|ask|request/i);
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
  });

  it("mock: offers no choice where the gateway's answer does not say whether this person may change the agent's tools", async () => {
    const of = team();
    // The scripted gateway says that this person may change this agent's tools. The answer reaches the console
    // without that member: nothing said is no permission.
    toolsAnswerAs = ({ can_change: _said, ...rest }) => rest;
    const view = await opened(of);
    const section = await showTools(view);
    const why = within(section).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(PLAIN);
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
    // Another field's change is saved, and names no tool choice.
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "Scout the plain" } });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(of.agents.get("scout").display_name).toBe("Scout the plain"));
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "Scout the plain" });
  });

  it("mock: offers no choice where the gateway's answer says it in a shape the form does not know: a value that is not true, a yes beside a refusal it cannot read, or an answer that lists no tools", async () => {
    // Anything but `true` is not a yes.
    for (const said of ["true", 1, { allowed: true }, null]) {
      const of = team();
      toolsAnswerAs = (answer) => ({ ...answer, can_change: said });
      const view = await opened(of);
      const section = await showTools(view);
      const why = within(section).getByTestId("identity-tools-state-why");
      expect(why.textContent, JSON.stringify(said)).toBe(PLAIN);
      expect(why.getAttribute("data-cause"), JSON.stringify(said)).toBe("caller");
      expect(within(section).queryByTestId(/^identity-tool-choice:/), JSON.stringify(said)).toBeNull();
      cleanup();
    }
    // A yes beside a refusal, here one whose shape the form cannot read, is no permission.
    const both = team();
    toolsAnswerAs = (answer) => ({ ...answer, can_change: true, change_refusal: "ask the host" });
    const second = await opened(both);
    const contradicted = await showTools(second);
    const why = within(contradicted).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(PLAIN);
    expect(why.getAttribute("data-cause")).toBe("contradictory_answer");
    expect(within(contradicted).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    cleanup();
    // An answer that says yes and lists its tools under a name the form does not know is no answer of the read:
    // nothing is shown of it, and nothing offered.
    const unlisted = team();
    toolsAnswerAs = ({ units, ...rest }) => ({ ...rest, can_change: true, tools: units });
    const third = await opened(unlisted);
    const unread = await showTools(third);
    expect(within(unread).getByTestId("identity-tools-unread").textContent).toContain("This agent's tools could not be read.");
    expect(within(unread).queryByTestId("identity-tools-rows")).toBeNull();
    expect(within(unread).queryByTestId(/^identity-tool-choice:/)).toBeNull();
  });

  it("mock: shows nothing of one agent's tools at once when the same form is given another agent, and offers no choice for that one, whose read does not say that this person may change its tools", async () => {
    const of = team();
    // The scripted gateway would say yes for both agents; the read of the second reaches the console without the member.
    of.setToolsRight([{ profile: "worker" }, { profile: "analyst" }]);
    toolsAnswerAs = (answer, asked) => {
      if (asked.name !== "drafter") return answer;
      const { can_change: _said, ...rest } = answer;
      return rest;
    };
    const view = await opened(of);
    const section = await showTools(view);
    choose(section, "shell", "enable");
    expect((within(section).getByTestId("identity-tool-choice:shell:enable") as HTMLInputElement).checked).toBe(true);
    // The same mounted form, and its one Tools field, is given another agent.
    view.rerender(<Form of={of} name="drafter" />);
    // At once, before anything of that agent is read: none of the first agent's rows, no choice, and no read made.
    expect(view.queryByTestId("identity-tools-rows")).toBeNull();
    expect(view.queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(view.queryByTestId("identity-tools-held-back")).toBeNull();
    expect(toolsCalls(of)).toHaveLength(1);
    // Its record read, a person opens its tools: read for this agent, and read-only, since the answer does not say
    // that this person may change them. The choice made for the first agent is not held for this one.
    await waitFor(() => expect((view.getByTestId("identity-field:display_name") as HTMLInputElement).value).toBe("Drafter"));
    const other = await showTools(view);
    expect((toolsCalls(of) as { params: { name: string } }[]).map((call) => call.params.name)).toEqual(["scout", "drafter"]);
    const why = within(other).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(PLAIN);
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(within(other).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(other).queryByTestId("identity-tools-held-back")).toBeNull();
    expect(within(other).queryByTestId(/^identity-tool-unsaved:/)).toBeNull();
    // A save of this agent names it and no tool choice; neither agent's record holds one.
    fireEvent.change(view.getByTestId("identity-field:display_name"), { target: { value: "The drafter" } });
    submitAgentEdit(view.getByTestId("identity-edit:drafter"));
    await waitFor(() => expect(of.agents.get("drafter").display_name).toBe("The drafter"));
    expect(lastUpdate(of)!.params).toMatchObject({ name: "drafter", set: { display_name: "The drafter" } });
    expect(lastUpdate(of)!.params.set).toEqual({ display_name: "The drafter" });
    expect("tool_overrides" in recordOf(of, "scout")).toBe(false);
    expect("tool_overrides" in recordOf(of, "drafter")).toBe(false);
  });

  it("mock: moves an agent that stores tool choices where this person may change its tools as it is and as the move leaves it, and says at the Profile field that they may not where they may not", async () => {
    const storing = (rights: Record<string, unknown>[]) => {
      const of = team();
      of.setToolsRight([{ profile: "worker" }, { profile: "analyst" }]);
      answerOf(of, "meta/identity/update", {
        request_id: "tools-right-move-seed", name: "scout", expected_spec_digest: recordOf(of).spec_digest,
        set: { tool_overrides: { families: { shell: "enable" } } },
      });
      of.setToolsRight(rights);
      return of;
    };
    // No right on the agent as the move leaves it: the plan of the move is refused, and the Profile field says that the
    // stored choices are the reason. The Tools section is not open, so no page was read that says whether the host
    // lists an admin: the sentence stops at the caller, and does not say who else can make the move.
    const of = storing([{ profile: "worker" }]);
    const view = await opened(of);
    chooseMove(view, "analyst");
    await waitFor(() => expect(view.getByTestId("identity-field:profile").getAttribute("aria-invalid")).toBe("true"));
    expect(view.container.textContent).toContain(CARRIED_NO_ACCESS_ALONE);
    expect(view.container.textContent).not.toContain(CARRIED_SOMEONE_CAN_ASK);
    expect(plans(of).at(-1)!.params.set).toEqual({ profile: "analyst" });
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain(CARRIED_NO_ACCESS_ALONE);
    expect(notice.textContent).not.toContain(CARRIED_SOMEONE_CAN_ASK);
    expect(recordOf(of)).toMatchObject({ profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    cleanup();
    // A right on both: the move is made and the stored choice kept.
    const both = storing([{ profile: "worker" }, { profile: "analyst" }]);
    const second = await opened(both);
    chooseMove(second, "analyst");
    await waitFor(() => expect(second.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"));
    submitAgentEdit(second.getByTestId("identity-edit:scout"));
    await waitFor(() => expect(both.agents.get("scout").profile).toBe("analyst"));
    expect(recordOf(both).tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: says a refusal of the change itself, for a person who may no longer change the agent at all, as that and not as a refusal of its tools", async () => {
    const of = team();
    const view = await opened(of);
    choose(await showTools(view), "shell", "enable");
    of.setManageRight([]);
    submitAgentEdit(view.getByTestId("identity-edit:scout"));
    // The gateway refuses the update for its own right, which it asks first. The form's notice says that this person
    // has no access; nothing is said at the Tools field, whose choice was not what was refused.
    const notice = await view.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")?.textContent).toBe("You do not have access to this. Nothing was changed.");
    expect(within(notice).getByTestId("identity-refusal-details").textContent).toContain("access denied: agent.identity.manage");
    expect(view.queryByTestId("identity-tools-error")).toBeNull();
    expect("tool_overrides" in recordOf(of)).toBe(false);
    // It is the gateway's refusal of this person on this agent all the same, so what the open section read before no
    // longer stands: the form reads the tools again itself, and the section is what the gateway says now.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(READ_ONLY);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(again).getByTestId("identity-tools-held-back").textContent).toContain(HELD_BACK);
    expect(view.queryByTestId("identity-tools-error")).toBeNull();
  });
});
