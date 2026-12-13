// Dreams (L1): the memory steward's dream runs of the last week as a
// timeline (a bar per run, its changes above it, quarantined changes as a
// warning segment), then each run's verdict sheet and the earlier runs the
// audit log keeps.

import React from "react";

import type { MemoryDreamRun, MemoryDreamRunSheet } from "../../types";
import { Popover } from "../../../../packages/console-components/src/panel-kit/popover";
import { useRecordPages } from "../record-pages";
import {
  Chip,
  EmptyState,
  KitGlyph,
  ListRow,
  Notice,
  RelativeTime,
  RowList,
  SectionHeader,
  TechnicalDetails,
  cx,
  formatAbsoluteTime,
  formatDuration,
  formatRelativeTime,
  humanizeEnum,
  joinMeta,
  plural,
} from "./kit";
import { DREAMS_WITHHELD, normalizeDreamRunDetail } from "./model";
import { MetaLine, RecordLink, useMeasuredWidth, useNameOf } from "./parts";
import { DAY_MS, dreamKey, dreamTimeline, groupDreamBars, type DreamBar, type DreamGroup } from "./viz-model";
import { dreamOpKindsDisplay, dreamVerdictChips, partitionName, realmSpaceName } from "./words";

const WEEK = 7;

/// A day label's width in the axis font, with its 4 px offset from the line,
/// and the room the "now" label takes at the right edge.
const DAY_LABEL_PX = 44;
const NOW_LABEL_PX = 28;

/// Midnights between `start` and `end`, as gridlines with day labels. A
/// label is left off where it would run into "now" at the right edge, and
/// every other (or third) label is left off where the days stand closer
/// than a label is wide, counted from the newest; every day keeps its line.
function dayTicks(start: number, end: number, width: number): Array<{ x: number; label: string; key: string }> {
  const ticks: Array<{ x: number; label: string; key: string }> = [];
  const first = new Date(start);
  first.setHours(0, 0, 0, 0);
  const cursor = new Date(first);
  if (cursor.getTime() < start) cursor.setDate(cursor.getDate() + 1);
  const span = Math.max(1, end - start);
  while (cursor.getTime() <= end) {
    const at = cursor.getTime();
    ticks.push({
      key: String(at),
      x: (at - start) / span,
      label: cursor.toLocaleDateString("en-GB", { weekday: "short", day: "numeric" }),
    });
    cursor.setDate(cursor.getDate() + 1);
  }
  const daySpacing = (DAY_MS / span) * width;
  const every = daySpacing >= DAY_LABEL_PX + 6 ? 1 : daySpacing * 2 >= DAY_LABEL_PX + 6 ? 2 : 3;
  let kept = 0;
  for (let index = ticks.length - 1; index >= 0; index -= 1) {
    const tick = ticks[index];
    if ((1 - tick.x) * width < DAY_LABEL_PX + NOW_LABEL_PX) {
      tick.label = "";
      continue;
    }
    if (kept % every !== 0) tick.label = "";
    kept += 1;
  }
  return ticks;
}

/** A single mark jumps straight to its run. Crowded marks open a choice
 * of the underlying runs with their own time, scope and warning state. */
