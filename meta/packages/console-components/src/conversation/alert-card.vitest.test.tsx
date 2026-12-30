import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentDirectoryProvider } from "../panel-kit";
import { createAgentDirectory } from "../panel-kit/agents";
import {
  ALERT_READ_LIMITS,
  ALERT_REFUSAL_WORDS,
  normalizeAlert,
  type Alert,
  type AlertDecisionState,
  type AlertSnapshot,
} from "../../../console-core/src/pending-alerts";
import { normalizeQuestionSet, type QuestionSetSnapshot } from "../../../console-core/src/pending-questions";
import { ApprovalAttention } from "./approval-card";
import { AlertCard, AlertList, AlertsProvider, type AlertCardProps } from "./alert-card";
import { ConversationApprovals } from "./conversation-approvals";
import { ConversationPane } from "./conversation-pane";
import { groupConversationTimelineEntries, type ConversationTimelineEntry } from "@console-core";
import { QuestionSetsProvider } from "./question-set-card";

afterEach(cleanup);

const PENDING_ID = `decision:${"a".repeat(64)}`;
const OTHER_ID = `decision:${"c".repeat(64)}`;
const DIGEST = `sha256:${"b".repeat(64)}`;
const IDENTITY = "identity:release-planner";
const TEXT = "The nightly export failed twice.\nPlease look before nine.";
const wire = (extra: Record<string, unknown> = {}) => ({
  pending_id: PENDING_ID,
  origin: { identity: IDENTITY },
  text: TEXT,
  created_at_ms: Date.now() - 5 * 60_000,
  deadline_at_ms: Date.now() + 55 * 60_000,
  subject_digest: DIGEST,
  ...extra,
});
const alertOf = (extra: Record<string, unknown> = {}): Alert => normalizeAlert(wire(extra))!;
const directory = createAgentDirectory([{ id: IDENTITY, label: "Release Planner" }]);

function show(props: Partial<AlertCardProps> = {}) {
  const onAcknowledge = vi.fn();
  const view = render(
    <AgentDirectoryProvider directory={directory}>
      <AlertCard alert={alertOf()} resourceStatus="ready" onAcknowledge={onAcknowledge} {...props} />
    </AgentDirectoryProvider>,
  );
  const card = view.getByTestId(`alert:${PENDING_ID}`);
  return { view, card, onAcknowledge };
}
const button = (view: ReturnType<typeof render>) => view.getByRole("button", { name: "Acknowledge" }) as HTMLButtonElement;
const sentence = (view: ReturnType<typeof render>) => view.getByTestId(`alert-sentence:${PENDING_ID}`).textContent ?? "";
/** What a person reads on the card with its Technical details closed. */
function visibleText(card: HTMLElement): string {
  const copy = card.cloneNode(true) as HTMLElement;
  copy.querySelectorAll("details").forEach((details) => details.remove());
  return copy.textContent ?? "";
}
const snapshotOf = (patch: Partial<AlertSnapshot> = {}): AlertSnapshot => ({
  scopeKey: "scope", status: "ready", alerts: [alertOf()], closed: [], decisions: {}, notices: [], slots: { [PENDING_ID]: 1 }, readOnly: false, ...patch,
});
function list(snapshot: AlertSnapshot, props: { readOnly?: boolean; onRefresh?(): void } = {}) {
  const onAcknowledge = vi.fn(), onContent = vi.fn();
  const view = render(
    <AgentDirectoryProvider directory={directory}>
      <AlertList view={{ snapshot, onAcknowledge, onRefresh: props.onRefresh }} readOnly={props.readOnly} testId="alert-list" className="alerts" onContent={onContent} />
    </AgentDirectoryProvider>,
  );
  return { view, onAcknowledge, onContent };
}

