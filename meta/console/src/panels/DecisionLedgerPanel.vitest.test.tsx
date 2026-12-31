import React from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DecisionLedgerPanelProps, DecisionLedgerRow } from "../lib/decision-ledger";
import { DecisionLedgerPanel } from "./DecisionLedgerPanel";

const ruling: DecisionLedgerRow = {
  id: "ruling_beta", version: 3, proposal: "proposal_beta", work: "work_release", responsibility: "resp_release",
  scope: ["release", "beta"], affects: ["work_desktop", "work_mobile"], subject: "topic release",
  origin: "host_declaration", decider: "Principal Linda", verdict: "approved", state: "operative",
  question: "Can we open the beta?", statement: "Invite the test group.", reason: "QA signed off.",
  exceptions: [{ text: "Skip Linux", work: "work_desktop" }], supersedes: "ruling_trial",
  ruled_at: "2026-11-01T17:54:00Z", expires_at: "2027-01-01T12:00:00Z",
  can_revoke: true, can_update: true, can_delete: true,
};

function props(overrides: Partial<DecisionLedgerPanelProps> = {}): DecisionLedgerPanelProps {
  return {
    rows: [ruling], teamName: "Release team", query: "", state: "", hasMore: false,
    loading: false, canManage: true, canCreate: true, capturedAt: null, error: null, saving: null,
    canClaim: false, canRelease: false, onClaim: vi.fn(), onRelease: vi.fn(),
    onRefresh: vi.fn(), onLoadMore: vi.fn(), onFilter: vi.fn(), onExport: vi.fn(),
    onCreate: vi.fn().mockResolvedValue(true), onUpdate: vi.fn().mockResolvedValue(true),
    onRevoke: vi.fn().mockResolvedValue(true), onDelete: vi.fn().mockResolvedValue(true), onSpend: vi.fn().mockResolvedValue(true),
    ...overrides,
  };
}

