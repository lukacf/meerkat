import { ConsoleMcpAppView, EmptyState, IconButton } from "@console-components";
import type { ConversationMessageEntry } from "@console-core";
import { OperationFeedbackView } from "../../../packages/console-components/src/conversation/conversation-message-view";
import { QuoteSelectionAction } from "../../../packages/console-components/src/conversation/quote-selection-action";
import { DeliveredContextMessage } from "../../../packages/console-components/src/conversation/delivered-context-message";
import type { ConsoleContextMessage } from "../../../packages/console-core/src/context-record";
import { JumpToLatest } from "../../../packages/console-components/src/conversation/jump-to-latest";
import { ConversationApprovals, pendingApprovalTurns, renderRowsWithReceipts, useConversationReceipts, type RowReceipts, type ConversationApprovalProps } from "../../../packages/console-components/src/conversation/conversation-approvals";
import type { ConsoleQuoteSelection } from "../../../packages/console-components/src/conversation/context-selection";
import type { MarkdownUrlPolicy } from "../../../packages/console-components/src/conversation/conversation-markdown";
import { CompletedToolDisclosure, groupRoutineToolRows, isCompletedRoutineTool, ConversationPresentationProvider, ConversationRowStateScope, RowDetails, type ConversationDisplayLabels } from "../../../packages/console-components/src/conversation/presentation-policy";
import { ConversationBlobReaderProvider, type ConversationBlobReader } from "../../../packages/console-components/src/conversation/blob-image";
import React from "react";
import type {
  ConversationTimelineEntry,
  ConversationRichBlock,
  ConversationRichToolCallBlock,
  ConversationCouncilEntry,
  ConversationEntrySource,
  ConversationEntrySourceOptions,
  ConversationRuntimeEvent,
  ConversationWorkGraphEntry,
} from "@console-core";
import {
  UNTRUSTED_SOURCE_DESCRIPTION,
  conversationEntryText,
  conversationPresentationRows,
  conversationRichBlocksToText,
  describeConversationEntrySource,
  transcriptDayKey,
  transcriptDayLabel,
} from "@console-core";
import {
  ConversationRichContent,
  useConversationScrollController,
  type ConversationViewportKey,
  CopyGlyph,
  CouncilCard,
  WorkGraphCard,
  copyTextToClipboard,
  type WorkGraphCardActions,
  AgentName,
  Button,
  StatusMark,
  createAgentDirectory,
  statusTone,
  useConsoleNavigation,
  type Tone,
} from "@console-components";
import type { ConsoleAgent } from "../types";
import { responsePhaseWords } from "../lib/agents";
import { agentHealth, agentStateWord } from "../lib/agent-status";
import { sideChatAudienceText } from "../lib/side-chat";
import type { LiveSpeechItem } from "../lib/voice-session";
import { VoiceButton, VoiceUnavailable, type VoiceLayout } from "./VoiceBar";
import { AUTOMATIC, type ConsoleRequestBy } from "../../../packages/console-core/src/mob-door";
import { humanizeEnum } from "../../../packages/console-components/src/panel-kit/format";
import {
  composerImageFileKey,
  consoleBlobReferencesFromText,
  consoleBlobUrlsFromText,
  dedupeComposerImageFiles,
  selectImageTransferFiles,
  stripConsoleBlobReferencesFromText,
} from "../lib/composer-attachment-text";
import { COMPOSER_MIN_ROWS, composerFits, composerRows } from "../lib/composer-rows";
import { countRender } from "../lib/render-counts";
import { MAX_FIRST_PAINT_TURNS, recentlyMeasured, RETURN_TURNS, TURN_FIND_BAND, useTurnWindow, type TurnWindow } from "./transcript-window";
import { useVisibleTurns } from "./visible-turns";
import { turnRailRange } from "./turn-rail-range";
import { ChatHeader, runningToolOf, visibleChatPhase } from "./chat-header";
import { transcriptSearchText } from "../lib/transcript-find";
import { TranscriptFindBar, type FindJump } from "./TranscriptFindBar";
import { EarlierHistoryDialog, type EarlierHistory } from "./EarlierHistoryDialog";

const NO_TURN_IDS: ReadonlySet<string> = new Set();
const NO_INTERACTIONS: string[] = [];

/// Test-only switch for the windowed transcript's oracle runs (see
/// typing-lag-browser's equivalence scenario); production never sets it.
function transcriptWindowingDefault(): boolean {
  return (globalThis as { __consoleTranscriptWindowing?: boolean }).__consoleTranscriptWindowing !== false;
}
import { Icon } from "../icon";

interface ChatPaneProps extends ConversationApprovalProps {
  /** Mount only the turns near the viewport (default). Off renders every
   * revealed turn: the oracle the windowed transcript is checked against. */
  windowed?: boolean;
  agent: ConsoleAgent | null;
  agentLabel: string;
  identity: string;
  viewportKey?: ConversationViewportKey;
  submittedRowId?: string | null;
  headerVariant?: "full" | "compact";
  displayLabels?: ConversationDisplayLabels;
  markdownUrlPolicy?: MarkdownUrlPolicy;
  /** Reads stored images with the host transport's authority (its `readBlob`). */
  blobReader?: ConversationBlobReader;
  conversationId?: string;
  contextSlot?: React.ReactNode;
  onQuoteSelection?: (quote: ConsoleQuoteSelection) => void;
  entries: ConversationTimelineEntry[];
  phase: "waiting" | "tool-executing" | "generating" | null;
  draft: string;
  sending: boolean;
  readOnly?: boolean;
  accessEnforcing?: boolean;
  staged: StagedAttachment[];
  onDraftChange: (value: string) => void;
  onStagedChange: React.Dispatch<React.SetStateAction<StagedAttachment[]>>;
  /// `text` is the composer's live value at submit time. The pane owns the
  /// live draft; `draft`/`onDraftChange` only carry the persisted copy used
  /// when a panel is switched or reopened.
  onSend: (attachments: File[], text: string) => boolean | Promise<boolean>;
  onInspect?: () => void;
  onRespawn?: () => void;
  onRetire?: () => void;
  /// Run-fenced Stop of the member's in-flight run. ConsoleApp passes it only
  /// while the timeline names an active run id.
  onStopRun?: () => void;
  stopRunLabel?: string;
  /// Operator-facing summary of the last run-stop receipt, if any.
  runStopNotice?: string | null;
  /// Fork this conversation into a side chat (`meta/fork_member`). ConsoleApp
  /// passes it only when the viewer may fork; omitted renders no action.
  onForkSideChat?: () => void;
  forkSideChatLabel?: string;
  /// Why the fork is unavailable right now (the agent is working); the
  /// action renders disabled with this reason.
  forkSideChatDisabledReason?: string | null;
  /// The source agent's label when this conversation is a side chat.
  sideChatOfLabel?: string | null;
  /// Close (retire) this side chat. Omitted renders no close action.
  onCloseSideChat?: () => void;
  closeSideChatLabel?: string;
  /// The side chat's own notice, such as instructions its fork could not
  /// inherit.
  sideChatNotice?: string | null;
  inspectLabel?: string;
  respawnLabel?: string;
  retireLabel?: string;
  sendLabel?: string;
  hasOlderHistory?: boolean;
  loadingOlderHistory?: boolean;
  olderHistoryFailed?: boolean;
  earlierHistory?: EarlierHistory;
  isLoadingHistory?: boolean;
  /** Loads an older page of history. `by` is passed when the chat asks on
   * its own (its top came into view); the "Load older history" button is a
   * person's act and passes nothing. */
  onLoadOlder?: (by?: ConsoleRequestBy) => void;
  /// Pending-message stack rendered between conversation body and
  /// composer. ConsoleApp owns the state + handlers; ChatPane just
  /// reserves the slot. Pass `null` (or omit) to suppress.
  stackSlot?: React.ReactNode;
  /** Render the overlay from the same uncommitted items as the transcript. */
  voiceSlot?: React.ReactNode | ((provisionalSpeech?: readonly LiveSpeechItem[]) => React.ReactNode);
  voiceLayout?: VoiceLayout;
  onVoiceToggle?: () => void;
  /**
   * Provisional speech for an active voice call on this identity, straight
   * from the provider's transcript deltas. Rendered as distinct "live" rows,
   * never copied or persisted. Canonical rows replace matching provider items;
   * the caller clears the remaining provisional items when the call ends.
   */
  liveSpeech?: readonly LiveSpeechItem[];
  /** Actual runtime session and live channel for the visible speech items. */
  activeVoiceScope?: { sessionId: string; channelId: string } | null;
  voiceActive?: boolean;
  voiceDisabled?: boolean;
  /** Voice readiness has no definite answer yet; the button shows a checking state. */
  voiceChecking?: boolean;
  /**
   * Why voice cannot be started with this agent, where the console offers
   * voice and would offer it to this agent otherwise. The voice control is
   * then shown as unavailable with this reason, not left out. Only read
   * when `onVoiceToggle` is absent.
   */
  voiceUnavailableReason?: string | null;
  /** The person pressed the unavailable voice control: say the reason. */
  onVoiceUnavailable?: () => void;
  /** The agent's team, when it is not loaded: interactive views are not
   * loaded for it, and each view's place says so. */
  teamNotLoaded?: ChatTeamNotLoaded | null;
  /** Why interactive views are not offered for this agent at all (they are
   * the console's own team's in this version). Each view's place says it,
   * with the tool's words and nothing to press; nothing is asked. */
  appsUnavailableReason?: string | null;
  /** Why no image is taken for a message to this agent, though its model
   * sees images (a message with a file is the console's own team's in this
   * version). The footer says images are not offered, an image the person
   * drops or pastes is not taken and the reason is said; nothing is asked. */
  imagesUnavailableReason?: string | null;
  /// Operator actions for inline WorkGraph cards. ConsoleApp gates these on
  /// `experience.workgraph.can_manage` and read-only state; omitted callbacks
  /// render no buttons.
  workGraphActions?: WorkGraphCardActions | null;
  /**
   * Roster labels keyed by public member alias (e.g. `triage:main`), used to
   * name peers in runtime-event rows. Typed lookup; unknown aliases render
   * as the alias itself.
   */
  peerLabels?: ReadonlyMap<string, string> | null;
}

export interface StagedAttachment {
  id: string;
  file: File;
  previewUrl: string;
}

const ALLOWED_IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
const MAX_ATTACHMENTS = 4;
const MAX_ATTACHMENT_BYTES = 25 * 1024 * 1024;

type MsgKind = "origin" | "event" | "user" | "agent" | "tool" | "thought" | "gate" | "workgraph" | "council";

interface Msg {
  id: string;
  renderKey?: string;
  assistantOccurrenceKey?: string;
  /** Stable transcript anchor independent of rich-block grouping length. */
  scrollRowId?: string;
  sourceEntryId?: string;
  interactionId?: string;
  runId?: string;
  kind: MsgKind;
  time: string;
  createdAt?: string;
  /** Typed source classification of the entry this row came from. */
  source?: ConversationEntrySource;
  /** Render the source header above this row (first row of an entry). */
  showHeader?: boolean;
  /** Local calendar day of `createdAt`, for day separators. */
  dayKey?: string | null;
  /** Typed runtime event behind an `event` row (raw payload for details). */
  runtimeEvent?: ConversationRuntimeEvent;
  operationFeedback?: Extract<ConversationTimelineEntry, { kind: "message" }>["operationFeedback"];
  who?: string;
  text?: string;
  copyText?: string;
  contextMessage?: ConsoleContextMessage;
  blocks?: ConversationRichBlock[];
  workGraphEntry?: ConversationWorkGraphEntry;
  mcpAppEntry?: ConversationMessageEntry;
  councilEntry?: ConversationCouncilEntry;
  workedFor?: string;
  workedForCopyText?: string;
}

interface ChatTurn {
  id: string;
  messages: Msg[];
}

const turnMessages = (turn: ChatTurn) => turn.messages;

interface ChatTurnPreview {
  title: string;
  body: string;
}

function phaseLabel(_phase: "waiting" | "tool-executing" | "generating"): string {
  // Single label across all phases. The phase distinction is still
  // surfaced in the composer footer; the inline typing indicator just
  // signals "this agent is currently working".
  return "working";
}

/// Row time: local `HH:MM`. The full date and seconds ride in the tooltip
/// and day separators carry the date, so a bare time is never ambiguous.
function formatTime(iso?: string): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}

/// Tooltip / copy stamp: local `YYYY-MM-DD HH:MM:SS`.
function formatFullTimestamp(iso?: string): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const day = transcriptDayKey(iso) || "";
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const ss = String(d.getSeconds()).padStart(2, "0");
  return `${day} ${hh}:${mm}:${ss}`;
}

function formatWorkedDuration(ms: number): string {
  const totalSeconds = Math.max(0, Math.round(ms / 1000));
  if (totalSeconds < 1) return "under 1s";
  if (totalSeconds < 60) return `${totalSeconds}s`;
  const totalMinutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (totalMinutes < 60) {
    return seconds ? `${totalMinutes}m ${seconds}s` : `${totalMinutes}m`;
  }
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return minutes ? `${hours}h ${minutes}m` : `${hours}h`;
}

function msgCopyText(message: Msg): string {
  if (message.copyText !== undefined) return message.copyText;
  if (message.blocks?.some((block) => block.type === "markdown")) {
    return conversationRichBlocksToText(message.blocks);
  }
  if (message.text) return message.text.trim();
  return conversationRichBlocksToText(message.blocks).trim();
}

function msgHasTextualPayload(message: Msg): boolean {
  if (message.text?.trim()) return true;
  return Boolean(message.blocks?.some((block) => (
    block.type === "markdown"
    || block.type === "paragraph"
    || block.type === "heading"
    || block.type === "divider"
    || block.type === "code"
    || block.type === "command"
  )));
}

/** A user message starts a turn. The first changed row may extend or
 * truncate the last kept turn. Resume at that boundary, never mutating a
 * prior turn or walking the unchanged history to group it again. */
function buildChatTurns(messages: Msg[], previous?: ChatMessagesState | null, unchangedRows = 0): ChatTurn[] {
  let keep = 0;
  let start = 0;
  if (previous && unchangedRows) {
    keep = previous.turns.length;
    start = previous.messages.length;
    while (keep && start > unchangedRows) start -= previous.turns[--keep].messages.length;
    if (keep && messages[start] && messages[start].kind !== "user") {
      start -= previous.turns[--keep].messages.length;
    }
  }
  const turns = keep && previous ? previous.turns.slice(0, keep) : [];
  for (let index = start; index < messages.length; index += 1) {
    const message = messages[index];
    if (index === start || message.kind === "user") {
      turns.push({ id: `turn-${message.renderKey ?? message.id}`, messages: [message] });
    } else {
      turns[turns.length - 1].messages.push(message);
    }
  }
  // Before the first user message, a late tool/image must not replace the
  // parent of an already mounted answer from the same assistant occurrence.
  const first = turns[0];
  if (!keep && first && first.messages[0].kind !== "user") {
    const occurrence = first.messages.find(message => message.assistantOccurrenceKey)?.assistantOccurrenceKey;
    if (occurrence) first.id = `turn-${occurrence}`;
  }
  return turns;
}

/** Turn-rail geometry: fixed per-tick footprint (item height + grid gap). */
export const TURN_RAIL_TICK_PX = 10;
// Keep in step with the non-overlapping hit targets in styles/touch.css.
const TOUCH_RAIL_TICK_PX = 26;
/** Hard ceiling on rendered rail ticks, independent of viewport height. */
export const TURN_RAIL_MAX_TICKS = 48;

/// Transcript windowing. Only the newest `TRANSCRIPT_WINDOW_TURNS` turns
/// are mounted; scrolling to the top (or jumping to an older turn from the
/// rail) reveals `TRANSCRIPT_WINDOW_STEP` more, anchored so the content
/// under the viewport does not move. Rows are variable-height markdown
/// with code blocks, images and cards, and the pane relies on real DOM
/// geometry for bottom-anchoring, the older-history anchor and the turn
/// rail, so a tail window is used instead of a measured virtual list.
export const TRANSCRIPT_WINDOW_TURNS = 120;
export const TRANSCRIPT_WINDOW_STEP = 120;

// Measuring a new window requires mounting every unmeasured turn, including
// parsing its Markdown. Give the latest replies a paint first, then let
// React interrupt the rest for typing or navigation.
const HISTORY_TRIGGER_PX = 32;

