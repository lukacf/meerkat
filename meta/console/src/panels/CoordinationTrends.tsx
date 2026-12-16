import React from "react";
import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import {
  DetailDrawer, DrawerSection, MiniBar, SelectField, formatAbsoluteTime, formatClockTime, plural,
} from "../../../packages/console-components/src/panel-kit";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import {
  coordinationTrend, type CoordinationInterval, type CoordinationTrendInput,
} from "../lib/coordination-trends";
import type { ConsoleAgent } from "../types";
import type { TimeWindow } from "./activity/story-model";
import type { HistoryBackfill } from "./activity/use-history-backfill";
import { historyHint } from "./activity/history-coverage";
import "./CoordinationTrends.css";

type Bounds = Pick<CoordinationTrendInput, "fromMs" | "splitMs" | "untilMs">;
export type CoordinationInput = (
  identity: string, bounds: Bounds,
) => Pick<CoordinationTrendInput, "frames" | "previousCoverage" | "currentCoverage" | "instructionMarkers"> | null;

interface Props {
  input: CoordinationInput;
  agents?: readonly ConsoleAgent[];
  nameOf: (key: string) => string;
  initialAgent: string;
  range: TimeWindow;
  coverage: HistoryBackfill["coverage"];
  onClose: () => void;
}

// An event or marker is never permission to list a name. A repeated
// roster key cannot be attributed safely to either member.
function rosterChoices(agents: Props["agents"], nameOf: Props["nameOf"]) {
  const keys = new Set<string>();
  const repeated = new Set<string>();
  for (const agent of agents ?? []) {
    const key = agent.identity || agent.member_id || agent.agent_id;
    if (!key || key === "_system") continue;
    if (keys.has(key)) repeated.add(key);
    keys.add(key);
  }
  const choices = [...keys].filter(key => !repeated.has(key)).map(key => ({ key, label: nameOf(key) }));
  const labels = new Set<string>();
  const duplicates = new Set<string>();
  for (const { label } of choices) {
    if (labels.has(label)) duplicates.add(label);
    labels.add(label);
  }
  return choices.map(({ key, label }) => ({
    key, label, search: `${label} ${key}`.toLowerCase(), detail: duplicates.has(label) ? key : undefined,
  })).sort((a, b) => compareDisplayNames(a.label, b.label) || compareDisplayNames(a.key, b.key));
}

function clock(time: number) {
  return <time dateTime={new Date(time).toISOString()} title={formatAbsoluteTime(time)}>{formatClockTime(time)}</time>;
}

function Share({ interval }: { interval: CoordinationInterval }) {
  const { coordination, total, share } = interval;
  if (!total || share === null) return <>Unavailable</>;
  const percent = share > 0 && share < 0.001 ? "<0.1%" : share < 1 && share > 0.999 ? ">99.9%"
    : share.toLocaleString(undefined, { style: "percent", maximumFractionDigits: 1 });
  return (
    <>
      <strong>{percent}</strong>
      <MiniBar value={coordination} max={total} tone="info"
        label={`${plural(coordination, "coordination call")} out of ${plural(total, "observed tool call")}`} />
    </>
  );
}

function measured(value: number | null, count: number, total: number, unit: string, display: (n: number) => string) {
  if (value === null || !count) return <span aria-label="Not measured">—</span>;
  return <>{display(value)}{" "}<small>{count.toLocaleString()} of {plural(total, unit)}</small></>;
}