function DreamMark({ group, now, onOpenRun }: {
  group: DreamGroup;
  now: number;
  onOpenRun: (bar: DreamBar) => void;
}) {
  const nameOf = useNameOf();
  const anchor = React.useRef<HTMLButtonElement>(null);
  const [open, setOpen] = React.useState(false);
  const id = React.useId();
  const { bars, left, right, inkLeft, inkRight } = group;
  const first = bars[0]!;
  const grouped = bars.length > 1;
  const quarantined = bars.reduce((sum, bar) => sum + bar.quarantined, 0);
  const title = (bar: DreamBar) => {
    const who = partitionName(bar.partition, nameOf);
    return who ? `Dream for ${who}` : "Dream run";
  };
  const details = (bar: DreamBar) => joinMeta(
    formatRelativeTime(bar.end, now),
    bar.ops !== null ? plural(bar.ops, "change") : null,
    bar.quarantined > 0 ? `${bar.quarantined} quarantined` : null,
  );
  const summary = grouped
    ? joinMeta(plural(bars.length, "run"), quarantined > 0 ? `${quarantined} quarantined` : null)
    : joinMeta(title(first), details(first));
  const label = joinMeta(summary, realmSpaceName(first.realm));
  return (
    <>
      <button
        ref={anchor}
        type="button" className="memory-week__bar"
        style={{ left, width: right - left }}
        data-testid={grouped ? `memory-dreams-group:${first.runId}` : `memory-dreams-bar:${first.runId}`}
        aria-label={label} title={label}
        data-edge={inkLeft - left > right - inkRight + 10 ? "end" : right - inkRight > inkLeft - left + 10 ? "start" : undefined}
        aria-haspopup={grouped ? "dialog" : undefined}
        aria-controls={open ? id : undefined}
        aria-expanded={grouped ? open : undefined}
        onClick={() => grouped ? setOpen(current => !current) : onOpenRun(first)}
      >
        <span className="memory-week__bar-label" aria-hidden="true">
          {grouped ? plural(bars.length, "run") : first.ops === null ? "" : first.ops > 99999 ? "99k+" : first.ops}
        </span>
        <span className="memory-week__ink" style={{ left: inkLeft - left, width: inkRight - inkLeft }}>
          {quarantined > 0 ? <span className="memory-week__bar-q" aria-hidden="true" /> : null}
        </span>
      </button>
      {grouped && open ? (
        <Popover
          id={id} open anchorRef={anchor} onClose={() => setOpen(false)}
          role="dialog" ariaLabel={label} width={340} className="memory-week__runs"
          testId="memory-dream-choices"
        >
          <SectionHeader label={realmSpaceName(first.realm)} count={bars.length} />
          <RowList>
            {bars.slice().reverse().map(bar => (
              <ListRow
                key={bar.runId} title={title(bar)} subtitle={details(bar)}
                titleAttr={joinMeta(formatAbsoluteTime(bar.end), bar.runId)}
                testId={`memory-dreams-choice:${bar.runId}`}
                onActivate={() => { setOpen(false); onOpenRun(bar); }}
              />
            ))}
          </RowList>
        </Popover>
      ) : null}
    </>
  );
}

/// The week of dream runs, one row per visible space.
function DreamsTimeline({
  sheets,
  runs,
  now,
  multiRealm,
  withheld,
  onOpenRun,
}: {
  sheets: ReadonlyArray<MemoryDreamRunSheet>;
  runs: ReadonlyArray<MemoryDreamRun>;
  now: number;
  multiRealm: boolean;
  /** Access withheld some runs: an empty week says so. */
  withheld: boolean;
  onOpenRun: (bar: DreamBar) => void;
}): React.JSX.Element {
  const timeline = React.useMemo(() => dreamTimeline(sheets, runs, now, WEEK), [sheets, runs, now]);
  const [axisRef, axisWidth] = useMeasuredWidth<HTMLSpanElement>(640);
  const spaces = useRecordPages(timeline.rows, row => row.realm, {
    label: "spaces", size: 8, testId: "memory-dream-spaces-search",
  });
  const ticks = React.useMemo(() => dayTicks(timeline.start, timeline.end, axisWidth), [timeline.start, timeline.end, axisWidth]);
  const count = timeline.rows.reduce((sum, row) => sum + row.bars.length, 0);
  return (
    <section className="memory-block memory-dreams-timeline" data-testid="memory-dreams-timeline" aria-labelledby="memory-dreams-week-head">
      <SectionHeader
        id="memory-dreams-week-head"
        label="The last 7 days"
        count={count > 0 ? count : null}
        action={timeline.older > 0 ? <span className="memory-block__meta">{`${plural(timeline.older, "earlier run")} below`}</span> : undefined}
      />
      {count === 0 && withheld ? (
        <WithheldState testId="memory-dreams-week-withheld" />
      ) : count === 0 ? (
        <EmptyState inline title="No dream ran this week." body="The memory steward dreams on its schedule; runs show here as bars." />
      ) : (
        <div className="memory-week record-pages" ref={spaces.section}>
          {spaces.filters}
          {!spaces.visible.length ? <EmptyState inline title="No matching spaces." /> : null}
          <div className="memory-week__axis" aria-hidden="true">
            <span className="memory-week__axis-label" />
            <span className="memory-week__axis-days" ref={axisRef}>
              {ticks.map((tick) =>
                tick.label ? (
                  <span key={tick.key} className="memory-week__day" style={{ left: `${tick.x * 100}%` }}>
                    {tick.label}
                  </span>
                ) : null,
              )}
              <span className="memory-week__now">now</span>
            </span>
          </div>
          {spaces.visible.map((row) => (
            <div className="memory-week__row" key={row.realm}>
              <span className="memory-week__row-label" title={multiRealm ? `Realm ${row.realm}` : undefined}>
                {multiRealm ? realmSpaceName(row.realm) : "Dreams"}
              </span>
              <div className="memory-week__track">
                {ticks.map((tick) => (
                  <span key={tick.key} className="memory-week__gridline" style={{ left: `${tick.x * 100}%` }} aria-hidden="true" />
                ))}
                {groupDreamBars(row.bars, axisWidth).map(group => (
                  <DreamMark key={group.bars[0]!.runId} group={group} now={now} onOpenRun={onOpenRun} />
                ))}
              </div>
            </div>
          ))}
          <div className="memory-week__foot" aria-hidden="true">
            <span className="memory-legend" data-part="active">changes per run</span>
            <span className="memory-legend" data-part="quarantined">quarantined changes</span>
          </div>
        </div>
      )}
    </section>
  );
}

