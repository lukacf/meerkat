import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PendingApprovalSnapshot } from "../../../packages/console-core/src/pending-approvals";
import { Sidebar, sidebarAgentsWithLineage, sidebarPinnedFamilyPinIds, type NavKind } from "./Sidebar";
import type { ConsoleAgent, ConsoleFrame } from "../types";

// DOM assertions compare booleans and strings, never elements.

afterEach(() => { cleanup(); localStorage.clear(); });

const agent = (id: string, label: string, extra: Partial<ConsoleAgent> = {}): ConsoleAgent => ({
  agent_id: id, member_id: id, identity: `agent:${id}`, label, kind: "mob_agent", role: "analyst", group: "Team", ...extra,
});
const progress = (health: string, run_state: string) => ({
  health, run_state, in_flight_work: 1, last_progress_at_ms: 1_000, last_progress_event: "became_busy",
});
const team = [agent("a", "Alpha", { response_phase: "generating" }), agent("b", "Bravo", { response_phase: null }), agent("c", "Charlie")];
const props = {
  agents: team, selectedMemberId: "", recentActivity: [] as ConsoleFrame[], collapsed: false, visibleControls: [],
  onSelect: vi.fn(), onOpenControl: vi.fn(), grouping: { group_by: ["group"] },
  storageNamespace: "configuration-v", preferenceScope: "principal-v",
};
const VIEW_KEY = "meta-console-sidebar-view:principal-v";
const rows = (container: HTMLElement) => [...container.querySelectorAll('[data-testid^="sidebar-agent:"]')]
  .map((node) => node.getAttribute("data-testid")?.slice("sidebar-agent:".length));
const focused = () => document.activeElement?.getAttribute("data-testid") ?? null;
const describedBy = (element: HTMLElement) => {
  const id = element.getAttribute("aria-describedby");
  return id ? document.getElementById(id)?.textContent ?? null : null;
};

