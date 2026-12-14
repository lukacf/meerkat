import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import type { AgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import type { VizRelation } from "../../../packages/console-components/src/viz";
import { workGraphHolderOf } from "./workgraph-filter";
import { isWorkGraphTerminal, workGraphBlockerResolved, workGraphStatusWord } from "./workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem, WorkGraphModelLink } from "./workgraph-layout";

// Above this size, skip the initial canvas layout entirely.
export const WORKGRAPH_OVERVIEW_THRESHOLD = 32;

/** A link or a place in a goal makes a diagram useful. Count distinct
 * participating items, not edges: a dense subgraph of a dozen tasks can
 * coexist with hundreds of independent tasks in the same read. */
export function preferWorkCards(model: WorkGraphModel, matches: ReadonlySet<string>) {
  if (matches.size <= WORKGRAPH_OVERVIEW_THRESHOLD) return false;
  const connected = new Set<string>();
  for (const id of matches) {
    const parent = model.items.get(id)?.parentId;
    if (parent) {
      connected.add(id);
      if (matches.has(parent)) connected.add(parent);
    }
    if (connected.size * 2 >= matches.size) return false;
  }
  for (const link of model.links) {
    if (!matches.has(link.from) || !matches.has(link.to)) continue;
    connected.add(link.from);
    connected.add(link.to);
    if (connected.size * 2 >= matches.size) return false;
  }
  return true;
}

export type WorkGroupBy = "holder" | "status";

const states = ["blocked", "failed", "reclaim", "ready", "in_progress", "open", "completed", "cancelled", "other"] as const;
export type WorkState = typeof states[number];

export function workState(entry: WorkGraphModelItem): WorkState {
  if (entry.ready) return entry.status === "in_progress" ? "reclaim" : "ready";
  return states.find(state => state === entry.status) ?? "other";
}

export function workStateRank(state: WorkState) {
  return states.indexOf(state);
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
    rank(a) - rank(b) || b.items.length - a.items.length || compareDisplayNames(a.name, b.name));

  const endpoints = new Set<string>();
  const visibleLinks = model.links.filter(link => {
    if (hiddenRelations.includes(link.relation) || !visible.has(link.from) || !visible.has(link.to)
      || (context?.has(link.from) && context.has(link.to))) return false;
    endpoints.add(link.from);
    endpoints.add(link.to);
    return true;
  });
  // A few links can coexist with hundreds of independent tasks. Offer a
  // separate way through those tasks, excluding the whole visible graph
  // (not just the current trace) and keeping the group totals unchanged.
  const outside: WorkGraphModelItem[] = [];
  if (visibleLinks.length && endpoints.size < visible.size) {
    const buckets = new Map<WorkState, WorkGraphModelItem[]>(states.map(state => [state, []]));
    for (const id of model.order) {
      if (!visible.has(id) || context?.has(id) || endpoints.has(id)) continue;
      const item = model.items.get(id)!;
      buckets.get(workState(item))!.push(item);
    }
    for (const bucket of buckets.values()) for (const item of bucket) outside.push(item);
  }
  return {
    outside,
    goals: sorted(goals), holder: sorted(holders), status: sorted(statuses),
    goalCount, otherCount, ...orderWorkLinks(model, visibleLinks),
    groupBy: (holders.size > 1 && holders.size <= 24 ? "holder" : "status") as WorkGroupBy,
  };
}

export type WorkOverview = ReturnType<typeof buildWorkGraphOverview>;

