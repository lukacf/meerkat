import { ConsoleMcpAppsProvider, type ConsoleMcpAppsHost } from "@console-components";
import { createNativeMcpAppsHost } from "./mcp-apps/native-host";
import { useConsolePanels, createConsolePanelService, bindConsolePanelService } from "./lib/custom-panels";
import { ConsolePanelsProvider, ConsoleCustomPanel } from "@console-components";
import {
  MOB_VIEW_STORAGE_PREFIX,
  SIDEBAR_AGENT_PINS_STORAGE_PREFIX,
  consoleCustomPanelTarget,
  consoleMobTree,
  memberNameInMob,
  mobCreatorNamer,
  mobFullName,
  openConsoleDockTarget,
  nestedMobIds,
  readConsoleMobView,
  resolveConsoleMobChoice,
  topologyInMobs,
  writeConsoleMobView,
  type ConsoleMobNode,
  type MemberDoor,
  AUTOMATIC,
  ConsoleMobNotLoadedError,
  hostListAgentWords,
  hostListAgentWordsOf,
  hostListNameCheck,
  memberMobId,
  memberRowKeyOf,
  type ConsoleRequestBy,
  type ConsolePanelDefinition,
  type ConsolePanelContext,
  type ConsolePanelService,
} from "@console-core";
import { createScheduleReads } from "./lib/schedule-reads";
import { ScheduleLinkReview } from "./panels/ScheduleLinkReview";
import { scheduleRecipient, type ScheduleLink } from "./lib/schedule-link";
import { agentDirectoryBehindDoor } from "./lib/door-agent-directory";
import { alertsWithPlacedAgents, approvalsWithPlacedAgents, attentionWithPlacedAgents, auditWithPlacedAgents, questionSetsWithPlacedAgents } from "./lib/host-list-agents";
import { withConsoleSendStorageLock } from "./lib/send-storage-lock";
import { workGraphOwnerMember, workGraphOwnerMob } from "./lib/workgraph-layout";
import {
  framesAfterIdleWatermark,
  consoleFrameKey,
  decideIdleSettlement,
  idleSettleClock,
  idleWatermarkFor,
  type IdleArm,
  isAfterIdleWatermark,
  type IdleWatermark,
} from "./lib/idle-reconcile";
import React from "react";
import { SHARED_CONSOLE_RUNTIME_ID, selectedPanelRuntime, scopedPanelParams, framesForPanelRuntime, loadPanelRuntimeSelection, savePanelRuntimeSelection } from "./lib/panel-runtime";
import "@console-components/styles";
import "./console-host.css";
import { mcpAvailability, type McpAvailability } from "./lib/personal-mcp";

import {
  ConsoleActivityRail,
  ConsoleComposer,
  ConsoleDock,
  ConsoleSidebar,
  TopologyPanel,
  type TopologyPanelProps,
  ConsoleWorkbench,
  ConsoleTransportStatus,
  useConsoleDockController,
} from "@console-components";
import type { AgentDirectory, ConversationBlobReader, MarkdownUrlPolicy, WorkGraphCardActions } from "@console-components";
import { AgentDirectoryProvider, EmptyState, LoadingState, PanelBody, PanelDensityDefaultProvider, PanelHeader, PanelShell, agentDisplayName, createAgentDirectory } from "@console-components";
import { forgetOwnSends, rememberOwnCallerScope, rememberOwnSend } from "./lib/turn-origin";
import type {
  ConsoleDockState,
  ConsoleTransportState,
  PendingApprovalResource,
  PendingApprovalSnapshot,
  ConsoleWorkbenchTarget,
  ConversationTimelineEntry,
  IdentityInspectViewState,
  IdentityStatusRow,
  TopologyMutationIntent,
  TopologyOperationReceipt,
  HostAttentionSnapshot,
  HostAttentionSourceConfig,
  ApprovalViewer,
  ConsoleAttentionItem,
  ConsoleAttentionPolling,
  ConsoleAttentionSnapshot,
} from "@console-core";
import {
  collectConsoleDockPanelIds,
  consoleMobStatus,
  createPendingApprovalResource,
  identityStateLabel,
  startConsoleAttentionPolling,
  startHostAttentionPolling,
  migrateConsoleWorkbenchTarget,
  normalizeConsoleDockState,
  normalizeIdentityInspectViewState,
  ConsoleActivityProjection,
  topologyMutationIntent,
} from "@console-core";

import {
  agentDisplayTitle,
  buildConsoleIdentityAliasMap,
  canonicalConsoleIdentityFromMap,
  internAgents,
  normalizeAgents,
  prepareRosterNames,
  type ConsoleIdentityAliasMap,
} from "./lib/agents";
import {
  buildControlTarget,
  buildDockTarget,
  buildInspectTarget,
  buildPanelConversationKey,
  buildRoutingSectionView,
  buildWorkGraphOperatorResultFrame,
  createUserEntry,
  createWorkGraphHydrationGate,
  appendOptimisticConversationEntry,
  buildOperatorPanelTarget,
  deriveTimelineEntries,
  framesContainWorkGraphCards,
  inferResponsePhaseFromFrames,
  mapFramesToTimelineEntries,
  operatorPanelPath,
  optimisticUserMessageForPanel,
  resolvePanelResponsePhase,
  systemNoticeClearsBusyState,
  type MetaDockTarget,
  type OptimisticUserMessage,
  type TimelineDerivation,
} from "./lib/adapters";
import { accessSaveFailure, errorMessage, httpStatusCode, jsonRpcErrorCode } from "./lib/errors";
import { retirementCleanupWarning, retirementFailure, retirementObservation, type RetirementNotice } from "./lib/retirement";
import { workPanelAssignees, workPanelReassignRefusal } from "./lib/work-panel-door";
import { createCompletionCheck, createExperienceRefresh, createPanelRefreshFlight, experienceSignal, type ExperienceSignal } from "./lib/experience-refresh";
import { sanitizeConversationEntries } from "./lib/conversation-visibility";
import {
  DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
} from "./lib/network";
import {
  CONSOLE_COMMAND_NAMES,
  ConsoleCapabilityUnavailableError,
  consoleCommandMethod,
  createHttpConsoleTransport,
  createMetaConsoleController,
  type ConsoleWhoami,
  type MetaConsoleTransport,
} from "./lib/headless";
import { announceConsoleCaller, consoleCallerFailure, createConsoleInstanceCaller, subscribeConsoleCaller } from "./lib/console-caller";
import { useListedGatewayStates } from "./lib/use-listed-gateway-states";
import { KitGlyph } from "../../packages/console-components/src/panel-kit/glyphs";
import { GatewayStrip } from "./panels/GatewayStrip";
import { consolePageOrigin, listedGatewayConsoleUrl, listedGatewaysOf, noteListedGateways, type ListedGateway } from "../../packages/console-core/src/listed-gateways";
import { adoptSharedSectionPreferences, rememberPreferenceScope } from "./lib/preference-scope";
import {
  WORKGRAPH_CONFLICT_CODE,
  WORKGRAPH_UNOBSERVED_REVISION_MESSAGE,
  workGraphMayRelease,
  workGraphConflictRefreshRequest,
} from "./lib/workgraph-actions";
import {
  WORKGRAPH_COUNT_AGE_MS, WORKGRAPH_INITIAL_PAGES,
  hasUnloadedFailures, readWorkGraphActivity, readWorkGraphPanel, readWorkGraphWorkingSet, workGraphItemReadRefused,
  type WorkGraphPanelRead, type WorkGraphPanelReadMemory,
} from "./lib/workgraph-read";
import {
  createWorkGraphReadQueue, createWorkGraphRefreshSchedule, type WorkGraphReadMode,
  type WorkGraphRefreshCause, type WorkGraphRefreshSchedule,
} from "./lib/workgraph-refresh";
import { createConsoleId } from "./lib/id";
import {
  createConsoleTopologyMutationRequest,
  executeConsoleTopologyMutation,
  prepareConsoleTopologyQuery,
  mergeTopologyOperationReceipt,
  pendingTopologyReceipt,
  resolveAmbiguousConsoleTopologyMutation,
  type ConsoleTopologyControlCapabilities,
  type ConsoleTopologyRpcOperation,
  topologyAgentChatActions,
  topologyNodeAgent,
  topologyTeamKey,
} from "./lib/topology";
import {
  backfillTopologyLedger,
  EMPTY_TOPOLOGY_RELATIONS,
  readTopologyRelations,
  TOPOLOGY_BACKFILL_WINDOW_MS,
  topologyAgentStatus,
  topologyGrouping,
  topologyWiringRoles,
  type ConsoleTopologyRelationsState,
} from "./lib/topology-relations";
import { ConsoleNotices } from "./panels/ConsoleNotices";
import { PaneResizer, useWorkbenchLayout } from "./panels/workbench-layout";
import { activeRunIdFromFrames, describeRunStopReceipt, parseRunStopResult, runStopOffered } from "./lib/run-stop";
import {
  findSideChatAgent,
  inactiveInstructionNotice,
  parseSideChatForkResult,
  resetOffered,
  restartOffered,
  sideChatAlias,
  sideChatForkBlockedReason,
  sideChatForkErrorMessage,
  sideChatForkOffered,
  sideChatSource,
  sideChatSourceMemberId,
} from "./lib/side-chat";
import {
  NO_CONSOLE_SCHEDULES,
  CONSOLE_SCHEDULE_COMMANDS,
  consoleScheduleEditing,
  consoleScheduleOffer,
  scheduleErrorOfAnotherTeam,
  type ConsoleScheduleCommand,
  type ConsoleScheduleOffer,
} from "./lib/schedules";
import { resolveConsoleReadOnlyOverride } from "./lib/read-only-override";
import { Icon, SpriteSheet } from "./icon";
import type {
  ConsoleAccessConfig,
  ConsoleAccessEditBase,
  ConsoleAccessSaveFailure,
  ConsoleAccessRule,
  ConsoleAccessStatus,
  ConsoleActionsUiConfig,
  ConsoleAgent,
  ConsoleExperience,
  ConsoleFrame,
  ConsoleGatingActionPayload,
  ConsoleReplayUnavailablePayload,
  ConsoleTimelinePage,
  MemoryAuditVerdictEntry,
  MemoryDreamRun,
  MemoryDreamRunSheet,
  MemoryEvidenceRef,
  MemoryFullRecord,
  MemoryHarvestEntry,
  MemoryLedgerEntry,
  MemoryPanelAuditVerdictsResult,
  MemoryPanelDreamRunsResult,
  MemoryPanelDreamsResult,
  MemoryPanelHarvestsResult,
  MemoryPanelInjectionsResult,
  MemoryPanelOverviewResult,
  MemoryPanelProposalsResult,
  MemoryPanelQuarantineResult,
  MemoryPanelRecord,
  MemoryPanelRecordResult,
  MemoryPanelRecordsResult,
  MemoryPendingPromotion,
  MemoryProposalEntry,
  MemoryForgetInScopeResult,
  MemoryPurgeResult,
  MemoryQuarantineDecideResult,
  MemoryQuarantineVerdict,
  WorkGraphEventsResult,
  WorkGraphSnapshotResult,
} from "./types";
import {
  type IdentityLogCore,
  createIdentityLogCore,
  cursorSeq,
  extendTimelineCursors,
  hasSortedPrefix,
  mergeFrameUpdate,
  pushFrame,
  resetIdentityLogCore,
  sortedEvents,
  trimIdentityLogCore,
} from "./lib/identity-log";
import { TimelinePanel } from "./panels/TimelinePanel";
import { OperatorPanel } from "./panels/OperatorPanel";
import { GatingInboxPanel } from "./panels/GatingInboxPanel";
import { decisionCardsOf, decisionPageCursor, decisionPageParams, keepDecisionRenderings, mergeDecisionCards, refreshDecisionWindow, renderingOf, type DecisionCardView, type OwnDecisionWithdrawal } from "./panels/decision-cards";
import { AccessPanel, type AccessPreviewResult } from "./panels/AccessPanel";
import {
  MemoryPanel,
  memoryFramePivot,
  memoryListingOutcome,
  memoryNotSetUp,
  memoryScopeParam,
  memorySectionOutcome,
  quarantinedCount,
  visibleOverviewScopes,
  teamName,
  type MemoryPanelProps,
  type MemoryRecordDetail,
} from "./panels/MemoryPanel";
import { TeamPanel } from "./panels/TeamPanel";
import { RosterPanel } from "./panels/RosterPanel";
import { agentIdentityControls, identityChangeFlags, parseAgentRecord, refusalDetail, refusalSentence } from "./lib/identity-changes";
import { useIdentityChanges, type IdentityCommand } from "./lib/use-identity-changes";
import { AgentRecordFacts } from "./panels/IdentityChangePanels";
import { AgentDetailsPanel, AgentInboxSection, type AgentWorkItem } from "./panels/AgentDetailsPanel";
import { inboxWithSenderKeys, memberInboxOffered, parseMemberInbox } from "./lib/member-inbox";
import { HealthPanel } from "./panels/HealthPanel";
import type { ConsoleHealthSnapshot, WorkGraphWireItem } from "./types";
import { SchedulesSection } from "./panels/SchedulesSection";
import { SchedulesPanel } from "./panels/SchedulesPanel";
import { WorkOrderObservations } from "./lib/work-order-observations";
import { trendFrames } from "./lib/trend-frames";
import { FilesPanel } from "./panels/FilesPanel";
import { DecisionLedgerPanel } from "./panels/DecisionLedgerPanel";
import { decisionLedgerOffer, useDecisionLedger, type DecisionLedgerSource } from "./lib/decision-ledger";
import { WorkOrdersPanel, type WorkOrderActKeys } from "./panels/WorkOrdersPanel";
import { createWorkOrderItemTitles, type WorkOrderItemTitles } from "./lib/work-order-item-titles";
import {
  NO_CONSOLE_WORK_ORDERS,
  consoleWorkOrderDoor,
  consoleWorkOrdersApi,
  consoleWorkOrdersOffer,
  workOrderItemTitles,
  workOrderOwnerTitle,
  workOrderTeamItems,
  workOrderTeamOption,
  workOrderTeamParams,
  workOrderTeams,
  workOrderTeamsNote,
  workOrderRunTelling,
  choosableWorkOrderTeam,
  chosenWorkOrderTeam,
  WorkOrdersTeamMount,
  type ConsoleWorkOrdersOffer,
} from "./lib/work-orders-door";
import { topologyLineage } from "./lib/agent-lineage";
import {
  WORKGRAPH_EVENTS_LIMIT,
  WORKGRAPH_SNAPSHOT_LIMIT,
  WorkGraphPanel,
  createWorkGraphRefreshSequencer,
  type WorkGraphPanelData,
} from "./panels/WorkGraphPanel";
import { RoutingPanel, deliverySummaries } from "./panels/RoutingPanel";
import { LogsPanel } from "./panels/LogsPanel";
import { Topbar, type TopbarIdentity } from "./panels/Topbar";
import { useConsoleDisplay, type ConsoleDisplay, type ConsoleTheme } from "./panels/Tweaks";
import {
  Sidebar as DesignSidebar,
  normalizeNavKind,
  pruneStaleSidebarStorage,
  readSidebarPins,
  readSidebarStringSet,
  sidebarAgentPinId,
  sidebarAgentsWithLineage,
  sidebarPinnedFamilyPinIds,
  sidebarStorageKey,
  writeSidebarStringSet,
  SIDEBAR_PINS_STORAGE_PREFIX,
  type NavKind,
  type SidebarNavAttention,
} from "./panels/Sidebar";
import { SignalsRail } from "./panels/SignalsRail";
import { feedHistoryToLedger, historyFramesOf, LiveActivityHistory } from "./panels/activity/history-frames";
import type { HistoryLoader } from "./panels/activity/use-history-backfill";
import { railPresetsFromActivityFeed } from "./panels/activity/signals-model";
import { ChatPane, imagesLimitedReason, interactiveViewsLimitedReason, type ChatTeamNotLoaded, type StagedAttachment } from "./panels/ChatPane";
import { MetaDock } from "./panels/MetaDock";
import { PendingStack, removeReviewedMessages, type PendingCheckView, type PendingDeliveredNotice, type PendingItem } from "./panels/PendingStack";
import { beginConsoleSendAttempt, classifyConsoleSendFailure, consoleCheckDelivered, consoleCheckNotFound, createConsoleSendAttempt, describeConsoleCheckFailure, finishConsoleSendAttempt, reconcileConsoleSendReceipt, recoverConsoleSendAttempt, type ConsoleFrozenSendEnvelope, type ConsoleSendAttempt, type ConsoleSendFailure } from "../../packages/console-core/src/send-attempt";
import { createConsoleContextRecord, validateConsoleContexts, type ConsoleContextRecord } from "../../packages/console-core/src/context-record";
import { createConsoleTimelineDedupe, insertConsoleFrame, type ConsoleTimelineDedupe, type ConsoleTimelineRecoveryInput } from "../../packages/console-core/src/timeline-recovery";
import { ActivityLedgerProvider, createActivityLedger, createAgentResolver, type ActivityLedger } from "./lib/activity-ledger";
import { consoleNavControls } from "./lib/nav-controls";
import { ConsoleNavigationProvider, PanelPreferencesProvider } from "@console-components";
import { NavigationFocusProvider, buildConsoleNavigation, useNavigationFocusSource, type ConsoleNavigationHost } from "./lib/console-navigation";
import { QuoteContextChips } from "../../packages/console-components/src/conversation/context-chips";
import { ApprovalViewerProvider, HostDecideSourcesProvider } from "../../packages/console-components/src/conversation/approval-card";
import { QuestionSetsProvider } from "../../packages/console-components/src/conversation/question-set-card";
import { AlertsProvider } from "../../packages/console-components/src/conversation/alert-card";
import { useManualPanelRefresh } from "./lib/use-manual-panel-refresh";
import { useQuestionSets } from "./lib/use-question-sets";
import { useAlerts } from "./lib/use-alerts";
import { countedAlerts } from "../../packages/console-core/src/pending-alerts";
import { consoleBundleIsStale, consoleBundleNotice, runningConsoleBundle, servedConsoleBundle } from "./lib/console-bundle";
import { editConsoleContextQuote } from "../../packages/console-core/src/context-edit";
import type { ConsoleQuoteSelection } from "../../packages/console-components/src/conversation/context-selection";
import { consoleSendStorageKey, loadConsoleSendAttempts, saveConsoleSendAttempts, readLegacyConsoleQueue, readPredecessorConsoleQueue, consoleLegacyQueueImported, consoleComposerTabId, loadConsoleComposerDraft, saveConsoleComposerDraft, legacyConsoleQueueKey, purgeConsoleMobKeys, purgeConsoleSendScope, removeOlderConsoleQueues } from "./lib/send-attempt-storage";
import { memberKeyPrefixes, memberOfMob, mobIncarnationsStorageKey, readSeenMobs, updateSeenMobs, writeSeenMobs, type SeenMobs } from "./lib/mob-incarnations";

import { VoiceBar, voiceLimitedToLaunchMobReason } from "./panels/VoiceBar";
import { useVoiceController } from "./lib/use-voice-controller";
import { useVoiceLayout } from "./lib/use-voice-layout";
import type { LiveSpeechItem } from "./lib/voice-session";
import {
  useVoiceReadiness,
  voiceReadinessDenied,
  voiceReadinessOffersVoice,
  voiceReadinessPending,
} from "./lib/use-voice-readiness";
import { countRender } from "./lib/render-counts";

export interface ConsoleAppProps {
  /** The standalone Console can review structured local workflow requests. */
  allowScheduleLinks?: boolean;
  customPanels?: readonly ConsolePanelDefinition[];
  mcpAppsHost?: ConsoleMcpAppsHost;
  panelService?: ConsolePanelService;
  baseUrl: string;
  /** Opaque host scope covering authority/runtime, realm and authenticated principal. */
  storageNamespace?: string;
  /** Host decisions for Markdown links and images. Resolvers do not grant access. */
  markdownUrlPolicy?: MarkdownUrlPolicy;
  /// Test seam: supply a transport instead of the HTTP one built from
  /// `baseUrl`. Production entry points never set it.
  transport?: MetaConsoleTransport;
}

type RoutingPanelData = ReturnType<typeof buildRoutingSectionView>;
type GatingPanelData = { scope: string; audit: unknown[]; updatedAtMs?: number; retention?: string | null; error?: string };
const EMPTY_GATING_DATA: GatingPanelData = { scope: "", audit: [] };
/** The recorded approvals the Approvals panel reads: the newest 50. */
const GATING_AUDIT_LIMIT = 50;
/** How many open durable decisions the Approvals panel reads a page, of
 *  what the caller may see; "Load more" reads the next. */
const DECISION_PAGE_LIMIT = 100;
type RoutingReadState = {
  scope: string;
  loading: boolean;
  denied: boolean;
  unavailable: boolean;
  error: string | null;
  updatedAtMs: number | null;
  summaries: Record<string, string>;
};
const emptyRoutingRead = (): RoutingReadState => ({
  scope: "", loading: false, denied: false, unavailable: false, error: null, updatedAtMs: null, summaries: {},
});
type AccessPanelData = {
  scope: string;
  loading: boolean;
  status: ConsoleAccessStatus | null;
  config: ConsoleAccessConfig | null;
  error: string | null;
};
type MemoryPanelData = {
  records: MemoryPanelRecord[];
  realms: string[];
  quarantineRecords: MemoryPanelRecord[];
  quarantineDenied: boolean;
  pendingPromotions: MemoryPendingPromotion[];
  dreams: MemoryDreamRun[];
  detail: MemoryRecordDetail | null;
  detailLoading: boolean;
  detailError: MemoryPanelProps["detailError"];
  unavailable: boolean;
  error: string | null;
  /// The first page can arrive before the complete panel snapshot.
  recordsLoaded: boolean;
  loaded: boolean;
  /// Keyset cursor from the base records page.
  nextCursor: string | null;
  /// Per-section -32030 outcomes so the panel can render "no access"
  /// (never green) instead of an indistinguishable empty section.
  recordsDenied: boolean;
  dreamsDenied: boolean;
  /// Access withheld some realm's dream runs (the reads' withheld_by_access).
  dreamsWithheld: boolean;
  dreamRunsWithheld: boolean;
  /// One-row scope-probe outcomes: the scope exists behind a grant this
  /// principal lacks (the unfiltered listing row-filters them silently).
  operatorScopeDenied: boolean;
  mobScopeDenied: boolean;
  /// Phase-2 read surfaces, each with its own -32030 outcome.
  overview: MemoryPanelOverviewResult | null;
  overviewDenied: boolean;
  proposals: MemoryProposalEntry[];
  proposalsDenied: boolean;
  injections: MemoryLedgerEntry[];
  injectionsDenied: boolean;
  harvests: MemoryHarvestEntry[];
  harvestsDenied: boolean;
  dreamRuns: MemoryDreamRunSheet[];
  dreamRunsDenied: boolean;
  auditVerdicts: MemoryAuditVerdictEntry[];
  auditVerdictsDenied: boolean;
  /// The caller is advertised meta/memory/quarantine/decide (reviewer
  /// grant, mutable console). Per-identity grants are still enforced per
  /// call.
  canDecideQuarantine: boolean;
  /// The caller is advertised meta/agent_memory/forget_in_scope and
  /// meta/agent_memory/purge (mutable console). The grants are enforced per
  /// call.
  canRemoveSharedMemory: boolean;
  canPurgeMemory: boolean;
};
type DockPresetId = "single" | "two_columns" | "two_rows" | "grid";

/// Per-identity event log ceiling. The console is a live view, not the
/// archive: once an identity has more than this many frames in memory the
/// oldest (in transcript order) are dropped and the identity's oldest
/// cursor moves forward. Older history beyond that boundary opens one page
/// at a time outside the live log. Trimming is amortised: it runs once the
/// log exceeds the ceiling by the slack, and removes down to the ceiling.
const MAX_IDENTITY_LOG_EVENTS = 5000;
const IDENTITY_LOG_TRIM_SLACK = 500;
const HISTORY_PAGE_SIZE = 200;
/// Coalesced render flush cadence while the tab is hidden (no rAF there).
const HIDDEN_TAB_FLUSH_MS = 250;
/// Allow keystrokes to preempt renders of streamed text and background activity.
const PACED_RENDER_FRAMES = 3;
type RenderCause = "paced" | "frame" | "now";

/// See `IdentityLogCore` (src/lib/identity-log.ts) for the frame store and
/// its transcript-ordered view; this adds the console's paging and busy
/// state around it.
interface IdentityLog extends IdentityLogCore {
  /// Incrementally folded busy lifecycle, valid while `busyFoldedThrough`
  /// tracks the newest lifecycle frame seen in timestamp order. An older
  /// lifecycle frame arriving late invalidates it and forces one replay.
  busyLifecycle: ConsoleActivityProjection;
  // Last eligible live frame, independent of history paging and reordering.
  answerHandoff?: ConsoleFrame;
  busyFoldedThroughMs: number;
  busyFoldValid: boolean;
  // The final frame in busy order can differ from the transcript's last row.
  busyReplay?: { version: number; last: ConsoleFrame | undefined };
  /// Set when two member status polls in a row reported the member idle:
  /// every frame at or before this watermark is settled, and the busy and
  /// phase folds, including a full replay, read only newer frames (see
  /// `lib/idle-reconcile.ts`).
  idleSettledThrough?: IdleWatermark;
  /// The first of those idle polls: the log version then, and when.
  idlePollArmed?: IdleArm;
  /// `null` while we haven't asked the server yet; `true` if the
  /// runtime has an EventLogStore (we'll fetch backfill); `false`
  /// once we've observed `available: false` (SSE is the only source).
  hasServerLog: boolean | null;
  /// A turn ended with this conversation closed. The live frames are
  /// already in the log. Fetch any extra saved records when opened.
  reconcileOnOpen?: boolean;
  // Every append, in-place correction, trim and replay reset advances version.
  workGraphCardsCheckedVersion?: number;
  oldestTimelineCursor?: string;
  latestTimelineCursor?: string;
  olderHistoryExhausted?: boolean;
  olderHistoryExhaustedAtCursor?: string;
  olderHistoryLoading?: boolean;
  olderHistoryFailed?: boolean;
}

/// The server holds older pages than the log has loaded: the pane offers
/// "Load older history", and the transcript keeps session notices older than
/// every loaded frame back until those pages arrive.
function identityHasOlderHistory(log: IdentityLog): boolean {
  return log.hasServerLog === true && Boolean(log.oldestTimelineCursor) && log.olderHistoryExhausted !== true;
}

function normalizeConsoleTheme(value: unknown): ConsoleTheme | null {
  return value === "dark" || value === "light" ? value : null;
}

function normalizeConsoleVariant(
  value: unknown,
): "rams" | "terminal" | "graphite" | null {
  return value === "rams" || value === "terminal" || value === "graphite"
    ? value
    : null;
}

function normalizeDockPreset(value: unknown): DockPresetId | null {
  return value === "single" ||
    value === "two_columns" ||
    value === "two_rows" ||
    value === "grid"
    ? value
    : null;
}

function actionLabel(
  actions: ConsoleActionsUiConfig | undefined,
  key: keyof ConsoleActionsUiConfig,
  fallback: string,
): string {
  const value = actions?.[key];
  return typeof value === "string" && value.trim() ? value.trim() : fallback;
}

function actionVisible(
  actions: ConsoleActionsUiConfig | undefined,
  key: keyof ConsoleActionsUiConfig,
): boolean {
  return actions?.[key] !== false;
}

function normalizeConsoleInspectResult(
  value: unknown,
): IdentityInspectViewState | null {
  const view = normalizeConsoleInspectView(value);
  if (!view) return null;
  // The status says so, and only with `true`: the host's roster lists this
  // name while the agent is served from its record. It is read where the
  // answer keeps the agent's reachability: at the top level of an answer
  // that is the status itself, and in `identity` of the answer that keeps
  // the agent's facts there. The details pane says it as a note at the
  // status.
  const record =
    value !== null && typeof value === "object" ? (value as Record<string, unknown>) : {};
  const facts =
    record.identity !== null && typeof record.identity === "object"
      ? (record.identity as Record<string, unknown>)
      : {};
  const superseded =
    record.roster_listing_superseded === true || facts.roster_listing_superseded === true;
  return superseded
    ? ({ ...view, roster_listing_superseded: true } as IdentityInspectViewState)
    : view;
}

function normalizeConsoleInspectView(
  value: unknown,
): IdentityInspectViewState | null {
  const direct = normalizeIdentityInspectViewState(value);
  if (direct) return direct;
  const record =
    value && typeof value === "object"
      ? (value as Record<string, unknown>)
      : {};
  const identityRecord =
    record.identity && typeof record.identity === "object"
      ? (record.identity as Record<string, unknown>)
      : null;
  if (!identityRecord) return null;
  // A nested identity uses health for availability. Only the lifecycle
  // tokens carry a member state. In particular, "ready" says nothing about
  // the agent's current activity or the health of its run.
  const text = (value: unknown) => (typeof value === "string" && value.trim() ? value.trim() : undefined);
  const availability = text(identityRecord.health);
  const lifecycle = availability === "retired" || availability === "broken" || availability === "needs_repair" || availability === "dormant";
  const normalized = normalizeIdentityInspectViewState({
    identity: identityRecord.identity,
    display_name: identityRecord.display_name,
    role:
      identityRecord.labels && typeof identityRecord.labels === "object"
        ? (identityRecord.labels as Record<string, unknown>).role
        : undefined,
    state: lifecycle ? availability : text(identityRecord.state) ?? "active",
    session_repair: identityRecord.session_repair,
    progress: identityRecord.progress,
    addressability:
      identityRecord.addressable === true ? "addressable" : "internal_only",
    session_id: identityRecord.session_id,
    labels: identityRecord.labels,
    continuity: {
      session_id: identityRecord.session_id,
      agent_runtime_id: identityRecord.runtime_member_id,
    },
    topology_peers: Array.isArray(record.peers) ? record.peers : [],
  });
  if (!normalized) return null;
  const runtimeKey = text(identityRecord.runtime_key);
  const visibility = text(identityRecord.visibility);
  return {
    ...normalized,
    ...(runtimeKey ? { runtime_key: runtimeKey } : {}),
    ...(visibility ? { visibility } : {}),
  } as IdentityInspectViewState;
}

/** The open work items an agent owns or has claimed, from the work items
 * the console last read (empty until WorkGraph is read): owner keys name the
 * agent by identity or end in it ("mob/<mob>/agent/<identity>"). The app
 * reads the working set by default, so every open item is among them.
 * Exported for its row. */
export function agentWorkItems(
  items: readonly WorkGraphWireItem[] | undefined,
  identity: string,
  agent: ConsoleAgent | undefined,
  limit = 8,
): AgentWorkItem[] {
  const keys = new Set([identity, agent?.identity, agent?.member_id].filter((key): key is string => Boolean(key)));
  // A lowered key names its member under its mob: the member of that mob,
  // by its member name (a nested member's identity carries its mob).
  const memberNames = new Set(Array.from(keys, (key) => memberNameInMob(key, agent?.mob_id)));
  const names = (key: { id?: string } | undefined) => {
    const id = key?.id?.trim();
    if (!id) return false;
    if (keys.has(id)) return true;
    const mob = workGraphOwnerMob(id);
    if (mob && agent?.mob_id && mob !== agent.mob_id) return false;
    return memberNames.has(workGraphOwnerMember(id));
  };
  const open = new Set(["open", "ready", "in_progress", "blocked"]);
  return (items || [])
    .filter((item) => item.id && open.has(item.status || "") && (names(item.claim?.owner?.key) || names(item.owner?.key)))
    .sort((left, right) => (left.status === "in_progress" ? 0 : 1) - (right.status === "in_progress" ? 0 : 1))
    .slice(0, limit)
    .map((item) => ({
      id: item.id!,
      title: item.title || item.id!,
      status: item.status || "open",
      claimedAt: item.claim?.claimed_at ?? null,
      priority: item.priority ?? null,
    }));
}

/// Live signals that should freshen a docked WorkGraph panel: dedicated
/// workgraph.* timeline frames or workgraph_* tool completions in any turn.
function isWorkGraphSignalFrame(frame: ConsoleFrame): boolean {
  if (frame.event.startsWith("workgraph.")) return true;
  if (frame.event !== "tool_execution_completed" && frame.event !== "tool_result_received") {
    return false;
  }
  const data = frame.data && typeof frame.data === "object"
    ? (frame.data as Record<string, unknown>)
    : null;
  const name = typeof data?.name === "string"
    ? data.name
    : typeof data?.tool_name === "string"
      ? data.tool_name
      : "";
  return name.startsWith("workgraph_");
}
const DOCK_LAYOUT_STORAGE_PREFIX = "meta-console-dock-state";
/** How many times the console asks for the gateway's capabilities again, with its roster reads, after a read that failed. */
const CAPABILITIES_READ_RETRIES = 3;
// A fork's side chat is listed once the console's read model has walked it;
// the refreshes right after the fork may predate that walk.
const SIDE_CHAT_LIST_ATTEMPTS = 6;
const SIDE_CHAT_LIST_RETRY_MS = 500;

function createIdempotencyKey(): string {
  return createConsoleId("console");
}

function dockLayoutStorageKey(authorityScope: string): string {
  return `${DOCK_LAYOUT_STORAGE_PREFIX}:${authorityScope}`;
}

// Match saved targets only by their original roster keys. As in the old
// per-panel scan, an alias shared by two rows belongs to the first one.
function dockAgentsByKey(agents: ConsoleAgent[]): Map<string, ConsoleAgent> {
  const byKey = new Map<string, ConsoleAgent>();
  for (const agent of agents) {
    for (const key of [agent.identity, agent.member_id, agent.agent_id]) {
      if (key && !byKey.has(key)) byKey.set(key, agent);
    }
  }
  return byKey;
}

function stableHash(value: string): string {
  let hash = 5381;
  for (let i = 0; i < value.length; i += 1) {
    hash = ((hash << 5) + hash) ^ value.charCodeAt(i);
  }
  return (hash >>> 0).toString(36);
}

function sidebarAgentListConfigIdentity(experience: ConsoleExperience | null): string {
  const agentList = experience?.console_config?.agent_list;
  if (!agentList) return "no-agent-list";
  const sections = (agentList.sections || []).map((section) => ({
    name: section.name,
    empty_title: section.empty_title,
    empty_text: section.empty_text,
  }));
  return stableHash(JSON.stringify({
    group_by: agentList.group_by || [],
    subgroup_by: agentList.subgroup_by || [],
    section_order: agentList.section_order || [],
    fallback_group: agentList.fallback_group || "",
    fallback_subgroup: agentList.fallback_subgroup || "",
    collapse_single_subgroup: agentList.collapse_single_subgroup !== false,
    sections,
  }));
}

function sidebarPreferencesScope(
  baseUrl: string,
  experience: ConsoleExperience | null,
): string {
  const runtimeId = experience?.runtime_id?.trim();
  const title = experience?.console_config?.title?.trim();
  return runtimeId || title || baseUrl;
}

function sidebarPreferencesNamespace(
  baseUrl: string,
  experience: ConsoleExperience | null,
): string {
  return [sidebarPreferencesScope(baseUrl, experience), sidebarAgentListConfigIdentity(experience)]
    .map((part) => encodeURIComponent(part))
    .join(":");
}

function browserLocalStorage(): Storage | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/** The identity chip's words for who the console acts as. A shared account
 * names a principal but no person; an open console names nobody. */
function consoleCallerWords(whoami: ConsoleWhoami): Pick<TopbarIdentity, "kind" | "label" | "detail"> {
  switch (whoami.actorKind) {
    case "person":
      return { kind: "person", label: whoami.principal ?? "Signed in", detail: "Signed in" };
    case "token_principal":
      return { kind: "token_principal", label: whoami.principal ?? "Shared account", detail: "Signed in with a shared account, not as a person" };
    case "service":
      return { kind: "service", label: whoami.principal ?? "Service", detail: "Signed in as a service" };
    case "anonymous":
      return { kind: "anonymous", label: "Not signed in", detail: "Open console: everyone here acts as the open console" };
    default:
      return { kind: whoami.actorKind, label: whoami.principal ?? "Signed in", detail: "Signed in" };
  }
}

/// Settle a saved send attempt in its own namespace after the view that
/// dispatched it ended (remount) or moved to another principal's scope. Runs
/// under the same storage lock and merge rules as every durable writer, then
/// announces the key so a live view of that namespace reloads it.
async function settleDetachedConsoleSendAttempt(
  namespace: string,
  identity: string,
  id: string,
  settle: (attempt: ConsoleSendAttempt) => ConsoleSendAttempt,
  removeWhenAccepted: boolean,
): Promise<void> {
  const storage = browserLocalStorage();
  if (!storage) return;
  const key = consoleSendStorageKey(namespace, identity);
  await withConsoleSendStorageLock(key, () => {
    const loaded = loadConsoleSendAttempts(storage, namespace, identity);
    if (loaded.kind !== "ready") return;
    const current = loaded.attempts.find((attempt) => attempt.id === id);
    if (!current?.envelopeJson || current.state === "accepted" || current.state === "draft") return;
    const settled = settle(current);
    const next = removeWhenAccepted && settled.state === "accepted"
      ? loaded.attempts.filter((attempt) => attempt.id !== id)
      : loaded.attempts.map((attempt) => attempt.id === id ? settled : attempt);
    saveConsoleSendAttempts(storage, namespace, identity, next, loaded.attempts);
  }).catch(() => { /* A live view recovers the lease to "Acceptance unknown". */ });
  try { window.dispatchEvent(new StorageEvent("storage", { key })); } catch { /* No window. */ }
}

function browserComposerStorage(): Storage | null {
  if (typeof window === "undefined") return null;
  try {
    // Browsers clone sessionStorage for duplicated tabs, then isolate writes.
    // Keeping unsent composers here preserves reloads without allowing a
    // copied tab ID to overwrite another tab's draft in localStorage.
    return window.sessionStorage;
  } catch {
    return null;
  }
}

function isBlankTextDelta(data: unknown): boolean {
  const delta = data && typeof data === "object" && "delta" in data ? data.delta : data;
  return typeof delta === "string" && !/\S/.test(delta);
}

function isTerminalTurnCompletedFrame(frame: ConsoleFrame): boolean {
  if (frame.event !== "turn_completed") return false;
  const data =
    frame.data && typeof frame.data === "object"
      ? (frame.data as Record<string, unknown>)
      : {};
  const stopReason = data.stop_reason ?? data.stopReason;
  return typeof stopReason === "string" ? stopReason !== "tool_use" : true;
}

function isActiveServerToolContentFrame(frame: ConsoleFrame): boolean {
  if (frame.event !== "server_tool_content") return false;
  const record =
    frame.data && typeof frame.data === "object"
      ? (frame.data as Record<string, unknown>)
      : null;
  const content =
    record?.content && typeof record.content === "object"
      ? (record.content as Record<string, unknown>)
      : null;
  const type =
    typeof content?.type === "string"
      ? content.type
      : typeof record?.type === "string"
        ? record.type
        : "";
  if (
    type === "message_annotations" ||
    Array.isArray(content?.annotations) ||
    type.includes(".completed") ||
    type.includes(".done") ||
    type.includes(".failed") ||
    type.includes(".error")
  ) {
    return false;
  }
  return (
    type.includes(".in_progress") ||
    type.includes(".searching") ||
    type.includes(".started") ||
    type.includes("_call")
  );
}

function isTerminalServerToolContentFrame(frame: ConsoleFrame): boolean {
  if (frame.event !== "server_tool_content") return false;
  const record =
    frame.data && typeof frame.data === "object"
      ? (frame.data as Record<string, unknown>)
      : null;
  const content =
    record?.content && typeof record.content === "object"
      ? (record.content as Record<string, unknown>)
      : null;
  const type =
    typeof content?.type === "string"
      ? content.type
      : typeof record?.type === "string"
        ? record.type
        : "";
  const status =
    typeof content?.status === "string"
      ? content.status
      : typeof record?.status === "string"
        ? record.status
        : "";
  if (type === "message_annotations" || Array.isArray(content?.annotations)) {
    return false;
  }
  return (
    type.includes(".completed") ||
    type.includes(".done") ||
    type.includes(".failed") ||
    type.includes(".error") ||
    status === "completed" ||
    status === "done" ||
    status === "succeeded" ||
    status === "failed" ||
    status === "error"
  );
}

// --- Event sets for the SSE handler ---
const PANEL_ROUTABLE_EVENTS = new Set([
  // The live log needs the same boundaries as a replay. Without these,
  // summary chunks appear in replies and a retry appends to a stale draft.
  "turn_started",
  "retrying",
  "compaction_started",
  "compaction_completed",
  "compaction_failed",
  "requested_compaction_skipped",
  "mcp_app",
  "user_input",
  "interaction_started",
  "interaction_complete",
  "interaction_failed",
  "assistant_image",
  "assistant_image_appended",
  "text_delta",
  "text_complete",
  "reasoning_delta",
  "reasoning_complete",
  "turn_completed",
  "tool_call_requested",
  "tool_call",
  "tool_result_received",
  "tool_execution_started",
  "tool_execution_completed",
  "server_tool_content",
  "run_started",
  "run_completed",
  "run_failed",
  "message_delivery_failed",
  "system_notice",
  "boundary_append_applied",
  "boundary_appends_discarded",
  "runtime_notice_snapshot",
  "assistant_history_snapshot",
  // A saved assistant step without text, such as a round of tool calls,
  // arrives as this kind. It is the canonical row its tool calls render in,
  // and a history page fetch already delivers it. Dropped from the live
  // stream, a replayed run rendered its calls from loose call frames, whose
  // order is not the saved order when live and saved frames share a
  // millisecond.
  "assistant_message",
  "frame_updated",
]);
const HISTORY_REFRESH_EVENTS = new Set([
  "interaction_complete",
  "interaction_failed",
  "run_completed",
  "run_failed",
  "message_delivery_failed",
]);
// Events filtered from the activity rail — don't buffer them
const ACTIVITY_SKIP_EVENTS = new Set([
  "mcp_app",
  "subscribed",
  "run_started",
  "run_completed",
  "turn_started",
  "turn_completed",
  "text_complete",
  "reasoning_delta",
  "reasoning_complete",
  "snapshot_complete",
  "snapshot_started",
  "assistant_history_snapshot",
  "run_failed",
  "keep-alive",
  "tool_config_changed",
  "tool_scope_changed",
  "frame_updated",
  "text_delta",
  "tool_call",
  "tool_execution_started",
  "tool_result_received",
  "tool_execution_completed",
  "server_tool_content",
]);

// ============================================================================
// CONSOLE APP
// ============================================================================

function emptyMemoryPanelData(): MemoryPanelData {
  return {
    records: [],
    realms: [],
    quarantineRecords: [],
    quarantineDenied: false,
    pendingPromotions: [],
    dreams: [],
    detail: null,
    detailLoading: false,
    detailError: null,
    unavailable: false,
    error: null,
    recordsLoaded: false,
    loaded: false,
    nextCursor: null,
    recordsDenied: false,
    dreamsDenied: false,
    dreamsWithheld: false,
    dreamRunsWithheld: false,
    operatorScopeDenied: false,
    mobScopeDenied: false,
    overview: null,
    overviewDenied: false,
    proposals: [],
    proposalsDenied: false,
    injections: [],
    injectionsDenied: false,
    harvests: [],
    harvestsDenied: false,
    dreamRuns: [],
    dreamRunsDenied: false,
    auditVerdicts: [],
    auditVerdictsDenied: false,
    canDecideQuarantine: false,
    canRemoveSharedMemory: false,
    canPurgeMemory: false,
  };
}

function initialWorkGraphPages() {
  return { limit: WORKGRAPH_INITIAL_PAGES, readingMore: false, refreshing: false };
}

function emptyWorkGraphPanelData(): WorkGraphPanelData {
  return {
    items: [],
    edges: [],
    attention: [],
    events: [],
    capturedAt: null,
    // The working set is what the app reads until a person asks for
    // finished items, and the ledger's events are read on request.
    finishedHeld: false,
    finishedCounts: null,
    activity: { state: "unread", cut: false, readAt: null },
    unavailable: false,
    denied: false,
    error: null,
  };
}

/** The page's look, as the page's own gateway keeps it: the scope the
 * person's display choices are kept under, and the configured defaults. */
interface ConsolePageDisplay {
  scope: string | null;
  configured: NonNullable<Parameters<typeof useConsoleDisplay>[0]>;
}

/** What the console's authority and instance know of the gateways the host lists. */
interface ConsoleGatewayScope {
  /** The strip of gateways, or null when the host lists none. */
  strip: React.ReactNode;
  /** The listed gateway this console shows; null for the page's own gateway. */
  listed: ListedGateway | null;
  /** The page's own gateway named its host's list, and its own name. */
  onListed: (gateways: readonly ListedGateway[], homeName: string) => void;
  /** The page's look, for a listed gateway to be shown in; null until the
   * page's own gateway told it. */
  display: ConsolePageDisplay | null;
  /** The page's own gateway tells where the page's look is kept. */
  onDisplay: (display: ConsolePageDisplay) => void;
}

/** The name of the page's own gateway in the strip when its host gave it none. */
const HOME_GATEWAY_NAME = "This gateway";

function DecisionLedgerView(source: DecisionLedgerSource) {
  return <DecisionLedgerPanel {...useDecisionLedger(source)} />;
}

// Filter only while the topology is mounted. Reusing these arrays keeps the
// panel's graph stable when a picker selection changes within the same mob.
function MobTopologyPanel({
  nodes, agents, mobIds, mobTree, primaryMobId, ...panel
}: TopologyPanelProps & {
  mobIds: ReadonlySet<string> | null;
  mobTree: readonly ConsoleMobNode[];
  primaryMobId?: string;
}) {
  const shown = React.useMemo(() => topologyInMobs({
    nodes,
    agents,
    mobIds,
    primaryMobId,
    listedMobIds: new Set(mobTree.map((mob) => mob.mobId)),
  }), [nodes, agents, mobIds, primaryMobId, mobTree]);
  return <TopologyPanel {...panel} nodes={shown.nodes} agents={shown.agents} />;
}

export function ConsoleApp(props: ConsoleAppProps): React.JSX.Element {
  // The list of gateways, the one shown and the page's look are one host
  // authority's: the gateway the host gave this console named them. A keyed
  // page ends them in the same commit as a change of what the host gives the
  // console, whichever gateway is shown then, so the console is the new
  // host's from its first request on.
  const hostKey = React.useMemo(() => createConsoleId("console-host"), [props.baseUrl, props.transport, props.storageNamespace, props.panelService, props.mcpAppsHost]);
  return <ConsoleAppPage key={hostKey} {...props} />;
}

function ConsoleAppPage(props: ConsoleAppProps): React.JSX.Element {
  // The gateways the host lists beside the page's own, as the page's own
  // gateway last named them, and the one this page shows. The choice is the
  // page's alone and is kept for as long as the page stays loaded.
  const [listing, setListing] = React.useState<{ gateways: readonly ListedGateway[]; homeName: string }>({ gateways: [], homeName: "" });
  const [shownId, setShownId] = React.useState<string | null>(null);
  const gatewayFocus = React.useRef(false);
  // A gateway that left the list is no longer shown: the page is its own gateway's again.
  const shown = shownId === null ? null : listing.gateways.find((gateway) => gateway.id === shownId) ?? null;
  // This console's own note of the origins that take the browser's
  // credentials: another console on the same browser page keeps its own.
  const [listOwner] = React.useState<object>(() => ({}));
  const onListed = React.useCallback((gateways: readonly ListedGateway[], homeName: string) => {
    // From here on a request to one of these gateways carries the browser's
    // own credentials for it (see listed-gateways).
    noteListedGateways(gateways, listOwner);
    setListing((current) => (
      current.homeName === homeName
      && current.gateways.length === gateways.length
      && current.gateways.every((gateway, index) => gateway.id === gateways[index].id && gateway.name === gateways[index].name && gateway.baseUrl === gateways[index].baseUrl)
        ? current
        : { gateways, homeName }
    ));
  }, [listOwner]);
  // That note is this page's, and ends with it: a page that follows starts
  // as one that was told no list, and asks its own gateway as before.
  React.useLayoutEffect(() => () => noteListedGateways([], listOwner), [listOwner]);
  const gatewayStates = useListedGatewayStates(listing.gateways, shown?.id ?? null);
  // The look of the page (theme, style, density, motion) is the page's own
  // gateway's: a listed gateway is shown in it, so the look does not change
  // with the gateway shown.
  const [pageDisplay, setPageDisplay] = React.useState<ConsolePageDisplay | null>(null);
  const onDisplay = React.useCallback((next: ConsolePageDisplay) => {
    setPageDisplay((current) => (
      current
      && current.scope === next.scope
      && current.configured.theme === next.configured.theme
      && current.configured.variant === next.configured.variant
        ? current
        : next
    ));
  }, []);
  const strip = listing.gateways.length > 0 ? (
    <GatewayStrip
      homeName={listing.homeName || HOME_GATEWAY_NAME}
      gateways={listing.gateways}
      states={gatewayStates}
      shownId={shown?.id ?? null}
      focusOnSwitch={gatewayFocus}
      onShow={setShownId}
    />
  ) : null;
  // A listed gateway is shown by this same console, pointed at that gateway.
  // What the host gave the page for its own gateway (its panels and their
  // service, its MCP Apps host, its storage scope, a test transport) is not
  // the listed gateway's, and none of it is handed on.
  const scope: ConsoleAppProps = shown ? { baseUrl: shown.baseUrl, markdownUrlPolicy: props.markdownUrlPolicy } : props;
  // All authorized state belongs to one host authority and transport lifetime.
  // A keyed instance clears it in the same commit as the host scope change.
  const instanceKey = React.useMemo(() => createConsoleId("console-instance"), [scope.baseUrl, scope.transport, scope.storageNamespace, scope.panelService, scope.mcpAppsHost]);
  return <ConsoleAppAuthority key={instanceKey} {...scope} gateway={{ strip, listed: shown, onListed, display: pageDisplay, onDisplay }} />;
}

/** How an instance tells its authority what it learned about its caller. */
interface ConsoleCallerHandlers {
  /** The experience's storage scope: `false` when it changed (the instance ends). */
  observeScope: (scope: string | undefined) => boolean;
  /** The caller this instance acts as (`meta/console/whoami`'s `caller_scope`). */
  onCaller: (callerScope: string) => void;
  /** Where this instance keeps its user's queued messages and drafts. */
  onStorageScope: (namespace: string | null) => void;
  /** A console request said the login ended (a 401, a sign-in redirect). */
  onSignInRequired: () => void;
  /** The gateway serves another caller than this instance acts for. */
  onCallerChanged: () => void;
  /** A gateway the host lists refuses this page while its access control is off. */
  onRemoteReachRefused: () => void;
  /** The person signs out (the identity chip's Sign out). Settles once this
   * browser forgot their data; the browser then goes to the host's sign-out. */
  onSignOut: () => Promise<void>;
  /** Whether this browser is signing out of this console: nothing more of
   * the signed-out user's is kept (a draft flushed on the way out included). */
  signingOut: () => boolean;
  /** The instance's lifetime, so a switch can end it at once. */
  registerLifetime: (lifetime: { active: boolean; generation: number }) => void;
  /** Reads the files the instance's composers have staged, so a login that
   * ends keeps them for the same person's next instance. */
  registerStagedAttachments: (read: () => Record<string, StagedAttachment[]>) => void;
  /** The files a login that ended left staged, for the instance whose
   * storage scope is `namespace` (the same person's); given out once. */
  takeCarriedAttachments: (namespace: string) => Record<string, File[]> | null;
}

/** How long a sign-out waits for this browser to forget the user's data
 * before it leaves for the host's sign-out anyway. */
const SIGN_OUT_PURGE_WAIT_MS = 1_500;

function ConsoleAppAuthority(props: ConsoleAppProps & { gateway: ConsoleGatewayScope }): React.JSX.Element {
  const observedScope = React.useRef<{ value: string | undefined } | null>(null);
  const [generation, setGeneration] = React.useState(0);
  // Why the console shows no views: the login ended (a 401 or a sign-in
  // redirect), or this browser signed out of this console.
  const [signedOut, setSignedOut] = React.useState<"ended" | "signed_out" | null>(null);
  const signedOutRef = React.useRef(signedOut);
  signedOutRef.current = signedOut;
  // A gateway the host lists refused this page while its access control is
  // off: no view of it is shown until a read of it answers.
  const [reachRefused, setReachRefused] = React.useState(false);
  // The listed gateway this authority shows; null for the page's own.
  const listedRef = React.useRef(props.gateway.listed);
  listedRef.current = props.gateway.listed;
  // The caller of the current instance, and the last one any instance knew.
  const callerRef = React.useRef<string | undefined>(undefined);
  const lastCallerRef = React.useRef<string | undefined>(undefined);
  const lifetimeRef = React.useRef<{ active: boolean; generation: number } | null>(null);
  // The current instance's storage namespace, and whether this browser is
  // signing out of this console.
  const storageScopeRef = React.useRef<string | null>(null);
  const signingOutRef = React.useRef(false);
  // The files the current instance's composers have staged, and the ones a
  // login that ended left staged: the same person's next instance (the same
  // storage scope, as for the composer's text) gets them back.
  const stagedAttachmentsReaderRef = React.useRef<(() => Record<string, StagedAttachment[]>) | null>(null);
  const carriedAttachmentsRef = React.useRef<{ namespace: string; files: Record<string, File[]> } | null>(null);
  // Ends the current instance's work now, before React unmounts it: its
  // requests, locks and queue drains stop with its lifetime.
  const retireInstance = React.useCallback(() => {
    const lifetime = lifetimeRef.current;
    if (lifetime) {
      lifetime.active = false;
      lifetime.generation += 1;
    }
    callerRef.current = undefined;
  }, []);
  // Signing out: the signed-out user's queued messages and this tab's
  // drafts leave this browser, with the storage lock's records of the
  // queues and any files kept from an ended login. Preferences stay.
  // Settles once the lock records are gone too.
  const forgetSignedOutUser = React.useCallback((): Promise<void> => {
    signingOutRef.current = true;
    carriedAttachmentsRef.current = null;
    retireInstance();
    const namespace = storageScopeRef.current;
    // The record of the mobs this user saw (their ids and tokens) goes too.
    if (namespace) {
      try { browserLocalStorage()?.removeItem(mobIncarnationsStorageKey(namespace)); } catch { /* storage refused: nothing to remove */ }
    }
    return namespace ? purgeConsoleSendScope(browserLocalStorage(), browserComposerStorage(), namespace) : Promise.resolve();
  }, [retireInstance]);
  const restart = React.useCallback((callerChanged: boolean) => {
    // A same-URL account switch ends all old subscriptions, locks, drafts
    // and transcript state before the replacement authority loads. The
    // previous account's sends no longer read "You asked".
    retireInstance();
    if (callerChanged) forgetOwnSends();
    observedScope.current = null;
    signingOutRef.current = false;
    setSignedOut(null);
    setReachRefused(false);
    setGeneration(current => current + 1);
  }, [retireInstance]);
  const observeScope = React.useCallback((value: string | undefined): boolean => {
    const previous = observedScope.current;
    observedScope.current = { value };
    if (previous && previous.value !== value) {
      retireInstance();
      forgetOwnSends();
      setGeneration(current => current + 1);
      return false;
    }
    return true;
  }, [retireInstance]);
  const handlers = React.useMemo<ConsoleCallerHandlers>(() => ({
    observeScope,
    onCaller: (callerScope) => {
      // The instance acts for one caller: an answer naming another loads the
      // console again for them, with nothing of the first carried over.
      if (callerRef.current !== undefined && callerRef.current !== callerScope) {
        restart(true);
        return;
      }
      callerRef.current = callerScope;
      lastCallerRef.current = callerScope;
      announceConsoleCaller(browserLocalStorage(), props.baseUrl, callerScope);
    },
    onStorageScope: (namespace) => { storageScopeRef.current = namespace; },
    onSignInRequired: () => {
      if (signedOutRef.current) return;
      // The composer's files wait for the same person to sign in again, as
      // its text does (kept in this tab's storage).
      const namespace = storageScopeRef.current;
      const staged = Object.entries(stagedAttachmentsReaderRef.current?.() ?? {})
        .filter(([, items]) => items.length > 0)
        .map(([identity, items]) => [identity, items.map(item => item.file)] as const);
      carriedAttachmentsRef.current = namespace && staged.length > 0 ? { namespace, files: Object.fromEntries(staged) } : null;
      retireInstance();
      setSignedOut("ended");
    },
    onCallerChanged: () => restart(true),
    onRemoteReachRefused: () => {
      // The refusal is a listed gateway's. From the page's own gateway it is
      // the request's own error and nothing more: this console is the only
      // view the page has of that gateway, and it is not taken away.
      if (!listedRef.current) return;
      retireInstance();
      setReachRefused(true);
    },
    onSignOut: () => {
      // Bounded, so a stalled IndexedDB cannot hold the sign-out.
      const purged = Promise.race([
        forgetSignedOutUser(),
        new Promise<void>(resolve => window.setTimeout(resolve, SIGN_OUT_PURGE_WAIT_MS)),
      ]);
      // The console's other tabs leave their views and forget their drafts.
      announceConsoleCaller(browserLocalStorage(), props.baseUrl, null);
      // The browser leaves for the host's sign-out once the purge is done. A
      // host that answers without leaving the page finds the signed-out state
      // here; it shows only after the navigation began, so the sign-out form
      // stays in place until the browser submitted it.
      void purged.then(() => window.setTimeout(() => setSignedOut("signed_out"), 100));
      return purged;
    },
    signingOut: () => signingOutRef.current,
    registerLifetime: (lifetime) => { lifetimeRef.current = lifetime; },
    registerStagedAttachments: (read) => { stagedAttachmentsReaderRef.current = read; },
    takeCarriedAttachments: (namespace) => {
      const carried = carriedAttachmentsRef.current;
      carriedAttachmentsRef.current = null;
      return carried?.namespace === namespace ? carried.files : null;
    },
  }), [forgetSignedOutUser, observeScope, props.baseUrl, restart, retireInstance]);
  // Another tab of this gateway's console learned who it acts as, or signed
  // out: a different caller reloads this tab's authority at once, a sign-out
  // leaves its views, and a sign-in after this tab's login ended brings it back.
  React.useEffect(() => subscribeConsoleCaller(props.baseUrl, (announcement) => {
    if (announcement.caller === null) {
      void forgetSignedOutUser();
      setSignedOut("signed_out");
      return;
    }
    if (signedOutRef.current) {
      restart(announcement.caller !== lastCallerRef.current);
      return;
    }
    // An instance that knows no caller (its whoami read failed or has not
    // answered) loads again for the caller another tab learned.
    if (callerRef.current === undefined) {
      restart(announcement.caller !== lastCallerRef.current);
      return;
    }
    if (announcement.caller !== callerRef.current) restart(true);
  }), [forgetSignedOutUser, props.baseUrl, restart]);
  // While signed out, coming back to the tab tries the login again. A
  // listed gateway that refused the page is read again the same way: its
  // host may have switched its access control on.
  React.useEffect(() => {
    if (!signedOut && !reachRefused) return undefined;
    const retry = () => { if (document.visibilityState !== "hidden") restart(false); };
    window.addEventListener("focus", retry);
    return () => window.removeEventListener("focus", retry);
  }, [signedOut, reachRefused, restart]);
  const listed = props.gateway.listed;
  // The page reads the gateways its own gateway named to the person signed
  // in there. Once that sign-in has ended the page follows no list: it
  // reads no other gateway, and sends none the browser's credentials, until
  // its own gateway names them again. Forgotten as the sign-in state is
  // put on the page, before anything else can happen in it.
  const forgetListed = props.gateway.onListed;
  React.useLayoutEffect(() => {
    if (signedOut && !listed) forgetListed([], "");
  }, [signedOut, listed, forgetListed]);
  if (reachRefused && listed) return <ConsoleReachRefusedState gateway={listed} strip={props.gateway.strip} look={props.gateway.display} onRetry={() => restart(false)} />;
  if (signedOut) return <ConsoleSignInState reason={signedOut} onRetry={() => restart(false)} gateway={listed} strip={props.gateway.strip} look={props.gateway.display} />;
  return <ConsoleAppInstance key={generation} {...props} callerHandlers={handlers} />;
}

/** The look of a frame that stands where a listed gateway's console would:
 * the page's, as the page's own gateway keeps it (the person's choices, else
 * the defaults that gateway configures). The gateway whose state the frame
 * says has no part in it. */
function usePageLook(look: ConsolePageDisplay | null): ConsoleDisplay {
  return useConsoleDisplay(look ? look.configured : {}, look ? look.scope : null);
}

/** The frame of a listed gateway's state: the strip stays above it, so the
 * person can go back to their own gateway. */
function ConsoleGatewayStateFrame({ strip, look, testId, reason, children }: { strip: React.ReactNode; look: ConsolePageDisplay | null; testId: string; reason: string; children: React.ReactNode }): React.JSX.Element {
  const display = usePageLook(look);
  return (
    <div className="cc-theme-scope console-gateway-state" data-cc-theme={display.settings.theme} data-cc-variant={display.settings.variant}>
      {strip}
      <main className="console-sign-in" data-testid={testId} data-reason={reason} aria-live="assertive" aria-atomic="true">
        {children}
      </main>
    </div>
  );
}

/** A gateway the host lists refuses pages of other origins while its access
 * control is off. Nothing of it is shown; its host decides when it is on. */
function ConsoleReachRefusedState({ gateway, strip, look, onRetry }: { gateway: ListedGateway; strip: React.ReactNode; look: ConsolePageDisplay | null; onRetry: () => void }): React.JSX.Element {
  return (
    <ConsoleGatewayStateFrame strip={strip} look={look} testId="console-reach-refused" reason="access_control_off">
      <p className="console-sign-in__origin">{gateway.baseUrl}</p>
      <h1 className="console-sign-in__title">{gateway.name} does not answer this console</h1>
      <p className="console-sign-in__text">
        Its access control is off. Ask the gateway administrator to turn it on before trying again, or choose another gateway.
      </p>
      <div className="console-sign-in__actions">
        <button type="button" className="cc-btn" onClick={onRetry}>Try again</button>
      </div>
    </ConsoleGatewayStateFrame>
  );
}

/** A gateway the host lists before its first answer: the strip stays above
 * the wait, so the person can go back to their own gateway. */
function ConsoleListedGatewayLoading({ strip, look }: { strip: React.ReactNode; look: ConsolePageDisplay | null }): React.JSX.Element {
  const display = usePageLook(look);
  return (
    <div className="cc-theme-scope console-gateway-state" data-cc-theme={display.settings.theme} data-cc-variant={display.settings.variant}>
      {strip}
      <main className="console-gateway-state__loading" data-testid="console-loading" aria-live="polite" aria-busy="true">
        <span className="msg__typing-dots" aria-hidden="true">
          <span /><span /><span />
        </span>
        <span>Loading console…</span>
      </main>
    </div>
  );
}

/** A gateway the host lists gave this page no answer it may read. The page
 * cannot tell why: the gateway may be down, or a sign-in in front of it may
 * have answered in a way a page of another origin is not shown. That
 * gateway's own console, in a tab of its own, says which; the page reads
 * the gateway again when the person comes back or asks. */
function ConsoleGatewayUnreadState({ gateway, strip, look, detail, onRetry }: { gateway: ListedGateway; strip: React.ReactNode; look: ConsolePageDisplay | null; detail: string; onRetry: () => void }): React.JSX.Element {
  return (
    <ConsoleGatewayStateFrame strip={strip} look={look} testId="console-gateway-unread" reason="unread">
      <p className="console-sign-in__origin">{gateway.baseUrl}</p>
      <h1 className="console-sign-in__title">{gateway.name} cannot be read from this console</h1>
      <p className="console-sign-in__text">
        The gateway may be offline or require a separate sign-in. Open it in a new tab, sign in if asked, then return here.
      </p>
      {detail ? <p className="console-sign-in__text console-gateway-state__detail" data-testid="console-gateway-unread-detail">{detail}</p> : null}
      <div className="console-sign-in__actions">
        <a className="cc-btn cc-btn--primary" data-testid="console-gateway-open" href={listedGatewayConsoleUrl(gateway)} target="_blank" rel="noopener noreferrer" aria-label={`Open gateway, ${gateway.name} (new tab)`}>Open gateway <KitGlyph name="open" /></a>
        <button type="button" className="cc-btn" onClick={onRetry}>Try again</button>
      </div>
    </ConsoleGatewayStateFrame>
  );
}

/** The one sign-in state: the login ended (an expired login, a sign-out in
 * another tab, a front's sign-in redirect), so no view of it stays. */
function ConsoleSignInState({ reason, onRetry, gateway, strip, look }: { reason: "ended" | "signed_out"; onRetry: () => void; gateway: ListedGateway | null; strip: React.ReactNode; look: ConsolePageDisplay | null }): React.JSX.Element {
  // No caller is signed in: the display choices of the last user of this
  // browser's console stand in.
  const display = useConsoleDisplay({}, null);
  // A listed gateway signs a person in at its own address, in a tab of its
  // own; coming back to this tab reads it again. This page holds no
  // credential of that gateway and cannot sign in for the person.
  if (gateway) {
    return (
      <ConsoleGatewayStateFrame strip={strip} look={look} testId="console-sign-in" reason={reason}>
        <p className="console-sign-in__origin">{gateway.baseUrl}</p>
        <h1 className="console-sign-in__title">Sign in at {gateway.name}</h1>
        <p className="console-sign-in__text">
          This gateway manages its own access. Sign in there, then return to this tab.
        </p>
        <div className="console-sign-in__actions">
          <a className="cc-btn cc-btn--primary" data-testid="console-gateway-sign-in" href={listedGatewayConsoleUrl(gateway)} target="_blank" rel="noopener noreferrer" aria-label={`Sign in at ${gateway.name} (new tab)`}>Sign in <KitGlyph name="open" /></a>
          <button type="button" className="cc-btn" onClick={onRetry}>Try again</button>
        </div>
      </ConsoleGatewayStateFrame>
    );
  }
  return (
    <main
      className="cc-theme-scope console-sign-in"
      data-cc-theme={display.settings.theme}
      data-cc-variant={display.settings.variant}
      data-testid="console-sign-in"
      data-reason={reason}
      aria-live="assertive"
      aria-atomic="true"
    >
      <h1 className="console-sign-in__title">{reason === "signed_out" ? "You signed out of this console" : "Your console sign-in ended"}</h1>
      <p className="console-sign-in__text">
        {reason === "signed_out"
          ? "Your queued messages and drafts were removed from this browser, and other tabs of this console signed out too. Sign in to use the console again."
          : "Sign in again to continue. Nothing from the ended sign-in is shown, and messages you queued stay saved in this browser."}
      </p>
      <div className="console-sign-in__actions">
        <button type="button" className="cc-btn cc-btn--primary" onClick={() => window.location.reload()}>Sign in</button>
        <button type="button" className="cc-btn" onClick={onRetry}>Try again</button>
      </div>
    </main>
  );
}

function ConsoleAppInstance({ baseUrl, allowScheduleLinks, transport, storageNamespace, markdownUrlPolicy, customPanels: suppliedPanels, panelService, mcpAppsHost, callerHandlers, gateway }: ConsoleAppProps & { callerHandlers: ConsoleCallerHandlers; gateway: ConsoleGatewayScope }): React.JSX.Element {
  countRender("ConsoleApp");
  // Read where it is used, so that a new strip does not start anything again.
  const gatewayRef = React.useRef(gateway);
  gatewayRef.current = gateway;
  const listedGateway = gateway.listed !== null;
  const observeScope = callerHandlers.observeScope;
  const callerHandlersRef = React.useRef(callerHandlers);
  callerHandlersRef.current = callerHandlers;
  const lifetimeRef = React.useRef({ active: true, generation: 0 });
  React.useLayoutEffect(() => {
    lifetimeRef.current.active = true;
    lifetimeRef.current.generation += 1;
    callerHandlersRef.current.registerLifetime(lifetimeRef.current);
    return () => {
      lifetimeRef.current.active = false;
      lifetimeRef.current.generation += 1;
    };
  }, []);
  const consoleFetchTimeoutMsRef = React.useRef(DEFAULT_CONSOLE_FETCH_TIMEOUT_MS);
  // A request answered that the login ended (one sign-in state for the
  // whole console) or that the gateway serves another caller now (a switch,
  // at once). The caller of the request still gets its error.
  const reportCallerFailure = React.useCallback((error: unknown, generation = lifetimeRef.current.generation) => {
    if (!lifetimeRef.current.active || lifetimeRef.current.generation !== generation) return;
    const failure = consoleCallerFailure(error);
    if (failure === "sign_in") callerHandlersRef.current.onSignInRequired();
    else if (failure === "caller_changed") callerHandlersRef.current.onCallerChanged();
    else if (failure === "remote_reach_refused") callerHandlersRef.current.onRemoteReachRefused();
  }, []);
  const consoleConnection = React.useMemo(
    () => {
      const source = transport ?? createHttpConsoleTransport({
        baseUrl,
        fetchTimeoutMs: () => consoleFetchTimeoutMsRef.current,
        listedGateway,
      });
      const current = (generation = lifetimeRef.current.generation) => {
        if (!lifetimeRef.current.active || lifetimeRef.current.generation !== generation) {
          throw new DOMException("Console authority lifetime ended", "AbortError");
        }
      };
      const call = async <T,>(operation: () => Promise<T>): Promise<T> => {
        const generation = lifetimeRef.current.generation;
        current(generation);
        let value: T;
        try {
          value = await operation();
        } catch (error) {
          reportCallerFailure(error, generation);
          throw error;
        }
        current(generation);
        return value;
      };
      // The caller this instance acts as: its own first whoami answer, read
      // once (a failed read is read again with the next experience load).
      const caller = createConsoleInstanceCaller(source.whoami ? async () => {
        try {
          return await source.whoami!();
        } catch (error) {
          reportCallerFailure(error);
          throw error;
        }
      } : undefined);
      // A change names the instance's caller (`expected_caller_scope`), waits
      // for the instance's read, and is refused before it leaves while no read
      // answered: never sent without its caller, nor as anyone else.
      const change = <T,>(operation: (callerScope: string | null) => Promise<T>): Promise<T> => {
        const generation = lifetimeRef.current.generation;
        return call(async () => {
          const callerScope = await caller.forChange();
          current(generation);
          return operation(callerScope);
        });
      };
      const scheduleReads = createScheduleReads(source);
      const scoped: MetaConsoleTransport = {
        loadExperience: () => call(() => source.loadExperience()),
        loadModules: source.loadModules ? () => call(() => source.loadModules!()) : undefined,
        capabilities: mobId => call(() => source.capabilities(mobId)),
        queryTimeline: input => call(() => source.queryTimeline(input)),
        send: input => change(expectedCallerScope => source.send({ ...input, expectedCallerScope })),
        executeCommand: source.executeCommand
          ? input => change(expectedCallerScope => scheduleReads.execute({ ...input, expectedCallerScope }, lifetimeRef.current.generation))
          : undefined,
        upload: source.upload ? input => change(expectedCallerScope => source.upload!({ ...input, expectedCallerScope })) : undefined,
        openMob: source.openMob ? mobId => call(() => source.openMob!(mobId)) : undefined,
        readMobStanding: source.readMobStanding ? mobId => call(() => source.readMobStanding!(mobId)) : undefined,
        readBlob: source.readBlob ? input => call(() => source.readBlob!(input)) : undefined,
        blobUrl: source.blobUrl ? id => { current(); return source.blobUrl!(id); } : undefined,
        // What the connection knows of the gateway's mobs, for the request
        // paths that do not go through this transport.
        mobAddressing: source.mobAddressing,
        subscribeTimeline(input, onFrame, options) {
          const generation = lifetimeRef.current.generation;
          current(generation);
          const active = () => lifetimeRef.current.active && lifetimeRef.current.generation === generation;
          // A stream that needs a sign-in is the console's sign-in state too.
          // So is the refusal of a listed gateway its refused state: such a
          // gateway ends the page's streams when its access control is
          // switched off, and refuses their reopening.
          const watch = (state: ConsoleTransportState) => {
            if (state.phase === "authentication-required") callerHandlersRef.current.onSignInRequired();
            else if (state.phase === "forbidden" && consoleCallerFailure(state.error) === "remote_reach_refused") callerHandlersRef.current.onRemoteReachRefused();
          };
          return source.subscribeTimeline({ ...input, onTransportState: state => { if (active()) { input.onTransportState?.(state); watch(state); } } },
            frame => { if (active()) onFrame(frame); },
            { ...options, onTransportState: state => { if (active()) { options?.onTransportState?.(state); watch(state); } } });
        },
      };
      return { transport: scoped, caller, scheduleReads };
    },
    [baseUrl, transport, reportCallerFailure, listedGateway],
  );
  const consoleTransport = consoleConnection.transport;
  const instanceCaller = consoleConnection.caller;
  const consoleController = React.useMemo(
    () => createMetaConsoleController({ transport: consoleTransport }),
    [consoleTransport],
  );
  // Stored images are read with the transport's own authority and lifetime:
  // the scoped transport refuses a read once this Console instance retires.
  const blobReader = React.useMemo<ConversationBlobReader | undefined>(
    () => consoleTransport.readBlob ? input => consoleTransport.readBlob!(input) : undefined,
    [consoleTransport],
  );
  // The caller this console instance acts as, for requests that do not go
  // through the transport (voice and MCP Apps tool calls): they wait for the
  // instance's read, and are refused while it knows no caller.
  const callerForRequest = React.useCallback(
    () => instanceCaller.forChange().then(callerScope => callerScope ?? undefined),
    [instanceCaller],
  );
  // The door of a member, for the request paths beside the transport
  // (voice, MCP Apps, a custom panel's service): they name a member the way
  // the transport does.
  const memberDoorForRequest = React.useCallback(
    (identity: string): MemberDoor => consoleTransport.mobAddressing?.door(identity) ?? { mobId: null, identity },
    [consoleTransport],
  );
  const memberHeldBackForRequest = React.useCallback(
    (identity: string): boolean => consoleTransport.mobAddressing?.heldBack(identity) === true,
    [consoleTransport],
  );
  const { voice, state: voiceState } = useVoiceController(baseUrl, callerForRequest, reportCallerFailure, memberDoorForRequest);
  // Who this console instance acts as (`meta/console/whoami`), read once:
  // `undefined` until the read answers, `null` when the connection has no
  // whoami or the read failed (the next experience load reads it again). The
  // instance tells its authority, which tells this browser's other tabs of
  // the console.
  const [caller, setCaller] = React.useState<ConsoleWhoami | null>();
  const adoptCaller = React.useCallback((whoami: ConsoleWhoami | null) => {
    setCaller(whoami);
    // The same answer names this console's caller for the transcript: a
    // message whose recorded sender carries this caller scope reads "You
    // asked", in every tab.
    rememberOwnCallerScope(whoami?.callerScope);
    // A queued message the drain kept while no caller was known drains now:
    // its finished requests are forgotten, so the next render tries again.
    for (const [key, request] of autoDrainRequestedRef.current) {
      if (!request.inFlight) autoDrainRequestedRef.current.delete(key);
    }
    if (whoami?.callerScope) callerHandlersRef.current.onCaller(whoami.callerScope);
  }, []);
  React.useEffect(() => {
    let active = true;
    void instanceCaller.read().then(
      (whoami) => { if (active) adoptCaller(whoami); },
      () => { if (active) setCaller(null); },
    );
    return () => {
      active = false;
    };
  }, [instanceCaller, adoptCaller]);
  const sampleVoiceWaveform = React.useCallback(
    (source: "microphone" | "speaker", samples: Float32Array<ArrayBuffer>) => voice?.sampleWaveform(source, samples),
    [voice],
  );

  // --- Low-frequency React state (UI-driven) ---
  /// Explicit Check state per identity and row id (view state, never saved).
  const [pendingChecks, setPendingChecks] = React.useState<Record<string, Record<string, PendingCheckView>>>({});
  /// "Delivered at <time>" notices for rows a Check found and cleared.
  const [deliveredNotices, setDeliveredNotices] = React.useState<Record<string, PendingDeliveredNotice[]>>({});
  const [experience, setExperience] = React.useState<ConsoleExperience | null>(
    null,
  );
  // The browser storage of this signed-in user: the server's per-user
  // `storage_scope`, combined with the host's namespace when one is given
  // (the host's namespace alone would be every user's). Before the
  // experience names the scope nothing is kept. A gateway that names no
  // scope keeps the host's namespace alone, as before.
  const serverStorageScope = experience?.storage_scope?.trim() ? experience.storage_scope : undefined;
  // The gateway serves another console bundle than this page runs: the page
  // was opened before the gateway's build changed, or its application mounts
  // another console than the gateway's. One notice says to reload, and in an
  // application what is needed when a reload does not help.
  const runningBundle = React.useMemo(() => runningConsoleBundle(), []);
  const bundleIsStale = consoleBundleIsStale(runningBundle, servedConsoleBundle(experience));
  const bundleNotice = React.useMemo(() => consoleBundleNotice(), []);
  const hostStorageNamespace = storageNamespace?.trim() || null;
  const persistentSendScope = serverStorageScope
    ? JSON.stringify([hostStorageNamespace ?? baseUrl, serverStorageScope])
    : experience && hostStorageNamespace ? hostStorageNamespace : null;
  const savedPanelRuntimeSelection = React.useMemo(
    () => loadPanelRuntimeSelection(browserLocalStorage(), persistentSendScope),
    [persistentSendScope],
  );
  const [panelRuntimeSelection, setPanelRuntimeSelection] = React.useState<{scope: string | null; key: string} | null>(null);
  const explicitPanelRuntime = panelRuntimeSelection?.scope === persistentSendScope
    ? panelRuntimeSelection.key : savedPanelRuntimeSelection;
  const panelRuntimeKey = selectedPanelRuntime(explicitPanelRuntime, experience?.panel_runtimes);
  // An explicitly empty shared registry is a setup state, not an access grant.
  // Missing experience or a denied configured service must keep its normal gate.
  const emptyPanelRegistry = experience?.panel_runtimes?.length === 0
    && experience.memory?.available === false
    && experience.workgraph?.available === false;
  React.useEffect(() => {
    if (!panelRuntimeKey) return;
    setPanelRuntimeSelection(current => current?.scope === persistentSendScope && current.key === panelRuntimeKey
      ? current : {scope: persistentSendScope, key: panelRuntimeKey});
    savePanelRuntimeSelection(browserLocalStorage(), persistentSendScope, panelRuntimeKey);
  }, [persistentSendScope, panelRuntimeKey]);
  // A visit has its own reads, even after switching back to a runtime.
  // Never wait behind a previous caller's pending request or accept its
  // late reply under a new grant.
  const accessScope = React.useMemo(() => createConsoleId("panel-visit"),
    [baseUrl, storageNamespace, experience?.runtime_id, experience?.access?.subject, experience?.access?.can_administer]);
  const accessScopeRef = React.useRef(accessScope);
  accessScopeRef.current = accessScope;
  // A team can be reopened before the previous read of that same team
  // finishes. Isolate its pages, follow-up reads and pending refreshes.
  const teamVisit = React.useMemo(() => createConsoleId("panel-team"),
    [accessScope, panelRuntimeKey, emptyPanelRegistry]);
  const teamVisitRef = React.useRef(teamVisit);
  const memoryDetailRequestRef = React.useRef(0);
  teamVisitRef.current = teamVisit;
  const [memoryDataRuntimeKey, setMemoryDataRuntimeKey] = React.useState("");
  const [workGraphDataRuntimeKey, setWorkGraphDataRuntimeKey] = React.useState("");
  const [agents, setAgents] = React.useState<ConsoleAgent[]>([]);
  const { peerLabels, panelVisibleIdentities, watchedIdentities, directoryEntries, preparedName } =
    React.useMemo(() => prepareRosterNames(agents), [agents]);
  const chatDisplayLabels = React.useMemo(() => ({ peers: peerLabels }), [peerLabels]);
  const [draftByKey, setDraftByKey] = React.useState<Record<string, string>>(
    {},
  );
  const [stagedAttachmentsByIdentity, setStagedAttachmentsByIdentity] =
    React.useState<Record<string, StagedAttachment[]>>({});
  const [sendingPanels, setSendingPanels] = React.useState<Set<string>>(
    new Set(),
  );
  const sendingPanelsRef = React.useRef(sendingPanels);
  sendingPanelsRef.current = sendingPanels;
  const [pinnedAgentIds, setPinnedAgentIds] = React.useState<Set<string>>(
    new Set(),
  );
  const [inspections, setInspections] = React.useState<{
    scope: string;
    rows: Map<string, { view: IdentityInspectViewState; readAt: number } | null>;
  }>(() => ({ scope: "", rows: new Map() }));
  const [routingData, setRoutingData] = React.useState<RoutingPanelData>({
    routes: [],
    deliveries: [],
  });
  // How the routing reads went, for the scope (principal and runtime) they
  // were made under: the panel shows no access, a failure or freshness.
  const [routingRead, setRoutingRead] = React.useState<RoutingReadState>(emptyRoutingRead);
  const [accessData, setAccessData] = React.useState<AccessPanelData>({
    scope: "", loading: false,
    status: null,
    config: null,
    error: null,
  });
  const [memoryData, setMemoryData] = React.useState<MemoryPanelData>(emptyMemoryPanelData);
  // A partial page belongs only to the visiting pane. Never install it as
  // a completed read for other tools, counters, or cursor reuse.
  const [openingPage, setOpeningPage] = React.useState<{ visit: string; data: WorkGraphPanelData } | null>(null);
  const openingRows = openingPage?.visit === teamVisit ? openingPage.data : null;
  const [historyPreview, setHistoryPreview] = React.useState<{
    visit: string; page: WorkGraphPanelData["historyPreview"];
  } | null>(null);
  const [workGraphData, setWorkGraphData] = React.useState<WorkGraphPanelData>(emptyWorkGraphPanelData);
  // What the WorkGraph reads remember between two of them: which panes asked
  // for finished items, whether the newest read asked for their rows, the
  // item each pane has open, the ids the last read held, the counts of
  // finished items with the working set they were read beside, and the
  // ledger's event mark of the last read.
  const workGraphFinishedWishesRef = React.useRef(new Map<string, "history" | "failed">());
  // A new Failed filter needs a read only if a history omitted failures
  // or is still being read without the targeted query.
  const workGraphFinishedAskedRef = React.useRef<false | "history" | "failed" | "complete">(false);
  // Keep the window the person requested when including finished work.
  // Each scope still gets its own cursor. Changing teams resets the limit.
  const workGraphPages = React.useRef(initialWorkGraphPages());
  const navigationFocus = useNavigationFocusSource();
  // A link can open WorkGraph before its pane has mounted to tell us
  // which item it wants. Carry that request into the opening read only.
  const openingWorkItem = React.useRef<{ id: string; serial: number } | null>(null);
  const workGraphKeptItemsRef = React.useRef(new Map<string, string>());
  const workGraphHeldIdsRef = React.useRef<ReadonlySet<string>>(new Set());
  const workGraphReadMemoryRef = React.useRef<WorkGraphPanelReadMemory | null>(null);
  const workGraphEventMarkRef = React.useRef<number | null | undefined>(undefined);
  // Zero until activity was requested. A later start can already cover
  // the mark published while the snapshot counts were still pending.
  const workGraphActivityReadsRef = React.useRef(0);
  // A snapshot denial also invalidates activity reads already in flight
  // or queued for this visit, even if access is restored before they finish.
  const workGraphActivityEpochRef = React.useRef(0);
  React.useLayoutEffect(() => {
    // Never display a previous repository's cached data under a new scope,
    // including when that new scope fails to load or disappears.
    setMemoryDataRuntimeKey("");
    setWorkGraphDataRuntimeKey("");
    memoryDetailRequestRef.current += 1;
    setMemoryData(emptyMemoryPanelData());
    setWorkGraphData(emptyWorkGraphPanelData());
    setOpeningPage(null);
    setHistoryPreview(null);
    workGraphFinishedAskedRef.current = false;
    workGraphPages.current = initialWorkGraphPages();
    workGraphHeldIdsRef.current = new Set();
    workGraphReadMemoryRef.current = null;
    workGraphEventMarkRef.current = undefined;
    workGraphActivityReadsRef.current = 0;
  }, [teamVisit]);
  const [topologyQueryResult, setTopologyQueryResult] = React.useState<unknown>(null);
  const [topologyCapabilities, setTopologyCapabilities] =
    React.useState<ConsoleTopologyControlCapabilities | null>(null);
  const [topologyOperations, setTopologyOperations] =
    React.useState<TopologyOperationReceipt[]>([]);
  const [topologyConnectionSourceId, setTopologyConnectionSourceId] =
    React.useState<string | null>(null);
  const [activeActivityPresetId, setActiveActivityPresetId] =
    React.useState("");
  const [selectedRosterMemberId, setSelectedRosterMemberId] =
    React.useState("");
  const [loadingExperience, setLoading] = React.useState(true);
  const [loadAttempt, retryLoad] = React.useReducer((attempt: number) => attempt + 1, 0);
  // Per-identity reactive flag for an in-flight initial session-history fetch, so
  // the chat pane can show a loading indicator instead of an empty "No messages
  // yet" while a (potentially large) history is loading. (timelineFetchInFlightRef
  // is a ref and doesn't trigger re-renders.)
  const [loadingHistory, setLoadingHistory] = React.useState<Record<string, boolean>>({});
  const [error, setError] = React.useState<{ message: string; status: number | null } | null>(null);
  // Recoverable per-action failures (e.g. an access-denied send). Rendered
  // as a dismissible banner inside the shell — never the fatal error screen.
  const [actionError, setActionError] = React.useState("");
  const [retirement, setRetirement] = React.useState<RetirementNotice | null>(null);
  // Last run-stop receipt summary per identity (shown in the chat header).
  const [runStopNotices, setRunStopNotices] = React.useState<Record<string, string>>({});
  // Side chats: whether this gateway offers `meta/fork_member`, the notice
  // each side chat shows (instructions its fork could not inherit), and the
  // panes whose fork is in flight.
  const [sideChatsOffered, setSideChatsOffered] = React.useState(false);
  const [sideChatNotices, setSideChatNotices] = React.useState<Record<string, string>>({});
  const [forkingPanels, setForkingPanels] = React.useState<ReadonlySet<string>>(() => new Set());
  // Console schedules: whether this gateway lists them and lets this
  // console change them (`meta/schedule/*` in `meta/capabilities`).
  const [scheduleOffer, setScheduleOffer] = React.useState<ConsoleScheduleOffer>(NO_CONSOLE_SCHEDULES);
  // Token management is offered only by the signed-in, writable Console.
  const [personalMcp, setPersonalMcp] = React.useState<McpAvailability>("unknown");
  // Whether the gateway serves the read of an agent's inbox
  // (`meta/member_inbox` in `meta/capabilities`).
  const [inboxOffered, setInboxOffered] = React.useState(false);
  // Work orders: whether this gateway serves them to this caller (the
  // feature `work_orders.v1` in `meta/capabilities`), and which of their
  // methods it lists.
  const [standingOffered, setStandingOffered] = React.useState(false);
  const [workSnapshotOffered, setWorkSnapshotOffered] = React.useState(false);
  const [dispositionOffered, setDispositionOffered] = React.useState(false);
  const [workUpdateOffered, setWorkUpdateOffered] = React.useState(false);
  const [workUnblockOffered, setWorkUnblockOffered] = React.useState(false);
  const [launchLedgerOffer, setLedgerOffer] = React.useState<ReturnType<typeof decisionLedgerOffer> | null>(null);
  const [workOrdersOffer, setWorkOrdersOffer] = React.useState<ConsoleWorkOrdersOffer>(NO_CONSOLE_WORK_ORDERS);
  // Whether the gateway serves the reads of the agents' records: the
  // details pane then shows who asked for an agent and when, and the roster
  // lists the archived agents, whether or not any change is offered.
  const [agentRecordOffered, setAgentRecordOffered] = React.useState(false);
  const [agentListOffered, setAgentListOffered] = React.useState(false);
  // Whether the gateway serves the read of an agent's tools. Until it says
  // so, and for a gateway that does not, nothing of tools is read or shown.
  const [routingOffered, setRoutingOffered] = React.useState(false);
  const [resolvedOffered, setResolvedOffered] = React.useState(false);
  const [agentToolsOffered, setAgentToolsOffered] = React.useState(false);
  // The agents whose record, as the details pane last read it, says that
  // the host's configuration lists their name too: the pane says it at the
  // agent's status.
  const [rosterListingSuperseded, setRosterListingSuperseded] = React.useState<Readonly<Record<string, true>>>({});
  const [transportState, setTransportState] = React.useState<ConsoleTransportState>({
    phase: "connecting", stale: true, freshness: "unknown",
  });
  const [transportRetry, setTransportRetry] = React.useState(0);
  const sidebarStorageScope = React.useMemo(
    () => sidebarPreferencesScope(baseUrl, experience),
    [baseUrl, experience],
  );
  const sidebarStorageNamespace = React.useMemo(
    () => sidebarPreferencesNamespace(baseUrl, experience),
    [baseUrl, experience],
  );
  const sidebarPinsStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_PINS_STORAGE_PREFIX, sidebarStorageNamespace),
    [sidebarStorageNamespace],
  );
  // Per-user sidebar preferences (pins, the manual agent order, the roster
  // view) take the principal-aware scope the dock layout uses, so an
  // agent-list configuration edit leaves them as they are.
  const sidebarPreferenceScope = React.useMemo(
    () => encodeURIComponent(persistentSendScope || sidebarStorageScope),
    [persistentSendScope, sidebarStorageScope],
  );
  const sidebarAgentPinsStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_AGENT_PINS_STORAGE_PREFIX, sidebarPreferenceScope),
    [sidebarPreferenceScope],
  );
  // The mobs the console lists, as a tree, and the person's mob choice: one
  // mob with the mobs nested under it, or all mobs (null). The roster and
  // the topology show the choice; it is kept per user, beside the roster
  // view. A chosen mob the console no longer lists reads as all mobs, and
  // is dropped from storage once a loaded mob list does not hold it.
  const consoleMobs = experience?.topology?.live_snapshot?.mobs;
  const primaryMobId = topologyTeamKey(experience);
  // Whether this connection's capabilities were read at least once (an
  // answer, or a failure): until then the console does not know whether the
  // roster it holds lists every mob the caller may address.
  const [capabilitiesKnown, setCapabilitiesKnown] = React.useState(() => consoleTransport.mobAddressing?.known === true);
  // Whether a capability read was answered: only an answer says what the
  // gateway hosts. A console that went on without one (below) knows how to
  // go on, and still not whose agent a bare name is.
  const [capabilitiesAnswered, setCapabilitiesAnswered] = React.useState(() => consoleTransport.mobAddressing?.answered === true);
  // The console's own first read of the capabilities failed: its next read
  // of the roster asks again, until a read answers.
  // The roster the page shows, where it listed every mob when the page took
  // it: the document the connection had read its list of mobs from at that
  // moment, on this connection. It is noted when the page adopts a roster
  // and not judged again at every render: the connection takes a newer
  // document as soon as its read answers, the page only once the read of
  // the modules beside it has answered too, and what the console knows of
  // the roster it SHOWS does not change in between.
  const [wholeRoster, setWholeRoster] = React.useState<{ transport: unknown; document: ConsoleExperience } | null>(null);
  const capabilitiesFailedRef = React.useRef(false);
  // How many times the console asked again after a failed read. It asks a
  // few times, then no more: a gateway whose capabilities never answer is
  // held to host one mob, as one that has no such method.
  const capabilitiesRetriesRef = React.useRef(0);
  React.useEffect(() => {
    const addressing = consoleTransport.mobAddressing;
    setCapabilitiesKnown(addressing?.known === true);
    setCapabilitiesAnswered(addressing?.answered === true);
    capabilitiesFailedRef.current = false;
    capabilitiesRetriesRef.current = 0;
    return addressing?.onKnown(() => {
      setCapabilitiesKnown(true);
      setCapabilitiesAnswered(addressing.answered);
    });
  }, [consoleTransport]);
  // Whether the roster this render holds lists every mob the caller may
  // address. A stock connection reads its first roster before it knows
  // whether the gateway hosts mobs behind doors of their own; that roster
  // lists the launch mob alone. A connection that names no mob, and a
  // gateway that hosts one mob, hold a whole roster as soon as they know so.
  // What the console decides from its list of mobs (the grouping it starts
  // with, a kept mob choice, the member of a restored pane) waits for it.
  const rosterIsWhole = ((): boolean => {
    const addressing = consoleTransport.mobAddressing;
    if (!addressing) return true;
    // A failed read says nothing of what the gateway hosts: only an answer
    // does. The roster is the one of every mob when the document shown was,
    // as the page took it, the one the connection had read its mobs from
    // (a gateway leaves an empty list of mobs out of that document).
    if (!capabilitiesKnown || !addressing.known) return false;
    return !addressing.enabled
      || (wholeRoster !== null && wholeRoster.transport === consoleTransport && wholeRoster.document === experience);
  })();
  // What an earlier page load saw of the mobs behind a hosted mob's door:
  // a mob nested under a hosted mob is listed only while that mob is loaded,
  // so on a page loaded while it sleeps only the browser's record says
  // whose door served the nested mob. Read before any pane is restored.
  React.useEffect(() => {
    const addressing = consoleTransport.mobAddressing;
    if (!addressing || !persistentSendScope) return;
    const kept = readSeenMobs(browserLocalStorage(), mobIncarnationsStorageKey(persistentSendScope));
    addressing.rememberBehind(Object.entries(kept).map(([mobId, seen]) => [mobId, seen.door] as const));
  }, [consoleTransport, persistentSendScope]);
  // Each mob is named for people: by the member that created it when the
  // roster lists that member, by its id's words, never by its id. Mobs whose
  // name says nothing of its own keep one ordinal each while the console is
  // open ("Team 1", "Team 2").
  const mobOrdinalsRef = React.useRef<Map<string, number> | null>(null);
  if (!mobOrdinalsRef.current) mobOrdinalsRef.current = new Map();
  const mobOrdinals = mobOrdinalsRef.current;
  const mobTree = React.useMemo(() => {
    // A tree without a host identity needs no roster index. Build it
    // only for the first creator lookup in this projection.
    let nameCreator: ReturnType<typeof mobCreatorNamer> | undefined;
    return consoleMobTree(consoleMobs, primaryMobId, {
      creatorName(identity) {
        nameCreator ??= mobCreatorNamer(agents, nestedMobIds(consoleMobs, primaryMobId));
        return nameCreator(identity);
      },
      ordinals: mobOrdinals,
    });
  }, [agents, consoleMobs, mobOrdinals, primaryMobId]);
  const mobTreeRef = React.useRef(mobTree);
  mobTreeRef.current = mobTree;
  // The launch mob by its name for people, for a sentence that names it.
  const launchMobNode = mobTree.find((mob) => mob.mobId === primaryMobId);
  const launchMobName = launchMobNode ? mobFullName(launchMobNode) : null;
  const mobViewStorageKey = React.useMemo(
    () => sidebarStorageKey(MOB_VIEW_STORAGE_PREFIX, sidebarPreferenceScope),
    [sidebarPreferenceScope],
  );
  // The choice is held with the key it was read under: the key changes
  // once the experience names the person, and a choice read under the
  // earlier key says nothing about the new one.
  const [storedMob, setStoredMob] = React.useState<{ key: string; mobId: string | null }>(
    () => ({ key: mobViewStorageKey, mobId: readConsoleMobView(browserLocalStorage(), mobViewStorageKey) }),
  );
  React.useEffect(() => {
    const read = () => setStoredMob({ key: mobViewStorageKey, mobId: readConsoleMobView(browserLocalStorage(), mobViewStorageKey) });
    read();
    if (typeof window === "undefined") return undefined;
    // Another tab of this console chose a mob.
    const onStorage = (event: StorageEvent) => {
      if (event.key === mobViewStorageKey) read();
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [mobViewStorageKey]);
  const chooseMob = React.useCallback((mobId: string | null) => {
    writeConsoleMobView(browserLocalStorage(), mobViewStorageKey, mobId);
    setStoredMob({ key: mobViewStorageKey, mobId });
  }, [mobViewStorageKey]);
  const storedMobChoice = storedMob.key === mobViewStorageKey ? storedMob.mobId : null;
  const mobListLoaded = experience?.topology?.live_snapshot != null && rosterIsWhole;
  const mobChoice = React.useMemo(
    () => resolveConsoleMobChoice(mobTree, storedMobChoice, mobListLoaded),
    [mobListLoaded, mobTree, storedMobChoice],
  );
  const dropStoredMobChoice = mobChoice.drop;
  React.useEffect(() => {
    if (dropStoredMobChoice) chooseMob(null);
  }, [chooseMob, dropStoredMobChoice]);
  const chosenMobIds = mobChoice.mobIds;
  const chosenMobId = mobChoice.mobId;
  // The roster's section and subgroup order and collapse: per user too,
  // within the agent-list configuration they were arranged for. What an
  // earlier console kept for every user of the runtime is read once.
  const sidebarSectionNamespace = React.useMemo(() => {
    if (!persistentSendScope) return sidebarStorageNamespace;
    const own = [persistentSendScope, sidebarAgentListConfigIdentity(experience)]
      .map((part) => encodeURIComponent(part))
      .join(":");
    adoptSharedSectionPreferences(browserLocalStorage(), sidebarStorageNamespace, own);
    return own;
  }, [experience, persistentSendScope, sidebarStorageNamespace]);
  React.useEffect(() => {
    pruneStaleSidebarStorage(browserLocalStorage(), sidebarStorageScope, sidebarStorageNamespace);
    if (persistentSendScope) pruneStaleSidebarStorage(browserLocalStorage(), persistentSendScope, sidebarSectionNamespace);
  }, [persistentSendScope, sidebarSectionNamespace, sidebarStorageScope, sidebarStorageNamespace]);
  // The scope of this user's display settings and the sidebar's and rail's
  // collapse: unknown (`null`) until the experience loads, while the last
  // scope of this browser stands in.
  const browserPreferenceScope = experience ? sidebarPreferenceScope : null;
  React.useEffect(() => {
    // The scope a view without a caller falls back to is the page's own
    // gateway's: a listed gateway shown in this page does not take its place.
    if (browserPreferenceScope && !listedGateway) rememberPreferenceScope(browserLocalStorage(), browserPreferenceScope);
  }, [browserPreferenceScope, listedGateway]);
  // Display settings (B21): the user's own choices, else the configured
  // appearance defaults (applied while the user has made no choice, never
  // written), else the console's defaults. They are the page's: a listed
  // gateway is shown in the look of the page's own gateway, and a choice
  // made while it is shown is kept where the page's own gateway keeps it.
  const configuredTheme = normalizeConsoleTheme(experience?.console_config?.appearance?.default_theme) ?? undefined;
  const configuredVariant = normalizeConsoleVariant(experience?.console_config?.appearance?.default_variant) ?? undefined;
  const pageDisplay = listedGateway ? gateway.display : null;
  const display = useConsoleDisplay(
    pageDisplay ? pageDisplay.configured : { theme: configuredTheme, variant: configuredVariant },
    pageDisplay ? pageDisplay.scope : browserPreferenceScope,
  );
  React.useEffect(() => {
    if (!listedGateway) gatewayRef.current.onDisplay({ scope: browserPreferenceScope, configured: { theme: configuredTheme, variant: configuredVariant } });
  }, [listedGateway, browserPreferenceScope, configuredTheme, configuredVariant]);
  const theme = display.settings.theme;
  const variant = display.settings.variant;

  const railVisible = experience?.console_config?.rail?.visible !== false;
  const workspaceId = React.useId();
  const layout = useWorkbenchLayout(
    browserPreferenceScope,
    experience?.console_config?.layout?.sidebar_collapsed === true,
    experience?.console_config?.rail?.collapsed === true,
    railVisible,
  );
  const { sidebarCollapsed, railCollapsed } = layout;

  const defaultPinnedAgentIdsKey = React.useMemo(
    () => JSON.stringify(experience?.console_config?.agent_list?.default_pinned_agent_ids || []),
    [experience?.console_config?.agent_list?.default_pinned_agent_ids],
  );
  React.useEffect(() => {
    // Pins moved from the agent-list configuration namespace to the
    // per-user scope; the earlier key is read once, while the new one is
    // absent, so current pins carry over.
    setPinnedAgentIds(readSidebarPins(
      browserLocalStorage(),
      sidebarAgentPinsStorageKey,
      sidebarPinsStorageKey,
      experience?.console_config?.agent_list?.default_pinned_agent_ids || [],
    ));
  }, [defaultPinnedAgentIdsKey, experience?.console_config?.agent_list, sidebarAgentPinsStorageKey, sidebarPinsStorageKey]);
  // This tab follows the pins another tab of the same user stores.
  React.useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key !== sidebarAgentPinsStorageKey) return;
      const stored = readSidebarStringSet(browserLocalStorage(), sidebarAgentPinsStorageKey);
      if (stored) setPinnedAgentIds(stored);
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [sidebarAgentPinsStorageKey]);

  const pinnedAgentIdsRef = React.useRef(pinnedAgentIds);
  pinnedAgentIdsRef.current = pinnedAgentIds;
  const togglePinnedAgent = React.useCallback((agent: ConsoleAgent, renderedFamilyPinIds?: Set<string>) => {
    const pinId = sidebarAgentPinId(agent);
    // Read, change and write under one storage read: a pin another tab of
    // this user stored since this tab last read is kept. Done here, not in a
    // state updater, which React may run twice (StrictMode).
    const next = new Set(readSidebarStringSet(browserLocalStorage(), sidebarAgentPinsStorageKey) ?? pinnedAgentIdsRef.current);
    const familyPinIds = renderedFamilyPinIds && renderedFamilyPinIds.size > 0
      ? renderedFamilyPinIds
      : sidebarPinnedFamilyPinIds(agent, agents);
    const familyPinned = Array.from(familyPinIds).some((id) => next.has(id));
    // Pins are matched on either durable ids or volatile member_ids. When a
    // descendant pin pulls an ancestor into Pinned for context, unpinning the
    // ancestor should clear the visible pinned family instead of looking inert.
    if (next.has(pinId) || next.has(agent.member_id) || familyPinned) {
      for (const id of familyPinIds) next.delete(id);
    } else {
      next.add(pinId);
    }
    writeSidebarStringSet(
      browserLocalStorage(),
      sidebarAgentPinsStorageKey,
      next,
    );
    setPinnedAgentIds(next);
  }, [agents, sidebarAgentPinsStorageKey]);

  // --- Render trigger ---
  const [, setRenderTick] = React.useState(0);
  const liveFramesRef = React.useRef<ConsoleFrame[]>([]);
  const [liveFrames, setLiveFrames] = React.useState<ConsoleFrame[]>([]);
  // One render per animation frame, however many frames or refreshes ask
  // for it. Every SSE frame used to call setRenderTick directly, so a burst
  // of 20 deltas cost 20 full app renders; now they cost one. Browsers do
  // not run requestAnimationFrame in a hidden tab, so while the document is
  // hidden the flush runs on a 250 ms timer instead (frames keep landing in
  // the refs either way), and a pending timer flush is brought forward the
  // moment the tab becomes visible.
  //
  // Continuing text and prompts or tool requests in other chats share a
  // transition every three animation frames. Counting frames lets the
  // cadence slow down with the display. An ordinary update brings the
  // batch forward to the next frame and a completion flushes it at once.
  const renderScheduledRef = React.useRef<{ kind: "raf" | "timeout"; id: number; paced: boolean; frames: number; blankPrefix?: ConsoleFrame } | null>(null);
  const liveFramesDirtyRef = React.useRef(false);
  const flushScheduledRender = React.useCallback((transition = false) => {
    renderScheduledRef.current = null;
    countRender("LiveRenderFlush");
    const commit = () => {
      if (liveFramesDirtyRef.current) {
        liveFramesDirtyRef.current = false;
        setLiveFrames(liveFramesRef.current);
      }
      setRenderTick((n) => n + 1);
    };
    if (transition) React.startTransition(commit);
    else commit();
  }, []);
  const onScheduledFrame = React.useCallback(() => {
    const pending = renderScheduledRef.current;
    if (!pending || pending.kind !== "raf") return;
    pending.frames += 1;
    if (pending.paced && pending.frames < PACED_RENDER_FRAMES) {
      pending.id = window.requestAnimationFrame(onScheduledFrame);
      return;
    }
    flushScheduledRender(pending.paced);
  }, [flushScheduledRender]);
  const cancelScheduledRender = React.useCallback(() => {
    const pending = renderScheduledRef.current;
    if (!pending || typeof window === "undefined") return;
    if (pending.kind === "raf") window.cancelAnimationFrame(pending.id);
    else window.clearTimeout(pending.id);
    renderScheduledRef.current = null;
  }, []);
  const forceRender = React.useCallback((cause: RenderCause = "frame") => {
    const pending = renderScheduledRef.current;
    if (cause === "now") {
      cancelScheduledRender();
      flushScheduledRender();
      return;
    }
    if (pending !== null) {
      // Another update has joined this batch. Preserve its deadline.
      pending.blankPrefix = undefined;
      if (cause === "frame") pending.paced = false;
      return;
    }
    const hidden = typeof document !== "undefined" && document.visibilityState === "hidden";
    if (!hidden && typeof window !== "undefined" && typeof window.requestAnimationFrame === "function") {
      renderScheduledRef.current = {
        kind: "raf",
        id: window.requestAnimationFrame(onScheduledFrame),
        paced: cause === "paced",
        frames: 0,
      };
      return;
    }
    renderScheduledRef.current = {
      kind: "timeout",
      id: window.setTimeout(() => flushScheduledRender(), hidden ? HIDDEN_TAB_FLUSH_MS : 16),
      paced: false,
      frames: 0,
    };
  }, [cancelScheduledRender, flushScheduledRender, onScheduledFrame]);
  React.useEffect(() => {
    if (typeof document === "undefined") return;
    const onVisibilityChange = () => {
      // A frame requested while visible can stay suspended for the whole
      // hidden interval. Move that batch onto the same timer as new work.
      if (document.visibilityState === "hidden" && renderScheduledRef.current?.kind === "raf") {
        cancelScheduledRender();
        forceRender();
        return;
      }
      if (document.visibilityState !== "visible") return;
      if (renderScheduledRef.current?.kind !== "timeout") return;
      cancelScheduledRender();
      flushScheduledRender();
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      cancelScheduledRender();
    };
  }, [cancelScheduledRender, flushScheduledRender, forceRender]);
  const stagedAttachmentsRef = React.useRef(stagedAttachmentsByIdentity);
  React.useEffect(() => {
    stagedAttachmentsRef.current = stagedAttachmentsByIdentity;
  }, [stagedAttachmentsByIdentity]);
  React.useEffect(() => {
    callerHandlersRef.current.registerStagedAttachments(() => stagedAttachmentsRef.current);
  }, []);
  React.useEffect(
    () => () => {
      for (const items of Object.values(stagedAttachmentsRef.current)) {
        items.forEach((item) => URL.revokeObjectURL(item.previewUrl));
      }
    },
    [],
  );

  function setStagedAttachmentsForIdentity(
    identity: string,
    action: React.SetStateAction<StagedAttachment[]>,
  ) {
    setStagedAttachmentsByIdentity((current) => {
      const previous = current[identity] ?? [];
      const next = typeof action === "function" ? action(previous) : action;
      const updated = { ...current };
      if (next.length > 0) updated[identity] = next;
      else delete updated[identity];
      return updated;
    });
  }

  // A successful write can outlive the pane that issued it. Peers with
  // an older list in flight must check its freshness before publishing.
  const scheduleWrites = React.useMemo(() => new Map<string, symbol>(), [consoleConnection, teamVisit]);

  async function runScheduleCommand(
    identity: string,
    command: ConsoleScheduleCommand,
    params: Record<string, unknown>,
    by?: ConsoleRequestBy,
    shareList = false,
  ): Promise<unknown> {
    try {
      const target = identityWorkbenchTarget(identity, "inspect");
      if (shareList) consoleConnection.scheduleReads.allow(target, teamVisit);
      const result = await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES[command],
        target,
        { ...params, identity },
        by,
      );
      if (command !== CONSOLE_SCHEDULE_COMMANDS.list) scheduleWrites.set(identity, Symbol());
      return result;
    } catch (error) {
      // For an agent of a team beside the console's own, a refusal reads
      // with that in mind: "no schedule would be sent" is said of that team.
      if (!memberDoorForRequest(identity).mobId) throw error;
      const doorMob = memberDoorForRequest(identity).mobId;
      const team = mobTreeRef.current.find((mob) => mob.mobId === doorMob);
      throw scheduleErrorOfAnotherTeam(error, team ? mobFullName(team) : null);
    }
  }

  async function inspectIdentityViaHeadless(identity: string, by?: ConsoleRequestBy): Promise<unknown> {
    return executeHeadlessCommand(
      CONSOLE_COMMAND_NAMES.inspectIdentity,
      identityWorkbenchTarget(identity, "inspect"),
      undefined,
      by,
    );
  }

  function requireWorkbenchTarget(input: unknown): ConsoleWorkbenchTarget {
    const target = migrateConsoleWorkbenchTarget(input);
    if (!target) {
      throw new Error("invalid Meta console target");
    }
    return target;
  }

  function identityWorkbenchTarget(identity: string, mode: "chat" | "inspect"): ConsoleWorkbenchTarget {
    return requireWorkbenchTarget({
      id: mode === "inspect" ? `inspect:${identity}` : `chat:${identity}`,
      kind: mode === "inspect" ? "identity-inspect" : "agent-chat",
      title: identity,
      identity,
    });
  }

  function controlWorkbenchTarget(kind: "routing" | "gating" | "access" | "memory" | "workgraph" | "topology"): ConsoleWorkbenchTarget {
    return requireWorkbenchTarget(buildControlTarget(kind));
  }

  // Memory and WorkGraph read one team's runtime at a time. The team picker
  // is handed to the panel, which shows it among its header actions.
  function runtimeScopedPanel(kind: "memory" | "workgraph", render: (runtimeControl: React.ReactNode) => React.ReactNode) {
    const title = kind === "memory" ? "Memory" : "WorkGraph";
    if (emptyPanelRegistry) return (
      <PanelShell className="runtime-panel-empty">
        <PanelHeader title={title} />
        <EmptyState
          kind="not-configured"
          role="status"
          title="No teams are running."
          body="Finish setting up a team to inspect its memory and work graph."
        />
      </PanelShell>
    );
    const runtimes = experience?.panel_runtimes;
    if (!runtimes) return <React.Fragment key={teamVisit}>{render(null)}</React.Fragment>;
    const loaded = (kind === "memory" ? memoryDataRuntimeKey : workGraphDataRuntimeKey) === panelRuntimeKey
      || (kind === "workgraph" && openingRows !== null);
    return (
      <TeamPanel
        name={`${kind === "memory" ? "Memory" : "Work Graph"} team`}
        value={panelRuntimeKey}
        options={[
          ...(runtimes.some(runtime => runtime.key === panelRuntimeKey) ? [] : [{ value: panelRuntimeKey, label: "Runtime unavailable" }]),
          ...runtimes.map(runtime => ({ value: runtime.key, label: runtime.label })),
        ]}
        onChange={key => setPanelRuntimeSelection({ scope: persistentSendScope, key })}
      >
        {picker => (
          <div className="runtime-scoped-panel" key={`${kind}:${teamVisit}`}>
            {loaded ? render(picker) : (
              <PanelShell>
                <PanelHeader className={kind === "workgraph" ? "workgraph__head" : undefined} title={title} scope={picker} />
                <LoadingState label={`Loading ${kind === "memory" ? "memory" : "work graph"}`} rows={5} />
              </PanelShell>
            )}
          </div>
        )}
      </TeamPanel>
    );
  }

  /**
   * `by` says who asks. A command the console makes on its own (a pane's
   * read when it opens or after a frame, a timer, a retry) is `AUTOMATIC`:
   * for a member whose mob is listed as not loaded it is not made at all
   * (`ConsoleMobNotLoadedError`, nothing sent), so the mob stays not loaded
   * until a person asks. A person's act (a button, a menu entry, a row's
   * click) passes nothing, is sent by the member's door, and wakes the mob.
   */
  async function executeHeadlessCommand(
    command: typeof CONSOLE_COMMAND_NAMES[keyof typeof CONSOLE_COMMAND_NAMES],
    target: ConsoleWorkbenchTarget,
    params?: Record<string, unknown>,
    by?: ConsoleRequestBy,
  ): Promise<unknown> {
    const automatic = by?.automatic === true;
    if (automatic) {
      const ofTarget = (target as { identity?: unknown }).identity;
      const named = typeof params?.identity === "string" ? params.identity
        : (target.kind === "meta/identity-chat" || target.kind === "meta/identity-inspect") && typeof ofTarget === "string" ? ofTarget
          // A command sent for a row names that row.
          : by?.about ?? null;
      // Held back here, before the command's capability is even read.
      if (named && consoleTransport.mobAddressing?.heldBack(named) === true) throw new ConsoleMobNotLoadedError(named);
    }
    return (await consoleController.commands.execute({
      command,
      target,
      params: scopedPanelParams(target.kind, panelRuntimeKey, params),
      ...(automatic ? { automatic: true } : {}),
      // The row the person acted on decides the door.
      ...(by?.about ? { about: by.about } : {}),
      // A command on a value of the launch mob's door that names no row.
      ...(by?.launchDoor ? { launchDoor: true } : {}),
    })).result;
  }

  /**
   * A command of the work order doors, for the team its params name. The
   * doors are served for the mob a request names: a hosted team's command
   * carries its mob (`mob_id`), and the launch team's carries none and
   * goes to the launch door, as a WorkGraph item command that names no row
   * does. The params are sent exactly as given (the panel's door module
   * names the team in them): the door reads every member of its params,
   * and refuses one it does not know. `launchDoor` is the transport's word
   * for a command that names no row: it is the launch door's where its
   * params name no mob, and goes to the mob they name otherwise. Its error
   * is the command path's own.
   */
  async function executeWorkOrderCommand(
    command: typeof CONSOLE_COMMAND_NAMES[keyof typeof CONSOLE_COMMAND_NAMES],
    params: Record<string, unknown>,
  ): Promise<unknown> {
    return (await consoleController.commands.execute({
      command,
      target: controlWorkbenchTarget("workgraph"),
      params,
      launchDoor: true,
    })).result;
  }

  // =========================================================================
  // DATA MODEL — single canonical event log per identity
  //
  // The previous design split state across `serverHistoryRef`,
  // `liveOverlayRef`, `serverHasEventLogRef`, and `optimisticUserRef`.
  // Two adapter passes ran independently (one per side); their outputs
  // were concatenated at render time. Same logical event arriving via
  // RPC and SSE produced different keys depending on which path
  // normalized it, so cross-store dedup was unreliable, tool-call
  // grouping fragmented across the boundary, and refetches racing the
  // SSE handler caused entries to vanish or duplicate.
  //
  // We now keep a single sorted, deduped log per identity. SSE appends
  // into it. Server fetches reconcile into it (insert-by-key, no
  // wholesale replacement, no live-overlay wipe). The renderer makes
  // exactly one adapter pass over the merged log.
  const identityLogRef = React.useRef<Record<string, IdentityLog>>({});
  const historyForLogs = React.useCallback((includeDeltas: boolean) =>
    historyFramesOf(identityLogRef.current, includeDeltas), []);
  const timelineFetchInFlightRef = React.useRef<Record<string, Promise<void>>>(
    {},
  );
  const optimisticUserByPanelKeyRef = React.useRef<
    Record<string, OptimisticUserMessage>
  >({});

  function getOrCreateLog(identity: string): IdentityLog {
    let log = identityLogRef.current[identity];
    if (!log) {
      log = {
        ...createIdentityLogCore(),
        busyLifecycle: new ConsoleActivityProjection(),
        busyFoldedThroughMs: Number.NEGATIVE_INFINITY,
        busyFoldValid: true,
        hasServerLog: null,
        olderHistoryExhausted: false,
        olderHistoryLoading: false,
      };
      identityLogRef.current[identity] = log;
    }
    return log;
  }

  function clearOptimisticUserByInteraction(identity: string, interactionId: string): boolean {
    const clearedPanelKeys: string[] = [];
    for (const [panelKey, optimistic] of Object.entries(
      optimisticUserByPanelKeyRef.current,
    )) {
      if (!panelKey.endsWith(`:agent-chat:${identity}`) || optimistic.interactionId !== interactionId) continue;
      optimistic.objectUrls?.forEach((url) => URL.revokeObjectURL(url));
      delete optimisticUserByPanelKeyRef.current[panelKey];
      clearedPanelKeys.push(panelKey);
    }
    if (clearedPanelKeys.length > 0) {
      setSendingPanels((current) => {
        const next = new Set(current);
        for (const panelKey of clearedPanelKeys) next.delete(panelKey);
        return next;
      });
    }
    return clearedPanelKeys.length > 0;
  }

  function clearSendingPanelsForIdentity(identity: string): void {
    if (!identity.trim()) return;
    setSendingPanels((current) => {
      let changed = false;
      const next = new Set(current);
      const suffix = `:agent-chat:${identity}`;
      for (const panelKey of current) {
        if (panelKey.endsWith(suffix)) {
          next.delete(panelKey);
          changed = true;
        }
      }
      return changed ? next : current;
    });
  }

  function reconcileOptimisticUser(identity: string, frame: ConsoleFrame, live: boolean): void {
    if (frame.event !== "interaction_started" && frame.event !== "user_input" && frame.event !== "run_started") return;
    if (!frame.interactionId || clearOptimisticUserByInteraction(identity, frame.interactionId)) return;
    if (!frame.data || typeof frame.data !== "object") return;

    // An echo changes only what is shown. Keep the saved send, attachments
    // and busy state until the reply tells us which interaction was ours.
    const data = frame.data as Record<string, unknown>;
    const content = frame.event === "run_started" ? data.prompt : data.content;
    for (const [panelKey, optimistic] of Object.entries(optimisticUserByPanelKeyRef.current)) {
      const pending = optimistic.pending;
      if (!pending || optimistic.interactionId || !panelKey.endsWith(`:agent-chat:${identity}`)) continue;
      if (data.idempotency_key != null) {
        if (data.idempotency_key !== pending.idempotencyKey) continue;
      } else {
        // Older gateways can send just the prompt. Never match a history
        // backfill by text, or compare the rendered Markdown with the wire.
        if (!live || frame.sourceKind === "session_history") continue;
        if (data.origin_kind != null && data.origin_kind !== "operator") continue;
        if (!pending.text || typeof content !== "string" || content.trim() !== pending.text) continue;
      }
      pending.echoInteractionId = frame.interactionId;
    }
  }

  /// Stable identity for a frame across RPC and SSE pipelines. Both
  /// produce `event_id`-shaped IDs (e.g. `evt-agent-019dde54-…`) for
  /// the same logical event, so `frame.id` is the primary key. The
  /// fallback only fires for synthetic frames without an id; including
  /// `interactionId` keeps interaction-bound events from colliding.
  function frameKey(frame: ConsoleFrame): string {
    return consoleFrameKey(frame);
  }

  /// Append one frame to the identity log, deduped by key. Appended
  /// frames are kept in insertion order in `events`; the transcript-order
  /// view in `sorted` is maintained incrementally. If the appended frame is an
  /// `interaction_started` whose interaction_id matches a pending
  /// optimistic user message, drop the optimistic — the server is now
  /// rendering the user turn itself.
  function appendFrame(identity: string, frame: ConsoleFrame, live = false): boolean {
    const log = getOrCreateLog(identity);
    if (
      frame.event === "frame_updated" &&
      frame.data &&
      typeof frame.data === "object"
    ) {
      const updated = (frame.data as Record<string, unknown>).frame as
        | ConsoleFrame
        | undefined;
      if (!updated || !updated.id) return false;
      const merged = mergeFrameUpdate(log, updated);
      if (!merged) return false;
      // History coverage also depends on exact ownership and cursor. A row
      // enriched or corrected in place must be checked against its boundary
      // again, even when its timestamp and busy transition did not change.
      if (
        merged.moved ||
        merged.previous.event !== merged.next.event ||
        merged.previous.sourceKind !== merged.next.sourceKind ||
        merged.previous.runtimeKey !== merged.next.runtimeKey ||
        merged.previous.identity !== merged.next.identity ||
        merged.previous.sessionId !== merged.next.sessionId ||
        merged.previous.interactionId !== merged.next.interactionId ||
        merged.previous.runId !== merged.next.runId ||
        merged.previous.status !== merged.next.status ||
        merged.previous.data !== merged.next.data ||
        merged.previous.cursor !== merged.next.cursor ||
        merged.previous.event === "assistant_history_snapshot" ||
        merged.next.event === "assistant_history_snapshot" ||
        busyTransitionForFrame(merged.previous) !== busyTransitionForFrame(merged.next)
      ) {
        log.busyFoldValid = false;
      }
      reconcileOptimisticUser(identity, updated, live);
      return true;
    }
    if (!pushFrame(log, frameKey(frame), frame)) return false;
    if (log.events.length > MAX_IDENTITY_LOG_EVENTS + IDENTITY_LOG_TRIM_SLACK) {
      trimIdentityLog(log);
    }
    reconcileOptimisticUser(identity, frame, live);
    return true;
  }

  /// Drop the oldest frames (transcript order) down to the ceiling and
  /// rebuild the key index. The retained frames' oldest cursor becomes the
  /// paging boundary so the dropped range is fetchable again as older
  /// history; the incremental busy fold is unaffected because it only
  /// depends on the newest lifecycle frames, which are always retained.
  function trimIdentityLog(log: IdentityLog): void {
    const retained = trimIdentityLogCore(log, MAX_IDENTITY_LOG_EVENTS, frameKey);
    if (!retained) return;
    let oldest: string | undefined;
    for (const frame of retained) oldest = olderCursor(oldest, frame.cursor);
    log.oldestTimelineCursor = oldest;
    log.olderHistoryExhausted = false;
    log.olderHistoryExhaustedAtCursor = undefined;
  }

  function busyTransitionForFrame(frame: ConsoleFrame): boolean | null {
    if (frame.event === "user_input") {
      return isTerminalUserInputStatus(frame.status) ? false : true;
    }
    if (
      frame.event === "interaction_started" ||
      frame.event === "run_started" ||
      frame.event === "reasoning_delta" ||
      frame.event === "reasoning_complete" ||
      frame.event === "tool_call_requested" ||
      frame.event === "tool_call" ||
      frame.event === "tool_execution_started" ||
      (frame.event === "server_tool_content" && isActiveServerToolContentFrame(frame)) ||
      (frame.event === "server_tool_content" && isTerminalServerToolContentFrame(frame)) ||
      frame.event === "tool_result_received" ||
      frame.event === "tool_execution_completed"
    ) {
      return true;
    }
    if (
      (frame.event === "turn_completed" && isTerminalTurnCompletedFrame(frame)) ||
      frame.event === "interaction_complete" ||
      frame.event === "interaction_failed" ||
      frame.event === "run_completed" ||
      frame.event === "run_failed" ||
      (frame.event === "system_notice" && systemNoticeClearsBusyState(frame)) ||
      frame.event === "message_delivery_failed"
    ) {
      // Queue draining follows run-level terminals so server-side
      // interaction correlation advances before the next send leaves.
      return false;
    }
    return null;
  }

  function isTerminalUserInputStatus(status?: string): boolean {
    return status === "completed" || status === "delivery_failed" || status === "failed";
  }

  function busyTransitionSortRank(frame: ConsoleFrame): number {
    const transition = busyTransitionForFrame(frame);
    // When session-history projection gives lifecycle frames the same
    // timestamp, a terminal event must win over its matching start/user
    // frame. Otherwise backfilled history can leave an idle agent marked
    // busy forever and trap future sends in the pending stack.
    return transition === false ? 1 : 0;
  }

  function busyReplayOrder(a: ConsoleFrame, b: ConsoleFrame): number {
    const timeDelta = (a.timestampMs || 0) - (b.timestampMs || 0);
    if (timeDelta !== 0) return timeDelta;
    const rankDelta = busyTransitionSortRank(a) - busyTransitionSortRank(b);
    if (rankDelta !== 0) return rankDelta;
    return (a.cursor || a.id || "").localeCompare(b.cursor || b.id || "");
  }

  function applyBusyState(identity: string, nextBusy: boolean): void {
    const wasBusy = identityBusyRef.current[identity] === true;
    identityBusyRef.current[identity] = nextBusy;
    if (wasBusy && !nextBusy) {
      clearSendingPanelsForIdentity(identity);
      maybeDrainHead(identity);
    }
  }

  /// Live path: fold the frame in place when it is not older than the newest
  /// lifecycle frame already folded. Frames arrive in order almost always,
  /// so this is O(1) per frame; a late frame (older timestamp) invalidates
  /// the fold and the next read replays the log once.
  function updateBusyStateForFrame(
    identity: string,
    frame: ConsoleFrame,
    added: boolean,
  ): void {
    const log = getOrCreateLog(identity);
    const replay = log.busyReplay;
    log.busyReplay = undefined;
    if (frame.event === "assistant_history_snapshot"
      || (frame.event === "frame_updated" && !log.busyFoldValid)) {
      recomputeBusyStateFromLog(identity);
      return;
    }
    if (!isAfterIdleWatermark(frame, log.idleSettledThrough)) return;
    const ts = frame.timestampMs ?? log.busyFoldedThroughMs;
    // A single saved append can extend the replay if it comes last in
    // both orders. Concurrent tools often share a timestamp. A stable
    // sort keeps an equal key last because it also ends the transcript.
    const history = frame.sourceKind === "session_history";
    const extendsReplay = history && added && frame.event !== "frame_updated"
      && !log.idleSettledThrough && replay?.version === log.version - 1
      && log.sorted?.at(-1) === frame && (frame.timestampMs ?? 0) > 0
      && (!replay.last || busyReplayOrder(replay.last, frame) <= 0);
    if (!log.busyFoldValid || ts < log.busyFoldedThroughMs || (history && !extendsReplay)) {
      recomputeBusyStateFromLog(identity);
      return;
    }
    // A full replay advances the timestamp even for a row with no transition.
    if (!log.busyLifecycle.fold(frame) && !extendsReplay) return;
    if (extendsReplay) log.busyReplay = { version: log.version, last: frame };
    log.busyFoldedThroughMs = ts;
    identityLifecycleRef.current[identity] = {
      interactionOpen: log.busyLifecycle.interactionOpen,
      runOpen: log.busyLifecycle.runOpen,
    };
    applyBusyState(identity, log.busyLifecycle.busy);
  }

  /// Full replay over the transcript-ordered lifecycle frames. Used for the
  /// initial fold, after in-place frame updates, and after a late frame;
  /// the ordinary live path never pays for it.
  function recomputeBusyStateFromLog(identity: string): void {
    const log = getOrCreateLog(identity);
    const lifecycle = new ConsoleActivityProjection();
    let foldedThrough = log.idleSettledThrough?.timestampMs ?? Number.NEGATIVE_INFINITY;
    // The rank for simultaneous lifecycle transitions is specific to
    // this fold. Keep the cached transcript in timestamp and cursor order.
    const ordered = framesAfterIdleWatermark(sortedEvents(log), log.idleSettledThrough)
      .slice()
      .sort(busyReplayOrder);
    for (const frame of ordered) {
      lifecycle.fold(frame);
      if (typeof frame.timestampMs === "number" && frame.timestampMs > foldedThrough) {
        foldedThrough = frame.timestampMs;
      }
    }
    log.busyLifecycle = lifecycle;
    log.busyReplay = { version: log.version, last: ordered.at(-1) };
    log.busyFoldedThroughMs = foldedThrough;
    log.busyFoldValid = true;
    identityLifecycleRef.current[identity] = {
      interactionOpen: lifecycle.interactionOpen,
      runOpen: lifecycle.runOpen,
    };
    applyBusyState(identity, lifecycle.busy);
  }

  /// Reconcile a server-history fetch into the identity log. Frames
  /// already present (by key) are skipped; new frames are appended.
  /// The live overlay is preserved — both sides feed the same log now.
  ///
  /// `available: false` means the runtime has no `EventLogStore`
  /// configured — the response is the in-memory recent buffer rather
  /// than authoritative replay. We still ingest those frames (they're
  /// the only backfill we'll ever get for this identity) and just
  /// remember that a refetch wouldn't get anything more, so SSE is the
  /// going-forward source of truth.
  function reconcileServerLog(
    identity: string,
    frames: ConsoleFrame[],
    available: boolean,
  ): boolean {
    const log = getOrCreateLog(identity);
    log.hasServerLog = available;
    // History reaches the activity ledger too (Today's turns, the 24 h
    // charts): each frame version once, by its row key, however often its
    // page loads; the ledger counts an event once across its copies.
    if (timelineScopeRef.current) feedHistoryToLedger(timelineScopeRef.current.ledger, identity, frames);
    let changed = false;
    let appended = false;
    for (const frame of frames) {
      if (!appendFrame(identity, frame)) continue;
      changed = true;
      appended = true;
    }
    // A backfill page can carry frames older than the live fold, so it
    // invalidates the incremental busy fold and replays once; a page that
    // added nothing leaves the fold alone.
    if (appended || !log.busyFoldValid) {
      log.busyFoldValid = false;
      recomputeBusyStateFromLog(identity);
    }
    if (recomputePhaseForIdentity(identity)) changed = true;
    return changed;
  }

  function newerCursor(a: string | undefined, b: string | undefined): string | undefined {
    const aSeq = cursorSeq(a);
    const bSeq = cursorSeq(b);
    if (aSeq === null) return b || a;
    if (bSeq === null) return a || b;
    return bSeq > aSeq ? b : a;
  }

  function olderCursor(a: string | undefined, b: string | undefined): string | undefined {
    const aSeq = cursorSeq(a);
    const bSeq = cursorSeq(b);
    if (aSeq === null) return b || a;
    if (bSeq === null) return a || b;
    return bSeq < aSeq ? b : a;
  }

  function noteIdentityTimelinePage(
    identity: string,
    page: ConsoleTimelinePage,
    target: { mode: "recent" | "since"; before?: string },
  ): boolean {
    const log = getOrCreateLog(identity);
    const previousOldest = log.oldestTimelineCursor;
    const previousLatest = log.latestTimelineCursor;
    const previousExhausted = log.olderHistoryExhausted;
    const previousExhaustedAtCursor = log.olderHistoryExhaustedAtCursor;
    extendTimelineCursors(log, page.frames);
    if (target.mode === "recent") {
      log.latestTimelineCursor = newerCursor(log.latestTimelineCursor, page.latestCursor);
      if (target.before) {
        log.olderHistoryExhausted = page.exhausted === true;
        log.olderHistoryExhaustedAtCursor =
          page.exhausted === true ? log.oldestTimelineCursor : undefined;
      } else if (!log.olderHistoryExhaustedAtCursor) {
        log.olderHistoryExhausted = page.exhausted === true;
      }
    } else {
      log.latestTimelineCursor = newerCursor(
        log.latestTimelineCursor,
        page.nextCursor || page.latestCursor,
      );
    }
    return (
      previousOldest !== log.oldestTimelineCursor ||
      previousLatest !== log.latestTimelineCursor ||
      previousExhausted !== log.olderHistoryExhausted ||
      previousExhaustedAtCursor !== log.olderHistoryExhaustedAtCursor
    );
  }

  function resetIdentityTimelineReplayMetadata(identity: string): boolean {
    const log = getOrCreateLog(identity);
    const changed =
      log.events.length > 0 ||
      log.byKey.size > 0 ||
      log.oldestTimelineCursor !== undefined ||
      log.latestTimelineCursor !== undefined ||
      log.olderHistoryExhausted !== false ||
      log.olderHistoryExhaustedAtCursor !== undefined;
    resetIdentityLogCore(log);
    log.busyReplay = undefined;
    log.answerHandoff = undefined;
    log.busyFoldValid = false;
    log.oldestTimelineCursor = undefined;
    log.latestTimelineCursor = undefined;
    log.olderHistoryExhausted = false;
    log.olderHistoryExhaustedAtCursor = undefined;
    log.olderHistoryFailed = false;
    return changed;
  }

  // Whether a member's mob is listed as not loaded (asleep, or unavailable).
  // A read the console makes on its own is not made for such a member: only
  // a person's act names a mob that is not loaded, so it stays not loaded
  // until someone asks for it.
  const identityHeldBack = (identity: string): boolean => consoleTransport.mobAddressing?.heldBack(identity) === true;
  /**
   * The team of a member that is held back: its name, whether it is asleep
   * (a person can wake it) or unavailable (nobody can, from here), and the
   * way to wake it. Null for a member whose mob is loaded.
   */
  const teamNotLoadedOf = (identity: string): ChatTeamNotLoaded | null => {
    if (!identityHeldBack(identity)) return null;
    const addressing = consoleTransport.mobAddressing;
    const doorMob = addressing?.door(identity).mobId ?? null;
    // The mob that is not loaded: the door's own, or, behind the launch
    // mob's door, the member's own mob.
    const ownMob = doorMob ?? (addressing ? memberMobId(identity, addressing.table) : null);
    const node = ownMob ? mobTree.find((mob) => mob.mobId === ownMob) : undefined;
    // Asleep or unavailable is read from the list that says the mob is not
    // loaded (the connection's newest), where that list holds the mob: the
    // roster the page shows can be an older one, and the two would differ.
    const listed = ownMob ? addressing?.listedMobs?.find((mob) => (mob.mob_id ?? "").trim() === ownMob) : undefined;
    const listedState = typeof listed?.state === "string" ? listed.state.trim() : "";
    const asleep = (listedState || node?.state) === "dormant";
    return {
      name: heldBackTeamName(identity),
      unavailable: !asleep,
      waking: doorMob ? wakingMobIds.has(doorMob) : false,
      ...(asleep && doorMob && consoleTransport.openMob ? { onWake: () => openMob(doorMob) } : {}),
    };
  };
  /** The name for people of the mob whose door serves a member, for a sentence about a member that is held back. */
  const heldBackTeamName = (identity: string): string | null => {
    const door = consoleTransport.mobAddressing?.door(identity).mobId;
    const node = door ? mobTree.find((mob) => mob.mobId === door) : undefined;
    return node ? mobFullName(node) : null;
  };

  async function queryIdentityTimelinePage(
    identity: string,
    target: {
      mode: "recent" | "since";
      after?: string;
      before?: string;
      limit?: number;
      /** A read the console makes on its own: the transport holds it back for a mob that is not loaded. */
      automatic?: boolean;
    },
  ): Promise<{ page: ConsoleTimelinePage; metadataChanged: boolean }> {
    const pageFact = await consoleController.timeline.query(
      {
        identity,
        mode: target.mode,
        after: target.after,
        before: target.before,
        limit: target.limit ?? 200,
        ...(target.automatic ? { automatic: true } : {}),
      },
    );
    const page = pageFact.value;
    const metadataChanged = noteIdentityTimelinePage(identity, page, target);
    return { page, metadataChanged };
  }

  function refreshIdentityTimelineNow(
    identity: string,
    options: { clearPhase?: boolean; automatic?: boolean } = {},
  ): Promise<void> {
    const normalized = identity.trim();
    if (!normalized) return Promise.resolve();
    if (options.automatic && identityHeldBack(normalized)) return Promise.resolve();
    const inFlight = timelineFetchInFlightRef.current[normalized];
    if (inFlight) {
      return inFlight.then(() => {
        if (options.clearPhase) {
          recomputePhaseForIdentity(normalized);
          forceRender();
        }
      });
    }

    setLoadingHistory((current) =>
      current[normalized] ? current : { ...current, [normalized]: true },
    );
    const log = getOrCreateLog(normalized);
    const deferred = log.reconcileOnOpen;
    log.reconcileOnOpen = false;
    const request = (async () => {
      const { page } = await queryIdentityTimelinePage(normalized, {
        mode: "recent",
        limit: 200,
        automatic: options.automatic,
      });
      reconcileServerLog(normalized, page.frames, page.available);
      forceRender();
    })().catch(error => {
      if (deferred) log.reconcileOnOpen = true;
      throw error;
    }).finally(() => {
      delete timelineFetchInFlightRef.current[normalized];
      setLoadingHistory((current) => {
        if (!current[normalized]) return current;
        const next = { ...current };
        delete next[normalized];
        return next;
      });
    });
    timelineFetchInFlightRef.current[normalized] = request;
    return request;
  }

  /** `by`: the chat asks on its own when its top comes into view (a scroll
   * the console cannot tell from a person's); "Load older history" is a
   * person's act. */
  async function loadOlderIdentityTimeline(identity: string, by?: ConsoleRequestBy): Promise<void> {
    const normalized = identity.trim();
    if (!normalized) return;
    if (by?.automatic && identityHeldBack(normalized)) return;
    const log = getOrCreateLog(normalized);
    // Never spend the live buffer's trim allowance on a prepend. Trimming
    // mid-page can drop the page we just fetched and reinstate its cursor,
    // leaving a gap and an apparently open run at the start of the log.
    const room = MAX_IDENTITY_LOG_EVENTS - log.events.length;
    const before = log.oldestTimelineCursor;
    if (room <= 0 || !before || log.olderHistoryLoading || log.olderHistoryExhausted) return;
    if (by?.automatic && log.olderHistoryFailed) return;
    log.olderHistoryFailed = false;
    log.olderHistoryLoading = true;
    forceRender();
    try {
      const { page } = await queryIdentityTimelinePage(normalized, {
        mode: "recent",
        before,
        limit: Math.min(HISTORY_PAGE_SIZE, room),
        automatic: by?.automatic,
      });
      if (identityLogRef.current[normalized] !== log) return;
      reconcileServerLog(normalized, page.frames, page.available);
      if (!page.exhausted && log.oldestTimelineCursor === before) log.olderHistoryFailed = true;
      // Older frames just folded in may be the first page to contain a
      // workgraph card for this identity; re-run the (idempotent) hydration
      // check so that case doesn't stay permanently un-hydrated.
      void hydrateWorkGraphCardsForIdentity(normalized);
    } catch {
      // A retry is a deliberate action. A layout change at the top of
      // the transcript must not create another request after a refusal.
      log.olderHistoryFailed = true;
    } finally {
      log.olderHistoryLoading = false;
      forceRender();
    }
  }

  function earlierHistoryFor(identity: string, log: IdentityLog, agent: ConsoleAgent | null) {
    if (!identityHasOlderHistory(log) || !log.oldestTimelineCursor) return undefined;
    return {
      // Search can read earlier pages without displacing live messages.
      // Keep inline loading available until the live buffer is full.
      atLimit: log.events.length >= MAX_IDENTITY_LOG_EVENTS,
      before: log.oldestTimelineCursor,
      load: async (before: string) => {
        // A page outside the live log never advances its cursor or folds
        // partial history into the member's busy state.
        const { value: page } = await consoleController.timeline.query({
          identity, mode: "recent", before, limit: HISTORY_PAGE_SIZE,
        });
        if (sendScope !== sendScopeRef.current || identityLogRef.current[identity] !== log || !page.available) {
          throw new Error("History unavailable");
        }
        let oldest = before;
        for (const frame of page.frames) oldest = olderCursor(oldest, frame.cursor) ?? oldest;
        if (!page.exhausted && oldest === before) throw new Error("History did not advance");
        const frames = sortedEvents({ ...createIdentityLogCore(), events: page.frames });
        const { entries } = deriveTimelineEntries(agent, frames, {
          renderInteractionStartsAsUser: true,
          renderTextDeltas: true,
          blobBaseUrl: baseUrl,
          hasOlderHistory: !page.exhausted,
        });
        return { entries: sanitizeConversationEntries(entries), before: page.exhausted ? null : oldest };
      },
    };
  }

  // Today's backfill (spec B4): one agent's recent history, up to 1000
  // frames, into its identity log and from there the activity ledger. Today
  // asks for the most active agents, four at a time.
  const loadDayHistoryRef = React.useRef<HistoryLoader>(() => Promise.resolve(false));
  loadDayHistoryRef.current = async (identity: string) => {
    const normalized = identity.trim();
    // No read is made on the console's own for an agent whose mob is listed
    // as not loaded. The answer says so: the agent is not counted as loaded
    // and is asked again when the roster next changes.
    if (!normalized || identityHeldBack(normalized)) return false;
    const target = { mode: "recent", limit: 1000, automatic: true } as const;
    const { value: page } = await consoleController.timeline.query({ identity: normalized, ...target });
    if (timelineScopeRef.current?.owner !== consoleController) return false;
    const metadataChanged = noteIdentityTimelinePage(normalized, page, target);
    if (reconcileServerLog(normalized, page.frames, page.available) || metadataChanged) forceRender();
    if (!page.available) return "unavailable";
    return page.exhausted === false ? "limited" : true;
  };
  // Each transport owns a separate queue. An old queue cannot ask the next
  // gateway for the history of an identity that happens to share a name.
  const loadDayHistory = React.useCallback<HistoryLoader>((identity) =>
    timelineScopeRef.current?.owner === consoleController
      ? loadDayHistoryRef.current(identity) : Promise.resolve(false), [consoleController]);

  /// Render-time chat view: transcript time is the primary order. Aggregate
  /// cursor order is useful for replay paging, but it can arrive out of
  /// conversational order when delayed peer-message/session-history frames are
  /// backfilled after newer tool or completion frames. Use cursor only as a
  /// stable tie-breaker for same-timestamp frames.
  function getSortedFrames(identity: string): ConsoleFrame[] {
    const log = identityLogRef.current[identity];
    if (!log) return [];
    return sortedEvents(log);
  }

  const derivedTranscriptRef = React.useRef<
    Record<
      string,
      {
        version: number;
        length: number;
        agent: ConsoleAgent | null;
        sortedFrames: ConsoleFrame[];
        activeRunId: string | null;
        conversationEntries: ConversationTimelineEntry[];
        derivation: TimelineDerivation;
        agentKey: string;
        hasOlderHistory: boolean;
      }
    >
  >({});
  function derivedTranscriptFor(
    identity: string,
    panelId: string,
    agent: ConsoleAgent | null,
  ) {
    const log = getOrCreateLog(identity);
    const cached = derivedTranscriptRef.current[identity];
    // Roster refreshes replace agent objects without changing them; the
    // derivation reads only the agent's plain fields, so key on its content
    // and keep the object the cached derivation was built with.
    const agentKey = agent ? JSON.stringify(agent) : "";
    if (cached && cached.agentKey === agentKey) agent = cached.agent;
    // Paging metadata can change without a frame (an empty last page).
    const hasOlderHistory = identityHasOlderHistory(log);
    if (cached && cached.sortedFrames === log.sorted && cached.version === log.version && cached.agent === agent
      && cached.hasOlderHistory === hasOlderHistory) {
      return cached;
    }
    const sortedFrames = framesVisibleInPanel(getSortedFrames(identity), panelId);
    // Continues the previous derivation when only streamed text arrived, so a
    // token costs O(token) instead of a pass over the whole identity log.
    const derivation = deriveTimelineEntries(agent, sortedFrames, {
      renderInteractionStartsAsUser: true,
      renderTextDeltas: true,
      blobBaseUrl: baseUrl,
      hasOlderHistory,
    }, cached?.derivation);
    // Visibility filtering belongs to this snapshot. Draft, layout and
    // connection changes must not allocate another transcript for ChatPane.
    // An identical delivered-send replay advances the log version but
    // keeps the immutable entries. Preserve ChatPane's measured page key.
    const conversationEntries = cached && cached.derivation.entries === derivation.entries
      ? cached.conversationEntries : sanitizeConversationEntries(derivation.entries);
    const activeRunId = activeRunIdFromFrames(
      sortedFrames,
      cached && hasSortedPrefix(log, cached) ? cached : undefined,
    );
    const next = {
      version: log.version, length: sortedFrames.length, agent, sortedFrames, activeRunId,
      conversationEntries, derivation, agentKey, hasOlderHistory,
    };
    derivedTranscriptRef.current[identity] = next;
    return next;
  }

  // The server fallback and each pane's local phase are independent of
  // the timeline. Share the fold across panes showing the same identity.
  const panelPhaseRef = React.useRef(new WeakMap<IdentityLog, {
    sortedFrames: ConsoleFrame[];
    length: number;
    version: number;
    watermark?: IdleWatermark;
    activity: ConsoleActivityProjection;
  }>());
  function panelPhaseFor(
    log: IdentityLog,
    sortedFrames: ConsoleFrame[],
    inputs: Omit<Parameters<typeof resolvePanelResponsePhase>[0], "frames">,
  ): ReturnType<typeof resolvePanelResponsePhase> {
    if (inputs.hasLocalPhase) return inputs.localPhase ?? null;
    const cached = panelPhaseRef.current.get(log);
    const prior = cached && cached.watermark === log.idleSettledThrough && hasSortedPrefix(log, cached) ? cached : null;
    const activity = prior?.activity ?? new ConsoleActivityProjection();
    if (!prior || prior.version !== log.version) {
      for (let i = prior?.length ?? 0; i < sortedFrames.length; i++) {
        const frame = sortedFrames[i];
        if (PANEL_ROUTABLE_EVENTS.has(frame.event) && isAfterIdleWatermark(frame, log.idleSettledThrough)) {
          activity.fold(frame);
        }
      }
      panelPhaseRef.current.set(log, {
        sortedFrames, length: sortedFrames.length, version: log.version,
        watermark: log.idleSettledThrough, activity,
      });
    }
    // Same terminal precedence as resolvePanelResponsePhase.
    return activity.phase ?? (activity.terminal ? null : inputs.serverPhase ?? null);
  }

  function framesVisibleInPanel(
    frames: ConsoleFrame[],
    panelId: string,
  ): ConsoleFrame[] {
    void panelId;
    // Panel ids are ephemeral UI instance ids. Persisted user_input frames
    // keep the original `console:<panel-id>` origin, so filtering by the
    // current panel id hides the operator's historical prompts after a
    // refresh or reopen. Identity-scoped logs are already routed before
    // this point, so every frame in the identity log belongs in the pane.
    return frames;
  }

  // Unfiltered recent-frames ring for topology-class panels that need to
  // see tool calls (peer-comms send_*, etc.) in addition to interaction
  // lifecycle. The activity rail filters tool events out; this buffer
  // doesn't.
  function commitLiveFrames(frames: ConsoleFrame[], cause: RenderCause = "frame"): void {
    liveFramesRef.current = frames;
    // Published with the next scheduled render instead of per call, so a
    // frame burst commits the topology buffer once.
    liveFramesDirtyRef.current = true;
    forceRender(cause);
  }

  // ──────────────────────────────────────────────────────────────
  // Queue entries are immutable attempts once dispatched. Persistence requires
  // an opaque authenticated host scope; unknown outcomes never auto-replay.
  const sendControllerRef = React.useRef(consoleController);
  sendControllerRef.current = consoleController;
  const transientSendScope = React.useMemo(() => `transient:${createIdempotencyKey()}`, [consoleController]);
  const sendScope = persistentSendScope || `${transientSendScope}:${baseUrl}`;
  const [composerTabId] = React.useState(() => {
    try { return consoleComposerTabId(window.sessionStorage, createIdempotencyKey); }
    catch { return createIdempotencyKey(); }
  });
  const composerIdFor = (panelKey: string) => JSON.stringify([composerTabId, panelKey]);
  const sendScopeRef = React.useRef(sendScope);
  const persistentSendScopeRef = React.useRef(persistentSendScope);
  const pendingStackRef = React.useRef<Record<string, PendingItem[]>>({});
  const pendingQuoteEditsRef = React.useRef(new Set<string>());
  const autoDrainRequestedRef = React.useRef(new Map<string, { inFlight: boolean; token: string }>());
  const sendRetryEpochRef = React.useRef(0);
  const pendingStorageErrorRef = React.useRef<Record<string, string>>({});
  const queueStorageBannerRef = React.useRef<{ scope: string; identity: string; message: string } | null>(null);
  const [contextDrafts, setContextDrafts] = React.useState<Record<string, ConsoleContextRecord[]>>({});
  const [submittedFrames, setSubmittedFrames] = React.useState<Record<string, string>>({});
  const loadedComposerDraftsRef = React.useRef<Record<string, { text: string; contexts: ConsoleContextRecord[] }>>({});
  // The chats closed because their mob was forgotten (created again under
  // its id, or gone from the list): a draft such a pane writes as it closes
  // is not kept.
  const forgottenPanelKeysRef = React.useRef(new Set<string>());
  function storedComposerDraft(identity: string, panelKey: string) {
    const namespace = persistentSendScopeRef.current;
    const key = `${sendScopeRef.current}:${composerIdFor(panelKey)}`;
    if (!loadedComposerDraftsRef.current[key]) {
      try {
        const storage = browserComposerStorage();
        loadedComposerDraftsRef.current[key] = namespace && storage
          ? loadConsoleComposerDraft(storage, namespace, identity, composerIdFor(panelKey)) : { text: "", contexts: [] };
      } catch (error) {
        pendingStorageErrorRef.current[identity] = errorMessage(error);
        return { text: "", contexts: [] };
      }
    }
    return loadedComposerDraftsRef.current[key];
  }
  function persistComposerDraft(identity: string, panelKey: string, text: string, contexts: ConsoleContextRecord[]): boolean {
    // The pane flushes its debounced draft while unmounting. Its captured
    // namespace/composer still owns this write even after outbound work stops,
    // unless its user signed out: then nothing of theirs is kept.
    if (callerHandlersRef.current.signingOut()) return true;
    if (forgottenPanelKeysRef.current.has(panelKey)) return true;
    const namespace = persistentSendScopeRef.current;
    try {
      validateConsoleContexts(contexts);
      if (namespace) {
        const storage = browserComposerStorage();
        if (!storage) throw new Error("Draft storage is unavailable.");
        saveConsoleComposerDraft(storage, namespace, identity, { text, contexts }, composerIdFor(panelKey));
      }
      loadedComposerDraftsRef.current[`${sendScopeRef.current}:${composerIdFor(panelKey)}`] = { text, contexts };
      return true;
    } catch (error) {
      setActionError(`Draft remains visible but was not saved: ${errorMessage(error)}`);
      return false;
    }
  }
  if (sendScopeRef.current !== sendScope) {
    // Render uses scope-prefixed draft keys, so prior-principal text is never exposed.
    sendScopeRef.current = sendScope;
    pendingStackRef.current = {};
    autoDrainRequestedRef.current.clear();
    pendingQuoteEditsRef.current.clear();
    pendingStorageErrorRef.current = {};
    queueStorageBannerRef.current = null;
    loadedComposerDraftsRef.current = {};
    for (const optimistic of Object.values(optimisticUserByPanelKeyRef.current)) {
      optimistic.objectUrls?.forEach((url) => URL.revokeObjectURL(url));
    }
    optimisticUserByPanelKeyRef.current = {};
  }
  React.useEffect(() => {
    setDraftByKey({});
    setContextDrafts({});
    setSubmittedFrames({});
    setSendingPanels(new Set());
    setPendingChecks({});
    setDeliveredNotices({});
  }, [sendScope]);
  persistentSendScopeRef.current = persistentSendScope;
  React.useEffect(() => {
    callerHandlersRef.current.onStorageScope(persistentSendScope);
    if (!persistentSendScope) return;
    // Files staged when the same person's login ended come back with them.
    const carried = callerHandlersRef.current.takeCarriedAttachments(persistentSendScope);
    if (!carried) return;
    const restored: Record<string, StagedAttachment[]> = {};
    for (const [identity, files] of Object.entries(carried)) {
      if (stagedAttachmentsRef.current[identity]?.length) continue;
      restored[identity] = files.map((file, index) => ({
        id: `restored-${Date.now().toString(36)}-${index}`,
        file,
        previewUrl: URL.createObjectURL(file),
      }));
    }
    setStagedAttachmentsByIdentity((current) => ({ ...restored, ...current }));
  }, [persistentSendScope]);
  // Where an earlier console kept every user's queue under the host's
  // namespace alone; this user may import it once (importLegacyPending).
  const hostOnlyQueueNamespaceRef = React.useRef<string | null>(null);
  hostOnlyQueueNamespaceRef.current = serverStorageScope && hostStorageNamespace ? hostStorageNamespace : null;
  const scopedDraftKey = (panelKey: string) => `${sendScopeRef.current}:${panelKey}`;

  function loadPendingStack(identity: string): PendingItem[] {
    const namespace = persistentSendScopeRef.current;
    if (!namespace) return pendingStackRef.current[identity] ?? [];
    const storage = browserLocalStorage();
    if (!storage) {
      pendingStorageErrorRef.current[identity] = "Queue storage is unavailable. Your message has not been sent.";
      return pendingStackRef.current[identity] ?? [];
    }
    const loaded = loadConsoleSendAttempts(storage, namespace, identity);
    if (loaded.kind === "blocked") {
      pendingStorageErrorRef.current[identity] = loaded.reason;
      return pendingStackRef.current[identity] ?? [];
    }
    delete pendingStorageErrorRef.current[identity];
    return loaded.attempts;
  }

  function getPendingStack(identity: string): PendingItem[] {
    return pendingStackRef.current[identity] ??= loadPendingStack(identity);
  }

  function commitPendingStack(identity: string, update: (prev: PendingItem[]) => PendingItem[], legacyImported = false): boolean {
    if (!lifetimeRef.current.active) return false;
    const previous = getPendingStack(identity);
    let next = update(previous);
    const namespace = persistentSendScopeRef.current;
    if (namespace) {
      try {
        const storage = browserLocalStorage();
        if (!storage) throw new Error("Queue storage is unavailable.");
        const clean = (items: PendingItem[]) => items.map(({ status: _status, editing: _editing, expanded: _expanded, ...attempt }) => attempt);
        const saved = saveConsoleSendAttempts(storage, namespace, identity, clean(next), clean(previous), legacyImported);
        next = saved.map((attempt) => ({ ...next.find((item) => item.id === attempt.id), ...attempt }));
        delete pendingStorageErrorRef.current[identity];
        const banner = queueStorageBannerRef.current;
        if (banner?.scope === sendScopeRef.current && banner.identity === identity) {
          setActionError((current) => current === banner.message ? "" : current);
          queueStorageBannerRef.current = null;
        }
      } catch (error) {
        // The composer or prior queue stays visible until persistence succeeds.
        pendingStorageErrorRef.current[identity] = errorMessage(error);
        const message = `Queue could not be saved: ${errorMessage(error)}`;
        queueStorageBannerRef.current = { scope: sendScopeRef.current, identity, message };
        setActionError(message);
        forceRender();
        return false;
      }
    }
    pendingStackRef.current[identity] = next;
    forceRender();
    return true;
  }

  async function setPendingStack(identity: string, update: (prev: PendingItem[]) => PendingItem[], legacyImported = false): Promise<boolean> {
    const generation = lifetimeRef.current.generation;
    if (!lifetimeRef.current.active) return false;
    const scope = sendScopeRef.current;
    const controller = sendControllerRef.current;
    const namespace = persistentSendScopeRef.current;
    if (!namespace) return commitPendingStack(identity, update, legacyImported);
    return withConsoleSendStorageLock(consoleSendStorageKey(namespace, identity), () => {
      if (!lifetimeRef.current.active || generation !== lifetimeRef.current.generation || scope !== sendScopeRef.current || controller !== sendControllerRef.current) return false;
      // Every durable writer shares this lock, including enqueue/edit/discard.
      const visible = getPendingStack(identity);
      pendingStackRef.current[identity] = loadPendingStack(identity).map((attempt) => ({
        ...visible.find((item) => item.id === attempt.id), ...attempt,
      }));
      return commitPendingStack(identity, update, legacyImported);
    }).catch((error) => { setActionError(errorMessage(error)); return false; });
  }

  React.useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      const namespace = persistentSendScopeRef.current;
      if (!namespace) return;
      for (const identity of Object.keys(pendingStackRef.current)) {
        if (event.key !== null && event.key !== consoleSendStorageKey(namespace, identity)) continue;
        pendingStackRef.current[identity] = loadPendingStack(identity);
      }
      sendRetryEpochRef.current += 1;
      forceRender();
    };
    const onRetryOpportunity = () => { sendRetryEpochRef.current += 1; forceRender(); };
    window.addEventListener("storage", onStorage);
    window.addEventListener("focus", onRetryOpportunity);
    window.addEventListener("online", onRetryOpportunity);
    return () => {
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("focus", onRetryOpportunity);
      window.removeEventListener("online", onRetryOpportunity);
    };
  }, []);

  React.useEffect(() => {
    const timer = window.setInterval(() => {
      let changed = false;
      for (const [identity, items] of Object.entries(pendingStackRef.current)) {
        const next = items.map((item) => recoverConsoleSendAttempt(item, Date.now()));
        if (next.some((item, index) => item !== items[index])) {
          pendingStackRef.current[identity] = next;
          changed = true;
        }
      }
      if (changed) forceRender();
    }, 15_000);
    return () => window.clearInterval(timer);
  }, []);

  // Per-identity busy state — driven by interaction lifecycle events on
  // the SSE stream. Used both for the stack's "agent busy" indicator
  // and to decide whether a fresh Send should bypass the stack
  // (idle + empty stack) or push to it (anything else).
  const identityBusyRef = React.useRef<Record<string, boolean>>({});
  const identityLifecycleRef = React.useRef<
    Record<string, { interactionOpen: boolean; runOpen: boolean }>
  >({});
  const isIdentityBusy = (identity: string) =>
    identityBusyRef.current[identity] === true;

  // Phase tracking (per-panel, unchanged)
  const phaseRef = React.useRef<
    Record<string, "waiting" | "tool-executing" | "generating" | null>
  >({});
  const phaseValueByKey = React.useRef<
    Record<string, "waiting" | "tool-executing" | "generating" | null>
  >({});
  const phaseSinceByKey = React.useRef<Record<string, number>>({});
  const phaseTimerByKey = React.useRef<Record<string, number>>({});

  // Per-identity refresh debounce timers
  const refreshTimersRef = React.useRef<Record<string, number>>({});

  const experienceLoadInFlightRef = React.useRef<Promise<ConsoleAgent[]> | null>(
    null,
  );
  const experienceLoadGenerationRef = React.useRef(-1);
  // Stable agent ref for async callbacks
  const agentsRef = React.useRef<ConsoleAgent[]>([]);
  const identityAliasesRef = React.useRef<ConsoleIdentityAliasMap>(new Map());
  React.useEffect(() => {
    agentsRef.current = agents;
    identityAliasesRef.current = buildConsoleIdentityAliasMap(agents);
  }, [agents]);

  const initialTargetOpened = React.useRef(false);
  const dockLayoutHydrated = React.useRef(false);
  const [dockReady, setDockReady] = React.useState(false);
  const dockLayoutRestored = React.useRef(false);
  const initialHistoryTarget = React.useRef<MetaDockTarget | null>(null);
  // The saved panes whose member the first roster did not list, by pane.
  const restoredPanelsAwaitingRosterRef = React.useRef(new Map<string, MetaDockTarget>());
  const dockLayoutRestoring = React.useRef(false);
  /** The layout this tab last restored or stored, under its key. */
  const dockLayoutWritten = React.useRef<{ key: string; layout: string } | null>(null);

  // =========================================================================
  // DOCK CONTROLLER
  // =========================================================================

  const dock = useConsoleDockController<MetaDockTarget>({
    createPanelState: ({ target }) => ({
      id: createConsoleId("panel"),
      target: target || null,
      mode: "console" as const,
    }),
  });
  // Expanding a pane is temporary. Keep the saved sidebar, rail and split
  // dimensions intact, including when a compact workspace changes size.
  const [maximizedPane, setMaximizedPane] = React.useState<string | null>(null);
  const focusedVoiceIdentity = dock.focusedTarget?.kind === "agent-chat"
    ? dock.focusedTarget.identity || dock.focusedTarget.memberId
    : null;
  const voiceView = useVoiceLayout(voiceState, focusedVoiceIdentity);
  // Focus temporarily expands the pane. Leaving the call restores whatever
  // the user had maximized independently of voice.
  const paneExpanded = maximizedPane !== null && maximizedPane === dock.viewState.focusedPanelId;
  const maximized = paneExpanded || voiceView.layout === "focus";
  React.useLayoutEffect(() => {
    if (maximizedPane && !paneExpanded) setMaximizedPane(null);
  }, [maximizedPane, paneExpanded]);
  const maximizePane = React.useCallback((panelId: string | null) => {
    if (panelId === null && voiceView.layout === "focus") voiceView.setLayout("stage");
    setMaximizedPane(panelId);
  }, [voiceView.layout, voiceView.setLayout]);

  const currentDockLayoutStorageKey = React.useMemo(
    () => dockLayoutStorageKey(sendScope),
    [sendScope],
  );

  // Start a selected chat's read once the roster has resolved its target.
  // The dock effect joins it after mounting the pane.
  function startVisibleHistory(target: MetaDockTarget | null | undefined, selectingTab = false) {
    if (target?.kind !== "agent-chat") return;
    const addressing = consoleTransport.mobAddressing;
    if (addressing && !addressing.answered) return;
    const identity = target.identity || target.memberId;
    if (addressing?.enabled) {
      // During a roster refresh the transport can already hold different
      // doors from the page. Only overlap a tab switch for a listed member
      // whose current, unambiguous hosted door agrees with this roster.
      if (!selectingTab || !rosterIsWhole || experienceLoadInFlightRef.current
        || addressing.listedSource !== experience || addressing.sharedKey(identity)
        || addressing.heldBack(identity) || !addressing.door(identity).mobId
        || !agents.some(agent => agent.identity === identity)) return;
    }
    const log = getOrCreateLog(identity);
    if (log.hasServerLog !== null && !log.reconcileOnOpen) return;
    void refreshIdentityTimelineNow(identity, { automatic: true }).catch(() => {});
  }

  function selectWorkspaceTab(id: string) {
    // Mounting the other half of a split can take a full transcript render.
    // Start the selected tab's missing pages in the same turn as the click.
    if (id !== dock.viewState.activeTabId) {
      const tab = dock.viewState.tabs.find(tab => tab.id === id);
      const selected = new Set(collectConsoleDockPanelIds(tab?.layout));
      for (const panel of dock.viewState.panels) {
        if (selected.has(panel.id)) startVisibleHistory(panel.target, true);
      }
    }
    dock.selectTab(id);
  }

  // A layout effect, so the saved layout lands in a synchronous follow-up
  // commit before paint, before any input can be handled. As a passive effect
  // it ran a task later, and a click in between (opening a nav panel) was
  // overwritten by the restore.
  React.useLayoutEffect(() => {
    if (!experience || dockLayoutHydrated.current) return;
    dockLayoutHydrated.current = true;
    setDockReady(true);
    try {
      const raw = localStorage.getItem(currentDockLayoutStorageKey);
      if (!raw) return;
      const parsed = JSON.parse(raw) as ConsoleDockState<MetaDockTarget>;
      const restored = normalizeConsoleDockState(parsed);
      if (restored.tabs.length === 0 || restored.panels.length === 0) return;
      // Saved labels and targets are preferences, not current authority. A
      // different principal on the same runtime must not inherit a hidden
      // identity (or its draft) merely because the browser saved that pane.
      const byKey = dockAgentsByKey(agents);
      restored.panels = restored.panels.map(panel => {
        const target = panel.target;
        if (!target || (target.kind !== "agent-chat" && target.kind !== "identity-inspect")) return panel;
        const identity = target.identity || target.memberId;
        const agent = byKey.get(identity);
        // The first roster of a stock connection may list the launch mob
        // alone: a pane whose member it does not list is remembered, and
        // gets its member back if the roster of every mob lists it.
        if (!agent) restoredPanelsAwaitingRosterRef.current.set(panel.id, target);
        return { ...panel, target: agent ? (target.kind === "agent-chat" ? buildDockTarget(agent) : buildInspectTarget(agent)) : null };
      });
      dockLayoutRestored.current = true;
      dockLayoutRestoring.current = true;
      dock.setState(restored);
      // The dock indexes panels by ID, keeping the last entry if saved IDs repeat.
      const targets = new Map(restored.panels.map(panel => [panel.id, panel.target] as const));
      const focused = restored.focusedPanelId ? targets.get(restored.focusedPanelId) : null;
      if (focused?.kind === "agent-chat") {
        initialHistoryTarget.current = focused;
      } else {
        // A control can have focus beside a chat. Start just the first visible
        // chat and keep all other reads on the normal dock path.
        const active = restored.tabs.find(tab => tab.id === restored.activeTabId);
        initialHistoryTarget.current = collectConsoleDockPanelIds(active?.layout)
          .map(id => targets.get(id))
          .find(target => target?.kind === "agent-chat") ?? null;
      }
    } catch {
      /* ignore corrupt saved layout */
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentDockLayoutStorageKey, experience]);

  React.useEffect(() => {
    if (!experience || !dockLayoutHydrated.current) return;
    if (dockLayoutRestoring.current) {
      dockLayoutRestoring.current = false;
      dockLayoutWritten.current = { key: currentDockLayoutStorageKey, layout: JSON.stringify(dock.state) };
      return;
    }
    // Written only when this tab's layout changed: an experience reload
    // alone leaves what another tab of this user arranged in place.
    const layout = JSON.stringify(dock.state);
    const written = dockLayoutWritten.current;
    if (written?.key === currentDockLayoutStorageKey && written.layout === layout) return;
    try {
      localStorage.setItem(currentDockLayoutStorageKey, layout);
      dockLayoutWritten.current = { key: currentDockLayoutStorageKey, layout };
    } catch {
      /* ignore storage failures */
    }
  }, [currentDockLayoutStorageKey, dock.state, experience]);

  // =========================================================================
  // PHASE TRACKING (unchanged logic)
  // =========================================================================

  function clearPhaseTimer(panelKey: string) {
    const timer = phaseTimerByKey.current[panelKey];
    if (timer !== undefined) {
      window.clearTimeout(timer);
      delete phaseTimerByKey.current[panelKey];
    }
  }

  function commitPanelPhase(
    panelKey: string,
    phase: "waiting" | "tool-executing" | "generating" | null,
  ): boolean {
    const previous = phaseValueByKey.current[panelKey] ?? null;
    clearPhaseTimer(panelKey);
    phaseValueByKey.current[panelKey] = phase;
    phaseSinceByKey.current[panelKey] = Date.now();
    phaseRef.current[panelKey] = phase;
    return previous !== phase;
  }

  function schedulePanelPhase(
    panelKey: string,
    phase: "waiting" | "tool-executing" | "generating" | null,
    delayMs: number,
  ) {
    clearPhaseTimer(panelKey);
    phaseTimerByKey.current[panelKey] = window.setTimeout(() => {
      delete phaseTimerByKey.current[panelKey];
      phaseValueByKey.current[panelKey] = phase;
      phaseSinceByKey.current[panelKey] = Date.now();
      phaseRef.current[panelKey] = phase;
      forceRender();
    }, delayMs);
  }

  function updatePanelPhaseFromFrame(
    panelKey: string,
    frame: ConsoleFrame,
    projectedPhase: "waiting" | "tool-executing" | "generating" | null = null,
  ): boolean {
    const currentPhase = phaseValueByKey.current[panelKey] ?? null;
    const elapsedMs = Date.now() - (phaseSinceByKey.current[panelKey] ?? 0);
    switch (frame.event) {
      case "user_input":
        if (isTerminalUserInputStatus(frame.status)) return commitPanelPhase(panelKey, projectedPhase);
        return commitPanelPhase(panelKey, "waiting");
      case "interaction_started":
      case "run_started":
        return commitPanelPhase(panelKey, "waiting");
      case "tool_call_requested":
      case "tool_call":
      case "tool_execution_started":
      case "server_tool_content":
        if (frame.event === "server_tool_content") {
          if (isTerminalServerToolContentFrame(frame)) {
            return commitPanelPhase(panelKey, "waiting");
          }
          if (!isActiveServerToolContentFrame(frame)) {
            return false;
          }
        }
        if (currentPhase === "waiting" && elapsedMs < 300) {
          schedulePanelPhase(panelKey, "tool-executing", 300 - elapsedMs);
          return true;
        }
        return commitPanelPhase(panelKey, "tool-executing");
      case "tool_result_received":
      case "tool_execution_completed":
        // A completed tool means this specific operation is done, but the
        // agent turn is still active until a terminal text/run frame arrives.
        // Keep the pane visibly busy so mid-turn sends queue instead of
        // slipping into the runtime as a live boundary input.
        return commitPanelPhase(panelKey, "waiting");
      case "reasoning_delta":
        return commitPanelPhase(panelKey, "generating");
      case "reasoning_complete":
        return commitPanelPhase(panelKey, "waiting");
      case "text_delta": {
        if (currentPhase === "tool-executing") {
          const r = Math.max(0, 300 - elapsedMs);
          if (r > 0) {
            schedulePanelPhase(panelKey, "generating", r);
            return true;
          }
        }
        if (currentPhase === "waiting" && elapsedMs < 300) {
          schedulePanelPhase(panelKey, "generating", 300 - elapsedMs);
          return true;
        }
        return commitPanelPhase(panelKey, "generating");
      }
      case "text_complete":
        return commitPanelPhase(panelKey, projectedPhase);
      case "interaction_complete":
      case "interaction_failed":
        return commitPanelPhase(panelKey, projectedPhase);
      case "run_completed":
      case "run_failed":
        return commitPanelPhase(panelKey, projectedPhase);
      case "system_notice":
        if (systemNoticeClearsBusyState(frame)) return commitPanelPhase(panelKey, projectedPhase);
        return false;
      case "turn_completed":
        if (isTerminalTurnCompletedFrame(frame)) {
          return commitPanelPhase(panelKey, projectedPhase);
        }
        return false;
      case "message_delivery_failed":
        return commitPanelPhase(panelKey, projectedPhase);
      default:
        return false;
    }
  }

  // The SSE handler runs from inside the stream effect, so its
  // closure captures `dock` from the first render — when panels[] was empty.
  // Route panel-iterating phase updates through a ref so they always see the
  // current panel set; otherwise interaction_started/text_delta/
  // interaction_complete arrive at panel:none and the typing indicator
  // sticks at "waiting" indefinitely (and the "still busy" perception breaks
  // the pending-stack auto-queue, which depends on `identityBusyRef`).
  const dockRef = React.useRef(dock);
  dockRef.current = dock;

  // Helper: update phase for ALL panels showing a given identity
  function updatePhaseForIdentity(identity: string, frame: ConsoleFrame): boolean {
    // Replayed history can arrive after live events. Reconcile the retained
    // lifecycle evidence without animating saved auxiliary rows as new work.
    // In-place updates may change the same scope.
    if (frame.sourceKind === "session_history" || frame.event === "assistant_history_snapshot"
      || frame.event === "frame_updated") {
      return recomputePhaseForIdentity(identity);
    }
    if (!isAfterIdleWatermark(frame, identityLogRef.current[identity]?.idleSettledThrough)) return false;
    let changed = false;
    for (const panel of dockRef.current.viewState.panels) {
      const target = panel.target as MetaDockTarget | null;
      if (!target || target.kind !== "agent-chat") continue;
      if ((target.identity || target.memberId) !== identity) continue;
      if (updatePanelPhaseFromFrame(
        buildPanelConversationKey(panel.id, target),
        frame,
        getOrCreateLog(identity).busyLifecycle.phase,
      )) changed = true;
    }
    return changed;
  }

  // Helper: clear phase for all panels showing a given identity
  function clearPhaseForIdentity(identity: string): boolean {
    let changed = false;
    for (const panel of dockRef.current.viewState.panels) {
      const target = panel.target as MetaDockTarget | null;
      if (!target || target.kind !== "agent-chat") continue;
      if ((target.identity || target.memberId) !== identity) continue;
      if (commitPanelPhase(buildPanelConversationKey(panel.id, target), null)) {
        changed = true;
      }
    }
    return changed;
  }

  function commitPhaseForIdentity(
    identity: string,
    phase: "waiting" | "tool-executing" | "generating" | null,
  ): boolean {
    let changed = false;
    for (const panel of dockRef.current.viewState.panels) {
      const target = panel.target as MetaDockTarget | null;
      if (!target || target.kind !== "agent-chat") continue;
      if ((target.identity || target.memberId) !== identity) continue;
      if (commitPanelPhase(buildPanelConversationKey(panel.id, target), phase)) {
        changed = true;
      }
    }
    return changed;
  }

  function recomputePhaseForIdentity(identity: string): boolean {
    if (!findChatTargetFor(identity)) return false;
    const frames = framesAfterIdleWatermark(
      getSortedFrames(identity),
      identityLogRef.current[identity]?.idleSettledThrough,
    ).filter((frame) => PANEL_ROUTABLE_EVENTS.has(frame.event));
    const phase = inferResponsePhaseFromFrames(frames, null);
    let changed = false;
    for (const panel of dockRef.current.viewState.panels) {
      const target = panel.target as MetaDockTarget | null;
      if (!target || target.kind !== "agent-chat") continue;
      if ((target.identity || target.memberId) !== identity) continue;
      if (commitPanelPhase(buildPanelConversationKey(panel.id, target), phase)) {
        changed = true;
      }
    }
    return changed;
  }

  // The member status poll is the server's authoritative idle signal (see
  // lib/idle-reconcile.ts). A fold that still holds an owner open after the
  // member finished (frames that opened it never got a matching terminal)
  // reads "working" and queues every send; two idle polls in a row, at
  // least IDLE_SETTLE_MIN_GAP_MS apart and with no frame for the member
  // since the first, settle every frame the console had seen.
  const settleIdleIdentitiesRef = React.useRef<
    (agents: ConsoleAgent[], logVersionsAtRequest: Map<string, number>) => void
  >(() => {});
  function settleIdleIdentities(
    agents: ConsoleAgent[],
    logVersionsAtRequest: Map<string, number>,
  ): void {
    // On startup there may be no conversation to settle. Check again at
    // receipt in case a log arrived while the roster was in flight.
    if (!logVersionsAtRequest.size && !Object.keys(identityLogRef.current).length) return;
    let changed = false;
    const nowMs = idleSettleClock.now();
    function settle(agent: ConsoleAgent, identity: string | undefined) {
      if (!identity) return;
      const log = identityLogRef.current[identity];
      if (!log) return;
      const suffix = `:agent-chat:${identity}`;
      const sendInFlight =
        [...sendingPanelsRef.current].some((panelKey) => panelKey.endsWith(suffix)) ||
        Object.keys(optimisticUserByPanelKeyRef.current).some((panelKey) => panelKey.endsWith(suffix));
      const panelPhase = Object.entries(phaseValueByKey.current).find(
        ([panelKey, phase]) => panelKey.endsWith(suffix) && phase != null,
      )?.[1] ?? null;
      const decision = decideIdleSettlement({
        agent,
        logVersionAtRequest: logVersionsAtRequest.get(identity),
        logVersionNow: log.version,
        sendInFlight,
        foldBusy: log.busyLifecycle.busy || isIdentityBusy(identity),
        foldPhase: log.busyLifecycle.phase ?? panelPhase,
        armed: log.idlePollArmed,
        nowMs,
      });
      if (decision === "arm") log.idlePollArmed = { version: log.version, atMs: nowMs };
      if (decision !== "settle") {
        if (decision === "reset") log.idlePollArmed = undefined;
        return;
      }
      log.idlePollArmed = undefined;
      const watermark = idleWatermarkFor(log.events);
      if (!watermark) return;
      log.idleSettledThrough = watermark;
      log.busyLifecycle = new ConsoleActivityProjection();
      log.busyFoldedThroughMs = watermark.timestampMs;
      log.busyFoldValid = true;
      identityLifecycleRef.current[identity] = { interactionOpen: false, runOpen: false };
      applyBusyState(identity, false);
      clearPhaseForIdentity(identity);
      maybeDrainHead(identity);
      changed = true;
    }

    // The three names often agree. Visit distinct names in their original
    // order, once per agent, without allocating a Set for each roster row.
    for (const agent of agents) {
      const { identity, member_id, agent_id } = agent;
      settle(agent, identity);
      if (member_id !== identity) settle(agent, member_id);
      if (agent_id !== identity && agent_id !== member_id) settle(agent, agent_id);
    }
    if (changed) forceRender();
  }
  settleIdleIdentitiesRef.current = settleIdleIdentities;

  // =========================================================================
  // LOAD EXPERIENCE
  // =========================================================================

  const loadExperience = React.useCallback(() => {
    if (experienceLoadInFlightRef.current && experienceLoadGenerationRef.current === lifetimeRef.current.generation) {
      return experienceLoadInFlightRef.current;
    }

    let request: Promise<ConsoleAgent[]>;
    request = (async () => {
      // While this instance knows no caller (its read failed), the load reads
      // it again first; the answer binds the instance once the experience
      // read after it keeps the instance's scope.
      // The console's own read of the capabilities failed: ask again with
      // this read of the roster, so the console learns what the gateway
      // hosts without waiting for a person's command.
      if (capabilitiesFailedRef.current && consoleTransport.mobAddressing?.known === false) {
        capabilitiesFailedRef.current = false;
        if (capabilitiesRetriesRef.current < CAPABILITIES_READ_RETRIES) {
          capabilitiesRetriesRef.current += 1;
          void consoleTransport.capabilities().catch(() => { capabilitiesFailedRef.current = true; });
        } else {
          // No answer after a few tries: the console stops asking with its
          // roster reads and goes on as with a gateway that names no such
          // capability. A later answer (a person's command reads the
          // capabilities too) is still taken.
          consoleTransport.mobAddressing?.noteUnanswered();
        }
      }
      const callerAgain = instanceCaller.readAgain();
      const answeredAgain = callerAgain ? await callerAgain.then(whoami => ({ whoami }), () => undefined) : undefined;
      // Each identity log's version when the status was requested: a frame
      // that arrives before the answer keeps that identity's fold as it is.
      const logVersionsAtRequest = new Map(
        Object.entries(identityLogRef.current).map(([identity, log]) => [identity, log.version] as const),
      );
      // Keep startup and module-only rosters parallel. On a gateway hosting
      // multiple mobs the connection takes the new doors before the page
      // takes both answers, so preserve that handoff too. For a single mob
      // with a populated roster the modules are only an empty-list fallback.
      const parallelModules = consoleTransport.mobAddressing?.enabled ||
        !agentsRef.current.some(agent => agent.identity);
      const [experienceJson, modulesJson] = await Promise.all([
        consoleTransport.loadExperience(),
        parallelModules ? consoleTransport.loadModules?.() : undefined,
      ]);
      let nextAgents = normalizeAgents(experienceJson, []);
      if (!nextAgents.length) {
        const fallback = parallelModules ? modulesJson : await consoleTransport.loadModules?.();
        if (Array.isArray(fallback?.modules) && fallback.modules.length) {
          nextAgents = normalizeAgents(experienceJson, fallback.modules.map(String));
        }
      }
      if (!observeScope(experienceJson.storage_scope?.trim() || undefined)) return [];
      if (answeredAgain) {
        instanceCaller.bind(answeredAgain.whoami);
        adoptCaller(answeredAgain.whoami);
      }
      const configuredTimeoutMs = experienceJson.console_policy?.fetch_timeout_ms;
      if (
        typeof configuredTimeoutMs === "number" &&
        Number.isFinite(configuredTimeoutMs) &&
        configuredTimeoutMs > 0
      ) {
        consoleFetchTimeoutMsRef.current = configuredTimeoutMs;
      }
      // A periodic refresh can recover a failed initial read without
      // requiring a manual retry or a page reload.
      setError(null);
      setExperience(experienceJson);
      setTopologyRosterFailure(null);
      // The page's own gateway names the gateways its host lists. A listed
      // gateway's own list is not followed (its transport leaves it out).
      if (!gatewayRef.current.listed) {
        gatewayRef.current.onListed(
          listedGatewaysOf(experienceJson, consolePageOrigin()),
          experienceJson.console_config?.title?.trim() || "",
        );
      }
      // Whether this roster lists every mob is decided here, as the page
      // takes it, for as long as the page shows it.
      const addressing = consoleTransport.mobAddressing;
      setWholeRoster(addressing?.enabled && addressing.listedSource === experienceJson
        ? { transport: consoleTransport, document: experienceJson }
        : null);
      setAgents((current) => internAgents(current, nextAgents));
      settleIdleIdentitiesRef.current(nextAgents, logVersionsAtRequest);
      setActiveActivityPresetId(
        (c) =>
          c ||
          experienceJson.console_config?.rail?.active_preset_id ||
          experienceJson.activity_feed?.active_preset_id ||
          "all",
      );
      return nextAgents;
    })().finally(() => {
      if (experienceLoadInFlightRef.current === request) {
        experienceLoadInFlightRef.current = null;
      }
    });

    experienceLoadInFlightRef.current = request;
    experienceLoadGenerationRef.current = lifetimeRef.current.generation;
    return request;
  }, [consoleTransport, instanceCaller, adoptCaller]);

  React.useEffect(() => {
    let mounted = true;
    setLoading(true);
    setError(null);
    void loadExperience()
      .catch((e) => {
        if (mounted) setError({ message: errorMessage(e), status: httpStatusCode(e) });
      })
      .finally(() => {
        if (mounted) setLoading(false);
      });
    return () => {
      mounted = false;
    };
  }, [loadExperience, loadAttempt]);

  React.useEffect(() => {
    if (!error) return;
    const retry = () => { void loadExperience().catch(() => {}); };
    window.addEventListener("online", retry);
    return () => window.removeEventListener("online", retry);
  }, [error, loadExperience]);

  React.useEffect(() => {
    const timer = window.setInterval(() => {
      void loadExperience().catch(() => {});
    }, 15_000);
    return () => window.clearInterval(timer);
  }, [loadExperience]);

  // A listed gateway that could not be read is read again when the person
  // asks, and when they come back to the tab: a sign-in at that gateway
  // happens in a tab of its own.
  const readListedGatewayAgain = React.useCallback(() => {
    void loadExperience().catch((e) => setError({ message: errorMessage(e), status: httpStatusCode(e) }));
  }, [loadExperience]);
  React.useEffect(() => {
    if (!listedGateway || !error) return undefined;
    const retry = () => { if (document.visibilityState !== "hidden") readListedGatewayAgain(); };
    window.addEventListener("focus", retry);
    return () => window.removeEventListener("focus", retry);
  }, [listedGateway, error, readListedGatewayAgain]);

  // The console reads its lists before it has seen the gateway's
  // capabilities. When an answer first says the gateway hosts mobs behind
  // doors of their own (or stops saying so), the lists are read again and
  // the stream is opened again, so both cover every mob the caller may
  // address without waiting for the periodic refresh. A read under way was
  // asked the old way: the new one follows it.
  const [mobAddressingEpoch, setMobAddressingEpoch] = React.useState(0);
  // A pane the browser restored whose member the first roster did not list
  // gets its member back once the whole roster is held: its row, or, for a
  // member of a mob listed as not loaded, the pane as it was saved (its
  // chat stays, and writing in it wakes the mob). A pane the person has
  // used meanwhile is left alone. On a gateway that hosts one mob nothing
  // is given back: such a member is not listed.
  React.useEffect(() => {
    const awaiting = restoredPanelsAwaitingRosterRef.current;
    if (awaiting.size === 0 || !rosterIsWhole) return;
    const addressing = consoleTransport.mobAddressing;
    const remembered = new Map(awaiting);
    awaiting.clear();
    if (!addressing?.enabled) return;
    // Each remembered pane's member now: its row, the saved pane for a
    // member of a mob that is not loaded, or nobody.
    const members = new Map<string, MetaDockTarget>();
    const byKey = dockAgentsByKey(agents);
    for (const [panelId, saved] of remembered) {
      if (saved.kind !== "agent-chat" && saved.kind !== "identity-inspect") continue;
      const identity = saved.identity || saved.memberId;
      const agent = byKey.get(identity);
      if (agent) members.set(panelId, saved.kind === "agent-chat" ? buildDockTarget(agent) : buildInspectTarget(agent));
      else if (addressing.heldBack(identity)) members.set(panelId, saved);
    }
    if (members.size === 0) return;
    // Applied to the dock as it is when this runs: the restore of the saved
    // layout may be queued in the same commit.
    dockRef.current.setState((current) => {
      let changed = false;
      const panels = current.panels.map((panel) => {
        const target = members.get(panel.id);
        if (!target || panel.target) return panel;
        changed = true;
        return { ...panel, target };
      });
      return changed ? { ...current, panels } : current;
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agents, consoleTransport, rosterIsWhole]);
  React.useEffect(() => {
    const addressing = consoleTransport.mobAddressing;
    if (!addressing) return undefined;
    let active = true;
    const stop = addressing.onChange(() => {
      // The lists first, then the stream: the stream's first page is read
      // once the console holds the roster of every mob, so that page's
      // frames of other mobs find their members' rows. (Opened before the
      // roster, the page's frames of mobs not yet listed would be dropped,
      // and nothing reads that page again.)
      void Promise.resolve(experienceLoadInFlightRef.current)
        .catch(() => undefined)
        .then(() => (active ? loadExperience() : undefined))
        .catch(() => {})
        .then(() => { if (active) setMobAddressingEpoch((epoch) => epoch + 1); });
    });
    return () => {
      active = false;
      stop();
    };
  }, [consoleTransport, loadExperience]);

  // The doors of the listed mobs that have one of their own, and which of
  // them are not loaded, as one value that changes only when one of them
  // does: what the console waits on before it reads for a member of a mob
  // that was not loaded. On a gateway that hosts one mob it never changes.
  const mobDoorsKey = React.useMemo(() => {
    const table = consoleTransport.mobAddressing?.table;
    if (!table) return "";
    return [...table.doors]
      .filter(([mob, door]) => door !== null || table.notLoaded.has(mob))
      .map(([mob, door]) => `${mob}>${door ?? ""}${table.notLoaded.has(mob) ? "!" : ""}`)
      .join("|");
    // The table is the connection's: it changes with the lists it was read from.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [consoleTransport, experience, mobAddressingEpoch]);

  // A person opened a mob that is asleep: one ordinary request names it (it
  // wakes for it), then the lists are read again, after any read under way.
  // Until its rows arrive the roster says it is waking.
  const [wakingMobIds, setWakingMobIds] = React.useState<ReadonlySet<string>>(() => new Set());
  const openingMobIdsRef = React.useRef(new Set<string>());
  const openMob = React.useCallback((mobId: string) => {
    const open = consoleTransport.openMob;
    // One opening of a mob at a time: more clicks while it is under way send nothing.
    if (!open || openingMobIdsRef.current.has(mobId)) return;
    const opening = openingMobIdsRef.current;
    opening.add(mobId);
    setWakingMobIds((current) => new Set(current).add(mobId));
    void open(mobId)
      .then(
        // Opened. The read of the lists after it is the console's own: when
        // it fails the mob is open all the same, and the next read shows it.
        () => Promise.resolve(experienceLoadInFlightRef.current).catch(() => undefined)
          .then(() => loadExperience())
          .then(() => undefined, () => undefined),
        (error) => {
          if ((error as { name?: unknown } | null)?.name !== "AbortError") {
            // The mob by its name for people: a gateway's refusal may quote the id.
            const node = mobTreeRef.current.find((mob) => mob.mobId === mobId);
            const team = node ? mobFullName(node) : "that team";
            // A refusal is the gateway's answer, and is said as one: the
            // same request is answered the same way again. Any other
            // failure may pass.
            setActionError(jsonRpcErrorCode(error) !== null
              ? `The gateway refused to open ${team}. It was not opened.`
              : `Could not open ${team}. Try again in a moment.`);
          }
        },
      )
      .finally(() => {
        opening.delete(mobId);
        setWakingMobIds((current) => {
          const next = new Set(current);
          next.delete(mobId);
          return next;
        });
      });
  }, [consoleTransport, loadExperience]);

  // A mob created again under the id of a destroyed one is another mob, and
  // a mob that left the list is gone: the console forgets it before it
  // shows anything under that id. What the browser kept for its members
  // (queued messages, drafts) is removed once, by the first tab that sees
  // the change; every tab drops what it holds itself: the open chats and
  // details of those members, their transcripts, their queued messages and
  // this tab's drafts. Nothing is sent. A mob that is only asleep is still
  // listed, and nothing of it is forgotten (see lib/mob-incarnations).
  const seenMobsRef = React.useRef<{ scope: string | null; seen: SeenMobs } | null>(null);
  React.useEffect(() => {
    const addressing = consoleTransport.mobAddressing;
    const listed = addressing?.enabled ? addressing.listedMobs : null;
    if (!addressing || !listed) return;
    const namespace = persistentSendScope;
    const local = browserLocalStorage();
    const key = namespace ? mobIncarnationsStorageKey(namespace) : null;
    const kept = key ? readSeenMobs(local, key) : {};
    const stored = updateSeenMobs(kept, listed, addressing.table);
    if (namespace && key) {
      for (const mobId of stored.forget) void purgeConsoleMobKeys(local, browserComposerStorage(), namespace, mobId, kept[mobId]?.door);
      if (stored.changed) writeSeenMobs(local, key, stored.seen);
    }
    const before = seenMobsRef.current?.scope === namespace ? seenMobsRef.current.seen : kept;
    const here = updateSeenMobs(before, listed, addressing.table);
    seenMobsRef.current = { scope: namespace, seen: here.seen };
    if (here.forget.length === 0) return;
    // The door a forgotten mob had: its members' keys start with it (contract v0.6.0, row_key).
    const doorOf = (mobId: string) => before[mobId]?.door ?? here.seen[mobId]?.door ?? null;
    const forgotten = (identity: string | null | undefined) => here.forget.some((mobId) => memberOfMob(identity, mobId, doorOf(mobId)));
    const closedPanelKeys: string[] = [];
    for (const panel of [...dockRef.current.viewState.panels]) {
      const target = panel.target as MetaDockTarget | null;
      if (!target || (target.kind !== "agent-chat" && target.kind !== "identity-inspect")) continue;
      if (!forgotten(target.identity || target.memberId)) continue;
      // A closing pane writes its draft once more: not for a forgotten mob.
      const panelKey = buildPanelConversationKey(panel.id, target);
      closedPanelKeys.push(panelKey);
      forgottenPanelKeysRef.current.add(panelKey);
      dockRef.current.closePanel(panel.id);
    }
    for (const held of [identityLogRef.current, pendingStackRef.current, timelineFetchInFlightRef.current]) {
      for (const identity of Object.keys(held)) {
        if (forgotten(identity)) delete (held as Record<string, unknown>)[identity];
      }
    }
    // A pane's draft is kept in memory under a key that ends with its chat's member.
    const ofForgottenChat = (draftKey: string) => here.forget.some((mobId) => memberKeyPrefixes(mobId, doorOf(mobId)).some((prefix) => draftKey.includes(`:agent-chat:${prefix}`)));
    for (const draftKey of Object.keys(loadedComposerDraftsRef.current)) {
      if (ofForgottenChat(draftKey)) delete loadedComposerDraftsRef.current[draftKey];
    }
    setDraftByKey((current) => {
      const doomed = Object.keys(current).filter(ofForgottenChat);
      if (doomed.length === 0) return current;
      const next = { ...current };
      for (const draftKey of doomed) delete next[draftKey];
      return next;
    });
    forceRender();
    // Once the closed panes are gone, this tab's drafts of the forgotten
    // mobs are removed (again, for one a closing pane wrote), and a new
    // chat in the same place may keep its own.
    const timer = window.setTimeout(() => {
      if (namespace) {
        for (const mobId of here.forget) void purgeConsoleMobKeys(null, browserComposerStorage(), namespace, mobId, doorOf(mobId));
      }
      for (const panelKey of closedPanelKeys) forgottenPanelKeysRef.current.delete(panelKey);
    }, 0);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [consoleTransport, experience, persistentSendScope]);

  // The configured appearance applies through useConsoleDisplay, and the
  // configured sidebar and rail collapse through their preferences: a
  // default the user has not overridden, never written to storage.

  const hasMobControlSurface = experience?.runtime_id !== SHARED_CONSOLE_RUNTIME_ID;
  const frontendReadOnly = React.useMemo(() => resolveConsoleReadOnlyOverride(), []);
  // When access control is enforcing, `can_send_messages` is intersected
  // with the caller's per-agent send grants, so it can be false simply
  // because they currently have no send-able agent. That must NOT flip the
  // whole console to deployment read-only (which would also suppress retire/
  // respawn affordances they may still hold) — per-agent affordances are the
  // authoritative gate. Only the deployment policy and the frontend override
  // make the console globally read-only under access control.
  const accessEnforcing = experience?.access?.enabled === true;
  const consoleReadOnly =
    frontendReadOnly ||
    experience?.console_policy?.read_only === true ||
    (!accessEnforcing &&
      experience?.runtime_capabilities?.can_send_messages === false);
  const consoleReadOnlyRef = React.useRef(false);
  consoleReadOnlyRef.current = consoleReadOnly;
  // "Fork to side chat" is offered only where the gateway advertises
  // `meta/fork_member` (its sessions persist) and the viewer may spawn, so
  // the action never dead-ends; the gateway still judges every fork. An
  // agent's details pane lists its schedules only where the gateway
  // advertises `meta/schedule/list`, and offers changes only where it
  // advertises every write; the gateway still judges each call. One read
  // of the capabilities serves both.
  const canSpawnMembers = experience?.runtime_capabilities?.can_spawn_members === true;
  React.useEffect(() => {
    if (!canSpawnMembers) setSideChatsOffered(false);
    let active = true;
    void Promise.resolve()
      .then(() => consoleTransport.capabilities())
      .then((capabilities) => {
        if (!active) return;
        setSideChatsOffered(
          canSpawnMembers &&
            capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.forkMember)),
        );
        setScheduleOffer(consoleScheduleOffer(capabilities.methods));
        setPersonalMcp(mcpAvailability(capabilities.featureCapabilities));
        setInboxOffered(memberInboxOffered(capabilities.methods));
        setWorkOrdersOffer(consoleWorkOrdersOffer(capabilities));
        setLedgerOffer(decisionLedgerOffer(capabilities));
        setStandingOffered(capabilities.featureCapabilities?.includes("mob_standing") === true &&
          capabilities.methods.includes("meta/mobs/standing"));
        setWorkSnapshotOffered(capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.workgraphSnapshot)));
        setDispositionOffered(capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.workgraphDispose)));
        setWorkUpdateOffered(capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.workgraphUpdate)));
        setWorkUnblockOffered(capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.workgraphUnblock)));
        setAgentRecordOffered(
          capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.getAgentRecord)),
        );
        setAgentListOffered(
          capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.listAgentRecords)),
        );
        setRoutingOffered(capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.getRoutingStatus)));
        setResolvedOffered(capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.getResolvedTools)));
        setAgentToolsOffered(
          capabilities.methods.includes(consoleCommandMethod(CONSOLE_COMMAND_NAMES.getAgentTools)),
        );
      })
      .catch(() => {
        if (!active) return;
        capabilitiesFailedRef.current = true;
        setSideChatsOffered(false);
        setScheduleOffer(NO_CONSOLE_SCHEDULES);
        setPersonalMcp("unknown");
        setInboxOffered(false);
        setWorkOrdersOffer(NO_CONSOLE_WORK_ORDERS);
        setLedgerOffer(decisionLedgerOffer());
        setStandingOffered(false);
        setWorkSnapshotOffered(false);
        setDispositionOffered(false);
        setWorkUpdateOffered(false);
        setWorkUnblockOffered(false);
        setAgentRecordOffered(false);
        setAgentListOffered(false);
        setRoutingOffered(false);
        setResolvedOffered(false);
        setAgentToolsOffered(false);
      });
    return () => {
      active = false;
    };
  }, [consoleTransport, canSpawnMembers, sendScope]);
  // Read one visible working set per preview, apply or verification. Never
  // attribute a launch team's work to another team or infer an empty ledger
  // from a partial read. A newer panel read can also invalidate a preview.
  const workSample = React.useRef<{
    visit: typeof teamVisit;
    previous: WorkGraphPanelData;
    items?: WorkGraphWireItem[];
  } | null>(null);
  function launchMember(name: string) {
    if (experience?.panel_runtimes?.length || memberDoorForRequest(name).mobId !== null ||
        memberHeldBackForRequest(name)) return;
    const agent = agents.find(row => (row.identity || row.member_id || row.agent_id) === name);
    const launch = consoleTransport.mobAddressing?.table.launchMobId;
    if (agent?.mob_id && launch && agent.mob_id !== launch) return;
    return agent;
  }
  async function refreshTeamWork(names: string[]) {
    const sample: NonNullable<typeof workSample.current> = { visit: teamVisit, previous: workGraphData };
    try {
      if (emptyPanelRegistry || !names.some(launchMember) || workGraphData.unavailable || workGraphData.denied) return;
      const ledger = await readWorkGraphWorkingSet(async params => await readTeamPanel(
        CONSOLE_COMMAND_NAMES.workgraphSnapshot, controlWorkbenchTarget("workgraph"), params, AUTOMATIC,
      ) as WorkGraphSnapshotResult | null, WORKGRAPH_SNAPSHOT_LIMIT);
      if (teamVisitRef.current === teamVisit && ledger.liveComplete && !ledger.moved && ledger.capturedAt) {
        sample.items = ledger.items;
      }
    } catch {
      // An unavailable work read cannot establish continuity.
    } finally {
      if (teamVisitRef.current === teamVisit) workSample.current = sample;
    }
  }
  function observedWorkIds(name: string) {
    const agent = launchMember(name);
    const sample = workSample.current;
    if (!agent || !sample || sample.visit !== teamVisit) return;
    const items = sample.previous.items === workGraphData.items && !workGraphData.error &&
        !workGraphData.denied && !workGraphData.unavailable ? sample.items
      : workGraphDataRuntimeKey === panelRuntimeKey && workGraphData.capturedAt &&
        workGraphData.liveComplete && !workGraphData.moved && !workGraphData.error &&
        !workGraphData.denied && !workGraphData.unavailable ? workGraphData.items : undefined;
    return items && agentWorkItems(items, name, agent, Infinity).map(item => item.id).sort();
  }
  // Changes of the team's long-term agents (New agent, Edit, Archive,
  // Unarchive, Remove): offered as the gateway's experience read says, and
  // never while this console is read-only. The gateway judges every change
  // again when it is sent. The archived agents are listed wherever the
  // gateway serves the read, with or without a control.
  const identityChanges = useIdentityChanges({
    flags: identityChangeFlags(consoleReadOnly ? null : experience),
    readable: agentListOffered,
    toolsReadable: agentToolsOffered,
    recordReadable: agentRecordOffered,
    routingReadable: routingOffered,
    resolvedReadable: resolvedOffered,
    workIds: observedWorkIds,
    refreshWork: refreshTeamWork,
    // A command of an agent's change is sent for the agent the person acted on.
    run: (command: IdentityCommand, params, about, by) =>
      executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES[command],
        requireWorkbenchTarget(buildControlTarget("roster")),
        params,
        about ? { about, ...(by?.automatic ? { automatic: true } : {}) } : undefined,
      ),
    onChanged: () => {
      void loadExperience().catch(() => {});
    },
  });
  // A request that waited for a decision is read again with the roster.
  const refreshPendingIdentityRequests = identityChanges?.refreshPending;
  React.useEffect(() => {
    void refreshPendingIdentityRequests?.();
  }, [experience, refreshPendingIdentityRequests]);
  async function loadAgentRecord(name: string) {
    // What the record says of the host's configuration is kept with the
    // read: a record that no longer says it, or cannot be read, says
    // nothing.
    const noteSuperseded = (said: boolean) => setRosterListingSuperseded((current) => {
      if ((current[name] === true) === said) return current;
      const next: Record<string, true> = { ...current };
      if (said) next[name] = true;
      else delete next[name];
      return next;
    });
    let record: ReturnType<typeof parseAgentRecord>;
    try {
      // The Details pane's own read of the agent's record, when it opens
      // and when the records change: the console's own.
      record = parseAgentRecord(await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES.getAgentRecord,
        identityWorkbenchTarget(name, "inspect"),
        { name },
        AUTOMATIC,
      ));
    } catch (error) {
      noteSuperseded(false);
      throw error;
    }
    noteSuperseded(record?.rosterListingSuperseded === true);
    if (!record || record.name !== name) throw new Error("No matching agent record.");
    return record;
  }
  // The Details pane's own read of an agent's inbox, when it opens and
  // when the agent's details are read again: the console's own. The gateway
  // reads the inbox of an agent of the mob the request is served for, by
  // the name that mob's roster gives it, and of an agent of a team nested
  // under the launch mob, by its team and its name there: the transport
  // sends the agent's door and its name as that door knows it.
  async function loadMemberInbox(identity: string) {
    const inbox = parseMemberInbox(await executeHeadlessCommand(
      CONSOLE_COMMAND_NAMES.readMemberInbox,
      identityWorkbenchTarget(identity, "inspect"),
      { identity },
      AUTOMATIC,
    ));
    if (!inbox) throw new Error("the gateway's answer was not an inbox");
    // The answer names each sender that is an agent by its name in the
    // inbox's own team. The roster keys an agent of another team than the
    // launch mob's by its team too: a sender is shown under that key, never
    // under the bare name, which could be another team's agent.
    const addressing = consoleTransport.mobAddressing;
    if (!addressing?.table.addressing || !inbox.mobId) return inbox;
    const table = addressing.table;
    // The launch mob's agents are keyed by their names.
    return inboxWithSenderKeys(inbox, (name) => (
      inbox.mobId === table.launchMobId ? name : memberRowKeyOf(inbox.mobId, name, table)
    ));
  }
  // The gateway serves the read for the agents of a door's own mob (the
  // launch mob's, and those of a team hosted beside it) and for the agents
  // of a team nested under the launch mob. An agent of a team nested under
  // another hosted team has no Inbox section. The gateway loads no team
  // for the read: the section is not shown for an agent whose team is held
  // back because the list says it is not loaded.
  function inboxServedFor(identity: string): boolean {
    if (!inboxOffered) return false;
    const addressing = consoleTransport.mobAddressing;
    const ownMob = addressing ? memberMobId(identity, addressing.table) : null;
    const door = memberDoorForRequest(identity).mobId;
    return door === null || ownMob === door;
  }
  // The decision cards of this page's own requests offer their withdrawal:
  // the gateway answered each request with its decision, so the console
  // knows the card to be the requester's own from that answer alone.
  const pendingIdentityRequests = identityChanges?.pending;
  const withdrawIdentityRequest = identityChanges?.withdraw;
  const ownIdentityDecisions = React.useMemo<OwnDecisionWithdrawal | undefined>(() => {
    if (!pendingIdentityRequests?.length || !withdrawIdentityRequest) return undefined;
    const requests = new Map(pendingIdentityRequests.map((entry) => [entry.decisionId, entry.requestId]));
    return {
      decisionIds: new Set(requests.keys()),
      withdraw: async (decisionId) => {
        const requestId = requests.get(decisionId);
        if (!requestId) return null;
        const answer = await withdrawIdentityRequest(requestId);
        if (answer.kind === "refused") {
          const detail = refusalDetail(answer.refusal);
          return { sentence: refusalSentence(answer.refusal), ...(detail ? { detail } : {}) };
        }
        if (answer.kind === "failed") return { sentence: "The console got no answer. The request may still be open.", detail: answer.message };
        // The withdrawn decision leaves the cards with their next read.
        void refreshDecisions().catch(() => {});
        return null;
      },
    };
  }, [pendingIdentityRequests, withdrawIdentityRequest]);
  // Same-key resend of an uncertain send is safe only against a durable
  // dedupe store; older gateways (field absent) and in-memory stores are not.
  const resendUncertain = experience?.send_dedupe?.durable === true;
  const resendUncertainRef = React.useRef(false);
  resendUncertainRef.current = resendUncertain;
  const [approvalSnapshot, setApprovalSnapshot] = React.useState<{
    owner: typeof consoleController;
    snapshot: PendingApprovalSnapshot;
  }>();
  const [selectedApprovalId, setSelectedApprovalId] = React.useState<string>();
  // Each time Needs you opens the inbox: the inbox shows Pending again.
  const [approvalOpens, setApprovalOpens] = React.useState(0);
  const approvalResourceRef = React.useRef<PendingApprovalResource | null>(null);
  const approvalScope = `${sendScope}:${experience?.runtime_id || "loading"}`;
  // The gateway decides approvals only as the signed-in person the
  // connection names (anyone else is refused as approver_unauthenticated),
  // so the inbox offers decisions only when the instance's whoami answer
  // reports a person, and tells any other caller whoami names to sign in as
  // themselves. A transport without whoami, an older gateway or a failed read
  // leaves the approvals read-only.
  // The same answer names the principal the caller's WorkGraph claims are
  // owned by: an identified caller claims as itself, and an open console's
  // caller without a token claims nothing. The claim's owner releases it,
  // and so does an access admin, whose release the gateway records.
  const approvalsDecidable = caller === undefined ? undefined : caller?.actorKind === "person";
  // whoami named a caller who is no signed-in person: only signing in as
  // themselves lets them decide.
  const signInToDecide = Boolean(caller) && caller?.actorKind !== "person";
  // Who looks at the approvals: the cards say whether a request waits for
  // them and "Needs you" counts only those. Unknown without a whoami answer.
  const approvalViewer = React.useMemo<ApprovalViewer | undefined>(
    () => (caller ? { decides: caller.actorKind === "person", approverIds: caller.approverIds } : undefined),
    [caller],
  );
  const workGraphClaimant = caller && caller.actorKind !== "anonymous" ? caller.principal : undefined;
  const workGraphAdmin = caller?.canAdminister === true;
  // Work orders are shown where the gateway serves them to this caller.
  const workOrdersShown = workOrdersOffer.panel;
  // The teams whose work orders can be asked for: the launch team and the
  // hosted teams (each a mob with a door of its own, loaded or not), or
  // the team runtimes of a shared console. The team is chosen in the
  // panel. On a shared console it is the team runtime the Memory and
  // WorkGraph panels show: one choice for the team panels, kept as theirs
  // is. On a console of one launch it is the launch team until a person
  // chooses another.
  //
  // The rule of the Work orders view:
  // Nothing wakes a sleeping team on its own; after a person chooses a
  // sleeping team in the picker, the panel may read that team again while
  // it is waking (a second pane, or the view opened again), and nothing
  // else does; a person's own act on a sleeping team that is shown
  // (reading its work orders again, or sending anything to it) may wake
  // it.
  //
  // Listing the teams asks nothing of them. `workOrderTeamAct` is the team
  // a person chose in the picker, for as long as that team is the one
  // shown. It is forgotten once another team is shown, and a mount of the
  // panel that finds the chosen team asleep and not waking forgets the
  // whole choice (`WorkOrdersTeamMount`). So a choice that is only
  // remembered never asks a team that has gone to sleep: the launch team
  // is asked, and nobody is woken. The line under the picker says which
  // act of the person wakes a team.
  const [workOrderTeamKey, setWorkOrderTeamKey] = React.useState<string | null>(null);
  const [workOrderTeamAct, setWorkOrderTeamAct] = React.useState<string | null>(null);
  // The team a person chose while it was asleep, from that choice until
  // the app has read its lists again after the team's first answer (or
  // until a command of it was not answered): the choice is waking it.
  const [workOrderTeamWaking, setWorkOrderTeamWaking] = React.useState<{ key: string } | null>(null);
  const workOrderTeamList = workOrderTeams({
    runtimes: experience?.panel_runtimes,
    addressing: consoleTransport.mobAddressing?.enabled === true,
    doors: consoleTransport.mobAddressing?.table.doors ?? new Map<string, string | null>(),
    notLoaded: consoleTransport.mobAddressing?.table.notLoaded ?? new Set<string>(),
    // Each mob's state and marker of identity are read from the list that
    // the table of doors was built from: the connection's newest (the
    // roster the page shows can be an older one).
    listedMobs: consoleTransport.mobAddressing?.listedMobs,
    launchMobId: consoleTransport.mobAddressing?.table.launchMobId ?? null,
    mobName: (mobId) => {
      const node = mobTree.find((mob) => mob.mobId === mobId);
      return node ? mobFullName(node) : null;
    },
  });
  // The launch experience describes only the launch WorkGraph. A loaded
  // hosted team can have its own register and different grants.
  const addressing = consoleTransport.mobAddressing;
  const ledgerDoor = chosenMobId && addressing?.enabled ? addressing.table.doors.get(chosenMobId) : null;
  const ledgerTeam = workOrderTeamList.find(candidate => candidate.mobId === ledgerDoor);
  const ledgerReady = ledgerTeam?.standing === "loaded" && (!storedMobChoice || mobListLoaded);
  const hostedLedgerMob = ledgerReady && !experience?.panel_runtimes && caller?.actorKind === "person"
    ? ledgerTeam?.mobId : null;
  const ledgerVisit = JSON.stringify([sendScope, teamVisit, ledgerTeam?.key]);
  const [hostedLedger, setHostedLedger] = React.useState<{
    visit: string; offer: ReturnType<typeof decisionLedgerOffer>;
  } | null>(null);
  React.useEffect(() => {
    setHostedLedger(null);
    if (!hostedLedgerMob) return;
    let current = true;
    void consoleTransport.capabilities(hostedLedgerMob).then(
      capabilities => { if (current) setHostedLedger({ visit: ledgerVisit, offer: decisionLedgerOffer(capabilities) }); },
      () => { if (current) setHostedLedger({ visit: ledgerVisit, offer: decisionLedgerOffer() }); },
    );
    return () => { current = false; };
  }, [consoleTransport, hostedLedgerMob, ledgerVisit]);
  const ledgerOffer = hostedLedgerMob
    ? (hostedLedger?.visit === ledgerVisit ? hostedLedger.offer : null)
    : ledgerReady ? launchLedgerOffer : decisionLedgerOffer();

  const workOrderTeam = chosenWorkOrderTeam(workOrderTeamList, experience?.panel_runtimes ? `runtime:${panelRuntimeKey}` : workOrderTeamKey, workOrderTeamAct);
  const chooseWorkOrderTeam = (key: string) => {
    const chosen = choosableWorkOrderTeam(workOrderTeamList, key);
    // A team that is not listed, or is unavailable, is no choice: nothing is kept of it.
    if (!chosen) return;
    if (chosen.runtimeKey) setPanelRuntimeSelection({ scope: persistentSendScope, key: chosen.runtimeKey });
    else {
      setWorkOrderTeamKey(key);
      setWorkOrderTeamAct(key);
      setWorkOrderTeamWaking(chosen.standing === "asleep" ? { key } : null);
    }
  };
  // A person's choice of a team is their act while that team is the one
  // shown, and no longer once another is: the act and the waking end
  // together. The effect also runs when the act itself changes: a click
  // judges the list of the last render, and the next render may already
  // read a newer list that does not show the chosen team (it is
  // unavailable there, or gone). That choice is no act either, so it is
  // not kept for a later time when the team is listed asleep.
  const workOrderTeamActHolds = workOrderTeam?.key === workOrderTeamAct;
  React.useEffect(() => {
    if (workOrderTeamActHolds) return;
    setWorkOrderTeamAct(null);
    setWorkOrderTeamWaking(null);
  }, [workOrderTeamActHolds, workOrderTeamAct]);
  // A command of the team that is waking was answered, or was not. The
  // first answer (a result, or an answered refusal) is taken as the sign
  // that the team is awake: the app reads its own lists again once, by its
  // ordinary refresh, and the lists say how the team stands; the waking
  // ends when that read has ended. A command that got no answer at all
  // ends the waking at once: nothing says the team woke, and no later
  // mount asks it again.
  const workOrderWakeListsAsked = React.useRef<{ key: string } | null>(null);
  const workOrderWakeAnswered = (waking: { key: string }, answered: boolean) => {
    const ended = () => setWorkOrderTeamWaking(null);
    if (!answered) return ended();
    if (workOrderWakeListsAsked.current === waking) return;
    workOrderWakeListsAsked.current = waking;
    void panelRefreshFlight("experience-events", () => loadExperience().then(() => {}, () => {})).then(ended, ended);
  };
  // A mount of the panel found the chosen team asleep: it was not the
  // person's choice, so the choice is forgotten whole. The launch team is
  // then the one shown, and the act goes with it (above).
  const forgetWorkOrderTeamChoice = React.useCallback(() => {
    setWorkOrderTeamKey(null);
  }, []);
  // The keys of the unanswered acts, one store per signed-in caller and
  // per team: a key kept for one person's act is never sent as another's,
  // and an act on one team's order never reuses another team's key. The
  // titles the panel read of the items of a team's orders are kept the
  // same way, for the session of the page: what the gateway answered one
  // caller about an item is never shown to another.
  const workOrderKeys = React.useRef<{ principal: string | undefined; byTeam: Map<string, WorkOrderActKeys>; titlesByTeam: Map<string, WorkOrderItemTitles> }>({ principal: undefined, byTeam: new Map(), titlesByTeam: new Map() });
  if (workOrderKeys.current.principal !== workGraphClaimant) {
    workOrderKeys.current = { principal: workGraphClaimant, byTeam: new Map(), titlesByTeam: new Map() };
  }
  const workOrderKeysOf = (teamKey: string): WorkOrderActKeys => {
    let keys = workOrderKeys.current.byTeam.get(teamKey);
    if (!keys) {
      keys = new Map();
      workOrderKeys.current.byTeam.set(teamKey, keys);
    }
    return keys;
  };
  const workOrderReadTitlesOf = (teamKey: string): WorkOrderItemTitles => {
    let titles = workOrderKeys.current.titlesByTeam.get(teamKey);
    if (!titles) {
      titles = createWorkOrderItemTitles();
      workOrderKeys.current.titlesByTeam.set(teamKey, titles);
    }
    return titles;
  };
  // Signing out: this browser forgets what this user queued and drafted
  // here, the console's other tabs leave at once, then the browser goes to
  // the host's sign-out.
  const signOutOfConsole = React.useCallback(() => callerHandlersRef.current.onSignOut(), []);
  const signOutHref = experience?.console_config?.sign_out?.href;
  const signOutMethod = experience?.console_config?.sign_out?.method === "post" ? "post" : "get";
  const identityChip = React.useMemo<TopbarIdentity | undefined>(() => (caller ? {
    ...consoleCallerWords(caller),
    ...(!listedGateway && !transport && caller.actorKind === "person" && caller.callerScope
      ? { personalMcp: { baseUrl, callerScope: caller.callerScope, availability: consoleReadOnly ? "restricted" as const : personalMcp } } : {}),
    ...(signOutHref ? { signOut: { href: signOutHref, method: signOutMethod }, onSignOut: signOutOfConsole } : {}),
  } : undefined), [caller, signOutHref, signOutMethod, signOutOfConsole, personalMcp, listedGateway, consoleReadOnly, transport, baseUrl]);
  React.useEffect(() => {
    setApprovalSnapshot(undefined);
    setSelectedApprovalId(undefined);
    if (!experience || !hasMobControlSurface || approvalsDecidable === undefined) return;
    const target = controlWorkbenchTarget("gating");
    const resource = createPendingApprovalResource({
      scopeKey: approvalScope,
      readOnly: consoleReadOnly || !approvalsDecidable,
      ...(!consoleReadOnly && signInToDecide ? { readOnlyReason: "sign_in" as const } : {}),
      load: async signal => (await consoleController.commands.execute({
        command: CONSOLE_COMMAND_NAMES.listGatingPending, target, signal,
      })).result,
      // No approver in the request: the gateway decides as the signed-in person.
      decide: async (pendingId, decision, signal) => (await consoleController.commands.execute({
        command: CONSOLE_COMMAND_NAMES.decideGating, target, signal,
        params: { pending_id: pendingId, decision, reason: `console_${decision}` },
      })).result,
      // Who decided a request that left the list elsewhere: the gating audit.
      loadDecisions: async (signal) => (await consoleController.commands.execute({
        command: CONSOLE_COMMAND_NAMES.listGatingAudit, target, signal, params: { limit: GATING_AUDIT_LIMIT },
      })).result,
    });
    approvalResourceRef.current = resource;
    const publish = () => setApprovalSnapshot({ owner: consoleController, snapshot: resource.getSnapshot() });
    const unsubscribe = resource.subscribe(publish);
    publish();
    return () => {
      unsubscribe(); resource.dispose();
      if (approvalResourceRef.current === resource) approvalResourceRef.current = null;
    };
  }, [approvalScope, Boolean(experience), hasMobControlSurface, consoleReadOnly, approvalsDecidable, signInToDecide, consoleController]);
  // Scope changes hide the previous principal's snapshot before effects run.
  const listedApprovals = approvalSnapshot?.owner === consoleController && approvalSnapshot.snapshot.scopeKey === approvalScope
    ? approvalSnapshot.snapshot : undefined;
  // The host's lists name an agent by its bare name and no mob. A name that
  // could be an agent of more than one mob is handed on in words that are
  // no agent's key: the entry is placed in no chat, shown under no agent's
  // name, and opens no agent. It is still listed, counted and decided.
  const ambiguousName = React.useMemo(() => {
    const addressing = consoleTransport.mobAddressing;
    if (!addressing?.enabled || !rosterIsWhole) return undefined;
    const keys = agents.map(agent => agent.identity || agent.member_id || agent.agent_id || "");
    return hostListNameCheck(addressing.table, keys);
    // Refresh when the transport's hosted mob list or loaded state changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [consoleTransport, agents, mobDoorsKey, rosterIsWhole, capabilitiesAnswered]);
  const placeHostListAgent = React.useCallback((name: string, mobId?: string): string => {
    const addressing = consoleTransport.mobAddressing;
    if (!addressing) return name;
    // Until a capability read answers (also after the console went on
    // without one) nothing has said what the gateway hosts: any name could
    // be an agent of a mob the console has never heard of.
    if (!capabilitiesAnswered) return hostListAgentWords(name);
    if (!addressing.enabled) return name;
    // Until the console holds the roster of every mob it knows no mob but
    // the launch mob: any name could be another mob's agent.
    if (!rosterIsWhole) return hostListAgentWords(name);
    // An entry that carries its mob beside the name names one agent: its
    // key, by the rule of a frame. A mob the console does not list names
    // nobody here.
    if (mobId) return addressing.rowKey({ mob_id: mobId, identity: name }) ?? hostListAgentWords(name);
    // An entry that carries no mob: an agent only where the name can be one.
    return ambiguousName?.(name) === false ? name : hostListAgentWords(name);
  }, [consoleTransport, ambiguousName, rosterIsWhole, capabilitiesAnswered]);
  const activeApprovals = React.useMemo(
    () => (listedApprovals ? approvalsWithPlacedAgents(listedApprovals, placeHostListAgent) : listedApprovals),
    [listedApprovals, placeHostListAgent],
  );
  // The question sets agents asked (`meta/gating/questions`), read and
  // answered like the approvals: for this scope, as the signed-in person.
  const listedQuestionSets = useQuestionSets({
    scopeKey: approvalScope, owner: consoleController,
    enabled: Boolean(experience) && hasMobControlSurface && approvalsDecidable !== undefined,
    readOnly: consoleReadOnly || !approvalsDecidable,
    readOnlyReason: !consoleReadOnly && signInToDecide ? "sign_in" : undefined,
    load: async (signal) => (await consoleController.commands.execute({
      command: CONSOLE_COMMAND_NAMES.listQuestionSets, target: controlWorkbenchTarget("gating"), signal,
    })).result,
    // No approver in the request: the gateway decides as the signed-in person.
    decide: async (params, signal) => (await consoleController.commands.execute({
      command: CONSOLE_COMMAND_NAMES.decideGating, target: controlWorkbenchTarget("gating"), signal, params: { ...params },
    })).result,
  });
  const questionSets = React.useMemo(
    () => (listedQuestionSets ? questionSetsWithPlacedAgents(listedQuestionSets, placeHostListAgent) : listedQuestionSets),
    [listedQuestionSets, placeHostListAgent],
  );
  // The alerts agents raised (`meta/gating/alerts`), read and acknowledged
  // like the question sets: for this scope, as the signed-in person.
  const listedAlerts = useAlerts({
    scopeKey: approvalScope, owner: consoleController,
    enabled: Boolean(experience) && hasMobControlSurface && approvalsDecidable !== undefined,
    readOnly: consoleReadOnly || !approvalsDecidable,
    readOnlyReason: !consoleReadOnly && signInToDecide ? "sign_in" : undefined,
    load: async (signal) => (await consoleController.commands.execute({
      command: CONSOLE_COMMAND_NAMES.listAlerts, target: controlWorkbenchTarget("gating"), signal,
    })).result,
    // No approver in the request: the gateway decides as the signed-in person.
    decide: async (params, signal) => (await consoleController.commands.execute({
      command: CONSOLE_COMMAND_NAMES.decideGating, target: controlWorkbenchTarget("gating"), signal, params: { ...params },
    })).result,
  });
  const alerts = React.useMemo(
    () => (listedAlerts ? alertsWithPlacedAgents(listedAlerts, placeHostListAgent) : listedAlerts),
    [listedAlerts, placeHostListAgent],
  );
  // Host-provided attention items ("Needs you"): read from the configured
  // same-origin sources every 30 s while the page is visible. Each source
  // fails alone; approvals never depend on them.
  // Items belong to the scope (principal and runtime) that read them: a scope
  // change hides the previous scope's items before effects run, like approvals.
  const hostAttentionKey = JSON.stringify(experience?.console_config?.attention?.sources || []);
  // Stable across experience reloads that leave the sources unchanged, so the
  // decide-link consumers (inbox, every chat approval list) do not re-render.
  const hostAttentionSources = React.useMemo(
    () => JSON.parse(hostAttentionKey) as HostAttentionSourceConfig[],
    [hostAttentionKey],
  );
  const hostAttentionPollingRef = React.useRef<ReturnType<typeof startHostAttentionPolling> | null>(null);
  const [hostAttentionState, setHostAttentionState] = React.useState<{ scope: string; snapshot: HostAttentionSnapshot }>();
  const hostAttention = hostAttentionState?.scope === approvalScope ? hostAttentionState.snapshot : undefined;
  React.useEffect(() => {
    setHostAttentionState(undefined);
    const sources = hostAttentionSources;
    if (!sources.length) return;
    const scope = approvalScope;
    const polling = startHostAttentionPolling(sources, (snapshot) => setHostAttentionState({ scope, snapshot }), {
      fetch: window.fetch.bind(window),
      visible: () => document.visibilityState !== "hidden",
      onVisible: (callback) => {
        const listener = () => { if (document.visibilityState === "visible") callback(); };
        document.addEventListener("visibilitychange", listener);
        return () => document.removeEventListener("visibilitychange", listener);
      },
      setInterval: (callback, ms) => window.setInterval(callback, ms),
      clearInterval: (handle) => window.clearInterval(handle as number),
    });
    hostAttentionPollingRef.current = polling;
    return () => {
      polling();
      if (hostAttentionPollingRef.current === polling) hostAttentionPollingRef.current = null;
    };
  }, [hostAttentionSources, approvalScope]);
  // The signed-in person's own attention items (replies meant for them
  // alone, `meta/console/attention`), read like the host's items: every 30 s
  // while the page is visible. The gateway answers the caller's items only;
  // the console keeps each read for the scope (principal and runtime) that
  // made it, so a scope change hides the previous person's items before
  // effects run, and a read that started before the change is never shown.
  const [consoleAttentionState, setConsoleAttentionState] = React.useState<{ scope: string; snapshot: ConsoleAttentionSnapshot }>();
  const listedAttention = consoleAttentionState?.scope === approvalScope ? consoleAttentionState.snapshot : undefined;
  const consoleAttention = React.useMemo(
    () => (listedAttention ? attentionWithPlacedAgents(listedAttention, placeHostListAgent) : listedAttention),
    [listedAttention, placeHostListAgent],
  );
  const consoleAttentionPollingRef = React.useRef<ConsoleAttentionPolling | null>(null);
  React.useEffect(() => {
    setConsoleAttentionState(undefined);
    if (!experience) return;
    const scope = approvalScope;
    const target = controlWorkbenchTarget("gating");
    const polling = startConsoleAttentionPolling(
      async (signal) => (await consoleController.commands.execute({
        command: CONSOLE_COMMAND_NAMES.listConsoleAttention, target, signal,
      })).result,
      (snapshot) => setConsoleAttentionState({ scope, snapshot }),
      {
        visible: () => document.visibilityState !== "hidden",
        onVisible: (callback) => {
          const listener = () => { if (document.visibilityState === "visible") callback(); };
          document.addEventListener("visibilitychange", listener);
          return () => document.removeEventListener("visibilitychange", listener);
        },
        setInterval: (callback, ms) => window.setInterval(callback, ms),
        clearInterval: (handle) => window.clearInterval(handle as number),
      },
    );
    consoleAttentionPollingRef.current = polling;
    return () => {
      polling.stop();
      if (consoleAttentionPollingRef.current === polling) consoleAttentionPollingRef.current = null;
    };
  }, [approvalScope, Boolean(experience), consoleController]);
  // Dismiss one of the person's items, then read the list again. A failed
  // dismissal keeps the item listed and says why.
  async function dismissConsoleAttention(item: ConsoleAttentionItem) {
    const polling = consoleAttentionPollingRef.current;
    try {
      await consoleController.commands.execute({
        command: CONSOLE_COMMAND_NAMES.dismissConsoleAttention,
        target: controlWorkbenchTarget("gating"),
        params: { item_id: item.id },
      });
    } catch (error) {
      if (consoleAttentionPollingRef.current === polling) setActionError(`Could not dismiss the reply: ${errorMessage(error)}`);
    }
    if (consoleAttentionPollingRef.current === polling) polling?.refresh();
  }
  const openApproval = React.useCallback((pendingId?: string) => {
    setSelectedApprovalId(pendingId);
    setApprovalOpens((count) => count + 1);
    dockRef.current.openTarget(buildControlTarget("gating"), "replace_focused");
  }, []);
  const hasVoiceHost = experience?.voice?.readiness_method === "meta/console/voice/readiness";
  const voiceEnabled = hasVoiceHost && !consoleReadOnly && voice !== null;
  // A history update changes neither the focused agent nor the roster.
  const mayPrepareVoice = React.useMemo(() =>
    voiceEnabled && voiceState.phase === "idle" && focusedVoiceIdentity && agents.some((agent) =>
      [agent.identity, agent.member_id, agent.agent_id].includes(focusedVoiceIdentity) &&
      agent.affordances?.can_send_message === true,
    ),
    [agents, focusedVoiceIdentity, voiceEnabled, voiceState.phase],
  );
  const voiceReadiness = useVoiceReadiness(
    baseUrl,
    focusedVoiceIdentity,
    voiceState.target?.identity ?? null,
    voiceEnabled,
    memberDoorForRequest,
    mayPrepareVoice && voice ? voice : undefined,
  );
  React.useEffect(() => {
    const target = voiceState.target;
    if (!experience || !voice || !target || !["requesting", "connecting", "active"].includes(voiceState.phase)) return;
    const voiceAgent = agents.find((agent) =>
      [agent.identity, agent.member_id, agent.agent_id].includes(target.identity),
    );
    // Only a definite gateway answer ends voice; a failed readiness poll keeps the last known state.
    if (!hasVoiceHost || voiceReadinessDenied(voiceReadiness, target.identity) || consoleReadOnly || voiceAgent?.affordances?.can_send_message !== true) {
      setActionError("Voice ended because OpenAI voice readiness or permission to message this agent could no longer be confirmed.");
      void voice.close();
    }
  }, [agents, consoleReadOnly, experience, hasVoiceHost, voice, voiceReadiness, voiceState.phase, voiceState.target]);
  const topologyForSource = React.useMemo(
    () => prepareConsoleTopologyQuery(topologyQueryResult, {
      agents,
      fallbackNodes: experience?.topology?.live_snapshot?.nodes || [],
      capabilities: topologyCapabilities,
      operations: topologyOperations,
      consoleReadOnly,
    }),
    [
      agents,
      consoleReadOnly,
      experience?.topology?.live_snapshot?.nodes,
      topologyCapabilities,
      topologyOperations,
      topologyQueryResult,
    ],
  );
  const normalizedTopology = React.useMemo(
    () => topologyForSource?.(topologyConnectionSourceId) ?? null,
    [topologyForSource, topologyConnectionSourceId],
  );
  // The views the console offers (lib/nav-controls.ts): Access for
  // administrators only, Memory when readable and, on a team runtime with
  // no memory store, as a "not set up" entry, WorkGraph when viewable, and
  // Schedules when the gateway lists them.
  const filesOffered = !listedGateway && !transport && caller?.actorKind === "person" &&
    !!caller.callerScope && experience?.files?.available === true;
  const visibleControls = React.useMemo<NavKind[]>(() => consoleNavControls({
    hasMobControlSurface,
    sidebar: experience?.console_config?.sidebar,
    access: experience?.access,
    memory: experience?.memory,
    workgraph: experience?.workgraph,
    emptyPanelRegistry,
    schedulesListed: scheduleOffer.list,
    workOrdersOffered: workOrdersShown,
    decisionLedgerOffered: !experience?.panel_runtimes && caller?.actorKind === "person" && ledgerOffer?.list,
    decisionLedgerHosted: Boolean(hostedLedgerMob),
    filesOffered,
  }), [
    experience?.console_config?.sidebar,
    experience?.access,
    experience?.memory,
    experience?.workgraph,
    emptyPanelRegistry,
    hasMobControlSurface,
    scheduleOffer.list,
    workOrdersShown,
    experience?.panel_runtimes,
    ledgerOffer?.list,
    hostedLedgerMob,
    caller?.actorKind,
    filesOffered,
  ]);

  // =========================================================================
  // OPEN INITIAL TARGET
  // =========================================================================

  // A layout effect for the same reason as the saved-layout restore: with no
  // saved layout, the configured initial target must land before a click can.
  React.useLayoutEffect(() => {
    if (initialTargetOpened.current || dock.focusedTarget || !experience)
      return;
    if (!dockLayoutHydrated.current) return;
    if (dockLayoutRestored.current) {
      initialTargetOpened.current = true;
      return;
    }
    const layoutConfig = experience.console_config?.layout;
    let target: MetaDockTarget | null = null;
    const configuredControl = normalizeNavKind(layoutConfig?.initial_control);
    if (configuredControl === "decisions" && (!ledgerOffer || caller === undefined)) return;
    if (configuredControl && visibleControls.includes(configuredControl)) {
      target = buildControlTarget(
        configuredControl as Parameters<typeof buildControlTarget>[0],
      );
    }
    const configuredAgent = layoutConfig?.initial_agent?.trim().toLowerCase();
    if (!target && configuredAgent) {
      const match = agents.find((agent) => {
        return [
          agent.identity,
          agent.member_id,
          agent.agent_id,
          agent.label,
        ].some((value) => value?.toLowerCase() === configuredAgent);
      });
      if (match) target = buildDockTarget(match);
    }
    // With no saved layout and no first view the config names (or one this
    // viewer cannot open), the first pane opens Today, so a first load never
    // starts on an empty pane. A tab the user opens later keeps its picker.
    if (!target && visibleControls.includes("timeline")) target = buildControlTarget("timeline");
    initialTargetOpened.current = true;
    if (!target) return;
    const preset = normalizeDockPreset(layoutConfig?.initial_preset);
    if (preset) dock.applyPreset(preset);
    initialHistoryTarget.current = target;
    dock.openTarget(target, "replace_focused");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agents, dock, experience, visibleControls, ledgerOffer, caller]);

  React.useEffect(() => {
    const target = dock.focusedTarget;
    if (!target || target.kind !== "agent-chat" || agents.length === 0) return;
    const identity = target.identity || target.memberId;
    if (
      agents.some(
        (agent) => agent.identity === identity || agent.member_id === identity,
      )
    )
      return;
    // A stock connection reads its first roster before it knows whether the
    // gateway hosts mobs behind doors of their own, and that roster lists
    // the launch mob alone. A chat the browser restored is not replaced on
    // such a roster: the console waits until it holds a roster read for
    // every mob the caller may address.
    if (!rosterIsWhole) return;
    // A member of a mob that went to sleep has no row, and its mob is still
    // listed: its open chat stays, with what the browser holds, and writing
    // in it wakes the mob. A member whose mob left the list is gone.
    if (identityHeldBack(identity)) return;
    const fallback =
      agents.find(
        (agent) => agent.addressable || agent.affordances?.can_send_message,
      ) || agents[0];
    if (fallback) {
      openAgentChat(fallback, "replace_focused");
    } else {
      dock.openTarget(buildControlTarget("roster"), "replace_focused");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agents, dock.focusedTarget, rosterIsWhole]);

  // =========================================================================
  // REFRESH PANEL DATA (inspect, routing, gating)
  // =========================================================================

  // Panel and experience refreshes are triggered by stream events. One run
  // per kind at a time, with one trailing re-run for requests made mid-run.
  const { run: panelRefreshFlight, noteEvent: notePanelEvent, finishEvent: finishPanelEvent } = React.useMemo(createPanelRefreshFlight, []);
  // Only panels in the active tab are on screen; hidden tabs refresh when
  // they become active instead of on every event.
  const visiblePanelTargets = React.useMemo(() => {
    const activeTab = dock.viewState.tabs.find((tab) => tab.id === dock.viewState.activeTabId);
    const visible = new Set(collectConsoleDockPanelIds(activeTab?.layout));
    return dock.viewState.panels
      .filter((panel) => visible.has(panel.id))
      .map((panel) => panel.target)
      .filter(Boolean) as MetaDockTarget[];
  }, [dock.viewState.panels, dock.viewState.tabs, dock.viewState.activeTabId]);
  const accessRefreshVersion = React.useRef(0);
  // The scope whose access read has completed at least once (success,
  // refusal or failure). Until then every read blocks edits.
  const accessSettledScope = React.useRef<string | null>(null);
  // The newest access revision of this scope that the Console has read or
  // that the owner signalled (access_changed); an older or equal signal
  // reads nothing.
  const accessRevisionRef = React.useRef<number | undefined>(undefined);
  const visibleAccessData = accessData.scope === accessScope ? accessData : null;
  React.useEffect(() => {
    accessRefreshVersion.current += 1;
    accessSettledScope.current = null;
    accessRevisionRef.current = undefined;
    setAccessData({ scope: accessScope, loading: false, status: null, config: null, error: null });
  }, [accessScope]);
  // Access is read on open, a scope change, Refresh, a save or a newer
  // access revision. An activity event alone does not read it.
  // An explicit read (Refresh, the read after a save) disables edits from the
  // moment it is requested and drops any read already in flight, so nothing
  // older lands after it. The first read of a scope disables edits from its
  // request too. A background read in a settled scope changes nothing until
  // it lands; the owner still checks the draft's edit token on every save.
  // The single flight keeps only the latest task for its trailing run, so a
  // background trigger can replace an explicit request's trailing read. That
  // is safe because both modes complete the same way and the explicit request
  // applied its effects when it was made.
  const refreshAccessData = React.useCallback((mode: "explicit" | "background" = "explicit") => {
    if (accessScope === accessScopeRef.current && (mode === "explicit" || accessSettledScope.current !== accessScope)) {
      if (mode === "explicit") accessRefreshVersion.current += 1;
      setAccessData(current => ({
        scope: accessScope, loading: true, error: null,
        status: current.scope === accessScope ? current.status : null,
        config: current.scope === accessScope ? current.config : null,
      }));
    }
    return panelRefreshFlight(`access:${accessScope}`, async () => {
      if (accessScope !== accessScopeRef.current) return;
      const version = ++accessRefreshVersion.current;
      const isCurrent = () => version === accessRefreshVersion.current && accessScope === accessScopeRef.current;
      const accessTarget = controlWorkbenchTarget("access");
      let status: ConsoleAccessStatus | null = null;
      try {
        status = ((await executeHeadlessCommand(CONSOLE_COMMAND_NAMES.accessStatus, accessTarget)) as ConsoleAccessStatus | null) || null;
        if (!isCurrent()) return;
        let config: ConsoleAccessConfig | null = null;
        if (status?.available && status?.can_administer) {
          const result = (await executeHeadlessCommand(CONSOLE_COMMAND_NAMES.getAccessConfig, accessTarget)) as { config?: ConsoleAccessConfig; revision?: number; owner_instance?: string; conditional_mutations?: string } | null;
          config = result?.config || null;
          // Config and its edit token must come from the same protected read.
          status = { ...status, revision: result?.revision, owner_instance: result?.owner_instance,
            conditional_mutations: status.conditional_mutations === "checked_v1" ? result?.conditional_mutations : undefined };
        }
        if (!isCurrent()) return;
        accessSettledScope.current = accessScope;
        if (typeof status?.revision === "number") {
          accessRevisionRef.current = Math.max(accessRevisionRef.current ?? status.revision, status.revision);
        }
        setAccessData({ scope: accessScope, loading: false, status, config, error: null });
      } catch (err) {
        if (!isCurrent()) return;
        accessSettledScope.current = accessScope;
        const failure = classifyConsoleSendFailure(err);
        const forbidden = failure.kind === "access_denied" || failure.kind === "unauthenticated";
        setAccessData(current => ({ ...current, loading: false, error: errorMessage(err),
          ...(forbidden ? { status: null, config: null } : {}),
        }));
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [panelRefreshFlight, baseUrl, accessScope]);

  // A response can start another page or several more sections. Stop
  // that work as soon as the user has left the team that requested it.
  async function readTeamPanel(...args: Parameters<typeof executeHeadlessCommand>) {
    if (teamVisitRef.current !== teamVisit) throw new DOMException("The selected team changed.", "AbortError");
    return executeHeadlessCommand(...args);
  }

  const refreshMemoryData = React.useCallback((signal?: ExperienceSignal) => panelRefreshFlight(`memory:${teamVisit}`, async () => {
    if (emptyPanelRegistry || teamVisitRef.current !== teamVisit) return;
    // A runtime without a memory store says so in its experience: the panel
    // shows "not set up" and reads nothing.
    if (memoryNotSetUp(experience?.memory)) {
      setMemoryDataRuntimeKey(panelRuntimeKey);
      setMemoryData((current) => ({ ...current, unavailable: true, error: null, loaded: true }));
      return;
    }
    const memoryTarget = controlWorkbenchTarget("memory");
    // A retry of the first snapshot puts only its missing sections back
    // into loading. Keep a stale snapshot and its warning until replaced.
    setMemoryData(current => !current.loaded && current.error ? { ...current, error: null } : current);
    try {
      let records: MemoryPanelRecord[] = [];
      let realms: string[] = [];
      let nextCursor: string | null = null;
      let recordsDenied = false;
      try {
        const recordsResult = (await readTeamPanel(
          CONSOLE_COMMAND_NAMES.listMemoryRecords,
          memoryTarget,
        )) as MemoryPanelRecordsResult | null;
        records = recordsResult?.records || [];
        realms = recordsResult?.realms || [];
        nextCursor = recordsResult?.next_cursor ?? null;
      } catch (err) {
        // Access denied to records leaves the section empty but flagged, so
        // the panel renders "no access" instead of an empty store. A runtime
        // that advertises no records method and reports no store has no
        // memory set up: that is not a denial.
        const outcome = memoryListingOutcome(err, experience?.memory?.available);
        if (outcome === "unavailable") {
          if (teamVisitRef.current !== teamVisit) return;
          setMemoryDataRuntimeKey(panelRuntimeKey);
          setMemoryData((current) => ({ ...current, unavailable: true, error: null, loaded: true }));
          return;
        }
        if (outcome !== "denied") throw err;
        recordsDenied = true;
      }

      if (teamVisitRef.current !== teamVisit) return;
      // The listing is already filtered by the server. Show it on first
      // open, keeping badges, freshness and write actions behind the full
      // read. Refreshes keep the last complete snapshot until they succeed.
      setMemoryDataRuntimeKey(panelRuntimeKey);
      setMemoryData((current) => current.loaded ? current : {
        ...current, records, realms, nextCursor, recordsDenied, recordsLoaded: true,
      });

      // A refusal is local to its section. Other failures still fail the
      // refresh and leave the previous snapshot in place.
      const section = async <T,>(
        command: (typeof CONSOLE_COMMAND_NAMES)[keyof typeof CONSOLE_COMMAND_NAMES],
        params?: Record<string, unknown>,
      ) => {
        try {
          const value = (await readTeamPanel(command, memoryTarget, params)) as T | null;
          return { value, denied: false };
        } catch (err) {
          if (memorySectionOutcome(err) !== "denied") throw err;
          return { value: null, denied: true };
        }
      };
      // The listing silently omits restricted scopes. A one-row probe
      // distinguishes an inaccessible scope from an absent one in Holdings.
      const probeScope = (scope: "operator" | "mob") => recordsDenied ? null
        : section(CONSOLE_COMMAND_NAMES.listMemoryRecords, { scope, limit: 1 });
      const capabilities = async (): Promise<readonly string[]> => {
        try {
          return (await consoleTransport.capabilities()).methods ?? [];
        } catch {
          return []; // A capabilities failure leaves all actions read-only.
        }
      };

      // Keep the existing peak of six concurrent reads. The probes, queue
      // and dreams are independent once the records method is known.
      const [operator, mob, advertisedMethods, quarantine, dreams] = await Promise.all([
        probeScope("operator"),
        probeScope("mob"),
        capabilities(),
        experience?.memory?.can_review_quarantine === true
          ? section<MemoryPanelQuarantineResult>(CONSOLE_COMMAND_NAMES.listMemoryQuarantine)
          : null,
        section<MemoryPanelDreamsResult>(CONSOLE_COMMAND_NAMES.listMemoryDreams),
      ]);
      const [overview, proposals, injections, harvests, dreamRuns, auditVerdicts] = await Promise.all([
        section<MemoryPanelOverviewResult>(CONSOLE_COMMAND_NAMES.getMemoryOverview),
        section<MemoryPanelProposalsResult>(CONSOLE_COMMAND_NAMES.listMemoryProposals),
        section<MemoryPanelInjectionsResult>(CONSOLE_COMMAND_NAMES.listMemoryInjections),
        section<MemoryPanelHarvestsResult>(CONSOLE_COMMAND_NAMES.listMemoryHarvests),
        section<MemoryPanelDreamRunsResult>(CONSOLE_COMMAND_NAMES.listMemoryDreamRuns),
        section<MemoryPanelAuditVerdictsResult>(CONSOLE_COMMAND_NAMES.listMemoryAuditVerdicts),
      ]);

      if (teamVisitRef.current !== teamVisit) return;
      setMemoryData((current) => ({
        ...current,
        records,
        realms,
        nextCursor,
        recordsDenied,
        recordsLoaded: true,
        operatorScopeDenied: operator?.denied === true,
        mobScopeDenied: mob?.denied === true,
        quarantineRecords: quarantine?.value?.records || [],
        pendingPromotions: quarantine?.value?.pending_promotions || [],
        quarantineDenied: quarantine?.denied === true,
        dreams: dreams.value?.runs || [],
        dreamsDenied: dreams.denied,
        dreamsWithheld: dreams.value?.withheld_by_access === true,
        overview: overview.value ?? null,
        overviewDenied: overview.denied,
        proposals: proposals.value?.proposals || [],
        proposalsDenied: proposals.denied,
        injections: injections.value?.injections || [],
        injectionsDenied: injections.denied,
        harvests: harvests.value?.harvests || [],
        harvestsDenied: harvests.denied,
        dreamRuns: dreamRuns.value?.runs || [],
        dreamRunsDenied: dreamRuns.denied,
        dreamRunsWithheld: dreamRuns.value?.withheld_by_access === true,
        auditVerdicts: auditVerdicts.value?.verdicts || [],
        auditVerdictsDenied: auditVerdicts.denied,
        canDecideQuarantine: quarantine?.denied === false && advertisedMethods.includes(
          consoleCommandMethod(CONSOLE_COMMAND_NAMES.decideMemoryQuarantine),
        ),
        canRemoveSharedMemory: advertisedMethods.includes(
          consoleCommandMethod(CONSOLE_COMMAND_NAMES.forgetMemoryInScope),
        ),
        canPurgeMemory: advertisedMethods.includes(
          consoleCommandMethod(CONSOLE_COMMAND_NAMES.purgeMemoryRecord),
        ),
        unavailable: false,
        error: null,
        loaded: true,
      }));
    } catch (err) {
      // -32601 means the panel is not configured on this runtime.
      if (teamVisitRef.current !== teamVisit) return;
      setMemoryDataRuntimeKey(panelRuntimeKey);
      if (jsonRpcErrorCode(err) === -32601) {
        setMemoryData((current) => ({ ...current, unavailable: true, error: null, loaded: true }));
        return;
      }
      setMemoryData((current) => ({ ...current, error: errorMessage(err) || "Memory could not be loaded." }));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, signal), [panelRefreshFlight, baseUrl, panelRuntimeKey, teamVisit, emptyPanelRegistry, experience?.memory?.can_review_quarantine, experience?.memory?.available]);
  const manualMemory = useManualPanelRefresh(teamVisit, () => refreshMemoryData());

  // Overlapping refreshes (signals, a person's refresh, the read after their
  // own change) can resolve out of order: sequence them so a stale snapshot
  // never overwrites a fresher one.
  const queueWorkGraphRead = React.useMemo(
    () => createWorkGraphReadQueue(panelRefreshFlight, teamVisit),
    [panelRefreshFlight, teamVisit],
  );
  const workGraphRefreshSequencer = React.useMemo(createWorkGraphRefreshSequencer, []);
  // What a signal owes is started by the refresh schedule (one in flight,
  // one owed, a floor between two); every refresh tells it when it ended.
  const workGraphSignalRefreshRef = React.useRef<(cause: WorkGraphRefreshCause) => Promise<void>>(async () => {});
  const workGraphRefreshScheduleRef = React.useRef<WorkGraphRefreshSchedule | null>(null);
  React.useLayoutEffect(() => {
    const schedule = createWorkGraphRefreshSchedule({
      refresh: (cause) => workGraphSignalRefreshRef.current(cause),
    });
    workGraphRefreshScheduleRef.current = schedule;
    return () => {
      schedule.stop();
      workGraphRefreshScheduleRef.current = null;
    };
  }, [teamVisit]);
  /// The ledger's events, read when a person asks for the activity or opens
  /// an item: never with the items, and never on a signal.
  const readWorkGraphActivityData = React.useCallback(() => {
    const epoch = workGraphActivityEpochRef.current;
    const isCurrent = () => teamVisitRef.current === teamVisit && workGraphActivityEpochRef.current === epoch;
    return panelRefreshFlight(`workgraph-activity:${teamVisit}:${epoch}`, async () => {
      if (emptyPanelRegistry || !isCurrent()) return;
      const workGraphTarget = controlWorkbenchTarget("workgraph");
      workGraphActivityReadsRef.current += 1;
      setWorkGraphData((current) => ({
        ...current,
        activity: { state: "reading", cut: current.activity?.cut ?? false, readAt: current.activity?.readAt ?? null },
      }));
      try {
        const activity = await readWorkGraphActivity(
          async (params) => !isCurrent() ? null : (await readTeamPanel(
            CONSOLE_COMMAND_NAMES.workgraphEvents,
            workGraphTarget,
            params,
          )) as WorkGraphEventsResult | null,
          { highWaterMark: workGraphEventMarkRef.current, limit: WORKGRAPH_EVENTS_LIMIT },
        );
        if (!isCurrent()) return;
        setWorkGraphData((current) => ({
          ...current,
          events: activity.events,
          activity: { state: "read", cut: activity.cut, readAt: Date.now(), fromStart: activity.fromStart },
        }));
      } catch {
        if (!isCurrent()) return;
        // The events are optional beside the items: a refused or failed read
        // leaves what was read before, and says that this read failed.
        setWorkGraphData((current) => ({
          ...current,
          activity: { state: "failed", cut: current.activity?.cut ?? false, readAt: current.activity?.readAt ?? null },
        }));
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [panelRefreshFlight, baseUrl, panelRuntimeKey, teamVisit, emptyPanelRegistry]);
  /// `by` says what the refresh is for. A person's ("person": the refresh
  /// button, a change they made, a panel they opened, a change of layout)
  /// counts the finished items anew and reads the activity again when it
  /// was asked for. One that is owed ("owed": a signal that the ledger
  /// changed, a pane's wish for finished rows, an item a pane opened that is
  /// not held) reads what it needs: the working set, the counts only when
  /// an item joined or left it, and no activity. `ledgerSignal` says that an
  /// owed refresh answers a signal about the ledger itself: it then counts
  /// again as well when the last count is a minute old, for the item that
  /// was created and finished between two reads. Only Load more ("more")
  /// may continue a snapshot from the current pane's last cursor.
  const refreshWorkGraphData = React.useCallback((mode: WorkGraphReadMode = "person", changed = false) => queueWorkGraphRead(mode, changed, async (by, ledgerSignal, manualQueued) => {
    if (emptyPanelRegistry || teamVisitRef.current !== teamVisit) return;
    const workGraphTarget = controlWorkbenchTarget("workgraph");
    const latest = workGraphRefreshSequencer.begin();
    const isCurrent = () => teamVisitRef.current === teamVisit && latest();
    const startedAt = Date.now();
    // Whether this read asks for the finished rows: while it stands, a pane
    // that wishes for them is not read for again.
    const finished = workGraphFinishedWishesRef.current.size > 0;
    const includeFailures = [...workGraphFinishedWishesRef.current.values()].includes("failed");
    workGraphFinishedAskedRef.current = includeFailures ? "failed" : finished ? "history" : false;
    try {
      let read: WorkGraphPanelRead | null = null;
      let rowsPublished = false;
      let activityReadsAtPublish = 0;
      const publishRows = (rows: WorkGraphPanelRead) => {
        if (!rowsPublished) activityReadsAtPublish = workGraphActivityReadsRef.current;
        rowsPublished = true;
        publish(rows);
      };
      try {
        // A cursor walk includes links across pages. When a requested
        // history still has a cut, fetch the working set separately so
        // that recently finished rows cannot crowd out open work.
        read = await readWorkGraphPanel(
          async (params) => (await readTeamPanel(
            CONSOLE_COMMAND_NAMES.workgraphSnapshot,
            workGraphTarget,
            params,
          )) as WorkGraphSnapshotResult | null,
          {
            limit: WORKGRAPH_SNAPSHOT_LIMIT,
            maxPages: workGraphPages.current.limit,
            finished,
            includeFailures,
            extend: by === "more",
            counts: by === "person" ? "always" : "changed",
            countsOlderThanMs: by === "owed" && ledgerSignal ? WORKGRAPH_COUNT_AGE_MS : null,
            previous: workGraphReadMemoryRef.current,
            initialCountsSuperseded: () => manualQueued() || workGraphFinishedWishesRef.current.size > 0,
            onHistoryPreview: page => {
              if (!isCurrent()) return;
              setHistoryPreview(page && { visit: teamVisit, page });
            },
            onOpeningPage: page => {
              if (!isCurrent()) return;
              workGraphHeldIdsRef.current = new Set(
                page?.items.map(item => item.id).filter((id): id is string => Boolean(id)),
              );
              setOpeningPage(page && {
                visit: teamVisit,
                data: { ...emptyWorkGraphPanelData(), ...page, opening: true, refreshing: true },
              });
            },
            onInitialWorkingSet: publishRows,
            onRefreshedWorkingSet: publishRows,
            openingItem: openingWorkItem.current?.id,
            keep: [...workGraphKeptItemsRef.current.values()],
            readItem: async (id) => {
              try {
                const answer = (await readTeamPanel(
                  CONSOLE_COMMAND_NAMES.workgraphGet,
                  workGraphTarget,
                  { id },
                )) as { item?: WorkGraphWireItem } | null;
                return answer?.item ?? null;
              } catch (err) {
                // The WorkGraph's refusal of the item is the runtime's word
                // that this caller is given no such item. Any other failure,
                // answered or not (the WorkGraph unavailable, a gateway
                // fault), says nothing about the item: the read failed.
                if (workGraphItemReadRefused(err)) return null;
                throw err;
              }
            },
          },
        );
      } catch (err) {
        // The finished rows were not read: a wish for them reads again.
        if (isCurrent()) workGraphFinishedAskedRef.current = false;
        // Access denied renders as "no access", never an empty graph.
        if (jsonRpcErrorCode(err) !== -32030) throw err;
      }
      if (!isCurrent()) return;
      if (rowsPublished && read) {
        // Only the counts changed. Keep the rows, drawer and activity
        // as they were when the counts arrived.
        workGraphReadMemoryRef.current = read.memory;
        const { finishedCounts, ledger } = read;
        if (finishedCounts) setWorkGraphData(current => current.items === ledger.items
          ? { ...current, finishedCounts } : current);
      } else {
        activityReadsAtPublish = workGraphActivityReadsRef.current;
        publish(read);
      }
      // Keep activity after the snapshot reads. Opening a drawer while
      // counts are pending already reads activity against the new mark.
      if (by === "person" && read && activityReadsAtPublish > 0
        && workGraphActivityReadsRef.current === activityReadsAtPublish) {
        void readWorkGraphActivityData().catch(() => {});
      }
    } catch (err) {
      if (!isCurrent()) return;
      setWorkGraphDataRuntimeKey(panelRuntimeKey);
      // -32601 (method absent) and -32041 (workgraph_unavailable) both mean
      // no WorkGraph service on this runtime; so does a missing capability
      // advertisement (the headless layer throws before dispatch).
      const code = jsonRpcErrorCode(err);
      const capabilityMissing =
        err instanceof Error && err.message.startsWith("Meta capability missing");
      if (code === -32601 || code === -32041 || capabilityMissing) {
        setWorkGraphData((current) => ({ ...current, unavailable: true, error: null }));
        return;
      }
      setWorkGraphData((current) => ({ ...current, error: errorMessage(err) }));
    } finally {
      if (isCurrent()) workGraphRefreshScheduleRef.current?.ended(Date.now() - startedAt);
    }

    function publish(read: WorkGraphPanelRead | null) {
      const denied = read === null;
      if (!isCurrent()) return;
      if (denied) {
        workGraphActivityEpochRef.current += 1;
        workGraphActivityReadsRef.current = 0;
      }
      const ledger = read?.ledger ?? null;
      if (ledger?.finishedHeld && !includeFailures
        && (!ledger.more || ledger.moved || !hasUnloadedFailures(ledger, read?.finishedCounts ?? null))) {
        workGraphFinishedAskedRef.current = "complete";
      }
      workGraphReadMemoryRef.current = read?.memory ?? null;
      workGraphHeldIdsRef.current = new Set(
        (ledger?.items ?? []).map((item) => item.id).filter((id): id is string => typeof id === "string" && id !== ""),
      );
      workGraphEventMarkRef.current = ledger?.eventHighWaterMark;
      setWorkGraphDataRuntimeKey(panelRuntimeKey);
      setWorkGraphData((current) => ({
        refreshing: current.refreshing,
        readingMore: current.readingMore,
        items: ledger?.items ?? [],
        operational: ledger?.operational,
        supportsDisposition: ledger?.supportsDisposition,
        supportsWaitNote: ledger?.supportsWaitNote,
        edges: ledger?.edges ?? [],
        attention: ledger?.attention ?? [],
        // The events stay as a person's request read them.
        events: denied ? [] : current.events,
        activity: denied ? { state: "unread", cut: false, readAt: null } : current.activity,
        capturedAt: ledger?.capturedAt ?? null,
        // The server's readiness (open, unblocked, children done, time
        // window open); absent on older runtimes, where the panel derives it.
        readyItemIds: ledger?.readyItemIds ?? null,
        outsideSnapshotIds: ledger?.outsideSnapshotIds,
        // The server says whether it cut the read and how many items match;
        // only a runtime that predates those fields leaves the console to
        // guess from a full page.
        truncated: ledger?.truncated ?? false,
        more: ledger?.more,
        moved: ledger?.moved,
        total: ledger?.total ?? null,
        liveTotal: ledger?.liveTotal ?? null,
        liveComplete: ledger?.liveComplete ?? true,
        // Whether the items include finished ones, and otherwise how many
        // finished items the runtime counted.
        finishedHeld: ledger?.finishedHeld ?? false,
        finishedCounts: read?.finishedCounts ?? null,
        // Items a pane has open that the runtime did not give by id: the
        // pane closes them.
        unreadableItemIds: [...(read?.memory.unreadable ?? [])],
        unavailable: false,
        denied,
        error: null,
      }));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }), [queueWorkGraphRead, baseUrl, panelRuntimeKey, teamVisit, emptyPanelRegistry, readWorkGraphActivityData]);
  workGraphSignalRefreshRef.current = (cause) => refreshWorkGraphData("owed", cause.ledger);
  // All open panes for this team share the request. Repeated clicks while
  // it is pending should not queue another snapshot or an extra page.
  const requestWorkGraphRead = React.useCallback((mode: "person" | "more") => {
    const pages = workGraphPages.current;
    const flag = mode === "more" ? "readingMore" : "refreshing";
    if (pages[flag]) return;
    pages[flag] = true;
    if (mode === "more") pages.limit += WORKGRAPH_INITIAL_PAGES;
    setWorkGraphData(current => ({ ...current, [flag]: true }));
    void refreshWorkGraphData(mode).finally(() => {
      if (workGraphPages.current !== pages) return;
      pages[flag] = false;
      setWorkGraphData(current => ({ ...current, [flag]: false }));
    });
  }, [refreshWorkGraphData]);

  /// A pane says whether a person asked it for finished items (all of them,
  /// or a goal's). A wish that appears is read for, unless the newest read
  /// already asked for the finished rows: another pane wished first, or the
  /// dock built this pane anew. A wish that goes reads nothing: the next
  /// refresh asks for less by itself, and until then the rows that are held
  /// are hidden by the pane. A pane that closes says false.
  const setWorkGraphWantsFinished = React.useCallback((want: boolean, pane: string, failures = false) => {
    const wishes = workGraphFinishedWishesRef.current;
    if (!want) {
      wishes.delete(pane);
      return;
    }
    wishes.set(pane, failures ? "failed" : "history");
    const asked = workGraphFinishedAskedRef.current;
    if (!asked || (failures && asked === "history")) void refreshWorkGraphData("owed").catch(() => {});
  }, [refreshWorkGraphData]);
  /// A pane says which item a person has open in it. The reads keep that
  /// item among the items; one they do not hold yet (a link named it) is
  /// read now, by its id.
  const setWorkGraphKeptItem = React.useCallback((itemId: string | null, pane: string) => {
    const kept = workGraphKeptItemsRef.current;
    if (itemId) kept.set(pane, itemId);
    else kept.delete(pane);
    if (itemId && openingWorkItem.current) {
      const requested = openingWorkItem.current.id;
      openingWorkItem.current = null;
      // The opening snapshot already asked for this item, including its
      // by-id read if it falls outside the working set.
      if (itemId === requested) return;
    }
    if (itemId && !workGraphHeldIdsRef.current.has(itemId)) void refreshWorkGraphData("owed").catch(() => {});
  }, [refreshWorkGraphData]);

  /// Filtered/paged panel/records query for the Records filter bar, the
  /// keyset load-more, and the lattice page-walk. Resolves null STRICTLY on
  /// -32030 (denied: consumers render "no access", never an empty store);
  /// each reader owns its other errors, so a superseded query cannot
  /// overwrite a more recent result or a successful overview clear it.
  const queryMemoryRecords = React.useCallback(
    async (params: Record<string, unknown>): Promise<MemoryPanelRecordsResult | null> => {
      try {
        return (await executeHeadlessCommand(
          CONSOLE_COMMAND_NAMES.listMemoryRecords,
          controlWorkbenchTarget("memory"),
          params,
        )) as MemoryPanelRecordsResult | null;
      } catch (err) {
        if (memorySectionOutcome(err) === "denied") return null;
        throw err;
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, panelRuntimeKey],
  );

  /// Evidence click-through: resolve a MemoryEvidenceRef against the
  /// contracted query_timeline surface. Resolves null when the session is no
  /// longer in the timeline — the Biography degrades to the evidenceLabel text.
  const loadMemoryEvidence = React.useCallback(
    async (
      identity: string | undefined,
      evidence: MemoryEvidenceRef,
    ): Promise<ConversationTimelineEntry[] | null> => {
      if (!evidence.session_id) return null;
      try {
        const namespace = experience?.panel_runtimes?.find(runtime => runtime.key === panelRuntimeKey)?.namespace;
        const scopedIdentity = identity && namespace && !identity.startsWith(`${namespace}/`) ? `${namespace}/${identity}` : identity;
        const pageFact = await consoleController.timeline.query({
          ...(scopedIdentity ? { identity: scopedIdentity } : {}),
          mode: "recent",
          limit: 1000,
        });
        const page = pageFact.value;
        if (!page.available) return null;
        const frames = page.frames.filter(
          (frame) => frame.sessionId === evidence.session_id,
        );
        if (frames.length === 0) return null;
        return mapFramesToTimelineEntries(null, frames, {
          renderInteractionStartsAsUser: true,
        });
      } catch {
        return null;
      }
    },
    [consoleController, panelRuntimeKey, experience?.panel_runtimes],
  );

  const loadMemoryRecordDetail = React.useCallback(
    async (realm: string | undefined, memoryId: string, preserveDetail = false) => {
      const request = ++memoryDetailRequestRef.current;
      setMemoryData((current) => ({ ...current, detail: preserveDetail ? current.detail : null, detailLoading: true, detailError: null }));
      try {
        const result = (await executeHeadlessCommand(
          CONSOLE_COMMAND_NAMES.getMemoryRecord,
          controlWorkbenchTarget("memory"),
          realm ? { realm, memory_id: memoryId } : { memory_id: memoryId },
        )) as MemoryPanelRecordResult | null;
        const detail: MemoryRecordDetail | null = result?.record
          ? {
              realm: result.realm,
              record: result.record,
              chain: result.chain || [],
              injections: result.injections || [],
            }
          : null;
        if (teamVisitRef.current !== teamVisit || request !== memoryDetailRequestRef.current) return;
        setMemoryData((current) => ({ ...current, detail, detailLoading: false }));
      } catch (err) {
        if (teamVisitRef.current !== teamVisit || request !== memoryDetailRequestRef.current) return;
        setMemoryData((current) => ({
          ...current,
          detail: preserveDetail ? current.detail : null,
          detailLoading: false,
          detailError: { realm, memoryId, message: errorMessage(err) || "Record could not be loaded." },
        }));
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, panelRuntimeKey, teamVisit],
  );

  /// One quarantine decision (meta/memory/quarantine/decide), bound to the
  /// content hash of the record the reviewer is looking at. Rejects with the
  /// transport's typed error; the panel renders refusals. The queue is
  /// re-read after every decision.
  const decideMemoryQuarantine = React.useCallback(
    async (
      realm: string,
      record: MemoryFullRecord,
      verdict: MemoryQuarantineVerdict,
      rationale: string | undefined,
    ): Promise<MemoryQuarantineDecideResult> => {
      const identity = record.scope.scope === "identity" ? record.scope.identity : undefined;
      const result = (await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES.decideMemoryQuarantine,
        controlWorkbenchTarget("memory"),
        {
          realm,
          identity,
          memory_id: record.id,
          verdict,
          expected_content_hash: record.content_hash,
          ...(rationale ? { rationale } : {}),
        },
      )) as MemoryQuarantineDecideResult;
      void refreshMemoryData();
      return result;
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, refreshMemoryData],
  );

  /// Retire one record of a shared scope (meta/agent_memory/forget_in_scope).
  /// Rejects with the transport's typed error; a record the store did not
  /// retire (already retired, or no longer there) is reported as such. The
  /// panel's data is re-read afterwards.
  const removeSharedMemoryRecord = React.useCallback(
    async (realm: string, record: MemoryFullRecord): Promise<void> => {
      const scope = memoryScopeParam(record);
      if (scope === null || scope.kind === "identity") {
        throw new Error("This record is not in shared memory.");
      }
      const result = (await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES.forgetMemoryInScope,
        controlWorkbenchTarget("memory"),
        { realm, scope, memory_id: record.id },
      )) as MemoryForgetInScopeResult;
      void refreshMemoryData();
      if (!result.deleted) {
        throw new Error("Nothing was removed: the record is already retired or no longer exists.");
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, refreshMemoryData],
  );

  /// Blank the content of one retired record (meta/agent_memory/purge), with
  /// the same error and refresh behaviour.
  const purgeMemoryRecord = React.useCallback(
    async (realm: string, record: MemoryFullRecord): Promise<void> => {
      const scope = memoryScopeParam(record);
      if (scope === null) {
        throw new Error("This record's content cannot be purged here.");
      }
      // An identity's record is named as forget names it; a shared record
      // by its scope.
      const result = (await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES.purgeMemoryRecord,
        controlWorkbenchTarget("memory"),
        scope.kind === "identity"
          ? { realm, identity: scope.key, memory_id: record.id }
          : { realm, scope, memory_id: record.id },
      )) as MemoryPurgeResult;
      void refreshMemoryData();
      if (!result.purged) {
        throw new Error("Nothing was purged: the record's content is already gone.");
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, refreshMemoryData],
  );

  const runAccessMutation = React.useCallback(
    async (
      command:
        | typeof CONSOLE_COMMAND_NAMES.setAccessConfig
        | typeof CONSOLE_COMMAND_NAMES.enableAccess
        | typeof CONSOLE_COMMAND_NAMES.upsertAccessRule
        | typeof CONSOLE_COMMAND_NAMES.deleteAccessRule
        | typeof CONSOLE_COMMAND_NAMES.setAccessGroup
        | typeof CONSOLE_COMMAND_NAMES.deleteAccessGroup,
      params: Record<string, unknown>,
      base: ConsoleAccessEditBase,
    ) => {
      if (accessData.scope !== accessScope || accessData.loading || accessData.error
          || accessData.status?.available !== true || accessData.status.can_administer !== true
          || accessData.status.conditional_mutations !== "checked_v1"
          || typeof accessData.status.owner_instance !== "string" || !accessData.status.owner_instance
          || !Number.isSafeInteger(accessData.status.revision) || accessData.status.revision! < 0
          || typeof base.owner_instance !== "string" || !base.owner_instance
          || !Number.isSafeInteger(base.revision) || base.revision < 0
          || experience?.access?.can_administer !== true || frontendReadOnly
          || experience?.console_policy?.read_only === true) return false;
      // The draft's own token travels with the edit; the owner, not this
      // client, decides whether it is still current.
      let failure: ConsoleAccessSaveFailure | null = null;
      try {
        await executeHeadlessCommand(command, controlWorkbenchTarget("access"), {
          checked_v1: { ...params, owner_instance: base.owner_instance, expected_revision: base.revision },
        });
      } catch (err) {
        failure = accessSaveFailure(err);
      }
      if (accessScope !== accessScopeRef.current) return false;
      await refreshAccessData();
      if (accessScope !== accessScopeRef.current) return false;
      await loadExperience().catch(() => {});
      if (accessScope !== accessScopeRef.current) return false;
      return failure ?? true;
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, refreshAccessData, loadExperience, accessData, accessScope, experience?.access?.can_administer, frontendReadOnly, experience?.console_policy?.read_only],
  );

  // What the topology reads beside its query: routes from channels (when
  // the caller may read routing), the typed lineage of helpers (mob events)
  // and the agents' memory scopes. Each read is optional; one that is not
  // advertised or fails leaves only its own relation out.
  const [topologyRelations, setTopologyRelations] =
    React.useState<ConsoleTopologyRelationsState>(EMPTY_TOPOLOGY_RELATIONS);
  // A relation read can succeed while the roster is stale. Keep its failure
  // and the last good timestamp until a roster read succeeds for this visit.
  const [topologyRosterFailure, setTopologyRosterFailure] =
    React.useState<{ error: string; updatedAtMs: number | null } | null>(null);
  const topologyMemoryReadable = experience?.memory?.available === true && experience?.memory?.can_read === true;
  // The map counts messages from the activity ledger, which holds what the
  // console saw since it opened. The first map read of a timeline scope
  // also reads the recent history once, back to the map's longest window,
  // so "messages in the last hour" is not only what arrived since the page
  // loaded (and a message's two ends meet in one batch).
  const topologyBackfilledLedgerRef = React.useRef<object | null>(null);
  React.useLayoutEffect(() => {
    setTopologyCapabilities(null);
    setTopologyQueryResult(null);
    setTopologyRelations(EMPTY_TOPOLOGY_RELATIONS);
    setTopologyRosterFailure(null);
    setTopologyConnectionSourceId(null);
    setTopologyOperations(current => current.length ? [] : current);
  }, [accessScope]);

  const refreshTopologyData = React.useCallback((signal?: ExperienceSignal) => panelRefreshFlight(`topology:${accessScope}`, async () => {
    if (accessScope !== accessScopeRef.current) return;
    const ledger = timelineScopeRef.current?.ledger;
    if (ledger && topologyBackfilledLedgerRef.current !== ledger) {
      topologyBackfilledLedgerRef.current = ledger;
      void backfillTopologyLedger({
        query: async (before) => (await consoleController.timeline.query({ mode: "recent", limit: 1000, before })).value,
        ingest: (frames) => { ledger.ingestMany(frames); },
        sinceMs: Date.now() - TOPOLOGY_BACKFILL_WINDOW_MS,
      }).catch(() => { topologyBackfilledLedgerRef.current = null; });
    }
    // Optional relation reads can still finish after a failed query.
    let reading = true;
    const currentVisit = () => reading && accessScope === accessScopeRef.current;
    try {
      const capabilities = await consoleTransport.capabilities();
      if (!currentVisit()) return;
      setTopologyCapabilities(capabilities.topologyControl || null);
      const relations = readTopologyRelations({
        methods: capabilities.methods,
        methodOf: consoleCommandMethod,
        execute: (command, kind, params) => executeHeadlessCommand(command, controlWorkbenchTarget(kind), params),
        memoryAvailable: topologyMemoryReadable,
      }, partial => {
        if (currentVisit()) setTopologyRelations(current => ({ ...current, ...partial }));
      });
      const queryMethod = consoleCommandMethod(CONSOLE_COMMAND_NAMES.topologyQuery);
      if (!capabilities.methods.includes(queryMethod)) {
        // Older and topology-unaware runtimes retain the passive graph/roles
        // console. Mutation UI is never inferred from generic wiring support.
        setTopologyQueryResult(null);
      } else {
        const result = await executeHeadlessCommand(
          CONSOLE_COMMAND_NAMES.topologyQuery,
          controlWorkbenchTarget("topology"),
        );
        if (!currentVisit()) return;
        setTopologyQueryResult(result);
      }
      const complete = await relations;
      if (currentVisit()) setTopologyRelations({ ...complete, updatedAtMs: Date.now(), error: null });
    } catch (error) {
      if (!currentVisit()) return;
      reading = false;
      // Capability loss, an authorization change, or a failed refresh must
      // revoke stale edit affordances immediately. The passive topology view
      // remains available from the experience snapshot.
      setTopologyCapabilities(null);
      setTopologyQueryResult(null);
      setTopologyRelations((current) => ({ ...current, error: errorMessage(error) }));
      throw error;
    }
    // The timeline scope's ledger is a ref, read when the refresh runs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, signal), [panelRefreshFlight, consoleTransport, consoleController, topologyMemoryReadable, accessScope]);
  const manualTopology = useManualPanelRefresh(accessScope, () => refreshTopologySurfaces().catch(() => {}));

  const [auditRead, setAuditRead] = React.useState<GatingPanelData>();
  const gatingData = auditRead?.scope === accessScope ? auditRead : EMPTY_GATING_DATA;
  const placedGatingAudit = React.useMemo(
    () => auditWithPlacedAgents(gatingData.audit, placeHostListAgent) as typeof gatingData.audit,
    [gatingData.audit, placeHostListAgent],
  );
  const refreshGatingAudit = React.useCallback((signal?: ExperienceSignal) => panelRefreshFlight(`gating-audit:${accessScope}`, async () => {
    if (accessScope !== accessScopeRef.current) return;
    try {
      const audit = await executeHeadlessCommand(CONSOLE_COMMAND_NAMES.listGatingAudit, controlWorkbenchTarget("gating"), { limit: GATING_AUDIT_LIMIT }) as { entries?: unknown[]; retention?: unknown };
      if (accessScope !== accessScopeRef.current) return;
      setAuditRead({
        scope: accessScope,
        audit: Array.isArray(audit?.entries) ? audit.entries : [],
        updatedAtMs: Date.now(),
        retention: typeof audit?.retention === "string" ? audit.retention : null,
      });
    } catch (error) {
      if (accessScope !== accessScopeRef.current) return;
      // A transient failure leaves the last successful read available. A
      // refusal removes the rows and all the counts and exports they feed.
      const failure = classifyConsoleSendFailure(error);
      const denied = failure.kind === "access_denied" || failure.kind === "unauthenticated"
        || failure.kind === "caller_changed" || failure.kind === "caller_unknown";
      const unavailable = (error as { kind?: unknown } | null)?.kind === "console-capability-unavailable"
        || jsonRpcErrorCode(error) === -32601;
      setAuditRead(current => ({
        ...(current?.scope === accessScope && !denied && !unavailable ? current : { scope: accessScope, audit: [] }),
        error: denied ? "You don’t have access to these approval records."
          : unavailable ? "Approval records are unavailable on this connection." : errorMessage(error),
      }));
      throw error;
    }
  }, signal), [accessScope, baseUrl, panelRefreshFlight]);

  // The durable decisions the caller may see, on the Approvals panel's
  // Pending tab, read only: the open ones, a page at a time, with the
  // rendering read as a whole card becomes visible. "Load more" follows the
  // list's cursor. Manual and background inbox refreshes recheck the loaded
  // range. They belong to the scope (principal and runtime)
  // that read them. A gateway that lists no decision methods shows none.
  const [decisionRead, setDecisionRead] = React.useState<{
    scope: string;
    cards: DecisionCardView[];
    nextAfter?: string;
    loadingMore?: boolean;
    moreFailed?: boolean;
  }>({ scope: "", cards: [] });
  const decisionReadRef = React.useRef(decisionRead);
  decisionReadRef.current = decisionRead;
  async function readDecisionPage(after?: string, limit = DECISION_PAGE_LIMIT): Promise<{ cards: DecisionCardView[]; nextAfter?: string }> {
    const scope = accessScopeRef.current;
    const target = controlWorkbenchTarget("gating");
    const page = await executeHeadlessCommand(CONSOLE_COMMAND_NAMES.listDecisions, target, decisionPageParams(limit, after));
    const cards = decisionCardsOf(page, async decisionId => {
      if (scope !== accessScopeRef.current) return undefined;
      const answer = await executeHeadlessCommand(CONSOLE_COMMAND_NAMES.getDecisionRendering, target, { decision_id: decisionId });
      return scope === accessScopeRef.current ? renderingOf(answer) : undefined;
    });
    return { cards, nextAfter: decisionPageCursor(page) };
  }
  const refreshDecisions = React.useCallback((signal?: ExperienceSignal | "person") => panelRefreshFlight(`decisions:${accessScope}`, async () => {
    const scope = accessScope;
    if (scope !== accessScopeRef.current) return;
    const before = decisionReadRef.current;
    // Keep an explicit Load more, including one started during the read.
    // A permission change always replaces the existing readers.
    const retain = signal === "activity" || signal === "person";
    if (retain && before.scope === scope && before.loadingMore) return;
    try {
      const loaded = signal && before.scope === scope ? before.cards.length : 0;
      const fresh = await refreshDecisionWindow(loaded, DECISION_PAGE_LIMIT, async (after, limit) => {
        if (scope !== accessScopeRef.current) return { cards: [] };
        return readDecisionPage(after, limit);
      });
      if (scope !== accessScopeRef.current) return;
      const cards = retain && before.scope === scope
        ? keepDecisionRenderings(before.cards, fresh.cards) : fresh.cards;
      setDecisionRead(current => retain && current.scope === scope && current !== before
        ? current : { scope, cards, nextAfter: fresh.nextAfter });
    } catch (error) {
      if (scope !== accessScopeRef.current) return;
      setDecisionRead({ scope, cards: [] });
      // No decision methods on this gateway, or none for this caller: no
      // cards, and nothing to report.
      if ((error as { kind?: unknown } | null)?.kind === "console-capability-unavailable") return;
      throw error;
    }
  }, signal === "person" ? undefined : signal), [baseUrl, panelRefreshFlight, accessScope]);
  const loadMoreDecisions = React.useCallback((after: string) => {
    const scope = accessScopeRef.current;
    setDecisionRead((current) => (current.scope === scope && current.nextAfter === after ? { ...current, loadingMore: true, moreFailed: false } : current));
    void (async () => {
      try {
        const more = await readDecisionPage(after);
        if (scope !== accessScopeRef.current) return;
        setDecisionRead((current) => (current.scope === scope && current.loadingMore && current.nextAfter === after
          ? { scope, cards: mergeDecisionCards(current.cards, more.cards), nextAfter: more.nextAfter }
          : current));
      } catch {
        // The cursor stays: the control asks for the same page again.
        if (scope !== accessScopeRef.current) return;
        setDecisionRead((current) => (current.scope === scope && current.loadingMore && current.nextAfter === after
          ? { ...current, loadingMore: false, moreFailed: true } : current));
      }
    })();
  }, [baseUrl]);
  const decisionCards = decisionRead.scope === accessScope ? decisionRead.cards : [];
  const decisionNextAfter = decisionRead.scope === accessScope ? decisionRead.nextAfter : undefined;
  const decisionLoadingMore = decisionRead.scope === accessScope && decisionRead.loadingMore === true;
  const decisionMoreFailed = decisionRead.scope === accessScope && decisionRead.moreFailed === true;

  // Refresh every source on Pending, including the independent feeds that
  // otherwise poll every 15 or 30 seconds. A slow or unavailable source
  // must not prevent the rest of the inbox from updating.
  const pendingInbox = useManualPanelRefresh(accessScope, () => Promise.allSettled([
    hostAttentionPollingRef.current?.refresh(),
    consoleAttentionPollingRef.current?.refresh(),
    ...(hasMobControlSurface ? [
      approvalResourceRef.current?.refresh(),
      questionSets?.onRefresh?.(),
      alerts?.onRefresh?.(),
      refreshDecisions("person"),
    ] : []),
  ]));
  const auditInbox = useManualPanelRefresh(accessScope, () => refreshGatingAudit().catch(() => {}));

  // Routing reads need routing access (runtime.admin): a refusal shows the
  // no-access state, never "no routes". The data belongs to the principal
  // and runtime it was read under and is cleared when either changes.
  const refreshRoutingData = React.useCallback((signal?: ExperienceSignal) => panelRefreshFlight(`routing:${accessScope}`, async () => {
    const scope = accessScope;
    if (scope !== accessScopeRef.current) return;
    setRoutingRead((current) => (current.scope === scope ? { ...current, loading: true } : { ...emptyRoutingRead(), scope, loading: true }));
    const routingTarget = controlWorkbenchTarget("routing");
    try {
      const [routes, history] = await Promise.all([
        executeHeadlessCommand(CONSOLE_COMMAND_NAMES.listRoutingRoutes, routingTarget),
        executeHeadlessCommand(CONSOLE_COMMAND_NAMES.listDeliveryHistory, routingTarget),
      ]);
      if (scope !== accessScopeRef.current) return;
      setRoutingData(buildRoutingSectionView({ routesResponse: routes, historyResponse: history }));
      setRoutingRead({ ...emptyRoutingRead(), scope, updatedAtMs: Date.now(), summaries: deliverySummaries(history) });
    } catch (error) {
      if (scope !== accessScopeRef.current) return;
      const capability = (error as { kind?: unknown } | null)?.kind === "console-capability-unavailable";
      const failure = classifyConsoleSendFailure(error);
      // An enforced console leaves a refused method out of its capabilities.
      const denied = failure.kind === "access_denied" || failure.kind === "unauthenticated"
        || (capability && accessEnforcing);
      const unavailable = capability && !denied;
      if (denied || unavailable) setRoutingData({ routes: [], deliveries: [] });
      setRoutingRead((current) => ({
        ...current, scope, loading: false, denied, unavailable,
        error: denied || unavailable ? null : errorMessage(error),
        ...(denied || unavailable ? { updatedAtMs: null, summaries: {} } : {}),
      }));
      throw error;
    }
  }, signal), [baseUrl, panelRefreshFlight, accessEnforcing, accessScope]);
  React.useEffect(() => {
    setRoutingData({ routes: [], deliveries: [] });
    setRoutingRead({ ...emptyRoutingRead(), scope: accessScope });
  }, [accessScope]);

  const inspectScope = JSON.stringify([accessScope, panelRuntimeKey]);
  const openingInspects = React.useRef(new Set<string>());
  // Split panes and hidden tabs can still share this identity. Once the last
  // pane closes, neither its record nor any late response belongs to a
  // future visit. A new visit can start even if the old gateway read hangs.
  const nextInspection = React.useRef(0);
  const inspectionIds = React.useMemo(() => new Map<string, number>(), [inspectScope]);
  React.useEffect(() => () => inspectionIds.clear(), [inspectionIds]);
  React.useEffect(() => {
    const open = new Set<string>();
    for (const { target } of dock.viewState.panels) {
      if (target?.kind === "identity-inspect") open.add(target.identity);
    }
    for (const identity of inspectionIds.keys()) {
      if (!open.has(identity)) inspectionIds.delete(identity);
    }
    setInspections(current => {
      if (current.scope !== inspectScope) return current.rows.size ? { scope: inspectScope, rows: new Map() } : current;
      if ([...current.rows.keys()].every(id => open.has(id))) return current;
      return { scope: inspectScope, rows: new Map([...current.rows].filter(([id]) => open.has(id))) };
    });
  }, [dock.viewState.panels, inspectionIds, inspectScope]);

  const refreshInspectIdentity = React.useCallback((identity: string, by?: ConsoleRequestBy, signal?: ExperienceSignal) => {
    const id = inspectionIds.get(identity) ?? ++nextInspection.current;
    inspectionIds.set(identity, id);
    return panelRefreshFlight(`inspect:${id}`, async () => {
      if (inspectionIds.get(identity) !== id) return;
      let view: IdentityInspectViewState | null = null;
      try {
        view = normalizeConsoleInspectResult(await inspectIdentityViaHeadless(identity, by));
      } finally {
        // A refused read must also leave the loading state. Clear previous
        // details and commands when the gateway no longer supplies them.
        if (inspectionIds.get(identity) === id) {
          const result = view ? { view, readAt: Date.now() } : null;
          setInspections(current => {
            const rows = new Map(current.scope === inspectScope ? current.rows : []);
            rows.set(identity, result);
            return { scope: inspectScope, rows };
          });
        }
      }
    }, signal);
  }, [consoleController, consoleTransport, inspectScope, inspectionIds, panelRefreshFlight]);

  // Subscribers already read the latest function through refreshPanelDataRef.
  // Caching it separately links old renders as the panel and roster change
  // in turn, retaining their WorkGraph and agent snapshots.
  async function refreshPanelData({ access = true, afterEvents, workGraph = "person", opening }: {
    access?: boolean;
    afterEvents?: ExperienceSignal;
    workGraph?: "person" | "owed";
    opening?: ReadonlySet<string>;
  } = {}) {
    const openPanels = visiblePanelTargets;
    const inspects = openPanels.filter(
      (t): t is Extract<MetaDockTarget, { kind: "identity-inspect" }> =>
        t.kind === "identity-inspect",
    );
    // Each kind refreshes independently, so one slow surface (topology on a
    // loaded server) neither delays the others nor stacks up behind itself.
    // The console's own refresh of an open Details pane: not made for an
    // agent whose mob is listed as not loaded (the pane says so instead).
    const refreshes: Promise<void>[] = [];
    for (const identity of new Set(inspects.map(t => t.identity))) {
      if (opening?.has(identity) || identityHeldBack(identity)) continue;
      refreshes.push(refreshInspectIdentity(identity, AUTOMATIC, afterEvents));
    }
    if (hasMobControlSurface && openPanels.some((t) => t.kind === "routing")) {
      refreshes.push(refreshRoutingData(afterEvents));
    }
    if (access && openPanels.some((t) => t.kind === "access")) refreshes.push(refreshAccessData("background"));
    if (openPanels.some((t) => t.kind === "memory")) refreshes.push(refreshMemoryData(afterEvents));
    if (openPanels.some((t) => t.kind === "workgraph")) {
      // After events that are not about the ledger (a turn started, a tool
      // ran) the WorkGraph is not read at once: such events come many times
      // a second, and the ledger may not have changed at all. They owe the
      // panel a refresh through its schedule, at most every fifteen seconds.
      if (afterEvents) workGraphRefreshScheduleRef.current?.signal("activity");
      else refreshes.push(refreshWorkGraphData(workGraph));
    }
    if (openPanels.some((t) => t.kind === "topology")) refreshes.push(refreshTopologyData(afterEvents));
    if (
      hasMobControlSurface &&
      openPanels.some((t) => t.kind === "gating" || t.kind === "gates")
    ) {
      refreshes.push(refreshGatingAudit(afterEvents));
      refreshes.push(refreshDecisions(afterEvents));
    }
    await Promise.all(refreshes);
  }

  const refreshPanelDataRef = React.useRef(refreshPanelData);
  refreshPanelDataRef.current = refreshPanelData;
  // Refresh visible panels when their layout or access owner changes.
  const visiblePanelKey = JSON.stringify(visiblePanelTargets);
  // What the last such refresh was made for. When only the layout changed
  // since, and the WorkGraph panel was on screen before and stays there,
  // its refresh is an owed one: signals kept it current, so the finished
  // items are counted again only when an item joined or left the working
  // set. A panel that is docked anew, another reader or another runtime
  // counts them anew.
  const workGraphOnScreen = visiblePanelTargets.some((target) => target.kind === "workgraph");
  const panelRefreshMadeForRef = React.useRef<{
    accessScope: string; panelRuntimeKey: string; emptyPanelRegistry: boolean; workGraphOnScreen: boolean;
  } | null>(null);
  React.useEffect(() => {
    const before = panelRefreshMadeForRef.current;
    const layoutOnly = before !== null
      && before.accessScope === accessScope
      && before.panelRuntimeKey === panelRuntimeKey
      && before.emptyPanelRegistry === emptyPanelRegistry;
    panelRefreshMadeForRef.current = {
      accessScope, panelRuntimeKey, emptyPanelRegistry, workGraphOnScreen,
    };
    if (!workGraphOnScreen || !layoutOnly) {
      // A team picker can still be showing its loader when the person
      // leaves. Never hand an unconsumed request to the next team.
      if (openingWorkItem.current) navigationFocus.value.done(openingWorkItem.current.serial);
      openingWorkItem.current = null;
    } else if (!before.workGraphOnScreen) {
      const request = navigationFocus.value.request;
      if (!workGraphReadMemoryRef.current && request?.kind === "work-item") openingWorkItem.current = request;
    }
    const opening = openingInspects.current;
    openingInspects.current = new Set();
    void refreshPanelDataRef.current({
      opening: layoutOnly ? opening : undefined,
      workGraph: layoutOnly && before.workGraphOnScreen && workGraphOnScreen ? "owed" : "person",
    }).catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visiblePanelKey, accessScope, panelRuntimeKey, emptyPanelRegistry]);

  const experienceRefresh = React.useMemo(() => createExperienceRefresh((signal) => {
    void panelRefreshFlight("experience-events", () => loadExperience().then(() => {}, () => {}));
    void refreshPanelDataRef.current({ access: false, afterEvents: signal }).catch(() => {});
    finishPanelEvent();
  }), [loadExperience, panelRefreshFlight, finishPanelEvent]);
  const scheduleExperienceRefresh = experienceRefresh.schedule;
  React.useEffect(() => () => {
    experienceRefresh.stop();
    finishPanelEvent();
  }, [experienceRefresh, finishPanelEvent]);

  // The timeline stream names the owner's access revision when it goes live
  // and again after each committed access change (access_changed). A
  // revision newer than any this Console has read or been told, or the first
  // one it hears, reads Access again when its panel is open, and the roster,
  // whose visibility the change may have moved.
  const handleAccessChangedRef = React.useRef<(revision: number | undefined) => void>(() => {});
  handleAccessChangedRef.current = (revision) => {
    const known = accessRevisionRef.current;
    if (typeof revision === "number") {
      if (typeof known === "number" && revision <= known) return;
      accessRevisionRef.current = revision;
    }
    if (visiblePanelTargets.some((target) => target.kind === "access")) {
      void refreshAccessData("background").catch(() => {});
    }
    scheduleExperienceRefresh();
  };

  // =========================================================================
  // HISTORY REFRESH — server is the single source of truth
  // =========================================================================

  const scheduleHistoryRefresh = React.useCallback(
    (identity: string) => {
      clearTimeout(refreshTimersRef.current[identity]);
      const log = getOrCreateLog(identity);
      // A colony-wide stream can carry hundreds of workers finishing
      // together. Their events already feed the ledger and the live log.
      // Only a docked chat or a pending send needs a fresh page now.
      if (!findChatTargetFor(identity) && !pendingStackRef.current[identity]?.length) {
        delete refreshTimersRef.current[identity];
        if (log.hasServerLog !== false) log.reconcileOnOpen = true;
        return;
      }
      refreshTimersRef.current[identity] = window.setTimeout(async () => {
        delete refreshTimersRef.current[identity];
        if (identityLogRef.current[identity] !== log) return;
        // No event log on this runtime — SSE is the canonical source,
        // there's nothing to backfill.
        if (log.hasServerLog === false) {
          recomputePhaseForIdentity(identity);
          forceRender();
          return;
        }
        try {
          await refreshIdentityTimelineNow(identity, { clearPhase: true, automatic: true });
        } catch {
          /* silent — will retry on next terminal event */
        }
      }, 200);
      // eslint-disable-next-line react-hooks/exhaustive-deps
    },
    [baseUrl, forceRender],
  );

  // =========================================================================
  // PANEL OPEN / SWITCH — fetch history for new identities
  // =========================================================================

  // Operator workgraph mutations live only as client-local echo frames, so a
  // page reload silently reverts the inline cards to agent-observed state
  // until an agent next touches the graph. Once per identity per mount, after
  // a page of history folds in, a pane whose restored transcript contains a
  // workgraph card fetches ONE snapshot and folds it through the refresh-echo
  // path (`refresh: true` — a read, never an action outcome) so the cards
  // re-hydrate to live status/revisions. See `createWorkGraphHydrationGate`
  // for the once-per-identity decision: a scroll-up fold that first
  // introduces cards (loadOlderIdentityTimeline) can still trigger the fetch.
  const workGraphHydrationGateRef = React.useRef(createWorkGraphHydrationGate());
  async function hydrateWorkGraphCardsForIdentity(identity: string): Promise<void> {
    // The console's own read: not made while the chat's member's mob is
    // listed as not loaded, and then not counted as made. It is made when
    // the list says otherwise (`mobDoorsKey` runs the effect again).
    if (consoleTransport.mobAddressing?.heldBack(identity) === true) return;
    const workgraphAvailable = experience?.workgraph?.available === true;
    const log = identityLogRef.current[identity];
    // A tab switch revisits every saved chat. Only changed transcripts can
    // introduce a card since the previous scan, including an older page.
    if (!workgraphAvailable || !log || log.workGraphCardsCheckedVersion === log.version) return;
    const hasCards = framesContainWorkGraphCards(sortedEvents(log));
    log.workGraphCardsCheckedVersion = log.version;
    const shouldFetch = workGraphHydrationGateRef.current.shouldFetch(identity, { workgraphAvailable, hasCards });
    if (!shouldFetch) return;
    try {
      // The cards are the chat's member's: the snapshot is read through that
      // member's door, never from another mob's work graph.
      const snapshot = await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES.workgraphSnapshot,
        controlWorkbenchTarget("workgraph"),
        experience?.panel_runtimes ? {
          runtime_key: experience.panel_runtimes.find(runtime => identity.startsWith(`${runtime.namespace}/`))?.key || "",
        } : undefined,
        { automatic: true, about: identity },
      );
      appendFrame(
        identity,
        buildWorkGraphOperatorResultFrame({
          method: consoleCommandMethod(CONSOLE_COMMAND_NAMES.workgraphSnapshot),
          params: {},
          // The RPC returns the WorkGraphSnapshot verbatim; the fold expects
          // the tool-result wrapper shape.
          result: { snapshot },
          identity,
          refresh: true,
        }),
      );
      forceRender();
    } catch {
      // Best-effort hydration: the card keeps its restored state and the
      // next operator action heals revisions through the conflict path.
    }
  }

  // Hidden chats still contribute history to Today and Logs. Keep two
  // background reads across dock changes, leaving connections for the
  // active tab, the stream and user actions.
  const backgroundHistory = React.useRef(new Map<string, Promise<void>>());
  React.useEffect(() => {
    const visible = new Set(visiblePanelTargets);
    const foreground = new Set<string>();
    const background = new Set<string>();
    const focused = dock.viewState.panels.find(panel => panel.id === dock.viewState.focusedPanelId)?.target;
    if (focused?.kind === "agent-chat") foreground.add(focused.identity || focused.memberId);
    for (const { target } of dock.viewState.panels) {
      if (target?.kind !== "agent-chat") continue;
      const identity = target.identity || target.memberId;
      if (visible.has(target)) foreground.add(identity);
      else background.add(identity);
    }

    async function read(identity: string) {
      const log = getOrCreateLog(identity);
      // Recheck at dispatch: a terminal refresh may have supplied the page
      // while the chat waited. Automatic reads leave sleeping mobs alone.
      if (log.hasServerLog === null || log.reconcileOnOpen) {
        await refreshIdentityTimelineNow(identity, { automatic: true });
      }
      if (lifetimeRef.current.active && identityLogRef.current[identity] === log) {
        await hydrateWorkGraphCardsForIdentity(identity);
      }
    }

    for (const identity of foreground) {
      background.delete(identity);
      void read(identity).catch(() => {});
    }

    let stopped = false;
    const active = backgroundHistory.current;
    async function restoreHidden() {
      for (const identity of background) {
        if (active.has(identity)) continue;
        if (active.size >= 2) await Promise.race(active.values());
        if (stopped) return;
        const task = read(identity).catch(() => {}).finally(() => active.delete(identity));
        active.set(identity, task);
      }
    }
    void restoreHidden();
    return () => { stopped = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [baseUrl, dock.viewState.panels, dock.viewState.focusedPanelId, visiblePanelTargets, forceRender, experience?.workgraph?.available, mobDoorsKey]);

  /// Repair one docked identity's log after the stream reported a replay
  /// gap: a `since` query from the newest known cursor, falling back to a
  /// fresh recent page when the server rejects the cursor as stale
  /// (`replay_unavailable`). This is the only paged query outside panel
  /// open, older-history paging and the terminal-frame reconcile
  /// (`scheduleHistoryRefresh`). The unscoped live stream carries every
  /// frame the runtime appends, including asynchronously backfilled session
  /// history and synthetic `replay_unavailable` frames (see
  /// `append_and_emit` in the console aggregator), so there is no periodic
  /// poll; the 2 s per-identity poll this replaces duplicated the stream
  /// and replayed the busy fold on every response. Concurrent calls for
  /// the same identity coalesce into the in-flight one.
  const identityRefreshInFlightRef = React.useRef(new Set<string>());
  const repairIdentityAfterReplayGap = React.useCallback(
    async (identity: string): Promise<boolean> => {
      const log = getOrCreateLog(identity);
      if (log.hasServerLog === false) return false;
      if (identityHeldBack(identity)) return false;
      if (identityRefreshInFlightRef.current.has(identity)) return false;
      identityRefreshInFlightRef.current.add(identity);
      let changed = false;
      try {
        const sinceCursor =
          log.latestTimelineCursor &&
          !(log.olderHistoryExhausted === true && !log.olderHistoryExhaustedAtCursor)
            ? log.latestTimelineCursor
            : undefined;
        const { page, metadataChanged } = await queryIdentityTimelinePage(identity, {
          mode: sinceCursor ? "since" : "recent",
          after: sinceCursor,
          limit: sinceCursor ? 1000 : 200,
          automatic: true,
        });
        if (reconcileServerLog(identity, page.frames, page.available) || metadataChanged) {
          changed = true;
        }
      } catch (error) {
        const replay = error as Error & {
          replayError?: ConsoleReplayUnavailablePayload;
          timelineReplayUnavailable?: boolean;
        };
        if (replay.timelineReplayUnavailable || replay.replayError?.stream === "timeline") {
          if (resetIdentityTimelineReplayMetadata(identity)) changed = true;
          try {
            const { page, metadataChanged } = await queryIdentityTimelinePage(identity, {
              mode: "recent",
              limit: 200,
              automatic: true,
            });
            if (reconcileServerLog(identity, page.frames, page.available) || metadataChanged) {
              changed = true;
            }
          } catch {
            // Keep the panel usable; the next gap or refresh will retry.
          }
        }
      } finally {
        identityRefreshInFlightRef.current.delete(identity);
      }
      if (changed) forceRender();
      return changed;
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, forceRender],
  );
  const repairIdentityAfterReplayGapRef = React.useRef(repairIdentityAfterReplayGap);
  repairIdentityAfterReplayGapRef.current = repairIdentityAfterReplayGap;

  // =========================================================================
  // GLOBAL SSE EVENT STREAM — the core event loop
  // =========================================================================

  // Stable refs for callbacks used in SSE handler — prevents effect re-runs
  const scheduleHistoryRefreshRef = React.useRef(scheduleHistoryRefresh);
  scheduleHistoryRefreshRef.current = scheduleHistoryRefresh;
  const scheduleExperienceRefreshRef = React.useRef(scheduleExperienceRefresh);
  scheduleExperienceRefreshRef.current = scheduleExperienceRefresh;
  // A frame named a mob that is in none of the console's lists (a mob
  // created a moment ago): the frame is not shown, and the lists are read
  // again so that the mob and its members are.
  React.useEffect(
    () => consoleTransport.mobAddressing?.onUnlistedMob?.(() => scheduleExperienceRefreshRef.current()),
    [consoleTransport],
  );
  // Memory panels anchor on durable SQLite state; live memory.* frames are
  // freshness signals only. Debounced so dream-commit bursts coalesce into
  // one re-read, and gated on a memory panel actually being docked.
  const refreshMemoryDataRef = React.useRef(refreshMemoryData);
  refreshMemoryDataRef.current = refreshMemoryData;
  const memoryOnScreen = visiblePanelTargets.some((target) => target.kind === "memory");
  const scheduleMemoryRefreshRef = React.useRef<(() => void) | null>(null);
  React.useLayoutEffect(() => {
    if (!memoryOnScreen) return;
    // The timer belongs to this visit. Do not spend a burst from one
    // team on another, or delay the next team's first event behind it.
    let timer: number | null = null;
    scheduleMemoryRefreshRef.current = () => {
      if (timer !== null) return;
      timer = window.setTimeout(() => {
        timer = null;
        void refreshMemoryDataRef.current().catch(() => {});
      }, 250);
    };
    return () => {
      scheduleMemoryRefreshRef.current = null;
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [memoryOnScreen, teamVisit]);
  const visibleTargetsRef = React.useRef(visiblePanelTargets);
  visibleTargetsRef.current = visiblePanelTargets;
  // The WorkGraph panel is refreshed by its schedule while it is docked:
  // live workgraph signals (workgraph.* frames or workgraph_* tool
  // completions) owe it a refresh, and so, less often, does other activity.
  const workGraphPanelDockedRef = React.useRef(false);
  workGraphPanelDockedRef.current = visiblePanelTargets.some((target) => target.kind === "workgraph");
  // One timeline scope per console controller: the frame keys this console
  // has accepted and the activity ledger its frames feed. The keys outlive
  // the subscription, which starts again whenever the storage namespace
  // changes (the experience names its runtime once it loads) or the
  // operator reconnects: the new subscription's recent page then delivers
  // only frames this console has not accepted, never the buffered ones a
  // second time.
  const timelineScopeRef = React.useRef<{ owner: object; dedupe: ConsoleTimelineDedupe; ledger: ActivityLedger; activity: LiveActivityHistory } | null>(null);
  if (timelineScopeRef.current?.owner !== consoleController) {
    timelineScopeRef.current = { owner: consoleController, dedupe: createConsoleTimelineDedupe(), ledger: createActivityLedger(), activity: new LiveActivityHistory() };
  }
  const timelineScope = timelineScopeRef.current;
  const coordinationForAgent = React.useCallback((identity: string, bounds: Parameters<typeof trendFrames>[1]) =>
    trendFrames(identity, bounds, agents, timelineScope.activity.history(),
      identityLogRef.current[identity]?.events ?? [], consoleTransport.mobAddressing?.sharedKey(identity) === true),
  [agents, timelineScope, consoleTransport]);
  const bufferScopeRef = React.useRef(timelineScope);
  // The ledger names peers the way the roster does, and links open the agent a name resolves to.
  const agentResolver = React.useMemo(() => createAgentResolver(agents), [agents]);
  React.useEffect(() => {
    timelineScope.ledger.setResolver(agentResolver);
  }, [agentResolver, timelineScope]);
  // Display names for every key an agent is known by (identity, member,
  // agent and session ids, and the comms peer ids the ledger has seen: a
  // send names its recipient by peer id only): panels show names, with the
  // key in a tooltip. Panels name agents the way the sidebar does.
  const ledgerPeersVersion = React.useSyncExternalStore(
    timelineScope.ledger.subscribe,
    timelineScope.ledger.getPeersVersion,
    timelineScope.ledger.getPeersVersion,
  );
  // Where the gateway hosts mobs behind doors of their own (or may: the
  // roster of every mob is not held yet), a name can belong to more than
  // one team: a linked name is then offered only for an agent the directory
  // holds. On a gateway with one mob every name is offered a link, as
  // before, and the console's own opening finds its agent.
  const namesCanBeOfSeveralTeams = ((): boolean => {
    const addressing = consoleTransport.mobAddressing;
    if (!addressing) return false;
    // Nothing has said what the gateway hosts: it may host such mobs.
    if (!capabilitiesAnswered) return true;
    if (!addressing.enabled) return false;
    return !rosterIsWhole || [...addressing.table.doors].some(([mob, door]) => door === mob);
  })();
  const agentDirectory = React.useMemo(() => {
    const peerIds = timelineScope.ledger.peerIds();
    const directory = createAgentDirectory(!peerIds.size ? directoryEntries : directoryEntries.map((entry, index) => {
      const agent = agents[index];
      const ids = peerIds.get(agent.identity || agent.member_id || agent.agent_id);
      if (!ids?.length) return entry;
      // Growing a copy with spread can retain spare capacity for every
      // agent. Allocate the final length and leave the roster aliases intact.
      const aliases = new Array<string | undefined>(entry.aliases.length + ids.length);
      for (let i = 0; i < entry.aliases.length; i++) aliases[i] = entry.aliases[i];
      for (let i = 0; i < ids.length; i++) aliases[entry.aliases.length + i] = ids[i];
      return { ...entry, aliases };
    }));
    // The words the console hands on in place of a name whose team it was
    // not told are written as they are and open nothing, on every gateway.
    return { ...directory, plainWords: hostListAgentWordsOf, ...(namesCanBeOfSeveralTeams ? { opensKnownOnly: true } : {}) };
    // Read again whenever the ledger learns a peer id.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agents, directoryEntries, timelineScope, ledgerPeersVersion, namesCanBeOfSeveralTeams]);
  // The directory as the pane of an agent behind one door reads it: the
  // whole directory for the launch mob's door, and for another mob's door
  // one in which a bare name is that door's agent (kept per door, so a pane
  // gets the same object until the roster or the doors change).
  const doorDirectories = React.useMemo(() => new Map<string, AgentDirectory>(), [agentDirectory, mobDoorsKey]);
  const agentDirectoryOfDoor = (doorMobId: string | null): AgentDirectory => {
    const table = consoleTransport.mobAddressing?.table;
    if (!doorMobId || !table) return agentDirectory;
    let scoped = doorDirectories.get(doorMobId);
    if (!scoped) {
      scoped = agentDirectoryBehindDoor(agentDirectory, doorMobId, table);
      doorDirectories.set(doorMobId, scoped);
    }
    return scoped;
  };

  React.useEffect(() => {
    const scope = timelineScope;
    if (bufferScopeRef.current !== scope) {
      // Another controller is another scope: its buffers start empty.
      bufferScopeRef.current = scope;
      commitLiveFrames([]);
    }
    const completions = createCompletionCheck(
      () => experienceLoadInFlightRef.current ?? agentsRef.current,
      loadExperience,
    );
    const hasVisibleChat = (identity: string) => visibleTargetsRef.current.some(
      target => target.kind === "agent-chat" &&
        canonicalConsoleIdentityFromMap(target.identity || target.memberId, identityAliasesRef.current) === identity,
    );
    // Seed activity with recent history (only on mount) — apply same
    // filter as SSE. The activity rail is its own concern; it doesn't
    // share state with the per-identity logs.
    const handleLiveFrame = (incomingFrame: ConsoleFrame) => {
      if (incomingFrame.event === "access_changed") {
        const signalled = (incomingFrame.data as { revision?: unknown } | null | undefined)?.revision;
        handleAccessChangedRef.current(typeof signalled === "number" ? signalled : undefined);
        return;
      }
      const canonicalIdentity = canonicalConsoleIdentityFromMap(
        incomingFrame.identity,
        identityAliasesRef.current,
      );
      const frame =
        canonicalIdentity && canonicalIdentity !== incomingFrame.identity
          ? { ...incomingFrame, identity: canonicalIdentity }
          : incomingFrame;
      const identity = canonicalIdentity || frame.identity?.trim();
      const refreshHistory = HISTORY_REFRESH_EVENTS.has(frame.event) || isTerminalTurnCompletedFrame(frame);
      // Only pace the paint. Every event still reaches the ledger and the
      // identity log immediately, even during a colony-wide burst.
      const backgroundActivity = (frame.event === "user_input" || frame.event === "tool_call_requested") &&
        identity && identity !== "_system" && !hasVisibleChat(identity);
      let cause: RenderCause = refreshHistory || frame.event === "text_complete" ? "now"
        : frame.event === "text_delta" || backgroundActivity ? "paced"
        : "frame";
      // The activity ledger counts every frame, before any buffer filters it.
      scope.ledger.ingest(frame);
      // Activity rail (independent buffer). Both buffers hold one copy of
      // a frame: a copy delivered again replaces an older version of it in
      // place, and is ignored otherwise.
      if (!ACTIVITY_SKIP_EVENTS.has(frame.event)) {
        scope.activity.add(frame);
      }

      // Snapshot before this event schedules a topology render of its own.
      const batchPending = renderScheduledRef.current !== null;
      const pendingPrefix = renderScheduledRef.current?.blankPrefix;
      let prefixOnly = false;
      // Topology-class buffer keeps tool events (peer-comms etc.) which
      // the activity rail filters out. Capped at 300; older frames roll
      // off naturally as live pulses age past their lifetime.
      if (PANEL_ROUTABLE_EVENTS.has(frame.event)) {
        const liveFrames = insertConsoleFrame(liveFramesRef.current, frame, 300);
        // A completion renders once, from forceRender below.
        if (liveFrames) commitLiveFrames(liveFrames, cause === "now" ? "frame" : cause);
      }

      // Identity log (single canonical store)
      if (
        PANEL_ROUTABLE_EVENTS.has(frame.event) &&
        identity &&
        identity !== "_system"
      ) {
        // An idle visible chat can submit the first text to React immediately.
        // Scheduling it inside an animation frame can miss that frame's paint.
        // Keep a pending batch together and preserve hidden-tab timers.
        // The lifecycle fold advances immediately, even when the panel's
        // typing indicator has a minimum duration. Later deltas stay paced.
        const waiting = frame.event === "text_delta" &&
          identityLogRef.current[identity]?.busyLifecycle.phase === "waiting";
        const added = appendFrame(identity, frame, true);
        updateBusyStateForFrame(identity, frame, added);
        const log = identityLogRef.current[identity];
        const previous = log?.answerHandoff;
        const sameRun = !!previous && previous.runId === frame.runId
          && previous.interactionId === frame.interactionId
          && previous.runtimeKey === frame.runtimeKey && previous.sessionId === frame.sessionId;
        // A blank prefix belongs to the transcript but does not use up the
        // first answer. Inspect only eligible chunks, never rewrite the data.
        const handoff = added && sameRun && frame.event === "text_delta"
          && (waiting || previous.event === "reasoning_delta" || previous.event === "text_delta");
        const blank = handoff && isBlankTextDelta(frame.data);
        // Only a named live start can arm this shortcut. A sibling run may
        // own the displayed waiting phase. Keep duplicates out of the chain.
        if (added && log) {
          const start = frame.event === "run_started" && !!frame.runId && log.busyLifecycle.phase === "waiting";
          const continuing = sameRun && (frame.event === "reasoning_delta"
            // The provider may close its reasoning block before a blank prefix.
            || (frame.event === "reasoning_complete" && previous.event === "reasoning_delta"
              && frame.sourceKind !== "session_history" && log.busyLifecycle.phase === "waiting")
            || (frame.event === "turn_started" && previous.event === "run_started"));
          log.answerHandoff = start || continuing || blank ? frame : undefined;
        }
        // The answer may bring forward its own blank prefix, but never
        // another chat or an unrelated pending update.
        const ownPrefix = handoff && pendingPrefix === previous;
        prefixOnly = blank && (!batchPending || ownPrefix);
        // Keep the first blank's next-frame deadline. Further blanks stay paced.
        const firstAnswer = handoff && (!blank || previous.event !== "text_delta");
        if ((waiting || firstAnswer) && log?.busyLifecycle.phase === "generating" && hasVisibleChat(identity)) {
          cause = !blank && (!batchPending || ownPrefix) && typeof document !== "undefined" && document.visibilityState === "visible"
            ? "now" : "frame";
        }
        updatePhaseForIdentity(identity, frame);
      }

      forceRender(cause);
      if (prefixOnly && renderScheduledRef.current?.kind === "raf") {
        renderScheduledRef.current.blankPrefix = frame;
      }

      // Terminal events → reconcile server backfill (idempotent — keys
      // already seen via SSE are skipped). If hasServerLog is false,
      // scheduleHistoryRefresh short-circuits.
      if (identity && identity !== "_system") {
        if (refreshHistory) {
          scheduleHistoryRefreshRef.current(identity);
          if (frame.event !== "message_delivery_failed") completions.ended(identity);
        } else if (frame.event === "interaction_started" || frame.event === "run_started" || frame.event === "turn_started") {
          completions.started(identity);
        }
      }
      const signal = experienceSignal(frame.event);
      if (signal) {
        // A new interaction in a chat on screen needs its roster and
        // delivery state promptly. Its tools still share the normal cadence.
        const visibleTurn = frame.event === "interaction_started" && !!identity && hasVisibleChat(identity);
        notePanelEvent();
        scheduleExperienceRefreshRef.current(signal, visibleTurn);
      }
      if (frame.event.startsWith("memory.")) scheduleMemoryRefreshRef.current?.();
      if (isWorkGraphSignalFrame(frame) && workGraphPanelDockedRef.current) {
        // The ledger changed: the schedule owes the docked panel a refresh
        // (one in flight, one owed, a floor between two).
        workGraphRefreshScheduleRef.current?.signal("ledger");
      }
    };

    let stopped = false;
    let unsubscribe: (() => void) | null = null;
    const subscriptionLifetime = new AbortController();
    // The controller hands this input to subscribeTimelineWithRecovery as
    // is, so the scope's dedupe reaches it; the transport never sees it.
    const subscription: ConsoleTimelineRecoveryInput = {
      limit: 200,
      signal: subscriptionLifetime.signal,
      onTransportState: (state) => { if (!stopped) setTransportState(state); },
      dedupe: scope.dedupe,
    };

    void consoleController.timeline.subscribeWithBackfill(
      subscription,
      (frame) => {
        if (!stopped) handleLiveFrame(frame.value);
      },
      () => {
        if (stopped) return;
        // Put the visible split first in the gateway's request queue. Take
        // every docked chat's cursor now, before live frames can advance it.
        const identities = new Set<string>();
        const include = (target: MetaDockTarget | null) => {
          if (target?.kind === "agent-chat") identities.add(target.identity || target.memberId);
        };
        for (const target of visibleTargetsRef.current) include(target);
        for (const panel of dockRef.current.viewState.panels) include(panel.target as MetaDockTarget | null);
        for (const identity of identities) {
          void repairIdentityAfterReplayGapRef.current(identity);
        }
      },
    )
      .then((nextUnsubscribe) => {
        if (stopped) {
          nextUnsubscribe();
        } else {
          unsubscribe = nextUnsubscribe;
        }
      })
      .catch((error) => {
        if (!stopped) setTransportState({ phase: "stopped", stale: true, freshness: "unknown", error });
      });

    return () => {
      stopped = true;
      completions.stop();
      subscriptionLifetime.abort();
      unsubscribe?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [consoleController, consoleTransport, sidebarStorageNamespace, transportRetry, mobAddressingEpoch]);

  // The initial layout effects choose the chat before its pane mounts.
  // Start its read after the subscription above has requested the global
  // timeline, keeping the gateway request order intact on namespace changes.
  React.useEffect(() => {
    const target = initialHistoryTarget.current;
    if (!target) return;
    initialHistoryTarget.current = null;
    startVisibleHistory(target);
  });

  // Timer cleanup on unmount
  React.useEffect(() => {
    return () => {
      for (const timer of Object.values(phaseTimerByKey.current))
        window.clearTimeout(timer);
      for (const timer of Object.values(refreshTimersRef.current))
        window.clearTimeout(timer);
    };
  }, []);

  // =========================================================================
  // AGENT SELECTION
  // =========================================================================

  function scheduleMember(link: ScheduleLink) {
    const agent = scheduleRecipient(link, primaryMobId, agents);
    if (!agent || consoleReadOnly || memberDoorForRequest(link.member).identity !== link.member ||
        launchMember(link.member) !== agent ||
        stagedAttachmentsByIdentity[link.member]?.length) return null;
    return agent;
  }

  function openScheduleDraft(agent: ConsoleAgent, text: string) {
    const identity = agent.identity;
    if (!identity || !lifetimeRef.current.active || sendScope !== sendScopeRef.current ||
        teamVisitRef.current !== teamVisit || consoleReadOnlyRef.current ||
        callerHandlersRef.current.signingOut() || stagedAttachmentsRef.current[identity]?.length ||
        !agentsRef.current.includes(agent)) return;
    // A separate composer preserves any existing drafts and context. Never
    // enqueue the message here, since the send queue can drain unattended.
    const target = buildDockTarget(agent);
    const panelId = createConsoleId("panel");
    const tabId = createConsoleId("tab");
    const panelKey = buildPanelConversationKey(panelId, target);
    const key = scopedDraftKey(panelKey);
    const saved = storedComposerDraft(identity, panelKey);
    if (saved.text || saved.contexts.length || draftByKey[key] ||
        dock.state.panels.some(panel => panel.id === panelId)) {
      setActionError("Could not create a fresh draft. Please reopen the request.");
      return;
    }
    dock.setState(current => openConsoleDockTarget(current, target, {
      intent: "new_tab",
      createPanelState: ({ target }) => ({ id: panelId, mode: "console", target: target ?? null }),
      createTabId: () => tabId,
      createSplitId: () => createConsoleId("split"),
    }));
    setDraftByKey(current => ({ ...current, [key]: text }));
    if (!persistComposerDraft(identity, panelKey, text, [])) {
      setActionError("The schedule draft is open but could not be saved.");
    }
    void refreshIdentityTimelineNow(identity).catch(() => {});
  }

  function openAgentChat(
    agent: ConsoleAgent,
    intent:
      | "replace_focused"
      | "new_tab"
      | "split_right"
      | "split_down" = "replace_focused",
  ) {
    const target = buildDockTarget(agent);
    void refreshIdentityTimelineNow(target.identity || target.memberId).catch(
      () => {},
    );
    dock.openTarget(target, intent);
  }

  /**
   * A Topology role chip opens the agent beside the map: it focuses a pane
   * that already shows the agent, or reuses the chat pane next to Topology,
   * and splits the Topology pane only when neither exists.
   */
  function openAgentBesideTopology(agent: ConsoleAgent, topologyPanelId: string) {
    const target = buildDockTarget(agent);
    void refreshIdentityTimelineNow(target.identity || target.memberId).catch(
      () => {},
    );
    for (const action of topologyAgentChatActions<MetaDockTarget>(dock.state, topologyPanelId, target)) {
      dock.dispatch(action);
    }
  }

  function openDockTarget(
    target: MetaDockTarget,
    intent:
      | "replace_focused"
      | "new_tab"
      | "split_right"
      | "split_down" = "replace_focused",
  ) {
    if (target.kind === "agent-chat") {
      void refreshIdentityTimelineNow(target.identity || target.memberId).catch(
        () => {},
      );
    }
    dock.openTarget(target, intent);
  }

  function onSelectAgent(
    _block: unknown,
    _section: unknown,
    item: { id: string },
  ) {
    const agent = agents.find((c) => c.member_id === item.id);
    if (agent) openAgentChat(agent);
  }

  // =========================================================================
  // SEND MESSAGE — optimistic + interaction_id reconciliation
  // =========================================================================

  /// Inner "actually fire the message at the wire" step. Used both by
  /// `onSendMessage` (idle-bypass path), by the stack auto-drain hook,
  /// and by the Steer button (which passes `handlingMode = "steer"`).
  /// Marks the identity as busy optimistically so a Steer click that
  /// races with the wire response doesn't accidentally bypass the
  /// stack on the very next Send.
  async function submitMessageNow(
    panelId: string,
    target: MetaDockTarget,
    text: string,
    handlingMode: "queue" | "steer",
    attachments: File[] = [],
    pendingAttempt?: PendingItem,
    dispatchController = sendControllerRef.current,
  ): Promise<boolean> {
    if (target.kind !== "agent-chat") return false;
    if (!lifetimeRef.current.active || consoleReadOnlyRef.current || dispatchController !== sendControllerRef.current) return false;
    const panelKey = buildPanelConversationKey(panelId, target);
    const identity = target.identity || target.memberId;
    const attemptScope = sendScopeRef.current;
    const envelope: ConsoleFrozenSendEnvelope | undefined = pendingAttempt?.envelopeJson ? JSON.parse(pendingAttempt.envelopeJson) : undefined;

    const idempotencyKey = envelope?.idempotency_key ?? createIdempotencyKey();
    const content = envelope?.content ?? text;
    const optimisticObjectUrls = attachments.map((file) =>
      URL.createObjectURL(file),
    );
    const userEntry = createUserEntry(
      text,
      attachments.map((file, index) => ({
        src: optimisticObjectUrls[index] || "",
        mediaType: file.type || "application/octet-stream",
        alt: file.name,
      })),
    );
    setSendingPanels((c) => new Set(c).add(panelKey));
    const log = getOrCreateLog(identity);
    optimisticUserByPanelKeyRef.current[panelKey] = {
      interactionId: "",
      entry: userEntry,
      sentAtMs: Date.now(),
      objectUrls: optimisticObjectUrls,
      pending: { idempotencyKey, text: !attachments.length && typeof content === "string" ? content.trim() : undefined },
    };
    // Use commitPanelPhase (not bare phaseRef assignment) so the
    // value/since bookkeeping is consistent with what
    // `updatePanelPhaseFromFrame` reads — otherwise the next text_delta's
    // "elapsedMs since waiting" check is computed against `since=0`,
    // which we want anyway, but `currentPhase` would read undefined.
    commitPhaseForIdentity(identity, "waiting");
    identityBusyRef.current[identity] = true;
    // The saved attempt lives in this namespace even if the scope or the
    // console lifetime ends before the request settles.
    const attemptNamespace = persistentSendScopeRef.current;
    // Panels say "You asked" only for sends this console made.
    rememberOwnSend(idempotencyKey);
    const optimisticTopologyFrameId = `optimistic-topology:${identity}:${Date.now()}`;
    commitLiveFrames([{
      id: optimisticTopologyFrameId,
      event: "interaction_started",
      identity,
      interactionId: "",
      timestampMs: Date.now(),
      data: {
        origin: `console:${panelId}`,
        idempotency_key: idempotencyKey,
        handling_mode: handlingMode,
      },
    }, ...liveFramesRef.current].slice(0, 300));
    forceRender();

    try {
      const workbenchTarget = migrateConsoleWorkbenchTarget(target);
      if (!workbenchTarget) {
        throw new Error("console send requires an identity-addressed target");
      }
      const result = (await dispatchController.commands.sendMessage(
        workbenchTarget,
        {
          content,
          origin: envelope?.origin ?? `console:${panelId}`,
          idempotencyKey,
          handlingMode: envelope?.handling_mode ?? handlingMode,
          attachments,
        },
      )).accepted.value;
      if (!result.interaction_id?.trim() || !result.identity?.trim()) throw new Error("Server response did not prove acceptance for this destination.");
      if (!lifetimeRef.current.active || attemptScope !== sendScopeRef.current || dispatchController !== sendControllerRef.current) {
        // The receipt is still proof for the saved attempt it answers:
        // settle it in its own namespace so no later view shows it pending.
        if (pendingAttempt && attemptNamespace) {
          await settleDetachedConsoleSendAttempt(attemptNamespace, identity, pendingAttempt.id, (item) =>
            finishConsoleSendAttempt(item, { state: "accepted", interactionId: result.interaction_id, inputFrameId: result.input_frame_id }), true);
        }
        return false;
      }
      if (pendingAttempt) {
        // Save acceptance before removing the row; if storage fails, retain the attempt.
        if (await setPendingStack(identity, (previous) => previous.map((item) => item.id === pendingAttempt.id ? finishConsoleSendAttempt(item, { state: "accepted", interactionId: result.interaction_id, inputFrameId: result.input_frame_id }) : item))) {
          await setPendingStack(identity, (previous) => previous.filter((item) => item.id !== pendingAttempt.id));
        }
      }
      if (result.input_frame_id) setSubmittedFrames((current) => ({ ...current, [scopedDraftKey(panelKey)]: result.input_frame_id! }));
      const optimisticUser = optimisticUserByPanelKeyRef.current[panelKey];
      if (optimisticUser) {
        optimisticUser.interactionId = result.interaction_id;
        // The interaction_started frame may have arrived between
        // the send and the RPC response — reconcile retroactively.
        const matched = log.events.some(
          (f) =>
            (f.event === "interaction_started" ||
              f.event === "user_input" ||
              f.event === "run_started") &&
            f.interactionId === result.interaction_id,
        );
        if (matched) {
          optimisticUser.objectUrls?.forEach((url) =>
            URL.revokeObjectURL(url),
          );
          delete optimisticUserByPanelKeyRef.current[panelKey];
        }
      }
      if (!pendingStorageErrorRef.current[identity]) setActionError("");
      return true;
    } catch (submitError) {
      const failure: ConsoleSendFailure = submitError instanceof ConsoleCapabilityUnavailableError
        ? { state: "definitely-rejected", kind: "capability_unavailable", message: `${errorMessage(submitError)}. Nothing was sent.` }
        : classifyConsoleSendFailure(submitError);
      // The console lifetime ended (a transport or base-URL change remounts
      // it) or another principal's scope now owns the view: neither may
      // touch the current view's rows. The saved attempt still belongs to
      // its own namespace, so settle it there with the typed failure rather
      // than leaving it "Awaiting acceptance" behind a dead request.
      // Remove this send's optimistic marks only while it owns the active
      // view. A failed send does not finish an existing owner interaction;
      // derive busy state and phase from the current owner events, including
      // any terminal that arrived while this request was in flight.
      if (lifetimeRef.current.active && attemptScope === sendScopeRef.current
          && dispatchController === sendControllerRef.current) {
        optimisticUserByPanelKeyRef.current[panelKey]?.objectUrls?.forEach(
          (url) => URL.revokeObjectURL(url),
        );
        delete optimisticUserByPanelKeyRef.current[panelKey];
        commitLiveFrames(liveFramesRef.current.filter((frame) => frame.id !== optimisticTopologyFrameId));
        recomputeBusyStateFromLog(identity);
        recomputePhaseForIdentity(identity);
      }
      if (!lifetimeRef.current.active || attemptScope !== sendScopeRef.current) {
        if (pendingAttempt && attemptNamespace) {
          await settleDetachedConsoleSendAttempt(attemptNamespace, identity, pendingAttempt.id, (item) =>
            finishConsoleSendAttempt(item, { state: failure.state, error: failure.message, kind: failure.kind }), false);
        }
        if (lifetimeRef.current.active) forceRender();
        return false;
      }
      if (pendingAttempt) {
        // The saved row owns recovery instructions. Persistence failures retain
        // their own banner instead of being overwritten by the transport error.
        await setPendingStack(identity, (previous) => previous.map((item) => item.id === pendingAttempt.id ? finishConsoleSendAttempt(item, { state: failure.state, error: failure.message, kind: failure.kind }) : item));
      } else {
        // Attachment sends are not queued rows: the composer keeps the text
        // and files, and the banner names the typed reason.
        setActionError(failure.message);
      }
      forceRender();
      return false;
    } finally {
      if (lifetimeRef.current.active && attemptScope === sendScopeRef.current) setSendingPanels((c) => {
        const n = new Set(c);
        n.delete(panelKey);
        return n;
      });
    }
  }

  async function onSendMessage(
    panelId: string,
    target: MetaDockTarget | null,
    attachments: File[] = [],
    composerText?: string,
  ): Promise<boolean> {
    if (!target || target.kind !== "agent-chat") return false;
    if (!lifetimeRef.current.active || consoleReadOnly) return false;
    const panelKey = buildPanelConversationKey(panelId, target);
    const identity = target.identity || target.memberId;
    // The pane owns the live composer value and hands it over at submit;
    // the persisted copy is only a fallback for callers without one.
    const draftKey = scopedDraftKey(panelKey);
    const rawDraft = composerText ?? (draftByKey[draftKey] || "");
    const text = rawDraft;
    if (!text.trim() && attachments.length === 0) return false;

    const stack = getPendingStack(identity);
    const visiblePhase =
      phaseValueByKey.current[panelKey] ?? phaseRef.current[panelKey] ?? null;
    const agentPhase =
      agentsRef.current.find((candidate) =>
        [candidate.identity, candidate.member_id, candidate.agent_id].includes(
          identity,
        ),
      )?.response_phase ?? null;
    const shouldQueue =
      isIdentityBusy(identity) ||
      visiblePhase !== null ||
      agentPhase !== null ||
      stack.length > 0;

    const contexts = contextDrafts[draftKey] ?? storedComposerDraft(identity, panelKey).contexts;
    const submittedScope = sendScopeRef.current;
    const submittedController = sendControllerRef.current;
    const clearSubmittedContexts = () => {
      if (!lifetimeRef.current.active || submittedScope !== sendScopeRef.current || submittedController !== sendControllerRef.current) return;
      // ChatPane owns the live text, including edits made while this send
      // waited for storage or the network. Remove only the submitted quotes.
      const latest = storedComposerDraft(identity, panelKey);
      const submittedIds = new Set(contexts.map((context) => context.id));
      const remaining = latest.contexts.filter((context) => !submittedIds.has(context.id));
      setContextDrafts((current) => ({ ...current, [draftKey]: remaining }));
      persistComposerDraft(identity, panelKey, latest.text, remaining);
    };
    if (attachments.length > 0) {
      if (contexts.length) {
        setActionError("Send quoted context separately from file attachments.");
        return false;
      }
      const sent = await submitMessageNow(panelId, target, text, "queue", attachments);
      if (sent) clearSubmittedContexts();
      return sent;
    }
    let item: PendingItem;
    try {
      item = createConsoleSendAttempt({
        id: `pmsg-${createIdempotencyKey()}`, scope: sendScopeRef.current,
        destination: identity, origin: `console:${panelId}`, idempotencyKey: createIdempotencyKey(),
        text, contexts, now: Date.now(),
      });
    } catch (error) {
      setActionError(errorMessage(error));
      return false;
    }
    // A row sent right away stays out of the pending stack while its send is
    // in flight (PendingStack's ACCEPTANCE_NOTICE_GRACE_MS); name it before
    // the saved draft first renders.
    if (!shouldQueue) directSendIdsRef.current.add(item.id);
    if (!await setPendingStack(identity, (previous) => [...previous, item])) {
      directSendIdsRef.current.delete(item.id);
      return false;
    }
    if (!lifetimeRef.current.active || submittedScope !== sendScopeRef.current || submittedController !== sendControllerRef.current) {
      directSendIdsRef.current.delete(item.id);
      return false;
    }
    clearSubmittedContexts();
    if (!shouldQueue) {
      void dispatchPendingAttempt(identity, item.id, "queue").finally(() => directSendIdsRef.current.delete(item.id));
    }
    // This acknowledges local persistence only. submittedRowId is set on server acceptance.
    return true;
  }

  // Drafts are dispatched only after persisting their frozen attempt.
  const reducedMotion =
    typeof window !== "undefined"
      ? (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ??
        false)
      : false;
  const directSendIdsRef = React.useRef(new Set<string>());
  const pendingDrainOwnerRef = React.useRef(
    `tab-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
  );

  function findChatTargetFor(
    identity: string,
  ): { panelId: string; target: MetaDockTarget } | null {
    // This is also called from the long-lived SSE subscription closure via
    // maybeDrainHead(); read the dock ref so pending queue auto-drain sees
    // panels opened after the first render.
    for (const panel of dockRef.current.viewState.panels) {
      const t = panel.target as MetaDockTarget | null;
      if (!t || t.kind !== "agent-chat") continue;
      if ((t.identity || t.memberId) === identity) {
        return { panelId: panel.id, target: t };
      }
    }
    return null;
  }

  async function dispatchPendingAttempt(identity: string, id: string, handlingMode: "queue" | "steer", resend = false) {
    const generation = lifetimeRef.current.generation;
    const scope = sendScopeRef.current;
    const namespace = persistentSendScopeRef.current;
    const dispatchController = sendControllerRef.current;
    const freeze = (): { attempting: PendingItem; target: { panelId: string; target: MetaDockTarget } } | null => {
      if (!lifetimeRef.current.active || generation !== lifetimeRef.current.generation || scope !== sendScopeRef.current || dispatchController !== sendControllerRef.current || consoleReadOnlyRef.current) return null;
      // A person may have started editing while the drain was reading
      // the caller or waiting for the storage lock. Check the local UI
      // before loading the durable copy, which has no editor state.
      if (handlingMode === "queue" && !resend && (
        pendingQuoteEditsRef.current.has(`${scope}:${id}`) ||
        getPendingStack(identity).some(item => item.id === id && item.editing)
      )) return null;
      if (namespace) pendingStackRef.current[identity] = loadPendingStack(identity);
      const item = getPendingStack(identity).find((candidate) => candidate.id === id);
      const target = findChatTargetFor(identity);
      const resendable = resend && (item?.state === "definitely-rejected" || (item?.state === "outcome-unknown" && resendUncertainRef.current));
      if (!item || (item.state !== "draft" && !resendable) || item.scope !== scope || !target) return null;
      let attempting: PendingItem;
      try {
        attempting = { ...beginConsoleSendAttempt(item, { owner: pendingDrainOwnerRef.current, now: Date.now(), handlingMode, resend }), checkResult: undefined };
      } catch (error) { setActionError(errorMessage(error)); return null; }
      if (!commitPendingStack(identity, (previous) => previous.map((candidate) => candidate.id === id ? attempting : candidate))) return null;
      return { attempting, target };
    };
    const frozen = namespace ? await withConsoleSendStorageLock(consoleSendStorageKey(namespace, identity), freeze)
      .catch((error) => { setActionError(errorMessage(error)); return null; }) : freeze();
    if (frozen && lifetimeRef.current.active && generation === lifetimeRef.current.generation && scope === sendScopeRef.current && dispatchController === sendControllerRef.current) {
      await submitMessageNow(frozen.target.panelId, frozen.target.target, frozen.attempting.text, handlingMode, [], frozen.attempting, dispatchController);
    }
  }

  function onStackSteer(identity: string, id: string) {
    if (!consoleReadOnlyRef.current) void dispatchPendingAttempt(identity, id, "steer");
  }

  function pendingRowNames(identity: string, destination: string) {
    const agent = agentsRef.current.find((candidate) => [candidate.identity, candidate.member_id, candidate.agent_id].includes(destination))
      ?? agentsRef.current.find((candidate) => [candidate.identity, candidate.member_id, candidate.agent_id].includes(identity));
    const host = experience?.console_config?.brand?.label?.trim();
    return { agent: agent ? agentDisplayTitle(agent) : agentDisplayName(destination, agentDirectory) || destination, host: host || undefined };
  }
  function setPendingCheck(identity: string, id: string, view: PendingCheckView | null) {
    setPendingChecks((current) => {
      const rows = { ...(current[identity] ?? {}) };
      if (view) rows[id] = view; else delete rows[id];
      return { ...current, [identity]: rows };
    });
  }

  /// Explicit Check: look for this exact message in the owner's recent
  /// timeline. Every path ends visibly: found clears the row with a
  /// "Delivered at" notice; not found and failures land on the row as plain
  /// text and leave its state (and saved message) unchanged. A row that was
  /// discarded or whose console scope changed is gone, so nothing is left to
  /// answer on.
  async function onStackReconcile(identity: string, id: string) {
    const scope = sendScopeRef.current;
    const generation = lifetimeRef.current.generation;
    const controller = sendControllerRef.current;
    const active = () => lifetimeRef.current.active && generation === lifetimeRef.current.generation
      && scope === sendScopeRef.current && controller === sendControllerRef.current;
    const original = getPendingStack(identity).find((candidate) => candidate.id === id);
    if (!original) return;
    const names = pendingRowNames(identity, original.destination);
    const answer = (text: string) => { if (active()) setPendingCheck(identity, id, { phase: "result", text }); };
    if (!original.envelopeJson) { answer("Couldn't check: this message was never sent."); return; }
    setPendingCheck(identity, id, { phase: "checking" });
    let page: ConsoleTimelinePage;
    let canonicalIdentity: string;
    try {
      const inspection = await inspectIdentityViaHeadless(original.destination);
      if (!active()) return;
      const record = inspection && typeof inspection === "object" ? inspection as Record<string, unknown> : null;
      const owner = record?.identity && typeof record.identity === "object"
        ? record.identity as Record<string, unknown> : record;
      if (typeof owner?.identity !== "string" || !owner.identity.trim()) {
        answer(`Couldn't check: ${names.agent} couldn't be found.`);
        return;
      }
      canonicalIdentity = owner.identity;
      // The inspection supplies the alias correspondence. Timeline stores
      // filter exact canonical identities; querying the alias cannot find it.
      // Defer both the log merge and its cursor until this check still owns
      // the current scope and saved attempt when the query returns.
      page = (await consoleController.timeline.query({ identity: canonicalIdentity, mode: "recent", limit: 200 })).value;
    } catch (error) {
      answer(describeConsoleCheckFailure(error, names));
      return;
    }
    if (!active()) return;
    const item = getPendingStack(identity).find((candidate) => candidate.id === id);
    if (!item) return;
    if (item.envelopeJson !== original.envelopeJson) { answer("This message changed while it was being checked. Check again."); return; }
    const resolution = { requestedIdentity: original.destination, canonicalIdentity };
    // The latest page can omit an older receipt already loaded from the
    // authorized stream or history. Search only the freshly resolved owner's
    // merged log, after its current query succeeded and the scope stayed live.
    const frames = [...page.frames, ...(identityLogRef.current[canonicalIdentity]?.events ?? [])];
    const receipt = frames.find((frame) => reconcileConsoleSendReceipt(item, frame, resolution));
    const accepted = receipt ? reconcileConsoleSendReceipt(item, receipt, resolution) : null;
    const logChanged = reconcileServerLog(canonicalIdentity, page.frames, page.available);
    const metadataChanged = noteIdentityTimelinePage(canonicalIdentity, page, { mode: "recent" });
    if (logChanged || metadataChanged) forceRender();
    if (!accepted) { answer(consoleCheckNotFound(names)); return; }
    const delivered = consoleCheckDelivered((receipt as { timestampMs?: number }).timestampMs);
    if (await setPendingStack(identity, (previous) => previous.map((candidate) => candidate.id === id ? finishConsoleSendAttempt(candidate, { state: "accepted", ...accepted.accepted! }) : candidate))
      && await setPendingStack(identity, (previous) => previous.filter((candidate) => candidate.id !== id))) {
      if (!active()) return;
      setPendingCheck(identity, id, null);
      setDeliveredNotices((current) => ({ ...current, [identity]: [...(current[identity] ?? []).filter((notice) => notice.id !== id), { id, text: delivered }] }));
      return;
    }
    answer(`${delivered} The saved copy couldn't be removed; discard it.`);
  }
  function updatePendingContexts(identity: string, id: string, update: (contexts: ConsoleContextRecord[]) => ConsoleContextRecord[]) {
    setPendingStack(identity, (previous) => previous.map((item) => item.id === id && item.state === "draft" ? { ...item, contexts: update(item.contexts) } : item));
  }
  function holdQuoteEdit(id: string) {
    const scope = sendScopeRef.current;
    const key = `${scope}:${id}`;
    pendingQuoteEditsRef.current.add(key);
    return () => {
      pendingQuoteEditsRef.current.delete(key);
      // The editor closes after the edit has been committed or cancelled.
      // Let the usual effect re-evaluate the head, including any new work.
      if (lifetimeRef.current.active && scope === sendScopeRef.current) forceRender();
    };
  }
  async function editPendingContext(identity: string, id: string, contextId: string, quote: string) {
    const saved = await setPendingStack(identity, (previous) => {
      const item = previous.find(candidate => candidate.id === id);
      if (!item || item.state !== "draft" || item.envelopeJson) throw new Error("This message is no longer an editable queued draft.");
      const contexts = editConsoleContextQuote(item.contexts, contextId, quote);
      return previous.map(candidate => candidate.id === id ? { ...candidate, contexts } : candidate);
    });
    if (!saved) throw new Error("The quote edit was not saved. Keep this draft and try again.");
  }
  function reorderContexts(contexts: ConsoleContextRecord[], id: string, direction: "up" | "down") {
    const index = contexts.findIndex((record) => record.id === id);
    const to = index + (direction === "up" ? -1 : 1);
    if (index < 0 || to < 0 || to >= contexts.length) return contexts;
    const next = contexts.slice();
    [next[index], next[to]] = [next[to], next[index]];
    return next;
  }
  function onStackTrash(identity: string, id: string) {
    // Explicit discard is permitted even when acceptance is unknown.
    setPendingStack(identity, (previous) => previous.filter((item) => item.id !== id));
  }
  function onStackEdit(identity: string, id: string) {
    setPendingStack(identity, (previous) => previous.map((item) => ({ ...item, editing: item.id === id && item.state === "draft" })));
  }
  function onStackCommitEdit(identity: string, id: string, text: string) {
    if (!text.trim()) return;
    setPendingStack(identity, (previous) => previous.map((item) => item.id === id && item.state === "draft" ? { ...item, text, editing: false } : item));
  }
  function onStackCancelEdit(identity: string, id: string) {
    setPendingStack(identity, (previous) => previous.map((item) => item.id === id ? { ...item, editing: false } : item));
  }
  function onStackReorder(identity: string, dragId: string, dropId: string, where: "above" | "below") {
    setPendingStack(identity, (previous) => {
      const from = previous.findIndex((item) => item.id === dragId && item.state === "draft");
      if (from < 0 || !previous.some((item) => item.id === dropId)) return previous;
      const next = previous.slice();
      const [item] = next.splice(from, 1);
      next.splice(next.findIndex((item) => item.id === dropId) + (where === "below" ? 1 : 0), 0, item);
      return next;
    });
  }
  function onStackClearAll(identity: string, reviewed: readonly PendingItem[]) {
    setPendingStack(identity, current => removeReviewedMessages(current, reviewed));
  }
  function onStackToggleExpand(identity: string, id: string) {
    setPendingStack(identity, (previous) => previous.map((item) => item.id === id ? { ...item, expanded: !item.expanded } : item));
  }
  React.useEffect(() => {
    // Resume persisted drafts after the authoritative initial history settles,
    // including when a terminal arrived before acceptance removed the prior head.
    for (const identity of Object.keys(pendingStackRef.current)) {
      if (!pendingStackRef.current[identity]?.length || getOrCreateLog(identity).hasServerLog === null) continue;
      maybeDrainHead(identity);
    }
  });

  function maybeDrainHead(identity: string) {
    // Opening a conversation restores its saved queue. A worker becoming
    // idle in the background should neither read storage nor enroll its
    // empty queue in every subsequent render.
    const head = pendingStackRef.current[identity]?.[0];
    if (!head || consoleReadOnlyRef.current || isIdentityBusy(identity)) return;
    // The queue's own sending is the console's act, not the person's: a
    // message for an agent whose team is not loaded waits (the queue says
    // so) until the team is open.
    if (identityHeldBack(identity)) return;
    const ownerPhase = agentsRef.current.find((agent) => [agent.identity, agent.member_id, agent.agent_id].includes(identity))?.response_phase;
    if (ownerPhase) return;
    // An unknown/in-flight head blocks automatic progress until explicit reconciliation.
    if (head.state === "draft" && !head.editing) {
      const target = findChatTargetFor(identity);
      const key = `${sendScopeRef.current}:${head.id}`;
      if (pendingQuoteEditsRef.current.has(key)) return;
      if (!target) {
        if (!autoDrainRequestedRef.current.get(key)?.inFlight) autoDrainRequestedRef.current.delete(key);
        return;
      }
      const tokenFor = () => JSON.stringify([findChatTargetFor(identity)?.panelId ?? null, sendRetryEpochRef.current, Boolean(navigator.locks || globalThis.indexedDB), head.text, head.contexts]);
      const token = tokenFor();
      const previous = autoDrainRequestedRef.current.get(key);
      if (previous?.inFlight || previous?.token === token) return;
      const request = { inFlight: true, token };
      autoDrainRequestedRef.current.set(key, request);
      // Nobody pressed Send: read who this console acts as first. When this
      // browser's login changed, the experience names another scope and the
      // instance ends before anything is sent; a failed read sends nothing.
      const scope = sendScopeRef.current;
      let keptBack = false;
      void (async () => {
        try { await loadExperience(); } catch { return false; }
        if (!lifetimeRef.current.active || scope !== sendScopeRef.current) return false;
        // No caller known yet (the whoami read failed or has not answered):
        // the message stays queued, and the drain runs again once a read
        // binds the caller (adoptCaller).
        if (!instanceCaller.known()) {
          keptBack = true;
          return false;
        }
        return dispatchPendingAttempt(identity, head.id, "queue");
      })().finally(() => {
        if (autoDrainRequestedRef.current.get(key) !== request) return;
        const current = getPendingStack(identity).find((item) => item.id === head.id);
        if (keptBack && instanceCaller.known()) {
          // The caller was bound while this drain stood back: try again now.
          autoDrainRequestedRef.current.delete(key);
          maybeDrainHead(identity);
        } else if (current?.state === "draft" && !current.editing && !pendingQuoteEditsRef.current.has(key)) {
          autoDrainRequestedRef.current.set(key, { inFlight: false, token: tokenFor() });
        } else autoDrainRequestedRef.current.delete(key);
      });
    }
  }

  async function importLegacyPending(identity: string) {
    const namespace = persistentSendScopeRef.current;
    const hostOnlyNamespace = hostOnlyQueueNamespaceRef.current;
    const storage = browserLocalStorage();
    if (!namespace || !storage) return;
    try {
      if (consoleLegacyQueueImported(storage, namespace, identity)) return;
      const legacy = readLegacyConsoleQueue(storage, identity);
      const predecessor = readPredecessorConsoleQueue(storage, namespace, identity);
      if (predecessor.kind === "blocked") throw new Error(predecessor.reason);
      const hostOnly = hostOnlyNamespace ? loadConsoleSendAttempts(storage, hostOnlyNamespace, identity) : null;
      if (hostOnly?.kind === "blocked") throw new Error(hostOnly.reason);
      const imported = [...legacy.map((item) => createConsoleSendAttempt({
        id: `legacy:${item.id}`, scope: namespace, destination: identity, origin: "console:legacy-import",
        idempotencyKey: createIdempotencyKey(), text: item.text, now: item.addedAt,
      })), ...predecessor.attempts,
      // The same messages, now kept in this user's scope.
      ...(hostOnly?.attempts ?? []).map((attempt) => ({ ...attempt, scope: namespace }))];
      const saved = await setPendingStack(identity, (previous) => [...previous, ...imported.filter((item) => !previous.some((old) => old.id === item.id))], true);
      // Imported once: the older copies go, so no other user of this browser
      // is offered them. A queue that could not be saved keeps them.
      if (saved) await removeOlderConsoleQueues(storage, namespace, identity, hostOnlyNamespace);
    } catch (error) { setActionError(errorMessage(error)); }
  }

  // =========================================================================
  // LIFECYCLE ACTIONS
  // =========================================================================

  async function checkRetirement(notice: RetirementNotice) {
    if (notice.kind === "cleanup_warning") return;
    const checking = { ...notice, observation: null };
    setRetirement(checking);
    // Refresh the roster independently. Only inspect the original member,
    // even if its row has disappeared or the team has gone to sleep.
    const { identity, door } = notice;
    const currentDoor = memberDoorForRequest(identity);
    const result = currentDoor.mobId === door.mobId && currentDoor.identity === door.identity
      ? inspectIdentityViaHeadless(identity, AUTOMATIC).catch(() => null)
      : null;
    void loadExperience().catch(() => {});
    const observation = retirementObservation(await result, identity);
    // A delayed read cannot restore a dismissed notice or replace a newer one.
    setRetirement(current => current === checking ? { ...checking, observation } : current);
  }

  // Both Retire and Close side chat wait for a successful command response
  // before navigating away. Checking an uncertain outcome only issues reads.
  async function retireIdentity(identity: string): Promise<boolean> {
    const door = memberDoorForRequest(identity);
    try {
      const result = await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES.retireIdentity,
        identityWorkbenchTarget(identity, "chat"),
        { identity },
      );
      setActionError("");
      setRetirement(retirementCleanupWarning(result, identity));
      return true;
    } catch (error) {
      const outcome = retirementFailure(error, identity, door);
      if (outcome && typeof outcome !== "string") {
        setActionError("");
        void checkRetirement(outcome);
      } else {
        setRetirement(null);
        setActionError(typeof outcome === "string" ? outcome : errorMessage(error));
      }
      return false;
    }
  }

  async function onLifecycleAction(
    identity: string,
    method: "meta/retire" | "meta/respawn" | "meta/reset",
  ) {
    if (consoleReadOnly) return;
    if (method === "meta/retire") {
      if (!await retireIdentity(identity)) return;
    } else {
      const command = method === "meta/respawn" ? CONSOLE_COMMAND_NAMES.respawnIdentity : CONSOLE_COMMAND_NAMES.resetIdentity;
      try {
        await executeHeadlessCommand(command, identityWorkbenchTarget(identity, "chat"), { identity });
        setActionError("");
      } catch (error) {
        setActionError(errorMessage(error));
        return;
      }
    }
    const nextAgents = await loadExperience().catch(() => null);
    if (!nextAgents || method !== "meta/retire") return;
    if (
      nextAgents.some(
        (agent) => agent.identity === identity || agent.member_id === identity,
      )
    )
      return;
    const fallback =
      nextAgents.find(
        (agent) => agent.addressable || agent.affordances?.can_send_message,
      ) || nextAgents[0];
    if (fallback) {
      openAgentChat(fallback, "replace_focused");
    } else {
      dock.openTarget(buildControlTarget("roster"), "replace_focused");
    }
  }

  async function onStopRun(identity: string, runId: string) {
    if (consoleReadOnly) return;
    try {
      const result = await executeHeadlessCommand(
        CONSOLE_COMMAND_NAMES.stopMemberRun,
        identityWorkbenchTarget(identity, "chat"),
        { member_id: identity, run_id: runId, reason: "Stopped from the console" },
      );
      const notice = describeRunStopReceipt(parseRunStopResult(result));
      setRunStopNotices((current) => ({ ...current, [identity]: notice }));
      setActionError("");
    } catch (stopError) {
      setActionError(errorMessage(stopError));
    }
  }

  // =========================================================================
  // SIDE CHATS
  // =========================================================================

  /// Fork the conversation in `panelId` into a side chat and open it beside
  /// the source. The source agent's session, transcript and queued work stay
  /// as they are; the side chat is a new member that starts from them.
  async function onForkSideChat(panelId: string, source: ConsoleAgent) {
    if (consoleReadOnly || forkingPanels.has(panelId)) return;
    const sourceMemberId = sideChatSourceMemberId(source);
    const alias = sideChatAlias(sourceMemberId, createConsoleId("side").slice(-8));
    setForkingPanels((current) => new Set(current).add(panelId));
    try {
      const result = parseSideChatForkResult(
        await executeHeadlessCommand(
          CONSOLE_COMMAND_NAMES.forkMember,
          identityWorkbenchTarget(sourceMemberId, "chat"),
          { source_member_id: sourceMemberId, agent_identity: alias },
        ),
      );
      setActionError("");
      const notice = inactiveInstructionNotice(result.instructions);
      if (notice) {
        setSideChatNotices((current) => ({ ...current, [result.agentIdentity]: notice }));
      }
      let sideChat: ConsoleAgent | null = null;
      for (let attempt = 0; attempt < SIDE_CHAT_LIST_ATTEMPTS && !sideChat; attempt += 1) {
        if (attempt > 0) {
          await new Promise<void>((resolve) => window.setTimeout(resolve, SIDE_CHAT_LIST_RETRY_MS));
        }
        sideChat = findSideChatAgent(await loadExperience(), result.agentIdentity);
      }
      if (!sideChat) {
        setActionError(`${result.displayName} was created and appears in the sidebar once the console lists it.`);
        return;
      }
      // Split the source's pane: the side chat opens beside the conversation
      // it branched from.
      dock.focusPanel(panelId);
      openAgentChat(sideChat, "split_right");
    } catch (forkError) {
      setActionError(sideChatForkErrorMessage(forkError));
    } finally {
      setForkingPanels((current) => {
        const next = new Set(current);
        next.delete(panelId);
        return next;
      });
    }
  }

  /// Close a side chat: retire its member and close its pane. The source
  /// agent is not touched.
  async function onCloseSideChat(panelId: string, identity: string) {
    if (consoleReadOnly || !await retireIdentity(identity)) return;
    dock.closePanel(panelId);
    setSideChatNotices((current) => {
      if (!(identity in current)) return current;
      const next = { ...current };
      delete next[identity];
      return next;
    });
    await loadExperience().catch(() => []);
  }

  async function onGatingDecision(
    pendingId: string,
    decision: "approve" | "reject" | "escalate",
  ) {
    await approvalResourceRef.current?.decide(pendingId, decision);
    if (dock.viewState.panels.some(panel => panel.target?.kind === "gating" || panel.target?.kind === "gates")) {
      await refreshPanelData().catch(() => {});
    }
  }

  function upsertTopologyOperation(receipt: TopologyOperationReceipt) {
    setTopologyOperations((current) => mergeTopologyOperationReceipt(current, receipt));
  }

  function executeTopologyRpc(
    operation: ConsoleTopologyRpcOperation,
    params: Record<string, unknown>,
  ): Promise<unknown> {
    if (accessScope !== accessScopeRef.current) return Promise.reject(new Error("The runtime changed."));
    const command = operation === "plan"
      ? CONSOLE_COMMAND_NAMES.topologyPlan
      : operation === "apply"
        ? CONSOLE_COMMAND_NAMES.topologyApply
        : CONSOLE_COMMAND_NAMES.topologyOperationGet;
    return executeHeadlessCommand(command, controlWorkbenchTarget("topology"), params);
  }

  async function refreshTopologySurfaces() {
    // The roster and passive map come from experience, even on gateways
    // without topology/query. A poll begun before the click or mutation
    // may still include a departed agent. Read again once that poll ends.
    const readRoster = async () => {
      await experienceLoadInFlightRef.current?.catch(() => {});
      if (accessScope !== accessScopeRef.current) return;
      try {
        await loadExperience();
      } catch (error) {
        if (accessScope === accessScopeRef.current) {
          setTopologyRosterFailure(current => current ?? {
            error: errorMessage(error), updatedAtMs: topologyRelations.updatedAtMs,
          });
        }
        throw error;
      }
    };
    // Keep Refresh busy until both reads settle, even if one fails first.
    const results = await Promise.allSettled([refreshTopologyData(), readRoster()]);
    for (const result of results) if (result.status === "rejected") throw result.reason;
  }

  async function onTopologyMutation(intent: TopologyMutationIntent) {
    const idempotencyKey = createConsoleId("topology");
    const request = createConsoleTopologyMutationRequest(intent, idempotencyKey);
    const pending = pendingTopologyReceipt(request.intent, request.idempotencyKey);
    upsertTopologyOperation(pending);
    setActionError("");
    const attempt = await executeConsoleTopologyMutation(request, executeTopologyRpc);
    if (accessScope !== accessScopeRef.current) return;
    upsertTopologyOperation(attempt.receipt);
    setActionError(attempt.error || "");
    try {
      await refreshTopologySurfaces();
    } catch (refreshError) {
      if (!attempt.error && accessScope === accessScopeRef.current) setActionError(errorMessage(refreshError));
    }
  }

  async function onRetryTopologyOperation(receipt: TopologyOperationReceipt) {
    if (receipt.retryMode === "revision_rebase") {
      if (!receipt.edge || !normalizedTopology) {
        setActionError("Refresh topology before rebasing this operation.");
        return;
      }
      const rebased = topologyMutationIntent(
        normalizedTopology.management,
        receipt.action,
        receipt.edge,
        "host_action",
      );
      if (!rebased) {
        setActionError("Meta no longer permits this topology change.");
        return;
      }
      await onTopologyMutation({
        ...rebased,
        reason: receipt.request?.reason || rebased.reason,
      });
      return;
    }
    const attempt = await resolveAmbiguousConsoleTopologyMutation(receipt, executeTopologyRpc);
    if (accessScope !== accessScopeRef.current) return;
    upsertTopologyOperation(attempt.receipt);
    setActionError(attempt.error || "");
    try {
      await refreshTopologySurfaces();
    } catch (refreshError) {
      if (!attempt.error && accessScope === accessScopeRef.current) setActionError(errorMessage(refreshError));
    }
  }

  // Application extension state stays scoped to this console authority.
  const panelState = useConsolePanels(suppliedPanels, experience?.console_config?.panel_modules, baseUrl);
  const customPanels = panelState.panels;
  const panelDockRef = React.useRef(dock.openTarget);
  panelDockRef.current = dock.openTarget;
  const panelSelectionRef = React.useRef<string | null>(null);
  if (dock.focusedTarget?.kind === "agent-chat" && panelVisibleIdentities.includes(dock.focusedTarget.identity)) {
    panelSelectionRef.current = dock.focusedTarget.identity;
  } else if (panelSelectionRef.current && !panelVisibleIdentities.includes(panelSelectionRef.current)) {
    panelSelectionRef.current = null;
  }
  const selectedPanelIdentity = panelSelectionRef.current;
  const panelSelection = React.useMemo(() => selectedPanelIdentity
    ? { scopeKey: sendScope, identity: selectedPanelIdentity } : null, [sendScope, selectedPanelIdentity]);
  const panelAuthority = React.useMemo(() => ({ key: sendScope, runtimeId: experience?.runtime_id }), [sendScope, experience?.runtime_id]);
  const panelLifetime = React.useMemo(() => ({ abort: new AbortController() }), [sendScope]);
  React.useLayoutEffect(() => {
    // React's development effect replay starts a fresh authority lifetime.
    if (panelLifetime.abort.signal.aborted) panelLifetime.abort = new AbortController();
    return () => panelLifetime.abort.abort();
  }, [panelLifetime]);
  const panelHostService = React.useMemo<ConsolePanelService>(() => {
    const service = panelService ?? createConsolePanelService(baseUrl, memberDoorForRequest);
    return (request, scope, signal) => bindConsolePanelService(service, panelLifetime.abort.signal)(request, scope, signal);
  }, [panelService, baseUrl, panelLifetime]);
  const openCustomPanel = React.useCallback<ConsolePanelContext["openPanel"]>((id, options) => {
    const panel = customPanels.find(panel => panel.id === id);
    if (!panel) return;
    const input = typeof options === "string" ? { intent: options } : options ?? {};
    const conversation = input.conversation === undefined ? panelSelection : input.conversation;
    if (conversation && (conversation.scopeKey !== sendScope || !panelVisibleIdentities.includes(conversation.identity))) throw new Error("Conversation is not visible in this console");
    panelDockRef.current(consoleCustomPanelTarget(panel, {
      ...input, scopeKey: sendScope, conversation,
    }), input.intent);
  }, [customPanels, panelSelection, panelVisibleIdentities, sendScope]);
  const panelContext = React.useMemo<ConsolePanelContext>(() => ({
    baseUrl, readOnly: consoleReadOnly, experience, openPanel: openCustomPanel,
    visibleIdentities: panelVisibleIdentities, authority: panelAuthority, selection: panelSelection, conversation: panelSelection,
    request: (request, signal, conversation = panelSelection) => {
      if (conversation && (conversation.scopeKey !== sendScope || !panelVisibleIdentities.includes(conversation.identity))) return Promise.reject(new Error("Conversation is not visible in this console"));
      return panelHostService(request, { authority: panelAuthority, conversation, readOnly: consoleReadOnlyRef.current }, signal);
    },
  }), [baseUrl, consoleReadOnly, experience, openCustomPanel, panelAuthority, panelSelection, panelHostService, panelVisibleIdentities, sendScope]);
  const panelProvider = React.useMemo(() => ({ panels: panelState.panels, context: panelContext }), [panelState.panels, panelContext]);
  const effectiveMcpAppsHost = React.useMemo(() => {
    if (mcpAppsHost) return mcpAppsHost;
    const sandboxProxyUrl = experience?.console_config?.mcp_apps_sandbox_url;
    if (!sandboxProxyUrl) return undefined;
    try {
      return createNativeMcpAppsHost({ baseUrl, sandboxProxyUrl, authority: sendScope,
        runtimeId: experience?.runtime_id, readOnly: consoleReadOnly,
        requestTimeoutMs: consoleFetchTimeoutMsRef.current,
        callerScope: callerForRequest, reportFailure: reportCallerFailure, memberDoor: memberDoorForRequest,
        memberHeldBack: memberHeldBackForRequest });
    } catch {
      // A missing or invalid isolated sandbox retains the ordinary transcript.
      return undefined;
    }
  }, [mcpAppsHost, baseUrl, experience?.console_config?.mcp_apps_sandbox_url, experience?.runtime_id, sendScope, consoleReadOnly, callerForRequest, reportCallerFailure, memberDoorForRequest, memberHeldBackForRequest]);

  // =========================================================================
  // WORKGRAPH OPERATOR ACTIONS (inline card + panel)
  // =========================================================================

  // Build the list only while an editor is open. The roster can stay
  // the same across a change to which team serves a member.
  const workGraphAssignees = React.useCallback(
    () => workPanelAssignees(agents, memberDoorForRequest),
    [agents, memberDoorForRequest, mobDoorsKey],
  );
  const canManageWorkGraph =
    experience?.workgraph?.can_manage === true && !consoleReadOnly;

  const runWorkGraphCommand = React.useCallback(
    async (
      command:
        | typeof CONSOLE_COMMAND_NAMES.workgraphClaim
        | typeof CONSOLE_COMMAND_NAMES.workgraphRelease
        | typeof CONSOLE_COMMAND_NAMES.workgraphUnblock
        | typeof CONSOLE_COMMAND_NAMES.workgraphClose
        | typeof CONSOLE_COMMAND_NAMES.workgraphGoalConfirm
        | typeof CONSOLE_COMMAND_NAMES.workgraphGoalRequestClose
        | typeof CONSOLE_COMMAND_NAMES.workgraphAttentionPause
        | typeof CONSOLE_COMMAND_NAMES.workgraphAttentionResume
        | typeof CONSOLE_COMMAND_NAMES.workgraphAttentionReassign,
      params: Record<string, unknown>,
      cardIdentity?: string,
    ) => {
      if (consoleReadOnlyRef.current) return;
      // Operator RPCs run outside any agent turn, so the server emits no
      // console frames for them. Echo the RPC outcome into the identity log
      // as a client-local synthetic frame: the inline card folds the fresh
      // item/binding revisions (or the failure note) immediately, so
      // consecutive card actions CAS against the updated state instead of
      // conflicting on a stale one.
      const echoResultToCard = (result?: unknown, failureMessage?: string) => {
        if (!cardIdentity) return;
        appendFrame(
          cardIdentity,
          buildWorkGraphOperatorResultFrame({
            method: consoleCommandMethod(command),
            params,
            ...(failureMessage !== undefined
              ? { errorMessage: failureMessage }
              : { result }),
            identity: cardIdentity,
          }),
        );
        forceRender();
      };
      try {
        // An action of a card is its chat's member's: it goes through that
        // member's door (or is refused there), never to another mob's work
        // graph, which can hold an item of the same id. The docked panel
        // names no card and acts on the graph it shows, the launch mob's
        // door's: its command is that door's, and is not sent when it names
        // an agent behind another door. The mark is the docked panel's own
        // statement of its door; the page's refusal of such an assignee and
        // the transport's rule for a work graph command that names no row
        // hold as well.
        const result = await executeHeadlessCommand(
          command,
          controlWorkbenchTarget("workgraph"),
          params,
          cardIdentity ? { about: cardIdentity } : { launchDoor: true },
        );
        setActionError("");
        echoResultToCard(result);
      } catch (err) {
        // CAS conflicts and grant gates land in the action-error banner and,
        // through the same synthetic frame, as a failure note on the card.
        const message = errorMessage(err);
        setActionError(message);
        echoResultToCard(undefined, message);
        // A -32042 conflict proves the revision the card folded is stale;
        // without a fresh sighting every next click would resend it forever.
        // Re-read the entity and fold the live state through the same echo
        // path (marked `refresh` so the failure flag survives): the NEXT
        // action CASes against the live revision. Best-effort — the banner
        // and failure note above already surfaced the conflict.
        if (cardIdentity && jsonRpcErrorCode(err) === WORKGRAPH_CONFLICT_CODE) {
          await rereadWorkGraphCard(params, cardIdentity);
        }
      }
      if (workGraphPanelDockedRef.current) {
        await refreshWorkGraphData().catch(() => {});
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, refreshWorkGraphData],
  );

  // Re-read the entity a WorkGraph action addressed (`id` or `binding_id`)
  // and fold its live state into the inline card through the operator echo
  // path, marked `refresh` so it sets no action outcome. Best-effort: the
  // caller has already said why the card is read again.
  async function rereadWorkGraphCard(params: Record<string, unknown>, cardIdentity: string) {
    const refresh = workGraphConflictRefreshRequest(params);
    if (!refresh) return;
    try {
      // Read from the work graph the card's action went to: its member's door.
      const fresh = await executeHeadlessCommand(
        refresh.command,
        controlWorkbenchTarget("workgraph"),
        refresh.params,
        { about: cardIdentity },
      );
      appendFrame(
        cardIdentity,
        buildWorkGraphOperatorResultFrame({
          method: consoleCommandMethod(refresh.command),
          params: refresh.params,
          result: fresh,
          identity: cardIdentity,
          refresh: true,
        }),
      );
      forceRender();
    } catch {
      // The card stays as it was; the reason is already visible.
    }
  }

  // A WorkGraph action whose card or panel row showed no revision sends
  // nothing: acting on the revision current at the click would apply it to
  // a state the viewer never saw. The console says so and reads the entity
  // again (the inline card, and the docked panel), so the next action names
  // a revision the viewer saw.
  const holdUnobservedWorkGraphAction = React.useCallback(
    async (entity: Record<string, unknown>, cardIdentity?: string) => {
      setActionError(WORKGRAPH_UNOBSERVED_REVISION_MESSAGE);
      if (cardIdentity) await rereadWorkGraphCard(entity, cardIdentity);
      if (workGraphPanelDockedRef.current) {
        await refreshWorkGraphData().catch(() => {});
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseUrl, refreshWorkGraphData],
  );

  // Operator handlers shared by the inline card and the docked panel.
  // `cardIdentity` scopes the synthetic result echo to that identity's chat
  // log; the panel passes none (it re-reads the snapshot instead). Each
  // action names the revision its card or row showed (`entity` names what
  // it addresses, for the re-read when it showed none).
  const makeWorkGraphOperatorHandlers = React.useCallback(
    (cardIdentity?: string) => {
      const dispatch = (
        revision: number | undefined,
        entity: Record<string, unknown>,
        send: (expectedRevision: number) => Promise<void>,
      ) => {
        void (revision === undefined
          ? holdUnobservedWorkGraphAction(entity, cardIdentity)
          : send(revision));
      };
      return {
        // The gateway owns a claim by the connection's caller, so the
        // request names no owner. A caller who can own nothing is offered
        // no claim, and only a signed-in person confirms a goal.
        onClaim: workGraphClaimant === undefined ? undefined : ({ itemId, revision, namespace }: { itemId: string; revision?: number; namespace?: string }) =>
          dispatch(
            revision,
            { id: itemId },
            (expectedRevision) =>
              runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphClaim, {
                id: itemId,
                ...(namespace ? { namespace } : {}),
                expected_revision: expectedRevision,
              }, cardIdentity),
          ),
        onClose: ({ itemId, revision }: { itemId: string; revision?: number }) =>
          dispatch(
            revision,
            { id: itemId },
            (expectedRevision) =>
              runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphClose, {
                id: itemId,
                expected_revision: expectedRevision,
              }, cardIdentity),
          ),
        onGoalConfirm: approvalsDecidable !== true ? undefined : ({ bindingId, revision }: { bindingId: string; revision?: number }) =>
          dispatch(
            revision,
            { binding_id: bindingId },
            (expectedRevision) =>
              runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphGoalConfirm, {
                binding_id: bindingId,
                expected_revision: expectedRevision,
              }, cardIdentity),
          ),
        onGoalRequestClose: ({ bindingId, revision }: { bindingId: string; revision?: number }) =>
          dispatch(
            revision,
            { binding_id: bindingId },
            (expectedRevision) =>
              runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphGoalRequestClose, {
                binding_id: bindingId,
                expected_revision: expectedRevision,
              }, cardIdentity),
          ),
        onAttentionPause: ({ bindingId, revision }: { bindingId: string; revision?: number }) =>
          dispatch(
            revision,
            { binding_id: bindingId },
            (expectedRevision) =>
              runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphAttentionPause, {
                binding_id: bindingId,
                expected_revision: expectedRevision,
              }, cardIdentity),
          ),
        onAttentionResume: ({ bindingId, revision }: { bindingId: string; revision?: number }) =>
          dispatch(
            revision,
            { binding_id: bindingId },
            (expectedRevision) =>
              runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphAttentionResume, {
                binding_id: bindingId,
                expected_revision: expectedRevision,
              }, cardIdentity),
          ),
        onAttentionReassign: ({ bindingId, revision, identity }: { bindingId: string; revision?: number; identity: string }) => {
          // The docked panel shows the work of the launch mob's door: a
          // work item is reassigned within that team, and an agent of
          // another team is refused here, before any request.
          if (!cardIdentity) {
            const launch = mobTreeRef.current.find((mob) => mob.mobId === consoleTransport.mobAddressing?.table.launchMobId);
            const refusal = workPanelReassignRefusal(
              identity,
              (rowKey) => consoleTransport.mobAddressing?.door(rowKey) ?? { mobId: null },
              launch ? mobFullName(launch) : "this console's first team",
            );
            if (refusal) {
              setActionError(refusal);
              return undefined;
            }
          }
          return dispatch(
            revision,
            { binding_id: bindingId },
            (expectedRevision) =>
              runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphAttentionReassign, {
                binding_id: bindingId,
                expected_revision: expectedRevision,
                target: { kind: "identity", identity },
              }, cardIdentity),
          );
        },
      };
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [runWorkGraphCommand, holdUnobservedWorkGraphAction, workGraphClaimant, approvalsDecidable],
  );

  // Inline-card affordances. The buttons need the manage grant (and a
  // console that is not read-only): without it the card renders none.
  // Reassign needs a typed-in target identity, so only the panel offers it.
  // Every viewer's card can read an item whole (`onReadItem`): a row that a
  // write's receipt or a list's short row moved holds no description, labels
  // or evidence of its revision, and its item is read when a person opens
  // the row's detail.
  const workGraphCardActions = React.useCallback(
    (cardIdentity: string): WorkGraphCardActions | undefined => {
      // A read through the card's member's door, folded as a re-read (it is
      // no action and sets no outcome). It is not made while that member's
      // mob is listed as not loaded: the row keeps saying that its text was
      // not read.
      const onReadItem = ({ itemId }: { itemId: string }) => {
        if (experience?.workgraph?.available !== true) return;
        if (consoleTransport.mobAddressing?.heldBack(cardIdentity) === true) return;
        void rereadWorkGraphCard({ id: itemId }, cardIdentity);
      };
      if (!canManageWorkGraph) return { onReadItem };
      const { onAttentionReassign: _panelOnly, ...cardHandlers } =
        makeWorkGraphOperatorHandlers(cardIdentity);
      return { ...cardHandlers, onReadItem };
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [canManageWorkGraph, makeWorkGraphOperatorHandlers, experience?.workgraph?.available],
  );
  // One handler bundle per identity for as long as the factory is stable:
  // MessageRow compares `workGraphActions` by reference, so a fresh bundle
  // per render would re-render every mounted row on every flush.
  const workGraphCardActionsByIdentity = React.useMemo(
    () => new Map<string, WorkGraphCardActions | undefined>(),
    [workGraphCardActions],
  );
  const workGraphCardActionsFor = (cardIdentity: string): WorkGraphCardActions | undefined => {
    if (!workGraphCardActionsByIdentity.has(cardIdentity)) {
      workGraphCardActionsByIdentity.set(cardIdentity, workGraphCardActions(cardIdentity));
    }
    return workGraphCardActionsByIdentity.get(cardIdentity);
  };

  // =========================================================================
  // RENDER GUARDS
  // =========================================================================

  // Stable handlers for the memoised shell components (Sidebar, VoiceBar,
  // SignalsRail): they read the latest closures through refs so their
  // identity never changes and a root render with unchanged data skips them.
  const voiceRef = React.useRef(voice);
  voiceRef.current = voice;
  const closeVoice = React.useCallback(() => void voiceRef.current?.close(), []);
  const toggleVoiceMicrophone = React.useCallback(() => voiceRef.current?.toggleMicrophone(), []);
  const toggleVoiceSpeaker = React.useCallback(() => voiceRef.current?.toggleSpeaker(), []);
  const startVoiceCamera = React.useCallback((channelId: string, deviceId?: string) => void voiceRef.current?.startCamera(channelId, deviceId), []);
  const startVoiceScreen = React.useCallback((channelId: string) => void voiceRef.current?.startScreen(channelId), []);
  const flipVoiceCamera = React.useCallback((channelId: string) => void voiceRef.current?.flipCamera(channelId), []);
  const selectVoiceMicrophone = React.useCallback((channelId: string, deviceId: string) => void voiceRef.current?.selectMicrophone?.(channelId, deviceId), []);
  const selectVoiceSpeaker = React.useCallback((channelId: string, deviceId: string) => void voiceRef.current?.selectSpeaker?.(channelId, deviceId), []);
  const stopVoiceCamera = React.useCallback(() => voiceRef.current?.stopCamera(), []);
  const openAgentChatRef = React.useRef(openAgentChat);
  openAgentChatRef.current = openAgentChat;
  const selectSidebarAgent = React.useCallback(
    (agent: ConsoleAgent) => openAgentChatRef.current(agent),
    [],
  );
  const openSidebarControl = React.useCallback((kind: NavKind) => {
    dockRef.current.openTarget(buildControlTarget(kind), "replace_focused");
  }, []);
  const sidebarButtons = experience?.console_config?.sidebar?.buttons;
  const openOperatorPanel = React.useCallback((buttonId: string) => {
    const button = (sidebarButtons || []).find((candidate) => candidate.id === buttonId);
    if (!button || !operatorPanelPath(button.panel)) return;
    dockRef.current.openTarget(buildOperatorPanelTarget(button), "replace_focused");
  }, [sidebarButtons]);
  const loadMemoryRecordDetailRef = React.useRef(loadMemoryRecordDetail);
  loadMemoryRecordDetailRef.current = loadMemoryRecordDetail;
  // "Open in Memory" pivot: a live memory signal opens the Memory panel, and
  // lands on the record's Biography when the frame names one. Offered only
  // when the server-projected experience grants memory.can_read; the
  // affordance must never outrun the nav gate.
  const selectRailFrame = React.useCallback((frame: ConsoleFrame) => {
    if (!frame.event.startsWith("memory.")) return;
    dockRef.current.openTarget(buildControlTarget("memory"), "replace_focused");
    const pivot = memoryFramePivot(frame);
    if (pivot) void loadMemoryRecordDetailRef.current(pivot.realm, pivot.recordId);
  }, []);
  // Cross-panel navigation (spec A4.7): an entity's name in any panel opens
  // the entity. The openers read the console through a ref, so they stay one
  // object until the offered views change.
  const navigationHostRef = React.useRef<ConsoleNavigationHost<MetaDockTarget> | null>(null);
  navigationHostRef.current = {
    dockState: () => dockRef.current.state,
    dispatch: (action) => dockRef.current.dispatch(action),
    findAgent: (reference) => {
      const identity = agentResolver(reference);
      return identity
        ? agents.find((agent) => (agent.identity || agent.member_id || agent.agent_id) === identity) ?? null
        : null;
    },
    chatTarget: buildDockTarget,
    detailsTarget: buildInspectTarget,
    viewTarget: (kind) => buildControlTarget(kind),
    onAgentDetails: (agent) => {
      setSelectedRosterMemberId(agent.member_id);
      readDetailsOnOpen(buildInspectTarget(agent).identity);
    },
    onAgentChat: (agent) => {
      const target = buildDockTarget(agent);
      void refreshIdentityTimelineNow(target.identity || target.memberId).catch(() => {});
    },
    selectApproval: (id) => {
      setSelectedApprovalId(id);
      setApprovalOpens((count) => count + 1);
    },
    loadMemoryRecord: (realm, id) => void loadMemoryRecordDetailRef.current(realm, id),
    focus: navigationFocus.focus,
  };
  const consoleNavigation = React.useMemo(
    () => buildConsoleNavigation(() => navigationHostRef.current!, visibleControls),
    [visibleControls],
  );
  // The sidebar's inputs (B14). Lineage: the live snapshot drops
  // `labels.spawned_by` and the topology read keeps it, so the roster takes
  // it from the latest topology read when there is one. The sidebar never
  // reads the topology itself: a hidden Topology panel costs no query.
  const sidebarAgents = React.useMemo(
    () => sidebarAgentsWithLineage(agents, topologyQueryResult),
    [agents, topologyQueryResult],
  );
  // The views the active workspace shows, and the focused pane's: the nav's
  // accent rule and the Logs badge's "last visit".
  const sidebarOpenControls = React.useMemo(
    () => visiblePanelTargets
      .map((target) => normalizeNavKind(target.kind))
      .filter((kind): kind is NavKind => kind !== null),
    [visiblePanelTargets],
  );
  const sidebarActiveControl = normalizeNavKind(dock.focusedTarget?.kind);
  // What WorkGraph and Memory count for their nav entries, once their data
  // has loaded (no count before: no zero, no spinner).
  const canReviewMemory = experience?.memory?.can_review_quarantine === true && !memoryData.quarantineDenied;
  const sidebarNavAttention = React.useMemo(() => {
    const attention: Partial<Record<NavKind, SidebarNavAttention>> = {};
    if (!workGraphData.unavailable && !workGraphData.denied) {
      const blocked = workGraphData.items.filter((item) => item.status === "blocked").length;
      if (blocked > 0) {
        attention.workgraph = { count: blocked, tone: "warn", description: `${blocked} blocked work ${blocked === 1 ? "item" : "items"}` };
      }
    }
    if (canReviewMemory && memoryData.loaded && !memoryData.unavailable) {
      const scopes = memoryData.overview && !memoryData.recordsDenied
        ? visibleOverviewScopes(memoryData.overview.scopes || [], memoryData) : null;
      const review = quarantinedCount(memoryData.quarantineRecords.length, scopes) + memoryData.pendingPromotions.length;
      if (review > 0) {
        attention.memory = { count: review, tone: "warn", description: `${review} memory ${review === 1 ? "record waits" : "records wait"} for review` };
      }
    }
    return attention;
  }, [memoryData, workGraphData, canReviewMemory]);
  // The rail's presets: the console config's, else the experience's
  // activity feed presets (spec B6), else the rail's own.
  const activityFeedPresets = experience?.activity_feed?.filter_presets;
  const railFilterPresets = React.useMemo(
    () => (experience?.console_config?.rail?.filter_presets?.length
      ? experience.console_config.rail.filter_presets
      : railPresetsFromActivityFeed(activityFeedPresets)),
    [experience?.console_config?.rail?.filter_presets, activityFeedPresets],
  );

  // Mount the workbench with its resolved dock in the synchronous follow-up
  // commit. The global subscription and selected history can start before
  // the first roster layout, without issuing a request during render.
  const loading = loadingExperience || (!!experience && !error && !dockReady);

  // A gateway the host lists is shown under the strip from its first
  // moment: the person can go back to their own gateway while it loads, and
  // when it cannot be read.
  if (gateway.listed && loading) return <ConsoleListedGatewayLoading strip={gateway.strip} look={gateway.display} />;
  if (gateway.listed && error) {
    return <ConsoleGatewayUnreadState gateway={gateway.listed} strip={gateway.strip} look={gateway.display} detail={error.message} onRetry={readListedGatewayAgain} />;
  }
  if (loading || error) {
    return (
      <div
        className={`cc-theme-scope console-start${display.settings.motion === "reduced" ? " reduced-motion" : ""}`}
        data-cc-theme={theme}
        data-cc-variant={variant}
        data-testid={loading ? "console-loading" : "console-error"}
        role={loading ? "status" : "alert"}
        aria-busy={loading}
      >
        {loading ? (
          <span className="console-start__loading">
            <span className="msg__typing-dots" aria-hidden="true"><span /><span /><span /></span>
            Loading console…
          </span>
        ) : (
          <>
            <h1 className="console-sign-in__title">Couldn’t load the console</h1>
            <p className="console-sign-in__text">
              {error?.status === 403
                ? "Access was denied. Check your sign-in or ask the operator for access."
                : "Check your connection. The console will retry automatically."}
            </p>
            {error?.message && (
              <details className="console-start__details">
                <summary>Technical details</summary>
                <p>{error.message}</p>
              </details>
            )}
            <button type="button" className="cc-btn cc-btn--primary" onClick={retryLoad}>Try again</button>
          </>
        )}
      </div>
    );
  }

  // =========================================================================
  // BUILD VIEW STATES
  // =========================================================================

  const focusedMemberId =
    dock.focusedTarget?.kind === "agent-chat"
      ? dock.focusedTarget.memberId
      : selectedRosterMemberId;
  const actionConfig = experience?.console_config?.actions;
  const configuredActionLabels = {
    inspect: actionLabel(actionConfig, "inspect_label", "Details"),
    chat: actionLabel(actionConfig, "chat_label", "Open chat"),
    send: actionLabel(actionConfig, "send_label", "Send"),
    respawn: actionLabel(actionConfig, "respawn_label", "Respawn"),
    retire: actionLabel(actionConfig, "retire_label", "Retire"),
    reset: actionLabel(actionConfig, "reset_label", "Reset"),
  };
  const configuredActionVisibility = {
    inspect: actionVisible(actionConfig, "show_inspect"),
    chat: actionVisible(actionConfig, "show_chat"),
    respawn: actionVisible(actionConfig, "show_respawn"),
    retire: actionVisible(actionConfig, "show_retire"),
    reset: actionVisible(actionConfig, "show_reset"),
  };

  // =========================================================================
  // RENDER: CHAT PANEL — reads from 3 identity-keyed refs
  // =========================================================================

  const voiceBar = (provisionalSpeech?: readonly LiveSpeechItem[]) => (
    <VoiceBar
      state={voiceState}
      provisionalSpeech={provisionalSpeech}
      startedAt={voiceView.startedAt}
      layout={voiceView.layout}
      focusAvailable={voiceView.focusAvailable}
      onLayoutChange={voiceView.setLayout}
      sampleWaveform={sampleVoiceWaveform}
      onClose={closeVoice}
      onToggleMicrophone={toggleVoiceMicrophone}
      onToggleSpeaker={toggleVoiceSpeaker}
      onSelectMicrophone={selectVoiceMicrophone}
      onSelectSpeaker={selectVoiceSpeaker}
      onStartCamera={startVoiceCamera}
      onStartScreen={startVoiceScreen}
      onFlipCamera={flipVoiceCamera}
      onStopCamera={stopVoiceCamera}
    />
  );

  function renderChatPanel(panel: {
    id: string;
    target?: MetaDockTarget | null;
  }) {
    const target = panel.target;
    if (!target || target.kind !== "agent-chat") return null;
    const panelKey = buildPanelConversationKey(panel.id, target);
    const identity = target.identity || target.memberId;
    const agent = agents.find((c) => c.member_id === target.memberId) || null;
    // The agent's name for people: never its identity, which the header's
    // tooltip carries.
    const agentLabel = target.title || (agent ? agentDisplayTitle(agent) : agentDisplayName(identity, agentDirectory) || identity);

    // Single adapter pass over the canonical sorted log. No more
    // server/live split, no cross-store dedup, no duplicate grouping.
    // Text deltas are rendered as the interaction streams; the
    // adapter's `streamedText === terminalText` check suppresses the
    // duplicate when text_complete/interaction_complete arrives.
    //
    // Keyed on the identity log's version: the sort and the adapter run
    // only when this identity's frames changed, not on every app render.
    const { sortedFrames, conversationEntries, activeRunId } = derivedTranscriptFor(
      identity,
      panel.id,
      agent,
    );

    // Optimistic user message: rendered until an interaction_started
    // with the matching interaction_id is appended to the log (which
    // clears it via appendFrame). Until then, it sits at the tail of
    // the conversation as a synthetic entry.
    const optimisticUser = optimisticUserMessageForPanel(
      optimisticUserByPanelKeyRef.current,
      panelKey,
      identity,
    );
    // A provisional echo can be filtered or replaced, and the reply may
    // identify a different turn. Hide the extra row only while its matching
    // user message is in this transcript.
    const echoId = !optimisticUser?.interactionId && optimisticUser?.pending?.echoInteractionId;
    const echoed = echoId && conversationEntries.some(entry =>
      entry.interactionId === echoId && entry.kind === "message" && entry.identity.role === "user");
    const optimisticEntry = optimisticUser && !echoed ? optimisticUser.entry : null;

    // `conversationEntries` are already in transcript order. Re-sorting
    // rendered entries by createdAt here would lose the adapter's
    // same-turn grouping/tie-break rules.
    const entries = optimisticEntry
      ? appendOptimisticConversationEntry(conversationEntries, sanitizeConversationEntries([optimisticEntry])[0])
      : conversationEntries;

    const draftKey = scopedDraftKey(panelKey);
    const draft = draftByKey[draftKey] ?? storedComposerDraft(identity, panelKey).text;
    const quotedContexts = contextDrafts[draftKey] ?? storedComposerDraft(identity, panelKey).contexts;
    const staged = stagedAttachmentsByIdentity[identity] ?? [];
    const identityLog = getOrCreateLog(identity);
    const isSending = sendingPanels.has(panelKey);
    const hasLocalPhase = Object.prototype.hasOwnProperty.call(
      phaseRef.current,
      panelKey,
    );
    const honorLocalPhase = hasLocalPhase && (isSending || optimisticEntry !== null);
    const phase = panelPhaseFor(identityLog, sortedFrames, {
      localPhase: honorLocalPhase ? phaseRef.current[panelKey] ?? null : null,
      hasLocalPhase: honorLocalPhase,
      serverPhase: agent?.response_phase ?? null,
    });
    const canRespawn =
      !consoleReadOnly &&
      configuredActionVisibility.respawn &&
      agent?.affordances?.can_respawn === true;
    const canRetire =
      !consoleReadOnly &&
      configuredActionVisibility.retire &&
      agent?.affordances?.can_retire === true;
    // Offered only while the timeline names the in-flight run, and with the
    // same authority as force-cancel (the gateway authorizes it as retire).
    const canStopRun = runStopOffered({ readOnly: consoleReadOnly, agent, activeRunId });

    const stackItems = getPendingStack(identity);
    let hasLegacyQueue = false;
    try {
      const storage = browserLocalStorage();
      const namespace = persistentSendScopeRef.current;
      const hostOnlyNamespace = hostOnlyQueueNamespaceRef.current;
      hasLegacyQueue = Boolean(storage && namespace && !consoleLegacyQueueImported(storage, namespace, identity)
        && (Boolean(storage.getItem(legacyConsoleQueueKey(identity)))
          || readPredecessorConsoleQueue(storage, namespace, identity).attempts.length > 0
          || (hostOnlyNamespace !== null && loadConsoleSendAttempts(storage, hostOnlyNamespace, identity).attempts.length > 0)));
    } catch { /* Queue reader reports preserved invalid bytes separately. */ }
    const agentBusy = isIdentityBusy(identity);
    // Side chats: this pane may fork its agent, or be a side chat itself.
    const sideChatOf = sideChatSource(agent);
    const sideChatSourceAgent = sideChatOf
      ? agents.find((candidate) =>
          [candidate.identity, candidate.member_id, candidate.agent_id].includes(sideChatOf),
        ) ?? null
      : null;
    // Forking needs `agent.view` and `agent.send` on the agent (and
    // `agent.spawn` on the side chat's name): see `sideChatForkOffered`.
    const canForkSideChat = sideChatForkOffered({
      readOnly: consoleReadOnly,
      offered: sideChatsOffered,
      canSpawnMembers,
      accessEnforcing,
      agent,
    });
    const forkSideChatBlocked = forkingPanels.has(panel.id)
      ? "Forking the conversation"
      : sideChatForkBlockedReason({
          busy: agentBusy,
          phase,
          responsePhase: agent?.response_phase,
          queued: stackItems.length,
        });
    const canCloseSideChat =
      sideChatOf !== null && !consoleReadOnly && agent?.affordances?.can_retire === true;
    // A known limit of this release: voice works with the agents of the
    // launch mob. Where the console offers voice and would offer it to this
    // agent, an agent behind another mob's door gets its voice control
    // shown as unavailable, with the reason, and nothing is asked.
    const voiceLimitReason =
      hasVoiceHost && voice !== null && !consoleReadOnly
        && agent?.affordances?.can_send_message === true
        && memberDoorForRequest(identity).mobId !== null
        ? voiceLimitedToLaunchMobReason(agentLabel, launchMobName)
        : null;
    // The agent's team is listed as not loaded: its interactive views are
    // not loaded (nothing is asked for them), and each view's place says so,
    // with the way to wake a team that is asleep.
    const teamNotLoaded = teamNotLoadedOf(identity);
    // The queue's slot: an older queue to import, the queue, then where it is
    // kept (a caption under the queue) and any storage failure.
    const stackSlot = <>
      {hasLegacyQueue && (
        <div className="queue-import" role="group" aria-label="Older queued messages" data-testid="legacy-queue-import">
          <span className="queue-import__icon" aria-hidden="true"><Icon name="i-clock" /></span>
          <span className="queue-import__text">
            <span className="queue-import__title">Older queued messages</span>
            <span>Resume them with this agent in this account.</span>
          </span>
          <button
            type="button"
            className="queue-import__action"
            aria-label="Import and send older queued messages"
            onClick={() => importLegacyPending(identity)}
          >Import and send</button>
        </div>
      )}
      {stackItems.length > 0 && identityHeldBack(identity) ? (
        // A message waiting in the queue is not sent on the console's own to
        // a mob that is not loaded: it waits, and says why, until a person
        // opens the mob (or writes: a send wakes it).
        <p className="queue-waiting" role="status" data-testid={`pending-waiting:${identity}`}>
          {teamNotLoaded?.unavailable
            ? <>Waiting: {heldBackTeamName(identity) || "this agent's team"} is unavailable. Queued messages are sent when the team is available again.</>
            : <>Waiting: {heldBackTeamName(identity) || "this agent's team"} is asleep. Queued messages are sent when the team is open.</>}
        </p>
      ) : null}
      {stackItems.length > 0 || (deliveredNotices[identity]?.length ?? 0) > 0 ? (
        <PendingStack
          items={stackItems}
          agentLabel={agentLabel}
          hostLabel={experience?.console_config?.brand?.label?.trim() || undefined}
          resendUncertain={resendUncertain}
          checks={pendingChecks[identity]}
          delivered={deliveredNotices[identity]}
          onDismissDelivered={(itemId) => setDeliveredNotices((current) => ({ ...current, [identity]: (current[identity] ?? []).filter((notice) => notice.id !== itemId) }))}
          directSendIds={directSendIdsRef.current}
          agentBusy={agentBusy}
          reducedMotion={reducedMotion}
          onSteer={(itemId) => onStackSteer(identity, itemId)}
          onRetry={(itemId) => {
            const item = getPendingStack(identity).find((candidate) => candidate.id === itemId);
            if (item?.envelopeJson) void dispatchPendingAttempt(identity, itemId, JSON.parse(item.envelopeJson).handling_mode, true);
          }}
          onReconcile={(itemId) => onStackReconcile(identity, itemId)}
          onRemoveContext={(itemId, contextId) => updatePendingContexts(identity, itemId, (contexts) => contexts.filter((record) => record.id !== contextId))}
          onEditContextStart={holdQuoteEdit}
          onEditContext={(itemId, contextId, quote) => editPendingContext(identity, itemId, contextId, quote)}
          onReorderContext={(itemId, contextId, direction) => updatePendingContexts(identity, itemId, (contexts) => reorderContexts(contexts, contextId, direction))}
          onTrash={(itemId) => onStackTrash(identity, itemId)}
          onEdit={(itemId) => onStackEdit(identity, itemId)}
          onCommitEdit={(itemId, t) => onStackCommitEdit(identity, itemId, t)}
          onCancelEdit={(itemId) => onStackCancelEdit(identity, itemId)}
          onReorder={(dragId, dropId, where) =>
            onStackReorder(identity, dragId, dropId, where)
          }
          onClearAll={reviewed => onStackClearAll(identity, reviewed)}
          onToggleExpand={(itemId) => onStackToggleExpand(identity, itemId)}
        />
      ) : null}
      {stackItems.length > 0 ? <small className="queue-storage-note" role="status">{persistentSendScopeRef.current ? "Saved in this browser until sent" : "Not saved: these messages are lost if you reload"}</small> : null}
      {pendingStorageErrorRef.current[identity] && <p className="queue-storage-error" role="alert">{pendingStorageErrorRef.current[identity]}</p>}
    </>;
    const submittedRowId = submittedFrames[draftKey];
    const addQuote = (quote: ConsoleQuoteSelection) => {
      if (sendScope !== sendScopeRef.current) return;
      try {
        const context = createConsoleContextRecord({ id: `quote:${createIdempotencyKey()}`, sourceScope: sendScopeRef.current,
          // The renderer ID names a stable message assembled from potentially many
          // frames. Without canonical frame provenance, no frame-relative range is claimed.
          sourceIdentity: identity, messageId: quote.messageId,
          quote: quote.text, label: agentLabel });
        const next = [...quotedContexts, context];
        validateConsoleContexts(next);
        setContextDrafts((current) => ({ ...current, [draftKey]: next }));
        persistComposerDraft(identity, panelKey, draft, next);
      } catch (error) { setActionError(errorMessage(error)); }
    };

    return (
      <ChatPane
        agent={agent}
        markdownUrlPolicy={markdownUrlPolicy}
        blobReader={blobReader}
        headerVariant="compact"
        displayLabels={chatDisplayLabels}
        approvalSnapshot={activeApprovals}
        onApprovalDecision={onGatingDecision}
        peerLabels={peerLabels}
        agentLabel={agentLabel}
        identity={identity}
        key={`${sendScope}:${panel.id}:${identity}`}
        viewportKey={{ authority: sendScope, identity, conversation: identity, pane: panel.id }}
        submittedRowId={submittedRowId}
        onQuoteSelection={addQuote}
        contextSlot={<QuoteContextChips records={quotedContexts} destinationLabel={agentLabel} onEdit={(id, quote) => {
          if (sendScope !== sendScopeRef.current || !lifetimeRef.current.active) throw new Error("This draft is no longer active.");
          const latest = storedComposerDraft(identity, panelKey);
          const next = editConsoleContextQuote(latest.contexts, id, quote);
          if (!persistComposerDraft(identity, panelKey, latest.text, next)) throw new Error("The quote edit was not saved. Keep this draft and try again.");
          setContextDrafts((current) => ({ ...current, [draftKey]: next }));
        }} onRemove={(id) => {
          if (sendScope !== sendScopeRef.current) return;
          const next = quotedContexts.filter((record) => record.id !== id);
          setContextDrafts((current) => ({ ...current, [draftKey]: next }));
          persistComposerDraft(identity, panelKey, draft, next);
        }} onReorder={(id, direction) => {
          if (sendScope !== sendScopeRef.current) return;
          const next = reorderContexts(quotedContexts, id, direction);
          setContextDrafts((current) => ({ ...current, [draftKey]: next }));
          persistComposerDraft(identity, panelKey, draft, next);
        }} />}
        entries={entries}
        phase={phase}
        isLoadingHistory={Boolean(loadingHistory[identity])}
        draft={draft}
        sending={isSending}
        readOnly={consoleReadOnly}
        accessEnforcing={accessEnforcing}
        staged={staged}
        onDraftChange={(value) => {
          if (sendScope !== sendScopeRef.current) return;
          setDraftByKey((current) => ({ ...current, [draftKey]: value }));
          persistComposerDraft(identity, panelKey, value, storedComposerDraft(identity, panelKey).contexts);
        }}
        onStagedChange={(action) =>
          setStagedAttachmentsForIdentity(identity, action)
        }
        onSend={(attachments, text) => sendScope === sendScopeRef.current ? onSendMessage(panel.id, target, attachments, text) : false}
        onInspect={
          configuredActionVisibility.inspect
            ? () => {
                if (agent) handleShowRosterDetails(agent);
              }
            : undefined
        }
        onRespawn={
          // A side chat is closed and forked again, never respawned.
          canRespawn && restartOffered(agent)
            ? () => void onLifecycleAction(identity, "meta/respawn")
            : undefined
        }
        onRetire={
          // A side chat closes through its own banner action.
          canRetire && sideChatOf === null
            ? () => void onLifecycleAction(identity, "meta/retire")
            : undefined
        }
        onStopRun={
          canStopRun && activeRunId
            ? () => void onStopRun(identity, activeRunId)
            : undefined
        }
        runStopNotice={runStopNotices[identity] ?? null}
        onForkSideChat={
          canForkSideChat && agent
            ? () => void onForkSideChat(panel.id, agent)
            : undefined
        }
        forkSideChatDisabledReason={canForkSideChat ? forkSideChatBlocked : null}
        sideChatOfLabel={sideChatOf ? (sideChatSourceAgent ? agentDisplayTitle(sideChatSourceAgent) : agentDisplayName(sideChatOf, agentDirectory) || sideChatOf) : null}
        onCloseSideChat={
          canCloseSideChat
            ? () => void onCloseSideChat(panel.id, identity)
            : undefined
        }
        sideChatNotice={sideChatNotices[identity] ?? null}
        inspectLabel={configuredActionLabels.inspect}
        respawnLabel={configuredActionLabels.respawn}
        retireLabel={configuredActionLabels.retire}
        sendLabel={configuredActionLabels.send}
        hasOlderHistory={identityHasOlderHistory(identityLog)}
        loadingOlderHistory={identityLog.olderHistoryLoading === true}
        olderHistoryFailed={identityLog.olderHistoryFailed === true}
        earlierHistory={earlierHistoryFor(identity, identityLog, agent)}
        onLoadOlder={(by) => void loadOlderIdentityTimeline(identity, by)}
        stackSlot={stackSlot}
        voiceSlot={dock.viewState.focusedPanelId === panel.id && (voiceState.target || voiceState.error || voiceState.notice) ? voiceBar : null}
        voiceLayout={dock.viewState.focusedPanelId === panel.id ? voiceView.layout : undefined}
        onVoiceToggle={
          voice && voiceReadinessOffersVoice(voiceReadiness[identity]) && agent?.affordances?.can_send_message === true
            ? () => {
                if (voiceState.target?.identity === identity && voiceState.phase !== "idle" && voiceState.phase !== "error") {
                  void voice.close();
                } else {
                  void voice.start({ identity, label: agentLabel });
                }
              }
            : undefined
        }
        voiceActive={voiceState.target?.identity === identity && voiceState.phase !== "idle" && voiceState.phase !== "error"}
        voiceDisabled={voiceState.phase === "closing"}
        voiceChecking={voiceReadinessPending(voiceReadiness[identity])}
        voiceUnavailableReason={voiceLimitReason}
        teamNotLoaded={teamNotLoaded}
        appsUnavailableReason={memberDoorForRequest(identity).mobId !== null ? interactiveViewsLimitedReason(agentLabel, launchMobName) : null}
        imagesUnavailableReason={memberDoorForRequest(identity).mobId !== null ? imagesLimitedReason(agentLabel, launchMobName) : null}
        onVoiceUnavailable={voiceLimitReason ? () => setActionError(voiceLimitReason) : undefined}
        liveSpeech={
          voiceState.target?.identity === identity && voiceState.phase === "active"
            ? voiceState.liveSpeech
            : undefined
        }
        activeVoiceScope={
          voiceState.target?.identity === identity && voiceState.phase === "active"
            && agent?.session_id && voiceState.activeChannelId
            ? { sessionId: agent.session_id, channelId: voiceState.activeChannelId }
            : null
        }
        workGraphActions={workGraphCardActionsFor(identity)}
      />
    );
  }

  // =========================================================================
  // RENDER: CONTROL PANELS (unchanged)
  // =========================================================================

  function renderInspectPanel(
    target: Extract<MetaDockTarget, { kind: "identity-inspect" }>,
  ) {
    const read = inspections.scope === inspectScope ? inspections.rows.get(target.identity) : undefined;
    const inspect = read === null ? null : read?.view;
    const agent = agents.find(
      (candidate) =>
        candidate.identity === target.identity ||
        candidate.member_id === target.identity,
    );
    // A side chat is closed and forked again, never respawned or reset.
    const canRespawn =
      !consoleReadOnly &&
      configuredActionVisibility.respawn &&
      agent?.affordances?.can_respawn === true &&
      restartOffered(agent);
    const canRetire =
      !consoleReadOnly &&
      configuredActionVisibility.retire &&
      agent?.affordances?.can_retire === true;
    const canReset =
      !consoleReadOnly &&
      configuredActionVisibility.reset &&
      experience?.runtime_capabilities?.can_retire_members === true &&
      resetOffered(agent);
    return (
      <AgentDetailsPanel
        // One panel per agent: a pane that is shown another agent's
        // details starts over, so nothing opened for the agent before (a
        // confirmation, a form) is left over the agent shown now.
        key={target.identity}
        identity={target.identity}
        inspect={inspect}
        readAt={read?.readAt}
        agent={agent}
        agents={agents}
        work={agentWorkItems(workGraphData.items, target.identity, agent)}
        spawnedBy={topologyLineage(topologyQueryResult)[target.identity]}
        stateLabel={inspect ? identityStateLabel(inspect) : null}
        onOpenChat={
          configuredActionVisibility.chat !== false && agent
            ? () => consoleNavigation.openAgent?.(target.identity, "chat")
            : undefined
        }
        openChatLabel={configuredActionLabels.chat}
        onRefresh={() => {
          // Details gets progress from the roster. Refresh both sources,
          // waiting for an explicit wake before asking for a sleeping team.
          const woke = identityHeldBack(target.identity);
          const roster = woke ? undefined : panelRefreshFlight("experience-events", () => loadExperience().then(() => {}));
          const details = refreshInspectIdentity(target.identity).then(() => { if (woke) scheduleExperienceRefresh(); });
          return Promise.allSettled([roster, details]).then(() => {});
        }}
        actions={{
          respawn: canRespawn ? { label: configuredActionLabels.respawn, onClick: () => void onLifecycleAction(target.identity, "meta/respawn") } : undefined,
          reset: canReset ? { label: configuredActionLabels.reset, onClick: () => void onLifecycleAction(target.identity, "meta/reset") } : undefined,
          retire: canRetire ? { label: configuredActionLabels.retire, onClick: () => void onLifecycleAction(target.identity, "meta/retire") } : undefined,
        }}
        observationApi={identityChanges ? undefined : {
          loadRoutingStatus: routingOffered ? identity => executeHeadlessCommand(
            CONSOLE_COMMAND_NAMES.getRoutingStatus, identityWorkbenchTarget(identity, "inspect"), { identity }, AUTOMATIC,
          ) : undefined,
          loadResolvedTools: resolvedOffered ? identity => executeHeadlessCommand(
            CONSOLE_COMMAND_NAMES.getResolvedTools, identityWorkbenchTarget(identity, "inspect"), { identity }, AUTOMATIC,
          ) : undefined,
        }}
        identityChanges={identityChanges
          ? { api: identityChanges, controls: agentIdentityControls(identityChanges.flags, agent?.affordances) }
          : null}
        rosterListingSuperseded={agentRecordOffered && rosterListingSuperseded[target.identity] === true}
        asleepTeam={identityHeldBack(target.identity) ? heldBackTeamName(target.identity) : undefined}
        teamUnavailable={teamNotLoadedOf(target.identity)?.unavailable === true}
      >
        {/* The record and the schedules are answers of the agent's own
            door, which names agents as it knows them: for an agent behind
            another mob's door those names are read as that door's agents. */}
        <AgentDirectoryProvider directory={agentDirectoryOfDoor(memberDoorForRequest(target.identity).mobId)}>
          {agentRecordOffered && !identityHeldBack(target.identity) ? (
            <AgentRecordFacts
              key={JSON.stringify([target.identity, agent?.mob_id, agent?.session_id, agent?.generation, read?.readAt, identityChanges?.revision])}
              agent={agent}
              load={loadAgentRecord}
              name={target.identity}
              refreshToken={identityChanges?.revision ?? 0}
            />
          ) : null}
          {inboxServedFor(target.identity) && !identityHeldBack(target.identity) ? (
            <AgentInboxSection
              key={`inbox:${target.identity}`}
              identity={target.identity}
              load={loadMemberInbox}
              refreshToken={inspect}
            />
          ) : null}
          {scheduleOffer.list ? (
            <SchedulesSection
              key={target.identity}
              identity={target.identity}
              editing={consoleScheduleEditing({
                offer: scheduleOffer,
                readOnly: consoleReadOnly,
                accessEnforcing,
                agent,
              })}
              refreshToken={inspect}
              run={(command, params, by) => runScheduleCommand(target.identity, command, params, by)}
              teamUnavailable={teamNotLoadedOf(target.identity)?.unavailable === true}
              teamNotLoaded={identityHeldBack(target.identity)}
            />
          ) : null}
        </AgentDirectoryProvider>
      </AgentDetailsPanel>
    );
  }

  function renderHealthPanel(snapshot: ConsoleHealthSnapshot | null | undefined) {
    const openable = new Set(agents.flatMap(agent => [agent.identity, agent.member_id]));
    return (
      <HealthPanel
        identities={snapshot?.identities}
        onRetry={loadExperience}
        stateLabel={identityStateLabel}
        agents={agents}
        team={snapshot ? {
          running: snapshot.running,
          loadedModules: snapshot.loaded_modules,
          loadedModuleCount: snapshot.loaded_module_count,
          unobserved: snapshot.unobserved,
        } : null}
        canOpen={(identity) => openable.has(identity)}
        onOpen={(identity) => {
          // Beside Health, not in its place (spec B11).
          consoleNavigation.openAgent?.(identity, "details");
        }}
      />
    );
  }

  function readDetailsOnOpen(identity: string) {
    // The person's request can wake a sleeping team. Let it cover the
    // automatic layout read only, never a later activity or access change.
    if (!visiblePanelTargets.some(target => target.kind === "identity-inspect" && target.identity === identity)) {
      openingInspects.current.add(identity);
    }
    void refreshInspectIdentity(identity).catch(() => {});
  }

  function handleShowRosterDetails(agent: ConsoleAgent) {
    setSelectedRosterMemberId(agent.member_id);
    const target = buildInspectTarget(agent);
    readDetailsOnOpen(target.identity);
    dock.openTarget(target, "replace_focused");
  }

  // =========================================================================
  // MAIN RENDER
  // =========================================================================

  const mobName =
    experience?.console_config?.title ||
    experience?.agent_sidebar?.title ||
    "mob";
  const brand = experience?.console_config?.brand;
  const environmentLabel =
    experience?.console_config?.environment?.label || "dev";
  const railConfig = experience?.console_config?.rail;
  const mobStatus = consoleMobStatus(experience?.health_overview?.live_snapshot);

  function toggleTheme() {
    const next: ConsoleTheme = theme === "dark" ? "light" : "dark";
    display.choose("theme", next);
  }

  function renderPanelBody(panel: {
    id: string;
    target?: MetaDockTarget | null;
  }, browseAgents: () => void) {
    const target = panel.target as MetaDockTarget | null;
    if (!target) return null;
    if (target.kind === "custom/panel") return <ConsoleCustomPanel target={target} focused={dock.viewState.focusedPanelId === panel.id} />;
    if (target.kind === "agent-chat") return renderChatPanel(panel);
    if (target.kind === "operator-panel") {
      return <OperatorPanel buttonId={target.buttonId} buttons={experience?.console_config?.sidebar?.buttons} />;
    }
    if (target.kind === "identity-inspect") {
      return renderInspectPanel(target);
    }
    if ((target.kind === "gating" || target.kind === "gates") && !hasMobControlSurface
      && (hostAttentionSources?.length || consoleAttention?.items.length)) {
      // No gating surface here (an aggregate console), but "Needs you" counts
      // host-provided items and the person's own replies: show them, with
      // approvals marked unavailable.
      return (
        <GatingInboxPanel
          pending={[]}
          resource={{ scopeKey: approvalScope, status: "unsupported", requests: [], decisions: {}, readOnly: true }}
          audit={[]}
          onDecide={() => {}}
          readOnly
          onRefresh={pendingInbox.refresh}
          refreshing={pendingInbox.refreshing}
          hostAttention={hostAttention || { status: "loading", items: [], failedSources: [] }}
          consoleAttention={consoleAttention}
          onDismissAttention={consoleReadOnly ? undefined : dismissConsoleAttention}
          showPending={approvalOpens}
        />
      );
    }
    if (
      (target.kind === "routing" ||
        target.kind === "gating" ||
        target.kind === "gates") &&
      !hasMobControlSurface
    ) {
      return (
        <PanelShell>
          <EmptyState
            kind="unavailable"
            title="Not available on this runtime"
            body="This view needs a runtime that manages a team of agents."
          />
        </PanelShell>
      );
    }
    if (target.kind === "routing") {
      const read = routingRead.scope === accessScope ? routingRead : null;
      return (
        <RoutingPanel
          key={accessScope}
          data={read ? routingData : { routes: [], deliveries: [] }}
          loading={!read || read.loading || (read.updatedAtMs === null && !read.denied && !read.unavailable && !read.error)}
          denied={read?.denied}
          unavailable={read?.unavailable}
          error={read?.error ?? null}
          updatedAtMs={read?.updatedAtMs ?? null}
          deliverySummaries={read?.summaries}
          onRefresh={() => void refreshRoutingData().catch(() => {})}
        />
      );
    }
    if (target.kind === "gating")
      return (
        <GatingInboxPanel
          pending={activeApprovals?.requests.map(request => request.raw) || []}
          resource={activeApprovals}
          questions={questionSets}
          alerts={alerts}
          selectedPendingId={selectedApprovalId}
          onRefresh={pendingInbox.refresh}
          refreshing={pendingInbox.refreshing}
          onRefreshAudit={auditInbox.refresh}
          refreshingAudit={auditInbox.refreshing}
          auditUpdatedAtMs={gatingData.updatedAtMs}
          auditLoaded={gatingData.updatedAtMs !== undefined}
          auditError={gatingData.error}
          auditLimit={GATING_AUDIT_LIMIT}
          auditRetention={gatingData.retention}
          audit={placedGatingAudit}
          onDecide={(pid, decision) => void onGatingDecision(pid, decision)}
          readOnly={consoleReadOnly}
          hostAttention={hostAttention}
          hostDecideSources={hostAttentionSources}
          consoleAttention={consoleAttention}
          onDismissAttention={consoleReadOnly ? undefined : dismissConsoleAttention}
          showPending={approvalOpens}
          decisions={decisionCards}
          decisionsNextAfter={decisionNextAfter}
          onLoadMoreDecisions={loadMoreDecisions}
          decisionsLoadingMore={decisionLoadingMore}
          decisionsMoreFailed={decisionMoreFailed}
          ownDecisions={ownIdentityDecisions}
          signedIn={Boolean(experience?.access?.subject)}
        />
      );
    if (target.kind === "topology") {
      // The Roles root names the team the map shows, by the mob id the
      // experience names (topology.live_snapshot.mob_id) in words, with the
      // id as its tooltip: never the console's or the sidebar's title, which
      // name the console, nor the runtime id. "Team" when none is named.
      // With several mobs the map shows the chosen mob with the mobs nested
      // under it, or all of them, and its menu offers the choice.
      const teamKey = topologyTeamKey(experience);
      const chosenMob = chosenMobId ? mobTree.find((mob) => mob.mobId === chosenMobId) : undefined;
      const shownTeamName = chosenMob
        ? mobFullName(chosenMob)
        : mobTree.length > 1
          ? "All mobs"
          : teamKey ? teamName(teamKey) : undefined;
      return (
        <MobTopologyPanel
          key={accessScope}
          nodes={normalizedTopology?.nodes || experience?.topology?.live_snapshot?.nodes || []}
          agents={agents}
          mobIds={chosenMobIds}
          mobTree={mobTree}
          primaryMobId={teamKey}
          activity={liveFrames}
          activitySource={timelineScope.ledger}
          links={normalizedTopology?.links ?? null}
          routes={topologyRelations.routes}
          routesAccess={topologyRelations.routesAccess}
          lineage={topologyRelations.lineage}
          memoryScopes={topologyRelations.memoryScopes}
          stores={topologyRelations.stores}
          grouping={topologyGrouping(experience?.console_config?.agent_list)}
          wiringRoles={topologyWiringRoles(experience?.runtime_capabilities?.profile_capabilities)}
          statusOf={topologyAgentStatus}
          management={normalizedTopology?.management || null}
          connectionSourceId={topologyConnectionSourceId}
          onConnectionSourceChange={setTopologyConnectionSourceId}
          onRequestMutation={(intent) => onTopologyMutation(intent)}
          onRetryOperation={(receipt) => onRetryTopologyOperation(receipt)}
          onSelectAgent={(id) => {
            const agent = topologyNodeAgent(agents, id);
            if (agent) openAgentBesideTopology(agent, panel.id);
          }}
          onOpenAgentDetails={(id) => {
            const agent = topologyNodeAgent(agents, id);
            if (!agent) return;
            const inspect = buildInspectTarget(agent);
            readDetailsOnOpen(inspect.identity);
            dock.openTarget(inspect, "split_right");
          }}
          onOpenMemory={visibleControls.includes("memory")
            ? () => dock.openTarget(buildControlTarget("memory"), "split_right")
            : undefined}
          updatedAtMs={topologyRosterFailure ? topologyRosterFailure.updatedAtMs : topologyRelations.updatedAtMs}
          refreshing={manualTopology.refreshing}
          loading={topologyRelations.updatedAtMs === null && agents.length === 0}
          error={topologyRosterFailure?.error ?? topologyRelations.error}
          onRefresh={() => void manualTopology.refresh()}
          canWireMembers={experience?.runtime_capabilities?.can_wire_members === true}
          teamName={shownTeamName}
          teamKey={chosenMob?.mobId ?? teamKey}
          mobChoice={mobTree.length > 1 ? {
            mobs: mobTree.map((mob) => ({ mobId: mob.mobId, name: mob.name, detail: mob.detail, depth: mob.depth })),
            selected: chosenMobId,
            onSelect: chooseMob,
          } : undefined}
        />
      );
    }
    if (target.kind === "health")
      return renderHealthPanel(experience?.health_overview?.live_snapshot);
    if (target.kind === "timeline")
      return (
        <TimelinePanel
          onBrowseAgents={browseAgents}
          frames={timelineScope.activity.history()}
          historyFrames={historyFramesOf(identityLogRef.current, false)}
          coordination={coordinationForAgent}
          agents={agents}
          approvals={activeApprovals?.requests}
          loadHistory={loadDayHistory}
          loadedMobs={mobDoorsKey}
        />
      );
    if (target.kind === "roster")
      return (
        <RosterPanel
          agents={agents}
          preparedName={preparedName}
          lineage={topologyLineage(topologyQueryResult)}
          agentListConfig={experience?.console_config?.agent_list}
          selectedMemberId={selectedRosterMemberId}
          onSelect={(a) => setSelectedRosterMemberId(a.member_id)}
          onChat={(a) => openAgentChat(a)}
          onDetails={(a) => handleShowRosterDetails(a)}
          onLifecycle={(identity, method) =>
            void onLifecycleAction(identity, method)
          }
          canResetLifecycle={!consoleReadOnly && hasMobControlSurface}
          actionLabels={configuredActionLabels}
          actionVisibility={{
            ...configuredActionVisibility,
            respawn: !consoleReadOnly && configuredActionVisibility.respawn,
            retire: !consoleReadOnly && configuredActionVisibility.retire,
            reset: !consoleReadOnly && configuredActionVisibility.reset,
          }}
          identityChanges={identityChanges}
        />
      );
    if (target.kind === "gates")
      return (
        <GatingInboxPanel
          pending={activeApprovals?.requests.map(request => request.raw) || []}
          resource={activeApprovals}
          questions={questionSets}
          alerts={alerts}
          selectedPendingId={selectedApprovalId}
          onRefresh={pendingInbox.refresh}
          refreshing={pendingInbox.refreshing}
          onRefreshAudit={auditInbox.refresh}
          refreshingAudit={auditInbox.refreshing}
          auditUpdatedAtMs={gatingData.updatedAtMs}
          auditLoaded={gatingData.updatedAtMs !== undefined}
          auditError={gatingData.error}
          auditLimit={GATING_AUDIT_LIMIT}
          auditRetention={gatingData.retention}
          audit={placedGatingAudit}
          onDecide={(pid, decision) => void onGatingDecision(pid, decision)}
          readOnly={consoleReadOnly}
          hostAttention={hostAttention}
          hostDecideSources={hostAttentionSources}
          consoleAttention={consoleAttention}
          onDismissAttention={consoleReadOnly ? undefined : dismissConsoleAttention}
          showPending={approvalOpens}
          decisions={decisionCards}
          decisionsNextAfter={decisionNextAfter}
          onLoadMoreDecisions={loadMoreDecisions}
          decisionsLoadingMore={decisionLoadingMore}
          decisionsMoreFailed={decisionMoreFailed}
          ownDecisions={ownIdentityDecisions}
          signedIn={Boolean(experience?.access?.subject)}
        />
      );
    if (target.kind === "logs")
      return (
        <LogsPanel
          frames={timelineScope.activity.history()}
          historyFrames={historyForLogs}
          agentDirectory={agentDirectory}
          agents={agents}
          loadHistory={loadDayHistory}
          loadedMobs={mobDoorsKey}
        />
      );
    if (target.kind === "access")
      return (
        <AccessPanel
          key={accessScope}
          status={experience?.access?.can_administer === true ? visibleAccessData?.status ?? null : null}
          config={visibleAccessData?.config ?? null}
          error={visibleAccessData?.error}
          loading={visibleAccessData?.loading ?? true}
          readOnly={frontendReadOnly || experience?.console_policy?.read_only === true}
          agents={agents.map((agent) => ({
            identity: agent.identity || agent.member_id,
            label: agentDisplayTitle(agent),
          }))}
          onRefresh={() => void refreshAccessData()}
          onSetEnabled={(enabled, base) =>
            runAccessMutation(CONSOLE_COMMAND_NAMES.enableAccess, { enabled }, base)
          }
          onSaveAdmins={(admins, base) =>
            runAccessMutation(CONSOLE_COMMAND_NAMES.setAccessConfig, { config: { ...base.config, admins } }, base)
          }
          onUpsertRule={(rule, base) =>
            runAccessMutation(CONSOLE_COMMAND_NAMES.upsertAccessRule, { rule }, base)
          }
          onDeleteRule={(id, base) =>
            runAccessMutation(CONSOLE_COMMAND_NAMES.deleteAccessRule, { id }, base)
          }
          onSaveGroup={(name, group, base) =>
            runAccessMutation(CONSOLE_COMMAND_NAMES.setAccessGroup, { name, group }, base)
          }
          onDeleteGroup={(name, base) =>
            runAccessMutation(CONSOLE_COMMAND_NAMES.deleteAccessGroup, { name }, base)
          }
          onPreview={async (subject, action, identity) =>
            ((await executeHeadlessCommand(
              CONSOLE_COMMAND_NAMES.previewAccess,
              controlWorkbenchTarget("access"),
              // No subject asks as someone who is not signed in.
              { ...(subject ? { subject } : {}), action, ...(identity ? { identity } : {}) },
            )) as AccessPreviewResult | null) || null
          }
        />
      );
    if (target.kind === "memory")
      return runtimeScopedPanel("memory", (runtimeControl) =>
        <MemoryPanel
          runtimeControl={runtimeControl}
          records={memoryData.records}
          realms={memoryData.realms}
          quarantineRecords={memoryData.quarantineRecords}
          pendingPromotions={memoryData.pendingPromotions}
          dreams={memoryData.dreams}
          detail={memoryData.detail}
          detailLoading={memoryData.detailLoading}
          detailError={memoryData.detailError}
          refreshing={manualMemory.refreshing}
          canReviewQuarantine={canReviewMemory}
          unavailable={memoryData.unavailable}
          error={memoryData.error}
          loaded={memoryData.loaded}
          recordsLoaded={memoryData.recordsLoaded}
          nextCursor={memoryData.nextCursor}
          recordsDenied={memoryData.recordsDenied}
          dreamsDenied={memoryData.dreamsDenied}
          dreamsWithheld={memoryData.dreamsWithheld}
          dreamRunsWithheld={memoryData.dreamRunsWithheld}
          operatorScopeDenied={memoryData.operatorScopeDenied}
          mobScopeDenied={memoryData.mobScopeDenied}
          overview={memoryData.overview}
          overviewDenied={memoryData.overviewDenied}
          proposals={memoryData.proposals}
          proposalsDenied={memoryData.proposalsDenied}
          injections={memoryData.injections}
          injectionsDenied={memoryData.injectionsDenied}
          harvests={memoryData.harvests}
          harvestsDenied={memoryData.harvestsDenied}
          dreamRuns={memoryData.dreamRuns}
          dreamRunsDenied={memoryData.dreamRunsDenied}
          auditVerdicts={memoryData.auditVerdicts}
          auditVerdictsDenied={memoryData.auditVerdictsDenied}
          liveFrames={framesForPanelRuntime(timelineScope.activity.recent(), experience?.panel_runtimes ? panelRuntimeKey : undefined)}
          onRefresh={(record) => {
            if (record) {
              if (!memoryData.detailLoading) void loadMemoryRecordDetail(record.realm, record.memoryId, true);
            } else {
              void manualMemory.refresh();
            }
          }}
          onSelectRecord={(realm, memoryId) => void loadMemoryRecordDetail(realm, memoryId)}
          onClearDetail={() => {
            memoryDetailRequestRef.current += 1;
            setMemoryData((current) => ({ ...current, detail: null, detailLoading: false, detailError: null }));
          }}
          onQueryRecords={queryMemoryRecords}
          onLoadEvidence={loadMemoryEvidence}
          onDecideQuarantine={
            canReviewMemory && memoryData.canDecideQuarantine &&
            approvalsDecidable === true &&
            !frontendReadOnly &&
            experience?.console_policy?.read_only !== true
              ? decideMemoryQuarantine
              : undefined
          }
          onRemoveSharedRecord={
            memoryData.canRemoveSharedMemory &&
            !frontendReadOnly &&
            experience?.console_policy?.read_only !== true
              ? removeSharedMemoryRecord
              : undefined
          }
          onPurgeRecord={
            memoryData.canPurgeMemory &&
            !frontendReadOnly &&
            experience?.console_policy?.read_only !== true
              ? purgeMemoryRecord
              : undefined
          }
          onOpenGating={
            // Only offered where the nav itself offers gating — on runtimes
            // without a mob control surface (or with gating hidden) the
            // target would land on a dead-end placeholder.
            visibleControls.includes("gating")
              ? () => dock.openTarget(buildControlTarget("gating"), "replace_focused")
              : undefined
          }
        />
      );
    if (target.kind === "workgraph") {
      const workGraphPanelHandlers = makeWorkGraphOperatorHandlers();
      return runtimeScopedPanel("workgraph", (runtimeControl) =>
        <WorkGraphPanel
          runtimeControl={runtimeControl}
          data={openingRows ?? (historyPreview?.visit === teamVisit && workGraphData.finishedHeld === false
            ? { ...workGraphData, historyPreview: historyPreview.page } : workGraphData)}
          observer={experience?.workgraph?.can_manage === true ? workGraphClaimant?.trim() : undefined}
          updateWait={canManageWorkGraph && workUpdateOffered && workGraphData.supportsWaitNote === true && workGraphClaimant
            ? async request => {
              if (consoleReadOnlyRef.current || teamVisitRef.current !== teamVisit) throw new Error("WorkGraph access changed.");
              return executeHeadlessCommand(CONSOLE_COMMAND_NAMES.workgraphUpdate,
                controlWorkbenchTarget("workgraph"), request, { launchDoor: true });
            } : undefined}
          canManage={!openingRows && canManageWorkGraph}
          disposition={canManageWorkGraph && dispositionOffered && workGraphData.supportsDisposition === true && workGraphClaimant
            ? {
              principal: workGraphClaimant.trim(),
              send: async request => {
                if (consoleReadOnlyRef.current || teamVisitRef.current !== teamVisit) {
                  throw new Error("WorkGraph access changed.");
                }
                return executeHeadlessCommand(CONSOLE_COMMAND_NAMES.workgraphDispose,
                  controlWorkbenchTarget("workgraph"), request, { launchDoor: true });
              },
            } : undefined}
          onRefresh={() => requestWorkGraphRead("person")}
          onWantFinished={setWorkGraphWantsFinished}
          onReadMore={() => requestWorkGraphRead("more")}
          onKeepItem={setWorkGraphKeptItem}
          onReadActivity={() => void readWorkGraphActivityData().catch(() => {})}
          onClaim={workGraphPanelHandlers.onClaim}
          onUnblock={!openingRows && canManageWorkGraph && workUnblockOffered ? ({ itemId, namespace, revision }) => {
            if (teamVisitRef.current !== teamVisit) return;
            if (revision === undefined) {
              void holdUnobservedWorkGraphAction({ id: itemId });
              return;
            }
            void runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphUnblock, {
              id: itemId, namespace, expected_revision: revision,
            });
          } : undefined}
          onClose={workGraphPanelHandlers.onClose}
          canRelease={(item) => workGraphMayRelease(item, { principal: workGraphClaimant, canAdminister: workGraphAdmin })}
          onRelease={({ itemId, revision }) => {
            // The same rule as the other item actions: the revision the row
            // showed, never one read at the click.
            if (revision === undefined) {
              void holdUnobservedWorkGraphAction({ id: itemId });
              return;
            }
            void runWorkGraphCommand(CONSOLE_COMMAND_NAMES.workgraphRelease, {
              id: itemId,
              expected_revision: revision,
            });
          }}
          onGoalConfirm={workGraphPanelHandlers.onGoalConfirm}
          onGoalRequestClose={workGraphPanelHandlers.onGoalRequestClose}
          onAttentionPause={workGraphPanelHandlers.onAttentionPause}
          onAttentionResume={workGraphPanelHandlers.onAttentionResume}
          onAttentionReassign={workGraphPanelHandlers.onAttentionReassign}
          reassignChoices={workGraphAssignees}
        />
      );
    }
    if (target.kind === "decisions") {
      const team = ledgerTeam;
      if (ledgerReady && !ledgerOffer) return <LoadingState label="Checking decision access" />;
      if (!team || !ledgerReady || !ledgerOffer?.list || !visibleControls.includes("decisions")) return (
        <PanelShell>
          <PanelHeader title="Decision Ledger" />
          <EmptyState kind="unavailable" title="This team isn’t available" body="Open a running team with access to the Decision Ledger." />
        </PanelShell>
      );
      const canManage = caller?.actorKind === "person" && (team.mobId ? !consoleReadOnly : canManageWorkGraph);
      return (
        <DecisionLedgerView
          key={JSON.stringify([teamVisit, sendScope, team.key, canManage, ledgerOffer])}
          teamName={team.mobId ? team.label : launchMobName || team.label}
          canManage={canManage}
          offer={ledgerOffer}
          run={async (command, params, signal) => {
            if (team.mobId && addressing?.table.notLoaded.has(team.mobId)) throw new ConsoleMobNotLoadedError(team.mobId);
            return (await consoleController.commands.execute({
              command, target: controlWorkbenchTarget("workgraph"), signal,
              params: { ...params, ...workOrderTeamParams(team) }, launchDoor: true,
            })).result;
          }}
        />
      );
    }
    if (target.kind === "files" && filesOffered && visibleControls.includes("files")) {
      const writable = !consoleReadOnly && experience.files.can_manage === true;
      return (
        <FilesPanel
          key={JSON.stringify([baseUrl, caller.callerScope, experience.runtime_id, persistentSendScope, writable])}
          agents={agents}
          launchMob={consoleTransport.mobAddressing?.table.launchMobId ?? primaryMobId}
          sendScope={writable && experience.files.can_send === true ? persistentSendScope : null}
          openOrder={visibleControls.includes("workorders") && workOrderTeam?.mobId === null && workOrderTeam.runtimeKey === null
            ? id => {
                consoleNavigation.openPanel?.("workorders");
                navigationFocus.focus("work-order", id);
              }
            : undefined}
          baseUrl={baseUrl}
          callerScope={caller.callerScope}
          callerForRequest={callerForRequest}
          reportFailure={reportCallerFailure}
          writable={writable}
        />
      );
    }
    // Work orders: only where the gateway serves them to this caller. A
    // pane kept from an earlier visit shows nothing of them otherwise.
    if (target.kind === "workorders" && workOrdersShown) {
      const door = consoleWorkOrderDoor({ readOnly: consoleReadOnly, offer: workOrdersOffer });
      const team = workOrderTeam;
      // A shared console whose registry lists no team runtime has no team
      // to ask.
      if (!team) return (
        <PanelShell className="work-orders-panel" testId="work-orders-panel">
          <PanelHeader title="Work orders" />
          <EmptyState kind="not-configured" role="status" title="No teams are running." body="Finish setting up a team to see its work orders." />
        </PanelShell>
      );
      // While a listed team is asleep, a line under the picker says that
      // orders may wait there and what choosing it does.
      const teamsNote = workOrderTeamsNote(workOrderTeamList, team);
      // The person's latest choice in the picker, while it is waking its team.
      const waking = workOrderTeamWaking;
      // The work items the app holds are the launch door's (on a shared
      // console, one runtime's): another team's are not read here.
      const teamItems = workGraphData.denied || workGraphData.unavailable || workGraphData.error || workGraphData.moved
        ? undefined : workOrderTeamItems(team, { items: workGraphData.items, runtimeKey: workGraphDataRuntimeKey });
      const mobId = team.runtimeKey ? undefined : team.mobId ?? consoleTransport.mobAddressing?.table.launchMobId ?? primaryMobId;
      const loaded = team.standing === "loaded" && !waking;
      const mayReadStanding = loaded && standingOffered && !!mobId && !!consoleTransport.readMobStanding;
      const mayReadSnapshot = loaded && workSnapshotOffered &&
        experience?.workgraph?.available === true && experience.workgraph.can_view === true;
      return (
        <TeamPanel
          name="Work orders team"
          testId="work-orders-team"
          value={team.key}
          options={workOrderTeamList.length > 1 ? workOrderTeamList.map(workOrderTeamOption) : []}
          onChange={chooseWorkOrderTeam}
        >
          {teamControl => (
            <WorkOrdersTeamMount
              asleep={team.standing === "asleep" && !waking}
              onNotTheChoice={forgetWorkOrderTeamChoice}
              // Nothing of a team that is not the person's choice is shown: the frame alone, which reads nothing.
              fallback={(
                <PanelShell className="work-orders-panel" testId="work-orders-panel">
                  <PanelHeader title="Work orders" actions={teamControl} />
                </PanelShell>
              )}
            >
              <WorkOrderObservations
                key={JSON.stringify([teamVisit, team.key])}
                mobId={mobId}
                readStanding={mayReadStanding ? id => consoleTransport.readMobStanding!(id) : undefined}
                readSnapshot={mayReadSnapshot ? async params => {
                  if (teamVisitRef.current !== teamVisit ||
                      (team.mobId && consoleTransport.mobAddressing?.table.notLoaded.has(team.mobId))) return null;
                  return await executeWorkOrderCommand(CONSOLE_COMMAND_NAMES.workgraphSnapshot, {
                    ...params, ...workOrderTeamParams(team),
                  }) as WorkGraphSnapshotResult | null;
                } : undefined}
              >
                {handoffs => (
                  <WorkOrdersPanel
                    // One panel per team: its list, its drafts and what it said are that team's.
                    key={team.key}
                    launchTeam={team.mobId === null && team.runtimeKey === null}
                    handoffs={handoffs}
                    activity={loaded && mobId && rosterIsWhole && visibleControls.includes("timeline")
                      ? { agents, coordination: coordinationForAgent } : undefined}
                    api={consoleWorkOrdersApi({
                      door,
                      run: waking ? workOrderRunTelling(executeWorkOrderCommand, (answered) => workOrderWakeAnswered(waking, answered)) : executeWorkOrderCommand,
                      team,
                    })}
                    // An owner's key names its mob: the roster reads it as the
                    // member of that mob, whichever team is shown.
                    memberTitle={(ownerId) => workOrderOwnerTitle(ownerId, agentDirectory)}
                    itemTitle={workOrderItemTitles(teamItems)}
                    readTitles={workOrderReadTitlesOf(team.key)}
                    actKeys={workOrderKeysOf(team.key)}
                    teamControl={teamControl}
                    teamNote={teamsNote}
                  />
                )}
              </WorkOrderObservations>
            </WorkOrdersTeamMount>
          )}
        </TeamPanel>
      );
    }
    if (target.kind === "schedules")
      return (
        // A change of caller or access must discard old rows and pending reads.
        // The Memory and WorkGraph runtime selector does not scope schedules.
        <SchedulesPanel
          key={accessScope}
          agents={agents}
          offer={scheduleOffer}
          readOnly={consoleReadOnly}
          accessEnforcing={accessEnforcing}
          run={runScheduleCommand}
          writes={scheduleWrites}
          // The names inside an agent's schedules are that agent's door's.
          directoryFor={(identity) => agentDirectoryOfDoor(memberDoorForRequest(identity).mobId)}
          // Lists older than 15 s are read again at most once a minute while
          // the console renders (the panel's Refresh reads them at once).
          refreshToken={Math.floor(Date.now() / 60_000)}
        />
      );
    return (
      <PanelShell>
        <EmptyState kind="unavailable" title="This panel isn't available in this console" />
      </PanelShell>
    );
  }

  return (
    <ConsoleMcpAppsProvider value={effectiveMcpAppsHost ? { host: effectiveMcpAppsHost, authority: sendScope, readOnly: consoleReadOnly } : null}>
    <ConsolePanelsProvider value={panelProvider}>
    <AgentDirectoryProvider directory={agentDirectory}>
    <ActivityLedgerProvider ledger={timelineScope.ledger}>
    <ConsoleNavigationProvider value={consoleNavigation}>
    <NavigationFocusProvider value={navigationFocus.value}>
    <PanelPreferencesProvider scope={sidebarPreferenceScope}>
    <HostDecideSourcesProvider value={hostAttentionSources}>
    <ApprovalViewerProvider value={approvalViewer}>
    <QuestionSetsProvider value={questionSets}>
    <AlertsProvider value={alerts}>
    <div
      className={`cc-theme-scope meta-shell${display.settings.motion === "reduced" ? " reduced-motion" : ""}`}
      data-cc-theme={theme}
      data-cc-density={display.settings.density}
      data-cc-variant={variant}
      data-testid="meerkat-console"
    >
      <SpriteSheet />
      {!layout.drawer && (
        <a
          className="shell__skip"
          href={`#${workspaceId}`}
          onClick={event => {
            event.preventDefault();
            event.currentTarget.ownerDocument.getElementById(workspaceId)?.focus({ preventScroll: true });
          }}
        >
          Skip to workspace
        </a>
      )}
      {gateway.strip}
      {allowScheduleLinks && !gateway.listed && rosterIsWhole && (
        <ScheduleLinkReview key={teamVisit} baseUrl={baseUrl} recipient={scheduleMember} openDraft={openScheduleDraft} />
      )}
      <ConsoleNotices
        panelErrors={panelState.errors}
        error={actionError}
        retirement={retirement}
        checkRetirement={() => { if (retirement) void checkRetirement(retirement); }}
        dismissRetirement={() => setRetirement(null)}
        update={bundleIsStale ? bundleNotice : null}
        dismiss={() => setActionError("")}
      />
      <Topbar
        connectionStatus={<ConsoleTransportStatus state={transportState} onRetry={() => setTransportRetry((value) => value + 1)} />}
        identity={identityChip}
        mobName={mobName}
        brandLabel={brand?.label}
        brandLogoUrl={brand?.logo_url}
        brandLogoAlt={brand?.logo_alt}
        mobStatus={mobStatus}
        environment={environmentLabel}
        theme={theme}
        onToggleTheme={toggleTheme}
        display={display.settings}
        displayChosen={Object.keys(display.chosen).length > 0}
        onChooseDisplay={display.choose}
        onResetDisplay={display.reset}
        sidebarCollapsed={maximized || sidebarCollapsed}
        railCollapsed={maximized || railCollapsed}
        railVisible={railVisible}
        onToggleSidebar={maximized ? () => {
          maximizePane(null);
          if (sidebarCollapsed) layout.toggleSidebar();
        } : layout.toggleSidebar}
        onToggleRail={maximized ? () => {
          maximizePane(null);
          if (railCollapsed) layout.toggleRail();
        } : layout.toggleRail}
      />
      <div
        ref={layout.attach}
        className="shell"
        data-console-workbench="root"
        data-layout={layout.layout}
        data-maximized={maximized || undefined}
        data-drawer={layout.drawer ?? undefined}
        data-rail-visible={railVisible}
        data-sidebar-collapsed={sidebarCollapsed ? "true" : "false"}
        data-rail-collapsed={railCollapsed ? "true" : "false"}
      >
        {layout.drawer && <button type="button" className="shell__backdrop" tabIndex={-1}
          aria-label="Close side panel" onClick={layout.dismiss} />}
        <DesignSidebar
          onExpand={layout.toggleSidebar}
          inactive={maximized || layout.drawer === "rail"}
          agents={sidebarAgents}
          selectedMemberId={focusedMemberId}
          recentActivity={timelineScope.activity.recent()}
          collapsed={sidebarCollapsed}
          visibleControls={visibleControls}
          customButtons={experience?.console_config?.sidebar?.buttons}
          customPanels={customPanels}
          onOpenCustomPanel={layout.drawer ? id => { layout.navigate(); openCustomPanel(id); } : openCustomPanel}
          grouping={experience?.console_config?.agent_list}
          storageNamespace={sidebarSectionNamespace}
          preferenceScope={sidebarPreferenceScope}
          pinnedAgentIds={pinnedAgentIds}
          onSelect={layout.drawer ? agent => { layout.navigate(); selectSidebarAgent(agent); } : selectSidebarAgent}
          onTogglePinnedAgent={togglePinnedAgent}
          onOpenControl={layout.drawer ? kind => { layout.navigate(); openSidebarControl(kind); } : openSidebarControl}
          onOpenOperatorPanel={layout.drawer ? id => { layout.navigate(); openOperatorPanel(id); } : openOperatorPanel}
          approvals={activeApprovals}
          onOpenApproval={layout.drawer ? id => { layout.navigate(); openApproval(id); } : openApproval}
          hostAttentionCount={hostAttention?.items.length || 0}
          attentionReplyCount={consoleAttention?.items.length || 0}
          mobs={consoleMobs}
          primaryMobId={primaryMobId}
          selectedMobId={chosenMobId}
          onSelectMob={chooseMob}
          onOpenMob={consoleTransport.openMob ? openMob : undefined}
          wakingMobIds={wakingMobIds}
          mobsLoaded={experience !== null && rosterIsWhole}
          mobOrdinals={mobOrdinals}
          questionSetCount={questionSets?.snapshot.sets.length || 0}
          questionSetStatus={questionSets?.snapshot.status}
          alertCount={countedAlerts(alerts?.snapshot.status, alerts?.snapshot.alerts.length ?? 0)}
          density={display.settings.density}
          activeControl={sidebarActiveControl}
          activeCustomPanelId={dock.focusedTarget?.kind === "custom/panel" ? dock.focusedTarget.payload.panelId : undefined}
          activeOperatorPanelId={dock.focusedTarget?.kind === "operator-panel" ? dock.focusedTarget.buttonId : undefined}
          openControls={sidebarOpenControls}
          navAttention={sidebarNavAttention}
        />
        <div className="shell__sizes" role="region" aria-label="Side panel sizes">
          {!sidebarCollapsed && layout.layout !== "phone" && (
            <PaneResizer side="sidebar" scope={browserPreferenceScope} />
          )}
          {railVisible && !railCollapsed && layout.layout === "desktop" && (
            <PaneResizer side="rail" scope={browserPreferenceScope} />
          )}
        </div>
        <main className="main" id={workspaceId} tabIndex={-1} inert={!!layout.drawer}>
          {/* Panels without a density of their own follow the Display density (B21). */}
          <PanelDensityDefaultProvider density={display.settings.density}>
          <MetaDock
            maximized={maximized}
            onMaximize={maximizePane}
            viewState={dock.viewState}
            agents={agents}
            renderPanelBody={renderPanelBody}
            customPanels={customPanels}
            sidebarButtons={sidebarButtons}
            visibleControls={visibleControls}
            onSelectTab={selectWorkspaceTab}
            onCloseTab={(id) => dock.closeTab(id)}
            onCreateTab={() => dock.createTab({ blank: true })}
            onFocusPanel={(id) => dock.focusPanel(id)}
            onSplitPanel={(id, dir) => dock.splitPanel(id, dir)}
            onClosePanel={(id) => dock.closePanel(id)}
            onResizeSplit={(id, ratio) => dock.resizeSplit(id, ratio)}
            onOpenTargetInPanel={(panelId, target) => {
              dock.focusPanel(panelId);
              // Pane-picker registrations are unbound until the host supplies
              // its current conversation context.
              if (target.kind === "custom/panel") {
                const definition = customPanels.find(panel => panel.id === target.payload.panelId);
                if (definition) openDockTarget(consoleCustomPanelTarget(definition, { conversation: panelSelection, scopeKey: sendScope }));
              } else if (target.kind === "operator-panel") {
                openOperatorPanel(target.buttonId);
              } else openDockTarget(target);
            }}
          />
          </PanelDensityDefaultProvider>
          {dock.focusedTarget?.kind !== "agent-chat" ? voiceBar() : null}
        </main>
        {railVisible ? (
          <SignalsRail
            routingOffered={visibleControls.includes("routing")}
            onExpand={layout.toggleRail}
            onNavigate={layout.drawer ? layout.navigate : undefined}
            frames={timelineScope.activity.recent()}
            collapsed={railCollapsed}
            filterPresets={railFilterPresets}
            approvals={activeApprovals?.requests}
            activePresetId={
              activeActivityPresetId || railConfig?.active_preset_id
            }
            emptyText={railConfig?.empty_text}
            watchedIdentities={watchedIdentities}
            agentDirectory={agentDirectory}
            onPresetChange={setActiveActivityPresetId}
            onOpenMemory={experience?.memory?.can_read === true && visibleControls.includes("memory") ? selectRailFrame : undefined}
          />
        ) : null}
      </div>
    </div>
    </AlertsProvider>
    </QuestionSetsProvider>
    </ApprovalViewerProvider>
    </HostDecideSourcesProvider>
    </PanelPreferencesProvider>
    </NavigationFocusProvider>
    </ConsoleNavigationProvider>
    </ActivityLedgerProvider>
    </AgentDirectoryProvider>
    </ConsolePanelsProvider>
    </ConsoleMcpAppsProvider>
  );
}
