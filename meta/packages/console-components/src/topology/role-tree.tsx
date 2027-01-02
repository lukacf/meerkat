// Role tree: the team's agents grouped by role under one root (the Roles
// view). Each role is a collapsible section headed in the lanes' micro-label
// words; an agent is a chip with its status mark (shape, tone and, in the
// tooltip, the word). It draws no edges. Large roles start collapsed.

import { compareDisplayNames } from "../../../console-core/src/display-order";
import React from "react";

import { NumberedName } from "../panel-kit/numbered-name";
import { Button, StatusMark } from "../panel-kit";
import { humanizeEnum, plural } from "../panel-kit/format";
import type { TopoAgent, TopoGraph } from "./data";
import type { ConsoleTopologyAgentStatus } from "./types";
import { topologyStatusPresentation } from "./view-model";

interface RoleTreeProps {
  roles: ReturnType<typeof topologyRoles>;
  locate?: { id: string } | null;
  statusById: ReadonlyMap<string, ConsoleTopologyAgentStatus>;
  /** When given, agent chips are buttons that select the agent. */
  onSelectAgent?: (agentId: string) => void;
  /** The root's name: the team's display name when the host has one. */
  teamName?: string;
  /** The team's key (its id), the root's tooltip, as a role's key is its heading's. */
  teamKey?: string;
}

const COLLAPSE_THRESHOLD = 12;
const PAGE_SIZE = 48;

function Chevron({ open }: { open: boolean }): React.JSX.Element {
  return (
    <span className={`topo-roletree__chevron${open ? " is-open" : ""}`} aria-hidden="true">
      <svg viewBox="0 0 12 12" width="10" height="10"><path d="M4 2.5 7.5 6 4 9.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
    </span>
  );
}

export function topologyRoles(graph: TopoGraph, statusById: ReadonlyMap<string, ConsoleTopologyAgentStatus>) {
  // These counts belong to the same status snapshot as the sorted lists.
  // Keep each visible agent in its role only.
  let count = 0;
  let rootWorking = 0;
  const byRole = new Map<string, { agents: TopoAgent[]; working: number }>();
  for (const agent of graph.agents) {
    if (agent.kind === "external") continue;
    const status = statusById.get(agent.id);
    if (status?.retired) continue;
    let group = byRole.get(agent.role);
    if (!group) {
      group = { agents: [agent], working: 0 };
      byRole.set(agent.role, group);
    } else {
      group.agents.push(agent);
    }
    count++;
    if (status?.working) {
      group.working++;
      rootWorking++;
    }
  }
  const grouped = Array.from(byRole, ([role, group]) => {
    group.agents.sort((left, right) => compareDisplayNames(left.label, right.label));
    return [role, group.agents, group.working] as const;
  }).sort(([left], [right]) => compareDisplayNames(left, right));
  return { count, rootWorking, grouped };
}

// The observer lives until unmount, across many sets of role members.
function useKeepFocusVisible(tree: React.RefObject<HTMLDivElement | null>) {
  React.useEffect(() => {
    const element = tree.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const resize = new ResizeObserver(() => {
      const active = element.ownerDocument.activeElement;
      if (active && element.contains(active)) active.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    });
    resize.observe(element);
    return () => resize.disconnect();
  }, [tree]);
}

