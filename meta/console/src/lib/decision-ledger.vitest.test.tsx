import React from "react";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS as rpc } from "./contract";
import {
  decisionActionIdError, decisionLedgerOffer, findDecisionGrant, useDecisionLedger, type DecisionCreate, type DecisionLedgerGrant, type DecisionLedgerSource,
} from "./decision-ledger";
import { createTwoRootGateway, ensureAbortSignalAny, HOSTED_MOB } from "./fixtures/two-root-gateway";
import { CONSOLE_COMMAND_NAMES as names } from "./headless";

vi.mock("./use-voice-controller", () => ({
  useVoiceController: () => ({ voice: null, state: { phase: "idle", target: null, microphoneMuted: false, speakerMuted: false } }),
}));
vi.mock("../mcp-apps/native-host", () => ({
  createNativeMcpAppsHost: () => ({ sandboxProxyUrl: "https://sandbox.test/sandbox.html" }),
}));

const row = {
  id: "ruling-1", responsibility: "resp-1", work: "issue-1", proposal: "proposal-1", version: 4,
  state: "operative", statement: "Ship to production", question: "Ship?", verdict: "approved",
  decider: "operator", origin: "person", ruled_at: "2026-11-01T17:54:00Z",
  scope: ["release"], affects: ["issue-1"], exceptions: [], can_create: true, can_revoke: true, can_update: true, can_delete: true,
};
const grant: DecisionLedgerGrant = {
  work: row.work, title: "Ship the update", duration: "standing", revision: 2, claim: "available",
  scope: ["release", "deploy"], subject: "release", grant_revision: "terms-v1",
};
const first = { decisions: [row], can_create: true, next_cursor: null };
const methods = [rpc.decisionLedgerList, rpc.decisionLedgerCreate, rpc.decisionLedgerDelete,
  rpc.decisionLedgerUpdate, rpc.decisionLedgerRevoke, rpc.decisionLedgerSpend, rpc.workgraphClaim, rpc.workgraphRelease];
const create: DecisionCreate = {
  work_id: row.work, scope: row.scope, question: row.question, verdict: "approved", statement: row.statement,
};

const runCommand = () => vi.fn<DecisionLedgerSource["run"]>().mockResolvedValue(first);

async function mount(run: DecisionLedgerSource["run"], canManage = true, offer = decisionLedgerOffer({ methods })) {
  const hook = renderHook(() => useDecisionLedger({ teamName: "Ops", run, canManage, offer }));
  await waitFor(() => expect(hook.result.current.loading).toBe(false));
  return hook;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
  sessionStorage.clear();
});

