import * as React from "react";
import { KitGlyph } from "../panel-kit";
import { usePendingFocus } from "./pending-pages";
import { useRecordPages } from "../panel-kit/record-pages";
import { approvalMatchesConversation, approvalsByDeadline, type ApprovalAction, type PendingApproval, type PendingApprovalSnapshot } from "../../../console-core/src/pending-approvals";
import { hostDecideLinks } from "../../../console-core/src/host-attention";
import { AlertReceipt, ConversationAlerts, useAlertsView } from "./alert-card";
import { ApprovalCard, useApprovalSearch, useHostDecideSources } from "./approval-card";
import { ConversationQuestionReceipts, ConversationQuestionSets, QuestionSetReceipt, useQuestionSetsView } from "./question-set-card";

export type ConversationApprovalProps = {
  approvalSnapshot?: PendingApprovalSnapshot;
  /** Canonical host-authorized target, never a label or actor ID. */
  approvalIdentity?: string;
  onApprovalDecision?: (pendingId: string, action: ApprovalAction) => void | Promise<void>;
};

/**
 * Place a request only on the latest visible turn of its interaction,
 * including a run continued after a steer. Most requests in a colony
 * belong to another agent. Rule those out before walking any history.
 * Conversation-only requests stay below the transcript.
 */
export function pendingApprovalTurns<T>(
  turns: readonly T[],
  interactionIds: (turn: T) => readonly (string | undefined)[],
  requests: PendingApprovalSnapshot["requests"] | undefined,
  identity: string | undefined,
  conversationId?: string,
): Map<number, string[]> {
  const result = new Map<number, string[]>();
  if (!identity || !requests?.length) return result;
  const waiting = new Set<string>();
  for (const request of requests) {
    const id = request.origin?.interactionId;
    if (id && approvalMatchesConversation(request, { identity, conversationId, interactionIds: [id] })) {
      waiting.add(id);
    }
  }
  for (let index = turns.length - 1; waiting.size && index >= 0; index--) {
    for (const id of interactionIds(turns[index])) {
      if (!id || !waiting.delete(id)) continue;
      const ids = result.get(index);
      if (ids) ids.push(id);
      else result.set(index, [id]);
    }
  }
  return result;
}

interface Receipt {
  time: number;
  local: boolean;
  line: React.ReactElement;
}

/** Only this viewer's confirmed decisions on this agent belong in chat.
 * The gateway clock orders both kinds, even if their replies race. */
function useClosedReceipts(identity?: string) {
  const alerts = useAlertsView()?.snapshot;
  const questions = useQuestionSetsView()?.snapshot;
  return React.useMemo(() => {
    const receipts: Receipt[] = [];
    if (!identity) return receipts;
    if (alerts) for (const entry of alerts.closed) {
      if (entry.alert.origin.identity !== identity) continue;
      const id = entry.alert.pendingId;
      const decided = Object.hasOwn(alerts.decisions, id) ? alerts.decisions[id]?.decidedAtMs : undefined;
      receipts.push({
        time: decided ?? entry.closedAtMs, local: decided === undefined,
        line: <AlertReceipt key={`alert:${alerts.scopeKey}:${id}`} {...entry} decidedAtMs={decided} />,
      });
    }
    if (questions) for (const entry of questions.closed) {
      if (entry.set.origin.identity !== identity) continue;
      const id = entry.set.pendingId;
      const decision = Object.hasOwn(questions.decisions, id) ? questions.decisions[id] : undefined;
      receipts.push({
        time: decision?.decidedAtMs ?? entry.closedAtMs, local: decision?.decidedAtMs === undefined,
        line: <QuestionSetReceipt key={`question:${questions.scopeKey}:${id}`} {...entry} answers={decision?.answers} />,
      });
    }
    return receipts.sort((a, b) => a.time - b.time || Number(a.local) - Number(b.local));
  }, [identity, alerts?.scopeKey, alerts?.closed, alerts?.decisions, questions?.scopeKey, questions?.closed, questions?.decisions]);
}

export function EmptyConversationReceipts({ identity }: { identity?: string }) {
  return <>{useClosedReceipts(identity).map(receipt => receipt.line)}</>;
}

export type RowReceipts = readonly { index: number; line: React.ReactElement }[];

interface ReceiptRow {
  id: string;
  scrollRowId?: string;
  renderKey?: string;
  createdAt?: string;
}