/// The steward's phases as a short connected strip: each phase a dot.
function PhaseStrip({ phases }: { phases: Array<[string, string]> }): React.JSX.Element | null {
  if (phases.length === 0) return null;
  if (phases.length > 5) return <span className="memory-count">{plural(phases.length, "phase")}</span>;
  return (
    <span className="memory-phase-strip" aria-label={`Phases: ${phases.map(([name]) => humanizeEnum(name).toLowerCase()).join(", ")}`} role="img">
      {phases.map(([name], index) => (
        <React.Fragment key={`${name}:${index}`}>
          {index > 0 ? <span className="memory-phase-strip__line" /> : null}
          <span className="memory-phase-strip__dot" title={humanizeEnum(name)} />
        </React.Fragment>
      ))}
    </span>
  );
}

function DreamRunRow({
  run,
  multiRealm,
  expanded,
  onToggle,
}: {
  run: MemoryDreamRunSheet;
  multiRealm: boolean;
  expanded: boolean;
  onToggle: () => void;
}): React.JSX.Element {
  const nameOf = useNameOf();
  const detail = normalizeDreamRunDetail(run.detail);
  const who = partitionName(run.partition, nameOf);
  const at = run.completed_at_ms || run.started_at_ms;
  const duration = run.started_at_ms && run.completed_at_ms ? formatDuration(run.completed_at_ms - run.started_at_ms) : "";
  const chips = dreamVerdictChips(detail.verdicts);
  return (
    <div className={cx("memory-dream-run", expanded && "is-open")} data-testid={`memory-dream-run:${run.run_id}`}>
      <ListRow
        className="memory-dream-run__head"
        testId={`memory-dream-run-toggle:${run.run_id}`}
        onActivate={onToggle}
        ariaExpanded={expanded}
        lead={<span className="memory-disclosure" data-open={expanded ? "true" : undefined} aria-hidden="true" />}
        title={who ? `Dream for ${who}` : "Dream"}
        subtitle={
          <MetaLine
            parts={[
              multiRealm ? realmSpaceName(run.realm) : null,
              at ? <RelativeTime value={at} /> : null,
              duration,
              typeof run.ops_committed === "number" ? plural(run.ops_committed, "change") : null,
            ]}
          />
        }
        meta={<PhaseStrip phases={detail.phases} />}
      >
        {chips.length > 0 ? (
          <span className="memory-dream-run__chips">
            {chips.map((chip) => (
              <Chip key={chip.key} tone={chip.tone} variant="quiet" mark={chip.tone === "warn"} title={chip.key}>
                {chip.label}
              </Chip>
            ))}
          </span>
        ) : null}
      </ListRow>
      {expanded ? (
        <div className="memory-dream-run__detail" data-testid={`memory-dream-run-detail:${run.run_id}`}>
          {detail.raw !== null ? (
            <Notice>The details of this run are stored in a form this console cannot read.</Notice>
          ) : (
            <>
              {detail.phases.length > 0 ? (
                <ol className="memory-phases" aria-label="Phases">
                  {detail.phases.map(([name, note], index) => (
                    <li className="memory-phases__step" key={`ph-${index}`}>
                      <KitGlyph name="check" className="memory-phases__mark" />
                      <span className="memory-phases__name">{humanizeEnum(name)}</span>
                      {note ? <span className="memory-phases__note">{note}</span> : null}
                    </li>
                  ))}
                </ol>
              ) : (
                <p className="memory-caption">No phases were recorded.</p>
              )}
              {detail.verdicts.length === 0 ? <p className="memory-caption">No changes were counted.</p> : null}
              {detail.skips.map((skip, index) => (
                <Notice tone="warn" key={`sk-${index}`}>
                  {skip}
                </Notice>
              ))}
            </>
          )}
          <TechnicalDetails
            items={[
              { label: "Run ID", value: run.run_id },
              { label: "Partition", value: run.partition },
              { label: "Realm", value: run.realm, plain: true },
              { label: "Started", value: formatAbsoluteTime(run.started_at_ms), plain: true },
              { label: "Completed", value: formatAbsoluteTime(run.completed_at_ms), plain: true },
              detail.raw !== null ? { label: "Stored details", value: detail.raw, plain: true } : null,
            ]}
          />
        </div>
      ) : null}
    </div>
  );
}

