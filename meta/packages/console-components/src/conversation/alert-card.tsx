import * as React from "react";
import { usePendingPages, useReceiptFocus } from "./pending-pages";
import {
  ALERT_REFUSAL_WORDS,
  alertEntries,
  alertShownWhole,
} from "../../../console-core/src/pending-alerts";
import type {
  Alert,
  AlertDecisionState,
  AlertNoticeKind,
  AlertSnapshot,
  AlertEntry,
  ClosedAlert,
} from "../../../console-core/src/pending-alerts";
import {
  AgentAvatar,
  Button,
  Chip,
  KeyValueList,
  KitGlyph,
  Notice,
  agentDisplayName,
  agentOpenable,
  formatAbsoluteTime,
  formatClockTime,
  formatDuration,
  useAgentDirectory,
  useConsoleNavigation,
} from "../panel-kit";
import type { Tone } from "../panel-kit";
import { DeadlineChip, useApprovalClock } from "./approval-card";
import { RowDetails } from "./presentation-policy";

export interface AlertCardProps {
  alert: Alert;
  resourceStatus: AlertSnapshot["status"];
  /** Whether the list is not ready because its last read failed (the
   *  snapshot holds that read's error), not only because it has not been
   *  read for a while. */
  readFailed?: boolean;
  decision?: AlertDecisionState;
  /** Set once this console acknowledged the alert. */
  closed?: boolean;
  /** The card's place on this page, for what the card remembers of itself
   *  (whether its Technical details are open). */
  slot?: number;
  readOnly?: boolean;
  /** Why the card is read-only, when known: `sign_in` names what lets the
   *  caller acknowledge (only a signed-in person does). */
  readOnlyReason?: AlertSnapshot["readOnlyReason"];
  onAcknowledge(pendingId: string): void | Promise<void>;
  /** Told as the card leaves the screen while the focus is inside it, with
   *  the card's place: the list moves the focus to the line it shows for
   *  the cards that left. */
  onLeaveFocused?(slot: number): void;
}

/** The alerts a host shows and how it acknowledges them: one snapshot
 * feeds the inbox and every conversation. */
export interface AlertsView {
  snapshot: AlertSnapshot;
  onAcknowledge(pendingId: string): void | Promise<void>;
  /** Reads the alerts again: offered when the first read failed. */
  onRefresh?(): void | Promise<void>;
}

const AlertsContext = React.createContext<AlertsView | undefined>(undefined);
/** Provides the alerts to the conversations below it. */
export const AlertsProvider = AlertsContext.Provider;
export function useAlertsView(): AlertsView | undefined {
  return React.useContext(AlertsContext);
}

type AlertCardState = "pending" | "submitting" | "stale" | "failed" | "acknowledged" | "refused" | "read_only";

const STATE_WORDS: Record<Exclude<AlertCardState, "read_only">, { text: string; tone: Tone }> = {
  pending: { text: "Needs acknowledgement", tone: "warn" },
  submitting: { text: "Sending", tone: "info" },
  stale: { text: "May be out of date", tone: "warn" },
  failed: { text: "Not confirmed", tone: "crit" },
  acknowledged: { text: "Acknowledged", tone: "ok" },
  // The gateway refused the acknowledgement and the alert is still listed.
  refused: { text: "Not accepted", tone: "crit" },
};

/** What the card says under who raised the alert: what to do, what the
 * agent learns and by when. The raising agent is named. The agent is told
 * that the alert was acknowledged and when, and never by whom: the card
 * says so before the person presses. `deadlineAtMs` is the gateway's
 * deadline while it is still ahead on this clock: past it the card says
 * nothing of a timeout, which is the gateway's to declare. `blocked` is why
 * this caller cannot acknowledge on this card (null when they can). */