// Keep a predecessor for ordinary replies. A very long reply can fill
// several screens on its own. Layout checks the fit before paint.
// Keep routine tools in the opening range because their initial disclosure
// state depends on whether the reader is already scrolling when they mount.
function initialTailSize(turns: ChatTurn[]): number {
  let chars = 0;
  let size = 0;
  let required = 1;
  for (let distance = 1; distance <= MAX_FIRST_PAINT_TURNS; distance += 1) {
    for (const message of turns[turns.length - distance].messages) {
      for (const block of message.blocks ?? []) {
        if (block.type === "markdown") {
          chars += block.source.length;
          if (!size && chars >= 1024) size = distance;
        }
        if (distance > required && isCompletedRoutineTool(block)) required = distance;
      }
    }
    if (distance === 1 && chars < 4096) required = 2;
  }
  return size ? Math.max(required, size) : 0;
}

function useOpeningTranscript(
  identity: string,
  turns: ChatTurn[],
  enabled: boolean,
  bodyRef: React.RefObject<HTMLDivElement | null>,
  savedPage: { returning: boolean } | undefined,
): number {
  // Zero means the normal window. Remember the chosen suffix on commit:
  // updates to the same page must never shrink it under focus or selection.
  const [expanded, setExpanded] = React.useState<{ identity: string; size: number } | null>(null);
  const firstPage = React.useRef<{ identity: string; count: number; size: number } | null>(null);
  const page = firstPage.current;
  const count = turns.length;
  let size = 0;
  if (enabled && count > MAX_FIRST_PAINT_TURNS
      && typeof window !== "undefined" && typeof window.requestAnimationFrame === "function"
      && (page?.identity !== identity || page.count === count)) {
    // On a long saved page, let the newest short replies paint first too.
    // Keep the cold suffix within the observer's initial measurement limit.
    // Only a measured return can validate the prefix with a larger suffix.
    if (page?.identity === identity) size = page.size;
    else if (savedPage?.returning) size = RETURN_TURNS;
    else size = initialTailSize(turns) || (savedPage ? MAX_FIRST_PAINT_TURNS : 0);
    if (size && expanded?.identity === identity) size = expanded.size;
  }
  React.useLayoutEffect(() => {
    if (!count) return;
    firstPage.current = { identity, count, size };
    if (!size) return;
    // Require an extra page of scroll room for a measured return or a reduced tail.
    // If the smaller tail falls short,
    // try the usual four turns before paint, then the normal window if
    // those still leave the reader inside the history trigger.
    const body = bodyRef.current;
    const height = body?.clientHeight ?? 0;
    const reduced = size < MAX_FIRST_PAINT_TURNS;
    const minimumHeight = (size === MAX_FIRST_PAINT_TURNS ? 1 : 2) * height + HISTORY_TRIGGER_PX;
    if (body && height && body.scrollHeight <= minimumHeight) {
      setExpanded({ identity, size: reduced ? MAX_FIRST_PAINT_TURNS : 0 });
      return;
    }
    const frame = window.requestAnimationFrame(() => {
      React.startTransition(() => setExpanded({ identity, size: 0 }));
    });
    return () => window.cancelAnimationFrame(frame);
  }, [identity, count, size, bodyRef]);
  return size;
}

/// Where the reader revealed to: the first mounted turn's id, and how many
/// turns were mounted at that moment. The id survives older-history
/// prepends (indexes shift, ids do not); the count is the fallback when the
/// anchored turn is gone (the per-identity log trimmed past it), so the
/// window keeps its size at the oldest retained turns instead of snapping
/// back to the tail.
export interface TranscriptWindowAnchor {
  turnId: string;
  mountedTurns: number;
}

/// First rendered turn index for `turnCount` turns given the reveal state.
/// `null` means the user has not scrolled into history: render the tail
/// window. A `""` turn id means everything is revealed (the window reached
/// the first turn, so server-side older history also shows as it loads).
export function transcriptWindowStart(
  turnCount: number,
  anchor: TranscriptWindowAnchor | null,
  indexOfTurn: (id: string) => number,
): number {
  if (anchor === null) return Math.max(0, turnCount - TRANSCRIPT_WINDOW_TURNS);
  if (anchor.turnId === "") return 0;
  const index = indexOfTurn(anchor.turnId);
  if (index >= 0) return index;
  return Math.max(0, turnCount - Math.max(anchor.mountedTurns, TRANSCRIPT_WINDOW_TURNS));
}

/**
 * Window the turn rail to the measured band (issue: long-running agents grew
 * a tick per turn and the ladder spilled past the pane — the list cannot
 * clip via overflow because the hover previews render outside it). The
 * live edge keeps the latest turns and one earlier jump slot. When the
 * reader moves back, turnRailRange uses the same budget around them.
 */
export function windowTurnRail(
  turnCount: number,
  railHeightPx: number | null,
  touch = false,
): { start: number; overflow: number } {
  if (turnCount <= 1) return { start: 0, overflow: 0 };
  const byHeight =
    railHeightPx === null || !Number.isFinite(railHeightPx)
      ? TURN_RAIL_MAX_TICKS
      : Math.floor(railHeightPx / (touch ? TOUCH_RAIL_TICK_PX : TURN_RAIL_TICK_PX));
  // On a very short touch screen keep a jump to earlier turns and the latest.
  const budget = Math.max(touch ? 2 : 6, Math.min(TURN_RAIL_MAX_TICKS, byHeight));
  if (turnCount <= budget) return { start: 0, overflow: 0 };
  // Reserve one slot for the overflow jump tick.
  const visible = budget - 1;
  return { start: turnCount - visible, overflow: turnCount - visible };
}

function chatTurnPreview(turn: ChatTurn): ChatTurnPreview {
  let title = "";
  let body = "";

  for (const message of turn.messages) {
    const text = msgCopyText(message);
    if (!text) {
      continue;
    }
    if (!title && message.kind === "user") {
      title = text;
      continue;
    }
    if (!body && message.kind !== "user") {
      body = text;
    }
    if (title && body) break;
  }

  if (!title) {
    title = msgCopyText(turn.messages[0]) || "Turn";
  }
  if (!body) {
    body = "No response yet.";
  }

  return { title, body };
}

// Only a few lines fit in the preview. Keep long replies and tool results
// out of the hidden DOM, and skip unchanged markers while a reply streams.
const TurnMarker = React.memo(function TurnMarker({
  turn, identity, index, total, active, tabStop, onJump,
}: {
  turn: ChatTurn;
  identity: string;
  index: number;
  total: number;
  active: boolean;
  tabStop: boolean;
  onJump: (rowId: string) => void;
}) {
  const preview = chatTurnPreview(turn);
  const title = preview.title.length > 120 ? preview.title.slice(0, 120) + "…" : preview.title;
  return (
    <li className="conv-turn-rail__item">
      <button
        aria-current={active ? "true" : undefined}
        aria-label={`Jump to turn ${index + 1} of ${total}: ${title}`}
        className={`conv-turn-rail__button${active ? " is-active" : ""}`}
        data-testid={`chat-turn-rail:${identity}:${index}`}
        data-rail-turn={index}
        tabIndex={tabStop ? 0 : -1}
        onClick={(event) => {
          const first = turn.messages[0];
          onJump(first.scrollRowId ?? first.id);
          if (event.detail > 0) event.currentTarget.blur();
        }}
        type="button"
      >
        <span className="conv-turn-rail__tick" aria-hidden="true" />
      </button>
      <div className="conv-turn-preview" role="presentation">
        <div className="conv-turn-preview__head">
          <div className="conv-turn-preview__title">{title}</div>
          <div className="conv-turn-preview__position">Turn {index + 1} of {total}</div>
        </div>
        <div className="conv-turn-preview__body">{preview.body.slice(0, 320)}</div>
      </div>
    </li>
  );
});

function moveBetweenMarkers(event: React.KeyboardEvent<HTMLElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
  const buttons = Array.from(event.currentTarget.querySelectorAll("button"));
  const at = buttons.indexOf(event.target as HTMLButtonElement);
  if (at < 0) return;
  event.preventDefault();
  const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1
    : at + (event.key === "ArrowDown" ? 1 : -1);
  buttons[next]?.focus({ preventScroll: true });
}

const TurnRail = React.memo(function TurnRail({
  body, nav, identity, turns, slots, height, touch, overflowing, onJump,
}: {
  body: React.RefObject<HTMLDivElement | null>;
  nav: React.RefObject<HTMLElement | null>;
  identity: string;
  turns: ChatTurn[];
  slots: TurnWindow["slots"];
  height: number | null;
  touch: boolean;
  overflowing: boolean | null;
  onJump: (rowId: string) => void;
}) {
  const visible = useVisibleTurns(body, overflowing !== false, slots);
  const latest = windowTurnRail(turns.length, height, touch);
  const { start, end } = turnRailRange(turns.length, latest.start, visible);
  const size = end - start + Number(start > 0) + Number(end < turns.length);
  const fits = height === null || size * (touch ? TOUCH_RAIL_TICK_PX : TURN_RAIL_TICK_PX) <= height;
  const pitch = height === null ? TURN_RAIL_TICK_PX : Math.min(16, Math.floor(height / size));
  const tabStop = visible.find(index => index >= start && index < end);
  // A two-slot touch rail has space for the earliest jump and latest
  // turn only. Its earlier marker represents the whole collapsed range.
  const readingEarlier = tabStop === undefined && start > 0 && visible[0] < start;
  const requested = React.useRef<string | null>(null);
  React.useLayoutEffect(() => {
    if (!requested.current) return;
    if (nav.current !== document.activeElement) { requested.current = null; return; }
    const index = visible.find(i => turns[i]?.id === requested.current);
    if (index === undefined) return;
    requested.current = null;
    nav.current?.querySelector<HTMLButtonElement>(`[data-rail-turn="${index}"]`)?.focus({ preventScroll: true });
  }, [nav, turns, visible]);

  const edge = (earlier: boolean) => {
    const count = earlier ? start : turns.length - end;
    if (!count) return null;
    const target = earlier ? (size === 2 ? 0 : start - 1) : end;
    const direction = earlier ? "earlier" : "later";
    const caption = `${count} ${direction} ${count === 1 ? "turn" : "turns"}`;
    const active = earlier && readingEarlier;
    return (
      <li className="conv-turn-rail__item" key={direction}>
        <button type="button" className="conv-turn-rail__button"
          aria-label={`Jump to turn ${target + 1} of ${turns.length} · ${caption}`}
          aria-current={active ? "true" : undefined}
          tabIndex={active ? 0 : -1}
          data-testid={`chat-turn-rail:${identity}:${earlier ? "overflow" : "later"}`}
          data-rail-turn={target}
          onClick={event => {
            const turn = turns[target]!;
            const first = turn.messages[0]!;
            if (event.detail === 0 && !visible.includes(target)) {
              // This button can disappear as the reading position moves.
              requested.current = turn.id;
              nav.current?.focus({ preventScroll: true });
            } else if (event.detail > 0) event.currentTarget.blur();
            onJump(first.scrollRowId ?? first.id);
          }}>
          <svg width="10" height="8" viewBox="0 0 10 8" aria-hidden="true" className="conv-turn-rail__more">
            <path d={earlier ? "M1.5 6L5 2.5L8.5 6" : "M1.5 2L5 5.5L8.5 2"}
              fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
        <div className="conv-turn-preview" role="presentation">
          <div className="conv-turn-preview__title">{caption}</div>
          <div className="conv-turn-preview__body">Jump to turn {target + 1} of {turns.length}</div>
        </div>
      </li>
    );
  };
  return (
    <nav className="conv-turn-rail" ref={nav} aria-label="Conversation turns" tabIndex={-1}
      style={{ "--conv-rail-step": `${pitch}px` } as React.CSSProperties}
      aria-keyshortcuts="ArrowUp ArrowDown Home End" onKeyDown={moveBetweenMarkers}
      data-overflowing={overflowing === false || !fits ? "false" : undefined}>
      <ol className="conv-turn-rail__list">
        {edge(true)}
        {turns.slice(start, end).map((turn, offset) => (
          <TurnMarker key={turn.id} turn={turn} identity={identity} index={start + offset} total={turns.length}
            active={visible.includes(start + offset)}
            tabStop={!readingEarlier && start + offset === (tabStop ?? end - 1)}
            onJump={onJump} />
        ))}
        {edge(false)}
      </ol>
    </nav>
  );
});

function isScaffoldUserText(text: string): boolean {
  const normalized = text.trimStart();
  return /^you have been spawned\b/i.test(normalized)
    || /^\[peer update\]/i.test(normalized);
}

// A search reads inactive turns many times as a person types. Messages
// are immutable and can fall out of this cache with the transcript window.
const searchText = new WeakMap<Msg, string>();

/// Rows whose text contains `query` (case-insensitive), in transcript order:
/// the in-app Find in transcript, over every loaded message whether or not
/// its turn is mounted (the windowed transcript keeps far turns out of the DOM
/// and out of reach of the browser's find-in-page).
export function transcriptFindMatches(messages: readonly Msg[], query: string): string[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return [];
  const rows: string[] = [];
  for (const message of messages) {
    let text = searchText.get(message);
    if (text === undefined) {
      text = transcriptSearchText(message.kind === "event" || message.kind === "origin"
        ? `${message.source?.sentence ?? ""} ${msgCopyText(message)}`
        : msgCopyText(message));
      searchText.set(message, text);
    }
    if (text.includes(needle)) rows.push(message.scrollRowId ?? message.id);
  }
  return rows;
}

function LiveTranscriptFind({
  identity, messages, bodyRef, onJump, onClose, onEarlier,
}: {
  identity: string;
  messages: readonly Msg[];
  bodyRef: React.RefObject<HTMLDivElement | null>;
  onJump: FindJump;
  onClose: () => void;
  onEarlier?: (query: string) => void;
}) {
  const [query, setQuery] = React.useState("");
  const find = React.useCallback((text: string) => transcriptFindMatches(messages, text), [messages]);
  return (
    <TranscriptFindBar
      identity={identity}
      query={query}
      onChange={setQuery}
      find={find}
      bodyRef={bodyRef}
      onJump={onJump}
      onClose={onClose}
      action={onEarlier && query.trim() ? (
        <button
          aria-haspopup="dialog"
          aria-label="Search earlier messages"
          className="conv__find-earlier"
          onClick={() => onEarlier(query)}
          type="button"
        >Search earlier</button>
      ) : null}
    />
  );
}

function transcriptCopyText(messages: Msg[]): string {
  return messages
    .map((message) => {
      const text = message.kind === "event" || message.kind === "origin"
        ? (message.source?.sentence || msgCopyText(message))
        : msgCopyText(message);
      if (!text) return "";
      const label = message.kind === "tool"
        ? "Tool"
        : message.kind === "thought"
          ? "Thinking"
          : message.source
            ? [message.source.label, message.source.detail].filter(Boolean).join(" - ")
            : message.kind === "user" ? "User message" : message.who || "Assistant";
      const stamp = formatFullTimestamp(message.createdAt);
      const time = stamp ? `[${stamp}] ` : "";
      const worked = message.workedFor ? `\nWorked for ${message.workedFor}` : "";
      const row = `${time}${label}: ${text}${worked}`;
      return message.blocks?.some((block) => block.type === "markdown") ? row : row.trim();
    })
    .filter(Boolean)
    .join("\n\n");
}

/// Classify a single rich block into the row "kind" used by the
/// surrounding bubble layout. `tool-call` and `thinking` get their
/// own visual lane; everything else rides the agent/user lane.
function richBlockKind(block: ConversationRichBlock, isUser: boolean): MsgKind {
  if (block.type === "tool-call") return "tool";
  if (block.type === "thinking") return "thought";
  return isUser ? "user" : "agent";
}

/// Group consecutive rich blocks of the same kind so peer-comms tool
/// calls (`send_request` to multiple peers) and consecutive
/// `tool-call` blocks render as one collapsible group via
/// `ConversationRichContent`'s `PeerToolGroup` / per-block render.
function flattenEntry(
  entry: ConversationTimelineEntry,
  options: ConversationEntrySourceOptions = {},
): Msg[] {
  const rows = flattenEntryRows(entry);
  if (rows.length === 0) return rows;
  const source = describeConversationEntrySource(entry, options);
  const dayKey = transcriptDayKey(entry.createdAt);
  const rowKey = entry.renderKey ?? entry.id;
  // flattenEntryRows creates private rows. Finish them before publishing
  // them to the cache, without copying every row and its containing array.
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index];
    row.renderKey = entry.renderKey === undefined ? undefined : index === 0 ? entry.renderKey : `${entry.renderKey}:row:${index}`;
    row.sourceEntryId = entry.id;
    row.assistantOccurrenceKey = entry.kind === "message" ? entry.assistantOccurrenceKey : undefined;
    row.interactionId = entry.interactionId;
    row.runId = entry.kind === "message" ? entry.runId || undefined : undefined;
    row.scrollRowId = index === 0 ? rowKey : `${rowKey}:row:${index}`;
    row.source = source;
    row.dayKey = dayKey;
    row.showHeader = index === 0;
  }
  return rows;
}

