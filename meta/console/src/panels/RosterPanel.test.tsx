import { renderToStaticMarkup } from "react-dom/server";
import { act, fireEvent, render, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ConsoleAgent } from "../types";
import { agentDirectoryEntry, prepareRosterNames } from "../lib/agents";
import { ActivityLedgerProvider, createActivityLedger } from "../lib/activity-ledger";
import { RosterPanel, rosterActivity, rosterDotTone, rosterHealthChip, rosterStatus } from "./RosterPanel";
import { agentHealth } from "../lib/agent-status";
import { AgentDirectoryProvider, createAgentDirectory } from "../../../packages/console-components/src/panel-kit";

// DOM assertions compare booleans and strings, never elements.

const NOW = Date.now();

beforeEach(() => {
  localStorage.clear();
});

function agent(overrides: Partial<ConsoleAgent> & { member_id: string; label: string }): ConsoleAgent {
  return {
    agent_id: overrides.member_id,
    identity: overrides.member_id,
    kind: "identity",
    state: "active",
    ...overrides,
  } as ConsoleAgent;
}

const coordinator = agent({
  member_id: "identity:coordinator",
  label: "Coordinator",
  role: "coordinator",
  session_id: "session-01JBX4N0Q3T9K2W8Y6ZR5M7C1D",
  generation: 4,
  wired_to: ["identity:analyst", "identity:unknown-peer"],
  progress: { run_state: "run_open", in_flight_work: 1, last_progress_at_ms: NOW - 2 * 60_000, last_progress_event: "execution_advanced", health: "healthy" },
  affordances: { can_respawn: true, can_retire: true },
});
const analyst = agent({
  member_id: "identity:analyst",
  label: "Research Analyst",
  role: "analyst",
  response_phase: "tool-executing",
  progress: { run_state: "run_open", in_flight_work: 2, last_progress_at_ms: NOW - 40_000, last_progress_event: "execution_advanced", health: "healthy" },
});
const writer = agent({
  member_id: "identity:writer",
  label: "Docs Writer",
  role: "writer",
  progress: { run_state: "run_open", in_flight_work: 1, last_progress_at_ms: NOW - 47 * 60_000, last_progress_event: "execution_advanced", health: "wedged" },
});
const monitor = agent({ member_id: "identity:monitor", label: "Nightly Monitor", role: "monitor", state: "retired", group: "internal" });
const idler = agent({
  member_id: "identity:idler",
  label: "Idle Ivy",
  role: "assistant",
  progress: { run_state: "idle", in_flight_work: 0, last_progress_at_ms: NOW - 5 * 60_000, last_progress_event: "became_idle", health: "healthy" },
});

function renderRoster(agents: ConsoleAgent[], extra: Partial<Parameters<typeof RosterPanel>[0]> = {}) {
  const handlers = {
    onSelect: vi.fn(),
    onChat: vi.fn(),
    onDetails: vi.fn(),
    onLifecycle: vi.fn(),
  };
  // The directory the console builds: names as the sidebar shows them.
  const directory = createAgentDirectory(agents.map(agentDirectoryEntry));
  const view = render(
    <AgentDirectoryProvider directory={directory}>
      <RosterPanel agents={agents} canResetLifecycle {...handlers} {...extra} />
    </AgentDirectoryProvider>,
  );
  return { view, ...handlers };
}

function hit(row: HTMLElement): HTMLElement {
  return row.querySelector(".cc-entity__hit") as HTMLElement;
}

describe("Roster words", () => {
  it("says what an agent is doing instead of raw run states", () => {
    expect(rosterActivity(coordinator)).toBe("working");
    expect(rosterActivity(analyst)).toBe("running a tool");
    expect(rosterActivity({ ...analyst, response_phase: "generating" })).toBe("writing a reply");
    expect(rosterActivity({ ...coordinator, progress: { ...coordinator.progress!, in_flight_work: 3 } })).toBe("working on 3 tasks");
    expect(rosterActivity({ ...coordinator, progress: { ...coordinator.progress!, run_state: "idle", in_flight_work: 0 } })).toBe("idle");
    expect(rosterActivity(monitor)).toBe("retired");
    // A stalled agent's run is still open; it is not "working".
    expect(rosterActivity(writer)).toBe("stalled");
  });

  it("shows a repair hold even when the last run was busy or stalled", () => {
    for (const agent of [analyst, writer]) {
      const held = { ...agent, state: "needs_repair" };
      expect(rosterActivity(held)).toBe("needs repair");
      expect(rosterHealthChip(held)).toEqual({ label: "Needs repair", tone: "warn" });
      expect(rosterDotTone(held)).toBe("warn");
    }
  });

  it("raises a chip only for health problems and never tones status with the accent", () => {
    expect(rosterHealthChip(coordinator)).toBe(null);
    expect(rosterHealthChip(writer)).toEqual({ label: "Stalled", tone: "crit" });
    expect(rosterHealthChip({ ...coordinator, progress: { ...coordinator.progress!, health: "degraded" } })).toEqual({ label: "Degraded", tone: "warn" });
    expect(rosterHealthChip(monitor)).toBe(null);
    expect(rosterDotTone(coordinator)).toBe("ok");
    expect(rosterDotTone(writer)).toBe("crit");
    expect(rosterDotTone(monitor)).toBe("neutral");
  });

  it("gives a busy agent whose health the team cannot judge the live Working pill, never Unknown", () => {
    const busy = { ...analyst, progress: { ...analyst.progress!, health: "unknown" } };
    expect(rosterStatus(agentHealth(busy), busy, true)).toEqual({ word: "Working", tone: "live" });
    expect(rosterStatus(agentHealth(idler), idler, false)).toEqual({ word: "Idle", tone: "neutral" });
    expect(rosterStatus(agentHealth(writer), writer, false)).toEqual({ word: "Stalled", tone: "crit" });
    expect(rosterStatus(agentHealth(monitor), monitor, false)).toEqual({ word: "Retired", tone: "neutral" });
  });
});

