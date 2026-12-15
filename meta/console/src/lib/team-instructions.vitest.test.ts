import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ConsoleMobNotLoadedError } from "../../../packages/console-core/src/mob-door";
import type { ConsoleAgent } from "../types";
import { applyInstructions, editableTeam, previewInstructions, targetChanged, type TeamTarget } from "./team-instructions";
import { useIdentityChanges, type IdentityCommandRunner } from "./use-identity-changes";

const flags = { available: true, canCreate: false, canChange: true, canRemove: false };
const name = "support/reviewer";
const member: ConsoleAgent = {
  agent_id: name, member_id: name, identity: name, label: "Reviewer", kind: "identity",
  mob_id: "support", session_id: "s1", generation: 1, affordances: { can_change_identity: true },
};
const target: TeamTarget = { name, original: member, originalWork: ["A", "B"] };
const text = "Review.\nCheck sources.";
const record = { name, instructions: ["Review.", "Check sources."], spec_digest: "abc", spec_revision: 1, profile: "reviewer" };

function setup(answer?: IdentityCommandRunner) {
  const run = vi.fn<IdentityCommandRunner>(answer ?? (async (command) => {
    if (command === "getAgentRecord") return record;
    if (command === "planAgentChange") return { outcome: "notify" };
    return { outcome: "done", agents: [{ name: "reviewer", state: "committed", spec_revision: 2, spec_digest: "def" }] };
  }));
  const workIds = vi.fn((): string[] | undefined => ["B", "A"]);
  const hook = renderHook(() => useIdentityChanges({ flags, readable: true, workIds, run, onChanged: vi.fn() }));
  const api = hook.result.current!;
  const team = api.team!;
  return { api, team, run, workIds, hook };
}

describe("reviewed team instructions", () => {
  it("filters ineligible and ambiguous members and binds a review to the observed agent and work", () => {
    const { api, team, workIds } = setup();
    const hidden = { ...member, affordances: { can_change_identity: false } };
    expect(editableTeam([member], api).get(name)).toBe(member);
    expect(editableTeam([member, hidden], api).size).toBe(0);
    expect(editableTeam([hidden], api).size).toBe(0);
    expect(editableTeam([member], { ...api, flags: { ...flags, canChange: false } }).size).toBe(0);
    expect(editableTeam([member], { ...api, team: undefined }).size).toBe(0);
    expect(targetChanged(target, member, team)).toBe(false);
    for (const delta of [
      { identity: "reviewer" }, { member_id: "another" }, { agent_id: "another" },
      { mob_id: "elsewhere" }, { session_id: "s2" }, { generation: 2 },
    ]) expect(targetChanged(target, { ...member, ...delta }, team)).toBe(true);
    expect(targetChanged(target, undefined, team)).toBe(true);
    workIds.mockReturnValue(["B"]);
    expect(targetChanged(target, member, team)).toBe(true);
    workIds.mockReturnValue(undefined);
    expect(targetChanged(target, member, team)).toBe(true);
  });

  it("uses the exact scoped, instruction-only plan for the write and accepts the targeted team's answer", async () => {
    const { api, team, run } = setup();
    const review = await previewInstructions(target, text, team, () => true);
    if (review.kind !== "ready") throw new Error("missing review");
    expect(review.plan).toBe("notify");
    expect(run.mock.calls.map(([command]) => command)).toEqual(["getAgentRecord", "planAgentChange"]);
    const request = { name, expected_spec_digest: "abc", set: { instructions: [text] } };
    expect(run.mock.calls[1][1]).toEqual({ ...request, change: "update", request_id: expect.any(String) });
    await act(async () => {
      expect(await applyInstructions(review, api, () => true)).toEqual({
        kind: "saved", saved: { name, specDigest: "def", specRevision: 2, state: "committed" },
      });
    });
    expect(run.mock.calls.map(([command]) => command)).toEqual(["getAgentRecord", "planAgentChange", "getAgentRecord", "updateAgent"]);
    expect(run.mock.calls[3][1]).toEqual({ ...request, request_id: expect.any(String) });
    expect(run.mock.calls[3][1].request_id).not.toBe(run.mock.calls[1][1].request_id);
    for (const [, , about, by] of run.mock.calls) expect({ about, by }).toEqual({ about: name, by: { automatic: true } });
  });

  it("skips identical text and refuses missing, mismatched, held and unknown previews", async () => {
    const { team, run } = setup();
    const preview = () => previewInstructions(target, text, team, () => true);
    run.mockResolvedValueOnce({ ...record, instructions: [text] });
    expect(await preview()).toMatchObject({ kind: "same" });
    run.mockRejectedValueOnce(new ConsoleMobNotLoadedError(name));
    expect(await preview()).toMatchObject({ kind: "blocked", reason: expect.stringContaining("not loaded") });
    for (const value of [
      null, { ...record, name: "reviewer" }, { ...record, archived: true }, { ...record, open_operations: ["held"] },
      { ...record, instructions: undefined }, { ...record, instructions: ["Review.", null] },
    ]) {
      run.mockResolvedValueOnce(value);
      expect(await preview()).toMatchObject({ kind: "blocked" });
    }
    expect(run.mock.calls.every(([command]) => command === "getAgentRecord")).toBe(true);
    for (const outcome of [undefined, "deny", "other"]) {
      run.mockResolvedValueOnce(record).mockResolvedValueOnce({ outcome });
      expect(await preview()).toMatchObject({ kind: "blocked" });
    }
    expect(run.mock.calls.some(([command]) => command === "updateAgent")).toBe(false);
  });

  it("skips stale members even when the session changes during the last read", async () => {
    const { api, team, run } = setup();
    const review = await previewInstructions(target, text, team, () => true);
    if (review.kind !== "ready") throw new Error("missing review");
    for (const value of [
      { ...record, spec_revision: 2 }, { ...record, spec_digest: "changed" }, { ...record, open_operations: ["held"] },
      { ...record, instructions: [text] }, { ...record, instructions: [] }, { ...record, instructions: null },
    ]) {
      run.mockResolvedValueOnce(value);
      expect(await applyInstructions(review, api, () => true)).toMatchObject({ kind: "blocked" });
    }
    const current = vi.fn().mockReturnValueOnce(true).mockReturnValue(false);
    expect(await applyInstructions(review, api, current)).toMatchObject({ kind: "blocked" });
    expect(run.mock.calls.some(([command]) => command === "updateAgent")).toBe(false);
  });

  it("preserves host preparation as a pending step after a confirmed update", async () => {
    const { api, team, run } = setup();
    const review = await previewInstructions(target, text, team, () => true);
    if (review.kind !== "ready") throw new Error("missing review");
    run.mockResolvedValueOnce(record).mockResolvedValueOnce({
      outcome: "pending_preparation", agents: [{ name, state: "pending_preparation", spec_revision: 2 }],
    });
    await act(async () => {
      expect(await applyInstructions(review, api, () => true)).toMatchObject({ kind: "saved", preparing: true });
    });
  });

  it("never attributes a different, partial or unconfirmed result to this member", async () => {
    const { api, team, run } = setup();
    const review = await previewInstructions(target, text, team, () => true);
    if (review.kind !== "ready") throw new Error("missing review");
    const saved = { name, state: "committed" };
    await act(async () => {
      for (const agents of [[], [saved, saved], [{ ...saved, name: "other" }], [{ ...saved, state: "unknown" }]]) {
        run.mockResolvedValueOnce(record).mockResolvedValueOnce({ outcome: "done", agents });
        expect(await applyInstructions(review, api, () => true)).toMatchObject({ kind: "unknown" });
      }
    });
  });
});