function flattenEntryRows(entry: ConversationTimelineEntry): Msg[] {
  if (entry.kind === "summary") {
    return [{
      id: entry.id,
      kind: "origin",
      time: formatTime(entry.createdAt),
      createdAt: entry.createdAt,
      text: `${entry.title} (+${entry.plus}/-${entry.minus})`,
    }];
  }

  if (entry.kind === "council") {
    return [{
      id: entry.id,
      kind: "council",
      time: formatTime(entry.createdAt),
      createdAt: entry.createdAt,
      // Copy/transcript surfaces read `text`; rendering goes through the card.
      text: conversationEntryText(entry),
      councilEntry: entry,
    }];
  }

  if (entry.kind === "workgraph") {
    return [{
      id: entry.id,
      kind: "workgraph",
      time: formatTime(entry.createdAt),
      createdAt: entry.createdAt,
      // Copy/transcript surfaces read `text`; rendering goes through the card.
      text: conversationEntryText(entry),
      workGraphEntry: entry,
    }];
  }

  if (entry.kind === "message" && entry.mcpApp) return [{ id: entry.id, kind: "agent", time: formatTime(entry.createdAt),
    createdAt: entry.createdAt, text: entry.text, mcpAppEntry: entry }];

  if (entry.variant === "meta") {
    return [{
      id: entry.id,
      kind: entry.runtimeEvent ? "event" : "origin",
      time: formatTime(entry.createdAt),
      createdAt: entry.createdAt,
      text: entry.text || "",
      ...(entry.runtimeEvent ? { runtimeEvent: entry.runtimeEvent } : {}),
      ...(entry.kind === "message" && entry.operationFeedback ? { operationFeedback: entry.operationFeedback } : {}),
    }];
  }

  const role = entry.identity.role;
  const isUser = role === "user";
  const label = entry.identity.label;
  const time = formatTime(entry.createdAt);

  if (isUser && entry.kind === "message" && entry.contextMessage) {
    return [{ id: entry.id, kind: "user", time, createdAt: entry.createdAt,
      text: entry.contextMessage.instruction, contextMessage: entry.contextMessage,
      copyText: entry.copyText ?? conversationRichBlocksToText(entry.blocks) }];
  }

  if (entry.variant === "rich" && Array.isArray(entry.blocks) && entry.blocks.length > 0) {
    // Group consecutive blocks of the same kind so the peer-comms
    // "↗ Sent to a, b, c" collapsible blob keeps its grouping
    // (previously gutted by the Rams visual refresh — peer/tool
    // blocks were flattened to one-line strings per call).
    const msgs: Msg[] = [];
    let groupKind: MsgKind | null = null;
    let groupBlocks: ConversationRichBlock[] = [];
    let groupStart = 0;
    const flushGroup = (endIndex: number) => {
      if (groupKind === null || groupBlocks.length === 0) return;
      msgs.push({
        id: `${entry.id}:${groupStart}-${endIndex - 1}`,
        kind: groupKind,
        time,
        createdAt: entry.createdAt,
        who: groupKind === "agent" ? label : undefined,
        blocks: groupBlocks,
      });
      groupKind = null;
      groupBlocks = [];
    };
    for (let i = 0; i < entry.blocks.length; i++) {
      const block = entry.blocks[i];
      const kind = richBlockKind(block, isUser);
      if (kind !== groupKind) {
        flushGroup(i);
        groupKind = kind;
        groupStart = i;
      }
      groupBlocks.push(block);
    }
    flushGroup(entry.blocks.length);
    return msgs.length
      ? msgs
      : [{
          id: entry.id,
          kind: isUser ? "user" : "agent",
          time,
          createdAt: entry.createdAt,
          who: isUser ? undefined : label,
          text: "",
        }];
  }

  return [{
    id: entry.id,
    kind: isUser ? "user" : "agent",
    time,
    createdAt: entry.createdAt,
    who: isUser ? undefined : label,
    text: entry.text || "",
  }];
}

function textSignatureForMsg(message: Msg): string {
  if (message.text) {
    return message.text.replace(/\s+/g, " ").trim();
  }
  if (!Array.isArray(message.blocks) || message.blocks.length === 0) {
    return "";
  }
  const parts = message.blocks.map((block) => {
    if (block.type === "paragraph") return block.text || "";
    if (block.type === "heading") return block.text || "";
    if (block.type === "divider") return block.text || "";
    return "";
  });
  if (parts.some((part) => part.trim().length === 0)) {
    return "";
  }
  return parts.join("\n").replace(/\s+/g, " ").trim();
}

/** Retire only provisional speech that canonical history identifies exactly. */
function uncommittedLiveSpeech(
  entries: ConversationTimelineEntry[],
  liveSpeech: readonly LiveSpeechItem[] | undefined,
  scope: ChatPaneProps["activeVoiceScope"],
): readonly LiveSpeechItem[] | undefined {
  if (!liveSpeech?.length || !scope?.sessionId || !scope.channelId) return liveSpeech;
  const committed = new Set<string>();
  for (const entry of entries) {
    if (entry.kind !== "message") continue;
    const origin = entry.realtimeOrigin;
    if (!origin || origin.sessionId !== scope.sessionId || origin.channelId !== scope.channelId) continue;
    const speaker = entry.identity.role;
    if (speaker !== "assistant" && speaker !== "user") continue;
    for (const itemId of origin.providerItemIds) committed.add(JSON.stringify([speaker, itemId]));
  }
  return liveSpeech.filter(item => !committed.has(JSON.stringify([item.speaker, item.itemId])));
}

function sameSource(a: ConversationEntrySource | undefined, b: ConversationEntrySource | undefined): boolean {
  return Boolean(a && b && a.kind === b.kind && a.label === b.label && a.detail === b.detail);
}

/// Flattened rows per transcript entry. Entries keep their object identity
/// while unchanged (see deriveTimelineEntries), so a re-render reuses rows.
const flattenedRows = new WeakMap<ConversationTimelineEntry, { options: ConversationEntrySourceOptions["resolvePeerLabel"]; rows: Msg[] }>();

function entryRows(entry: ConversationTimelineEntry, options: ConversationEntrySourceOptions): Msg[] {
  const cached = flattenedRows.get(entry);
  if (cached && cached.options === options.resolvePeerLabel) return cached.rows;
  const rows = entry.kind === "message" && entry.presentationRows
    ? conversationPresentationRows([entry]).flatMap((row) => flattenEntry(row, options))
    : flattenEntry(entry, options);
  flattenedRows.set(entry, { options: options.resolvePeerLabel, rows });
  return rows;
}

/// Chat rows plus, per row, the range of entry indexes it was built from.
interface ChatMessagesState {
  entries: ConversationTimelineEntry[];
  resolvePeerLabel: ConversationEntrySourceOptions["resolvePeerLabel"];
  messages: Msg[];
  turns: ChatTurn[];
  spans: Array<{ start: number; end: number }>;
}

function buildChatMessages(
  entries: ConversationTimelineEntry[],
  options: ConversationEntrySourceOptions = {},
): Msg[] {
  return extendChatMessages(null, entries, options).messages;
}

/// Build rows for `entries`, reusing `previous` rows built from the unchanged
/// leading entries. Every pass below looks only at the previous row or at
/// rows of one entry, so rebuilding from a row boundary that no later entry
/// can merge into gives exactly the full build.
function extendChatMessages(
  previous: ChatMessagesState | null,
  entries: ConversationTimelineEntry[],
  options: ConversationEntrySourceOptions = {},
): ChatMessagesState {
  let startEntry = 0;
  let cut = 0;
  let same = 0;
  if (previous && previous.resolvePeerLabel === options.resolvePeerLabel) {
    const limit = Math.min(entries.length, previous.entries.length);
    while (same < limit && entries[same] === previous.entries[same]) same += 1;
    if (same === entries.length && same === previous.entries.length) return previous;
    startEntry = Math.max(0, same - 1);
    cut = previous.spans.findIndex((span) => span.end >= startEntry);
    // The first row being rebuilt can itself span several entries. Replay
    // that entire group or appending a call drops every call but the last.
    if (cut < 0) cut = previous.messages.length;
    else startEntry = Math.min(startEntry, previous.spans[cut].start);
    // A kept row must hold only earlier entries and must not be a tool group,
    // which the next row could merge into.
    while (cut > 0 && (previous.messages[cut - 1].kind === "tool" || previous.spans[cut - 1].end >= startEntry)) {
      cut -= 1;
      startEntry = Math.min(startEntry, previous.spans[cut].start);
    }
    // Run durations attach by entry id; a reused id must see every row again.
    if (cut > 0) {
      const rebuiltIds = new Set(entries.slice(startEntry).map((entry) => entry.id));
      for (let index = 0; index < cut && cut > 0; index += 1) {
        if (rebuiltIds.has(previous.messages[index].sourceEntryId ?? "")) cut = 0;
      }
      if (cut === 0) startEntry = 0;
    }
  }
  const merged: Msg[] = previous && cut > 0 ? previous.messages.slice(0, cut) : [];
  const spans = previous && cut > 0 ? previous.spans.slice(0, cut) : [];
  // Presentation can split a batch into a row per call. Check each incoming
  // row once and accumulate compatible calls in a private array. The cut
  // above never leaves a tool at the end of the shared prefix.
  let group: { first: ConversationRichToolCallBlock; blocks: ConversationRichBlock[] } | null = null;
  const durations = new Map<string, number>();
  for (let entryIndex = startEntry; entryIndex < entries.length; entryIndex += 1) {
    const entry = entries[entryIndex];
    if (entry.kind === "message" && entry.runId && typeof entry.runDurationMs === "number"
        && Number.isFinite(entry.runDurationMs) && entry.runDurationMs >= 0) {
      durations.set(entry.id, entry.runDurationMs);
    }
    for (const m of entryRows(entry, options)) {
      const last = merged[merged.length - 1];
      const first = m.kind === "tool" ? m.blocks?.[0] : undefined;
      if (first?.type === "tool-call" && m.blocks
        && (m.blocks.length === 1 || m.blocks.every(b => b.type === "tool-call" && b.name === first.name))) {
        if (group && last.interactionId === m.interactionId && group.first.name === first.name
          && (!first.peerTarget || Boolean(group.first.peerIncoming) === Boolean(first.peerIncoming))) {
          for (const block of m.blocks) group.blocks.push(block);
          last.id = `${last.id}+${m.id}`;
          spans[spans.length - 1].end = entryIndex;
          continue;
        }
        // entryRows is cached. Never extend its array in place.
        group = { first, blocks: m.blocks.slice() };
      } else {
        group = null;
        const canDedupeAdjacent =
          last?.id === m.id && (
            (m.kind === "user" && last.kind === "user")
            || (m.kind === "agent" && last.kind === "agent" && last.who === m.who)
          );
        if (last && canDedupeAdjacent) {
          const lastSignature = textSignatureForMsg(last);
          const nextSignature = textSignatureForMsg(m);
          if (lastSignature && lastSignature === nextSignature) {
            continue;
          }
        }
      }
      merged.push(group ? { ...m, blocks: group.blocks } : { ...m });
      spans.push({ start: entryIndex, end: entryIndex });
    }
  }
  // One header per owned run of assistant output. Another interaction or
  // run starts a reply even when the same assistant is still speaking.
  for (let index = Math.max(1, cut); index < merged.length; index += 1) {
    const message = merged[index];
    const previousRow = merged[index - 1];
    if (
      message.showHeader
      && message.source?.kind === "assistant"
      && previousRow.kind !== "user"
      && sameSource(previousRow.source, message.source)
      && previousRow.interactionId === message.interactionId
      && previousRow.runId === message.runId
      && previousRow.dayKey === message.dayKey
    ) {
      merged[index] = { ...message, showHeader: false };
    }
  }
  // A streamed row is stamped when its first text arrives. Only the host's
  // completed-run evidence can supply a duration, once at the final text row.
  for (let index = merged.length - 1; durations.size && index >= cut; index -= 1) {
    const message = merged[index];
    const duration = durations.get(message.sourceEntryId || "");
    if (duration === undefined || message.kind !== "agent"
      || message.source?.kind !== "assistant" || !msgHasTextualPayload(message)) continue;
    const workedFor = formatWorkedDuration(duration);
    durations.delete(message.sourceEntryId!);
    merged[index] = {
      ...message,
      workedFor,
      workedForCopyText: `Worked for ${workedFor}`,
    };
  }
  // An appended call can extend the previous tool group. Once grouping is
  // complete, retain tool rows made entirely from unchanged entries with
  // the same boundary. Their exact row keys can include large results.
  if (previous) {
    for (let i = cut; i < merged.length && spans[i].end < same; i++) {
      if (merged[i].kind === "tool" && previous.spans[i]?.start === spans[i].start
        && previous.spans[i].end === spans[i].end) {
        merged[i] = previous.messages[i];
      }
    }
  }
  const turns = buildChatTurns(merged, previous, cut);
  return { entries: entries.slice(), resolvePeerLabel: options.resolvePeerLabel, messages: merged, spans, turns };
}

// Immutable rows share one exact key between the window's height cache and
// React's row comparison. A same-size edit (including a changed table cell)
// must invalidate both. Keep each row separate so unchanged tool results can be shared.
const rowKeys = new WeakMap<Msg, string>();
function rowKey(message: Msg): string {
  let key = rowKeys.get(message);
  if (key === undefined) {
    // The same full occurrence ID can appear three times in a saved
    // row. Record equality explicitly instead of serializing the copies.
    // The tags distinguish the omitted fields from absent ones.
    if (message.renderKey && message.scrollRowId === message.renderKey) {
      const shared = message.assistantOccurrenceKey === message.renderKey;
      key = JSON.stringify([shared, message.renderKey, {
        ...message,
        renderKey: undefined,
        scrollRowId: undefined,
        assistantOccurrenceKey: shared ? undefined : message.assistantOccurrenceKey,
      }]);
    } else {
      key = JSON.stringify(message);
    }
    rowKeys.set(message, key);
  }
  return key;
}

// Reuse the day and ordered row keys without copying a long tool result
// into a new string on every streamed token.
const turnRenderKeys = new WeakMap<ChatTurn, readonly string[]>();
function measurementKey(turn: ChatTurn, day: string | null): readonly string[] {
  const before = day ?? "";
  const cached = turnRenderKeys.get(turn);
  if (cached?.[0] === before) return cached;
  const key = [before, ...turn.messages.map(rowKey)];
  turnRenderKeys.set(turn, key);
  return key;
}

export const __chatPaneTest = {
  rowKey,
  buildChatMessages,
  extendChatMessages,
  buildChatTurns,
  chatTurnPreview,
  isScaffoldUserText,
  msgCopyText,
  transcriptCopyText,
};

interface ImageTransferPayload {
  files: File[];
  textPayloads: string[];
}

function collectImageTransferPayload(data: DataTransfer): ImageTransferPayload {
  const directFiles = Array.from(data.files).filter((file) => file.type.startsWith("image/"));
  const itemFiles = Array.from(data.items)
    .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
    .map((item) => item.getAsFile())
    .filter((file): file is File => Boolean(file));
  const textPayloads = [
    data.getData("text/html"),
    data.getData("text/uri-list"),
    data.getData("text/plain"),
  ].filter(Boolean);
  return { files: selectImageTransferFiles(directFiles, itemFiles), textPayloads };
}

function imageTransferPayloadHasImage(payload: ImageTransferPayload): boolean {
  return payload.files.length > 0
    || payload.textPayloads.some((text) => (
      imageDataUrlsFromText(text).length > 0 || consoleBlobUrlsFromText(text).length > 0
    ));
}

async function imageFilesFromTransferPayload(payload: ImageTransferPayload): Promise<File[]> {
  if (payload.files.length > 0) {
    return payload.files;
  }
  const files: File[] = [];
  const seen = new Set<string>();
  for (const text of payload.textPayloads) {
    for (const dataUrl of imageDataUrlsFromText(text)) {
      if (seen.has(dataUrl)) continue;
      seen.add(dataUrl);
      const file = fileFromImageDataUrl(dataUrl);
      if (file) files.push(file);
    }
    for (const blobUrl of consoleBlobUrlsFromText(text)) {
      if (seen.has(blobUrl)) continue;
      seen.add(blobUrl);
      const file = await fileFromConsoleBlobUrl(blobUrl);
      if (file) files.push(file);
    }
  }
  return files;
}

