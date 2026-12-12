import type { AgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import type { VizRelation } from "../../../packages/console-components/src/viz";
import { workGraphHolderOf } from "./workgraph-filter";
import { workGraphStatusWord } from "./workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem, WorkGraphModelLink } from "./workgraph-layout";

// Below this size the individual cards are usually the most useful view.
export const WORKGRAPH_OVERVIEW_THRESHOLD = 32;

export type WorkGroupBy = "holder" | "status";

const states = ["blocked", "failed", "reclaim", "ready", "in_progress", "open", "completed", "cancelled", "other"] as const;
export type WorkState = typeof states[number];

export function workState(entry: WorkGraphModelItem): WorkState {
  if (entry.ready) return entry.status === "in_progress" ? "reclaim" : "ready";
  return states.find(state => state === entry.status) ?? "other";
}

export function workStateLabel(state: WorkState) {
  return state === "reclaim" ? "Ready to reclaim" : workGraphStatusWord(state);
}

export interface WorkGroup {
  key: string;
  type: WorkGroupBy | "goal";
  name: string;
  items: WorkGraphModelItem[];
  counts: Map<WorkState, number>;
}

export function groupBreakdown(group: WorkGroup) {
  return states.flatMap(state => {
    const count = group.counts.get(state);
    return count ? [{ state, count, label: workStateLabel(state) }] : [];
  });
}

/** The same item can appear at the end of several links, but contributes to
 * exactly one total. Keep context (e.g. the hidden parent of a match) as a
 * label or a link endpoint only. Never count it as another search result. */
export function buildWorkGraphOverview(
  model: WorkGraphModel,
  visible: ReadonlySet<string>,
  context: ReadonlySet<string> | undefined,
  hiddenRelations: readonly VizRelation[],
  directory?: AgentDirectory,
) {
  const goals = new Map<string, WorkGroup>();
  const holders = new Map<string, WorkGroup>();
  const statuses = new Map<string, WorkGroup>();
  function add(
    groups: Map<string, WorkGroup>, type: WorkGroup["type"], id: string, name: string,
    item: WorkGraphModelItem, state: WorkState,
  ) {
    let group = groups.get(id);
    if (!group) {
      group = { key: `${type}:${id}`, type, name, items: [], counts: new Map() };
      groups.set(id, group);
    }
    group.items.push(item);
    group.counts.set(state, (group.counts.get(state) ?? 0) + 1);
  }
  let otherCount = 0;
  let goalCount = 0;
  for (const id of model.order) {
    if (!visible.has(id) || context?.has(id)) continue;
    const item = model.items.get(id)!;
    const state = workState(item);
    const goal = item.goalId ? model.items.get(item.goalId) : null;
    if (goal) {
      goalCount++;
      add(goals, "goal", goal.id, goal.title, item, state);
    } else {
      otherCount++;
      const holder = workGraphHolderOf(item, directory);
      add(holders, "holder", holder.id, holder.name, item, state);
      add(statuses, "status", state, workStateLabel(state), item, state);
    }
  }
  const rank = (group: WorkGroup) => states.findIndex(state => group.counts.has(state));
  const sorted = (groups: Map<string, WorkGroup>) => [...groups.values()].sort((a, b) =>
    rank(a) - rank(b) || b.items.length - a.items.length || a.name.localeCompare(b.name));

  const visibleLinks = model.links.filter(link =>
    !hiddenRelations.includes(link.relation) && visible.has(link.from) && visible.has(link.to)
    && !(context?.has(link.from) && context.has(link.to)));
  return {
    goals: sorted(goals), holder: sorted(holders), status: sorted(statuses),
    goalCount, otherCount, ...orderWorkLinks(model, visibleLinks),
    groupBy: (holders.size > 1 && holders.size <= 24 ? "holder" : "status") as WorkGroupBy,
  };
}

/** Links between real endpoints only. Put the longest chain first, in
 * path order, and include each other link once. */
export function orderWorkLinks(model: WorkGraphModel, visible: readonly WorkGraphModelLink[]) {
  const critical = new Set(model.criticalPath.edgeIds);
  const path = new Map<string, WorkGraphModelLink>();
  const dependencies: WorkGraphModelLink[] = [];
  const related: WorkGraphModelLink[] = [];
  for (const link of visible) {
    if (critical.has(link.id)) path.set(link.id, link);
    else if (link.relation === "blocks") dependencies.push(link);
    else related.push(link);
  }
  const links = model.criticalPath.edgeIds.flatMap(id => path.get(id) ?? []).concat(dependencies, related);
  return { links, critical };
}

/** A goal opens with its own item. Within it or a workload, make it easy to
 * find the blockers, then work that can start. Preserve creation order on ties. */
export function orderedGroupItems(group: WorkGroup) {
  const rank = (item: WorkGraphModelItem) => item.isGoal ? -1 : states.indexOf(workState(item));
  return [...group.items].sort((a, b) => rank(a) - rank(b));
}

export interface WorkNeighbors {
  id: string;
  before: WorkGraphModelLink[];
  after: WorkGraphModelLink[];
}

/** Index each visible link at both ends. This lets a large fan or a long
 * chain be explored in either direction without rebuilding its layout.
 * The critical path is navigable only when every step is present. */
export function indexWorkGraphLinks(links: readonly WorkGraphModelLink[], model: WorkGraphModel) {
  const neighbors = new Map<string, WorkNeighbors>();
  const row = (id: string) => {
    let entry = neighbors.get(id);
    if (!entry) {
      entry = { id, before: [], after: [] };
      neighbors.set(id, entry);
    }
    return entry;
  };
  const path = new Set(model.criticalPath.edgeIds);
  for (const link of links) {
    row(link.from).after.push(link);
    row(link.to).before.push(link);
    path.delete(link.id);
  }
  const route = path.size === 0 && model.criticalPath.itemIds.length > 2 ? model.criticalPath.itemIds : [];
  // Prefer an item with work on both sides. A highly connected hub wins
  // over a short path, including a hub with links on just one side.
  let start: WorkNeighbors | undefined;
  let best = -1;
  for (const item of neighbors.values()) {
    const score = item.after.length + item.before.length + (item.before.length && item.after.length ? 1 : 0);
    if (score > best) {
      best = score;
      start = item;
    }
  }
  if (route.length && best < 10) start = neighbors.get(route[1]!);
  return { neighbors, start, route, hasBranches: best > 1 };
}