// Streaming replaces the tail. Parse the timestamps of retained rows once.
const rowTimes = new WeakMap<ReceiptRow, number>();
function rowTime(row: ReceiptRow) {
  const cached = rowTimes.get(row);
  if (cached !== undefined) return cached;
  const time = Date.parse(row.createdAt ?? "");
  rowTimes.set(row, time);
  return time;
}

/** Place confirmations between rows, including inside a continuing agent
 * turn. Scan the full history once from the tail, stopping as soon as the
 * oldest receipt is placed. Only sections with receipts get a prop. */
export function useConversationReceipts<T>(
  identity: string | undefined, sections: readonly T[], rowsOf: (section: T) => readonly ReceiptRow[],
) {
  const receipts = useClosedReceipts(identity);
  const prior = React.useRef<{ bySection: Map<T, RowReceipts>; anchors: Map<React.Key | null, string | null> } | null>(null);
  const placement = React.useMemo(() => {
    const bySection = new Map<T, RowReceipts>();
    const anchors = new Map<React.Key | null, string | null>(receipts.map(receipt => [receipt.line.key, null]));
    let remaining = receipts.length;
    for (let i = sections.length - 1; i >= 0 && remaining; i--) {
      const section = sections[i];
      const rows = rowsOf(section);
      const here: RowReceipts[number][] = [];
      for (let j = rows.length - 1; j >= 0 && remaining; j--) {
        const row = rows[j];
        const time = rowTime(row);
        const rowId = row.scrollRowId ?? row.renderKey ?? row.id;
        while (remaining) {
          const receipt = receipts[remaining - 1];
          if (Number.isFinite(time)) {
            // A row at the gateway's exact decision instant can already be
            // the reply it caused. A local fallback is the time of receipt.
            if (time > receipt.time || (time === receipt.time && !receipt.local)) break;
          } else {
            // Undated host rows have no clock to compare. Pin the original
            // boundary by ID so newly appended rows cannot carry it along.
            const anchor = prior.current?.anchors.get(receipt.line.key);
            if (anchor !== undefined && anchor !== rowId) break;
          }
          anchors.set(receipt.line.key, rowId);
          here.push({ index: j + 1, line: receipt.line });
          remaining--;
        }
      }
      // An acknowledgement made in an empty chat precedes its first row.
      if (i === 0) while (remaining) here.push({ index: 0, line: receipts[--remaining].line });
      if (here.length) {
        here.reverse();
        const old = prior.current?.bySection.get(section);
        const same = old?.length === here.length && old.every((item, k) => item.line === here[k].line && item.index === here[k].index);
        bySection.set(section, same ? old : here);
      }
    }
    return { bySection, anchors, unplaced: sections.length ? null : receipts.map(receipt => receipt.line) };
  }, [receipts, sections, rowsOf]);
  React.useLayoutEffect(() => { prior.current = placement; }, [placement]);
  return placement;
}

export function ConversationApprovals({ approvalSnapshot, approvalIdentity, onApprovalDecision, conversationId, interactionIds, questionReceiptIds }: ConversationApprovalProps & {
  conversationId?: string;
  /** Omit for conversation-only provenance, supply exact IDs for turn placement. */
  interactionIds?: readonly string[];
  /** The question sets this console answered or dismissed that the
   *  conversation draws here as receipts: after the turn they were closed
   *  after, or, in a conversation with no turn, in this place. None are
   *  drawn where a host names none. */
  questionReceiptIds?: readonly string[];
}) {
  // The question sets the conversation's agent asked that still need the
  // person sit with the conversation's own approvals (the placement without
  // interaction IDs), above them, once per conversation. They come from
  // QuestionSetsProvider. The receipts of the closed ones come first: they
  // are the past of this place. The alerts the agent raised (AlertsProvider)
  // stand in the same place, above its question sets.
  const receipts = questionReceiptIds?.length ? <ConversationQuestionReceipts identity={approvalIdentity} pendingIds={questionReceiptIds} /> : null;
  const questionSets = interactionIds ? receipts : <>{receipts}<ConversationAlerts identity={approvalIdentity} /><ConversationQuestionSets identity={approvalIdentity} /></>;
  if (!approvalSnapshot || !approvalIdentity || interactionIds?.length === 0) return questionSets;
  const requests = approvalSnapshot.requests.filter((request) =>
    Boolean(request.origin?.interactionId) === Boolean(interactionIds)
    && approvalMatchesConversation(request, { identity: approvalIdentity, conversationId, interactionIds }));
  return <>{questionSets}{requests.length ? (
    <ConversationRequests key={JSON.stringify([approvalSnapshot.scopeKey, approvalIdentity, conversationId])}
      snapshot={approvalSnapshot} requests={requests} onDecide={onApprovalDecision} />
  ) : null}</>;
}

