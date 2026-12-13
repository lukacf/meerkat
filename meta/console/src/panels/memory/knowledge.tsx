// Knowledge (L1): what one agent can draw on (its own memory, team,
// operator and shared memory, as one stacked bar and as rows), and the
// memory given to agents over the last week (one dot strip per agent, the
// picked agent first), with each page of entries under its matching dots.

import { compareDisplayNames } from "../../../../packages/console-core/src/display-order";
import React from "react";

import type { MemoryPanelRecord, MemoryScopeOverview } from "../../types";
import { SearchPicker } from "../../../../packages/console-components/src/panel-kit/search-picker";
import { useRecordPages } from "../record-pages";
import {
  AgentName,
  Chip,
  DotStrip,
  EmptyState,
  ListRow,
  RelativeTime,
  RowList,
  SectionHeader,
  SelectField,
  Toolbar,
  cx,
  formatAbsoluteTime,
  formatRelativeTime,
  joinMeta,
  plural,
} from "./kit";
import {
  knowledgeComposition,
  knowledgeSegmentTitle,
  type AnnotatedInjection,
  type MemoryRecordsFilter,
} from "./model";
import { RecordLink, useMeasuredWidth, useNameOf } from "./parts";
import { DAY_MS, HOUR_MS, injectionDots } from "./viz-model";
import { injectionMoment } from "./words";

const WEEK_DAYS = 7;

// Frame the page, including later pages with a burst well before now.
// Use whole units at both ends so the labels never round to the same age.
function ageRange(ages: number[]) {
  const oldest = Math.max(0, ...ages);
  const newest = Math.min(oldest, ...ages);
  const span = oldest - newest;
  const minute = HOUR_MS / 60;
  const unit = oldest > 4 * DAY_MS || span > 2 * DAY_MS ? DAY_MS
    : oldest > HOUR_MS || span > 30 * minute ? HOUR_MS
    : oldest > 10 * minute ? 5 * minute : minute;
  const start = Math.min(WEEK_DAYS * DAY_MS, (Math.floor(oldest / unit) + 1) * unit);
  const end = Math.max(0, (Math.ceil(newest / unit) - 1) * unit);
  const label = (ms: number) => ms === 0 ? "now"
    : ms % DAY_MS === 0 ? `${ms / DAY_MS}d ago`
    : ms % HOUR_MS === 0 ? `${ms / HOUR_MS}h ago` : `${ms / minute}m ago`;
  return { start, end, from: label(start), to: label(end) };
}

/// The four places an agent's knowledge comes from, deepest ink for its own.
const SEGMENT_STEP: Record<string, string> = { identity: "own", mob: "team", operator: "operator", realm: "shared" };

function DrawOnBar({
  segments,
  agentName,
}: {
  segments: ReturnType<typeof knowledgeComposition>;
  agentName: string;
}): React.JSX.Element {
  const total = segments.reduce((sum, segment) => sum + segment.count, 0);
  const words = segments
    .filter((segment) => segment.count > 0)
    .map((segment) => `${knowledgeSegmentTitle(segment, agentName)} ${segment.count}`)
    .join(", ");
  return (
    <div className="memory-drawon">
      <span className="memory-drawon__bar" role="img" aria-label={total > 0 ? words : "Nothing to draw on yet"}>
        {segments.map((segment) =>
          segment.count > 0 ? (
            <span
              key={segment.label}
              className="memory-drawon__seg"
              data-step={SEGMENT_STEP[segment.filter.scope ?? ""] ?? "shared"}
              style={{ flexGrow: segment.count }}
            />
          ) : null,
        )}
      </span>
    </div>
  );
}

/// One agent's week of memory given, as dots: filled during a turn, hollow
/// as the agent started.
function GivenLane({
  identity,
  injections,
  now,
  range,
  picked,
  width,
  recordTitles,
  onSelectRecord,
}: {
  identity: string;
  injections: ReadonlyArray<AnnotatedInjection>;
  now: number;
  range: ReturnType<typeof ageRange>;
  picked: boolean;
  /** The strip's width in px (measured once for every lane). */
  width: number;
  recordTitles: ReadonlyMap<string, string>;
  onSelectRecord: (realm: string | undefined, memoryId: string) => void;
}): React.JSX.Element {
  const nameOf = useNameOf();
  const name = nameOf(identity) || identity;
  const dots = injectionDots(injections.map((entry) => entry.entry), identity, now, WEEK_DAYS);
  const byKey = new Map(dots.map((dot) => [dot.key, dot]));
  return (
    <div className={cx("memory-given-lane", picked && "is-picked")} data-testid={`memory-knowledge-given:${identity}`}>
      <span className="memory-given-lane__who">
        <AgentName id={identity} link />
      </span>
      <DotStrip
        className="memory-given-lane__dots"
        items={dots.map((dot) => ({
          id: dot.key,
          t: dot.at,
          shape: dot.surface === "build" ? "hollow" : "dot",
          label: joinMeta(
            recordTitles.get(dot.recordId) ?? "A record",
            dot.surface === "build" ? "given at startup" : "given during a turn",
            formatRelativeTime(dot.at, now),
          ),
        }))}
        start={now - range.start}
        end={now - range.end}
        width={width}
        height={22}
        markSize={7}
        label={`Memory given to ${name}: ${plural(dots.length, "time")} on this page`}
        onSelect={(item) => {
          const dot = byKey.get(item.id);
          if (dot) onSelectRecord(dot.realm, dot.recordId);
        }}
      />
      <span className="memory-given-lane__count">{dots.length}</span>
    </div>
  );
}

