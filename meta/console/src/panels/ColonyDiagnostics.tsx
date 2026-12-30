import React from "react";
import { Button, StatusPill, formatAbsoluteTime, plural } from "../../../packages/console-components/src/panel-kit";
import { agentKey, DAY_MS, localDayStart } from "../lib/agent-activity";
import { agentHealth, isAgentWorking, responsePhaseActivity } from "../lib/agent-status";
import { coordinationTrend, type CoordinationInterval } from "../lib/coordination-trends";
import type { HandoffContext, HandoffReport } from "../lib/handoff-standing";
import { queueOrder, workQueue } from "../lib/workgraph-queue";
import { workOrderMark, workOrderSubjectTitle } from "../lib/work-orders";
import { workOrderPartiesWords, workOrderWaitsForCaller, type ListedWorkOrder } from "../lib/work-orders-list";
import type { ConsoleAgent } from "../types";
import type { CoordinationInput } from "./CoordinationTrends";
import { waitNote } from "./WorkGraphWait";
import { useRecordPages } from "./record-pages";

export interface ColonyActivity {
  agents: readonly ConsoleAgent[];
  coordination: CoordinationInput;
}

interface Props {
  context: HandoffContext;
  report: HandoffReport;
  orders: ListedWorkOrder[];
  titleOf: (id: string) => string | undefined;
  memberTitle: (id: string) => string | undefined;
  onReview?: (id: string) => void;
  activity?: ColonyActivity;
  now: number;
}

function Handoffs({ orders, report, titleOf, memberTitle, onReview }: Props) {
  const open = orders.flatMap(listed => {
    const { order } = listed;
    const mark = workOrderMark(order);
    const row = report.rows.get(order.id);
    if (mark !== "accepted" && mark !== "offered" && !row?.stale && mark !== "not_known") return [];
    const needsAnswer = workOrderWaitsForCaller(listed);
    const status = needsAnswer ? "Needs your answer" : row?.stale ? "Out of date"
      : mark === "offered" ? "Awaiting acceptance" : mark === "not_known" ? "Unknown"
      : row?.activity ?? (row?.blocked ? "Blocked" : row?.waiting ? "Waiting" : "Start unconfirmed");
    const prerequisite = row?.dependencies?.find(dep => dep.unresolved);
    const reason = row?.observation ?? row?.waiting ?? (prerequisite && `Needs ${prerequisite.title}`);
    return [{ id: order.id, title: workOrderSubjectTitle(order.subject, titleOf), status, reason,
      parties: workOrderPartiesWords(listed, memberTitle), needsAnswer }];
  });
  const pages = useRecordPages(open, row => [row.title, row.status, row.parties].join(" "),
    { label: "handoffs", size: 6, testId: "diagnostic-handoffs" });
  return (
    <section ref={pages.section}>
      <h3>Open handoffs and exceptions</h3>
      {pages.filters}
      {pages.visible.map(row => (
        <div key={row.id} className="colony-diagnostics__row">
          <div><strong>{row.title}</strong><p>{row.parties}</p>
            <p><StatusPill tone={row.needsAnswer ? "warn" : "neutral"}>{row.status}</StatusPill> {row.reason}</p>
          </div>
          <Button size="sm" disabled={!onReview} aria-label={`Review ${row.title}`}
            onClick={() => onReview?.(row.id)}>Review</Button>
        </div>
      ))}
      {!pages.visible.length && <p>No matching handoffs in loaded orders.</p>}
    </section>
  );
}

function Work({ context, report }: Props) {
  // Use the same freshness and access checks as the handoff report. A
  // missing observation is not a count of zero executing tasks.
  const queue = React.useMemo(() => report.capturedAt !== undefined && context.graph
    ? workQueue(context.graph) : null, [context.graph, report.capturedAt]);
  const current = React.useMemo(() => queue?.rows.filter(row => row.scopes.includes("current")).sort(queueOrder) ?? [], [queue]);
  const states = new Map<string, number>();
  for (const row of current) states.set(row.state, (states.get(row.state) ?? 0) + 1);
  const [filter, setFilter] = React.useState("");
  const selected = states.has(filter) ? filter : "";
  const pages = useRecordPages(selected ? current.filter(row => row.state === selected) : current,
    row => [row.title, row.state, row.reason].join(" "),
    { label: "work items", size: 6, testId: "diagnostic-work" });
  return (
    <section ref={pages.section}>
      <h3>WorkGraph snapshot</h3>
      <p>{report.coverage}{report.capturedAt !== undefined && <> · {formatAbsoluteTime(report.capturedAt)}</>}</p>
      {!queue && context.checkWork && !context.workRead && <p>Choose Check handoffs to see execution and waits.</p>}
      {states.size > 1 && (
        <div role="group" aria-label="Filter work by observed state" className="colony-diagnostics__states">
          {[...states].map(([state, count]) => (
            <Button key={state} size="sm" aria-pressed={selected === state}
              onClick={() => { setFilter(selected === state ? "" : state); pages.goToPage(0); }}>
              {state} · {count}
            </Button>
          ))}
        </div>
      )}
      {pages.filters}
      {pages.visible.map(row => {
        const note = row.scopes.includes("waiting") && waitNote(row.item.wait_note);
        return (
          <div key={row.id} className="colony-diagnostics__row">
            <div><strong>{row.title}</strong><p>{row.reason}</p>
              {note && <p>Operator note · {note.reason} · Resume when {note.resume_when}</p>}
              {row.stale && <p>Progress review overdue</p>}
            </div>
            <StatusPill tone={row.run ? "live" : row.scopes.includes("waiting") ? "warn" : "neutral"}>{row.state}</StatusPill>
          </div>
        );
      })}
      {queue && !pages.visible.length && <p>No matching open items in the loaded snapshot.</p>}
    </section>
  );
}

