import { approvalMatchesConversation, type ApprovalAction, type PendingApprovalSnapshot } from "../../../console-core/src/pending-approvals";
import { hostDecideLinks } from "../../../console-core/src/host-attention";
import { ConversationAlerts } from "./alert-card";
import { ApprovalCard, useHostDecideSources } from "./approval-card";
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
  const decideSources = useHostDecideSources();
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
  const readOnly = approvalSnapshot.readOnly || !onApprovalDecision;
  const readOnlyReason = approvalSnapshot.readOnly ? approvalSnapshot.readOnlyReason : undefined;
  return <>{questionSets}{requests.map((request) => <ApprovalCard key={request.pendingId} request={request} resourceStatus={approvalSnapshot.status} decision={approvalSnapshot.decisions[request.pendingId]} readOnly={readOnly}
    readOnlyReason={readOnlyReason}
    decideLinks={readOnly ? hostDecideLinks(decideSources, request.pendingId) : undefined} onDecide={onApprovalDecision ?? (() => {})} />)}</>;
}
