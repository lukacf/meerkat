import React from "react";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { AccessPanel, type AccessPreviewResult } from "./AccessPanel";
import { AgentDirectoryProvider, createAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import { familiesFor } from "./access-model";
import type { ConsoleAccessConfig } from "../types";

// The seeded preview's access: enforced, an anonymous console that manages
// access through the catch-all rule, two groups and five rules.
const ACTIONS = ["agent.view", "agent.send", "agent.memory.read", "mob.memory.read", "gating.view", "gating.decide", "workgraph.manage", "access.admin", "mobpack.author", "mobpack.deploy"];
const CONFIG: ConsoleAccessConfig = {
  enabled: true,
  admins: ["ops-lead@example.com"],
  groups: {
    contractors: { description: "Seasonal support contractors", members: ["temp1@example.com", "temp2@example.com"] },
    "support-leads": { members: ["ana.lima@example.com"] },
  },
  rules: [
    { id: "console-operators", effect: "allow", actions: ["*"], description: "Anyone who can open this console may operate the team" },
    { id: "no-host-deploys", effect: "deny", actions: ["mobpack.deploy"], description: "Mobpack deploys run only from the release pipeline" },
    { id: "leads-decide-approvals", effect: "allow", groups: ["support-leads"], actions: ["gating.view", "gating.decide", "workgraph.manage"], description: "Support leads decide approvals" },
    { id: "contractors-domain-desks", effect: "allow", groups: ["contractors"], actions: ["agent.view", "agent.send", "agent.memory.read"], agents: ["billing"], description: "Contractors talk to the domain desks only" },
    { id: "contractors-no-memory", effect: "deny", groups: ["contractors"], actions: ["agent.memory.read", "mob.memory.read"], description: "Contractors never read team memory" },
  ],
};

function props(overrides: Partial<React.ComponentProps<typeof AccessPanel>> = {}) {
  return {
    status: { available: true, enabled: true, revision: 5, owner_instance: "owner", conditional_mutations: "checked_v1", subject: null, can_administer: true, is_admin: false, actions: ACTIONS },
    config: CONFIG,
    agents: [{ identity: "billing", label: "Billing" }, { identity: "shipping", label: "Shipping" }],
    onRefresh: vi.fn(), onSetEnabled: vi.fn(), onSaveAdmins: vi.fn(), onUpsertRule: vi.fn(),
    onDeleteRule: vi.fn(), onSaveGroup: vi.fn(), onDeleteGroup: vi.fn(),
    onPreview: vi.fn(async (subject: string, action: string): Promise<AccessPreviewResult> => ({ allowed: action !== "mobpack.deploy", reason: subject ? null : "no subject" })),
    ...overrides,
  } as React.ComponentProps<typeof AccessPanel>;
}

describe("Console access at a glance", () => {
  it("says it is enforcing and who is signed in, and how they manage access", () => {
    render(<AccessPanel {...props()} />);
    expect(screen.getByTestId("access-state").textContent).toBe("Enforcing");
    expect(screen.getByTestId("access-state").getAttribute("data-tone")).toBe("ok");
    const summary = screen.getByTestId("access-summary").textContent ?? "";
    expect(summary.includes("5 rules · 2 groups · Not signed in · you manage access through a rule")).toBe(true);
    expect(screen.getByRole("heading", { name: "Console access", exact: true }).tagName).toBe("H2");
  });
});

describe("the access matrix", () => {
  it("marks each row and family from the rules, in words for assistive tech", () => {
    render(<AccessPanel {...props()} />);
    const matrix = screen.getByTestId("access-matrix");
    expect(within(matrix).getByText("Computed from the rules; click a cell to check it.")).toBeTruthy();
    const everyoneAdmin = screen.getByTestId("access-matrix-cell:everyone:admin");
    expect(everyoneAdmin.getAttribute("data-state")).toBe("some");
    expect(everyoneAdmin.getAttribute("aria-label")?.startsWith("Everyone, Admin: partly allowed: 2 of 3 permissions")).toBe(true);
    expect(screen.getByTestId("access-matrix-cell:admins:memory").getAttribute("data-state")).toBe("all");
    // Both memory reads are denied to contractors, whatever else allows them.
    expect(screen.getByTestId("access-matrix-cell:group:contractors:memory").getAttribute("data-state")).toBe("denied");
    expect(screen.getByTestId("access-matrix-cell:group:contractors:memory").getAttribute("aria-label")).toBe("contractors group, Memory: denied by a rule");
  });

  it("is one tab stop the arrow keys move through", () => {
    render(<AccessPanel {...props()} />);
    const first = screen.getByTestId("access-matrix-cell:admins:view");
    expect(first.getAttribute("tabindex")).toBe("0");
    expect(screen.getByTestId("access-matrix-cell:admins:message").getAttribute("tabindex")).toBe("-1");
    act(() => first.focus());
    fireEvent.keyDown(first, { key: "ArrowRight" });
    expect(document.activeElement?.getAttribute("data-testid")).toBe("access-matrix-cell:admins:message");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement?.getAttribute("data-testid")).toBe("access-matrix-cell:group:contractors:message");
    fireEvent.keyDown(document.activeElement!, { key: "End" });
    expect(document.activeElement?.getAttribute("data-testid")).toBe("access-matrix-cell:group:contractors:admin");
  });

  it("keeps a single keyboard stop across 520 people, searches off-page rows and checks the right person", async () => {
    const subjects = Array.from({ length: 520 }, (_, i) => `user-${i.toString().padStart(3, "0")}`);
    const rules = [{ id: "shared", effect: "allow" as const, actions: ["agent.send"], subjects },
      { id: "blocked", effect: "deny" as const, actions: ["agent.send"], groups: ["contractors"] }];
    const input = props({ readOnly: true, config: { ...CONFIG, rules,
      groups: { contractors: { members: [subjects[519]!, subjects[519]!] } } } });
    render(<AccessPanel {...input} />);
    const table = screen.getByRole("grid");
    expect(table.getAttribute("aria-rowcount")).toBe("524");
    const cells = () => table.querySelectorAll("button[data-cell]");
    const first = screen.getByTestId("access-matrix-cell:admins:view");
    expect(cells().length).toBe(12 * familiesFor(ACTIONS).length);
    act(() => first.focus());
    const key = (key: string, ctrlKey = false) => {
      fireEvent.keyDown(document.activeElement!, { key, ctrlKey });
      expect(table.querySelectorAll('button[tabindex="0"]')).toHaveLength(1);
      return document.activeElement?.getAttribute("data-testid");
    };
    expect(key("PageDown")).toBe("access-matrix-cell:person:user-010:view");
    expect(key("ArrowUp")).toBe("access-matrix-cell:person:user-009:view");
    expect(key("ArrowDown")).toBe("access-matrix-cell:person:user-010:view");
    expect(key("End", true)).toBe("access-matrix-cell:everyone:admin");
    expect(document.activeElement?.closest("tr")?.getAttribute("aria-rowindex")).toBe("524");
    expect(key("Home", true)).toBe("access-matrix-cell:admins:view");

    const search = screen.getByTestId("access-matrix-search");
    fireEvent.change(search, { target: { value: "user-519" } });
    const target = screen.getByTestId("access-matrix-cell:person:user-519:message");
    expect(target.getAttribute("data-state")).toBe("denied");
    expect(table.getAttribute("aria-rowcount")).toBe("2");
    expect(table.textContent).toContain("in contractors");
    await act(async () => { target.focus(); fireEvent.click(target); });
    expect(input.onPreview).toHaveBeenCalledWith("user-519", "agent.send", undefined);
    fireEvent.click(screen.getByTestId("access-check-close"));
    expect(document.activeElement).toBe(target);
    fireEvent.change(search, { target: { value: "absent" } });
    expect(cells()).toHaveLength(0);
    expect(screen.getByText("No matching people or groups")).toBeTruthy();
    fireEvent.keyDown(search, { key: "Escape" });
    expect(table.querySelectorAll('button[tabindex="0"]')).toHaveLength(1);
  });

  it("checks a cell with the runtime as someone the row stands for, and shows the verified answers", async () => {
    const input = props();
    render(<AccessPanel {...input} />);
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:group:contractors:admin")); });
    const drawer = screen.getByTestId("access-check");
    expect(drawer.getAttribute("aria-label")).toBe("Check access: contractors group, Admin");
    expect(within(drawer).getByText("Checked as temp1@example.com, a member of contractors.")).toBeTruthy();
    expect((input.onPreview as ReturnType<typeof vi.fn>).mock.calls.map((call) => call.slice(0, 2))).toEqual([
      ["temp1@example.com", "access.admin"], ["temp1@example.com", "mobpack.author"], ["temp1@example.com", "mobpack.deploy"],
    ]);
    expect(within(drawer).getByTestId("access-check-answer:mobpack.deploy").getAttribute("data-allowed")).toBe("false");
    expect(within(drawer).getAllByText("verified").length).toBe(3);
    expect(within(drawer).getByText('Denied by "Mobpack deploys run only from the release pipeline"')).toBeTruthy();
    fireEvent.click(within(drawer).getByTestId("access-check-close"));
    expect(screen.queryByTestId("access-check") === null).toBe(true);
  });

  it("checks once across host renders and uses the latest callback on demand", async () => {
    const input = props();
    const view = render(<AccessPanel {...input} />);
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:group:contractors:admin")); });
    const onPreview = vi.fn(async () => ({ allowed: false }));
    const next = { ...input, status: { ...input.status!, actions: [...ACTIONS] }, config: { ...CONFIG }, onPreview };
    view.rerender(<AccessPanel {...next} />);
    view.rerender(<AccessPanel {...next} loading />);
    expect(screen.queryAllByText("verified")).toHaveLength(0);
    view.rerender(<AccessPanel {...next} />);
    expect(onPreview).not.toHaveBeenCalled();
    expect(input.onPreview).toHaveBeenCalledTimes(3);
    expect(screen.getAllByText("verified")).toHaveLength(3);
    await act(async () => { fireEvent.click(screen.getByTestId("access-check-run")); });
    expect(onPreview).toHaveBeenCalledTimes(3);
    expect(screen.getByTestId("access-check-answer:access.admin").getAttribute("data-allowed")).toBe("false");
  });

  it("rechecks the current group member after a policy update and ignores a late result", async () => {
    let finish!: (result: AccessPreviewResult) => void;
    const pending = new Promise<AccessPreviewResult>(resolve => { finish = resolve; });
    const input = props({ onPreview: vi.fn(() => pending) });
    const view = render(<AccessPanel {...input} />);
    fireEvent.click(screen.getByTestId("access-matrix-cell:group:contractors:message"));
    expect(input.onPreview).toHaveBeenCalledWith("temp1@example.com", "agent.send", undefined);
    const onPreview = vi.fn(async () => ({ allowed: false }));
    const next = { ...input, status: { ...input.status!, revision: 6 }, onPreview,
      config: { ...CONFIG, groups: { contractors: { members: ["reassigned"] } } } };
    await act(async () => { view.rerender(<AccessPanel {...next} />); });
    expect(onPreview).toHaveBeenCalledWith("reassigned", "agent.send", undefined);
    await act(async () => { finish({ allowed: true }); });
    expect(screen.getByTestId("access-check-answer:agent.send").getAttribute("data-allowed")).toBe("false");
    view.rerender(<AccessPanel {...next} config={{ ...CONFIG, groups: {} }} />);
    expect(screen.queryByTestId("access-check")).toBeNull();
    view.rerender(<AccessPanel {...next} />);
    expect(screen.queryByTestId("access-check")).toBeNull();
  });

  it("never shows an agent's answer against a missing or silently reset selection", async () => {
    const input = props();
    const view = render(<AccessPanel {...input} />);
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:everyone:message")); });
    await act(async () => {
      fireEvent.change(screen.getByTestId("access-check-agent"), { target: { value: "billing" } });
    });
    expect(input.onPreview).toHaveBeenLastCalledWith("", "agent.send", "billing");
    view.rerender(<AccessPanel {...input} agents={[]} />);
    expect(screen.queryByText("verified")).toBeNull();
    expect((screen.getByTestId("access-check-agent") as HTMLSelectElement).value).toBe("billing");
    expect((screen.getByTestId("access-check-run") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("access-tab:preview"));
    view.rerender(<AccessPanel {...input} />);
    fireEvent.change(screen.getByTestId("access-preview-subject"), { target: { value: "person" } });
    fireEvent.change(screen.getByTestId("access-preview-agent"), { target: { value: "billing" } });
    await act(async () => { fireEvent.click(screen.getByTestId("access-preview-run")); });
    expect(screen.getByTestId("access-preview-result")).toBeTruthy();
    view.rerender(<AccessPanel {...input} agents={[]} />);
    expect(screen.queryByTestId("access-preview-result")).toBeNull();
    expect((screen.getByTestId("access-preview-run") as HTMLButtonElement).disabled).toBe(true);
  });

  it("checks the everyone row as someone not signed in", async () => {
    const input = props();
    render(<AccessPanel {...input} />);
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:everyone:message")); });
    expect((input.onPreview as ReturnType<typeof vi.fn>).mock.calls[0]).toEqual(["", "agent.send", undefined]);
    expect(screen.getByText("Checked as someone who is not signed in.")).toBeTruthy();
  });

  it("checks an agent-scoped permission on an agent the rule names", async () => {
    const input = props({ config: { ...CONFIG, rules: CONFIG.rules!.filter((rule) => rule.id !== "console-operators") } });
    render(<AccessPanel {...input} />);
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:group:contractors:message")); });
    expect((input.onPreview as ReturnType<typeof vi.fn>).mock.calls[0]).toEqual(["temp1@example.com", "agent.send", "billing"]);
    expect((screen.getByTestId("access-check-agent") as HTMLSelectElement).value).toBe("billing");
  });
});

describe("rules, groups and the rule editor", () => {
  it("says which deny rule takes permissions from an allow rule", () => {
    render(<AccessPanel {...props()} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    const coverage = screen.getByTestId("access-rule-coverage:console-operators");
    expect(coverage.textContent).toBe('Partly overridden: Deploy team packages denied by "Mobpack deploys run only from the release pipeline".');
    expect(coverage.getAttribute("data-tone")).toBe("warn");
    expect(screen.getByTestId("access-rule-coverage:no-host-deploys").textContent?.startsWith('Overrides "Anyone who can open this console may operate the team"')).toBe(true);
    expect(screen.queryByTestId("access-rule-coverage:leads-decide-approvals") === null).toBe(true);
    // A wildcard reads in words, its key in the tooltip.
    const all = within(screen.getByTestId("access-rule:console-operators")).getByText("All actions");
    expect(all.getAttribute("title")).toBe("*");
  });

  it("edits a rule that holds a pattern: the pattern is removable and saves as it is", async () => {
    const input = props({ status: { available: true, enabled: true, revision: 5, owner_instance: "owner", conditional_mutations: "checked_v1", subject: "ops-lead@example.com", can_administer: true, is_admin: true, actions: ACTIONS } });
    input.onUpsertRule = vi.fn(async () => true);
    render(<AccessPanel {...input} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    fireEvent.click(screen.getByTestId("access-rule-edit:console-operators"));
    const pattern = screen.getByTestId("access-rule-action:*");
    expect(pattern.textContent).toBe("All actions");
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(pattern);
    expect(screen.queryByTestId("access-rule-action:*") === null).toBe(true);
    fireEvent.click(screen.getByTestId("access-rule-action:agent.view"));
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect((input.onUpsertRule as ReturnType<typeof vi.fn>).mock.calls[0][0].actions).toEqual(["agent.view"]);
  });

  it("blocks a save only while a permission the runtime does not list remains", () => {
    const stale = { ...CONFIG, rules: [{ id: "old", effect: "allow" as const, actions: ["agent.view", "custom.retired.action"] }] };
    render(<AccessPanel {...props({ config: stale, status: { available: true, enabled: true, revision: 5, owner_instance: "owner", conditional_mutations: "checked_v1", subject: "ops-lead@example.com", can_administer: true, is_admin: true, actions: ACTIONS } })} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    fireEvent.click(screen.getByTestId("access-rule-edit:old"));
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("access-rule-unknown-actions").textContent).toBe("This runtime does not list custom.retired.action. Remove it to save the rule.");
    fireEvent.click(screen.getByTestId("access-rule-action:custom.retired.action"));
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(false);
  });

  it("finds remote targets and people by name, keeps the full rule in the editor and restores focus", async () => {
    const agents = Array.from({ length: 520 }, (_, i) => "worker-" + (i + 1));
    const directory = createAgentDirectory(agents.map((id, i) => ({ id, label: "Logistics " + (i + 1) })));
    const subjects = agents.map(id => id + "@example.test");
    const wide = { id: "wide", agents, subjects, actions: ["agent.view"], effect: "allow" as const };
    const rules = [...agents.map(id => ({ id, agents: [id], actions: ["agent.send"], effect: "deny" as const })), wide];
    const options = props({ config: { ...CONFIG, rules } });
    render(<AgentDirectoryProvider directory={directory}><AccessPanel {...options} /></AgentDirectoryProvider>);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    const search = screen.getByTestId("access-rules-search") as HTMLInputElement;
    expect(screen.getAllByTestId(/^access-rule:/)).toHaveLength(12);
    expect(screen.queryByTestId("access-rule:wide")).toBeNull();
    fireEvent.change(search, { target: { value: "Logistics 520" } });
    const card = within(screen.getByTestId("access-rule:wide"));
    expect(card.getByText("Logistics 520")).toBeTruthy();
    fireEvent.click(card.getByRole("button", { name: "Browse 520 targets for wide" }));
    expect(card.getByText("Logistics 12")).toBeTruthy();
    fireEvent.change(card.getByLabelText("Select range of targets for wide"), { target: { value: "43" } });
    expect(card.getByText("Logistics 520")).toBeTruthy();
    fireEvent.change(search, { target: { value: "worker-511@example.test view agents" } });
    expect(card.getByText("worker-511@example.test")).toBeTruthy();
    expect(screen.getAllByTestId(/^access-rule:/)).toHaveLength(1);
    fireEvent.click(screen.getByTestId("access-rule-edit:wide"));
    const description = screen.getByTestId("access-rule-description");
    expect(document.activeElement).toBe(description);
    fireEvent.change(description, { target: { value: "Saved description" } });
    fireEvent.change(search, { target: { value: "worker-1 deny" } });
    expect(screen.queryByTestId("access-rule-edit:worker-1")).toBeNull();
    expect(screen.getByTestId("access-rule-description")).toBe(description);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(options.onUpsertRule).toHaveBeenCalledWith({ ...wide, description: "Saved description" }, expect.anything());
    expect(document.activeElement).toBe(search);
  });

  it("checks filtered cards against all rules and pages long explanations on read-only connections", () => {
    const rules = [
      { id: "base", effect: "allow" as const, actions: ["agent.view"] },
      ...Array.from({ length: 26 }, (_, i) => ({
        id: "block-" + i, description: "Block number " + i, actions: ["agent.view"], effect: "deny" as const,
      })),
    ];
    render(<AccessPanel {...props({ config: { ...CONFIG, rules }, readOnly: true })} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    const search = screen.getByTestId("access-rules-search");
    expect(search.matches(":disabled")).toBe(false);
    fireEvent.change(search, { target: { value: "base" } });
    const coverage = within(screen.getByTestId("access-rule-coverage:base"));
    expect(coverage.getByText("Grants nothing")).toBeTruthy();
    fireEvent.click(coverage.getByRole("button", { name: "26 deny rules" }));
    expect(coverage.getAllByRole("listitem")).toHaveLength(6);
    fireEvent.change(coverage.getByLabelText("Select range of deny rules for base"), { target: { value: "4" } });
    expect(coverage.getByText(/Block number 25/)).toBeTruthy();
    expect(screen.queryByTestId("access-rule-new")).toBeNull();
    expect(screen.queryByTestId("access-rule-edit:base")).toBeNull();
  });

  it("finds members across ranges and edits the full group without losing the filter or the draft", async () => {
    const members = Array.from({ length: 520 }, (_, i) => "member-" + (i + 1) + "@example.test");
    const config = { ...CONFIG, groups: { contractors: { description: "Seasonal", members } } };
    const options = props({ config });
    render(<AccessPanel {...options} />);
    const groups = () => fireEvent.click(screen.getByTestId("access-tab:groups"));
    groups();
    expect(screen.getAllByRole("button", { name: /^Inspect access/ })).toHaveLength(12);
    const filter = () => screen.getByTestId("access-groups-search") as HTMLInputElement;
    fireEvent.change(filter(), { target: { value: "Seasonal MEMBER-520" } });
    expect(screen.getAllByRole("button", { name: /^Inspect access/ })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Inspect access for " + members[519] }));
    expect((screen.getByTestId("access-preview-subject") as HTMLInputElement).value).toBe(members[519]);
    expect(options.onPreview).not.toHaveBeenCalled();
    groups();
    expect(filter().value).toBe("Seasonal MEMBER-520");
    fireEvent.click(screen.getByTestId("access-group-edit:contractors"));
    const editor = screen.getByTestId("access-group-members") as HTMLTextAreaElement;
    expect(document.activeElement).toBe(editor);
    expect(editor.value.split("\n")).toEqual(members);
    fireEvent.change(editor, { target: { value: editor.value + "\nextra, final" } });
    fireEvent.change(filter(), { target: { value: "different group" } });
    expect(screen.getByText("No matching groups or members")).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByTestId("access-group-save")); });
    expect(options.onSaveGroup).toHaveBeenCalledWith("contractors", {
      description: "Seasonal", members: [...members, "extra", "final"],
    }, expect.objectContaining({ config }));
    expect(document.activeElement).toBe(filter());
  });

  it("does not turn a new group draft into an overwrite, including across a refresh", () => {
    const options = props();
    const view = render(<AccessPanel {...options} />);
    fireEvent.click(screen.getByTestId("access-tab:groups"));
    const input = screen.getByTestId("access-group-name");
    const save = screen.getByTestId("access-group-save") as HTMLButtonElement;
    fireEvent.change(input, { target: { value: "  contractors " } });
    expect(save.disabled).toBe(true);
    fireEvent.change(input, { target: { value: "ops" } });
    expect(save.disabled).toBe(false);
    view.rerender(<AccessPanel {...options} config={{ ...CONFIG, groups: { ops: { members: ["amy"] } } }} />);
    expect(save.disabled).toBe(true);
    fireEvent.change(input, { target: { value: "contractors" } });
    expect(save.disabled).toBe(true);
    fireEvent.click(save);
    expect(options.onSaveGroup).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByTestId("access-group-edit:ops")).toBeTruthy();
  });

  it("keeps admin and approver searches available in read-only mode", () => {
    const admins = Array.from({ length: 18 }, (_, i) => "desk-" + i);
    const approvers = Object.fromEntries(admins.map(id => ["role:" + id, { subjects: [id] }]));
    const config = { ...CONFIG, admins, approvers };
    render(<AccessPanel {...props({ config, readOnly: true })} />);
    for (const list of ["admins", "approvers"]) {
      const field = screen.getByTestId("access-" + list + "-search") as HTMLInputElement;
      expect(field.matches(":disabled")).toBe(false);
      fireEvent.change(field, { target: { value: "desk-17" } });
    }
    expect(within(screen.getByTestId("access-approvers")).getByText("role:desk-17")).toBeTruthy();
    expect(screen.queryByTestId("access-edit-admins")).toBeNull();
  });

  it("lists group members as chips that inspect their access, and the rules that use the group", () => {
    render(<AccessPanel {...props()} />);
    fireEvent.click(screen.getByTestId("access-tab:groups"));
    const contractors = screen.getByTestId("access-group:contractors");
    expect(within(contractors).getByText("temp1@example.com").classList.contains("access-member__name")).toBe(true);
    const used = screen.getByTestId("access-group-rules:contractors").textContent ?? "";
    expect(used.includes("Contractors talk to the domain desks only")).toBe(true);
    expect(used.includes("Contractors never read team memory")).toBe(true);
    fireEvent.click(within(contractors).getByRole("button", { name: "Inspect access for temp2@example.com" }));
    expect((screen.getByTestId("access-preview-subject") as HTMLInputElement).value).toBe("temp2@example.com");
    expect(screen.getByRole("option", { name: "No specific agent" })).toBeTruthy();
    expect(screen.queryByRole("option", { name: "Any agent" }) === null).toBe(true);
  });

  it("member_keyed: a rule that lists mobs is edited and saved with the mobs it lists, shown read only", async () => {
    const listed = {
      ...CONFIG,
      rules: [
        ...(CONFIG.rules ?? []),
        { id: "harbor-desks", effect: "allow" as const, groups: ["contractors"], actions: ["agent.view"], agents: ["billing"], mobs: ["harbor", "quay"], description: "Contractors see the harbor desks" },
      ],
    };
    const input = props({ config: listed, status: { available: true, enabled: true, revision: 5, owner_instance: "owner", conditional_mutations: "checked_v1", subject: "ops-lead@example.com", can_administer: true, is_admin: true, actions: ACTIONS } });
    input.onUpsertRule = vi.fn(async () => true);
    render(<AccessPanel {...input} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    const card = screen.getByTestId("access-rule:harbor-desks");
    expect(within(card).getByText("harbor team").getAttribute("title")).toBe("Team harbor");
    expect(within(card).getByText("quay team")).toBeTruthy();
    fireEvent.click(screen.getByTestId("access-rule-edit:harbor-desks"));
    const teams = screen.getByTestId("access-rule-mobs");
    expect(teams.textContent).toBe("Teams: harbor, quay. This rule keeps the teams it lists; they are set in the access file, not here.");
    expect(teams.querySelector("input, textarea, select, button")).toBe(null);
    fireEvent.click(screen.getByTestId("access-rule-action:agent.send"));
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    const saved = (input.onUpsertRule as ReturnType<typeof vi.fn>).mock.calls[0][0];
    expect(saved.mobs).toEqual(["harbor", "quay"]);
    expect(saved.actions).toEqual(["agent.view", "agent.send"]);
    expect(saved.agents).toEqual(["billing"]);
  });

  it("member_keyed: a rule card names the teams of a rule that lists only teams", () => {
    const listed = {
      ...CONFIG,
      rules: [
        { id: "every-team", effect: "allow" as const, actions: ["agent.view"], mobs: ["*"] },
        { id: "quay-only", effect: "deny" as const, actions: ["agent.send"], mobs: ["quay"] },
      ],
    };
    render(<AccessPanel {...props({ config: listed })} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    const every = screen.getByTestId("access-rule:every-team");
    expect(within(every).getByText("Every team").getAttribute("title")).toBe("Every team");
    expect(within(every).queryByText("All agents") === null).toBe(true);
    const quay = screen.getByTestId("access-rule:quay-only");
    expect(within(quay).getByText("quay team").getAttribute("title")).toBe("Team quay");
    expect(within(quay).queryByText("All agents") === null).toBe(true);
  });

  it("member_keyed: a rule of the default mob shows no teams line and is saved without mobs", async () => {
    const input = props({ status: { available: true, enabled: true, revision: 5, owner_instance: "owner", conditional_mutations: "checked_v1", subject: "ops-lead@example.com", can_administer: true, is_admin: true, actions: ACTIONS } });
    input.onUpsertRule = vi.fn(async () => true);
    render(<AccessPanel {...input} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    fireEvent.click(screen.getByTestId("access-rule-edit:contractors-domain-desks"));
    expect(screen.queryByTestId("access-rule-mobs") === null).toBe(true);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    const saved = (input.onUpsertRule as ReturnType<typeof vi.fn>).mock.calls[0][0];
    expect("mobs" in saved).toBe(false);
    expect(saved.agents).toEqual(["billing"]);
  });

  it("member_keyed: a new rule cannot take the ID of an existing rule, so it never replaces one that lists mobs", async () => {
    const listed = {
      ...CONFIG,
      rules: [
        ...(CONFIG.rules ?? []),
        { id: "harbor-desks", effect: "allow" as const, actions: ["agent.view"], agents: ["billing"], mobs: ["harbor"], description: "Contractors see the harbor desks" },
      ],
    };
    const input = props({ config: listed, status: { available: true, enabled: true, revision: 5, owner_instance: "owner", conditional_mutations: "checked_v1", subject: "ops-lead@example.com", can_administer: true, is_admin: true, actions: ACTIONS } });
    input.onUpsertRule = vi.fn(async () => true);
    render(<AccessPanel {...input} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    fireEvent.click(screen.getByTestId("access-rule-new"));
    // The ID as the runtime would store it: without the space around it.
    for (const taken of ["harbor-desks", "  harbor-desks "]) {
      fireEvent.change(screen.getByTestId("access-rule-id"), { target: { value: taken } });
      expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(true);
      expect(screen.getByTestId("access-rule-id-taken").textContent).toBe('The ID "harbor-desks" is the ID of an existing rule. A new rule needs an ID of its own; to change that rule, edit it.');
      await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    }
    expect((input.onUpsertRule as ReturnType<typeof vi.fn>).mock.calls.length).toBe(0);
    // An ID no rule has is saved, as a rule of the default mob.
    fireEvent.change(screen.getByTestId("access-rule-id"), { target: { value: "harbor-desks-2" } });
    expect(screen.queryByTestId("access-rule-id-taken") === null).toBe(true);
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(false);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    const calls = (input.onUpsertRule as ReturnType<typeof vi.fn>).mock.calls;
    expect(calls.length).toBe(1);
    expect(calls[0][0].id).toBe("harbor-desks-2");
    expect("mobs" in calls[0][0]).toBe(false);
  });

  it("member_keyed: a new rule's ID is checked against the rules on screen and the rules its save is made against", () => {
    const harbor = { id: "harbor-desks", effect: "deny" as const, actions: ["agent.send"], mobs: ["harbor"] };
    const quay = { id: "quay-desks", effect: "allow" as const, actions: ["agent.view"], mobs: ["quay"] };
    const status = { available: true, enabled: true, revision: 5, owner_instance: "owner", conditional_mutations: "checked_v1", subject: "ops-lead@example.com", can_administer: true, is_admin: true, actions: ACTIONS };
    const input = props({ config: { ...CONFIG, rules: [harbor] }, status });
    const view = render(<AccessPanel {...input} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    fireEvent.click(screen.getByTestId("access-rule-new"));
    // A rule that appears while the form is open takes its ID too.
    fireEvent.change(screen.getByTestId("access-rule-id"), { target: { value: "quay-desks" } });
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(false);
    view.rerender(<AccessPanel {...input} config={{ ...CONFIG, rules: [quay] }} status={{ ...status, revision: 6 }} />);
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("access-rule-id-taken").textContent?.startsWith('The ID "quay-desks" is the ID of an existing rule.')).toBe(true);
    // The form was opened against the configuration that holds
    // "harbor-desks": its save is made against that one, whatever is on
    // screen now.
    fireEvent.change(screen.getByTestId("access-rule-id"), { target: { value: "harbor-desks" } });
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByTestId("access-rule-id"), { target: { value: "wharf-desks" } });
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows the approvers read only", () => {
    const withApprovers = { ...CONFIG, approvers: { "role:release": { subjects: ["carol@example.com"], groups: ["support-leads"] } } } as ConsoleAccessConfig;
    render(<AccessPanel {...props({ config: withApprovers })} />);
    const approvers = screen.getByTestId("access-approvers");
    expect(within(approvers).getByText("role:release")).toBeTruthy();
    expect(approvers.textContent?.includes("carol@example.com · support-leads group")).toBe(true);
    expect(within(approvers).queryByRole("button") === null).toBe(true);
  });
});

describe("the access screen: adding single tools to an agent", () => {
  const ASSIGN = "agent.tools.assign";
  const MANAGE = "agent.tool_grants.manage";
  /** The action entry of a rule that is about one tool. */
  const unit = (tool: string) => `${ASSIGN}:${tool}`;
  const NOTE = 'Adding a tool needs the tool listed in an allow rule here and "Grant tools to agents" on the agent. Handing an added tool back needs only "Grant tools to agents", and no tool.';
  const TOOL_ACTIONS = [...ACTIONS, MANAGE, ASSIGN];
  const LEADS_ADD_SEARCH = { id: "leads-add-search", effect: "allow" as const, groups: ["support-leads"], actions: [unit("web_search"), unit("read_file")], description: "Support leads add the search tools" };
  const TOOL_CONFIG: ConsoleAccessConfig = {
    ...CONFIG,
    rules: [
      ...CONFIG.rules!,
      LEADS_ADD_SEARCH,
      { id: "leads-hand-back", effect: "allow", groups: ["support-leads"], actions: [MANAGE], description: "Support leads hand tools back" },
      { id: "contractors-no-tools", effect: "deny", groups: ["contractors"], actions: [ASSIGN], description: "Contractors add no tool" },
    ],
  };
  const toolProps = (overrides: Partial<React.ComponentProps<typeof AccessPanel>> = {}) => {
    const base = props(overrides);
    return { ...base, status: { ...base.status!, actions: TOOL_ACTIONS }, config: TOOL_CONFIG, ...overrides } as React.ComponentProps<typeof AccessPanel>;
  };
  /** The panel over the tool rules and `more`, on its Rules tab, with the saves it is asked for. */
  const rulesTab = (more: ConsoleAccessConfig["rules"] = []) => {
    const input = toolProps({ config: { ...TOOL_CONFIG, rules: [...TOOL_CONFIG.rules!, ...more!] } });
    input.onUpsertRule = vi.fn(async () => true);
    render(<AccessPanel {...input} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    return { saves: (input.onUpsertRule as ReturnType<typeof vi.fn>).mock.calls };
  };
  /** Every place of an element where a rule's entry about one tool could show as a key. */
  const rawUnitKeys = (element: HTMLElement) => element.outerHTML.split(`${ASSIGN}:`).length - 1;

  it("offers the permission in words, in the Tools column of the matrix", () => {
    render(<AccessPanel {...toolProps()} />);
    // The catch-all rule lists no tool, so it gives the hand-back permission and no tool to add.
    expect(screen.getByTestId("access-matrix-cell:everyone:tools").getAttribute("data-state")).toBe("some");
    expect(screen.getByTestId("access-matrix-cell:group:support-leads:tools").getAttribute("data-state")).toBe("some");
    expect(screen.getByTestId("access-matrix-cell:admins:tools").getAttribute("data-state")).toBe("all");
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    fireEvent.click(screen.getByTestId("access-rule-edit:leads-add-search"));
    // The rule only lists tools: the permission they are of leads, chosen, in words.
    const action = screen.getByTestId(`access-rule-action:${ASSIGN}`);
    expect(action.textContent).toBe("Add single tools to agents");
    expect(action.getAttribute("title")).toBe(ASSIGN);
    expect(action.getAttribute("data-selected")).toBe("true");
  });

  it("says in the check of a cell which tools the rules give and what else adding needs, that a rule that lists none gives none, and that a deny without a tool denies all", async () => {
    render(<AccessPanel {...toolProps()} />);
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:group:support-leads:tools")); });
    let drawer = screen.getByTestId("access-check");
    // The rule that only lists tools is matched; and the tools alone are not enough to add one.
    expect(within(drawer).getByTestId(`access-check-answer:${ASSIGN}`).querySelector(".access-check__why")?.textContent)
      .toBe('Only the tools the rules list (read_file, web_search), by "Support leads add the search tools"; adding one also needs "Grant tools to agents" on the agent');
    fireEvent.click(within(drawer).getByTestId("access-check-close"));
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:everyone:tools")); });
    drawer = screen.getByTestId("access-check");
    expect(within(drawer).getByTestId(`access-check-answer:${ASSIGN}`).getAttribute("data-state")).toBe("none");
    expect(within(within(drawer).getByTestId(`access-check-answer:${ASSIGN}`)).getByText("No rule lists a tool to add")).toBeTruthy();
    expect(within(drawer).getByTestId(`access-check-answer:${MANAGE}`).getAttribute("data-state")).toBe("all");
    fireEvent.click(within(drawer).getByTestId("access-check-close"));
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:group:contractors:tools")); });
    drawer = screen.getByTestId("access-check");
    expect(within(drawer).getByTestId(`access-check-answer:${ASSIGN}`).getAttribute("data-state")).toBe("denied");
    expect(within(within(drawer).getByTestId(`access-check-answer:${ASSIGN}`)).getByText('Denied by "Contractors add no tool"')).toBeTruthy();
  });

  it("asks the runtime nothing about adding tools without a tool, and calls that permission not checked, never verified", async () => {
    // A runtime that would deny the question: it must not be asked, and its answer must not be shown.
    const onPreview = vi.fn(async (_subject: string, action: string): Promise<AccessPreviewResult> => ({ allowed: action !== ASSIGN, reason: action === ASSIGN ? "no unit" : null }));
    render(<AccessPanel {...toolProps({ onPreview })} />);
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:admins:tools")); });
    const drawer = screen.getByTestId("access-check");
    expect(onPreview.mock.calls.map((call) => call[1])).toEqual([MANAGE]);
    const assign = within(drawer).getByTestId(`access-check-answer:${ASSIGN}`);
    expect(assign.getAttribute("data-checked")).toBe("false");
    expect(assign.getAttribute("data-allowed")).toBeNull();
    const answer = assign.querySelector(".access-check__answer");
    expect(answer?.textContent).toBe("Not checked per tool");
    expect(answer?.getAttribute("title")).toBe("A check of this permission needs a tool, and this check names none. The line beside it is computed from the rules.");
    expect(within(assign).queryByText("verified")).toBeNull();
    // The permission that names no tool is checked as ever.
    const manage = within(drawer).getByTestId(`access-check-answer:${MANAGE}`);
    expect(manage.getAttribute("data-allowed")).toBe("true");
    expect(within(manage).getByText("verified")).toBeTruthy();
    expect(within(drawer).getAllByText("verified")).toHaveLength(1);
    // Nothing is said to differ from the rules for a question that was not asked.
    expect(within(drawer).queryByTestId("access-check-differs")).toBeNull();
  });

  it("says in a cell's name that a partial permission to add tools is partial by the tools, not by the agents", () => {
    render(<AccessPanel {...toolProps()} />);
    expect(screen.getByTestId("access-matrix-cell:group:support-leads:tools").getAttribute("aria-label"))
      .toBe("support-leads group, Tools: partly allowed: 2 of 2 permissions, adding only the tools the rules list");
    // A permission that is partial by its agents still says so.
    const scoped = toolProps({
      config: { ...TOOL_CONFIG, rules: [{ id: "billing-hand-back", effect: "allow", groups: ["support-leads"], actions: [MANAGE], agents: ["billing"] }] },
    });
    cleanup();
    render(<AccessPanel {...scoped} />);
    expect(screen.getByTestId("access-matrix-cell:group:support-leads:tools").getAttribute("aria-label"))
      .toBe("support-leads group, Tools: partly allowed: 1 of 2 permissions, some on some agents only");
  });

  it("shows on a rule's card what the tools it lists give, and nothing of tools on a rule that is not about the permission", () => {
    rulesTab([
      { id: "no-search", effect: "deny", groups: ["contractors"], actions: [unit("web_search")], description: "Contractors add no search" },
      { id: "no-agent-tools", effect: "deny", groups: ["contractors"], actions: ["agent.tools.*", unit("web_search")], description: "Contractors add nothing" },
    ]);
    expect(screen.getByTestId("access-rule-units:leads-add-search").textContent).toBe("Gives web_search, read_file to add.");
    expect(screen.getByTestId("access-rule-units:contractors-no-tools").textContent).toBe("Lists no tool: it denies adding every tool.");
    // A deny that only lists tools denies those; one that also covers the permission without a tool denies all.
    expect(screen.getByTestId("access-rule-units:no-search").textContent).toBe("Denies adding web_search.");
    expect(screen.getByTestId("access-rule-units:no-agent-tools").textContent)
      .toBe("Denies adding every tool, not only web_search: it also covers the permission without a tool.");
    // The catch-all names the permission by its pattern, and lists no tool.
    expect(screen.getByTestId("access-rule-units:console-operators").textContent).toBe("Lists no tool: it gives no tool to add.");
    expect(screen.queryByTestId("access-rule-units:leads-hand-back")).toBeNull();
    expect(screen.queryByTestId("access-rule-units:no-host-deploys")).toBeNull();
    // What else adding a tool needs is the row's hint.
    expect(screen.getByTestId("access-rule-units:leads-add-search").getAttribute("title")).toBe(NOTE);
  });

  it("shows a tool a rule lists as no permission of its own on the card: the permission's label once, and no key of the entry", () => {
    rulesTab([{ id: "mixed", effect: "allow", actions: ["agent.view", unit("web_search"), unit("read_file"), MANAGE], description: "A rule with tools among its permissions" }]);
    for (const id of ["leads-add-search", "mixed"]) {
      const card = screen.getByTestId(`access-rule:${id}`);
      expect(rawUnitKeys(card), id).toBe(0);
      const chips = [...card.querySelectorAll(".cc-chips")].flatMap((list) => [...list.children].map((chip) => chip.textContent));
      expect(chips.filter((text) => text === "Add single tools to agents"), id).toHaveLength(1);
      expect(within(card).getByText("Add single tools to agents").getAttribute("title"), id).toBe(ASSIGN);
    }
    // The permissions of the mixed rule, in the order its entries stand.
    const what = within(screen.getByTestId("access-rule:mixed")).getByText("Add single tools to agents").parentElement!;
    expect([...what.children].map((chip) => chip.textContent)).toEqual(["View agents", "Add single tools to agents", "Grant tools to agents"]);
    expect(screen.getByTestId("access-rule-units:mixed").textContent).toBe("Gives web_search, read_file to add.");
  });

  it("shows a stored entry with space around a tool's name as it is stored, not as the tool it resembles, and saves what a person sees in the editor", async () => {
    // The gateway compares the text after the colon with a tool's name as a whole: the first entry names no tool.
    const padded = { id: "padded", effect: "allow" as const, groups: ["support-leads"], actions: [`${ASSIGN}: web_search`, unit("read_file")], description: "A rule with space in an entry" };
    const input = toolProps({ config: { ...TOOL_CONFIG, rules: [...TOOL_CONFIG.rules!, padded] } });
    input.onUpsertRule = vi.fn(async () => true);
    const saves = (input.onUpsertRule as ReturnType<typeof vi.fn>).mock.calls;
    render(<AccessPanel {...input} />);
    // The check of a cell lists the stored name beside the tool another rule gives: two entries, not one tool twice.
    await act(async () => { fireEvent.click(screen.getByTestId("access-matrix-cell:group:support-leads:tools")); });
    const drawer = screen.getByTestId("access-check");
    expect(within(drawer).getByTestId(`access-check-answer:${ASSIGN}`).querySelector(".access-check__why")?.textContent).toContain('Only the tools the rules list (" web_search", read_file, web_search), by ');
    fireEvent.click(within(drawer).getByTestId("access-check-close"));
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    // The card writes the stored name between quotes, so that the space is seen.
    expect(screen.getByTestId("access-rule-units:padded").textContent).toBe('Gives " web_search", read_file to add.');
    // The editor reads what a person types without the space, and says what the rule would say as saved.
    fireEvent.click(screen.getByTestId("access-rule-edit:padded"));
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Gives web_search, read_file to add. ${NOTE}`);
    // And that this is not what is stored: the stored entry names no tool, the saved one gives it.
    expect(screen.getByTestId("access-rule-units-rewritten").textContent)
      .toBe('As stored, " web_search" has space around the name and names no tool. A save writes web_search instead, so the rule then gives it to add.');
    // A person who takes the name out of the list is told nothing of it: the save then writes no such tool.
    const units = screen.getByTestId("access-rule-units") as HTMLInputElement;
    fireEvent.change(units, { target: { value: "read_file" } });
    expect(screen.queryByTestId("access-rule-units-rewritten")).toBeNull();
    fireEvent.change(units, { target: { value: "web_search, read_file" } });
    expect(screen.getByTestId("access-rule-units-rewritten")).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(saves[0][0].actions).toEqual([unit("web_search"), unit("read_file")]);
  });

  it("says nothing of a difference where a save writes every stored tool entry as it stands, and says which stored entries it does not keep", async () => {
    // Stored as the editor writes it: no line.
    const { saves } = rulesTab([
      { id: "deny-padded", effect: "deny", actions: [`${ASSIGN}:web_search `, `${ASSIGN}: read_file`], description: "A deny with space in two entries" },
      { id: "only-space", effect: "allow", actions: [`${ASSIGN}:  `, unit("read_file")], description: "An entry that holds only space" },
    ]);
    fireEvent.click(screen.getByTestId("access-rule-edit:leads-add-search"));
    expect(screen.queryByTestId("access-rule-units-rewritten")).toBeNull();
    fireEvent.click(within(screen.getByTestId("access-rule-editor")).getByText("Cancel"));
    // A deny rule, two entries: the plural, and what the saved rule then denies.
    fireEvent.click(screen.getByTestId("access-rule-edit:deny-padded"));
    expect(screen.getByTestId("access-rule-units-rewritten").textContent)
      .toBe('As stored, "web_search ", " read_file" have space around the name and name no tool. A save writes web_search, read_file instead, so the rule then denies adding them.');
    fireEvent.click(within(screen.getByTestId("access-rule-editor")).getByText("Cancel"));
    // An entry that holds only space where the name stands is not kept by a save, and the line says so.
    fireEvent.click(screen.getByTestId("access-rule-edit:only-space"));
    expect(screen.getByTestId("access-rule-units-rewritten").textContent)
      .toBe("A stored entry holds only space where the tool's name stands; a save does not keep it.");
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(saves[0][0].actions).toEqual([unit("read_file")]);
  });

  it("says nothing of tools on a runtime that does not list the permission, but for a rule that lists tools all the same", () => {
    const listed = { id: "kept-tools", effect: "allow" as const, actions: ["agent.view", unit("web_search")], description: "A rule that lists tools" };
    render(<AccessPanel {...props({ config: { ...CONFIG, rules: [...CONFIG.rules!, listed] } })} />);
    fireEvent.click(screen.getByTestId("access-tab:rules"));
    // The catch-all names every permission; this runtime lists none for adding tools.
    expect(screen.queryByTestId("access-rule-units:console-operators")).toBeNull();
    expect(screen.getByTestId("access-rule-units:kept-tools").textContent).toBe("Gives web_search to add.");
    expect(rawUnitKeys(screen.getByTestId("access-rule:kept-tools"))).toBe(0);
    fireEvent.click(screen.getByTestId("access-rule-edit:console-operators"));
    expect(screen.queryByTestId("access-rule-units")).toBeNull();
  });

  it("opens a rule's tools in the one list of the editor, with no entry of a tool among the permissions, and saves it unchanged as it was stored", async () => {
    const { saves } = rulesTab();
    fireEvent.click(screen.getByTestId("access-rule-edit:leads-add-search"));
    const editor = screen.getByTestId("access-rule-editor");
    expect((screen.getByTestId("access-rule-units") as HTMLInputElement).value).toBe("web_search, read_file");
    // No tool is a choice among the permissions, known or unknown, and no key of an entry is on the editor.
    expect([...editor.querySelectorAll("[data-testid^='access-rule-action:']")].map((chip) => chip.getAttribute("data-testid")).filter((id) => id?.startsWith(`access-rule-action:${ASSIGN}:`))).toEqual([]);
    expect(editor.querySelector(".is-unknown")).toBeNull();
    expect(screen.queryByTestId("access-rule-unknown-actions")).toBeNull();
    expect(rawUnitKeys(editor)).toBe(0);
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(false);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    // The round trip: the rule as it was stored, tools as action entries, and no other member for them.
    expect(saves[0][0]).toEqual(LEADS_ADD_SEARCH);
    expect("units" in saves[0][0]).toBe(false);
    expect(Object.keys(saves[0][0]).sort()).toEqual(["actions", "description", "effect", "groups", "id"]);
  });

  it("edits the tools of a rule, saves each as an entry of its own, once, and says what else adding a tool needs", async () => {
    const { saves } = rulesTab();
    fireEvent.click(screen.getByTestId("access-rule-edit:leads-add-search"));
    const units = screen.getByTestId("access-rule-units") as HTMLInputElement;
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Gives web_search, read_file to add. ${NOTE}`);
    fireEvent.change(units, { target: { value: "" } });
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Lists no tool: it gives no tool to add. ${NOTE}`);
    fireEvent.change(units, { target: { value: "apply_patch, web_search, apply_patch" } });
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Gives apply_patch, web_search to add. ${NOTE}`);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    // The permission without a tool is not written beside the tools: in an allow rule it gives nothing.
    expect(saves[0][0]).toEqual({ ...LEADS_ADD_SEARCH, actions: [unit("apply_patch"), unit("web_search")] });
    expect("units" in saves[0][0]).toBe(false);
  });

  it("keeps the permission a person chose where the rule lists no tool, and writes the tools in its place where it lists some", async () => {
    const { saves } = rulesTab();
    fireEvent.click(screen.getByTestId("access-rule-edit:leads-hand-back"));
    expect(screen.queryByTestId("access-rule-units")).toBeNull();
    fireEvent.click(screen.getByTestId(`access-rule-action:${ASSIGN}`));
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Lists no tool: it gives no tool to add. ${NOTE}`);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(saves[0][0].actions).toEqual([MANAGE, ASSIGN]);
    cleanup();
    const again = rulesTab();
    fireEvent.click(screen.getByTestId("access-rule-edit:leads-hand-back"));
    fireEvent.click(screen.getByTestId(`access-rule-action:${ASSIGN}`));
    fireEvent.change(screen.getByTestId("access-rule-units"), { target: { value: "web_search" } });
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(again.saves[0][0].actions).toEqual([MANAGE, unit("web_search")]);
    expect("units" in again.saves[0][0]).toBe(false);
  });

  it("asks for the tools only where the rule names the permission, drops them with it, and says what a deny does by what it lists", async () => {
    const { saves } = rulesTab();
    fireEvent.click(screen.getByTestId("access-rule-edit:leads-hand-back"));
    expect(screen.queryByTestId("access-rule-units")).toBeNull();
    fireEvent.click(screen.getByTestId(`access-rule-action:${ASSIGN}`));
    expect(screen.getByTestId("access-rule-units")).toBeTruthy();
    fireEvent.change(screen.getByTestId("access-rule-effect"), { target: { value: "deny" } });
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Lists no tool: it denies adding every tool. ${NOTE}`);
    fireEvent.change(screen.getByTestId("access-rule-units"), { target: { value: "web_search" } });
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Denies adding web_search. ${NOTE}`);
    // The permission taken off again: the tools listed for it go with it, and are not saved behind the person's back.
    fireEvent.click(screen.getByTestId(`access-rule-action:${ASSIGN}`));
    expect(screen.queryByTestId("access-rule-units")).toBeNull();
    fireEvent.click(screen.getByTestId(`access-rule-action:${ASSIGN}`));
    expect((screen.getByTestId("access-rule-units") as HTMLInputElement).value).toBe("");
    fireEvent.click(screen.getByTestId(`access-rule-action:${ASSIGN}`));
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(saves[0][0].actions).toEqual([MANAGE]);
  });

  it("saves a deny rule that lists tools as a deny of those tools, and leaves a deny of every tool what it is", async () => {
    const stored = [
      { id: "no-tools-beside", effect: "deny" as const, groups: ["contractors"], actions: [unit("web_search"), ASSIGN], description: "Contractors add no tool at all" },
      { id: "no-agent-tools", effect: "deny" as const, groups: ["contractors"], actions: ["agent.tools.*", unit("web_search")], description: "Contractors add nothing" },
    ];
    const { saves } = rulesTab(stored);
    // The card says what the stored rule does: every tool, whatever it lists.
    expect(screen.getByTestId("access-rule-units:no-tools-beside").textContent)
      .toBe("Denies adding every tool, not only web_search: it also covers the permission without a tool.");
    // In the editor it is the deny of every tool that it is: a save that changes nothing does not narrow it.
    fireEvent.click(screen.getByTestId("access-rule-edit:no-tools-beside"));
    expect((screen.getByTestId("access-rule-units") as HTMLInputElement).value).toBe("");
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Lists no tool: it denies adding every tool. ${NOTE}`);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(saves[0][0].actions).toEqual([ASSIGN]);
    // A person who lists a tool in it makes it a deny of that tool, and the editor says so before the save.
    fireEvent.click(screen.getByTestId("access-rule-edit:no-tools-beside"));
    fireEvent.change(screen.getByTestId("access-rule-units"), { target: { value: "read_file" } });
    expect(screen.getByTestId("access-rule-units-says").textContent).toBe(`Denies adding read_file. ${NOTE}`);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(saves[1][0].actions).toEqual([unit("read_file")]);
    // A pattern that covers the permission stays beside the tools: the editor says that it denies every tool.
    fireEvent.click(screen.getByTestId("access-rule-edit:no-agent-tools"));
    expect((screen.getByTestId("access-rule-units") as HTMLInputElement).value).toBe("web_search");
    expect(screen.getByTestId("access-rule-units-says").textContent)
      .toBe(`Denies adding every tool, not only web_search: it also covers the permission without a tool. ${NOTE}`);
    await act(async () => { fireEvent.click(screen.getByTestId("access-rule-save")); });
    expect(saves[2][0]).toEqual(stored[1]);
  });

  it("blocks the save of a rule with an entry that names no tool, and shows it as the entry it is", () => {
    rulesTab([{ id: "no-name", effect: "allow", actions: ["agent.view", `${ASSIGN}:`], description: "A rule with an entry that names no tool" }]);
    fireEvent.click(screen.getByTestId("access-rule-edit:no-name"));
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("access-rule-unknown-actions").textContent).toBe(`This runtime does not list ${ASSIGN}:. Remove it to save the rule.`);
    // It names no tool: nothing of tools is asked for it.
    expect(screen.queryByTestId("access-rule-units")).toBeNull();
    fireEvent.click(screen.getByTestId(`access-rule-action:${ASSIGN}:`));
    expect((screen.getByTestId("access-rule-save") as HTMLButtonElement).disabled).toBe(false);
  });
});
