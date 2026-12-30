import { describe, expect, it } from "vitest";

import { createActivityLedger } from "../../lib/activity-ledger";
import type { ConsoleFrame } from "../../types";
import { buildActivityEntries } from "./activity-model";
import {
  PROBLEMS_LANE,
  QUIETER_LANE,
  buildLaneModel,
  STORY_FILTERS,
  buildStory,
  createActivityWindow,
  createLaneProjection,
  createStoryProjection,
  entryPassesFilter,
  filterCounts,
  fitLaneTime,
  foldFacts,
  storyRows,
  todayBins,
  todayWindow,
  turnFacts,
  turnForSpan,
  turnOutcomeWords,
  type StoryFold,
  type StoryTurn,
} from "./story-model";

const NOW = Date.parse("2026-11-01T10:30:00Z");
let serial = 0;
function frame(identity: string, event: string, minutesAgo: number, data: Record<string, unknown> = {}, extra: Partial<ConsoleFrame> = {}): ConsoleFrame {
  serial += 1;
  return { id: `s-${serial}`, event, identity, timestampMs: NOW - minutesAgo * 60_000, sourceKind: "console_event", data, ...extra };
}
function turn(identity: string, run: string, startedAgo: number, endedAgo: number | null, outcome: "ok" | "failed" = "ok"): ConsoleFrame[] {
  const frames = [
    frame(identity, "user_input", startedAgo, { content: `Work for ${identity}`, origin: "console:pane-1", origin_kind: "operator" }, { interactionId: `turn-${run}` }),
    frame(identity, "run_started", startedAgo, { run_id: run }, { runId: run, interactionId: `turn-${run}` }),
  ];
  if (endedAgo !== null) {
    frames.push(outcome === "ok"
      ? frame(identity, "interaction_complete", endedAgo, { result: "Done." }, { runId: run, interactionId: `turn-${run}` })
      : frame(identity, "interaction_failed", endedAgo, { error_report: { class: "llm", message: "The provider timed out." } }, { runId: run, interactionId: `turn-${run}` }));
  }
  return frames;
}
const nameOf = (key: string) => key.charAt(0).toUpperCase() + key.slice(1);

describe("Today's windows", () => {
  it("covers the day from local midnight, or the last 3 hours or hour, in about 12 to 24 bins", () => {
    const day = todayWindow("day", NOW);
    expect(new Date(day.start).getHours()).toBe(0);
    expect(new Date(day.start).getMinutes()).toBe(0);
    expect(day.end).toBe(NOW);
    expect(todayWindow("1h", NOW)).toEqual({ start: NOW - 3_600_000, end: NOW });
    const hour = todayBins("1h", todayWindow("1h", NOW));
    expect(hour.binMs).toBe(5 * 60_000);
    expect(hour.bins).toBe(12);
    const threeHours = todayBins("3h", todayWindow("3h", NOW));
    expect(threeHours.binMs).toBe(15 * 60_000);
    expect(todayBins("day", { start: NOW - 80 * 60_000, end: NOW }).binMs).toBe(5 * 60_000);
  });
});

