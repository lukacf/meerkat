import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import React from "react";

import { AUTOMATIC, type ConsoleRequestBy } from "../../../packages/console-core/src/mob-door";
import type { ConsoleAgent } from "../types";
import { agentDisplayTitle } from "../lib/agents";
import { isAgentRetired } from "../lib/agent-status";
import {
  CONSOLE_SCHEDULE_COMMANDS,
  consoleScheduleEditing,
  describeFormerSender,
  describeSchedulePause,
  describeSchedulePhase,
  describeScheduleSender,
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
  scheduleTakeoverParams,
  scheduleUpdateParams,
  viewerTimeZone,
  type ConsoleSchedule,
  type ConsoleScheduleCommand,
  type ConsoleScheduleDraft,
  type ScheduleDraftIssue,
  type ConsoleScheduleEditing,
  type ConsoleScheduleOffer,
} from "../lib/schedules";
import {
  SCHEDULE_RUN_WINDOW_MS,
  countRuns,
  countRunsBetween,
  formatRunTime,
  nextPlannedRun,
  planScheduleRuns,
  createScheduleWeek,
  scheduleKindWords,
  shortIntervalWords,
  type ScheduleKind,
  type ScheduleRunPlan,
} from "../lib/schedule-runs";
import {
  ScheduleDelete,
  ScheduleForm,
  ScheduleTakeoverNotice,
  toggleDraftWeekday,
  useMeasuredWidth,
  type PendingScheduleTakeover,
} from "./SchedulesSection";
import { filterWords } from "./record-pages";
import { RangePager, groupedPageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import {
  Agenda,
  type AgendaBand,
  type AgendaRow,
  type AgendaRun,
  type AgendaShape,
} from "../../../packages/console-components/src/viz/charts/agenda";
import {
  AgentName,
  Button,
  Count,
  Countdown,
  DetailDrawer,
  DrawerLayout,
  DrawerSection,
  EmptyState,
  EntityRow,
  FigureTile,
  FilterBar,
  GlanceStrip,
  HeatStrip,
  IconButton,
  KitGlyph,
  LoadingState,
  Notice,
  PanelHeader,
  PanelShell,
  SegmentedControl,
  StatusPill,
  StatusRow,
  agentDisplayName,
  formatCountdown,
  plural,
  standardPanelMenu,
  useAgentDirectory,
  useNow,
  usePanelDensity,
  usePanelPreference,
  useShowTechnicalIds,
  type AgentDirectory,
  type SummaryFact,
} from "../../../packages/console-components/src/panel-kit";

/** A list read is fresh for this long: refreshes inside it read nothing. */
const LIST_CACHE_MS = 15_000;
/** At most this many agents' lists are read at once. */
const LIST_CONCURRENCY = 4;

/** One queue per pane, including requests added while a refresh is
 * already under way. A write only needs to wait for its own agent. */
function scheduleReadPool() {
  let active = 0;
  const waiting: Array<() => void> = [];
  return (read: () => Promise<void>, priority: boolean) => new Promise<void>((resolve, reject) => {
    const start = () => {
      active += 1;
      void read().then(resolve, reject).finally(() => {
        active -= 1;
        waiting.shift()?.();
      });
    };
    if (active < LIST_CONCURRENCY) start();
    else if (priority) waiting.unshift(start);
    else waiting.push(start);
  });
}
const DAY_MS = 24 * 3_600_000;
/** A repeat with more runs than this in the agenda's window is drawn as a band. */
const BAND_THRESHOLD = 32;

function scheduleKey(identity: string, scheduleId: string): string {
  return JSON.stringify([identity, scheduleId]);
}

export type SchedulesView = "agenda" | "week" | "list";
type AgendaRange = "day" | "week";
type PhaseFilter = "all" | "active" | "paused";

const SCHEDULE_PAGE_SIZE = 24;

type Group = { identity: string; plans: ScheduleRunPlan[]; offset: number; total: number };
type SchedulePage = { start: number; end: number; groups: Group[] };

/** Keep an agent's schedules together when possible. A single busy
 * agent can itself fill many pages, so bound schedules, not just agents. */
function schedulePages(plans: readonly ScheduleRunPlan[], nameOf: (identity: string) => string, view: SchedulesView) {
  const groups = new Map<string, ScheduleRunPlan[]>();
  const first = new Map<string, number>();
  for (const plan of plans) {
    const id = plan.schedule.identity;
    const entries = groups.get(id);
    if (entries) entries.push(plan);
    else groups.set(id, [plan]);
    first.set(id, Math.min(first.get(id) ?? Infinity, plan.next ?? Infinity));
  }
  const byName = (a: string, b: string) => compareDisplayNames(nameOf(a), nameOf(b));
  const sorted = [...groups].sort(([a], [b]) =>
    (view === "agenda" && first.get(a)! - first.get(b)!) || byName(a, b));
  const pages: SchedulePage[] = [];
  let end = 0;
  for (const [id, entries] of sorted) {
    for (let at = 0; at < entries.length; at += SCHEDULE_PAGE_SIZE) {
      const shown = entries.slice(at, at + SCHEDULE_PAGE_SIZE);
      let page = pages[pages.length - 1];
      if (!page || page.end - page.start + shown.length > SCHEDULE_PAGE_SIZE) {
        page = { start: end, end, groups: [] };
        pages.push(page);
      }
      page.groups.push({ identity: id, plans: shown, offset: at, total: entries.length });
      end += shown.length;
      page.end = end;
    }
  }
  return pages;
}

const VIEWS: readonly SchedulesView[] = ["agenda", "week", "list"];
const RANGES: readonly AgendaRange[] = ["day", "week"];

export interface SchedulesPanelProps {
  /** The agents the viewer sees (the sidebar's agents); retired ones are skipped. */
  agents: ConsoleAgent[];
  /** What the gateway offers: without the list, Schedules is not set up. */
  offer: ConsoleScheduleOffer;
  readOnly: boolean;
  accessEnforcing: boolean;
  /**
   * Runs one schedule command for an agent; rejects with the console's typed
   * error. `by` is passed for the panel's own reads of each agent's list:
   * the console does not make those for an agent whose mob is not loaded.
   */
  run: (identity: string, command: ConsoleScheduleCommand, params: Record<string, unknown>, by?: ConsoleRequestBy) => Promise<unknown>;
  /** Changes when the pane refreshes: stale lists are read again. */
  refreshToken?: unknown;
  now?: () => Date;
  timezone?: string;
  formatTime?: (iso: string) => string;
  /** The view shown until the viewer picks one (Agenda by default). */
  defaultView?: SchedulesView;
  /** Opens the New schedule form once the lists are read; a string picks
   * the agent (a link to "schedule a message for this agent"). */
  openNew?: boolean | string;
  /** The agent directory to read the names inside one agent's schedules
   * with (who a schedule sends as): a host with agents of several teams
   * reads such a name as an agent of the schedule's own agent's team.
   * Absent, the panel's directory serves every agent. */
  directoryFor?: (identity: string) => AgentDirectory;
}

/** One agent's list as the panel last read it. */
interface AgentSchedules {
  status: "ready" | "refused" | "failed";
  schedules: ConsoleSchedule[];
  error: string | null;
  /** When the list was last read (ms), or tried. */
  at: number;
  /** When it was last read successfully. */
  okAt: number | null;
}

type Drawer =
  | { kind: "detail"; identity: string; scheduleId: string; mark?: string }
  | { kind: "form"; identity: string; schedule: ConsoleSchedule | null; draft: ConsoleScheduleDraft; error: string | ScheduleDraftIssue | null };

function rpcKind(error: unknown): string | null {
  const rpc = (error as { rpcError?: { data?: { kind?: unknown } } } | null)?.rpcError;
  return typeof rpc?.data?.kind === "string" ? rpc.data.kind : null;
}

/** A list the viewer may not read is a refusal, not a failure. */
function isRefusal(error: unknown): boolean {
  const kind = rpcKind(error);
  return kind === "access_denied" || kind === "unknown_identity";
}

const AGENDA_SHAPE: Record<ScheduleKind, AgendaShape> = {
  once: "square",
  interval: "tick",
  calendar: "diamond",
  unknown: "square",
};

/** The kind's mark beside a schedule's name (the agenda's shapes). */
function ScheduleKindMark({ kind, paused }: { kind: ScheduleKind; paused?: boolean }) {
  const shape = AGENDA_SHAPE[kind];
  return (
    <svg className="schedules__kind" width={12} height={12} viewBox="0 0 12 12" aria-hidden="true" focusable="false">
      {shape === "tick" ? (
        <rect className="cc-dots__mark cc-agenda__mark" data-paused={paused ? "true" : undefined} data-shape="tick" x={5.25} y={1} width={1.5} height={10} />
      ) : shape === "diamond" ? (
        <path className="cc-dots__mark cc-agenda__mark" data-paused={paused ? "true" : undefined} data-shape="diamond" d="M6 1 L11 6 L6 11 L1 6 Z" />
      ) : (
        <rect className="cc-dots__mark cc-agenda__mark" data-paused={paused ? "true" : undefined} data-shape="square" x={2} y={2} width={8} height={8} />
      )}
    </svg>
  );
}

/** The agenda's legend: what each mark means. */
function AgendaLegend() {
  const item = (mark: React.ReactNode, words: string) => (
    <span className="schedules__legend-item">
      {mark}
      {words}
    </span>
  );
  return (
    <div className="schedules__legend" aria-hidden="true" data-testid="schedules-legend">
      {item(<ScheduleKindMark kind="once" />, "Once")}
      {item(<ScheduleKindMark kind="interval" />, "Repeating")}
      {item(<ScheduleKindMark kind="calendar" />, "Calendar")}
      {item(
        <svg className="schedules__kind" width={12} height={12} viewBox="0 0 12 12" focusable="false">
          <rect className="cc-dots__mark is-live" data-shape="square" x={2} y={2} width={8} height={8} />
        </svg>,
        "Next run",
      )}
      {item(<ScheduleKindMark kind="calendar" paused />, "Paused")}
    </div>
  );
}

/**
 * Schedules (spec B10): what runs automatically, and when. It reads every
 * visible agent's schedules (four agents at a time, each list fresh for 15
 * seconds; an agent whose list the viewer may not read is counted, not an
 * error), plans their runs in the browser, and shows them as an agenda by
 * agent on a time axis, a week of runs per hour, or a list grouped by agent
 * with the actions the viewer may take. The form opens in the drawer.
 */
export function SchedulesPanel({
  agents,
  offer,
  readOnly,
  accessEnforcing,
  run,
  refreshToken,
  now,
  timezone,
  formatTime = formatScheduleTime,
  defaultView = "agenda",
  openNew: openNewOnLoad,
  directoryFor,
}: SchedulesPanelProps): React.JSX.Element {
  const directory = useAgentDirectory();
  /** The name of who a schedule of `identity` sends as, when it is an agent. */
  const senderLabelOf = (identity: string) => (raw: string): string | undefined =>
    (directoryFor?.(identity) ?? directory).lookup(raw)?.label;
  const sharedNow = useNow();
  const nowMs = now ? now().getTime() : sharedNow;
  const nowMinute = Math.floor(nowMs / 60_000) * 60_000;
  const [view, setView] = usePanelPreference<SchedulesView>("meta-console-schedules-view", defaultView, VIEWS);
  const [range, setRange] = usePanelPreference<AgendaRange>("meta-console-schedules-range", "day", RANGES);
  const [density, setDensity] = usePanelDensity("schedules");
  const [showIds, setShowIds] = useShowTechnicalIds("schedules");
  const [entries, setEntries] = React.useState<Record<string, AgentSchedules>>({});
  const [inFlight, setInFlight] = React.useState(0);
  const [drawer, setDrawer] = React.useState<Drawer | null>(null);
  // A new draft can open before a previous save settles, even for the
  // same schedule. Its immutable drawer object identifies the submission.
  const activeDrawer = React.useRef(drawer);
  React.useLayoutEffect(() => { activeDrawer.current = drawer; }, [drawer]);
  const [busy, setBusy] = React.useState<string | Drawer | null>(null);
  const [actionError, setActionError] = React.useState<string | null>(null);
  // A change held back until the viewer confirms taking the schedule over.
  const [takeover, setTakeover] = React.useState<PendingScheduleTakeover | null>(null);
  const [confirmingDelete, setConfirmingDelete] = React.useState<string | null>(null);
  const [phaseFilter, setPhaseFilter] = React.useState<PhaseFilter>("all");
  const [query, setQuery] = React.useState("");
  const [page, setPage] = React.useState(0);
  const mainRef = React.useRef<HTMLDivElement>(null);
  const goToPage = (index: number) => {
    setPage(index);
    setConfirmingDelete(null);
    const list = mainRef.current?.parentElement;
    if (list) list.scrollTop = 0;
  };
  const clearFilters = () => {
    goToPage(0);
    setQuery("");
    setPhaseFilter("all");
  };
  // A drawer the viewer opened takes focus (spec A3.10); one a deep link
  // opened on load does not steal it.
  const [drawerFocus, setDrawerFocus] = React.useState(true);
  const [weekRef, weekWidth] = useMeasuredWidth<HTMLDivElement>(640);

  const runRef = React.useRef(run);
  runRef.current = run;
  const nowRef = React.useRef(now);
  nowRef.current = now;
  const enqueue = React.useMemo(scheduleReadPool, []);
  const latest = React.useRef(new Map<string, AgentSchedules>());
  const loading = React.useRef(new Map<string, Promise<void>>());
  const publishTimer = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = React.useRef(true);
  React.useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      if (publishTimer.current !== null) clearTimeout(publishTimer.current);
      publishTimer.current = null;
    };
  }, []);

  const visible = React.useMemo(
    () => agents.filter((agent) => !isAgentRetired(agent) && Boolean(agent.identity || agent.member_id)),
    [agents],
  );
  const byIdentity = React.useMemo(() =>
    new Map(visible.map(agent => [agent.identity || agent.member_id, agent])), [visible]);
  const identities = React.useMemo(() => [...byIdentity.keys()], [byIdentity]);
  const identitiesKey = JSON.stringify(identities);
  const scope = React.useRef(byIdentity);
  scope.current = byIdentity;
  const enabled = React.useRef(offer.list);
  enabled.current = offer.list;
  const agentOf = React.useCallback((identity: string) => byIdentity.get(identity), [byIdentity]);
  const nameOf = React.useCallback((identity: string) => {
    const agent = agentOf(identity);
    return agent ? agentDisplayTitle(agent) : agentDisplayName(identity, directory) || identity;
  }, [agentOf, directory]);
  const editingOf = (identity: string): ConsoleScheduleEditing =>
    consoleScheduleEditing({ offer, readOnly, accessEnforcing, agent: agentOf(identity) });

  const clock = () => (nowRef.current ? nowRef.current().getTime() : Date.now());

  const publish = React.useCallback(() => {
    if (publishTimer.current !== null) clearTimeout(publishTimer.current);
    publishTimer.current = null;
    if (!alive.current) return;
    setEntries(Object.fromEntries(latest.current));
    setInFlight(loading.current.size);
  }, []);

  const load = React.useCallback(async (targets: readonly string[], force: boolean, afterWrite = false) => {
    if (!alive.current || !enabled.current) return;
    const started = clock();
    const reads: Promise<void>[] = [];
    for (const identity of targets) {
      // A write racing an earlier read must still fetch the post-write
      // state. Routine refreshes join the in-progress read instead.
      const pending = loading.current.get(identity);
      if (pending) {
        if (!afterWrite) continue;
        await pending;
        if (!alive.current || !enabled.current || !scope.current.has(identity)) continue;
      }
      const previous = latest.current.get(identity);
      if (!force && previous && started - previous.at < LIST_CACHE_MS) continue;
      const task = enqueue(async () => {
        // Hundreds of short-lived workers can disappear before their turn.
        const inScope = () => alive.current && enabled.current && scope.current.has(identity);
        if (!inScope()) return;
        let entry: AgentSchedules;
        try {
          const result = await runRef.current(identity, CONSOLE_SCHEDULE_COMMANDS.list, {}, AUTOMATIC);
          const at = clock();
          entry = { status: "ready", schedules: parseConsoleScheduleList(result), error: null, at, okAt: at };
        } catch (error) {
          const refused = isRefusal(error);
          entry = {
            status: refused ? "refused" : "failed",
            // A refused list is gone; a failed read keeps what was shown.
            schedules: refused ? [] : previous?.schedules ?? [],
            error: scheduleErrorMessage(error, CONSOLE_SCHEDULE_COMMANDS.list),
            at: clock(),
            okAt: refused ? null : previous?.okAt ?? null,
          };
        }
        if (inScope()) {
          latest.current.set(identity, entry);
          if (previous?.schedules.length && entry.status === "refused") publish();
        }
      }, afterWrite).finally(() => {
        loading.current.delete(identity);
        if (!alive.current) return;
        // Publish groups of replies while the rest are still coming in.
        // Never delay the end of the read or a change the user just made.
        if (afterWrite || loading.current.size === 0) publish();
        else if (publishTimer.current === null) publishTimer.current = setTimeout(publish, 100);
      });
      loading.current.set(identity, task);
      reads.push(task);
    }
    if (!reads.length) return;
    setInFlight(loading.current.size);
    await Promise.all(reads);
    // clock reads a ref.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enqueue, publish]);

  React.useEffect(() => {
    const previousSize = latest.current.size;
    for (const identity of latest.current.keys()) {
      if (!offer.list || !scope.current.has(identity)) latest.current.delete(identity);
    }
    if (latest.current.size !== previousSize) publish();
    if (offer.list) void load(identities, false);
    // identitiesKey stands for identities.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [offer.list, identitiesKey, refreshToken, load, publish]);

  const refresh = () => {
    setActionError(null);
    void load(identities, true);
  };

  // ── Model ───────────────────────────────────────────────────────────
  const shown = identities.filter((identity) => entries[identity]);
  const schedules = React.useMemo(
    () => identities.flatMap((identity) => entries[identity]?.schedules ?? []),
    // identitiesKey stands for identities.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [entries, identitiesKey],
  );
  // A new list only changes that identity's schedule objects. Reuse plans
  // for unchanged schedules until the clock crosses a minute boundary.
  const planFor = React.useMemo(() => {
    const cache = new WeakMap<ConsoleSchedule, ScheduleRunPlan>();
    return (schedule: ConsoleSchedule) => {
      const known = cache.get(schedule);
      if (known) return known;
      const plan = planScheduleRuns(schedule, nowMinute, SCHEDULE_RUN_WINDOW_MS);
      cache.set(schedule, plan);
      return plan;
    };
  }, [nowMinute]);
  const plans = React.useMemo(() => schedules.map(planFor), [schedules, planFor]);
  const filtered = React.useMemo(() => {
    const matches = phaseFilter === "all" ? plans : plans.filter(({ schedule }) =>
      (schedule.phase === "active") === (phaseFilter === "active"));
    return filterWords(matches, query, ({ schedule, kind }) => [
      nameOf(schedule.identity), schedule.identity, schedule.name || "Untitled schedule",
      schedule.scheduleId, scheduleKindWords(kind), describeSchedulePhase(schedule.phase),
    ].join(" "));
  }, [plans, phaseFilter, query, nameOf]);
  const pages = React.useMemo(() => view === "week" ? [] : schedulePages(filtered, nameOf, view),
    [filtered, nameOf, view]);
  const pageInfo = groupedPageRange(pages, page);
  const groups = pages[pageInfo.index]?.groups ?? [];
  const total = schedules.length;
  const active = schedules.filter((schedule) => schedule.phase === "active").length;
  const paused = total - active;
  const next = nextPlannedRun(plans);
  const nextDay = React.useMemo(() => plans.reduce((sum, plan) => {
    if (plan.schedule.phase !== "active") return sum;
    if (plan.truncated) return sum + countRunsBetween([plan], nowMinute, nowMinute + DAY_MS);
    return sum + plan.runs.filter(run => run <= nowMinute + DAY_MS).length;
  }, 0), [plans, nowMinute]);
  const weekFor = React.useMemo(() => view === "week" ? createScheduleWeek(nowMinute) : null, [view, nowMinute]);
  const weekRows = React.useMemo(() => weekFor?.(filtered).rows ?? [], [weekFor, filtered]);
  const refused = shown.filter((identity) => entries[identity]?.status === "refused").length;
  const failed = shown.filter((identity) => entries[identity]?.status === "failed");
  const updatedAt = shown.reduce<number | null>((latest, identity) => {
    const at = entries[identity]?.okAt ?? null;
    return at !== null && (latest === null || at > latest) ? at : latest;
  }, null);
  const firstLoad = offer.list && shown.length < identities.length && total === 0 && inFlight > 0;
  const allFailed = offer.list && identities.length > 0 && shown.length === identities.length
    && failed.length > 0 && failed.length + refused === identities.length && total === 0;
  const changeable = identities.filter((identity) => editingOf(identity).canChange);
  const canCreate = changeable.length > 0;
  // Do not silently substitute the first remaining agent in a native
  // select when a worker disappears or its access changes mid-draft.
  const ownerMissing = drawer?.kind === "form" && !changeable.includes(drawer.identity);
  const editMissing = drawer?.kind === "form" && drawer.schedule &&
    !plans.some(({ schedule }) => schedule.identity === drawer.identity && schedule.scheduleId === drawer.schedule?.scheduleId);
  const blockedForm = editMissing ? "This schedule is no longer available."
    : ownerMissing ? (drawer.schedule || !canCreate
      ? "This agent is no longer available for scheduling."
      : "This agent is no longer available. Choose another agent to continue.") : null;
  const planOf = (identity: string, scheduleId: string) =>
    plans.find(({ schedule }) => schedule.identity === identity && schedule.scheduleId === scheduleId);

  // ── Writes ──────────────────────────────────────────────────────────
  async function write(identity: string, command: ConsoleScheduleCommand, params: Record<string, unknown>, key: string): Promise<boolean> {
    setBusy(key === "form" && drawer?.kind === "form" ? drawer : key);
    setActionError(null);
    setTakeover(null);
    let done = false;
    try {
      await runRef.current(identity, command, params);
      done = true;
    } catch (error) {
      if (alive.current) {
        const stale = key === "form" && activeDrawer.current !== drawer;
        const asked = scheduleTakeover(error);
        if (asked) {
          // No write occurred. Enable the prompt immediately, without
          // waiting for a refresh. Confirmation retains the original revision.
          if (!stale) setTakeover({ identity, command, params, key, takeover: asked });
          setBusy(null);
          return false;
        }
        const message = scheduleErrorMessage(error, command);
        if (!stale || !activeDrawer.current) setActionError(message);
        if (scheduleIsGone(error)) {
          setConfirmingDelete(null);
          setDrawer(current => {
            if (!current || current !== drawer || current.identity !== identity) return current;
            const id = current.kind === "detail" ? current.scheduleId : current.schedule?.scheduleId;
            return id && id === params.schedule_id ? null : current;
          });
        } else if (key === "form") {
          setDrawer(current => current === drawer && current?.kind === "form" ? { ...current, error: message } : current);
        }
      }
    }
    await load([identity], true, true);
    if (alive.current) setBusy(null);
    return done;
  }

  /** Repeat the held-back change as a takeover; an edit's drawer closes once
   * it is saved. */
  function confirmTakeover() {
    if (!takeover || busy || !changeable.includes(takeover.identity) || blockedForm) return;
    const { identity, command, params, key } = takeover;
    void write(identity, command, scheduleTakeoverParams(params), key).then((done) => {
      if (done && alive.current && command === CONSOLE_SCHEDULE_COMMANDS.update) {
        setDrawer(current => current === drawer ? null : current);
      }
    });
  }

  function openNew(preferred?: string, takeFocus = true) {
    setDrawerFocus(takeFocus);
    setActionError(null);
    setConfirmingDelete(null);
    setTakeover(null);
    const identity = preferred && changeable.includes(preferred) ? preferred : changeable[0];
    if (!identity) return;
    setDrawer({
      kind: "form",
      identity,
      schedule: null,
      draft: emptyScheduleDraft(new Date(clock()), timezone ?? viewerTimeZone()),
      error: null,
    });
  }

  function openEdit(schedule: ConsoleSchedule) {
    setDrawerFocus(true);
    setActionError(null);
    setConfirmingDelete(null);
    setTakeover(null);
    setDrawer({
      kind: "form",
      identity: schedule.identity,
      schedule,
      draft: scheduleDraftFromSchedule(schedule, new Date(clock()), timezone ?? viewerTimeZone()),
      error: null,
    });
  }

  function openDetail(schedule: ConsoleSchedule, mark?: string) {
    setTakeover(current => current?.command === CONSOLE_SCHEDULE_COMMANDS.update ? null : current);
    setDrawerFocus(true);
    setConfirmingDelete(null);
    setDrawer({ kind: "detail", identity: schedule.identity, scheduleId: schedule.scheduleId, mark });
  }

  // A takeover confirms the edit as it was asked: editing the form again
  // drops the question, and the next save asks again if it has to.
  function patchForm(patch: Partial<Extract<Drawer, { kind: "form" }>>) {
    if (patch.draft) setTakeover((current) => (current?.command === CONSOLE_SCHEDULE_COMMANDS.update ? null : current));
    setDrawer((current) => (current?.kind === "form" ? { ...current, ...patch } : current));
  }

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (drawer?.kind !== "form" || busy || blockedForm) return;
    const form = drawer;
    const at = new Date(clock());
    const request = form.schedule ? scheduleUpdateParams(form.schedule, form.draft, at) : scheduleCreateParams(form.draft, at);
    if ("error" in request) {
      patchForm({ error: request });
      return;
    }
    const command = form.schedule ? CONSOLE_SCHEDULE_COMMANDS.update : CONSOLE_SCHEDULE_COMMANDS.create;
    void write(form.identity, command, request.params, "form").then((done) => {
      if (done && alive.current) setDrawer(current => current === form ? null : current);
    });
  }

  function runAction(schedule: ConsoleSchedule, command: ConsoleScheduleCommand) {
    if (busy) return;
    const params = command === CONSOLE_SCHEDULE_COMMANDS.resume
      ? scheduleResumeParams(schedule)
      : { schedule_id: schedule.scheduleId };
    void write(schedule.identity, command, params, `${schedule.scheduleId}:${command}`).then((done) => {
      if (done && alive.current && command === CONSOLE_SCHEDULE_COMMANDS.delete) {
        setConfirmingDelete(null);
        setDrawer((current) =>
          current?.kind === "detail" && current.identity === schedule.identity && current.scheduleId === schedule.scheduleId
            ? null
            : current?.kind === "form" && current.identity === schedule.identity && current.schedule?.scheduleId === schedule.scheduleId
              ? null
              : current,
        );
      }
    });
  }

  // A deep link to the form opens it once, when the lists are read.
  const openedOnLoad = React.useRef(false);
  const listsRead = offer.list && identities.length > 0 && shown.length === identities.length && inFlight === 0;
  React.useEffect(() => {
    if (!openNewOnLoad || openedOnLoad.current || !listsRead) return;
    openedOnLoad.current = true;
    openNew(typeof openNewOnLoad === "string" ? openNewOnLoad : undefined, false);
    // Once, when the lists are first read.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openNewOnLoad, listsRead]);

  // ── Header ──────────────────────────────────────────────────────────
  const summary: Array<SummaryFact | null> = offer.list
    ? [
        { key: "total", text: plural(total, "schedule") },
        { key: "active", text: `${active} active` },
        next
          ? {
              key: "next",
              text: `next: ${next.plan.schedule.name || "Untitled schedule"} ${formatCountdown(next.at - nowMs)}`,
              announce: false,
            }
          : null,
        refused
          ? {
              key: "refused",
              text: `${plural(refused, "agent")} not readable`,
              tone: "locked",
              title: "You may not view these agents' schedules.",
            }
          : null,
      ]
    : [];
  const viewOptions = [
    { id: "agenda" as const, label: "Agenda", glyph: "lanes" as const, testId: "schedules-view:agenda" },
    { id: "week" as const, label: "Week", glyph: "calendar" as const, testId: "schedules-view:week" },
    { id: "list" as const, label: "List", glyph: "list" as const, testId: "schedules-view:list" },
  ];
  const header = (
    <PanelHeader
      title="Schedules"
      summary={summary}
      summaryTestId="schedules-summary"
      freshness={offer.list ? { at: updatedAt ?? undefined, updating: inFlight > 0, testId: "schedules-freshness" } : undefined}
      refreshing={inFlight > 0}
      view={offer.list ? { ariaLabel: "Schedules view", options: viewOptions, value: view, onChange: value => { goToPage(0); setView(value); }, testId: "schedules-view" } : undefined}
      tools={
        offer.list ? (
          <>
            {canCreate ? <IconButton label="New schedule" glyph="plus" onClick={() => openNew()} data-testid="schedules-new-tool" /> : null}
            <IconButton label="Refresh schedules" glyph="refresh" onClick={refresh} data-testid="schedules-refresh" />
          </>
        ) : undefined
      }
      menu={{
        label: "More actions for Schedules",
        triggerTestId: "schedules-menu",
        items: standardPanelMenu({
          viewOptions: canCreate ? [{ kind: "item", id: "new", label: "New schedule", glyph: "plus", onSelect: () => openNew(), testId: "schedules-menu:new" }] : [],
          density,
          onDensityChange: setDensity,
          showTechnicalIds: showIds,
          onShowTechnicalIdsChange: setShowIds,
          getCopyData: () => ({ schedules: schedules.map((schedule) => ({ ...schedule })) }),
          onRefresh: offer.list ? refresh : undefined,
          testIdPrefix: "schedules",
        }),
      }}
    />
  );

  if (!offer.list) {
    return (
      <PanelShell className="schedules" testId="schedules-panel" density={density} showTechnicalIds={showIds}>
        {header}
        <EmptyState
          kind="not-configured"
          illustration="not-configured"
          title="Schedules aren't set up on this console."
          body="Schedules send a message to an agent at set times: once, on a repeat, or on a calendar. This console's gateway has no schedule host, so nothing is planned here. Attach a schedule host to the gateway to plan sends from the console."
          testId="schedules-not-set-up"
        />
      </PanelShell>
    );
  }

  // ── Glance ──────────────────────────────────────────────────────────
  const glance = (
    <GlanceStrip ariaLabel="Schedules at a glance" testId="schedules-glance">
      <FigureTile
        label="Active"
        value={active}
        of={total || undefined}
        tone={active ? "ok" : undefined}
        onActivate={() => { goToPage(0); setPhaseFilter(current => current === "active" ? "all" : "active"); }}
        pressed={phaseFilter === "active"}
        loading={firstLoad}
        testId="schedules-glance:active"
      />
      <FigureTile
        label="Next run"
        value={next ? formatCountdown(next.at - nowMs) : "None"}
        foot={next ? `${next.plan.schedule.name || "Untitled schedule"} · ${nameOf(next.plan.schedule.identity)}` : "No run planned"}
        title={next ? formatRunTime(next.at, next.plan.schedule) : undefined}
        loading={firstLoad}
        testId="schedules-glance:next"
      />
      <FigureTile
        label="Next 24 h"
        value={nextDay}
        unit={nextDay === 1 ? "run" : "runs"}
        loading={firstLoad}
        testId="schedules-glance:day"
      />
      <FigureTile
        label="Paused"
        value={paused}
        tone={paused ? "warn" : undefined}
        onActivate={() => { goToPage(0); setPhaseFilter(current => current === "paused" ? "all" : "paused"); }}
        pressed={phaseFilter === "paused"}
        loading={firstLoad}
        testId="schedules-glance:paused"
      />
    </GlanceStrip>
  );

  // ── Agenda ──────────────────────────────────────────────────────────
  const windowMs = range === "week" ? SCHEDULE_RUN_WINDOW_MS : DAY_MS;
  const windowEnd = nowMinute + windowMs;
  const selectedKey = drawer?.kind === "detail" ? scheduleKey(drawer.identity, drawer.scheduleId) : null;
  const rangeWords = range === "week" ? "the next 7 days" : "the next 24 hours";
  // A single agent can run several schedules at exactly the same times.
  // Give each schedule its own hit targets, retaining the agent grouping.
  let agendaRuns = 0;
  const countInGroup = ({ plans, total, offset }: Group) => plans.length < total
    ? <span className="schedules__group-range">{offset + 1}–{offset + plans.length} of {total}</span>
    : <Count value={total} />;
  const agendaRows: AgendaRow[] = view !== "agenda" ? [] : groups.flatMap(group => {
    const { identity, plans: agentPlans, total } = group;
    const shared = total > 1;
    return agentPlans.map(({ schedule, runs, kind, next, truncated }, index) => {
      const key = scheduleKey(identity, schedule.scheduleId);
      const name = schedule.name || "Untitled schedule";
      const paused = schedule.phase !== "active";
      const inWindow = runs.filter(t => t <= windowEnd);
      const trigger = schedule.trigger;
      const count = truncated && inWindow.length === runs.length
        ? countRuns(trigger, nowMinute, windowEnd) : inWindow.length;
      if (!paused) agendaRuns += count;
      const marks: AgendaRun[] = [];
      const bands: AgendaBand[] = [];
      if (count > BAND_THRESHOLD && inWindow.length) {
        const interval = trigger?.type === "interval" ? trigger : null;
        const endAt = interval?.end_at_utc ? Date.parse(interval.end_at_utc) : Number.NaN;
        const words = interval ? shortIntervalWords(interval.every_seconds) : plural(count, "run");
        const detail = interval ? words + ", " : "";
        bands.push({
          id: `${schedule.scheduleId}:band`,
          from: inWindow[0],
          to: Number.isFinite(endAt) ? Math.min(windowEnd, endAt) : windowEnd,
          words, count,
          label: `${name} · ${detail}${plural(count, "run")} in ${rangeWords}${paused ? " (paused)" : ""}`,
          paused, data: schedule,
        });
      } else {
        inWindow.forEach((t, i) => marks.push({
          id: `${schedule.scheduleId}:${i}`, t,
          shape: AGENDA_SHAPE[kind], next: !paused && next === t, paused,
          label: `${name} · ${formatRunTime(t, schedule)}${paused ? " (paused)" : ""}`,
          data: schedule,
        }));
      }
      const label = (
        <span className="schedules__lane">
          {!shared && <AgentName id={identity} link avatar={18} />}
          <button type="button" className="schedules__lane-name" title={name}
            aria-label={`Open ${name} for ${nameOf(identity)}${paused ? " (paused)" : ""}`} aria-current={key === selectedKey ? "true" : undefined}
            onClick={() => openDetail(schedule)}>
            {paused && <span className="schedules__paused-mark" aria-hidden="true" />}
            <NumberedName>{name}</NumberedName>
          </button>
        </span>
      );
      return {
        key, label, labelText: nameOf(identity) + " · " + name,
        testId: index === 0 ? `schedules-agenda-row:${identity}` : undefined,
        groupLabel: shared && index === 0 ? (
          <div className="schedules__group-head">
            <AgentName id={identity} link avatar={18} />
            {countInGroup(group)}
          </div>
        ) : null,
        height: shared ? (density === "compact" ? 29 : 36) : undefined,
        runs: marks, bands,
      };
    });
  });
  const agendaLabel = `${plural(agendaRuns, "planned run")} in ${rangeWords} across ${plural(groups.length, "agent")}`
    + (pageInfo.total > 1 ? " on this page" : "");
  const agenda = (
    <div className="schedules__agenda" data-testid="schedules-agenda-view">
      <div className="schedules__toolbar">
        <SegmentedControl
          ariaLabel="Agenda range"
          value={range}
          onChange={setRange}
          options={[
            { id: "day", label: "24 hours", testId: "schedules-range:day" },
            { id: "week", label: "7 days", testId: "schedules-range:week" },
          ]}
          className="schedules__range"
        />
        <AgendaLegend />
      </div>
      {agendaRows.length ? (
        <Agenda
          rows={agendaRows}
          start={nowMinute}
          end={windowEnd}
          label={agendaLabel}
          onSelect={(item, row) => openDetail(item.data as ConsoleSchedule, `${row.key}:${item.id}`)}
          selectedId={drawer?.kind === "detail" ? drawer.mark : null}
          testIdPrefix="schedules-agenda-run"
          rowTestIdPrefix="schedules-agenda-row"
          testId="schedules-agenda"
          rowHeight={density === "compact" ? 42 : 50}
          emptyText="No runs in range"
          className={selectedKey ? "has-selection" : undefined}
        />
      ) : (
        <EmptyState
          inline
          illustration="timeline"
          title={phaseFilter === "all" ? `Nothing runs in ${rangeWords}.` : "No schedules match this filter."}
          body={range === "day" && phaseFilter === "all" ? "Switch to 7 days to see what runs later this week." : undefined}
          testId="schedules-agenda-empty"
        />
      )}
    </div>
  );

  // ── Week ────────────────────────────────────────────────────────────
  let busiest: { label: string; hour: number; count: number } | null = null;
  for (const row of weekRows) {
    row.hours.forEach((count, hour) => {
      if (count > 0 && (!busiest || count > busiest.count)) busiest = { label: row.label, hour, count };
    });
  }
  const weekTotal = weekRows.reduce((sum, row) => sum + row.hours.reduce((a, b) => a + b, 0), 0);
  const pad = (value: number) => String(value).padStart(2, "0");
  const peak = busiest as { label: string; hour: number; count: number } | null;
  const weekLabel = `${plural(weekTotal, "planned run")} from now through ${weekRows.at(-1)?.label}`
    + (peak ? `, busiest ${peak.label} at ${pad(peak.hour)}:00 with ${plural(peak.count, "run")}` : "");
  const cell = Math.max(10, Math.min(26, Math.floor((weekWidth - 72 - 23 * 3) / 24)));
  const week = (
    <div className="schedules__week" ref={weekRef} data-testid="schedules-week-view">
      {weekTotal ? (
        <>
          <HeatStrip
            rows={weekRows.map((row) => ({ key: String(row.start), label: row.label, values: row.hours }))}
            columns={Array.from({ length: 24 }, (_, hour) => `${pad(hour)}:00`)}
            columnTick={(index) => (index % 3 === 0 ? pad(index) : null)}
            label={weekLabel}
            cell={cell}
            gap={3}
            rowLabelWidth={72}
            formatCell={(row, column, value) => `${row.label} · ${pad(column)}:00 · ${plural(value, "run")}`}
            testId="schedules-week"
          />
          <p className="schedules__caption">
            {weekLabel}. {phaseFilter === "paused" ? "Paused schedules plan no runs." : "Paused schedules are not counted."}
          </p>
        </>
      ) : (
        <EmptyState inline illustration="timeline" title={`Nothing runs from now through ${weekRows.at(-1)?.label}.`} testId="schedules-week-empty" />
      )}
    </div>
  );

  // ── List ────────────────────────────────────────────────────────────
  const listGroups = view === "list" ? groups : [];
  const list = (
    <div className="schedules__list" data-testid="schedules-list">
      {canCreate ? (
        <div className="schedules__toolbar">
          <Button size="sm" onClick={() => openNew()} data-testid="schedules-new" icon={<KitGlyph name="plus" />}>
            New schedule
          </Button>
        </div>
      ) : null}
      {listGroups.map(group => {
        const { identity, plans: agentPlans } = group;
        const editing = editingOf(identity);
        return (
          <section key={identity} className="schedules__group" data-testid={`schedules-group:${identity}`} aria-label={`${nameOf(identity)}'s schedules`}>
            <div className="schedules__group-head">
              <AgentName id={identity} link avatar={22} />
              {countInGroup(group)}
              {editing.note ? <span className="schedules__group-note">{editing.note}</span> : null}
            </div>
            {agentPlans.map((plan) => renderRow(plan, editing))}
          </section>
        );
      })}
    </div>
  );

  function renderRow(plan: ScheduleRunPlan, editing: ConsoleScheduleEditing) {
    const { schedule } = plan;
    const id = schedule.scheduleId;
    const key = scheduleKey(schedule.identity, id);
    const name = schedule.name || "Untitled schedule";
    const isPaused = schedule.phase !== "active";
    const working = busy !== null;
    const sender = schedule.senderHidden ? null : describeScheduleSender(schedule.sender, senderLabelOf(schedule.identity));
    const pauseReason = describeSchedulePause(schedule);
    const actions = editing.canChange ? (
      <span className="schedules__actions">
        {confirmingDelete !== key && (
          <>
            <Button size="sm" variant="ghost" aria-label={`Edit ${name}`} data-testid={`schedules-edit:${id}`} disabled={working} onClick={() => openEdit(schedule)}>
              Edit
            </Button>
            {isPaused ? (
              <Button
                size="sm"
                variant="ghost"
                aria-label={`Resume ${name}`}
                title="Resuming makes you its sender"
                data-testid={`schedules-resume:${id}`}
                disabled={working}
                onClick={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.resume)}
              >
                Resume
              </Button>
            ) : (
              <Button size="sm" variant="ghost" aria-label={`Pause ${name}`} data-testid={`schedules-pause:${id}`} disabled={working} onClick={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.pause)}>
                Pause
              </Button>
            )}
          </>
        )}
        <ScheduleDelete
          id={id} name={name} busy={working} confirming={confirmingDelete === key}
          onChange={confirming => setConfirmingDelete(confirming ? key : null)}
          onDelete={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.delete)}
        />
      </span>
    ) : undefined;
    return (
      <EntityRow
        key={id}
        kind="rule"
        testId={`schedules-row:${id}`}
        dataAttributes={{ "data-phase": schedule.phase }}
        className={confirmingDelete === key ? "is-confirming" : undefined}
        mark={<ScheduleKindMark kind={plan.kind} paused={isPaused} />}
        title={name}
        subtitle={
          <>
            <span>{describeScheduleTrigger(schedule.trigger, formatTime)}</span>
            {sender ? <span title={schedule.sender || undefined}>{` · Sends as ${sender}`}</span> : null}
            {pauseReason ? <span data-testid={`schedules-pause-reason:${id}`}>{` · ${pauseReason}`}</span> : null}
          </>
        }
        status={
          <StatusPill tone={isPaused ? "warn" : "ok"} variant="quiet" testId={`schedules-phase:${id}`}>
            {describeSchedulePhase(schedule.phase)}
          </StatusPill>
        }
        time={
          plan.next !== null ? (
            <Countdown to={plan.next} now={now ? nowMs : undefined} testId={`schedules-next:${id}`} />
          ) : isPaused ? undefined : (
            <span className="schedules__no-run">No run planned</span>
          )
        }
        actions={actions}
        selected={selectedKey === key}
        onActivate={() => openDetail(schedule)}
        activateLabel={`${name}, ${scheduleKindWords(plan.kind).toLowerCase()}, ${describeSchedulePhase(schedule.phase).toLowerCase()}`}
      />
    );
  }

  // ── Drawer ──────────────────────────────────────────────────────────
  // An edit's takeover question sits in its form; a resume's above the views.
  const takeoverInForm = drawer?.kind === "form" && takeover?.command === CONSOLE_SCHEDULE_COMMANDS.update;
  const takeoverNotice = takeover ? (
    <ScheduleTakeoverNotice
      pending={takeover}
      busy={busy !== null}
      onConfirm={confirmTakeover}
      onCancel={() => setTakeover(null)}
      agentName={senderLabelOf(takeover.identity)}
      testId="schedules-takeover"
      confirmTestId="schedules-takeover-confirm"
      cancelTestId="schedules-takeover-cancel"
    />
  ) : null;
  const closeForm = () => {
    setDrawer(null);
    setTakeover((current) => (current?.command === CONSOLE_SCHEDULE_COMMANDS.update ? null : current));
  };
  let drawerNode: React.ReactNode = null;
  if (drawer?.kind === "form") {
    const form = drawer;
    const agentChoice = !form.schedule && changeable.length > 12 ? (
      <div className="console-schedules__field">
        Agent
        <SearchPicker
          noun="agent" label="Choose an agent" caption={nameOf(form.identity)}
          value={form.identity} testId="schedule-form-agent" className="schedules__agent-choice"
          choices={() => changeable.map(key => {
            const agent = byIdentity.get(key);
            const label = nameOf(key);
            const group = agent?.group || agent?.labels?.console_group;
            const search = [key, label, group, agent?.subgroup, agent?.agent_id, agent?.member_id].join(" ").toLowerCase();
            return { key, label, detail: group ? `${group} · ${key}` : key, search };
          })}
          onChange={identity => patchForm({ identity, error: null })}
        />
      </div>
    ) : !form.schedule && (changeable.length > 1 || (ownerMissing && canCreate)) ? (
      <label className="console-schedules__field">
        Agent
        <span className="cc-select">
          <select
            className="cc-select__control"
            data-testid="schedule-form-agent"
            value={form.identity}
            onChange={(event) => patchForm({ identity: event.target.value, error: null })}
          >
            {ownerMissing && <option value={form.identity} disabled>Choose an agent</option>}
            {changeable.map((identity) => (
              <option key={identity} value={identity}>
                {nameOf(identity)}
              </option>
            ))}
          </select>
          <KitGlyph name="chevron" className="cc-select__chevron" />
        </span>
      </label>
    ) : null;
    drawerNode = (
      <DetailDrawer
        title={form.schedule ? `Edit ${form.schedule.name || "schedule"}` : "New schedule"}
        subtitle={<>For <AgentName id={form.identity} /></>}
        onClose={closeForm}
        autoFocus={drawerFocus}
        testId="schedules-drawer"
        closeTestId="schedules-drawer-close"
      >
        <ScheduleForm
          identity={form.identity}
          agentName={nameOf(form.identity)}
          schedule={form.schedule}
          draft={form.draft}
          error={blockedForm ?? form.error}
          busy={busy !== null || Boolean(blockedForm)}
          saving={busy === form}
          onChange={(patch) => patchForm({ draft: { ...form.draft, ...patch }, error: null })}
          onToggleWeekday={(day) => patchForm({ draft: toggleDraftWeekday(form.draft, day), error: null })}
          onSubmit={submit}
          onCancel={closeForm}
          formatTime={formatTime}
          lead={agentChoice}
          notice={!blockedForm && takeoverInForm ? takeoverNotice : null}
          className="schedules__form"
        />
      </DetailDrawer>
    );
  } else if (drawer?.kind === "detail") {
    const plan = planOf(drawer.identity, drawer.scheduleId);
    if (plan) {
      const { schedule } = plan;
      const name = schedule.name || "Untitled schedule";
      const isPaused = schedule.phase !== "active";
      const editing = editingOf(schedule.identity);
      const upcoming = plan.runs.slice(0, 5);
      drawerNode = (
        <DetailDrawer
          title={name}
          mark={<ScheduleKindMark kind={plan.kind} paused={isPaused} />}
          status={<StatusPill tone={isPaused ? "warn" : "ok"}>{describeSchedulePhase(schedule.phase)}</StatusPill>}
          subtitle={<>For <AgentName id={schedule.identity} link /></>}
          onClose={() => setDrawer(null)}
          key={selectedKey}
          testId={`schedules-detail:${schedule.scheduleId}`}
          closeTestId="schedules-drawer-close"
          actions={
            editing.canChange ? (
              <div className="cc-btn-row">
                <Button size="sm" variant="primary" onClick={() => openEdit(schedule)} data-testid="schedules-detail-edit">
                  Edit
                </Button>
                {isPaused ? (
                  <Button size="sm" onClick={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.resume)} disabled={busy !== null} title="Resuming makes you its sender">
                    Resume
                  </Button>
                ) : (
                  <Button size="sm" onClick={() => runAction(schedule, CONSOLE_SCHEDULE_COMMANDS.pause)} disabled={busy !== null}>
                    Pause
                  </Button>
                )}
              </div>
            ) : editing.note ? (
              <p className="schedules__caption">{editing.note}</p>
            ) : null
          }
          technical={[
            { label: "Schedule", value: schedule.scheduleId },
            { label: "Agent", value: schedule.identity },
            schedule.revision !== null ? { label: "Revision", value: schedule.revision } : null,
            schedule.sender ? { label: "Sender", value: schedule.sender } : null,
            schedule.updatedAt ? { label: "Updated", value: schedule.updatedAt, plain: true } : null,
          ]}
        >
          <DrawerSection label="When">
            <p className="schedules__detail-text">{describeScheduleTrigger(schedule.trigger, formatTime)}</p>
            {describeSchedulePause(schedule) ? <Notice tone="warn">{describeSchedulePause(schedule)}</Notice> : null}
            {plan.invalidZone ? <Notice tone="warn">This console cannot read the schedule's time zone, so its runs are not drawn.</Notice> : null}
          </DrawerSection>
          <DrawerSection label="Next runs" count={upcoming.length || null}>
            {upcoming.length ? (
              <ol className="schedules__runs">
                {upcoming.map((t, index) => (
                  <li key={t}>
                    <span>{formatRunTime(t, schedule)}</span>
                    {index === 0 && !isPaused ? <Countdown to={t} now={now ? nowMs : undefined} /> : null}
                  </li>
                ))}
              </ol>
            ) : (
              <p className="schedules__caption">{isPaused ? "Paused: nothing runs until it is resumed." : "No run in the next 7 days."}</p>
            )}
          </DrawerSection>
          <DrawerSection label="Message">
            <blockquote className="schedules__message">{schedule.content}</blockquote>
          </DrawerSection>
          {schedule.senderHidden ? null : (
            <DrawerSection label="Sends as">
              <p className="schedules__detail-text" title={schedule.sender || undefined}>
                {describeScheduleSender(schedule.sender, senderLabelOf(schedule.identity))}
              </p>
            </DrawerSection>
          )}
          {schedule.senderHistory.length > 0 ? (
            <DrawerSection label="Earlier senders" count={schedule.senderHistory.length}>
              <ol className="schedules__runs" data-testid={`schedules-sender-history:${schedule.scheduleId}`}>
                {schedule.senderHistory.map((former, index) => (
                  <li key={`${index}:${former.replacedAt ?? ""}`} title={former.sender || undefined}>
                    {describeFormerSender(former, senderLabelOf(schedule.identity), formatTime)}
                  </li>
                ))}
              </ol>
            </DrawerSection>
          ) : null}
        </DetailDrawer>
      );
    }
  }

  // ── Body ────────────────────────────────────────────────────────────
  let main: React.ReactNode;
  if (firstLoad) {
    main = <LoadingState variant="timeline" label="Loading schedules" testId="schedules-loading" />;
  } else if (allFailed) {
    main = (
      <EmptyState
        kind="error"
        illustration="error"
        title="Couldn't load schedules"
        body={entries[failed[0]]?.error ?? undefined}
        action={<Button size="sm" onClick={refresh}>Retry</Button>}
        testId="schedules-error"
      />
    );
  } else if (total === 0 && inFlight === 0) {
    main = (
      <EmptyState
        illustration="timeline"
        title="No schedules yet"
        body={
          refused && refused === identities.length
            ? "You may not view any agent's schedules here."
            : "Schedules send a message to an agent at set times: once, on a repeat, or on a calendar. None of the agents you can see has one."
        }
        action={canCreate ? <Button size="sm" variant="primary" onClick={() => openNew()}>New schedule</Button> : undefined}
        testId="schedules-empty"
      />
    );
  } else if (total > 0 && !filtered.length) {
    main = (
      <EmptyState
        kind="filtered" illustration="search" title="No matching schedules"
        action={<Button size="sm" onClick={clearFilters}>Clear filters</Button>}
        testId="schedules-no-matches"
      />
    );
  } else {
    main = view === "week" ? week : view === "list" ? list : agenda;
  }

  return (
    <PanelShell className="schedules" testId="schedules-panel" density={density} showTechnicalIds={showIds}>
      {header}
      {total > 0 || firstLoad ? glance : null}
      {total > 8 || query || phaseFilter !== "all" ? (
        <FilterBar
          className="schedules__search"
          ariaLabel="Filter schedules"
          search={{ label: "Search schedules", placeholder: "Schedule or agent", testId: "schedules-search", value: query,
            onChange: value => { goToPage(0); setQuery(value); } }}
          modified={phaseFilter !== "all"}
          onClear={clearFilters}
        >
          {phaseFilter !== "all" ? <span className="schedules__filter-state">{phaseFilter === "paused" ? "Paused" : "Active"}</span> : null}
          {pageInfo.total > 1 ? <RangePager label="schedules" range={pageInfo} onChange={goToPage} /> : (
            <span className="record-pages__count" role="status">{plural(filtered.length, "schedule")}</span>
          )}
        </FilterBar>
      ) : null}
      <div className="schedules__frame">
        <StatusRow
          mode="toast"
          error={failed.length && !allFailed ? `Couldn't refresh the schedules of ${plural(failed.length, "agent")}.` : null}
          errorTestId="schedules-panel-error"
          updatedAt={updatedAt ?? undefined}
          onRetry={() => void load(failed, true)}
        />
        {actionError && drawer?.kind !== "form" ? (
          <Notice tone="crit" className="schedules__notice" testId="schedules-action-error">
            {actionError}
          </Notice>
        ) : null}
        {takeover && !takeoverInForm ? takeoverNotice : null}
        <DrawerLayout
          main={<div className="schedules__main" ref={mainRef}>{main}</div>}
          drawer={drawerNode}
          open={Boolean(drawerNode)}
          onClose={drawer?.kind === "form" ? closeForm : () => setDrawer(null)}
          persistKey="schedules"
          backLabel="All schedules"
          backTestId="schedules-drawer-back"
          testId="schedules-layout"
        />
      </div>
    </PanelShell>
  );
}