function AuditRunRow({
  run,
  multiRealm,
  partition,
  recordTitles,
  onOpenRecord,
}: {
  run: MemoryDreamRun;
  multiRealm: boolean;
  partition: string | undefined;
  recordTitles: ReadonlyMap<string, string>;
  onOpenRecord: (realm: string | undefined, memoryId: string) => void;
}): React.JSX.Element {
  const nameOf = useNameOf();
  const who = partitionName(partition, nameOf);
  const at = run.last_op_at_ms || run.first_op_at_ms;
  const span =
    run.first_op_at_ms && run.last_op_at_ms && run.last_op_at_ms > run.first_op_at_ms
      ? formatDuration(run.last_op_at_ms - run.first_op_at_ms)
      : "";
  const touched = run.memory_ids || [];
  const rationales = run.rationales || [];
  return (
    <ListRow
      className="memory-audit-run"
      testId={`memory-dream:${run.run_id}`}
      title={who ? `Dream for ${who}` : "Dream run"}
      titleAttr={`Dream run ${run.run_id}`}
      subtitle={
        <MetaLine
          parts={[
            multiRealm ? realmSpaceName(run.realm) : null,
            at ? <RelativeTime value={at} /> : null,
            span,
            typeof run.ops === "number" ? plural(run.ops, "change") : null,
            dreamOpKindsDisplay(run.op_kinds),
          ]}
        />
      }
      meta={run.quarantined_ops && run.quarantined_ops > 0 ? <Chip tone="warn">{`${run.quarantined_ops} quarantined`}</Chip> : undefined}
    >
      {touched.length > 0 || rationales.length > 0 ? (
        <>
          {touched.length > 0 ? (
            <span className="memory-touched">
              <span className="memory-touched__label">Touched</span>
              {touched.map((memoryId) => (
                <RecordLink
                  key={memoryId}
                  className="memory-touched__record"
                  id={memoryId}
                  realm={run.realm}
                  titles={recordTitles}
                  testId={`memory-dream-record:${run.run_id}:${memoryId}`}
                  onOpen={onOpenRecord}
                />
              ))}
            </span>
          ) : null}
          {Array.from(new Set(rationales)).map((rationale, index) => (
            <span className="memory-row-note memory-audit-run__note" key={`r-${index}`}>
              {rationale}
            </span>
          ))}
        </>
      ) : null}
    </ListRow>
  );
}

/// A dream read that access withheld: said calmly, never as "no dreams".
function WithheldState({ testId }: { testId: string }): React.JSX.Element {
  return (
    <EmptyState
      inline
      kind="no-access"
      testId={testId}
      title="Withheld by access."
      body={DREAMS_WITHHELD}
    />
  );
}

