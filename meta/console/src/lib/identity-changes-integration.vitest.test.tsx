/**
 * Long-term agents in the stock console: a person creates, edits, archives,
 * unarchives and removes an agent from the roster, through the console's
 * commands of the `meta/identity/*` family. The scripted family
 * (fixtures/scripted-identity-family.cjs) answers every command in the
 * wire's own shapes. What a viewer is offered is the gateway's answer: the
 * experience read's `identity_changes` section and each agent's two
 * affordances.
 */
import { submitAgentEdit } from "../../fixtures/submit-agent-edit";
import React from "react";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS } from "./contract";
import { consoleCommandMethod, type MetaConsoleTransport } from "./headless";

const SCOPE = "identity-changes-principal";

type Family = ReturnType<typeof createScriptedIdentityFamily>;
type View = ReturnType<typeof render>;

interface Harness extends MetaConsoleTransport {
  commands: Array<{ command: string; method: string; params: Record<string, unknown> }>;
}

/** A console transport over the scripted family: the experience read
 * carries its agents, its section and their affordances, and each command
 * of the family is answered as the console RPC answers it. With
 * `serveFamily` false the gateway serves no method of the family. `inspect`
 * is what the gateway answers the details read of an agent. */
function transport(
  family: Family,
  { serveFamily = true, readOnly = false, inspect }: { serveFamily?: boolean; readOnly?: boolean; inspect?: () => Record<string, unknown> | Promise<Record<string, unknown>> } = {},
): Harness {
  const harness: Harness = {
    commands: [],
    loadExperience: async () => ({
      contract_version: "test",
      runtime_id: "identity-changes-runtime",
      storage_scope: SCOPE,
      console_config: {},
      console_policy: readOnly ? { read_only: true } : {},
      runtime_capabilities: { can_spawn_members: false, can_send_messages: true, can_retire_members: true },
      agent_sidebar: { live_snapshot: { agents: family.experienceAgents() } },
      identity_changes: family.experienceSection(),
      activity_feed: { filter_presets: [], active_preset_id: "all" },
    }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({
      version: "test",
      methods: serveFamily
        ? [...new Set([...Object.values(CONSOLE_RPC_METHODS), ...family.methods])]
        : Object.values(CONSOLE_RPC_METHODS).filter((method) => !method.startsWith("meta/identity/")),
    }) as never,
    queryTimeline: async () => ({ frames: [], available: true }) as never,
    subscribeTimeline: () => () => undefined,
    send: async (input) => ({ interaction_id: "sent", identity: input.identity, cursor: "console:x" }) as never,
    executeCommand: async (input) => {
      const method = consoleCommandMethod(input.command);
      const params = (input.params || {}) as Record<string, unknown>;
      harness.commands.push({ command: input.command, method, params });
      // The requester's own held changes, as the decisions read lists them.
      if (method === CONSOLE_RPC_METHODS.decisionsList) {
        return { command: input.command, accepted: true, result: { decisions: [], statuses: family.decisionStatuses(), unreadable: [] } } as never;
      }
      // The details of an agent: its status, as the gateway answers it.
      if (method === CONSOLE_RPC_METHODS.inspectIdentity && inspect) {
        return { command: input.command, accepted: true, result: await inspect() } as never;
      }
      const answer = family.handle(method, params);
      if (!answer) return { command: input.command, accepted: true, result: {} } as never;
      if (answer.lost) throw new Error(`${method} request timed out`);
      if (answer.error) {
        throw Object.assign(new Error(`${method} RPC error: ${answer.error.message}`), { rpcError: answer.error });
      }
      return { command: input.command, accepted: true, result: answer.result } as never;
    },
  };
  return harness;
}

function seedDock(target: Record<string, unknown>): void {
  window.localStorage.setItem(`meta-console-dock-state:${JSON.stringify(["", SCOPE])}`, JSON.stringify({
    tabs: [{ id: "tab-1", presetId: "single", layout: { kind: "panel", panelId: "panel-1" } }],
    panels: [{ id: "panel-1", mode: "console", target }],
    activeTabId: "tab-1",
    focusedPanelId: "panel-1",
  }));
}

const ROSTER = { id: "roster", kind: "roster", title: "Roster" };

async function openRoster(family: Family, options?: { serveFamily?: boolean; readOnly?: boolean }): Promise<{ view: View; harness: Harness }> {
  seedDock(ROSTER);
  const harness = transport(family, options);
  const view = render(<ConsoleApp baseUrl="" transport={harness} />);
  await view.findByTestId("roster-panel", undefined, { timeout: 5_000 });
  return { view, harness };
}

async function settle(ms: number): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function present(view: View, testId: string): boolean {
  return view.queryByTestId(testId) !== null;
}

async function find(view: View, testId: string): Promise<HTMLElement> {
  return view.findByTestId(testId, undefined, { timeout: 5_000 });
}

async function gone(view: View, testId: string): Promise<void> {
  await waitFor(() => expect(present(view, testId)).toBe(false), { timeout: 5_000 });
}

/** Open an agent's drawer in the roster. */
async function selectAgent(view: View, name: string): Promise<void> {
  const row = await find(view, `roster-row:${name}`);
  fireEvent.click(row.querySelector(".cc-entity__hit") as HTMLElement);
  await find(view, `roster-detail:${name}`);
}

function setField(scope: HTMLElement, testId: string, value: string): void {
  fireEvent.change(within(scope).getByTestId(testId), { target: { value } });
}

/** Show the roster's archived agents: they are read when the person opens
 * them. An open list stays open. */
async function openArchived(view: View): Promise<void> {
  const open = await find(view, "roster-archived-open");
  if (open.getAttribute("aria-expanded") !== "true") fireEvent.click(open);
}

/** Open New agent and wait for the team's profiles. */
async function openNewAgent(view: View): Promise<HTMLElement> {
  fireEvent.click(await find(view, "roster-new-agent"));
  const form = await find(view, "identity-new-agent");
  await within(form).findByTestId("identity-field:profile", undefined, { timeout: 5_000 });
  return form;
}

function calls(family: Family, method: string): Array<Record<string, unknown>> {
  return family.calls.filter((call: { method: string }) => call.method === method).map((call: { params: Record<string, unknown> }) => call.params);
}

/** The notice's own words: its headline and lines, without the collapsed
 * technical details. */
function noticeWords(notice: HTMLElement): string {
  return Array.from(notice.querySelectorAll(".identity-notice__title, .identity-notice__line"))
    .map((node) => node.textContent || "")
    .join(" ");
}

/** The gateway's own sentence of the refusal shown in `scope`, as its
 * Details disclosure holds it: collapsed, so no primary text. */
function detailsOf(scope: Element | null): string {
  const details = scope?.querySelector("details[data-testid='identity-refusal-details']");
  expect(details).not.toBeNull();
  expect((details as HTMLDetailsElement).open).toBe(false);
  expect(details?.querySelector("summary")?.textContent).toBe("Details");
  return details?.querySelector(".identity-refusal__gateway")?.textContent || "";
}

describe("long-term agents in the console", () => {
  beforeEach(() => {
    vi.stubGlobal("localStorage", window.localStorage);
    window.localStorage.clear();
  });
  afterEach(async () => {
    await settle(20);
    cleanup();
    vi.unstubAllGlobals();
    window.localStorage.clear();
  });

  it("previews and creates the same agent with an explicit model from its profile only", async () => {
    const family = createScriptedIdentityFamily({
      profiles: [
        { profile: "worker", verdict: "allowed", model: "team/default", model_choices: ["team/fast", "team/deep"] },
        { profile: "operator", verdict: "not_allowed", model_choices: ["other/private"] },
      ],
    });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const fields = within(form);
    expect(fields.queryByRole("combobox", { name: "Model" })).toBeNull();
    expect((fields.getByTestId("identity-profile:operator") as HTMLInputElement).disabled).toBe(true);
    fireEvent.click(fields.getByTestId("identity-profile:worker"));
    const model = fields.getByRole("combobox", { name: "Model" }) as HTMLSelectElement;
    expect(model.value).toBe("");
    expect(Array.from(model.options, (option) => option.value)).toEqual(["", "team/fast", "team/deep"]);
    expect(model.options[0].textContent).toContain("team/default");
    expect(form.textContent).not.toContain("other/private");
    fireEvent.change(model, { target: { value: "team/deep" } });
    const preview = fields.getByRole("button", { name: "Preview" }) as HTMLButtonElement;
    expect(preview.disabled).toBe(true);
    fireEvent.submit(form);
    expect(calls(family, "meta/identity/create")).toEqual([]);
    setField(form, "identity-field:name", "scout");
    setField(form, "identity-field:display_name", "Scout");
    fireEvent.click(fields.getByTestId("identity-peer:warden"));
    fireEvent.click(preview);
    const plan = await find(view, "identity-create-plan");
    expect(plan.textContent).toContain("Allowed");
    expect(calls(family, "meta/identity/create")).toEqual([]);
    const agents = [{ name: "scout", profile: "worker", display_name: "Scout", peers: ["warden"], model: "team/deep" }];
    expect(calls(family, "meta/identity/plan")).toEqual([{ change: "create", request_id: expect.any(String), agents }]);
    fireEvent.submit(form);
    await find(view, "identity-notice");
    expect(calls(family, "meta/identity/create")).toEqual([{ request_id: expect.any(String), agents }]);
    expect(calls(family, "meta/identity/create")[0].request_id).not.toBe(calls(family, "meta/identity/plan")[0].request_id);
    expect(calls(family, "meta/identity/tools")).toEqual([]);
    view.unmount();
  }, 60_000);

  it("resets the model on profile changes and omits it from both requests when inheriting", async () => {
    const family = createScriptedIdentityFamily({
      profiles: [
        { profile: "worker", verdict: "allowed", model_choices: ["team/shared", "team/fast"] },
        { profile: "analyst", verdict: "needs_decision", lines: ["A person decides."], model: "team/base", model_choices: ["team/shared"] },
      ],
    });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const fields = within(form);
    setField(form, "identity-field:name", "analyst-one");
    fireEvent.click(fields.getByTestId("identity-profile:worker"));
    setField(form, "identity-field:model", "team/shared");
    fireEvent.click(fields.getByRole("button", { name: "Preview" }));
    await find(view, "identity-create-plan");
    fireEvent.click(fields.getByTestId("identity-profile:analyst"));
    expect(fields.queryByTestId("identity-create-plan")).toBeNull();
    const model = fields.getByRole("combobox", { name: "Model" }) as HTMLSelectElement;
    expect(model.value).toBe("");
    expect(Array.from(model.options, (option) => option.value)).toEqual(["", "team/shared"]);
    expect(model.options[0].textContent).toContain("team/base");
    fireEvent.change(model, { target: { value: "team/shared" } });
    fireEvent.change(model, { target: { value: "" } });
    // Options supplied by another profile are not choices on this one.
    model.add(new Option("team/fast", "team/fast"));
    fireEvent.change(model, { target: { value: "team/fast" } });
    expect(model.value).toBe("");
    fireEvent.click(fields.getByRole("button", { name: "Preview" }));
    expect((await find(view, "identity-create-plan")).textContent).toContain("Needs approval");
    expect(family.agents.has("analyst-one")).toBe(false);
    fireEvent.submit(form);
    expect(noticeWords(await find(view, "identity-notice"))).toContain("waiting for approval");
    const agents = [{ name: "analyst-one", profile: "analyst" }];
    expect(calls(family, "meta/identity/plan").at(-1)?.agents).toStrictEqual(agents);
    expect(calls(family, "meta/identity/create")[0].agents).toStrictEqual(agents);
    expect(family.agents.has("analyst-one")).toBe(false);
    view.unmount();
  }, 60_000);

  it("offers no manual model without choices and never carries another profile's selection", async () => {
    const family = createScriptedIdentityFamily({
      profiles: [
        { profile: "worker", verdict: "allowed", model_choices: ["team/special"] },
        { profile: "legacy", verdict: "allowed" },
        { profile: "fixed", verdict: "allowed", model: "team/fixed", model_choices: [] },
      ],
    });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const fields = within(form);
    fireEvent.click(fields.getByTestId("identity-profile:worker"));
    setField(form, "identity-field:model", "team/special");
    for (const profile of ["legacy", "fixed"]) {
      fireEvent.click(fields.getByTestId(`identity-profile:${profile}`));
      expect(fields.queryByRole("combobox", { name: "Model" })).toBeNull();
      expect(fields.queryByRole("textbox", { name: "Model" })).toBeNull();
      expect(form.textContent).not.toContain("team/special");
    }
    expect(form.textContent).toContain("team/fixed");
    setField(form, "identity-field:name", "keeper");
    fireEvent.submit(form);
    await find(view, "identity-notice");
    expect(calls(family, "meta/identity/create")[0].agents).toStrictEqual([{ name: "keeper", profile: "fixed" }]);
    view.unmount();
  }, 60_000);

  const MODEL_PROFILES = [
    { profile: "worker", verdict: "allowed", model_choices: ["team/fast", "team/base"] },
    { profile: "analyst", verdict: "needs_decision", model_choices: ["team/base"] },
  ];

  it.each(["success", "refusal"])("keeps Create feedback on the submitted name and model during a delayed %s", async (outcome) => {
    const family = createScriptedIdentityFamily({ profiles: MODEL_PROFILES });
    const method = "meta/identity/create";
    if (outcome === "refusal") family.scriptNext(method, { refuse: { kind: "change_denied", field: "agents[0].model" } });
    seedDock(ROSTER);
    const harness = transport(family);
    const execute = harness.executeCommand!;
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    harness.executeCommand = async (input) => {
      if (consoleCommandMethod(input.command) === method) await held;
      return execute(input);
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    const form = await openNewAgent(view);
    const fields = within(form);
    fireEvent.click(fields.getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    setField(form, "identity-field:model", "team/fast");
    fields.getByTestId("identity-submit").focus();
    fireEvent.submit(form);
    await fields.findByText("Creating");
    const frozen = Array.from(form.querySelectorAll("input, textarea, select")).every((field) => field.matches(":disabled"));
    expect(fields.getByTestId("identity-cancel").matches(":disabled")).toBe(false);
    // Synthetic changes can reach React even if a disabled fieldset prevents keyboard edits.
    setField(form, "identity-field:name", "other");
    fireEvent.click(fields.getByTestId("identity-profile:analyst"));
    setField(form, "identity-field:model", "team/base");
    fireEvent.submit(form);
    await act(async () => { release(); });
    if (outcome === "success") {
      expect(noticeWords(await find(view, "identity-notice"))).toContain("scout is created");
      expect(family.agents.has("other")).toBe(false);
    } else {
      await find(view, "identity-field-error:model");
      const model = fields.getByTestId("identity-field:model") as HTMLSelectElement;
      expect(model.value).toBe("team/fast");
      expect(model.matches(":disabled")).toBe(false);
      expect(document.activeElement).toBe(model);
      expect((fields.getByTestId("identity-profile:worker") as HTMLInputElement).checked).toBe(true);
      expect((fields.getByTestId("identity-field:name") as HTMLInputElement).value).toBe("scout");
      setField(form, "identity-field:model", "team/base");
      expect(fields.queryByTestId("identity-field-error:model")).toBeNull();
    }
    expect(frozen).toBe(true);
    expect(calls(family, method)).toEqual([{ request_id: expect.any(String), agents: [{ name: "scout", profile: "worker", model: "team/fast" }] }]);
    view.unmount();
  }, 60_000);

  it.each(["name", "model", "profile"])("keeps a lost Create warning but removes the retry after editing the %s", async (field) => {
    const family = createScriptedIdentityFamily({ profiles: MODEL_PROFILES });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const fields = within(form);
    fireEvent.click(fields.getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    setField(form, "identity-field:model", "team/fast");
    family.scriptNext("meta/identity/create", { fail: "after" });
    fireEvent.submit(form);
    await find(view, "identity-retry");
    if (field === "profile") fireEvent.click(fields.getByTestId("identity-profile:analyst"));
    else setField(form, `identity-field:${field}`, field === "name" ? "second" : "team/base");
    const notice = fields.getByTestId("identity-notice");
    expect(noticeWords(notice)).toContain("may or may not have been made");
    expect(noticeWords(notice)).not.toContain("sends the same request");
    expect(fields.queryByTestId("identity-retry")).toBeNull();
    const [original] = calls(family, "meta/identity/create");
    expect(original.agents).toStrictEqual([{ name: "scout", profile: "worker", model: "team/fast" }]);
    expect(calls(family, "meta/identity/create")).toHaveLength(1);
    if (field === "name") {
      fireEvent.click(fields.getByTestId("identity-submit"));
      await waitFor(() => expect(noticeWords(fields.getByTestId("identity-notice"))).toContain("second is created"));
      const [, second] = calls(family, "meta/identity/create");
      expect(second.request_id).not.toBe(original.request_id);
      expect(second.agents).toStrictEqual([{ name: "second", profile: "worker", model: "team/fast" }]);
    }
    view.unmount();
  }, 60_000);

  it("retries an unchanged explicit model with one request ID and commits it only on approval", async () => {
    const family = createScriptedIdentityFamily({ profiles: MODEL_PROFILES });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const fields = within(form);
    fireEvent.click(fields.getByTestId("identity-profile:analyst"));
    setField(form, "identity-field:name", "auditor");
    setField(form, "identity-field:model", "team/base");
    fireEvent.click(fields.getByTestId("identity-preview"));
    await waitFor(() => expect(fields.getByTestId("identity-create-plan").textContent).toContain("Needs approval"));
    const agents = [{ name: "auditor", profile: "analyst", model: "team/base" }];
    expect(calls(family, "meta/identity/plan")[0].agents).toStrictEqual(agents);
    expect(family.decisionStatuses()).toHaveLength(0);
    family.scriptNext("meta/identity/create", { fail: "after" });
    fireEvent.submit(form);
    const retry = await find(view, "identity-retry");
    const [held] = family.decisionStatuses();
    fireEvent.click(retry);
    await waitFor(() => expect(noticeWords(fields.getByTestId("identity-notice"))).toContain("waiting for approval"));
    const creates = calls(family, "meta/identity/create");
    expect(creates).toHaveLength(2);
    expect(creates[0]).toStrictEqual({ request_id: expect.any(String), agents });
    expect(creates[1]).toStrictEqual(creates[0]);
    expect(family.decisionStatuses()).toEqual([held]);
    expect(family.agents.has("auditor")).toBe(false);
    expect(family.decide(held.decision_id, true)).toBe(true);
    expect(family.handle("meta/identity/get", { name: "auditor" }).result).toMatchObject({ model: "team/base", model_override: "team/base" });
    view.unmount();
  }, 60_000);

  it("ignores a late preview and distinguishes an explicit default ID from inheritance", async () => {
    const family = createScriptedIdentityFamily({ profiles: [
      { profile: "worker", verdict: "allowed", model: "team/base", model_choices: ["team/base", "team/fast"] },
    ] });
    seedDock(ROSTER);
    const harness = transport(family);
    const execute = harness.executeCommand!;
    let release = () => {};
    const first = new Promise<void>((resolve) => { release = resolve; });
    harness.executeCommand = async (input) => {
      const answer = await execute(input);
      if (consoleCommandMethod(input.command) === "meta/identity/plan" && calls(family, "meta/identity/plan").length === 1) await first;
      return answer;
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    const form = await openNewAgent(view);
    const fields = within(form);
    fireEvent.click(fields.getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    const preview = fields.getByRole("button", { name: "Preview" });
    fireEvent.click(preview);
    await waitFor(() => expect(calls(family, "meta/identity/plan")).toHaveLength(1));
    expect(calls(family, "meta/identity/plan")[0].agents).toStrictEqual([{ profile: "worker", name: "scout" }]);
    setField(form, "identity-field:model", "team/base");
    await act(async () => { release(); });
    expect(fields.queryByTestId("identity-create-plan")).toBeNull();
    fireEvent.click(preview);
    await waitFor(() => expect(fields.getByTestId("identity-create-plan").textContent).toContain("Allowed"));
    fireEvent.submit(form);
    await find(view, "identity-notice");
    const agents = [{ profile: "worker", name: "scout", model: "team/base" }];
    expect(calls(family, "meta/identity/plan")[1].agents).toStrictEqual(agents);
    expect(calls(family, "meta/identity/create")[0].agents).toStrictEqual(agents);
    view.unmount();
  }, 60_000);

  it.each([
    ["create", "change_denied"], ["plan", "change_denied"],
    ["create", "invalid_request"], ["plan", "invalid_request"],
  ])("focuses a refused model on %s (%s) without changing the profile verdict", async (action, kind) => {
    const family = createScriptedIdentityFamily({ profiles: [
      { profile: "worker", verdict: "allowed", model_choices: ["team/fast"] },
      { profile: "analyst", verdict: "allowed", model_choices: ["team/base"] },
    ] });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const fields = within(form);
    fireEvent.click(fields.getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    setField(form, "identity-field:model", "team/fast");
    const method = `meta/identity/${action}`;
    family.scriptNext(method, { refuse: { kind, field: "agents[0].model", detail: "Choose another model." } });
    const button = fields.getByTestId(action === "plan" ? "identity-preview" : "identity-submit");
    button.focus();
    fireEvent.click(button);
    const refusal = await fields.findByTestId("identity-field-error:model");
    expect(calls(family, method)[0].agents).toStrictEqual([{ name: "scout", profile: "worker", model: "team/fast" }]);
    expect(calls(family, "meta/identity/create")).toHaveLength(action === "plan" ? 0 : 1);
    expect(refusal.textContent).toContain(kind === "change_denied" ? "do not allow" : "not valid");
    const worker = fields.getByTestId("identity-profile:worker") as HTMLInputElement;
    expect(worker.disabled).toBe(false);
    expect(worker.checked).toBe(true);
    expect(worker.closest("label")?.textContent).toContain("Allowed");
    const model = fields.getByTestId("identity-field:model");
    expect(document.activeElement).toBe(model);
    expect(model.getAttribute("aria-invalid")).toBe("true");
    expect(model.getAttribute("aria-describedby")?.split(" ")).toContain(refusal.id);
    expect(family.agents.has("scout")).toBe(false);
    fireEvent.click(fields.getByTestId("identity-profile:analyst"));
    expect(fields.queryByTestId("identity-field-error:model")).toBeNull();
    expect((fields.getByTestId("identity-field:model") as HTMLSelectElement).value).toBe("");
    view.unmount();
  }, 60_000);

  it.each([false, true])("shows the configured model from the record, with explicit override: %s", async (explicit) => {
    const family = createScriptedIdentityFamily({ profiles: [{ profile: "worker", verdict: "allowed", model: "team/profile" }] });
    family.seed({ name: "keeper", profile: "worker", ...(explicit ? { model_override: "team/explicit" } : {}) });
    seedDock({ id: "inspect:keeper", kind: "identity-inspect", title: "Keeper details", identity: "keeper", memberId: "keeper" });
    const view = render(<ConsoleApp baseUrl="" transport={transport(family)} />);
    const record = await find(view, "inspect-record:keeper");
    expect(record.textContent).toContain("Configured model");
    expect(record.textContent).toContain(explicit ? "team/explicit" : "team/profile");
    expect(record.textContent).toContain(explicit ? "Agent override" : "Profile default");
    expect(record.textContent).not.toMatch(/running model|currently using/i);
    expect(calls(family, "meta/identity/directory")).toHaveLength(0);
    view.unmount();
  }, 60_000);

  it("a_person_creates_edits_archives_and_removes_an_agent_in_the_console", async () => {
    const family = createScriptedIdentityFamily();
    const { view } = await openRoster(family);

    // New agent: a profile of the directory, a name, and what it starts with.
    const form = await openNewAgent(view);
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    setField(form, "identity-field:display_name", "Scout");
    setField(form, "identity-field:instructions:0", "Scout the archive.");
    fireEvent.click(within(form).getByTestId("identity-peer:warden"));
    setField(form, "identity-field:first_message", "Introduce yourself.");
    fireEvent.submit(form);
    let notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Scout is created");
    const created = calls(family, "meta/identity/create");
    expect(created).toHaveLength(1);
    expect(created[0]).toEqual({
      request_id: expect.stringMatching(/\S/),
      agents: [{
        name: "scout",
        profile: "worker",
        display_name: "Scout",
        instructions: ["Scout the archive."],
        first_message: "Introduce yourself.",
        peers: ["warden"],
      }],
    });
    // The roster lists the new agent like every other.
    expect((await find(view, "roster-row:scout")).textContent).toContain("Scout");
    fireEvent.click(view.getByTestId("identity-cancel"));
    await gone(view, "identity-new-agent");

    // Edit: against the record read when the form opened, only what changed.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:edit"));
    const edit = await find(view, "identity-edit:scout");
    await within(edit).findByTestId("identity-field:display_name", undefined, { timeout: 5_000 });
    const digest = family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
    setField(edit, "identity-field:display_name", "Chief scout");
    setField(edit, "identity-field:instructions:0", "Scout the vault.");
    submitAgentEdit(edit);
    notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("is updated");
    expect(noticeWords(notice)).toContain("reach the agent at its next run");
    expect(within(edit).getByTestId("identity-open-details")).toBeTruthy();
    expect(calls(family, "meta/identity/update")).toEqual([{
      request_id: expect.stringMatching(/\S/),
      name: "scout",
      expected_spec_digest: digest,
      set: { display_name: "Chief scout", instructions: ["Scout the vault."] },
    }]);
    await waitFor(() => expect(view.getByTestId("roster-row:scout").textContent).toContain("Chief scout"), { timeout: 5_000 });
    fireEvent.click(view.getByTestId("identity-cancel"));

    // Archive: it leaves the roster and is listed as archived.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    let confirm = await find(view, "identity-confirm:scout:archive");
    expect(confirm.textContent).toContain("Archive Chief scout?");
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Chief scout is archived");
    await gone(view, "roster-row:scout");
    await openArchived(view);
    expect((await find(view, "roster-archived:scout")).textContent).toContain("Chief scout");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // Unarchive: it is back in the roster.
    fireEvent.click(view.getByTestId("roster-archived-action:scout:unarchive"));
    confirm = await find(view, "identity-confirm:scout:unarchive");
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Chief scout is back");
    await find(view, "roster-row:scout");
    await gone(view, "roster-archived:scout");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // Remove: the confirmation says it is for good and names archive as
    // the reversible choice.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:remove"));
    confirm = await find(view, "identity-confirm:scout:remove");
    expect(confirm.textContent).toContain("Its name can never be used again");
    expect(confirm.textContent).toContain("Archive is the reversible choice");
    expect(within(confirm).queryByTestId("identity-confirm-archive-instead")).not.toBeNull();
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Chief scout is removed");
    expect(noticeWords(notice)).toContain("can never be used again");
    await gone(view, "roster-row:scout");
    expect(family.agents.has("scout")).toBe(false);

    // Each action was one request under its own id.
    const ids = ["create", "update", "archive", "unarchive", "remove"].flatMap((change) =>
      calls(family, `meta/identity/${change}`).map((params) => params.request_id));
    expect(ids).toHaveLength(5);
    expect(new Set(ids).size).toBe(5);
    view.unmount();
  }, 60_000);

  it("no_origin_badge_and_no_id_as_primary_text", async () => {
    // One agent the host configured (its record names nobody who asked), one
    // an agent asked for, one a person asked for.
    const family = createScriptedIdentityFamily();
    const key = 'principal:["human","example","dana"]';
    family.seed({
      name: "courier", display_name: "The courier", profile: "worker",
      provenance: { entered: "adopted", requester_kind: "human", requester: key, at_ms: 1_762_000_000_000, consent: { form: "decided" } },
    });
    // Two agents without a display name, one of them archived.
    family.seed({ name: "night-desk", profile: "worker" });
    family.seed({ name: "old-desk", profile: "worker", archived: true });
    const { view } = await openRoster(family);
    await find(view, "roster-row:warden");

    // The roster shows every agent the same way: the same parts, the same
    // marks, whoever asked for it.
    const shape = (node: Element): string => {
      const attributes = Array.from(node.attributes)
        .map((attribute) => attribute.name)
        .filter((name) => name.startsWith("data-") || name === "class" || name === "role")
        .sort()
        .map((name) => (name === "class" ? `class=${node.getAttribute("class")}` : name));
      return `${node.tagName}[${attributes.join(",")}](${Array.from(node.children).map(shape).join("")})`;
    };
    const rows = ["helper", "warden", "courier"].map((name) => view.getByTestId(`roster-row:${name}`));
    expect(shape(rows[1])).toBe(shape(rows[0]));
    expect(shape(rows[2])).toBe(shape(rows[0]));
    const roster = view.getByTestId("roster-panel");
    const origin = /\b(created|configured|declared|adopted|imported|store.owned|origin|custody|provenance|entered)\b/i;
    expect(roster.textContent || "").not.toMatch(origin);
    for (const node of Array.from(roster.querySelectorAll("*"))) {
      for (const attribute of Array.from(node.attributes)) {
        expect(`${attribute.name}=${attribute.value}`).not.toMatch(origin);
      }
    }
    // The name people read is the display name; the id is a tooltip.
    expect(rows[1].querySelector(".cc-entity__title")?.textContent).toBe("The warden");

    // The drawers of two agents that were asked for at run time, one by an
    // agent and one by a person, offer the same controls. The drawer of the
    // agent the host configured offers every control but the three changes
    // the gateway does not offer for it, and says no word of why.
    const controls: string[][] = [];
    for (const name of ["helper", "warden", "courier"]) {
      await selectAgent(view, name);
      const drawer = view.getByTestId(`roster-detail:${name}`);
      expect(drawer.textContent || "").not.toMatch(origin);
      controls.push(Array.from(drawer.querySelectorAll("[data-testid]"))
        .map((node) => (node.getAttribute("data-testid") || "").split(name).join("<agent>")));
    }
    const changes = ["roster-action:<agent>:edit", "roster-action:<agent>:archive", "roster-action:<agent>:remove"];
    expect(controls[1]).toEqual(expect.arrayContaining(changes));
    expect(controls[2]).toEqual(controls[1]);
    expect(controls[0]).toEqual(controls[1].filter((control) => !changes.includes(control)));

    // A change's outcome names the agent as people know it; ids stay in
    // Technical details.
    const form = await openNewAgent(view);
    // An agent without a display name reads by its name in words, in the
    // roster, among the peers and among the archived agents alike; the name
    // itself is a tooltip.
    expect(view.getByTestId("roster-row:night-desk").querySelector(".cc-entity__title")?.textContent).toBe("Night desk");
    const peer = within(form).getByTestId("identity-peer:night-desk").closest("label");
    expect(peer?.querySelector(".identity-form__option-name")?.textContent).toBe("Night desk");
    expect(peer?.querySelector("[title='night-desk']")).not.toBeNull();
    await openArchived(view);
    expect((await find(view, "roster-archived:old-desk")).querySelector(".identity-archived__name")?.textContent).toBe("Old desk");
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    setField(form, "identity-field:display_name", "Scout");
    fireEvent.submit(form);
    const notice = await find(view, "identity-notice");
    const operationId = family.handle("meta/identity/operation", { request_id: calls(family, "meta/identity/create")[0].request_id }).result.operation_id;
    expect(notice.querySelector(".identity-notice__title")?.textContent).toBe("Scout is created");
    expect(noticeWords(notice)).not.toContain(operationId);
    expect(noticeWords(notice)).not.toMatch(/sha256:|\bcommitted\b|\bseated\b/);
    const idNodes = Array.from(notice.querySelectorAll("*")).filter((node) =>
      Array.from(node.childNodes).some((child) => child.nodeType === 3 && (child.textContent || "").includes(operationId)));
    expect(idNodes.length).toBeGreaterThan(0);
    for (const node of idNodes) expect(node.closest(".cc-tech")).not.toBeNull();
    view.unmount();
    cleanup();

    // The details pane: who asked and when, as a record.
    const record = async (name: string): Promise<HTMLElement> => {
      window.localStorage.clear();
      seedDock({ id: `inspect:${name}`, kind: "identity-inspect", title: `${name} details`, identity: name, memberId: name });
      const details = render(<ConsoleApp baseUrl="" transport={transport(family)} />);
      await details.findByTestId(`inspect-panel:${name}`, undefined, { timeout: 5_000 });
      return details.findByTestId(`inspect-record:${name}`, undefined, { timeout: 5_000 });
    };
    const warden = await record("warden");
    const facts = (section: HTMLElement) => section.querySelector(".cc-kv")?.textContent || "";
    expect(facts(warden)).toContain("Asked for by");
    // An agent is named as the roster names it.
    expect(facts(warden)).toContain("Helper");
    expect(facts(warden)).toContain("Allowed by the host's rules");
    expect(warden.textContent || "").not.toMatch(origin);
    expect(facts(warden)).not.toMatch(/sha256:/);
    cleanup();

    // A person is named as a decision's requester is. The person's key is
    // shown nowhere: not as text, and not behind a tooltip or any other
    // attribute.
    const courier = await record("courier");
    expect(facts(courier)).toContain("dana");
    expect(facts(courier)).toContain("Approved by a person");
    expect(courier.textContent || "").not.toContain(key);
    for (const node of [courier, ...Array.from(courier.querySelectorAll("*"))]) {
      for (const attribute of Array.from(node.attributes)) {
        expect(`${attribute.name}=${attribute.value}`).not.toContain("principal:");
      }
    }
    expect(courier.textContent || "").not.toMatch(origin);
    cleanup();

    // An agent whose record names nobody shows no line of who asked.
    const helper = await record("helper");
    expect(facts(helper)).not.toContain("Asked for by");
    expect(helper.textContent || "").not.toMatch(origin);
  }, 60_000);

  it("buttons_follow_the_backend_flags", async () => {
    const CONTROLS = {
      new: "roster-new-agent",
      edit: "roster-action:warden:edit",
      archive: "roster-action:warden:archive",
      remove: "roster-action:warden:remove",
      unarchive: "roster-archived-action:oldhand:unarchive",
      archivedRemove: "roster-archived-action:oldhand:remove",
    } as const;
    type Control = keyof typeof CONTROLS;
    const all = Object.keys(CONTROLS) as Control[];
    const cases: Array<{ off: string; hidden: Control[]; apply: (family: Family) => void }> = [
      { off: "nothing", hidden: [], apply: () => {} },
      { off: "identity_changes.available", hidden: all, apply: (family) => { family.flags.available = false; } },
      { off: "identity_changes.can_create", hidden: ["new"], apply: (family) => { family.flags.can_create = false; } },
      { off: "identity_changes.can_change", hidden: ["edit", "archive", "unarchive"], apply: (family) => { family.flags.can_change = false; } },
      { off: "identity_changes.can_remove", hidden: ["remove", "archivedRemove"], apply: (family) => { family.flags.can_remove = false; } },
      { off: "affordances.can_change_identity", hidden: ["edit", "archive"], apply: (family) => family.setAffordances("warden", { can_change_identity: false }) },
      { off: "affordances.can_remove_identity", hidden: ["remove"], apply: (family) => family.setAffordances("warden", { can_remove_identity: false }) },
    ];
    for (const entry of cases) {
      window.localStorage.clear();
      const family = createScriptedIdentityFamily();
      family.seed({ name: "oldhand", display_name: "Old hand", archived: true });
      entry.apply(family);
      const { view } = await openRoster(family);
      await selectAgent(view, "warden");
      await openArchived(view);
      await find(view, "roster-archived:oldhand");
      const shown = all.filter((control) => present(view, CONTROLS[control]));
      expect({ off: entry.off, shown }).toEqual({ off: entry.off, shown: all.filter((control) => !entry.hidden.includes(control)) });
      // Where no change is offered the archived agents are still listed:
      // the console reads, and sends no change.
      if (entry.off === "identity_changes.available") {
        expect(view.getByTestId("roster-archived:oldhand").textContent).toContain("Old hand");
        expect(family.calls.map((call: { method: string }) => call.method).every((method: string) =>
          method === "meta/identity/list" || method === "meta/identity/get" || method === "meta/identity/operation")).toBe(true);
      }
      // Remove offers "Archive instead" only to a viewer who may archive
      // the agent.
      if (entry.off === "nothing" || entry.off === "affordances.can_change_identity") {
        fireEvent.click(view.getByTestId("roster-action:warden:remove"));
        const confirm = await find(view, "identity-confirm:warden:remove");
        expect(within(confirm).queryByTestId("identity-confirm-archive-instead") !== null).toBe(entry.off === "nothing");
      }
      view.unmount();
      cleanup();
    }

    // A read-only console offers no change, whatever the section says; the
    // archived agents are still listed.
    window.localStorage.clear();
    const fixed = createScriptedIdentityFamily();
    fixed.seed({ name: "oldhand", display_name: "Old hand", archived: true });
    const readOnly = await openRoster(fixed, { readOnly: true });
    await selectAgent(readOnly.view, "warden");
    await openArchived(readOnly.view);
    await find(readOnly.view, "roster-archived:oldhand");
    expect(all.filter((control) => present(readOnly.view, CONTROLS[control]))).toEqual([]);
    readOnly.view.unmount();
    cleanup();

    // A gateway that serves no method of the family: the console reads
    // nothing of it and shows nothing of it, whatever the section says.
    window.localStorage.clear();
    const unserved = createScriptedIdentityFamily();
    unserved.seed({ name: "oldhand", display_name: "Old hand", archived: true });
    unserved.flags.available = false;
    const { view } = await openRoster(unserved, { serveFamily: false });
    await selectAgent(view, "warden");
    await settle(300);
    expect(all.filter((control) => present(view, CONTROLS[control]))).toEqual([]);
    expect(present(view, "roster-archived")).toBe(false);
    expect(present(view, "roster-archived-open")).toBe(false);
    expect(unserved.calls).toEqual([]);
    view.unmount();
  }, 120_000);

  it("an_agent_the_gateway_offers_no_change_of_has_no_edit_archive_or_remove", async () => {
    // The gateway says per agent whether the viewer may change it at run
    // time: not an agent its host configures, not a side chat, not a helper
    // an agent started. The console offers a change exactly where it says
    // so, in the roster and in the agent's details.
    const family = createScriptedIdentityFamily();
    family.seedMember({ identity: "warden-side", label: "Side chat", side_chat_of: "warden" });
    family.seedMember({ identity: "errand", label: "Errand", labels: { spawned_by: "warden" } });
    // A member whose row carries no affordance at all: an older gateway's.
    family.seedMember({ identity: "old-timer", label: "Old timer", affordances: undefined });
    const CHANGES = ["edit", "archive", "remove"];
    const { view } = await openRoster(family);
    for (const name of ["helper", "warden-side", "errand", "old-timer"]) {
      await selectAgent(view, name);
      expect(CHANGES.filter((change) => present(view, `roster-action:${name}:${change}`))).toEqual([]);
    }
    // The agent that was asked for at run time has all three.
    await selectAgent(view, "warden");
    expect(CHANGES.filter((change) => present(view, `roster-action:warden:${change}`))).toEqual(CHANGES);
    // Nothing of the family was sent for the agents without a change.
    expect(family.calls.filter((call: { method: string }) => !["meta/identity/get", "meta/identity/list"].includes(call.method))).toEqual([]);
    view.unmount();
    cleanup();

    // The same in an agent's details.
    for (const [name, offered] of [["helper", false], ["warden-side", false], ["errand", false], ["warden", true]] as const) {
      window.localStorage.clear();
      seedDock({ id: `inspect:${name}`, kind: "identity-inspect", title: `${name} details`, identity: name, memberId: name });
      const details = render(<ConsoleApp baseUrl="" transport={transport(family)} />);
      await details.findByTestId(`inspect-panel:${name}`, undefined, { timeout: 5_000 });
      await settle(100);
      const menu = details.queryByTestId(`inspect-menu:${name}`);
      if (menu) fireEvent.click(menu);
      expect({ name, changes: CHANGES.filter((change) => present(details, `inspect-action:${name}:${change}`)) })
        .toEqual({ name, changes: offered ? CHANGES : [] });
      details.unmount();
      cleanup();
    }
  }, 60_000);

  it("a_refusal_is_shown_at_its_field_with_its_sentence", async () => {
    const family = createScriptedIdentityFamily();
    // The script offers the changes of the configured agent too, so that
    // the gateway's refusal of one is reached (see below).
    family.setAffordances("helper", { can_change_identity: true, can_remove_identity: true });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));

    // A name that is taken: the console's sentence, at the name, and the
    // gateway's own behind Details.
    setField(form, "identity-field:name", "warden");
    within(form).getByTestId("identity-submit").focus();
    fireEvent.submit(form);
    const atName = await find(view, "identity-field-error:name");
    expect(atName.textContent).toBe("This name is taken. Choose another; a removed agent's name is never free again.");
    expect(detailsOf(form.querySelector("[data-field='name']")))
      .toBe("The name is taken: choose another. A removed agent's name is never available again.");
    expect(form.querySelector("[data-field='name']")?.getAttribute("data-invalid")).toBe("true");
    expect(within(form).getByTestId("identity-field:name").getAttribute("aria-invalid")).toBe("true");
    const rejected = within(form).getByTestId("identity-field:name");
    expect(document.activeElement).toBe(rejected);
    expect(rejected.getAttribute("aria-describedby")?.split(" ")).toContain(atName.id);
    expect(form.textContent).not.toContain("name_taken");
    expect(present(view, "identity-notice")).toBe(false);
    // Changing the field takes its refusal away.
    setField(form, "identity-field:name", "scout");
    expect(present(view, "identity-field-error:name")).toBe(false);

    // A refusal that names the first message shows there.
    family.scriptNext("meta/identity/create", {
      refuse: {
        kind: "unsupported",
        field: "agents[0].first_message",
        feature: "a first message on a governed runtime",
        detail: "A governed runtime does not start an agent with a first message: leave it out.",
      },
    });
    setField(form, "identity-field:first_message", "Hello.");
    fireEvent.submit(form);
    expect((await find(view, "identity-field-error:first_message")).textContent)
      .toBe("This change needs something this version does not support. Leave it out.");
    expect(detailsOf(form.querySelector("[data-field='first_message']")))
      .toBe("A governed runtime does not start an agent with a first message: leave it out.");
    expect(form.textContent).not.toContain("unsupported");

    // A peer the gateway refuses (it is gone, or none this viewer may
    // name: the gateway says the same of both) shows at the peers.
    family.scriptNext("meta/identity/create", { refuse: { kind: "peer_unknown", field: "agents[0].peers[0]" } });
    setField(form, "identity-field:first_message", "");
    fireEvent.click(within(form).getByTestId("identity-peer:warden"));
    fireEvent.submit(form);
    expect((await find(view, "identity-field-error:peers")).textContent)
      .toBe("This peer is not an agent of this team that you can name. Pick another agent.");
    expect(detailsOf(form.querySelector("[data-field='peers']")))
      .toBe("The peer is no agent you may name: list agents of the mob, or other agents of the same request.");
    fireEvent.click(within(form).getByTestId("identity-peer:warden"));
    expect(present(view, "identity-field-error:peers")).toBe(false);

    // A refusal of the request as a whole is the form's own notice.
    family.scriptNext("meta/identity/create", { refuse: { kind: "change_denied", change: "create" } });
    setField(form, "identity-field:first_message", "");
    fireEvent.submit(form);
    const whole = await find(view, "identity-notice");
    expect(whole.querySelector("[data-outcome='refused']")?.textContent)
      .toBe("The host's rules do not allow you this change. It was not made, and asking again changes nothing.");
    expect(detailsOf(whole)).toBe("The host's rules deny this change for you: it was not made, and repeating it changes nothing.");
    expect(whole.textContent).not.toContain("change_denied");
    expect(present(view, "identity-retry")).toBe(false);
    expect(family.agents.has("scout")).toBe(false);
    fireEvent.click(view.getByTestId("identity-cancel"));

    // An agent the host's configuration declares. The gateway offers no
    // change of it; one that offers it all the same (an older gateway, or a
    // change that crosses the agent's release from configuration: this
    // row's script) refuses the change when it is sent, and the console
    // says so in its own words. What the gateway says of other ways is
    // behind Details.
    await selectAgent(view, "helper");
    fireEvent.click(await find(view, "roster-action:helper:edit"));
    const edit = await find(view, "identity-edit:helper");
    await within(edit).findByTestId("identity-field:display_name", undefined, { timeout: 5_000 });
    setField(edit, "identity-field:display_name", "Chief helper");
    submitAgentEdit(edit);
    const refused = await find(view, "identity-notice");
    expect(refused.querySelector("[data-outcome='refused']")?.textContent)
      .toBe("This agent is set up in the host's configuration and cannot be changed here. Change it in the configuration.");
    expect(noticeWords(refused)).not.toContain("adopt");
    expect(detailsOf(refused)).toContain("declared by the host's configuration");
    expect(refused.textContent).not.toContain("owner_read_only");

    // A refusal that names a field of the update shows at that field.
    fireEvent.click(view.getByTestId("identity-cancel"));
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:edit"));
    const wardenEdit = await find(view, "identity-edit:warden");
    await within(wardenEdit).findByTestId("identity-field:display_name", undefined, { timeout: 5_000 });
    family.scriptNext("meta/identity/update", { refuse: { kind: "profile_unknown", field: "set.profile", profile: "reviewer" } });
    fireEvent.click(within(wardenEdit).getByTestId("identity-profile:reviewer"));
    submitAgentEdit(wardenEdit);
    expect((await find(view, "identity-field-error:profile")).textContent)
      .toBe("This team has no such profile. Pick one of the team's profiles.");
    expect(detailsOf(wardenEdit.querySelector("[data-field='profile']")))
      .toBe("The mob has no profile of this name: name one of the mob's profiles.");
    fireEvent.click(view.getByTestId("identity-cancel"));

    // An agent that is gone when the question of its change opens: the
    // question's own read says nothing of it. Confirm reads the record, the
    // read is refused, its sentence shows, and no change is sent.
    await selectAgent(view, "warden");
    family.agents.delete("warden");
    fireEvent.click(view.getByTestId("roster-action:warden:archive"));
    const confirm = await find(view, "identity-confirm:warden:archive");
    await waitFor(() => expect(calls(family, "meta/identity/get").filter((params) => params.name === "warden").length).toBeGreaterThan(0), { timeout: 5_000 });
    await settle(50);
    expect(present(view, "identity-notice")).toBe(false);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    const unread = await find(view, "identity-notice");
    expect(unread.querySelector("[data-outcome='unread']")?.textContent).toBe("This team has no agent of this name. It may have been removed.");
    expect(detailsOf(unread)).toBe("No agent has this name: list the agents and name one.");
    expect(unread.getAttribute("role")).toBe("alert");
    expect(calls(family, "meta/identity/archive")).toEqual([]);
    view.unmount();
  }, 60_000);

  it("a_profile_change_is_judged_by_the_gateway_not_by_what_a_create_may_name", async () => {
    // The directory's verdicts say what a new agent may be created with:
    // here a reviewer needs a decision and an operator is not allowed. A
    // change of an existing agent's profile is another change under its
    // own rules, so the Edit form shows none of them and asks the gateway.
    const family = createScriptedIdentityFamily();
    const { view } = await openRoster(family);
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:edit"));
    const edit = await find(view, "identity-edit:warden");
    const profiles = await within(edit).findByTestId("identity-field:profile", undefined, { timeout: 5_000 });
    const digest = family.handle("meta/identity/get", { name: "warden" }).result.spec_digest;
    for (const profile of ["worker", "reviewer", "operator"]) {
      expect((within(edit).getByTestId(`identity-profile:${profile}`) as HTMLInputElement).disabled).toBe(false);
    }
    expect(profiles.textContent).not.toContain("Not allowed");
    expect(profiles.textContent).not.toContain("Needs approval");
    expect(profiles.textContent).not.toContain("A person decides each new reviewer.");
    expect(within(edit).queryByTestId("identity-no-profile")).toBeNull();
    // The profile the agent has asks nothing.
    expect(present(view, "identity-profile-plan")).toBe(false);
    expect(calls(family, "meta/identity/plan")).toEqual([]);

    // Another profile: the gateway is asked what this change of this agent
    // would get, and its answer shows at the field. It allows the profile a
    // create may not name.
    fireEvent.click(within(edit).getByTestId("identity-profile:operator"));
    let plan = await find(view, "identity-profile-plan");
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("allow"), { timeout: 5_000 });
    plan = view.getByTestId("identity-profile-plan");
    expect(plan.textContent).toContain("The host's rules allow this change");
    expect(calls(family, "meta/identity/plan")).toEqual([{
      change: "update",
      request_id: expect.stringMatching(/\S/),
      name: "warden",
      expected_spec_digest: digest,
      set: { profile: "operator" },
    }]);

    // A change the rules hold for a person: said before it is sent.
    family.setProfileChange("reviewer", "require_approval");
    fireEvent.click(within(edit).getByTestId("identity-profile:reviewer"));
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("require_approval"), { timeout: 5_000 });
    expect(view.getByTestId("identity-profile-plan").textContent).toContain("A person must approve this change before it is made");

    // A change the rules deny: the refusal shows at the profile, as a
    // sentence, and the profile stays one the person can pick.
    family.setProfileChange("operator", "deny");
    fireEvent.click(within(edit).getByTestId("identity-profile:operator"));
    const refused = await find(view, "identity-field-error:profile");
    expect(refused.textContent).toBe("The host's rules do not allow you this change. It was not made, and asking again changes nothing.");
    expect(detailsOf(edit.querySelector("[data-field='profile']")))
      .toBe("The host's rules deny this change for you: it was not made, and repeating it changes nothing.");
    expect(present(view, "identity-profile-plan")).toBe(false);
    expect((within(edit).getByTestId("identity-profile:operator") as HTMLInputElement).disabled).toBe(false);

    // Back on the agent's own profile nothing is asked and nothing is said.
    fireEvent.click(within(edit).getByTestId("identity-profile:worker"));
    await gone(view, "identity-field-error:profile");
    expect(present(view, "identity-profile-plan")).toBe(false);
    expect(calls(family, "meta/identity/plan")).toHaveLength(3);

    // A plan writes nothing and holds nothing: the change is the Save, a
    // request of its own, which the gateway holds as it said it would.
    fireEvent.click(within(edit).getByTestId("identity-profile:reviewer"));
    await waitFor(() => expect(view.getByTestId("identity-profile-plan").getAttribute("data-plan")).toBe("require_approval"), { timeout: 5_000 });
    expect(family.agents.get("warden").profile).toBe("worker");
    expect(family.decisionStatuses()).toEqual([]);
    submitAgentEdit(edit);
    const notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='pending_decision']")).not.toBeNull();
    const updates = calls(family, "meta/identity/update");
    expect(updates).toEqual([{
      request_id: expect.stringMatching(/\S/),
      name: "warden",
      expected_spec_digest: digest,
      set: { profile: "reviewer" },
    }]);
    expect(calls(family, "meta/identity/plan").map((params) => params.request_id)).not.toContain(updates[0].request_id);
    view.unmount();
  }, 60_000);

  // The default denies a create with an unlisted name and no authority
  // labels. A rule may still cover other names for this caller.
  const DEFAULT_DENIES_UNLISTED = [
    { profile: "worker", verdict: "not_allowed", cause: "no_rule" },
    { profile: "reviewer", verdict: "not_allowed", cause: "no_rule" },
  ];

  it("new_agent_says_why_no_profile_can_be_picked_and_where_to_check", async () => {
    // The notice reports the caller as the host on the `console` surface.
    // Each profile still reads Not allowed with nothing under it.
    const family = createScriptedIdentityFamily({ requester: { kind: "host", id: "console" }, profiles: DEFAULT_DENIES_UNLISTED });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const notice = within(form).getByTestId("identity-no-profile");
    expect(notice.getAttribute("role")).toBe("status");
    expect(noticeWords(notice)).toBe([
      "None of these profiles can be picked.",
      "For an unlisted name without authority labels, the host denies the request by default.",
      "Check how the host's identity policy (\"identity_creation\") covers this caller and these profiles. Reported requester: {\"kind\": \"host\", \"surface\": \"console\"}.",
    ].join(" "));
    // The notice stands over the profiles.
    const picker = within(form).getByTestId("identity-field:profile");
    expect(notice.compareDocumentPosition(picker) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
    for (const profile of ["worker", "reviewer"]) {
      const option = within(form).getByTestId(`identity-profile:${profile}`) as HTMLInputElement;
      expect(option.disabled).toBe(true);
      expect(option.closest("label")?.textContent).toContain("Not allowed");
    }
    expect(picker.querySelector(".identity-form__verdict-detail")).toBeNull();
    // Nothing can be sent: the form holds no profile.
    expect((within(form).getByTestId("identity-submit") as HTMLButtonElement).disabled).toBe(true);
    expect(calls(family, "meta/identity/create")).toEqual([]);
    view.unmount();
  }, 60_000);

  it("new_agent_reports_the_signed_in_requester_without_prescribing_a_rule", async () => {
    // The scripted family's caller is a signed-in person by default.
    const family = createScriptedIdentityFamily({ profiles: DEFAULT_DENIES_UNLISTED });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    expect(noticeWords(within(form).getByTestId("identity-no-profile"))).toBe([
      "None of these profiles can be picked.",
      "For an unlisted name without authority labels, the host denies the request by default.",
      "Check how the host's identity policy (\"identity_creation\") covers this caller and these profiles. Reported requester: {\"kind\": \"human\"}.",
    ].join(" "));
    view.unmount();
  }, 60_000);

  it("an_edit_says_nothing_over_the_profiles_a_create_is_refused", async () => {
    // The directory's verdicts are a create's. A change of an existing
    // agent's profile is another change under its own rules: the Edit form
    // shows none of them, says nothing over its profiles, and every profile
    // can be picked there.
    const family = createScriptedIdentityFamily({ profiles: DEFAULT_DENIES_UNLISTED });
    const { view } = await openRoster(family);
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:edit"));
    const edit = await find(view, "identity-edit:warden");
    const profiles = await within(edit).findByTestId("identity-field:profile", undefined, { timeout: 5_000 });
    expect(within(edit).queryByTestId("identity-no-profile")).toBeNull();
    expect(profiles.textContent).not.toContain("Not allowed");
    for (const profile of ["worker", "reviewer"]) {
      expect((within(edit).getByTestId(`identity-profile:${profile}`) as HTMLInputElement).disabled).toBe(false);
    }
    view.unmount();
  }, 60_000);

  it("a_team_that_lists_no_profile_keeps_its_own_hint", async () => {
    // No profile at all is another matter than profiles that are refused:
    // the form says that the team lists none, and nothing over it.
    const family = createScriptedIdentityFamily({ profiles: [] });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    expect(within(form).getByTestId("identity-field:profile").textContent).toBe("This team lists no profile.");
    expect(within(form).queryByTestId("identity-no-profile")).toBeNull();
    view.unmount();
  }, 60_000);

  it("an_agent_that_changed_under_a_form_is_read_again_and_nothing_is_sent_on_its_own", async () => {
    const family = createScriptedIdentityFamily();
    const { view, harness } = await openRoster(family);
    const reads = () => calls(family, "meta/identity/get").filter((params) => params.name === "warden").length;
    const digestNow = () => family.handle("meta/identity/get", { name: "warden" }).result.spec_digest as string;
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:edit"));
    const edit = await find(view, "identity-edit:warden");
    await within(edit).findByTestId("identity-field:display_name", undefined, { timeout: 5_000 });
    const opened = digestNow();

    // Somebody else changes the agent while the form is open.
    family.agents.get("warden").instructions = ["Guard the vault."];
    const moved = digestNow();
    expect(moved).not.toBe(opened);
    setField(edit, "identity-field:display_name", "Chief warden");
    submitAgentEdit(edit);
    let notice = await find(view, "identity-notice");
    // The refusal is shown with Read it again, and nothing else: no Try
    // again, and no second request with the digest the refusal names.
    expect(notice.querySelector("[data-outcome='refused']")?.textContent)
      .toBe("This agent changed since you opened it. Read it again, then make your change.");
    expect(detailsOf(notice)).toBe("The agent changed since you read it: read it again and send the current spec digest.");
    expect(notice.textContent).not.toContain("stale_spec");
    expect(notice.textContent).not.toContain(moved);
    expect(within(notice).queryByTestId("identity-retry")).toBeNull();
    await settle(50);
    let updates = calls(family, "meta/identity/update");
    expect(updates).toHaveLength(1);
    expect(updates[0].expected_spec_digest).toBe(opened);
    expect(family.agents.get("warden").display_name).toBe("The warden");

    // Read it again reads the record: the form shows what the agent is now.
    const before = reads();
    fireEvent.click(within(notice).getByTestId("identity-reload"));
    await waitFor(() => expect(reads()).toBe(before + 1), { timeout: 5_000 });
    await waitFor(() => expect((within(edit).getByTestId("identity-field:instructions:0") as HTMLTextAreaElement).value).toBe("Guard the vault."), { timeout: 5_000 });
    expect(present(view, "identity-notice")).toBe(false);
    expect(calls(family, "meta/identity/update")).toHaveLength(1);
    // The next Save is another request: the record's digest, a new id.
    setField(edit, "identity-field:display_name", "Chief warden");
    submitAgentEdit(edit);
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("is updated"), { timeout: 5_000 });
    updates = calls(family, "meta/identity/update");
    expect(updates).toHaveLength(2);
    expect(updates[1].expected_spec_digest).toBe(moved);
    expect(updates[1].request_id).not.toBe(updates[0].request_id);
    fireEvent.click(view.getByTestId("identity-cancel"));

    // A confirmation: the agent changes between its read and its change.
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:archive"));
    const confirm = await find(view, "identity-confirm:warden:archive");
    const read = digestNow();
    const execute = harness.executeCommand!;
    let changed = false;
    harness.executeCommand = async (input) => {
      if (!changed && consoleCommandMethod(input.command) === "meta/identity/archive") {
        changed = true;
        family.agents.get("warden").labels = { team: "vault" };
      }
      return execute(input);
    };
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")).not.toBeNull();
    expect(within(notice).queryByTestId("identity-retry")).toBeNull();
    await settle(50);
    let archives = calls(family, "meta/identity/archive");
    expect(archives).toHaveLength(1);
    expect(archives[0].expected_spec_digest).toBe(read);
    expect(family.agents.get("warden").archived).toBe(false);
    // Read it again reads the record and brings the question back;
    // confirming sends another request, at the digest read then.
    const readsBefore = reads();
    fireEvent.click(within(notice).getByTestId("identity-reload"));
    await gone(view, "identity-notice");
    // Reload clears the refusal before the fresh schedule preview enables Confirm.
    await waitFor(() => expect(within(confirm).getByTestId("identity-confirm-yes")).toBeEnabled(), { timeout: 5_000 });
    expect(reads()).toBe(readsBefore + 1);
    expect(confirm.textContent).toContain("Archive Chief warden?");
    expect(calls(family, "meta/identity/archive")).toHaveLength(1);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Chief warden is archived"), { timeout: 5_000 });
    expect(reads()).toBe(readsBefore + 1);
    archives = calls(family, "meta/identity/archive");
    expect(archives).toHaveLength(2);
    expect(archives[1].expected_spec_digest).not.toBe(read);
    expect(archives[1].request_id).not.toBe(archives[0].request_id);
    view.unmount();
  }, 60_000);

  it("a_peer_the_directory_does_not_allow_cannot_be_added_and_one_the_agent_has_can_be_taken_away", async () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "courier", display_name: "The courier", profile: "worker" });
    family.setPeerVerdict("helper", { verdict: "not_allowed", reason: "The host's rules keep the helper to its own desk." });
    family.setPeerVerdict("courier", { verdict: "needs_decision", lines: ["A person decides each link to the courier."] });
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const peers = within(form).getByTestId("identity-field:peers");
    // A peer the rules do not allow is shown with the rule's reason and
    // cannot be picked; one that needs a decision can, with its line; an
    // allowed one carries no mark.
    expect((within(form).getByTestId("identity-peer:helper") as HTMLInputElement).disabled).toBe(true);
    expect(peers.textContent).toContain("Not allowed");
    expect(peers.textContent).toContain("The host's rules keep the helper to its own desk.");
    expect((within(form).getByTestId("identity-peer:courier") as HTMLInputElement).disabled).toBe(false);
    expect(peers.textContent).toContain("Needs approval");
    expect(peers.textContent).toContain("A person decides each link to the courier.");
    expect((within(form).getByTestId("identity-peer:warden") as HTMLInputElement).disabled).toBe(false);
    expect(peers.textContent).not.toContain("Allowed");
    fireEvent.click(view.getByTestId("identity-cancel"));

    // The warden has the helper as a peer already: that link can be taken
    // away, and once it is, it cannot be added back.
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:edit"));
    const edit = await find(view, "identity-edit:warden");
    const helper = await within(edit).findByTestId("identity-peer:helper", undefined, { timeout: 5_000 }) as HTMLInputElement;
    expect(helper.checked).toBe(true);
    expect(helper.disabled).toBe(false);
    fireEvent.click(helper);
    expect(helper.checked).toBe(false);
    expect(helper.disabled).toBe(true);
    submitAgentEdit(edit);
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("is updated"), { timeout: 5_000 });
    expect(calls(family, "meta/identity/update")).toEqual([{
      request_id: expect.stringMatching(/\S/),
      name: "warden",
      expected_spec_digest: expect.stringMatching(/^sha256:/),
      set: {},
      peers_remove: ["helper"],
    }]);
    view.unmount();
  }, 60_000);

  it("an_agents_details_offer_the_same_changes_and_read_its_record_again", async () => {
    const family = createScriptedIdentityFamily();
    seedDock({ id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" });
    const view = render(<ConsoleApp baseUrl="" transport={transport(family)} />);
    await find(view, "inspect-panel:warden");
    const record = await find(view, "inspect-record:warden");
    // The digest is among the technical details, the revision with it.
    expect(record.querySelector(".cc-tech")?.textContent).toContain("Spec revision");

    // Edit, from the details' menu.
    fireEvent.click(view.getByTestId("inspect-menu:warden"));
    fireEvent.click(view.getByTestId("inspect-action:warden:edit"));
    const edit = await find(view, "identity-edit:warden");
    await within(edit).findByTestId("identity-field:instructions:1", undefined, { timeout: 5_000 });
    // Each section of the instructions is its own text area.
    expect((within(edit).getByTestId("identity-field:instructions:0") as HTMLTextAreaElement).value).toBe("Guard the records.");
    expect((within(edit).getByTestId("identity-field:instructions:1") as HTMLTextAreaElement).value).toBe("Answer in one paragraph.");
    family.setInstructionOutcome("warden", { kind: "applies_at_next_session", reason: "slot_limit_exceeded" });
    setField(edit, "identity-field:instructions:1", "Answer in two paragraphs.");
    fireEvent.click(within(edit).getByTestId("identity-label-add"));
    setField(edit, "identity-label-key:1", "floor");
    setField(edit, "identity-label-value:1", "2");
    fireEvent.click(within(edit).getByTestId("identity-peer:helper"));
    submitAgentEdit(edit);
    const notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("at its next new conversation: the team holds as many instruction records as it can.");
    expect(noticeWords(notice)).not.toContain("slot_limit_exceeded");
    expect(calls(family, "meta/identity/update")).toEqual([{
      request_id: expect.stringMatching(/\S/),
      name: "warden",
      expected_spec_digest: expect.stringMatching(/^sha256:/),
      set: { instructions: ["Guard the records.", "Answer in two paragraphs."], labels: { floor: "2" } },
      peers_remove: ["helper"],
    }]);
    // The record is read again after the change.
    await waitFor(() => expect(calls(family, "meta/identity/get").length).toBeGreaterThanOrEqual(3), { timeout: 5_000 });
    fireEvent.click(view.getByTestId("identity-cancel"));

    // Remove offers archive instead, and archive is its own request.
    fireEvent.click(view.getByTestId("inspect-menu:warden"));
    fireEvent.click(view.getByTestId("inspect-action:warden:remove"));
    const confirm = await find(view, "identity-confirm:warden:remove");
    fireEvent.click(within(confirm).getByTestId("identity-confirm-archive-instead"));
    const archive = await find(view, "identity-confirm:warden:archive");
    fireEvent.click(within(archive).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("The warden is archived"), { timeout: 5_000 });
    expect(calls(family, "meta/identity/remove")).toEqual([]);
    expect(calls(family, "meta/identity/archive")).toHaveLength(1);
    view.unmount();
    cleanup();

    // An agent the viewer may not change offers no change in its menu, and
    // neither does a console that offers no change at all; the record of
    // who asked is read either way.
    for (const apply of [
      (family: Family) => family.setAffordances("warden", { can_change_identity: false, can_remove_identity: false }),
      (family: Family) => { family.flags.available = false; },
    ]) {
      window.localStorage.clear();
      const refused = createScriptedIdentityFamily();
      apply(refused);
      seedDock({ id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" });
      const closed = render(<ConsoleApp baseUrl="" transport={transport(refused)} />);
      expect((await find(closed, "inspect-record:warden")).textContent).toContain("Asked for by");
      fireEvent.click(closed.getByTestId("inspect-menu:warden"));
      for (const change of ["edit", "archive", "remove"]) {
        expect(present(closed, `inspect-action:warden:${change}`)).toBe(false);
      }
      closed.unmount();
      cleanup();
    }
  }, 60_000);

  it("the_requesters_own_decision_card_offers_withdraw_and_no_approve", async () => {
    const family = createScriptedIdentityFamily();
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    fireEvent.click(within(form).getByTestId("identity-profile:reviewer"));
    setField(form, "identity-field:name", "auditor");
    setField(form, "identity-field:display_name", "The auditor");
    fireEvent.submit(form);
    await find(view, "identity-notice");
    const requestId = calls(family, "meta/identity/create")[0].request_id;

    // The approvals view lists the decision the request waits for. The
    // card is the requester's own: it says so, offers no approval, and
    // offers the withdrawal.
    fireEvent.click(await find(view, "nav:gating"));
    const card = await find(view, "decision-card:decision-1");
    expect(card.querySelector(".cc-approval__title")?.textContent).toBe("New long-term agent");
    expect(card.textContent).toContain("You asked for this change");
    expect(card.textContent).toContain("a person cannot approve their own request");
    // Its one control is the withdrawal (the technical details keep their copy buttons).
    expect(Array.from(card.querySelectorAll("button"))
      .filter((button) => button.closest(".cc-approval__details") === null)
      .map((button) => button.textContent))
      .toEqual(["Withdraw request"]);
    expect(card.textContent).not.toMatch(/\bapprove\b(?! their own request)/i);

    // A withdrawal the gateway refuses shows its sentence on the card.
    family.scriptNext("meta/identity/withdraw", {
      refuse: { kind: "decision_closed", state: "approved", detail: "The decision is closed: it was approved." },
    });
    fireEvent.click(within(card).getByTestId("decision-card-withdraw"));
    expect((await find(view, "decision-card-withdraw-refused")).textContent).toBe("The request is no longer waiting for approval. Ask again if the change is still wanted.");
    expect(detailsOf(card)).toBe("The decision is closed: it was approved.");

    // The withdrawal names the person's own request, and the card goes.
    fireEvent.click(within(card).getByTestId("decision-card-withdraw"));
    await gone(view, "decision-card:decision-1");
    expect(calls(family, "meta/identity/withdraw")).toEqual([{ request_id: requestId }, { request_id: requestId }]);
    expect(family.agents.has("auditor")).toBe(false);
    view.unmount();
  }, 60_000);

  it("the_archived_agents_are_read_when_the_person_opens_them", async () => {
    // The console reads the roster again on its own clock; that clock is
    // the row's to turn.
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      const family = createScriptedIdentityFamily();
      family.seed({ name: "oldhand", display_name: "Old hand", archived: true });
      family.seed({ name: "relic", display_name: "The relic", archived: true });
      const lists = () => calls(family, "meta/identity/list").length;
      const { view } = await openRoster(family);
      // The roster offers the archived agents behind a control, without a
      // count: it has read none of them.
      const open = await find(view, "roster-archived-open");
      expect(open.getAttribute("aria-expanded")).toBe("false");
      expect(open.textContent).toBe("Archived and waiting agents");
      expect(present(view, "roster-archived")).toBe(false);
      await selectAgent(view, "warden");
      await settle(100);
      expect(lists()).toBe(0);
      // Nor does the roster's own next read read them.
      await act(async () => {
        vi.advanceTimersByTime(15_000);
      });
      await settle(100);
      expect(lists()).toBe(0);

      // Opening them reads them, once.
      fireEvent.click(open);
      await find(view, "roster-archived:oldhand");
      await find(view, "roster-archived:relic");
      expect(open.getAttribute("aria-expanded")).toBe("true");
      expect(view.getByTestId("roster-archived").textContent).toContain("2");
      expect(lists()).toBe(1);

      // Somebody else unarchives an agent: the roster's next read lists it,
      // and the open list is not read again for that.
      const oldhand = family.agents.get("oldhand");
      oldhand.archived = false;
      oldhand.readiness = "dormant";
      await act(async () => {
        vi.advanceTimersByTime(15_000);
      });
      await find(view, "roster-row:oldhand");
      await settle(100);
      expect(lists()).toBe(1);
      // Closing the list and opening it again reads it again.
      fireEvent.click(open);
      await gone(view, "roster-archived");
      expect(lists()).toBe(1);
      fireEvent.click(open);
      await find(view, "roster-archived:relic");
      await gone(view, "roster-archived:oldhand");
      expect(lists()).toBe(2);

      // A change this page makes reads an open list again: the relic leaves
      // it when it is unarchived here.
      fireEvent.click(view.getByTestId("roster-archived-action:relic:unarchive"));
      fireEvent.click(within(await find(view, "identity-confirm:relic:unarchive")).getByTestId("identity-confirm-yes"));
      await find(view, "roster-row:relic");
      await gone(view, "roster-archived:relic");
      expect(lists()).toBe(3);
      // An open list without an archived agent says so.
      expect(view.getByTestId("roster-archived").textContent).toContain("No archived agents");
      view.unmount();
    } finally {
      vi.useRealTimers();
    }
  }, 60_000);

  it("a_confirmation_never_acts_on_another_agent_than_the_one_it_names", async () => {
    // The roster beside an agent's details: opening another agent's
    // details from the roster shows them in the same pane, in place.
    const family = createScriptedIdentityFamily();
    family.seed({ name: "courier", display_name: "The courier", profile: "worker" });
    window.localStorage.setItem(`meta-console-dock-state:${JSON.stringify(["", SCOPE])}`, JSON.stringify({
      tabs: [{
        id: "tab-1", presetId: "single",
        layout: { kind: "split", id: "split-1", direction: "horizontal", ratio: 0.5, first: { kind: "panel", panelId: "panel-1" }, second: { kind: "panel", panelId: "panel-2" } },
      }],
      panels: [
        { id: "panel-1", mode: "console", target: ROSTER },
        { id: "panel-2", mode: "console", target: { id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" } },
      ],
      activeTabId: "tab-1",
      focusedPanelId: "panel-1",
    }));
    const view = render(<ConsoleApp baseUrl="" transport={transport(family)} />);
    await find(view, "inspect-record:warden");

    // Remove is opened for the warden.
    fireEvent.click(view.getByTestId("inspect-menu:warden"));
    fireEvent.click(view.getByTestId("inspect-action:warden:remove"));
    expect((await find(view, "identity-confirm:warden:remove")).textContent).toContain("Remove The warden for good?");

    // The pane is then shown the courier's details, from the roster.
    const roster = view.getByTestId("roster-panel");
    fireEvent.mouseDown(roster);
    fireEvent.click(view.getByTestId("roster-row:courier").querySelector(".cc-entity__hit") as HTMLElement);
    fireEvent.click(within(await find(view, "roster-detail:courier")).getByRole("button", { name: "Details" }));
    await find(view, "inspect-panel:courier");
    await gone(view, "inspect-panel:warden");

    // No confirmation is left that could act on the courier: neither the
    // warden's question over the courier's pane, nor any other.
    expect(view.container.querySelectorAll("[data-testid^='identity-confirm:']").length).toBe(0);
    expect(calls(family, "meta/identity/remove")).toEqual([]);
    expect(family.agents.has("courier")).toBe(true);
    expect(family.agents.has("warden")).toBe(true);
    view.unmount();
  }, 60_000);

  it("a_confirmation_takes_focus_and_is_left_by_escape_or_a_click_outside", async () => {
    const family = createScriptedIdentityFamily();
    seedDock({ id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" });
    const harness = transport(family);
    // The archive's answer waits until the row lets it go.
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    const execute = harness.executeCommand!;
    harness.executeCommand = async (input) => {
      if (consoleCommandMethod(input.command) === "meta/identity/archive") await held;
      return execute(input);
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await find(view, "inspect-record:warden");
    const open = async (change: string): Promise<HTMLElement> => {
      const menu = view.getByTestId("inspect-menu:warden");
      menu.focus();
      fireEvent.click(menu);
      fireEvent.click(view.getByTestId(`inspect-action:warden:${change}`));
      return find(view, `identity-confirm:warden:${change}`);
    };

    // The confirmation of a removal is a dialog of its own: named by its
    // question, described by what happens, with focus on the safe choice.
    let confirm = await open("remove");
    expect(confirm.getAttribute("role")).toBe("alertdialog");
    expect(confirm.getAttribute("aria-modal")).toBe("true");
    expect(document.getElementById(confirm.getAttribute("aria-labelledby") || "")?.textContent).toContain("Remove The warden for good?");
    expect(document.getElementById(confirm.getAttribute("aria-describedby") || "")?.textContent).toContain("can never be used again");
    const cancel = within(confirm).getByTestId("identity-confirm-cancel");
    expect(document.activeElement).toBe(cancel);
    // Tab stays inside it: from its last control to its first, and back.
    fireEvent.keyDown(cancel, { key: "Tab" });
    expect(document.activeElement).toBe(within(confirm).getByTestId("identity-confirm-yes"));
    fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(cancel);
    // Escape cancels, and focus goes back to the control that asked.
    fireEvent.keyDown(confirm, { key: "Escape" });
    await gone(view, "identity-confirm:warden:remove");
    expect(document.activeElement).toBe(view.getByTestId("inspect-menu:warden"));

    // So does a click anywhere outside it; a click inside it does not.
    confirm = await open("remove");
    fireEvent.pointerDown(within(confirm).getByTestId("identity-confirm-yes"));
    expect(present(view, "identity-confirm:warden:remove")).toBe(true);
    fireEvent.pointerDown(view.getByTestId("inspect-record:warden"));
    await gone(view, "identity-confirm:warden:remove");
    expect(calls(family, "meta/identity/remove")).toEqual([]);

    // While the change is being sent neither leaves it: its answer may be
    // that none came, and that must be seen.
    confirm = await open("archive");
    const yes = within(confirm).getByTestId("identity-confirm-yes") as HTMLButtonElement;
    // A person's click puts focus on the button it presses.
    yes.focus();
    fireEvent.click(yes);
    await waitFor(() => expect(yes.disabled).toBe(true), { timeout: 5_000 });
    fireEvent.keyDown(confirm, { key: "Escape" });
    fireEvent.pointerDown(view.getByTestId("inspect-record:warden"));
    expect(present(view, "identity-confirm:warden:archive")).toBe(true);
    await act(async () => { release(); });
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("The warden is archived"), { timeout: 5_000 });
    // The outcome keeps the dialog named, and focus is on its one control.
    confirm = view.getByTestId("identity-confirm:warden:archive");
    expect(confirm.getAttribute("aria-labelledby")).toBeNull();
    expect(confirm.getAttribute("aria-label")).toBe("Archive The warden");
    expect(document.activeElement).toBe(within(confirm).getByTestId("identity-confirm-cancel"));
    fireEvent.keyDown(confirm, { key: "Escape" });
    await gone(view, "identity-confirm:warden:archive");
    expect(calls(family, "meta/identity/archive")).toHaveLength(1);
    view.unmount();
    cleanup();

    // The roster's confirmation is the same dialog.
    window.localStorage.clear();
    const roster = await openRoster(createScriptedIdentityFamily());
    await selectAgent(roster.view, "warden");
    fireEvent.click(roster.view.getByTestId("roster-action:warden:remove"));
    const asked = await find(roster.view, "identity-confirm:warden:remove");
    await waitFor(() => expect(document.activeElement).toBe(within(asked).getByTestId("identity-confirm-cancel")), { timeout: 5_000 });
    fireEvent.keyDown(asked, { key: "Escape" });
    await gone(roster.view, "identity-confirm:warden:remove");
    roster.view.unmount();
  }, 60_000);

  it("an_answer_that_refuses_is_shown_as_a_refusal_never_as_no_answer", async () => {
    // An archived agent's Unarchive is offered by the section's flag; the
    // gateway judges the agent when the change is sent, and may say no.
    const family = createScriptedIdentityFamily();
    family.seed({ name: "oldhand", display_name: "Old hand", archived: true });
    const { view } = await openRoster(family);
    await openArchived(view);
    fireEvent.click(await find(view, "roster-archived-action:oldhand:unarchive"));
    const confirm = await find(view, "identity-confirm:oldhand:unarchive");
    family.scriptNext("meta/identity/unarchive", {
      error: { code: -32030, message: "access denied", data: { kind: "access_denied", action: "agent.identity.manage" } },
    });
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    const notice = await find(view, "identity-notice");
    // A definite refusal: nothing was made, nothing is offered again, and
    // the notice does not say the change may have been made.
    expect(notice.querySelector("[data-outcome='refused']")).not.toBeNull();
    expect(notice.getAttribute("role")).toBe("alert");
    expect(notice.textContent).not.toContain("may or may not");
    expect(notice.textContent).not.toContain("no answer");
    expect(within(notice).queryByTestId("identity-retry")).toBeNull();
    expect(notice.querySelector("[data-outcome='refused']")?.textContent).toBe("You do not have access to this. Nothing was changed.");
    expect(detailsOf(notice)).toBe("access denied");
    expect(family.agents.get("oldhand").archived).toBe(true);
    view.unmount();
  }, 60_000);

  it("a_pending_decision_is_shown_and_can_be_withdrawn", async () => {
    const family = createScriptedIdentityFamily({ now: () => Date.UTC(2030, 0, 1, 9, 0, 0) });
    const { view } = await openRoster(family);
    let form = await openNewAgent(view);
    // The directory says a reviewer needs a decision, with the decision's line.
    expect(within(form).getByTestId("identity-field:profile").textContent).toContain("Needs approval");
    expect(within(form).getByTestId("identity-field:profile").textContent).toContain("A person decides each new reviewer.");
    // A profile the host's rules do not allow reads so and cannot be picked.
    // Nothing is said under it (a gateway gives a profile's entry no reason),
    // and nothing over the profiles while another one can be picked.
    const operator = within(form).getByTestId("identity-profile:operator") as HTMLInputElement;
    expect(operator.disabled).toBe(true);
    expect(operator.closest("label")?.textContent).toContain("Not allowed");
    expect(operator.closest("label")?.querySelector(".identity-form__verdict-detail")).toBeNull();
    expect(within(form).queryByTestId("identity-no-profile")).toBeNull();
    fireEvent.click(within(form).getByTestId("identity-profile:reviewer"));
    setField(form, "identity-field:name", "auditor");
    setField(form, "identity-field:display_name", "The auditor");
    fireEvent.submit(form);

    let notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='pending_decision']")?.textContent).toBe("This change is waiting for approval");
    expect(noticeWords(notice)).toContain("Nothing has changed yet");
    expect(noticeWords(notice)).toContain("you cannot approve your own request");
    // The deadline is the outcome's own.
    const deadline = within(notice).getByTestId("identity-deadline").textContent || "";
    expect(deadline).toContain("It is waiting for approval until");
    expect(deadline).toMatch(/2030/);
    expect(family.agents.has("auditor")).toBe(false);
    expect(present(view, "roster-row:auditor")).toBe(false);

    // Withdraw names the person's own request.
    fireEvent.click(within(notice).getByTestId("identity-withdraw"));
    await waitFor(() => expect(view.getByTestId("identity-notice").textContent).toContain("The request is withdrawn"), { timeout: 5_000 });
    expect(calls(family, "meta/identity/withdraw")).toEqual([{ request_id: calls(family, "meta/identity/create")[0].request_id }]);
    // The read of a withdrawn request's operation answers the closed decision, as a gateway's does.
    expect(family.handle("meta/identity/operation", { request_id: calls(family, "meta/identity/create")[0].request_id })?.result)
      .toMatchObject({ outcome: "refused", kind: "decision_closed", state: "withdrawn" });
    expect(present(view, "identity-pending")).toBe(false);
    fireEvent.click(view.getByTestId("identity-cancel"));

    // A request left waiting stays in the roster with its withdrawal after
    // the form is closed.
    form = await openNewAgent(view);
    fireEvent.click(within(form).getByTestId("identity-profile:reviewer"));
    setField(form, "identity-field:name", "censor");
    setField(form, "identity-field:display_name", "The censor");
    fireEvent.submit(form);
    await find(view, "identity-notice");
    fireEvent.click(view.getByTestId("identity-cancel"));
    await gone(view, "identity-new-agent");
    const waiting = await find(view, "identity-pending:The censor");
    expect(waiting.textContent).toContain("The censor is waiting for a person's approval");
    expect(view.getByTestId("identity-pending").getAttribute("aria-label")).toBe("Requests waiting for approval");
    expect(waiting.textContent).toMatch(/2030/);
    fireEvent.click(view.getByTestId("identity-pending-withdraw:The censor"));
    await gone(view, "identity-pending:The censor");
    expect(calls(family, "meta/identity/withdraw")).toHaveLength(2);
    expect(family.agents.has("censor")).toBe(false);
    view.unmount();
  }, 60_000);

  it("a_request_decided_or_withdrawn_elsewhere_no_longer_waits_in_the_open_form", async () => {
    // The console reads the roster again on its own clock; that clock is
    // the row's to turn.
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      const family = createScriptedIdentityFamily();
      const { view } = await openRoster(family);
      const ask = async (name: string, displayName: string): Promise<HTMLElement> => {
        const form = await openNewAgent(view);
        fireEvent.click(within(form).getByTestId("identity-profile:reviewer"));
        setField(form, "identity-field:name", name);
        setField(form, "identity-field:display_name", displayName);
        fireEvent.submit(form);
        const notice = await find(view, "identity-notice");
        expect(notice.querySelector("[data-outcome='pending_decision']")).not.toBeNull();
        expect(within(notice).queryByTestId("identity-withdraw")).not.toBeNull();
        return form;
      };
      const settled = async (): Promise<HTMLElement> => {
        await waitFor(() => expect(view.getByTestId("identity-notice").querySelector("[data-outcome='settled']")).not.toBeNull(), { timeout: 5_000 });
        return view.getByTestId("identity-notice");
      };

      // Withdrawn from the roster's list while the form still shows it: the
      // form stops saying that a person must decide, and offers no
      // withdrawal of a request that is gone.
      let form = await ask("censor", "The censor");
      fireEvent.click(await find(view, "identity-pending-withdraw:The censor"));
      let notice = await settled();
      expect(noticeWords(notice)).toContain("The request is no longer waiting for approval");
      expect(noticeWords(notice)).not.toContain("This change is waiting for approval");
      // The notice says only what holds wherever it is shown: the wait is over, and the roster is as the team is.
      // Of how the wait ended it says nothing, neither an outcome nor that the console cannot say it: here the
      // console itself holds the end (the person withdrew the request on this page).
      expect(noticeWords(notice)).toContain("The roster shows the team as it is now.");
      expect(noticeWords(notice)).not.toMatch(/how it ended|approved|declined|withdrawn/);
      expect(within(notice).queryByTestId("identity-withdraw")).toBeNull();
      // Nothing is left to send: the form does not come back.
      expect(within(form).queryByTestId("identity-submit")).toBeNull();
      expect(calls(family, "meta/identity/withdraw")).toHaveLength(1);
      fireEvent.click(view.getByTestId("identity-cancel"));
      await gone(view, "identity-new-agent");

      // Decided by a person: the console's next read finds the change made.
      form = await ask("auditor", "The auditor");
      family.decide("decision-2", true);
      await act(async () => {
        vi.advanceTimersByTime(15_000);
      });
      await find(view, "roster-row:auditor");
      notice = await settled();
      // The same notice where the change was approved and made: it does not say that the end is not known.
      expect(noticeWords(notice)).toContain("The roster shows the team as it is now.");
      expect(noticeWords(notice)).not.toMatch(/how it ended/);
      expect(within(notice).queryByTestId("identity-withdraw")).toBeNull();
      expect(calls(family, "meta/identity/withdraw")).toHaveLength(1);
      expect(calls(family, "meta/identity/create")).toHaveLength(2);
      view.unmount();
    } finally {
      vi.useRealTimers();
    }
  }, 60_000);

  it("new_agent_promises_nothing_of_what_an_agent_does_before_it_is_messaged", async () => {
    // What a new agent does at its start is its profile's launch behaviour:
    // one profile runs a turn at once, another waits. The console says
    // what decides it and does not claim that the agent stays idle.
    const idle = /starts with (the|its) first message|until it (is messaged|gets a message|receives)|stays idle|does nothing|waits for/i;
    const family = createScriptedIdentityFamily();
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    const hint = form.querySelector("[data-field='first_message'] .identity-form__hint")?.textContent || "";
    expect(hint).toMatch(/\S/);
    expect(hint).toContain("profile");
    expect(hint).not.toMatch(idle);
    // Nor does the outcome of a create without a first message.
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    fireEvent.submit(form);
    const notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("scout is created");
    expect(noticeWords(notice)).not.toMatch(idle);
    view.unmount();
  }, 60_000);

  it("a_retry_of_one_action_reuses_its_request_id", async () => {
    const family = createScriptedIdentityFamily();
    const { view } = await openRoster(family);
    const form = await openNewAgent(view);
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");

    // The create is carried out and its answer is lost: trying again sends
    // the same request under the same id, and nothing is made twice.
    family.scriptNext("meta/identity/create", { fail: "after" });
    fireEvent.submit(form);
    let notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='failed']")?.textContent).toBe("The console got no answer");
    expect(noticeWords(notice)).toContain("sends the same request");
    fireEvent.click(within(notice).getByTestId("identity-retry"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("scout is created"), { timeout: 5_000 });
    let created = calls(family, "meta/identity/create");
    expect(created).toHaveLength(2);
    expect(created[1]).toEqual(created[0]);
    expect([...family.agents.keys()].filter((name) => name === "scout")).toHaveLength(1);
    fireEvent.click(view.getByTestId("identity-cancel"));

    // A refusal that may be retried offers it, under the same id.
    let again = await openNewAgent(view);
    fireEvent.click(within(again).getByTestId("identity-profile:worker"));
    setField(again, "identity-field:name", "ranger");
    family.scriptNext("meta/identity/create", { refuse: { kind: "changes_held" } });
    fireEvent.submit(again);
    notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")?.textContent)
      .toBe("The host has paused changes of agents for now. Try again later.");
    expect(detailsOf(notice)).toBe("The host holds changes of agents for now: retry the same request later.");
    fireEvent.click(within(notice).getByTestId("identity-retry"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("ranger is created"), { timeout: 5_000 });
    created = calls(family, "meta/identity/create");
    expect(created).toHaveLength(4);
    expect(created[3].request_id).toBe(created[2].request_id);
    // Another action is another request.
    expect(created[2].request_id).not.toBe(created[0].request_id);
    fireEvent.click(view.getByTestId("identity-cancel"));

    // A request the person changed after a refusal takes a new id.
    again = await openNewAgent(view);
    fireEvent.click(within(again).getByTestId("identity-profile:worker"));
    setField(again, "identity-field:name", "warden");
    fireEvent.submit(again);
    const other = view.getByTestId("wstab-add");
    other.focus();
    await find(view, "identity-field-error:name");
    expect(document.activeElement).toBe(other);
    setField(again, "identity-field:name", "sentry");
    fireEvent.submit(again);
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("sentry is created"), { timeout: 5_000 });
    created = calls(family, "meta/identity/create");
    expect(created).toHaveLength(6);
    expect(created[5].request_id).not.toBe(created[4].request_id);
    fireEvent.click(view.getByTestId("identity-cancel"));

    // A removal whose answer is lost: trying again sends the request that
    // was read once, when the question opened, and the agent, gone by then,
    // is not read again.
    const readsBefore = calls(family, "meta/identity/get").filter((params) => params.name === "sentry").length;
    await selectAgent(view, "sentry");
    fireEvent.click(view.getByTestId("roster-action:sentry:remove"));
    const confirm = await find(view, "identity-confirm:sentry:remove");
    family.scriptNext("meta/identity/remove", { fail: "after" });
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='failed']")).not.toBeNull();
    fireEvent.click(within(notice).getByTestId("identity-retry"));
    // The roster names an agent without a display name by its name in words.
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Sentry is removed"), { timeout: 5_000 });
    const removed = calls(family, "meta/identity/remove");
    expect(removed).toHaveLength(2);
    expect(removed[1]).toEqual(removed[0]);
    expect(calls(family, "meta/identity/get").filter((params) => params.name === "sentry").length).toBe(readsBefore + 1);
    view.unmount();
  }, 60_000);

  it("who_reaches_an_agent_and_how_it_runs_are_shown_and_set_where_the_forms_list_its_settings", async () => {
    const family = createScriptedIdentityFamily();
    const { view } = await openRoster(family);
    const picked = (scope: HTMLElement, field: string): string[] =>
      Array.from(scope.querySelectorAll<HTMLInputElement>(`[data-field='${field}'] input[type='radio']`))
        .filter((input) => input.checked)
        .map((input) => input.value);
    const words = (scope: HTMLElement, field: string): string => scope.querySelector(`[data-field='${field}']`)?.textContent || "";

    // New agent lists both, each choice in words, with the default picked:
    // an agent that can be messaged and that runs as its profile says. A
    // create that leaves them alone writes neither.
    let form = await openNewAgent(view);
    expect(picked(form, "addressability")).toEqual(["addressable"]);
    expect(picked(form, "runtime_mode")).toEqual([""]);
    expect(words(form, "addressability")).toContain("Can receive messages");
    expect(words(form, "addressability")).toContain("Internal only");
    for (const choice of ["As its profile says", "On its own", "Turn by turn"]) expect(words(form, "runtime_mode")).toContain(choice);
    expect(`${words(form, "addressability")} ${words(form, "runtime_mode")}`).not.toMatch(/_|addressab|autonomous/i);
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    fireEvent.submit(form);
    await find(view, "identity-notice");
    expect(calls(family, "meta/identity/create")[0].agents).toEqual([{ name: "scout", profile: "worker" }]);
    fireEvent.click(view.getByTestId("identity-cancel"));
    await gone(view, "identity-new-agent");

    // An agent that is internal only and runs turn by turn says both.
    form = await openNewAgent(view);
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "clerk");
    fireEvent.click(within(form).getByTestId("identity-addressability:internal_only"));
    fireEvent.click(within(form).getByTestId("identity-runtime-mode:turn_driven"));
    fireEvent.submit(form);
    await waitFor(() => expect(calls(family, "meta/identity/create")).toHaveLength(2), { timeout: 5_000 });
    expect(calls(family, "meta/identity/create")[1].agents)
      .toEqual([{ name: "clerk", profile: "worker", addressability: "internal_only", runtime_mode_override: "turn_driven" }]);
    await find(view, "roster-row:clerk");
    fireEvent.click(view.getByTestId("identity-cancel"));
    await gone(view, "identity-new-agent");

    // Edit opens on what the record says and sends only what changed.
    const openEdit = async (): Promise<HTMLElement> => {
      await selectAgent(view, "clerk");
      fireEvent.click(view.getByTestId("roster-action:clerk:edit"));
      const edit = await find(view, "identity-edit:clerk");
      await within(edit).findByTestId("identity-field:display_name", undefined, { timeout: 5_000 });
      return edit;
    };
    let edit = await openEdit();
    expect(picked(edit, "addressability")).toEqual(["internal_only"]);
    expect(picked(edit, "runtime_mode")).toEqual(["turn_driven"]);
    // An update cannot hand the way an agent runs back to its profile, so
    // that choice is not offered for an agent whose record names a way.
    expect(within(edit).queryByTestId("identity-runtime-mode:profile") === null).toBe(true);
    fireEvent.click(within(edit).getByTestId("identity-runtime-mode:autonomous_host"));
    submitAgentEdit(edit);
    expect(noticeWords(await find(view, "identity-notice"))).toContain("is updated");
    expect(calls(family, "meta/identity/update")).toEqual([{
      request_id: expect.stringMatching(/\S/),
      name: "clerk",
      expected_spec_digest: expect.stringMatching(/^sha256:/),
      set: { runtime_mode_override: "autonomous_host" },
    }]);
    fireEvent.click(view.getByTestId("identity-cancel"));
    await gone(view, "identity-edit:clerk");

    // A refusal that names one of the two shows at its field.
    edit = await openEdit();
    expect(picked(edit, "runtime_mode")).toEqual(["autonomous_host"]);
    fireEvent.click(within(edit).getByTestId("identity-addressability:addressable"));
    family.scriptNext("meta/identity/update", { refuse: { kind: "change_denied", field: "set.addressability" } });
    submitAgentEdit(edit);
    const error = await find(view, "identity-field-error:addressability");
    expect(error.textContent).toBe("The host's rules do not allow you this change. It was not made, and asking again changes nothing.");
    expect(error.closest("[data-field]")?.getAttribute("data-field")).toBe("addressability");
    expect(family.agents.get("clerk").addressability).toBe("internal_only");
    // An agent whose record names no way offers the profile's own as the
    // choice it has.
    fireEvent.click(view.getByTestId("identity-cancel"));
    await gone(view, "identity-edit:clerk");
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:edit"));
    const plain = await find(view, "identity-edit:scout");
    await within(plain).findByTestId("identity-field:display_name", undefined, { timeout: 5_000 });
    expect(picked(plain, "addressability")).toEqual(["addressable"]);
    expect(picked(plain, "runtime_mode")).toEqual([""]);
    expect(within(plain).queryByTestId("identity-runtime-mode:profile") === null).toBe(false);
    view.unmount();
    cleanup();

    // The details pane's Record says how the agent runs, in words.
    const record = async (name: string): Promise<string> => {
      window.localStorage.clear();
      seedDock({ id: `inspect:${name}`, kind: "identity-inspect", title: `${name} details`, identity: name, memberId: name });
      const details = render(<ConsoleApp baseUrl="" transport={transport(family)} />);
      const section = await details.findByTestId(`inspect-record:${name}`, undefined, { timeout: 5_000 });
      const facts = section.querySelector(".cc-kv")?.textContent || "";
      details.unmount();
      cleanup();
      return facts;
    };
    const clerk = await record("clerk");
    expect(clerk).toContain("How it runs");
    expect(clerk).toContain("On its own");
    expect(clerk).not.toMatch(/autonomous|_/);
    expect(await record("warden")).toContain("As its profile says");
  }, 60_000);

  it.each(["completed", "superseded"])("keeps the schedule retry across a receipt until the archive is %s", async (next) => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", display_name: "Scout", profile: "worker" });
    family.setSchedules("scout", [
      { schedule_id: "sched-01", name: "Morning report" },
      { schedule_id: "sched-02", name: "Weekly digest" },
    ]);
    const { view } = await openRoster(family);
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    const confirm = await find(view, "identity-confirm:scout:archive");
    family.failSchedulesAfter("scout", 1);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    const words = () => noticeWords(view.getByTestId("identity-notice"));
    const retry = await find(view, "identity-retry");
    expect(words()).toContain("Morning report");
    expect(words()).toContain("Not every schedule could be changed.");

    family.scriptNext("meta/identity/archive", { refuse: { kind: "changes_held" } });
    fireEvent.click(retry);
    await waitFor(() => expect(words()).toContain("The retry was refused. Try again to finish changing its schedules."));
    const [first] = calls(family, "meta/identity/archive");
    expect(calls(family, "meta/identity/operation")).toEqual([{ request_id: first!.request_id }]);
    expect(words()).toContain("Scout is archived");
    expect(words()).not.toContain("Morning report");
    expect(family.schedulesOf("scout")[1].state).toBe("active");

    if (next === "superseded") {
      const digest = family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
      expect(family.handle("meta/identity/unarchive", {
        request_id: "another-change", name: "scout", expected_spec_digest: digest,
      }).result.outcome).toBe("done");
    }
    fireEvent.click(view.getByTestId("identity-retry"));
    await gone(view, "identity-retry");
    expect(calls(family, "meta/identity/archive")).toEqual([first, first, first]);
    expect(words()).not.toContain("The retry was refused.");
    if (next === "superseded") {
      expect(words()).not.toContain("schedule");
      expect(family.schedulesOf("scout")[0].state).toBe("active");
    } else {
      expect(words()).toContain("Morning report, Weekly digest");
      expect(family.schedulesOf("scout")[1].state).toBe("paused_for_target");
    }
  });

  it("an_archive_an_unarchive_and_a_removal_say_what_became_of_the_agents_schedules", async () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", display_name: "Scout", profile: "worker" });
    family.setSchedules("scout", [
      { schedule_id: "sched-0001", name: "Morning report" },
      { schedule_id: "sched-0002", name: "Weekly digest" },
      { schedule_id: "sched-0003" },
    ]);
    const harvest = "Its last conversation is harvested and distilled, as for any agent that leaves the team.";
    const { view } = await openRoster(family);
    const states = () => family.schedulesOf("scout").map((schedule: { state: string }) => schedule.state);

    // Archive: the question says that the last conversation is harvested,
    // and the answer says which schedules were paused, by name.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    let confirm = await find(view, "identity-confirm:scout:archive");
    expect(confirm.textContent).toContain(harvest);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    let notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Scout is archived");
    // The answer says what the agent keeps and, with it, that its last
    // conversation is harvested and distilled.
    expect(noticeWords(notice)).toContain("It keeps its name, its record, its conversation and its memory.");
    expect(noticeWords(notice)).toContain(harvest);
    expect(noticeWords(notice)).toContain("Its 3 schedules are paused until it is unarchived: Morning report, Weekly digest and 1 without a name.");
    // A schedule's id is no primary text: it is among the technical details.
    expect(noticeWords(notice)).not.toContain("sched-000");
    const idNodes = Array.from(notice.querySelectorAll("*")).filter((node) =>
      Array.from(node.childNodes).some((child) => child.nodeType === 3 && (child.textContent || "").includes("sched-0003")));
    expect(idNodes.length).toBeGreaterThan(0);
    expect(idNodes.every((node) => node.closest(".cc-tech") !== null)).toBe(true);
    // Every schedule was followed, so nothing is offered to try again.
    expect(within(notice).queryByTestId("identity-retry") === null).toBe(true);
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // Unarchive: the schedules its archive paused run again.
    await openArchived(view);
    fireEvent.click(await find(view, "roster-archived-action:scout:unarchive"));
    confirm = await find(view, "identity-confirm:scout:unarchive");
    expect(confirm.textContent).not.toMatch(/harvest/i);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Scout is back");
    expect(noticeWords(notice)).toContain("Its 3 schedules run again: Morning report, Weekly digest and 1 without a name.");
    await find(view, "roster-row:scout");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // A retry after a lost response still gets the current schedule report.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    confirm = await find(view, "identity-confirm:scout:archive");
    family.scriptNext("meta/identity/archive", { fail: "after" });
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='failed']") === null).toBe(false);
    fireEvent.click(within(notice).getByTestId("identity-retry"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Scout is archived"), { timeout: 5_000 });
    expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Its 3 schedules are paused until it is unarchived");
    expect(states()).toEqual(["paused_for_target", "paused_for_target", "paused_for_target"]);
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // A removal during which one schedule cannot be read: the answer says
    // which were ended and that not every one was, and offers to try again.
    await openArchived(view);
    fireEvent.click(await find(view, "roster-archived-action:scout:remove"));
    confirm = await find(view, "identity-confirm:scout:remove");
    // The agent is archived: its last conversation was harvested at its
    // archive, and the question of its removal says so and no harvest to come.
    expect(confirm.textContent).toContain("Its last conversation was already harvested and distilled when it was archived.");
    expect(confirm.textContent).not.toContain(harvest);
    expect(confirm.textContent).not.toContain("Archive is the reversible choice");
    family.failSchedulesAfter("scout", 2);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Scout is removed");
    expect(noticeWords(notice)).toContain("Its 2 schedules are ended: Morning report, Weekly digest.");
    expect(noticeWords(notice)).toContain("Not every schedule could be changed. Try again to follow the rest.");
    expect(states()).toHaveLength(1);
    // A second partial attempt keeps the retry available, with fresh counts.
    family.failSchedulesAfter("scout", 0);
    fireEvent.click(within(notice).getByTestId("identity-retry"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Its schedules could not be changed."), { timeout: 5_000 });
    notice = view.getByTestId("identity-notice");
    expect(noticeWords(notice)).not.toContain("Morning report");
    expect(states()).toHaveLength(1);
    const retry = within(notice).getByTestId("identity-retry");
    retry.focus();
    expect(retry.ownerDocument.activeElement).toBe(retry);
    fireEvent.click(retry);
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Its schedule is ended."), { timeout: 5_000 });
    notice = view.getByTestId("identity-notice");
    expect(noticeWords(notice)).toContain("Scout is removed");
    expect(within(notice).queryByTestId("identity-retry")).toBeNull();
    expect(notice.ownerDocument.activeElement).toBe(within(confirm).getByTestId("identity-confirm-cancel"));
    const removed = calls(family, "meta/identity/remove");
    expect(removed).toHaveLength(3);
    expect(removed[1]).toEqual(removed[0]);
    expect(removed[2]).toEqual(removed[0]);
    expect(states()).toEqual([]);
    view.unmount();
  }, 60_000);

  it("waits for schedule consequences before accepting permanent removal", async () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", display_name: "Scout", profile: "worker" });
    family.setSchedules("scout", [{ schedule_id: "sched-0001", name: "Morning report" }]);
    seedDock(ROSTER);
    const harness = transport(family);
    const execute = harness.executeCommand!;
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    harness.executeCommand = async (input) => {
      const answer = await execute(input);
      if (consoleCommandMethod(input.command) === "meta/identity/plan") await held;
      return answer;
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    try {
      await selectAgent(view, "scout");
      fireEvent.click(view.getByTestId("roster-action:scout:remove"));
      const dialog = within(await find(view, "identity-confirm:scout:remove"));
      await waitFor(() => expect(calls(family, "meta/identity/plan")).toHaveLength(1));
      const yes = dialog.getByTestId("identity-confirm-yes") as HTMLButtonElement;
      expect((dialog.getByTestId("identity-confirm-cancel") as HTMLButtonElement).disabled).toBe(false);
      await act(async () => { fireEvent.click(yes); });
      expect(calls(family, "meta/identity/remove")).toHaveLength(0);
      expect(yes.disabled).toBe(true);
      await act(async () => { release(); });
      expect((await dialog.findByTestId("identity-confirm-schedules")).textContent)
        .toBe("Its schedule Morning report will be ended.");
      expect(calls(family, "meta/identity/remove")).toHaveLength(0);
      expect(yes.disabled).toBe(false);
      fireEvent.click(yes);
      await find(view, "identity-notice");
      expect(calls(family, "meta/identity/remove")).toHaveLength(1);
    } finally {
      release();
      view.unmount();
    }
  }, 60_000);

  it("the_question_of_an_archive_an_unarchive_and_a_removal_says_what_it_will_do_to_the_agents_schedules", async () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", display_name: "Scout", profile: "worker" });
    family.setSchedules("scout", [
      { schedule_id: "sched-0001", name: "Morning report" },
      { schedule_id: "sched-0002", name: "Weekly digest" },
      { schedule_id: "sched-0003" },
    ]);
    const { view } = await openRoster(family);
    const states = () => family.schedulesOf("scout").map((schedule: { state: string }) => schedule.state);
    const reads = () => calls(family, "meta/identity/get").filter((params) => params.name === "scout").length;
    const plans = () => calls(family, "meta/identity/plan");
    // The sentence about the schedules in an open question, once the plan
    // the dialog asked when it opened is in.
    const said = async (confirm: HTMLElement): Promise<string> =>
      (await within(confirm).findByTestId("identity-confirm-schedules", undefined, { timeout: 5_000 })).textContent || "";
    // What the dialog is described by: the consequence of the change.
    const described = (confirm: HTMLElement): string => document.getElementById(confirm.getAttribute("aria-describedby") || "")?.textContent || "";

    // Archive: the question says which schedules will be paused, by name,
    // before anything is sent.
    let digest = family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
    let readsBefore = reads();
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    let confirm = await find(view, "identity-confirm:scout:archive");
    const paused = "Its 3 schedules will be paused until it is unarchived: Morning report, Weekly digest and 1 without a name.";
    expect(await said(confirm)).toBe(paused);
    // It is part of what the dialog is described by, after what the archive
    // does to the agent itself; a schedule's id is no part of it.
    expect(described(confirm)).toContain("Messages to it are refused until you unarchive it.");
    expect(described(confirm)).toContain(paused);
    expect(confirm.textContent).not.toContain("sched-000");
    // The dialog read the agent's record once and asked one plan, of this
    // agent at the digest it read. Asking changed nothing and sent nothing.
    expect(reads()).toBe(readsBefore + 1);
    expect(plans()).toEqual([{ change: "archive", request_id: expect.stringMatching(/\S/), name: "scout", expected_spec_digest: digest }]);
    expect(states()).toEqual(["active", "active", "active"]);
    expect(calls(family, "meta/identity/archive")).toEqual([]);
    // Confirm sends one request, at the digest read when the dialog opened:
    // the record is not read again. The plan was a request of its own.
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    let notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Its 3 schedules are paused until it is unarchived: Morning report, Weekly digest and 1 without a name.");
    expect(within(confirm).queryByTestId("identity-confirm-schedules")).toBeNull();
    const archives = calls(family, "meta/identity/archive");
    expect(archives).toEqual([{ request_id: expect.stringMatching(/\S/), name: "scout", expected_spec_digest: digest }]);
    expect(archives[0].request_id).not.toBe(plans()[0].request_id);
    expect(reads()).toBe(readsBefore + 1);
    expect(plans()).toHaveLength(1);
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // Unarchive: the schedules its archive paused will run again.
    digest = family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
    await openArchived(view);
    fireEvent.click(await find(view, "roster-archived-action:scout:unarchive"));
    confirm = await find(view, "identity-confirm:scout:unarchive");
    expect(await said(confirm)).toBe("Its 3 schedules will run again: Morning report, Weekly digest and 1 without a name.");
    expect(described(confirm)).toContain("It comes back on the conversation it had and takes messages again.");
    expect(described(confirm)).toContain("Its 3 schedules will run again");
    expect(plans()[1]).toEqual({ change: "unarchive", request_id: expect.stringMatching(/\S/), name: "scout", expected_spec_digest: digest });
    expect(states()).toEqual(["paused_for_target", "paused_for_target", "paused_for_target"]);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Its 3 schedules run again: Morning report, Weekly digest and 1 without a name.");
    await find(view, "roster-row:scout");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // Remove: every schedule will be ended. Cancelling ends none.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:remove"));
    confirm = await find(view, "identity-confirm:scout:remove");
    expect(await said(confirm)).toBe("Its 3 schedules will be ended: Morning report, Weekly digest and 1 without a name.");
    expect(described(confirm)).toContain("Its name can never be used again, and this cannot be undone.");
    expect(described(confirm)).toContain("Its 3 schedules will be ended");
    expect(plans()[2]).toMatchObject({ change: "remove", name: "scout" });
    // Archive instead is another question, with its own plan.
    fireEvent.click(within(confirm).getByTestId("identity-confirm-archive-instead"));
    confirm = await find(view, "identity-confirm:scout:archive");
    expect(await said(confirm)).toBe(paused);
    expect(plans()[3]).toMatchObject({ change: "archive", name: "scout" });
    fireEvent.click(within(confirm).getByTestId("identity-confirm-cancel"));
    await gone(view, "identity-confirm:scout:archive");
    expect(states()).toEqual(["active", "active", "active"]);
    expect(calls(family, "meta/identity/remove")).toEqual([]);
    expect(family.agents.has("scout")).toBe(true);

    // One schedule: named without a count. An agent no schedule targets, on
    // a team that is given its schedules: the plan counts none, and the
    // question says nothing of schedules.
    family.setSchedules("scout", [{ schedule_id: "sched-0009", name: "Night watch" }]);
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:remove"));
    confirm = await find(view, "identity-confirm:scout:remove");
    expect(await said(confirm)).toBe("Its schedule Night watch will be ended.");
    fireEvent.click(within(confirm).getByTestId("identity-confirm-cancel"));
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:archive"));
    confirm = await find(view, "identity-confirm:warden:archive");
    await waitFor(() => expect(plans().at(-1)).toMatchObject({ change: "archive", name: "warden" }), { timeout: 5_000 });
    await settle(50);
    expect(within(confirm).queryByTestId("identity-confirm-schedules")).toBeNull();
    expect(confirm.textContent || "").not.toMatch(/schedule/i);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-cancel"));
    view.unmount();
    cleanup();

    // A team whose host gives the family no schedules: the plan says
    // nothing of them, and neither does the question. The change is made.
    window.localStorage.clear();
    const plain = createScriptedIdentityFamily();
    const second = await openRoster(plain);
    await selectAgent(second.view, "warden");
    fireEvent.click(second.view.getByTestId("roster-action:warden:archive"));
    confirm = await find(second.view, "identity-confirm:warden:archive");
    await waitFor(() => expect(calls(plain, "meta/identity/plan")).toHaveLength(1), { timeout: 5_000 });
    await settle(50);
    expect(within(confirm).queryByTestId("identity-confirm-schedules")).toBeNull();
    expect(confirm.textContent || "").not.toMatch(/schedule/i);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(second.view.getByTestId("identity-notice"))).toContain("The warden is archived"), { timeout: 5_000 });
    second.view.unmount();
  }, 60_000);

  it("a_question_that_cannot_read_the_plan_or_the_record_says_nothing_of_schedules_and_the_change_is_still_made", async () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", display_name: "Scout", profile: "worker" });
    family.seed({ name: "porter", display_name: "The porter", profile: "worker", readiness: "preparation_pending" });
    family.setSchedules("scout", [{ schedule_id: "sched-0001", name: "Morning report" }]);
    const { view } = await openRoster(family);
    const reads = (name = "scout") => calls(family, "meta/identity/get").filter((params) => params.name === name).length;
    const plans = () => calls(family, "meta/identity/plan");
    const digestNow = () => family.handle("meta/identity/get", { name: "scout" }).result.spec_digest as string;
    const silent = (confirm: HTMLElement) => {
      expect(within(confirm).queryByTestId("identity-confirm-schedules")).toBeNull();
      expect(confirm.textContent || "").not.toMatch(/schedule/i);
      // Nothing is said of the read that failed: no notice, no alert.
      expect(within(confirm).queryByTestId("identity-notice")).toBeNull();
      expect(confirm.querySelector("[role='alert']")).toBeNull();
    };

    // The plan is not answered: the question says nothing of schedules,
    // shows no error, and the archive is made as asked.
    family.scriptNext("meta/identity/plan", { fail: "before" });
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    let confirm = await find(view, "identity-confirm:scout:archive");
    await waitFor(() => expect(plans()).toHaveLength(1), { timeout: 5_000 });
    await settle(50);
    silent(confirm);
    expect(confirm.textContent).toContain("Archive Scout?");
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    let notice = await find(view, "identity-notice");
    expect(noticeWords(notice)).toContain("Scout is archived");
    // The result says what became of the schedule, as it always did.
    expect(noticeWords(notice)).toContain("Its schedule Morning report is paused until it is unarchived.");
    expect(calls(family, "meta/identity/archive")).toHaveLength(1);
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // The plan is refused (the host holds changes for now): the same. The
    // change is judged when it is sent, and no refusal is shown before.
    family.scriptNext("meta/identity/plan", { refuse: { kind: "changes_held" } });
    await openArchived(view);
    fireEvent.click(await find(view, "roster-archived-action:scout:unarchive"));
    confirm = await find(view, "identity-confirm:scout:unarchive");
    await waitFor(() => expect(plans()).toHaveLength(2), { timeout: 5_000 });
    await settle(50);
    silent(confirm);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Scout is back"), { timeout: 5_000 });
    await find(view, "roster-row:scout");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // The record cannot be read when the dialog opens: no plan is asked,
    // nothing is said of it, and Confirm reads the record itself.
    let readsBefore = reads();
    family.scriptNext("meta/identity/get", { fail: "before" });
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    confirm = await find(view, "identity-confirm:scout:archive");
    await waitFor(() => expect(reads()).toBe(readsBefore + 1), { timeout: 5_000 });
    await settle(50);
    silent(confirm);
    expect(plans()).toHaveLength(2);
    let digest = digestNow();
    readsBefore = reads();
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Scout is archived"), { timeout: 5_000 });
    expect(reads()).toBe(readsBefore + 1);
    expect(calls(family, "meta/identity/archive").at(-1)).toEqual({ request_id: expect.stringMatching(/\S/), name: "scout", expected_spec_digest: digest });
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // The agent changes between the dialog's read and its change: Read it
    // again reads the record and asks the plan again, so the question says
    // what the change will do now, and Confirm sends the digest read then.
    await openArchived(view);
    fireEvent.click(await find(view, "roster-archived-action:scout:unarchive"));
    confirm = await find(view, "identity-confirm:scout:unarchive");
    expect((await within(confirm).findByTestId("identity-confirm-schedules", undefined, { timeout: 5_000 })).textContent)
      .toBe("Its schedule Morning report will run again.");
    const opened = digestNow();
    family.agents.get("scout").labels = { team: "vault" };
    family.setSchedules("scout", [
      { schedule_id: "sched-0001", name: "Morning report", state: "paused_for_target" },
      { schedule_id: "sched-0002", name: "Weekly digest", state: "paused_for_target" },
    ]);
    const moved = digestNow();
    expect(moved).not.toBe(opened);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")?.textContent)
      .toBe("This agent changed since you opened it. Read it again, then make your change.");
    expect(calls(family, "meta/identity/unarchive").at(-1)).toMatchObject({ expected_spec_digest: opened });
    readsBefore = reads();
    const plansBefore = plans().length;
    fireEvent.click(within(notice).getByTestId("identity-reload"));
    await gone(view, "identity-notice");
    await waitFor(() => expect(within(confirm).queryByTestId("identity-confirm-schedules")?.textContent)
      .toBe("Its 2 schedules will run again: Morning report, Weekly digest."), { timeout: 5_000 });
    expect(reads()).toBe(readsBefore + 1);
    expect(plans()).toHaveLength(plansBefore + 1);
    expect(plans().at(-1)).toMatchObject({ change: "unarchive", name: "scout", expected_spec_digest: moved });
    const unarchives = calls(family, "meta/identity/unarchive").length;
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Scout is back"), { timeout: 5_000 });
    expect(reads()).toBe(readsBefore + 1);
    expect(calls(family, "meta/identity/unarchive")).toHaveLength(unarchives + 1);
    expect(calls(family, "meta/identity/unarchive").at(-1)).toMatchObject({ expected_spec_digest: moved });
    await find(view, "roster-row:scout");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // Read it again whose read is not answered: the request read before is
    // not kept. Nothing is said of schedules, and Confirm reads the record
    // itself and sends what it read.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:archive"));
    confirm = await find(view, "identity-confirm:scout:archive");
    await within(confirm).findByTestId("identity-confirm-schedules", undefined, { timeout: 5_000 });
    const stale = digestNow();
    family.agents.get("scout").labels = { team: "archive" };
    digest = digestNow();
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")).not.toBeNull();
    expect(calls(family, "meta/identity/archive").at(-1)).toMatchObject({ expected_spec_digest: stale });
    readsBefore = reads();
    family.scriptNext("meta/identity/get", { fail: "before" });
    fireEvent.click(within(notice).getByTestId("identity-reload"));
    await gone(view, "identity-notice");
    await waitFor(() => expect(reads()).toBe(readsBefore + 1), { timeout: 5_000 });
    await settle(50);
    silent(confirm);
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Scout is archived"), { timeout: 5_000 });
    expect(reads()).toBe(readsBefore + 2);
    expect(calls(family, "meta/identity/archive").at(-1)).toMatchObject({ expected_spec_digest: digest });
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // An agent that waits for its host never started and has no schedule:
    // its removal asks no plan and reads nothing before Confirm.
    const askedBefore = plans().length;
    await openArchived(view);
    fireEvent.click(await find(view, "roster-waiting-action:porter:remove"));
    confirm = await find(view, "identity-confirm:porter:remove");
    await settle(100);
    expect(plans()).toHaveLength(askedBefore);
    expect(reads("porter")).toBe(0);
    expect(within(confirm).queryByTestId("identity-confirm-schedules")).toBeNull();
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("The porter is removed"), { timeout: 5_000 });
    expect(reads("porter")).toBe(1);
    expect(plans()).toHaveLength(askedBefore);

    // An agent that is gone between the question's read and Confirm: the
    // change is sent at the digest read, and the gateway's refusal of it
    // is shown in the console's words. Nothing more is read.
    await find(view, "roster-archived:scout");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));
    fireEvent.click(view.getByTestId("roster-archived-action:scout:unarchive"));
    confirm = await find(view, "identity-confirm:scout:unarchive");
    await within(confirm).findByTestId("identity-confirm-schedules", undefined, { timeout: 5_000 });
    digest = digestNow();
    readsBefore = reads();
    const sentBefore = calls(family, "meta/identity/unarchive").length;
    family.agents.delete("scout");
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    notice = await find(view, "identity-notice");
    expect(notice.querySelector("[data-outcome='refused']")?.textContent).toBe("This team has no agent of this name. It may have been removed.");
    expect(reads()).toBe(readsBefore);
    expect(calls(family, "meta/identity/unarchive")).toHaveLength(sentBefore + 1);
    expect(calls(family, "meta/identity/unarchive").at(-1)).toMatchObject({ name: "scout", expected_spec_digest: digest });
    view.unmount();
  }, 60_000);

  it("a_change_that_waits_is_said_in_the_record_and_its_ids_are_technical_details", async () => {
    // What is open for an agent (a change held for a person's decision, a
    // create that waits for its host) is on its record: `open_operations`,
    // an array of operation ids, absent when nothing is open.
    const family = createScriptedIdentityFamily();
    family.seed({
      name: "courier", display_name: "The courier", profile: "worker",
      open_operations: ["human.0123abcd.request-1", "human.0123abcd.request-2"],
    });
    const record = async (name: string): Promise<{ facts: string; technical: string; view: View }> => {
      window.localStorage.clear();
      seedDock({ id: `inspect:${name}`, kind: "identity-inspect", title: `${name} details`, identity: name, memberId: name });
      const view = render(<ConsoleApp baseUrl="" transport={transport(family)} />);
      const section = await view.findByTestId(`inspect-record:${name}`, undefined, { timeout: 5_000 });
      return {
        facts: section.querySelector(".cc-kv")?.textContent || "",
        technical: section.querySelector(".cc-tech")?.textContent || "",
        view,
      };
    };
    // The record says how many wait, in words; the ids are no primary text
    // and are among the technical details.
    const courier = await record("courier");
    expect(courier.facts).toContain("Open requests");
    expect(courier.facts).toContain("2 waiting");
    expect(courier.facts).not.toContain("human.0123abcd");
    expect(courier.technical).toContain("human.0123abcd.request-1");
    expect(courier.technical).toContain("human.0123abcd.request-2");
    courier.view.unmount();
    cleanup();
    // An agent with nothing open: the member is absent, and the record
    // says nothing of it.
    expect("open_operations" in family.handle("meta/identity/get", { name: "warden" }).result).toBe(false);
    const warden = await record("warden");
    expect(warden.facts).not.toContain("Open requests");
    expect(warden.technical).not.toMatch(/Open operation/);
    warden.view.unmount();
  }, 60_000);

  it("an_agent_that_waits_for_its_host_is_listed_with_the_archived_agents_by_name_and_without_actions", async () => {
    // An agent whose create is committed and whose host still prepares it
    // has no member: the roster has no row for it. The list of the agents
    // without a member (the archived ones) shows it too, as one more state:
    // its name first, a plain state, and no control, since nothing can be
    // done with it yet.
    const family = createScriptedIdentityFamily();
    family.seed({
      name: "porter", display_name: "The porter", profile: "worker",
      readiness: "preparation_pending", open_operations: ["human.0123abcd.request-9"],
    });
    family.seed({ name: "oldhand", display_name: "Old hand", profile: "worker", archived: true });
    const { view } = await openRoster(family);
    await find(view, "roster-row:warden");
    expect(present(view, "roster-row:porter")).toBe(false);

    // The control names both kinds and reads nothing before it is opened.
    expect((await find(view, "roster-archived-open")).textContent).toBe("Archived and waiting agents");
    expect(calls(family, "meta/identity/list")).toEqual([]);
    await openArchived(view);
    const waiting = await find(view, "roster-waiting:porter");
    expect(waiting.querySelector(".identity-archived__name")?.textContent).toBe("The porter");
    expect(waiting.querySelector("[title='porter']") === null).toBe(false);
    expect(waiting.textContent).toContain("Waiting for its host");
    expect(waiting.textContent || "").not.toMatch(/preparation|pending|_|human\.0123abcd/);
    // Nothing can be done with it yet but to give it up: Remove is its one
    // control. It is not archived, so it has no Unarchive.
    expect(Array.from(waiting.querySelectorAll("button")).map((button) => button.getAttribute("data-testid")))
      .toEqual(["roster-waiting-action:porter:remove"]);
    // The archived agent is listed as before, with its controls, and each
    // agent is in its own group only. An agent that has a member is in none.
    const archived = await find(view, "roster-archived:oldhand");
    expect(within(archived).queryByTestId("roster-archived-action:oldhand:unarchive") === null).toBe(false);
    expect(present(view, "roster-archived:porter")).toBe(false);
    expect(present(view, "roster-waiting:oldhand")).toBe(false);
    expect(present(view, "roster-waiting:warden")).toBe(false);
    expect(present(view, "roster-archived:warden")).toBe(false);
    const section = view.getByTestId("roster-archived");
    expect(section.textContent).toContain("Waiting for their host");
    expect(section.textContent).toContain("Archived");

    // Once its host is done the agent has a member: the list, read again
    // when it is opened again, no longer shows it.
    family.agents.get("porter").readiness = "dormant";
    fireEvent.click(view.getByTestId("roster-archived-open"));
    await gone(view, "roster-archived");
    fireEvent.click(view.getByTestId("roster-archived-open"));
    await find(view, "roster-archived:oldhand");
    expect(present(view, "roster-waiting:porter")).toBe(false);
    expect(view.getByTestId("roster-archived").textContent).not.toContain("Waiting for their host");
    view.unmount();
  }, 60_000);

  it("reads Details once when opened from chat and retries a refused first read", async () => {
    seedDock({ id: "chat:warden", kind: "agent-chat", title: "The warden", identity: "warden", memberId: "warden" });
    let reads = 0;
    let failed = true;
    const harness = transport(createScriptedIdentityFamily(), {
      inspect: () => {
        reads++;
        if (failed) throw new Error("temporarily unavailable");
        return { identity: { identity: "warden", health: "ready", addressable: true } };
      },
    });
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    fireEvent.click(await find(view, "conv-action:details"));
    await find(view, "inspect-panel:warden");
    await settle(100);
    expect(reads).toBe(1);
    const retry = await view.findByRole("button", { name: "Retry" });
    failed = false;
    fireEvent.click(retry);
    await find(view, "inspect-state:warden");
    expect(reads).toBe(2);
  });

  it.each([false, true])("drops a closed Details pane’s record even if it is still arriving (%s)", async delayed => {
    seedDock({ id: "chat:warden", kind: "agent-chat", title: "The warden", identity: "warden", memberId: "warden" });
    let count = 0;
    let releaseFirst!: () => void;
    let releaseSecond!: () => void;
    const first = new Promise<void>(resolve => { releaseFirst = resolve; });
    const second = new Promise<void>(resolve => { releaseSecond = resolve; });
    const harness = transport(createScriptedIdentityFamily(), {
      inspect: async () => {
        const old = ++count === 1;
        if (old && delayed) await first;
        if (!old) await second;
        return { identity: { identity: "warden", health: old ? "needs_repair" : "ready", addressable: true } };
      },
    });
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    try {
      fireEvent.click(await find(view, "conv-action:details"));
      await waitFor(() => expect(count).toBe(1));
      if (!delayed) expect((await find(view, "inspect-state:warden")).textContent).toBe("Needs repair");
      fireEvent.click(await find(view, "sidebar-agent:warden"));
      await gone(view, "inspect-panel:warden");
      fireEvent.click(await find(view, "conv-action:details"));
      await find(view, "inspect-panel:warden");
      await waitFor(() => expect(count).toBe(2));
      releaseFirst();
      await settle(60);
      expect(present(view, "inspect-state:warden")).toBe(false);
      releaseSecond();
      expect((await find(view, "inspect-state:warden")).textContent).toBe("Active");
    } finally {
      releaseFirst();
      releaseSecond();
    }
  });

  it("refreshes the roster behind a member's health together with Details", async () => {
    seedDock({ id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" });
    let state = "broken";
    const harness = transport(createScriptedIdentityFamily(), {
      inspect: () => ({ identity: { identity: "warden", health: "ready", addressable: true } }),
    });
    const load = harness.loadExperience;
    harness.loadExperience = async () => ({
      ...await load(), identity_status: { rows: [
        { identity: "warden", state, display_name: "The warden", addressability: "addressable", labels: {} },
      ] },
    } as never);
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    expect((await find(view, "inspect-state:warden")).textContent).toBe("Broken");
    state = "active";
    fireEvent.click(view.getByTestId("inspect-menu:warden"));
    fireEvent.click(await find(view, "inspect-menu:refresh"));
    await waitFor(() => expect(view.getByTestId("inspect-state:warden").textContent).toBe("Active"));
  });

  it("reads a nested inspection record’s member state and offers only supplied repair instructions", async () => {
    const family = createScriptedIdentityFamily();
    const hold = { session_id: "s1", hold: "repair", diagnose_command: "diagnose s1", apply_command: "repair s1" };
    for (const [health, label, session_repair] of [
      ["broken", "Broken"], ["needs_repair", "Needs repair"], ["retired", "Retired"], ["dormant", "Dormant"],
      ["needs_repair", "Needs repair", { hold: "repair" }], ["dormant", "Needs repair", hold],
    ] as const) {
      window.localStorage.clear();
      seedDock({ id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" });
      const inspect = () => ({ identity: { identity: "warden", display_name: "The warden", health, session_repair, addressable: true }, peers: [] });
      const view = render(<ConsoleApp baseUrl="" transport={transport(family, { inspect })} />);
      expect((await find(view, "inspect-state:warden")).textContent).toBe(label);
      expect(view.getByTestId("inspect-status:warden").textContent).toBe(label);
      expect(present(view, "inspect-session-repair:warden")).toBe(session_repair === hold);
      if (session_repair === hold) {
        expect(view.getByTestId("inspect-session-repair-diagnose").textContent).toContain(hold.diagnose_command);
        expect(view.getByTestId("inspect-session-repair-apply").textContent).toContain(hold.apply_command);
      }
      view.unmount();
      cleanup();
    }
  }, 60_000);

  it("an_agent_its_hosts_configuration_also_lists_says_so_at_its_status", async () => {
    const family = createScriptedIdentityFamily();
    const status = (extra: Record<string, unknown> = {}) => ({
      identity: "warden",
      state: "active",
      role: "worker",
      addressability: "addressable",
      display_name: "The warden",
      labels: {},
      continuity: {},
      topology_peers: [],
      ...extra,
    });
    const open = async (answer: Record<string, unknown>): Promise<View> => {
      window.localStorage.clear();
      seedDock({ id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" });
      const details = render(<ConsoleApp baseUrl="" transport={transport(family, { inspect: () => answer })} />);
      await find(details, "inspect-state:warden");
      return details;
    };

    // The status says that the host's roster lists the name while the
    // agent is served from its record: a note in plain words, at the status.
    let view = await open(status({ roster_listing_superseded: true }));
    const note = await find(view, "inspect-roster-superseded:warden");
    expect(note.textContent).toBe(
      "The host's configuration lists an agent of this name too. That entry is not applied: this agent runs from its own record, and a change made here changes that record.",
    );
    expect(note.textContent || "").not.toMatch(/_|superseded|roster.listing/i);
    expect(note.parentElement?.querySelector("[data-testid='inspect-state:warden']") === null).toBe(false);
    view.unmount();
    cleanup();

    // A status that does not say so, or says it in another way than `true`,
    // shows no note.
    for (const answer of [status(), status({ roster_listing_superseded: false }), status({ roster_listing_superseded: "true" })]) {
      view = await open(answer);
      await settle(50);
      expect(present(view, "inspect-roster-superseded:warden")).toBe(false);
      view.unmount();
      cleanup();
    }

    // The gateway's other form of the details answer keeps the agent's
    // facts in its `identity` member, beside `addressable`: the note is
    // read there the same way.
    const nested = (extra: Record<string, unknown> = {}) => ({
      identity: {
        identity: "warden",
        display_name: "The warden",
        runtime_key: "default",
        runtime_member_id: "rt:warden:0",
        visibility: "addressable",
        addressable: true,
        health: "ready",
        labels: {},
        ...extra,
      },
      peers: [],
    });
    view = await open(nested({ roster_listing_superseded: true }));
    expect((await find(view, "inspect-roster-superseded:warden")).textContent).toContain("That entry is not applied");
    view.unmount();
    cleanup();
    for (const answer of [nested(), nested({ roster_listing_superseded: "true" })]) {
      view = await open(answer);
      await settle(50);
      expect(present(view, "inspect-roster-superseded:warden")).toBe(false);
      view.unmount();
      cleanup();
    }
  }, 60_000);

  it("an_agent_whose_record_says_its_hosts_configuration_also_lists_it_says_so_at_its_status", async () => {
    // The agent's record (`meta/identity/get`) says it with
    // `roster_listing_superseded: true`, and only then. The details pane
    // reads that record for its Record section, and says it once, in plain
    // words, at the agent's status: the details answer need not say it.
    const details = { identity: "warden", state: "active", role: "worker", addressability: "addressable", display_name: "The warden", labels: {}, continuity: {}, topology_peers: [] };
    const open = async (family: Family, answer: Record<string, unknown> = details): Promise<View> => {
      window.localStorage.clear();
      seedDock({ id: "inspect:warden", kind: "identity-inspect", title: "The warden details", identity: "warden", memberId: "warden" });
      const pane = render(<ConsoleApp baseUrl="" transport={transport(family, { inspect: () => answer })} />);
      await find(pane, "inspect-state:warden");
      await find(pane, "inspect-record:warden");
      return pane;
    };

    const listed = createScriptedIdentityFamily();
    listed.agents.get("warden").roster_listing_superseded = true;
    let view = await open(listed);
    const note = await find(view, "inspect-roster-superseded:warden");
    expect(note.textContent).toBe(
      "The host's configuration lists an agent of this name too. That entry is not applied: this agent runs from its own record, and a change made here changes that record.",
    );
    expect(note.textContent || "").not.toMatch(/_|superseded|roster.listing/i);
    // At the status, in the pane's overview: not in the Record section.
    expect(note.parentElement?.querySelector("[data-testid='inspect-state:warden']") === null).toBe(false);
    expect(view.getByTestId("inspect-record:warden").textContent || "").not.toContain("That entry is not applied");
    view.unmount();
    cleanup();

    // Said by the record and by the details answer alike: one note.
    view = await open(listed, { ...details, roster_listing_superseded: true });
    await find(view, "inspect-roster-superseded:warden");
    expect(view.getAllByTestId("inspect-roster-superseded:warden")).toHaveLength(1);
    view.unmount();
    cleanup();

    // A record that does not say so, or says it another way than `true`,
    // shows no note.
    for (const said of [undefined, false, "true"]) {
      const family = createScriptedIdentityFamily();
      if (said !== undefined) family.agents.get("warden").roster_listing_superseded = said;
      view = await open(family);
      await settle(50);
      expect(present(view, "inspect-roster-superseded:warden")).toBe(false);
      view.unmount();
      cleanup();
    }
  }, 60_000);

  it("what_a_hosts_preparation_refuses_reads_in_the_consoles_own_words", async () => {
    const family = createScriptedIdentityFamily();
    // A profile whose agents the host prepares takes no agent that was not
    // prepared for it. The gateway refuses the move when it is asked, so
    // the form says so at the profile before anything is sent: in words of
    // the move, never as a matter of versions.
    family.setProfileChange("reviewer", "prepared");
    const { view } = await openRoster(family);
    await selectAgent(view, "warden");
    fireEvent.click(view.getByTestId("roster-action:warden:edit"));
    const edit = await find(view, "identity-edit:warden");
    await within(edit).findByTestId("identity-field:profile", undefined, { timeout: 5_000 });
    fireEvent.click(within(edit).getByTestId("identity-profile:reviewer"));
    const refused = await find(view, "identity-field-error:profile");
    expect(refused.textContent).toBe("An agent cannot be moved into this profile: its host prepares the agents of this profile before their first use. Create a new agent in this profile instead.");
    expect(detailsOf(edit.querySelector("[data-field='profile']"))).toContain("An agent is not moved into a profile its host prepares");
    expect(present(view, "identity-profile-plan")).toBe(false);
    expect(calls(family, "meta/identity/update")).toEqual([]);
    expect(family.agents.get("warden").profile).toBe("worker");
    fireEvent.click(view.getByTestId("identity-cancel"));

    // A read of the team's agents says what is open for each. Where the
    // team's held changes cannot be read the gateway refuses the read, and
    // the list says that it could not be read and to try again: nothing
    // about a decision, and never as if nobody waited.
    family.seed({ name: "porter", display_name: "The porter", profile: "worker", readiness: "preparation_pending" });
    family.scriptNext("meta/identity/list", {
      refuse: {
        kind: "approval_unavailable",
        detail: "The mob's held changes could not be read now, so what is open for its agents is not known: read again later.",
      },
    });
    await openArchived(view);
    const unread = await find(view, "roster-archived-error");
    expect(unread.textContent).toContain("The archived and waiting agents could not be read.");
    expect(unread.textContent).toContain("The team's open requests could not be read just now, so the console cannot say what waits for its agents. Try again shortly.");
    expect(unread.textContent).not.toMatch(/person's (decision|approval)|approve this change|could not be arranged|Nothing was made/);
    expect(detailsOf(unread)).toContain("read again later");
    expect(present(view, "roster-waiting:porter")).toBe(false);
    // Opened again, the list is read again and shows who waits.
    fireEvent.click(view.getByTestId("roster-archived-open"));
    await gone(view, "roster-archived");
    fireEvent.click(view.getByTestId("roster-archived-open"));
    expect((await find(view, "roster-waiting:porter")).textContent).toContain("Waiting for its host");
    expect(present(view, "roster-archived-error")).toBe(false);
    view.unmount();
  }, 60_000);

  it("an_agent_that_waits_for_its_host_can_be_removed_from_the_list_and_is_asked_as_one_that_never_started", async () => {
    // A host can give up on an agent it cannot prepare. The agent then
    // waits for ever, with no member and no row of the roster: the list
    // under the roster is the one place a person can remove it from. The
    // gateway judges the removal, as it does for an archived agent.
    const family = createScriptedIdentityFamily();
    family.seed({ name: "porter", display_name: "The porter", profile: "worker", readiness: "preparation_pending" });
    family.seed({ name: "oldhand", display_name: "Old hand", profile: "worker", archived: true });
    const { view } = await openRoster(family);
    await openArchived(view);
    const waiting = await find(view, "roster-waiting:porter");
    expect(within(waiting).getByTestId("roster-waiting-action:porter:remove").textContent).toBe("Remove");
    expect(present(view, "roster-waiting-action:porter:unarchive")).toBe(false);
    expect(present(view, "roster-archived-action:porter:remove")).toBe(false);
    expect(calls(family, "meta/identity/remove")).toEqual([]);

    // The question is the removal's, for an agent that never started:
    // nothing is harvested, and an archive is no choice for it.
    fireEvent.click(within(waiting).getByTestId("roster-waiting-action:porter:remove"));
    const confirm = await find(view, "identity-confirm:porter:remove");
    expect(confirm.textContent).toContain("Remove The porter for good?");
    expect(confirm.textContent).toContain("It never started: its host has not finished preparing it");
    expect(confirm.textContent).toContain("Its name can never be used again, and this cannot be undone.");
    expect(confirm.textContent || "").not.toMatch(/harvest|Archive is the reversible choice|schedule/);
    expect(within(confirm).queryByTestId("identity-confirm-archive-instead") === null).toBe(true);
    // Nothing is sent before the person confirms.
    expect(calls(family, "meta/identity/remove")).toEqual([]);
    const digest = family.handle("meta/identity/get", { name: "porter" }).result.spec_digest;
    fireEvent.click(within(confirm).getByTestId("identity-confirm-yes"));
    await waitFor(() => expect(noticeWords(view.getByTestId("identity-notice"))).toContain("The porter is removed"), { timeout: 5_000 });
    expect(noticeWords(view.getByTestId("identity-notice"))).toContain("Its name can never be used again.");
    expect(noticeWords(view.getByTestId("identity-notice"))).not.toMatch(/schedule/);
    expect(calls(family, "meta/identity/remove")).toEqual([{ request_id: expect.stringMatching(/\S/), name: "porter", expected_spec_digest: digest }]);
    expect(family.agents.has("porter")).toBe(false);
    // The list, read again, no longer shows it; the archived agent is as it was.
    await gone(view, "roster-waiting:porter");
    await find(view, "roster-archived:oldhand");
    fireEvent.click(view.getByTestId("identity-confirm-cancel"));

    // An archived agent is asked as one that had a conversation, which was
    // harvested when it was archived: its removal harvests nothing more.
    fireEvent.click(view.getByTestId("roster-archived-action:oldhand:remove"));
    const archived = await find(view, "identity-confirm:oldhand:remove");
    expect(archived.textContent).toContain("Its last conversation was already harvested and distilled when it was archived.");
    expect(archived.textContent).toContain("Left archived, it keeps its name, its record, its conversation and its memory, and you can bring it back.");
    expect(archived.textContent || "").not.toContain("is harvested");
    expect(archived.textContent || "").not.toContain("It never started");
    view.unmount();
    cleanup();

    // A launch that offers no removal offers none of a waiting agent either.
    const kept = createScriptedIdentityFamily({ flags: { can_remove: false } });
    kept.seed({ name: "porter", display_name: "The porter", profile: "worker", readiness: "preparation_pending" });
    const second = await openRoster(kept);
    await openArchived(second.view);
    const row = await find(second.view, "roster-waiting:porter");
    expect(row.querySelectorAll("button").length).toBe(0);
    second.view.unmount();
  }, 60_000);

  it("a_person_chooses_an_agents_display_group_in_the_new_agent_and_edit_forms", async () => {
    const family = createScriptedIdentityFamily();
    const { view } = await openRoster(family);

    // New agent: the Group field offers the sections and takes any name; it
    // is sent as a separate display field, trimmed.
    const form = await openNewAgent(view);
    const field = within(form).getByTestId("identity-field:group") as HTMLInputElement;
    const offered = Array.from(document.getElementById(field.getAttribute("list") || "")?.querySelectorAll("option") || [])
      .map((option) => option.getAttribute("value"));
    expect(offered).toEqual(["Personal", "Coordinators", "Domains", "Internal", "Other"]);
    fireEvent.click(within(form).getByTestId("identity-profile:worker"));
    setField(form, "identity-field:name", "scout");
    setField(form, "identity-field:group", "  Ops  ");
    fireEvent.submit(form);
    await find(view, "identity-notice");
    expect(calls(family, "meta/identity/create")).toEqual([{
      request_id: expect.stringMatching(/\S/),
      agents: [{ name: "scout", profile: "worker", presentation_group: "Ops" }],
    }]);
    fireEvent.click(view.getByTestId("identity-cancel"));
    await gone(view, "identity-new-agent");

    // A legacy label and the display group can coexist and differ.
    const read = () => family.handle("meta/identity/get", { name: "scout" }).result;
    expect(read()).toMatchObject({ presentation_group: "Ops", labels: {} });
    const labels = { group: "Legacy", team: "records" };
    family.agents.get("scout").labels = { ...labels };
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:edit"));
    let edit = await find(view, "identity-edit:scout");
    const group = await within(edit).findByTestId("identity-field:group", undefined, { timeout: 5_000 }) as HTMLInputElement;
    expect(group.value).toBe("Ops");
    expect(within(edit).getByDisplayValue("group")).toBeTruthy();
    expect(within(edit).getByDisplayValue("Legacy")).toBeTruthy();
    let digest = family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
    setField(edit, "identity-field:group", "Coordinators");
    submitAgentEdit(edit);
    await find(view, "identity-notice");
    expect(calls(family, "meta/identity/update")).toEqual([{
      request_id: expect.stringMatching(/\S/),
      name: "scout",
      expected_spec_digest: digest,
      set: { presentation_group: "Coordinators" },
    }]);
    fireEvent.click(view.getByTestId("identity-cancel"));

    expect(read()).toMatchObject({ presentation_group: "Coordinators", labels });
    // Emptying the field restores the legacy fallback and preserves labels.
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:edit"));
    edit = await find(view, "identity-edit:scout");
    await within(edit).findByTestId("identity-field:group", undefined, { timeout: 5_000 });
    digest = family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
    setField(edit, "identity-field:group", "   ");
    submitAgentEdit(edit);
    await find(view, "identity-notice");
    expect(calls(family, "meta/identity/update")[1]).toEqual({
      request_id: expect.stringMatching(/\S/),
      name: "scout",
      expected_spec_digest: digest,
      set: { clear_presentation_group: true },
    });
    fireEvent.click(view.getByTestId("identity-cancel"));

    expect(read()).not.toHaveProperty("presentation_group");
    expect(read().labels).toEqual(labels);
    // A host declaration appears as a hint and cannot be edited.
    family.agents.get("scout").labels = { console_group: "Front desk", group: "Ops" };
    await selectAgent(view, "scout");
    fireEvent.click(view.getByTestId("roster-action:scout:edit"));
    edit = await find(view, "identity-edit:scout");
    await within(edit).findByTestId("identity-field:group", undefined, { timeout: 5_000 });
    expect((within(edit).getByTestId("identity-field:group") as HTMLInputElement).value).toBe("");
    expect(within(edit).getByText(/The host's console_group label \("Front desk"\) takes precedence/)).toBeTruthy();
    expect(within(edit).queryByDisplayValue("console_group")).toBeNull();
    expect(within(edit).getByDisplayValue("Ops")).toBeTruthy();
  }, 60_000);
});
