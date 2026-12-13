import { pendingApprovalTurns, ConversationApprovals, type ConversationApprovalProps } from "./conversation-approvals";
import { useQuestionReceiptPlacement } from "./question-set-card";
import type { MarkdownUrlPolicy } from "./conversation-markdown";
import clsx from "clsx";
import { Fragment } from "react";

import {
  transcriptDayKey,
  transcriptDayLabel,
  type ConversationTimelineGroup,
  type ConversationViewState,
} from "@console-core";

import { ConversationMessageGroup } from "./conversation-message-group";
import type { FlowRunRestoreHandler } from "./flow-run-card";
import type { WorkGraphCardActions } from "./work-graph-card";
import { groupConversationTranscriptTurns } from "./conversation-turns";
import { TurnDiffCard } from "./turn-diff-card";
import type { IconRenderer } from "../shared";

export type ConversationTranscriptProps = ConversationApprovalProps & {
  viewState: ConversationViewState;
  compact?: boolean;
  maxGroups?: number | null;
  showTurnDiff?: boolean;
  expandedDiffFile?: string | null;
  onToggleDiffFile?: ((filePath: string) => void) | null;
  Icon?: IconRenderer | null;
  markdownUrlPolicy?: MarkdownUrlPolicy;
  className?: string;
  /** Preserve chronological labels when a surface renders a transcript in sections. */
  turnIndexOffset?: number;
  onFlowRunMessageMember?: ((memberKey: string) => void) | null;
  onFlowRunRestore?: FlowRunRestoreHandler | null;
  workGraphActions?: WorkGraphCardActions | null;
};

function groupDayKey(group: ConversationTimelineGroup): string | null {
  for (const entry of group.entries) {
    const key = transcriptDayKey(entry.createdAt);
    if (key) return key;
  }
  return null;
}

/** A conversation's turns. A transcript with nothing to draw (no group, no
 * turn diff, no pending request) renders nothing and reads nothing from the
 * page around it: what it reads there (the question sets' receipts) is read
 * only by the transcript that draws something. */
export function ConversationTranscript(props: ConversationTranscriptProps) {
  const { viewState, approvalSnapshot, showTurnDiff = true, onToggleDiffFile = null } = props;
  const hasTurnDiff = Boolean(showTurnDiff && viewState.turnDiff && onToggleDiffFile);
  if (!viewState.groups.length && !hasTurnDiff && !approvalSnapshot?.requests.length) return null;
  return <ConversationTranscriptTurns {...props} />;
}

function ConversationTranscriptTurns({
  viewState,
  approvalSnapshot,
  approvalIdentity,
  onApprovalDecision,
  compact = false,
  maxGroups = null,
  showTurnDiff = true,
  expandedDiffFile = null,
  onToggleDiffFile = null,
  Icon,
  markdownUrlPolicy,
  className,
  turnIndexOffset = 0,
  onFlowRunMessageMember = null,
  onFlowRunRestore = null,
  workGraphActions = null,
}: ConversationTranscriptProps) {
  const canRenderTurnDiff = Boolean(showTurnDiff && viewState.turnDiff && onToggleDiffFile);
  const renderableTurnDiff = canRenderTurnDiff ? viewState.turnDiff : null;
  const groups = typeof maxGroups === "number" && maxGroups > 0
    ? viewState.groups.slice(-maxGroups)
    : viewState.groups;
  const turns = groupConversationTranscriptTurns(groups);
  const approvalInteractions = pendingApprovalTurns(
    turns, turn => turn.groups.flatMap(group => group.entries.map(entry => entry.interactionId)),
    approvalSnapshot?.requests, approvalIdentity, viewState.conversationId,
  );
  // A question set this console answered or dismissed is kept as a receipt
  // after the turn that was the newest when it was closed. The placement is
  // over all the conversation's turns: where only the newest groups are
  // shown, the turns shown are the last of them, and a set that was closed
  // after a turn that is not shown has no line here.
  const allTurns = groups === viewState.groups ? turns : groupConversationTranscriptTurns(viewState.groups);
  const hiddenTurns = Math.max(0, allTurns.length - turns.length);
  const questionReceipts = useQuestionReceiptPlacement(approvalIdentity, allTurns.map((turn) => {
    for (const group of turn.groups) {
      for (const entry of group.entries) {
        const at = Date.parse(entry.createdAt ?? "");
        if (Number.isFinite(at)) return at;
      }
    }
    return null;
  }));

  // Day separators before the first dated group and at each local
  // calendar-day change, so row times are never ambiguous.
  const now = new Date();
  let previousDay: string | null = null;
  const daySeparator = (group: ConversationTimelineGroup) => {
    if (compact) return null;
    const day = groupDayKey(group);
    if (!day || day === previousDay) return null;
    previousDay = day;
    const label = transcriptDayLabel(day, now);
    return (
      <div aria-label={label} className="cc-conversation-day" data-testid={`conversation-day:${day}`} role="separator">
        <span>{label}</span>
      </div>
    );
  };

  return (
    <div className={clsx("cc-theme-scope", "cc-conversation-transcript", compact && "is-compact", className)}>
      {turns.map((turn, turnIndex) => {
        const isLastTurn = turnIndex === turns.length - 1;
        return (
          <section
            aria-label={`Turn ${turnIndexOffset + turnIndex + 1}`}
            className="cc-conversation-turn"
            data-cc-conversation-turn-index={turnIndexOffset + turnIndex}
            data-conversation-turn-id={turn.id}
            data-testid={`conversation-turn:${turnIndexOffset + turnIndex}`}
            key={turn.id}
          >
            {turn.groups.map((group) => (
              <Fragment key={group.id}>
                {daySeparator(group)}
                <ConversationMessageGroup
                  compact={compact}
                  group={group}
                  Icon={Icon}
                  onFlowRunMessageMember={onFlowRunMessageMember}
                  onFlowRunRestore={onFlowRunRestore}
                  workGraphActions={workGraphActions}
            markdownUrlPolicy={markdownUrlPolicy}
                />
              </Fragment>
            ))}
            <ConversationApprovals approvalSnapshot={approvalSnapshot} approvalIdentity={approvalIdentity} onApprovalDecision={onApprovalDecision} conversationId={viewState.conversationId} interactionIds={approvalInteractions.get(turnIndex) ?? []} questionReceiptIds={questionReceipts.byTurn[hiddenTurns + turnIndex]} />
            {isLastTurn && renderableTurnDiff && onToggleDiffFile ? (
              <TurnDiffCard
                expandedFile={expandedDiffFile}
                onToggleFile={onToggleDiffFile}
                turnDiff={renderableTurnDiff}
              />
            ) : null}
          </section>
        );
      })}
      <ConversationApprovals approvalSnapshot={approvalSnapshot} approvalIdentity={approvalIdentity} onApprovalDecision={onApprovalDecision} conversationId={viewState.conversationId} questionReceiptIds={questionReceipts.unplaced} />
      {!turns.length && renderableTurnDiff && onToggleDiffFile ? (
        <section
          aria-label={`Turn ${turnIndexOffset + 1}`}
          className="cc-conversation-turn"
          data-cc-conversation-turn-index={turnIndexOffset}
          data-testid={`conversation-turn:${turnIndexOffset}`}
        >
          <TurnDiffCard
            expandedFile={expandedDiffFile}
            onToggleFile={onToggleDiffFile}
            turnDiff={renderableTurnDiff}
          />
        </section>
      ) : null}
    </div>
  );
}
