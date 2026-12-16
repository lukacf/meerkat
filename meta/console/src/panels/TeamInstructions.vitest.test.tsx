import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentDirectoryProvider, createAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../types";
import { agentDirectoryEntry } from "../lib/agents";
import { useIdentityChanges, type IdentityCommandRunner } from "../lib/use-identity-changes";
import { RosterPanel } from "./RosterPanel";

beforeEach(() => localStorage.clear());
afterEach(cleanup);

const replacement = "Check sources.\nReport gaps.";
function member(name: string, editable = true): ConsoleAgent {
  return {
    agent_id: name, member_id: name, identity: name, label: name, kind: "identity",
    state: "active", generation: 1, mob_id: "team", session_id: name + "-session", affordances: { can_change_identity: editable },
  };
}

function fixture(refreshWork?: (names: string[]) => Promise<void>) {
  const writes: string[] = [];
  const changes = new Map<string, Record<string, unknown>>();
  const reads: string[] = [];
  const saved = new Set<string>();
  const plans: string[] = [];
  const work = new Map<string, string[]>();
  let wait: Promise<void> | undefined;
  const run: IdentityCommandRunner = async (command, params, about, by) => {
    if (command === "listAgentRecords") return { agents: [] };
    if (about && by?.automatic && params.identity === about) {
      const session_id = (about === "wrong-session" ? "another" : about) + "-session";
      if (command === "getRoutingStatus") return {
        identity: about, session_id, baseline_model: "team-base", effective_model: "team-active",
        active_turn_override: { target_model: "team-override" }, pending_switch_turn: { target_model: "team-next" },
      };
      if (command === "getResolvedTools") return { identity: about, session_id, tools_source: "live", tools: ["team-search"] };
    }
    if (!about || params.name !== about || !by?.automatic) throw new Error("expected one member and a no-wake call");
    if (command === "getAgentRecord") {
      reads.push(about);
      await wait;
      const spec_digest = (saved.has(about) ? "saved-" : "digest-") + about;
      const spec_revision = saved.has(about) ? 3 : 2;
      return {
        name: about, profile: about === "other-profile" ? "editor" : "worker", spec_digest, spec_revision, readiness: "live",
        instructions: about === "same" ? [replacement] : ["First", "Second"],
        ...changes.get(about),
        ...(saved.has(about) && about === "mismatch" ? { presentation_group: "Other" } : {}),
        instruction_status: {
          mob_id: "team", identity: about, session_id: about + "-session", spec_digest, spec_revision,
          revision: 1, state: "effective", recorded_revision: 1, effective_revision: 1,
        },
      };
    }
    if (command === "planAgentChange") {
      plans.push(about);
      if (about === "denied") throw { rpcError: { code: -32058, data: { kind: "change_denied" } } };
      return { outcome: about === "held" ? "require_approval" : "allow" };
    }
    if (command === "updateAgent") {
      writes.push(about);
      if (about === "failed") throw new Error("no answer");
      if (about === "stale") throw { rpcError: { code: -32058, data: { kind: "stale_spec" } } };
      if (about === "held") return { outcome: "pending_decision", decision_id: "decision-3", deadline_ms: Date.now() + 60_000 };
      saved.add(about);
      changes.set(about, params.set as Record<string, unknown>);
      return {
        outcome: "done", agents: [{
          name: about, state: "committed", spec_digest: "saved-" + about, spec_revision: 3,
          ...(changes.get(about)?.instructions ? { instructions: { kind: "applies_at_next_session", reason: "body_too_large" } } : {}),
        }],
      };
    }
    throw new Error(command);
  };
  function Roster({ agents, canChange = true }: { agents: ConsoleAgent[]; canChange?: boolean }) {
    const identityChanges = useIdentityChanges({
      flags: { available: true, canChange, canCreate: false, canRemove: false },
      readable: true, routingReadable: true, resolvedReadable: true, run, refreshWork, onChanged: () => {}, workIds: (name) => work.get(name),
    });
    return (
      <AgentDirectoryProvider directory={createAgentDirectory(agents.map(agentDirectoryEntry))}>
        <RosterPanel agents={agents} identityChanges={identityChanges}
          onSelect={vi.fn()} onChat={vi.fn()} onDetails={vi.fn()} onLifecycle={vi.fn()} />
      </AgentDirectoryProvider>
    );
  }
  return { Roster, writes, changes, plans, work, reads, pause: (promise: Promise<void>) => { wait = promise; } };
}