const button = (name: string) => screen.getByRole("button", { name });
const open = () => fireEvent.click(screen.getByTestId("decision-ledger-row:ruling_beta"));
const details = () => screen.getByRole("region", { name: "Decision details" });

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("Decision ledger", () => {
  it("distinguishes pending, refused, empty, and filtered reads and offers recovery", () => {
    const data = props({ rows: [] });
    const { rerender } = render(<DecisionLedgerPanel {...data} loading />);
    expect(screen.getByText("Loading decisions")).toBeInTheDocument();
    expect(button("Refresh decisions")).toHaveAttribute("aria-disabled", "true");
    rerender(<DecisionLedgerPanel {...data} error="Access denied" />);
    expect(screen.getByRole("alert")).toHaveTextContent("Access denied");
    expect(screen.queryByText("No decisions yet")).toBeNull();
    fireEvent.click(button("Try again"));
    expect(data.onRefresh).toHaveBeenCalledOnce();
    rerender(<DecisionLedgerPanel {...data} />);
    expect(screen.getByText("No decisions yet")).toBeInTheDocument();
    rerender(<DecisionLedgerPanel {...data} state="expired" />);
    expect(screen.getByText("No matching decisions")).toBeInTheDocument();
    fireEvent.click(button("Clear filters"));
    expect(data.onFilter).toHaveBeenCalledExactlyOnceWith("", "operative");
  });

  it("keeps history optional and offers the same search across all states when none are active", () => {
    const data = props({ state: "operative", rows: [], query: "pilot" });
    render(<DecisionLedgerPanel {...data} />);
    expect(button("Active")).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("No active decisions match")).toBeVisible();
    expect(screen.queryByRole("button", { name: "Deleted" })).toBeNull();
    fireEvent.click(button("Active"));
    expect(data.onFilter).not.toHaveBeenCalled();
    fireEvent.click(button("Search all states"));
    expect(data.onFilter).toHaveBeenCalledExactlyOnceWith("pilot", "");
  });

  it("distinguishes an active rejection from a historical approval", () => {
    const data = props({ state: "operative", rows: [{ ...ruling, verdict: "rejected" }] });
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    expect(screen.getByText("1 active decision")).toBeVisible();
    expect(screen.getByTestId("decision-ledger-row:ruling_beta")).toHaveTextContent("Rejected");
    rerender(<DecisionLedgerPanel {...data} state="" rows={[{ ...ruling, state: "revoked" }]} />);
    const row = screen.getByTestId("decision-ledger-row:ruling_beta");
    expect(row).toHaveTextContent("Approved");
    expect(row).toHaveTextContent("Revoked");
  });

  it("searches the full ledger after typing stops, combines the search with a state and pages on demand", () => {
    vi.useFakeTimers();
    const data = props({ hasMore: true, state: "operative" });
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    fireEvent.click(button("Load more decisions"));
    expect(data.onLoadMore).toHaveBeenCalledOnce();
    const search = screen.getByRole("searchbox", { name: "Search decisions" });
    fireEvent.change(search, { target: { value: "Linda" } });
    fireEvent.change(search, { target: { value: " Linda work_release " } });
    expect(data.onFilter).not.toHaveBeenCalled();
    expect(screen.queryByText(ruling.statement)).toBeNull();
    act(() => vi.advanceTimersByTime(300));
    expect(data.onFilter).toHaveBeenCalledExactlyOnceWith("Linda work_release", "operative");
    rerender(<DecisionLedgerPanel {...data} query="Linda work_release" />);
    fireEvent.click(button("All & history"));
    expect(data.onFilter).toHaveBeenLastCalledWith("Linda work_release", "");
    rerender(<DecisionLedgerPanel {...data} query="Linda work_release" state="" />);
    fireEvent.click(button("Deleted"));
    expect(data.onFilter).toHaveBeenLastCalledWith("Linda work_release", "deleted");
    rerender(<DecisionLedgerPanel {...data} query="Linda work_release" state="deleted" />);
    expect(button("Deleted")).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(button("Deleted"));
    expect(data.onFilter).toHaveBeenLastCalledWith("Linda work_release", "");
    fireEvent.click(button("Clear"));
    expect(search).toHaveValue("");
    expect(data.onFilter).toHaveBeenLastCalledWith("", "operative");
  });

  it("searches across states for a replacement without assuming access to it", () => {
    const data = props({ state: "operative" });
    render(<DecisionLedgerPanel {...data} />);
    open();
    fireEvent.click(button("Search for decision ruling_trial"));
    expect(data.onFilter).toHaveBeenCalledExactlyOnceWith("ruling_trial", "");
    expect(screen.queryByRole("region", { name: "Decision details" })).toBeNull();
    expect(screen.getByRole("searchbox")).toHaveValue("ruling_trial");
  });

  it("shows the subject and full issuer and discloses each exact lifecycle identity", () => {
    const actors = ["decide", "spend", "revoke", "delete"].map(path => {
      const issuer = "http://127.0.0.1/ledger-test/" + path;
      const key = "local@-:principal:principal:" + JSON.stringify(["human", "oidc-issuer:" + issuer, "local-alice"]);
      return { key, label: "local-alice · " + issuer };
    });
    const [decider, spender, revoker, deleter] = actors;
    render(<DecisionLedgerPanel {...props({ rows: [{
      ...ruling, decider: decider.key, spent_by: spender.key, revoked_by: revoker.key, deleted_by: deleter.key,
    }] })} />);
    const row = screen.getByTestId("decision-ledger-row:ruling_beta");
    expect(row).toHaveTextContent(decider.label);
    expect(row).not.toHaveTextContent("local@-");
    open();
    for (const { key, label } of actors) {
      const summary = within(details()).getByText(label, { selector: "summary" });
      fireEvent.click(summary);
      expect(summary.closest("details")).toHaveAttribute("open");
      expect(summary.closest("details")?.querySelector("code")?.textContent).toBe(key);
    }
  });

  it.each([
    'local@-:principal:principal:["human","issuer",false]',
    'local@-:principal:principal:["unknown","issuer","alice"]',
    "local@-:principal:principal:[bad",
    "other@-:principal:principal:[123]",
  ])("leaves unrecognized actor %s intact", decider => {
    render(<DecisionLedgerPanel {...props({ rows: [{ ...ruling, decider }] })} />);
    expect(screen.getByTestId("decision-ledger-row:ruling_beta")).toHaveTextContent(decider);
    open();
    expect(details()).toHaveTextContent(decider);
  });

  it("shows provenance, copies an exact selector and returns keyboard focus on Escape", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    render(<DecisionLedgerPanel {...props()} />);
    const opener = screen.getByTestId("decision-ledger-row:ruling_beta");
    opener.focus();
    open();
    const drawer = details();
    expect(within(drawer).getByRole("heading")).toHaveFocus();
    for (const value of ["Principal Linda", "QA signed off.", "release beta", "work_desktop work_mobile",
      "work_desktop · Skip Linux", "Can we open the beta?", "Host declaration", "ruling_trial", "proposal_beta"]) {
      expect(drawer).toHaveTextContent(value);
    }
    await act(async () => { fireEvent.click(button("Copy citation")); });
    expect(writeText).toHaveBeenCalledExactlyOnceWith('{"responsibility_id":"resp_release","ruling_id":"ruling_beta"}');
    await act(async () => { fireEvent.click(button("Copy decision ID")); });
    expect(writeText).toHaveBeenLastCalledWith("ruling_beta");
    fireEvent.keyDown(drawer, { key: "Escape" });
    expect(opener).toHaveFocus();
  });

  it("shows deleted history, supersession and revocation while respecting the row's grants", () => {
    const deleted = { ...ruling, state: "deleted", deleted_by: "Principal Joe", deleted_at: "2026-11-12T13:00:00Z",
      deletion_reason: "Duplicate", superseded_by: "ruling_new", revoked_by: "Operator", revocation_reason: "Risk changed",
      can_revoke: false, can_update: false, can_delete: false };
    const data = props({ canCreate: false });
    const { rerender } = render(<DecisionLedgerPanel {...data} rows={[deleted]} />);
    open();
    for (const word of ["Deleted", "Principal Joe", "Duplicate", "ruling_new", "Operator", "Risk changed"]) {
      expect(details()).toHaveTextContent(word);
    }
    expect(screen.queryByRole("button", { name: /^(New|Revoke|Update|Delete) decision$/ })).toBeNull();
    rerender(<DecisionLedgerPanel {...data} canManage={false} />);
    expect(screen.queryByRole("button", { name: /^(Revoke|Update|Delete) decision$/ })).toBeNull();
  });

  it.each([
    ["Revoke decision", "revocation", "onRevoke"],
    ["Delete decision", "deletion", "onDelete"],
  ] as const)("requires an explicit reason and confirmation for %s", async (action, noun, submit) => {
    const data = props();
    render(<DecisionLedgerPanel {...data} />);
    open();
    fireEvent.click(button(action));
    const reason = screen.getByLabelText(`Reason for ${noun}`);
    expect(reason).toHaveFocus();
    fireEvent.change(reason, { target: { value: "   " } });
    expect(button(`Confirm ${noun}`)).toBeDisabled();
    fireEvent.keyDown(reason, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(data[submit]).not.toHaveBeenCalled();
    fireEvent.click(button(action));
    fireEvent.change(screen.getByLabelText(`Reason for ${noun}`), { target: { value: " Risk changed " } });
    await act(async () => { fireEvent.click(button(`Confirm ${noun}`)); });
    expect(data[submit]).toHaveBeenCalledExactlyOnceWith(ruling, "Risk changed");
    expect(data[submit === "onDelete" ? "onRevoke" : "onDelete"]).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("blocks confirmation against a changed revision and freezes filters during a write", () => {
    const data = props();
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    open();
    fireEvent.click(button("Delete decision"));
    fireEvent.change(screen.getByLabelText("Reason for deletion"), { target: { value: "Duplicate" } });
    rerender(<DecisionLedgerPanel {...data} rows={[{ ...ruling, version: 4 }]} />);
    expect(screen.getByRole("alert")).toHaveTextContent("changed during review");
    expect(button("Confirm deletion")).toBeDisabled();
    expect(data.onDelete).not.toHaveBeenCalled();
    fireEvent.click(button("Cancel"));
    rerender(<DecisionLedgerPanel {...data} saving="revoke" />);
    expect(screen.getByRole("searchbox")).toBeDisabled();
    expect(button("Expired")).toBeDisabled();
    expect(button("Refresh decisions")).toHaveAttribute("aria-disabled", "true");
  });

  it("opens the granted claim controls and pins updates to the version under review", () => {
    const data = props({ canClaim: true, canRelease: true });
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    fireEvent.click(button("New decision"));
    fireEvent.change(screen.getByLabelText("Work ID"), { target: { value: "work_release" } });
    expect(button("Claim work as decider")).toBeEnabled();
    expect(button("Release claim")).toBeEnabled();
    expect(data.onClaim).not.toHaveBeenCalled();
    fireEvent.click(button("Cancel"));
    open();
    fireEvent.click(button("Update decision"));
    expect(screen.getByLabelText("Statement")).toHaveValue(ruling.statement);
    fireEvent.change(screen.getByLabelText("Statement"), { target: { value: "Invite only testers." } });
    fireEvent.click(button("Review decision"));
    expect(button("Confirm update")).toBeEnabled();
    rerender(<DecisionLedgerPanel {...data} rows={[{ ...ruling, version: 5 }]} />);
    expect(button("Confirm update")).toBeDisabled();
    expect(data.onUpdate).not.toHaveBeenCalled();
  });

  it("keeps a failed draft while access holds and removes it when access is withdrawn", async () => {
    const data = props({ onDelete: vi.fn().mockResolvedValue(false) });
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    open();
    fireEvent.click(button("Delete decision"));
    const reason = screen.getByLabelText("Reason for deletion");
    fireEvent.change(reason, { target: { value: "å".repeat(2049) } });
    expect(button("Confirm deletion")).toBeDisabled();
    fireEvent.change(reason, { target: { value: "Duplicate" } });
    await act(async () => { fireEvent.click(button("Confirm deletion")); });
    rerender(<DecisionLedgerPanel {...data} error="Please retry" />);
    expect(within(screen.getByRole("dialog")).getByRole("alert")).toHaveTextContent("Please retry");
    expect(reason).toHaveValue("Duplicate");
    rerender(<DecisionLedgerPanel {...data} rows={[]} canCreate={false} error="Access denied" />);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByText(ruling.statement)).toBeNull();
    expect(screen.getByRole("alert")).toHaveTextContent("Access denied");
  });

  it("creates a fresh decision only after review and exposes the actual receipt independently of the history filter", async () => {
    const source = {
      ...ruling, state: "deleted", affects: [ruling.work], exceptions: [],
      spent_at: "2026-11-11T04:29:00Z", spent_by: "Principal Sam", spent_action_id: "deploy-once",
      can_create: true, can_update: false, can_delete: false, can_revoke: false,
    };
    const data = props({ rows: [source], state: "deleted", canClaim: true });
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    open();
    expect(details()).toHaveTextContent("Principal Sam");
    expect(details()).toHaveTextContent("deploy-once");
    expect(details()).toHaveTextContent("Spent");
    fireEvent.click(button("Use as new decision"));
    expect(screen.getByRole("dialog")).toHaveTextContent("New decision from history");
    expect(screen.queryByRole("button", { name: "Claim work as decider" })).toBeNull();
    fireEvent.click(button("Review decision"));
    expect(data.onCreate).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(button("Confirm new decision")); });
    expect(data.onCreate).toHaveBeenCalledExactlyOnceWith({
      responsibility_id: source.responsibility, expected_version: source.version,
      scope: source.scope, question: source.question, verdict: source.verdict,
      statement: source.statement, reason: source.reason, exceptions: [],
    });
    expect(data.onUpdate).not.toHaveBeenCalled();
    expect(data.onClaim).not.toHaveBeenCalled();
    rerender(<DecisionLedgerPanel {...data} lastCreated={{ id: "ruling_fresh", version: 8 }} />);
    expect(screen.getByText(/Created decision ruling_fresh/)).toHaveTextContent("revision 8");
    fireEvent.click(button("Find decision"));
    expect(data.onFilter).toHaveBeenCalledExactlyOnceWith("ruling_fresh", "");
  });

  it("requires both creation grants for a historical source and prevents retargeting after review", () => {
    const source = { ...ruling, state: "spent", can_update: false, can_revoke: false, affects: [ruling.work], exceptions: [] };
    const data = props();
    const renderRow = (row: DecisionLedgerRow, enabled = true) => (
      <DecisionLedgerPanel {...data} rows={[row]} canCreate={enabled} />
    );
    const { rerender } = render(renderRow(source));
    const copy = () => screen.queryByRole("button", { name: "Use as new decision" });
    open();
    expect(copy()).toBeNull();
    const allowed = { ...source, can_create: true };
    rerender(renderRow(allowed, false));
    expect(copy()).toBeNull();
    rerender(renderRow({ ...allowed, state: "operative" }));
    expect(copy()).toBeNull();
    for (const state of ["retired", "revoked", "expired", "superseded", "deleted", "spent"]) {
      rerender(renderRow({ ...allowed, state }));
      expect(copy()).toBeEnabled();
    }
    fireEvent.click(button("Use as new decision"));
    fireEvent.click(button("Review decision"));
    expect(button("Confirm new decision")).toBeEnabled();
    for (const changed of [{ version: 7 }, { scope: ["different"] }, { work: "other" }, { can_create: false }]) {
      rerender(renderRow({ ...allowed, ...changed }));
      expect(button("Confirm new decision")).toBeDisabled();
    }
    expect(data.onCreate).not.toHaveBeenCalled();
  });

  it("can release a claim with no ability to create or edit decisions", async () => {
    const data = props({ canRelease: true, canManage: false, canCreate: false, onRelease: vi.fn().mockResolvedValue(9) });
    render(<DecisionLedgerPanel {...data} />);
    expect(screen.queryByRole("button", { name: "New decision" })).toBeNull();
    fireEvent.click(button("Release claim"));
    fireEvent.change(screen.getByLabelText("Work ID"), { target: { value: "work_release" } });
    fireEvent.change(screen.getByLabelText("Work revision"), { target: { value: "8" } });
    await act(async () => { fireEvent.click(button("Confirm release")); });
    expect(data.onRelease).toHaveBeenCalledExactlyOnceWith("work_release", 8);
    expect(screen.getByRole("dialog")).toHaveTextContent("Claim released");
    expect(data.onCreate).not.toHaveBeenCalled();
    expect(data.onClaim).not.toHaveBeenCalled();
  });

  it("downloads only a fresh projection and refuses stale, missing, or mismatched export reads", async () => {
    vi.useFakeTimers();
    const createObjectURL = vi.fn(() => "blob:decision");
    const revokeObjectURL = vi.fn();
    vi.stubGlobal("URL", class extends URL {
      static createObjectURL = createObjectURL;
      static revokeObjectURL = revokeObjectURL;
    });
    const downloads: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      downloads.push(this.download);
    });
    const fresh = { ...ruling, reason: undefined, can_update: false, can_revoke: false, can_delete: false };
    const onExport = vi.fn().mockResolvedValueOnce(null)
      .mockResolvedValueOnce({ ...fresh, version: 5 })
      .mockResolvedValueOnce({ ...fresh, responsibility: "resp_other" })
      .mockResolvedValueOnce(fresh);
    render(<DecisionLedgerPanel {...props({ onExport, canManage: false, canCreate: false })} />);
    open();
    for (let attempt = 0; attempt < 3; attempt++) {
      await act(async () => { fireEvent.click(button("Export decision")); });
      expect(downloads).toHaveLength(0);
      expect(screen.getByRole("alert")).toHaveTextContent("Couldn’t export");
    }
    await act(async () => { fireEvent.click(button("Export decision")); });
    expect(onExport).toHaveBeenCalledWith(ruling);
    expect(downloads).toEqual(["decision-ruling_beta.json"]);
    const bytes = new Blob([JSON.stringify(fresh, null, 2), "\n"]).size;
    expect(createObjectURL).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ size: bytes, type: "application/json;charset=utf-8" }));
    act(() => vi.runOnlyPendingTimers());
    expect(revokeObjectURL).toHaveBeenCalledExactlyOnceWith("blob:decision");
  });

  it("separates historical duration from the host terms reviewed for an update", async () => {
    const source = { ...ruling, duration: "once" as const, review_at: "2026-11-05T10:00:00Z" };
    const grant = {
      grant_revision: "current-grant", work: source.work, title: "Release", claim: "held_by_you" as const,
      scope: source.scope, subject: "topic release", revision: 12, duration: "standing" as const,
      responsibility: source.responsibility, responsibility_version: source.version,
    };
    const data = props({ rows: [source], grants: [grant] });
    render(<DecisionLedgerPanel {...data} />);
    open();
    expect(details()).toHaveTextContent("One-time");
    expect(details()).toHaveTextContent("Review date");
    fireEvent.click(button("Update decision"));
    fireEvent.change(screen.getByLabelText("Statement"), { target: { value: "Ship now." } });
    fireEvent.click(button("Review decision"));
    expect(screen.getByRole("region", { name: "Host grant" })).toHaveTextContent("Standing");
    expect(button("Confirm update")).toBeDisabled();
    fireEvent.click(screen.getByLabelText("I reviewed the subject and duration."));
    await act(async () => { fireEvent.click(button("Confirm update")); });
    expect(data.onUpdate).toHaveBeenCalledExactlyOnceWith(source, expect.objectContaining({ statement: "Ship now." }), grant);
  });
});