function Comparison({ previous, current }: { previous: CoordinationInterval; current: CoordinationInterval }) {
  const intervals = [previous, current];
  const duration = intervals.some(i => i.durationCalls > 0 && i.durationMs !== null);
  const tokens = intervals.some(i => i.tokenTurns > 0 && i.tokens !== null);
  const cost = intervals.some(i => i.estimate !== null);
  const row = (label: string, render: (interval: CoordinationInterval) => React.ReactNode) => (
    <tr>
      <th scope="row">{label}</th>
      {intervals.map(interval => <td key={interval.fromMs}>{render(interval)}</td>)}
    </tr>
  );
  const count = (n: number, interval: CoordinationInterval) =>
    n === 0 && interval.coverage === "unavailable" ? "Unknown" : n.toLocaleString();
  return (
    <table className="coordination-trends__table" aria-label="Coordination calls by interval">
      <thead>
        <tr>
          <th scope="col">Interval</th>
          {intervals.map((interval, index) => (
            <th key={interval.fromMs} scope="col">
              {index === 0 ? "Earlier" : "Later"}
              <small>{clock(interval.fromMs)}–{clock(interval.untilMs)}</small>
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {row("Coverage", interval => interval.coverage === "complete" ? "Complete"
          : interval.coverage === "partial" ? "Partial" : "Unavailable")}
        {row("Share", interval => <Share interval={interval} />)}
        {row("Coordination / observed", interval => interval.coverage === "unavailable" && !interval.total
          ? "Unknown" : `${interval.coordination.toLocaleString()} / ${interval.total.toLocaleString()}`)}
        {row("Other", interval => count(interval.other, interval))}
        {row("Mixed", interval => count(interval.mixed, interval))}
        {row("Unattributed", interval => count(interval.unattributed, interval))}
      </tbody>
      <tbody>
        {row("Events", interval => count(interval.events, interval))}
        {row("Completed turns", interval => count(interval.turns, interval))}
        {row("Last activity", interval => interval.lastActivityMs === null ? "Unknown" : clock(interval.lastActivityMs))}
        {row("Instruction changes", interval => interval.instructionMarkers.length
          ? interval.instructionMarkers.map(at => <div key={at}>{clock(at)}</div>)
          : interval.coverage === "unavailable" ? "Unknown" : "None seen")}
        {intervals.some(i => i.possibleStall) && row("Possible stall", interval => interval.possibleStall ? "Uncertain" : "Unknown")}
      </tbody>
      {(duration || tokens) && (
        <tbody>
          <tr><th colSpan={3} scope="rowgroup">Measured totals</th></tr>
          {duration && row("Tool duration", i => measured(i.durationMs, i.durationCalls, i.total, "call", n => `${n.toLocaleString()} ms`))}
          {tokens && row("Tokens", i => measured(i.tokens, i.tokenTurns, i.turns, "turn", n => n.toLocaleString()))}
        </tbody>
      )}
      {cost && (
        <tbody>
          {row("Est. token cost (USD)", interval => {
            const estimate = interval.estimate;
            if (!estimate) return <span>Unavailable</span>;
            const { lowUsd, highUsd, turns } = estimate;
            const fmt = (n: number) => n.toLocaleString(undefined, { maximumFractionDigits: 9 });
            return <>{fmt(lowUsd)}{lowUsd !== highUsd && `–${fmt(highUsd)}`}{" "}
              <small>{turns.toLocaleString()} of {plural(interval.turns, "turn")}</small></>;
          })}
        </tbody>
      )}
    </table>
  );
}

export function CoordinationTrends({ input, agents, nameOf, initialAgent, range, coverage, onClose }: Props) {
  const choices = React.useMemo(() => rosterChoices(agents, nameOf), [agents, nameOf]);
  const [picked, setPicked] = React.useState(() =>
    choices.find(item => item.key === initialAgent)?.key ?? choices[0]?.key);
  const selected = choices.find(item => item.key === picked);
  const [marker, setMarker] = React.useState<number | null>(null);
  const fromMs = range.start;
  // Today includes its newest event. The comparison uses half-open intervals.
  const untilMs = range.end + 1;
  const midpoint = fromMs + Math.floor((untilMs - fromMs) / 2);
  const splitMs = marker !== null && marker > fromMs && marker < untilMs ? marker : midpoint;
  const observation = selected && fromMs < splitMs ? input(selected.key, { fromMs, splitMs, untilMs }) : null;
  const trend = observation && selected
    ? coordinationTrend({ ...observation, identity: selected.key, fromMs, splitMs, untilMs }) : null;
  const markers = trend ? [...new Set([...trend.previous.instructionMarkers, ...trend.current.instructionMarkers])]
    .filter(time => time > fromMs && time < untilMs).sort((a, b) => a - b) : [];
  const lostMarker = marker !== null && !markers.includes(marker);
  const state = selected ? coverage?.states.get(selected.key) : undefined;
  const hint = coverage && !state ? "History not checked" : historyHint(state);
  return (
    <DetailDrawer title="Coordination" onClose={onClose} closeLabel="Close coordination"
      testId="coordination-trends" className="coordination-trends">
      <DrawerSection label="Agent">
        {choices.length ? (
          <SearchPicker
            noun="agent" label="Choose agent for coordination" caption={selected?.label ?? "Choose agent"}
            choices={() => choices} value={selected?.key ?? ""}
            onChange={key => { setPicked(key); setMarker(null); }}
            className="coordination-trends__agent" testId="coordination-agent"
            searchPlaceholder="Search by name or ID" searchIcon
          />
        ) : <p className="today__drawer-text">No agent is available for comparison.</p>}
        {selected?.detail && <p className="coordination-trends__note">{selected.detail}</p>}
        {selected && hint && <p className="coordination-trends__note">{hint}</p>}
      </DrawerSection>
      {selected && (
        <DrawerSection label="Tool calls">
          {trend && (markers.length > 0 || lostMarker) && (
            <SelectField label="Split at" value={lostMarker ? "lost" : marker === null ? "" : String(marker)}
              testId="coordination-split" onChange={value => setMarker(value ? Number(value) : null)}
              options={[
                { value: "", label: `Midpoint · ${formatClockTime(midpoint)}` },
                ...(lostMarker ? [{ value: "lost", label: "Marker unavailable", disabled: true }] : []),
                ...markers.map(time => ({ value: String(time), label: `Instruction change · ${formatAbsoluteTime(time)}` })),
              ]}
            />
          )}
          {!trend || lostMarker ? (
            <p className="today__drawer-text">{trend ? "Choose another split to compare." : "Comparison unavailable for this interval."}</p>
          ) : (
            <>
              <Comparison previous={trend.previous} current={trend.current} />
              <p className="coordination-trends__note">
                Share counts coordination calls among all observed tool calls. Mixed and unattributed calls
                stay in the total. With no observed calls, the share is unavailable.
              </p>
              <p className="coordination-trends__note">
                Duration covers timed calls. Tokens include only turns with reported usage.
                {!trend.previous.estimate && !trend.current.estimate && " Charge data is unavailable in this view."}
              </p>
              {(trend.previous.estimate || trend.current.estimate) && (
                <p className="coordination-trends__note">
                  Both intervals use <a href="https://developers.openai.com/api/docs/pricing"
                    target="_blank" rel="noopener noreferrer">OpenAI Standard short-context rates</a> and{" "}
                  <a href="https://platform.claude.com/docs/en/about-claude/pricing"
                    target="_blank" rel="noopener noreferrer">Anthropic standard rates</a> from 15 Dec 2026.
                  Ranges cover cache writes lasting 30 minutes to 12 hours on OpenAI or 5 minutes to 1 hour on Anthropic.
                  Only turns with matching rates and complete counters count.
                  Tool fees and discounts are excluded. Actual charges can differ.
                </p>
              )}
              {trend.previous.possibleStall || trend.current.possibleStall ? (
                <p className="coordination-trends__note">An open run went quiet. Gaps in activity can look like a stall.</p>
              ) : null}
              <p className="coordination-trends__note">
                Gaps can hide activity and instruction changes. These observations cannot establish cause or measure performance.
              </p>
            </>
          )}
        </DrawerSection>
      )}
    </DetailDrawer>
  );
}
