import type { AgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import { workGraphHolderOf } from "./workgraph-filter";
import { isWorkGraphTerminal, workGraphBlockerResolved } from "./workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem } from "./workgraph-layout";
import { workState, workStateLabel, workStateRank } from "./workgraph-overview";
import type { WorkState } from "./workgraph-overview";

export const CARD_GROUPS = { holder: "Holder", goal: "Goal", status: "Status", priority: "Priority", none: "None" };
export type CardGrouping = keyof typeof CARD_GROUPS;
export const GROUP_ORDERS = { size: "By size", attention: "Attention", name: "Name A–Z" };
export type GroupOrder = keyof typeof GROUP_ORDERS;

export const CARD_ORDERS = {
  attention: "Attention first", priority: "Priority", blocking: "Most blocking",
  updated: "Recently updated", oldest: "Oldest first", newest: "Newest first", title: "Title A–Z",
};
export type CardOrder = keyof typeof CARD_ORDERS;
export const CARD_SIZES = { 25: "Compact", 50: "Standard", 100: "Detailed" };
export type CardSize = keyof typeof CARD_SIZES;

export interface WorkCardRow {
  key: string;
  entry: WorkGraphModelItem;
  holder: ReturnType<typeof workGraphHolderOf>;
  state: WorkState;
  priority: number;
  blocking: number;
  created: number;
  updated: number;
}

export interface WorkCardGroup {
  key: string;
  name: string;
  rows: WorkCardRow[];
  counts: Map<WorkState, number>;
  rank: number;
  detail?: string;
}

const time = (stamp?: string) => stamp ? Date.parse(stamp) : NaN;

// An ancestor retained to explain a match (or an open drawer) is not
// another result. Index the whole read, independent of the SVG node budget.
export function workCardRows(model: WorkGraphModel, visible: ReadonlySet<string>,
  context?: ReadonlySet<string>, directory?: AgentDirectory): WorkCardRow[] {
  const rows: WorkCardRow[] = [];
  for (const id of visible) {
    if (context?.has(id)) continue;
    const entry = model.items.get(id);
    if (!entry) continue;
    const { item } = entry;
    let blocking = 0;
    if (!workGraphBlockerResolved(item)) {
      for (const next of entry.dependentIds) {
        const dependent = model.items.get(next);
        if (dependent && !isWorkGraphTerminal(dependent.status)) blocking++;
      }
    }
    const created = time(item.created_at);
    const updated = time(item.updated_at);
    rows.push({
      key: id, entry, holder: workGraphHolderOf(entry, directory), state: workState(entry),
      priority: item.priority === "high" ? 0 : item.priority === "low" ? 2 : 1,
      blocking, created, updated: Number.isFinite(updated) ? updated : created,
    });
  }
  return rows;
}

// Unknown dates sort last in both directions. The read's stable item order
// breaks ties, including repeated titles and identical creation timestamps.
function byTime(a: number, b: number, descending = false) {
  if (!Number.isFinite(a)) return Number.isFinite(b) ? 1 : 0;
  if (!Number.isFinite(b)) return -1;
  return descending ? b - a : a - b;
}

export function orderWorkCards(rows: WorkCardRow[], order: CardOrder) {
  return [...rows].sort((a, b) => {
    switch (order) {
      case "title": return compareDisplayNames(a.entry.title, b.entry.title);
      case "updated": return byTime(a.updated, b.updated, true);
      case "oldest": return byTime(a.created, b.created);
      case "newest": return byTime(a.created, b.created, true);
    }
    const priority = a.priority - b.priority;
    const blocking = b.blocking - a.blocking;
    if (order === "blocking" && blocking) return blocking;
    if (order === "priority" && priority) return priority;
    return workStateRank(a.state) - workStateRank(b.state) || blocking || priority || byTime(a.created, b.created);
  });
}

export function groupWorkCards(model: WorkGraphModel, rows: WorkCardRow[], by: CardGrouping, order: GroupOrder = "size") {
  const groups = new Map<string, WorkCardGroup>();
  if (by === "none") return [];
  for (const row of rows) {
    const { entry, holder, state, priority } = row;
    let id: string;
    let name: string;
    let rank = 0;
    switch (by) {
      case "goal": {
        const goal = entry.goalId ? model.items.get(entry.goalId) : undefined;
        id = goal?.id ?? "";
        name = goal?.title ?? "No goal";
        break;
      }
      case "holder":
        id = holder.id;
        name = holder.name;
        break;
      case "status":
        id = state;
        name = workStateLabel(state);
        rank = workStateRank(state);
        break;
      case "priority":
        id = ["high", "medium", "low"][priority];
        name = ["High", "Medium", "Low"][priority];
        rank = priority;
        break;
    }
    let group = groups.get(id);
    if (!group) {
      group = { key: `${by}:${id}`, name, rows: [], counts: new Map(), rank };
      groups.set(id, group);
    }
    if (order === "attention" && (by === "holder" || by === "goal")) {
      const urgency = workStateRank(state);
      group.rank = group.rows.length ? Math.min(group.rank, urgency) : urgency;
    }
    group.rows.push(row);
    group.counts.set(state, (group.counts.get(state) ?? 0) + 1);
  }
  const names = new Map<string, WorkCardGroup>();
  for (const group of groups.values()) {
    const other = names.get(group.name);
    if (other) {
      other.detail = other.key.slice(by.length + 1);
      group.detail = group.key.slice(by.length + 1);
    } else names.set(group.name, group);
  }
  return [...groups.values()].sort((a, b) =>
    a.rank - b.rank || (order === "name" ? 0 : b.rows.length - a.rows.length) || compareDisplayNames(a.name, b.name));
}