export function KnowledgeTab({
  records,
  overviewScopes,
  partial,
  identities,
  selectedIdentity,
  onSelectIdentity,
  annotatedInjections,
  injectionsDenied,
  recordsDenied,
  recordTitles,
  now,
  onOpenRecordsFiltered,
  onSelectRecord,
}: {
  records: MemoryPanelRecord[];
  overviewScopes: readonly MemoryScopeOverview[] | null;
  partial: boolean;
  identities: string[];
  selectedIdentity: string;
  onSelectIdentity: (identity: string) => void;
  annotatedInjections: AnnotatedInjection[];
  injectionsDenied: boolean;
  recordsDenied: boolean;
  recordTitles: ReadonlyMap<string, string>;
  now: number;
  onOpenRecordsFiltered: (filter: MemoryRecordsFilter) => void;
  onSelectRecord: (realm: string | undefined, memoryId: string) => void;
}): React.JSX.Element {
  const nameOf = useNameOf();
  const agentName = selectedIdentity ? nameOf(selectedIdentity) || selectedIdentity : "";
  const choices = React.useCallback(() => identities.map(key => {
    const label = nameOf(key) || key;
    return { key, label, detail: key === label ? undefined : key, search: `${label} ${key}`.toLowerCase() };
  }).sort((a, b) => compareDisplayNames(a.label, b.label)), [identities, nameOf]);
  const segments = React.useMemo(
    () => selectedIdentity ? knowledgeComposition(records, selectedIdentity, overviewScopes) : [],
    [records, selectedIdentity, overviewScopes],
  );
  const total = segments.reduce((sum, segment) => sum + segment.count, 0);
  const weekStart = now - WEEK_DAYS * DAY_MS;
  const [axisRef, axisWidth] = useMeasuredWidth<HTMLSpanElement>(420);
  const entries = React.useMemo(
    () => annotatedInjections.map((item, index) => ({ ...item, index })),
    [annotatedInjections],
  );
  const history = useRecordPages(
    entries,
    ({ entry, dup }) => [
      nameOf(entry.identity), entry.identity, entry.record_id, recordTitles.get(entry.record_id),
      injectionMoment(entry.surface), dup ? "Repeated" : "", entry.session_key,
    ].join(" "),
    { size: 10, label: "recent entries", testId: "memory-given-search" },
  );
  // Keep the marks and the readable, keyboard-accessible list in sync.
  const { givenAgents, range } = React.useMemo(() => {
    const ages: number[] = [];
    const recent = new Set<string>();
    for (const { entry } of history.visible) {
      if (entry.at_ms >= weekStart && entry.at_ms <= now) {
        recent.add(entry.identity);
        ages.push(now - entry.at_ms);
      }
    }
    const selected = recent.delete(selectedIdentity);
    const rest = Array.from(recent).sort((a, b) => compareDisplayNames(nameOf(a), nameOf(b)));
    return { givenAgents: selected ? [selectedIdentity, ...rest] : rest, range: ageRange(ages) };
  }, [history.visible, selectedIdentity, weekStart, now, nameOf]);
  return (
    <div className="memory-tab memory-knowledge" data-testid="memory-knowledge">
      {identities.length === 0 ? (
        <EmptyState
          inline
          kind={recordsDenied ? "no-access" : "empty"}
          title={recordsDenied ? "Records: no access." : "No agent memory is loaded yet."}
        />
      ) : (
        <>
          <Toolbar className="memory-toolbar memory-knowledge__picker">
            {identities.length > 12 ? (
              <>
                <span className="memory-knowledge__label">Agent</span>
                <SearchPicker
                  searchPlaceholder="Search by name or ID"
                  noun="agent" label={`Choose agent for memory, ${agentName}`} caption={agentName}
                  value={selectedIdentity} onChange={onSelectIdentity} choices={choices}
                  className="memory-knowledge__agent" testId="memory-knowledge-identity"
                />
              </>
            ) : (
              <SelectField
                label="Agent"
                value={selectedIdentity}
                options={identities.map((identity) => ({ value: identity, label: nameOf(identity) || identity }))}
                testId="memory-knowledge-identity"
                onChange={onSelectIdentity}
              />
            )}
          </Toolbar>
          <section className="memory-block" aria-labelledby="memory-drawon-head">
            <SectionHeader id="memory-drawon-head" label={partial ? "Active memory in loaded records" : "Active memory by scope"} count={total} />
            <DrawOnBar segments={segments} agentName={agentName} />
            <RowList>
              {segments.map((segment) => (
                <ListRow
                  key={segment.label}
                  className="memory-segment-row"
                  testId={`memory-knowledge-segment:${segment.label}`}
                  onActivate={() => onOpenRecordsFiltered(segment.filter)}
                  lead={<span className="memory-drawon__swatch" data-step={SEGMENT_STEP[segment.filter.scope ?? ""] ?? "shared"} aria-hidden="true" />}
                  title={knowledgeSegmentTitle(segment, agentName)}
                  subtitle={segment.approximate ? "Across all visible spaces" : "Only this agent’s records"}
                  meta={<span className="memory-count">{plural(segment.count, "record")}</span>}
                />
              ))}
            </RowList>
            <p className="memory-caption">
              {partial ? "Only loaded records are counted. " : ""}
              Team, operator and shared counts include all visible active records in those scopes.
              This agent may only have access to some of them.
            </p>
          </section>
        </>
      )}
      <section className="memory-block" data-testid="memory-knowledge-history" aria-labelledby="memory-given-head">
        <SectionHeader
          id="memory-given-head"
          label={<span title="Injection history">Memory given to agents</span>}
          count={!injectionsDenied && annotatedInjections.length > 0 ? annotatedInjections.length : null}
          action={
            !injectionsDenied && givenAgents.length > 0 ? (
              <span className="memory-given__key" aria-hidden="true">
                <span className="memory-given__dot" data-surface="turn" /> during a turn
                <span className="memory-given__dot" data-surface="build" /> at startup
              </span>
            ) : undefined
          }
        />
        {injectionsDenied ? (
          <EmptyState inline kind="no-access" title="Memory given to agents: no access." />
        ) : annotatedInjections.length === 0 ? (
          <EmptyState inline title="No memory has been given to an agent yet." />
        ) : (
          <div className="record-pages" ref={history.section}>
            <p className="memory-caption memory-knowledge__sample">
              {`Latest ${plural(annotatedInjections.length, "entry", "entries")}. `}
              Dots show entries on this page from the past week.
            </p>
            {history.filters}
            {!history.visible.length ? <EmptyState inline title="No matching recent entries." /> : null}
            {givenAgents.length > 0 ? (
              <div className="memory-given-week">
                <div className="memory-given__axis" aria-hidden="true">
                  <span className="memory-given__axis-track" ref={axisRef}>
                    <span>{range.from}</span>
                    <span>{range.to}</span>
                  </span>
                </div>
                {givenAgents.map((identity) => (
                  <GivenLane
                    key={identity}
                    identity={identity}
                    injections={history.visible}
                    now={now}
                    picked={identity === selectedIdentity}
                    range={range}
                    width={axisWidth}
                    recordTitles={recordTitles}
                    onSelectRecord={onSelectRecord}
                  />
                ))}
              </div>
            ) : null}
            <RowList>
              {history.visible.map(({ entry, dup, index }) => (
                <ListRow
                  key={`inj-${index}`}
                  className="memory-injection-row"
                  testId={`memory-injection:${index}`}
                  lead={<span className="memory-given" data-surface={entry.surface === "build" ? "build" : "turn"} aria-hidden="true" />}
                  title={
                    <RecordLink
                      id={entry.record_id}
                      realm={entry.realm}
                      titles={recordTitles}
                      testId={`memory-injection-record:${index}`}
                      onOpen={onSelectRecord}
                    />
                  }
                  subtitle={
                    <>
                      {"Given to "}
                      <AgentName id={entry.identity} link />
                      {` ${injectionMoment(entry.surface)}`}
                    </>
                  }
                  meta={
                    <>
                      {dup ? (
                        <Chip
                          tone="warn"
                          testId={`memory-injection-dup:${index}`}
                          title="The agent was given the same record in its previous injection too."
                        >
                          Repeated
                        </Chip>
                      ) : null}
                      <RelativeTime
                        value={entry.at_ms}
                        title={joinMeta(formatAbsoluteTime(entry.at_ms), entry.session_key ? `session ${entry.session_key}` : null)}
                      />
                    </>
                  }
                />
              ))}
            </RowList>
          </div>
        )}
      </section>
      <p className="memory-caption memory-footnote">
        <span data-testid="memory-knowledge-as-injected">The exact memory text given to an agent is not shown here.</span>{" "}
        <span data-testid="memory-knowledge-budget">Per-session memory budgets are not shown here either.</span>
      </p>
    </div>
  );
}