function imageDataUrlsFromText(value: string): string[] {
  const matches = value.match(/data:image\/(?:png|jpeg|webp|gif);base64,[A-Za-z0-9+/=]+/gi);
  return matches ?? [];
}

function fileFromImageDataUrl(dataUrl: string): File | null {
  const match = dataUrl.match(/^data:(image\/(?:png|jpeg|webp|gif));base64,([A-Za-z0-9+/=]+)$/i);
  if (!match) return null;
  const [, mediaType, base64] = match;
  try {
    const binary = atob(base64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    const ext = mediaType.split("/")[1]?.replace("jpeg", "jpg") || "png";
    return new File([bytes], `pasted-image.${ext}`, { type: mediaType });
  } catch {
    return null;
  }
}

async function fileFromConsoleBlobUrl(url: string): Promise<File | null> {
  try {
    const response = await fetch(url, { credentials: "same-origin" });
    if (!response.ok) return null;
    const mediaType = response.headers.get("content-type")?.split(";")[0]?.trim() || "";
    if (!ALLOWED_IMAGE_TYPES.has(mediaType)) return null;
    const blob = await response.blob();
    const ext = mediaType.split("/")[1]?.replace("jpeg", "jpg") || "png";
    const slug = decodeURIComponent(new URL(url).pathname.split("/").pop() || "blob")
      .replace(/[^A-Za-z0-9._-]/g, "-")
      .slice(0, 80) || "blob";
    return new File([blob], `${slug}.${ext}`, { type: mediaType });
  } catch {
    return null;
  }
}

function CopyInlineButton({
  text,
  getText,
  label,
  className = "",
}: {
  /// Static text, or `getText` for text that is expensive to build (the whole
  /// transcript) and only needed when the user actually clicks.
  text?: string;
  getText?: () => string;
  label: string;
  className?: string;
}) {
  const [outcome, setOutcome] = React.useState<"idle" | "copied" | "failed">("idle");
  // Cleared on unmount: an uncleared reset timer fires into a torn-down tree,
  // and React touches `window` before it notices the update is a no-op.
  const resetTimer = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  React.useEffect(
    () => () => {
      if (resetTimer.current) clearTimeout(resetTimer.current);
    },
    [],
  );
  // A lazy source is assumed non-empty; the click resolves it.
  const disabled = getText ? false : !(text ?? "").trim();

  // NOT `navigator.clipboard` directly. That API exists only in a SECURE
  // CONTEXT - https, or localhost - and the console is routinely reached over
  // plain http on a LAN address, where it is `undefined` and
  // `navigator.clipboard.writeText(...)` throws before touching the clipboard.
  // The throw landed in a catch that swallowed it to protect the hover
  // affordance, so the button did nothing, silently, for every LAN user.
  //
  // `copyTextToClipboard` is the shared owner: the async API when genuinely
  // available, a `document.execCommand` fallback otherwise, and it returns
  // whether it worked so this button can be honest about the outcome.
  async function copy() {
    if (disabled) return;
    const value = getText ? getText() : text ?? "";
    if (!value.trim()) return;
    const ok = await copyTextToClipboard(value);
    setOutcome(ok ? "copied" : "failed");
    if (resetTimer.current) clearTimeout(resetTimer.current);
    resetTimer.current = setTimeout(() => setOutcome("idle"), 1400);
  }

  const title = outcome === "copied" ? "Copied" : outcome === "failed" ? "Copy failed" : label;

  return (
    <button
      aria-label={title}
      className={`msg__copy ${className}`}
      data-copied={outcome === "copied" ? "true" : undefined}
      data-copy-outcome={outcome === "idle" ? undefined : outcome}
      disabled={disabled}
      onClick={(event) => {
        event.stopPropagation();
        void copy();
      }}
      title={title}
      type="button"
    >
      <CopyGlyph state={outcome} />
    </button>
  );
}

type MessageRowProps = {
  message: Msg;
  suppressWorked: boolean;
  workGraphActions: WorkGraphCardActions | null;
  markdownUrlPolicy?: MarkdownUrlPolicy;
};

function messageRowPropsEqual(prev: MessageRowProps, next: MessageRowProps): boolean {
  return (
    prev.suppressWorked === next.suppressWorked &&
    prev.workGraphActions === next.workGraphActions &&
    prev.markdownUrlPolicy === next.markdownUrlPolicy &&
    (prev.message === next.message || rowKey(prev.message) === rowKey(next.message))
  );
}

/// Badge for content the sender declared tainted. The explanation is both a
/// native tooltip and a focusable CSS tooltip, so keyboard users get it too.
function UntrustedBadge() {
  return (
    <span
      aria-label={`Untrusted source. ${UNTRUSTED_SOURCE_DESCRIPTION}`}
      className="msg__badge msg__badge--untrusted"
      data-tooltip={UNTRUSTED_SOURCE_DESCRIPTION}
      role="note"
      tabIndex={0}
      title={UNTRUSTED_SOURCE_DESCRIPTION}
    >
      untrusted source
    </span>
  );
}

function MessageTime({ message }: { message: Msg }) {
  if (!message.time) return null;
  return (
    <time className="msg__time" dateTime={message.createdAt} title={formatFullTimestamp(message.createdAt)}>
      {message.time}
    </time>
  );
}

function runtimeEventJson(payload: unknown): string {
  try {
    return JSON.stringify(payload, null, 2) ?? "";
  } catch {
    return String(payload);
  }
}

/// Compact one-line row for runtime events and system notices: a sentence,
/// the time, a taint badge, and (for runtime events) the raw payload behind a
/// disclosure.
function EventRow({ message: m }: { message: Msg }) {
  if (m.operationFeedback) {
    return <div data-conversation-row-id={m.scrollRowId ?? m.id}>
      <OperationFeedbackView feedback={m.operationFeedback} createdAt={m.createdAt} />
    </div>;
  }
  const sentence = m.source?.sentence || m.text || "";
  const payloadJson = m.runtimeEvent ? runtimeEventJson(m.runtimeEvent.payload) : "";
  return (
    <div
      aria-label={m.source?.label}
      className={`msg msg--${m.kind}`}
      data-source-kind={m.source?.kind}
      data-conversation-row-id={m.scrollRowId ?? m.id}
      data-testid={m.kind === "event" ? `chat-event:${m.runtimeEvent?.eventType ?? ""}` : undefined}
    >
      <div className="msg__bubble">
        <div className="msg__event-line">
          <span aria-hidden="true" className="msg__event-mark" />
          <span className="msg__event-text">{sentence}</span>
          {m.source?.untrusted ? <UntrustedBadge /> : null}
          <MessageTime message={m} />
        </div>
        {payloadJson ? (
          <RowDetails part="event-details" className="msg__event-details">
            <summary>Event details</summary>
            <pre>{payloadJson}</pre>
          </RowDetails>
        ) : null}
      </div>
    </div>
  );
}

function MessageHeader({ message: m, copyLabel }: { message: Msg; copyLabel: string | null }) {
  const source = m.source;
  if (!source) return null;
  return (
    <div className="msg__head">
      <span className="msg__source">{source.label}</span>
      {source.detail ? <span className="msg__source-detail">{source.detail}</span> : null}
      {source.untrusted ? <UntrustedBadge /> : null}
      <MessageTime message={m} />
      {copyLabel ? (
        <CopyInlineButton className="msg__copy--head" label={copyLabel} text={msgCopyText(m)} />
      ) : null}
    </div>
  );
}

const MessageRow = React.memo(function MessageRow({
  message: m,
  suppressWorked,
  workGraphActions,
  markdownUrlPolicy,
}: MessageRowProps) {
  countRender("MessageRow");
  // Row parts keep reader state (open disclosures) per pane under this id,
  // so the row shows the same thing if it unmounts and mounts again.
  return <ConversationRowStateScope rowId={m.scrollRowId ?? m.id}>
    <MessageRowBody message={m} suppressWorked={suppressWorked} workGraphActions={workGraphActions} markdownUrlPolicy={markdownUrlPolicy} />
  </ConversationRowStateScope>;
}, messageRowPropsEqual);

/**
 * The team of the agent this chat is with, when it is not loaded. Nothing
 * is asked for such an agent's interactive views, so each view's place
 * says why, and offers the way to wake the team where there is one.
 */
export interface ChatTeamNotLoaded {
  /** The team by its name for people; null when the console has none. */
  name: string | null;
  /** The team cannot be opened at all: nothing to press. */
  unavailable?: boolean;
  /** Wake the team: a person's act. Absent when the team cannot be woken from here. */
  onWake?: () => void;
  /** The team is being woken now. */
  waking?: boolean;
}

const ChatTeamNotLoadedContext = React.createContext<ChatTeamNotLoaded | null>(null);

/** In the place of an interactive view that was not loaded: why, the tool's own words, and the way to load it. */
export function McpAppNotLoaded({ team, toolCallId, fallback }: { team: ChatTeamNotLoaded; toolCallId: string; fallback: string }): React.JSX.Element {
  const name = team.name || "This agent's team";
  return (
    <div className="console-mcp-app console-mcp-app--not-loaded" role="status" data-testid={`mcp-app-asleep:${toolCallId}`}>
      <p className="console-mcp-app__why">
        {team.unavailable
          ? `${name} is unavailable, so this interactive view cannot be loaded.`
          : `${name} is asleep, so this interactive view was not loaded. Loading it wakes the team.`}
      </p>
      {!team.unavailable && team.onWake ? (
        <button type="button" className="console-mcp-app__wake" disabled={team.waking === true} onClick={team.onWake}>
          {team.waking ? "Waking" : "Wake and load the view"}
        </button>
      ) : null}
      <p className="console-mcp-app__fallback">{fallback}</p>
    </div>
  );
}

/** In the place of an interactive view the console does not offer for this agent: the reason and the tool's own words. Nothing to press. */
export function McpAppUnavailable({ reason, toolCallId, fallback }: { reason: string; toolCallId: string; fallback: string }): React.JSX.Element {
  return (
    <div className="console-mcp-app console-mcp-app--not-loaded" role="status" data-testid={`mcp-app-unavailable:${toolCallId}`}>
      <p className="console-mcp-app__why">{reason}</p>
      <p className="console-mcp-app__fallback">{fallback}</p>
    </div>
  );
}

/** The sentence for an agent interactive views are not offered for: they are the console's own team's in this version. */
export function interactiveViewsLimitedReason(agentLabel: string, launchTeamName: string | null | undefined): string {
  const where = launchTeamName?.trim() || "this console's own team";
  return `Interactive views are not available for ${agentLabel} yet. For now they work with agents of ${where} only.`;
}

/** The sentence for an agent no image is taken for: a message with a file is the console's own team's in this version. */
export function imagesLimitedReason(agentLabel: string, launchTeamName: string | null | undefined): string {
  const where = launchTeamName?.trim() || "this console's own team";
  return `Images cannot be attached for ${agentLabel} yet. For now they work with agents of ${where} only.`;
}

/** The footer's words where no image is taken for an agent of another team. */
export const IMAGES_NOT_OFFERED_FACT = "images not available for this team yet";

const ChatAppsUnavailableContext = React.createContext<string | null>(null);

function McpAppRow({ message: m }: { message: MessageRowProps["message"] }): React.JSX.Element | null {
  const teamNotLoaded = React.useContext(ChatTeamNotLoadedContext);
  const appsUnavailable = React.useContext(ChatAppsUnavailableContext);
  const entry = m.mcpAppEntry;
  if (!entry?.mcpApp) return null;
  const fallback = m.text ?? "Tool result";
  // Not offered for this agent at all (waking its team would not load it): said first.
  if (appsUnavailable) return <McpAppUnavailable reason={appsUnavailable} toolCallId={entry.mcpApp.toolCallId} fallback={fallback} />;
  if (teamNotLoaded) return <McpAppNotLoaded team={teamNotLoaded} toolCallId={entry.mcpApp.toolCallId} fallback={fallback} />;
  return <ConsoleMcpAppView locator={{ ...entry.mcpApp, identity: entry.identity.id }} fallback={fallback} />;
}

function MessageRowBody({
  message: m,
  suppressWorked,
  workGraphActions,
  markdownUrlPolicy,
}: MessageRowProps) {
  if (m.mcpAppEntry?.mcpApp) return <McpAppRow message={m} />;
  if (m.kind === "event" || m.kind === "origin") {
    return <EventRow message={m} />;
  }
  const copyLabel = m.kind === "user" || m.kind === "agent"
    ? `Copy ${m.kind === "user" ? "message" : "reply"}`
    : null;
  const header = m.showHeader && m.source;
  return (
    <div className={`msg msg--${m.kind}`} data-source-kind={m.source?.kind} data-conversation-row-id={m.scrollRowId ?? m.id}>
      {header ? <MessageHeader copyLabel={copyLabel} message={m} /> : null}
      <div className="msg__bubble">
        {!header && copyLabel && (
          <CopyInlineButton label={copyLabel} text={msgCopyText(m)} />
        )}
        {m.kind === "council" && m.councilEntry ? (
          // No actions prop: council participants are destroyed
          // before the tool returns, so the card is observational
          // by construction.
          <CouncilCard entry={m.councilEntry} />
        ) : null}
        <div data-quote-message-id={m.kind === "user" || m.kind === "agent" ? m.sourceEntryId ?? m.id : undefined} data-quote-source={m.kind === "user" || m.kind === "agent" ? msgCopyText(m) : undefined}>
        {m.kind === "workgraph" && m.workGraphEntry ? (
          <WorkGraphCard entry={m.workGraphEntry} actions={workGraphActions} />
        ) : m.contextMessage ? <DeliveredContextMessage message={m.contextMessage} /> : m.blocks && m.blocks.length > 0 ? (
          <ConversationRichContent blocks={m.blocks} displayNormalization={false} markdownUrlPolicy={markdownUrlPolicy} />
        ) : (
          m.text && <span className="msg__text">{m.text}</span>
        )}
        </div>
        {m.workedFor && !suppressWorked && (
          <div className="msg__worked">
            <span>Worked for {m.workedFor}</span>
          </div>
        )}
      </div>
    </div>
  );
}

/// The scrolling transcript. Memoised so composer keystrokes, which re-render
/// the owning ChatPane, never touch a transcript row: only a change in the
/// turns, phase, history state, or the stable handlers reaches it.
/// One mounted turn. Memoised on referentially stable inputs, so a streamed
/// token re-renders only the turn that holds the streaming row.
const TranscriptTurn = React.memo(function TranscriptTurn({
  turn,
  turnIndex,
  identity,
  previousDay,
  dayLabelNow,
  suppressWorkedFor,
  workGraphActions,
  markdownUrlPolicy,
  approvalSnapshot,
  onApprovalDecision,
  conversationId,
  approvalInteractionIds,
  receipts,
  setSize,
  submitted,
  parkedHeight,
}: {
  turn: ChatTurn;
  turnIndex: number;
  identity: string;
  previousDay: string | null;
  dayLabelNow: Date;
  suppressWorkedFor: Msg | null;
  workGraphActions: WorkGraphCardActions | null;
  markdownUrlPolicy?: MarkdownUrlPolicy;
  approvalSnapshot?: ConversationApprovalProps["approvalSnapshot"];
  onApprovalDecision?: ConversationApprovalProps["onApprovalDecision"];
  conversationId?: string;
  approvalInteractionIds: string[];
  receipts?: RowReceipts;
  /** Turns in the feed, or -1 while earlier turns can still load. */
  setSize: number;
  /** Earlier history has no active submission. */
  submitted?: boolean;
  /** Set while parked outside the transcript window: in the DOM for
   * find-in-page, laid out at this measured height. */
  parkedHeight?: number;
}) {
  countRender("TranscriptTurn");
  // Parked: hidden="until-found" (React renders `hidden` as a boolean, which
  // the turn's own display would override) at its measured size, so the
  // browser lays out and paints nothing inside it but find-in-page still
  // finds and reveals it. Set before paint.
  const turnRef = React.useRef<HTMLDivElement>(null);
  React.useLayoutEffect(() => {
    const element = turnRef.current;
    if (!element) return;
    if (parkedHeight === undefined) {
      element.removeAttribute("hidden");
      element.style.removeProperty("contain-intrinsic-block-size");
      element.style.removeProperty("flex-shrink");
    } else {
      // Size containment drops the flex item's automatic minimum size, so
      // without this the transcript column would shrink it to nothing.
      element.style.setProperty("flex-shrink", "0");
      element.style.setProperty("contain-intrinsic-block-size", `${parkedHeight}px`);
      element.setAttribute("hidden", "until-found");
    }
  }, [parkedHeight]);
  // Day separators: before the first mounted row and at every local
  // calendar-day change, so a bare HH:MM is never ambiguous.
  let day = previousDay;
  const daySeparator = (message: Msg): React.ReactNode => {
    const next = message.dayKey ?? null;
    if (!next || next === day) return null;
    day = next;
    const label = transcriptDayLabel(next, dayLabelNow);
    return (
      <div
        aria-label={label}
        className="conv__day"
        data-testid={`chat-day:${identity}:${next}`}
        key={`day:${next}:${message.renderKey ?? message.id}`}
        role="separator"
      >
        <span>{label}</span>
      </div>
    );
  };
  return (
    <div
      aria-label={`Turn ${turnIndex + 1}`}
      aria-posinset={turnIndex + 1}
      aria-setsize={setSize}
      className="conv-turn"
      data-submitted={submitted || undefined}
      data-chat-turn-index={turnIndex}
      data-conversation-turn-id={turn.id}
      data-testid={`chat-turn:${identity}:${turnIndex}`}
      // The WAI-ARIA feed pattern: each turn is an article that keyboard
      // focus moves through (PageDown / PageUp), mounting turns as it goes.
      ref={turnRef}
      role="article"
      tabIndex={-1}
    >
      {renderRowsWithReceipts(turn.messages, receipts, rows => groupRoutineToolRows(rows, (message) => message.kind === "tool" ? message.blocks : undefined).map((run) => {
        const rows = run.rows.map((m) => <React.Fragment key={m.scrollRowId ?? m.id}>
          {daySeparator(m)}
          <MessageRow message={m} suppressWorked={m === suppressWorkedFor} workGraphActions={workGraphActions} markdownUrlPolicy={markdownUrlPolicy} />
        </React.Fragment>);
        return <React.Fragment key={run.rows[0].scrollRowId ?? run.rows[0].id}>{run.tools.length >= 2 ? <CompletedToolDisclosure blocks={run.tools}>{rows}</CompletedToolDisclosure> : rows}</React.Fragment>;
      }))}
      <ConversationRowStateScope rowId={`approvals:${turn.id}`}>
        <ConversationApprovals approvalSnapshot={approvalSnapshot} approvalIdentity={identity} onApprovalDecision={onApprovalDecision} conversationId={conversationId} interactionIds={approvalInteractionIds} />
      </ConversationRowStateScope>
    </div>
  );
});

function precedingDays(turns: ChatTurn[]): (string | null)[] {
  let day: string | null = null;
  return turns.map(turn => {
    const before = day;
    for (const message of turn.messages) if (message.dayKey) day = message.dayKey;
    return before;
  });
}

const EarlierMessages = React.memo(function EarlierMessages({ entries, identity, resolvePeerLabel, markdownUrlPolicy }: {
  entries: ConversationTimelineEntry[];
  identity: string;
  resolvePeerLabel: ConversationEntrySourceOptions["resolvePeerLabel"];
  markdownUrlPolicy?: MarkdownUrlPolicy;
}) {
  const { turns } = extendChatMessages(null, entries, { resolvePeerLabel });
  const days = precedingDays(turns);
  const now = new Date();
  return (
    <ChatAppsUnavailableContext.Provider value="Interactive apps are unavailable in earlier history.">
      {turns.map((turn, index) => (
        <TranscriptTurn
          key={turn.id}
          turn={turn}
          turnIndex={index}
          identity={identity}
          previousDay={days[index]}
          dayLabelNow={now}
          suppressWorkedFor={null}
          workGraphActions={null}
          markdownUrlPolicy={markdownUrlPolicy}
          approvalInteractionIds={NO_INTERACTIONS}
          setSize={turns.length}
        />
      ))}
    </ChatAppsUnavailableContext.Provider>
  );
});

/** Avoid inviting a first message when the member has left or cannot make progress. */
function conversationHold(agent: ConsoleAgent | null): string | null {
  if (!agent) return null;
  switch (agentHealth(agent).kind) {
    case "retired": return "This agent is no longer active.";
    case "retiring": return "This agent is retiring.";
    case "stalled": return "The current run has stalled.";
    case "broken": return "This agent cannot respond right now.";
    case "needs_repair": return "This agent’s session needs repair.";
    default: return null;
  }
}

// History can supply the prompt after its answer is already on screen.
// Keep the mounted answer's React parent through that prepend. Navigation
// and measurement still use the prompt's real turn id.
function useOpeningReplyKey(
  turns: ChatTurn[], identity: string, conversationId?: string, viewport?: ConversationViewportKey,
) {
  type Opening = {
    identity: string;
    conversationId?: string;
    viewport?: ConversationViewportKey;
    row: string;
    key: string;
    prompt?: string;
  };
  const committed = React.useRef<Opening | null>(null);
  const previous = committed.current;
  const tail = turns.at(-1);
  const answer = turns.length === 1 && tail?.messages.length === 1 ? tail.messages[0] : null;
  let next: Opening | null = null;
  if (tail && answer?.kind === "agent" && answer.scrollRowId) {
    next = { identity, conversationId, viewport, row: answer.scrollRowId, key: tail.id };
  } else if (previous && previous.identity === identity && previous.conversationId === conversationId
    && previous.viewport?.authority === viewport?.authority && previous.viewport?.pane === viewport?.pane
    && previous.viewport?.identity === viewport?.identity && previous.viewport?.conversation === viewport?.conversation) {
    const parent = previous.prompt && previous.prompt !== tail?.id
      ? turns.find(turn => turn.id === previous.prompt) : tail;
    if (parent?.messages[0].kind === "user"
      && parent.messages.some(row => row.kind === "agent" && row.scrollRowId === previous.row)
      && !turns.some(turn => turn.id === previous.key)) {
      next = previous.prompt ? previous : { ...previous, prompt: parent.id };
    }
  }
  React.useLayoutEffect(() => { committed.current = next; });
  return next?.prompt ? next : null;
}

const TranscriptView = React.memo(function TranscriptView({
  receipts,
  openingReply,
  identity,
  agentLabel,
  emptyState,
  turns,
  messages,
  phase,
  liveSpeech,
  workGraphActions,
  isLoadingHistory,
  hasOlderHistory,
  loadingOlderHistory,
  olderHistoryFailed,
  onBrowseEarlier,
  windowStart,
  windowedTurns,
  submittedRowId,
  approvalInteractions,
  previousDays,
  onRevealEarlier,
  bodyRef,
  onScroll,
  onRequestOlderHistory,
  markdownUrlPolicy,
  approvalSnapshot,
  onApprovalDecision,
  conversationId,
  turnWindow,
  onTranscriptKeyDown,
}: {
  receipts: ReturnType<typeof useConversationReceipts<ChatTurn>>;
  openingReply: ReturnType<typeof useOpeningReplyKey>;
  identity: string;
  agentLabel: string;
  emptyState: React.ReactNode;
  turns: ChatTurn[];
  messages: Msg[];
  phase: ChatPaneProps["phase"];
  liveSpeech: readonly LiveSpeechItem[] | undefined;
  workGraphActions: WorkGraphCardActions | null;
  isLoadingHistory: boolean;
  hasOlderHistory: boolean;
  loadingOlderHistory: boolean;
  olderHistoryFailed: boolean;
  onBrowseEarlier?: () => void;
  windowStart: number;
  windowedTurns: ChatTurn[];
  submittedRowId?: string | null;
  approvalInteractions: ReadonlyMap<number, string[]>;
  previousDays: (string | null)[];
  onRevealEarlier: () => void;
  bodyRef: React.RefObject<HTMLDivElement | null>;
  onScroll: React.UIEventHandler<HTMLDivElement>;
  onRequestOlderHistory: () => void;
  markdownUrlPolicy?: MarkdownUrlPolicy;
  approvalSnapshot?: ConversationApprovalProps["approvalSnapshot"];
  onApprovalDecision?: ConversationApprovalProps["onApprovalDecision"];
  conversationId?: string;
  /** Mounted turns and spacers for `turns.slice(windowStart)`. */
  turnWindow: TurnWindow;
  onTranscriptKeyDown: React.KeyboardEventHandler<HTMLDivElement>;
}) {
  countRender("TranscriptView");
  const todayKey = transcriptDayKey(new Date().toISOString());
  const dayLabelNow = React.useMemo(() => new Date(), [todayKey]);
  // Only the turn holding the latest assistant reply may need to hide
  // its duration while working. Sending that ID to every mounted turn
  // invalidates them all whenever the phase or the reply changes.
  const working = React.useMemo(() => {
    if (!phase) return null;
    for (let i = turns.length - 1; i >= 0; i--) {
      const turn = turns[i];
      for (let j = turn.messages.length - 1; j >= 0; j--) {
        const message = turn.messages[j];
        if (message.kind === "agent" && message.source?.kind === "assistant") {
          return message.workedFor ? { turn, message } : null;
        }
      }
    }
    return null;
  }, [phase, turns]);
  // Earlier turns can still load (revealed or from the server): size unknown.
  const setSize = windowStart > 0 || hasOlderHistory ? -1 : turns.length;
  const renderTurn = (offset: number, parkedHeight?: number) => {
    const turn = windowedTurns[offset];
    const prompt = turn?.messages[0];
    return turn ? (
      <TranscriptTurn
        key={turn.id === openingReply?.prompt ? openingReply.key : turn.id}
        turn={turn}
        turnIndex={windowStart + offset}
        identity={identity}
        previousDay={previousDays[offset]}
        dayLabelNow={dayLabelNow}
        suppressWorkedFor={working?.turn === turn ? working.message : null}
        workGraphActions={workGraphActions}
        markdownUrlPolicy={markdownUrlPolicy}
        approvalSnapshot={approvalInteractions.has(offset) ? approvalSnapshot : undefined}
        onApprovalDecision={onApprovalDecision}
        conversationId={conversationId}
        approvalInteractionIds={approvalInteractions.get(offset) ?? NO_INTERACTIONS}
        receipts={receipts.bySection.get(turn)}
        setSize={setSize}
        submitted={offset === windowedTurns.length - 1 && prompt?.kind === "user"
          && !!submittedRowId && prompt.sourceEntryId === submittedRowId}
        parkedHeight={parkedHeight}
      />
    ) : null;
  };
  return (
    <div
      aria-busy={isLoadingHistory || loadingOlderHistory}
      aria-label="Conversation transcript"
      className="conv__body"
      data-record-scroll=""
      onKeyDown={onTranscriptKeyDown}
      onScroll={onScroll}
      ref={bodyRef}
      role={windowedTurns.length ? "feed" : "region"}
      tabIndex={0}
    >
      {(windowStart > 0 || hasOlderHistory) && (
        <div className="conv__updates" role="article" aria-label="Earlier history">
          {windowStart > 0 ? (
            <button
              className="conv__history"
              data-testid={`chat-reveal-earlier:${identity}`}
              onClick={onRevealEarlier}
              type="button"
            >
              Show earlier messages
            </button>
          ) : hasOlderHistory && (
            <>
              {olderHistoryFailed && !onBrowseEarlier && <span className="conv__history-error" role="alert">Couldn’t load older messages.</span>}
              <button
                // Auto-loading can reach the limit during a pointer press.
                // A click meant to prepend must never open the archive.
                key={onBrowseEarlier ? "archive" : "prepend"}
                className="conv__history"
                aria-haspopup={onBrowseEarlier ? "dialog" : undefined}
                disabled={loadingOlderHistory}
                onClick={onBrowseEarlier ?? onRequestOlderHistory}
                type="button"
              >
                {loadingOlderHistory ? "Loading history" : onBrowseEarlier ? "Browse earlier history" : olderHistoryFailed ? "Try again" : "Load older history"}
              </button>
            </>
          )}
        </div>
      )}
      {messages.length === 0 && isLoadingHistory && (
        <div
          className="msg msg--origin"
          data-testid={`chat-loading-history:${identity}`}
          aria-live="polite"
          aria-busy="true"
        >
          <div className="msg__bubble">
            <span className="msg__typing">
              <span className="msg__typing-dots" aria-hidden="true">
                <span /><span /><span />
              </span>
              <span className="msg__typing-label">Loading conversation…</span>
            </span>
          </div>
        </div>
      )}
      {emptyState}
      {turnWindow.slots.map((slot) => slot.kind === "spacer" ? (
        // Stands for unmounted turns at their measured height (see transcript-window).
        <div
          aria-hidden="true"
          className="conv__spacer"
          data-conversation-spacer={`${windowStart + slot.from}-${windowStart + slot.to}`}
          key={`spacer:${windowedTurns[slot.from].id}`}
          style={{ height: slot.height, flex: "none" }}
        />
      ) : renderTurn(slot.index, slot.kind === "parked" ? slot.height : undefined))}
      <div className="conv__updates" role="article" aria-label="Conversation updates">
        {receipts.unplaced}
        <ConversationApprovals approvalSnapshot={approvalSnapshot} approvalIdentity={identity} onApprovalDecision={onApprovalDecision} conversationId={conversationId} />
        {liveSpeech && liveSpeech.length > 0 && (
          <div
            role="group"
            aria-label="Live speech"
            className="conv-turn conv-turn--live"
            data-testid={`chat-live-speech:${identity}`}
          >
            {liveSpeech.map((item) => (
              <div
                className={`msg msg--live msg--live-${item.speaker}`}
                data-live-final={item.final ? "true" : "false"}
                data-testid={`chat-live-row:${identity}:${item.itemId}`}
                key={`${item.speaker}:${item.itemId}`}
              >
                <div className="msg__head">
                  <span className="msg__source">{item.speaker === "user" ? "Operator (voice)" : "Assistant (voice)"}</span>
                  <span className="msg__live-label">live</span>
                </div>
                <div className="msg__bubble">
                  <span className="msg__text">{item.text}</span>
                </div>
              </div>
            ))}
          </div>
        )}
        {phase && (
          <div
            className="msg msg--typing"
            data-testid={`chat-typing:${identity}`}
            role="status"
            aria-label={`${agentLabel} is ${phaseLabel(phase)}`}
          >
            <div className="msg__bubble">
              <span className="msg__typing">
                <span className="msg__typing-dots" aria-hidden="true">
                  <span /><span /><span />
                </span>
                <span className="msg__typing-label">{phaseLabel(phase)}</span>
              </span>
            </div>
          </div>
        )}
      </div>
    </div>
  );
});

/// The composer's text input and send row. Owns the live textarea value so
/// each keystroke re-renders only this small component; ChatPane learns the
/// value through `onLiveChange` (kept in a ref there) and can push a new
/// value down through `externalValue` (send cleared it, a blob reference
/// was stripped, or the persisted draft changed on panel switch).
const ComposerTextarea = React.memo(function ComposerTextarea({
  identity,
  agentLabel,
  agentRole,
  initialValue,
  externalValue,
  readOnly,
  sendWithheld,
  voiceActive,
  voiceDisabled,
  voiceChecking,
  onVoiceToggle,
  voiceUnavailableReason,
  onVoiceUnavailable,
  stagedCount,
  fileInputRef,
  canAttachImages,
  sending,
  sendLabel,
  onLiveChange,
  onBlur,
  onSubmit,
}: {
  identity: string;
  agentLabel: string;
  agentRole: string | null;
  initialValue: string;
  externalValue: { value: string; at: number } | null;
  readOnly: boolean;
  sendWithheld: boolean;
  voiceActive: boolean;
  voiceDisabled: boolean;
  voiceChecking: boolean;
  onVoiceToggle?: () => void;
  voiceUnavailableReason?: string | null;
  onVoiceUnavailable?: () => void;
  stagedCount: number;
  fileInputRef: React.RefObject<HTMLInputElement | null>;
  canAttachImages: boolean;
  sending: boolean;
  sendLabel: string;
  onLiveChange: (value: string) => void;
  onBlur: () => void;
  onSubmit: () => void;
}) {
  countRender("ComposerTextarea");
  const [value, setValue] = React.useState(initialValue);
  // Applied while rendering, not in an effect: a send clears the composer in
  // the keydown's own render. A passive effect committed the old text first
  // and cleared it in a later task, 20-35 ms after the keystroke.
  const [appliedExternal, setAppliedExternal] = React.useState<number | null>(null);
  if (externalValue && appliedExternal !== externalValue.at) {
    setAppliedExternal(externalValue.at);
    setValue(externalValue.value);
  }
  // The input is as tall as its draft, from two lines to ten (`composerRows`).
  // The draft's height is read from a hidden copy of it, laid out at the
  // input's own width, in a resize observer: after the frame's layout, so a
  // keystroke reads no geometry, and only when the copy's height changes,
  // which is when the draft gains or loses a line.
  const textareaRef = React.useRef<HTMLTextAreaElement>(null);
  const sendDisabled = readOnly || sendWithheld || (!value.trim() && stagedCount === 0)
    || (stagedCount > 0 && (!canAttachImages || sending));
  const inputRef = React.useRef<HTMLDivElement | null>(null);
  const measureRef = React.useRef<HTMLDivElement | null>(null);
  React.useLayoutEffect(() => {
    const input = inputRef.current;
    const measure = measureRef.current;
    if (!input || !measure || typeof ResizeObserver === "undefined") return undefined;
    // The chat's flex item: what the transcript above makes room for.
    const composer = input.closest<HTMLElement>(".composer");
    const pane = composer?.closest<HTMLElement>(".conv");
    let paneHeight = 0;
    let draftHeight = 0;
    let rows = Number(input.style.getPropertyValue("--composer-rows")) || COMPOSER_MIN_ROWS;
    let owed = 0;
    let settle = 0;
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        if (entry.target === pane) paneHeight = entry.contentRect.height;
        else draftHeight = entry.contentRect.height;
      }
      const lineHeight = Number.parseFloat(getComputedStyle(measure).lineHeight);
      // Leave space for the transcript in a short split or above an onscreen
      // keyboard. The textarea scrolls once it has used its share of the pane.
      const ceiling = paneHeight > 0 && lineHeight > 0
        ? Math.max(COMPOSER_MIN_ROWS, Math.floor((paneHeight - 170) * 0.55 / lineHeight))
        : Infinity;
      const measured = composerRows(draftHeight, lineHeight);
      // A draft that fits is all in view, and is marked so that its textarea
      // shows no scrollbar. One would take width from the text and wrap it
      // into more lines than the measure found, and it would stay, with
      // lines out of view, until the draft fits beside it. The mark follows
      // the measure, which has no scrollbar at any length.
      input.toggleAttribute("data-fits", measured <= ceiling && composerFits(draftHeight, lineHeight));
      const next = Math.min(measured, ceiling);
      if (next === rows) return;
      // The input takes its height in this frame, written to the element and
      // not through a render, which would come a frame late. The transcript
      // above must not change size in this frame: its own observer could no
      // longer be told before the paint (the browser reports a resize
      // observer loop instead). So the composer covers, or uncovers, the
      // rows it owes for this one frame, and the next frame settles them,
      // where the transcript's observer is told in time.
      owed += next - rows;
      rows = next;
      input.style.setProperty("--composer-rows", String(rows));
      if (!composer || typeof requestAnimationFrame !== "function") return;
      composer.style.setProperty("--composer-rows-owed", String(owed));
      if (settle) return;
      settle = requestAnimationFrame(() => {
        settle = 0;
        owed = 0;
        composer.style.removeProperty("--composer-rows-owed");
      });
    });
    observer.observe(measure);
    if (pane) observer.observe(pane);
    return () => {
      observer.disconnect();
      if (settle) cancelAnimationFrame(settle);
      composer?.style.removeProperty("--composer-rows-owed");
      // Nothing measures the draft from here on: it scrolls as a textarea does.
      input.removeAttribute("data-fits");
    };
  }, []);
  return (
    <>
      {/* A strictly contained block of a set height: the textarea's
          per-keystroke layout stops here instead of re-laying out the
          transcript beside it. It must not be a flex item, which can never
          be a relayout boundary. */}
      <div className="composer__input" ref={inputRef}>
      {/* The draft's copy, for its height alone. The text is the attribute's,
          shown by the stylesheet: it is in no text node, so it is not read
          out, found or selected a second time. */}
      <div className="composer__measure" ref={measureRef} data-value={value} aria-hidden="true" />
      <textarea
        ref={textareaRef}
        aria-label={`Message ${agentLabel}`}
        aria-description="Enter to send, Shift+Enter for a new line"
        placeholder={
          readOnly
            ? "View-only console"
            : sendWithheld
              ? `You can view ${agentLabel} but not message it`
              : voiceActive
                ? `Message ${agentLabel} (background agent)…`
                : `Message ${agentLabel}…`
        }
        value={value}
        disabled={readOnly || sendWithheld}
        onChange={(e) => {
          if (readOnly || sendWithheld) return;
          setValue(e.target.value);
          onLiveChange(e.target.value);
        }}
        onBlur={onBlur}
        onKeyDown={(event) => {
          // Enter also accepts a candidate in an input method editor. Safari
          // can deliver the final key with isComposing false and code 229.
          if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing || event.keyCode === 229) return;
          event.preventDefault();
          if (!sendDisabled && !event.repeat) onSubmit();
        }}
        rows={COMPOSER_MIN_ROWS}
        data-testid={`chat-composer:${identity}`}
      />
      </div>
      <div className="composer__row">
        {canAttachImages && (
          <IconButton
            label={stagedCount ? `Attach images (${stagedCount} of ${MAX_ATTACHMENTS} attached)` : "Attach images"}
            data-count={stagedCount || undefined}
            title={`Attach up to ${MAX_ATTACHMENTS} images · PNG, JPEG, WebP or GIF · 25 MiB each`}
            icon={<Icon name="i-image" />}
            className="composer__attach"
            disabled={stagedCount >= MAX_ATTACHMENTS}
            onClick={() => fileInputRef.current?.click()}
          />
        )}
        <span className="composer__chip" title={agentRole || undefined}>{humanizeEnum(agentRole || "agent")}</span>
        <span className="composer__spacer" />
        {onVoiceToggle && !readOnly && !sendWithheld && (
          <VoiceButton
            agentLabel={agentLabel}
            active={voiceActive}
            disabled={voiceDisabled}
            checking={voiceChecking && !voiceActive}
            onClick={onVoiceToggle}
          />
        )}
        {!onVoiceToggle && voiceUnavailableReason && !readOnly && !sendWithheld && (
          <VoiceUnavailable reason={voiceUnavailableReason} onExplain={onVoiceUnavailable} />
        )}
        <button
          className="composer__send"
          type="button"
          title={`${sendLabel} (Enter) · Shift+Enter for a new line`}
          aria-keyshortcuts="Enter"
          disabled={sendDisabled}
          onClick={() => {
            textareaRef.current?.focus({ preventScroll: true });
            onSubmit();
          }}
          data-testid={`chat-send:${identity}`}
        >
          {sendLabel} <span aria-hidden="true">⏎</span>
        </button>
      </div>
    </>
  );
});

