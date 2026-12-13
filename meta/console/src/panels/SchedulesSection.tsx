import React from "react";
import { useRecordPages } from "./record-pages";

import { AUTOMATIC, isConsoleMobNotLoaded, type ConsoleRequestBy } from "../../../packages/console-core/src/mob-door";
import {
  CONSOLE_SCHEDULE_COMMANDS,
  describeLatestTakeover,
  describeSchedulePause,
  describeSchedulePhase,
  describeScheduleSender,
  describeScheduleSenderHistory,
  describeScheduleTakeover,
  describeScheduleTrigger,
  emptyScheduleDraft,
  formatScheduleTime,
  parseConsoleScheduleList,
  scheduleCreateParams,
  scheduleDraftFromSchedule,
  scheduleErrorMessage,
  scheduleIsGone,
  scheduleResumeParams,
  scheduleTakeover,
  scheduleTakeoverConfirmLabel,
  scheduleTakeoverParams,
  scheduleUpdateParams,
  viewerTimeZone,
  type ConsoleSchedule,
  type ConsoleScheduleCommand,
  type ConsoleScheduleDraft,
  type ScheduleDraftIssue,
  type ConsoleScheduleEditing,
  type ConsoleScheduleIntervalUnit,
  type ConsoleScheduleTakeover,
  type ConsoleScheduleTimingKind,
} from "../lib/schedules";
import {
  SCHEDULE_RUN_WINDOW_MS,
  formatRunTime,
  nextPlannedRun,
  planScheduleRuns,
  scheduleRunBars,
  type ScheduleKind,
  type ScheduleRunPlan,
} from "../lib/schedule-runs";
import {
  ActivityBars,
  Button,
  Chip,
  Countdown,
  DotStrip,
  EmptyState,
  KitGlyph,
  LoadingState,
  Notice,
  plural,
  useAgentDirectory,
  type DotShape,
  type DotStripItem,
} from "../../../packages/console-components/src/panel-kit";

/** Keep the same button focused while a deletion is pending. A repeated
 * keystroke or click on Delete then keeps the schedule. */
export function ScheduleDelete({ id, name, confirming, onChange, onDelete, busy, inline = false }: {
  id: string;
  name: string;
  confirming: boolean;
  onChange: (confirming: boolean) => void;
  onDelete: () => void;
  busy: boolean;
  inline?: boolean;
}) {
  const prefix = inline ? "schedule-delete" : "schedules-delete";
  const toggle = React.useRef<HTMLButtonElement>(null);
  const escape = (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (!confirming || event.key !== "Escape" || event.nativeEvent.isComposing || busy) return;
    event.preventDefault();
    event.stopPropagation();
    toggle.current?.focus();
    onChange(false);
  };
  return (
    <>
      {confirming && (
        <Button
          size="sm" variant="danger" aria-label={`Confirm deleting ${name}`}
          data-testid={`${prefix}-confirm:${id}`} disabled={busy}
          onClick={onDelete} onKeyDown={escape}
        >
          Confirm delete
        </Button>
      )}
      <Button
        ref={toggle} size="sm" variant={inline && !confirming ? "danger" : "ghost"}
        className={!inline && !confirming ? "schedules__delete" : undefined}
        aria-label={confirming ? `Keep ${name}` : `Delete ${name}`}
        data-testid={`${prefix}${confirming ? "-cancel" : ""}:${id}`}
        disabled={busy} onKeyDown={escape}
        onClick={() => { toggle.current?.focus(); onChange(!confirming); }}
      >
        {confirming ? "Keep" : "Delete"}
      </Button>
    </>
  );
}

/// The least time between two list reads the pane's refreshes cause: the
/// list reads the whole schedule store, and the pane refreshes on activity.
const AUTO_REFRESH_INTERVAL_MS = 15_000;

const WEEKDAYS: Array<{ day: number; label: string }> = [
  { day: 1, label: "Mon" },
  { day: 2, label: "Tue" },
  { day: 3, label: "Wed" },
  { day: 4, label: "Thu" },
  { day: 5, label: "Fri" },
  { day: 6, label: "Sat" },
  { day: 0, label: "Sun" },
];

/** The mark of each schedule kind on a time strip (spec B10): once = a
 * filled square, a repeat = a tick, a calendar = a diamond. */
export const SCHEDULE_KIND_SHAPE: Record<ScheduleKind, DotShape> = {
  once: "square",
  interval: "tick",
  calendar: "diamond",
  unknown: "dot",
};

/** A form draft with one weekday toggled. */
export function toggleDraftWeekday(draft: ConsoleScheduleDraft, day: number): ConsoleScheduleDraft {
  const weekdays = draft.weekdays.includes(day)
    ? draft.weekdays.filter((entry) => entry !== day)
    : [...draft.weekdays, day];
  return { ...draft, weekdays };
}