function stateSentence(
  state: Exclude<AlertCardState, "refused" | "read_only">, agent: string,
  deadlineAtMs: number | undefined, decidedAtMs: number | undefined, readFailed: boolean, blocked: string | null,
): string {
  switch (state) {
    case "pending":
      return `Read the alert, then acknowledge it. ${agent} is told that it was acknowledged and when, not by whom.`
        + (deadlineAtMs !== undefined ? ` If nobody acknowledges it by ${formatAbsoluteTime(deadlineAtMs)}, ${agent} is told that the alert timed out.` : "");
    case "submitting":
      return `Telling ${agent} that the alert was acknowledged.`;
    case "stale":
      return readFailed
        ? `The Console could not read the alerts again just now, so this card may be out of date. It keeps trying${blocked === null ? "; you can acknowledge the alert once it has read them" : ""}.`
        : `The Console has not read the alerts for a while, so this card may be out of date. It is reading them again${blocked === null ? "; you can acknowledge the alert once it has" : ""}.`;
    case "failed": {
      const what = "The Console could not confirm that your acknowledgement arrived.";
      if (blocked !== null) return `${what} ${blocked}`;
      return `${what} If this alert is still listed after the next refresh, acknowledge it again.`;
    }
    case "acknowledged":
      return `You acknowledged this alert${decidedAtMs !== undefined ? ` at ${formatAbsoluteTime(decidedAtMs)}` : ""}. ${agent} is told that it was acknowledged and when, not by whom.`;
  }
}

/** Why nobody can acknowledge on this card now, and what to do about it:
 * the chip and the sentence, by the snapshot's read-only reason. */
const READ_ONLY_WORDS = {
  sign_in: { chip: "Sign in to acknowledge", sentence: "Sign in as yourself to acknowledge. Only a signed-in person can acknowledge an agent's alert." },
  no_permission: { chip: "No permission", sentence: "You no longer have permission to acknowledge alerts here. Ask an administrator for the permission to decide." },
  read_only: { chip: "Read only", sentence: "You can read this alert but not acknowledge it: your access to this Console is read-only." },
} as const;

/** The one line a card that left the screen leaves where it was. It names
 * nothing of the alert, and says no more than the list does: the alert is
 * no longer listed to this caller. */
const NOTICE_WORDS: Record<AlertNoticeKind, string> = {
  gone: "This alert is no longer listed here.",
  sent_unconfirmed: "This alert is no longer listed here. The Console could not confirm whether your acknowledgement arrived.",
  not_open: ALERT_REFUSAL_WORDS.not_open,
  expired: ALERT_REFUSAL_WORDS.expired,
};

/** How long after Acknowledge the card still takes the focus for its
 * sentence: the state follows the press at once, so anything later is not
 * that press. */
const ACTED_FOCUS_MS = 5_000;

/** The alert's deadline, which is the gateway's. Before it on this clock, a
 * countdown; past it, only the time: this clock ends no alert, and an alert
 * stays open while the gateway lists it. */
function AcknowledgeByChip({ deadlineAtMs, now, testId }: { deadlineAtMs: number; now: number; testId: string }) {
  if (now < deadlineAtMs) return <DeadlineChip deadlineAtMs={deadlineAtMs} now={now} testId={testId} />;
  return (
    <span className="cc-countdown cc-countdown--chip cc-approval__deadline" data-tone="neutral" data-testid={testId}>
      <KitGlyph name="clock" className="cc-countdown__glyph" />
      <time dateTime={new Date(deadlineAtMs).toISOString()}>{`Acknowledge by ${formatAbsoluteTime(deadlineAtMs)}`}</time>
    </span>
  );
}

/** One alert an agent raised to a person, in the approval card's family.
 * It holds the alert's words as a React text node and one action,
 * Acknowledge: the person's own act that says they read it. Showing the
 * card says nothing to the agent. */
