import React from "react";
import {
  AgentName,
  Button,
  EmptyState,
  HeatStrip,
  KitGlyph,
  plural,
} from "../../../packages/console-components/src/panel-kit";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { PageControls, RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { createScheduleWeek, type ScheduleRunPlan } from "../lib/schedule-runs";
import { scheduleKey, type ConsoleSchedule } from "../lib/schedules";

const hours = Array.from({ length: 24 }, (_, i) => String(i).padStart(2, "0") + ":00");
const tick = (i: number) => i % 3 === 0 ? hours[i].slice(0, 2) : null;

/** Keep the chosen local hour through a resize, drawer visit or refresh.
 * A new day can move the same date to a different row. */
export const ScheduleWeek = React.memo(function ScheduleWeek({
  plans, now, nameOf, onOpen, selectedKey, filter,
}: {
  plans: readonly ScheduleRunPlan[];
  now: number;
  nameOf: (identity: string) => string;
  onOpen: (schedule: ConsoleSchedule) => void;
  selectedKey: string | null;
  filter: string;
}) {
  const project = React.useMemo(() => createScheduleWeek(now), [now]);
  const week = React.useMemo(() => {
    const { rows, at } = project(plans);
    const chart = rows.map(row => ({ key: String(row.start), label: row.label, values: row.hours }));
    const slots = rows.flatMap(row => row.hours.map((count, hour) => ({
      start: row.start, hour, count, label: `${row.label} · ${hours[hour]}`,
    })));
    const total = slots.reduce((sum, cell) => sum + cell.count, 0);
    const peak = slots.reduce((best, cell) => cell.count > best.count ? cell : best);
    return { chart, slots, peak, total, at, last: rows.at(-1)?.label };
  }, [plans, project]);

  const [picked, setPicked] = React.useState<{ start: number; hour: number; filter: string } | null>(null);
  const [position, setPosition] = React.useState({ page: 0, filter });
  const hourRef = React.useRef<HTMLElement>(null);
  const setPage = (page: number) => {
    setPosition({ page, filter });
    // While the controls are pinned, the start of the list can be several
    // jobs above the viewport. Keep the controls in place and reveal job one.
    const list = hourRef.current;
    const controls = list?.firstElementChild;
    if (list && controls && list.getBoundingClientRect().top + 1 < controls.getBoundingClientRect().top) {
      list.scrollIntoView?.({ block: "start", inline: "nearest" });
    }
  };
  const { peak, total } = week;
  // A new search should reveal a match even if we were looking at an empty hour.
  const slot = week.slots.find(cell => cell.start === picked?.start && cell.hour === picked.hour
    && (picked.filter === filter || cell.count > 0)) ?? peak;
  const matches = React.useMemo(() => week.at(slot.start, slot.hour), [week, slot]);
  const range = pageRange(matches.length, 8, position.filter === filter ? position.page : 0);
  if (!total) return (
    <div className="schedules__week" data-testid="schedules-week-view">
      <EmptyState inline illustration="timeline"
        title={plans.every(plan => plan.schedule.phase === "paused")
          ? "Paused schedules have no planned runs."
          : `Nothing runs from now through ${week.last}.`}
        testId="schedules-week-empty"
      />
    </div>
  );

  // The range control gives touch users a full-size alternative to a
  // narrow cell. Skip quiet hours unless the user picked one on the chart.
  const choices = week.slots.filter(cell => cell.count || cell === slot);
  const index = choices.indexOf(slot);
  const choose = (start: number, hour: number) => {
    setPicked({ start, hour, filter });
    setPage(0);
  };
  const jump = (index: number) => choose(choices[index].start, choices[index].hour);
  const summary = `${plural(total, "planned run")} from now through ${week.last}`;
  return (
    <div className="schedules__week" data-testid="schedules-week-view">
      <HeatStrip
        rows={week.chart}
        columns={hours}
        columnTick={tick}
        label={`${summary}, busiest ${peak.label} with ${plural(peak.count, "run")}. Use arrow keys and Enter to inspect an hour.`}
        cell={24}
        gap={3}
        rowLabelWidth={60}
        stretch
        selectedCell={{ key: String(slot.start), column: slot.hour }}
        onSelectCell={(row, hour) => choose(Number(row.key), hour)}
        formatCell={(row, column, value) => `${row.label} · ${hours[column]} · ${plural(value, "run")}`}
        testId="schedules-week"
      />
      <p className="schedules__caption">{summary}. Paused schedules are not counted.</p>
      <section ref={hourRef} className="schedules__hour" aria-label="Schedules by hour" data-testid="schedules-hour">
        <div className="schedules__hour-head">
          <PageControls label="scheduled hour" index={index} total={choices.length} onChange={jump}>
            <label>
              {slot.label}
              <KitGlyph name="chevron" />
              <select aria-label="Choose a scheduled hour" value={index} onChange={event => jump(Number(event.target.value))}>
                {choices.map((cell, index) => (
                  <option key={cell.start + ":" + cell.hour} value={index}>{cell.label} · {plural(cell.count, "run")}</option>
                ))}
              </select>
            </label>
          </PageControls>
          <span className="schedules__hour-count" role="status">{plural(slot.count, "run")}<span> · {plural(matches.length, "schedule")}</span></span>
          <Button size="sm" variant="ghost" className="schedules__peak"
            aria-disabled={slot === peak}
            onClick={() => { if (slot !== peak) { setPicked(null); setPage(0); } }}
          >
            Busiest hour
          </Button>
          <RangePager range={range} label="schedules in this hour" onChange={setPage} />
        </div>
        {matches.length === 0 ? (
          <p className="schedules__caption">No runs planned for this hour.</p>
        ) : matches.slice(range.start, range.end).map(({ plan: { schedule }, count }) => {
          const name = schedule.name || "Untitled schedule";
          const key = scheduleKey(schedule.identity, schedule.scheduleId);
          return (
            <button type="button" className="schedules__hour-job"
              key={key}
              data-testid={`schedules-hour-job:${schedule.scheduleId}`}
              aria-label={`Open ${name} for ${nameOf(schedule.identity)}, ${plural(count, "run")}`}
              aria-current={selectedKey === key || undefined}
              title={`${name} · ${nameOf(schedule.identity)}`}
              onFocus={event => {
                // In reverse tab order a job already inside the scrollport
                // can still be hidden behind its sticky controls.
                const job = event.currentTarget;
                const controls = hourRef.current?.firstElementChild;
                if (!controls || !job.matches(":focus-visible")) return;
                const gap = job.getBoundingClientRect().top - controls.getBoundingClientRect().bottom;
                if (gap < 0) job.closest(".cc-drawer-layout__main")?.scrollBy?.(0, Math.floor(gap));
              }}
              onClick={() => onOpen(schedule)}
            >
              <span className="schedules__hour-name"><NumberedName>{name}</NumberedName></span>
              <AgentName id={schedule.identity} avatar={18} />
              <span className="schedules__hour-runs">{plural(count, "run")}</span>
              <KitGlyph name="chevron" />
            </button>
          );
        })}
      </section>
    </div>
  );
});