describe("Roster view menu (A5)", () => {
  it("keeps the view options behind a quiet trigger that stays in the tab order", () => {
    const view = render(<Sidebar {...props} />);
    expect(view.container.querySelectorAll("select").length).toBe(0);
    expect(view.queryByRole("group", { name: "Agent activity" }) === null).toBe(true);
    const trigger = view.getByTestId("sidebar-view-menu");
    expect(trigger.getAttribute("aria-label")).toBe("Roster view options");
    expect(trigger.getAttribute("aria-haspopup")).toBe("dialog");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    // Revealed by opacity on hover or focus (cc-reveal), never taken out of
    // the tab order or the accessibility tree.
    expect(trigger.classList.contains("cc-reveal")).toBe(true);
    expect(trigger.tabIndex).toBe(0);
    expect(trigger.hasAttribute("disabled") || trigger.getAttribute("aria-hidden") === "true").toBe(false);
    // Its reveal host is the mast and the search row together.
    const host = trigger.closest(".cc-reveal-host");
    expect(host !== null && host.contains(view.getByTestId("sidebar-search"))).toBe(true);
    trigger.focus();
    expect(focused()).toBe("sidebar-view-menu");
  });

  it("opens the Roster view on the pressed option, stays open on a change and returns focus on Escape", () => {
    const view = render(<Sidebar {...props} />);
    const trigger = view.getByTestId("sidebar-view-menu");
    fireEvent.click(trigger);
    const dialog = view.getByRole("dialog", { name: "Roster view" });
    expect(dialog.getAttribute("aria-modal")).toBe("false");
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    expect(trigger.getAttribute("aria-controls")).toBe(dialog.id);
    expect(within(dialog).getAllByRole("group").map((group) => group.getAttribute("aria-label"))).toEqual(["Agent activity", "Group by", "Sort by"]);
    expect(within(dialog).getAllByRole("button").map((button) => button.textContent)).toEqual([
      "All", "Working", "Quiet", "Unknown", "Category", "None", "Manual", "Name", "Last activity", "Reset view",
    ]);
    for (const id of ["sidebar-view-activity:all", "sidebar-view-group:category", "sidebar-view-sort:manual"]) {
      expect(view.getByTestId(id).getAttribute("aria-pressed")).toBe("true");
    }
    expect(focused()).toBe("sidebar-view-activity:all");
    expect(within(dialog).queryByText("Manual order: drag agents to reorder") !== null).toBe(true);

    fireEvent.click(view.getByTestId("sidebar-view-sort:name"));
    expect(view.queryByRole("dialog", { name: "Roster view" }) !== null).toBe(true);
    expect(view.getByTestId("sidebar-view-sort:name").getAttribute("aria-pressed")).toBe("true");
    expect(within(dialog).queryByText("Switch to Manual to drag agents") !== null).toBe(true);

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(view.queryByRole("dialog") === null).toBe(true);
    expect(focused()).toBe("sidebar-view-menu");
  });

  it("shows the summary, the dot and a reset exactly while the view is not the default", () => {
    const view = render(<Sidebar {...props} />);
    const trigger = view.getByTestId("sidebar-view-menu");
    const summary = () => view.queryByTestId("sidebar-view-summary")?.textContent ?? null;
    const count = () => view.getByTestId("sidebar-agent-count").textContent;
    expect(summary()).toBe(null);
    expect(count()).toBe("3 agents");
    expect(view.queryByTestId("sidebar-view-reset") === null).toBe(true);
    expect(trigger.classList.contains("has-badge")).toBe(false);
    expect(trigger.hasAttribute("data-customized")).toBe(false);

    fireEvent.click(trigger);
    fireEvent.click(view.getByTestId("sidebar-view-activity:working"));
    expect(summary()).toBe(" · Working");
    // The Show filter hides rows: the count says how many of the roster show.
    expect(count()).toBe("1 of 3 agents");
    // Customised: always shown, with the accent dot.
    expect(trigger.classList.contains("has-badge")).toBe(true);
    expect(trigger.classList.contains("cc-reveal")).toBe(false);
    expect(trigger.getAttribute("data-customized")).toBe("true");

    fireEvent.click(view.getByTestId("sidebar-view-sort:name"));
    fireEvent.click(view.getByTestId("sidebar-view-group:none"));
    expect(summary()).toBe(" · Working · By name · Ungrouped");
    expect(view.container.querySelector(".sidebar__mast-sub")?.getAttribute("title")).toBe("1 of 3 agents · Working · By name · Ungrouped");

    // The summary's words open the view options.
    fireEvent.keyDown(view.getByRole("dialog", { name: "Roster view" }), { key: "Escape" });
    fireEvent.click(view.getByTestId("sidebar-view-summary"));
    expect(view.queryByRole("dialog", { name: "Roster view" }) !== null).toBe(true);
    fireEvent.keyDown(view.getByRole("dialog", { name: "Roster view" }), { key: "Escape" });

    fireEvent.click(view.getByTestId("sidebar-view-reset"));
    expect(summary()).toBe(null);
    expect(view.queryByTestId("sidebar-view-reset") === null).toBe(true);
    expect(trigger.classList.contains("has-badge")).toBe(false);
    expect(trigger.classList.contains("cc-reveal")).toBe(true);
    expect(JSON.parse(localStorage.getItem(VIEW_KEY) || "{}")).toEqual({ v: 1, group_by: "category", sort_by: "manual" });
    expect(rows(view.container)).toEqual(["a", "b", "c"]);
    expect(count()).toBe("3 agents");

    // Grouping and sorting hide nothing: the count stays the roster's.
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    fireEvent.click(view.getByTestId("sidebar-view-sort:activity"));
    fireEvent.click(view.getByTestId("sidebar-view-group:none"));
    expect(summary()).toBe(" · By last activity · Ungrouped");
    expect(count()).toBe("3 agents");
    expect(view.container.querySelector(".sidebar__mast-sub")?.getAttribute("title")).toBe("3 agents · By last activity · Ungrouped");
  });

  it("names Status unknown and By last activity in the summary", () => {
    const view = render(<Sidebar {...props} />);
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    fireEvent.click(view.getByTestId("sidebar-view-activity:unknown"));
    fireEvent.click(view.getByTestId("sidebar-view-sort:activity"));
    expect(view.getByTestId("sidebar-view-summary").textContent).toBe(" · Status unknown · By last activity");
    expect(rows(view.container)).toEqual(["c"]);
  });

  it("Reset view restores All, Category and Manual and is disabled while the view is the default", () => {
    const view = render(<Sidebar {...props} />);
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    const reset = view.getByTestId("sidebar-view-options-reset");
    expect(reset.hasAttribute("disabled")).toBe(true);
    fireEvent.click(view.getByTestId("sidebar-view-activity:quiet"));
    fireEvent.click(view.getByTestId("sidebar-view-group:none"));
    expect(reset.hasAttribute("disabled")).toBe(false);
    expect(rows(view.container)).toEqual(["b"]);
    fireEvent.click(reset);
    for (const id of ["sidebar-view-activity:all", "sidebar-view-group:category", "sidebar-view-sort:manual"]) {
      expect(view.getByTestId(id).getAttribute("aria-pressed")).toBe("true");
    }
    expect(reset.hasAttribute("disabled")).toBe(true);
    expect(rows(view.container)).toEqual(["a", "b", "c"]);
  });

  it("'/' focuses the search unless a text field has focus or a panel took the key", () => {
    const view = render(<><input data-testid="other-field" /><Sidebar {...props} /></>);
    expect(view.getByTestId("sidebar-search").getAttribute("placeholder")).toBe("Search agents");
    fireEvent.keyDown(document.body, { key: "/" });
    expect(focused()).toBe("sidebar-search");

    const other = view.getByTestId("other-field");
    other.focus();
    fireEvent.keyDown(other, { key: "/" });
    expect(focused()).toBe("other-field");
    other.blur();

    const drawer = document.createElement("button");
    drawer.className = "cc-drawer";
    view.container.append(drawer);
    drawer.focus();
    fireEvent.keyDown(drawer, { key: "/" });
    expect(document.activeElement).toBe(drawer);
    drawer.remove();
    fireEvent.keyDown(document.body, { key: "/", keyCode: 229 });
    expect(focused()).not.toBe("sidebar-search");

    // A panel's own search takes "/" by preventing the default.
    const claim = (event: KeyboardEvent) => event.preventDefault();
    document.body.addEventListener("keydown", claim);
    fireEvent.keyDown(document.body, { key: "/" });
    document.body.removeEventListener("keydown", claim);
    expect(focused() === "sidebar-search").toBe(false);
  });

  it("closes the roster view when an agent is opened, by pointer or keyboard", () => {
    const onSelect = vi.fn();
    const view = render(<Sidebar {...props} onSelect={onSelect} />);
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    expect(view.queryByRole("dialog", { name: "Roster view" }) !== null).toBe(true);
    fireEvent.click(view.getByTestId("sidebar-agent:a"));
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(view.queryByRole("dialog") === null).toBe(true);
    expect(view.getByTestId("sidebar-view-menu").getAttribute("aria-expanded")).toBe("false");

    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    fireEvent.keyDown(view.getByTestId("sidebar-agent:b"), { key: "Enter" });
    expect(onSelect).toHaveBeenCalledTimes(2);
    expect(view.queryByRole("dialog") === null).toBe(true);
  });

  it("filters long-lived agents, helpers and retired agents by reported membership", () => {
    const agents = [
      ...team, agent("w", "Transfer worker", { labels: { spawned_by: "agent:a" }, response_phase: "generating" }),
      agent("s", "Quick question", { side_chat_of: "agent:a" }),
      agent("old", "Old worker", { labels: { spawned_by: "agent:a" }, state: "completed" }),
    ];
    const view = render(<Sidebar {...props} agents={agents} />);
    const trigger = view.getByTestId("sidebar-view-menu");
    expect(trigger.classList.contains("cc-reveal")).toBe(false);
    fireEvent.click(trigger);
    const choose = (id: string) => fireEvent.click(view.getByTestId("sidebar-view-type:" + id));
    choose("long-lived");
    expect(rows(view.container)).toEqual(["a", "b", "c"]);
    expect(view.getByTestId("sidebar-agent-count").textContent).toBe("3 of 6 agents");
    choose("helpers");
    expect(rows(view.container).sort()).toEqual(["s", "w"]);
    fireEvent.click(view.getByTestId("sidebar-view-activity:working"));
    expect(rows(view.container)).toEqual(["w"]);
    expect(view.getByTestId("sidebar-view-summary").textContent).toBe(" · Working · Helpers");
    choose("retired");
    expect(rows(view.container)).toEqual(["old"]);
    expect(view.getByTestId("sidebar-agent:old").getAttribute("data-state")).toBe("retired");
    fireEvent.click(view.getByTestId("sidebar-view-activity:working"));
    expect(rows(view.container)).toEqual(["a", "w"]);
    expect(view.getByTestId("sidebar-view-type:all").getAttribute("aria-pressed")).toBe("true");
    choose("helpers");
    view.rerender(<Sidebar {...props} />);
    expect(rows(view.container)).toEqual([]);
    expect(view.getByTestId("sidebar-view-type:helpers").getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(view.getByTestId("sidebar-view-options-reset"));
    expect(rows(view.container)).toEqual(["a", "b", "c"]);
  });

  it("can reveal a hidden worker without erasing a multi-word search", () => {
    const agents = [...team, agent("w", "Transfer 519", { labels: { spawned_by: "agent:a" } })];
    const view = render(<Sidebar {...props} agents={agents} />);
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    fireEvent.click(view.getByTestId("sidebar-view-type:long-lived"));
    fireEvent.keyDown(view.getByRole("dialog"), { key: "Escape" });
    const search = view.getByTestId("sidebar-search") as HTMLInputElement;
    fireEvent.change(search, { target: { value: "transfer 519" } });
    expect(rows(view.container)).toEqual([]);
    const reveal = view.getByTestId("sidebar-reveal-matches");
    expect(reveal.textContent).toBe("Show 1 agent hidden by filters");
    fireEvent.click(reveal);
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("transfer 519");
    expect(rows(view.container)).toEqual(["w"]);
  });

  it("offers Clear filters when nothing matches", () => {
    const view = render(<Sidebar {...props} />);
    fireEvent.change(view.getByTestId("sidebar-search"), { target: { value: "nobody" } });
    expect(view.getByRole("status").textContent?.startsWith("No matching agents.")).toBe(true);
    fireEvent.click(view.getByTestId("sidebar-clear-filters"));
    expect((view.getByTestId("sidebar-search") as HTMLInputElement).value).toBe("");
    expect(rows(view.container)).toEqual(["a", "b", "c"]);
  });
});

describe("Workbench nav (B14)", () => {
  const approvals: PendingApprovalSnapshot = {
    scopeKey: "scope",
    status: "ready",
    requests: ["p1", "p2"].map((pendingId) => ({ pendingId, actionId: pendingId, action: "send", status: "pending", actions: [], raw: {} })),
    decisions: {},
    readOnly: false,
  };
  const withAttention = {
    ...props,
    agents: [...team, agent("s", "Stuck", { progress: progress("wedged", "run_open") })],
    visibleControls: ["topology", "gating", "logs", "health", "memory", "workgraph"] as const,
    approvals,
    activeControl: "topology" as const,
    navAttention: { workgraph: { count: 2, tone: "warn" as const, description: "2 blocked work items" } },
  };

  it("counts the open question sets with the approvals, in Needs you and on the Approvals view's badge", () => {
    const view = render(<Sidebar {...withAttention} visibleControls={[...withAttention.visibleControls]} questionSetCount={1} />);
    expect(view.getByTestId("nav-badge:gating").textContent).toBe("3");
    expect(describedBy(view.getByTestId("nav:gating"))).toBe("2 pending approvals, 1 question set");
    expect(view.getByTestId("approval-attention").querySelector(".cc-approval-attention__count")?.textContent).toBe("3");
    expect(within(view.getByTestId("approval-attention")).getByRole("button").getAttribute("aria-label"))
      .toBe("Needs you, 2 pending approvals, 1 question set");
    cleanup();
    // Question sets alone: no approvals are shown on this connection.
    const alone = render(<Sidebar {...withAttention} visibleControls={[...withAttention.visibleControls]} approvals={undefined} questionSetCount={2} />);
    expect(alone.getByTestId("nav-badge:gating").textContent).toBe("2");
    expect(describedBy(alone.getByTestId("nav:gating"))).toBe("2 question sets");
    expect(within(alone.getByTestId("approval-attention")).getByRole("button").getAttribute("aria-label")).toBe("Needs you, 2 question sets");
    cleanup();
    // A list of question sets that may be out of date is not counted on the
    // badge (as approvals that are not read are not). Needs you keeps the
    // count of what was read, and its words say what was not.
    const stale = render(<Sidebar {...withAttention} visibleControls={[...withAttention.visibleControls]} questionSetCount={1} questionSetStatus="stale" />);
    expect(stale.getByTestId("nav-badge:gating").textContent).toBe("2");
    expect(describedBy(stale.getByTestId("nav:gating"))).toBe("2 pending approvals");
    expect(stale.getByTestId("approval-attention").querySelector(".cc-approval-attention__count")?.textContent).toBe("2");
    expect(within(stale.getByTestId("approval-attention")).getByRole("button").getAttribute("aria-label"))
      .toBe("Needs you, 2 pending approvals, Questions may be out of date");
  });

  it("shows Needs you for a question read that failed or may be out of date where nothing else is shown, and no row for any other state", () => {
    const row = (view: ReturnType<typeof render>) => view.queryByTestId("approval-attention");
    const name = (view: ReturnType<typeof render>) => row(view)?.querySelector("button")?.getAttribute("aria-label");
    const shown = (view: ReturnType<typeof render>) => row(view)?.querySelector(".cc-approval-attention__count")?.textContent;
    // No approvals on this connection, no host item, no reply, no open set.
    const failed = render(<Sidebar {...props} questionSetStatus="unavailable" />);
    expect(name(failed)).toBe("Needs you, Questions unavailable");
    expect(shown(failed)).toBe("!");
    cleanup();
    const stale = render(<Sidebar {...props} questionSetStatus="stale" />);
    expect(name(stale)).toBe("Needs you, Questions may be out of date");
    expect(shown(stale)).toBe("!");
    cleanup();
    for (const status of ["loading", "ready", "forbidden", "unsupported", undefined] as const) {
      const view = render(<Sidebar {...props} questionSetStatus={status} />);
      expect(row(view) === null).toBe(true);
      cleanup();
    }
  });

  it("lists views with exact names, describes their attention badges and marks the focused pane's view", () => {
    const view = render(<Sidebar {...withAttention} visibleControls={[...withAttention.visibleControls]} />);
    const nav = view.getByRole("navigation", { name: "Workbench" });
    expect(within(nav).getAllByRole("button").map((button) => button.getAttribute("data-testid"))).toEqual([
      "sidebar-workbench-toggle", "nav:topology", "nav:gating", "nav:logs", "nav:health", "nav:memory", "nav:workgraph",
    ]);
    // A badge never changes a button's name; it is its description.
    for (const [name, kind] of [["Approvals", "gating"], ["WorkGraph", "workgraph"], ["Memory", "memory"], ["Health", "health"]]) {
      expect(view.getByRole("button", { name, exact: true }).getAttribute("data-testid")).toBe(`nav:${kind}`);
    }
    expect(view.getByTestId("nav-badge:gating").textContent).toBe("2");
    expect(view.getByTestId("nav-badge:gating").getAttribute("data-tone")).toBe("warn");
    expect(describedBy(view.getByTestId("nav:gating"))).toBe("2 pending approvals");
    expect(view.getByTestId("nav-badge:health").getAttribute("data-tone")).toBe("crit");
    expect(describedBy(view.getByTestId("nav:health"))).toBe("1 stalled");
    expect(view.getByTestId("nav-badge:workgraph").textContent).toBe("2");
    expect(describedBy(view.getByTestId("nav:workgraph"))).toBe("2 blocked work items");
    // Nothing counted, nothing shown: no zero.
    expect(view.queryByTestId("nav-badge:memory") === null).toBe(true);
    expect(view.queryByTestId("nav-badge:topology") === null).toBe(true);
    expect(view.getByTestId("nav:memory").hasAttribute("aria-describedby")).toBe(false);

    expect(view.getByTestId("nav:topology").getAttribute("aria-current")).toBe("true");
    expect(view.getByTestId("nav:topology").classList.contains("is-active")).toBe(true);
    expect(view.getByTestId("nav:gating").hasAttribute("aria-current")).toBe(false);
    fireEvent.click(view.getByTestId("nav:gating"));
    expect(withAttention.onOpenControl.mock.calls.at(-1)?.[0]).toBe("gating");
  });

  it("navigates custom and operator views in order and marks only the focused view", () => {
    const configured = {
      ...props,
      visibleControls: ["topology", "memory"] as NavKind[],
      customPanels: [{ id: "host/tasks", title: "Tasks", mount: () => {} }],
      customButtons: [
        { id: "tools", label: "Tools", panel: "/tools" },
        { id: "docs", label: "Documentation", href: "/docs" },
      ],
      onOpenOperatorPanel: vi.fn(),
    };
    const view = render(<Sidebar {...configured} activeCustomPanelId="host/tasks" />);
    const selected = () => [...view.container.querySelectorAll(".sidebar__navitem[aria-current]")]
      .map(node => node.getAttribute("data-testid"));
    expect(selected()).toEqual(["nav-custom-panel:host/tasks"]);
    const control = view.getByTestId("nav-custom-panel:host/tasks");
    control.focus();
    fireEvent.keyDown(control, { key: "ArrowDown" });
    expect(focused()).toBe("nav-panel:tools");
    view.rerender(<Sidebar {...configured} activeOperatorPanelId="tools" />);
    expect(selected()).toEqual(["nav-panel:tools"]);
    fireEvent.keyDown(document.activeElement!, { key: "End" });
    expect(focused()).toBe("nav-custom:docs");
    fireEvent.keyDown(document.activeElement!, { key: "Home" });
    expect(focused()).toBe("nav:topology");
  });

  it("sits between Needs you and the Roster mast, whose controls are directly above the roster list", () => {
    const view = render(<Sidebar {...withAttention} visibleControls={[...withAttention.visibleControls]} />);
    const before = (first: Element, second: Element) => (
      (first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
    );
    const needsYou = view.getByRole("button", { name: /^Needs you/ });
    const nav = view.getByRole("navigation", { name: "Workbench" });
    const mast = view.getByText("Roster", { selector: ".sidebar__mast-title" });
    const list = view.getByTestId("sidebar-agent-list");
    expect(before(needsYou, nav)).toBe(true);
    expect(nav.contains(view.getByTestId("nav:workgraph"))).toBe(true);
    expect(before(nav, mast)).toBe(true);
    // The mast, the view options and the search are one block, and the roster
    // list is the very next element.
    const head = mast.closest(".sidebar__head");
    expect(head !== null && head.contains(view.getByTestId("sidebar-view-menu"))).toBe(true);
    expect(head !== null && head.contains(view.getByTestId("sidebar-search"))).toBe(true);
    expect(head !== null && head.nextElementSibling === list).toBe(true);
    // The tab order is the same order: Needs you, the Workbench, the roster's
    // controls, then the roster list.
    const focusable = "button, input, a[href]";
    const stops = [...view.getByTestId("sidebar-root").querySelectorAll(focusable)];
    const stop = (element: Element | null) => (element ? stops.indexOf(element) : -1);
    const order = [
      stop(needsYou),
      stop(view.getByTestId("sidebar-workbench-toggle")),
      stop(view.getByTestId("nav:workgraph")),
      stop(view.getByTestId("sidebar-view-menu")),
      stop(view.getByTestId("sidebar-search")),
      stop(list.querySelector(focusable)),
    ];
    expect(order.every((index) => index >= 0)).toBe(true);
    expect(order.join(",")).toBe([...order].sort((a, b) => a - b).join(","));
    view.unmount();

    // Nothing needs the person: the Workbench comes first.
    const quiet = render(<Sidebar {...props} visibleControls={["topology"]} />);
    expect(quiet.queryByRole("button", { name: /^Needs you/ }) === null).toBe(true);
    const quietNav = quiet.getByRole("navigation", { name: "Workbench" });
    expect(quietNav.previousElementSibling?.getAttribute("data-testid")).toBe("sidebar-reorder-live");
    expect(before(quietNav, quiet.getByText("Roster", { selector: ".sidebar__mast-title" }))).toBe(true);
  });

  it("folds the Workbench away, keeps the choice per user and sums the attention on its head", () => {
    const first = render(<Sidebar {...withAttention} visibleControls={[...withAttention.visibleControls]} />);
    const toggle = first.getByTestId("sidebar-workbench-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(first.getByTestId("sidebar-section-collapse:workbench").getAttribute("aria-hidden")).toBe("true");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(first.queryByTestId("nav:topology") === null).toBe(true);
    expect(toggle.querySelector(".sidebar__navbadge")?.textContent).toBe("5");
    expect(toggle.querySelector(".sidebar__navbadge")?.getAttribute("data-tone")).toBe("crit");
    expect(describedBy(toggle)).toBe("5 things need attention");
    first.unmount();

    const second = render(<Sidebar {...withAttention} visibleControls={[...withAttention.visibleControls]} />);
    expect(second.getByTestId("sidebar-workbench-toggle").getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(second.getByTestId("sidebar-workbench-toggle"));
    expect(second.queryByTestId("nav:topology") !== null).toBe(true);
  });

  it("counts Logs errors since the last visit, and a shown Logs view is a visit", () => {
    const failure: ConsoleFrame = { id: "f", event: "interaction_failed", identity: "agent:a", timestampMs: Date.now() - 1_000, data: { error: "boom" } };
    const logs = { ...props, visibleControls: ["logs" as const] };
    const view = render(<Sidebar {...logs} recentActivity={[failure]} />);
    expect(view.getByTestId("nav-badge:logs").textContent).toBe("1");
    expect(view.getByTestId("nav-badge:logs").getAttribute("data-tone")).toBe("crit");
    view.rerender(<Sidebar {...logs} recentActivity={[failure]} openControls={["logs"]} />);
    expect(view.queryByTestId("nav-badge:logs") === null).toBe(true);
    view.rerender(<Sidebar {...logs} recentActivity={[failure]} openControls={[]} />);
    expect(view.queryByTestId("nav-badge:logs") === null).toBe(true);
    const later: ConsoleFrame = { ...failure, id: "g", timestampMs: Date.now() + 60_000 };
    view.rerender(<Sidebar {...logs} recentActivity={[later, failure]} openControls={[]} />);
    expect(view.getByTestId("nav-badge:logs").textContent).toBe("1");
  });
});

describe("Roster rows (B14)", () => {
  it("marks a working agent live and says what it does, never Unknown", () => {
    const busy = agent("busy", "Busy", { role: "router", response_phase: "generating", progress: progress("unknown", "run_open") });
    const stuck = agent("stuck", "Stuck", { role: "router", response_phase: "generating", progress: progress("wedged", "run_open") });
    const idle = agent("idle", "Idle", { role: "router", response_phase: null, last_activity_ms: Date.now() - 5 * 60_000 });
    const view = render(<Sidebar {...props} agents={[busy, stuck, idle]} />);
    expect(view.getByTestId("sidebar-agent-mark:busy").getAttribute("data-tone")).toBe("live");
    expect(view.getByTestId("sidebar-agent-detail:busy").textContent).toBe("Router · writing a reply");
    expect(view.getByTestId("sidebar-agent:busy").getAttribute("data-health")).toBe("working");
    expect(view.getByTestId("sidebar-agent-mark:stuck").getAttribute("data-tone")).toBe("crit");
    expect(view.getByTestId("sidebar-agent-detail:stuck").textContent).toBe("Router · stalled");
    expect(view.getByTestId("sidebar-agent-mark:idle").getAttribute("data-tone")).toBe("ok");
    expect(view.getByTestId("sidebar-agent-detail:idle").textContent).toBe("Router · idle");
    expect(view.getByTestId("sidebar-agent:idle").querySelector("time")?.textContent).toBe("5m ago");
    expect((view.getByTestId("sidebar-root").textContent || "").includes("nknown")).toBe(false);
    // Working shows exactly the rows with a live mark.
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    fireEvent.click(view.getByTestId("sidebar-view-activity:working"));
    expect(rows(view.container)).toEqual(["busy"]);
  });

  it("keeps live marks steady only when many mounted rows are working", () => {
    const height = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(650);
    try {
      const roster = (start: number) => Array.from({ length: 100 }, (_, i) =>
        agent("a" + i, "Agent " + String(i).padStart(3, "0"), { response_phase: i === 0 || i >= start ? "generating" : null }));
      const view = render(<Sidebar {...props} agents={roster(0)} />);
      const space = () => view.container.querySelector(".sidebar__virtual-space")!;
      expect(space().hasAttribute("data-many-live")).toBe(true);
      expect(space().querySelectorAll('.agent__mark[data-tone="live"]').length).toBeGreaterThan(12);
      // The busy agents below this window do not silence a lone live mark.
      view.rerender(<Sidebar {...props} agents={roster(30)} />);
      expect(space().hasAttribute("data-many-live")).toBe(false);
      expect(space().querySelectorAll('.agent__mark[data-tone="live"]').length).toBe(1);
    } finally {
      height.mockRestore();
    }
  });

  it("lays rows out at 44 px, and at 32 px on one line in compact density", () => {
    const view = render(<Sidebar {...props} />);
    const heightOf = (id: string) => (view.getByTestId(`sidebar-agent:${id}`).closest(".sidebar__virtual-row") as HTMLElement | null)?.style.height;
    expect(heightOf("a")).toBe("44px");
    expect(view.getByTestId("sidebar-root").getAttribute("data-density")).toBe("comfortable");
    view.rerender(<Sidebar {...props} density="compact" />);
    expect(heightOf("a")).toBe("32px");
    expect(view.getByTestId("sidebar-root").getAttribute("data-density")).toBe("compact");
  });

  it("shows each section's count beside its label and a collapse chevron", () => {
    const view = render(<Sidebar {...props} />);
    const head = view.getByTestId("sidebar-section-toggle:Team");
    expect(head.textContent).toBe("Team3");
    expect(view.getByTestId("sidebar-section-collapse:Team").getAttribute("aria-hidden")).toBe("true");
    fireEvent.click(head);
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(rows(view.container)).toEqual([]);
  });

  it("keeps a helper in its inherited section when search hides the parent and shows a peer", () => {
    const parent = agent("roadmap", "Roadmap", { group: "Operations", labels: { team: "West" } });
    const peer = agent("peer", "Eclipse analyst", { group: "Support" });
    const helper = agent("helper", "Eclipse helper", {
      role: "person-worker", group: "Workers", labels: { spawned_by: "agent:roadmap" }, wired_to: ["agent:roadmap", "agent:peer"],
    });
    const child = agent("child", "Eclipse child", { group: "Workers", labels: { spawned_by: "agent:helper" } });
    const view = render(<Sidebar {...props} agents={[parent, peer, helper, child]}
      grouping={{ group_by: ["group"], subgroup_by: ["labels.team"], collapse_single_subgroup: false }} />);
    const search = (value: string) => fireEvent.change(view.getByTestId("sidebar-search"), { target: { value } });
    search("eclipse");
    expect(view.queryByTestId("sidebar-section-toggle:Operations") !== null).toBe(true);
    expect(view.getByTestId("sidebar-agent:helper").getAttribute("data-depth")).toBeNull();
    expect(view.getByTestId("sidebar-agent:child").getAttribute("data-depth")).toBe("1");
    search("west operations eclipse");
    expect(rows(view.container)).toEqual(["helper", "child"]);
    search("");
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    fireEvent.click(view.getByTestId("sidebar-view-type:helpers"));
    expect(rows(view.container)).toEqual(["helper", "child"]);
    expect(view.queryByTestId("sidebar-subgroup-toggle:Operations:West") !== null).toBe(true);
  });

  it("keeps circular links visible without turning peers into parents or losing their children", () => {
    const wire = (id: string, peer: string) => agent(id, id, { role: "person-worker", wired_to: ["agent:" + peer] });
    const spawn = (id: string, parent: string) => agent(id, id, { labels: { spawned_by: "agent:" + parent } });
    const parent = spawn("C", "D");
    const agents = [wire("A", "B"), wire("B", "A"), spawn("F", "C"), parent, spawn("D", "E"), spawn("E", "C")];
    const view = render(<Sidebar {...props} agents={agents} />);
    const check = () => {
      expect(rows(view.container).sort()).toEqual(["A", "B", "C", "D", "E", "F"]);
      for (const id of ["A", "B", "C", "D", "E"]) {
        expect(view.getByTestId("sidebar-agent:" + id).getAttribute("data-depth")).toBeNull();
      }
      expect(view.getByTestId("sidebar-agent:F").getAttribute("data-depth")).toBe("1");
    };
    check();
    fireEvent.click(view.getByTestId("sidebar-view-menu"));
    fireEvent.click(view.getByTestId("sidebar-view-group:none"));
    check();
    const family = sidebarPinnedFamilyPinIds(parent, agents);
    expect(family.has("F")).toBe(true);
    expect(family.has("D")).toBe(false);
  });

  it("lists a helper under the agent the topology read says spawned it", () => {
    const parent = agent("ship", "Shipping");
    const helper = agent("watch", "Carrier Watch", { identity: "watch", group: "Specialists" });
    const query = { revision: 1, nodes: [{ endpoint: { identity: "watch" }, labels: { spawned_by: "agent:ship" } }], edges: [] };
    const roster = [parent, helper];
    const enriched = sidebarAgentsWithLineage(roster, query);
    expect(enriched[1]?.labels?.spawned_by).toBe("agent:ship");
    expect(sidebarAgentsWithLineage(roster, null) === roster).toBe(true);
    expect(sidebarAgentsWithLineage(enriched, query) === enriched).toBe(true);
    const view = render(<Sidebar {...props} agents={enriched} />);
    expect(view.getByTestId("sidebar-agent:watch").getAttribute("data-child-of-host")).toBe("true");
    expect(rows(view.container)).toEqual(["ship", "watch"]);
  });
});