export function AlertCard({ alert, resourceStatus, readFailed = false, decision, closed = false, slot, readOnly = false, readOnlyReason, onAcknowledge, onLeaveFocused }: AlertCardProps) {
  const directory = useAgentDirectory();
  const navigation = useConsoleNavigation();
  const now = useApprovalClock([alert.deadlineAtMs]);
  const identity = alert.origin.identity;
  const agentName = agentDisplayName(identity, directory) || "an agent";
  const refusal = decision?.phase === "refused" ? decision.refusal : undefined;
  // An alert the reader cut is read-only for everyone: an acknowledgement
  // would say a person read the whole alert, which the card did not show.
  const partial = !alertShownWhole(alert);
  // The state is the gateway's and this console's own decisions: never the
  // browser clock.
  const state: AlertCardState = closed || decision?.phase === "acknowledged" ? "acknowledged"
    : decision?.phase === "submitting" ? "submitting"
      : decision?.phase === "failed" ? "failed"
        : resourceStatus !== "ready" ? "stale"
          : refusal ? "refused"
            : readOnly || partial ? "read_only"
              : "pending";
  const locked = partial
    ? { chip: READ_ONLY_WORDS.read_only.chip, sentence: `This alert is longer than the Console shows, so it cannot be acknowledged here. Reply to ${agentName} in its chat instead.` }
    : READ_ONLY_WORDS[readOnlyReason ?? "read_only"];
  const words = state === "read_only" ? { text: locked.chip, tone: "locked" as Tone } : STATE_WORDS[state];
  const sentence = state === "refused" ? refusal?.words ?? "" : state === "read_only" ? locked.sentence
    : stateSentence(
      state, agentName, alert.deadlineAtMs !== undefined && now < alert.deadlineAtMs ? alert.deadlineAtMs : undefined,
      decision?.decidedAtMs, readFailed, partial || readOnly ? locked.sentence : null,
    );
  const open = state !== "acknowledged";
  // A person acknowledges while the alert waits, after an uncertain send,
  // and after a refusal the alert outlives, unless the cards are read-only
  // or the alert is not shown whole. And only on a list that was read:
  // nothing is sent on a list that is out of date, so a card that says "Not
  // confirmed" on such a list (the read after the lost answer failed too)
  // offers no button that would do nothing.
  const actionable = open && !readOnly && !partial && resourceStatus === "ready" && (state === "pending" || state === "failed" || state === "refused");
  const title = `Alert from ${agentName}`;
  const waiting = open && alert.createdAtMs !== undefined ? formatDuration(Math.max(0, now - alert.createdAtMs)) : "";
  const openChat = navigation?.openAgent && agentOpenable(identity, directory) ? () => navigation.openAgent?.(identity, "chat") : null;
  // Acknowledge disables itself once pressed. Focus then goes to the
  // sentence that says what is happening, on the card that was acted on.
  const sentenceRef = React.useRef<HTMLElement | null>(null);
  const actedAtMs = React.useRef<number | null>(null);
  React.useEffect(() => {
    const acted = actedAtMs.current;
    actedAtMs.current = null;
    if (state === "submitting" && acted !== null && Date.now() - acted < ACTED_FOCUS_MS) sentenceRef.current?.focus();
  }, [state]);
  // A card that leaves the screen while the focus is inside it tells its
  // list, which moves the focus to the line it shows for the cards that
  // left. (The cleanup of a layout effect runs before the card's nodes are
  // removed.)
  const cardRef = React.useRef<HTMLElement | null>(null);
  const leave = React.useRef({ slot, onLeaveFocused });
  leave.current = { slot, onLeaveFocused };
  React.useLayoutEffect(() => () => {
    const card = cardRef.current;
    const { slot: place, onLeaveFocused: tell } = leave.current;
    if (card && place !== undefined && tell && typeof document !== "undefined" && card.contains(document.activeElement)) tell(place);
  }, []);
  return (
    <article ref={cardRef} data-inbox-card={alert.pendingId} className="cc-approval cc-question-set cc-alert" data-state={state} data-testid={`alert:${alert.pendingId}`}>
      <header className="cc-approval__header">
        <div className="cc-approval__heading">
          <strong className="cc-approval__title">{title}</strong>
          <span className="cc-approval__status" role="status">
            <Chip tone={words.tone} mark variant={state === "pending" ? "quiet" : undefined}>{words.text}</Chip>
          </span>
        </div>
        {open && alert.deadlineAtMs !== undefined ? (
          <AcknowledgeByChip deadlineAtMs={alert.deadlineAtMs} now={now} testId={`alert-deadline:${alert.pendingId}`} />
        ) : null}
      </header>
      <p className="cc-approval__asked" data-testid={`alert-raised:${alert.pendingId}`}>
        <span className="cc-approval__asker">
          <AgentAvatar name={agentName} size={22} />
          <span>Raised by <span className="cc-approval__actor">{agentName}</span></span>
        </span>
        {openChat ? (
          <span className="cc-approval__origin">
            <button type="button" className="cc-approval__origin-link" onClick={openChat} aria-label={`Open ${agentName}'s chat`}>
              Open the chat
            </button>
          </span>
        ) : null}
        {waiting ? <span className="cc-approval__waiting">{`Waiting ${waiting}`}</span> : null}
      </p>
      <p className="cc-alert__text" data-testid={`alert-text:${alert.pendingId}`}>{alert.text}</p>
      {alert.shortened ? (
        <p className="cc-question__more" data-testid={`alert-more:${alert.pendingId}`}>The text is too long and is shown shortened.</p>
      ) : null}
      {state === "pending" ? (
        <p ref={sentenceRef as React.Ref<HTMLParagraphElement>} tabIndex={-1} className="cc-question-set__hint cc-question-set__sentence" data-testid={`alert-sentence:${alert.pendingId}`}>{sentence}</p>
      ) : (
        <Notice
          tone={state === "failed" || state === "refused" ? "crit" : state === "stale" ? "warn" : state === "acknowledged" ? "ok" : state === "read_only" ? "locked" : "neutral"}
          role={state === "failed" || state === "refused" ? "alert" : undefined}
        >
          <span ref={sentenceRef as React.Ref<HTMLSpanElement>} tabIndex={-1} className="cc-question-set__sentence" data-testid={`alert-sentence:${alert.pendingId}`}>{sentence}</span>
          {state === "refused" && refusal?.detail ? (
            <details className="cc-question-set__refusal" data-testid={`alert-refusal:${alert.pendingId}`}>
              <summary>Details</summary>
              <span className="cc-question-set__gateway">{refusal.detail}</span>
            </details>
          ) : null}
        </Notice>
      )}
      <footer className="cc-approval__footer">
        {open ? (
          <div className="cc-approval__actions">
            <Button
              variant="primary"
              disabled={!actionable}
              data-testid={`alert-acknowledge:${alert.pendingId}`}
              onClick={() => { actedAtMs.current = Date.now(); void onAcknowledge(alert.pendingId); }}
            >
              Acknowledge
            </Button>
          </div>
        ) : null}
        <RowDetails part={`alert-details:${slot ?? "card"}`} className="cc-approval__details cc-tech" data-testid={`alert-details:${alert.pendingId}`}>
          <summary className="cc-tech__summary">Technical details</summary>
          <div className="cc-tech__body">
            <KeyValueList
              items={[
                { key: "request", label: "Request", value: <code>{alert.pendingId}</code> },
                { key: "agent", label: "Raising agent", value: <code>{identity}</code> },
                { key: "digest", label: "Presented digest", value: <code>{alert.subjectDigest}</code> },
                alert.deadlineAtMs !== undefined ? { key: "deadline", label: "Deadline", value: formatAbsoluteTime(alert.deadlineAtMs) } : null,
              ]}
            />
          </div>
        </RowDetails>
      </footer>
    </article>
  );
}