function AgentCost({ interval }: { interval?: CoordinationInterval }) {
  const estimate = interval?.estimate;
  const usd = (n: number) => n.toLocaleString(undefined, { maximumFractionDigits: 9 });
  return (
    <div className="colony-diagnostics__cost">
      {interval && estimate ? <>
        <strong>{usd(estimate.lowUsd)}{estimate.lowUsd !== estimate.highUsd && <>–{usd(estimate.highUsd)}</>} USD</strong>
        <p>{estimate.turns} of {plural(interval.turns, "turn")} priced</p>
      </> : <p>Cost unavailable</p>}
    </div>
  );
}

function Members({ context, activity, now }: Props) {
  const members = React.useMemo(() => {
    if (!context.mobId || !activity) return [];
    const keys = new Map<string, number>();
    for (const agent of activity.agents) {
      const key = agentKey(agent);
      keys.set(key, (keys.get(key) ?? 0) + 1);
    }
    // A shared name, a sleeping runtime, or an event from another mob is
    // never evidence of an agent in the selected team's roster.
    const labels = new Map<string, number>();
    const roster = activity.agents.flatMap(agent => {
      const key = agentKey(agent);
      if (!key || key === "_system" || agent.mob_id !== context.mobId || keys.get(key) !== 1) return [];
      const health = agentHealth(agent);
      const word = health.kind !== "healthy" ? health.word : isAgentWorking(agent) ? "Working"
        : responsePhaseActivity(agent) === "quiet" || agent.progress?.run_state === "idle" ? "Idle" : "Unknown";
      const title = agent.label || key;
      labels.set(title, (labels.get(title) ?? 0) + 1);
      return [{ key, title, word, health }];
    });
    return roster.map(row => labels.get(row.title)! > 1 ? { ...row, title: `${row.title} · ${row.key}` } : row);
  }, [context.mobId, activity?.agents]);
  const pages = useRecordPages(members, row => [row.title, row.word].join(" "),
    { label: "team members", size: 8, testId: "diagnostic-agents" });
  const splitMs = localDayStart(now);
  const bounds = { fromMs: splitMs - DAY_MS, splitMs, untilMs: now + 1 };
  return (
    <section ref={pages.section}>
      <h3>Member activity and estimated cost</h3>
      {!members.length ? <p>No member activity is available for this team.</p> : <>
        <p>Visible members · Today since local midnight · Loaded timeline only</p>
        {pages.filters}
        {pages.visible.map(({ key, title, word, health }) => {
          const input = activity?.coordination(key, bounds);
          const interval = input && coordinationTrend({ ...input, ...bounds, identity: key }).current;
          return (
            <div key={key} className="colony-diagnostics__row">
              <div>
                <strong>{title}</strong>{" "}
                <StatusPill tone={word === "Working" ? "live" : health.problem ? health.tone : "neutral"}>{word}</StatusPill>
                <p>{interval?.total ? `Coordination · ${interval.coordination} / ${plural(interval.total, "tool call")}` : "Call share unavailable"}</p>
              </div>
              <AgentCost interval={interval} />
            </div>
          );
        })}
        {!pages.visible.length && <p>No matching members.</p>}
        <p>Estimates use token rates from Today → Coordination and cover priced turns across each member’s work.
          Gaps in the timeline can hide calls and costs.</p>
      </>}
    </section>
  );
}

/** Read-only. Opening this view uses the orders, optional WorkGraph read
 * and visible timeline already held by the console. */
export function ColonyDiagnostics(props: Props) {
  return (
    <div className="colony-diagnostics" role="region" aria-label="Colony diagnostics" data-record-scroll>
      <Handoffs {...props} />
      <Work {...props} />
      <Members {...props} />
    </div>
  );
}