describe("span pairing", () => {
  it("draws a turn from its start to its end, open turns as live, failed turns as failed, with the tool calls inside", () => {
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 0 });
    const frames = [
      ...turn("billing", "run-done", 30, 25),
      ...turn("billing", "run-failed", 20, 19, "failed"),
      ...turn("orders", "run-open", 10, null),
      ...[25, 30, 27, 24, 31].map(time => frame("billing", "tool_execution_started", time, { name: "check", id: "check-" + time })),
      frame("orders", "tool_call_requested", 9, { name: "pull_export", id: "call-1" }, { runId: "run-open", interactionId: "turn-run-open" }),
      frame("orders", "tool_execution_started", 9, { name: "pull_export", id: "call-1" }, { runId: "run-open" }),
    ];
    ledger.ingestMany(frames);
    const window = todayWindow("1h", NOW);
    const model = buildLaneModel({
      entries: buildActivityEntries(frames),
      runs: ledger.runSpans(null, { sinceMs: window.start, untilMs: window.end }),
      tools: ledger.toolSpans(null, { sinceMs: window.start, untilMs: window.end }),
      window,
      nameOf,
      isLive: (agent) => ledger.hasOpenRun(agent),
    });
    const byRun = new Map(model.spans.map((span) => [span.runId, span]));
    expect(byRun.get("run-done")?.state).toBe("done");
    expect(byRun.get("run-done")?.start).toBe(NOW - 30 * 60_000);
    expect(byRun.get("run-done")?.end).toBe(NOW - 25 * 60_000);
    expect(byRun.get("run-done")?.ticks).toEqual([30, 27, 25].map(time => NOW - time * 60_000));
    expect(byRun.get("run-failed")?.ticks).toEqual([]);
    expect(byRun.get("run-failed")?.state).toBe("failed");
    expect(byRun.get("run-open")?.state).toBe("live");
    expect(byRun.get("run-open")?.end).toBeUndefined();
    expect(byRun.get("run-open")?.ticks).toEqual([NOW - 9 * 60_000]);
    expect(model.lanes.find((lane) => lane.id === "orders")?.live).toBe(true);
    // The failure lines up on the problems lane.
    expect(model.problems.map((mark) => [mark.lane, mark.shape])).toEqual([[PROBLEMS_LANE, "diamond"]]);
  });

  it("keeps the busiest twelve lanes and folds the rest into one", () => {
    const frames = Array.from({ length: 15 }, (_, index) => frame(`agent${String(index).padStart(2, "0")}`, "member_ready", 5 + index));
    // agent00 is the busiest.
    frames.push(frame("agent00", "member_ready", 3), frame("agent00", "member_ready", 2));
    const window = todayWindow("1h", NOW);
    const model = buildLaneModel({ entries: buildActivityEntries(frames), runs: [], tools: [], window, nameOf });
    expect(model.lanes.length).toBe(13);
    expect(model.lanes[0].id).toBe("agent00");
    const folded = model.lanes[12];
    expect(folded.id).toBe(QUIETER_LANE);
    expect(folded.label).toBe("+3 quieter agents");
    expect(model.quieter.length).toBe(3);
  });

  it("counts every working agent and keeps handoffs between folded agents on the chart", () => {
    const ids = Array.from({ length: 520 }, (_, i) => `worker-${String(i).padStart(3, "0")}`);
    const frames = ids.map(id => frame(id, "member_ready", 10));
    frames.push(frame(ids[519], "tool_call_requested", 8, {
      name: "send_message", id: "c-1", args: { to: ids[518], body: "Ticket 1" },
    }, { interactionId: "t-1" }));
    const events = buildActivityEntries(frames);
    const input = {
      entries: events, runs: [], tools: [], window: todayWindow("1h", NOW), nameOf,
      isLive: (agent: string) => Number(agent.slice(-3)) % 4 === 0,
      maxLanes: 8,
    };
    const last = buildLaneModel({ ...input, page: 200 });
    expect(last.working).toBe(130);
    expect(last.page).toBe(64);
    expect(last.pages).toBe(65);
    expect(last.quieter.length).toBe(512);
    expect(last.lanes.map(lane => lane.agent)).toContain(ids[518]);
    const middle = buildLaneModel({ ...input, page: 15 });
    expect(middle.links.map(link => [link.from, link.to])).toEqual([[QUIETER_LANE, QUIETER_LANE]]);
    const located = buildLaneModel({ ...input, pinned: [ids[518]], page: 0 });
    expect(located.lanes[0].id).toBe(ids[518]);
    expect(located.links[0].to).toBe(ids[518]);
    expect(located.lanes).toHaveLength(9);
    expect(located.working).toBe(last.working);
    const quiet = buildLaneModel({ ...input, pinned: ["new-agent"], page: 0 });
    expect(quiet.lanes[0].id).toBe("new-agent");
    expect(quiet.active).toBe(520);
  });

  it("keeps handoffs to quiet recipients visible without inflating the active count", () => {
    const frames = Array.from({ length: 519 }, (_, i) =>
      frame("intake", "tool_call_requested", 8, {
        name: "send_message", id: `c-${i}`, args: { to: `worker-${i}`, body: `Ticket ${i}` },
      }),
    );
    const input = {
      entries: buildActivityEntries(frames), runs: [], tools: [], window: todayWindow("1h", NOW),
      nameOf, maxLanes: 9, page: 0,
    };
    const project = createLaneProjection();
    const model = project(input);
    expect(model.active).toBe(1);
    expect(model.ranked).toHaveLength(520);
    expect(model.lanes[0].id).toBe("intake");
    expect(model.links).toHaveLength(519);
    expect(model.links.filter(link => link.to === QUIETER_LANE)).toHaveLength(511);
    expect(project({ ...input, summaryOnly: true })).toEqual({ ...model, links: [] });
    const replied = buildActivityEntries([frame("worker-55", "member_ready", 7), ...frames]);
    expect(project({ ...input, entries: replied }).active).toBe(2);

    const sent = input.entries[0];
    const skipped = [
      { ...sent, refused: true },
      { ...sent, target: "intake" },
      { ...sent, target: undefined },
    ];
    expect(project({ ...input, entries: skipped })).toMatchObject({ ranked: ["intake"], active: 1, links: [] });
  });

  it("connects a message's sender and recipient lanes", () => {
    const frames = [
      frame("intake", "tool_call_requested", 8, { name: "send_message", id: "c-1", args: { to: "billing", body: "Ticket 1" } }, { interactionId: "t-1" }),
      frame("billing", "member_ready", 7),
    ];
    const window = todayWindow("1h", NOW);
    const model = buildLaneModel({ entries: buildActivityEntries(frames), runs: [], tools: [], window, nameOf });
    expect(model.links.map((link) => [link.from, link.to])).toEqual([["intake", "billing"]]);
  });
});