const alertOf = (entry: AlertEntry) => entry.alert;
const describeAlert = (alert: Alert) => alert.text;

/** The cards of a snapshot, for the inbox (every agent) or one agent. A
 * gateway without alerts, a denied read and a read that has not answered
 * yet show nothing. A card whose alert the gateway no longer lists is gone,
 * and where this list showed it one neutral line stays for a while: the
 * newest, when several cards left. */
export function AlertList(props: AlertListProps): React.JSX.Element | null {
  // A different viewer or agent starts with a fresh list, including
  // its visited cards, search and any unsubmitted input.
  const scope = JSON.stringify([props.view?.snapshot.scopeKey, props.identity]);
  return <ScopedAlertList key={scope} {...props} />;
}

type AlertListProps = {
  view?: AlertsView;
  /** Only the alerts this agent raised. */
  identity?: string;
  /** Chat places confirmed acknowledgements among the messages. */
  open?: boolean;
  /** The host's own read-only mode, on top of the snapshot's. */
  readOnly?: boolean;
  className?: string;
  testId?: string;
  /** Told whether this list shows anything (a card, its own line, the
   *  failed first read), whenever that changes: a host lays out what is
   *  beside the list by what the list shows, not by what the snapshot holds. */
  onContent?(shows: boolean): void;
};

