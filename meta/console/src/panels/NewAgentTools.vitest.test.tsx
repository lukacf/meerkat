/**
 * The Tools section of the New agent form: what the chosen profile gives a
 * new agent, family by family, as the gateway's read for a profile alone
 * answers it; and, where the gateway lets the caller, the new agent's own
 * choice per family, sent with the create.
 *
 * EVERY ROW HERE IS A MOCK ROW. The form runs over the scripted identity
 * family (fixtures/scripted-identity-family.cjs), which stands in for a
 * gateway. No row shows a read or a create through a gateway: a create
 * below is a create in the script, and the form is a mock of a form until
 * a create through a gateway has been read back.
 */
import React from "react";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import { CONSOLE_COMMAND_NAMES, consoleCommandMethod } from "../lib/headless";
import { useIdentityChanges, type IdentityCommand } from "../lib/use-identity-changes";
import { NewAgentForm } from "./IdentityChangePanels";

type Family = ReturnType<typeof createScriptedIdentityFamily>;

const ALL = { available: true, canCreate: true, canChange: true, canRemove: true };

/** A family whose second profile is one a person may create from at once, as its first is. */
function family(): Family {
  return createScriptedIdentityFamily({
    now: () => 1_762_000_000_000,
    profiles: [
      { profile: "worker", verdict: "allowed" },
      { profile: "analyst", verdict: "allowed" },
      { profile: "reviewer", verdict: "needs_decision", lines: ["A person decides each new reviewer."] },
    ],
  });
}

/** One call of the family; a method it does not serve fails the row. */
function answerOf(of: Family, method: string, params: Record<string, unknown>) {
  const answer = of.handle(method, params);
  if (!answer) throw new Error(`${method} is no method of the scripted family`);
  return answer;
}

/** Where a row sets it, the read of the tools waits for it: a read that is under way. */
let toolsReadGate: Promise<void> | null = null;
/** The same for the read of an agent's record. */
let recordReadGate: Promise<void> | null = null;
/** Where a row sets it, the read of a profile's tools is answered with THIS profile's: a gateway at fault. */
let toolsAnsweredFor: string | null = null;
/** Where a row sets it, the answer to the read of a profile's tools names no profile: a malformed answer. */
let toolsAnswerUnnamed = false;
/** Where a row sets it, the create is one whose host prepares the new agent: the scripted family answers such a
 * create "pending_preparation" only for a label this form cannot send, so the row's transport adds that label on
 * the way. It stands for a host's own doing, not for anything the form wrote. */
let hostPrepares = false;

/** The New agent form over the scripted family. `served` is whether the gateway says it serves the read of tools. */
function Form({ of, served = true }: { of: Family; served?: boolean }) {
  const run = async (command: IdentityCommand, params: Record<string, unknown>) => {
    if (command === "getAgentRecord" && recordReadGate) await recordReadGate;
    if (command === "getAgentTools" && toolsReadGate) await toolsReadGate;
    let sent = params;
    if (command === "getAgentTools" && toolsAnsweredFor) sent = { profile: toolsAnsweredFor };
    if (command === "createAgent" && hostPrepares) {
      sent = { ...params, agents: (params.agents as Record<string, unknown>[]).map((agent) => ({ ...agent, labels: { preparation: "host" } })) };
    }
    const answer = answerOf(of, consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), sent);
    if (answer.lost) throw new Error("timed out");
    if (answer.error) throw Object.assign(new Error(answer.error.message), { rpcError: answer.error });
    if (command === "getAgentTools" && toolsAnswerUnnamed) {
      const { profile: _named, ...unnamed } = answer.result as Record<string, unknown>;
      return unnamed;
    }
    return answer.result;
  };
  const api = useIdentityChanges({ flags: ALL, readable: true, toolsReadable: served, run, onChanged: () => {} });
  return api ? <NewAgentForm api={api} onClose={() => {}} /> : null;
}

afterEach(() => {
  toolsReadGate = null;
  recordReadGate = null;
  toolsAnsweredFor = null;
  toolsAnswerUnnamed = false;
  hostPrepares = false;
  cleanup();
});

const toolsCalls = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/tools");
const creates = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/create") as
  { params: { agents: Record<string, unknown>[] } }[];
/** The agent of the last create the form sent, as the script got it. */
const lastCreated = (of: Family) => creates(of).at(-1)?.params.agents[0];
/** The record of an agent the script holds; undefined where it holds none of that name. */
const recordOf = (of: Family, name: string) => answerOf(of, "meta/identity/get", { name }).result as Record<string, unknown> | undefined;

/** The form, once the team's profiles are read. */
async function opened(of: Family, props: { served?: boolean } = {}) {
  const view = render(<Form of={of} {...props} />);
  await view.findByTestId("identity-field:profile");
  return view;
}

const chooseProfile = (view: ReturnType<typeof render>, profile: string) => fireEvent.click(view.getByTestId(`identity-profile:${profile}`));
const nameIt = (view: ReturnType<typeof render>, name: string) => fireEvent.change(view.getByTestId("identity-field:name"), { target: { value: name } });
const create = (view: ReturnType<typeof render>) => fireEvent.submit(view.getByTestId("identity-new-agent"));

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

/** Choose `value` for the family `id` in the opened section. */
function choose(section: HTMLElement, id: string, value: "inherit" | "enable") {
  fireEvent.click(within(section).getByTestId(`identity-tool-choice:${id}:${value}`));
}

const chosen = (view: ReturnType<typeof render>, id: string, value: string) =>
  (within(view.getByTestId("identity-tools")).getByTestId(`identity-tool-choice:${id}:${value}`) as HTMLInputElement).checked;

const STORED = "The tool choices made in this form are stored for the new agent. Its first build, at its first message or delivery, takes them.";
const NOT_STORED = "not stored, because it is what the profile already gives; the new agent follows its profile for it.";
const NOT_COMPARED = "Open the new agent to see which tool choices its record holds.";

/** What the notice says of the tool choices of the create, line by line, once it says anything of them. */
const storedLines = async (view: ReturnType<typeof render>) => (await view.findAllByTestId("identity-notice-saved")).map((line) => line.textContent);
/** How often the form read an agent's record, and of whom. */
const recordReads = (of: Family) => of.calls.filter((call: { method: string }) => call.method === "meta/identity/get").map((call: { params: { name?: string } }) => call.params.name);

