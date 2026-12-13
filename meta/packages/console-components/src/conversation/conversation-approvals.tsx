import * as React from "react";
import { KitGlyph } from "../panel-kit";
import { usePendingFocus } from "./pending-pages";
import { useRecordPages } from "../panel-kit/record-pages";
import { approvalMatchesConversation, approvalsByDeadline, type ApprovalAction, type PendingApproval, type PendingApprovalSnapshot } from "../../../console-core/src/pending-approvals";
import { hostDecideLinks } from "../../../console-core/src/host-attention";
import { ConversationAlerts } from "./alert-card";
import { ApprovalCard, useApprovalSearch, useHostDecideSources } from "./approval-card";
import { ConversationQuestionReceipts, ConversationQuestionSets } from "./question-set-card";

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
  const receipts = <ConversationQuestionReceipts identity={approvalIdentity} pendingIds={questionReceiptIds} />;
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