/// The agent a side chat was forked from: a link to it where the console
/// can open agents, its name otherwise.
function SideChatSourceName({ id, label }: { id?: string | null; label: string }) {
  const navigation = useConsoleNavigation();
  const directory = React.useMemo(() => (id ? createAgentDirectory([{ id, label }]) : undefined), [id, label]);
  if (!id || !navigation?.openAgent) return <>{label}</>;
  return <AgentName id={id} link directory={directory} testId="side-chat-source" />;
}

/// One fact in the composer footer, after its separator: the words in meta
/// ink, with the tone's mark when the fact is a status.
function FooterFact({ tone, children }: { tone?: Tone; children: React.ReactNode }) {
  return (
    <span className="composer__fact" data-tone={tone}>
      <span className="composer__sep" aria-hidden="true">·</span>
      {tone ? <StatusMark tone={tone} /> : null}
      {children}
    </span>
  );
}

export function ChatPane({
  windowed = transcriptWindowingDefault(),
  agent,
  agentLabel,
  identity,
  viewportKey,
  submittedRowId,
  headerVariant = "full",
  displayLabels,
  markdownUrlPolicy,
  blobReader,
  conversationId,
  approvalSnapshot,
  onApprovalDecision,
  contextSlot,
  onQuoteSelection,
  entries,
  liveSpeech,
  activeVoiceScope,
  phase: reportedPhase,
  draft,
  sending,
  readOnly = false,
  accessEnforcing = false,
  staged,
  onDraftChange,
  onStagedChange,
  onSend,
  onInspect,
  onRespawn,
  onRetire,
  onStopRun,
  stopRunLabel = "Stop run",
  runStopNotice = null,
  onForkSideChat,
  forkSideChatLabel = "Fork to side chat",
  forkSideChatDisabledReason = null,
  sideChatOfLabel = null,
  onCloseSideChat,
  closeSideChatLabel = "Close side chat",
  sideChatNotice = null,
  inspectLabel = "Details",
  respawnLabel = "Respawn",
  retireLabel = "Retire",
  sendLabel = "Send",
  hasOlderHistory = false,
  loadingOlderHistory = false,
  olderHistoryFailed = false,
  earlierHistory,
  isLoadingHistory = false,
  onLoadOlder,
  stackSlot,
  voiceSlot,
  voiceLayout,
  onVoiceToggle,
  voiceActive = false,
  voiceDisabled = false,
  voiceChecking = false,
  voiceUnavailableReason = null,
  onVoiceUnavailable,
  teamNotLoaded = null,
  appsUnavailableReason = null,
  imagesUnavailableReason = null,
  workGraphActions = null,
  peerLabels = null,
}: ChatPaneProps): React.JSX.Element {
  countRender("ChatPane");
  const phase = visibleChatPhase(agent, reportedPhase);
  const [quoteError, setQuoteError] = React.useState<string | null>(null);
  const quoteErrorRef = React.useRef(quoteError);
  quoteErrorRef.current = quoteError;
  React.useEffect(() => { setQuoteError(null); }, [submittedRowId, identity, conversationId, viewportKey?.authority, viewportKey?.pane]);
  // The live composer value lives inside ComposerTextarea (below) so a
  // keystroke re-renders only that component. ChatPane keeps a ref to the
  // current value for submit and for the blob-reference effect, and a
  // debounced publisher back to the parent's persisted per-panel draft.
  const liveDraftRef = React.useRef(draft);
  const liveDraftRevisionRef = React.useRef(0);
  const lastPublishedDraftRef = React.useRef(draft);
  const publishDraftTimerRef = React.useRef<number | null>(null);
  const onDraftChangeRef = React.useRef(onDraftChange);
  onDraftChangeRef.current = onDraftChange;
  const publishDraft = React.useCallback(() => {
    if (publishDraftTimerRef.current !== null) {
      window.clearTimeout(publishDraftTimerRef.current);
      publishDraftTimerRef.current = null;
    }
    const value = liveDraftRef.current;
    if (value === lastPublishedDraftRef.current) return;
    lastPublishedDraftRef.current = value;
    onDraftChangeRef.current(value);
  }, []);
  // Bumped when ChatPane needs the blob-reference effect to re-run for a
  // new live value; the textarea reports through `onLiveChange`.
  const [liveDraftTick, setLiveDraftTick] = React.useState(0);
  const onLiveChange = React.useCallback(
    (value: string) => {
      // A same-value update still renders ChatPane when its fiber has
      // leftover work, so a keystroke clears only an actual error.
      if (quoteErrorRef.current !== null) setQuoteError(null);
      liveDraftRef.current = value;
      liveDraftRevisionRef.current += 1;
      if (publishDraftTimerRef.current !== null) {
        window.clearTimeout(publishDraftTimerRef.current);
      }
      publishDraftTimerRef.current = window.setTimeout(publishDraft, 400);
      // Only the blob-reference scan needs ChatPane to notice a change, and
      // only when the text can carry a reference at all.
      if (value.includes("blob")) setLiveDraftTick((n) => n + 1);
    },
    [publishDraft],
  );
  // Values pushed down into the textarea, each stamped with a sequence so
  // the textarea applies every new one exactly once: the persisted copy
  // changed underneath us (send cleared it, panel navigation swapped the
  // draft), or ChatPane itself rewrote the text (a blob reference was
  // stripped after being staged as an attachment).
  const externalSeqRef = React.useRef(0);
  const [externalValue, setExternalValue] = React.useState<{ value: string; at: number } | null>(null);
  React.useEffect(() => {
    if (draft === lastPublishedDraftRef.current) return;
    lastPublishedDraftRef.current = draft;
    liveDraftRef.current = draft;
    externalSeqRef.current += 1;
    setExternalValue({ value: draft, at: externalSeqRef.current });
  }, [draft]);
  const setDraft = React.useCallback(
    (value: string) => {
      liveDraftRef.current = value;
      externalSeqRef.current += 1;
      setExternalValue({ value, at: externalSeqRef.current });
      publishDraft();
    },
    [publishDraft],
  );
  React.useEffect(() => () => publishDraft(), [publishDraft]);
  const bodyRef = React.useRef<HTMLDivElement>(null);

  const visibleLiveSpeech = React.useMemo(
    () => uncommittedLiveSpeech(entries, liveSpeech, activeVoiceScope),
    [entries, liveSpeech, activeVoiceScope],
  );
  // Hosts may pass a fresh decision handler every render; every mounted turn
  // receives it, so forward through a stable function to keep turns memoised.
  const onApprovalDecisionRef = React.useRef(onApprovalDecision);
  onApprovalDecisionRef.current = onApprovalDecision;
  const stableApprovalDecision = React.useCallback<NonNullable<ChatPaneProps["onApprovalDecision"]>>(
    (pendingId, action) => onApprovalDecisionRef.current?.(pendingId, action),
    [],
  );
  const presentationLabels = React.useMemo(
    () => displayLabels ?? { peers: peerLabels ?? undefined },
    [displayLabels, peerLabels],
  );
  const resolvePeerLabel = React.useMemo(
    () => (peerLabels ? (alias: string) => peerLabels.get(alias) ?? null : null),
    [peerLabels],
  );
  // Rows and turns are rebuilt only from the first changed entry, and keep
  // their object identity otherwise, so a streamed token re-renders one row.
  const chatMessagesRef = React.useRef<ChatMessagesState | null>(null);
  const { messages, turns } = React.useMemo(() => {
    const next = extendChatMessages(chatMessagesRef.current, entries, { resolvePeerLabel });
    chatMessagesRef.current = next;
    return next;
  }, [entries, resolvePeerLabel]);
  // Transcript window: see TRANSCRIPT_WINDOW_TURNS. Keyed by identity so a
  // pane that navigates to another agent starts at that agent's tail again.
  const [revealedFrom, setRevealedFrom] = React.useState<
    ({ identity: string } & TranscriptWindowAnchor) | null
  >(null);
  const windowAnchor = revealedFrom && revealedFrom.identity === identity ? revealedFrom : null;
  const fullWindowStart = transcriptWindowStart(
    turns.length,
    windowAnchor,
    (id) => turns.findIndex(turn => turn.id === id),
  );
  // Explicit navigation, submissions and pending decisions must be reachable
  // even on the first frame. The complete transcript still backs Find and Copy.
  const approvalRequests = approvalSnapshot?.requests;
  const pendingHere = React.useMemo(
    () => approvalRequests?.some(request => request.origin?.identity === identity),
    [approvalRequests, identity],
  );
  // Reuse heights only for a return to this exact, immutable page of saved
  // text. Disclosures, images, decisions and live replies can change size
  // independently of the row key. Explicit navigation needs its own window.
  const receipts = useConversationReceipts(identity, turns, turnMessages);
  const savedPage = React.useMemo(() => {
    if (!windowed || !viewportKey || windowAnchor || phase || pendingHere || submittedRowId
        || markdownUrlPolicy || receipts.bySection.size || visibleLiveSpeech?.length
        || turns.length <= 2 * (TURN_FIND_BAND + MAX_FIRST_PAINT_TURNS) || turns.length > TRANSCRIPT_WINDOW_TURNS
        || !messages.every(m => (m.kind === "user" || m.kind === "agent") && !m.contextMessage && !m.mcpAppEntry
          && m.blocks?.every(b => b.type === "markdown" && !b.streaming))) return;
    const scope = JSON.stringify([viewportKey.authority, viewportKey.identity, viewportKey.conversation, viewportKey.pane]);
    return {
      source: entries, count: turns.length, scope,
      returning: turns.length > 2 * (TURN_FIND_BAND + RETURN_TURNS) && recentlyMeasured(entries, scope) && !initialTailSize(turns),
    };
  }, [windowed, viewportKey?.authority, viewportKey?.identity, viewportKey?.conversation, viewportKey?.pane,
    windowAnchor, phase, pendingHere, submittedRowId, receipts, turns, messages, entries, markdownUrlPolicy, visibleLiveSpeech]);
  const opening = useOpeningTranscript(identity, turns,
    windowed && !windowAnchor && !submittedRowId && !pendingHere, bodyRef, savedPage);
  const windowStart = opening ? turns.length - opening : fullWindowStart;
  // Of the revealed turns, only those near the viewport are mounted.
  const revealedTurns = React.useMemo(() => (windowStart > 0 ? turns.slice(windowStart) : turns), [turns, windowStart]);
  const openingReply = useOpeningReplyKey(revealedTurns, identity, conversationId, viewportKey);
  // A turn renders by its content and the day it follows (the day separator).
  const previousDays = React.useMemo(() => precedingDays(revealedTurns), [revealedTurns]);
  const turnRenderKey = React.useCallback(
    (turn: ChatTurn, index: number) => measurementKey(turn, previousDays[index]),
    [previousDays],
  );
  // A pending approval blocks the agent until someone decides it, so its
  // turn stays mounted however far away the reader is.
  // Use one placement for both window pins and the rendered cards. Keep
  // IDs stable so a streamed token doesn't invalidate earlier turns.
  const approvalIdsRef = React.useRef(new Map<string, string[]>());
  const { approvalInteractions, actionableTurnIds } = React.useMemo(() => {
    const byTurn = pendingApprovalTurns(
      revealedTurns, turn => turn.messages.map(message => message.interactionId),
      approvalRequests, identity, conversationId,
    );
    const interned = new Map<string, string[]>();
    for (const [index, ids] of byTurn) {
      const turnId = revealedTurns[index].id;
      const prior = approvalIdsRef.current.get(turnId);
      const stable = prior && prior.length === ids.length && prior.every((id, i) => id === ids[i]) ? prior : ids;
      byTurn.set(index, stable);
      interned.set(turnId, stable);
    }
    approvalIdsRef.current = interned;
    return {
      approvalInteractions: byTurn,
      actionableTurnIds: interned.size ? new Set(interned.keys()) : NO_TURN_IDS,
    };
  }, [approvalRequests, revealedTurns, identity, conversationId]);
  const turnWindow = useTurnWindow(bodyRef, revealedTurns, windowed, turnRenderKey, actionableTurnIds, actionableTurnIds.size ? undefined : savedPage);
  const revealScrollAnchorRef = React.useRef<(rowId: string) => boolean>(() => false);
  // Rail and Find can jump while expansion is suspended. Resolve against
  // the committed turns, before the controller restores a saved position.
  React.useLayoutEffect(() => {
    revealScrollAnchorRef.current = (rowId) => {
      const index = turns.findIndex((turn) => turn.messages.some((message) => (message.scrollRowId ?? message.id) === rowId));
      if (index < 0) return false;
      // Revealed but outside the mounted window: mount it where it is.
      if (index >= windowStart) return turnWindow.mount(index - windowStart);
      const target = Math.min(index, fullWindowStart);
      const turnId = target === 0 ? "" : turns[target]?.id ?? "";
      setRevealedFrom({ identity, turnId, mountedTurns: turns.length - target });
      return true;
    };
  }, [turns, windowStart, turnWindow, fullWindowStart, identity]);
  const scroll = useConversationScrollController({
    viewportRef: bodyRef, viewportKey, conversationId: identity, contentVersion: entries,
    firstRowId: revealedTurns[0]?.messages[0]?.scrollRowId ?? revealedTurns[0]?.id,
    submittedRowId,
    resolveSubmittedRowId: sourceId => {
      const message = messages.find(message => message.sourceEntryId === sourceId
        || message.id === sourceId || message.scrollRowId === sourceId);
      return message ? message.scrollRowId ?? message.id : null;
    },
    revealAnchor: (rowId) => revealScrollAnchorRef.current(rowId),
  });
  /// Reveal turns down to `firstIndex`, keeping the content under the
  /// viewport in place (same anchor as an older-history prepend).
  const revealTurnsFrom = React.useCallback(
    (firstIndex: number) => {
      const target = Math.max(0, firstIndex);
      scroll.captureBeforePrepend();
      const turnId = target === 0 ? "" : turns[target]?.id ?? "";
      setRevealedFrom({ identity, turnId, mountedTurns: turns.length - target });
    },
    [identity, turns, scroll.captureBeforePrepend],
  );
  const revealEarlier = React.useCallback(() => {
    revealTurnsFrom(fullWindowStart - TRANSCRIPT_WINDOW_STEP);
  }, [revealTurnsFrom, fullWindowStart]);

  const onLoadOlderRef = React.useRef(onLoadOlder);
  React.useLayoutEffect(() => { onLoadOlderRef.current = onLoadOlder; }, [onLoadOlder]);
  const requestOlderHistory = React.useCallback((by?: ConsoleRequestBy) => {
    scroll.captureBeforePrepend();
    onLoadOlderRef.current?.(by);
  }, [scroll.captureBeforePrepend]);
  const manuallyLoadHistory = React.useCallback(() => requestOlderHistory(), [requestOlderHistory]);
  const [historyQuery, setHistoryQuery] = React.useState<string | null>(null);
  const browseEarlier = React.useCallback(() => setHistoryQuery(""), []);
  const earlierIndex = React.useCallback((page: ConversationTimelineEntry[]) => {
    const rows = buildChatMessages(page, { resolvePeerLabel });
    return (query: string) => transcriptFindMatches(rows, query);
  }, [resolvePeerLabel]);
  React.useEffect(() => { setHistoryQuery(null); }, [identity, conversationId, viewportKey?.authority]);
  // In-app Find in transcript (Ctrl+Shift+F in the pane): reaches turns
  // the window keeps out of the DOM, which the browser's find cannot.
  const [findOpen, setFindOpen] = React.useState(false);
  // A local jump to the first match must not start a network search.
  const canAutoLoadOlder = hasOlderHistory && !loadingOlderHistory && !earlierHistory?.atLimit && !olderHistoryFailed
    && !findOpen && historyQuery === null;
  const beforeFind = React.useRef<HTMLElement | null>(null);
  const openFind = React.useCallback(() => {
    const body = bodyRef.current;
    const input = body?.parentElement?.querySelector<HTMLInputElement>(".conv__find input");
    if (input) {
      input.focus();
      input.select();
      return;
    }
    const focused = body?.ownerDocument.activeElement;
    beforeFind.current = focused instanceof HTMLElement && body?.parentElement?.contains(focused) ? focused : null;
    setFindOpen(true);
  }, []);
  const closeFind = React.useCallback(() => {
    setFindOpen(false);
    const previous = beforeFind.current;
    (previous?.isConnected ? previous : bodyRef.current)?.focus({ preventScroll: true });
    beforeFind.current = null;
  }, []);
  // Serialise only on click. The header doesn't have to re-render when
  // a token arrives and the copy action always sees the latest transcript.
  const copySource = React.useRef(messages);
  copySource.current = messages;
  const transcriptTools = React.useMemo(() => (
    <div className="conv__tools">
      <IconButton
        label="Find in transcript"
        aria-keyshortcuts="Control+Shift+F Meta+Shift+F"
        data-testid={`chat-find-open:${identity}`}
        onClick={openFind}
        title="Find in transcript (Ctrl+Shift+F)"
        icon={<Icon name="i-search" />}
      />
      <CopyInlineButton
        label="Copy transcript"
        getText={() => transcriptCopyText(copySource.current)}
      />
    </div>
  ), [identity, openFind]);
  // A found row mounts (or is revealed) through the controller's jump.
  const jumpToFound = scroll.jumpToRow;
  // Feed keyboard navigation: PageDown / PageUp on a turn moves focus to the
  // next or previous turn, revealing earlier turns at the top; Control+End
  // leaves the feed for the composer.
  const onTranscriptKeyDown = React.useCallback<React.KeyboardEventHandler<HTMLDivElement>>((event) => {
    const target = event.target as HTMLElement;
    if (!target.matches?.("[data-conversation-turn-id]") || event.altKey || event.metaKey || event.shiftKey) return;
    if (event.ctrlKey && event.key === "End") {
      event.preventDefault();
      bodyRef.current?.parentElement?.querySelector<HTMLTextAreaElement>('textarea[data-testid^="chat-composer"]')?.focus();
      return;
    }
    if (event.ctrlKey || (event.key !== "PageDown" && event.key !== "PageUp")) return;
    const index = turns.findIndex((turn) => turn.id === target.dataset.conversationTurnId);
    const next = index + (event.key === "PageDown" ? 1 : -1);
    if (index < 0 || next < 0 || next >= turns.length) return;
    event.preventDefault();
    if (next < windowStart && opening) {
      // Anchor the staged reveal to the keyboard destination. Restoring
      // the old reading position would scroll the focused turn out of view.
      const first = turns[next].messages[0];
      scroll.jumpToRow(first.scrollRowId ?? first.id);
    } else if (next < windowStart) revealEarlier();
    turnWindow.focusTurn(turns[next].id);
  }, [turns, windowStart, opening, scroll.jumpToRow, revealEarlier, turnWindow]);
  const onBodyScroll = React.useCallback<React.UIEventHandler<HTMLDivElement>>(
    (event) => {
      if (event.currentTarget.scrollLeft !== 0) {
        event.currentTarget.scrollLeft = 0;
      }
      if (event.currentTarget.scrollTop > HISTORY_TRIGGER_PX) return;
      if (windowStart > 0) {
        revealEarlier();
        return;
      }
      // A scroll is not a person's act the console can tell from its own
      // (a restored position, a jump to a row): the read it starts is the
      // console's own.
      if (canAutoLoadOlder) {
        requestOlderHistory(AUTOMATIC);
      }
    },
    [windowStart, revealEarlier, canAutoLoadOlder, requestOlderHistory],
  );
  const state = agent && agentStateWord(agent);
  const empty = messages.length === 0 && !isLoadingHistory && !phase && !visibleLiveSpeech?.length && !hasOlderHistory;
  const hold = empty ? conversationHold(agent) : null;
  // The tool the header names while the agent runs one.
  const runningTool = React.useMemo(
    () => (phase === "tool-executing" ? runningToolOf(entries) : null),
    [phase, entries],
  );
  const modelSeesImages = agent?.model_capabilities?.image_input === true;
  // An image is taken where the model sees images and a message with a file
  // is served for this agent. Where it is not served, nothing is staged and
  // nothing with a file is sent: the footer and a refused drop say why.
  const imagesNotOffered = !readOnly && modelSeesImages && Boolean(imagesUnavailableReason);
  // Access control can grant view without send; `false` means the runtime
  // explicitly withheld the send affordance. Unknown (absent) stays sendable.
  const sendWithheld = accessEnforcing && agent?.affordances?.can_send_message === false;
  const canAttachImages = !readOnly && !sendWithheld && modelSeesImages && !imagesUnavailableReason;
  const fileInputRef = React.useRef<HTMLInputElement>(null);
  const uploading = React.useRef(false);
  const [dragActive, setDragActive] = React.useState(false);
  const [attachmentError, setAttachmentError] = React.useState<string | null>(null);
  const resolvedDraftBlobRefs = React.useRef("");

  const railRef = React.useRef<HTMLElement | null>(null);
  const [railHeight, setRailHeight] = React.useState<number | null>(null);
  const [touchRail, setTouchRail] = React.useState(false);
  React.useEffect(() => {
    const nav = railRef.current;
    const body = bodyRef.current;
    const pane = body?.parentElement;
    if (!nav || !body || !pane || typeof ResizeObserver === "undefined") return;
    const coarse = window.matchMedia?.("(pointer: coarse)");
    const updatePointer = () => setTouchRail(!!coarse?.matches);
    updatePointer();
    coarse?.addEventListener?.("change", updatePointer);
    const measureBand = () => {
      const paneBounds = pane.getBoundingClientRect();
      const bodyBounds = body.getBoundingClientRect();
      // Keep the entire hit area of Jump to latest clear, including when
      // the keyboard or a split makes the transcript only a few lines tall.
      const short = bodyBounds.height < 160;
      const top = bodyBounds.top - paneBounds.top + pane.scrollTop + (short ? 8 : 16);
      const gutter = short ? (scroll.awayFromEnd ? 58 : 8) : 64;
      const bottom = paneBounds.bottom - bodyBounds.bottom - pane.scrollTop + gutter;
      nav.style.top = `${top}px`;
      nav.style.bottom = `${bottom}px`;
      // Turn previews cap their width to the pane. The pane is deliberately
      // not a size container (see .conv__head-frame), so publish its width.
      nav.style.setProperty("--conv-pane-inline-size", `${bodyBounds.width}px`);
      // The rail's height is what its two offsets leave of the pane: the
      // rail has no padding and no border, and the pane (`.conv`) no border.
      // It is worked out here and not observed on the rail, which this
      // callback itself resizes after the frame's layout: where the
      // transcript alone had changed height (the pane kept its size), that
      // observation could not be delivered in the same frame, and the
      // browser reported a resize observer loop for it. Where nothing is
      // laid out (jsdom) the height stays unmeasured.
      if (paneBounds.height <= 0) return;
      const height = Math.max(0, paneBounds.height - top - bottom);
      setRailHeight((current) => (current === height ? current : height));
    };
    const observer = new ResizeObserver(() => measureBand());
    measureBand();
    observer.observe(body);
    observer.observe(pane);
    return () => {
      observer.disconnect();
      coarse?.removeEventListener?.("change", updatePointer);
    };
  }, [turns.length > 1, scroll.awayFromEnd]);

  // The rail is a scrubber for a transcript taller than its pane. When every
  // turn already fits there is nothing to navigate, and a column of ticks
  // floating beside the conversation reads as a rendering glitch, so it is
  // hidden (kept mounted: hidden buttons are neither painted nor focusable).
  // `null` until measured, so layout-free renders keep the rail.
  const [transcriptOverflows, setTranscriptOverflows] = React.useState<boolean | null>(null);
  React.useEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    const measure = () => setTranscriptOverflows(body.scrollHeight > body.clientHeight + 1);
    if (typeof ResizeObserver === "undefined") { measure(); return; }
    // Content changes on every streamed token. Reading scrollHeight here
    // forced a layout of the whole transcript each time; a new observer's
    // first callback runs after the frame's layout instead.
    const observer = new ResizeObserver(measure);
    observer.observe(body);
    return () => observer.disconnect();
  }, [messages, visibleLiveSpeech, phase]);

  const turnRail = turns.length > 1 ? (
    <TurnRail body={bodyRef} nav={railRef} identity={identity} turns={turns} slots={turnWindow.slots}
      height={railHeight} touch={touchRail} overflowing={transcriptOverflows} onJump={jumpToFound} />
  ) : null;

  function addFiles(fileList: FileList | File[]) {
    if (readOnly || !canAttachImages) return;
    const files = dedupeComposerImageFiles(Array.from(fileList));
    const stagedKeys = new Set(staged.map(item => composerImageFileKey(item.file)));
    const accepted: StagedAttachment[] = [];
    let error: string | null = null;
    for (const file of files) {
      if (!ALLOWED_IMAGE_TYPES.has(file.type)) {
        error = "Unsupported image type";
        continue;
      }
      if (file.size > MAX_ATTACHMENT_BYTES) {
        error = "Image exceeds 25 MiB";
        continue;
      }
      if (stagedKeys.has(composerImageFileKey(file))) continue;
      if (staged.length + accepted.length >= MAX_ATTACHMENTS) {
        error = `Maximum ${MAX_ATTACHMENTS} images`;
        break;
      }
      accepted.push({
        id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
        file,
        previewUrl: URL.createObjectURL(file),
      });
    }
    onStagedChange((current) => {
      const currentKeys = new Set(current.map((item) => composerImageFileKey(item.file)));
      const append: StagedAttachment[] = [];
      for (const item of accepted) {
        const key = composerImageFileKey(item.file);
        if (currentKeys.has(key)) {
          URL.revokeObjectURL(item.previewUrl);
          continue;
        }
        currentKeys.add(key);
        if (current.length + append.length >= MAX_ATTACHMENTS) {
          URL.revokeObjectURL(item.previewUrl);
          continue;
        }
        append.push(item);
      }
      return [...current, ...append];
    });
    setAttachmentError(error);
  }

  function removeAttachment(id: string, button: HTMLButtonElement) {
    // The following preview will take this one's place. At the end,
    // go back one image, or to Attach when the strip disappears.
    if (button.ownerDocument.activeElement === button) {
      const tile = button.parentElement;
      const neighbor = tile?.nextElementSibling ?? tile?.previousElementSibling;
      const target = neighbor?.querySelector("button")
        ?? button.closest(".composer__shell")?.querySelector<HTMLButtonElement>(".composer__attach");
      target?.focus({ preventScroll: true });
    }
    setAttachmentError(null);
    onStagedChange((current) => {
      const removed = current.find((item) => item.id === id);
      if (removed) URL.revokeObjectURL(removed.previewUrl);
      return current.filter((item) => item.id !== id);
    });
  }

  React.useEffect(() => {
    if (!canAttachImages) return;
    const refs = consoleBlobReferencesFromText(liveDraftRef.current);
    if (refs.length === 0) {
      resolvedDraftBlobRefs.current = "";
      return;
    }
    const signature = refs.map((ref) => ref.href).join("\n");
    if (signature === resolvedDraftBlobRefs.current) return;

    let cancelled = false;
    const timer = window.setTimeout(() => {
      void (async () => {
        const files: File[] = [];
        const seen = new Set<string>();
        for (const ref of refs) {
          if (seen.has(ref.href)) continue;
          seen.add(ref.href);
          const file = await fileFromConsoleBlobUrl(ref.href);
          if (file) files.push(file);
        }
        if (cancelled) return;
        if (files.length > 0) {
          resolvedDraftBlobRefs.current = signature;
          addFiles(files);
          setDraft(stripConsoleBlobReferencesFromText(liveDraftRef.current, refs));
          publishDraft();
        } else {
          setAttachmentError("No usable image found");
        }
      })();
    }, 350);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [canAttachImages, liveDraftTick, publishDraft, setDraft]);

  const submitComposerRef = React.useRef<() => Promise<void>>(async () => {});
  const submitComposer = React.useCallback(() => submitComposerRef.current(), []);
  submitComposerRef.current = async function submitComposerNow() {
    if (staged.length && (sending || uploading.current)) return;
    if (staged.length > 0 && !canAttachImages) {
      setAttachmentError(voiceActive ? "Background agent cannot read image attachments." : "model cannot see images");
      return;
    }
    if (readOnly || sendWithheld) {
      return;
    }
    const text = liveDraftRef.current;
    const submittedRevision = liveDraftRevisionRef.current;
    if (!text.trim() && staged.length === 0) {
      return;
    }
    const files = staged.map((item) => item.file);
    // The submitted text must not be re-published as a draft by a pending
    // debounce after the send cleared it; hold the publish until we know.
    if (publishDraftTimerRef.current !== null) {
      window.clearTimeout(publishDraftTimerRef.current);
      publishDraftTimerRef.current = null;
    }
    const setComposerText = (value: string) => {
      liveDraftRef.current = value;
      lastPublishedDraftRef.current = value;
      externalSeqRef.current += 1;
      setExternalValue({ value, at: externalSeqRef.current });
    };
    // Text-only sends empty the composer synchronously, in the same update
    // as the parent's queue or send bookkeeping, so a busy runtime cannot
    // freeze the visible composer with the submitted text still in it; the
    // text comes back if the send is refused. Sends with attachments keep
    // the text until the upload succeeded.
    const clearedEarly = files.length === 0;
    if (clearedEarly) setComposerText("");
    const restoreIfUntouched = () => {
      if (clearedEarly && liveDraftRevisionRef.current === submittedRevision) setComposerText(text);
    };
    if (files.length) uploading.current = true;
    try {
      const sent = await onSend(files, text);
      if (sent) {
        setQuoteError(null);
        staged.forEach((item) => URL.revokeObjectURL(item.previewUrl));
        onStagedChange((current) => current.filter((item) => !files.includes(item.file)));
        setAttachmentError(null);
        if (!clearedEarly && liveDraftRevisionRef.current === submittedRevision) setComposerText("");
        // Persist the live surviving draft even when the synchronous clear
        // already updated lastPublishedDraftRef. The parent must not guess
        // whether a newer, possibly identical, draft belongs to this send.
        if (publishDraftTimerRef.current !== null) {
          window.clearTimeout(publishDraftTimerRef.current);
          publishDraftTimerRef.current = null;
        }
        lastPublishedDraftRef.current = liveDraftRef.current;
        onDraftChangeRef.current(liveDraftRef.current);
        return;
      }
      restoreIfUntouched();
      publishDraft();
    } catch {
      setAttachmentError(files.length ? "Send failed. Images kept." : "Send failed. Try again.");
      restoreIfUntouched();
      publishDraft();
    } finally {
      if (files.length) uploading.current = false;
    }
  };
  // Who may see this side chat, as the server decided it for this viewer.
  const sideChatAudience = sideChatOfLabel ? sideChatAudienceText(agent, sideChatOfLabel) : null;

  return (
    <ConversationPresentationProvider labels={presentationLabels} viewportKey={viewportKey} autoFold={scroll.mode === "following-end"}>
    <ConversationBlobReaderProvider reader={blobReader}>
    <ChatTeamNotLoadedContext.Provider value={teamNotLoaded}>
    <ChatAppsUnavailableContext.Provider value={appsUnavailableReason}>
    <div
      className="conv"
      data-finding={findOpen || undefined}
      data-live-view={voiceSlot ? voiceLayout ?? "strip" : undefined}
      data-testid={`chat-pane:${identity}`}
      onKeyDown={(event) => {
        if (event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229) return;
        if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === "f") {
          if ((event.target as HTMLElement).closest("[role=dialog], [role=menu], .cc-popover")) return;
          event.preventDefault();
          openFind();
        }
      }}
    >
      <ChatHeader
        identity={identity}
        agentLabel={agentLabel}
        agent={agent}
        phase={phase}
        toolName={runningTool?.name}
        toolCallId={runningTool?.callId}
        toolPeer={runningTool?.peer}
        compact={headerVariant === "compact"}
        transcriptTools={transcriptTools}
        onInspect={onInspect}
        inspectLabel={inspectLabel}
        onForkSideChat={onForkSideChat}
        forkSideChatLabel={forkSideChatLabel}
        forkSideChatDisabledReason={forkSideChatDisabledReason}
        onStopRun={onStopRun}
        stopRunLabel={stopRunLabel}
        onRespawn={agent?.affordances?.can_respawn ? onRespawn : undefined}
        respawnLabel={respawnLabel}
        onRetire={agent?.affordances?.can_retire ? onRetire : undefined}
        retireLabel={retireLabel}
      />
      {sideChatOfLabel ? (
        <div className="conv__notice conv__notice--side-chat" role="note" data-testid={`side-chat-banner:${identity}`}>
          <span className="conv__notice-icon" aria-hidden="true"><Icon name="i-branch" /></span>
          <span className="conv__notice-text">
            Side chat of <strong><SideChatSourceName id={agent?.side_chat_of} label={sideChatOfLabel} /></strong>. It started from the agent's conversation; the agent itself is unchanged.
            {sideChatAudience ? (
              <>
                {" "}
                <span data-testid={`side-chat-audience:${identity}`}>{sideChatAudience}</span>
              </>
            ) : null}
          </span>
          {onCloseSideChat ? (
            <Button size="sm" className="conv__notice-action" icon={<Icon name="i-close" />} onClick={onCloseSideChat}
              aria-label={closeSideChatLabel} data-testid={`side-chat-close:${identity}`}>
              {closeSideChatLabel}
            </Button>
          ) : null}
        </div>
      ) : null}
      {sideChatNotice ? (
        <div className="conv__notice" role="status" data-testid={`side-chat-notice:${identity}`}>
          <StatusMark tone="info" className="conv__notice-mark" />
          <span className="conv__notice-text">{sideChatNotice}</span>
        </div>
      ) : null}
      {runStopNotice ? (
        <div className="conv__notice" role="status" data-testid={`run-stop-notice:${identity}`}>
          <StatusMark tone="neutral" className="conv__notice-mark" />
          <span className="conv__notice-text">{runStopNotice}</span>
        </div>
      ) : null}
      {findOpen ? (
        <LiveTranscriptFind
          key={identity}
          identity={identity}
          messages={messages}
          onEarlier={earlierHistory ? setHistoryQuery : undefined}
          bodyRef={bodyRef}
          onJump={jumpToFound}
          onClose={closeFind}
        />
      ) : null}
      <TranscriptView
        receipts={receipts}
        openingReply={openingReply}
        emptyState={empty ? (
          <EmptyState
            illustration="conversation"
            className="conv__empty"
            title="No messages yet"
            body={hold ?? (readOnly || sendWithheld ? "New messages will appear here." : `Send a message to ${agentLabel} to start the conversation.`)}
            action={hold && onInspect ? <Button size="sm" onClick={onInspect}>{inspectLabel}</Button> : undefined}
          />
        ) : null}
        identity={identity}
        agentLabel={agentLabel}
        turns={turns}
        messages={messages}
        phase={phase}
        liveSpeech={visibleLiveSpeech}
        workGraphActions={workGraphActions}
        isLoadingHistory={isLoadingHistory}
        hasOlderHistory={hasOlderHistory}
        loadingOlderHistory={loadingOlderHistory}
        olderHistoryFailed={olderHistoryFailed}
        onBrowseEarlier={earlierHistory?.atLimit ? browseEarlier : undefined}
        windowStart={windowStart}
        windowedTurns={revealedTurns}
        submittedRowId={submittedRowId}
        approvalInteractions={approvalInteractions}
        previousDays={previousDays}
        onRevealEarlier={revealEarlier}
        bodyRef={bodyRef}
        onScroll={onBodyScroll}
        onRequestOlderHistory={manuallyLoadHistory}
        markdownUrlPolicy={markdownUrlPolicy}
        conversationId={conversationId}
        approvalSnapshot={approvalSnapshot}
        onApprovalDecision={onApprovalDecision ? stableApprovalDecision : undefined}
        turnWindow={turnWindow}
        onTranscriptKeyDown={onTranscriptKeyDown}
      />
      {turnRail}
      {scroll.revealingAnchor ? <div className="conv__history-status" role="status">Restoring earlier position...</div> : null}
      {scroll.missingAnchor ? <div className="conv__history-status" role="status">Earlier position is unavailable. Load older history to see more.</div> : null}
      {onQuoteSelection ? <QuoteSelectionAction key={`${identity}:${conversationId ?? ""}:${viewportKey?.authority ?? ""}`} viewportRef={bodyRef} onQuote={onQuoteSelection} onError={setQuoteError} disabled={readOnly} /> : null}
      {scroll.awayFromEnd ? <JumpToLatest onClick={scroll.jumpToLatest} working={phase !== null} /> : null}
      {stackSlot}
      {voiceSlot ? (
        <div className="conv__voice">
          {typeof voiceSlot === "function" ? voiceSlot(visibleLiveSpeech) : voiceSlot}
        </div>
      ) : null}
      <div className="composer">

        {quoteError ? <p role="alert">{quoteError}</p> : null}
        {contextSlot}
        <div
          className={`composer__shell${dragActive && canAttachImages ? " is-drag-active" : ""}`}
          onDragLeave={() => setDragActive(false)}
          onDragOver={(event) => {
            if (!canAttachImages) {
              // The shell stays the place a file may be dropped on, so the
              // drop comes here to be refused and is not the browser's.
              if (imagesNotOffered || (!readOnly && event.dataTransfer.types.includes("Files"))) event.preventDefault();
              return;
            }
            event.preventDefault();
            setDragActive(true);
          }}
          onDrop={(event) => {
            if (!canAttachImages) {
              // An image for an agent no image is taken for: it is not left to
              // the browser to open, and the reason is said.
              if (!readOnly && (event.dataTransfer.files.length || imageTransferPayloadHasImage(collectImageTransferPayload(event.dataTransfer)))) {
                event.preventDefault();
                if (imagesNotOffered) setAttachmentError(imagesUnavailableReason);
              }
              return;
            }
            event.preventDefault();
            setDragActive(false);
            const payload = collectImageTransferPayload(event.dataTransfer);
            void imageFilesFromTransferPayload(payload).then((files) => {
              if (files.length > 0) {
                addFiles(files);
              } else {
                setAttachmentError("No usable image found");
              }
            });
          }}
          onPaste={(event) => {
            if (!canAttachImages) {
              // Pasted words go into the composer as ever; a pasted image is not taken.
              if (imagesNotOffered && imageTransferPayloadHasImage(collectImageTransferPayload(event.clipboardData))) {
                event.preventDefault();
                setAttachmentError(imagesUnavailableReason);
              }
              return;
            }
            const payload = collectImageTransferPayload(event.clipboardData);
            if (imageTransferPayloadHasImage(payload)) {
              event.preventDefault();
              void imageFilesFromTransferPayload(payload).then((files) => {
                if (files.length > 0) {
                  addFiles(files);
                } else {
                  setAttachmentError("No usable image found");
                }
              });
            }
          }}
        >
          {staged.length > 0 && (
            <div className="composer__attachments" role="list" aria-label="Attached images">
              {staged.map((item) => (
                <div className="composer__attachment" role="listitem" key={item.id}>
                  <img alt={item.file.name} title={item.file.name} src={item.previewUrl} />
                  <button
                    aria-label="Remove attachment"
                    title={`Remove ${item.file.name}`}
                    onClick={event => removeAttachment(item.id, event.currentTarget)}
                    type="button"
                  >×</button>
                </div>
              ))}
            </div>
          )}
          <ComposerTextarea
            identity={identity}
            agentLabel={agentLabel}
            agentRole={agent?.role ?? null}
            initialValue={draft}
            externalValue={externalValue}
            readOnly={readOnly}
            sendWithheld={sendWithheld}
            voiceActive={voiceActive}
            voiceDisabled={voiceDisabled}
            voiceChecking={voiceChecking}
            onVoiceToggle={onVoiceToggle}
            voiceUnavailableReason={voiceUnavailableReason}
            onVoiceUnavailable={onVoiceUnavailable}
            stagedCount={staged.length}
            fileInputRef={fileInputRef}
            canAttachImages={canAttachImages}
            sending={sending}
            sendLabel={sendLabel}
            onLiveChange={onLiveChange}
            onBlur={publishDraft}
            onSubmit={submitComposer}
          />
          {canAttachImages && (
            <input
              ref={fileInputRef} type="file" multiple hidden
              aria-label="Choose images" accept={Array.from(ALLOWED_IMAGE_TYPES).join(",")}
              onChange={event => {
                const input = event.currentTarget;
                if (input.files?.length) addFiles(input.files);
                input.value = "";
              }}
            />
          )}
        </div>
        <div className="composer__footer">
          <span className="composer__fact composer__to">To: <b title={identity}>{agentLabel}</b></span>
          {voiceActive && <FooterFact>text to background agent</FooterFact>}
          {/* The role, unless it only repeats the name ("To: Coordinator"). */}
          {agent?.role && humanizeEnum(agent.role).toLowerCase() !== agentLabel.trim().toLowerCase() && (
            <FooterFact><span className="composer__role" title={humanizeEnum(agent.role)}>{humanizeEnum(agent.role)}</span></FooterFact>
          )}
          {/* “Running” and “active” describe membership even when the agent is idle.
              Reserve the activity mark and wording for the actual reply. */}
          {state && state !== "running" && state !== "active" && (
            <FooterFact tone={statusTone(state)}>{humanizeEnum(state)}</FooterFact>
          )}
          {/* What the agent is doing: its mark is the accent (happening now),
              its words stay in the footer's meta ink. */}
          {phase && <FooterFact tone="live">{responsePhaseWords(phase)}</FooterFact>}
          {readOnly && <FooterFact tone="locked">view only</FooterFact>}
          {!readOnly && sendWithheld && <FooterFact tone="locked">send not permitted</FooterFact>}
          {!readOnly && !modelSeesImages && <FooterFact>{voiceActive ? "no image attachments" : "model cannot see images"}</FooterFact>}
          {imagesNotOffered && <FooterFact>{IMAGES_NOT_OFFERED_FACT}</FooterFact>}
          {attachmentError && <FooterFact tone="crit"><span role="alert">{attachmentError}</span></FooterFact>}
        </div>
      </div>
    </div>
    {historyQuery !== null && earlierHistory && (
      <EarlierHistoryDialog
        source={earlierHistory}
        initialQuery={historyQuery}
        indexPage={earlierIndex}
        agentLabel={agentLabel}
        onClose={() => setHistoryQuery(null)}
      >
        {page => <EarlierMessages entries={page} identity={identity} resolvePeerLabel={resolvePeerLabel} markdownUrlPolicy={markdownUrlPolicy} />}
      </EarlierHistoryDialog>
    )}
    </ChatAppsUnavailableContext.Provider>
    </ChatTeamNotLoadedContext.Provider>
    </ConversationBlobReaderProvider>
    </ConversationPresentationProvider>
  );
}