describe("Decision Ledger command flow", () => {
  it("opens with one operative request and fetches history only on demand", async () => {
    const run = runCommand();
    const { result } = await mount(run);
    expect(run).toHaveBeenCalledOnce();
    expect(run.mock.calls[0]![1]).toEqual({ state: "operative", limit: 50 });
    expect(result.current.state).toBe("operative");
    await act(async () => result.current.onFilter("", ""));
    expect(run).toHaveBeenCalledTimes(2);
    expect(run.mock.calls[1]![1]).toEqual({ limit: 50 });
  });

  it("requires the genuine list method and intersects row, method, caller and read-only permissions", async () => {
    expect(decisionLedgerOffer({ methods: [rpc.decisionsList, rpc.decisionLedgerRevoke] }).list).toBe(false);
    expect(decisionLedgerOffer({ methods: rpc.decisionLedgerList as unknown as string[] }).list).toBe(false);
    const run = runCommand();
    for (const [manage, offer] of [
      [false, decisionLedgerOffer({ methods })],
      [true, decisionLedgerOffer({ methods, readOnly: true })],
      [true, decisionLedgerOffer({ methods: [rpc.decisionLedgerList, rpc.decisionLedgerUpdate] })],
    ] as const) {
      const { result, unmount } = await mount(run, manage, offer);
      const item = result.current.rows[0]!;
      expect(item.can_delete).toBe(false);
      expect(item.can_create).toBe(false);
      expect(result.current.canRelease).toBe(false);
      expect(await result.current.onRelease(row.work, 2)).toBeNull();
      expect(item.can_update).toBe(manage && offer.update);
      expect(result.current.canCreate).toBe(false);
      expect(await result.current.onCreate(create)).toBe(false);
      expect(await result.current.onDelete(item, "Duplicate")).toBe(false);
      expect(await result.current.onRevoke(item, "Replaced")).toBe(false);
      unmount();
    }
    run.mockResolvedValueOnce({ ...first, decisions: [{ ...row, can_delete: false }] });
    const { result } = await mount(run);
    expect(await result.current.onDelete(result.current.rows[0]!, "Duplicate")).toBe(false);
    expect(run.mock.calls.map(([command]) => command)).toEqual(Array(4).fill(names.decisionLedgerList));
  });

  it("matches one current grant covering the target and every topic", () => {
    expect(findDecisionGrant([grant], row)).toEqual(grant);
    expect(findDecisionGrant([grant], { ...row, subject: "another" })).toBeUndefined();
    expect(findDecisionGrant([grant], { ...row, scope: [] })).toBeUndefined();
    expect(findDecisionGrant([{ ...grant, responsibility: "other" }], row)).toBeUndefined();
    expect(findDecisionGrant([grant, { ...grant, scope: ["test"] }],
      { ...row, scope: ["release", "test"] })).toBeUndefined();
    expect(findDecisionGrant([grant, grant], row)).toBeUndefined();
    expect(findDecisionGrant([{ ...grant, review_at: "invalid" }], row)).toBeUndefined();
    expect(findDecisionGrant([{ ...grant, responsibility: row.responsibility }],
      { responsibility: row.responsibility, scope: row.scope })).toMatchObject({ grant_revision: grant.grant_revision });
  });

  it("omits grants for readers and clears previous grants after a denied or incomplete response", async () => {
    const run = runCommand().mockResolvedValue({ ...first, grants: [grant] });
    for (const manage of [false, true]) {
      const offer = decisionLedgerOffer({ methods, readOnly: manage });
      const { result, unmount } = await mount(run, manage, offer);
      expect(result.current.grants).toBeUndefined();
      expect(await result.current.onCreate(create, grant)).toBe(false);
      unmount();
    }
    const { result } = await mount(run);
    expect(result.current.grants).toEqual([grant]);
    run.mockResolvedValueOnce(first);
    await act(async () => result.current.onRefresh());
    expect(result.current.grants).toBeUndefined();
    expect(result.current.canCreate).toBe(false);
    expect(result.current.error).toContain("Couldn’t read");
    await act(async () => result.current.onRefresh());
    expect(result.current.grants).toEqual([grant]);
    run.mockRejectedValueOnce({ rpcError: { code: -32030 } });
    await act(async () => result.current.onRefresh());
    expect(result.current.grants).toBeUndefined();
    expect(result.current.rows).toHaveLength(0);
  });

  it("binds claims to visible work and creates with the reviewed grant revision alone", async () => {
    const run = runCommand().mockResolvedValue({ ...first, grants: [grant] });
    const { result } = await mount(run);
    expect(await result.current.onClaim("other", 2, 300)).toBeNull();
    expect(await result.current.onClaim(row.work, 1, 300)).toBeNull();
    expect(await result.current.onCreate(create, grant)).toBe(false);
    run.mockResolvedValueOnce({ item: { id: row.work, revision: 3 } });
    await act(async () => { expect(await result.current.onClaim(row.work, 2, 300)).toBe(3); });
    const reviewed = result.current.grants![0]!;
    expect(reviewed).toMatchObject({ claim: "held_by_you", revision: 3 });
    expect(await result.current.onCreate(create)).toBe(false);
    expect(await result.current.onCreate(create, { ...reviewed, grant_revision: "old" })).toBe(false);
    expect(await result.current.onCreate({ ...create, scope: ["other"] }, reviewed)).toBe(false);
    run.mockResolvedValueOnce({ outcome: "committed", receipt: { step: "rule", responsibility_id: row.responsibility,
      responsibility_version: row.version, ruling_id: row.id } });
    await act(async () => { expect(await result.current.onCreate(create, reviewed)).toBe(true); });
    expect(run.mock.calls[2]![1]).toEqual({ ...create, expected_grant: "terms-v1", input_key: expect.any(String) });
  });

  it("pins every row mutation to the reviewed terms and removes expired permissions on a mismatch", async () => {
    const run = runCommand().mockResolvedValue({ ...first, grants: [grant] });
    const { result } = await mount(run);
    const item = result.current.rows[0]!;
    run.mockRejectedValueOnce({ rpcError: { code: -32602 } }).mockRejectedValueOnce({ rpcError: { code: -32602 } })
      .mockRejectedValueOnce({ rpcError: { code: -32064, data: { kind: "grant_changed" } } });
    await act(async () => { expect(await result.current.onUpdate(item, create, grant)).toBe(false); });
    await act(async () => { expect(await result.current.onDelete(item, "Duplicate", grant)).toBe(false); });
    await act(async () => { expect(await result.current.onRevoke(item, "Changed", grant)).toBe(false); });
    expect(run.mock.calls.slice(1).map(call => call[1].expected_grant)).toEqual(["terms-v1", "terms-v1", "terms-v1"]);
    expect(result.current.error).toContain("grant changed");
    expect(result.current.grants).toBeUndefined();
    expect(result.current.rows).toHaveLength(0);
  });

  it("expires the reviewed terms while a form is open without preventing a release", async () => {
    vi.useFakeTimers();
    try {
      const review_at = new Date(Date.now() + 3000).toISOString();
      const run = runCommand().mockResolvedValue({ ...first, grants: [{ ...grant, review_at }] });
      const { result } = renderHook(() => useDecisionLedger({
        teamName: "Ops", run, canManage: true, offer: decisionLedgerOffer({ methods }),
      }));
      await act(async () => { await vi.advanceTimersByTimeAsync(1); });
      const staged = result.current;
      expect(staged.canCreate).toBe(true);
      await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
      expect(result.current.grants).toEqual([]);
      expect(result.current.canCreate).toBe(false);
      expect(result.current.canRelease).toBe(true);
      expect(result.current.rows[0]?.can_update).toBe(false);
      expect(await staged.onDelete(staged.rows[0]!, "Duplicate", grant)).toBe(false);
      expect(run).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("discards late pages after a search and clears data on revoked access or an unreadable response", async () => {
    const run = runCommand().mockResolvedValueOnce({ ...first, next_cursor: "a" });
    const { result } = await mount(run);
    let finish!: (page: unknown) => void;
    run.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    act(() => result.current.onLoadMore());
    expect(run.mock.calls[1]![1]).toEqual({ state: "operative", cursor: "a", limit: 50 });
    run.mockResolvedValueOnce({ ...first, decisions: [{ ...row, id: "new" }] });
    await act(async () => result.current.onFilter("  new  ", "operative"));
    expect(run.mock.calls[2]![1]).toEqual({ query: "new", state: "operative", limit: 50 });
    expect(run.mock.calls[1]![2].aborted).toBe(true);
    await act(async () => finish(first));
    expect(result.current.rows.map(item => item.id)).toEqual(["new"]);
    run.mockRejectedValueOnce({ rpcError: { code: -32030 } });
    await act(async () => result.current.onRefresh());
    expect(result.current.error).toContain("access");
    expect(result.current.rows).toEqual([]);
    run.mockResolvedValueOnce({ ...first, decisions: [{ ...row, can_delete: "yes" }] });
    await act(async () => result.current.onRefresh());
    expect(result.current.error).toContain("Couldn’t read");
    expect(result.current.canCreate).toBe(false);
  });

  it("removes actions from earlier pages when a new read reports an expired grant", async () => {
    const run = runCommand().mockResolvedValueOnce({ ...first, next_cursor: "next" });
    const { result } = await mount(run);
    const prior = result.current.rows[0]!;
    expect(prior.can_update).toBe(true);
    run.mockResolvedValueOnce({ decisions: [{ ...row, id: "another" }], can_create: false });
    await act(async () => result.current.onLoadMore());
    expect(result.current.rows).toHaveLength(2);
    for (const item of result.current.rows) {
      expect(item).toMatchObject({ can_create: false, can_delete: false, can_revoke: false, can_update: false });
    }
    expect(await result.current.onDelete(prior, "Duplicate")).toBe(false);
    expect(result.current.canClaim).toBe(false);
    expect(result.current.canRelease).toBe(true);
    expect(run).toHaveBeenCalledTimes(2);
  });

  it("exports only the exact freshly authorized read, including for a read-only viewer", async () => {
    const run = runCommand();
    const { result } = await mount(run, false);
    const shown = result.current.rows[0]!;
    expect(await result.current.onExport({ ...shown })).toBeNull();
    run.mockResolvedValueOnce({ ...first, next_cursor: "next", decisions: [{ ...row, responsibility: "other" }] })
      .mockResolvedValueOnce({ ...first, decisions: [{ ...row, reason: "Freshly authorized", extra: "private" }] });
    await act(async () => {
      const item = await result.current.onExport(shown);
      expect(item?.reason).toBe("Freshly authorized");
      expect(item?.can_delete).toBe(false);
      expect(item).not.toHaveProperty("extra");
    });
    expect(run.mock.calls[1]![1]).toEqual({ query: shown.id, limit: 50 });
    expect(run.mock.calls[2]![1]).toEqual({ query: shown.id, limit: 50, cursor: "next" });
    expect(await result.current.onExport(shown)).toBeNull();
    run.mockResolvedValueOnce({ ...first, decisions: [{ ...row, version: row.version + 1 }] });
    await act(async () => { expect(await result.current.onExport(result.current.rows[0]!)).toBeNull(); });
    expect(result.current.rows).toEqual([]);
    expect(result.current.error).toContain("changed");
    expect(run).toHaveBeenCalledTimes(4);
  });

  it("refuses export when access is lost or when switching away from the team", async () => {
    const run = runCommand();
    const { result, unmount } = await mount(run);
    run.mockRejectedValueOnce({ rpcError: { code: -32030 } });
    await act(async () => { expect(await result.current.onExport(result.current.rows[0]!)).toBeNull(); });
    expect(result.current.rows).toEqual([]);
    expect(result.current.error).toContain("access");
    await act(async () => result.current.onRefresh());
    let finish!: (page: unknown) => void;
    run.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    const held = result.current;
    let exportResult!: ReturnType<typeof held.onExport>;
    act(() => { exportResult = held.onExport(held.rows[0]!); });
    expect(result.current.saving).toBe("export");
    expect(await held.onExport(held.rows[0]!)).toBeNull();
    unmount();
    expect(run.mock.calls[3]![2].aborted).toBe(true);
    finish(first);
    expect(await exportResult).toBeNull();
    expect(run).toHaveBeenCalledTimes(4);
  });

  it("allows a former decider to return held work without granting new claims or writes", async () => {
    const run = runCommand().mockResolvedValueOnce({ ...first, can_create: false });
    const offer = decisionLedgerOffer({ methods: [rpc.decisionLedgerList, rpc.workgraphRelease, rpc.workgraphClaim] });
    const { result } = await mount(run, true, offer);
    expect(result.current.canManage).toBe(false);
    expect(result.current.canCreate).toBe(false);
    expect(result.current.canClaim).toBe(false);
    expect(result.current.canRelease).toBe(true);
    expect(await result.current.onCreate(create)).toBe(false);
    expect(await result.current.onClaim(row.work, 2, 300)).toBeNull();
    run.mockResolvedValueOnce({ item: { id: row.work, revision: 3 } });
    await act(async () => { expect(await result.current.onRelease(row.work, 2)).toBe(3); });
    expect(run.mock.calls[1]![1]).toEqual({ id: row.work, expected_revision: 2, as_decider: true });
    run.mockRejectedValueOnce({ rpcError: { code: -32030 } });
    await act(async () => { await result.current.onRelease(row.work, 3); });
    expect(result.current.canRelease).toBe(false);
    expect(await result.current.onRelease(row.work, 3)).toBeNull();
    expect(run).toHaveBeenCalledTimes(3);
  });

  it("claims only on request and retries partial creation with the original key", async () => {
    const run = runCommand();
    const { result } = await mount(run);
    const receipt = { responsibility_id: row.responsibility, responsibility_version: row.version };
    run.mockResolvedValueOnce({ item: { id: row.work, revision: 3 } })
      .mockResolvedValueOnce({ outcome: "partial", receipt: { ...receipt, step: "propose" } })
      .mockResolvedValueOnce({ outcome: "replayed", receipt: { ...receipt, step: "rule", ruling_id: row.id } });
    await act(async () => { expect(await result.current.onClaim(row.work, 2, 300)).toBe(3); });
    expect(run.mock.calls[1]![1]).toEqual({ id: row.work, expected_revision: 2, lease_seconds: 300, as_decider: true });
    await act(async () => { expect(await result.current.onCreate(create)).toBe(false); });
    expect(result.current.error).toContain("part of the change");
    expect(result.current.error).toContain("resp-1 reached revision 4");
    await act(async () => { expect(await result.current.onCreate(create)).toBe(true); });
    expect(result.current.lastCreated).toEqual({ id: row.id, version: row.version });
    expect(result.current.rows[0]!.can_create).toBe(true);
    expect(run.mock.calls[2]![1]).toEqual({ ...create, input_key: expect.any(String) });
    expect(run.mock.calls[3]![1]).toEqual(run.mock.calls[2]![1]);
    expect(run.mock.calls.map(([command]) => command)).toEqual([
      names.decisionLedgerList, names.workgraphClaim, names.decisionLedgerCreate, names.decisionLedgerCreate, names.decisionLedgerList,
    ]);
    run.mockResolvedValueOnce({ item: { id: row.work, revision: 4 } });
    await act(async () => { expect(await result.current.onRelease(row.work, 3)).toBe(4); });
    expect(run.mock.calls[5]![1]).toEqual({ id: row.work, expected_revision: 3, as_decider: true });
  });

  it("asks to review a newer revision when a partial change cannot be retried verbatim", async () => {
    const run = runCommand();
    const { result } = await mount(run);
    run.mockResolvedValueOnce({
      outcome: "partial", error_kind: "stale_register_version",
      receipt: { responsibility_id: row.responsibility, responsibility_version: row.version, step: "propose" },
    });
    await act(async () => { expect(await result.current.onCreate(create)).toBe(false); });
    expect(result.current.error).toContain("resp-1 reached revision 4");
    expect(result.current.error).toContain("review the latest revision");
    expect(result.current.error).not.toContain("Retry");
  });

  it("cancels an old team’s pending write and refuses a second request or a follow-up read", async () => {
    const run = runCommand();
    const { result, unmount } = await mount(run);
    let finish!: (receipt: unknown) => void;
    run.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    const held = result.current;
    let pending!: Promise<boolean>;
    act(() => { pending = held.onRevoke(held.rows[0]!, "Scope changed"); });
    expect(await held.onRevoke(held.rows[0]!, "Scope changed")).toBe(false);
    unmount();
    expect(run.mock.calls[1]![2].aborted).toBe(true);
    finish({ revoked: true });
    expect(await pending).toBe(false);
    expect(await held.onCreate(create)).toBe(false);
    expect(run).toHaveBeenCalledTimes(2);
  });

  it("records only an eligible one-time use with the reviewed grant and revision, then refreshes", async () => {
    const oneTime = { ...grant, duration: "once" as const, responsibility: row.responsibility, responsibility_version: row.version };
    const eligible = { ...row, duration: "once", can_spend: true };
    const run = runCommand().mockResolvedValueOnce({ ...first, grants: [oneTime], decisions: [eligible] });
    const offer = decisionLedgerOffer({ methods: [rpc.decisionLedgerList, rpc.decisionLedgerSpend] });
    const { result } = await mount(run, true, offer);
    const approval = result.current.rows[0]!;
    expect(approval.can_spend).toBe(true);
    expect(approval.can_delete).toBe(false);
    const actionId = "release/2026-12-27";
    for (const invalid of ["", " ", " leading", "trailing ", "control\x00character", "é".repeat(129)]) {
      expect(decisionActionIdError(invalid)).toBeTruthy();
      expect(await result.current.onSpend(approval, invalid, oneTime)).toBe(false);
    }
    expect(decisionActionIdError("é".repeat(128))).toBeUndefined();
    expect(await result.current.onSpend(approval, actionId)).toBe(false);
    expect(await result.current.onSpend(approval, actionId, { ...oneTime, grant_revision: "stale" })).toBe(false);
    expect(run).toHaveBeenCalledTimes(1);
    const receipt = { responsibility_id: row.responsibility, responsibility_version: row.version + 1,
      step: "spend", ruling_id: row.id };
    run.mockResolvedValueOnce({ outcome: "committed", receipt: { ...receipt, step: "delete" } })
      .mockResolvedValueOnce({ outcome: "replayed", receipt })
      .mockResolvedValueOnce({ ...first, grants: [{ ...oneTime, responsibility_version: row.version + 1 }],
        decisions: [{ ...eligible, version: row.version + 1, state: "spent", can_spend: false, spent_action_id: actionId }] });
    await act(async () => { expect(await result.current.onSpend(approval, actionId, oneTime)).toBe(false); });
    expect(result.current.error).toContain("could not confirm");
    await act(async () => { expect(await result.current.onSpend(approval, actionId, oneTime)).toBe(true); });
    expect(run.mock.calls[1]![1]).toEqual({
      responsibility_id: row.responsibility, ruling_id: row.id, expected_version: row.version,
      action_id: actionId, expected_grant: oneTime.grant_revision, input_key: expect.any(String),
    });
    expect(run.mock.calls[2]![1]).toEqual(run.mock.calls[1]![1]);
    expect(run.mock.calls.map(([command]) => command)).toEqual([
      names.decisionLedgerList, names.decisionLedgerSpend, names.decisionLedgerSpend, names.decisionLedgerList,
    ]);
    const spent = result.current.rows[0]!;
    expect(spent).toMatchObject({ state: "spent", can_spend: false, spent_action_id: actionId });
    expect(await result.current.onSpend(approval, "another", oneTime)).toBe(false);
    expect(await result.current.onSpend(spent, "another", oneTime)).toBe(false);
  });

  it("refuses use without a live grant, spend method and an unconditional operative approval", async () => {
    const approval = { ...row, duration: "once", can_spend: true };
    const oneTime = { ...grant, duration: "once" as const };
    const run = runCommand().mockResolvedValue({ ...first, grants: [oneTime], decisions: [approval] });
    for (const offer of [
      decisionLedgerOffer({ methods, readOnly: true }),
      decisionLedgerOffer({ methods: methods.filter(method => method !== rpc.decisionLedgerSpend) }),
    ]) {
      const { result, unmount } = await mount(run, true, offer);
      expect(result.current.rows[0]!.can_spend).toBe(false);
      expect(await result.current.onSpend(result.current.rows[0]!, "action", oneTime)).toBe(false);
      unmount();
    }
    run.mockResolvedValueOnce({ ...first, decisions: [approval] });
    const { result } = await mount(run);
    expect(result.current.rows[0]!.can_spend).toBe(false);
    const variants = [{ can_spend: false }, { state: "spent" }, { duration: "standing" }, { verdict: "rejected" },
      { exceptions: [{ text: "Only test environments" }] }];
    run.mockResolvedValueOnce({ ...first, grants: [oneTime],
      decisions: variants.map((variation, i) => ({ ...approval, id: String(i), ...variation })) });
    await act(async () => result.current.onRefresh());
    expect(result.current.rows).toHaveLength(variants.length);
    for (const item of result.current.rows) {
      expect(item.can_spend).toBe(false);
      expect(await result.current.onSpend(item, "action", oneTime)).toBe(false);
    }
    expect(run.mock.calls.map(([name]) => name)).toEqual(Array(4).fill(names.decisionLedgerList));
  });

  it("binds update and audited deletion to the reviewed revision and refuses to reuse a stale row", async () => {
    const run = runCommand();
    const { result } = await mount(run);
    const old = result.current.rows[0]!;
    const edit = { verdict: "rejected" as const, statement: "Hold release" };
    const revision = { responsibility_id: row.responsibility, expected_version: row.version, ruling_id: row.id };
    const receipt = { responsibility_id: row.responsibility, responsibility_version: 6 };
    run.mockResolvedValueOnce({ outcome: "committed", receipt: { ...receipt, step: "rule", ruling_id: "second", supersedes: old.id } });
    await act(async () => { expect(await result.current.onUpdate(old, edit)).toBe(true); });
    expect(run.mock.calls[1]![1]).toEqual({ ...revision, ...edit, input_key: expect.any(String) });
    expect(await result.current.onDelete(old, "Duplicate")).toBe(false);
    run.mockResolvedValueOnce({ outcome: "committed", receipt: { ...receipt, step: "delete", ruling_id: row.id } });
    await act(async () => { expect(await result.current.onDelete(result.current.rows[0]!, "Duplicate")).toBe(true); });
    expect(run.mock.calls[3]![1]).toEqual({ ...revision, reason: "Duplicate", input_key: expect.any(String) });
    expect(run.mock.calls[4]![0]).toBe(names.decisionLedgerList);
  });
});

it("checks capabilities for the selected mob when only that team grants decision writes", async () => {
  const restore = ensureAbortSignalAny();
  const gateway = createTwoRootGateway({
    methods: [rpc.decisionLedgerList, rpc.queryTimeline, rpc.whoami],
    experience: { workgraph: { available: true, can_view: true, can_manage: false } },
  });
  let hostedCapabilities = 0;
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  const fetcher: typeof fetch = async (input, init) => {
    if (typeof init?.body === "string" && String(input).endsWith("/console/rpc")) {
      const { method, params, id } = JSON.parse(init.body);
      if (method === rpc.capabilities && params.mob_id === HOSTED_MOB) {
        ++hostedCapabilities;
        return new Response(JSON.stringify({ jsonrpc: "2.0", id, result: { methods } }));
      }
      if (method === rpc.decisionLedgerList || method === rpc.decisionLedgerRevoke) {
        sent.push({ method, params });
        const hosted = params.mob_id === HOSTED_MOB;
        const result = method === rpc.decisionLedgerRevoke ? { revoked: true } : {
          ...first, decisions: [{ ...row, id: hosted ? "hosted" : "launch" }],
        };
        return new Response(JSON.stringify({ jsonrpc: "2.0", id, result }));
      }
    }
    return gateway.fetch(input, init);
  };
  vi.stubGlobal("fetch", fetcher);
  try {
    render(<ConsoleApp baseUrl="" />);
    await screen.findByTestId("sidebar-agent:support/reviewer");
    expect(sent).toEqual([]);
    fireEvent.click(await screen.findByTestId("nav:decisions"));
    await screen.findByTestId("decision-ledger-row:launch");
    expect(screen.queryByRole("button", { name: "New decision" })).toBeNull();
    expect(hostedCapabilities).toBe(0);
    expect(sent[0]!.params).toEqual({ state: "operative", limit: 50, expected_caller_scope: "caller-operator" });
    fireEvent.click(screen.getByTestId("sidebar-view-menu"));
    fireEvent.change(screen.getByTestId("sidebar-view-mob"), { target: { value: HOSTED_MOB } });
    fireEvent.click(await screen.findByTestId("decision-ledger-row:hosted"));
    expect(screen.queryByTestId("decision-ledger-row:launch")).toBeNull();
    expect(screen.getByRole("button", { name: "New decision" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Revoke decision" }));
    fireEvent.change(screen.getByLabelText("Reason for revocation"), { target: { value: "Changed" } });
    fireEvent.click(screen.getByRole("button", { name: "Confirm revocation" }));
    await waitFor(() => expect(sent).toHaveLength(4));
    const team = { mob_id: HOSTED_MOB, expected_caller_scope: "caller-operator" };
    const list = { method: rpc.decisionLedgerList, params: { ...team, state: "operative", limit: 50 } };
    expect(sent.slice(1)).toEqual([
      list,
      { method: rpc.decisionLedgerRevoke, params: {
        ...team, responsibility: row.responsibility, ruling: "hosted", expected_version: row.version, reason: "Changed",
      } },
      list,
    ]);
    // One offer plus a fresh capability check for each of the three calls.
    expect(hostedCapabilities).toBe(4);
    gateway.set({ hostedState: "dormant" });
    act(() => { gateway.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await screen.findByText("This team isn’t available", undefined, { timeout: 5000 });
    expect(screen.queryByTestId("decision-ledger-row:hosted")).toBeNull();
    expect(sent).toHaveLength(4);
    expect(gateway.wakes()).toBe(0);
  } finally {
    restore();
  }
});

it("does not use launch permissions for a hosted claim after the grant is withdrawn", async () => {
  const restore = ensureAbortSignalAny();
  const gateway = createTwoRootGateway({
    methods: [...methods, rpc.queryTimeline, rpc.whoami],
    // Only the hosted team has a visible WorkGraph.
    experience: { workgraph: { available: false, can_view: false, can_manage: false } },
  });
  let grant = true;
  const claims: unknown[] = [];
  const fetcher: typeof fetch = async (input, init) => {
    if (typeof init?.body === "string" && String(input).endsWith("/console/rpc")) {
      const { method, params, id } = JSON.parse(init.body);
      const reply = (result: unknown) => new Response(JSON.stringify({ jsonrpc: "2.0", id, result }));
      if (method === rpc.capabilities && params.mob_id === HOSTED_MOB) {
        return reply({ methods: grant ? methods : [rpc.decisionLedgerList] });
      }
      if (method === rpc.decisionLedgerList && params.mob_id === HOSTED_MOB) {
        return reply({ ...first, can_create: grant });
      }
      if (method === rpc.workgraphClaim) {
        claims.push(params);
        return reply({ item: { id: params.id, revision: 8 } });
      }
    }
    return gateway.fetch(input, init);
  };
  vi.stubGlobal("fetch", fetcher);
  try {
    render(<ConsoleApp baseUrl="" />);
    await screen.findByTestId("sidebar-agent:support/reviewer");
    expect(screen.queryByTestId("nav:decisions")).toBeNull();
    fireEvent.click(screen.getByTestId("sidebar-view-menu"));
    fireEvent.change(screen.getByTestId("sidebar-view-mob"), { target: { value: HOSTED_MOB } });
    fireEvent.click(await screen.findByTestId("nav:decisions"));
    fireEvent.click(await screen.findByRole("button", { name: "New decision" }));
    fireEvent.change(screen.getByLabelText("Work ID"), { target: { value: row.work } });
    fireEvent.click(screen.getByRole("button", { name: "Claim work as decider" }));
    fireEvent.change(screen.getByLabelText("Work revision"), { target: { value: "7" } });
    grant = false;
    fireEvent.click(screen.getByRole("button", { name: "Confirm claim" }));
    await screen.findByText(/operation is no longer available/i);
    expect(claims).toEqual([]);
    expect(screen.queryByTestId(`decision-ledger-row:${row.id}`)).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
  } finally {
    restore();
  }
});
