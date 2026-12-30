import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import { type IdentityChangesApi, type IdentityCommand, useIdentityChanges } from "../lib/use-identity-changes";
import { parseAgentRecord } from "../lib/identity-changes";
import { matchesRecord } from "../lib/instruction-observation";
import type { ConsoleAgent } from "../types";
import { AgentChangeReview } from "./AgentChangeReview";
import { EditAgentForm } from "./IdentityChangePanels";

afterEach(cleanup);

const saved = { name: "warden", state: "committed", spec_digest: "updated", spec_revision: 2 };
const done = { outcome: "done", operation_id: "edit-1", agents: [saved] };
const pending = { outcome: "pending_decision", operation_id: "edit-1", decision_id: "hold", deadline_ms: 2_000_000_000_000 };

/** Synthetic host. Supply the model fields beside the scripted family's
 * existing agent and tool reads. Never treat its tool choices as grants. */
async function openEdit({
  choices = ["team/fast", "team/deep"], held = false, receipt = done,
}: { choices?: string[] | null; held?: boolean; receipt?: Record<string, unknown> } = {}) {
  const family = createScriptedIdentityFamily();
  const record = family.handle("meta/identity/get", { name: "warden" }).result;
  const onSaved = vi.fn();
  const run = vi.fn(async (command: IdentityCommand, params: Record<string, unknown>) => {
    switch (command) {
      case "getAgentRecord":
        return { ...record, model: "team/old", model_override: "team/old", profile_model: "team/base", model_choices: choices };
      case "listAgentDirectory":
        return { profiles: [
          { profile: "worker", model_choices: ["create/only"] },
          { profile: "reviewer", model: "other/base", model_choices: ["other/model"] },
        ], peers: [] };
      case "getAgentTools": return family.handle("meta/identity/tools", params).result;
      case "planAgentChange": return { outcome: held ? "require_approval" : "allow" };
      case "updateAgent": return held ? pending : done;
      case "getAgentChange": return receipt;
      default: throw new Error(`Unexpected command ${command}`);
    }
  });
  let api!: IdentityChangesApi;
  function Form() {
    api = useIdentityChanges({
      flags: { available: true, canCreate: true, canChange: true, canRemove: true },
      readable: true, toolsReadable: true, run, onChanged: () => {},
    })!;
    return <EditAgentForm api={api} name="warden" displayName="Warden" onSaved={onSaved} onClose={() => {}} />;
  }
  const view = render(<Form />);
  await view.findByTestId("identity-field:instructions:0");
  const calls = (command: IdentityCommand) => run.mock.calls.filter(([kind]) => kind === command).map(([, params]) => params);
  return {
    ...view, calls, onSaved, record,
    refresh: () => act(async () => { await api.refreshPending(); }),
    click: (id: string) => fireEvent.click(view.getByTestId(id)),
    choose: (value: string) => fireEvent.change(view.getByTestId("identity-field:model"), { target: { value } }),
  };
}

