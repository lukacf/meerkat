import React from "react";
import type {
  WorkGraphSnapshotResult,
  WorkGraphWireBinding,
  WorkGraphWireEdge,
  WorkGraphWireEvent,
  WorkGraphWireItem,
} from "../types";
import {
  WORKGRAPH_EVENTS_LIMIT,
  WORKGRAPH_OUTLINE_ROW_CAP,
  WORKGRAPH_SNAPSHOT_LIMIT,
  isWorkGraphTerminal,
  workGraphActivityDays,
  workGraphAge,
  workGraphBindingStateText,
  workGraphBindingStatusLabel,
  workGraphBindingTarget,
  workGraphBindingTargetLabel,
  workGraphBlockedByText,
  workGraphBlockedFoot,
  workGraphBlockerResolved,
  workGraphDefaultView,
  workGraphEventLine,
  workGraphEventSentence,
  workGraphGoalRevisionOf,
  workGraphItemOwner,
  workGraphProgressOpen,
  WORKGRAPH_WAITS_UNSEEN_TEXT,
  workGraphItemOwnerLabel,
  workGraphModeWord,
  workGraphStatusWord,
} from "../lib/workgraph-layout";
import { createWorkGraphProjection } from "../lib/workgraph-projection";
import type { WorkGraphActivityDay, WorkGraphModel } from "../lib/workgraph-layout";
import {
  WORKGRAPH_DEFAULT_FILTER,
  WORKGRAPH_NOBODY,
  createWorkGraphFilter,
  workGraphFilterCleared,
  workGraphFilterNarrows,
  workGraphFilterIsDefault,
  workGraphFilterShowFinished,
  workGraphFilterToggle,
  workGraphOutlineRows,
  workGraphScopeText,
} from "../lib/workgraph-filter";
import type { WorkGraphFacet, WorkGraphFilter, WorkGraphStatusChip } from "../lib/workgraph-filter";
import { workGraphEventsParams, workGraphLedgerNotice } from "../lib/workgraph-read";
import type { HistoryPreview, WorkGraphFinishedCounts } from "../lib/workgraph-read";
import { formatWorkGraphTimestamp } from "../lib/workgraph-time";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { RangePager, groupedPageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { useNavigationFocus } from "../lib/navigation-focus";
import {
  Button,
  Chip,
  DrawerLayout,
  EmptyState,
  FigureTile,
  FilterBar,
  GlanceStrip,
  ListRow,
  LoadingState,
  Notice,
  OverflowMenu,
  PanelBody,
  PanelHeader,
  PanelSection,
  PanelShell,
  ProgressRing,
  RelativeTime,
  RowList,
  StatusPill,
  StatusRow,
  TechnicalDetails,
  TechnicalId,
  IconButton,
  KitGlyph,
  cx,
  drawerLayoutCoversMain,
  formatAbsoluteTime,
  humanizeEnum,
  plural,
  priorityTone,
  standardPanelMenu,
  statusTone,
  useAgentDirectory,
  useNow,
  usePanelDensity,
  useShowTechnicalIds,
} from "../../../packages/console-components/src/panel-kit";
import type {
  MenuEntry,
  SummaryFact,
  TechnicalDetail,
  Tone,
} from "../../../packages/console-components/src/panel-kit";
import { StatusSquare } from "../../../packages/console-components/src/viz";
import type { VizRelation } from "../../../packages/console-components/src/viz";
import {
  WorkGraphActivityList,
  WorkGraphAgents,
  WorkGraphGraphView,
  WorkGraphItemDrawer,
  WorkGraphPerson,
  workGraphItemActions,
} from "./WorkGraphGraphView";
import type { WorkGraphActionHandlers, WorkGraphBindingHandlers, WorkGraphItemHandlers } from "./WorkGraphGraphView";

import { preferWorkCards } from "../lib/workgraph-overview";
import { DEFAULT_CARD_OPTIONS, type CardOptions, type CardView } from "./WorkGraphCards";
import type { CardBookmark } from "./WorkCardList";
import type { QueueScope } from "../lib/workgraph-queue";
import type { DispositionApi } from "../lib/workgraph-disposition";
import type { UpdateWait } from "./WorkGraphWait";
import { WorkGraphQueue, pendingHistory } from "./WorkGraphQueue";

export { WORKGRAPH_EVENTS_LIMIT, WORKGRAPH_SNAPSHOT_LIMIT };

export type WorkGraphViewMode = "tree" | "graph" | "cards" | "queue";

// Module-level so view choices survive dock remounts (same trick as the
// conversation card's expansion registries - dock panels are torn down and
// rebuilt on focus changes). A null view or critical path follows the
// default rule until the person chooses. The filters, and whether finished
// items are shown, are kept the same way: for as long as the page lives.
let workGraphViewModeMemory: WorkGraphViewMode | null = null;
let workGraphCardMemory = DEFAULT_CARD_OPTIONS;
let workGraphCriticalPathMemory: boolean | null = null;
let workGraphFilterMemory: WorkGraphFilter = WORKGRAPH_DEFAULT_FILTER;
let workGraphAllLinksMemory = false;
let workGraphHiddenRelationsMemory: readonly VizRelation[] = [];

/// The graph's link kinds in the order the menu lists them, with the words
/// the edges carry.
const WORKGRAPH_LINK_TOGGLES: ReadonlyArray<{ relation: VizRelation; label: string }> = [
  { relation: "blocks", label: "Show blocks links" },
  { relation: "related", label: "Show related links" },
  { relation: "parent", label: "Show also-under links" },
];

/// The tone each status chip's mark carries.
const WORKGRAPH_CHIP_TONES: Record<WorkGraphStatusChip, Tone | undefined> = {
  in_progress: "live",
  blocked: "warn",
  ready: "ok",
  completed: undefined,
  cancelled: undefined,
  failed: "crit",
};

/// The activity of a host that hands the events over with the items: what
/// it handed over is all there is to show, as before.
const HOST_READ_ACTIVITY: WorkGraphActivityState = { state: "read", cut: false, readAt: null, fromStart: true };
/// An item opened within this long of a read of the events shows that read.
const WORKGRAPH_ACTIVITY_FRESH_MS = 30_000;

/// How the read of the ledger's events stands. The events are read when a
/// person asks for the activity or opens an item, never with the items.
export interface WorkGraphActivityState {
  /// "unread": not read yet. "reading": a read is under way (`events` holds
  /// what an earlier read gave). "read": `events` is what was read.
  /// "failed": the last read failed.
  state: "unread" | "reading" | "read" | "failed";
  /// The read is not the whole recent window (lib/workgraph-read): newer
  /// events may exist than the ones in `events`.
  cut: boolean;
  /// When the events were last read (epoch ms); null before a read.
  readAt: number | null;
  /// The read began at the start of the ledger, so it holds every event
  /// there is unless it was cut. Absent or false: it began some way behind
  /// the ledger's newest event, and an empty answer says only that the
  /// recent window holds none.
  fromStart?: boolean;
}

/// Panel state assembled by ConsoleApp from its reads. `denied` is a -32030
/// access outcome (rendered as "no access", never as an empty store);
/// `unavailable` means no WorkGraph service is configured on the runtime.
export interface WorkGraphPanelData {
  operational?: boolean;
  supportsDisposition?: boolean;
  supportsWaitNote?: boolean;
  items: WorkGraphWireItem[];
  edges: WorkGraphWireEdge[];
  attention: WorkGraphWireBinding[];
  events: WorkGraphWireEvent[];
  capturedAt: string | null;
  /// The snapshot's ready_item_ids; null or absent on runtimes that do not
  /// send them (the panel then derives readiness itself).
  readyItemIds?: string[] | null;
  /// Items kept open by id, outside the snapshot's readiness set.
  outsideSnapshotIds?: string[];
  /// The read was cut: more items exist than `items` holds.
  truncated?: boolean;
  /// More snapshot pages are available, or the ledger moved during the read.
  more?: boolean;
  moved?: boolean;
  readingMore?: boolean;
  /** A person requested a fresh snapshot, including the finished counts. */
  refreshing?: boolean;
  /// Initial page only. Wait for the ledger before requesting activity
  /// or dropping saved goals which may still appear on the next page.
  opening?: boolean;
  historyPreview?: HistoryPreview;
  /// Items of every status matching before the limit, when finished rows
  /// were read and the runtime reports it.
  total?: number | null;
  /// Unfinished items the runtime holds, when it says.
  liveTotal?: number | null;
  /// Every unfinished item is held (lib/workgraph-read). Absent: not known
  /// to be.
  liveComplete?: boolean;
  /// Whether `items` includes finished ones. False: the working set alone
  /// was read, and `finishedCounts` says how many finished items the
  /// runtime holds. Absent: `items` is everything the host read.
  finishedHeld?: boolean;
  /// The runtime's counts while finished items are hidden or incomplete.
  /// Null when it gave none.
  finishedCounts?: WorkGraphFinishedCounts | null;
  /// Items a pane asked its host to keep (`onKeepItem`) that the runtime did
  /// not give by id: a pane that has one of them open closes it.
  unreadableItemIds?: string[];
  /// How the read of `events` stands. Absent: `events` is what the host
  /// read, and the panel asks for no other.
  activity?: WorkGraphActivityState;
  unavailable: boolean;
  denied: boolean;
  error: string | null;
}

interface WorkGraphPanelProps extends WorkGraphActionHandlers {
  updateWait?: UpdateWait;
  observer?: string;
  disposition?: DispositionApi;
  /** The team picker, when the console serves more than one team; shown
   * next to the title. */
  runtimeControl?: React.ReactNode;
  data: WorkGraphPanelData;
  canManage: boolean;
  onRefresh: () => void;
  onReadMore?: () => void;
  /** Called when a person starts or stops asking for finished items (all of
   * them, or one goal's): the host reads their rows while it is true for
   * any pane. `pane` names the panel that asks; a pane that closes says
   * false. */
  onWantFinished?: (want: boolean, pane: string, failures?: boolean) => void;
  /** Called with the item a person has open in this pane (null: none): the
   * host keeps that item among the items whatever its status, reading it
   * by its id when its read of the items does not hold it. */
  onKeepItem?: (itemId: string | null, pane: string) => void;
  /** Called when a person asks for the activity or opens an item: the host
   * reads the ledger's events. */
  onReadActivity?: () => void;
}

export interface WorkGraphPanelTreeRow {
  item: WorkGraphWireItem;
  itemId: string;
  depth: number;
}

/// DFS order over parent edges (WorkEdge kind "parent" runs child→parent).
/// Roots first (by created_at, then id), children indented under parents;
/// items with a parent edge to an unknown item render as roots, and items
/// caught in a parent cycle are visited from where the cycle is entered.
export function buildWorkGraphPanelTree(
  items: WorkGraphWireItem[],
  edges: WorkGraphWireEdge[],
): WorkGraphPanelTreeRow[] {
  const byId = new Map<string, WorkGraphWireItem>();
  for (const item of items) {
    if (typeof item.id === "string" && item.id) byId.set(item.id, item);
  }
  const parentOf = new Map<string, string>();
  for (const edge of edges) {
    if (edge.kind !== "parent") continue;
    if (
      typeof edge.from_id === "string" && edge.from_id
      && typeof edge.to_id === "string" && edge.to_id
      && edge.from_id !== edge.to_id
      // Multiple parents per child are allowed upstream; placement is
      // first-parent-wins, matching the inline card fold.
      && !parentOf.has(edge.from_id)
    ) {
      parentOf.set(edge.from_id, edge.to_id);
    }
  }
  const childrenOf = new Map<string, string[]>();
  const roots: string[] = [];
  for (const id of byId.keys()) {
    const parent = parentOf.get(id);
    if (parent && byId.has(parent)) {
      const children = childrenOf.get(parent) || [];
      children.push(id);
      childrenOf.set(parent, children);
    } else {
      roots.push(id);
    }
  }
  const sortIds = (ids: string[]): string[] => (
    [...ids].sort((left, right) => {
      const leftKey = byId.get(left)?.created_at || "";
      const rightKey = byId.get(right)?.created_at || "";
      if (leftKey !== rightKey) return leftKey < rightKey ? -1 : 1;
      return left < right ? -1 : left === right ? 0 : 1;
    })
  );
  const rows: WorkGraphPanelTreeRow[] = [];
  const visited = new Set<string>();
  const visit = (start: string, startDepth: number) => {
    // Iterative, so a deep chain cannot overflow the stack.
    const stack: Array<[string, number]> = [[start, startDepth]];
    while (stack.length > 0) {
      const [id, depth] = stack.pop()!;
      if (visited.has(id)) continue;
      visited.add(id);
      const item = byId.get(id);
      if (!item) continue;
      rows.push({ item, itemId: id, depth });
      const children = sortIds(childrenOf.get(id) || []);
      for (let index = children.length - 1; index >= 0; index -= 1) stack.push([children[index], depth + 1]);
    }
  };
  for (const root of sortIds(roots)) visit(root, 0);
  // A parent cycle has no root: enter it at its oldest item.
  for (const id of sortIds([...byId.keys()])) {
    if (!visited.has(id)) visit(id, 0);
  }
  return rows;
}

/// Kept under the panel's historical export name; the single definition of
/// the precedence chain lives in workgraph-layout.ts so the outline rows, the
/// graph cards and the drawer cannot drift apart.
export function workGraphOwnerLabelOf(item: WorkGraphWireItem): string {
  return workGraphItemOwnerLabel(item);
}

/// `meta/workgraph/events` params for the recent-events window; kept under
/// the panel's historical export name (lib/workgraph-read holds it).
export { workGraphEventsParams };

/// The panel renders the tail newest-first; upstream delivers ascending.
export function workGraphEventsNewestFirst(events: WorkGraphWireEvent[]): WorkGraphWireEvent[] {
  return [...events].reverse();
}

/// The cut one snapshot read reports, for the panel's notice: whether more
/// items match than the page holds, and how many match. The server's own
/// `truncated` decides; only a runtime that predates the field leaves it to
/// the page size, where a full page may have more behind it.
export function workGraphSnapshotCut(
  snapshot: Pick<WorkGraphSnapshotResult, "truncated" | "total_items"> | null | undefined,
  itemCount: number,
): { truncated: boolean; total: number | null } {
  return {
    truncated:
      typeof snapshot?.truncated === "boolean"
        ? snapshot.truncated
        : itemCount >= WORKGRAPH_SNAPSHOT_LIMIT,
    total: typeof snapshot?.total_items === "number" ? snapshot.total_items : null,
  };
}

/// Sequences overlapping refreshes: `begin()` returns an `isCurrent` probe
/// that goes false the moment a newer refresh begins, so a stale resolution
/// never overwrites a fresher snapshot.
export function createWorkGraphRefreshSequencer(): { begin: () => () => boolean } {
  let latest = 0;
  return {
    begin() {
      latest += 1;
      const token = latest;
      return () => token === latest;
    },
  };
}

/// The header summary in plain text: "9 items · 3 in progress · 1 blocked".
export function workGraphSummary(items: WorkGraphWireItem[]): string {
  if (items.length === 0) return "No work items";
  let inProgress = 0;
  let blocked = 0;
  let failed = 0;
  for (const item of items) {
    if (item.status === "in_progress") inProgress += 1;
    else if (item.status === "blocked") blocked += 1;
    else if (item.status === "failed") failed += 1;
  }
  return [
    plural(items.length, "item"),
    inProgress ? `${inProgress.toLocaleString()} in progress` : null,
    blocked ? `${blocked.toLocaleString()} blocked` : null,
    failed ? `${failed.toLocaleString()} failed` : null,
  ].filter(Boolean).join(" · ");
}

export interface WorkGraphGoalProgress {
  total: number;
  completed: number;
  inProgress: number;
  blocked: number;
  failed: number;
}

export interface WorkGraphGoalGroup {
  root: WorkGraphPanelTreeRow;
  /// The rendered descendants, in tree order.
  children: WorkGraphPanelTreeRow[];
  /// A goal too large for one page repeats its heading over each slice.
  part?: { start: number; total: number };
  /// Over every descendant, rendered or not.
  progress: WorkGraphGoalProgress;
}

/// One group per root of the tree: the root, its descendants and progress
/// over them. Rows from `visibleCount` on are past the panel's row cap: they
/// are not rendered, but still count toward their goal's progress.
export function groupWorkGraphTree(
  rows: WorkGraphPanelTreeRow[],
  visibleCount: number = rows.length,
): WorkGraphGoalGroup[] {
  const groups: WorkGraphGoalGroup[] = [];
  let current: WorkGraphGoalGroup | null = null;
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index];
    if (row.depth === 0) {
      current = index < visibleCount
        ? { root: row, children: [], progress: { total: 0, completed: 0, inProgress: 0, blocked: 0, failed: 0 } }
        : null;
      if (current) groups.push(current);
      continue;
    }
    if (!current) continue;
    const progress = current.progress;
    progress.total += 1;
    if (row.item.status === "completed") progress.completed += 1;
    else if (row.item.status === "in_progress") progress.inProgress += 1;
    else if (row.item.status === "blocked") progress.blocked += 1;
    else if (row.item.status === "failed") progress.failed += 1;
    if (index < visibleCount) current.children.push(row);
  }
  return groups;
}