describe("the story", () => {
  it("keeps a turn as one row: who asked, what it did, how it ended", () => {
    const frames = [
      ...turn("intake", "run-1", 12, 10),
      frame("intake", "tool_call_requested", 11, { name: "send_message", id: "m-1", args: { to: "billing", body: "Ticket 1" } }, { interactionId: "turn-run-1" }),
      frame("intake", "tool_call_requested", 11, { name: "send_message", id: "m-2", args: { to: "billing", body: "Ticket 2" } }, { interactionId: "turn-run-1" }),
    ];
    const rows = storyRows(buildStory(buildActivityEntries(frames), { nameOf }));
    expect(rows.length).toBe(1);
    const row = rows[0] as StoryTurn;
    expect(row.kind).toBe("turn");
    expect(row.request?.frame.event).toBe("user_input");
    expect(row.outcome?.frame.event).toBe("interaction_complete");
    expect(turnFacts(row, nameOf)).toEqual(["messaged Billing 2 times"]);
    expect(turnOutcomeWords(row)?.text).toBe("replied");
  });

  it("folds a run of one agent's quiet rows, and never folds a problem away", () => {
    const frames = [
      frame("orders", "tool_call_requested", 40, { name: "pull_export", id: "a" }),
      frame("orders", "tool_call_requested", 39, { name: "pull_export", id: "b" }),
      frame("orders", "tool_call_requested", 38, { name: "pull_export", id: "c" }),
      frame("orders", "tool_execution_timed_out", 37, { name: "pull_export", id: "d", timeout_ms: 4000 }),
      frame("orders", "tool_call_requested", 36, { name: "pull_export", id: "e" }),
    ];
    const rows = storyRows(buildStory(buildActivityEntries(frames), { nameOf }));
    expect(rows.map((row) => row.kind)).toEqual(["event", "event", "fold"]);
    expect(rows[1].severity).toBe("warn");
    const fold = rows[2] as StoryFold;
    expect(fold.rows.length).toBe(3);
    expect(foldFacts(fold, nameOf)).toEqual(["3 tool calls"]);
  });

  it("filters to problems and searches the words", () => {
    const frames = [
      ...turn("shipping", "run-x", 15, 14, "failed"),
      ...turn("billing", "run-y", 13, 12),
      frame("insights", "budget_warning", 11, { budget_type: "tokens", percent: 0.85 }),
    ];
    const entries = buildActivityEntries(frames);
    const problems = storyRows(buildStory(entries, { filter: "problems", nameOf }));
    expect(problems.map((row) => row.severity).sort()).toEqual(["crit", "warn"]);
    const found = storyRows(buildStory(entries, { query: "billing", nameOf }));
    expect(found.length).toBe(1);
    expect(found[0].kind === "turn" && found[0].actor).toBe("billing");
  });
});