export interface ScheduleFormProps {
  /** The agent the schedule sends to (its id names the form's test id). */
  identity: string;
  /** The agent's name for the hint; the id otherwise. */
  agentName?: string;
  /** The schedule being edited; null for a new one. */
  schedule: ConsoleSchedule | null;
  draft: ConsoleScheduleDraft;
  error: string | ScheduleDraftIssue | null;
  /** A write is running: the save button waits. */
  busy: boolean;
  /** This form's save is the running write. */
  saving: boolean;
  onChange: (patch: Partial<ConsoleScheduleDraft>) => void;
  onToggleWeekday: (day: number) => void;
  onSubmit: (event: React.FormEvent) => void;
  onCancel: () => void;
  formatTime?: (iso: string) => string;
  /** A form in agent details takes focus and handles its own Escape. */
  inline?: boolean;
  /** Fields before the message (the Schedules panel's agent choice). */
  lead?: React.ReactNode;
  /** A question for the viewer above the form's buttons (a takeover to confirm). */
  notice?: React.ReactNode;
  className?: string;
}

/**
 * The schedule form (create and edit): name, message, when (keep, once,
 * repeating, daily with weekdays and a time zone), the refusal of the form
 * itself, and Save or Cancel. Agent details shows it inline; the Schedules
 * panel shows it in its drawer.
 */