describe("mock: the Tools section of the New agent form", () => {
  it("mock: keeps a lost Create warning but removes retry after the tool choices change", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    const section = await showTools(view);
    choose(section, "shell", "enable");
    of.scriptNext("meta/identity/create", { fail: "before" });
    create(view);
    await view.findByTestId("identity-retry");
    choose(section, "shell", "inherit");
    expect(view.queryByTestId("identity-retry")).toBeNull();
    expect(view.getByTestId("identity-notice").textContent).toContain("may or may not have been made");
    expect(creates(of)).toHaveLength(1);
    expect(lastCreated(of)).toMatchObject({ tool_overrides: { families: { shell: "enable" } } });
  });

  it("mock: has no Tools section where the gateway does not say that it serves the read", async () => {
    const of = family();
    const view = await opened(of, { served: false });
    chooseProfile(view, "worker");
    expect(view.queryByTestId("identity-tools")).toBeNull();
    // The form creates as it did before: nothing of tools is asked or sent.
    nameIt(view, "clerk");
    create(view);
    await waitFor(() => expect(recordOf(of, "clerk")).toBeTruthy());
    expect(toolsCalls(of)).toEqual([]);
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker" });
  });

  it("mock: reads nothing of tools until a profile is chosen and a person opens the section, and then that profile's alone", async () => {
    const of = family();
    const view = await opened(of);
    // No profile yet: the section says what it waits for, and offers nothing to open.
    const closed = view.getByTestId("identity-tools");
    expect(within(closed).getByTestId("identity-tools-choose-profile").textContent).toBe("Choose a profile to see its tools.");
    expect(within(closed).queryByTestId("identity-tools-open")).toBeNull();
    // A profile chosen reads nothing either.
    chooseProfile(view, "worker");
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-open").textContent).toBe("Show the profile's tools");
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-choose-profile")).toBeNull();
    await act(async () => { await Promise.resolve(); });
    expect(toolsCalls(of)).toEqual([]);
    // Opened, the read names the profile and no agent.
    const section = await showTools(view);
    expect(toolsCalls(of).map((call: { params: unknown }) => call.params)).toEqual([{ profile: "worker" }]);
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    // Opened once, it is not read again on its own: not when the rest of the form is filled in either.
    nameIt(view, "clerk");
    await act(async () => { await Promise.resolve(); });
    expect(toolsCalls(of)).toHaveLength(1);
  });

  it("mock: shows what the profile gives a new agent, with no agent's state, and the choices as the new agent's own", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    const section = await showTools(view);
    const rows = within(section).getAllByTestId(/^identity-tool:/);
    expect(rows.map((row) => row.querySelector(".identity-tools__title")?.textContent)).toEqual([
      "Built-in tools", "Shell", "Messaging", "Memory", "Shared work items", "Team management", "Schedules", "Image generation",
    ]);
    // No row says on or off: there is no agent whose state it could be.
    for (const row of rows) expect(within(row).getByTestId("identity-tool-state").textContent).toBe("No agent yet");
    const builtins = rowOf(section, "builtins");
    expect(builtins.textContent).toContain("As the profile stands, a new agent's first build includes it.");
    expect(builtins.textContent).toContain("A new agent follows the profile. The profile turns it on.");
    const shell = rowOf(section, "shell");
    expect(shell.textContent).toContain("As the profile stands, a new agent's first build does not include it.");
    expect(shell.textContent).toContain("A new agent follows the profile. The profile leaves it off.");
    // The choices are the new agent's, by name; every family starts at the profile's.
    expect(within(shell).getByTestId("identity-tool-choice:shell:enable").parentElement?.textContent).toContain("Enable for the new agent");
    // A row has two choices, and none that takes a family away from what the profile gives.
    expect(within(shell).getAllByTestId(/^identity-tool-choice:shell:/).map((radio) => (radio as HTMLInputElement).value)).toEqual(["inherit", "enable"]);
    expect(within(section).queryByTestId(/^identity-tool-choice:[^:]+:disable$/)).toBeNull();
    expect(section.textContent).not.toMatch(/Disable for/);
    expect(chosen(view, "shell", "inherit")).toBe(true);
    // The section says whose choices these are, and that the shared profile is not changed.
    expect(section.textContent).toContain("What the profile gives a new agent, and the new agent's own choices. The shared profile is not changed here.");
    expect(within(section).getByTestId("identity-tools-notes").textContent)
      .toContain("These choices are the new agent's own. The shared profile is not changed here, and other agents of the profile keep its tools.");
    // Nothing here speaks of an agent that exists.
    expect(section.textContent).not.toMatch(/this agent|the agent has|Read the agent again/i);
    expect(within(section).queryByTestId("identity-tools-reload-agent")).toBeNull();
    // Names and plain words first: the ids are under Details.
    for (const row of rows) expect(row.textContent).not.toMatch(/image_generation|workgraph|builtins|\bmob\b|\bcomms\b/);
    expect(within(section).getByTestId("identity-tools-details").textContent).toContain("image_generation");
    // A choice made is the form's until the agent is created, and its row says so.
    choose(section, "shell", "enable");
    expect(within(section).getByTestId("identity-tool-unsaved:shell").textContent)
      .toBe("Not created yet. Your choice is sent when you create the agent; the state shown here is the profile's.");
    expect(creates(of)).toEqual([]);
  });

  it("mock: model selection leaves tool choices intact for preview and create", async () => {
    const of = createScriptedIdentityFamily({ profiles: [
      { profile: "worker", verdict: "allowed", model: "team/base", model_choices: ["team/fast"] },
    ] });
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    const section = await showTools(view);
    choose(section, "shell", "enable");
    fireEvent.change(view.getByTestId("identity-field:model"), { target: { value: "team/fast" } });
    expect(chosen(view, "shell", "enable")).toBe(true);
    expect(toolsCalls(of)).toHaveLength(1);
    fireEvent.click(view.getByRole("button", { name: "Preview" }));
    await view.findByTestId("identity-create-plan");
    const agent = { name: "clerk", profile: "worker", model: "team/fast", tool_overrides: { families: { shell: "enable" } } };
    expect(of.calls.find((call: { method: string }) => call.method === "meta/identity/plan")?.params.agents).toEqual([agent]);
    expect(creates(of)).toEqual([]);
    create(view);
    expect(await storedLines(view)).toEqual([STORED]);
    expect(lastCreated(of)).toEqual(agent);
    expect(recordOf(of, "clerk")).toMatchObject({ model: "team/fast", model_override: "team/fast" });
  });

  it("mock: creates the agent with the choices made, whole, and says the one sentence after it", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    const section = await showTools(view);
    choose(section, "shell", "enable");
    choose(section, "schedule", "enable");
    // The read of the new agent's record that follows the create is held open.
    let release = () => {};
    recordReadGate = new Promise<void>((resolve) => { release = resolve; });
    create(view);
    const notice = await view.findByTestId("identity-notice");
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker", tool_overrides: { families: { schedule: "enable", shell: "enable" } } });
    // The notice says the create. Of the tool choices it says only that the new agent's record is being read: nothing
    // is said as stored of a record the console has not read.
    expect(notice.querySelector(".identity-notice__title")?.textContent).toBe("clerk is created");
    expect(within(notice).getByTestId("identity-notice-saved-reading").textContent).toBe("Reading what the new agent's record holds of the tool choices.");
    expect(within(notice).queryByTestId("identity-notice-saved")).toBeNull();
    expect(recordReads(of)).toEqual([]);
    // The record read (once, of the new agent), it holds every choice: one sentence, stored, for its first build.
    recordReadGate = null;
    await act(async () => { release(); });
    expect(await storedLines(view)).toEqual([STORED]);
    expect(view.queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(recordReads(of)).toEqual(["clerk"]);
    // Nothing of on or off; the script holds the new agent with its choices, and its profile's tools are what they were.
    expect(view.getByTestId("identity-notice").textContent).not.toMatch(/\b(is on|is off|now has|can use)\b/i);
    expect(recordOf(of, "clerk")!.tool_overrides).toEqual({ families: { schedule: "enable", shell: "enable" } });
    expect(of.profileToolsOf("worker").shell).toBe(false);
    expect(of.profileToolsOf("worker").schedule).toBe(false);
  });

  it("mock: a create with no choice made, or with every choice taken back, carries nothing of tools", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    // The section opened and read, and nothing chosen.
    const section = await showTools(view);
    // A choice made and taken back, one by its own row and one by the reset.
    choose(section, "shell", "enable");
    choose(section, "shell", "inherit");
    choose(section, "schedule", "enable");
    expect(within(section).getByTestId("identity-tools-reset-effects").textContent).toContain("Schedules goes back to the profile.");
    fireEvent.click(within(section).getByTestId("identity-tools-reset"));
    expect(chosen(view, "schedule", "inherit")).toBe(true);
    // The tools are read again and the call is lost. A form that holds no choice needs no read to judge one in: it is not held up.
    of.scriptNext("meta/identity/tools", { fail: "before" });
    await readToolsAgain(view, of);
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-unread")).toBeTruthy();
    create(view);
    const notice = await view.findByTestId("identity-notice");
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker" });
    // Nothing is said of tool choices where none was sent, and no record is read for them.
    await act(async () => { await Promise.resolve(); });
    expect(within(notice).queryByTestId("identity-notice-saved")).toBeNull();
    expect(within(notice).queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(recordReads(of)).toEqual([]);
    expect("tool_overrides" in recordOf(of, "clerk")!).toBe(false);
  });

  it("mock: sends a choice that only restates the profile with the create, and says of it that it is not stored", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    const section = await showTools(view);
    // The choice stays one a person can make, and its hint says what the host does with it.
    expect(rowOf(section, "memory").textContent).toContain("The profile already turns it on: the host keeps this choice as following the profile.");
    choose(section, "memory", "enable");
    create(view);
    const notice = await view.findByTestId("identity-notice");
    // The console drops no choice on its own judgment: the create carries it. The scripted gateway stores nothing of
    // it, and the form says so by what the new agent's record holds: never that a build takes it.
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker", tool_overrides: { families: { memory: "enable" } } });
    expect(notice.querySelector(".identity-notice__title")?.textContent).toBe("clerk is created");
    expect(await storedLines(view)).toEqual([`Memory: ${NOT_STORED}`]);
    expect(view.getByTestId("identity-notice").textContent).not.toContain("first build takes");
    expect("tool_overrides" in recordOf(of, "clerk")!).toBe(false);
  });

  it("mock: says of a create of which the new agent's record holds one choice and not another which is which", async () => {
    // An enable of a family the profile leaves off, beside an enable of one it turns on: the create carries both
    // (the console drops no choice on its own judgment), and the script stores the first and nothing of the second.
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    const section = await showTools(view);
    choose(section, "shell", "enable");
    choose(section, "memory", "enable");
    create(view);
    expect(await storedLines(view)).toEqual([
      "The choice for Shell is stored for the new agent. Its first build, at its first message or delivery, takes it.",
      `Memory: ${NOT_STORED}`,
    ]);
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker", tool_overrides: { families: { memory: "enable", shell: "enable" } } });
    expect(recordOf(of, "clerk")!.tool_overrides).toEqual({ families: { shell: "enable" } });
  });

  it("mock: affirms nothing of the tool choices where the new agent's record cannot be read, or is not the one the create made", async () => {
    // The read of the record that follows the create is lost.
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    choose(await showTools(view), "shell", "enable");
    of.scriptNext("meta/identity/get", { fail: "before" });
    create(view);
    expect(await storedLines(view)).toEqual([NOT_COMPARED]);
    expect(view.queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(view.getByTestId("identity-notice").textContent).not.toContain("first build takes");
    expect(view.getByTestId("identity-notice").querySelector("[data-outcome='done']")).not.toBeNull();
    cleanup();
    // Another writer changes the new agent between the create and the read: it takes the stored enable back. The
    // record then read is another revision than the create's outcome names, and what it lacks is not said as this
    // create's doing.
    const other = family();
    const second = await opened(other);
    chooseProfile(second, "worker");
    nameIt(second, "clerk");
    choose(await showTools(second), "shell", "enable");
    let release = () => {};
    recordReadGate = new Promise<void>((resolve) => { release = resolve; });
    create(second);
    await second.findByTestId("identity-notice-saved-reading");
    answerOf(other, "meta/identity/update", { request_id: "new-agent-other-writer", name: "clerk", expected_spec_digest: recordOf(other, "clerk")!.spec_digest, set: { tool_overrides: {} } });
    recordReadGate = null;
    await act(async () => { release(); });
    expect(await storedLines(second)).toEqual([NOT_COMPARED]);
    expect(second.getByTestId("identity-notice").textContent).not.toContain("not stored");
  });

  it("mock: drops the choices made on one profile when another is chosen, and says so", async () => {
    const of = family();
    of.setProfileTools("analyst", { ...of.profileToolsOf("analyst"), shell: true });
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    choose(await showTools(view), "shell", "enable");
    // Another profile: the section is that profile's, closed, and the choices made on the one before are gone, said.
    chooseProfile(view, "analyst");
    const section = view.getByTestId("identity-tools");
    expect(within(section).queryByTestId("identity-tools-rows")).toBeNull();
    expect(within(section).getByTestId("identity-tools-open")).toBeTruthy();
    expect(within(section).getByTestId("identity-tools-dropped").textContent).toBe("The tool choices made before the profile was changed are dropped. Choose again on the profile chosen now.");
    // Opened, it reads the profile chosen now, and every family is at the profile's.
    const again = await showTools(view);
    expect(toolsCalls(of).map((call: { params: unknown }) => call.params)).toEqual([{ profile: "worker" }, { profile: "analyst" }]);
    expect(chosen(view, "shell", "inherit")).toBe(true);
    expect(rowOf(again, "shell").textContent).toContain("A new agent follows the profile. The profile turns it on.");
    // The create carries nothing of the choices that were dropped.
    create(view);
    await view.findByTestId("identity-notice");
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "analyst" });
    cleanup();
    // A profile changed with no choice made drops nothing, and says nothing; a choice made after takes the line away.
    const plain = family();
    const second = await opened(plain);
    chooseProfile(second, "worker");
    chooseProfile(second, "analyst");
    expect(within(second.getByTestId("identity-tools")).queryByTestId("identity-tools-dropped")).toBeNull();
    choose(await showTools(second), "shell", "enable");
    chooseProfile(second, "worker");
    expect(within(second.getByTestId("identity-tools")).getByTestId("identity-tools-dropped")).toBeTruthy();
    choose(await showTools(second), "schedule", "enable");
    expect(within(second.getByTestId("identity-tools")).queryByTestId("identity-tools-dropped")).toBeNull();
  });

  it("mock: judges a choice in the section a person sees, also on a profile that is chosen again", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    // The tools of the first profile are opened and read; another profile is chosen and not opened; the first again.
    await showTools(view);
    chooseProfile(view, "analyst");
    chooseProfile(view, "worker");
    // A profile chosen again is a section of its own, closed until a person opens it: what was read on the earlier
    // choosing is not shown as if it were read now.
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-rows")).toBeNull();
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-open")).toBeTruthy();
    expect(toolsCalls(of)).toHaveLength(1);
    // No choice was made before the profile was changed: nothing is said as dropped.
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-dropped")).toBeNull();
    // Opened, it is read again, and a choice made in the rows a person sees goes with the create.
    const section = await showTools(view);
    expect(toolsCalls(of).map((call: { params: unknown }) => call.params)).toEqual([{ profile: "worker" }, { profile: "worker" }]);
    choose(section, "shell", "enable");
    create(view);
    expect(await storedLines(view)).toEqual([STORED]);
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker", tool_overrides: { families: { shell: "enable" } } });
    expect(view.getByTestId("identity-notice").textContent).not.toContain("not read at the moment");
    cleanup();
    // With a choice made before the walk: it is dropped at the change of profile, and the line that says so is true
    // of the profile the person is on again.
    const walked = family();
    const second = await opened(walked);
    chooseProfile(second, "worker");
    nameIt(second, "clerk");
    choose(await showTools(second), "schedule", "enable");
    chooseProfile(second, "analyst");
    chooseProfile(second, "worker");
    expect(within(second.getByTestId("identity-tools")).getByTestId("identity-tools-dropped").textContent).toBe("The tool choices made before the profile was changed are dropped. Choose again on the profile chosen now.");
    expect(within(second.getByTestId("identity-tools")).queryByTestId("identity-tools-rows")).toBeNull();
    // The create carries nothing of what was dropped; opened again, every family is at the profile's.
    const again = await showTools(second);
    expect(chosen(second, "schedule", "inherit")).toBe(true);
    expect(within(again).queryByTestId("identity-tool-unsaved:schedule")).toBeNull();
    create(second);
    await waitFor(() => expect(walked.agents.has("clerk")).toBe(true));
    expect(lastCreated(walked)).toEqual({ name: "clerk", profile: "worker" });
  });

  it("mock: shows nothing of an answer that is another profile's than the one asked for, and judges no choice in it", async () => {
    const of = family();
    of.setProfileTools("analyst", { ...of.profileToolsOf("analyst"), shell: true });
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    // The gateway answers the read for "worker" with the tools of "analyst".
    toolsAnsweredFor = "analyst";
    fireEvent.click(view.getByTestId("identity-tools-open"));
    const other = await within(view.getByTestId("identity-tools")).findByTestId("identity-tools-other-profile");
    expect(other.textContent).toBe("The gateway's answer is not for the profile asked for. Its tools are not shown. Read the tools again.");
    // No row of the other profile's is shown under this one, and nothing that looks like a choice.
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-rows")).toBeNull();
    expect(within(view.getByTestId("identity-tools")).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(view.getByTestId("identity-tools").textContent).not.toContain("could not be read");
    // An answer that names no profile at all is no answer for the profile asked either: the same sentence, which
    // does not call it another profile's, and no rows.
    toolsAnsweredFor = null;
    toolsAnswerUnnamed = true;
    const before = toolsCalls(of).length;
    fireEvent.click(view.getByTestId("identity-tools-reread"));
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(before + 1));
    const unnamed = await within(view.getByTestId("identity-tools")).findByTestId("identity-tools-other-profile");
    expect(unnamed.textContent).toBe("The gateway's answer is not for the profile asked for. Its tools are not shown. Read the tools again.");
    expect(unnamed.textContent).not.toMatch(/another profile/);
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-rows")).toBeNull();
    // Read again and answered for the profile asked: the rows, and a choice goes with the create.
    toolsAnswerUnnamed = false;
    const section = await readToolsAgain(view, of);
    expect(within(section).queryByTestId("identity-tools-other-profile")).toBeNull();
    expect(rowOf(section, "shell").textContent).toContain("A new agent follows the profile. The profile leaves it off.");
    choose(section, "shell", "enable");
    create(view);
    await waitFor(() => expect(of.agents.has("clerk")).toBe(true));
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker", tool_overrides: { families: { shell: "enable" } } });
  });

  it("mock: says of a create its host still prepares that the new agent's record is to be opened for its tool choices", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    choose(await showTools(view), "shell", "enable");
    // The create is committed with the host's preparation pending (see `hostPrepares`: the label is the row's, not the form's).
    hostPrepares = true;
    create(view);
    const notice = await view.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='pending_preparation']")).not.toBeNull();
    // The create carried the choices into a record that exists. The form does not compare it now, and says so
    // instead of saying nothing: it affirms no choice as stored.
    expect(await storedLines(view)).toEqual([NOT_COMPARED]);
    expect(view.queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(view.getByTestId("identity-notice").textContent).not.toContain("first build");
    expect(recordReads(of)).toEqual([]);
    cleanup();
    // The same outcome of a create that carried no choice: nothing is said of tool choices.
    const plain = family();
    const second = await opened(plain);
    chooseProfile(second, "worker");
    nameIt(second, "clerk");
    hostPrepares = true;
    create(second);
    const quiet = await second.findByTestId("identity-notice");
    expect(quiet.querySelector("[data-outcome='pending_preparation']")).not.toBeNull();
    await act(async () => { await Promise.resolve(); });
    expect(within(quiet).queryByTestId("identity-notice-saved")).toBeNull();
  });

  it("mock: shows a refusal of one family at that family's row, and keeps the form and its choices", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    choose(await showTools(view), "shell", "enable");
    // After the read, the profile's grant gate comes to name the family: the scripted gateway refuses the enable at the family's field.
    of.setToolGate("worker", ["shell"]);
    create(view);
    const rowError = await within(view.getByTestId("identity-tools")).findByTestId("identity-tool-error:shell");
    expect(rowError.textContent).toBe("This tool needs a grant that has not been given, and a choice made here gives none. The agent was not created.");
    expect(rowOf(view.getByTestId("identity-tools"), "shell").getAttribute("data-invalid")).toBe("true");
    expect(within(view.getByTestId("identity-tools")).getAllByTestId(/^identity-tool-error:/)).toHaveLength(1);
    // At its row, not in the form's notice; the form is open with what the person wrote and chose, and no agent was made.
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect((view.getByTestId("identity-field:name") as HTMLInputElement).value).toBe("clerk");
    expect(chosen(view, "shell", "enable")).toBe(true);
    expect(recordOf(of, "clerk")).toBeUndefined();
    // The gateway's own words are under Details, not in the sentence.
    expect(rowError.textContent).not.toMatch(/unsupported|tool_family/);
    // A refusal of the tool choices as a whole shows at the section's head, and takes the row's place.
    of.scriptNext("meta/identity/create", { refuse: { kind: "invalid_request", field: "agents[0].tool_overrides", problem: "malformed" } });
    create(view);
    const sectionError = await within(view.getByTestId("identity-tools")).findByTestId("identity-tools-error");
    expect(sectionError.textContent)
      .toBe("The team could not read the tool choices as they were sent. The agent was not created; read the profile's tools again and make the choice once more.");
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tool-error:shell")).toBeNull();
    // Another choice takes the refusal away: it was of the create before.
    choose(view.getByTestId("identity-tools"), "schedule", "enable");
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-error")).toBeNull();
    // So does another profile: the refusal was of choices on the profile before, which are dropped with it.
    of.scriptNext("meta/identity/create", { refuse: { kind: "invalid_request", field: "agents[0].tool_overrides", problem: "malformed" } });
    create(view);
    await within(view.getByTestId("identity-tools")).findByTestId("identity-tools-error");
    chooseProfile(view, "analyst");
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-error")).toBeNull();
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-dropped")).toBeTruthy();
    // Without the refused choices the agent is created.
    create(view);
    await waitFor(() => expect(recordOf(of, "clerk")).toBeTruthy());
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "analyst" });
  });

  it("mock: says a refusal that names no field of the tool choices in the form's own notice, in the console's words", async () => {
    // A class the host's rules deny, met at the create (the read allowed the choice).
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    choose(await showTools(view), "shell", "enable");
    of.setToolsChange("deny");
    create(view);
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain("The host's rules do not allow these tool choices for the new agent. The agent was not created.");
    expect(notice.textContent).not.toMatch(/asking again/);
    expect(notice.textContent).not.toMatch(/change_denied/);
    expect(recordOf(of, "clerk")).toBeUndefined();
    cleanup();
    // The console's own refusal of the caller, met at the create: said at the Tools field, where the choice was made,
    // with the gateway's own words under Details, and not in a notice under the form.
    const refused = family();
    const second = await opened(refused);
    chooseProfile(second, "worker");
    nameIt(second, "clerk");
    choose(await showTools(second), "shell", "enable");
    refused.setToolsCaller({ can_change: false });
    create(second);
    const said = await second.findByTestId("identity-tools-error");
    expect(said.textContent).toBe("You may not choose this new agent's tools. The agent was not created. Only someone the host's access settings allow to choose them can.");
    expect(second.getByTestId("identity-tools-error-details").textContent).toContain("access denied: agent.tool_grants.manage");
    expect(second.queryByTestId("identity-notice")).toBeNull();
    expect(recordOf(refused, "clerk")).toBeUndefined();
    // The form read the profile's tools again itself: no choice is offered now, and the one the person made is said
    // as held back, not dropped.
    await waitFor(() => expect(second.queryByTestId("identity-tools-held-back")).not.toBeNull());
    expect(second.queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(second.getByTestId("identity-tools-error").textContent).toBe("You may not choose this new agent's tools. The agent was not created. Only someone the host's access settings allow to choose them can.");
    cleanup();
    // A refusal of another field of the same create is that field's, in the family's own words, and not said of the tools.
    const taken = family();
    taken.seed({ name: "clerk", profile: "worker" });
    const third = await opened(taken);
    chooseProfile(third, "worker");
    nameIt(third, "clerk");
    choose(await showTools(third), "shell", "enable");
    create(third);
    await waitFor(() => expect(third.getByTestId("identity-field:name").getAttribute("aria-invalid")).toBe("true"));
    expect(within(third.getByTestId("identity-tools")).queryByTestId("identity-tools-error")).toBeNull();
    expect(within(third.getByTestId("identity-tools")).queryByTestId(/^identity-tool-error:/)).toBeNull();
    expect(chosen(third, "shell", "enable")).toBe(true);
  });

  it("mock: does not create the agent without its choices where the profile's tools are not read at the moment", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    choose(await showTools(view), "shell", "enable");
    // The tools are read again and the call is lost: the section has nothing to judge the choice in.
    of.scriptNext("meta/identity/tools", { fail: "before" });
    await readToolsAgain(view, of);
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-unread").textContent).toContain("The profile's tools could not be read.");
    create(view);
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent)
      .toContain("The agent is not created. The tool choices made in this form cannot be sent with it: the profile's tools are not read at the moment. Read the tools again, then create the agent.");
    // Nothing was sent: no agent with the choices, and none without them.
    expect(creates(of)).toEqual([]);
    // The read is under way: the same.
    let release = () => {};
    toolsReadGate = new Promise<void>((resolve) => { release = resolve; });
    fireEvent.click(view.getByTestId("identity-tools-reread"));
    await waitFor(() => expect(view.queryByTestId("identity-tools-loading")).not.toBeNull());
    create(view);
    await waitFor(() => expect(view.getByTestId("identity-notice").textContent).toContain("the profile's tools are not read at the moment"));
    expect(creates(of)).toEqual([]);
    // Read and answered, the choice is still the form's, and the create carries it.
    await act(async () => { release(); });
    await settled(view);
    expect(chosen(view, "shell", "enable")).toBe(true);
    create(view);
    await waitFor(() => expect(recordOf(of, "clerk")?.tool_overrides).toEqual({ families: { shell: "enable" } }));
  });

  it("mock: does not create the agent without choices it can no longer send, and lets a person drop them", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    choose(await showTools(view), "shell", "enable");
    // Read again, the gateway no longer lets the caller choose: the section is read-only now, and the form still holds the choice.
    of.setToolsCaller({ can_change: false, change_refusal: { kind: "access_denied" } });
    const section = await readToolsAgain(view, of);
    expect(within(section).getByTestId("identity-tools-state-why").textContent).toBe("You can see the profile's tools but not choose them for a new agent. Only someone the host's access settings allow to choose a new agent's tools can.");
    expect(within(section).queryByTestId("identity-tool-choice:shell:enable")).toBeNull();
    create(view);
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent)
      .toContain("The agent is not created. The tool choices made in this form cannot be sent with it. You can see the profile's tools but not choose them for a new agent. Only someone the host's access settings allow to choose a new agent's tools can.");
    expect(creates(of)).toEqual([]);
    // The section says that it holds choices it cannot send, and offers to drop them: a person is not left with a form that cannot be sent.
    const held = within(view.getByTestId("identity-tools")).getByTestId("identity-tools-held-back");
    expect(held.textContent).toContain("This form holds tool choices that cannot be sent from this section as it is now.");
    // The row shows no choice now: its note names the one the form holds, and says that it cannot be sent and why.
    expect(within(view.getByTestId("identity-tools")).getByTestId("identity-tool-unsaved:shell").textContent)
      .toBe("The choice made in this form (enable) cannot be sent with the create. You can see the profile's tools but not choose them for a new agent. Only someone the host's access settings allow to choose a new agent's tools can.");
    fireEvent.click(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-drop"));
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tools-held-back")).toBeNull();
    expect(within(view.getByTestId("identity-tools")).queryByTestId("identity-tool-unsaved:shell")).toBeNull();
    // Dropped by the person, the agent is created on its profile's tools.
    create(view);
    await waitFor(() => expect(recordOf(of, "clerk")).toBeTruthy());
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker" });
  });

  it("mock: says in the section's own sentence why no choice can be made for a new agent, and creates an agent that made none", async () => {
    const of = family();
    of.setToolsCaller({ can_change: false, change_refusal: { kind: "access_denied" } });
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    const section = await showTools(view);
    const why = within(section).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe("You can see the profile's tools but not choose them for a new agent. Only someone the host's access settings allow to choose a new agent's tools can.");
    expect(why.getAttribute("data-cause")).toBe("caller");
    // The rows are shown as the profile gives them, with nothing that looks like a choice, and no reset.
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(section).queryByTestId("identity-tools-reset")).toBeNull();
    expect(within(section).queryByTestId("identity-tools-held-back")).toBeNull();
    create(view);
    await waitFor(() => expect(recordOf(of, "clerk")).toBeTruthy());
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker" });
  });

  it("mock: says so where the profile's tools are refused or could not be read, and creates an agent that made no choice", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "clerk");
    // A refusal that is the gateway's own: an answer, said in a plain sentence of the profile's tools.
    of.scriptNext("meta/identity/tools", { error: { code: -32030, message: "access denied", data: { kind: "access_denied", action: "agent.view" } } });
    let section = await showTools(view);
    const refused = within(section).getByTestId("identity-tools-refused-sentence");
    expect(refused.textContent).toBe("The gateway answered, and did not show the profile's tools.");
    expect(refused.getAttribute("data-origin")).toBe("gateway");
    // A call that was lost: no answer.
    of.scriptNext("meta/identity/tools", { fail: "before" });
    section = await readToolsAgain(view, of);
    expect(within(section).getByTestId("identity-tools-unread").textContent).toContain("The profile's tools could not be read.");
    // Neither stands in the way of a create that carries no choice.
    create(view);
    await waitFor(() => expect(recordOf(of, "clerk")).toBeTruthy());
    expect(lastCreated(of)).toEqual({ name: "clerk", profile: "worker" });
  });

  it("mock: says nothing of stored tool choices while the create waits for a person's decision", async () => {
    const of = family();
    const view = await opened(of);
    chooseProfile(view, "reviewer");
    nameIt(view, "auditor");
    choose(await showTools(view), "shell", "enable");
    create(view);
    const notice = await view.findByTestId("identity-notice");
    expect(lastCreated(of)).toEqual({ name: "auditor", profile: "reviewer", tool_overrides: { families: { shell: "enable" } } });
    // Nothing is stored yet: the agent does not exist until a person decides.
    expect(of.agents.has("auditor")).toBe(false);
    await act(async () => { await Promise.resolve(); });
    expect(within(notice).queryByTestId("identity-notice-saved")).toBeNull();
    expect(within(notice).queryByTestId("identity-notice-saved-reading")).toBeNull();
    expect(notice.textContent).not.toContain(STORED);
    expect(recordReads(of)).toEqual([]);
  });

  it("mock: gives a new agent no label, so its create is neither refused nor held over one; and says such a refusal, should a gateway answer one, in the console's sentence with the gateway's under Details", async () => {
    // A gateway never makes a new agent with a label its host's rules select by at once: it refuses the create
    // (the label needs a person's decision) or holds it for a person. This form has no field for a label and sends
    // none, so neither answer is reached from it: the create below is made at once under the same rules.
    const of = family();
    of.setAuthorityLabels(["team"]);
    of.setCreateChange("require_approval", { label: ["team", "core"] });
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "courier");
    create(view);
    const made = await view.findByTestId("identity-notice");
    expect(made.querySelector("[data-outcome='done']")).not.toBeNull();
    expect(lastCreated(of)).toEqual({ name: "courier", profile: "worker" });
    expect(recordOf(of, "courier")).toMatchObject({ labels: {} });
    cleanup();
    // The refusal itself, scripted (no request of this form gets it): the form's notice says it in the console's
    // sentence for the kind, the gateway's own words are under Details, and no agent is made.
    const refusing = family();
    refusing.scriptNext("meta/identity/create", { refuse: { kind: "authority_field_needs_approval", key: "team" } });
    const second = await opened(refusing);
    chooseProfile(second, "worker");
    nameIt(second, "porter");
    create(second);
    const notice = await second.findByTestId("identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")?.textContent).toBe("This label is one that is set only with a person's approval. Leave it out.");
    expect(within(notice).getByTestId("identity-refusal-details").textContent)
      .toContain("This label is an authority field, which only a human decision sets: leave it out, or ask under a rule that requires approval.");
    expect(refusing.agents.has("porter")).toBe(false);
  });
});