describe("AlertCard", () => {
  it("shows an open alert: who raised it, its words with their line break, the deadline, and what acknowledging tells the agent", () => {
    const { view, card } = show();
    expect(card.dataset.state).toBe("pending");
    expect(card.classList.contains("cc-approval")).toBe(true);
    expect(view.getByText("Alert from Release Planner").classList.contains("cc-approval__title")).toBe(true);
    expect(view.getByTestId(`alert-raised:${PENDING_ID}`).textContent).toContain("Raised by Release Planner");
    expect(view.getByRole("status").textContent).toBe("Needs acknowledgement");
    expect(view.getByTestId(`alert-text:${PENDING_ID}`).textContent).toBe(TEXT);
    expect(view.getByTestId(`alert-deadline:${PENDING_ID}`).textContent).toMatch(/^in \d+m/);
    const hint = sentence(view);
    expect(hint.startsWith("Read the alert, then acknowledge it. Release Planner is told that it was acknowledged and when, not by whom. If nobody acknowledges it by ")).toBe(true);
    expect(hint.endsWith(", Release Planner is told that the alert timed out.")).toBe(true);
    expect(button(view).disabled).toBe(false);
    cleanup();
    const undated = show({ alert: alertOf({ deadline_at_ms: undefined }) });
    expect(sentence(undated.view)).toBe("Read the alert, then acknowledge it. Release Planner is told that it was acknowledged and when, not by whom.");
    expect(undated.view.queryByTestId(`alert-deadline:${PENDING_ID}`)).toBeNull();
  });

  it("has one action, Acknowledge, which names the alert by its id; nothing dismisses or rejects it", () => {
    const { view, card, onAcknowledge } = show();
    const buttons = Array.from(card.querySelectorAll("button")).map((element) => element.textContent);
    expect(buttons).toEqual(["Acknowledge"]);
    fireEvent.click(button(view));
    expect(onAcknowledge.mock.calls).toEqual([[PENDING_ID]]);
  });

  it("shows the alert's words as text, never as markup", () => {
    const { view, card } = show({ alert: alertOf({ text: "<img src=x onerror=alert(1)> <b>now</b>" }) });
    expect(view.getByTestId(`alert-text:${PENDING_ID}`).textContent).toBe("<img src=x onerror=alert(1)> <b>now</b>");
    expect(card.querySelector("img")).toBeNull();
    expect(card.querySelector("b")).toBeNull();
  });

  it("shows no id, digest or agent key outside the Technical details", () => {
    const { card } = show();
    const read = visibleText(card);
    for (const word of [PENDING_ID, DIGEST, IDENTITY]) expect(read.includes(word)).toBe(false);
    expect(card.querySelector("details")?.textContent).toContain(PENDING_ID);
  });

  it("says what is happening while the acknowledgement is on its way, and takes no second press", () => {
    const { view, card } = show({ decision: { phase: "submitting" } });
    expect(card.dataset.state).toBe("submitting");
    expect(sentence(view)).toBe("Telling Release Planner that the alert was acknowledged.");
    expect(button(view).disabled).toBe(true);
  });

  it("shows an acknowledged alert with the gateway's time and no button, and still says the agent is not told by whom", () => {
    const decision: AlertDecisionState = { phase: "acknowledged", decidedAtMs: Date.now() };
    const { view, card } = show({ closed: true, decision });
    expect(card.dataset.state).toBe("acknowledged");
    expect(view.getByRole("status").textContent).toBe("Acknowledged");
    expect(view.queryByRole("button", { name: "Acknowledge" })).toBeNull();
    expect(sentence(view)).toMatch(/^You acknowledged this alert at .+\. Release Planner is told that it was acknowledged and when, not by whom\.$/);
    expect(view.queryByTestId(`alert-deadline:${PENDING_ID}`)).toBeNull();
  });

  it("says the send is not confirmed after an uncertain one, and lets the person acknowledge again", () => {
    const { view, card } = show({ decision: { phase: "failed", error: "network down" } });
    expect(card.dataset.state).toBe("failed");
    expect(sentence(view)).toBe("The Console could not confirm that your acknowledgement arrived. If this alert is still listed after the next refresh, acknowledge it again.");
    expect(button(view).disabled).toBe(false);
  });

  it("offers no button in Not confirmed while the list is out of date: nothing is sent on such a list", () => {
    // The read after the lost answer failed too, or no list was read for a
    // while: the card still says that the acknowledgement is not confirmed,
    // and it offers nothing whose press would do nothing.
    for (const readFailed of [true, false]) {
      const { view, card } = show({ decision: { phase: "failed", error: "network down" }, resourceStatus: "stale", readFailed });
      expect(card.dataset.state).toBe("failed");
      expect(view.getByRole("status").textContent).toBe("Not confirmed");
      expect(sentence(view)).toBe("The Console could not confirm that your acknowledgement arrived. If this alert is still listed after the next refresh, acknowledge it again.");
      expect(button(view).disabled).toBe(true);
      cleanup();
    }
  });

  it("shows the gateway's refusal in the alert's words, with the gateway's own sentence behind Details", () => {
    const refusal = { kind: "not_accepted" as const, words: ALERT_REFUSAL_WORDS.not_accepted, detail: "gating decision failed" };
    const { view, card } = show({ decision: { phase: "refused", refusal, error: refusal.words } });
    expect(card.dataset.state).toBe("refused");
    expect(view.getByRole("status").textContent).toBe("Not accepted");
    expect(sentence(view)).toBe(ALERT_REFUSAL_WORDS.not_accepted);
    expect(view.getByTestId(`alert-refusal:${PENDING_ID}`).textContent).toContain("gating decision failed");
    expect(button(view).disabled).toBe(false);
  });

  it("is read-only for a caller who cannot acknowledge, and says what would let them", () => {
    for (const [reason, chip, words] of [
      ["sign_in", "Sign in to acknowledge", "Sign in as yourself to acknowledge. Only a signed-in person can acknowledge an agent's alert."],
      ["no_permission", "No permission", "You no longer have permission to acknowledge alerts here. Ask an administrator for the permission to decide."],
      [undefined, "Read only", "You can read this alert but not acknowledge it: your access to this Console is read-only."],
    ] as const) {
      const { view, card } = show({ readOnly: true, readOnlyReason: reason });
      expect(card.dataset.state).toBe("read_only");
      expect(view.getByRole("status").textContent).toBe(chip);
      expect(sentence(view)).toBe(words);
      expect(button(view).disabled).toBe(true);
      expect(view.getByTestId(`alert-text:${PENDING_ID}`).textContent).toBe(TEXT);
      cleanup();
    }
  });

  it("cannot be acknowledged when its text is shown cut: nobody says they read what the card did not show", () => {
    const { view, card } = show({ alert: alertOf({ text: "x".repeat(ALERT_READ_LIMITS.text + 1) }) });
    expect(card.dataset.state).toBe("read_only");
    expect(button(view).disabled).toBe(true);
    expect(view.getByTestId(`alert-more:${PENDING_ID}`).textContent).toBe("The text is too long and is shown shortened.");
    expect(sentence(view)).toBe("This alert is longer than the Console shows, so it cannot be acknowledged here. Reply to Release Planner in its chat instead.");
  });

  it("takes no acknowledgement while the list may be out of date", () => {
    const { view, card } = show({ resourceStatus: "stale" });
    expect(card.dataset.state).toBe("stale");
    expect(button(view).disabled).toBe(true);
    expect(sentence(view)).toBe("The Console has not read the alerts for a while, so this card may be out of date. It is reading them again; you can acknowledge the alert once it has.");
    cleanup();
    const failed = show({ resourceStatus: "stale", readFailed: true });
    expect(sentence(failed.view)).toBe("The Console could not read the alerts again just now, so this card may be out of date. It keeps trying; you can acknowledge the alert once it has read them.");
  });

  it("keeps the gateway's deadline as a time once this clock is past it, and promises no timeout of its own", () => {
    const { view, card } = show({ alert: alertOf({ deadline_at_ms: Date.now() - 60_000 }) });
    expect(card.dataset.state).toBe("pending");
    expect(view.getByTestId(`alert-deadline:${PENDING_ID}`).textContent).toMatch(/^Acknowledge by /);
    expect(sentence(view)).toBe("Read the alert, then acknowledge it. Release Planner is told that it was acknowledged and when, not by whom.");
    expect(button(view).disabled).toBe(false);
  });
});