export function findWorkGroup(map: WorkOverview, key: string | null | undefined) {
  if (!key) return undefined;
  const groups = key.startsWith("goal:") ? map.goals : key.startsWith("holder:") ? map.holder : map.status;
  return groups.find(group => group.key === key);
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
  const rank = (item: WorkGraphModelItem) => item.isGoal ? -1 : workStateRank(workState(item));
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
  let hasImpact = false;
  const path = new Set(model.criticalPath.edgeIds);
  for (const link of links) {
    row(link.from).after.push(link);
    row(link.to).before.push(link);
    path.delete(link.id);
    if (!hasImpact && activeDependency(model, link)) hasImpact = true;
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
  return { neighbors, start, route, hasBranches: best > 1, hasImpact };
}

/** A failed or cancelled prerequisite still blocks other work. It does
 * not itself count as unfinished work waiting on a prerequisite. */
function activeDependency(model: WorkGraphModel, link: WorkGraphModelLink) {
  return link.relation === "blocks" && !workGraphBlockerResolved(model.items.get(link.from)?.item)
    && !isWorkGraphTerminal(model.items.get(link.to)!.status);
}

export type ImpactGroup = "holder" | "goal";
interface Endpoint {
  id: string;
  name: string;
}

/** Index endpoints once per item. The holder of a goal can differ from
 * the holder of a task under it. A goal always means the top-level goal
 * shown in the overview. Offer a grouping only if it crosses a boundary. */
export function impactEndpoints(
  model: WorkGraphModel, links: readonly WorkGraphModelLink[], directory?: AgentDirectory,
) {
  const members = new Map<string, Record<ImpactGroup, Endpoint>>();
  function member(id: string) {
    let entry = members.get(id);
    if (!entry) {
      const item = model.items.get(id)!;
      const goal = item.goalId && model.items.get(item.goalId);
      entry = {
        holder: workGraphHolderOf(item, directory),
        goal: goal ? { id: goal.id, name: goal.title } : { id: "", name: "No goal" },
      };
      members.set(id, entry);
    }
    return entry;
  }
  const dependencies: WorkGraphModelLink[] = [];
  let holder = false;
  let goal = false;
  for (const link of links) {
    if (!activeDependency(model, link)) continue;
    const source = member(link.from);
    const target = member(link.to);
    holder ||= source.holder.id !== target.holder.id;
    goal ||= source.goal.id !== target.goal.id;
    dependencies.push(link);
  }
  return { members, dependencies, holder, goal };
}

/** A row describes a direction, e.g. A holds up B. Count work items on
 * each side independently. Three prerequisites for a single task are
 * three links but only one waiting task. Keep the actual links in their
 * original order so opening a row also reveals critical links first. */
export function groupImpactLinks(index: ReturnType<typeof impactEndpoints>, by: ImpactGroup) {
  type Pair = { key: string; from: Endpoint; to: Endpoint; links: WorkGraphModelLink[] };
  const sources = new Map<string, Map<string, Pair>>();
  const groups = new Map<string, { key: string; label: string; detail?: string; count: number }>();
  const pairs: Pair[] = [];
  function count(endpoint: Endpoint) {
    const found = groups.get(endpoint.id);
    if (found) found.count++;
    else groups.set(endpoint.id, { key: endpoint.id, label: endpoint.name, count: 1 });
  }
  for (const link of index.dependencies) {
    const from = index.members.get(link.from)![by];
    const to = index.members.get(link.to)![by];
    if (from.id === to.id) continue;
    count(from);
    count(to);
    let targets = sources.get(from.id);
    if (!targets) sources.set(from.id, targets = new Map());
    let pair = targets.get(to.id);
    if (!pair) {
      pair = { key: JSON.stringify([from.id, to.id]), from, to, links: [] };
      targets.set(to.id, pair);
      pairs.push(pair);
    }
    pair.links.push(link);
  }
  // Distinct goals and workers can share a display name. Disambiguate
  // those entries only, in both the picker and the diagram.
  const names = new Map<string, string>();
  for (const entry of groups.values()) {
    const other = names.get(entry.label);
    if (other !== undefined) {
      entry.detail = entry.key;
      groups.get(other)!.detail = other;
    } else names.set(entry.label, entry.key);
  }
  const rows = pairs.map(pair => ({
    ...pair,
    blockers: pair.links.length === 1 ? 1 : new Set(pair.links.map(link => link.from)).size,
    waiting: pair.links.length === 1 ? 1 : new Set(pair.links.map(link => link.to)).size,
  }));
  rows.sort((a, b) => b.waiting - a.waiting || b.blockers - a.blockers || b.links.length - a.links.length);
  return { rows, groups };
}

export interface WorkImpact {
  item: WorkGraphModelItem;
  direct: number;
  sole: number;
  downstream: number;
}

/** Rank only the links in the current picture. Multiple paths to the same
 * item contribute once. Test for other prerequisites against the full
 * snapshot, including references beyond the loaded or filtered items. */
export function workGraphImpact(model: WorkGraphModel, links: readonly WorkGraphModelLink[]): WorkImpact[] {
  const keys = new Map<string, number>();
  const edges: number[][] = [];
  const key = (id: string) => {
    const index = keys.get(id);
    if (index !== undefined) return index;
    keys.set(id, edges.length);
    return edges.push([]) - 1;
  };
  const rows = new Map<number, WorkImpact>();
  for (const link of links) {
    if (!activeDependency(model, link)) continue;
    const source = key(link.from);
    edges[source]!.push(key(link.to));
    let row = rows.get(source);
    if (!row) {
      row = { item: model.items.get(link.from)!, direct: 0, sole: 0, downstream: 0 };
      rows.set(source, row);
    }
    row.direct++;
    if (model.items.get(link.to)!.unresolvedBlockerIds.length === 1) row.sole++;
  }

  const reach = downstreamCounts(edges);
  for (const [source, row] of rows) row.downstream = reach[source]!;
  return [...rows.values()];
}

/** Collapse dependency cycles, then merge downstream sets from leaves to
 * roots. A bit per item keeps diamonds exact and avoids re-walking a long
 * chain for each of its steps. Only used while the Impact view is open. */
function downstreamCounts(edges: number[][]): Uint32Array {
  // Iterative Kosaraju. The first pass records DFS finish order.
  const n = edges.length;
  const parents: number[][] = Array.from({ length: n }, () => []);
  const next = new Uint32Array(n);
  const seen = new Uint8Array(n);
  const order: number[] = [];
  const stack: number[] = [];
  for (let root = 0; root < n; root++) {
    if (seen[root]) continue;
    stack.push(root);
    seen[root] = 1;
    while (stack.length) {
      const current = stack[stack.length - 1]!;
      const offset = next[current]!;
      const child = edges[current]![offset];
      if (child === undefined) {
        order.push(current);
        stack.pop();
        continue;
      }
      next[current] = offset + 1;
      parents[child]!.push(current);
      if (seen[child]) continue;
      stack.push(child);
      seen[child] = 1;
    }
  }

  // Visit predecessors in reverse finish order. Members of a cycle
  // have identical reach, so only one row per component is needed.
  const groups: number[][] = [];
  const groupOf = new Int32Array(n).fill(-1);
  for (let i = n - 1; i >= 0; i--) {
    const root = order[i]!;
    if (groupOf[root] !== -1) continue;
    const members = [root];
    const group = groups.length;
    groups.push(members);
    groupOf[root] = group;
    for (let j = 0; j < members.length; j++) {
      for (const parent of parents[members[j]!]!) {
        if (groupOf[parent] !== -1) continue;
        groupOf[parent] = group;
        members.push(parent);
      }
    }
  }

  // Count disjoint batches of targets. A row needs at most 128 bytes
  // regardless of the total number of items loaded. For chains most
  // rows reach all or none of the batch, so skip the word-by-word union.
  const words = Math.min(32, Math.ceil(n / 32));
  const bits = new Uint32Array(groups.length * words);
  const reached = new Uint16Array(groups.length);
  const totals = new Uint32Array(groups.length);
  for (let start = 0; start < n; start += words * 32) {
    const end = Math.min(n, start + words * 32);
    const size = end - start;
    bits.fill(0);
    for (let i = groups.length - 1; i >= 0; i--) {
      const base = i * words;
      let any = false;
      let full = false;
      members: for (const id of groups[i]!) {
        if (id >= start && id < end) {
          bits[base + ((id - start) >>> 5)]! |= 1 << (id & 31);
          any = true;
        }
        for (const child of edges[id]!) {
          const below = groupOf[child]!;
          if (below === i || !reached[below]) continue;
          if (reached[below] === size) {
            full = true;
            break members;
          }
          // A longer path has already contributed this child's whole row.
          if (child >= start && child < end && (bits[base + ((child - start) >>> 5)]! & (1 << (child & 31)))) continue;
          const from = below * words;
          for (let j = 0; j < words; j++) bits[base + j]! |= bits[from + j]!;
          any = true;
        }
      }
      let count = full ? size : 0;
      if (any && !full) {
        for (let j = 0; j < words; j++) count += bitCount(bits[base + j]!);
      }
      reached[i] = count;
      totals[i]! += count;
    }
  }
  const counts = new Uint32Array(n);
  for (let i = 0; i < n; i++) counts[i] = totals[groupOf[i]!]! - 1; // Exclude the item itself.
  return counts;
}

// Population count in parallel pairs, nibbles and bytes. Unlike clearing
// one bit at a time, a long path costs no more per word than a sparse one.
function bitCount(word: number): number {
  const pairs = word - ((word >>> 1) & 0x55555555);
  const nibbles = (pairs & 0x33333333) + ((pairs >>> 2) & 0x33333333);
  return Math.imul((nibbles + (nibbles >>> 4)) & 0x0f0f0f0f, 0x01010101) >>> 24;
}
