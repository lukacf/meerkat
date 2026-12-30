import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { DecisionLedgerRow } from "../lib/decision-ledger";
import { DecisionLedgerForm } from "./DecisionLedgerForm";

const row: DecisionLedgerRow = {
  id: "ruling-4", responsibility: "resp-A", version: 9, work: "work-A", proposal: "proposal-2",
  question: "Ship on Friday?", statement: "Ship after review.", verdict: "approved", state: "operative",
  reason: "Tests pass.", exceptions: [{ text: "Hold the migration.", work: "work-B" }],
  decider: "Alex", origin: "console", ruled_at: "2026-10-01T12:00:00Z",
  scope: ["release"], affects: ["work-A", "work-B"], can_update: true, can_delete: true, can_revoke: true,
};

function open(row: DecisionLedgerRow | null = null, copyFrom?: DecisionLedgerRow) {
  const props = {
    teamName: "Platform", row, copyFrom, error: null, blocked: false,
    canClaim: true, canRelease: true,
    onClaim: vi.fn(async () => 6), onRelease: vi.fn(async () => 7),
    onCreate: vi.fn(async () => true), onUpdate: vi.fn(async () => true), onClose: vi.fn(),
  };
  const view = render(<DecisionLedgerForm {...props} />);
  return { ...view, props };
}

const button = (name: string) => screen.getByRole("button", { name });
const click = (name: string) => fireEvent.click(button(name));
const fill = (name: string, value: string) => fireEvent.change(screen.getByLabelText(name), { target: { value } });

function completeDraft() {
  fill("Work ID", "work-A");
  fill("Scope", "release\ncode, review\nrelease");
  fill("Question", row.question);
  fill("Statement", row.statement);
  fill("Verdict", "approved");
}

