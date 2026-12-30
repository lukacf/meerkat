import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import type { AgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import { humanizeEnum, joinMeta, plural } from "../../../packages/console-components/src/panel-kit/format";
import { isWorkGraphTerminal, workGraphItemOwner } from "./workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem } from "./workgraph-layout";

/// What the WorkGraph panel shows of the ledger it read: the default (open
/// work; finished items hidden and counted) and the person's filters, as
/// pure functions over the model both views draw from. A filter only narrows
/// the model: nothing here can show an item the read did not return.

/// Readiness can overlap work in progress when its claim lease expires.
export type WorkGraphStatusChip = "in_progress" | "blocked" | "ready" | "completed" | "cancelled" | "failed";

/// The chips of unfinished work, always offered.
export const WORKGRAPH_OPEN_CHIPS: readonly WorkGraphStatusChip[] = ["in_progress", "blocked", "ready"];
/// The chips of finished work, offered once finished items are shown.
export const WORKGRAPH_FINISHED_CHIPS: readonly WorkGraphStatusChip[] = ["completed", "cancelled", "failed"];

/// The holder id of an item nobody holds.
export const WORKGRAPH_NOBODY = "";

export interface WorkGraphFilter {
  /// Completed, cancelled and failed items are shown. Off by default.
  showFinished: boolean;
  /// Narrow to these statuses; none narrows nothing.
  statuses: readonly WorkGraphStatusChip[];
  /// Narrow to these holders (WORKGRAPH_NOBODY for unassigned items).
  holders: readonly string[];
  /// Absent wire priorities have the ledger's medium priority.
  priorities: readonly string[];
  /// Narrow to items with any of these labels.
  labels: readonly string[];
  /// Narrow to items whose words hold this text.
  text: string;
  /// Goals whose finished items are shown while the rest stay hidden.
  openedGoals: readonly string[];
}

export const WORKGRAPH_DEFAULT_FILTER: WorkGraphFilter = Object.freeze({
  showFinished: false,
  statuses: Object.freeze([]) as readonly WorkGraphStatusChip[],
  holders: Object.freeze([]) as readonly string[],
  priorities: Object.freeze([]) as readonly string[],
  labels: Object.freeze([]) as readonly string[],
  text: "",
  openedGoals: Object.freeze([]) as readonly string[],
});

/// Whether status, priority, holder, label and text are all unfiltered.
/// Showing finished items and opening a goal widen it; they are not filters.
export function workGraphFilterNarrows(filter: WorkGraphFilter): boolean {
  return filter.statuses.length > 0 || filter.holders.length > 0 || filter.priorities.length > 0 || filter.labels.length > 0 || filter.text.trim() !== "";
}

/// Whether the filter is the one the panel opens with.
export function workGraphFilterIsDefault(filter: WorkGraphFilter): boolean {
  return !filter.showFinished && filter.openedGoals.length === 0 && !workGraphFilterNarrows(filter);
}

/// The filter with finished items shown or hidden. Hiding them drops the
/// finished statuses from the status filter: they would select nothing.
export function workGraphFilterShowFinished(filter: WorkGraphFilter, show: boolean): WorkGraphFilter {
  return {
    ...filter,
    showFinished: show,
    statuses: show ? filter.statuses : filter.statuses.filter((chip) => !WORKGRAPH_FINISHED_CHIPS.includes(chip)),
  };
}

/// The filter with one value of a list added or taken out.
export function workGraphFilterToggle<Key extends "statuses" | "holders" | "labels" | "priorities" | "openedGoals">(
  filter: WorkGraphFilter,
  key: Key,
  value: WorkGraphFilter[Key][number],
  on: boolean,
): WorkGraphFilter {
  const current = filter[key] as readonly string[];
  const without = current.filter((entry) => entry !== value);
  return { ...filter, [key]: on ? [...without, value] : without };
}

/// The filter with status, priority, holder, label and text cleared.
/// Whether finished items are shown stays as the person set it.
export function workGraphFilterCleared(filter: WorkGraphFilter): WorkGraphFilter {
  return { ...filter, statuses: [], holders: [], labels: [], priorities: [], text: "" };
}

/// Who holds an item: the owner's or claimant's name, with the key as the
/// id; WORKGRAPH_NOBODY and "Unassigned" when nobody does.
export function workGraphHolderOf(entry: WorkGraphModelItem, directory?: AgentDirectory): { id: string; name: string } {
  const owner = workGraphItemOwner(entry.item, directory);
  if (!owner) return { id: WORKGRAPH_NOBODY, name: "Unassigned" };
  return { id: owner.key || `name:${owner.name}`, name: owner.name };
}

export interface WorkGraphFacet<Id extends string = string> {
  id: Id;
  label: string;
  count: number;
}

export interface WorkGraphFilterView {
  /// The items the filters select.
  matched: ReadonlySet<string>;
  /// The selected items and the ancestors that place them in the tree.
  shown: ReadonlySet<string>;
  /// Shown items that are not selected: ancestors, and items kept in view.
  context: ReadonlySet<string>;
  /// Finished items left out because finished items are hidden. `byStatus`
  /// false: the finished rows are not held and the runtime counted them
  /// (how many in all, how many failed), so `completed` and `cancelled` are
  /// not known apart. `unknown`: the runtime gave no count either, so the
  /// figures here count none of them.
  hidden: { completed: number; cancelled: number; failed: number; total: number; byStatus: boolean; unknown?: boolean };
  /// Finished items in the ledger, shown or not.
  finished: number;
  /// Items before status, holder, label and text narrow them: the
  /// unfinished ones, with the finished ones when those are shown.
  inScope: number;
  /// The status chips with their counts under the other filters.
  statuses: WorkGraphFacet<WorkGraphStatusChip>[];
  /// The holders to choose from, most items first.
  holders: WorkGraphFacet[];
  priorities: WorkGraphFacet[];
  /// The labels to choose from, most items first.
  labels: WorkGraphFacet[];
}

const CHIP_WORDS: Record<WorkGraphStatusChip, string> = {
  in_progress: "In progress",
  blocked: "Blocked",
  ready: "Ready",
  completed: "Completed",
  cancelled: "Cancelled",
  failed: "Failed",
};

/// A status chip in words.
export function workGraphChipWord(chip: WorkGraphStatusChip): string {
  return CHIP_WORDS[chip];
}

function chipMatches(chip: WorkGraphStatusChip, entry: WorkGraphModelItem): boolean {
  if (chip === "ready") return entry.ready;
  return entry.status === chip;
}

type FilterOptions = {
  directory?: AgentDirectory;
  keep?: readonly string[];
  unheld?: { total: number; failed: number } | null;
};

type SearchRow = { holder: ReturnType<typeof workGraphHolderOf>; text?: string };

function sameOrder(a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
  if (a.size !== b.size) return false;
  const other = b.values();
  for (const id of a) if (other.next().value !== id) return false;
  return true;
}

/** One pane's index, scoped to its immutable ledger and agent names.
 * Descriptions are normalized lazily, only while searching. */
export function createWorkGraphFilter(model: WorkGraphModel, directory?: AgentDirectory) {
  const rows = new Map<string, SearchRow>();
  let previous: WorkGraphFilterView | undefined;
  return (filter: WorkGraphFilter, options: Omit<FilterOptions, "directory"> = {}) => {
    const view = filterWork(model, filter, { ...options, directory }, rows);
    // Longer words often leave the same visible rows. Keep both layouts
    // intact, but always report the latest facet counts and hidden totals.
    if (previous && sameOrder(view.shown, previous.shown) && sameOrder(view.context, previous.context)) {
      view.shown = previous.shown;
      view.context = previous.context;
    }
    previous = view;
    return view;
  };
}

/// Reads the model through a filter. `keep` names items that stay in view
/// whatever the filter says (the selected one), as context. `unheld` says
/// what the model does not hold: the finished items the runtime counted when
/// only the working set was read, and how many of them failed (null: it
/// gave no count). They are hidden and counted like the finished items the
/// model holds.
export function applyWorkGraphFilter(
  model: WorkGraphModel,
  filter: WorkGraphFilter,
  options: FilterOptions = {},
): WorkGraphFilterView {
  return filterWork(model, filter, options);
}

function filterWork(
  model: WorkGraphModel,
  filter: WorkGraphFilter,
  options: FilterOptions,
  rows?: Map<string, SearchRow>,
): WorkGraphFilterView {
  const words = filter.text.toLowerCase().split(/\s+/).filter(Boolean);
  const holderFilter = new Set(filter.holders);
  const labelFilter = new Set(filter.labels);
  // Mark descendants once, including through still-open children. Walking
  // from each finished row to its goal is quadratic on nested projects.
  const opened = new Set(filter.showFinished ? [] : filter.openedGoals);
  for (const id of opened) {
    const entry = model.items.get(id);
    if (entry) for (const child of entry.childIds) opened.add(child);
  }
  const offered = filter.showFinished ? [...WORKGRAPH_OPEN_CHIPS, ...WORKGRAPH_FINISHED_CHIPS] : WORKGRAPH_OPEN_CHIPS;
  const statusFilter = filter.statuses.filter((chip) => offered.includes(chip));
  const narrowsStatus = filter.statuses.length > 0;

  const matched = new Set<string>();
  const hidden: WorkGraphFilterView["hidden"] = { completed: 0, cancelled: 0, failed: 0, total: 0, byStatus: true };
  let finished = 0;
  if (options.unheld) {
    hidden.byStatus = false;
    hidden.failed = options.unheld.failed;
    hidden.total = options.unheld.total;
    finished = hidden.total;
  } else if (options.unheld === null) {
    hidden.byStatus = false;
    hidden.unknown = true;
  }
  let inScope = 0;
  const statusCounts = new Map<WorkGraphStatusChip, number>(offered.map((chip) => [chip, 0]));
  const holderCounts = new Map<string, { name: string; count: number }>();
  const labelCounts = new Map<string, number>();
  const priorityCounts = new Map<string, number>();

  // The runtime's counts say how many items finished while their rows are
  // not held. A finished item the model holds all the same (one a person has
  // open, read by its id) is among those counts: it is not counted again.
  const counted = options.unheld !== undefined;
  for (const id of model.order) {
    const entry = model.items.get(id)!;
    const terminal = isWorkGraphTerminal(entry.status);
    if (terminal && !counted) finished += 1;
    // The default: unfinished work, and finished work once it is shown (all
    // of it, or one goal's).
    if (terminal && !filter.showFinished && !opened.has(id)) {
      if (!counted) {
        hidden.total += 1;
        if (entry.status === "completed") hidden.completed += 1;
        else if (entry.status === "cancelled") hidden.cancelled += 1;
        else hidden.failed += 1;
      }
      continue;
    }
    inScope += 1;
    let row = rows?.get(id);
    if (!row) {
      row = { holder: workGraphHolderOf(entry, options.directory) };
      rows?.set(id, row);
    }
    const { holder } = row;
    const labels = entry.item.labels ?? [];
    if (words.length) {
      const text = row.text ??= [entry.title, entry.item.description, holder.name, entry.id, ...labels].join(" ").toLowerCase();
      if (!words.every(word => text.includes(word))) continue;
    }
    const passesStatus = !narrowsStatus || statusFilter.some((chip) => chipMatches(chip, entry));
    const passesHolder = holderFilter.size === 0 || holderFilter.has(holder.id);
    const passesLabel = labelFilter.size === 0 || labels.some((label) => labelFilter.has(label));
    // Each facet's counts stand under the other filters, never under itself.
    const priority = entry.item.priority || "medium";
    if (passesStatus && passesHolder && passesLabel) {
      priorityCounts.set(priority, (priorityCounts.get(priority) ?? 0) + 1);
    }
    if (filter.priorities.length && !filter.priorities.includes(priority)) continue;
    if (passesHolder && passesLabel) {
      for (const chip of offered) {
        if (chipMatches(chip, entry)) statusCounts.set(chip, (statusCounts.get(chip) ?? 0) + 1);
      }
    }
    if (passesStatus && passesLabel) {
      const known = holderCounts.get(holder.id);
      if (known) known.count += 1;
      else holderCounts.set(holder.id, { name: holder.name, count: 1 });
    }
    if (passesStatus && passesHolder) {
      for (const label of labels.length > 1 ? new Set(labels) : labels) labelCounts.set(label, (labelCounts.get(label) ?? 0) + 1);
    }
    if (passesStatus && passesHolder && passesLabel) matched.add(id);
  }

  // The tree stays a tree: every ancestor of a selected item is shown.
  const shown = new Set<string>(matched);
  const context = new Set<string>();
  const hold = (id: string) => {
    for (let current = model.items.get(id)?.parentId ?? null; current && !shown.has(current); current = model.items.get(current)?.parentId ?? null) {
      shown.add(current);
      context.add(current);
    }
  };
  for (const id of matched) hold(id);
  for (const id of options.keep ?? []) {
    if (!model.items.has(id) || shown.has(id)) continue;
    shown.add(id);
    context.add(id);
    hold(id);
  }

  const byCountThenLabel = <Id extends string>(a: WorkGraphFacet<Id>, b: WorkGraphFacet<Id>) =>
    b.count - a.count || compareDisplayNames(a.label, b.label);
  return {
    matched,
    shown,
    context,
    hidden,
    finished,
    inScope,
    statuses: offered.map((chip) => ({ id: chip, label: CHIP_WORDS[chip], count: statusCounts.get(chip) ?? 0 })),
    holders: [...holderCounts.entries()].map(([id, value]) => ({ id, label: value.name, count: value.count })).sort(byCountThenLabel),
    priorities: [...priorityCounts].map(([id, count]) => ({ id, label: humanizeEnum(id), count }))
      .sort((a, b) => ["low", "medium", "high"].indexOf(b.id) - ["low", "medium", "high"].indexOf(a.id)),
    labels: [...labelCounts.entries()].map(([label, count]) => ({ id: label, label, count })).sort(byCountThenLabel),
  };
}

/// The line under the filters: how many items are shown, of how many, and
/// how many finished ones are hidden, by status.
export function workGraphScopeText(view: WorkGraphFilterView, filter: WorkGraphFilter, partial = false): string {
  // With a goal's finished items opened the items shown are not all open.
  const noun = filter.showFinished || filter.openedGoals.length > 0 ? "item" : "open item";
  const count = workGraphFilterNarrows(filter)
    ? `Showing ${view.matched.size.toLocaleString()} of ${plural(view.inScope, noun)}`
    : plural(view.inScope, noun);
  const shown = filter.showFinished ? partial ? `${count} loaded` : `${count}, finished ones included` : count;
  // Finished rows that are not held and that the runtime did not count.
  if (view.hidden.unknown && view.hidden.total === 0) return filter.showFinished ? shown : joinMeta(shown, "finished items hidden");
  if (view.hidden.total === 0) return shown;
  // Counted by the runtime, not held: how many in all, and how many failed.
  if (!view.hidden.byStatus) {
    const failed = view.hidden.failed ? ` (${view.hidden.failed.toLocaleString()} failed)` : "";
    return joinMeta(shown, `${plural(view.hidden.total, "finished item")} hidden${failed}`);
  }
  const parts = [
    view.hidden.completed ? `${view.hidden.completed.toLocaleString()} completed` : "",
    view.hidden.cancelled ? `${view.hidden.cancelled.toLocaleString()} cancelled` : "",
    view.hidden.failed ? `${view.hidden.failed.toLocaleString()} failed` : "",
  ].filter(Boolean).join(", ");
  return joinMeta(shown, `${plural(view.hidden.total, "finished item")} hidden (${parts})`);
}

// ── The outline's order ──────────────────────────────────────────────────

export interface WorkGraphOutlineRow {
  id: string;
  depth: number;
  /// Shown to place its descendants, not selected itself.
  context: boolean;
}

/// Work in progress first, then what is blocked, what can start, what is
/// open, and finished work last.
function statusRank(entry: WorkGraphModelItem): number {
  switch (entry.status) {
    case "in_progress": return 0;
    case "blocked": return 1;
    case "open": return entry.ready ? 2 : 3;
    case "failed": return 5;
    case "completed": return 6;
    case "cancelled": return 7;
    default: return 4;
  }
}

/// The shown items as the Outline lists them: goals in the order the model
/// ranks them (in progress, blocked, open, finished), then the items under
/// no goal; under each parent its items by status, then oldest first.
export function workGraphOutlineRows(model: WorkGraphModel, view: Pick<WorkGraphFilterView, "shown" | "context">): WorkGraphOutlineRow[] {
  const position = new Map(model.order.map((id, index) => [id, index]));
  const byStatusThenAge = (a: string, b: string) =>
    statusRank(model.items.get(a)!) - statusRank(model.items.get(b)!) || (position.get(a) ?? 0) - (position.get(b) ?? 0);
  const goalRank = new Map<string, number>();
  model.frames.forEach((frame, index) => {
    if (frame.goalId && frame.depth === 1) goalRank.set(frame.goalId, index);
  });
  const roots: string[] = [];
  for (const id of model.order) {
    if (!view.shown.has(id)) continue;
    const parent = model.items.get(id)!.parentId;
    if (!parent || !view.shown.has(parent)) roots.push(id);
  }
  roots.sort((a, b) => {
    const aGoal = goalRank.get(a);
    const bGoal = goalRank.get(b);
    if (aGoal !== undefined && bGoal !== undefined) return aGoal - bGoal;
    if (aGoal !== undefined || bGoal !== undefined) return aGoal !== undefined ? -1 : 1;
    return byStatusThenAge(a, b);
  });
  const rows: WorkGraphOutlineRow[] = [];
  // Iterative, so a deep chain cannot overflow the stack.
  const stack: Array<[string, number]> = roots.map((id): [string, number] => [id, 0]).reverse();
  while (stack.length > 0) {
    const [id, depth] = stack.pop()!;
    rows.push({ id, depth, context: view.context.has(id) });
    const children = model.items.get(id)!.childIds.filter((child) => view.shown.has(child)).sort(byStatusThenAge);
    for (let index = children.length - 1; index >= 0; index -= 1) stack.push([children[index], depth + 1]);
  }
  return rows;
}