describe("Today's live story", () => {
  it("keeps an inclusive newest-first window stable until an event crosses either edge", () => {
    const select = createActivityWindow();
    const entries = buildActivityEntries([0, 1, 1, 2, 5].map((ago, index) => frame("agent" + index, "member_ready", ago)));
    const range = { start: NOW - 120_000, end: NOW - 60_000 };
    const middle = select(entries, range);
    expect(middle).toEqual(entries.slice(1, 4));
    expect(select(entries, { start: range.start - 5, end: range.end + 1 })).toBe(middle);
    // A just-arrived live frame can precede the ledger's clock update.
    // The visible rows are unchanged until that frame enters the range.
    const extra = buildActivityEntries([frame("later", "member_ready", -1)]);
    expect(select([...extra, ...entries], range)).toBe(middle);
    expect(select([...entries, { ...entries[4], atMs: NOW - 7 * 60_000 }], range)).toBe(middle);
    const changed = [...entries];
    changed[1] = { ...changed[1], title: "Revised" };
    expect(select(changed, range)).not.toBe(middle);
    expect(select(entries, { start: range.start + 1, end: range.end })).toEqual(entries.slice(1, 3));
    expect(select(entries, { start: NOW + 1, end: NOW + 4 })).toEqual([]);
    expect(select(entries, todayWindow("3h", NOW))).toBe(entries);
  });

  it("moves a turn between hours, refolds quiet rows and expires old members without regrouping other hours", () => {
    const project = createStoryProjection();
    const before = buildActivityEntries([
      ...turn("orders", "old", 190, 188),
      ...turn("support", "middle", 115, 114),
      ...turn("billing", "long", 80, null),
      ...turn("billing", "normal", 79, 78),
      ...turn("billing", "recent", 77, 76),
    ]);
    const first = project(before);
    const fixed = first.find(hour => hour.rows.some(row => row.actor === "orders"))!;
    expect(fixed).toBeDefined();
    expect(storyRows(first).some(row => row.kind === "fold")).toBe(true);
    const end = buildActivityEntries([
      frame("billing", "interaction_failed", 1, { error_report: { class: "llm", message: "Failed" } },
        { runId: "long", interactionId: "turn-long" }),
    ]);
    const completed = [...end, ...before];
    const moved = project(completed);
    expect(moved).toEqual(buildStory(completed));
    expect(moved.find(hour => hour.key === fixed.key)).toBe(fixed);
    expect(storyRows(moved).some(row => row.kind === "fold")).toBe(false);
    const corrected = completed.map(entry => entry.actor === "support" ? { ...entry, title: "Revised" } : entry);
    const revised = project(corrected);
    expect(revised).toEqual(buildStory(corrected));
    expect(revised.find(hour => hour.key === fixed.key)).toBe(fixed);
    const latest = buildActivityEntries([frame("sales", "member_ready", -80)]);
    const rolling = [...latest, ...corrected.slice(0, -2)];
    const next = project(rolling);
    expect(next).toEqual(buildStory(rolling));
    expect(next.find(hour => hour.rows.some(row => row.actor === "billing" && row.severity === "crit")))
      .toBe(moved.find(hour => hour.rows.some(row => row.actor === "billing" && row.severity === "crit")));
    for (let i = rolling.length; i >= 0; i--) {
      const current = rolling.slice(0, i);
      expect(project(current)).toEqual(buildStory(current));
    }
    expect(first).toEqual(buildStory(before));
    expect(moved).toEqual(buildStory(completed));
  });

  it("reconciles partial turns, reordered ties and a late failure without changing the prior snapshot", () => {
    const story = createStoryProjection();
    const before = buildActivityEntries([
      ...turn("orders", "complete", 75, 58),
      ...turn("billing", "late", 55, null),
      frame("billing", "tool_call_requested", 42, { name: "check", id: "c1" }, { interactionId: "turn-late" }),
      frame("billing", "tool_call_requested", 42, { name: "verify", id: "c2" }, { interactionId: "turn-late" }),
      frame("intake", "member_ready", 10),
    ]);
    const first = story(before);
    const original = buildStory(before);
    const orderRow = (hours: typeof first) => storyRows(hours).find(row => row.actor === "orders");
    expect(story(before.slice())).toBe(first);
    const failed = buildActivityEntries([frame("billing", "interaction_failed", 1, {
      error_report: { class: "llm", message: "Timed out." },
    }, { runId: "late", interactionId: "turn-late" })]);
    const after = [...failed, ...before];
    const next = story(after);
    expect(next).toEqual(buildStory(after));
    expect(orderRow(next)).toBe(orderRow(first));
    expect(storyRows(next)[0].severity).toBe("crit");
    for (const events of [after, [...after].reverse(), after.slice(1, 5), before, [], after]) {
      const counts = filterCounts(events);
      for (const { id } of STORY_FILTERS) {
        expect(counts[id]).toBe(events.filter(entry => entryPassesFilter(entry, id)).length);
        const options = { filter: id };
        expect(story(events, options)).toEqual(buildStory(events, options));
      }
      for (const query of ["check", "billing", "verify", "absent", ""]) {
        expect(story(events, { query })).toEqual(buildStory(events, { query }));
      }
    }
    expect(first).toEqual(original);
  });
});

