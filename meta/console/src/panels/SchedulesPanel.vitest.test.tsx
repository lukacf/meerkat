/**
 * The Schedules workbench panel (console v2 spec B10): every visible agent's
 * schedules, read four at a time and kept for 15 seconds, planned in the
 * browser, as an agenda, a week grid or a list with the viewer's actions.
 */
import React from "react";
import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { SchedulesPanel, type SchedulesPanelProps } from "./SchedulesPanel";
import { DEMO_SCHEDULE_AGENTS, createDemoScheduleTransport, demoScheduleRows } from "./schedule-fixtures";
import { agentDirectoryEntry } from "../lib/agents";
import * as scheduleRuns from "../lib/schedule-runs";
import type { ConsoleAgent } from "../types";
import type { ConsoleScheduleCommand } from "../lib/schedules";
import { AgentDirectoryProvider, createAgentDirectory } from "../../../packages/console-components/src/panel-kit";

// DOM assertions compare booleans and strings, never elements.

// Monday 4 May 2026, 08:00 on the viewer's clock.
const NOW = new Date(2026, 4, 4, 8, 0, 0);
const OFFER = { list: true, write: true };

function present(view: ReturnType<typeof render>, testId: string): boolean {
  return view.queryByTestId(testId) !== null;
}

function panel(props: Partial<SchedulesPanelProps> & Pick<SchedulesPanelProps, "run">, agents: ConsoleAgent[] = DEMO_SCHEDULE_AGENTS) {
  const directory = createAgentDirectory(agents.map(agentDirectoryEntry));
  return (
    <AgentDirectoryProvider directory={directory}>
      <SchedulesPanel
        agents={agents}
        offer={OFFER}
        readOnly={false}
        accessEnforcing={false}
        now={() => new Date(NOW.getTime())}
        timezone="Europe/Paris"
        {...props}
      />
    </AgentDirectoryProvider>
  );
}

function demo(options: Parameters<typeof createDemoScheduleTransport>[1] = {}) {
  const transport = createDemoScheduleTransport(NOW, options);
  const calls: Array<{ identity: string; command: ConsoleScheduleCommand; params: Record<string, unknown> }> = [];
  const run = vi.fn(async (identity: string, command: ConsoleScheduleCommand, params: Record<string, unknown>) => {
    calls.push({ identity, command, params });
    return transport.run(identity, command, params);
  });
  return { transport, calls, run };
}

async function loaded(view: ReturnType<typeof render>) {
  await waitFor(() => expect(present(view, "schedules-agenda")).toBe(true));
}