export function ScheduleForm({
  identity,
  agentName,
  schedule,
  draft,
  error,
  busy,
  saving,
  onChange: change,
  onToggleWeekday,
  onSubmit,
  onCancel,
  inline = false,
  formatTime = formatScheduleTime,
  lead,
  notice,
  className,
}: ScheduleFormProps): React.JSX.Element {
  const formRef = React.useRef<HTMLFormElement>(null);
  const errorId = React.useId();
  const issue = typeof error === "string" ? null : error;
  const localZone = React.useMemo(viewerTimeZone, []);
  React.useLayoutEffect(() => {
    if (!issue) return;
    const form = formRef.current;
    const field = form?.querySelector<HTMLElement>(`[name="${issue.field}"]`);
    // The drawer may have a pinned header. Reveal the label as well as
    // the input and its message, including on a second submit.
    field?.focus({ preventScroll: true });
    field?.closest("label")?.scrollIntoView?.({ block: "nearest" });
    form?.querySelector(".console-schedules__issue")?.scrollIntoView?.({ block: "nearest" });
  }, [issue]);

  function fieldProps(name: ScheduleDraftIssue["field"]) {
    return issue?.field === name
      ? { name, "aria-invalid": true, "aria-describedby": errorId }
      : { name };
  }

  function fieldError(name: ScheduleDraftIssue["field"]) {
    return issue?.field === name ? (
      <p className="console-schedules__issue" id={errorId} role="alert" data-testid="schedule-form-error">
        {issue.error}
      </p>
    ) : null;
  }

  return (
    <form
      ref={formRef}
      className={["console-schedules__form", className].filter(Boolean).join(" ")}
      data-testid={`schedule-form:${identity}`}
      aria-label={schedule ? "Edit schedule" : "New schedule"}
      aria-busy={saving || undefined}
      onSubmit={onSubmit}
      onKeyDown={inline ? event => {
        if (event.key !== "Escape" || event.defaultPrevented || event.nativeEvent.isComposing || saving) return;
        event.preventDefault();
        event.stopPropagation();
        onCancel();
      } : undefined}
    >
      <fieldset className="console-schedules__inputs" aria-label="Schedule details" disabled={saving}>
        {lead}
        <label className="console-schedules__field">
          Name (optional)
          <input
            className="cc-input"
            autoFocus={inline}
            data-testid="schedule-form-name"
            value={draft.name}
            onChange={(event) => change({ name: event.target.value })}
          />
        </label>
        <label className="console-schedules__field">
          Message
          <textarea
            className="cc-input"
            data-testid="schedule-form-content"
            {...fieldProps("content")}
            rows={3}
            value={draft.content}
            onChange={(event) => change({ content: event.target.value })}
          />
        </label>
        {fieldError("content")}
        <label className="console-schedules__field">
          When
          <span className="cc-select">
            <select
              className="cc-select__control"
              data-testid="schedule-form-timing"
              {...fieldProps("timing")}
              value={draft.timing}
              onChange={(event) => change({ timing: event.target.value as ConsoleScheduleTimingKind })}
            >
              {schedule ? (
                <option value="keep">{`Keep: ${describeScheduleTrigger(schedule.trigger, formatTime)}`}</option>
              ) : null}
              <option value="once">Once</option>
              <option value="interval">Repeating</option>
              <option value="daily">Daily</option>
            </select>
            <KitGlyph name="chevron" className="cc-select__chevron" />
          </span>
        </label>
        {fieldError("timing")}
        {draft.timing === "once" ? (
          <label className="console-schedules__field">
            At ({localZone})
            <input
              className="cc-input"
              type="datetime-local"
              data-testid="schedule-form-at"
              {...fieldProps("at")}
              value={draft.at}
              onChange={(event) => change({ at: event.target.value })}
            />
          </label>
        ) : null}
        {fieldError("at")}
        {draft.timing === "interval" ? (
          <>
            <div className="console-schedules__inline">
              <label className="console-schedules__field">
                Every
                <input
                  className="cc-input"
                  type="number"
                  min={1}
                  step={1}
                  data-testid="schedule-form-every"
                  {...fieldProps("every")}
                  value={draft.every}
                  onChange={(event) => change({ every: event.target.value })}
                />
              </label>
              <label className="console-schedules__field">
                Unit
                <span className="cc-select">
                  <select
                    className="cc-select__control"
                    data-testid="schedule-form-unit"
                    value={draft.unit}
                    onChange={(event) => change({ unit: event.target.value as ConsoleScheduleIntervalUnit })}
                  >
                    <option value="minutes">minutes</option>
                    <option value="hours">hours</option>
                    <option value="days">days</option>
                  </select>
                  <KitGlyph name="chevron" className="cc-select__chevron" />
                </span>
              </label>
            </div>
            {fieldError("every")}
            <label className="console-schedules__field">
              First send ({localZone}, optional)
              <span>Leave blank to start one interval from now.</span>
              <input
                className="cc-input"
                type="datetime-local"
                data-testid="schedule-form-start"
                {...fieldProps("start")}
                value={draft.start}
                onChange={(event) => change({ start: event.target.value })}
              />
            </label>
          </>
        ) : null}
        {fieldError("start")}
        {draft.timing === "daily" ? (
          <>
            <label className="console-schedules__field">
              At
              <input
                className="cc-input"
                type="time"
                data-testid="schedule-form-time"
                {...fieldProps("time")}
                value={draft.time}
                onChange={(event) => change({ time: event.target.value })}
              />
            </label>
            {fieldError("time")}
            <fieldset className="console-schedules__days">
              <legend>Days (every day if left blank)</legend>
              {WEEKDAYS.map(({ day, label }) => (
                <label key={day}>
                  <input
                    type="checkbox"
                    data-testid={`schedule-form-day:${day}`}
                    checked={draft.weekdays.includes(day)}
                    onChange={() => onToggleWeekday(day)}
                  />
                  {label}
                </label>
              ))}
            </fieldset>
            <label className="console-schedules__field">
              Time zone
              <input
                className="cc-input"
                data-testid="schedule-form-timezone"
                {...fieldProps("timezone")}
                value={draft.timezone}
                onChange={(event) => change({ timezone: event.target.value })}
              />
            </label>
          </>
        ) : null}
        {fieldError("timezone")}
      </fieldset>
      <p className="console-schedules__hint">
        Each send goes to {agentName || identity} as you, through the same checks as a message you send now.
      </p>
      {notice}
      {typeof error === "string" && error ? (
        <Notice tone="crit" role="alert" className="console-schedules__error" testId="schedule-form-error">
          {error}
        </Notice>
      ) : null}
      <div className="cc-btn-row console-schedules__actions">
        <button type="submit" className="cc-btn cc-btn--primary" data-testid="schedule-form-save" disabled={busy}>
          {saving ? "Saving..." : schedule ? "Save" : "Create schedule"}
        </button>
        <button
          type="button"
          className="cc-btn cc-btn--ghost"
          data-testid="schedule-form-cancel"
          onClick={onCancel}
        >
          {saving ? "Close" : "Cancel"}
        </button>
      </div>
    </form>
  );
}

/** A change the gateway held back because it would take a schedule over from
 * its sender, waiting for the viewer: the change as asked, and who the
 * schedule sends as now. */
export interface PendingScheduleTakeover {
  /** The agent the schedule belongs to. */
  identity: string;
  command: ConsoleScheduleCommand;
  params: Record<string, unknown>;
  /** The busy key of the change. */
  key: string;
  takeover: ConsoleScheduleTakeover;
}

export interface ScheduleTakeoverNoticeProps {
  pending: PendingScheduleTakeover;
  /** A write is running: the buttons wait. */
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  /** A sender that is an agent reads by its name. */
  agentName?: (sender: string) => string | undefined;
  testId: string;
  confirmTestId: string;
  cancelTestId: string;
}

/**
 * The question a takeover asks before a change makes the viewer a
 * schedule's sender in someone else's place: who it sends as now, and what
 * confirming does. Confirming repeats the change as a takeover; keeping the
 * sender changes nothing.
 */