describe("fitting the chart to activity", () => {
  const window = todayWindow("3h", NOW);
  const empty = buildLaneModel({ entries: [], runs: [], tools: [], window, nameOf });
  const start = NOW - 60 * 60_000;
  const span = { id: "s", label: "Check", agent: "intake", lane: "intake", ticks: [], start, state: "live" } as const;

  it("uses the full duration of open and completed turns, even at the edge of the window", () => {
    const open = fitLaneTime({ ...empty, spans: [{ ...span, ticks: [] }] }, window)!;
    expect(open.start).toBeLessThan(start);
    expect(open.end).toBe(NOW);
    const beginning = fitLaneTime({
      ...empty, spans: [{ ...span, start: window.start, end: window.start + 1, ticks: [], state: "done" }],
    }, window)!;
    expect(beginning).toEqual({ start: window.start, end: window.start + 120_000 });
    expect(fitLaneTime({ ...empty, spans: [{ ...span, ticks: [], start: window.start }] }, window)).toBeNull();
  });

  it("keeps off-page handoffs, lifecycle events and problems inside the axis", () => {
    const frames = [
      frame("intake", "tool_call_requested", 31, { name: "send_message", id: "c", args: { to: "quiet" } }),
      frame("billing", "member_ready", 25),
      frame("intake", "interaction_failed", 17),
    ];
    const model = buildLaneModel({ entries: buildActivityEntries(frames), runs: [], tools: [], window, nameOf, maxLanes: 1, page: 0 });
    const fit = fitLaneTime(model, window)!;
    expect(fit.start).toBeLessThan(NOW - 31 * 60_000);
    expect(fit.end).toBeGreaterThan(NOW - 17 * 60_000);
    expect(fit.end - fit.start).toBeLessThan(17 * 60_000);
    expect(fitLaneTime(empty, window)).toBeNull();
    expect(fitLaneTime({ ...empty, links: model.links }, window)).toBeNull();
  });
});