describe("AlertList", () => {
  it("leaves a notice only for a card on a page this list showed", () => {
    const alerts = Array.from({ length: 10 }, (_, i) => alertOf({ pending_id: "alert-" + i }));
    const feed = (remaining: typeof alerts, slot?: number) => (
      <AlertList view={{ snapshot: snapshotOf({
        alerts: remaining, slots: Object.fromEntries(remaining.map((item, i) => [item.pendingId, i + 1])),
        notices: slot ? [{ slot, kind: "gone", atMs: Date.now() }] : [],
      }), onAcknowledge: vi.fn() }} />
    );
    const view = render(feed(alerts));
    view.rerender(feed(alerts.slice(0, 9), 10));
    expect(view.queryByTestId("alert-notice")).toBeNull();
    fireEvent.click(view.getByLabelText("Next alerts"));
    expect(view.getByTestId("alert:alert-8")).toBeTruthy();
    fireEvent.click(view.getByLabelText("Previous alerts"));
    view.rerender(feed(alerts.slice(0, 8), 9));
    expect(view.getByTestId("alert-notice").textContent).toBe("This alert is no longer listed here.");
  });

  it("pages a large feed and acknowledges only the selected search result", () => {
    const alerts = Array.from({ length: 520 }, (_, i) => alertOf({
      pending_id: "alert-" + i, text: "Check the report " + (i + 1),
    }));
    const { view, onAcknowledge } = list(snapshotOf({ alerts }));
    const feed = view.getByTestId("alert-list");
    expect(feed.querySelectorAll("article").length).toBe(6);
    fireEvent.change(view.getByLabelText("Select range of alerts"), { target: { value: "86" } });
    expect(feed.querySelectorAll("article").length).toBe(4);
    const search = view.getByLabelText("Search alerts");
    fireEvent.change(search, { target: { value: "planner 520" } });
    expect(feed.querySelectorAll("article").length).toBe(1);
    expect(onAcknowledge).not.toHaveBeenCalled();
    fireEvent.click(view.getByTestId("alert-acknowledge:alert-519"));
    expect(onAcknowledge.mock.calls).toEqual([["alert-519"]]);
  });

  it("shows one card per open alert and then the ones acknowledged here, and tells its host that it shows something", () => {
    const second = normalizeAlert({ ...wire(), pending_id: OTHER_ID, text: "Disk is nearly full." })!;
    const { view, onAcknowledge, onContent } = list(snapshotOf({
      alerts: [alertOf()],
      closed: [{ alert: second, closedAtMs: Date.now() }],
      decisions: { [OTHER_ID]: { phase: "acknowledged", decidedAtMs: Date.now() } },
      slots: { [PENDING_ID]: 1, [OTHER_ID]: 2 },
    }));
    const cards = Array.from(view.getByTestId("alert-list").querySelectorAll("article")).map((card) => card.dataset.state);
    expect(cards).toEqual(["pending", "acknowledged"]);
    expect(onContent.mock.calls).toEqual([[true]]);
    fireEvent.click(view.getByTestId(`alert-acknowledge:${PENDING_ID}`));
    expect(onAcknowledge.mock.calls).toEqual([[PENDING_ID]]);
  });

  it("shows nothing for an empty list, a gateway without alerts and a denied read", () => {
    for (const patch of [{ alerts: [] }, { alerts: [], status: "unsupported" as const }, { alerts: [], status: "forbidden" as const }, { alerts: [], status: "loading" as const }]) {
      const { view, onContent } = list(snapshotOf({ ...patch, slots: {} }));
      expect(view.queryByTestId("alert-list")).toBeNull();
      expect(onContent.mock.calls).toEqual([[false]]);
      cleanup();
    }
  });

  it("is read-only where its host is, whatever the snapshot says", () => {
    const { view } = list(snapshotOf(), { readOnly: true });
    expect((view.getByTestId(`alert-acknowledge:${PENDING_ID}`) as HTMLButtonElement).disabled).toBe(true);
    expect(view.getByRole("status").textContent).toBe("Read only");
  });

  it("leaves one neutral line where a card it showed was, which names nothing of the alert", () => {
    const { view } = list(snapshotOf());
    view.rerender(
      <AgentDirectoryProvider directory={directory}>
        <AlertList view={{ snapshot: snapshotOf({ alerts: [], slots: {}, notices: [{ slot: 1, kind: "gone", atMs: Date.now() }] }), onAcknowledge: vi.fn() }} testId="alert-list" />
      </AgentDirectoryProvider>,
    );
    const line = view.getByTestId("alert-notice");
    expect(line.textContent).toBe("This alert is no longer listed here.");
    expect(view.queryByTestId(`alert:${PENDING_ID}`)).toBeNull();
    expect(view.getByTestId("alert-list").textContent).not.toContain("nightly export");
  });

  it("shows no line for a card it never showed", () => {
    const { view } = list(snapshotOf({ alerts: [], slots: {}, notices: [{ slot: 7, kind: "gone", atMs: Date.now() }] }));
    expect(view.queryByTestId("alert-notice")).toBeNull();
    expect(view.queryByTestId("alert-list")).toBeNull();
  });

  it("says once that the first read failed, with a way to try again", () => {
    const onRefresh = vi.fn();
    const { view } = list(snapshotOf({ alerts: [], slots: {}, status: "unavailable", error: "gateway timeout" }), { onRefresh });
    expect(view.getByTestId("alert-unavailable").textContent).toContain("The alerts agents raised could not be loaded.");
    fireEvent.click(view.getByRole("button", { name: "Try again" }));
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });
});