// What the scripted family answers a person the access rules give the tools of some agents (the fixture's [A24]) was
// SEEN IN PART on a gateway (one pass on a gateway built from this tree, its access rules enforced, the same requests laid beside the mock's).
// The FORM was not run against that gateway: every row here is a MOCK row.
// SEEN, of the scripted answers these rows rest on: the read of a profile alone (yes for a rule that selects none, no
// for a right given by selectors, and the corner with a deny by profile, where the create is then refused); a create
// with tool choices made, or refused for the right on the agent it would make; the read that says a new agent's tool
// choices are not held, and a create refused so where the rule for tool choices would hold it.
// BY SOURCE STILL: a create refused so where the PROFILE's own rule would hold it; a create refused for the create's own
// right, and the read of a profile for a person who may create no agent; a console that takes no tool choices from the
// person at all.
describe("mock: the Tools section of the New agent form for a person the access rules give the tools of some agents (the scripted answers seen on a gateway in part: the group's head says what)", () => {
  const NOT_THIS_ONE = "You may not choose this new agent's tools. The agent was not created. Only someone the host's access settings allow to choose them can.";
  const NONE_TO_CHOOSE = "You can see the profile's tools but not choose them for a new agent. Only someone the host's access settings allow to choose a new agent's tools can.";
  const HELD_BACK = "This form holds tool choices that cannot be sent from this section as it is now.";
  const PLAIN_NEW = "Tool choices cannot be made for a new agent here. The profile's tools are shown as they are.";
  const NOT_HELD_CREATE = "This host requires a person's approval for this new agent, and a new agent's tool choices that you make cannot be sent for approval. The agent was not created. An administrator of this host can ask to create it with them, and that request is sent for approval.";
  /** The access rules give this person the tools of every agent, by a rule that selects none: the one right for which
   * the read of a profile alone says that a new agent's tools may be chosen. */
  const team = () => {
    const of = family();
    of.setToolsRight([{ every: true }]);
    return of;
  };
  /** The access rules give this person the tools of the agents of the profile "worker": a right given by a selector. */
  const selected = () => {
    const of = family();
    of.setToolsRight([{ profile: "worker" }]);
    return of;
  };

  it("mock: offers a new agent's tool choices to a person the access rules give every agent's tools and creates the agent with them, and offers none to a person given the tools of some agents, who creates it on its profile's tools", async () => {
    // Every agent's tools: the choices are offered, and the agent is created with them.
    const of = team();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "courier");
    choose(await showTools(view), "shell", "enable");
    create(view);
    expect(await storedLines(view)).toEqual([STORED]);
    expect(recordOf(of, "courier")).toMatchObject({ tool_overrides: { families: { shell: "enable" } } });
    cleanup();
    // The tools of the agents of one profile: the read of a profile names no agent, and says no to a right given by
    // a selector, for that very profile too. Nothing is offered, and the section says who can choose.
    const some = selected();
    const second = await opened(some);
    chooseProfile(second, "worker");
    nameIt(second, "runner");
    const section = await showTools(second);
    const why = within(section).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(NONE_TO_CHOOSE);
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    // The agent is created on its profile's tools: the create names no tool choice.
    create(second);
    await waitFor(() => expect(recordOf(some, "runner")).toBeTruthy());
    expect(lastCreated(some)).toEqual({ name: "runner", profile: "worker" });
    // Its tools are this person's to change once it exists: the read that names the agent says so.
    expect((answerOf(some, "meta/identity/tools", { name: "runner" }).result as Record<string, unknown>).can_change).toBe(true);
  });

  it("mock: says at the Tools field that this person may not choose this new agent's tools, in the one case the read of a profile cannot foresee, reads the tools again itself, and keeps offering what the gateway still says they may", async () => {
    // A rule that gives every agent's tools beside one that denies those of a profile's agents. The read of a profile
    // names no agent, so a rule that selects cannot answer it: it says yes. The create is judged on the agent it
    // would make.
    const of = family();
    of.setToolsRight([{ every: true }, { deny: true, profile: "analyst" }]);
    const view = await opened(of);
    chooseProfile(view, "analyst");
    nameIt(view, "porter");
    const section = await showTools(view);
    expect(within(section).queryByTestId("identity-tools-state")).toBeNull();
    choose(section, "shell", "enable");
    create(view);
    // Refused: said at the Tools field, where the choice was made, with the gateway's own words under Details. No
    // notice under the form says it, and no agent is made.
    const said = await view.findByTestId("identity-tools-error");
    expect(said.textContent).toBe(NOT_THIS_ONE);
    expect(said.textContent).not.toMatch(/admin|operator|access_denied|tool_grants/i);
    expect(view.getByTestId("identity-tools-error-details").textContent).toContain("access denied: agent.tool_grants.manage");
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect(recordOf(of, "porter")).toBeUndefined();
    expect(lastCreated(of)).toEqual({ name: "porter", profile: "analyst", tool_overrides: { families: { shell: "enable" } } });
    // The form reads the profile's tools again itself, with no click. The gateway still says that this person may
    // make choices for a new agent: the section is as that read says, the refusal stays at the Tools field, and the
    // choice stays as the person made it.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const fresh = await settled(view);
    expect(toolsCalls(of).map((call: { params: unknown }) => call.params)).toEqual([{ profile: "analyst" }, { profile: "analyst" }]);
    expect(within(fresh).queryByTestId("identity-tools-state")).toBeNull();
    expect(view.getByTestId("identity-tools-error").textContent).toBe(NOT_THIS_ONE);
    expect(chosen(view, "shell", "enable")).toBe(true);
    // With the choice taken back, the same agent is created: a create that carries no tool choice is asked no right
    // on the new agent's tools.
    choose(view.getByTestId("identity-tools"), "shell", "inherit");
    create(view);
    await waitFor(() => expect(recordOf(of, "porter")).toBeTruthy());
    expect(lastCreated(of)).toEqual({ name: "porter", profile: "analyst" });
  });

  it("mock: shows a profile's tools read-only, in the plain sentence, where the host's rules would have a person decide a new agent's tool choices: the read does not say whose request would be sent for approval", async () => {
    const of = team();
    of.setToolsChange("require_approval");
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "courier");
    const section = await showTools(view);
    const why = within(section).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe(PLAIN_NEW);
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(why.textContent).not.toMatch(/approval|administrator|tool_grants|nobody/i);
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    // The agent is created on its profile's tools.
    create(view);
    await waitFor(() => expect(recordOf(of, "courier")).toBeTruthy());
    expect(lastCreated(of)).toEqual({ name: "courier", profile: "worker" });
  });

  it("mock: says at the Tools field that a new agent's tool choices are not put to a decision for this person, where the create would wait for one, and makes nothing; without them the create waits for the person", async () => {
    // A profile whose new agents a person decides. The rules allow tool choices at once, so the read of the profile
    // says that this person may make them: what would wait for a person is the create.
    const of = team();
    const view = await opened(of);
    chooseProfile(view, "reviewer");
    nameIt(view, "auditor");
    choose(await showTools(view), "shell", "enable");
    create(view);
    // Refused at the Tools field, in the console's words for this case; the gateway's own under Details. No notice
    // says that anything waits, and nothing does.
    const said = await view.findByTestId("identity-tools-error");
    expect(said.textContent).toBe(NOT_HELD_CREATE);
    expect(said.textContent).not.toMatch(/could not be arranged/);
    expect(view.getByTestId("identity-tools-error-details").textContent).toContain("is not held");
    expect(view.queryByTestId("identity-notice")).toBeNull();
    expect(of.agents.has("auditor")).toBe(false);
    // The form reads the profile's tools again itself. The read speaks of the rules for tool choices, which allow
    // them: the section stays one to choose in, with the refusal at the Tools field and the choice as it was made.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const fresh = await settled(view);
    expect(within(fresh).queryByTestId("identity-tools-state")).toBeNull();
    expect(view.getByTestId("identity-tools-error").textContent).toBe(NOT_HELD_CREATE);
    expect(chosen(view, "shell", "enable")).toBe(true);
    // With the choice taken back, the create is asked of the person who decides new agents of this profile.
    choose(view.getByTestId("identity-tools"), "shell", "inherit");
    create(view);
    await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='pending_decision']")).not.toBeNull());
    expect(lastCreated(of)).toEqual({ name: "auditor", profile: "reviewer" });
    expect(of.agents.has("auditor")).toBe(false);
  });

  it("mock: reads the profile's tools again itself after a create refused because this person's tool choices are not put to a decision: read-only where the host's rules now have a person decide them, the choice said as held back", async () => {
    const of = team();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "courier");
    choose(await showTools(view), "shell", "enable");
    // While the form is open the host's rules come to have a person decide a new agent's tool choices.
    of.setToolsChange("require_approval");
    create(view);
    expect((await view.findByTestId("identity-tools-error")).textContent).toBe(NOT_HELD_CREATE);
    expect(recordOf(of, "courier")).toBeUndefined();
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(PLAIN_NEW);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(view.getByTestId("identity-tools-error").textContent).toBe(NOT_HELD_CREATE);
    expect(within(again).getByTestId("identity-tools-held-back").textContent).toContain(HELD_BACK);
    expect(within(again).getByTestId("identity-tool-unsaved:shell").textContent).toBe(`The choice made in this form (enable) cannot be sent with the create. ${PLAIN_NEW}`);
  });

  it("mock: reads the profile's tools again itself where a create is refused for this person's right on the new agent's tools: read-only where the gateway now lets them choose none, the choice said as held back and not dropped", async () => {
    const of = team();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "courier");
    choose(await showTools(view), "shell", "enable");
    // While the form is open the console stops taking tool choices from this person.
    of.setToolsCaller({ can_change: false, change_refusal: { kind: "access_denied" } });
    create(view);
    // The scripted gateway refuses the create. It is said at the Tools field, and no agent is made.
    expect((await view.findByTestId("identity-tools-error")).textContent).toBe(NOT_THIS_ONE);
    expect(view.getByTestId("identity-tools-error-details").textContent).toContain("access denied: agent.tool_grants.manage");
    expect(recordOf(of, "courier")).toBeUndefined();
    // The form reads the profile's tools again itself: the section is what the gateway says now, read-only, with who
    // can choose, and no choice offered. The refusal stays at the Tools field.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(NONE_TO_CHOOSE);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(view.getByTestId("identity-tools-error").textContent).toBe(NOT_THIS_ONE);
    // The choice is not dropped in silence: the section says that the form holds it, and the row which and why.
    expect(within(again).getByTestId("identity-tools-held-back").textContent).toContain(HELD_BACK);
    expect(within(again).getByTestId("identity-tool-unsaved:shell").textContent).toBe(`The choice made in this form (enable) cannot be sent with the create. ${NONE_TO_CHOOSE}`);
    // The agent is not created without it either, until the person drops it.
    create(view);
    expect((await view.findByTestId("identity-notice")).textContent).toContain("The agent is not created. The tool choices made in this form cannot be sent with it.");
    expect(creates(of)).toHaveLength(1);
    fireEvent.click(within(view.getByTestId("identity-tools")).getByTestId("identity-tools-drop"));
    create(view);
    await waitFor(() => expect(recordOf(of, "courier")).toBeTruthy());
    expect(lastCreated(of)).toEqual({ name: "courier", profile: "worker" });
  });

  it("mock: reads the profile's tools again itself where a create is refused because this person may no longer create an agent: the notice says the refusal, and the section is read-only with the choice held back", async () => {
    const of = team();
    const view = await opened(of);
    chooseProfile(view, "worker");
    nameIt(view, "courier");
    choose(await showTools(view), "shell", "enable");
    // The right to create an agent is taken from this person while the form is open.
    of.setCreateRight(false);
    create(view);
    // The gateway refuses the create for its own right, which it asks first: the form's notice says it, and nothing
    // is said at the Tools field, whose choice was not what was refused.
    const notice = await view.findByTestId("identity-notice");
    expect(within(notice).getByTestId("identity-refusal-details").textContent).toContain("access denied: agent.identity.create");
    expect(view.queryByTestId("identity-tools-error")).toBeNull();
    expect(recordOf(of, "courier")).toBeUndefined();
    // It is the gateway's refusal of this person all the same: the form reads the profile's tools again itself, and
    // the section is what the gateway says now.
    await waitFor(() => expect(toolsCalls(of)).toHaveLength(2));
    const again = await settled(view);
    expect(within(again).getByTestId("identity-tools-state-why").textContent).toBe(NONE_TO_CHOOSE);
    expect(within(again).queryByTestId(/^identity-tool-choice:/)).toBeNull();
    expect(within(again).getByTestId("identity-tools-held-back").textContent).toContain(HELD_BACK);
  });

  it("mock: reads no tools after a create refused by the host's rules, and none where no one opened the section", async () => {
    // A refusal by the host's rules says nothing of this person's right: the section stays as it was read.
    const ruled = team();
    const view = await opened(ruled);
    chooseProfile(view, "worker");
    nameIt(view, "courier");
    choose(await showTools(view), "shell", "enable");
    ruled.setToolsChange("deny");
    create(view);
    await view.findByTestId("identity-notice");
    expect(toolsCalls(ruled)).toHaveLength(1);
    expect(chosen(view, "shell", "enable")).toBe(true);
    cleanup();
    // A section no one opened is not read by the form.
    const of = team();
    of.setCreateRight(false);
    const closed = await opened(of);
    chooseProfile(closed, "worker");
    nameIt(closed, "courier");
    create(closed);
    await closed.findByTestId("identity-notice");
    expect(toolsCalls(of)).toEqual([]);
    expect(closed.getByTestId("identity-tools-open")).toBeTruthy();
  });

  it("mock: shows a profile's tools read-only, saying who can choose them, where the scripted gateway says this person may choose none for a new agent", async () => {
    // A person who may create no agent (a person given the tools of some agents reads the same: the row above).
    const of = team();
    of.setCreateRight(false);
    const view = await opened(of);
    chooseProfile(view, "worker");
    const section = await showTools(view);
    const why = within(section).getByTestId("identity-tools-state-why");
    expect(why.textContent).toBe("You can see the profile's tools but not choose them for a new agent. Only someone the host's access settings allow to choose a new agent's tools can.");
    expect(why.getAttribute("data-cause")).toBe("caller");
    expect(within(section).getAllByTestId(/^identity-tool:/)).toHaveLength(8);
    expect(within(section).queryByTestId(/^identity-tool-choice:/)).toBeNull();
  });
});
