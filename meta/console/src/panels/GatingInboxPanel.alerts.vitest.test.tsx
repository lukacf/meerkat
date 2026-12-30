import React from "react";
import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GatingInboxPanel } from "./GatingInboxPanel";
import { ALERT_DECISION_KIND, alertStandInHint, decisionCardsBesideAlerts, type DecisionCardView } from "./decision-cards";
import { normalizePendingApproval, type PendingApprovalSnapshot } from "../../../packages/console-core/src/pending-approvals";
import { normalizeQuestionSet, type QuestionSetSnapshot } from "../../../packages/console-core/src/pending-questions";
import { normalizeAlert, type AlertSnapshot } from "../../../packages/console-core/src/pending-alerts";

afterEach(cleanup);

const ALERT_ID = `decision:${"a".repeat(64)}`;
const OTHER_ALERT_ID = `decision:${"d".repeat(64)}`;
const SET_ID = `decision:${"e".repeat(64)}`;
const TEXT = "The nightly export failed twice.";
const alert = normalizeAlert({
  pending_id: ALERT_ID,
  origin: { identity: "identity:release-planner" },
  text: TEXT,
  created_at_ms: Date.now() - 60_000,
  deadline_at_ms: Date.now() + 3_600_000,
  subject_digest: `sha256:${"b".repeat(64)}`,
})!;
const questions = normalizeQuestionSet({
  pending_id: SET_ID,
  origin: { identity: "identity:release-planner" },
  title: "Release plan",
  questions: [{ id: "q1", prompt: "Which region goes first?", choices: [{ id: "eu", label: "Europe" }, { id: "us", label: "United States" }] }],
  subject_digest: `sha256:${"f".repeat(64)}`,
})!;
const request = normalizePendingApproval({ pending_id: "p1", action_id: "a1", action: "Deploy release", rationale: "Publish reviewed changes" })!;
const approvals = (requests = [request]): PendingApprovalSnapshot => ({ scopeKey: "scope", status: "ready", requests, decisions: {}, readOnly: false });
const alerts = (extra: Partial<AlertSnapshot> = {}): AlertSnapshot => ({
  scopeKey: "scope", status: "ready", alerts: [alert], closed: [], decisions: {}, notices: [], slots: { [ALERT_ID]: 1 }, readOnly: false, ...extra,
});
const sets = (): QuestionSetSnapshot => ({
  scopeKey: "scope", status: "ready", sets: [questions], closed: [], decisions: {}, notices: [], slots: { [SET_ID]: 1 }, readOnly: false,
});
const tabCount = (view: ReturnType<typeof render>) => view.getByTestId("gating-tab:pending").textContent?.replace(/\D/g, "");
const decisionOf = (decisionId: string, kind = ALERT_DECISION_KIND): DecisionCardView => (
  { decisionId, kind, phase: "open", rendering: "An alert.", statusOnly: false }
);