/** Short conversations keep their inline cards. A batch can be hundreds
 * of requests on a single turn. Review one exact ID, never a row number. */
function ConversationRequests({ snapshot, requests, onDecide }: {
  snapshot: PendingApprovalSnapshot;
  requests: PendingApprovalSnapshot["requests"];
  onDecide: ConversationApprovalProps["onApprovalDecision"];
}) {
  const sources = useHostDecideSources();
  const readOnly = snapshot.readOnly || !onDecide;
  const [selectedId, select] = React.useState<string | null>(null);
  const review = React.useRef<HTMLButtonElement>(null);
  const { focus, events } = usePendingFocus();
  const restore = React.useRef<string | null>(null);
  const describe = useApprovalSearch();
  const batch = requests.length > 3;
  const items = React.useMemo(() => batch ? approvalsByDeadline(requests) : requests, [batch, requests]);
  const page = useRecordPages(items, describe, {
    size: 5, label: "approval requests", placeholder: "Search requests", testId: "chat-approval-search", searchable: batch,
    keepVisible: request => request.pendingId === (selectedId ?? focus.current),
  });
  const selected = selectedId ? items.find(request => request.pendingId === selectedId) : undefined;
  const reviewing = !!selected;
  const back = () => {
    restore.current = selectedId;
    select(null);
  };
  React.useLayoutEffect(() => {
    if (selectedId) {
      if (reviewing) {
        review.current?.scrollIntoView?.({ block: "start" });
        review.current?.focus({ preventScroll: true });
      } else {
        select(null);
        if (document.activeElement === document.body) page.section.current?.focus();
      }
    } else if (restore.current) {
      const row = Array.from(page.section.current?.querySelectorAll<HTMLButtonElement>(".cc-approval-row") ?? [])
        .find(node => node.dataset.inboxCard === restore.current);
      restore.current = null;
      row?.scrollIntoView?.({ block: "nearest" });
      (row ?? page.section.current)?.focus();
    }
  }, [selectedId, reviewing, page.section]);
  const card = (request: PendingApproval, onReview?: () => void) => (
    <ApprovalCard key={request.pendingId} request={request} resourceStatus={snapshot.status}
      decision={snapshot.decisions[request.pendingId]} readOnly={readOnly} onReview={onReview}
      readOnlyReason={snapshot.readOnly ? snapshot.readOnlyReason : undefined}
      decideLinks={!onReview && readOnly ? hostDecideLinks(sources, request.pendingId) : undefined}
      onDecide={onDecide ?? (() => {})} />
  );
  if (!batch && !page.query && !selected) return <>{items.map(request => card(request))}</>;
  return (
    <div ref={page.section} {...events} className="cc-approval-batch record-pages" role="region"
      aria-label="Approval requests" tabIndex={-1} data-search-scope=""
      onKeyDown={event => {
        if (selected && event.key === "Escape" && !event.defaultPrevented && !event.nativeEvent.isComposing) {
          event.preventDefault();
          event.stopPropagation();
          back();
        }
      }}>
      {selected ? (
        <>
          <button ref={review} type="button" data-conversation-reveal="" className="cc-approval-batch__back" onClick={back}>
            <KitGlyph name="chevron" /> Back to requests
          </button>
          {card(selected)}
        </>
      ) : (
        <>
          {page.filters}
          {!page.visible.length ? <p role="status">No approval requests match this search.</p> : null}
          {page.visible.map(request => card(request, () => select(request.pendingId)))}
        </>
      )}
    </div>
  );
}

/** Break a run of completed tools at each receipt. The confirmation stays
 * visible even when either side folds its tools into a disclosure. */
export function renderRowsWithReceipts<T>(
  rows: readonly T[], receipts: RowReceipts | undefined, render: (rows: readonly T[]) => React.ReactElement[],
) {
  if (!receipts?.length) return render(rows);
  const result: React.ReactElement[] = [];
  let start = 0;
  for (const { index, line } of receipts) {
    if (index > start) result.push(...render(rows.slice(start, index)));
    result.push(line);
    start = index;
  }
  if (start < rows.length) result.push(...render(rows.slice(start)));
  return result;
}
