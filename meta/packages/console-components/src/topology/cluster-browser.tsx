import React from "react";

import { Button, FilterBar, SegmentedControl, StatusMark } from "../panel-kit";
import { plural } from "../panel-kit/format";
import { KitGlyph } from "../panel-kit/glyphs";
import { NumberedName } from "../panel-kit/numbered-name";
import { pageRange, RangePager } from "../panel-kit/page-controls";
import { SearchPicker } from "../panel-kit/search-picker";
import type { GraphViewProps, VizEdge, VizNode } from "../viz/graph/types";
import { CLUSTERS, ringSlots } from "../viz/layout/clusters";
import { connectedClusters, type ClusterIndex, type TopologyCluster } from "./cluster-model";
import type { TopoEdge } from "./data";
import type { TopologyDrawerTarget } from "./topology-drawer";

type Page = { query: string; page: number };
type Detail = Page & { id: string; tab: "connections" | "members" };
type Pair = Page & { peer: string };
const GROUPS_PER_PAGE = 24;
const FIRST: Page = { query: "", page: 0 };

function activeSummary(group: TopologyCluster) {
  return group.working ? group.working.toLocaleString() + " working" : "";
}

function memberSummary(group: TopologyCluster) {
  const kind = group.members[0]?.kind;
  return plural(group.members.length, kind === "source" ? "channel" : kind === "store" ? "store" : "agent");
}

// Use the map's ring spacing and coordinator position. This is a single
// decorative mark per group, with one path per fill and status instead
// of a separate focus target and DOM element for every tiny dot.
const Rings = React.memo(function Rings({ group }: { group: TopologyCluster }) {
  const lead = group.members[0]?.kind === "coordinator";
  const members = lead ? group.members.slice(1) : group.members;
  const { radii, slots } = ringSlots(members.length, lead);
  const extent = Math.max(24, (radii.at(-1) ?? 0) + 5);
  const paths = new Map<string, string>();
  for (const [i, member] of members.entries()) {
    const { ring, angle } = slots[i]!;
    const r = radii[ring]!;
    const x = Math.round(Math.cos(angle) * r);
    const y = Math.round(Math.sin(angle) * r);
    const type = (member.live ? "active" : "idle") + (member.kind === "helper" ? " helper" : "");
    paths.set(type, (paths.get(type) ?? "") + `M${x - 2} ${y}a2 2 0 1 0 4 0a2 2 0 1 0-4 0`);
  }
  return (
    <svg className="topo-groups__rings" aria-hidden="true" viewBox={`${-extent} ${-extent} ${extent * 2} ${extent * 2}`}>
      {Array.from(paths, ([type, d]) => <path key={type} className={type} d={d} />)}
      {lead && <g className={group.members[0]!.live ? "active" : undefined}>
        <circle r={7} fill="none" stroke="currentColor" />
        <circle r={4.5} />
      </g>}
    </svg>
  );
});

function linkText(edge: VizEdge) {
  const data = edge.data as TopoEdge | undefined;
  if (edge.state === "pending") return data?.pendingAction === "disconnect" ? "Disconnecting" : "Connecting";
  if (edge.state === "failed") return edge.label || "Failed";
  if (data?.degraded) return "Not wired";
  if (data?.suppressed) return "Disconnected";
  if (data?.conflict) return "Conflict";
  if (edge.state === "declared") return "Declared";
  if (edge.relation === "traffic") return plural(edge.weight ?? 0, "message");
  if (edge.relation === "route") return "Route";
  if (edge.relation === "lineage") return "Parent to helper";
  return edge.relation === "cross" ? "Across teams" : "Wired";
}

function linkSummary(links: VizEdge[]) {
  const types = new Map<string, number>();
  for (const link of links) {
    const key = link.relation === "traffic" ? "message" : link.relation === "lineage" ? "helper"
      : link.relation === "route" ? link.state === "failed" ? "failed route" : "route" : linkText(link).toLowerCase();
    const count = link.relation === "traffic" ? link.weight ?? 0 : 1;
    types.set(key, (types.get(key) ?? 0) + count);
  }
  return Array.from(types, ([key, count]) =>
    key === "message" || key === "helper" || key.endsWith("route") ? plural(count, key) : count + " " + key,
  ).join(" · ");
}