describe("RosterPanel", () => {
  it("lists agents by name with role and activity, and keeps keys out of the rows", () => {
    const { view } = renderRoster([coordinator, analyst, writer, monitor]);
    const row = view.getByTestId("roster-row:identity:analyst");
    expect(hit(row).tagName).toBe("BUTTON");
    expect(row.textContent?.includes("Research Analyst")).toBe(true);
    expect(row.textContent?.includes("Analyst · running a tool")).toBe(true);
    expect(row.textContent?.includes("identity:analyst")).toBe(false);
    expect(row.querySelector(".cc-entity__title [title]")?.getAttribute("title")).toBe("identity:analyst");
    expect(view.getByTestId("roster-row:identity:writer").textContent?.includes("Stalled")).toBe(true);
    expect(view.getByTestId("roster-row:identity:writer").getAttribute("data-health")).toBe("wedged");
    const summary = view.getByTestId("roster-summary");
    expect(summary.classList.contains("cc-panel-head__sub")).toBe(true);
    expect(summary.textContent).toBe("3 agents on team · 2 working · 1 needs attention · 1 retired");
    expect(summary.querySelector('[data-tone="live"]')?.textContent?.includes("2 working")).toBe(true);
  });

  it("answers the first question at a glance and filters by a figure", () => {
    const { view } = renderRoster([coordinator, analyst, writer, idler, monitor]);
    expect(view.getByTestId("roster-glance:agents").textContent?.includes("4")).toBe(true);
    expect(view.getByTestId("roster-glance:working").textContent?.includes("2")).toBe(true);
    expect(view.getByTestId("roster-glance:idle").textContent?.includes("1")).toBe(true);
    const attention = view.getByTestId("roster-glance:attention");
    expect(attention.getAttribute("data-tone")).toBe("crit");
    expect(attention.textContent?.includes("1 stalled")).toBe(true);

    fireEvent.click(view.getByTestId("roster-glance:working"));
    expect(view.getByTestId("roster-glance:working").getAttribute("aria-pressed")).toBe("true");
    expect(view.queryByTestId("roster-row:identity:idler") === null).toBe(true);
    expect(view.queryByTestId("roster-row:identity:analyst") !== null).toBe(true);
    // The filter shows as a chip the viewer can clear.
    fireEvent.click(view.getByTestId("roster-filter:working"));
    expect(view.queryByTestId("roster-row:identity:idler") !== null).toBe(true);
  });

  it("switches between cards and a list and keeps the choice", () => {
    const { view } = renderRoster([coordinator, analyst, writer]);
    fireEvent.click(view.getByTestId("roster-view:cards"));
    expect(view.getByTestId("roster-view:cards").getAttribute("aria-pressed")).toBe("true");
    const card = view.getByTestId("roster-card:identity:analyst");
    expect(card.classList.contains("cc-entity--card")).toBe(true);
    expect(card.classList.contains("is-live")).toBe(true);
    expect(card.querySelector(".cc-entity__now")?.textContent?.startsWith("Running a tool")).toBe(true);
    expect(card.querySelector('.cc-chip[data-tone="live"]')?.textContent).toBe("Working");
    expect(within(card).getByRole("button", { name: "Open chat: Research Analyst" }).tagName).toBe("BUTTON");
    expect(view.getByTestId("roster-card:identity:writer").querySelector('.cc-chip[data-tone="crit"]')?.textContent).toBe("Stalled");
    expect(view.queryByTestId("roster-row:identity:analyst") === null).toBe(true);
    expect(localStorage.getItem("meta-console-roster-view:default")).toBe("cards");
    fireEvent.click(view.getByTestId("roster-view:list"));
    expect(view.queryByTestId("roster-row:identity:analyst") !== null).toBe(true);
  });

  it("selects with the keyboard and opens the detail with words first and IDs collapsed", () => {
    const { view, onSelect } = renderRoster([coordinator, analyst]);
    const row = view.getByTestId("roster-row:identity:coordinator");
    fireEvent.click(hit(row));
    expect(onSelect.mock.calls[0]?.[0]?.member_id).toBe("identity:coordinator");
    expect(hit(row).getAttribute("aria-current")).toBe("true");
    const layout = view.getByTestId("roster-layout");
    expect(layout.classList.contains("has-drawer")).toBe(true);

    const detail = view.getByTestId("roster-detail:identity:coordinator");
    expect(within(detail).getByRole("heading", { name: "Coordinator" }).tagName).toBe("H3");
    expect(detail.textContent?.includes("Working")).toBe(true);
    expect(detail.textContent?.includes("1 task")).toBe(true);
    const tech = detail.querySelector("details.cc-tech") as HTMLDetailsElement | null;
    expect(tech !== null && tech.open === false).toBe(true);
    expect(tech?.textContent?.includes("session-01JBX4N0Q3T9K2W8Y6ZR5M7C1D")).toBe(true);
    expect(within(detail).getByRole("button", { name: "Copy session" }).classList.contains("cc-copy-btn")).toBe(true);
    // The day's activity and the hour-by-hour strip are in the drawer.
    expect(view.getByTestId("roster-detail-activity").querySelector("svg[role='img']") !== null).toBe(true);
    expect(view.getByTestId("roster-detail-heat-strip").querySelectorAll("rect.cc-heat__cell").length).toBe(96);

    fireEvent.click(view.getByRole("button", { name: "All agents" }));
    expect(layout.classList.contains("has-drawer")).toBe(false);
  });

  it("names an agent without a display name the way the sidebar does", () => {
    const router = agent({ member_id: "router:main", label: "router:main", role: "router" });
    const generated = agent({ member_id: "agent:01HXYZ8Q9ABCDEF", label: "agent:01HXYZ8Q9ABCDEF", role: "reviewer" });
    const { view } = renderRoster([router, generated, coordinator]);
    const row = view.getByTestId("roster-row:router:main");
    expect(row.querySelector(".cc-entity__title")?.textContent).toBe("Router main");
    expect(row.querySelector(".cc-entity__title [title]")?.getAttribute("title")).toBe("router:main");
    expect(view.getByTestId("roster-row:agent:01HXYZ8Q9ABCDEF").querySelector(".cc-entity__title")?.textContent).toBe("Reviewer abcdef");
    fireEvent.click(hit(row));
    const detail = view.getByTestId("roster-detail:router:main");
    expect(within(detail).getByRole("heading", { level: 3 }).textContent).toBe("Router main");
    fireEvent.change(view.getByRole("searchbox"), { target: { value: "reviewer abc" } });
    expect(view.queryByTestId("roster-row:agent:01HXYZ8Q9ABCDEF") !== null).toBe(true);
    expect(view.queryByTestId("roster-row:router:main") === null).toBe(true);
  });

  it("shows peers by name and selects a known peer", () => {
    const { view, onSelect } = renderRoster([coordinator, analyst]);
    fireEvent.click(hit(view.getByTestId("roster-row:identity:coordinator")));
    const detail = view.getByTestId("roster-detail:identity:coordinator");
    expect(detail.textContent?.includes("Unknown peer")).toBe(true);
    expect(detail.textContent?.includes("identity:unknown-peer")).toBe(false);
    const peer = within(detail).getByRole("button", { name: "Research Analyst" });
    expect(peer.getAttribute("title")).toBe("identity:analyst");
    fireEvent.click(peer);
    expect(onSelect.mock.calls.at(-1)?.[0]?.member_id).toBe("identity:analyst");
  });

  it("finds peers beyond the first page without crossing nested teams", () => {
    const peers = Array.from({ length: 48 }, (_, index) => agent({
      member_id: `worker-${index}`, label: `Dispatch ${index}`, role: "worker", group: "Operations",
    }));
    const nested = agent({ member_id: "nested/dispatch", label: "Dispatch lead", mob_id: "nested" });
    const leader = {
      ...coordinator,
      wired_to: [...peers.map(entry => entry.member_id), "nested/dispatch", "nested/worker-1", "worker-1"],
    };
    const { view, onSelect } = renderRoster([leader, ...peers, nested]);
    fireEvent.click(hit(view.getByTestId("roster-row:identity:coordinator")));
    const connections = within(view.getByTestId("roster-detail-peers"));
    expect(connections.getAllByRole("button", { name: /Dispatch/ })).toHaveLength(16);
    const input = connections.getByTestId("connections-search");
    fireEvent.change(input, { target: { value: "nested/worker-1" } });
    // The local worker with the same leaf name is not that peer.
    expect(connections.queryByRole("button", { name: /Dispatch 1/ }) === null).toBe(true);
    fireEvent.change(input, { target: { value: "operations Dispatch 47" } });
    fireEvent.click(connections.getByRole("button", { name: /Dispatch 47/ }));
    expect(onSelect.mock.calls.at(-1)?.[0]?.member_id).toBe("worker-47");
  });

  it("never says a stalled agent is working", () => {
    const stalled = agent({ ...writer, progress: { ...writer.progress!, last_progress_event: "became_busy" } });
    const { view } = renderRoster([stalled]);
    const row = view.getByTestId("roster-row:identity:writer");
    fireEvent.click(hit(row));
    const detail = view.getByTestId("roster-detail:identity:writer");
    expect(/working/i.test(row.textContent || "")).toBe(false);
    expect(/working/i.test(detail.textContent || "")).toBe(false);
    expect(detail.textContent?.includes("Stalled")).toBe(true);
    expect(detail.textContent?.includes("Last progress")).toBe(true);
  });

  it("offers chat first and groups lifecycle actions, Retire as danger behind a confirmation", () => {
    const { view, onChat, onLifecycle } = renderRoster([coordinator]);
    fireEvent.click(hit(view.getByTestId("roster-row:identity:coordinator")));
    const detail = view.getByTestId("roster-detail:identity:coordinator");
    fireEvent.click(within(detail).getByRole("button", { name: "Open chat" }));
    expect(onChat.mock.calls.length).toBe(1);
    expect(within(detail).getByRole("button", { name: "Open chat" }).classList.contains("cc-btn--primary")).toBe(true);
    expect(within(detail).getByRole("group", { name: "Lifecycle" }).textContent).toBe("RespawnResetRetire");
    const retire = within(detail).getByRole("button", { name: "Retire" });
    expect(retire.classList.contains("cc-btn--danger")).toBe(true);
    fireEvent.click(retire);
    // Nothing happens until the viewer confirms.
    expect(onLifecycle.mock.calls.length).toBe(0);
    const confirm = view.getByTestId("roster-retire-confirm:identity:coordinator");
    expect(confirm.getAttribute("role")).toBe("alertdialog");
    expect(confirm.getAttribute("aria-modal")).toBe("true");
    expect(within(confirm).getByText("Retire Coordinator?").id).toBe(confirm.getAttribute("aria-labelledby"));
    expect(confirm.textContent?.includes("It stops and leaves the team.")).toBe(true);
    fireEvent.click(view.getByTestId("roster-retire-confirm-yes:identity:coordinator"));
    expect(onLifecycle.mock.calls[0]).toEqual(["identity:coordinator", "meta/retire"]);
    expect(view.queryByTestId("roster-retire-confirm:identity:coordinator") === null).toBe(true);
  });

  it("offers an agent of a nested mob only the lifecycle action its row offers: Retire", () => {
    // The row of a nested mob's member: the gateway retires it, and neither
    // respawns nor resets it.
    const nested = agent({
      member_id: "research-team/archivist",
      label: "Archivist",
      role: "archivist",
      mob_id: "research-team",
      affordances: { can_retire: true, can_respawn: false, can_reset: false, can_stop_run: false, can_fork_side_chat: false },
    });
    const { view } = renderRoster([coordinator, nested]);
    fireEvent.click(hit(view.getByTestId("roster-row:research-team/archivist")));
    const detail = view.getByTestId("roster-detail:research-team/archivist");
    expect(within(detail).getByRole("group", { name: "Lifecycle" }).textContent).toBe("Retire");
    expect(within(detail).queryByRole("button", { name: "Open chat" }) !== null).toBe(true);
  });

  it("keeps focus inside the Retire confirmation, cancels on Escape and returns focus to Retire", () => {
    const { view, onLifecycle } = renderRoster([coordinator]);
    fireEvent.click(hit(view.getByTestId("roster-row:identity:coordinator")));
    const detail = view.getByTestId("roster-detail:identity:coordinator");
    const retire = within(detail).getByRole("button", { name: "Retire" });
    act(() => retire.focus());
    fireEvent.click(retire);
    const confirm = view.getByTestId("roster-retire-confirm:identity:coordinator");
    const yes = view.getByTestId("roster-retire-confirm-yes:identity:coordinator");
    const cancel = view.getByTestId("roster-retire-confirm-cancel:identity:coordinator");
    // The safe choice takes focus; Tab and Shift+Tab stay inside.
    expect(document.activeElement === cancel).toBe(true);
    fireEvent.keyDown(confirm, { key: "Tab" });
    expect(document.activeElement === yes).toBe(true);
    fireEvent.keyDown(confirm, { key: "Tab", shiftKey: true });
    expect(document.activeElement === cancel).toBe(true);
    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(view.queryByTestId("roster-retire-confirm:identity:coordinator") === null).toBe(true);
    expect(onLifecycle.mock.calls.length).toBe(0);
    expect(document.activeElement === retire).toBe(true);
    // The drawer stays open: Escape cancelled only the confirmation.
    expect(view.queryByTestId("roster-detail:identity:coordinator") !== null).toBe(true);
  });

  it("asks before a reset too, and respawns at once", () => {
    const { view, onLifecycle } = renderRoster([coordinator]);
    fireEvent.click(hit(view.getByTestId("roster-row:identity:coordinator")));
    const detail = view.getByTestId("roster-detail:identity:coordinator");
    fireEvent.click(within(detail).getByRole("button", { name: "Respawn" }));
    expect(onLifecycle.mock.calls[0]).toEqual(["identity:coordinator", "meta/respawn"]);
    fireEvent.click(within(detail).getByRole("button", { name: "Reset" }));
    expect(view.getByTestId("roster-reset-confirm:identity:coordinator").textContent?.includes("Reset Coordinator?")).toBe(true);
    fireEvent.click(view.getByTestId("roster-reset-confirm-yes:identity:coordinator"));
    expect(onLifecycle.mock.calls[1]).toEqual(["identity:coordinator", "meta/reset"]);
  });

  it("filters by the sidebar's groups and explains an empty result with a Clear action", () => {
    const { view } = renderRoster([coordinator, analyst, monitor]);
    const groups = view.getByRole("group", { name: "Agent groups" });
    expect(within(groups).getByRole("button", { name: "All" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(groups).getByRole("button", { name: "Coordinators" }));
    expect(view.queryByTestId("roster-row:identity:analyst") === null).toBe(true);
    expect(view.queryByTestId("roster-row:identity:coordinator") !== null).toBe(true);

    fireEvent.change(view.getByRole("searchbox", { name: "Search agents" }), { target: { value: "zzz" } });
    expect(view.getByText('No agents match "zzz"').className).toBe("cc-panel-empty__title");
    fireEvent.click(view.getByRole("button", { name: "Clear" }));
    expect(view.queryByTestId("roster-row:identity:analyst") !== null).toBe(true);
  });

  it("has a designed empty state", () => {
    const { view } = renderRoster([]);
    expect(view.getByText("No agents yet").className).toBe("cc-panel-empty__title");
  });

  it("marks a helper by the topology's lineage, outlined in the ladder, and names who started it", () => {
    const helper = agent({ member_id: "identity:surge", label: "Surge Helper", role: "specialist" });
    const { view } = renderRoster([coordinator, analyst, helper], { lineage: { "identity:surge": "identity:coordinator" } });
    expect(view.getByTestId("roster-glance:agents").textContent?.includes("1 helper")).toBe(true);
    expect(view.getByTestId("roster-row:identity:surge").textContent?.includes("Surge Helper")).toBe(true);
    fireEvent.click(hit(view.getByTestId("roster-row:identity:surge")));
    const detail = view.getByTestId("roster-detail:identity:surge");
    expect(detail.textContent?.includes("Started by")).toBe(true);
    expect(detail.textContent?.includes("Coordinator")).toBe(true);
  });

  it("regroups a flat roster when only the last row gains or loses a parent", () => {
    const agents = [
      agent({ member_id: "lead", identity: "id:lead", label: "Lead", labels: { team: "North" } }),
      agent({ member_id: "worker", identity: "id:worker", label: "Worker", labels: { team: "South" } }),
    ];
    const props = {
      agents, agentListConfig: { group_by: ["labels.team"] },
      onSelect: vi.fn(), onChat: vi.fn(), onDetails: vi.fn(), onLifecycle: vi.fn(),
    };
    const view = render(<RosterPanel {...props} />);
    fireEvent.change(view.getByTestId("roster-search"), { target: { value: "North" } });
    const matches = () => view.getByTestId("roster-summary:matches").textContent;
    expect(matches()).toBe("1 match");
    view.rerender(<RosterPanel {...props} lineage={{ "id:worker": "lead" }} />);
    expect(matches()).toBe("2 matches");
    view.rerender(<RosterPanel {...props} lineage={{ "id:worker": "  " }} />);
    expect(matches()).toBe("1 match");
    expect(view.queryByTestId("roster-type:helpers")).toBeNull();
    const side = { ...agents[1], side_chat_of: "id:lead" };
    view.rerender(<RosterPanel {...props} agents={[agents[0], side]} />);
    expect(view.getByTestId("roster-type:helpers").textContent).toContain("1");
    expect(matches()).toBe("1 match");
  });

  it("reuses the first family group match and lets it replace the root fallback", () => {
    let reads = 0;
    const agents = Array.from({ length: 80 }, (_, i) => agent({
      member_id: "m" + i, identity: "id" + i, label: "Member " + i,
      labels: {
        spawned_by: i ? (i % 2 ? "m" : "id") + (i - 1) : "",
        get team() {
          reads++;
          return i === 32 ? "North" : i === 47 ? "South" : "";
        },
      },
    })).reverse();
    const { view } = renderRoster(agents, {
      agentListConfig: { group_by: ["labels.team"], fallback_group: "Unassigned" },
    });
    expect(reads).toBeLessThan(agents.length * 4);
    const search = view.getByTestId("roster-search");
    fireEvent.change(search, { target: { value: "North" } });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("48 matches");
    fireEvent.change(search, { target: { value: "Unassigned" } });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("32 matches");
  });

  it("stops a circular lineage at each member's own first repeat and refreshes its groups", () => {
    const agents = [
      agent({ member_id: "a", label: "First", labels: { team: "North", spawned_by: "b" } }),
      agent({ member_id: "b", label: "Second", labels: { team: "South", spawned_by: "a" } }),
      agent({ member_id: "c", label: "Third", labels: { spawned_by: "a" } }),
    ];
    const props = {
      agents, agentListConfig: { group_by: ["labels.team"] },
      onSelect: vi.fn(), onChat: vi.fn(), onDetails: vi.fn(), onLifecycle: vi.fn(),
    };
    const view = render(<RosterPanel {...props} />);
    fireEvent.change(view.getByTestId("roster-search"), { target: { value: "South" } });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("2 matches");
    expect(view.queryByTestId("roster-row:b")).toBeNull();
    view.rerender(<RosterPanel {...props} lineage={{ b: "unknown" }} />);
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("3 matches");
  });

  it("filters long-lived agents, helpers and retired agents independently of working state", () => {
    const spawned = agent({ member_id: "batch", label: "Batch", response_phase: "tool-executing" });
    const side = agent({ member_id: "draft", label: "Draft", side_chat_of: analyst.identity });
    const { view } = renderRoster([coordinator, analyst, spawned, side, monitor], {
      lineage: { batch: "identity:coordinator" },
    });
    expect(view.getByTestId("roster-type:all").textContent).toContain("5");
    expect(view.getByTestId("roster-type:retired").textContent).toContain("1");
    fireEvent.click(view.getByTestId("roster-type:long-lived"));
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("2 matches");
    expect(view.queryByTestId("roster-row:batch") === null).toBe(true);
    fireEvent.click(view.getByTestId("roster-type:helpers"));
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("2 matches");
    expect(view.queryByTestId("roster-row:draft") !== null).toBe(true);
    fireEvent.click(view.getByTestId("roster-glance:working"));
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("1 match");
    expect(view.queryByTestId("roster-row:batch") !== null).toBe(true);
    fireEvent.click(view.getByTestId("roster-type:retired"));
    expect(view.getByTestId("roster-glance:working").getAttribute("aria-pressed")).toBe("false");
    expect(view.queryByTestId("roster-row:identity:monitor") !== null).toBe(true);
    fireEvent.click(view.getByTestId("roster-glance:working"));
    expect(view.getByTestId("roster-type:all").getAttribute("aria-pressed")).toBe("true");
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("3 matches");
  });

  it("combines a parent with helper search, unifying the parent's identity and member id", () => {
    const lead = agent({ member_id: "alpha", identity: "identity:alpha", label: "Lead 1" });
    const agents = [
      lead, analyst,
      agent({ member_id: "a", label: "East", labels: { spawned_by: "alpha" } }),
      agent({ member_id: "b", label: "West", labels: { spawned_by: "identity:alpha" } }),
      agent({ member_id: "c", label: "West", labels: { side_chat_of: "identity:analyst" } }),
    ];
    const { view } = renderRoster(agents);
    fireEvent.click(view.getByTestId("roster-type:helpers"));
    fireEvent.click(view.getByTestId("roster-parent-picker"));
    const parent = view.getByRole("combobox", { name: "Search agents" });
    fireEvent.change(parent, { target: { value: "lead 1" } });
    fireEvent.keyDown(parent, { key: "Enter" });
    expect(view.getByTestId("roster-parent-picker").textContent).toContain("Lead 1");
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("2 matches");
    fireEvent.change(view.getByTestId("roster-search"), { target: { value: "west" } });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("1 match");
    expect(view.queryByTestId("roster-row:b") !== null).toBe(true);
    fireEvent.click(view.getByRole("button", { name: "Clear" }));
    expect(view.queryByTestId("roster-parent-picker") === null).toBe(true);
    fireEvent.click(view.getByTestId("roster-type:helpers"));
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("3 matches");
  });

  it("names a helper’s parent and makes room for its other peers in the card preview", () => {
    const helper = agent({
      member_id: "identity:batch", label: "Transfer worker 104", role: "specialist",
      labels: { spawned_by: coordinator.member_id },
      wired_to: [coordinator.member_id, analyst.member_id, idler.member_id],
    });
    const { view } = renderRoster([coordinator, analyst, idler, helper]);
    fireEvent.click(view.getByTestId("roster-view:cards"));
    const card = view.getByTestId("roster-card:identity:batch");
    expect(card.querySelector(".cc-entity__sub")?.textContent).toBe("Helper for Coordinator");
    expect(card.querySelector(".roster__parent")?.getAttribute("title")).toContain("Specialist");
    const peers = card.querySelector(".roster__relations");
    expect(peers?.getAttribute("aria-label")).toBe("Connected to 3 agents");
    expect(Array.from(card.querySelectorAll(".roster__relation"), link => link.textContent)).toEqual(["Research Analyst", "Idle Ivy"]);
    expect(peers?.querySelector(".roster__relation-more")?.textContent).toBe("+1");
    fireEvent.click(hit(card));
    const drawer = view.getByTestId("roster-detail:identity:batch");
    expect(drawer.textContent).toContain("Specialist");
    expect(drawer.textContent).toContain("Started by");
    expect(drawer.textContent).toContain("Coordinator");
  });

  it("can lift a live filter after the last helper leaves", () => {
    const helper = agent({ member_id: "a", label: "East", labels: { spawned_by: coordinator.member_id } });
    const { view, ...handlers } = renderRoster([coordinator, helper]);
    fireEvent.click(view.getByTestId("roster-type:helpers"));
    view.rerender(
      <AgentDirectoryProvider directory={createAgentDirectory([agentDirectoryEntry(coordinator)])}>
        <RosterPanel agents={[coordinator]} canResetLifecycle {...handlers} />
      </AgentDirectoryProvider>,
    );
    expect(view.getByTestId("roster-type:helpers").textContent).toContain("0");
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("0 matches");
    fireEvent.click(view.getByTestId("roster-type:all"));
    expect(view.queryByTestId("roster-row:identity:coordinator") !== null).toBe(true);
    expect(view.queryByTestId("roster-type:helpers") === null).toBe(true);
  });

  it("reads charts only for mounted agents while tracking offscreen activity and search", () => {
    const agents = Array.from({ length: 1000 }, (_, i) => agent({ member_id: `a${i}`, label: `Agent ${i}` }));
    const clock = new Date(2026, 1, 10, 12, 30).getTime();
    const ledger = createActivityLedger({ now: () => clock, notifyMs: 0 });
    const series = vi.spyOn(ledger, "series");
    const totals = vi.spyOn(ledger, "totals");
    const view = render(
      <ActivityLedgerProvider ledger={ledger}>
        <RosterPanel agents={agents} now={() => clock} onSelect={vi.fn()} onChat={vi.fn()} onDetails={vi.fn()} onLifecycle={vi.fn()} />
      </ActivityLedgerProvider>,
    );
    series.mockClear();
    totals.mockClear();
    act(() => {
      ledger.ingest({ id: "started", identity: "a999", event: "run_started", runId: "run", timestampMs: clock - 1000, data: {} });
    });
    const mounted = view.queryAllByTestId(/^roster-row:/).length;
    expect(mounted).toBeLessThan(60);
    expect(series.mock.calls.length).toBeLessThanOrEqual(2 * mounted + 1);
    expect(totals.mock.calls.length).toBeLessThanOrEqual(mounted + 1);
    expect(view.getByTestId("roster-summary:working").textContent).toBe("1 working");
    expect(view.queryByTestId("roster-row:a999")).toBeNull();
    fireEvent.change(view.getByTestId("roster-search"), { target: { value: "Agent 999" } });
    fireEvent.click(view.getByTestId("roster-glance:working"));
    expect(view.getByTestId("roster-row:a999").textContent).toContain("Working");
    fireEvent.click(view.getByTestId("roster-view:cards"));
    expect(view.getByTestId("roster-card:a999").textContent).toContain("1 turn today");
    act(() => {
      ledger.ingest({ id: "ended", identity: "a999", event: "interaction_complete", runId: "run", timestampMs: clock, data: {} });
    });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("0 matches");
  });

  it("reuses each exact row's prepared name and formats missing or reordered rows", () => {
    let reads = 0;
    const first = agent({ member_id: "one", identity: "shared", label: "First" });
    Object.defineProperty(first, "label", { get() { reads++; return "First"; } });
    const second = agent({ member_id: "two", identity: "shared", label: "Second" });
    const agents = [first, second];
    const { preparedName } = prepareRosterNames(agents);
    reads = 0;
    const panel = (rows: ConsoleAgent[]) => (
      <RosterPanel agents={rows} preparedName={preparedName} now={() => NOW}
        onSelect={vi.fn()} onChat={vi.fn()} onDetails={vi.fn()} onLifecycle={vi.fn()} />
    );
    const view = render(panel(agents));
    expect(view.getByTestId("roster-row:one").textContent).toContain("First");
    expect(view.getByTestId("roster-row:two").textContent).toContain("Second");
    expect(reads).toBe(0);
    view.rerender(panel([second, first, agent({ member_id: "three", label: "Third" })]));
    expect(view.getByTestId("roster-row:one").textContent).toContain("First");
    expect(view.getByTestId("roster-row:two").textContent).toContain("Second");
    expect(view.getByTestId("roster-row:three").textContent).toContain("Third");
    view.rerender(panel([{ ...first, label: "Renamed" }, second]));
    expect(view.getByTestId("roster-row:one").textContent).toContain("Renamed");
  });

  it("reuses offscreen owner status across ledger changes and replaces it with the roster", () => {
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 0 });
    const agents = Array.from({ length: 500 }, (_, i) => agent({ member_id: `a${i}`, label: `Agent ${i}` }));
    let reads = 0;
    Object.defineProperty(agents[498], "state", { get() { reads++; return "active"; } });
    const panel = (members: ConsoleAgent[]) => (
      <ActivityLedgerProvider ledger={ledger}>
        <RosterPanel agents={members} now={() => NOW} onSelect={vi.fn()} onChat={vi.fn()} onDetails={vi.fn()} onLifecycle={vi.fn()} />
      </ActivityLedgerProvider>
    );
    const view = render(panel(agents));
    expect(reads).toBe(1);
    reads = 0;
    act(() => {
      ledger.ingest({ id: "start", identity: "a499", event: "run_started", runId: "r", timestampMs: NOW - 100, data: {} });
    });
    expect(view.getByTestId("roster-summary:working").textContent).toBe("1 working");
    expect(reads).toBe(0);
    fireEvent.click(view.getByTestId("roster-glance:working"));
    expect(view.getByTestId("roster-row:a499").textContent).toContain("Working");
    const quiet = agents.map(member => member.member_id === "a499" ? { ...member, response_phase: null } : member);
    view.rerender(panel(quiet));
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("0 matches");
    view.rerender(panel(agents));
    expect(view.getByTestId("roster-row:a499").textContent).toContain("Working");
    act(() => {
      ledger.ingest({ id: "end", identity: "a499", event: "interaction_complete", runId: "r", timestampMs: NOW, data: {} });
    });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("0 matches");
  });

  it("includes roster rows when rendering on a server without layout effects", () => {
    const markup = renderToStaticMarkup(
      <RosterPanel agents={[analyst]} onSelect={vi.fn()} onChat={vi.fn()} onDetails={vi.fn()} onLifecycle={vi.fn()} />,
    );
    expect(markup).toContain("roster-row:identity:analyst");
  });

  it("skips temporary list rows on wide panels and falls back to a list at measured zero width", () => {
    const measure = HTMLElement.prototype.getBoundingClientRect;
    let width = 900;
    const rect = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const box = measure.call(this);
      return this.classList.contains("roster__measure") ? { ...box, width } : box;
    });
    const mutations = new MutationObserver(() => {});
    mutations.observe(document.body, { childList: true, subtree: true });
    try {
      const wide = renderRoster([analyst, writer]);
      expect(wide.view.getByTestId("roster-cards")).toBeTruthy();
      // React may reuse the list wrapper for the grid. Look for the
      // discarded rows themselves, including any removed with a parent.
      const removed = mutations.takeRecords().flatMap(record => Array.from(record.removedNodes));
      const row = '[data-testid^="roster-row:"]';
      expect(removed.some(node => node instanceof Element && (node.matches(row) || node.querySelector(row)))).toBe(false);
      wide.view.unmount();
      width = 0;
      expect(renderRoster([analyst]).view.getByTestId("roster-list")).toBeTruthy();
    } finally {
      mutations.disconnect();
      rect.mockRestore();
    }
  });

  it("keeps the same card and its focus when a retirement moves it into a different band", () => {
    // A 520px content box fits two columns.
    const OriginalObserver = globalThis.ResizeObserver;
    vi.stubGlobal("ResizeObserver", class extends OriginalObserver {
      constructor(private readonly resize: ResizeObserverCallback) { super(resize); }
      observe(element: Element) {
        if (element.classList.contains("roster__cards")) {
          this.resize([{ target: element, contentRect: { width: 520 } } as ResizeObserverEntry], this);
        }
      }
    });
    try {
      const onChat = vi.fn();
      const agents = ["a", "b", "c", "d"].map(id => agent({ member_id: id, label: id, role: "specialist" }));
      const panel = (members: ConsoleAgent[]) => (
        <RosterPanel agents={members} onSelect={vi.fn()} onChat={onChat} onDetails={vi.fn()} onLifecycle={vi.fn()} />
      );
      const view = render(panel(agents));
      fireEvent.click(view.getByTestId("roster-view:cards"));
      const before = view.getByTestId("roster-card:c");
      hit(before).focus();
      const changed = { ...agents[2], label: "Changed" };
      view.rerender(panel([{ ...agents[0], state: "retired" }, agents[1], changed, agents[3]]));
      const after = view.getByTestId("roster-card:c");
      expect(after === before).toBe(true);
      expect(document.activeElement === hit(after)).toBe(true);
      expect(after.closest("[data-roster-index]")?.getAttribute("aria-label")).toContain("2 of 4");
      expect(after.textContent).toContain("Changed");
      fireEvent.click(view.getByTestId("roster-card-chat:c"));
      expect(onChat.mock.calls[0][0] === changed).toBe(true);
      fireEvent.keyDown(hit(after), { key: "ArrowDown" });
      expect(document.activeElement === hit(view.getByTestId("roster-card:d"))).toBe(true);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("renders only the rows in view for a very large team", () => {
    const many = Array.from({ length: 320 }, (_, index) => agent({ member_id: `identity:a${index}`, label: `Agent ${index}`, role: "specialist" }));
    const { view } = renderRoster(many);
    const list = view.getByTestId("roster-list");
    expect(list.getAttribute("data-windowed")).toBe("true");
    expect(list.querySelectorAll('[data-testid^="roster-row:"]').length < 120).toBe(true);
    expect(view.getByTestId("roster-glance:agents").textContent?.includes("320")).toBe(true);
    fireEvent.click(view.getByTestId("roster-view:cards"));
    const cards = view.getByTestId("roster-cards");
    expect(cards.getAttribute("data-windowed")).toBe("true");
    expect(cards.querySelectorAll(".roster__card").length).toBeLessThan(60);
    expect(view.getByTestId("roster-card:identity:a0").textContent).toContain("Agent 0");
  });

  it("finds a worker by group and number, counting live helpers in both figures", () => {
    const many = Array.from({ length: 64 }, (_, index) => agent({
      member_id: `identity:a${index + 1}`,
      label: `Transfer worker ${index + 1}`,
      labels: { console_group: `Customer success ${1 + (index % 32)}` },
    }));
    const helper = agent({
      member_id: "identity:report", label: "Report helper",
      labels: { spawned_by: "identity:a1" }, response_phase: "tool-executing",
    });
    const { view } = renderRoster([...many, helper]);
    expect(view.getByTestId("roster-glance:agents").textContent).toContain("1 working");
    expect(view.getByTestId("roster-summary:working").textContent).toBe("1 working");
    fireEvent.click(view.getByTestId("roster-group-picker"));
    const input = view.getByRole("combobox", { name: "Search groups" });
    fireEvent.change(input, { target: { value: "success 32" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("2 matches");
    fireEvent.change(view.getByTestId("roster-search"), { target: { value: "transfer 64" } });
    expect(view.getByTestId("roster-summary:matches").textContent).toBe("1 match");
    expect(view.getByTestId("roster-row:identity:a64").textContent).toContain("Transfer worker 64");
  });
});