describe("an alert in its raising agent's conversation", () => {
  const otherAgent = normalizeAlert({ ...wire(), pending_id: OTHER_ID, origin: { identity: "identity:watcher" }, text: "Disk is nearly full." })!;
  const both = snapshotOf({ alerts: [alertOf(), otherAgent], slots: { [PENDING_ID]: 1, [OTHER_ID]: 2 } });
  function conversation(snapshot: AlertSnapshot | undefined, identity: string | undefined, interactionIds?: readonly string[]) {
    const onAcknowledge = vi.fn();
    const view = render(
      <AgentDirectoryProvider directory={directory}>
        <AlertsProvider value={snapshot ? { snapshot, onAcknowledge } : undefined}>
          <ConversationApprovals approvalIdentity={identity} interactionIds={interactionIds} />
        </AlertsProvider>
      </AgentDirectoryProvider>,
    );
    return { view, onAcknowledge };
  }

  it("shows the card the inbox shows, for the alerts that agent raised and no other's, and acknowledges from there", () => {
    const { view, onAcknowledge } = conversation(both, IDENTITY);
    expect(view.getByTestId(`alert:${PENDING_ID}`).dataset.state).toBe("pending");
    expect(view.getByTestId(`alert-text:${PENDING_ID}`).textContent).toBe(TEXT);
    expect(view.queryByTestId(`alert:${OTHER_ID}`)).toBeNull();
    fireEvent.click(view.getByTestId(`alert-acknowledge:${PENDING_ID}`));
    expect(onAcknowledge.mock.calls).toEqual([[PENDING_ID]]);
  });

  it("shows it once per conversation, not beside each turn", () => {
    const { view } = conversation(both, IDENTITY, ["interaction-1"]);
    expect(view.queryByTestId(`alert:${PENDING_ID}`)).toBeNull();
  });

  it("keeps acknowledged alerts out of the conversation's pending list", () => {
    const { view } = conversation(snapshotOf({
      alerts: [], closed: [{ alert: alertOf(), closedAtMs: Date.now() }], decisions: { [PENDING_ID]: { phase: "acknowledged", decidedAtMs: Date.now() } },
    }), IDENTITY);
    expect(view.queryByTestId(`alert:${PENDING_ID}`)).toBeNull();
    expect(view.queryByRole("region", { name: "Alerts" })).toBeNull();
  });

  it("shows nothing without the provider's alerts, without an agent, and for an agent that raised none", () => {
    for (const [snapshot, identity] of [[undefined, IDENTITY], [both, undefined], [both, "identity:nobody"]] as const) {
      const { view } = conversation(snapshot, identity);
      expect(view.queryByTestId(`alert:${PENDING_ID}`)).toBeNull();
      expect(view.queryByTestId(`alert:${OTHER_ID}`)).toBeNull();
      cleanup();
    }
  });

  it("stands above the agent's question sets", () => {
    const set = normalizeQuestionSet({
      pending_id: `decision:${"e".repeat(64)}`, origin: { identity: IDENTITY }, subject_digest: `sha256:${"f".repeat(64)}`,
      questions: [{ id: "q1", prompt: "Proceed?", choices: [{ id: "y", label: "Yes" }, { id: "n", label: "No" }] }],
    })!;
    const sets: QuestionSetSnapshot = {
      scopeKey: "scope", status: "ready", sets: [set], closed: [], decisions: {}, notices: [], slots: { [set.pendingId]: 1 }, readOnly: false,
    };
    const view = render(
      <AgentDirectoryProvider directory={directory}>
        <QuestionSetsProvider value={{ snapshot: sets, onAnswer: vi.fn(), onDismiss: vi.fn() }}>
          <AlertsProvider value={{ snapshot: snapshotOf(), onAcknowledge: vi.fn() }}>
            <ConversationApprovals approvalIdentity={IDENTITY} />
          </AlertsProvider>
        </QuestionSetsProvider>
      </AgentDirectoryProvider>,
    );
    const card = view.getByTestId(`alert:${PENDING_ID}`);
    const questions = view.getByTestId(`question-set:${set.pendingId}`);
    expect(card.compareDocumentPosition(questions) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});

describe("confirmed alerts in the shared conversation pane", () => {
  const closed = snapshotOf({
    alerts: [], closed: [{ alert: alertOf(), closedAtMs: 900 }],
    decisions: { [PENDING_ID]: { phase: "acknowledged", decidedAtMs: 200 } },
  });
  const message = (id: string, time?: number, user = false): ConversationTimelineEntry => ({
    id, kind: "message", variant: "plain", text: id,
    identity: user ? { id: "operator", label: "You", role: "user" } : { id: IDENTITY, label: "Release Planner", role: "assistant" },
    createdAt: time === undefined ? undefined : new Date(time).toISOString(),
  });
  const pane = (entries: ConversationTimelineEntry[], snapshot = closed, maxGroups?: number, identity = IDENTITY) => (
    <AgentDirectoryProvider directory={directory}>
      <AlertsProvider value={{ snapshot, onAcknowledge: vi.fn() }}>
        <ConversationPane approvalIdentity={identity} maxGroups={maxGroups} showTurnRail={false} viewState={{
          conversationId: "release", entries, groups: groupConversationTimelineEntries(entries),
          emptyState: { title: "New conversation", subtitle: "Start a chat." }, turnDiff: null,
        }} />
      </AlertsProvider>
    </AgentDirectoryProvider>
  );
  const receipt = `alert-receipt:${PENDING_ID}`;
  const before = (a: Element, b: Element) => expect(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

  it("keeps a confirmation from an empty chat above the first reply and drops it on authority or agent changes", () => {
    const view = render(pane([]));
    const details = view.getByTestId(receipt) as HTMLDetailsElement;
    expect(details.open).toBe(false);
    const summary = details.querySelector("summary")!;
    expect(summary.textContent).toContain("Alert from Release Planner");
    expect(summary.querySelector("time")?.dateTime).toBe(new Date(200).toISOString());
    fireEvent.click(summary);
    expect(details.open).toBe(true);
    expect(details.querySelector("p")?.textContent).toBe(TEXT);
    const rows = [message("Already on it.", 200)];
    view.rerender(pane(rows));
    before(view.getByTestId(receipt), view.getByText("Already on it."));
    view.rerender(pane(rows, closed, undefined, "another-agent"));
    expect(view.queryByTestId(receipt)).toBeNull();
    view.rerender(pane(rows, snapshotOf({ scopeKey: "another viewer", alerts: [] })));
    expect(view.queryByTestId(receipt)).toBeNull();
  });

  it("places by gateway time, respects maxGroups, and restores a single receipt with earlier history", () => {
    const rows = [message("Checking now.", 100), message("Continue.", 300, true), message("Done.", 400)];
    const view = render(pane(rows, closed, 2));
    expect(view.queryByTestId(receipt)).toBeNull();
    view.rerender(pane(rows));
    before(view.getByText("Checking now."), view.getByTestId(receipt));
    before(view.getByTestId(receipt), view.getByText("Continue."));
    view.rerender(pane([message("Earlier.", 50, true), ...rows]));
    before(view.getByTestId(receipt), view.getByText("Continue."));
  });

  it("never folds an acknowledgement inside a run of completed tools", () => {
    const tool = (id: string, at: number): ConversationTimelineEntry => ({
      ...message(id, at), kind: "message", variant: "rich", text: id,
      blocks: [{ type: "tool-call", name: "read_file", toolCallId: id, arguments: "{}", result: id,
        status: "success", completionEvidence: { toolCallId: id, outcome: "success", source: "session-history" } }],
    });
    const view = render(pane([tool("a", 100), tool("b", 150), tool("c", 200), tool("d", 300)]));
    const tools = view.container.querySelectorAll(".cc-completed-tools");
    expect(tools).toHaveLength(2);
    before(tools[0], view.getByTestId(receipt));
    before(view.getByTestId(receipt), tools[1]);
    expect(view.getByTestId(receipt).closest(".cc-completed-tools")).toBeNull();
  });

  it("keeps the original position when a host appends rows without timestamps", () => {
    const local = { ...closed, decisions: {} };
    const view = render(pane([message("Before.")], local));
    before(view.getByText("Before."), view.getByTestId(receipt));
    view.rerender(pane([message("Before."), message("After.")], local));
    before(view.getByText("Before."), view.getByTestId(receipt));
    before(view.getByTestId(receipt), view.getByText("After."));
  });

  it("orders acknowledgements and dismissals between the same two rows by decision time, even when replies arrive out of order", () => {
    const set = normalizeQuestionSet({
      pending_id: "decision:" + "d".repeat(64), origin: { identity: IDENTITY }, subject_digest: DIGEST,
      questions: [{ id: "q", prompt: "Continue?", choices: [{ id: "y", label: "Yes" }, { id: "n", label: "No" }] }],
    })!;
    const snapshot: QuestionSetSnapshot = {
      scopeKey: "scope", status: "ready", readOnly: false, notices: [], slots: {}, sets: [],
      closed: [{ set, outcome: "dismissed", closedAtMs: 850 }],
      decisions: { [set.pendingId]: { phase: "dismissed", action: "dismiss", decidedAtMs: 250 } },
    };
    const alerts = snapshotOf({
      alerts: [], closed: [...closed.closed, { alert: alertOf({ pending_id: OTHER_ID, text: "Still waiting." }), closedAtMs: 800 }],
      decisions: { ...closed.decisions, [OTHER_ID]: { phase: "acknowledged", decidedAtMs: 300 } },
    });
    const view = render(
      <QuestionSetsProvider value={{ snapshot, onAnswer: vi.fn(), onDismiss: vi.fn() }}>
        {pane([message("Before.", 100), message("After.", 350)], alerts)}
      </QuestionSetsProvider>,
    );
    const question = view.getByTestId(`question-set-receipt:${set.pendingId}`);
    const other = view.getByTestId(`alert-receipt:${OTHER_ID}`);
    before(view.getByText("Before."), view.getByTestId(receipt));
    before(view.getByTestId(receipt), question);
    before(question, other);
    before(other, view.getByText("After."));
  });
});

describe("ApprovalAttention with alerts", () => {
  it("counts the open alerts in Needs you and names them, and opens the list", () => {
    const onOpen = vi.fn();
    const view = render(<ApprovalAttention alerts={2} questionSets={1} questionStatus="ready" onOpen={onOpen} />);
    const section = view.getByTestId("approval-attention");
    expect(section.dataset.pending).toBe("true");
    expect(view.getByRole("status").textContent).toBe("2 alerts, 1 question set");
    expect(section.querySelector(".cc-approval-attention__count")?.textContent).toBe("3");
    fireEvent.click(view.getByRole("button"));
    expect(onOpen.mock.calls).toEqual([[undefined]]);
  });

  it("shows nothing for no alert and nothing else", () => {
    const view = render(<ApprovalAttention alerts={0} onOpen={vi.fn()} />);
    expect(view.queryByTestId("approval-attention")).toBeNull();
  });

  it("says one alert in the singular", () => {
    const view = render(<ApprovalAttention alerts={1} onOpen={vi.fn()} />);
    expect(view.getByRole("status").textContent).toBe("1 alert");
  });
});