function LinkRow({ edge, index, group, onPick, selected }: {
  edge: VizEdge; index: ClusterIndex; group: TopologyCluster; onPick: () => void; selected: boolean;
}) {
  const source = index.byId.get(edge.from)!;
  const target = index.byId.get(edge.to)!;
  // Keep each group's endpoints in the same column even as link direction changes.
  const reverse = (source.lane ?? "") !== group.id;
  const text = linkText(edge);
  const name = edge.title || `${source.label} ${edge.directed ? "to" : "and"} ${target.label} · ${text}`;
  return (
    <button type="button" className="topo-groups__link" onClick={onPick}
      title={name} aria-label={name} aria-current={selected || undefined} data-testid={"topology-group-link:" + edge.id}>
      <span className="topo-groups__name"><NumberedName>{reverse ? target.label : source.label}</NumberedName></span>
      <span className="topo-groups__relation" data-directed={edge.directed ? reverse ? "in" : "out" : undefined}>
        <span>{text}</span>
      </span>
      <span className="topo-groups__name"><NumberedName>{reverse ? source.label : target.label}</NumberedName></span>
    </button>
  );
}

function memberText(node: VizNode) {
  return [node.label, node.id, node.sublabel, node.statusLabel].join(" ");
}

interface Props {
  index: ClusterIndex;
  children: (focus: GraphViewProps["clusterFocus"]) => React.ReactNode;
  selection: TopologyDrawerTarget | null;
  onSelect: (target: TopologyDrawerTarget) => void;
}

/** Keep the entire zoomable map available. In dense maps, start with
 * readable group names, then follow a single pair to its actual links. */
