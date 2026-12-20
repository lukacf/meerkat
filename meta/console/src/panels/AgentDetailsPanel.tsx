import { displayAgentGroup } from "../lib/agent-buckets";
import React from "react";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import type { IdentityInspectViewState } from "@console-core";
import type { ConsoleAgent } from "../types";
import { agentDisplayTitle } from "../lib/agents";
import { peerDirectory, type FindPeer } from "../lib/agent-peers";
import { AgentConnections } from "./AgentConnections";
import { AgentModelAndTools, type AgentObservationApi } from "./AgentModelAndTools";
import { agentHealth, agentStateWord, distinctAgentGroup, isAgentWorking, type AgentHealth } from "../lib/agent-status";
import { useActivityLedger, type LedgerRunSpan } from "../lib/activity-ledger";
import {
  DAY_MS,
  HOUR_MS,
  agentActivity,
  agentNowLine,
  countWords,
  hourLabel,
  seriesWords,
  shortSpan,
} from "../lib/agent-activity";
import { LifecycleConfirm, type ConfirmedLifecycleAction } from "./LifecycleConfirm";
import { ROSTER_LISTING_SUPERSEDED_NOTE, type AgentIdentityControls, type AgentOutcome } from "../lib/identity-changes";
import type { IdentityChangesApi } from "../lib/use-identity-changes";
import { AgentChangePanel, type OpenAgentChange } from "./IdentityChangePanels";
import {
  inboxCauseWords,
  type InboxDeliveredRow,
  type InboxInputRow,
  type InboxPart,
  type InboxQueuedRow,
  type InboxSender,
  type InboxSenderRow,
  type MemberInbox,
} from "../lib/member-inbox";
import { CopyButton } from "../../../packages/console-components/src/copy-button";
import {
  ActivityBars,
  AgentAvatar,
  AgentName,
  Button,
  EmptyState,
  EntityLink,
  EntityRow,
  FigureTile,
  GlanceStrip,
  IconButton,
  KeyValueList,
  LoadingState,
  Notice,
  PanelBody,
  PanelHeader,
  PanelSection,
  PanelShell,
  RelativeTime,
  StatusMark,
  StatusPill,
  TechnicalDetails,
  TechnicalId,
  agentDisplayName,
  agentOpenable,
  formatClockTime,
  humanizeEnum,
  plural,
  statusTone,
  useAgentDirectory,
  useConsoleNavigation,
  usePanelOptions,
  useShowTechnicalIds,
  type MenuEntry,
  type SummaryFact,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";
import { GraphView, StatusSquare } from "../../../packages/console-components/src/viz";
import type { VizEdge, VizNode } from "../../../packages/console-components/src/viz";

export interface AgentDetailsAction {
  label: string;
  onClick: () => void;
}

/** A work item the agent owns or has claimed (from the WorkGraph snapshot). */
export interface AgentWorkItem {
  id: string;
  title: string;
  /** open, ready, in_progress, blocked, completed, failed, cancelled */
  status: string;
  /** When the agent claimed it. */
  claimedAt?: string | null;
  priority?: string | null;
}

/** The inspect read as the console keeps it: the view state plus the facts
 * a newer gateway's answer carries that the view state has no field for. */
export type ConsoleInspectView = IdentityInspectViewState & {
  /** The runtime that holds the member. */
  runtime_key?: string;
  /** Who may see the agent ("public", "internal"). */
  visibility?: string;
  response_phase?: ConsoleAgent["response_phase"];
  /** The status says that the host's roster lists this name while the
   * agent is served from its record: the roster's entry is not applied.
   * Only `true` is carried. */
  roster_listing_superseded?: boolean;
};

/** Newer inspection records can give just availability. An ordinary
 * "active" default must not hide a member that has stopped or failed. */
function inspectedMemberState(label: string | null, agent: ConsoleAgent | null | undefined): string {
  const inspected = label?.trim().toLowerCase() ?? "";
  if (inspected === "needs repair") return "needs_repair";
  if (agent && (!inspected || inspected === "active" || inspected === "running" || inspected === "ready")) {
    return agentStateWord(agent) || inspected;
  }
  return inspected;
}

/** Status words and tone for an identity: the repair hold and health problems
 * outrank the lifecycle state; a busy agent whose health the team cannot
 * judge reads Working, never Unknown. */
export function agentStatusChip(
  stateLabel: string,
  health: string | null | undefined,
  working = false,
): { label: string; tone: Tone } {
  const state = stateLabel.trim().toLowerCase();
  if (state === "needs repair" || state === "needs_repair") return { label: "Needs repair", tone: "warn" };
  if (state === "retired" || state === "retiring" || state === "stopped" || state === "completed") {
    return { label: humanizeEnum(state), tone: "neutral" };
  }
  if (state === "broken") return { label: "Broken", tone: "crit" };
  if (health === "wedged") return { label: "Stalled", tone: "crit" };
  if (health === "degraded") return { label: "Degraded", tone: "warn" };
  if (working) return { label: "Working", tone: "live" };
  if (state === "dormant") return { label: "Dormant", tone: "neutral" };
  if (health === "healthy") return { label: "Healthy", tone: "ok" };
  if (health === "unknown") return { label: "Not observed", tone: "locked" };
  if (state === "running") return { label: "Active", tone: "ok" };
  return { label: humanizeEnum(state || "unknown"), tone: statusTone(state) };
}

export function reachabilityWords(addressability: string | null | undefined): string {
  if (addressability === "addressable") return "Can receive messages";
  if (addressability === "internal_only") return "Internal only";
  return humanizeEnum(addressability || "");
}

function CommandBlock({ command, testId, label }: { command: string; testId: string; label: string }) {
  return (
    <div className="agent-details__command">
      <code data-testid={testId}>{command}</code>
      <CopyButton text={command} label={`Copy the ${label} command`} className="agent-details__command-copy" />
    </div>
  );
}

/** A micro-label part of a section: never a heading (the panel's outline is
 * h2 name, h3 Overview, Latest output, Schedules). */
function Part({ label, action, testId, children }: { label: string; action?: React.ReactNode; testId?: string; children?: React.ReactNode }) {
  return (
    <div className="agent-details__part" data-testid={testId}>
      <div className="agent-details__part-head">
        <span className="agent-details__part-label">{label}</span>
        {action ? <span className="agent-details__part-action">{action}</span> : null}
      </div>
      {children}
    </div>
  );
}

function peerKey(peer: unknown): string {
  if (typeof peer === "string") return peer.trim();
  if (peer && typeof peer === "object") {
    const record = peer as Record<string, unknown>;
    const value = record.identity ?? record.member_id ?? record.id;
    if (typeof value === "string") return value.trim();
  }
  return "";
}

/** A finished, failed or open run in words: "Finished in 4.2s · 3 tool calls". */
export function runWords(run: LedgerRunSpan, nowMs: number): { words: string; tone: Tone } {
  const tools = run.toolCalls ? ` · ${countWords(run.toolCalls, "tool call")}` : "";
  if (run.endMs === undefined) {
    return { words: `Running${run.startMs ? ` for ${shortSpan(nowMs - run.startMs)}` : ""}${tools}`, tone: "live" };
  }
  const took = run.startMs !== undefined ? shortSpan(run.endMs - run.startMs) : "";
  if (run.outcome === "failed") return { words: `Failed${took ? ` after ${took}` : ""}${tools}`, tone: "crit" };
  if (run.outcome === "cancelled") return { words: `Stopped${took ? ` after ${took}` : ""}${tools}`, tone: "neutral" };
  return { words: `Finished${took ? ` in ${took}` : ""}${tools}`, tone: "ok" };
}

/** The tool names of the inspect read's recent tool calls, newest first. */
function recentToolNames(inspect: IdentityInspectViewState | undefined | null): string[] {
  const names: string[] = [];
  for (const call of inspect?.recent_tool_calls || []) {
    const record = call as unknown as Record<string, unknown>;
    const name = record?.name ?? record?.tool_name;
    if (typeof name === "string" && name.trim() && !names.includes(name.trim())) names.push(name.trim());
  }
  return names.slice(0, 6);
}

/**
 * Agent details (console v2 spec B9): one agent's page. Who it is (avatar,
 * name, role, status), what it is doing now and whether it is healthy, a
 * glance at its day, its activity, whom it is connected to (an ego graph),
 * its latest output and recent turns, its schedules. Respawn, Reset and
 * Retire sit in the overflow menu; Reset and Retire ask first. The
 * identity, session, runtime and generation stay in Technical details.
 */
export function AgentDetailsPanel({
  identity,
  inspect,
  agent,
  stateLabel,
  actions,
  onOpenChat,
  openChatLabel = "Open chat",
  onRefresh,
  readAt,
  agents,
  work,
  spawnedBy,
  now,
  identityChanges,
  observationApi,
  rosterListingSuperseded,
  asleepTeam,
  teamUnavailable = false,
  children,
}: {
  identity: string;
  /** The inspect read; undefined while it loads, null when it could not be read. */
  inspect: ConsoleInspectView | IdentityInspectViewState | undefined | null;
  agent: ConsoleAgent | undefined;
  /** The state label the console shows (the repair hold reads "needs repair"). */
  stateLabel: string | null;
  actions: { respawn?: AgentDetailsAction; reset?: AgentDetailsAction; retire?: AgentDetailsAction };
  onOpenChat?: () => void;
  openChatLabel?: string;
  /** Reads the agent's details again. */
  onRefresh?: () => void | Promise<void>;
  /** Time the gateway supplied this inspection, including after a tab switch. */
  readAt?: number;
  /** The roster: names, roles and live state of the agent's peers. */
  agents?: ConsoleAgent[];
  /** The work items it owns or has claimed, when the console has read them. */
  work?: AgentWorkItem[];
  /** The agent that started this one (a helper), when the console knows. */
  spawnedBy?: string;
  /** A fixed clock (tests, the gallery). */
  now?: () => number;
  /** The changes of this agent's record (Edit, Archive, Remove) the
   * gateway offers this viewer. */
  identityChanges?: { api: IdentityChangesApi; controls: AgentIdentityControls } | null;
  /** Session reads can be available independently of agent records and changes. */
  observationApi?: AgentObservationApi | null;
  /** The agent's record says that the host's configuration lists this name
   * too (`roster_listing_superseded` of `meta/identity/get`). The note at
   * the status says it, as it does when the details answer says so. */
  rosterListingSuperseded?: boolean;
  /**
   * Set when the agent's mob is listed as not loaded and nothing was read
   * for the agent: the mob's name for people (or null when the console has
   * none). The pane then says the team is asleep and offers to read, which
   * wakes it, in place of a loading state that would never end.
   */
  asleepTeam?: string | null;
  /** With `asleepTeam`: the team is unavailable, not asleep. The pane says
   * that, and offers no way to wake it. */
  teamUnavailable?: boolean;
  /** The record and schedules sections, when offered. */
  children?: React.ReactNode;
}): React.JSX.Element {
  const directory = useAgentDirectory();
  const navigation = useConsoleNavigation();
  const ledger = useActivityLedger({ tickMs: 30_000 });
  const nowMs = now ? now() : ledger.nowMs;
  const [showIds, setShowIds] = useShowTechnicalIds("agent-details");
  const [confirming, setConfirming] = React.useState<ConfirmedLifecycleAction | null>(null);
  // The change of an agent's record that is open. It carries its agent:
  // the agent it was opened for is the one it names, reads and changes,
  // whatever the pane shows by then, and it shows only while the pane still
  // shows that agent. The name is the one the agent had when it opened: an
  // archived or removed agent leaves the roster, and its outcome still
  // names it as it was asked for.
  const [changing, setChangingState] = React.useState<{ change: OpenAgentChange; identity: string; displayName: string; session?: string } | null>(null);
  const [saved, setSaved] = React.useState<{ identity: string; session: string; outcome: AgentOutcome } | null>(null);
  const editButton = React.useRef<HTMLButtonElement>(null);
  const editor = React.useRef<HTMLDivElement>(null);
  const editing = Boolean(identityChanges && changing?.identity === identity && changing.change === "edit");
  React.useLayoutEffect(() => {
    if (editing) editor.current?.querySelector("form")?.focus({ preventScroll: true });
  }, [editing, identity]);
  const [refreshing, setRefreshing] = React.useState(false);
  const view = inspect as ConsoleInspectView | undefined | null;
  const session = view?.continuity?.session_id ?? undefined;
  const refreshDisabled = refreshing || (view === undefined && (asleepTeam === undefined || teamUnavailable));
  function refresh() {
    if (!onRefresh || refreshDisabled) return;
    const read = onRefresh();
    if (!read) return;
    setRefreshing(true);
    const done = () => setRefreshing(false);
    void read.then(done, done);
  }
  // Named the way the sidebar names the agent.
  const name = agent
    ? agentDisplayTitle({ ...agent, label: agent.label || view?.display_name || "" })
    : (view?.display_name && view.display_name !== identity ? view.display_name : "")
      || agentDisplayName(identity, directory) || identity;
  const role = view?.role || agent?.role;
  // The gateway's inspect payload carries no progress; the roster row does.
  const progress = view?.progress ?? agent?.progress;
  const activity = agentActivity(ledger, {
    identity: agent?.identity || identity,
    member_id: agent?.member_id || identity,
    agent_id: agent?.agent_id || identity,
    last_activity_ms: view?.last_activity_ms ?? agent?.last_activity_ms,
    progress,
  }, nowMs);
  const statusFields = {
    state: inspectedMemberState(stateLabel, agent),
    response_phase: view?.response_phase !== undefined ? view.response_phase : agent?.response_phase,
    progress,
    labels: agent?.labels ?? view?.labels,
    unobserved: view?.unobserved ?? agent?.unobserved,
  };
  const working = isAgentWorking(statusFields, { openRun: activity.openRun });
  const fullHealth: AgentHealth = agentHealth(statusFields, { openRun: activity.openRun });
  const health = fullHealth.kind === "degraded" ? "degraded" : fullHealth.kind === "unobserved" ? "unknown" : progress?.health;
  const status = stateLabel !== null ? agentStatusChip(statusFields.state, health, working) : null;
  const nowLine = agent
    ? agentNowLine({ ...agent, ...statusFields }, activity, nowMs)
    : working
      ? { text: "Working", live: true }
      : { text: fullHealth.word, live: false };
  const repair = view?.session_repair;
  const findPeer = React.useMemo(() => peerDirectory(agents ?? []), [agents]);
  const peers = React.useMemo(() => {
    const keys = new Set<string>();
    for (const peer of view?.topology_peers || []) if (peer) keys.add(peer);
    for (const peer of agent?.wired_to || []) {
      const key = peerKey(peer);
      if (key) keys.add(key);
    }
    keys.delete(identity);
    return [...keys];
  }, [view?.topology_peers, agent?.wired_to, identity]);
  const lastActivity = view?.last_activity_ms && view.last_activity_ms > 0
    ? view.last_activity_ms
    : activity.lastActivityMs;
  const roleWords = humanizeEnum(role || "");
  const roleGroup = [roleWords, distinctAgentGroup(roleWords, humanizeEnum(displayAgentGroup(agent) || ""))].filter(Boolean).join(" · ");
  const sideChatOf = agent?.side_chat_of || agent?.labels?.side_chat_of;

  const menuItems: MenuEntry[] = [];
  if (actions.respawn) {
    menuItems.push({ kind: "item", id: "respawn", label: actions.respawn.label, onSelect: actions.respawn.onClick, testId: `inspect-action:${identity}:respawn` });
  }
  if (actions.reset) {
    menuItems.push({ kind: "item", id: "reset", label: `${actions.reset.label}…`, textValue: actions.reset.label, onSelect: () => setConfirming("reset"), testId: `inspect-action:${identity}:reset` });
  }
  if (actions.retire) {
    menuItems.push({ kind: "item", id: "retire", label: `${actions.retire.label}…`, textValue: actions.retire.label, destructive: true, onSelect: () => setConfirming("retire"), testId: `inspect-action:${identity}:retire` });
  }
  if (menuItems.length) menuItems.push({ kind: "separator", id: "lifecycle" });
  const sessionReads = observationApi ?? identityChanges?.api;
  const identityControls = identityChanges?.controls;
  const setChanging = (change: OpenAgentChange) =>
    setChangingState((current) => (current && current.identity === identity
      ? { ...current, change }
      : { change, identity, displayName: name, session }));
  if (identityControls?.edit) {
    menuItems.push({ kind: "item", id: "edit", label: "Edit…", textValue: "Edit", onSelect: () => setChanging("edit"), testId: `inspect-action:${identity}:edit` });
  }
  if (identityControls?.archive) {
    menuItems.push({ kind: "item", id: "archive", label: "Archive…", textValue: "Archive", onSelect: () => setChanging("archive"), testId: `inspect-action:${identity}:archive` });
  }
  if (identityControls?.remove) {
    menuItems.push({ kind: "item", id: "remove", label: "Remove…", textValue: "Remove", destructive: true, onSelect: () => setChanging("remove"), testId: `inspect-action:${identity}:remove` });
  }
  if (identityControls?.edit || identityControls?.archive || identityControls?.remove) {
    menuItems.push({ kind: "separator", id: "record" });
  }
  menuItems.push({ kind: "checkbox", id: "technical-ids", label: "Show technical IDs", checked: showIds, onChange: setShowIds, testId: "inspect-menu:technical-ids" });
  if (onRefresh) menuItems.push({ kind: "item", id: "refresh", label: "Refresh now", glyph: "refresh", onSelect: refresh, disabled: refreshDisabled, testId: "inspect-menu:refresh" });

  const summary: Array<SummaryFact | null> = [
    roleGroup ? { key: "role", text: roleGroup, announce: false } : null,
    view ? { key: "reach", text: reachabilityWords(view.addressability), announce: false } : null,
    lastActivity ? { key: "last", text: <>last active <RelativeTime value={lastActivity} /></>, words: "last active", announce: false } : null,
  ];

  const turnsToday = activity.today.turnsStarted;
  const runs = React.useMemo(
    () => ledger.runSpans(activity.key, { sinceMs: nowMs - DAY_MS, untilMs: nowMs }).slice(-6).reverse(),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [ledger.version, activity.key, Math.floor(nowMs / 30_000)],
  );
  const toolNames = recentToolNames(view);
  const reachable = typeof view?.peer_reachable_count === "number" ? view.peer_reachable_count : null;

  const confirmAction = confirming ? actions[confirming] : undefined;
  return (
    <PanelShell className="agent-details" testId={`inspect-panel:${identity}`} showTechnicalIds={showIds}>
      <PanelHeader
        className="agent-details__head"
        lead={<AgentAvatar name={name} size={36} live={working} />}
        title={<span title={identity}><NumberedName>{name}</NumberedName></span>}
        summary={summary}
        summaryTestId={`inspect-summary:${identity}`}
        freshness={{ at: view ? readAt : undefined, updating: refreshing, testId: `inspect-freshness:${identity}` }}
        refreshing={refreshing}
        tools={onRefresh && view ? (
          <IconButton label="Refresh agent details" glyph="refresh" onClick={refresh} disabled={refreshing} data-testid={`inspect-refresh:${identity}`} />
        ) : undefined}
        actions={
          <>
            {status ? <StatusPill tone={status.tone} testId={`inspect-status:${identity}`}>{status.label}</StatusPill> : null}
            {identityControls?.edit ? (
              <Button ref={editButton} aria-expanded={editing} onClick={() => editing ? editor.current?.querySelector("form")?.focus() : setChanging("edit")} data-testid={`inspect-edit:${identity}`}>
                Edit
              </Button>
            ) : null}
            {onOpenChat ? (
              <Button variant="primary" className="agent-details__chat" onClick={onOpenChat} title={openChatLabel} data-testid={`inspect-chat:${identity}`}>
                {openChatLabel}
              </Button>
            ) : null}
          </>
        }
        menu={{ label: `More actions for ${name}`, items: menuItems, triggerTestId: `inspect-menu:${identity}` }}
      />
      {confirming && confirmAction ? (
        <div className="agent-details__confirm">
          <LifecycleConfirm
            action={confirming}
            name={name}
            actionLabel={confirmAction.label}
            onConfirm={() => {
              setConfirming(null);
              confirmAction.onClick();
            }}
            onCancel={() => setConfirming(null)}
            testId={`inspect-confirm:${identity}:${confirming}`}
            confirmTestId={`inspect-confirm-yes:${identity}:${confirming}`}
            cancelTestId={`inspect-confirm-cancel:${identity}:${confirming}`}
          />
        </div>
      ) : null}
      {changing && changing.identity === identity && identityChanges ? (
        <div ref={editor} className={`agent-details__confirm agent-details__change${editing ? " is-editing" : ""}`} data-testid={`inspect-change:${identity}`}>
          <AgentChangePanel
            key={changing.identity}
            api={identityChanges.api}
            change={changing.change}
            name={changing.identity}
            displayName={changing.displayName}
            controls={identityChanges.controls}
            onSaved={(outcome) => {
              // Timing in a receipt describes the session that was edited.
              // A replacement conversation needs its own observations.
              if (changing.session && changing.session === session) setSaved({ identity, session, outcome });
            }}
            onClose={() => {
              setChangingState(null);
              if (editing) editButton.current?.focus();
            }}
            onSwitch={setChanging}
          />
        </div>
      ) : null}
      {view ? (
        <GlanceStrip ariaLabel={`${name} today`} testId={`inspect-glance:${identity}`}>
          <FigureTile
            label="Turns today"
            value={turnsToday}
            live={working}
            trend={activity.hourlyTurns}
            trendLabel={seriesWords(activity.hourlyTurns, activity.endMs, "turn")}
            trendLive={working}
            testId="inspect-glance:turns"
          />
          <FigureTile label="Messages" value={activity.today.messagesSent} foot="sent today" testId="inspect-glance:messages" />
          <FigureTile label="Tool calls" value={activity.today.toolCalls} foot="today" testId="inspect-glance:tools" />
          <FigureTile
            label="Failures"
            value={activity.today.failures}
            tone={activity.today.failures ? "crit" : undefined}
            foot={activity.today.failures ? "today" : "none today"}
            testId="inspect-glance:failures"
          />
        </GlanceStrip>
      ) : null}
      <PanelBody className="agent-details__body">
        {view === undefined && asleepTeam !== undefined ? (
          teamUnavailable ? (
            <EmptyState
              kind="unavailable"
              title={`${asleepTeam || "This agent's team"} is unavailable`}
              body="Nothing was read for this agent: its team cannot be opened right now."
              testId={`inspect-asleep:${identity}`}
            />
          ) : (
            <EmptyState
              kind="unavailable"
              title={`${asleepTeam || "This agent's team"} is asleep`}
              body="Nothing was read for this agent, so its team stays asleep. Reading its details wakes the team."
              action={onRefresh ? <Button size="sm" onClick={refresh} disabled={refreshing}>{refreshing ? "Waking…" : "Wake and read details"}</Button> : undefined}
              testId={`inspect-asleep:${identity}`}
            />
          )
        ) : view === undefined ? (
          <LoadingState label="Loading agent details" rows={4} />
        ) : view === null ? (
          <EmptyState
            kind="error"
            title="Couldn't load this agent's details"
            body="The gateway's answer could not be read. Try again in a moment."
            action={onRefresh ? <Button size="sm" onClick={refresh} disabled={refreshing}>{refreshing ? "Retrying…" : "Retry"}</Button> : undefined}
          />
        ) : (
          <>
            {repair ? (
              <div className="agent-details__repair" data-testid={`inspect-session-repair:${identity}`}>
                <Notice tone="warn">
                  <p>
                    The saved session is intact but refused until it is repaired. Run the diagnose
                    command, then the repair command, then reload the member
                    (<code>meta/reload_member</code>).
                  </p>
                  <CommandBlock command={repair.diagnose_command} testId="inspect-session-repair-diagnose" label="diagnose" />
                  <CommandBlock command={repair.apply_command} testId="inspect-session-repair-apply" label="repair" />
                </Notice>
              </div>
            ) : null}
            {sessionReads && asleepTeam === undefined && !teamUnavailable ? (
              <AgentModelAndTools
                identity={identity}
                view={view}
                agent={agent}
                api={sessionReads}
                work={work}
                expected={saved?.identity === identity && saved.session === session ? saved.outcome : undefined}
              />
            ) : null}
            <PanelSection label="Overview" padded>
              <Part label="Now" testId={`inspect-now:${identity}`}>
                <p className="agent-details__now" data-live={nowLine.live ? "true" : undefined}>
                  {nowLine.live ? <StatusMark tone="live" /> : null}
                  {nowLine.text}
                </p>
              </Part>
              <KeyValueList
                items={[
                  {
                    label: "Status",
                    value: (
                      <span data-testid={`inspect-state:${identity}`}>
                        {status ? status.label : humanizeEnum(stateLabel || "")}
                      </span>
                    ),
                  },
                  role ? { label: "Role", value: humanizeEnum(role) } : null,
                  { label: "Reachability", value: reachabilityWords(view.addressability) },
                  lastActivity ? { label: "Last activity", value: <RelativeTime value={lastActivity} /> } : null,
                  view.unobserved ? { label: "Not observed", value: humanizeEnum(String(view.unobserved.reason)) } : null,
                  sideChatOf ? { label: "Side chat of", value: <AgentName id={sideChatOf} link /> } : null,
                  spawnedBy ? { label: "Started by", value: <AgentName id={spawnedBy} link /> } : null,
                ]}
              />
              {view.roster_listing_superseded === true || rosterListingSuperseded === true ? (
                <Notice tone="neutral" className="agent-details__status-note" testId={`inspect-roster-superseded:${identity}`}>
                  {ROSTER_LISTING_SUPERSEDED_NOTE}
                </Notice>
              ) : null}
              <Part label="Activity · 24h" action={`${countWords(turnsToday, "turn")} today`} testId={`inspect-activity:${identity}`}>
                <ActivityBars
                  values={activity.hourly}
                  end={activity.endMs}
                  width="auto"
                  height={48}
                  live={working}
                  unit="events"
                  label={seriesWords(activity.hourly, activity.endMs, "event")}
                />
              </Part>
              <Part
                label="Connections"
                action={peers.length
                  ? reachable !== null
                    ? `${reachable} of ${plural(peers.length, "peer")} reachable`
                    : plural(peers.length, "peer")
                  : undefined}
                testId={`inspect-connections:${identity}`}
              >
                {peers.length ? (
                  <AgentConnections
                    key={identity}
                    peers={peers}
                    findPeer={findPeer}
                    map={(shown, subset) => {
                      const parent = spawnedBy || sideChatOf || undefined;
                      return (
                        <EgoGraph
                          identity={identity}
                          name={name}
                          working={working}
                          peers={shown}
                          parent={parent && (!subset || shown.includes(parent)) ? parent : undefined}
                          findPeer={findPeer}
                          ledgerWorking={key => ledger.hasOpenRun(key)}
                          onOpenPeer={navigation?.openAgent ? peer => {
                            const target = findPeer(peer);
                            const id = target?.identity || target?.member_id || peer;
                            if (!agentOpenable(id, directory)) return;
                            const opened = directory.opensKnownOnly ? directory.lookup(id)?.id ?? id : id;
                            navigation.openAgent?.(opened, "details");
                          } : undefined}
                        />
                      );
                    }}
                  />
                ) : (
                  <p className="agent-details__muted">Nobody yet. Wire this agent to others in Topology.</p>
                )}
              </Part>
            </PanelSection>
            {view.output_preview ? (
              <PanelSection
                label="Latest output"
                action={view.is_final === false ? <span className="agent-details__muted">still writing</span> : undefined}
                padded
              >
                <blockquote className="agent-details__preview">{view.output_preview}</blockquote>
              </PanelSection>
            ) : null}
            <PanelSection label="Recent turns" headerAs="div" padded testId="inspect-recent-turns">
              {runs.length ? (
                <ol className="agent-details__turns">
                  {runs.map((run) => {
                    const words = runWords(run, nowMs);
                    const at = run.startMs ?? run.endMs;
                    return (
                      <li key={run.key} className="agent-details__turn" data-tone={words.tone}>
                        <span className="agent-details__turn-time">{at ? formatClockTime(at) : "--:--"}</span>
                        <StatusMark tone={words.tone} />
                        <span className="agent-details__turn-words">{words.words}</span>
                      </li>
                    );
                  })}
                </ol>
              ) : (
                <p className="agent-details__muted">No turns in the last 24 hours that this console saw.</p>
              )}
              {toolNames.length ? (
                <p className="agent-details__tools">
                  <span className="agent-details__part-label">Recent tools</span>
                  {toolNames.map((tool) => <code key={tool} className="agent-details__tool">{tool}</code>)}
                </p>
              ) : null}
            </PanelSection>
            {work && work.length ? (
              <PanelSection label="Work" count={work.length} headerAs="div" padded testId={`inspect-work:${identity}`}>
                <div className="agent-details__work">
                  {work.map((item) => {
                    const live = item.status === "in_progress";
                    return (
                      <EntityRow
                        key={item.id}
                        kind="task"
                        testId={`inspect-work-item:${item.id}`}
                        className="agent-details__work-item"
                        mark={<StatusSquare status={item.status} live={live} />}
                        title={<EntityLink kind="work-item" id={item.id} title={item.id}>{item.title}</EntityLink>}
                        subtitle={item.claimedAt ? <>claimed <RelativeTime value={item.claimedAt} /></> : undefined}
                        status={<StatusPill tone={live ? "live" : statusTone(item.status)} variant="quiet">{humanizeEnum(item.status)}</StatusPill>}
                        live={live}
                      />
                    );
                  })}
                </div>
              </PanelSection>
            ) : null}
            <div className="agent-details__tech">
              <TechnicalDetails
                items={[
                  { label: "Identity", value: identity },
                  { label: "Session", value: view.continuity?.session_id },
                  { label: "Runtime", value: view.continuity?.agent_runtime_id },
                  view.runtime_key ? { label: "Runtime key", value: view.runtime_key } : null,
                  view.visibility ? { label: "Visibility", value: view.visibility, plain: true } : null,
                  typeof view.continuity?.generation === "number"
                    ? { label: "Generation", value: view.continuity.generation }
                    : null,
                ]}
              />
            </div>
          </>
        )}
        {children}
      </PanelBody>
    </PanelShell>
  );
}

/** A sender, named first: an agent by its name, a peer by the name it gave.
 * Its id is secondary and shows with the pane's "Show technical IDs". An
 * agent is shown from the roster under the key its row has there; an agent
 * the roster has no row of is shown by its name alone and is no link, so
 * that no agent of another team with the same name is shown in its place. */
function InboxSenderName({ from, showIds }: { from: InboxSender; showIds: boolean }) {
  if (from.kind === "member") {
    if (from.rowKey === null) {
      return (
        <span className="agent-details__inbox-sender" title="This agent is not in the list">
          {from.agentIdentity}
        </span>
      );
    }
    return <AgentName id={from.rowKey ?? from.agentIdentity} avatar={18} link />;
  }
  if (from.kind === "peer") {
    return (
      <span className="agent-details__inbox-sender" title={from.peerId}>
        {from.displayName || "A peer outside this team"}
        {showIds ? <TechnicalId value={from.peerId} label="Peer ID" /> : null}
      </span>
    );
  }
  if (from.kind === "no_peer") return <span className="agent-details__inbox-sender">Not from an agent</span>;
  return <span className="agent-details__inbox-sender">Sender not known</span>;
}

/** A sender's count of one part: its number, or that it was not read. */
function inboxCountWords(part: InboxPart<number>, word: string): string | null {
  if (part.state === "observed") return part.value ? `${part.value} ${word}` : null;
  if (part.state === "hidden") return null;
  return `${word} not read`;
}

/**
 * One part of the inbox. A part that was read lists its rows, or says that
 * it holds none. A part that was not read says so with its cause, and a
 * part that is not shown to this person says that: neither is ever drawn
 * as an empty list.
 */
function InboxPartBlock<T>({
  label,
  part,
  none,
  testId,
  row,
}: {
  label: string;
  part: InboxPart<T[]>;
  /** What an observed part with no row says. */
  none: string;
  testId: string;
  row: (entry: T, index: number) => React.ReactNode;
}) {
  return (
    <Part
      label={label}
      action={part.state === "observed" && part.value.length ? String(part.value.length) : undefined}
      testId={testId}
    >
      {part.state === "observed" ? (
        part.value.length ? (
          <ol className="agent-details__inbox-rows">{part.value.map(row)}</ol>
        ) : (
          <p className="agent-details__muted" data-inbox-part="none">{none}</p>
        )
      ) : part.state === "not_observed" ? (
        <p className="agent-details__muted" data-inbox-part="not-read">Not read: {inboxCauseWords(part.cause)}.</p>
      ) : part.state === "hidden" ? (
        <p className="agent-details__muted" data-inbox-part="hidden">Not shown to you.</p>
      ) : (
        <p className="agent-details__muted" data-inbox-part="not-read">
          Not read: this console does not know the form of the gateway's answer.
        </p>
      )}
    </Part>
  );
}

/**
 * The Inbox section of an agent's details: what the agent was sent and has
 * not finished, by sender, with clocks. It shows what the gateway answered
 * the person who asks and nothing else. The answer holds no message text.
 */
export function AgentInboxSection({
  identity,
  load,
  refreshToken,
}: {
  identity: string;
  /** Reads the agent's inbox. */
  load: (identity: string) => Promise<MemberInbox>;
  /** Reads the inbox again when it changes. */
  refreshToken?: unknown;
}): React.JSX.Element {
  const { showTechnicalIds: showIds } = usePanelOptions();
  const [state, setState] = React.useState<
    { status: "loading" } | { status: "read"; inbox: MemberInbox } | { status: "failed"; words: string }
  >({ status: "loading" });
  const loadRef = React.useRef(load);
  loadRef.current = load;
  React.useEffect(() => {
    let active = true;
    loadRef.current(identity).then(
      (inbox) => { if (active) setState({ status: "read", inbox }); },
      (error: unknown) => {
        if (!active) return;
        const words = error instanceof Error && error.message ? error.message : "the gateway did not answer";
        setState({ status: "failed", words });
      },
    );
    return () => { active = false; };
  }, [identity, refreshToken]);
  const inbox = state.status === "read" ? state.inbox : null;
  const inputRow = (clock: "admitted" | "updated") => (entry: InboxInputRow) => {
    const at = clock === "admitted" ? entry.admittedAt : entry.updatedAt ?? entry.admittedAt;
    return (
      <li key={entry.inputId} className="agent-details__inbox-row" title={entry.inputId}>
        <InboxSenderName from={entry.from} showIds={showIds} />
        <span className="agent-details__inbox-words">
          {humanizeEnum(entry.outcome ?? entry.phase)}
          {entry.outcomeReason ? ` (${humanizeEnum(entry.outcomeReason).toLowerCase()})` : ""}
        </span>
        {at ? <RelativeTime value={at} prefix={clock} className="agent-details__inbox-clock" /> : null}
        {showIds ? <TechnicalId value={entry.inputId} label="Input ID" /> : null}
      </li>
    );
  };
  return (
    <PanelSection label="Inbox" headerAs="h3" padded testId={`inspect-inbox:${identity}`}>
      {state.status === "loading" ? (
        <p className="agent-details__muted" data-testid={`inspect-inbox-loading:${identity}`}>Reading the inbox.</p>
      ) : state.status === "failed" ? (
        <Notice tone="neutral" testId={`inspect-inbox-failed:${identity}`}>
          The inbox was not read: {state.words}
        </Notice>
      ) : inbox ? (
        <>
          {inbox.complete ? null : (
            <p className="agent-details__inbox-note" data-testid={`inspect-inbox-incomplete:${identity}`}>
              May be incomplete. It lists only what agents you are shown have sent and that is queued, waiting or
              running now. What a person, a flow, an event or the system sent, what a peer outside this team sent, a
              notice that a peer of the agent was added, retired or unwired, anything whose sender is not known and
              anything from an agent you are not shown are left out, and this list does not say whether there is any.
            </p>
          )}
          <InboxPartBlock
            label="By sender"
            part={inbox.senders}
            none="No sender has anything here."
            testId={`inspect-inbox-senders:${identity}`}
            row={(entry: InboxSenderRow, index) => {
              const counts = [
                inboxCountWords(entry.queued, "queued"),
                inboxCountWords(entry.waiting, "waiting"),
                inboxCountWords(entry.running, "running"),
                inboxCountWords(entry.deliveredKept, "delivered"),
              ].filter((words): words is string => words !== null);
              return (
                <li key={index} className="agent-details__inbox-row">
                  <InboxSenderName from={entry.from} showIds={showIds} />
                  <span className="agent-details__inbox-words">{counts.length ? counts.join(" · ") : "nothing now"}</span>
                </li>
              );
            }}
          />
          <InboxPartBlock
            label="Queued"
            part={inbox.queued}
            none="Nothing is queued."
            testId={`inspect-inbox-queued:${identity}`}
            row={(entry: InboxQueuedRow, index) => (
              <li key={index} className="agent-details__inbox-row" title={entry.interactionId ?? undefined}>
                <InboxSenderName from={entry.from} showIds={showIds} />
                <span className="agent-details__inbox-words">{humanizeEnum(entry.kind)}</span>
                {entry.queuedAt ? <RelativeTime value={entry.queuedAt} prefix="queued" className="agent-details__inbox-clock" /> : null}
                {showIds && entry.interactionId ? <TechnicalId value={entry.interactionId} label="Interaction ID" /> : null}
              </li>
            )}
          />
          <InboxPartBlock
            label="Waiting"
            part={inbox.waiting}
            none="Nothing is waiting."
            testId={`inspect-inbox-waiting:${identity}`}
            row={inputRow("admitted")}
          />
          <InboxPartBlock
            label="Running"
            part={inbox.running}
            none="Nothing is running."
            testId={`inspect-inbox-running:${identity}`}
            row={inputRow("admitted")}
          />
          <InboxPartBlock
            label="Delivered"
            part={inbox.delivered}
            none="No delivered item is kept."
            testId={`inspect-inbox-delivered:${identity}`}
            row={(entry: InboxDeliveredRow, index) => (
              <li key={index} className="agent-details__inbox-row" title={entry.interactionId ?? undefined}>
                <InboxSenderName from={entry.from} showIds={showIds} />
                <span className="agent-details__inbox-words">
                  {humanizeEnum(entry.kind)}
                  {" · "}
                  {entry.outcome.by === "runtime"
                    ? humanizeEnum(entry.outcome.answer).toLowerCase()
                    : entry.outcome.by === "control"
                      ? "handed to control"
                      : "outcome not known"}
                </span>
                {entry.deliveredAt ? <RelativeTime value={entry.deliveredAt} prefix="delivered" className="agent-details__inbox-clock" /> : null}
                {showIds && entry.inputId ? <TechnicalId value={entry.inputId} label="Input ID" /> : null}
              </li>
            )}
          />
          <InboxPartBlock
            label="Recently ended"
            part={inbox.ended}
            none="Nothing ended recently."
            testId={`inspect-inbox-ended:${identity}`}
            row={inputRow("updated")}
          />
        </>
      ) : null}
    </PanelSection>
  );
}

/** The agent at the centre, its peers around it (spec B9 CONNECTIONS). */
function EgoGraph({
  identity,
  name,
  working,
  peers: wiredPeers,
  parent,
  findPeer,
  ledgerWorking,
  onOpenPeer,
}: {
  identity: string;
  name: string;
  working: boolean;
  peers: string[];
  /** The agent that started this one: a lineage edge from it. */
  parent?: string;
  findPeer: FindPeer;
  ledgerWorking: (key: string) => boolean;
  onOpenPeer?: (identity: string) => void;
}) {
  const directory = useAgentDirectory();
  const peers = React.useMemo(
    () => (parent && !wiredPeers.includes(parent) ? [...wiredPeers, parent] : wiredPeers),
    [wiredPeers, parent],
  );
  const { nodes, edges } = React.useMemo(() => {
    const centre: VizNode = {
      id: identity,
      kind: "agent",
      label: name,
      live: working,
      tone: working ? "live" : undefined,
      size: "lg",
    };
    const peerNodes: VizNode[] = peers.map((peer) => {
      const peerAgent = findPeer(peer);
      const label = peerAgent ? agentDisplayTitle(peerAgent) : agentDisplayName(peer, directory) || peer;
      const roleWord = (peerAgent?.role || "").toLowerCase();
      const helper = Boolean(peerAgent?.side_chat_of || peerAgent?.labels?.side_chat_of || peerAgent?.labels?.spawned_by);
      const live = peerAgent
        ? isAgentWorking(peerAgent, { openRun: ledgerWorking(peerAgent.identity || peerAgent.member_id) })
        : false;
      return {
        id: peer,
        kind: !peerAgent ? "unknown" : helper ? "helper" : roleWord.includes("coord") || roleWord.includes("lead") ? "coordinator" : "agent",
        label,
        sublabel: peerAgent?.role ? humanizeEnum(peerAgent.role) : undefined,
        live,
        tone: live ? "live" : undefined,
        title: peer,
      };
    });
    const peerEdges: VizEdge[] = wiredPeers.map((peer) => ({ id: `${identity}->${peer}`, from: identity, to: peer, relation: "wired" }));
    if (parent) peerEdges.push({ id: `${parent}=>${identity}`, from: parent, to: identity, relation: "lineage", directed: true, title: "started this agent" });
    return { nodes: [centre, ...peerNodes], edges: peerEdges };
  }, [identity, name, working, peers, wiredPeers, parent, findPeer, directory, ledgerWorking]);
  return (
    <div className="agent-details__ego">
      <GraphView
        nodes={nodes}
        edges={edges}
        layout="radial"
        center={identity}
        height={240}
        ariaLabel={`${name} and ${plural(peers.length, "connection")}`}
        legend="off"
        minimap="off"
        controls={false}
        labels="all"
        // Inside the scrolling details body: plain scrolling moves the page,
        // a pinch or Ctrl/Cmd + wheel zooms the graph.
        wheelZoom="pinch"
        testIdPrefix="inspect-ego"
        selection={[]}
        onSelect={(ids) => {
          const peer = ids.find((id) => id !== identity);
          if (peer) onOpenPeer?.(peer);
        }}
        onOpen={(id) => {
          if (id !== identity) onOpenPeer?.(id);
        }}
      />
    </div>
  );
}

/** The hour labels of the last day, oldest first (for charts' table twins). */
export function lastDayHours(endMs: number): string[] {
  return Array.from({ length: 24 }, (_, index) => hourLabel(endMs - (24 - index) * HOUR_MS));
}