/// For each item, the titles of the blockers that still block it. A
/// "blocks" edge runs from the blocker to the item it blocks; only a present
/// and completed blocker resolves (an absent, cancelled or failed one still
/// blocks, as the server's readiness rule says).
export function workGraphBlockersOf(
  items: readonly WorkGraphWireItem[],
  edges: readonly WorkGraphWireEdge[],
): Map<string, string[]> {
  const byId = new Map<string, WorkGraphWireItem>();
  for (const item of items) {
    if (typeof item.id === "string" && item.id) byId.set(item.id, item);
  }
  const blockers = new Map<string, string[]>();
  const seen = new Set<string>();
  for (const edge of edges) {
    if (edge.kind !== "blocks" || !edge.from_id || !edge.to_id || edge.from_id === edge.to_id) continue;
    const key = `${edge.from_id}>${edge.to_id}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const blocker = byId.get(edge.from_id);
    if (workGraphBlockerResolved(blocker)) continue;
    const titles = blockers.get(edge.to_id) || [];
    titles.push(blocker ? blocker.title || "Untitled work item" : "an item outside this view");
    blockers.set(edge.to_id, titles);
  }
  return blockers;
}

interface OutlinePage {
  start: number;
  end: number;
  groups: WorkGraphGoalGroup[];
}

/// Pack whole goals together. If even one goal needs several pages, keep
/// its heading on each one, counting that heading just once in the ranges.
export function workGraphOutlinePages(groups: WorkGraphGoalGroup[]): OutlinePage[] {
  const pages: OutlinePage[] = [];
  let used = 0;
  let end = 0;
  for (const group of groups) {
    const total = group.children.length;
    const capacity = WORKGRAPH_OUTLINE_ROW_CAP - 1;
    for (let start = 0; start < Math.max(1, total); start += capacity) {
      const shown = Math.min(capacity, total - start);
      if (!pages.length || used + shown + 1 > WORKGRAPH_OUTLINE_ROW_CAP) {
        pages.push({ start: end, end, groups: [] });
        used = 0;
      }
      const page = pages[pages.length - 1];
      page.groups.push(total > capacity
        ? { ...group, part: { start, total }, children: group.children.slice(start, start + shown) }
        : group);
      used += 1 + shown;
      end += shown + (start === 0 ? 1 : 0);
      page.end = end;
    }
  }
  return pages;
}

export const __workGraphPanelTest = {
  buildWorkGraphPanelTree,
  workGraphBindingStatusLabel,
  workGraphBindingTargetLabel,
  workGraphEventLine,
  workGraphOwnerLabelOf,
  workGraphGoalRevisionOf,
  workGraphEventsParams,
  workGraphEventsNewestFirst,
  workGraphSnapshotCut,
  createWorkGraphRefreshSequencer,
  workGraphModeWord,
  workGraphBindingStateText,
  workGraphBindingTarget,
  workGraphSummary,
  groupWorkGraphTree,
  workGraphBlockersOf,
  workGraphEventSentence,
  /// The choices the panel keeps for the page, put back to their defaults:
  /// a row starts as a page that was just opened does.
  resetPageMemory(): void {
    workGraphViewModeMemory = null;
    workGraphCardMemory = DEFAULT_CARD_OPTIONS;
    workGraphCriticalPathMemory = null;
    workGraphFilterMemory = WORKGRAPH_DEFAULT_FILTER;
    workGraphAllLinksMemory = false;
    workGraphHiddenRelationsMemory = [];
  },
};

// ── Rendering ────────────────────────────────────────────────────────────

function PriorityChip({ priority, className }: { priority: string | undefined; className?: string }) {
  const tone = priorityTone(priority);
  if (!tone) return null;
  return (
    <Chip tone={tone} outline={tone === "crit"} className={className}>
      {humanizeEnum(priority)}
    </Chip>
  );
}

/// Tree guides and indentation stop deepening past this depth.
const MAX_INDENT_DEPTH = 8;

/// One row of the Outline, as a person reads it: the title, what the item
/// waits on, then its status, priority, holder and age. A click opens the
/// item's drawer. A context row (kept only to place a row under it) is
/// quiet and offers no action.
function ItemRow({
  row,
  context,
  selected,
  onOpen,
  blockers,
  ready,
  waitsUnseen,
  bindings,
  canManage,
  handlers,
  bindingHandlers,
  goalRevisionOf,
}: {
  row: WorkGraphPanelTreeRow;
  context?: boolean;
  selected?: boolean;
  onOpen?: (itemId: string) => void;
  blockers?: string[];
  ready?: boolean;
  /// The runtime says the item waits, on an item the panel does not hold.
  waitsUnseen?: boolean;
  bindings: WorkGraphWireBinding[];
  canManage: boolean;
  handlers: WorkGraphItemHandlers;
  bindingHandlers: WorkGraphBindingHandlers;
  goalRevisionOf: (binding: WorkGraphWireBinding) => number | undefined;
}) {
  const directory = useAgentDirectory();
  const now = useNow();
  const { item, itemId, depth } = row;
  const status = item.status || "open";
  const owner = workGraphItemOwner(item, directory);
  const actions = context ? null : workGraphItemActions(item, itemId, canManage, handlers);
  const age = workGraphAge(item.created_at, Math.floor(now / 60_000) * 60_000);
  return (
    <ListRow
      dense
      className={cx("workgraph-row", context && "is-context")}
      testId={`workgraph-panel-item:${itemId}`}
      dataAttributes={{
        "data-status": status,
        "data-depth": String(Math.min(depth, MAX_INDENT_DEPTH)),
        "data-context": context ? "true" : undefined,
      }}
      onActivate={onOpen ? () => onOpen(itemId) : undefined}
      selected={selected}
      lead={<StatusSquare status={status} size={12} />}
      title={item.title || "Untitled work item"}
      titleAttr={item.description || item.title || undefined}
      subtitle={isWorkGraphTerminal(status)
        ? undefined
        : ready && status === "in_progress" ? "Lease expired · Ready to reclaim"
          : blockers?.length ? workGraphBlockedByText(blockers) : waitsUnseen ? WORKGRAPH_WAITS_UNSEEN_TEXT : undefined}
      meta={(
        <>
          {/* The status word comes first so a narrow pane, which keeps only
              the first meta item, still says it; CSS orders it last. */}
          <span className="workgraph-row__status">{workGraphStatusWord(status)}</span>
          <PriorityChip priority={item.priority} className="workgraph-row__priority" />
          {owner ? (
            <WorkGraphPerson person={owner} avatar={18} className="workgraph-row__owner" />
          ) : isWorkGraphTerminal(status) ? null : (
            <span className="workgraph-row__owner workgraph-row__unassigned">Unassigned</span>
          )}
          {age ? (
            <span className="workgraph-row__age" title={item.created_at ? `Created ${formatAbsoluteTime(item.created_at)}` : undefined}>
              {age}
            </span>
          ) : null}
        </>
      )}
      actions={actions ?? undefined}
    >
      {bindings.length ? (
        <WorkGraphAgents
          className="workgraph-row__bindings"
          bindings={bindings}
          goalRevisionOf={goalRevisionOf}
          canManage={canManage}
          handlers={bindingHandlers}
        />
      ) : null}
    </ListRow>
  );
}

/// What a goal card offers for the finished items under it: how many are
/// not listed (null while the finished rows are not held and so not
/// counted), and whether the goal's own are opened.
interface GoalFinished {
  hidden: number | null;
  opened: boolean;
  onToggle: () => void;
}

function GoalCard({
  group,
  model,
  context,
  isContext,
  selectedId,
  onOpen,
  bindings,
  bindingsOf,
  blockers,
  canManage,
  finished,
  handlers,
  bindingHandlers,
  goalRevisionOf,
}: {
  group: WorkGraphGoalGroup;
  model: WorkGraphModel;
  /// The goal is listed only to place an item under it.
  context: boolean;
  isContext: (itemId: string) => boolean;
  /// The item whose drawer is open, if any.
  selectedId: string | null;
  /// Opens an item's drawer.
  onOpen: (itemId: string) => void;
  bindings: WorkGraphWireBinding[];
  bindingsOf: (itemId: string) => WorkGraphWireBinding[];
  blockers: Map<string, string[]>;
  canManage: boolean;
  /// Offered when finished items under the goal are not listed, or are
  /// listed because the goal was opened.
  finished: GoalFinished | null;
  handlers: WorkGraphItemHandlers;
  bindingHandlers: WorkGraphBindingHandlers;
  goalRevisionOf: (binding: WorkGraphWireBinding) => number | undefined;
}) {
  const directory = useAgentDirectory();
  const { item, itemId } = group.root;
  const status = item.status || "open";
  const owner = workGraphItemOwner(item, directory);
  const actions = context ? null : workGraphItemActions(item, itemId, canManage, handlers);
  const goalBlockers = blockers.get(itemId);
  const frame = model.frames.find((candidate) => candidate.id === itemId);
  // The graph's frame counts the same items (cancelled ones are not part of
  // the goal's work); the tree's own count is the fallback.
  const progress = frame?.progress ?? group.progress;
  const technical: TechnicalDetail[] = [{ label: "Work item ID", value: itemId }];
  for (const binding of bindings) {
    if (binding.binding_id) technical.push({ label: "Attention binding ID", value: binding.binding_id });
    if (binding.target?.session_id) technical.push({ label: "Session ID", value: binding.target.session_id });
  }
  return (
    <article
      className={cx("workgraph-goal", context && "is-context", selectedId === itemId && "is-selected")}
      data-testid={`workgraph-panel-item:${itemId}`}
      data-status={status}
      data-state={frame?.state}
      data-context={context ? "true" : undefined}
    >
      <div className="workgraph-goal__head">
        <div className="workgraph-goal__name">
          <KitGlyph name="flag" className="workgraph-goal__flag" />
          <h3 className="workgraph-goal__title" title={item.description || item.title || undefined}>
            <button
              type="button"
              className="workgraph-goal__open"
              aria-current={selectedId === itemId ? "true" : undefined}
              data-testid={`workgraph-goal-open:${itemId}`}
              onClick={() => onOpen(itemId)}
            >
              {item.title || "Untitled work item"}
            </button>
          </h3>
        </div>
        {progress.total > 0 ? (
          <span className="workgraph-goal__progress">
            {/* How much of a goal is done is known only with its finished
                items held: without them the card counts its open ones. */}
            {model.historyComplete ? (
              <ProgressRing
                done={progress.completed}
                inProgress={progress.inProgress}
                blocked={progress.blocked}
                total={progress.total}
                size={16}
              />
            ) : null}
            {model.historyComplete
              ? `${progress.completed.toLocaleString()} of ${progress.total.toLocaleString()} done`
              : `${workGraphProgressOpen(progress).toLocaleString()} open`}
          </span>
        ) : null}
        {group.part ? (
          <span className="workgraph-goal__part">
            Items {(group.part.start + 1).toLocaleString()}–{(group.part.start + group.children.length).toLocaleString()} of {group.part.total.toLocaleString()}
          </span>
        ) : null}
        <span className="workgraph-goal__chips">
          <PriorityChip priority={item.priority} />
          {status === "in_progress" && model.items.get(itemId)?.ready ? <StatusPill tone="ok">Ready to reclaim</StatusPill> : null}
          <StatusPill tone={statusTone(status)}>{workGraphStatusWord(status)}</StatusPill>
        </span>
        {actions ? <span className="workgraph-goal__actions">{actions}</span> : null}
        {owner ? <WorkGraphPerson person={owner} avatar={18} className="workgraph-goal__owner" /> : null}
      </div>
      {goalBlockers?.length && !isWorkGraphTerminal(status) ? (
        <p className="workgraph-goal__blocked">{workGraphBlockedByText(goalBlockers)}</p>
      ) : model.items.get(itemId)?.waitsUnseen ? (
        <p className="workgraph-goal__blocked">{WORKGRAPH_WAITS_UNSEEN_TEXT}</p>
      ) : null}
      {bindings.length ? (
        <WorkGraphAgents
          className="workgraph-goal__bindings"
          bindings={bindings}
          goalRevisionOf={goalRevisionOf}
          canManage={canManage}
          handlers={bindingHandlers}
        />
      ) : null}
      {group.children.length ? (
        <RowList className="workgraph-goal__items">
          {group.children.map((row) => (
            <ItemRow
              key={row.itemId}
              row={row}
              context={isContext(row.itemId)}
              selected={selectedId === row.itemId}
              onOpen={onOpen}
              blockers={blockers.get(row.itemId)}
              ready={model.items.get(row.itemId)?.ready}
              waitsUnseen={model.items.get(row.itemId)?.waitsUnseen}
              bindings={bindingsOf(row.itemId)}
              canManage={canManage}
              handlers={handlers}
              bindingHandlers={bindingHandlers}
              goalRevisionOf={goalRevisionOf}
            />
          ))}
        </RowList>
      ) : null}
      <div className="workgraph-goal__foot">
        {finished ? (
          <Button
            size="sm"
            variant="ghost"
            aria-expanded={finished.opened}
            data-testid={`workgraph-goal-finished:${itemId}`}
            onClick={finished.onToggle}
          >
            {finished.opened
              ? "Hide finished items"
              : finished.hidden === null ? "Show finished items" : `Show ${plural(finished.hidden, "finished item")}`}
          </Button>
        ) : null}
        <TechnicalDetails className="workgraph-goal__tech" items={technical}
          summary={technical.length === 1 ? "Item ID" : "Technical details"} showCount={technical.length > 1} />
      </div>
    </article>
  );
}

/// Items created and closed per day as paired bars (created in the mid
/// ink, closed in the full ink), with a zero tick for empty days.
function ActivityBars({ days }: { days: readonly WorkGraphActivityDay[] }) {
  const max = Math.max(1, ...days.map((day) => Math.max(day.created, day.closed)));
  const height = 28;
  const bar = 6;
  const slot = 2 * bar + 10;
  const width = days.length * slot;
  const label = `Items created and closed per day over the last ${days.length} days: ${days
    .map((day) => `${new Date(day.start).toLocaleDateString(undefined, { weekday: "short" })} ${day.created} created, ${day.closed} closed`)
    .join("; ")}`;
  const heightOf = (value: number) => (value > 0 ? Math.max(2, Math.round((value / max) * height)) : 0);
  return (
    <svg
      className="workgraph-strip__bars"
      width={width}
      height={height + 2}
      // The console's icon reset sizes every svg to 16 px; this one is a chart.
      style={{ width, height: height + 2 }}
      viewBox={`0 0 ${width} ${height + 2}`}
      role="img"
      aria-label={label}
    >
      <line className="workgraph-strip__base" x1={0} x2={width} y1={height + 0.5} y2={height + 0.5} />
      {days.map((day, index) => {
        const x = index * slot + 4;
        const created = heightOf(day.created);
        const closed = heightOf(day.closed);
        return (
          <g key={day.start}>
            {created ? <rect className="workgraph-strip__created" x={x} y={height - created} width={bar} height={created} rx={1} /> : (
              <rect className="workgraph-strip__zero" x={x} y={height - 1} width={bar} height={1} />
            )}
            {closed ? <rect className="workgraph-strip__closed" x={x + bar + 1} y={height - closed} width={bar} height={closed} rx={1} /> : (
              <rect className="workgraph-strip__zero" x={x + bar + 1} y={height - 1} width={bar} height={1} />
            )}
          </g>
        );
      })}
    </svg>
  );
}

/// What the activity shows before the ledger's events were read: the offer
/// to read them, the read under way, or its failure. Null once a read gave
/// an answer to show.
function activityOffer(activity: WorkGraphActivityState, onRead: (() => void) | undefined): React.ReactNode {
  if (activity.state === "read" || activity.readAt !== null) return null;
  if (activity.state === "reading") {
    return <span className="workgraph-strip__none" data-testid="workgraph-activity-reading">Reading activity…</span>;
  }
  const label = activity.state === "failed" ? "Try again" : "Show activity";
  return (
    <>
      <span className={cx("workgraph-strip__none", activity.state === "unread" && onRead && "is-prompt")}>
        {activity.state === "failed" ? "Activity could not be read." : "Not read yet."}
      </span>
      {onRead ? (
        <Button size="sm" variant="ghost" className="workgraph-strip__read" data-testid="workgraph-activity-read"
          aria-label={label} title={label} onClick={onRead}>
          {activity.state === "failed" ? label : <><KitGlyph name="clock" /> <span>{label}</span></>}
        </Button>
      ) : null}
    </>
  );
}

/// What a read of the events that gave none says. A read that was cut did
/// not reach the end: never "no activity". A read that began behind the
/// ledger's newest event says only that the recent window holds none (the
/// ledger's mark also counts events that are not shown, so the window can
/// be empty on a ledger with a history). Only a read from the start of the
/// ledger says that nothing happened yet.
function noActivityText(activity: WorkGraphActivityState): string {
  if (activity.cut) return "Activity was not read in full.";
  return activity.fromStart ? "No activity yet" : "No activity in the recent window.";
}

/// The strip under the graph: a week of created and closed items, the
/// latest two events, and the way to the full activity. The ledger's events
/// are read when a person asks, so until then the strip offers the read.
function ActivityStrip({
  events,
  activity,
  onRead,
  titleOf,
  onShowAll,
  showingAll,
}: {
  events: readonly WorkGraphWireEvent[];
  activity: WorkGraphActivityState;
  onRead?: () => void;
  titleOf: (itemId: string) => string | undefined;
  onShowAll: () => void;
  showingAll: boolean;
}) {
  const directory = useAgentDirectory();
  const now = useNow();
  const minute = Math.floor(now / 60_000);
  const days = React.useMemo(() => workGraphActivityDays(events, minute * 60_000, 7), [events, minute]);
  const latest = events.slice(0, 2);
  const offer = activityOffer(activity, onRead && (() => {
    onShowAll();
    onRead();
  }));
  if (offer) {
    return (
      <div className="workgraph-strip is-unread" data-testid="workgraph-activity-strip">
        <div className="workgraph-strip__chart">
          <span className="workgraph-strip__label">Activity</span>
        </div>
        <div className="workgraph-strip__latest">
          {showingAll ? (
            <Button size="sm" variant="ghost" className="workgraph-strip__all" aria-pressed onClick={onShowAll}>
              Hide activity
            </Button>
          ) : offer}
        </div>
      </div>
    );
  }
  return (
    <div className="workgraph-strip" data-testid="workgraph-activity-strip">
      <div className="workgraph-strip__chart">
        <span className="workgraph-strip__label">Activity · 7 days</span>
        <ActivityBars days={days} />
        <span className="workgraph-strip__legend" aria-hidden="true">
          <span className="workgraph-strip__key is-created" />created
          <span className="workgraph-strip__key is-closed" />closed
        </span>
      </div>
      <div className="workgraph-strip__latest">
        {activity.state === "failed" ? (
          <span className="workgraph-history__warning" role="status">Refresh failed</span>
        ) : null}
        {latest.length === 0 ? <span className="workgraph-strip__none">{noActivityText(activity)}</span> : latest.map((event, index) => (
          <span key={`${event.seq ?? index}`} className="workgraph-strip__event">
            <span className="workgraph-strip__sentence">{workGraphEventSentence(event, { titleOf, directory })}</span>
            {" · "}
            <RelativeTime value={event.at} />
          </span>
        ))}
        {events.length > 0 ? (
          <Button size="sm" variant="ghost" className="workgraph-strip__all" aria-pressed={showingAll} data-testid="workgraph-activity-all" onClick={onShowAll}>
            {showingAll ? "Hide activity" : `Show all activity (${events.length})`}
          </Button>
        ) : null}
        {onRead ? (
          <span className="workgraph-strip__asof">
            {activity.readAt !== null ? <>read <RelativeTime value={new Date(activity.readAt).toISOString()} />{" · "}</> : null}
            <Button
              size="sm"
              variant="ghost"
              data-testid="workgraph-activity-reread"
              aria-label={activity.state === "reading" ? "Reading activity" : "Read activity again"}
              title={activity.state === "reading" ? "Reading activity" : "Read activity again"}
              disabled={activity.state === "reading"}
              onClick={onRead}
            >
              <KitGlyph name="refresh" className="workgraph-strip__refresh" />
              <span>{activity.state === "reading" ? "Reading…" : "Read again"}</span>
            </Button>
          </span>
        ) : null}
      </div>
    </div>
  );
}

/// Null before layout, zero when the pane is hidden. Only a positive
/// measurement can establish the default view.
function useMeasuredWidth(ref: React.RefObject<HTMLElement | null>): number | null {
  const [width, setWidth] = React.useState<number | null>(null);
  React.useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return undefined;
    const apply = (next: number) => setWidth((current) => {
      const value = next > 0 ? Math.round(next) : 0;
      return current === value ? current : value;
    });
    apply(element.getBoundingClientRect().width);
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver((entries) => {
      const box = entries[entries.length - 1]?.contentRect;
      if (box) apply(box.width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return width;
}

function startOfToday(now: number): number {
  const day = new Date(now);
  day.setHours(0, 0, 0, 0);
  return day.getTime();
}

export function WorkGraphPanel({
  runtimeControl,
  updateWait,
  observer,
  disposition,
  data,
  canManage,
  onRefresh,
  onReadMore,
  onWantFinished,
  onKeepItem,
  onReadActivity,
  onClaim,
  onUnblock,
  onClose,
  onRelease,
  canRelease,
  onGoalConfirm,
  onGoalRequestClose,
  onAttentionPause,
  onAttentionResume,
  onAttentionReassign,
  reassignChoices,
}: WorkGraphPanelProps): React.JSX.Element {
  const directory = useAgentDirectory();
  const now = useNow();
  const [density, setDensity] = usePanelDensity("workgraph");
  const [showTechnicalIds, setShowTechnicalIds] = useShowTechnicalIds("workgraph");
  // Whether the items include finished ones. A host that reads the working
  // set alone says so, with the runtime's counts of the finished items.
  const finishedHeld = data.finishedHeld !== false;
  const project = React.useMemo(createWorkGraphProjection, []);
  const projection = React.useMemo(
    () => project({
      items: data.items,
      edges: data.edges,
      attention: data.attention,
      readyItemIds: data.readyItemIds,
      outsideSnapshotIds: data.outsideSnapshotIds,
      capturedAt: data.capturedAt,
      finishedHeld,
      truncated: data.truncated,
      liveComplete: data.liveComplete !== false,
    }),
    [project, data.items, data.edges, data.attention, data.readyItemIds, data.outsideSnapshotIds,
      data.capturedAt, finishedHeld, data.truncated, data.liveComplete],
  );
  const { summary: counts, criticalPath } = projection;
  const liveCount = counts.total - counts.completed - counts.cancelled - counts.failed;
  const measureRef = React.useRef<HTMLDivElement | null>(null);
  const width = useMeasuredWidth(measureRef);
  // What is shown: open work unless the person asks for finished items too,
  // narrowed by their filters. The Queue has separate scopes and search.
  const [filter, setFilterState] = React.useState<WorkGraphFilter>(workGraphFilterMemory);
  const [filtersOpen, setFiltersOpen] = React.useState(false);
  const [cardSummary, setCardSummary] = React.useState(false);
  const filterCount = filter.statuses.length + filter.holders.length + filter.labels.length + filter.priorities.length;
  const [outlinePage, setOutlinePage] = React.useState(0);
  const listRef = React.useRef<HTMLDivElement>(null);
  const firstRow = () => {
    const list = listRef.current?.parentElement;
    if (list) list.scrollTop = 0;
  };
  const setFilter = (next: WorkGraphFilter) => {
    if (next.openedGoals === filter.openedGoals) {
      setOutlinePage(0);
      firstRow();
    }
    if (viewMode === "cards" && next.openedGoals === filter.openedGoals) {
      if (selectedId) setSelectedId(null);
      if (focusChoice) setFocusChoice(null);
    }
    workGraphFilterMemory = next;
    setFilterState(next);
  };
  const [viewChoice, setViewChoice] = React.useState<WorkGraphViewMode | null>(workGraphViewModeMemory);
  const [queueScope, setQueueScope] = React.useState<QueueScope>("current");
  const [cardOptions, setCardOptions] = React.useState<CardOptions>(workGraphCardMemory);
  const cardBookmark = React.useRef<CardBookmark | null>(null);
  const browseGroup = React.useRef<(() => boolean) | null>(null);
  const cardView: CardView = {
    options: cardOptions,
    bookmark: cardBookmark,
    change(patch) {
      const next = { ...cardOptions, ...patch };
      if (!next.group) next.outsideGoals = undefined;
      // Keep display preferences for the page. A group belongs to one
      // ledger, so never carry its identity to another panel or host.
      workGraphCardMemory = { ...next, group: undefined, outsideGoals: undefined };
      setCardOptions(next);
    },
  };
  const [selectedId, setSelectedId] = React.useState<string | null>(null);
  const returnRow = React.useRef<HTMLButtonElement | null>(null);
  const eventRow = React.useRef<HTMLButtonElement | null>(null);
  // A dependency link can move us to a different outline page. Return
  // to the current item, even if the original opener is still mounted
  // (a goal heading repeats on every page of a large goal).
  const closeOutlineDrawer = () => {
    returnRow.current = listRef.current?.querySelector<HTMLButtonElement>('button[aria-current="true"]') ?? null;
    setSelectedId(null);
  };
  React.useLayoutEffect(() => {
    if (selectedId) return;
    const button = eventRow.current?.isConnected ? eventRow.current : returnRow.current;
    eventRow.current = null;
    returnRow.current = null;
    if (button?.isConnected) {
      button.focus({ preventScroll: true });
      button.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    }
  }, [selectedId]);
  // A selection that left the snapshot closes its drawer.
  const selected = selectedId && projection.model.items.has(selectedId) ? selectedId : null;
  // The selected item stays in the Graph whatever the filters hide (a link
  // from another panel can open a finished item).
  const keptId = viewChoice === "tree" ? null : selected;
  // The finished items the model does not hold: the runtime's counts of
  // them (null: it gave none). Undefined while the model holds them.
  const countedFinished = data.finishedCounts?.total;
  const countedFailed = data.finishedCounts?.failed ?? 0;
  const unheld = React.useMemo(() => {
    if (!finishedHeld) return countedFinished === undefined ? null : { total: countedFinished, failed: countedFailed };
    // Hiding a partial history must not make its missing items disappear
    // from the hidden total or leave no way to show them again.
    if (!filter.showFinished && !filter.openedGoals.length && data.truncated
      && data.total != null && data.liveTotal != null && data.total > data.liveTotal) {
      return { total: data.total - data.liveTotal, failed: countedFailed };
    }
    return undefined;
  }, [finishedHeld, countedFinished, countedFailed, data.total, data.liveTotal, data.truncated, filter.showFinished, filter.openedGoals]);
  // Keep the input current while a large ledger is filtered. Clearing
  // remains immediate, including Escape and the Clear filters action.
  const deferred = React.useDeferredValue(filter);
  const applied = filter.text && deferred.text !== filter.text ? deferred : filter;
  // With the default filter, the number in scope and whether the menu
  // can reveal a path depend only on the open count. Do not index owners,
  // facets and ancestors until the user requests a filtered view.
  const requestedView = viewChoice ?? (data.operational === true ? "queue" : null);
  const queue = requestedView === "queue";
  // The preview belongs to a separate read. Its own timestamp replaces
  // the live snapshot's figures and time while History is active.
  const previewing = queue && !!pendingHistory(data, queueScope);
  const simpleQueue = queue && !keptId && workGraphFilterIsDefault(applied);
  const filterWork = React.useMemo(
    () => simpleQueue ? null : createWorkGraphFilter(projection.model, directory),
    [simpleQueue, projection, directory],
  );
  const shownView = React.useMemo(
    () => filterWork?.(applied, { keep: keptId ? [keptId] : [], unheld }),
    [filterWork, applied, keptId, unheld],
  );
  const inScope = shownView?.inScope ?? liveCount;
  const viewMode: WorkGraphViewMode = requestedView ?? (
    width && shownView && preferWorkCards(projection.model, shownView.matched) ? "cards" : workGraphDefaultView(width, inScope)
  );
  // Reopening a cached ledger only needs the pane width on the first
  // layout pass. Avoid mounting an entire outline and pager before Graph.
  const measuring = viewChoice === null && width === null && typeof window !== "undefined";
  const showOutline = viewMode === "tree" && !measuring;
  const blockers = React.useMemo(
    () => showOutline ? workGraphBlockersOf(projection.items, projection.edges) : new Map<string, string[]>(),
    [showOutline, projection],
  );
  // Pick a default once the pane is visible and has work. Crossing 720px
  // or hiding a dock tab must not discard an active trace or outline page.
  // Only an explicit choice carries over to another mount.
  React.useLayoutEffect(() => {
    if (viewChoice === null && width && inScope > 0) setViewChoice(viewMode);
  }, [viewChoice, width, inScope, viewMode]);
  const setViewMode = (mode: WorkGraphViewMode) => {
    workGraphViewModeMemory = mode;
    setViewChoice(mode);
  };
  const [criticalChoice, setCriticalChoice] = React.useState<boolean | null>(workGraphCriticalPathMemory);
  const reclaimable = React.useMemo(() => {
    if (queue) return 0;
    let count = 0;
    for (const entry of projection.model.items.values()) if (entry.ready && entry.status === "in_progress") count++;
    return count;
  }, [queue, projection]);
  const chainLength = criticalPath.itemIds.length;
  const highlightCriticalPath = chainLength >= 2 && (criticalChoice ?? true);
  const setHighlightCriticalPath = (on: boolean) => {
    workGraphCriticalPathMemory = on;
    setCriticalChoice(on);
  };
  // The graph's legend, in the header menu: which link kinds are drawn, and
  // whether links between goals are drawn for every item or the selected one.
  const [hiddenRelations, setHiddenRelationsState] = React.useState<readonly VizRelation[]>(workGraphHiddenRelationsMemory);
  const showRelation = (relation: VizRelation, shown: boolean) => {
    const next = shown
      ? hiddenRelations.filter((value) => value !== relation)
      : [...hiddenRelations.filter((value) => value !== relation), relation];
    workGraphHiddenRelationsMemory = next;
    setHiddenRelationsState(next);
  };
  const [allLinks, setAllLinksState] = React.useState(workGraphAllLinksMemory);
  const setAllLinks = (on: boolean) => {
    workGraphAllLinksMemory = on;
    setAllLinksState(on);
  };
  const [activityOpen, setActivityOpen] = React.useState(false);
  // The Graph focused on one item's dependencies; an item that left the
  // snapshot ends the focus.
  const [focusChoice, setFocusChoice] = React.useState<string | null>(null);
  const focusId = focusChoice && projection.model.items.has(focusChoice) ? focusChoice : null;
  const select = (itemId: string | null) => {
    setSelectedId(itemId);
    if (itemId) {
      eventRow.current = null;
      setActivityOpen(false);
    }
  };
  // An item's dependencies, opened from its drawer. They are a picture, so
  // the drawer gives way where it does not sit beside the picture: on a pane
  // too narrow for both the drawer lies over the picture's right, or over
  // all of it. Where there is room the drawer stays beside it. A card of the
  // picture opens its item's drawer again.
  const showDependencies = (itemId: string | null) => {
    if (itemId) {
      setActivityOpen(false);
      eventRow.current = null;
    }
    if (itemId !== null && drawerLayoutCoversMain(measureRef.current?.closest(".workgraph"))) select(null);
    setFocusChoice(itemId);
  };
  // A link elsewhere opened an item (spec A4.7): the Graph shows it selected,
  // with its drawer, and pans it into view.
  const [revealRequest, setRevealRequest] = React.useState<{ id: string } | null>(null);
  const focusWorkItem = (itemId: string) => {
    setViewMode("graph");
    setFocusChoice(null);
    select(itemId);
    setRevealRequest({ id: itemId });
  };
  useNavigationFocus("work-item", focusWorkItem);
  // This pane's name for its host, which may hold several panes' wishes.
  const pane = React.useId();
  // The item a person has open, whether or not the read holds it. The host
  // keeps it among the items by reading it by its id when they lack it (it
  // finished while it was open, or a link named a finished item), so its
  // drawer stays open and no finished row is read for it.
  const toldKeep = React.useRef<string | null | undefined>(undefined);
  React.useEffect(() => {
    if (toldKeep.current === selectedId) return;
    toldKeep.current = selectedId;
    onKeepItem?.(selectedId, pane);
  }, [selectedId, onKeepItem, pane]);
  // A goal whose finished items were opened and that the ledger no longer
  // holds (another team's ledger, a goal that is gone) is dropped: nothing
  // on screen could close it, and it would keep finished rows being read.
  const loadedOnce = !data.opening && Boolean(data.capturedAt);
  const openedHeld = React.useMemo(
    () => filter.openedGoals.filter((id) => projection.model.items.has(id)),
    [filter.openedGoals, projection],
  );
  React.useEffect(() => {
    if (!loadedOnce || openedHeld.length === filter.openedGoals.length) return;
    setFilter({ ...filter, openedGoals: openedHeld });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loadedOnce, openedHeld, filter]);
  // The host reads finished rows while a person asks for them: all of them,
  // or one goal's.
  const wantFinished = queue ? queueScope === "history" : filter.showFinished || openedHeld.length > 0;
  const wantFailures = !queue && filter.showFinished && filter.statuses.includes("failed");
  const toldWantFinished = React.useRef<boolean | "failed" | null>(null);
  React.useEffect(() => {
    const wish = wantFailures ? "failed" : wantFinished;
    if (toldWantFinished.current === wish) return;
    toldWantFinished.current = wish;
    onWantFinished?.(wantFinished, pane, wantFailures);
  }, [wantFinished, wantFailures, onWantFinished, pane]);
  // A pane that closes takes its wishes with it.
  const hostCalls = React.useRef({ onWantFinished, onKeepItem });
  hostCalls.current = { onWantFinished, onKeepItem };
  React.useEffect(() => () => {
    hostCalls.current.onWantFinished?.(false, pane);
    hostCalls.current.onKeepItem?.(null, pane);
  }, [pane]);
  // An item the host could not read by its id is not there for this person:
  // the pane lets go of it, and the host stops asking.
  const unreadable = data.unreadableItemIds;
  React.useEffect(() => {
    if (selectedId && unreadable?.includes(selectedId)) setSelectedId(null);
  }, [selectedId, unreadable]);
  // The ledger's events: read when a person asks for the activity or opens
  // an item, never with the items. A host that hands events over itself
  // (no `activity`) is asked for nothing.
  const activity = data.activity ?? HOST_READ_ACTIVITY;
  const readActivity = !data.opening && data.activity && onReadActivity ? onReadActivity : undefined;
  React.useEffect(() => {
    if (!selected || !readActivity || activity.state === "reading") return;
    if (activity.readAt !== null && Date.now() - activity.readAt < WORKGRAPH_ACTIVITY_FRESH_MS) return;
    readActivity();
    // Once for each item a person opens, after paging.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected, data.opening]);
  const visibleSet = shownView?.shown;
  const contextSet = shownView?.context;
  const openedGoals = React.useMemo(() => new Set(filter.openedGoals), [filter.openedGoals]);
  const narrowed = workGraphFilterNarrows(filter);
  // The goals drawn open although every item under them is finished: the
  // ones a person opened and, while a filter narrows what is shown, all of
  // them. The views then hold the matches and their goals alone, and a
  // folded goal would count its matches and show none of them. (With every
  // other hook of the panel, this one stands before the returns below.)
  const unfoldedGoals = React.useMemo(
    () => (!queue && narrowed ? new Set(projection.model.frames.map((frame) => frame.id)) : openedGoals),
    [queue, narrowed, projection, openedGoals],
  );

  const frameById = React.useMemo(
    () => new Map(showOutline ? projection.model.frames.map(frame => [frame.id, frame] as const) : []),
    [showOutline, projection],
  );
  const { pages, sections, otherTotal, goalTotal } = React.useMemo(() => {
    if (!showOutline || !visibleSet || !contextSet) return { pages: [], sections: [], otherTotal: 0, goalTotal: 0 };
    const rows = workGraphOutlineRows(projection.model, { shown: visibleSet, context: contextSet }).map(row => ({
      item: projection.model.items.get(row.id)!.item, itemId: row.id, depth: row.depth,
    }));
    const groups = groupWorkGraphTree(rows);
    if (filter.showFinished) {
      for (const group of groups) {
        const id = group.root.itemId;
        if (frameById.get(id)?.state === "done" && !unfoldedGoals.has(id)) group.children = [];
      }
    }
    const pages = workGraphOutlinePages(groups);
    let otherTotal = 0;
    let goalTotal = 0;
    const sections = pages.map(page => {
      const start = otherTotal;
      const goals: WorkGraphGoalGroup[] = [];
      const looseItems: WorkGraphGoalGroup[] = [];
      for (const group of page.groups) {
        const root = projection.model.items.get(group.root.itemId)!;
        if (root.isGoal || group.children.length || root.bindings.length) {
          goals.push(group);
          if (!group.part?.start) goalTotal++;
        } else {
          looseItems.push(group);
          otherTotal++;
        }
      }
      return { goals, looseItems, start };
    });
    return { pages, sections, otherTotal, goalTotal };
  }, [showOutline, projection, visibleSet, contextSet, filter.showFinished, frameById, unfoldedGoals]);
  const range = groupedPageRange(pages, outlinePage);
  const currentPage = pages[range.index];
  const { goals, looseItems, start: otherStart } = sections[range.index] ?? { goals: [], looseItems: [], start: 0 };
  const changeOutlinePage = (page: number) => {
    select(null);
    setOutlinePage(page);
    firstRow();
  };
  // A goal can span several ranges. Jump to its first occurrence and
  // put keyboard focus on the heading, even when it is on this page.
  const [jumpToGoal, setJumpToGoal] = React.useState<string | null>(null);
  React.useLayoutEffect(() => {
    if (!jumpToGoal) return;
    const buttons = listRef.current?.querySelectorAll<HTMLButtonElement>(".workgraph-goal__open");
    const goal = Array.from(buttons ?? []).find(button => button.dataset.testid === "workgraph-goal-open:" + jumpToGoal);
    goal?.focus({ preventScroll: true });
    goal?.scrollIntoView?.({ block: "start" });
    setJumpToGoal(null);
  }, [jumpToGoal]);
  // Follow links from another item's drawer or a Graph selection, including
  // on refresh if an item's new status moved it to another page.
  React.useLayoutEffect(() => {
    if (!selected || !showOutline) return;
    const contains = (page: OutlinePage) => page.groups.some(group =>
      group.root.itemId === selected || group.children.some(row => row.itemId === selected));
    if (currentPage && contains(currentPage)) return;
    const destination = pages.findIndex(contains);
    if (destination >= 0) setOutlinePage(destination);
  }, [pages, selected, currentPage, showOutline]);

  // A sibling may have asked for history, or it can still be held
  // until the next refresh after hiding it. This pane only needs open
  // pages while its history is hidden.
  const onlyOpen = !finishedHeld || (data.finishedHeld === true && !wantFinished);
  const ledgerNotice = data.denied || (onlyOpen && data.liveComplete && !data.moved)
    ? null
    : workGraphLedgerNotice(
      {
        truncated: data.truncated === true,
        moved: data.moved,
        total: data.total ?? null,
        liveTotal: data.liveTotal ?? null,
        liveComplete: data.liveComplete === true,
        finishedHeld: !onlyOpen,
      },
      onlyOpen ? liveCount : counts.total,
      counts.completed + counts.cancelled + counts.failed,
      onlyOpen ? 0 : (data.finishedCounts?.failed ?? 0) - counts.failed,
    );
  const moreFocused = React.useRef(false);
  const canLoadMore = Boolean(ledgerNotice && data.more && !data.moved && onReadMore);
  React.useLayoutEffect(() => {
    if (canLoadMore || !moreFocused.current) return;
    moreFocused.current = false;
    if (document.activeElement === document.body) {
      measureRef.current?.closest(".workgraph")?.querySelector<HTMLInputElement>('[data-testid="workgraph-search"]')?.focus({ preventScroll: true });
    }
  }, [canLoadMore]);

  const shellProps = {
    className: viewMode === "cards" ? "workgraph is-cards" : "workgraph",
    testId: "workgraph-panel",
    density,
    showTechnicalIds,
  } as const;

  if (data.unavailable) {
    return (
      <PanelShell {...shellProps}>
        <PanelHeader className="workgraph__head" title="WorkGraph" scope={runtimeControl || undefined} />
        <PanelBody>
          <EmptyState
            kind="not-configured"
            illustration="not-configured"
            title="WorkGraph isn't set up on this runtime"
            body="Work items appear here once the runtime runs a WorkGraph service."
          />
        </PanelBody>
      </PanelShell>
    );
  }

  const handlers: WorkGraphActionHandlers = {
    onClaim,
    onUnblock,
    // Older snapshots estimate readiness locally. Only offer to replace
    // a claim when the server judged the item ready at this revision.
    canClaim: item => {
      if (projection.model.readySource !== "server") return item.status === "open";
      const entry = item.id && projection.model.items.get(item.id);
      if (!entry || !entry.ready || entry.item.revision !== item.revision) return false;
      const op = item.operational;
      if (op && (op.revision !== item.revision || !op.ready || op.state !== "ready")) return false;
      return item.status === "open" || ((!op || op.claim === "expired")
        && Date.parse(item.claim?.lease_expires_at ?? "") <= Date.parse(data.capturedAt ?? ""));
    },
    onClose,
    onRelease,
    canRelease,
    onGoalConfirm,
    onGoalRequestClose,
    onAttentionPause,
    onAttentionResume,
    onAttentionReassign,
    reassignChoices,
  };
  const goalRevisionOf = (binding: WorkGraphWireBinding) => workGraphGoalRevisionOf(binding, data.items);
  const titleOf = (itemId: string) => projection.model.items.get(itemId)?.title;

  // A loaded snapshot always carries its capture time; until one arrives
  // (and nothing failed) the panel is loading.
  const loaded = Boolean(data.capturedAt);
  const loading = !loaded && !data.error && !data.denied
    && counts.total === 0 && data.attention.length === 0 && data.events.length === 0;
  const capturedLabel = formatWorkGraphTimestamp(data.capturedAt, { date: true, seconds: true });
  // The finished items of the ledger: the model's own while it holds their
  // rows; otherwise the runtime's counts, which say how many finished and
  // how many of those failed (`known` false: it gave none).
  const hiddenHistory = finishedHeld && !wantFinished && data.truncated && data.finishedCounts != null;
  const finishedFigures = finishedHeld && !hiddenHistory
    ? { total: counts.completed + counts.cancelled + counts.failed, failed: counts.failed, known: true }
    : data.finishedCounts
      ? { ...data.finishedCounts, known: true }
      : { total: 0, failed: 0, known: false };
  const finishedTotal = finishedFigures.total;
  const ledgerTotal = finishedHeld && !hiddenHistory ? counts.total : liveCount + finishedTotal;
  const reported = finishedHeld ? data.total : data.liveTotal != null && finishedFigures.known
    ? data.liveTotal + finishedTotal : null;
  const partialTotal = data.truncated && reported != null && reported > ledgerTotal ? reported : null;
  /// The ledger holds something: an item here, or finished ones not held
  /// (which may exist when the runtime did not count them).
  const ledgerHasItems = counts.total > 0 || finishedTotal > 0 || (loaded && !finishedFigures.known);
  /// Finished rows were asked for and are not held yet.
  const finishedPending = wantFinished && !finishedHeld;
  const showFigures = !queue && !data.denied && !loading && ledgerHasItems;
  const nothingShown = (visibleSet?.size ?? liveCount) === 0;
  /// The body shows items (a view of them), not a state on its own.
  const showsItems = !data.denied && !loading && counts.total > 0 && !nothingShown;

  // ── Outline: goals as cards, plain roots in Other work ────────────────
  const bindingsOf = (itemId: string) => projection.model.items.get(itemId)?.bindings ?? [];
  // Every loaded goal now has a page of its own. Only bindings to missing
  // goals belong here, never hundreds of bindings from other pages.
  const otherAttention = !showOutline ? [] : data.attention.filter(binding => {
    const itemId = binding.work_ref?.item_id;
    return !itemId || !projection.model.items.has(itemId);
  });
  const otherCount = looseItems.length === otherTotal ? otherTotal
    : `${(otherStart + 1).toLocaleString()}–${(otherStart + looseItems.length).toLocaleString()} of ${otherTotal.toLocaleString()}`;
  const isContext = (itemId: string) => contextSet?.has(itemId) ?? false;
  /// What a goal's card offers for the finished items under it: nothing
  /// while a filter narrows the list (they would not match it anyway).
  /// `hidden` is null while the finished rows are not held: the card then
  /// offers to read them, without a count.
  const goalFinished = (goalId: string): { hidden: number | null; opened: boolean; onToggle: () => void } | null => {
    if (narrowed) return null;
    const frame = frameById.get(goalId);
    if (!frame) return null;
    const opened = openedGoals.has(goalId);
    const onToggle = () => setFilter(workGraphFilterToggle(filter, "openedGoals", goalId, !opened));
    if (!projection.model.historyComplete && !filter.showFinished) {
      // The gateway can count all finished rows, but a partial page cannot
      // tell us how many of them belong to this goal.
      if (data.finishedCounts?.total === 0) return null;
      return { hidden: null, opened, onToggle };
    }
    const finished = frame.allItemIds.filter((id) => isWorkGraphTerminal(projection.model.items.get(id)?.status ?? "open")).length;
    if (finished === 0 || (filter.showFinished && frame.state !== "done")) return null;
    return { hidden: finished, opened, onToggle };
  };
  const bindingSubject = (binding: WorkGraphWireBinding): React.ReactNode => {
    const itemId = binding.work_ref?.item_id;
    if (!itemId) return undefined;
    const title = titleOf(itemId);
    return title || <TechnicalId value={itemId} label="Work item ID" />;
  };
  const attentionList = (bindings: WorkGraphWireBinding[]) => (
    <WorkGraphAgents
      className="workgraph__attention"
      bindings={bindings}
      goalRevisionOf={goalRevisionOf}
      canManage={canManage}
      handlers={handlers}
      subjectOf={bindingSubject}
    />
  );

  const activityList = (
    <WorkGraphActivityList
      events={data.events}
      titleOf={titleOf}
      onSelectItem={(itemId, row) => {
        eventRow.current = row;
        setSelectedId(itemId);
      }}
      testId="workgraph-activity"
    />
  );
  // The activity as a list: the offer to read the ledger's events until a
  // read answered, then the events, or what a read that gave none says.
  const activityUnread = activityOffer(activity, readActivity);
  const activityBody = activityUnread
    ? <p className="workgraph__activity-offer">{activityUnread}</p>
    : (
      <>
        {activity.state === "failed" ? (
          <p className="workgraph-history__warning" role="status">
            Refresh failed. Showing activity from the last successful read
            {activity.readAt !== null ? <> · <RelativeTime value={new Date(activity.readAt).toISOString()} /></> : null}
          </p>
        ) : null}
        {data.events.length && activity.cut ? (
          <p className="workgraph__activity-note">The most recent events may be missing.</p>
        ) : null}
        {data.events.length ? activityList : <EmptyState inline title={noActivityText(activity)} />}
      </>
    );

  let content: React.ReactNode;
  if (data.denied) {
    content = (
      <EmptyState
        kind="no-access"
        testId="workgraph-panel-denied"
        title="You don't have access to work items"
        body="An administrator can grant access in Console access."
      />
    );
  } else if (loading) {
    content = viewChoice === "graph"
      ? <LoadingState variant="graph" label="Loading work items" />
      : <LoadingState variant="cards" rows={3} label="Loading work items" />;
  } else if (!loaded && data.error && counts.total === 0) {
    content = (
      <EmptyState
        kind="error"
        title="Work items could not be loaded"
        body="Refresh to try again."
        details={[{ label: "Error", value: data.error, plain: true }]}
      />
    );
  } else if (!ledgerHasItems) {
    content = (
      <>
        <EmptyState
          illustration="work"
          title="No work items yet"
          body="Agents add work items here as they plan and track their goals."
          testId="workgraph-empty"
        />
        {data.attention.length ? (
          <PanelSection label={<span title="Attention bindings">Agents on goals</span>} count={data.attention.length}>
            {attentionList(data.attention)}
          </PanelSection>
        ) : null}
      </>
    );
  } else if (queue || !shownView) {
    content = <WorkGraphQueue data={data} observer={observer} scope={queueScope} onScope={setQueueScope} onReadActivity={readActivity}
      recovery={canManage ? row => workGraphItemActions(row.item, row.id, canManage, {
        onUnblock, canClaim: handlers.canClaim,
        onClaim: row.state === "Ready" && row.lease === "expired" ? onClaim : undefined,
      }) : undefined}
      updateWait={canManage && observer && data.supportsWaitNote === true ? updateWait : undefined}
      onRefresh={onRefresh} disposition={canManage && data.supportsDisposition === true ? disposition : undefined} />;
  } else if (nothingShown && finishedPending) {
    // Finished items were asked for and their rows are on the way.
    content = <LoadingState variant="cards" rows={3} label="Reading finished items" />;
  } else if (nothingShown) {
    // The ledger holds items and none is shown: say why, and how to see them.
    content = narrowed ? (
      <EmptyState
        kind="filtered"
        illustration="search"
        testId="workgraph-nothing-shown"
        title={ledgerNotice ? "No loaded items match these filters" : "No work items match these filters"}
        action={<Button size="sm" onClick={() => setFilter(workGraphFilterCleared(filter))}>Clear filters</Button>}
      />
    ) : (
      <EmptyState
        illustration="work"
        testId="workgraph-nothing-shown"
        title="No open work"
        body={shownView.hidden.total > 0
          ? `Every item here is finished: ${plural(shownView.hidden.total, "finished item")} hidden.`
          : "Finished items are hidden."}
        action={(
          <Button size="sm" onClick={() => setFilter(workGraphFilterShowFinished(filter, true))}>Show finished items</Button>
        )}
      />
    );
  } else if (measuring) {
    content = null;
  } else if (viewMode !== "tree") {
    content = (
      <WorkGraphGraphView
        items={data.items}
        edges={data.edges}
        attention={data.attention}
        events={data.events}
        activity={data.activity}
        readyItemIds={data.readyItemIds}
        model={projection.model}
        selectedId={selected ?? undefined}
        onSelect={select}
        cardView={viewMode === "cards" ? cardView : undefined}
        browseGroup={browseGroup}
        onBrowse={(by, group, anchor, compact) => {
          cardView.change({
            group, by: by ?? cardOptions.by, size: compact ? 25 : cardOptions.size,
            outsideGoals: by === "holder" || by === "status",
          });
          cardBookmark.current = anchor ? { scope: "", key: anchor } : null;
          setFocusChoice(null);
          setViewMode("cards");
        }}
        onGraph={() => setViewMode("graph")}
        onShowOutline={() => {
          setViewMode("tree");
          measureRef.current?.closest(".workgraph")?.querySelector<HTMLElement>('[data-testid="workgraph-view-toggle:tree"]')?.focus();
        }}
        filterKey={JSON.stringify([applied.text, applied.statuses, applied.holders, applied.labels, applied.priorities, applied.showFinished])}
        visible={visibleSet}
        context={contextSet}
        openedGoals={unfoldedGoals}
        onToggleGoal={(goalId) => setFilter(workGraphFilterToggle(filter, "openedGoals", goalId, !openedGoals.has(goalId)))}
        focusId={focusId}
        onFocus={showDependencies}
        crossFrameLinks={allLinks ? "all" : "selected"}
        highlightCriticalPath={highlightCriticalPath}
        density={density}
        canManage={canManage}
        handlers={handlers}
        cacheKey="panel"
        hiddenRelations={hiddenRelations}
        // Only while the item asked for is still the one selected.
        revealRequest={revealRequest && revealRequest.id === selected ? revealRequest : null}
        footer={(
          <ActivityStrip
            events={data.events}
            activity={activity}
            onRead={readActivity}
            titleOf={titleOf}
            showingAll={activityOpen}
            onShowAll={() => {
              eventRow.current = null;
              setSelectedId(null);
              setActivityOpen(open => !open);
            }}
          />
        )}
        aside={activityOpen ? {
          title: "Activity",
          testId: "workgraph-activity-drawer",
          onClose: () => setActivityOpen(false),
          content: activityBody,
        } : null}
      />
    );
  } else {
    const openItem = (itemId: string) => select(selected === itemId ? null : itemId);
    const outlineList = (
      <div className="workgraph__outline" ref={listRef}>
        {goals.length ? (
          <div className="workgraph__goals">
            {goals.map((group) => {
              const goalId = group.root.itemId;
              return (
                <GoalCard
                  key={goalId}
                  group={group}
                  model={projection.model}
                  context={isContext(goalId)}
                  isContext={isContext}
                  selectedId={selected}
                  onOpen={openItem}
                  bindings={bindingsOf(goalId)}
                  bindingsOf={bindingsOf}
                  blockers={blockers}
                  canManage={canManage}
                  finished={goalFinished(goalId)}
                  handlers={handlers}
                  bindingHandlers={handlers}
                  goalRevisionOf={goalRevisionOf}
                />
              );
            })}
          </div>
        ) : null}
        {looseItems.length ? (
          <PanelSection label={goalTotal ? "Other work" : "Work items"} count={otherCount} testId="workgraph-other">
            <RowList>
              {looseItems.map((group) => (
                <ItemRow
                  key={group.root.itemId}
                  row={group.root}
                  context={isContext(group.root.itemId)}
                  selected={selected === group.root.itemId}
                  onOpen={openItem}
                  blockers={blockers.get(group.root.itemId)}
                  ready={projection.model.items.get(group.root.itemId)?.ready}
                  waitsUnseen={projection.model.items.get(group.root.itemId)?.waitsUnseen}
                  bindings={[]}
                  canManage={canManage}
                  handlers={handlers}
                  bindingHandlers={handlers}
                  goalRevisionOf={goalRevisionOf}
                />
              ))}
            </RowList>
          </PanelSection>
        ) : null}
        {otherAttention.length ? (
          <PanelSection label={<span title="Attention bindings">Agents on other goals</span>} count={otherAttention.length}>
            {attentionList(otherAttention)}
          </PanelSection>
        ) : null}
        <PanelSection
          label="Activity"
          count={activityUnread ? null : data.events.length || null}
          className="workgraph__activity"
          action={!activityUnread && readActivity ? (
            <Button
              size="sm"
              variant="ghost"
              data-testid="workgraph-activity-reread"
              disabled={activity.state === "reading"}
              onClick={readActivity}
            >
              {activity.state === "reading" ? "Reading…" : "Read again"}
            </Button>
          ) : undefined}
        >
          {activityBody}
        </PanelSection>
      </div>
    );
    // A row or a goal's title opens the item's drawer beside the list, the
    // one the Graph opens: its description, what blocks it, what it
    // unblocks, timing, evidence and actions.
    content = (
      <DrawerLayout
        className="workgraph__split"
        main={outlineList}
        drawer={selected ? (
          <WorkGraphItemDrawer
            model={projection.model}
            itemId={selected}
            items={data.items}
            events={data.events}
            activity={data.activity}
            canManage={canManage}
            handlers={handlers}
            onSelect={id => id === null ? closeOutlineDrawer() : select(id)}
            // The dependencies are a picture: the Graph draws them.
            onFocus={(itemId) => {
              showDependencies(itemId);
              setViewMode("graph");
            }}
          />
        ) : null}
        open={Boolean(selected)}
        onClose={closeOutlineDrawer}
        persistKey="workgraph"
        backLabel="Back to the outline"
        testId="workgraph-outline-layout"
      />
    );
  }

  // ── Header and figures ───────────────────────────────────────────────
  const summary: Array<SummaryFact | null> = data.denied || previewing
    ? []
    : loading
      ? [{ key: "loading", text: "Loading work items", announce: false }]
      : [
        { key: "items", text: partialTotal
          ? `${ledgerTotal.toLocaleString()} of ${plural(partialTotal, "item")}`
          : finishedFigures.known ? plural(ledgerTotal, "item") : plural(liveCount, "open item") },
        !queue && counts.inProgress ? { key: "in-progress", text: `${counts.inProgress.toLocaleString()} in progress`, tone: "live" } : null,
        counts.blocked ? { key: "blocked", text: `${counts.blocked.toLocaleString()} blocked`, tone: "warn" } : null,
        finishedFigures.failed ? { key: "failed", text: `${finishedFigures.failed.toLocaleString()} failed`, tone: "crit" } : null,
        !queue && projection.model.counts.ready ? { key: "ready", text: `${projection.model.counts.ready.toLocaleString()} ready`, tone: "ok" } : null,
        // A single independent item does not explain how far the work is from done.
        width && width < 480 && chainLength >= 2
          ? { key: "to-finish", text: plural(chainLength, "linked step") }
          : null,
      ];
  const showPath = () => {
    const start = criticalPath.itemIds[chainLength > 2 ? 1 : 0];
    if (!start) return;
    setHighlightCriticalPath(true);
    if (hiddenRelations.includes("blocks")) showRelation("blocks", true);
    select(null);
    showDependencies(start);
    setViewMode("graph");
  };
  const viewOptions: MenuEntry[] = [
    viewMode !== "graph" ? {
      kind: "item",
      id: "critical-path",
      label: "Show critical path",
      onSelect: showPath,
      disabled: chainLength < 2 || nothingShown,
      testId: "workgraph-menu:critical-path",
    } : {
      kind: "checkbox",
      id: "critical-path",
      label: "Critical path",
      checked: highlightCriticalPath,
      onChange: setHighlightCriticalPath,
      disabled: chainLength < 2,
      testId: "workgraph-menu:critical-path",
    },
  ];
  if (viewMode === "cards") {
    viewOptions.push({ kind: "checkbox", id: "summary", label: "Summary figures", checked: cardSummary,
      onChange: setCardSummary, testId: "workgraph-menu:summary" });
  }
  // The legend's work, without a chip on the picture: the Graph's link kinds
  // (the ones it has) can be hidden and shown again here, and the links
  // between goals drawn for every item instead of the selected one.
  if (viewMode === "graph") {
    const present = new Set<VizRelation>(projection.model.links.map((link) => link.relation));
    const toggles = WORKGRAPH_LINK_TOGGLES.filter((toggle) => present.has(toggle.relation));
    if (toggles.length) {
      viewOptions.push({ kind: "separator", id: "links-sep" });
      for (const toggle of toggles) {
        viewOptions.push({
          kind: "checkbox",
          id: `links-${toggle.relation}`,
          label: toggle.label,
          checked: !hiddenRelations.includes(toggle.relation),
          onChange: (on: boolean) => showRelation(toggle.relation, on),
          testId: `workgraph-menu:links-${toggle.relation}`,
        });
      }
      viewOptions.push({
        kind: "checkbox",
        id: "links-between-goals",
        label: "Draw every link between goals",
        checked: allLinks,
        onChange: setAllLinks,
        testId: "workgraph-menu:links-between-goals",
      });
    }
  }
  // ── Filters ──────────────────────────────────────────────────────────
  const showFilters = !queue && !data.denied && !loading && ledgerHasItems;
  const facetMenu = (
    kind: "holder" | "label" | "priority",
    word: string,
    facets: readonly WorkGraphFacet[],
    chosen: readonly string[],
  ): React.ReactNode => {
    // A chosen value the ledger no longer offers stays in the menu, so it
    // can be unticked.
    const options = new Map(facets.map(facet => [facet.id, facet]));
    for (const id of chosen) {
      if (!options.has(id)) options.set(id, { id, label: id === WORKGRAPH_NOBODY ? "Unassigned" : id, count: 0 });
    }
    if (!options.size) return null;
    const listed = [...options.values()];
    const key = kind === "holder" ? "holders" : kind === "priority" ? "priorities" : "labels";
    const caption = !chosen.length
      ? word
      : `${word}: ${options.get(chosen[0])?.label ?? chosen[0]}${chosen.length > 1 ? ` +${chosen.length - 1}` : ""}`;
    const trigger = cx("cc-filter-chip", "workgraph__facet", chosen.length > 0 && "is-pressed");
    if (listed.length > 12 && kind !== "priority") {
      return (
        <SearchPicker
          noun={kind}
          className={trigger}
          label={`Filter by ${kind}`}
          caption={caption}
          value={chosen}
          testId={`workgraph-filter-${kind}`}
          choices={() => {
            const names = new Set<string>();
            const duplicates = new Set<string>();
            for (const facet of listed) {
              if (names.has(facet.label)) duplicates.add(facet.label);
              names.add(facet.label);
            }
            return listed.map(({ id, label, count }) => ({
              key: id, label, count, detail: duplicates.has(label) ? id : undefined,
              search: `${label} ${id}`.toLowerCase(),
            }));
          }}
          onChange={id => setFilter(workGraphFilterToggle(filter, key, id, !chosen.includes(id)))}
          onClear={() => setFilter({ ...filter, [key]: [] })}
        />
      );
    }
    return (
      <OverflowMenu
        label={`Filter by ${word.toLowerCase()}`}
        placement="bottom-start"
        testId={`workgraph-filter-${kind}-menu`}
        items={listed.map((facet) => ({
          kind: "checkbox" as const,
          id: `${kind}:${facet.id}`,
          label: (
            <span className="workgraph__facet-entry">
              <span className="workgraph__facet-name">{facet.label}</span>
              <span className="cc-count">{facet.count}</span>
            </span>
          ),
          textValue: facet.label,
          checked: chosen.includes(facet.id),
          onChange: (on: boolean) => setFilter(workGraphFilterToggle(filter, key, facet.id, on)),
          testId: `workgraph-filter-${kind}:${facet.id === WORKGRAPH_NOBODY ? "unassigned" : facet.id}`,
        }))}
        renderTrigger={(props) => (
          <button
            type="button"
            {...props}
            className={trigger}
            data-testid={`workgraph-filter-${kind}`}
          >
            <span className="cc-filter-chip__label">{caption}</span>
            <KitGlyph name="chevron" className="cc-filter-chip__glyph" />
          </button>
        )}
      />
    );
  };
  const doneTodayLabel = !showFigures ? null : (() => {
    const start = startOfToday(now);
    let count = 0;
    for (const entry of projection.model.items.values()) {
      if (entry.status !== "completed" || !entry.item.terminal_at) continue;
      const at = Date.parse(entry.item.terminal_at);
      if (Number.isFinite(at) && at >= start) count += 1;
    }
    return count ? `+${count.toLocaleString()} today` : null;
  })();

  const statusControl = (status: WorkGraphStatusChip) => {
    const pressed = filter.statuses.includes(status);
    return {
      pressed,
      onActivate: () => setFilter(workGraphFilterToggle(
        status === "failed" ? workGraphFilterShowFinished(filter, true) : filter, "statuses", status, !pressed,
      )),
    };
  };
  const failureFilter = statusControl("failed");
  const failures = finishedFigures.failed > 0 ? (
    <button type="button" className="workgraph__failures" title="Filter by failed work"
      data-testid="workgraph-glance-failures" aria-pressed={failureFilter.pressed} onClick={failureFilter.onActivate}>
      {finishedFigures.failed.toLocaleString()} failed
    </button>
  ) : null;
  return (
    <PanelShell {...shellProps}>
      <PanelHeader
        className="workgraph__head"
        title="WorkGraph"
        scope={runtimeControl || undefined}
        summary={summary}
        summaryTestId="workgraph-summary"
        refreshing={data.refreshing}
        freshness={data.denied || previewing || !loaded ? undefined : {
          at: data.capturedAt ?? undefined,
          updating: data.refreshing,
          title: capturedLabel ? `Snapshot as of ${capturedLabel}` : undefined,
        }}
        view={{
          ariaLabel: "WorkGraph view mode",
          value: viewMode,
          onChange: (mode: WorkGraphViewMode) => {
            if (mode === "queue" && !queue) {
              select(null);
              setFocusChoice(null);
              setQueueScope("current");
            }
            if (mode === "cards") {
              if (viewMode === "graph" && browseGroup.current?.()) return;
              setFocusChoice(null);
            }
            setViewMode(mode);
          },
          options: [
            // The kit shows the glyph alone in a narrow header; the words
            // stay the accessible name and the tooltip.
            { id: "graph", label: "Graph", glyph: "graph", ariaLabel: "Graph", testId: "workgraph-view-toggle:graph" },
            { id: "cards", label: "Cards", glyph: "cards", ariaLabel: "Cards", testId: "workgraph-view-toggle:cards" },
            { id: "tree", label: "Outline", glyph: "tree", ariaLabel: "Outline", testId: "workgraph-view-toggle:tree" },
            { id: "queue", label: "Queue", glyph: "list", ariaLabel: "Queue", testId: "workgraph-view-toggle:queue" },
          ],
        }}
        tools={(
          <IconButton
            label="Refresh work items"
            glyph="refresh"
            data-testid="workgraph-panel-refresh"
            busy={data.refreshing}
            title={data.refreshing ? "Refreshing work items…" : undefined}
            onClick={onRefresh}
          />
        )}
        menu={{
          label: "More actions for WorkGraph",
          triggerTestId: "workgraph-menu",
          items: standardPanelMenu({
            viewOptions,
            density,
            onDensityChange: setDensity,
            showTechnicalIds,
            onShowTechnicalIdsChange: setShowTechnicalIds,
            getCopyData: () => ({
              captured_at: data.capturedAt,
              items: data.items,
              edges: data.edges,
              attention: data.attention,
              ready_item_ids: data.readyItemIds ?? null,
              events: data.events,
            }),
            onRefresh,
            refreshing: data.refreshing,
            testIdPrefix: "workgraph",
          }),
        }}
      />
      {showFigures && (viewMode !== "cards" || cardSummary) ? (
        <GlanceStrip ariaLabel="Work at a glance" testId="workgraph-glance" className="workgraph__glance">
          {finishedHeld && !hiddenHistory ? (
            <FigureTile
              hero
              label="Done"
              value={counts.completed}
              of={ledgerTotal}
              meter={(
                <ProgressRing
                  done={counts.completed}
                  inProgress={counts.inProgress}
                  blocked={counts.blocked}
                  total={ledgerTotal}
                  size={24}
                />
              )}
              foot={failures ? (
                <span className="workgraph__ended">
                  {failures}
                  {doneTodayLabel && <span>{doneTodayLabel}</span>}
                </span>
              ) : doneTodayLabel ?? "none today"}
              testId="workgraph-glance:done"
            />
          ) : finishedFigures.known ? (
            // The finished rows are not held: the runtime says how many items
            // finished and how many of those failed, not how each one ended.
            <FigureTile
              hero
              label="Finished"
              value={finishedTotal}
              of={ledgerTotal}
              meter={(
                <ProgressRing
                  done={finishedTotal - finishedFigures.failed}
                  inProgress={counts.inProgress}
                  blocked={counts.blocked}
                  total={ledgerTotal}
                  size={24}
                />
              )}
              foot={failures ? <span className="workgraph__ended">{failures}</span> : "none failed"}
              testId="workgraph-glance:done"
            />
          ) : (
            // The runtime did not count the finished items: the open ones lead.
            <FigureTile
              hero
              label="Open"
              value={liveCount}
              foot="excludes finished items"
              testId="workgraph-glance:done"
            />
          )}
          <FigureTile
            label="In progress"
            tone="live"
            live={counts.inProgress > 0}
            value={counts.inProgress}
            foot={projection.model.counts.inProgressOwners
              ? `${plural(projection.model.counts.inProgressOwners, "agent")} on them`
              : counts.inProgress ? "unclaimed" : "nothing moving"}
            {...statusControl("in_progress")}
            testId="workgraph-glance:in_progress"
          />
          <FigureTile
            label="Blocked"
            tone="warn"
            value={counts.blocked}
            foot={workGraphBlockedFoot(projection.model)}
            {...statusControl("blocked")}
            testId="workgraph-glance:blocked"
          />
          <FigureTile
            label="Ready"
            tone="ok"
            value={projection.model.counts.ready}
            foot={reclaimable
              ? `${projection.model.counts.ready - reclaimable} open · ${reclaimable} to reclaim`
              : projection.model.counts.ready ? "can start now" : "nothing can start yet"}
            title={projection.model.readySource === "server"
              ? "Counts loaded items that the runtime reports as ready and for which the snapshot records no blockers. Panel filters do not change this count."
              : undefined}
            {...statusControl("ready")}
            testId="workgraph-glance:ready"
          />
          <FigureTile
            label="Longest chain"
            value={chainLength}
            unit={chainLength === 1 ? "step" : "steps"}
            foot={chainLength < 2 ? (chainLength ? "no dependency chain" : "no steps left") : (
              <Button
                size="sm"
                variant="ghost"
                className="workgraph__critical-toggle"
                aria-pressed={viewMode === "graph" ? highlightCriticalPath : undefined}
                title={viewMode !== "graph" ? "Show the critical path in Graph" : "Highlight the longest chain of unfinished items"}
                data-testid="workgraph-critical-path"
                disabled={viewMode !== "graph" && nothingShown}
                onClick={viewMode !== "graph" ? showPath : () => setHighlightCriticalPath(!highlightCriticalPath)}
              >
                {viewMode !== "graph" ? <><KitGlyph name="graph" /> View path</> : (
                  <>{highlightCriticalPath ? <KitGlyph name="check" /> : null} Critical path</>
                )}
              </Button>
            )}
            testId="workgraph-glance:to_finish"
          />
        </GlanceStrip>
      ) : null}
      {ledgerNotice ? (
        <Notice
          tone="warn" flush testId="workgraph-truncated"
          action={canLoadMore ? (
            <Button
              size="sm"
              data-testid="workgraph-load-more"
              aria-disabled={data.readingMore || undefined}
              aria-busy={data.readingMore || undefined}
              onFocus={() => { moreFocused.current = true; }}
              onBlur={() => { moreFocused.current = false; }}
              onClick={data.readingMore ? undefined : onReadMore}
            >
              {data.readingMore ? "Loading…" : "Load more"}
            </Button>
          ) : undefined}
        >
          {ledgerNotice}
        </Notice>
      ) : null}
      {showFilters && shownView ? (
        <div className="workgraph__filters">
          <FilterBar
            testId="workgraph-filters"
            ariaLabel="Filter work items"
            className={cx("workgraph__filterbar", filtersOpen && "is-expanded")}
            afterSearch={
              <Button
                size="sm"
                className={cx("workgraph__refine", filterCount > 0 && "is-active")}
                aria-expanded={filtersOpen}
                data-testid="workgraph-refine"
                onClick={() => setFiltersOpen(open => !open)}
              >
                <KitGlyph name="filter" />
                Filters
                {filterCount ? <span className="cc-count">{filterCount}</span> : null}
              </Button>
            }
            search={{
              label: "Search work items",
              value: filter.text,
              onChange: (text) => setFilter({ ...filter, text }),
              placeholder: "Search work items",
              testId: "workgraph-search",
            }}
            chips={shownView.statuses.map((chip) => ({
              key: chip.id,
              label: chip.label,
              count: chip.count,
              pressed: filter.statuses.includes(chip.id),
              tone: WORKGRAPH_CHIP_TONES[chip.id],
              onToggle: (on: boolean) => setFilter(workGraphFilterToggle(filter, "statuses", chip.id, on)),
              testId: `workgraph-filter:${chip.id}`,
            }))}
            modified={narrowed}
            onClear={() => {
              if (viewMode === "cards" && cardOptions.group) cardView.change({ group: undefined });
              setFilter(workGraphFilterCleared(filter));
            }}
            clearTestId="workgraph-filters-clear"
          >
            {facetMenu("holder", "Holder", shownView.holders, filter.holders)}
            {facetMenu("label", "Label", shownView.labels, filter.labels)}
            {shownView.priorities.length > 1 || filter.priorities.length
              ? facetMenu("priority", "Priority", shownView.priorities, filter.priorities) : null}
          </FilterBar>
          <div className={cx("workgraph__scope", narrowed && "is-filtered")}>
            {viewMode === "tree" && range.total > 1 ? (
              <div className="workgraph__pages" data-testid="workgraph-outline-pages">
                <RangePager label="outline rows" range={range} onChange={changeOutlinePage} />
                {goalTotal > 1 ? (
                  <SearchPicker noun="goal" label="Jump to goal" caption="Goals" searchIcon
                    testId="workgraph-outline-jump" className="workgraph__jump" value=""
                    searchPlaceholder="Search by goal, holder or ID"
                    choices={() => sections.flatMap(section => section.goals.flatMap(group => {
                      if (group.part?.start) return [];
                      const item = projection.model.items.get(group.root.itemId)!;
                      const holder = workGraphItemOwner(item.item, directory)?.name;
                      return [{ key: item.id, label: item.title, detail: holder,
                        search: [item.title, holder, item.id].join(" ").toLowerCase() }];
                    }))}
                    onChange={id => {
                      const page = sections.findIndex(section => section.goals.some(goal => goal.root.itemId === id));
                      if (page < 0) return;
                      changeOutlinePage(page);
                      setJumpToGoal(id);
                    }} />
                ) : null}
              </div>
            ) : null}
            <span className="workgraph__scope-text" data-testid="workgraph-scope" aria-live="polite" aria-busy={applied !== filter || undefined}>
              {/* Finished items asked for, their rows not here yet: no
                  count of them stands until the read answers. */}
              {finishedPending && filter.showFinished
                ? `${plural(shownView.inScope, "open item")} · reading finished items…`
                : workGraphScopeText(shownView, applied, Boolean(data.truncated))}
            </span>
            {viewMode !== "tree" && !narrowed && !filter.showFinished && !filter.openedGoals.length &&
              shownView.hidden.total > 0 && !shownView.hidden.unknown ? (
                <span className="workgraph__scope-short" aria-hidden="true">
                  {shownView.inScope.toLocaleString()} open · {shownView.hidden.total.toLocaleString()} hidden
                  {shownView.hidden.failed ? ` (${shownView.hidden.failed.toLocaleString()} failed)` : ""}
                </span>
              ) : null}
            {viewMode === "cards" && !cardSummary && !filter.showFinished && failures ? (
              <Button size="sm" variant="ghost" className="workgraph__show-failures" data-testid="workgraph-card-failures"
                onClick={() => {
                  cardView.change({ group: undefined });
                  // The shortcut counts failures across the ledger, not just the current filters.
                  setFilter({ ...workGraphFilterCleared(filter), showFinished: true, statuses: ["failed"] });
                }}>View failed</Button>
            ) : null}
            {shownView.finished > 0 || shownView.hidden.unknown || filter.showFinished ? (
              <Button
                size="sm"
                variant="ghost"
                aria-pressed={filter.showFinished}
                title={filter.showFinished
                  ? "Hide completed, cancelled and failed items again"
                  : "Show completed, cancelled and failed items too"}
                data-testid="workgraph-show-finished"
                onClick={() => setFilter(workGraphFilterShowFinished(filter, !filter.showFinished))}
              >
                {filter.showFinished ? "Hide finished" : "Show finished"}
              </Button>
            ) : null}
          </div>
        </div>
      ) : null}
      {/* A failed refresh keeps the last items on screen; its error is a
          toast over the body, so it never moves the header controls or the
          items under a click in progress. */}
      <StatusRow
        mode="toast"
        error={data.error}
        updatedAt={loaded ? data.capturedAt : undefined}
        updatedTitle={capturedLabel ? `Snapshot as of ${capturedLabel}` : undefined}
        onRetry={onRefresh}
      />
      <PanelBody
        className={cx(
          "workgraph__body",
          // The Graph, and the Outline beside its drawer, fill the body and
          // scroll inside it.
          showsItems && !queue && viewMode !== "tree" && "is-graph",
          showsItems && viewMode === "tree" && "is-split",
          // A state on its own (no access, failed, nothing yet, nothing
          // shown) sits mid-pane.
          (data.denied
            || (!queue && !loading && counts.total === 0 && (ledgerHasItems || data.attention.length === 0))
            || (!queue && !loading && counts.total > 0 && nothingShown)) && "is-state",
        )}
      >
        <div ref={measureRef} className="workgraph__measure" aria-hidden="true" />
        {content}
      </PanelBody>
    </PanelShell>
  );
}