export function DreamsTab({
  dreams,
  dreamsDenied,
  dreamsWithheld = false,
  dreamRunsWithheld = false,
  dreamSheets,
  dreamRunsDenied,
  sheetPartitions,
  recordTitles,
  multiRealm,
  now,
  onSelectRecord,
}: {
  dreams: MemoryDreamRun[];
  dreamsDenied: boolean;
  dreamsWithheld?: boolean;
  dreamRunsWithheld?: boolean;
  dreamSheets: MemoryDreamRunSheet[];
  dreamRunsDenied: boolean;
  sheetPartitions: ReadonlyMap<string, string | undefined>;
  recordTitles: ReadonlyMap<string, string>;
  multiRealm: boolean;
  now: number;
  onSelectRecord: (realm: string | undefined, memoryId: string) => void;
}): React.JSX.Element {
  const nameOf = useNameOf();
  const [expandedRuns, setExpandedRuns] = React.useState<Record<string, boolean>>({});
  const [jump, setJump] = React.useState<{ sheet: boolean; key: string } | null>(null);
  const target = React.useRef<HTMLDivElement>(null);
  const keyOf = (run: MemoryDreamRun | MemoryDreamRunSheet) => dreamKey(run.realm, run.run_id);
  const sheets = useRecordPages(dreamSheets, run => [
    run.run_id, run.realm, run.partition, partitionName(run.partition, nameOf),
    ...dreamVerdictChips(normalizeDreamRunDetail(run.detail).verdicts).map(chip => chip.label),
  ].join(" "), { size: 10, label: "dream runs", testId: "memory-dream-runs-search" });
  const audit = useRecordPages(dreams, run => [
    run.run_id, run.realm, partitionName(sheetPartitions.get(keyOf(run)), nameOf),
    dreamOpKindsDisplay(run.op_kinds), run.quarantined_ops ? "quarantined" : "",
    ...(run.rationales ?? []), ...(run.memory_ids ?? []).map(id => `${id} ${recordTitles.get(id) ?? ""}`),
  ].join(" "), { size: 10, label: "audit entries", testId: "memory-dream-audit-search" });

  const openRun = (bar: DreamBar) => {
    const key = dreamKey(bar.realm, bar.runId);
    const index = (bar.sheet ? dreamSheets : dreams).findIndex(run => keyOf(run) === key);
    if (index < 0) return;
    if (bar.sheet) setExpandedRuns(current => ({ ...current, [key]: true }));
    (bar.sheet ? sheets : audit).reveal(index);
    setJump({ key, sheet: bar.sheet });
  };
  // Resolve the target after React has cleared that list's filter and
  // mounted the right page. Keyboard focus follows the visible result.
  React.useLayoutEffect(() => {
    if (!jump) return;
    const row = target.current;
    const toggle = jump.sheet ? row?.querySelector<HTMLButtonElement>("button") : null;
    (toggle ?? row)?.focus({ preventScroll: true });
    row?.scrollIntoView?.({ block: "start" });
    setJump(null);
  }, [jump]);
  return (
    <div className="memory-tab memory-dreams">
      {dreamRunsDenied && dreamsDenied ? null : (
        <DreamsTimeline
          sheets={dreamRunsDenied ? [] : dreamSheets}
          runs={dreamsDenied ? [] : dreams}
          now={now}
          multiRealm={multiRealm}
          withheld={dreamsWithheld || dreamRunsWithheld}
          onOpenRun={openRun}
        />
      )}
      <section className="memory-block" data-testid="memory-dream-runs" aria-labelledby="memory-dream-runs-head">
        <SectionHeader
          id="memory-dream-runs-head"
          label="Dream runs"
          count={!dreamRunsDenied && dreamSheets.length > 0 ? dreamSheets.length : null}
        />
        {dreamRunsDenied ? (
          <EmptyState inline kind="no-access" title="Dream runs: no access." />
        ) : dreamSheets.length === 0 && dreamRunsWithheld ? (
          <WithheldState testId="memory-dream-runs-withheld" />
        ) : dreamSheets.length === 0 ? (
          <EmptyState inline title="No dream run is recorded yet." body="Older runs may still appear in the audit log below." />
        ) : (
          <div className="record-pages" ref={sheets.section}>
            {sheets.filters}
            {!sheets.visible.length ? <EmptyState inline title="No matching dream runs." /> : null}
            <RowList>
              {sheets.visible.map(run => {
                const key = keyOf(run);
                return (
                  <div key={key} tabIndex={-1} ref={jump?.sheet && jump.key === key ? target : undefined}>
                    <DreamRunRow
                      run={run}
                      multiRealm={multiRealm}
                      expanded={expandedRuns[key] === true}
                      onToggle={() => setExpandedRuns(current => ({ ...current, [key]: !current[key] }))}
                    />
                  </div>
                );
              })}
            </RowList>
          </div>
        )}
      </section>
      <section className="memory-block" aria-labelledby="memory-audit-runs-head">
        <SectionHeader id="memory-audit-runs-head" label="Dream audit log" count={!dreamsDenied && dreams.length > 0 ? dreams.length : null} />
        {dreams.length === 0 && dreamsWithheld && !dreamsDenied ? (
          <WithheldState testId="memory-dreams-withheld" />
        ) : dreamsDenied || dreams.length === 0 ? (
          <EmptyState
            inline
            kind={dreamsDenied ? "no-access" : "empty"}
            title={dreamsDenied ? "Dream audit: no access." : "No dream runs recorded yet."}
          />
        ) : (
          <div className="record-pages" ref={audit.section}>
            {audit.filters}
            {!audit.visible.length ? <EmptyState inline title="No matching audit entries." /> : null}
            <RowList>
              {audit.visible.map(run => {
                const key = keyOf(run);
                return (
                  <div
                    key={key} tabIndex={-1} className="memory-dream-audit-entry"
                    ref={jump && !jump.sheet && jump.key === key ? target : undefined}
                  >
                    <AuditRunRow
                      run={run}
                      multiRealm={multiRealm}
                      partition={sheetPartitions.get(key)}
                      recordTitles={recordTitles}
                      onOpenRecord={onSelectRecord}
                    />
                  </div>
                );
              })}
            </RowList>
          </div>
        )}
      </section>
    </div>
  );
}

export { DAY_MS };