describe("GatingInboxPanel alerts", () => {
  it("jumps between busy queues without submitting, and preserves a reply while checking Audit", () => {
    const many = Array.from({ length: 20 }, (_, i) => ({ ...alert, pendingId: "a" + i }));
    const onDecide = vi.fn(), onAnswer = vi.fn(), onAcknowledge = vi.fn();
    const inbox = (snapshot: QuestionSetSnapshot) => (
      <GatingInboxPanel pending={[]} audit={[]} onDecide={onDecide} resource={approvals()}
        questions={{ snapshot, onAnswer, onDismiss: vi.fn() }}
        alerts={{ snapshot: alerts({ alerts: many }), onAcknowledge }} />
    );
    const view = render(inbox(sets()));
    const jump = (key: string) => fireEvent.click(view.getByTestId("gating-jump:" + key));
    const choice = () => within(view.getByTestId("question-set:" + SET_ID)).getByRole("radio", { name: "Europe" }) as HTMLInputElement;
    expect(tabCount(view)).toBe("22");
    jump("questions");
    expect(document.activeElement === view.getByTestId("question-set-list")).toBe(true);
    fireEvent.click(choice());
    jump("requests");
    expect(document.activeElement === view.getByRole("region", { name: "Approval requests" })).toBe(true);
    jump("alerts");
    expect(document.activeElement === view.getByTestId("alert-list")).toBe(true);
    expect(choice().checked).toBe(true);
    fireEvent.click(view.getByTestId("gating-tab:audit"));
    expect(view.queryByTestId("gating-jump:questions")).toBeNull();
    fireEvent.click(view.getByTestId("gating-tab:pending"));
    expect(choice().checked).toBe(true);
    // Closed requests are forgotten even if removed while browsing another tab.
    fireEvent.click(view.getByTestId("gating-tab:audit"));
    view.rerender(inbox({ ...sets(), sets: [], slots: {} }));
    view.rerender(inbox(sets()));
    fireEvent.click(view.getByTestId("gating-tab:pending"));
    expect(choice().checked).toBe(false);
    expect(onAnswer).not.toHaveBeenCalled();
    expect(onDecide).not.toHaveBeenCalled();
    expect(onAcknowledge).not.toHaveBeenCalled();
  });

  it("shows an alert first on Pending, above the question sets and the approvals, and counts it with what waits", () => {
    const onAcknowledge = vi.fn();
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals()}
        questions={{ snapshot: sets(), onAnswer: vi.fn(), onDismiss: vi.fn() }}
        alerts={{ snapshot: alerts(), onAcknowledge }} />,
    );
    const card = view.getByTestId(`alert:${ALERT_ID}`);
    const set = view.getByTestId(`question-set:${SET_ID}`);
    const approval = view.getByTestId("gating-pending:p1");
    expect(within(card).getByTestId(`alert-text:${ALERT_ID}`).textContent).toBe(TEXT);
    expect(view.getByTestId("alert-list").contains(card)).toBe(true);
    expect(card.compareDocumentPosition(set) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(set.compareDocumentPosition(approval) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The approval, the question set and the alert.
    expect(tabCount(view)).toBe("3");
    expect(view.getByTestId("gating-glance:waiting").textContent).toContain("3");
    expect(view.getByTestId("gating-glance:deadline").textContent).toContain("Agent alert");
    expect(view.getByTestId("gating-summary-alerts").textContent).toBe("1 alert");
    fireEvent.click(within(card).getByRole("button", { name: "Acknowledge" }));
    expect(onAcknowledge.mock.calls).toEqual([[ALERT_ID]]);
    // The other tabs list recorded approvals only.
    fireEvent.click(view.getByTestId("gating-tab:audit"));
    expect(view.queryByTestId(`alert:${ALERT_ID}`)).toBeNull();
  });

  it("keeps the alert in view when nothing else waits, in both forms of the inbox", () => {
    const withResource = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals([])} alerts={{ snapshot: alerts(), onAcknowledge: vi.fn() }} />,
    );
    expect(withResource.getByTestId(`alert:${ALERT_ID}`)).toBeTruthy();
    expect(withResource.getByText("No pending approvals.")).toBeTruthy();
    cleanup();
    const without = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} alerts={{ snapshot: alerts(), onAcknowledge: vi.fn() }} />,
    );
    expect(without.getByTestId(`alert:${ALERT_ID}`)).toBeTruthy();
    expect(without.getByText("No pending items.")).toBeTruthy();
  });

  it("shows a read-only caller the alert with nothing to send", () => {
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals([])} readOnly alerts={{ snapshot: alerts(), onAcknowledge: vi.fn() }} />,
    );
    const card = view.getByTestId(`alert:${ALERT_ID}`);
    expect(card.dataset.state).toBe("read_only");
    expect((within(card).getByRole("button", { name: "Acknowledge" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it.each(["unsupported", "forbidden", "loading"] as const)("shows nothing and counts nothing for a %s alert read", (status) => {
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals()}
        alerts={{ snapshot: alerts({ status, alerts: [], slots: {}, readOnly: true }), onAcknowledge: vi.fn() }} />,
    );
    expect(view.queryByTestId("alert-list")).toBeNull();
    expect(view.queryByText(/alert/i)).toBeNull();
    expect(view.getByTestId("gating-pending:p1")).toBeTruthy();
    expect(tabCount(view)).toBe("1");
  });

  it("does not count the alerts of a list that may be out of date, and keeps their cards", () => {
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals()} alerts={{ snapshot: alerts({ status: "stale" }), onAcknowledge: vi.fn() }} />,
    );
    expect(view.getByTestId(`alert:${ALERT_ID}`).dataset.state).toBe("stale");
    expect(view.getByTestId("gating-glance:deadline").textContent).toContain("None");
    expect(tabCount(view)).toBe("1");
    expect(view.queryByTestId("gating-summary-alerts")).toBeNull();
  });

  it("leaves one neutral line when an alert it showed is no longer listed", () => {
    const panel = (snapshot: AlertSnapshot) => (
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals()} alerts={{ snapshot, onAcknowledge: vi.fn() }} />
    );
    const view = render(panel(alerts()));
    expect(view.getByTestId(`alert:${ALERT_ID}`)).toBeTruthy();
    view.rerender(panel(alerts({ alerts: [], slots: {}, notices: [{ slot: 1, kind: "gone", atMs: 5 }] })));
    expect(view.queryByTestId(`alert:${ALERT_ID}`)).toBeNull();
    expect(view.getByTestId("alert-notice").textContent).toBe("This alert is no longer listed here.");
    expect(view.queryByText(TEXT)).toBeNull();
    expect(tabCount(view)).toBe("1");
  });

  it("shows an alert once on Pending: the card a person acknowledges, with no decision card for it beside", () => {
    const other = decisionOf(`decision:${"c".repeat(64)}`, "route.release");
    const panel = (snapshot?: AlertSnapshot) => (
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals([])} decisions={[decisionOf(ALERT_ID), other]}
        alerts={snapshot ? { snapshot, onAcknowledge: vi.fn() } : undefined} />
    );
    const view = render(panel(alerts()));
    expect(view.getByTestId(`alert:${ALERT_ID}`)).toBeTruthy();
    expect(view.queryByTestId(`decision-card:${ALERT_ID}`)).toBeNull();
    // A decision of another kind keeps its card.
    expect(view.getByTestId(`decision-card:${other.decisionId}`)).toBeTruthy();
    // While the alerts are read, or their list may be out of date, the
    // alert is the alert list's to show.
    for (const status of ["loading", "stale"] as const) {
      view.rerender(panel(alerts({ status })));
      expect(view.queryByTestId(`decision-card:${ALERT_ID}`), status).toBeNull();
    }
    // An alert this console acknowledged is the alert list's too: its
    // closed card, with no decision card beside it.
    view.rerender(panel(alerts({ alerts: [], closed: [{ alert, closedAtMs: Date.now() }], decisions: { [ALERT_ID]: { phase: "acknowledged" } } })));
    expect(view.getByTestId(`alert:${ALERT_ID}`).dataset.state).toBe("acknowledged");
    expect(view.queryByTestId(`decision-card:${ALERT_ID}`)).toBeNull();
    // Where the alerts are not read, the decision card is the one place
    // that shows the alert, and it says why it has no button.
    for (const status of ["unavailable", "forbidden", "unsupported"] as const) {
      view.rerender(panel(alerts({ status, alerts: [], slots: {} })));
      expect(view.getByTestId(`decision-card:${ALERT_ID}`).querySelector(".cc-decision__hint")?.textContent, status).toBe(alertStandInHint("not_read"));
    }
    view.rerender(panel());
    expect(view.getByTestId(`decision-card:${ALERT_ID}`).querySelector(".cc-decision__hint")?.textContent).toBe(alertStandInHint("not_read"));
  });

  it("keeps the decision card of an alert the alert list was read without, saying the list does not hold it", () => {
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} resource={approvals([])} decisions={[decisionOf(ALERT_ID), decisionOf(OTHER_ALERT_ID)]}
        alerts={{ snapshot: alerts(), onAcknowledge: vi.fn() }} />,
    );
    expect(view.getByTestId(`alert:${ALERT_ID}`)).toBeTruthy();
    expect(view.queryByTestId(`decision-card:${ALERT_ID}`)).toBeNull();
    const card = view.getByTestId(`decision-card:${OTHER_ALERT_ID}`);
    expect(card.querySelector(".cc-decision__hint")?.textContent).toBe(alertStandInHint("not_listed"));
    expect(card.textContent).not.toContain("Decide where it was presented.");
    expect(within(card).queryByRole("button", { name: "Acknowledge" })).toBeNull();
  });
});

describe("decisionCardsBesideAlerts", () => {
  it("leaves every card of another kind as it is, in every state of the alert read", () => {
    const cards = [decisionOf("d1", "route.release"), decisionOf("d2", "ask_user.questions"), decisionOf("d3", "identity.create")];
    for (const view of [undefined, alerts(), alerts({ status: "loading" }), alerts({ status: "unsupported", alerts: [] })]) {
      expect(decisionCardsBesideAlerts(cards, view)).toEqual(cards);
    }
  });

  it("holds an alert by its id alone: the open ones and the ones acknowledged here", () => {
    const cards = [decisionOf(ALERT_ID), decisionOf(OTHER_ALERT_ID)];
    expect(decisionCardsBesideAlerts(cards, alerts()).map((card) => card.decisionId)).toEqual([OTHER_ALERT_ID]);
    expect(decisionCardsBesideAlerts(cards, { status: "ready", alerts: [], closed: [{ alert: { pendingId: OTHER_ALERT_ID } }] }).map((card) => card.decisionId))
      .toEqual([ALERT_ID]);
    expect(decisionCardsBesideAlerts(cards, alerts({ status: "loading" }))).toEqual([]);
  });
});
