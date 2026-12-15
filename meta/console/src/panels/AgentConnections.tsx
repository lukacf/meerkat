import { displayAgentGroup } from "../lib/agent-buckets";
import React from "react";
import {
  AgentName, EmptyState, KitGlyph, agentDisplayName, humanizeEnum, plural, useAgentDirectory,
} from "../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../types";
import { agentDisplayTitle } from "../lib/agents";
import { distinctAgentGroup, isAgentWorking } from "../lib/agent-status";
import type { FindPeer } from "../lib/agent-peers";
import { useRecordPages } from "./record-pages";

// Even on a phone the small radial diagram has room for this many peers.
// Keep its membership identical to the names below it when paging.
const PAGE_SIZE = 16;

function peerSummary(agent: ConsoleAgent) {
  const role = humanizeEnum(agent.role || "");
  const group = displayAgentGroup(agent) || "";
  return [role, distinctAgentGroup(role, group), agent.subgroup].filter(Boolean).join(" · ");
}

/** The roster drawer selects peers in place. Inspect opens their details
 * through the host's directory, respecting the current team's scope. */
export function AgentConnections({ peers, findPeer, onSelect, map }: {
  peers: string[];
  findPeer: FindPeer;
  onSelect?: (peer: ConsoleAgent) => void;
  map?: (shown: string[], subset: boolean) => React.ReactNode;
}) {
  const directory = useAgentDirectory();
  const [expanded, setExpanded] = React.useState(false);
  const describe = React.useCallback((id: string) => {
    const peer = findPeer(id);
    return peer
      ? [id, agentDisplayTitle(peer), peerSummary(peer), peer.identity, peer.member_id, peer.agent_id].join(" ")
      : [id, agentDisplayName(id, directory)].join(" ");
  }, [findPeer, directory]);
  const { section, filters, visible } = useRecordPages(peers, describe, {
    size: PAGE_SIZE, label: "connections", testId: "connections-search",
  });
  const large = peers.length > PAGE_SIZE;
  const showMap = map && visible.length > 0;
  const mapLabel = visible.length === 1 ? "Map this connection" : `Map these ${plural(visible.length, "connection")}`;
  return (
    <div className="record-pages agent-connections" ref={section}>
      {filters}
      {showMap && large ? (
        <button type="button" className="agent-connections__map" aria-expanded={expanded}
          onClick={() => setExpanded(current => !current)}>
          <KitGlyph name="chevron" />
          {expanded ? "Hide map" : mapLabel}
        </button>
      ) : null}
      {showMap && (expanded || !large) ? map(visible, visible.length !== peers.length) : null}
      {visible.length ? (
        <div className={large ? "agent-connections__list" : "cc-chips agent-connections__chips"}
          role="group" aria-label="Connected to">
          {visible.map(id => {
            const peer = findPeer(id);
            const summary = large && peer ? peerSummary(peer) : "";
            const content = (
              <>
                <AgentName id={peer?.identity || peer?.member_id || id}
                  avatar={large ? 22 : 18} link={!onSelect} live={peer ? isAgentWorking(peer) : false} />
                {summary && <span className="agent-connections__role" title={summary}>{summary}</span>}
              </>
            );
            return onSelect && peer ? (
              <button key={id} type="button" className="agent-connections__peer" title={id}
                onClick={() => onSelect(peer)}>
                {content}
              </button>
            ) : (
              <div key={id} className="agent-connections__peer">{content}</div>
            );
          })}
        </div>
      ) : <EmptyState inline kind="filtered" title="No matching connections" />}
    </div>
  );
}