export function ScheduleTakeoverNotice({
  pending,
  busy,
  onConfirm,
  onCancel,
  agentName,
  testId,
  confirmTestId,
  cancelTestId,
}: ScheduleTakeoverNoticeProps): React.JSX.Element {
  return (
    <Notice
      tone="warn"
      role="alert"
      className="console-schedules__takeover"
      testId={testId}
      action={
        <span className="cc-btn-row">
          <button
            type="button"
            className="cc-btn cc-btn--sm cc-btn--primary"
            data-testid={confirmTestId}
            disabled={busy}
            onClick={onConfirm}
          >
            {scheduleTakeoverConfirmLabel(pending.command)}
          </button>
          <button type="button" className="cc-btn cc-btn--sm cc-btn--ghost" data-testid={cancelTestId} onClick={onCancel}>
            Keep its sender
          </button>
        </span>
      }
    >
      {describeScheduleTakeover(pending.takeover, pending.command, agentName)}
    </Notice>
  );
}

/** The width of an element, followed as it resizes (a fallback until
 * measured). The ref is a callback, so an element that mounts later (a
 * view switched to) is measured too. */
export function useMeasuredWidth<T extends HTMLElement>(fallback: number): [(node: T | null) => void, number] {
  const [node, setNode] = React.useState<T | null>(null);
  const [width, setWidth] = React.useState(fallback);
  React.useEffect(() => {
    if (!node) return undefined;
    const measure = () => {
      const next = Math.round(node.getBoundingClientRect().width);
      if (next > 0) setWidth((current) => (current === next ? current : next));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [node]);
  return [setNode, width];
}

/** A schedule's planned runs as strip marks: shaped by kind, the next run
 * in the accent, a paused schedule's runs faint. */
export function scheduleStripItems(plans: readonly ScheduleRunPlan[]): DotStripItem[] {
  const items: DotStripItem[] = [];
  for (const plan of plans) {
    const name = plan.schedule.name || "Untitled schedule";
    const paused = plan.schedule.phase !== "active";
    plan.runs.forEach((run, index) => {
      items.push({
        id: `${plan.schedule.scheduleId}:${index}`,
        t: run,
        shape: paused ? "hollow" : SCHEDULE_KIND_SHAPE[plan.kind],
        live: !paused && plan.next === run,
        faint: paused,
        label: `${name} · ${formatRunTime(run, plan.schedule)}${paused ? " (paused)" : ""}`,
      });
    });
  }
  return items;
}

/** Draw distinct runs when they fit. Crowded schedules need the actual
 * volume per time window, including runs beyond the individual mark cap. */
function forecast(plans: readonly ScheduleRunPlan[], now: number, width: number) {
  const capacity = Math.max(1, Math.floor(width / 7));
  const times: number[] = [];
  let dense = false;
  for (const plan of plans) {
    if (plan.truncated || times.length + plan.runs.length > capacity) {
      dense = true;
      break;
    }
    times.push(...plan.runs);
  }
  if (!dense) {
    times.sort((a, b) => a - b);
    const spacing = SCHEDULE_RUN_WINDOW_MS / capacity;
    dense = times.some((t, i) => i > 0 && t - times[i - 1] < spacing);
  }
  if (dense) {
    const bars = scheduleRunBars(plans, now);
    return { bars, total: bars.reduce((sum, value) => sum + value, 0) };
  }
  const marks = scheduleStripItems(plans);
  return { marks, total: marks.filter(mark => !mark.faint).length };
}

function scheduleWords(schedule: ConsoleSchedule) {
  return [schedule.name || "Untitled schedule", schedule.scheduleId,
    schedule.content, describeSchedulePhase(schedule.phase)].join(" ");
}

export interface SchedulesSectionProps {
  /** The agent whose schedules the section lists. */
  identity: string;
  /** Whether the viewer may change them, and why not. */
  editing: ConsoleScheduleEditing;
  /**
   * Runs one schedule command for `identity`; rejects with the console's
   * typed error. `by` is passed for the section's own reads (when it opens,
   * when the pane refreshes): the console does not make those for an agent
   * whose mob is not loaded. A person's act passes nothing.
   */
  run: (command: ConsoleScheduleCommand, params: Record<string, unknown>, by?: ConsoleRequestBy) => Promise<unknown>;
  /**
   * A value that changes whenever the pane refreshes: the list is read
   * again, at most once every 15 seconds.
   */
  refreshToken?: unknown;
  now?: () => Date;
  timezone?: string;
  formatTime?: (iso: string) => string;
  /** The agent's team is unavailable (not asleep): the note for schedules
   * that were not read says that. */
  teamUnavailable?: boolean;
  /** Whether the agent's team is listed as not loaded. When it is loaded
   * again, schedules that were not read are read. */
  teamNotLoaded?: boolean;
}

interface ScheduleFormState {
  /** The schedule being edited; null for a new one. */
  schedule: ConsoleSchedule | null;
  draft: ConsoleScheduleDraft;
  error: ScheduleDraftIssue | null;
}

/**
 * The schedules of one agent in its details pane: deferred messages the
 * console sends to the agent as the viewer who defined them. A viewer who
 * may change them creates, edits, pauses, resumes and deletes them here;
 * anyone else sees the list read-only. The gateway judges every change.
 * Above the list, the next run and a strip of the next seven days.
 */
export function SchedulesSection(props: SchedulesSectionProps): React.JSX.Element {
  // A reused details pane must not carry a pending edit to a new owner.
  return <AgentSchedules key={props.identity} {...props} />;
}

function AgentSchedules({
  identity,
  editing,
  run,
  refreshToken,
  now = () => new Date(),
  timezone,
  formatTime = formatScheduleTime,
  teamUnavailable = false,
  teamNotLoaded = false,
}: SchedulesSectionProps): React.JSX.Element {
  const [schedules, setSchedules] = React.useState<ConsoleSchedule[]>([]);
  const [status, setStatus] = React.useState<"loading" | "ready" | "failed">("loading");
  const [loadError, setLoadError] = React.useState<string | null>(null);
  // The section's own read was not made: the agent's mob is not loaded.
  const [notLoaded, setNotLoaded] = React.useState(false);
  const [actionError, setActionError] = React.useState<string | null>(null);
  const [busy, setBusy] = React.useState<string | ScheduleFormState | null>(null);
  // A sender that is an agent reads by its display name, a console identity
  // in words; other senders (the console's own principals) read as they are.
  const directory = useAgentDirectory();
  const senderLabel = (sender: string) => directory.lookup(sender)?.label;
  const [confirmingDelete, setConfirmingDelete] = React.useState<string | null>(null);
  const [form, setForm] = React.useState<ScheduleFormState | null>(null);
  const activeForm = React.useRef(form);
  React.useLayoutEffect(() => { activeForm.current = form; }, [form]);
  // A change held back until the viewer confirms taking the schedule over.
  const [takeover, setTakeover] = React.useState<PendingScheduleTakeover | null>(null);
  const [stripRef, stripWidth] = useMeasuredWidth<HTMLDivElement>(480);
  const pages = useRecordPages(schedules, scheduleWords, { size: 12, label: "schedules", testId: "agent-schedules-search" });
  React.useEffect(() => { setConfirmingDelete(null); }, [pages.range.index, pages.matches]);
  const opener = React.useRef<HTMLButtonElement | null>(null);
  const create = React.useRef<HTMLButtonElement>(null);
  React.useLayoutEffect(() => {
    if (form || !opener.current) return;
    const target = opener.current.isConnected ? opener.current : create.current;
    opener.current = null;
    target?.focus();
  }, [form]);
  const runRef = React.useRef(run);
  runRef.current = run;
  const nowRef = React.useRef(now);
  nowRef.current = now;
  const alive = React.useRef(true);
  const loadSeq = React.useRef(0);
  const lastLoadAt = React.useRef<number | null>(null);
  React.useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const load = React.useCallback(async (by?: ConsoleRequestBy) => {
    const seq = ++loadSeq.current;
    lastLoadAt.current = nowRef.current().getTime();
    try {
      const result = await runRef.current(CONSOLE_SCHEDULE_COMMANDS.list, {}, by);
      if (!alive.current || seq !== loadSeq.current) return;
      setSchedules(parseConsoleScheduleList(result));
      setStatus("ready");
      setLoadError(null);
      setNotLoaded(false);
    } catch (error) {
      if (!alive.current || seq !== loadSeq.current) return;
      // The section's own read was held back: the agent's mob is asleep.
      // Nothing was asked, and nothing failed; a person's Refresh reads.
      if (isConsoleMobNotLoaded(error)) {
        setSchedules([]);
        setStatus("ready");
        setLoadError(null);
        setNotLoaded(true);
        return;
      }
      setNotLoaded(false);
      // A list that cannot be read now is not shown as it was: the viewer
      // may have lost sight of the agent.
      setSchedules([]);
      setStatus("failed");
      setLoadError(scheduleErrorMessage(error, CONSOLE_SCHEDULE_COMMANDS.list));
    }
  }, []);

  // The section's own reads: when it opens, and when the pane refreshes.
  React.useEffect(() => {
    void load(AUTOMATIC);
  }, [identity, load]);

  React.useEffect(() => {
    const last = lastLoadAt.current;
    if (last !== null && nowRef.current().getTime() - last < AUTO_REFRESH_INTERVAL_MS) return;
    void load(AUTOMATIC);
  }, [refreshToken, load]);

  // The section's read was held back because the agent's team was not
  // loaded: once the console lists the team as loaded, the schedules are
  // read, without waiting for the pane's next refresh.
  const notLoadedRef = React.useRef(notLoaded);
  notLoadedRef.current = notLoaded;
  React.useEffect(() => {
    if (!teamNotLoaded && notLoadedRef.current) void load(AUTOMATIC);
  }, [teamNotLoaded, load]);

  React.useEffect(() => {
    if (!editing.canChange) {
      setForm(null);
      setConfirmingDelete(null);
      setTakeover(null);
    }
  }, [editing.canChange]);

  // The planned runs of the next seven days, from the list as read.
  const nowMs = now().getTime();
  const nowMinute = Math.floor(nowMs / 60_000) * 60_000;
  const plans = React.useMemo(
    () => schedules.map((schedule) => planScheduleRuns(schedule, nowMinute, SCHEDULE_RUN_WINDOW_MS)),
    [schedules, nowMinute],
  );
  const next = nextPlannedRun(plans);
  const strip = React.useMemo(() => forecast(plans, nowMinute, stripWidth), [plans, nowMinute, stripWidth]);
  const planned = plural(strip.total, "planned run");
  const stripLabel = `Next 7 days, ${planned}`;

  async function write(
    command: ConsoleScheduleCommand,
    params: Record<string, unknown>,
    key: string,
  ): Promise<boolean> {
    setBusy(key === "form" && form ? form : key);
    setActionError(null);
    setTakeover(null);
    let done = false;
    try {
      await runRef.current(command, params);
      done = true;
    } catch (error) {
      if (alive.current) {
        const stale = key === "form" && activeForm.current !== form;
        const asked = scheduleTakeover(error);
        if (asked) {
          // No write occurred. Enable the prompt immediately, without
          // waiting for a refresh. Confirmation retains the original revision.
          if (!stale) setTakeover({ identity, command, params, key, takeover: asked });
          setBusy(null);
          return false;
        }
        if (!stale || !activeForm.current) setActionError(scheduleErrorMessage(error, command));
        if (scheduleIsGone(error)) {
          setForm(current => current === form && current?.schedule?.scheduleId === params.schedule_id ? null : current);
          setConfirmingDelete(null);
        }
      }
    }
    if (alive.current) await load();
    if (alive.current) setBusy(null);
    return done;
  }

  /** Repeat the held-back change as a takeover; an edit's form closes once
   * it is saved. */
  function confirmTakeover() {
    if (!takeover || busy) return;
    const { command, params, key } = takeover;
    void write(command, scheduleTakeoverParams(params), key).then((done) => {
      if (done && alive.current && command === CONSOLE_SCHEDULE_COMMANDS.update) {
        setForm(current => current === form ? null : current);
      }
    });
  }

  function openNew(event: React.MouseEvent<HTMLButtonElement>) {
    opener.current = event.currentTarget;
    setActionError(null);
    setConfirmingDelete(null);
    setTakeover(null);
    setForm({ schedule: null, draft: emptyScheduleDraft(now(), timezone ?? viewerTimeZone()), error: null });
  }

  function openEdit(schedule: ConsoleSchedule, button: HTMLButtonElement) {
    opener.current = button;
    setActionError(null);
    setConfirmingDelete(null);
    setTakeover(null);
    setForm({
      schedule,
      draft: scheduleDraftFromSchedule(schedule, now(), timezone ?? viewerTimeZone()),
      error: null,
    });
  }

  // A takeover confirms the change as it was asked: editing the form again
  // drops the question, and the next save asks again if it has to.
  function change(patch: Partial<ConsoleScheduleDraft>) {
    setTakeover((current) => (current?.command === CONSOLE_SCHEDULE_COMMANDS.update ? null : current));
    setForm((current) => (current ? { ...current, draft: { ...current.draft, ...patch }, error: null } : current));
  }

  function toggleWeekday(day: number) {
    setTakeover((current) => (current?.command === CONSOLE_SCHEDULE_COMMANDS.update ? null : current));
    setForm((current) => (current ? { ...current, draft: toggleDraftWeekday(current.draft, day), error: null } : current));
  }

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!form || busy) return;
    const request = form.schedule
      ? scheduleUpdateParams(form.schedule, form.draft, now())
      : scheduleCreateParams(form.draft, now());
    if ("error" in request) {
      setForm({ ...form, error: request });
      return;
    }
    const command = form.schedule ? CONSOLE_SCHEDULE_COMMANDS.update : CONSOLE_SCHEDULE_COMMANDS.create;
    void write(command, request.params, "form").then((done) => {
      if (done && alive.current) setForm(current => current === form ? null : current);
    });
  }

  function runAction(schedule: ConsoleSchedule, command: ConsoleScheduleCommand) {
    if (busy) return;
    const params = command === CONSOLE_SCHEDULE_COMMANDS.resume
      ? scheduleResumeParams(schedule)
      : { schedule_id: schedule.scheduleId };
    void write(command, params, `${schedule.scheduleId}:${command}`).then((done) => {
      if (done && alive.current && command === CONSOLE_SCHEDULE_COMMANDS.delete) {
        setConfirmingDelete(null);
        setForm((current) => (current?.schedule?.scheduleId === schedule.scheduleId ? null : current));
      }
    });
  }

  const headingId = `schedules-heading:${identity}`;
  const agentName = directory.lookup(identity)?.label;
  // An edit's takeover question sits in its form; a resume's above the list.
  const takeoverInForm = Boolean(form && editing.canChange && takeover?.command === CONSOLE_SCHEDULE_COMMANDS.update);
  const takeoverNotice = takeover ? (
    <ScheduleTakeoverNotice
      pending={takeover}
      busy={busy !== null}
      onConfirm={confirmTakeover}
      onCancel={() => setTakeover(null)}
      agentName={senderLabel}
      testId={`schedules-takeover:${identity}`}
      confirmTestId={`schedules-takeover-confirm:${identity}`}
      cancelTestId={`schedules-takeover-cancel:${identity}`}
    />
  ) : null;
  return (
    <section
      className="console-schedules"
      aria-labelledby={headingId}
      data-testid={`schedules:${identity}`}
    >
      <div className="cc-section-head console-schedules__head">
        <h3 id={headingId} className="cc-section-head__label">Schedules</h3>
        <div className="cc-section-head__action">
          <button
            type="button"
            className="cc-btn cc-btn--sm cc-btn--ghost"
            data-testid={`schedules-refresh:${identity}`}
            onClick={() => void load()}
          >
            Refresh
          </button>
          {editing.canChange && !form ? (
            <button
              type="button"
              className="cc-btn cc-btn--sm"
              data-testid={`schedules-new:${identity}`}
              ref={create}
              disabled={busy !== null}
              onClick={openNew}
            >
              New schedule
            </button>
          ) : null}
        </div>
      </div>
      {editing.note ? (
        <p className="console-schedules__note" data-testid={`schedules-note:${identity}`}>
          {editing.note}
        </p>
      ) : null}
      {loadError ? (
        <Notice tone="crit" role="alert" className="console-schedules__error" testId={`schedules-load-error:${identity}`}>
          {loadError}
        </Notice>
      ) : null}
      {notLoaded ? (
        <p className="console-schedules__note" data-testid={`schedules-not-loaded:${identity}`}>
          {teamUnavailable
            ? "This agent's team is unavailable, so its schedules were not read."
            : "This agent's team is asleep, so its schedules were not read. Refresh reads them and wakes the team."}
        </p>
      ) : null}
      {actionError ? (
        <Notice tone="crit" role="alert" className="console-schedules__error" testId={`schedules-error:${identity}`}>
          {actionError}
        </Notice>
      ) : null}
      {takeover && !takeoverInForm ? takeoverNotice : null}
      {schedules.length > 0 ? (
        <div className="console-schedules__glance" ref={stripRef}>
          <p className="console-schedules__next" data-testid={`schedules-next:${identity}`}>
            {next ? (
              <>
                <span className="console-schedules__next-label">Next</span>
                <span className="console-schedules__next-name">{next.plan.schedule.name || "Untitled schedule"}</span>
                <Countdown to={next.at} now={nowMs} />
              </>
            ) : (
              <span className="console-schedules__next-label">No run planned</span>
            )}
          </p>
          <div className="console-schedules__strip">
            <span className="console-schedules__strip-label" aria-hidden="true">
              Next 7 days · {planned}
            </span>
            {strip.bars ? (
              <ActivityBars
                values={strip.bars}
                span={SCHEDULE_RUN_WINDOW_MS}
                end={nowMinute + SCHEDULE_RUN_WINDOW_MS}
                width={stripWidth} height={48}
                label={stripLabel} upcoming unit="runs"
                testId={`schedules-strip:${identity}`}
              />
            ) : (
              <DotStrip
                items={strip.marks}
                start={nowMinute}
                end={nowMinute + SCHEDULE_RUN_WINDOW_MS}
                width={stripWidth}
                height={18}
                axis
                label={stripLabel}
                testIdPrefix={`schedule-run:${identity}`}
                testId={`schedules-strip:${identity}`}
              />
            )}
          </div>
        </div>
      ) : null}
      {form && editing.canChange ? (
        <ScheduleForm
          key={form.schedule?.scheduleId ?? null}
          inline identity={identity}
          agentName={agentName}
          schedule={form.schedule}
          draft={form.draft}
          error={form.error}
          busy={busy !== null}
          saving={busy === form}
          onChange={change}
          onToggleWeekday={toggleWeekday}
          onSubmit={submit}
          onCancel={() => {
            setForm(null);
            setTakeover((current) => (current?.command === CONSOLE_SCHEDULE_COMMANDS.update ? null : current));
          }}
          formatTime={formatTime}
          notice={takeoverInForm ? takeoverNotice : null}
        />
      ) : null}
      {status === "loading" && schedules.length === 0 ? <LoadingState label="Loading schedules" rows={2} /> : null}
      {status === "ready" && schedules.length === 0 && !notLoaded ? (
        <EmptyState inline title="No schedules for this agent." testId={`schedules-empty:${identity}`} />
      ) : null}
      {schedules.length > 0 ? (
        <div className="record-pages" ref={pages.section}>
          {pages.filters}
          {pages.visible.length ? (
            <ul className="console-schedules__list">
              {pages.visible.map(renderSchedule)}
            </ul>
          ) : <EmptyState inline kind="filtered" title="No matching schedules" />}
        </div>
      ) : null}
    </section>
  );

  function renderSchedule(schedule: ConsoleSchedule) {
    const id = schedule.scheduleId;
    const label = schedule.name || "Untitled schedule";
    const working = busy !== null;
    const pauseReason = describeSchedulePause(schedule);
    return (
      <li key={id} className="console-schedules__item" data-testid={`schedule:${id}`} data-phase={schedule.phase}>
        <div className="console-schedules__row">
          <strong>{label}</strong>
          <Chip
            className="console-schedules__phase"
            tone={schedule.phase === "active" ? "ok" : schedule.phase === "paused" ? "warn" : "neutral"}
            mark
            testId={`schedule-phase:${id}`}
          >
            {describeSchedulePhase(schedule.phase)}
          </Chip>
        </div>
        {pauseReason ? (
          <p className="console-schedules__meta" data-testid={`schedule-pause-reason:${id}`}>
            {pauseReason}
          </p>
        ) : null}
        <p className="console-schedules__content">{schedule.content}</p>
        <p className="console-schedules__meta" data-testid={`schedule-when:${id}`}>
          {describeScheduleTrigger(schedule.trigger, formatTime)}
        </p>
        {schedule.phase === "active" ? (
          <p className="console-schedules__meta" data-testid={`schedule-next:${id}`}>
            {schedule.nextDueAt ? `Next: ${formatTime(schedule.nextDueAt)}` : "Next: none planned"}
          </p>
        ) : null}
        {schedule.senderHidden ? null : (
          <p
            className="console-schedules__meta"
            data-testid={`schedule-sender:${id}`}
            title={schedule.sender || undefined}
          >
            {`Sends as ${describeScheduleSender(schedule.sender, senderLabel)}`}
          </p>
        )}
        {schedule.senderHistory.length > 0 ? (
          <p
            className="console-schedules__meta"
            data-testid={`schedule-sender-history:${id}`}
            title={describeScheduleSenderHistory(schedule.senderHistory, senderLabel, formatTime)}
          >
            {describeLatestTakeover(schedule.senderHistory, senderLabel, formatTime)}
          </p>
        ) : null}
        {editing.canChange ? (
          <div className="cc-btn-row console-schedules__actions">
            <button
              type="button"
              className="cc-btn cc-btn--sm"
              aria-label={`Edit ${label}`}
              data-testid={`schedule-edit:${id}`}
              disabled={working}
              onClick={event => openEdit(schedule, event.currentTarget)}
            >
              Edit
            </button>
            {schedule.phase === "active" ? (
              <button
                type="button"
                className="cc-btn cc-btn--sm"
                aria-label={`Pause ${label}`}
                data-testid={`schedule-pause:${id}`}
                disabled={working}
                onClick={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.pause)}
              >
                Pause
              </button>
            ) : null}
            {schedule.phase === "paused" ? (
              <button
                type="button"
                className="cc-btn cc-btn--sm"
                aria-label={`Resume ${label}`}
                title="Resuming makes you its sender"
                data-testid={`schedule-resume:${id}`}
                disabled={working}
                onClick={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.resume)}
              >
                Resume
              </button>
            ) : null}
            <ScheduleDelete
              inline id={id} name={label} busy={working} confirming={confirmingDelete === id}
              onChange={confirming => setConfirmingDelete(confirming ? id : null)}
              onDelete={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.delete)}
            />
          </div>
        ) : null}
      </li>
    );
  }
}