describe("reviewing one agent's changes", () => {
  it("distinguishes a saved family override from the requested choice and profile reset", async () => {
    const family = createScriptedIdentityFamily();
    const record = parseAgentRecord({
      ...family.handle("meta/identity/get", { name: "warden" }).result,
      tool_overrides: { families: { shell: "disable", schedule: "enable" } },
    })!;
    const tools = { families: { shell: "enable" }, rest: {} };
    const view = render(<AgentChangeReview record={record} plan={async () => ({ kind: "unknown" })}
      review={{ request: { set: { tool_overrides: { families: tools.families } } }, tools, titleOf: (id) => id }} />);
    await view.findByText(/Preview unavailable/);
    const rows = view.getByTestId("identity-review-tools").querySelectorAll("li");
    expect(rows[0].textContent).toContain("ShellSaved Disable→Requested Enable");
    expect(rows[1].textContent).toContain("Saved Enable→Requested Use profile");
  });

  it("reviews the exact combined edit, restores the previous field and submits just once", async () => {
    const view = await openEdit();
    const model = view.getByTestId("identity-field:model") as HTMLSelectElement;
    expect(model.value).toBe("team/old");
    expect(Array.from(model.options, (option) => option.value)).toEqual(["", "team/old", "team/fast", "team/deep"]);
    view.choose("team/deep");
    view.click("identity-tools-open");
    fireEvent.click(await view.findByTestId("identity-tool-choice:shell:enable"));
    const instructions = view.getByTestId("identity-field:instructions:0");
    fireEvent.change(instructions, { target: { value: "Check the pending work." } });
    instructions.focus();
    view.click("identity-review");
    expect(view.calls("updateAgent")).toHaveLength(0);
    expect(document.activeElement?.textContent).toBe("Review changes");
    expect(view.getByTestId("identity-review-model").textContent).toContain("team/deep");
    expect(view.getByTestId("identity-review-instructions").textContent).toContain("Check the pending work.");
    expect(view.getByTestId("identity-review-tools").textContent).toContain("ShellSaved Use profile→Requested Enable");
    view.click("identity-back");
    expect(document.activeElement).toBe(instructions);
    expect(model.value).toBe("team/deep");
    view.choose("team/fast");
    view.click("identity-review");
    view.click("identity-submit");
    expect((await view.findByTestId("identity-notice")).textContent).toContain("Saved model choice · team/fast");
    expect(view.calls("updateAgent")).toEqual([{
      request_id: expect.any(String), expected_spec_digest: view.record.spec_digest, name: "warden",
      set: {
        model: "team/fast",
        instructions: ["Check the pending work.", ...view.record.instructions.slice(1)],
        tool_overrides: { families: { shell: "enable" } },
      },
    }]);
    expect(view.calls("planAgentChange").at(-1)?.set).toEqual(view.calls("updateAgent")[0].set);
    expect(view.onSaved).toHaveBeenCalledWith(expect.objectContaining({ specDigest: "updated" }));
  });

  it("does not borrow choices from creation or carry a model change across a move", async () => {
    const legacy = await openEdit({ choices: null });
    expect(legacy.queryByTestId("identity-field:model")).toBeNull();
    expect(legacy.container.textContent).toContain("team/old");
    legacy.unmount();
    const view = await openEdit();
    view.choose("team/fast");
    fireEvent.click(view.getByText("Change").closest("summary")!);
    view.click("identity-profile:reviewer");
    expect(view.queryByTestId("identity-field:model")).toBeNull();
    expect(view.container.textContent).toContain("cleared your unsaved model choice");
    view.click("identity-review");
    const move = view.getByTestId("identity-review-model").textContent;
    expect(move).toContain("clears the saved model choice");
    expect(move).toContain("team/old");
    expect(move).toContain("Profile default (other/base)");
    expect(move).not.toContain("team/fast");
    expect(view.getByTestId("identity-review-summary").textContent).toContain("can affect ongoing work");
    view.click("identity-submit");
    await view.findByTestId("identity-notice");
    expect(view.calls("updateAgent")[0].set).toEqual({ profile: "reviewer" });
  });

  it.each([
    ["matched", done, true],
    ["declined", { outcome: "refused", kind: "decision_closed", state: "rejected" }, false],
    ["unknown", { outcome: "unknown", operation_id: "edit-1" }, false],
    ["other operation", { ...done, operation_id: "edit-2" }, false],
    ["other agent", { ...done, agents: [{ ...saved, name: "agent-2" }] }, false],
    ["missing operation", { ...done, operation_id: "" }, false],
    ["no committed agent", { ...done, agents: [] }, false],
  ] as const)("only confirms a held reset from its own receipt · %s", async (label, receipt, confirmed) => {
    const view = await openEdit({ choices: [], held: true, receipt });
    view.choose("");
    view.click("identity-review");
    await waitFor(() => expect(view.getByTestId("identity-update-plan").textContent).toContain("Needs approval"));
    view.click("identity-submit");
    const notice = await view.findByTestId("identity-notice");
    expect(notice.textContent).toContain("waiting for approval");
    expect(notice.textContent).not.toContain("Saved model choice");
    const [update] = view.calls("updateAgent");
    expect(update.set).toEqual({ clear_model: true });
    await view.refresh();
    expect(view.calls("getAgentChange")).toEqual([{ request_id: update.request_id }]);
    expect(view.calls("updateAgent")).toHaveLength(1);
    expect(view.onSaved).toHaveBeenCalledTimes(confirmed ? 1 : 0);
    if (label === "declined") expect(view.getByTestId("identity-notice").textContent).toContain("This change was declined");
    expect(view.getByTestId("identity-notice").textContent?.includes("Saved model choice · Profile default")).toBe(confirmed);
  });

  it.each(["instructions", "tools"])("binds a held %s edit to its approved record, never a later digest", async (field) => {
    const view = await openEdit({ held: true });
    if (field === "instructions") {
      fireEvent.change(view.getByTestId("identity-field:instructions:0"), { target: { value: "Check the pending work." } });
    } else {
      view.click("identity-tools-open");
      fireEvent.click(await view.findByTestId("identity-tool-choice:shell:enable"));
    }
    view.click("identity-review");
    view.click("identity-submit");
    await view.findByTestId("identity-notice");
    expect(view.onSaved).not.toHaveBeenCalled();
    await view.refresh();
    expect(view.onSaved).toHaveBeenCalledTimes(1);
    expect(view.getByTestId("identity-notice").textContent).not.toContain("Saved model choice");
    if (field === "tools") expect(view.getByTestId("identity-notice").textContent).toContain("Check Details for saved tool choices");
    const [outcome] = view.onSaved.mock.calls[0];
    const roster = { identity: "warden", member_id: "warden" } as ConsoleAgent;
    const record = parseAgentRecord({ ...view.record, spec_digest: "updated", spec_revision: 2 })!;
    expect(matchesRecord(record, roster, outcome)).toBe(true);
    expect(matchesRecord({ ...record, specDigest: "later" }, roster, outcome)).toBe(false);
  });
});