describe("Recording one-time use", () => {
  const approval = { ...ruling, duration: "once" as const, exceptions: [], can_spend: true };
  const grant = {
    grant_revision: "current-grant", work: ruling.work, title: "Release", claim: "held_by_you" as const,
    scope: ruling.scope, subject: "topic release", revision: 12, duration: "once" as const,
    responsibility: ruling.responsibility, responsibility_version: ruling.version,
  };

  it("offers use only for an approved, operative, unconditional one-time decision with current permission", () => {
    const data = props({ rows: [approval], grants: [grant] });
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    open();
    expect(button("Record use…")).toBeEnabled();
    for (const change of [{ state: "spent" }, { verdict: "rejected" }, { can_spend: false },
      { duration: "standing" as const }, { exceptions: ruling.exceptions }]) {
      rerender(<DecisionLedgerPanel {...data} rows={[{ ...approval, ...change }]} />);
      expect(screen.queryByRole("button", { name: "Record use…" })).toBeNull();
    }
    rerender(<DecisionLedgerPanel {...data} grants={[]} />);
    expect(screen.queryByRole("button", { name: "Record use…" })).toBeNull();
    rerender(<DecisionLedgerPanel {...data} canManage={false} />);
    expect(screen.queryByRole("button", { name: "Record use…" })).toBeNull();
  });

  it("reviews a stable action ID without running an action, and retries with the same ID", async () => {
    const data = props({ rows: [approval], grants: [grant],
      onSpend: vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true) });
    render(<DecisionLedgerPanel {...data} />);
    open();
    fireEvent.click(button("Record use…"));
    const input = screen.getByLabelText("Action ID");
    expect(input).toHaveFocus();
    for (const value of ["", " action", "action ", "op\u0007", "å".repeat(129)]) {
      fireEvent.change(input, { target: { value } });
      expect(button("Review use")).toBeDisabled();
    }
    fireEvent.change(input, { target: { value: "deploy-124" } });
    fireEvent.click(button("Review use"));
    expect(screen.getByRole("dialog")).toHaveTextContent("This records use only. It won’t run the action.");
    expect(screen.getByRole("dialog")).toHaveTextContent("deploy-124");
    expect(data.onSpend).not.toHaveBeenCalled();
    fireEvent.click(button("Back to edit"));
    expect(screen.getByLabelText("Action ID")).toHaveValue("deploy-124");
    fireEvent.click(button("Review use"));
    await act(async () => { fireEvent.click(button("Confirm use")); });
    expect(data.onSpend).toHaveBeenCalledExactlyOnceWith(approval, "deploy-124", grant);
    expect(screen.queryByRole("button", { name: "Back to edit" })).toBeNull();
    await act(async () => { fireEvent.click(button("Confirm use")); });
    expect(data.onSpend).toHaveBeenLastCalledWith(approval, "deploy-124", grant);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText(/Use recorded/)).toBeVisible();
    for (const call of [data.onClaim, data.onCreate, data.onUpdate, data.onDelete, data.onRevoke]) {
      expect(call).not.toHaveBeenCalled();
    }
  });

  it("blocks confirmation after a grant or decision revision changes", () => {
    const data = props({ rows: [approval], grants: [grant] });
    const { rerender } = render(<DecisionLedgerPanel {...data} />);
    open();
    fireEvent.click(button("Record use…"));
    fireEvent.change(screen.getByLabelText("Action ID"), { target: { value: "deploy-124" } });
    fireEvent.click(button("Review use"));
    rerender(<DecisionLedgerPanel {...data} grants={[{ ...grant, grant_revision: "new" }]} />);
    expect(button("Confirm use")).toBeDisabled();
    rerender(<DecisionLedgerPanel {...data} rows={[{ ...approval, version: 4 }]} />);
    expect(button("Confirm use")).toBeDisabled();
    fireEvent.click(button("Cancel"));
    expect(data.onSpend).not.toHaveBeenCalled();
  });
});
