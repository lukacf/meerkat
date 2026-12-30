import React from "react";
import { useRecordPages } from "./record-pages";
import { usePendingFocus } from "../../../packages/console-components/src/conversation/pending-pages";
import { DeadlineChip, useApprovalClock } from "../../../packages/console-components/src/conversation/approval-card";
import {
  Button,
  Chip,
  EmptyState,
  Notice,
  plural,
  KeyValueList,
  TechnicalDetails,
  formatAbsoluteTime,
} from "../../../packages/console-components/src/panel-kit";
import type { Tone } from "../../../packages/console-components/src/panel-kit";
import {
  ALERT_DECISION_KIND,
  QUESTION_SET_DECISION_KIND,
  alertStandInHint,
  decisionKindWords,
  isIdentityChangeDecision,
  phaseWords,
  questionSetStandInHint,
  type DecisionCardView,
  type OwnDecisionWithdrawal,
  type WithdrawalRefused,
} from "./decision-cards";

/** The tone of a wire phase. A phase this console does not know reads
 *  neutral. */
function phaseTone(phase: string): Tone {
  switch (phase) {
    case "open":
      return "warn";
    case "approved":
    case "executed":
      return "ok";
    case "rejected":
    case "execution_refused":
      return "crit";
    default:
      return "neutral";
  }
}

/** Search the visible metadata, including the identifiers under
 * Technical details. Searching never reads the text of a decision. */
function decisionSearch(card: DecisionCardView): string {
  const fields = [card.decisionId, card.kind, decisionKindWords(card.kind), card.phase, phaseWords(card.phase)];
  if (!card.statusOnly) fields.push(card.approverId ?? "", card.approverName ?? "", card.requester ?? "", card.requesterName ?? "");
  return fields.join(" ");
}

function DecisionContents({ card }: { card: DecisionCardView }) {
  const read = card.readRendering;
  const [answer, setAnswer] = React.useState<{ read: typeof read; text?: string }>();
  const [attempt, retry] = React.useReducer(n => n + 1, 0);
  React.useEffect(() => {
    if (!read) return;
    let active = true;
    void read().then(text => { if (active) setAnswer({ read, text }); });
    return () => { active = false; };
  }, [read, attempt]);
  // Neither a late response nor a prior snapshot of the same ID can
  // supply the text for another list or another reader.
  if (read && answer?.read !== read) {
    return <p className="cc-decision__note" aria-busy="true">Loading decision…</p>;
  }
  const text = read ? answer?.text : card.rendering;
  return text !== undefined ? (
    <pre className="cc-decision__rendering" data-testid="decision-card-rendering">{text}</pre>
  ) : (
    <p className="cc-decision__note">
      What this decision holds could not be read.
      {read ? <Button size="sm" variant="ghost" onClick={() => { setAnswer(undefined); retry(); }}>Try again</Button> : null}
    </p>
  );
}

/** One durable decision. A whole card shows who approves it, who asked, its
 *  rendering and where it was presented; the decision is decided there,
 *  never here, so no card holds a control for approving. The card of a
 *  question set (shown where the list of questions does not hold the set)
 *  says instead why it has no answer form and where the set is answered. A status card
 *  shows the phase and the times only, none of what the decision holds. A
 *  decision on a change of a long-term agent says that a person cannot
 *  approve their own request, and the card of a request this page made
 *  offers its withdrawal. */