const open = () => fireEvent.click(screen.getByTestId("roster-team-instructions"));
const row = (name: string) => within(screen.getByTestId("team-review:" + name));
const apply = () => screen.getByRole("button", { name: /Apply reviewed/ }) as HTMLButtonElement;
const review = (name: string) => fireEvent.click(screen.getByTestId("team-reviewed:" + name));

async function preview(...names: string[]) {
  open();
  for (const name of names) fireEvent.click(screen.getByTestId("team-member:" + name));
  expect((screen.getByText("Preview changes") as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(screen.getByLabelText("Replacement instructions"), { target: { value: replacement } });
  fireEvent.click(screen.getByText("Preview changes"));
  await screen.findByRole("button", { name: /Apply reviewed/ });
}

describe("Team instructions in the roster", () => {
  it("verifies saved group and context separately from effective instructions and live session checks", async () => {
    const { Roster, plans, writes, reads, changes } = fixture();
    render(<Roster agents={[member("one")]} />);
    open();
    fireEvent.click(screen.getByTestId("team-member:one"));
    fireEvent.change(screen.getByLabelText("Display group"), { target: { value: "Shift A" } });
    fireEvent.change(screen.getByLabelText("Replacement context (JSON)"), { target: { value: "{" } });
    expect(screen.getByText(/valid JSON/)).toBeTruthy();
    expect((screen.getByText("Preview changes") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Replacement context (JSON)"), { target: { value: '{"batch":7}' } });
    fireEvent.click(screen.getByText("Preview changes"));
    await screen.findByRole("button", { name: /Apply reviewed/ });
    expect(plans).toEqual(["one"]);
    expect(writes).toEqual([]);
    expect(row("one").getByText("Shift A")).toBeTruthy();
    expect(row("one").getByText(/Current context/)).toBeTruthy();
    review("one");
    fireEvent.click(apply());
    await row("one").findByText("Saved settings verified");
    expect([...changes.values()]).toEqual([{ presentation_group: "Shift A", context: { batch: 7 } }]);
    expect(row("one").getByText("Effective")).toBeTruthy();
    fireEvent.click(row("one").getByText("Check model and tools"));
    for (const fact of ["team-active", "team-override", "team-next", "team-search"]) {
      await row("one").findByText(fact);
    }
    const n = reads.length;
    fireEvent.click(screen.getByText("Verify again"));
    await waitFor(() => expect(reads.length).toBeGreaterThan(n));
    expect(screen.queryByText("team-active")).toBeNull();
    expect(writes).toEqual(["one"]);
  });

  it("reports an unverified setting when the saved value differs even at the expected revision", async () => {
    const { Roster, writes } = fixture();
    render(<Roster agents={[member("mismatch")]} />);
    open();
    fireEvent.click(screen.getByTestId("team-member:mismatch"));
    fireEvent.change(screen.getByLabelText("Display group"), { target: { value: "Shift A" } });
    fireEvent.click(screen.getByText("Preview changes"));
    await screen.findByRole("button", { name: /Apply reviewed/ });
    review("mismatch");
    fireEvent.click(apply());
    const panel = row("mismatch");
    await panel.findByText("Saved revision 3");
    await waitFor(() => expect(panel.queryByText("Checking instructions…")).toBeNull());
    expect(panel.getByText("Saved settings · Unknown")).toBeTruthy();
    expect(panel.queryByText("Effective")).toBeNull();
    expect(panel.queryByText("Check model and tools")).toBeNull();
    expect(writes).toEqual(["mismatch"]);
  });

  it("discards models and live tools that answer for another session", async () => {
    const { Roster, writes } = fixture();
    render(<Roster agents={[member("wrong-session")]} />);
    await preview("wrong-session");
    const panel = row("wrong-session");
    fireEvent.click(await panel.findByText("Check model and tools"));
    await panel.findByText("Live tools");
    await waitFor(() => expect(panel.queryByText("Checking…")).toBeNull());
    expect(screen.queryByText(/team-(active|override|next|search)/)).toBeNull();
    expect(writes).toEqual([]);
  });

  it("allows other eligible members while deferring every field of a disruptive member change", async () => {
    const { Roster, writes, plans } = fixture();
    render(<Roster agents={[member("one"), member("other-profile")]} />);
    open();
    for (const name of ["one", "other-profile"]) fireEvent.click(screen.getByTestId("team-member:" + name));
    fireEvent.change(screen.getByLabelText("Replacement instructions"), { target: { value: replacement } });
    fireEvent.change(screen.getByLabelText("Profile"), { target: { value: "worker" } });
    fireEvent.click(screen.getByText("Preview changes"));
    await screen.findByRole("button", { name: /Apply reviewed/ });
    expect(plans).toEqual(["one", "other-profile"]);
    expect(row("other-profile").getByText(/Deferred/)).toBeTruthy();
    expect(screen.queryByTestId("team-reviewed:other-profile")).toBeNull();
    review("one");
    fireEvent.click(apply());
    await waitFor(() => expect(writes).toEqual(["one"]));
    expect(row("other-profile").getByText(/Deferred/)).toBeTruthy();
  });

  it("only offers the action and checkboxes where the caller may edit", () => {
    const { Roster } = fixture();
    const agents = [member("read-only", false), member("editor")];
    const view = render(<Roster agents={agents} canChange={false} />);
    expect(screen.queryByTestId("roster-team-instructions")).toBeNull();
    view.rerender(<Roster agents={[agents[0]]} />);
    expect(screen.queryByTestId("roster-team-instructions")).toBeNull();
    view.rerender(<Roster agents={agents} />);
    open();
    expect(screen.queryByTestId("team-member:read-only")).toBeNull();
    expect((screen.getByTestId("team-member:editor") as HTMLInputElement).checked).toBe(false);
  });

  it("applies only reviewed changes, preserves independent results and verifies without submitting again", async () => {
    const { Roster, writes, plans, work, reads } = fixture();
    work.set("editor", ["A"]);
    const names = ["same", "denied", "held", "stale", "failed", "editor", "skipped"];
    render(<Roster agents={names.map((name) => member(name))} />);
    await preview(...names);
    expect(writes).toEqual([]);
    expect(plans).toEqual(names.slice(1));
    expect(row("same").getByText(/Already matches/)).toBeTruthy();
    expect(row("denied").getByText(/rules do not allow/)).toBeTruthy();
    expect(row("held").getByText("Needs approval")).toBeTruthy();
    expect(row("editor").getByDisplayValue("First")).toBeTruthy();
    expect(row("editor").getByDisplayValue("Second")).toBeTruthy();
    expect(apply().disabled).toBe(true);
    for (const name of ["held", "stale", "failed", "editor"]) review(name);
    fireEvent.click(apply());
    await screen.findByText(/confirmed 1 of 4/);
    expect(writes).toEqual(["held", "stale", "failed", "editor"]);
    expect(row("held").getByText(/Waiting for approval/)).toBeTruthy();
    expect(row("stale").getByText(/changed since/)).toBeTruthy();
    expect(row("failed").getByText(/Outcome unknown/)).toBeTruthy();
    expect(row("skipped").getByText("Skipped")).toBeTruthy();
    for (const name of ["denied", "held", "stale", "failed", "skipped"]) expect(row(name).queryByTestId("verify-instructions:" + name)).toBeNull();
    expect(row("editor").getByText(/next new conversation/)).toBeTruthy();
    expect(await row("same").findByText("Effective")).toBeTruthy();
    expect(row("editor").queryByText("Effective")).toBeNull();
    expect(row("editor").getByText("editor-session")).toBeTruthy();
    expect(row("editor").getByText(/Same items.*A/)).toBeTruthy();
    expect(await row("editor").findByText("3")).toBeTruthy();
    const before = reads.length;
    fireEvent.click(screen.getByText("Verify again"));
    await waitFor(() => expect(reads.slice(before).sort()).toEqual(["editor", "same"]));
    expect(screen.queryByRole("button", { name: /Apply reviewed/ })).toBeNull();
    fireEvent.click(screen.getByText("Edit selection"));
    expect(screen.queryByTestId("team-review:editor")).toBeNull();
    expect(writes).toEqual(["held", "stale", "failed", "editor"]);
  });

  it("can verify again when all members already match without asking for a plan or a save", async () => {
    const { Roster, writes, plans, reads } = fixture();
    render(<Roster agents={[member("same")]} />);
    await preview("same");
    expect(await row("same").findByText("Effective")).toBeTruthy();
    expect(apply().disabled).toBe(true);
    const before = reads.length;
    fireEvent.click(screen.getByText("Verify again"));
    await waitFor(() => expect(reads.slice(before)).toEqual(["same"]));
    expect(plans).toEqual([]);
    expect(writes).toEqual([]);
  });

  it("samples open work at preview and apply and refuses a reassignment during review", async () => {
    const snapshot = vi.fn(async () => {
      work.set("editor", snapshot.mock.calls.length === 1 ? ["A"] : ["B"]);
    });
    const { Roster, work, writes } = fixture(snapshot);
    render(<Roster agents={[member("editor")]} />);
    await preview("editor");
    review("editor");
    fireEvent.click(apply());
    await screen.findByText(/confirmed 0 of 1/);
    expect(writes).toEqual([]);
    expect(snapshot.mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(row("editor").getByText(/member, session or work changed/)).toBeTruthy();
  });

  it("requires a new preview for a disappeared member, replaced session, revoked permission or changed work", async () => {
    const { Roster, writes, work } = fixture();
    const names = ["gone", "moved", "revoked", "reassigned", "ok"];
    const agents = names.map((name) => member(name));
    const view = render(<Roster agents={agents} />);
    await preview(...names);
    names.forEach(review);
    work.set("reassigned", ["B"]);
    view.rerender(<Roster agents={[{ ...agents[1], session_id: "new" }, member("revoked", false), ...agents.slice(3)]} />);
    expect(row("gone").queryByTestId("verify-instructions:gone")).toBeNull();
    expect(row("revoked").queryByText(/Current instructions/)).toBeNull();
    view.rerender(<Roster agents={agents} />);
    for (const name of names.slice(0, 4)) expect(screen.queryByTestId("team-reviewed:" + name)).toBeNull();
    fireEvent.click(apply());
    await screen.findByText("Verify again");
    expect(writes).toEqual(["ok"]);
  });

  it("stops a queued change if its member loses access or changes work during the first member's final read", async () => {
    const { Roster, writes, work, pause } = fixture();
    const agents = [member("one"), member("two"), member("three")];
    work.set("two", ["A"]);
    const view = render(<Roster agents={agents} />);
    await preview("one", "two", "three");
    ["one", "two", "three"].forEach(review);
    let release!: () => void;
    pause(new Promise<void>((resolve) => { release = resolve; }));
    fireEvent.click(apply());
    work.set("two", ["B"]);
    view.rerender(<Roster agents={agents.slice(0, 2)} />);
    work.set("two", ["A"]);
    view.rerender(<Roster agents={agents} />);
    await act(async () => { release(); });
    await screen.findByText("Verify again");
    expect(writes).toEqual(["one"]);
    expect(row("two").getByText(/Preview again before applying/)).toBeTruthy();
    expect(row("three").getByText(/Preview again before applying/)).toBeTruthy();
  });

  it("discards an edited preview and stops unsent writes when closed during the final read", async () => {
    const { Roster, writes, plans, pause } = fixture();
    render(<Roster agents={[member("one"), member("two")]} />);
    await preview("one", "two");
    review("one");
    fireEvent.click(screen.getByText("Edit selection"));
    fireEvent.change(screen.getByLabelText("Replacement instructions"), { target: { value: "Another task." } });
    fireEvent.click(screen.getByText("Preview changes"));
    await screen.findByTestId("team-reviewed:one");
    expect(apply().disabled).toBe(true);
    expect(plans).toEqual(["one", "two", "one", "two"]);
    review("one");
    review("two");
    let release!: () => void;
    pause(new Promise<void>((resolve) => { release = resolve; }));
    fireEvent.click(apply());
    fireEvent.click(screen.getByTestId("roster-team-close"));
    await act(async () => { release(); });
    expect(writes).toEqual([]);
    open();
    expect((screen.getByLabelText("Replacement instructions") as HTMLTextAreaElement).value).toBe("");
  });
});