describe("Decision ledger form", () => {
  it("reviews the exact work and topics, allows changes and only writes on explicit confirmation", async () => {
    const { props } = open();
    completeDraft();
    click("Add exception");
    expect(screen.getByLabelText("Exception 1")).toHaveFocus();
    fill("Exception 1", "Wait on QA.");
    fill("Affected work ID (optional)", "work-A");
    click("Review decision");
    expect(screen.getByRole("dialog", { name: "Review decision" })).toHaveTextContent("Platform");
    expect(screen.getByText("Wait on QA.")).toBeVisible();
    expect(props.onCreate).not.toHaveBeenCalled();
    click("Back to edit");
    expect(screen.getByLabelText("Statement")).toHaveValue(row.statement);
    fill("Reason (optional)", row.reason!);
    click("Review decision");
    click("Confirm creation");
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(props.onCreate).toHaveBeenCalledExactlyOnceWith({
      work_id: row.work, scope: ["release", "code, review"], question: row.question,
      verdict: "approved", statement: row.statement, reason: row.reason,
      exceptions: [{ text: "Wait on QA.", work: "work-A" }],
    });
    expect(props.onClaim).not.toHaveBeenCalled();
    expect(props.onRelease).not.toHaveBeenCalled();
  });

  it("focuses invalid fields, checks byte limits and rejects mismatched work before review", () => {
    open();
    click("Review decision");
    expect(screen.getByLabelText("Work ID")).toHaveFocus();
    expect(screen.getByLabelText("Verdict")).toHaveAccessibleDescription("Choose a verdict.");
    completeDraft();
    fill("Scope", "é".repeat(129));
    fill("Reason (optional)", "é".repeat(2049));
    click("Add exception");
    expect(screen.getByLabelText("Exception 1")).toHaveFocus();
    fill("Affected work ID (optional)", "unrelated");
    click("Review decision");
    expect(screen.getByLabelText("Scope")).toHaveFocus();
    expect(screen.getByLabelText("Reason (optional)")).toHaveAccessibleDescription(/4096 UTF-8 bytes/);
    expect(screen.getByLabelText("Exception 1")).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByLabelText("Affected work ID (optional)")).toHaveAttribute("aria-invalid", "true");
    expect(screen.queryByText("Confirm creation")).toBeNull();
  });

  it("sends only the chosen responsibility and its precise revision", async () => {
    const { props } = open();
    completeDraft();
    click("Responsibility");
    fill("Responsibility ID", "resp-1");
    fill("Revision", "9007199254740992");
    click("Review decision");
    expect(screen.getByLabelText("Revision")).toHaveFocus();
    fill("Revision", "12");
    click("Review decision");
    click("Confirm creation");
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(props.onCreate).toHaveBeenCalledExactlyOnceWith({
      responsibility_id: "resp-1", expected_version: 12, question: row.question,
      scope: ["release", "code, review"], verdict: row.verdict, statement: row.statement, exceptions: [],
    });
  });

  it("preserves the reviewed revision and makes removed exceptions and reason explicit", async () => {
    const { props } = open(row);
    expect(button("Review decision")).toBeDisabled();
    expect(screen.queryByLabelText("Question")).toBeNull();
    expect(screen.getByLabelText("Exception 1")).toHaveValue(row.exceptions[0].text);
    click("Remove exception 1");
    fill("Reason (optional)", "");
    fill("Verdict", "rejected");
    click("Review decision");
    expect(screen.getByText("Remove all previous exceptions")).toBeVisible();
    expect(screen.getByText("Remove previous reason")).toBeVisible();
    expect(screen.getByText(row.responsibility)).toBeVisible();
    expect(screen.getByText(row.id)).toBeVisible();
    click("Confirm update");
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(props.onUpdate).toHaveBeenCalledExactlyOnceWith(row, {
      verdict: "rejected", statement: row.statement, exceptions: [],
    });
    expect(props.onCreate).not.toHaveBeenCalled();
  });

  it("creates a separate decision on the pinned responsibility without copying authority or other affected work", async () => {
    const history = { ...row, state: "revoked", subject: "Build #124", can_create: true, can_update: false };
    const { props } = open(null, history);
    const dialog = screen.getByRole("dialog", { name: "New decision from history" });
    expect(dialog).toHaveTextContent("The gateway checks your current grant");
    expect(dialog).toHaveTextContent("Build #124");
    expect(dialog).toHaveTextContent("ruling-4");
    expect(screen.getByRole("status")).toHaveTextContent("affects only work-A");
    expect(screen.getByLabelText("Question")).toHaveValue(row.question);
    expect(screen.getByLabelText("Verdict")).toHaveValue(row.verdict);
    expect(screen.getByLabelText("Statement")).toHaveValue(row.statement);
    expect(screen.getByLabelText("Reason (optional)")).toHaveValue(row.reason);
    expect(screen.getByLabelText("Affected work ID (optional)")).toHaveValue("work-B");
    expect(screen.queryByLabelText("Responsibility ID")).toBeNull();
    expect(screen.queryByLabelText("Scope")).toBeNull();
    expect(screen.queryByText("Claim work as decider")).toBeNull();
    click("Review decision");
    expect(screen.getByLabelText("Affected work ID (optional)")).toHaveFocus();
    fill("Affected work ID (optional)", "work-A");
    fill("Question", "Ship on Monday?");
    fill("Verdict", "rejected");
    click("Review decision");
    expect(screen.getByText(row.responsibility)).toBeVisible();
    expect(screen.getByText(String(row.version))).toBeVisible();
    expect(props.onCreate).not.toHaveBeenCalled();
    click("Confirm new decision");
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(props.onCreate).toHaveBeenCalledExactlyOnceWith({
      responsibility_id: row.responsibility, expected_version: row.version, scope: row.scope,
      question: "Ship on Monday?", verdict: "rejected", statement: row.statement, reason: row.reason,
      exceptions: [{ text: "Hold the migration.", work: "work-A" }],
    });
    expect(props.onUpdate).not.toHaveBeenCalled();
    expect(props.onClaim).not.toHaveBeenCalled();
  });

  it("never substitutes a refreshed target for the source under review", () => {
    const history = { ...row, state: "deleted", can_create: true, affects: [row.work], exceptions: [] };
    const { props, rerender } = open(null, history);
    click("Review decision");
    rerender(<DecisionLedgerForm {...props} copyFrom={{ ...history, version: 10, work: "work-Z" }} />);
    expect(screen.getByRole("alert")).toHaveTextContent("changed");
    expect(screen.queryByText("work-Z")).toBeNull();
    expect(button("Confirm new decision")).toBeDisabled();
    expect(props.onCreate).not.toHaveBeenCalled();
  });

  it("prevents confirming a stale decision, and Escape dismisses without saving", () => {
    const { props, rerender } = open(row);
    fill("Statement", "Ship next month.");
    click("Review decision");
    rerender(<DecisionLedgerForm {...props} stale />);
    expect(screen.getByRole("alert")).toHaveTextContent("changed");
    expect(button("Confirm update")).toBeDisabled();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(props.onClose).toHaveBeenCalledOnce();
    expect(props.onUpdate).not.toHaveBeenCalled();
  });

  it("keeps a failed draft and retries the exact reviewed details without exposing thrown text", async () => {
    const { props } = open(row);
    props.onUpdate.mockRejectedValueOnce(new Error("private gateway text"));
    fill("Statement", "Hold until next month.");
    click("Review decision");
    click("Confirm update");
    expect(await screen.findByRole("alert")).toHaveTextContent("Couldn’t confirm");
    expect(screen.queryByText(/private gateway/)).toBeNull();
    expect(props.onClose).not.toHaveBeenCalled();
    click("Confirm update");
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(props.onUpdate.mock.calls[0]).toEqual(props.onUpdate.mock.calls[1]);
  });

  it("confirms claims and releases independently and keeps the draft and returned work revision", async () => {
    const { props } = open();
    completeDraft();
    click("Claim work as decider");
    expect(props.onClaim).not.toHaveBeenCalled();
    expect(screen.getByText(row.work)).toBeVisible();
    fill("Work revision", "5");
    fill("Lease in seconds", "0");
    click("Confirm claim");
    expect(screen.getByLabelText("Lease in seconds")).toHaveFocus();
    fill("Lease in seconds", "120");
    click("Confirm claim");
    expect(await screen.findByRole("status")).toHaveTextContent("Claimed work-A as decider for 120 seconds");
    expect(props.onClaim).toHaveBeenCalledExactlyOnceWith("work-A", 5, 120);
    expect(screen.getByLabelText("Statement")).toHaveValue(row.statement);
    click("Release claim");
    expect(props.onRelease).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Work revision")).toHaveValue("6");
    click("Confirm release");
    expect(await screen.findByRole("status")).toHaveTextContent("Released the claim on work-A");
    expect(props.onRelease).toHaveBeenCalledExactlyOnceWith("work-A", 6);
    expect(props.onCreate).not.toHaveBeenCalled();
  });

  it("cancels a claim without discarding the draft and never reuses a different item’s revision", () => {
    const { props } = open();
    completeDraft();
    click("Claim work as decider");
    fill("Work revision", "5");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(props.onClaim).not.toHaveBeenCalled();
    expect(props.onClose).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Question")).toHaveValue(row.question);
    fill("Work ID", "work-B");
    click("Claim work as decider");
    expect(screen.getByLabelText("Work revision")).toHaveValue("");
    click("Confirm claim");
    expect(screen.getByLabelText("Work revision")).toHaveFocus();
    expect(props.onClaim).not.toHaveBeenCalled();
  });

  it("rechecks the claim grant at confirmation", () => {
    const { props, rerender } = open();
    fill("Work ID", "work-A");
    click("Release claim");
    fill("Work revision", "5");
    rerender(<DecisionLedgerForm {...props} canRelease={false} />);
    expect(button("Confirm release")).toBeDisabled();
    click("Confirm release");
    expect(props.onRelease).not.toHaveBeenCalled();
  });

  it("allows release without exposing any decision or claim creation controls", async () => {
    const onRelease = vi.fn(async () => 7);
    const onClose = vi.fn();
    render(<DecisionLedgerForm releaseOnly row={null} teamName="Platform" canClaim={false} canRelease
      blocked={false} error={null} onClaim={vi.fn()} onRelease={onRelease}
      onCreate={vi.fn()} onUpdate={vi.fn()} onClose={onClose} />);
    expect(screen.getByRole("dialog", { name: "Release claim" })).toBeVisible();
    expect(screen.queryByText("Review decision")).toBeNull();
    expect(screen.queryByText("Claim work as decider")).toBeNull();
    expect(screen.queryByLabelText("Question")).toBeNull();
    click("Confirm release");
    expect(screen.getByLabelText("Work ID")).toHaveFocus();
    fill("Work ID", "work-A");
    fill("Work revision", "6");
    click("Confirm release");
    expect(await screen.findByRole("status")).toHaveTextContent("Released the claim on work-A. Work revision 7.");
    expect(onRelease).toHaveBeenCalledExactlyOnceWith("work-A", 6);
    expect(screen.queryByText("Review decision")).toBeNull();
    click("Close");
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("hides unavailable claim controls and prevents a second write or dismissal while saving", async () => {
    const { props, rerender } = open();
    rerender(<DecisionLedgerForm {...props} canClaim={false} canRelease={false} />);
    expect(screen.queryByText("Claim work as decider")).toBeNull();
    expect(screen.queryByText("Release claim")).toBeNull();
    completeDraft();
    click("Review decision");
    let finish!: (saved: boolean) => void;
    props.onCreate.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    click("Confirm creation");
    expect(button("Saving…")).toBeDisabled();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(props.onClose).not.toHaveBeenCalled();
    finish(true);
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
  });
});

describe("Decision host terms", () => {
  const grant = {
    work: row.work, title: "Ship desktop", revision: 5, claim: "available" as const, scope: row.scope,
    subject: "topic:release", duration: "once" as const, review_at: "2099-03-04T23:20:00Z",
    expires_at: "2099-03-04T23:20:00Z", grant_revision: "revision-1",
  };
  const existing = { ...grant, responsibility: row.responsibility, responsibility_version: row.version };
  const picker = "Authorized work and scope";
  const ack = "I reviewed the subject and duration.";

  it("offers work without selecting or claiming it, then requires a separate review of its current terms", async () => {
    const { props, rerender } = open();
    rerender(<DecisionLedgerForm {...props} grants={[grant]} />);
    expect(screen.getByLabelText("Work ID")).toHaveValue("");
    fill(picker, "0");
    expect(screen.getByLabelText("Work ID")).toHaveValue(row.work);
    expect(screen.getByLabelText("Scope")).toHaveValue("release");
    expect(screen.getByText("One-time")).toBeVisible();
    expect(button("Release claim")).toBeDisabled();
    expect(screen.getByText("Review date")).toBeVisible();
    expect(button("Review decision")).toBeDisabled();
    expect(props.onClaim).not.toHaveBeenCalled();
    click("Claim work as decider");
    expect(screen.getByLabelText("Work revision")).toHaveValue("5");
    click("Confirm claim");
    await screen.findByText(/Claimed work-A as decider/);
    const claimed = { ...grant, revision: 6, claim: "held_by_you" as const };
    rerender(<DecisionLedgerForm {...props} grants={[claimed]} />);
    expect(button("Release claim")).toBeEnabled();
    fill("Question", row.question);
    fill("Statement", row.statement);
    fill("Verdict", "approved");
    click("Review decision");
    expect(screen.getByText(grant.subject)).toBeVisible();
    expect(button("Confirm creation")).toBeDisabled();
    fireEvent.click(screen.getByLabelText(ack));
    click("Back to edit");
    click("Review decision");
    expect(button("Confirm creation")).toBeDisabled();
    fireEvent.click(screen.getByLabelText(ack));
    click("Confirm creation");
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(props.onCreate).toHaveBeenCalledExactlyOnceWith({
      work_id: row.work, scope: row.scope, question: row.question, exceptions: [],
      statement: row.statement, verdict: row.verdict,
    }, claimed);
  });

  it("prefills only an explicitly chosen existing responsibility and rejects mismatched scopes", () => {
    const { props, rerender } = open();
    rerender(<DecisionLedgerForm {...props} grants={[existing]} />);
    fill(picker, "0");
    expect(screen.getByLabelText("Responsibility ID")).toHaveValue(row.responsibility);
    expect(screen.getByLabelText("Revision")).toHaveValue(String(row.version));
    expect(screen.queryByLabelText("Work ID")).toBeNull();
    fill("Scope", "release\nother");
    expect(screen.getByRole("alert")).toHaveTextContent("No current grant");
    expect(button("Review decision")).toBeDisabled();
    expect(props.onClaim).not.toHaveBeenCalled();
  });

  it.each(["update", "copy"])("checks current terms for %s and refuses grant replacement during review", action => {
    const updating = action === "update";
    const history = { ...row, state: "spent", can_create: true, exceptions: [] };
    const { props, rerender } = open(updating ? row : null, updating ? undefined : history);
    rerender(<DecisionLedgerForm {...props} grants={[existing]} />);
    fill("Statement", "Updated statement");
    click("Review decision");
    const confirm = updating ? "Confirm update" : "Confirm new decision";
    expect(button(confirm)).toBeDisabled();
    fireEvent.click(screen.getByLabelText(ack));
    expect(button(confirm)).toBeEnabled();
    const changed = { ...existing, duration: "standing" as const, grant_revision: "revision-2" };
    rerender(<DecisionLedgerForm {...props} grants={[changed]} />);
    expect(button(confirm)).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent("grant changed");
    click("Back to edit");
    expect(screen.getByText("Standing")).toBeVisible();
    expect(props.onUpdate).not.toHaveBeenCalled();
    expect(props.onCreate).not.toHaveBeenCalled();
  });
});