describe("SchedulesPanel", () => {
  beforeEach(() => window.localStorage.clear());

  it("reads each agent's list four at a time and keeps it for 15 seconds", async () => {
    const agents = Array.from({ length: 6 }, (_, index) => ({
      ...DEMO_SCHEDULE_AGENTS[0],
      identity: `agent-${index}`,
      member_id: `agent-${index}`,
      agent_id: `agent-${index}`,
      label: `Agent ${index}`,
    }));
    const pending: Array<() => void> = [];
    let open = 0;
    let most = 0;
    const run = vi.fn((identity: string) => {
      open += 1;
      most = Math.max(most, open);
      return new Promise((resolve) => {
        pending.push(() => {
          open -= 1;
          resolve({ identity, schedules: [] });
        });
      });
    });
    let clock = NOW.getTime();
    const view = render(panel({ run, now: () => new Date(clock), refreshToken: 1 }, agents));
    await waitFor(() => expect(run.mock.calls.length).toBe(4));
    expect(present(view, "schedules-loading")).toBe(true);
    while (pending.length) {
      await act(async () => {
        pending.shift()?.();
      });
    }
    await waitFor(() => expect(run.mock.calls.length).toBe(6));
    while (pending.length) {
      await act(async () => {
        pending.shift()?.();
      });
    }
    expect(most).toBe(4);
    await waitFor(() => expect(present(view, "schedules-empty")).toBe(true));
    // A refresh inside 15 seconds reads nothing; after it, every list again.
    view.rerender(panel({ run, now: () => new Date(clock), refreshToken: 2 }, agents));
    expect(run.mock.calls.length).toBe(6);
    clock += 16_000;
    view.rerender(panel({ run, now: () => new Date(clock), refreshToken: 3 }, agents));
    await waitFor(() => expect(run.mock.calls.length).toBe(10));
    expect(run.mock.calls.every((call) => call[1] === "listSchedules")).toBe(true);
  });

  it("keeps both refresh controls from repeating a partial colony read", async () => {
    const agents = Array.from({ length: 120 }, (_, index) => ({
      ...DEMO_SCHEDULE_AGENTS[0], identity: `agent-${index}`, member_id: `agent-${index}`,
    }));
    let finish!: () => void;
    const slow = new Promise<void>(resolve => { finish = resolve; });
    const run = vi.fn(async (identity: string) => {
      if (identity === "agent-119") await slow;
      return { identity, schedules: [] };
    });
    const view = render(panel({ run }, agents));
    await waitFor(() => expect(run.mock.calls.length).toBe(agents.length));
    const refresh = view.getByTestId("schedules-refresh");
    refresh.focus();
    await act(async () => { fireEvent.click(refresh); });
    expect(run.mock.calls.length).toBe(agents.length);
    expect(document.activeElement === refresh).toBe(true);
    expect(refresh.getAttribute("aria-busy")).toBe("true");
    fireEvent.click(view.getByTestId("schedules-menu"));
    const action = view.getByTestId("schedules-menu:refresh");
    expect(action.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(action);
    await act(async () => { finish(); });
    expect(run.mock.calls.length).toBe(agents.length);
    expect(refresh.hasAttribute("aria-busy")).toBe(false);
    fireEvent.click(view.getByTestId("schedules-menu:refresh"));
    await waitFor(() => expect(run.mock.calls.length).toBe(2 * agents.length));
  });

  it("shares the four read slots across roster changes and skips queued workers that leave", async () => {
    const agents = Array.from({ length: 10 }, (_, index) => ({
      ...DEMO_SCHEDULE_AGENTS[0], identity: `worker-${index}`, label: `Worker ${index}`,
    }));
    const pending: Array<() => void> = [];
    const run = vi.fn((identity: string) => new Promise(resolve => {
      pending.push(() => resolve({ identity, schedules: [] }));
    }));
    const view = render(panel({ run }, agents.slice(0, 6)));
    expect(run.mock.calls.length).toBe(4);
    view.rerender(panel({ run }, [...agents.slice(0, 4), ...agents.slice(6)]));
    expect(run.mock.calls.length).toBe(4);
    await act(async () => { pending.shift()?.(); });
    expect(run.mock.calls.map(([id]) => id)).toEqual(["worker-0", "worker-1", "worker-2", "worker-3", "worker-6"]);
    expect(pending.length).toBe(4);
    view.unmount();
    await act(async () => { for (const resolve of pending.splice(0)) resolve(); });
    expect(run.mock.calls.length).toBe(5);
  });

  it("counts a dense repeat once as more agents arrive, then slides the 24-hour window", async () => {
    const count = vi.spyOn(scheduleRuns, "countRunsBetween");
    let clock = NOW.getTime();
    const now = () => new Date(clock);
    const template = demoScheduleRows(NOW)[0];
    const trigger = {
      type: "interval", start_at_utc: NOW.toISOString(), every_seconds: 60,
      end_at_utc: new Date(clock + 24 * 3_600_000).toISOString(),
    };
    const run = async (identity: string) => ({
      identity,
      schedules: [{ ...template, identity, trigger, next_due_at_utc: null }],
    });
    const agents = DEMO_SCHEDULE_AGENTS.slice(0, 2);
    const view = render(panel({ run, now }, agents.slice(0, 1)));
    await loaded(view);
    const day = () => view.getByTestId("schedules-glance:day").textContent;
    expect(day()).toContain("1,440");
    count.mockClear();
    view.rerender(panel({ run, now }, agents));
    await waitFor(() => expect(day()).toContain("2,880"));
    expect(count).toHaveBeenCalledTimes(1);
    clock += 60_000;
    view.rerender(panel({ run, now }, agents));
    expect(day()).toContain("2,878");
  });

  it("keeps every schedule selectable when one agent owns many simultaneous repeats", async () => {
    const agent = DEMO_SCHEDULE_AGENTS[0];
    const template = demoScheduleRows(NOW).find(row => row.schedule_id === "sch_heartbeat");
    const run = async (identity: string) => ({
      identity,
      schedules: Array.from({ length: 52 }, (_, index) => ({
        ...template, identity, schedule_id: `check_${index}`, name: `Check ${index}`,
      })),
    });
    const view = render(panel({ run }, [agent]));
    await loaded(view);
    const agenda = view.getByTestId("schedules-agenda");
    expect(agenda.querySelectorAll(".cc-agenda__row:not(.cc-agenda__row--axis)").length).toBe(24);
    expect(agenda.querySelectorAll(".cc-agenda__group").length).toBe(1);
    expect(agenda.querySelectorAll(".cc-agenda__band").length).toBe(24);
    expect(agenda.textContent?.includes("1–24 of 52")).toBe(true);
    fireEvent.change(view.getByLabelText("Select range of schedules"), { target: { value: "2" } });
    expect(agenda.querySelectorAll(".cc-agenda__band").length).toBe(4);
    fireEvent.change(view.getByTestId("schedules-search"), { target: { value: "51 Check" } });
    expect(agenda.querySelectorAll(".cc-agenda__band").length).toBe(1);
    const band = view.getByTestId("schedules-agenda-run:check_51:band");
    fireEvent.click(band.querySelector("text")!);
    expect(view.getByTestId("schedules-detail:check_51").textContent?.includes("Check 51")).toBe(true);
  });

  it("reuses agenda marks while typing but advances the window at the next minute", async () => {
    const format = vi.spyOn(scheduleRuns, "formatRunTime");
    let clock = NOW.getTime();
    const first = new Date(clock + 60_000).toISOString();
    const template = demoScheduleRows(NOW)[0];
    const run = async (identity: string) => ({
      identity,
      schedules: [{
        ...template, identity, schedule_id: "hourly", next_due_at_utc: first,
        trigger: { type: "interval", start_at_utc: first, every_seconds: 3600,
          end_at_utc: new Date(clock + 24 * 3_600_000).toISOString() },
      }],
    });
    const view = render(panel({ run, now: () => new Date(clock) }, [DEMO_SCHEDULE_AGENTS[0]]));
    await loaded(view);
    const marks = () => view.getAllByTestId(/^schedules-agenda-run:hourly:/).length;
    expect(marks()).toBe(24);
    fireEvent.click(view.getByTestId("schedules-new-tool"));
    const message = view.getByTestId("schedule-form-content");
    format.mockClear();
    clock += 15_000;
    fireEvent.change(message, { target: { value: "Check" } });
    // The next-run tile may still format its one title.
    expect(format.mock.calls.length).toBeLessThanOrEqual(1);
    clock += 45_000;
    fireEvent.change(message, { target: { value: "Check queue" } });
    expect(marks()).toBe(23);
    expect((message as HTMLTextAreaElement).value).toBe("Check queue");
  });

  it("scopes details and delete confirmation to the owner even when IDs coincide", async () => {
    const agents = DEMO_SCHEDULE_AGENTS.slice(0, 2);
    const run = vi.fn(async (identity: string, _command: ConsoleScheduleCommand) => ({
      identity,
      schedules: [{ ...demoScheduleRows(NOW)[0], identity, schedule_id: "shared", name: `On ${identity}` }],
    }));
    const identity = agents[1].identity!;
    const view = render(panel({ run }, agents));
    await loaded(view);
    fireEvent.click(view.getByRole("button", { name: new RegExp(`Open On ${identity} for`) }));
    expect(view.getByTestId("schedules-detail:shared").textContent?.includes(`On ${identity}`)).toBe(true);
    fireEvent.click(view.getByTestId("schedules-drawer-close"));
    fireEvent.click(view.getByTestId("schedules-view:list"));
    const group = within(view.getByTestId(`schedules-group:${identity}`));
    const button = group.getByTestId("schedules-delete:shared");
    fireEvent.click(button);
    expect(document.activeElement === group.getByTestId("schedules-delete-cancel:shared")).toBe(true);
    expect(view.getAllByTestId("schedules-delete-confirm:shared").length).toBe(1);
    fireEvent.keyDown(group.getByTestId("schedules-delete-confirm:shared"), { key: "Escape" });
    expect(document.activeElement === group.getByTestId("schedules-delete:shared")).toBe(true);
    expect(run.mock.calls.every(([, command]) => command === "listSchedules")).toBe(true);
    fireEvent.click(button);
    fireEvent.click(group.getByTestId("schedules-delete-confirm:shared"));
    await waitFor(() => expect(run.mock.calls.filter(([, command]) => command === "deleteSchedule")).toHaveLength(1));
    expect(run.mock.calls.find(([, command]) => command === "deleteSchedule")?.[0]).toBe(identity);
  });

  it("preserves a draft but never retargets it when its worker disappears", async () => {
    const { run, calls } = demo();
    const [first, other] = DEMO_SCHEDULE_AGENTS;
    const view = render(panel({ run }, [first, other]));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-new-tool"));
    fireEvent.change(view.getByTestId("schedule-form-content"), { target: { value: "Keep my draft" } });
    view.rerender(panel({ run }, [other]));
    expect((view.getByTestId("schedule-form-save") as HTMLButtonElement).disabled).toBe(true);
    expect(view.getByTestId("schedule-form-error").textContent?.includes("Choose another agent")).toBe(true);
    fireEvent.submit(view.getByTestId(`schedule-form:${first.identity}`));
    expect(calls.some(call => call.command === "createSchedule")).toBe(false);
    fireEvent.change(view.getByTestId("schedule-form-agent"), { target: { value: other.identity } });
    expect((view.getByTestId("schedule-form-content") as HTMLTextAreaElement).value).toBe("Keep my draft");
    expect((view.getByTestId("schedule-form-save") as HTMLButtonElement).disabled).toBe(false);
  });

  it("leads with the next run and counts active and paused schedules", async () => {
    const { run } = demo();
    const view = render(panel({ run }));
    await loaded(view);
    const summary = view.getByTestId("schedules-summary").textContent || "";
    expect(summary.startsWith("9 schedules · 7 active · next: Heartbeat check in")).toBe(true);
    const activeTile = view.getByTestId("schedules-glance:active");
    expect(activeTile.textContent?.includes("7")).toBe(true);
    expect(activeTile.textContent?.includes("of 9")).toBe(true);
    expect(view.getByTestId("schedules-glance:paused").textContent?.includes("2")).toBe(true);
    expect(view.getByTestId("schedules-glance:next").textContent?.includes("Heartbeat check · Health Monitor")).toBe(true);
    // The paused filter scopes the views.
    fireEvent.click(activeTile);
    expect(activeTile.getAttribute("aria-pressed")).toBe("true");
  });

  it("draws the agenda by agent: shapes by kind, the next run in the accent, a dense repeat as a band", async () => {
    const { run } = demo();
    const view = render(panel({ run }));
    await loaded(view);
    expect(view.getByTestId("schedules-view:agenda").getAttribute("aria-pressed")).toBe("true");
    const morning = view.getByTestId("schedules-agenda-run:sch_morning_brief:0");
    expect(morning.getAttribute("data-shape")).toBe("diamond");
    expect(morning.classList.contains("is-live")).toBe(true);
    expect(morning.getAttribute("aria-label")?.startsWith("Morning brief · ")).toBe(true);
    expect(morning.getAttribute("aria-label")?.endsWith("Europe/Paris")).toBe(true);
    expect(view.getByTestId("schedules-agenda-run:sch_inbox_sweep:0").getAttribute("data-shape")).toBe("tick");
    // Tomorrow's once run is beyond the next 24 hours.
    expect(present(view, "schedules-agenda-run:sch_invoice_run:0")).toBe(false);
    expect(view.getByTestId("schedules-agenda-run:sch_heartbeat:band").getAttribute("aria-label")?.startsWith("Heartbeat check · every 10 min")).toBe(true);
    expect(present(view, "schedules-agenda-row:health-monitor")).toBe(true);
    // Paused: hollow, never the accent.
    fireEvent.click(view.getByTestId("schedules-range:week"));
    expect(view.getByTestId("schedules-agenda-run:sch_invoice_run:0").getAttribute("data-shape")).toBe("square");
    const handover = view.getByTestId("schedules-agenda-run:sch_weekend_handover:0");
    expect(handover.getAttribute("data-paused")).toBe("true");
    expect(handover.classList.contains("is-live")).toBe(false);
    // A run opens its schedule in the drawer.
    fireEvent.click(view.getByTestId("schedules-agenda-run:sch_invoice_run:0"), { clientX: 0 });
    fireEvent.keyDown(view.getByTestId("schedules-agenda-run:sch_invoice_run:0"), { key: "Enter" });
    await waitFor(() => expect(present(view, "schedules-detail:sch_invoice_run")).toBe(true));
    const detail = view.getByTestId("schedules-detail:sch_invoice_run");
    expect(detail.textContent?.includes("Run the invoice batch")).toBe(true);
    expect(within(detail).getByRole("heading", { level: 3 }).textContent).toBe("Invoice run");
  });

  it("shows a week of planned runs per hour", async () => {
    const { run } = demo();
    const view = render(panel({ run }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:week"));
    const week = view.getByTestId("schedules-week");
    expect(week.querySelectorAll("tbody tr").length).toBe(7);
    expect((week.querySelector("svg")?.getAttribute("aria-label") || "").includes("planned runs from now through")).toBe(true);
  });

  it("shows a busy hour eight jobs at a time and keeps it distinct from the preview", async () => {
    const due = new Date(NOW.getTime() + 3_600_000).toISOString();
    const run = async (identity: string) => ({
      identity,
      schedules: Array.from({ length: 520 }, (_, index) => ({
        identity, schedule_id: `check_${index}`, name: `Check ${index}`,
        phase: "active", content: "Check the queue", revision: 1,
        trigger: { type: "once", due_at_utc: due }, next_due_at_utc: due,
      })),
    });
    const view = render(panel({ run }, [DEMO_SCHEDULE_AGENTS[0]]));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:week"));
    const hour = view.getByTestId("schedules-hour");
    const jobs = () => within(hour).getAllByTestId(/^schedules-hour-job:/);
    expect(jobs().length).toBe(8);
    expect(hour.textContent).toContain("520 runs · 520 schedules");
    fireEvent.change(view.getByLabelText("Select range of schedules in this hour"), { target: { value: "64" } });
    expect(hour.textContent).toContain("513–520 of 520");
    const last = jobs().at(-1)!;
    const job = last.dataset.testid!.split(":")[1];
    fireEvent.click(last);
    expect(present(view, `schedules-detail:${job}`)).toBe(true);
    expect(last.getAttribute("aria-current")).toBe("true");
    fireEvent.click(view.getByTestId("schedules-drawer-close"));
    const chart = view.getByTestId("schedules-week").querySelector("svg")!;
    fireEvent.focus(chart);
    fireEvent.keyDown(chart, { key: "ArrowRight" });
    expect(jobs().at(-1) === last).toBe(true);
    fireEvent.keyDown(chart, { key: "Enter" });
    expect(hour.textContent).toContain("No runs planned for this hour.");
    fireEvent.change(view.getByTestId("schedules-search"), { target: { value: "Check 519" } });
    expect(jobs().length).toBe(1);
    expect(hour.textContent).toContain("1 run · 1 schedule");
    expect(present(view, "schedules-hour-job:check_519")).toBe(true);
  });

  it("lists schedules by agent with the viewer's actions, and confirms a delete", async () => {
    const { run, calls } = demo();
    const view = render(panel({ run }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:list"));
    const support = view.getByTestId("schedules-group:support");
    expect(within(support).getAllByTestId(/^schedules-row:/).length).toBe(3);
    const sweep = view.getByTestId("schedules-row:sch_inbox_sweep");
    expect(sweep.textContent?.includes("Every 2 hours from")).toBe(true);
    expect(sweep.textContent?.includes("Sends as Coordinator")).toBe(true);
    expect(view.getByTestId("schedules-phase:sch_weekend_handover").textContent).toBe("Paused");
    // Raw keys stay in tooltips.
    expect(sweep.textContent?.includes("sch_inbox_sweep")).toBe(false);

    fireEvent.click(view.getByTestId("schedules-pause:sch_inbox_sweep"));
    await waitFor(() => expect(view.getByTestId("schedules-phase:sch_inbox_sweep").textContent).toBe("Paused"));
    expect(calls.find((call) => call.command === "pauseSchedule")).toEqual({
      identity: "support",
      command: "pauseSchedule",
      params: { schedule_id: "sch_inbox_sweep" },
    });

    await waitFor(() => expect((view.getByTestId("schedules-delete:sch_invoice_run") as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(view.getByTestId("schedules-delete:sch_invoice_run"));
    expect(calls.some((call) => call.command === "deleteSchedule")).toBe(false);
    fireEvent.click(view.getByTestId("schedules-delete-confirm:sch_invoice_run"));
    await waitFor(() => expect(present(view, "schedules-row:sch_invoice_run")).toBe(false));
    expect(calls.filter((call) => call.command === "deleteSchedule").map((call) => call.identity)).toEqual(["billing"]);
  });

  it("creates a schedule from the drawer form for the chosen agent", async () => {
    const { run, calls } = demo();
    const view = render(panel({ run }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:list"));
    fireEvent.click(view.getByTestId("schedules-new"));
    const drawer = view.getByTestId("schedules-drawer");
    expect(within(drawer).getByRole("heading", { level: 3 }).textContent).toBe("New schedule");
    fireEvent.change(within(drawer).getByTestId("schedule-form-agent"), { target: { value: "billing" } });
    const form = view.getByTestId("schedule-form:billing");
    fireEvent.change(within(form).getByTestId("schedule-form-name"), { target: { value: "Ledger check" } });
    fireEvent.change(within(form).getByTestId("schedule-form-content"), { target: { value: "Check the ledger" } });
    fireEvent.submit(form);
    await waitFor(() => expect(present(view, "schedules-drawer")).toBe(false));
    const created = calls.find((call) => call.command === "createSchedule");
    expect(created?.identity).toBe("billing");
    expect(created?.params.content).toBe("Check the ledger");
    expect((created?.params.trigger as { type?: string }).type).toBe("once");
    await waitFor(() => expect(view.getByTestId("schedules-group:billing").textContent?.includes("Ledger check")).toBe(true));
  });

  it("focuses the invalid field even on a repeated submit and clears the error after editing", async () => {
    const { run, calls } = demo();
    const view = render(panel({ run }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-new-tool"));
    const form = view.getByTestId(/^schedule-form:/);
    const at = within(form).getByTestId("schedule-form-at");
    fireEvent.change(within(form).getByTestId("schedule-form-content"), { target: { value: "Check the ledger" } });
    fireEvent.change(at, { target: { value: "2010-02-02T12:30" } });
    for (let i = 0; i < 2; i++) {
      view.getByTestId("schedule-form-save").focus();
      fireEvent.submit(form);
      expect(at).toHaveFocus();
      expect(at).toHaveAccessibleDescription("Pick a time in the future.");
    }
    fireEvent.change(within(form).getByTestId("schedule-form-timing"), { target: { value: "daily" } });
    expect(view.queryByTestId("schedule-form-error")).toBeNull();
    const zone = within(form).getByTestId("schedule-form-timezone");
    fireEvent.change(zone, { target: { value: " " } });
    fireEvent.submit(form);
    expect(zone).toHaveFocus();
    expect(zone).toHaveAccessibleDescription(/Name the time zone/);
    expect(calls.some(call => call.command === "createSchedule")).toBe(false);
  });

  it("keeps the form with the refusal when the gateway refuses a write", async () => {
    const { run } = demo();
    const refusing = vi.fn(async (identity: string, command: ConsoleScheduleCommand, params: Record<string, unknown>) => {
      if (command === "createSchedule") {
        throw Object.assign(new Error("refused"), { rpcError: { code: -32004, message: "refused", data: { kind: "governed_target" } } });
      }
      return run(identity, command, params);
    });
    const view = render(panel({ run: refusing }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-new-tool"));
    const form = view.getByTestId(/^schedule-form:/);
    fireEvent.change(within(form).getByTestId("schedule-form-content"), { target: { value: "Check the queue" } });
    fireEvent.submit(form);
    await waitFor(() => expect(present(view, "schedule-form-error")).toBe(true));
    expect(view.getByTestId("schedule-form-error").textContent).toBe(
      "This agent admits only governed input, which needs you present, so a schedule cannot send to it.",
    );
    expect(present(view, "schedules-drawer")).toBe(true);
  });

  it.each(["saved", "takeover", "refused"])("isolates a late %s response from a newer draft", async outcome => {
    const { run } = demo();
    let finish!: () => void;
    const wait = new Promise<void>(resolve => { finish = resolve; });
    const view = render(panel({ run: async (identity, command, params) => {
      if (command === "updateSchedule") {
        await wait;
        if (outcome !== "saved") throw Object.assign(new Error("refused"), {
          rpcError: { code: -32009, message: "refused", data: {
            kind: outcome === "takeover" ? "sender_takeover_required" : "schedule_revision_conflict", sender: "ops@example.test",
          } },
        });
      }
      return run(identity, command, params);
    } }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:list"));
    fireEvent.click(view.getByTestId("schedules-edit:sch_inbox_sweep"));
    fireEvent.change(view.getByTestId("schedule-form-content"), { target: { value: "First draft" } });
    fireEvent.submit(view.getByTestId("schedule-form:support"));
    expect(view.getByTestId("schedule-form-save")).toHaveTextContent("Saving");
    expect(view.getByTestId("schedule-form-content")).toBeDisabled();
    fireEvent.click(view.getByTestId("schedules-drawer-close"));
    fireEvent.click(view.getByTestId("schedules-new-tool"));
    expect(view.getByTestId("schedule-form-content")).toBeEnabled();
    expect(view.getByTestId("schedule-form-save")).not.toHaveTextContent("Saving");
    fireEvent.change(view.getByTestId("schedule-form-content"), { target: { value: "Second draft" } });
    await act(async () => { finish(); });
    await waitFor(() => expect(view.getByTestId("schedule-form-save")).toBeEnabled());
    expect(view.getByTestId("schedule-form-content")).toHaveValue("Second draft");
    expect(view.queryByTestId("schedule-form-error")).toBeNull();
    expect(view.queryByTestId("schedules-takeover")).toBeNull();
  });

  it("asks before a resume or an edit takes a schedule over from its sender", async () => {
    const { run } = demo();
    const takeover = Object.assign(new Error("takeover"), {
      rpcError: { code: -32009, message: "takeover", data: { kind: "sender_takeover_required", sender: "ops@example.test" } },
    });
    const calls: Array<{ command: ConsoleScheduleCommand; params: Record<string, unknown> }> = [];
    const asking = vi.fn(async (identity: string, command: ConsoleScheduleCommand, params: Record<string, unknown>) => {
      calls.push({ command, params });
      if ((command === "resumeSchedule" || command === "updateSchedule") && params.take_over_sender !== true) throw takeover;
      return run(identity, command, params);
    });
    const view = render(panel({ run: asking }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:list"));

    fireEvent.click(view.getByTestId("schedules-resume:sch_weekend_handover"));
    await waitFor(() => expect(present(view, "schedules-takeover")).toBe(true));
    expect(view.getByTestId("schedules-takeover").textContent?.includes("ops@example.test")).toBe(true);
    expect(view.getByTestId("schedules-phase:sch_weekend_handover").textContent).toBe("Paused");
    // The server did not mutate anything. The prompt must be actionable
    // immediately even if a follow-up list request would be very slow.
    expect(calls.at(-1)?.command).toBe("resumeSchedule");
    expect(view.getByTestId("schedules-takeover-confirm")).toBeEnabled();
    fireEvent.click(view.getByTestId("schedules-takeover-confirm"));
    await waitFor(() => expect(view.getByTestId("schedules-phase:sch_weekend_handover").textContent).toBe("Active"));
    const resumes = calls.filter((call) => call.command === "resumeSchedule");
    expect(resumes.length).toBe(2);
    expect(resumes[1].params.take_over_sender).toBe(true);
    expect(resumes[1].params.expected_revision).toBe(resumes[0].params.expected_revision);
    expect(typeof resumes[0].params.expected_revision).toBe("number");

    await waitFor(() => expect((view.getByTestId("schedules-edit:sch_inbox_sweep") as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(view.getByTestId("schedules-edit:sch_inbox_sweep"));
    const form = view.getByTestId("schedule-form:support");
    fireEvent.change(within(form).getByTestId("schedule-form-content"), { target: { value: "Sweep the inbox now" } });
    fireEvent.submit(form);
    await waitFor(() => expect(present(view, "schedules-takeover")).toBe(true));
    // The edit's question sits in its form.
    expect(within(view.getByTestId("schedules-drawer")).queryByTestId("schedules-takeover") !== null).toBe(true);
    expect(calls.at(-1)?.command).toBe("updateSchedule");
    expect(view.getByTestId("schedules-takeover-confirm")).toBeEnabled();
    fireEvent.click(view.getByTestId("schedules-takeover-confirm"));
    await waitFor(() => expect(present(view, "schedules-drawer")).toBe(false));
    const updates = calls.filter((call) => call.command === "updateSchedule");
    expect(updates.map((call) => call.params.take_over_sender === true)).toEqual([false, true]);
    expect(updates[1].params.content).toBe("Sweep the inbox now");
  });

  it("counts an agent whose list it may not read, and says when a read failed", async () => {
    const { run } = demo({ refuse: ["billing"] });
    const failing = vi.fn(async (identity: string, command: ConsoleScheduleCommand, params: Record<string, unknown>) => {
      if (identity === "health-monitor") throw new Error("network down");
      return run(identity, command, params);
    });
    const view = render(panel({ run: failing }));
    await loaded(view);
    expect(view.getByTestId("schedules-summary").textContent?.includes("1 agent not readable")).toBe(true);
    await waitFor(() => expect(present(view, "schedules-panel-error")).toBe(true));
    expect(view.getByTestId("schedules-panel-error").textContent).toBe("Couldn't refresh the schedules of 1 agent.");
    expect(view.getByTestId("schedules-panel-error").getAttribute("role")).toBe("alert");
  });

  it("offers no changes on a read-only console", async () => {
    const { run } = demo();
    const view = render(panel({ run, readOnly: true }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:list"));
    expect(present(view, "schedules-new")).toBe(false);
    expect(present(view, "schedules-new-tool")).toBe(false);
    expect(present(view, "schedules-pause:sch_inbox_sweep")).toBe(false);
    expect(view.getByTestId("schedules-group:support").textContent?.includes("read-only")).toBe(true);
  });

  it("offers no changes to an agent the viewer may message but whose schedules they may not manage", async () => {
    const { run } = demo();
    const agents = DEMO_SCHEDULE_AGENTS.map((agent) => (agent.identity === "support"
      ? { ...agent, affordances: { ...agent.affordances, can_manage_schedules: false } }
      : agent));
    const view = render(panel({ run, accessEnforcing: true }, agents));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:list"));
    expect(present(view, "schedules-pause:sch_inbox_sweep")).toBe(false);
    expect(present(view, "schedules-pause:sch_weekday_triage")).toBe(false);
    expect(view.getByTestId("schedules-group:support").textContent
      ?.includes("You may message this agent but not change its schedules.")).toBe(true);
    // An agent whose schedules the viewer manages keeps its actions.
    expect(present(view, "schedules-pause:sch_monday_summary")).toBe(true);
  });

  it("explains a console without a schedule host and reads nothing", () => {
    const { run } = demo();
    const view = render(panel({ run, offer: { list: false, write: false } }));
    expect(view.getByTestId("schedules-not-set-up").textContent?.includes("Schedules aren't set up on this console.")).toBe(true);
    expect(view.getByRole("heading", { level: 2 }).textContent).toBe("Schedules");
    expect(run.mock.calls.length).toBe(0);
  });

  it("says in words when a schedule is paused because its agent is archived", async () => {
    const row = (extra: Record<string, unknown>) => ({
      identity: "support",
      name: "Inbox sweep",
      content: "Sweep the shared inbox.",
      trigger: { type: "interval", start_at_utc: "2026-05-04T05:30:00Z", every_seconds: 7200 },
      phase: "paused",
      revision: 1,
      sender: "console:shared",
      next_due_at_utc: null,
      ...extra,
    });
    const run = vi.fn(async (identity: string) => ({
      identity,
      schedules: identity === "support"
        ? [row({ schedule_id: "sch_for_agent", paused_for_target: true }), row({ schedule_id: "sch_by_name" })]
        : [],
    }));
    const view = render(panel({ run }));
    await loaded(view);
    fireEvent.click(view.getByTestId("schedules-view:list"));
    await waitFor(() => expect(present(view, "schedules-row:sch_by_name")).toBe(true));

    expect(view.getByTestId("schedules-phase:sch_for_agent").textContent).toBe("Paused");
    expect(view.getByTestId("schedules-pause-reason:sch_for_agent").textContent?.includes("Paused because its agent is archived")).toBe(true);
    expect(present(view, "schedules-pause-reason:sch_by_name")).toBe(false);

    // Its detail says when it runs again.
    fireEvent.click(within(view.getByTestId("schedules-row:sch_for_agent")).getByRole("button", { name: /^Inbox sweep, / }));
    await waitFor(() => expect(present(view, "schedules-detail:sch_for_agent")).toBe(true));
    expect(
      view.getByTestId("schedules-detail:sch_for_agent").textContent?.includes(
        "Paused because its agent is archived. It resumes when the agent is unarchived.",
      ),
    ).toBe(true);
  });
});