export function DecisionCard({ card, now, own }: {
  card: DecisionCardView;
  now: number;
  own?: OwnDecisionWithdrawal;
}): React.JSX.Element {
  const open = card.phase === "open";
  const presentations = card.presentations ?? [];
  const identityChange = isIdentityChangeDecision(card.kind);
  const withdrawable = open && identityChange && own?.decisionIds.has(card.decisionId) === true;
  const [busy, setBusy] = React.useState(false);
  const [refusal, setRefusal] = React.useState<WithdrawalRefused | null>(null);
  const withdraw = async () => {
    if (!own) return;
    setBusy(true);
    setRefusal(null);
    const refused = await own.withdraw(card.decisionId);
    setBusy(false);
    if (refused) setRefusal(refused);
  };
  return (
    <article
      className="cc-approval cc-decision"
      data-kind="decision"
      data-inbox-card={card.decisionId}
      data-phase={card.phase}
      data-status-only={card.statusOnly ? "true" : undefined}
      data-testid={`decision-card:${card.decisionId}`}
    >
      <header className="cc-approval__header">
        <div className="cc-approval__heading">
          <strong className="cc-approval__title">{decisionKindWords(card.kind)}</strong>
          <Chip tone={phaseTone(card.phase)} mark testId="decision-card-status">{phaseWords(card.phase)}</Chip>
        </div>
        {open && card.deadlineAtMs !== undefined ? (
          <DeadlineChip deadlineAtMs={card.deadlineAtMs} now={now} testId="decision-card-deadline" />
        ) : null}
      </header>
      {card.statusOnly ? (
        <p className="cc-decision__note">
          {identityChange
            ? "You asked for this change. Only its approvers see what it holds, and a person cannot approve their own request."
            : "You asked for this decision. Only its approvers see what it holds."}
        </p>
      ) : (
        <>
          <p className="cc-approval__asked">
            {card.approverName ? (
              <span className="cc-decision__who">
                <span className="cc-decision__label">Approver</span>
                <span className="cc-decision__approver" title={card.approverId}>{card.approverName}</span>
              </span>
            ) : null}
            {card.requesterName ? (
              <span className="cc-decision__who">
                <span className="cc-decision__label">Asked by</span>
                {/* The name only: a person's key is under Technical details. */}
                <span className="cc-decision__requester">{card.requesterName}</span>
              </span>
            ) : null}
          </p>
          <DecisionContents card={card} />
          {presentations.length ? (
            <KeyValueList
              className="cc-approval__scope"
              items={presentations.map((presentation, index) => ({
                key: `${presentation.channelRef}:${presentation.messageRef}:${index}`,
                label: "Presented in",
                value: `${presentation.channelRef}, ${formatAbsoluteTime(presentation.atMs)}`,
              }))}
            />
          ) : null}
          {open ? (
            <p className="cc-approval__hint cc-decision__hint">
              {card.kind === QUESTION_SET_DECISION_KIND
                ? questionSetStandInHint(card.unanswerable ?? "not_read", card.requesterName)
                : card.kind === ALERT_DECISION_KIND
                  ? alertStandInHint(card.unanswerable ?? "not_read")
                  : identityChange
                    ? "Decide where it was presented. A person cannot approve their own request."
                    : "Decide where it was presented."}
            </p>
          ) : null}
        </>
      )}
      {withdrawable ? (
        <div className="cc-btn-row cc-decision__own">
          <Button size="sm" disabled={busy} onClick={() => void withdraw()} data-testid="decision-card-withdraw">
            Withdraw request
          </Button>
        </div>
      ) : null}
      {refusal ? (
        <>
          <p className="cc-decision__note cc-decision__refusal" role="alert" data-testid="decision-card-withdraw-refused">{refusal.sentence}</p>
          {refusal.detail ? (
            // The gateway's own sentence, for whoever needs the exact answer.
            <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} className="identity-refusal__details" testId="identity-refusal-details">
              <span className="identity-refusal__gateway">{refusal.detail}</span>
            </TechnicalDetails>
          ) : null}
        </>
      ) : null}
      <TechnicalDetails
        className="cc-approval__details"
        items={[
          { label: "Decision ID", value: card.decisionId },
          { label: "Kind", value: card.kind, plain: true },
          // Plain text: the card holds no control named for approving.
          card.statusOnly ? null : { label: "Approver ID", value: card.approverId, plain: true },
          card.statusOnly ? null : { label: "Requester", value: card.requester },
          card.decidedAtMs !== undefined ? { label: "Decided", value: formatAbsoluteTime(card.decidedAtMs), plain: true } : null,
          card.endedAtMs !== undefined ? { label: "Ended", value: formatAbsoluteTime(card.endedAtMs), plain: true } : null,
        ]}
      />
    </article>
  );
}

/** The durable decisions of the Pending tab, soonest deadline first. No card
 *  offers a decision, whether or not a person is signed in. While the last
 *  page read names a cursor, "Load more" asks for the page after it; no
 *  page is read by itself. */
export function DecisionCardList({ cards, signedIn = false, nextAfter, onLoadMore, loadingMore = false, moreFailed = false, own }: {
  cards: readonly DecisionCardView[];
  signedIn?: boolean;
  /** The cursor of the last page read, while more may follow. */
  nextAfter?: string;
  /** Read the page after `after`. */
  onLoadMore?: (after: string) => void;
  /** Whether that page is being read. */
  loadingMore?: boolean;
  moreFailed?: boolean;
  /** The withdrawal of this page's own requests. */
  own?: OwnDecisionWithdrawal;
}): React.JSX.Element | null {
  const { focus, events } = usePendingFocus();
  const more = nextAfter !== undefined && onLoadMore ? (
    <Button
      size="sm"
      data-testid="decision-card-load-more"
      aria-disabled={loadingMore}
      onClick={() => { if (!loadingMore) onLoadMore(nextAfter); }}
    >
      {loadingMore ? "Loading more decisions…" : moreFailed ? "Retry loading decisions" : "Load more decisions"}
    </Button>
  ) : null;
  const page = useRecordPages(cards, decisionSearch, {
    size: 5, label: "loaded decisions", testId: "decision-search",
    action: more, keepVisible: card => card.decisionId === focus.current,
  });
  const now = useApprovalClock(page.visible.map(card => card.phase === "open" ? card.deadlineAtMs : undefined));
  if (!cards.length && !more) return null;
  return (
    <section
      ref={page.section}
      tabIndex={-1}
      {...events}
      className="gating-inbox__cards gating-inbox__decisions record-pages"
      aria-label="Decisions"
      data-signed-in={signedIn ? "true" : "false"}
      data-testid="decision-card-list"
    >
      {page.filters}
      {moreFailed && more ? (
        <Notice tone="warn" role="status">Could not load more decisions. The list below still shows the last successful read.</Notice>
      ) : null}
      {!page.visible.length && page.query ? (
        <EmptyState inline title={`No matches in ${plural(cards.length, "loaded decision")}.`} />
      ) : null}
      {page.visible.map(card => <DecisionCard key={card.decisionId} card={card} now={now} own={own} />)}
    </section>
  );
}