export function RoleTree({
  roles: { count, rootWorking, grouped },
  locate,
  statusById,
  onSelectAgent,
  teamName,
  teamKey,
}: RoleTreeProps): React.JSX.Element {
  const [rootOpen, setRootOpen] = React.useState(true);
  const [expanded, setExpanded] = React.useState(() => new Map<string, boolean>());
  const [pages, setPages] = React.useState(() => new Map<string, number>());
  const goTo = (role: string, page: number) => setPages(previous => new Map(previous).set(role, page));
  const pending = React.useRef<string | null>(null);
  const located = React.useRef<typeof locate>(null);
  const tree = React.useRef<HTMLDivElement>(null);
  React.useLayoutEffect(() => {
    if (!locate || located.current === locate) return;
    for (const [role, list] of grouped) {
      const index = list.findIndex(agent => agent.id === locate.id);
      if (index < 0) continue;
      located.current = locate;
      pending.current = locate.id;
      setRootOpen(true);
      setExpanded(previous => new Map(previous).set(role, true));
      goTo(role, Math.floor(index / PAGE_SIZE));
      break;
    }
  }, [locate, grouped]);
  React.useLayoutEffect(() => {
    if (!pending.current) return;
    const match = tree.current?.querySelector<HTMLElement>(".topo-roletree__agent.is-found");
    if (!match) return;
    pending.current = null;
    match.focus({ preventScroll: true });
    match.scrollIntoView?.({ block: "center", inline: "nearest" });
  });
  useKeepFocusVisible(tree);
  return (
    <div ref={tree} className="topo-roletree" data-testid="topology-roles">
      <div className="topo-roletree__row">
        <button
          type="button"
          className={`topo-roletree__mob${rootWorking ? " is-busy" : ""}`}
          aria-expanded={rootOpen}
          onClick={() => setRootOpen(value => !value)}
        >
          <Chevron open={rootOpen} />
          <span className="topo-roletree__label" title={teamKey?.trim() || undefined}>{teamName?.trim() || "Team"}</span>
          <span className="topo-roletree__count">
            {plural(count, "agent")} · {plural(grouped.length, "role")}
            {rootWorking ? ` · ${rootWorking} working now` : ""}
          </span>
        </button>
      </div>
      {rootOpen && grouped.map(([role, list, busy]) => {
        const open = expanded.get(role) ?? list.length <= COLLAPSE_THRESHOLD;
        const pageCount = Math.ceil(list.length / PAGE_SIZE);
        const page = Math.min(pageCount - 1, pages.get(role) ?? 0);
        const first = page * PAGE_SIZE;
        const last = Math.min(list.length, first + PAGE_SIZE);
        const roleName = humanizeEnum(role) || role;
        return (
          <div className="topo-roletree__section" key={role}>
            <button
              type="button"
              className={`topo-roletree__role${busy ? " is-busy" : ""}`}
              aria-expanded={open}
              onClick={() => setExpanded(previous => new Map(previous).set(role, !open))}
            >
              <Chevron open={open} />
              <span className="topo-roletree__label" title={role}>{roleName}</span>
              <span className="topo-roletree__count">{list.length.toLocaleString()}</span>
              {busy ? (
                <span className="topo-roletree__busy">
                  <StatusMark tone="live" />
                  <span>{busy} working</span>
                </span>
              ) : null}
            </button>
            {open && pageCount > 1 && (
              <div className="topo-roletree__pages">
                <Button size="sm" variant="ghost" aria-label={`Previous ${roleName} agents`}
                  aria-disabled={page === 0} onClick={() => page > 0 && goTo(role, page - 1)}>Previous</Button>
                <span role="status">{(first + 1).toLocaleString()}–{last.toLocaleString()} of {list.length.toLocaleString()}</span>
                <Button size="sm" variant="ghost" aria-label={`Next ${roleName} agents`}
                  aria-disabled={page === pageCount - 1} onClick={() => page < pageCount - 1 && goTo(role, page + 1)}>Next</Button>
              </div>
            )}
            {open && (
              <div className="topo-roletree__pod">
                {list.slice(first, last).map((agent) => {
                  const status = statusById.get(agent.id) || { working: false };
                  const presentation = topologyStatusPresentation(status);
                  const chip = (
                    <>
                      <StatusMark tone={presentation.tone} />
                      <span className="topo-roletree__agent-label"><NumberedName>{agent.label || agent.id}</NumberedName></span>
                    </>
                  );
                  const chipClass = `topo-roletree__agent${status.working ? " is-busy" : ""}${agent.kind === "helper" ? " is-helper" : ""}${locate?.id === agent.id ? " is-found" : ""}`;
                  const chipTitle = `${agent.id} · ${presentation.word}`;
                  return onSelectAgent ? (
                    <button
                      key={agent.id}
                      type="button"
                      className={`${chipClass} is-interactive`}
                      data-testid={`topology-node:${agent.id}`}
                      title={chipTitle}
                      onClick={() => onSelectAgent(agent.id)}
                    >
                      {chip}
                    </button>
                  ) : (
                    <div
                      key={agent.id}
                      tabIndex={locate?.id === agent.id ? -1 : undefined}
                      className={chipClass}
                      data-testid={`topology-node:${agent.id}`}
                      title={chipTitle}
                    >
                      {chip}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}