export function ClusterBrowser({ index, children, selection, onSelect }: Props) {
  const [showMap, setShowMap] = React.useState<boolean | null>(null);
  const [pin, setPin] = React.useState<string | null>(null);
  const [allLinks, setAllLinks] = React.useState(false);
  const [overview, setOverview] = React.useState<Page>(FIRST);
  const [detail, setDetail] = React.useState<Detail | null>(null);
  const [pair, setPair] = React.useState<Pair | null>(null);
  const content = React.useRef<HTMLDivElement>(null);
  const back = React.useRef<HTMLButtonElement>(null);
  const origins = React.useRef<{ key: string; scroll: number }[]>([]);
  const dense = index.pairs > CLUSTERS.densePairs;
  const map = showMap ?? (index.groups.length <= 12 && !dense && !detail && !overview.query && !overview.page);
  const pinned = pin == null ? undefined : index.clusters.get(pin);
  const focus = React.useMemo(() => ({ id: pinned?.id, showAll: !dense || allLinks, onChange: setPin }), [pinned?.id, dense, allLinks]);
  const choices = React.useCallback(() => index.groups.map(row => ({
    key: ":" + row.id, label: row.label, detail: memberSummary(row) + " · " + plural(row.neighbors.size, "connected group"),
  })), [index]);
  const group = detail ? index.clusters.get(detail.id) : undefined;
  const peer = group && pair ? index.clusters.get(pair.peer) : undefined;
  const links = peer && group ? (peer === group ? group.internal : group.neighbors.get(peer.id)) : undefined;
  const pathDepth = !group ? 0 : links?.length ? 2 : 1;
  const depth = React.useRef(0);
  const mapOrigin = React.useRef<number | null>(null);
  const members = detail?.tab === "members";

  const leave = () => {
    if (pathDepth === 2) setPair(null);
    else setDetail(null);
  };
  const enter = (key: string) => {
    origins.current.push({ key, scroll: content.current?.scrollTop ?? 0 });
  };
  const home = () => {
    if (content.current) content.current.scrollTop = 0;
  };

  React.useLayoutEffect(() => {
    if (map) return;
    if (pathDepth < 2 && pair) setPair(null);
    if (pathDepth < 1 && detail) setDetail(null);
    if (mapOrigin.current != null && content.current) {
      content.current.scrollTop = mapOrigin.current;
      mapOrigin.current = null;
    }
    if (pathDepth === depth.current) return;
    if (pathDepth > depth.current) {
      home();
      back.current?.focus({ preventScroll: true });
    } else {
      const origin = origins.current[pathDepth];
      origins.current.length = pathDepth;
      const root = content.current;
      if (root) {
        root.scrollTop = origin?.scroll ?? 0;
        const trigger = Array.from(root.querySelectorAll<HTMLButtonElement>("button[data-key]"))
          .find(button => button.dataset.key === origin?.key);
        (trigger ?? back.current ?? root).focus({ preventScroll: true });
        trigger?.scrollIntoView?.({ block: "nearest" });
      }
    }
    depth.current = pathDepth;
  }, [pathDepth, map, detail, pair]);
  const state = pathDepth === 2 ? pair! : group ? detail! : overview;
  const update = (change: Page) => {
    home();
    if (pathDepth === 2) setPair({ ...pair!, ...change });
    else if (group) setDetail({ ...detail!, ...change });
    else setOverview(change);
  };
  const connections = React.useMemo(() => {
    if (!group) return [];
    const neighbors = connectedClusters(index, group);
    if (group.internal.length) neighbors.unshift({ group, links: group.internal });
    return neighbors.map(row => ({
      ...row, name: row.group === group ? "Within this group" : row.group.label, summary: linkSummary(row.links),
    }));
  }, [index, group]);
  const largestCount = connections.reduce((max, row) => Math.max(max, row.links.length), 1);
  const results = React.useMemo(() => {
    const terms = state.query.toLowerCase().split(/\s+/).filter(Boolean);
    const matches = (text: string) => {
      const key = text.toLowerCase();
      return terms.every(term => key.includes(term));
    };
    if (pathDepth === 2) {
      const entries = !terms.length ? links! : links!.filter(edge => matches([
        memberText(index.byId.get(edge.from)!), memberText(index.byId.get(edge.to)!), edge.relation, edge.label, edge.title, linkText(edge),
      ].join(" ")));
      return { kind: "links" as const, entries };
    }
    if (!group) {
      const entries = !terms.length ? index.groups : index.groups.filter(row => matches(row.label)
        || row.members.some(node => matches(row.label + " " + memberText(node))));
      return { kind: "groups" as const, entries };
    }
    if (members) {
      const entries = !terms.length ? group.members : group.members.filter(node => matches(group.label + " " + memberText(node)));
      return { kind: "members" as const, entries };
    }
    const entries = !terms.length ? connections
      : connections.filter(row => matches([row.name, row.group.label, row.summary].join(" ")));
    return { kind: "connections" as const, entries };
  }, [index, state.query, group, members, links, pathDepth, connections]);
  const range = pageRange(results.entries.length, results.kind === "groups" ? GROUPS_PER_PAGE : 16, state.page);
  const { start, end } = range;
  const backLabel = pathDepth === 2 ? "Connections" : "All groups";
  const inspect = map && pinned && pinned !== group;
  const action = inspect ? "Inspect group" : map ? "Browse groups" : "Full map";
  const switcher = (
    <Button size="sm" icon={<KitGlyph name={map ? "list" : "clusters"} />} collapsible
      className="topo-groups__switch" title={action} aria-label={action}
      onClick={() => {
        if (!map) mapOrigin.current = content.current?.scrollTop ?? 0;
        if (inspect) {
          // Back from a group opened on the map returns to its card.
          mapOrigin.current = null;
          depth.current = 0;
          origins.current = [{ key: pinned.id, scroll: 0 }];
          setOverview({ query: "", page: Math.floor(index.groups.indexOf(pinned) / GROUPS_PER_PAGE) });
          setPair(null);
          setDetail({ ...FIRST, id: pinned.id, tab: pinned.neighbors.size || pinned.internal.length ? "connections" : "members" });
        }
        setShowMap(!map);
      }} data-testid="topology-group-switch">{action}</Button>
  );
  const label = results.kind === "links" ? "Search links" : results.kind === "members"
    ? "Search members" : group ? "Search connected groups" : "Search groups or agents";

  const heading = group && pathDepth === 2 && peer && peer !== group ? group.label + " and " + peer.label : group?.label;
  const goPair = (id: string) => {
    enter(id);
    setPair({ ...FIRST, peer: id });
  };
  return (
    <div className="topo-groups" data-testid="topology-groups"
      onKeyDown={event => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing || event.defaultPrevented || map || !group
          || event.target instanceof HTMLSelectElement) return;
        event.stopPropagation();
        event.preventDefault();
        leave();
      }}>
      <div className="topo-groups__toolbar" data-overview={!map && !group || undefined}>
        <div className="topo-groups__bar" data-map={map || undefined}>
          {!map && group ? (
            <>
              <Button size="sm" ref={back} collapsible aria-label={backLabel} title={backLabel} icon={<KitGlyph name="arrow-right" className="topo-groups__back" />}
                onClick={leave} data-testid="topology-group-back">
                {backLabel}
              </Button>
              <div className="topo-groups__summary">
                <Rings group={group} />
                <div>
                  <h4 className="topo-groups__heading" title={heading}>{heading}</h4>
                  <span className="topo-groups__muted">
                    {pathDepth === 2
                      ? plural(links!.length, peer === group ? "internal link" : "link between groups", peer === group ? "internal links" : "links between groups")
                      : <>{[memberSummary(group), activeSummary(group)].filter(Boolean).join(" · ")}
                        <span className="topo-groups__degree"> · {plural(group.neighbors.size, "connected group")}</span></>}
                  </span>
                </div>
                {pathDepth === 2 && peer && peer !== group && <Rings group={peer} />}
              </div>
            </>
          ) : (
            <h4 className="topo-groups__heading">{plural(index.groups.length, "group")}</h4>
          )}
          {(!group || map) && <span className="topo-groups__muted">{plural(index.pairs, "linked pair")}</span>}
          {map && (
            <>
              <SearchPicker noun="group" label="Focus group" caption={pinned?.label ?? "Focus group"} choices={choices}
                className="topo-groups__focus" testId="topology-focus-group"
                reset={{ key: "", label: "Clear focus" }} value={pinned ? ":" + pinned.id : ""}
                onChange={key => setPin(key ? key.slice(1) : null)} />
              {dense && <Button size="sm" aria-pressed={allLinks} onClick={() => setAllLinks(value => !value)}
                data-testid="topology-all-links">All links</Button>}
              <span className="topo-groups__hint topo-groups__muted">
                {pinned ? plural(pinned.neighbors.size, "connected group") : "Select a group name to trace its links"}
              </span>
            </>
          )}
          {switcher}
        </div>
        {!map && (
          <div className="topo-groups__filters">
            <FilterBar
              search={{ label, placeholder: label, value: state.query, onChange: query => update({ query, page: 0 }),
                testId: "topology-group-search" }}
              onClear={() => update(FIRST)}
              ariaLabel="Filter topology groups"
            />
            {group && detail && pathDepth === 1 && <SegmentedControl
              options={[
                { id: "connections", label: "Connections", testId: "topology-group-tab:connections" },
                { id: "members", label: "Members", testId: "topology-group-tab:members" },
              ] as const}
              testId="topology-group-tab" value={detail.tab} ariaLabel="Group details"
              onChange={tab => { setDetail({ ...FIRST, id: group.id, tab }); home(); }}
            />}
            <div className="topo-groups__range">
              {range.total > 1
                ? <RangePager label={results.kind} range={range} onChange={page => update({ ...state, page })} />
                : <span className="topo-groups__muted" role="status">{plural(range.count, "result")}</span>}
            </div>
          </div>
        )}
      </div>
      {map ? <div className="topo-groups__map">{children(focus)}</div> : (
        <div className="topo-groups__content" ref={content} tabIndex={-1} data-testid="topology-group-results">
          {range.count === 0 ? (
            <div className="topo-groups__empty">
              {state.query ? "No matches"
                : <>No connections <Button size="sm" onClick={() => setDetail({ ...FIRST, id: group!.id, tab: "members" })}>View members</Button></>}
            </div>
          ) : null}
          {results.kind === "groups" && <div className="topo-groups__grid">
            {results.entries.slice(start, end).map(row => (
              <button key={row.id} type="button" data-key={row.id} className="topo-groups__card" title={row.label}
                data-testid={"topology-group:" + row.id}
                onClick={() => {
                  enter(row.id);
                  const match = overview.query.toLowerCase().split(/\s+/).every(term => row.label.toLowerCase().includes(term));
                  const connected = row.neighbors.size || row.internal.length;
                  setDetail({ id: row.id, query: match ? "" : overview.query, page: 0, tab: match && connected ? "connections" : "members" });
                }}>
                <Rings group={row} />
                <span className="topo-groups__copy">
                  <strong className="topo-groups__name"><NumberedName>{row.label}</NumberedName></strong>
                  <span>{memberSummary(row)}{row.working > 0 && <span className="topo-groups__active"> · {activeSummary(row)}</span>}</span>
                  <span className="topo-groups__muted">{plural(row.neighbors.size, "connected group")}</span>
                </span>
                <KitGlyph name="chevron" className="topo-groups__next" />
              </button>
            ))}
          </div>}
          {results.kind === "connections" && <div className="topo-groups__rows">
            {results.entries.slice(start, end).map(row => (
              <button key={row.group.id} type="button" className="topo-groups__row" data-key={row.group.id}
                onClick={() => goPair(row.group.id)} data-testid={"topology-group-neighbor:" + row.group.id}>
                <Rings group={row.group} />
                <span className="topo-groups__copy">
                  <strong className="topo-groups__name" title={row.group.label}><NumberedName>{row.name}</NumberedName></strong>
                  <span className="topo-groups__muted">{row.summary}</span>
                </span>
                <span className="topo-groups__compare" aria-hidden="true">
                  <span style={{ width: row.links.length * 100 / largestCount + "%" }} />
                </span>
                <span className="topo-groups__quantity">{plural(row.links.length, "link")}</span>
                <KitGlyph name="chevron" className="topo-groups__next" />
              </button>
            ))}
          </div>}
          {results.kind === "members" && <div className="topo-groups__rows">
            {results.entries.slice(start, end).map(node => (
              <button key={node.id} type="button" className="topo-groups__row" title={node.title || node.label}
                aria-current={selection?.id === node.id || undefined}
                onClick={() => onSelect({ id: node.id, kind: node.kind === "source" || node.kind === "store" ? node.kind : "agent" })}
                data-testid={"topology-group-member:" + node.id}>
                <StatusMark tone={node.tone} />
                <span className="topo-groups__copy">
                  <strong className="topo-groups__name"><NumberedName>{node.label}</NumberedName></strong>
                  {node.sublabel && <span className="topo-groups__name topo-groups__muted">{node.sublabel}</span>}
                </span>
                <span className="topo-groups__muted">{node.statusLabel}</span>
                <KitGlyph name="chevron" className="topo-groups__next" />
              </button>
            ))}
          </div>}
          {results.kind === "links" && <div className="topo-groups__rows">
            {results.entries.slice(start, end).map(edge => (
              <LinkRow edge={edge} group={group!} index={index} key={edge.id} selected={selection?.kind === "edge" && selection.id === edge.id}
                onPick={() => onSelect({ kind: "edge", id: edge.id })} />
            ))}
          </div>}
        </div>
      )}
    </div>
  );
}