function ScopedAlertList({ view, identity, open = false, readOnly = false, className, testId, onContent }: AlertListProps): React.JSX.Element | null {
  const snapshot = view?.snapshot;
  const entries = React.useMemo(() => snapshot
    ? alertEntries(snapshot, identity).filter(entry => !open || !entry.closed)
    : [], [snapshot, identity, open]);
  const page = usePendingPages(entries, snapshot?.notices, alertOf, describeAlert, {
    size: 6, label: "alerts", testId: "alert-search",
  });
  const notice = view?.snapshot.notices.find((line) => page.shown.current.has(line.slot));
  // The first read failed: nothing was ever listed. The inbox's list says so
  // once, with a way to try again.
  const unread = view !== undefined && identity === undefined && view.snapshot.status === "unavailable" && view.snapshot.error !== undefined;
  const shows = entries.length > 0 || notice !== undefined || unread;
  const told = React.useRef<boolean | null>(null);
  const tell = React.useRef(onContent);
  tell.current = onContent;
  React.useEffect(() => {
    if (told.current !== shows) { told.current = shows; onContent?.(shows); }
  });
  // A list that is no longer on screen shows nothing.
  React.useEffect(() => () => { if (told.current) { told.current = null; tell.current?.(false); } }, []);
  // A card that held the focus left: the focus goes to the line this list
  // shows, or to the list itself where the host gave it an element; never
  // to the page.
  const lineRef = React.useRef<HTMLDivElement | null>(null);
  const listRef = page.section;
  const leftFocused = React.useRef(false);
  React.useEffect(() => {
    const left = leftFocused.current;
    leftFocused.current = false;
    const active = typeof document === "undefined" ? null : document.activeElement;
    if (left && (active === null || active === document.body)) (lineRef.current ?? listRef.current)?.focus();
  });
  if (!view || !snapshot || !shows) return null;
  const cards = page.visible.map((entry) => (
    <AlertCard
      key={entry.alert.pendingId}
      alert={entry.alert}
      resourceStatus={snapshot.status}
      readFailed={snapshot.status !== "ready" && snapshot.error !== undefined}
      decision={entry.decision}
      closed={entry.closed === true}
      slot={entry.slot}
      readOnly={readOnly || snapshot.readOnly}
      readOnlyReason={readOnly ? undefined : snapshot.readOnlyReason}
      onAcknowledge={view.onAcknowledge}
      onLeaveFocused={() => { leftFocused.current = true; }}
    />
  ));
  const line = notice ? (
    <div key="notice" ref={lineRef} tabIndex={-1} className="cc-question-set__line" data-testid="alert-line">
      <Notice tone="neutral" role="status" className="cc-question-set__notice" testId="alert-notice">{NOTICE_WORDS[notice.kind]}</Notice>
    </div>
  ) : null;
  const failed = unread ? (
    <Notice
      key="unavailable" tone="warn" role="status" className="cc-question-set__notice" testId="alert-unavailable"
      action={view.onRefresh ? <Button size="sm" onClick={() => { void view.onRefresh?.(); }}>Try again</Button> : undefined}
    >
      The alerts agents raised could not be loaded. The Console keeps trying; you can also try now.
    </Notice>
  ) : null;
  return (
    <div {...page.container} tabIndex={-1} data-testid={testId} data-search-scope={identity ? "" : undefined} role="region" aria-label="Alerts"
      className={[(className || "cc-pending-pages"), page.filters && "record-pages"].filter(Boolean).join(" ")}>
      {failed}{line}
      {page.filters}
      {page.visible.length === 0 && entries.length > 0 ? (
        <p className="cc-question-set__hint">No alerts match this search.</p>
      ) : cards}
    </div>
  );
}

/** Only open alerts belong with the outstanding questions below the chat. */
export function ConversationAlerts({ identity }: {
  /** Canonical host-authorized target, never a label or actor ID. */
  identity?: string;
}): React.JSX.Element | null {
  const view = useAlertsView();
  if (!view || !identity) return null;
  return <AlertList view={view} identity={identity} open />;
}

/** Read-only chat entry for a confirmed acknowledgement. */
export function AlertReceipt({ alert, closedAtMs, decidedAtMs }: ClosedAlert & { decidedAtMs?: number }) {
  const agent = agentDisplayName(alert.origin.identity, useAgentDirectory()) || "an agent";
  const line = useReceiptFocus(closedAtMs);
  const time = decidedAtMs ?? closedAtMs;
  return (
    <details className="cc-question-set__receipt" data-outcome="acknowledged" data-testid={`alert-receipt:${alert.pendingId}`}>
      <summary ref={line} className="cc-question-set__receipt-line" title={formatAbsoluteTime(time)}>
        <span className="cc-question-set__receipt-state">Acknowledged</span>
        <span className="cc-question-set__receipt-title">Alert from {agent}</span>
        <time dateTime={new Date(time).toISOString()} aria-label={formatAbsoluteTime(time)}>{formatClockTime(time)}</time>
      </summary>
      <p className="cc-alert__text">{alert.text}</p>
    </details>
  );
}