describe("paging Today's lanes", () => {
  it("keeps live counts and page membership without computing marks while closed", () => {
    const project = createLaneProjection();
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 0 });
    const frames = Array.from({ length: 520 }, (_, i) => turn("agent-" + i, "shared", 50, 20)).flat();
    ledger.ingestMany(frames);
    const input = {
      entries: buildActivityEntries(frames), runs: ledger.runSpans(null), tools: ledger.toolSpans(null),
      window: todayWindow("1h", NOW), nameOf, maxLanes: 9, page: 17,
      isLive: (agent: string) => agent.endsWith("0"),
    };
    const open = project(input);
    const closed = project({ ...input, summaryOnly: true });
    expect(closed).toEqual({ ...open, spans: [], links: [], marks: [], problems: [] });
    expect(closed.working).toBe(52);
    const updated = { ...input, workingAgents: ["new-0"] };
    expect(project({ ...updated, summaryOnly: true })).toMatchObject({ active: 521, working: 53, page: 17 });
    expect(project(updated)).toEqual(buildLaneModel(updated));
  });

  it("keeps all folded work, reuses labels on page changes, and refreshes late ticks and revised runs", () => {
    const project = createLaneProjection();
    const frames = Array.from({ length: 10 }, (_, index) => turn("agent-" + index, "shared", 50, 20)).flat();
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 0 });
    ledger.ingestMany(frames);
    let lookups = 0;
    const input = {
      entries: buildActivityEntries(frames), runs: ledger.runSpans(null), tools: ledger.toolSpans(null),
      nameOf: (key: string) => { lookups++; return nameOf(key); }, maxLanes: 3, page: 0,
      window: todayWindow("1h", NOW), pinned: ["agent-8"],
    };
    const first = project(input);
    expect(new Set(first.spans.map(span => span.id)).size).toBe(10);
    expect(first.spans.filter(span => span.lane === QUIETER_LANE)).toHaveLength(7);
    expect(first.lanes[0].agent).toBe("agent-8");
    const initialLookups = lookups;
    const next = project({ ...input, page: 1, pinned: ["agent-8"] });
    expect(lookups).toBe(initialLookups);
    expect(next).toEqual(buildLaneModel({ ...input, page: 1 }));
    const revised = {
      ...input,
      runs: input.runs.map(run => run.identity === "agent-8" ? { ...run, outcome: "failed" as const } : run),
      tools: [{ identity: "agent-8", key: "t", startMs: NOW - 25 * 60_000 }],
    };
    const after = project(revised);
    expect(after).toEqual(buildLaneModel(revised));
    const pinned = after.spans.find(span => span.agent === "agent-8");
    expect(pinned?.ticks).toHaveLength(1);
    expect(pinned?.state).toBe("failed");
    expect(first.spans.find(span => span.agent === "agent-8")?.ticks).toEqual([]);
    const shrunk = { ...revised, nameOf: (id: string) => "Renamed " + id, window: todayWindow("1h", NOW - 30 * 60_000) };
    expect(project(shrunk)).toEqual(buildLaneModel(shrunk));
  });

  it("matches an incomplete run by ID without attaching a different turn's request", () => {
    const entries = buildActivityEntries([
      ...turn("orders", "later", 15, 5),
      frame("orders", "interaction_complete", 18, { result: "First result" }, { runId: "earlier" }),
    ]);
    const result = turnForSpan(entries, { agent: "orders", runId: "earlier" });
    expect(result?.entries).toHaveLength(1);
    expect(result?.outcome?.snippet).toBe("First result");
    expect(result?.request).toBeUndefined();
    expect(turnForSpan(entries, { agent: "orders", runId: "unknown" })).toBeUndefined();
    expect(turnForSpan(entries, { agent: "orders" })).toBeUndefined();
  });
});
