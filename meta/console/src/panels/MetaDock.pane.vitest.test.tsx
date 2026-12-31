import { act, cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildConsoleDockViewState, createConsoleDockState, splitConsoleDockPanel } from "@console-core";
import type { ConsoleAgent, ConsoleSidebarButtonConfig } from "../types";
import { buildDockTarget, type MetaDockTarget } from "../lib/adapters";
import { MetaDock } from "./MetaDock";
import type { NavKind } from "./Sidebar";

// DOM assertions compare booleans and strings, never elements.

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

const agent = (id: string, label: string, extra: Partial<ConsoleAgent> = {}): ConsoleAgent => ({
  agent_id: id, member_id: id, identity: id, label, kind: "mob_agent", role: "analyst", state: "active", ...extra,
});

function renderDock(agents: ConsoleAgent[], visibleControls?: NavKind[], sidebarButtons?: ConsoleSidebarButtonConfig[]) {
  let next = 1;
  const state = createConsoleDockState<MetaDockTarget>({
    initialTarget: buildDockTarget(agents[0]!),
    initialPresetId: "two_columns",
    createPanelState: ({ target }) => ({ id: `panel-${next++}`, target: target || null, mode: "console" }),
    createSplitId: () => `split-${next++}`,
    createTabId: () => `tab-${next++}`,
  });
  const handlers = {
    onSelectTab: vi.fn(),
    onCloseTab: vi.fn(),
    onCreateTab: vi.fn(),
    onFocusPanel: vi.fn(),
    onSplitPanel: vi.fn(),
    onClosePanel: vi.fn(),
    onResizeSplit: vi.fn(),
    onOpenTargetInPanel: vi.fn(),
  };
  const dock = (roster: ConsoleAgent[]) => (
    <MetaDock
      viewState={buildConsoleDockViewState(state)}
      agents={roster}
      sidebarButtons={sidebarButtons}
      renderPanelBody={() => null}
      visibleControls={visibleControls}
      {...handlers}
    />
  );
  const view = render(dock(agents));
  const refresh = (roster: ConsoleAgent[]) => view.rerender(dock(roster));
  const chatPaneId = state.panels.find((panel) => panel.target?.kind === "agent-chat")?.id || "";
  return { view, refresh, chatPaneId, handlers, focusedPanelId: state.focusedPanelId };
}

const ALL_VIEWS: NavKind[] = ["topology", "timeline", "gating", "decisions", "roster", "routing", "logs", "health", "access", "memory", "workgraph", "workorders", "files", "schedules"];
const ids = (container: HTMLElement, prefix: string) => [...container.querySelectorAll(`[data-testid^="${prefix}"]`)]
  .map((node) => node.getAttribute("data-testid")?.slice(prefix.length));

describe("MetaDock pane menu (B16)", () => {
  it("keeps live pane contents and restores keyboard focus when a split comes and goes", () => {
    let next = 1;
    const target = buildDockTarget(agent("router", "Router"));
    const make = {
      createPanelState: () => ({ id: `panel-${next++}`, target, mode: "console" as const }),
      createSplitId: () => `split-${next++}`,
      createTabId: () => `tab-${next++}`,
    };
    const state = createConsoleDockState<MetaDockTarget>({ initialTarget: target, initialPresetId: "single", ...make });
    const pane = state.focusedPanelId!;
    const split = splitConsoleDockPanel(state, pane, "down", make);
    const child = split.focusedPanelId!;
    const dock = (snapshot: typeof state) => (
      <MetaDock
        viewState={buildConsoleDockViewState(snapshot)}
        agents={[]}
        renderPanelBody={panel => <input aria-label={panel.id} />}
        onFocusPanel={vi.fn()} onSplitPanel={vi.fn()} onResizeSplit={vi.fn()} onClosePanel={vi.fn()}
        onCreateTab={vi.fn()} onSelectTab={vi.fn()} onCloseTab={vi.fn()} onOpenTargetInPanel={vi.fn()}
      />
    );
    const view = render(dock(state));
    const input = view.getByLabelText(pane) as HTMLInputElement;
    input.value = "unsaved";
    input.focus();
    view.rerender(dock(split));
    expect(view.getByLabelText(pane) === input).toBe(true);
    expect(document.activeElement === view.getByTestId(`pane-title:${child}`)).toBe(true);
    view.getByTestId(`pane-close:${child}`).focus();
    view.rerender(dock(state));
    expect(document.activeElement === input).toBe(true);
    expect(input.value).toBe("unsaved");
  });

  it("lists every view the sidebar lists, in its order and with icons", () => {
    // The host's controls arrive in its own order; the menu shows the nav's.
    const { view, chatPaneId } = renderDock([agent("router", "Router")], ["schedules", "workorders", "memory", "topology", "access", "workgraph", "gating", "decisions"]);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    expect(ids(view.container, "pane-menu-view:")).toEqual(["topology", "gating", "decisions", "access", "memory", "workgraph", "workorders", "schedules"]);
    expect(view.getByTestId("pane-menu-view:workorders").textContent).toBe("Work orders");
    for (const kind of ["memory", "workgraph", "workorders", "access", "schedules", "decisions"]) {
      expect(view.getByTestId(`pane-menu-view:${kind}`).querySelector("svg.pane-menu__icon use")?.getAttribute("href")).toBe(`#i-${kind}`);
    }
    expect(view.getByTestId("pane-menu-view:decisions").textContent).toBe("Decision Ledger");
    expect(view.getByTestId("pane-menu-view:gating").textContent).toBe("Approvals");
  });

  it("routes the picker shortcut to the focused pane in just one console", () => {
    const first = renderDock([agent("one", "One")]);
    const second = renderDock([agent("two", "Two")]);
    const title = within(first.view.container).getByTestId(`pane-title:${first.focusedPanelId}`);
    const shortcut = { key: "k", metaKey: true };
    fireEvent.keyDown(document.body, shortcut);
    fireEvent.keyDown(title, { ...shortcut, isComposing: true });
    fireEvent.keyDown(title, { ...shortcut, repeat: true });
    expect(document.querySelectorAll(".pane-menu").length).toBe(0);
    fireEvent.keyDown(title, shortcut);
    expect(title.getAttribute("aria-expanded")).toBe("true");
    expect(second.view.container.querySelector(".pane-menu")).toBeNull();
    expect(document.activeElement?.getAttribute("data-testid")).toBe("pane-menu-search");
  });

  it("lists every view when the host names none", () => {
    const { view, chatPaneId } = renderDock([agent("router", "Router")]);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    expect(ids(view.container, "pane-menu-view:")).toEqual(ALL_VIEWS);
    const files = view.getByTestId("pane-menu-view:files");
    expect(files.textContent).toBe("Files");
    expect(files.querySelector("svg.pane-menu__icon use")?.getAttribute("href")).toBe("#i-folder");
  });

  it("opens on its search field, filters views and agents, and picks with the keyboard", () => {
    const agents = [agent("router", "Router"), agent("billing", "Billing", { role: "domain" }), agent("memory-keeper", "Archivist")];
    const { view, chatPaneId, handlers } = renderDock(agents, ALL_VIEWS);
    const title = view.getByTestId(`pane-title:${chatPaneId}`);
    expect(title.getAttribute("aria-haspopup")).toBe("dialog");
    fireEvent.click(title);
    expect(title.getAttribute("aria-expanded")).toBe("true");
    const dialog = view.getByRole("dialog", { name: "Show in this pane" });
    const search = within(dialog).getByTestId("pane-menu-search");
    expect(document.activeElement?.getAttribute("data-testid")).toBe("pane-menu-search");
    expect(search.getAttribute("role")).toBe("combobox");

    fireEvent.change(search, { target: { value: "mem" } });
    expect(ids(view.container, "pane-menu-view:")).toEqual(["memory"]);
    expect(ids(view.container, "pane-menu-agent:")).toEqual(["memory-keeper"]);
    // The first match is active; the arrows move through what is listed.
    const active = () => view.container.querySelector('[role="option"][aria-selected="true"]')?.getAttribute("data-testid");
    expect(active()).toBe("pane-menu-view:memory");
    expect(search.getAttribute("aria-activedescendant")).toBe(view.getByTestId("pane-menu-view:memory").id);
    fireEvent.keyDown(search, { key: "ArrowDown" });
    expect(active()).toBe("pane-menu-agent:memory-keeper");
    fireEvent.keyDown(search, { key: "ArrowDown" });
    expect(active()).toBe("pane-menu-view:memory");
    fireEvent.keyDown(search, { key: "ArrowUp" });
    fireEvent.keyDown(search, { key: "Enter" });
    expect(handlers.onOpenTargetInPanel.mock.calls.at(-1)?.[0]).toBe(chatPaneId);
    expect((handlers.onOpenTargetInPanel.mock.calls.at(-1)?.[1] as MetaDockTarget).kind).toBe("agent-chat");
    expect(view.queryByRole("dialog") === null).toBe(true);

    fireEvent.click(title);
    fireEvent.change(view.getByTestId("pane-menu-search"), { target: { value: "zzz" } });
    expect(view.getByRole("dialog").textContent?.includes('Nothing matches "zzz".')).toBe(true);
    expect(view.queryByRole("listbox")).toBeNull();
    expect(view.getByRole("combobox").getAttribute("aria-expanded")).toBe("false");
    fireEvent.keyDown(view.getByRole("dialog"), { key: "Escape" });
    expect(view.queryByRole("dialog") === null).toBe(true);
    expect(document.activeElement?.getAttribute("data-testid")).toBe(`pane-title:${chatPaneId}`);
  });

  it("finds agents by words across name, team and role, and prefers an exact name or ID", () => {
    const partial = agent("worker-120", "Case 120", { group: "West" });
    const exact = agent("worker-12", "Case 12", { group: "East" });
    const { view, chatPaneId, handlers } = renderDock([partial, exact], ["workorders"]);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    const input = view.getByRole("combobox");
    const search = (value: string) => fireEvent.change(input, { target: { value } });
    search("orders  work");
    expect(ids(view.container, "pane-menu-view:")).toEqual(["workorders"]);
    search("EAST  analyst case");
    expect(ids(view.container, "pane-menu-agent:")).toEqual(["worker-12"]);
    for (const text of ["Case 12", "worker-12"]) {
      search(text);
      expect(ids(view.container, "pane-menu-agent:")).toEqual(["worker-12", "worker-120"]);
    }
    fireEvent.keyDown(input, { key: "Enter" });
    expect(handlers.onOpenTargetInPanel).toHaveBeenCalledWith(chatPaneId, buildDockTarget(exact));
  });

  it("keeps the active option in view when scrolling a virtual roster in either direction", () => {
    const agents = Array.from({ length: 300 }, (_, i) => agent(`member-${i}`, `Agent ${i}`));
    const { view, chatPaneId, handlers } = renderDock(agents, []);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    const input = view.getByRole("combobox");
    const list = view.getByRole("listbox");
    const selected = () => view.getByRole("option", { selected: true });
    // The first row starts below the 28px group label and 4px margin.
    fireEvent.scroll(list, { target: { scrollTop: 3033 } });
    expect(selected().getAttribute("aria-posinset")).toBe("102");
    expect(input.getAttribute("aria-activedescendant")).toBe(selected().id);
    expect(list.scrollTop).toBe(3033);
    fireEvent.scroll(list, { target: { scrollTop: 0 } });
    // The 440px fallback viewport fits thirteen complete options.
    expect(selected().getAttribute("aria-posinset")).toBe("13");
    expect(input.getAttribute("aria-activedescendant")).toBe(selected().id);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(handlers.onOpenTargetInPanel).toHaveBeenCalledWith(chatPaneId, buildDockTarget(agents[12]!));
  });

  it("reveals the same pointer selection when a smaller viewport would hide it", () => {
    let resizeList: () => void;
    vi.stubGlobal("ResizeObserver", class {
      constructor(private notify: () => void) {}
      observe(node: Element) {
        if (node.classList.contains("pane-menu__list")) resizeList = this.notify;
      }
      disconnect() {}
    });
    const agents = Array.from({ length: 100 }, (_, i) => agent(`member-${i}`, `Agent ${i}`));
    const { view, chatPaneId, handlers } = renderDock(agents, []);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    const list = view.getByRole("listbox");
    fireEvent.scroll(list, { target: { scrollTop: 1200 } });
    fireEvent.scroll(list, { target: { scrollTop: 0 } });
    const selected = view.getByRole("option", { selected: true });
    Object.defineProperty(list, "clientHeight", { value: 120 });
    act(() => resizeList());
    expect(list.scrollTop).toBeGreaterThan(0);
    expect(view.getByRole("option", { selected: true }).id).toBe(selected.id);
    fireEvent.keyDown(view.getByRole("combobox"), { key: "Enter" });
    expect(handlers.onOpenTargetInPanel).toHaveBeenCalledWith(chatPaneId, buildDockTarget(agents[12]!));
  });

  it("leaves modified and composing keys alone in the picker", () => {
    const { view, chatPaneId, handlers } = renderDock([agent("a", "Alice"), agent("b", "Bob")], []);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    const input = view.getByRole("combobox");
    expect(fireEvent.keyDown(input, { key: "ArrowDown", altKey: true })).toBe(true);
    expect(fireEvent.keyDown(input, { key: "Enter", ctrlKey: true })).toBe(true);
    expect(fireEvent.keyDown(input, { key: "Enter", isComposing: true })).toBe(true);
    expect(handlers.onOpenTargetInPanel).not.toHaveBeenCalled();
    expect(view.getByTestId("pane-menu-agent:a").getAttribute("aria-selected")).toBe("true");
  });

  it("keeps an explicit keyboard selection when the live roster reorders", () => {
    const anna = agent("anna", "Anna");
    const ben = agent("ben", "Ben");
    const { view, chatPaneId, refresh, handlers } = renderDock([anna, ben], []);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    const input = view.getByRole("combobox");
    fireEvent.keyDown(input, { key: "End" });
    refresh([ben, agent("chris", "Chris"), anna]);
    expect(view.getByTestId("pane-menu-agent:ben").getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(handlers.onOpenTargetInPanel).toHaveBeenCalledWith(chatPaneId, buildDockTarget(ben));
  });

  it("offers only valid dockable operator views and never saves their paths", () => {
    const { view, chatPaneId, handlers } = renderDock([agent("router", "Router")], ALL_VIEWS, [
      { id: "toolkit", label: "Toolkit setup", panel: "/tools/setup" },
      { id: "docs", label: "Toolkit docs", href: "/docs" },
      { id: "unavailable", label: "Toolkit unavailable", panel: "https://example.test/other" },
    ]);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    const input = view.getByRole("combobox");
    fireEvent.change(input, { target: { value: "toolkit" } });
    expect(view.getAllByRole("option").map(item => item.textContent)).toEqual(["Toolkit setup"]);
    fireEvent.keyDown(input, { key: "Enter" });
    const [panel, target] = handlers.onOpenTargetInPanel.mock.calls[0];
    expect(panel).toBe(chatPaneId);
    expect(target).toMatchObject({ kind: "operator-panel", buttonId: "toolkit" });
    expect(JSON.stringify(target)).not.toContain("/tools/setup");
  });

  it("opens a view in the pane it was opened from", () => {
    const { view, chatPaneId, handlers } = renderDock([agent("router", "Router")], ALL_VIEWS);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    fireEvent.click(view.getByTestId("pane-menu-view:workgraph"));
    expect(handlers.onOpenTargetInPanel.mock.calls.at(-1)?.[0]).toBe(chatPaneId);
    expect((handlers.onOpenTargetInPanel.mock.calls.at(-1)?.[1] as MetaDockTarget).kind).toBe("workgraph");
  });

  it("renders only the rows in sight of a long roster, and every agent stays findable", () => {
    const agents = Array.from({ length: 300 }, (_, index) => agent(`agent-${String(index).padStart(3, "0")}`, `Agent ${index}`));
    // A distant, non-matching agent only needs its name read when building
    // the index, never when opening the menu or refining the search.
    const distantName = vi.fn(() => "Agent 298");
    Object.defineProperty(agents[298]!, "label", { get: distantName });
    const { view, chatPaneId } = renderDock(agents, ALL_VIEWS);
    fireEvent.click(view.getByTestId(`pane-title:${chatPaneId}`));
    expect(distantName).not.toHaveBeenCalled();
    const rendered = ids(view.container, "pane-menu-agent:");
    expect(rendered.length > 0 && rendered.length < 40).toBe(true);
    expect(view.container.querySelector(".pane-menu__count")?.textContent).toBe("300");
    const input = view.getByTestId("pane-menu-search");
    fireEvent.change(input, { target: { value: "299" } });
    expect(distantName).toHaveBeenCalled();
    distantName.mockClear();
    fireEvent.change(input, { target: { value: "Agent 299" } });
    expect(ids(view.container, "pane-menu-agent:")).toEqual(["agent-299"]);
    expect(distantName).not.toHaveBeenCalled();
  });
});

describe("MetaDock pane chrome (B16)", () => {
  it("marks the focused pane quietly and names its controls", () => {
    const { view, focusedPanelId } = renderDock([agent("router", "Router")]);
    const pane = view.getByTestId(`pane:${focusedPanelId}`);
    expect(pane.classList.contains("is-focused")).toBe(true);
    expect(pane.getAttribute("data-focused")).toBe("true");
    const bar = pane.querySelector(".pane__bar");
    expect(bar?.classList.contains("cc-reveal-host")).toBe(true);
    for (const [part, label] of [["pane-split-right", "Split right"], ["pane-split-down", "Split down"], ["pane-close", "Close pane"]] as const) {
      const button = view.getByTestId(`${part}:${focusedPanelId}`);
      expect(button.getAttribute("aria-label")).toBe(label);
      // Revealed on hover or focus of the bar, never out of the tab order.
      expect(button.classList.contains("cc-reveal")).toBe(true);
      expect(button.tabIndex).toBe(0);
    }
    // No Unicode glyphs left in the bar.
    expect(/[◨⬓×▾]/.test(bar?.textContent || "")).toBe(false);
  });

  it("splits and closes from the bar", () => {
    const { view, focusedPanelId, handlers } = renderDock([agent("router", "Router")]);
    fireEvent.click(view.getByTestId(`pane-split-right:${focusedPanelId}`));
    fireEvent.click(view.getByTestId(`pane-split-down:${focusedPanelId}`));
    fireEvent.click(view.getByTestId(`pane-close:${focusedPanelId}`));
    expect(handlers.onSplitPanel.mock.calls).toEqual([[focusedPanelId, "right"], [focusedPanelId, "down"]]);
    expect(handlers.onClosePanel.mock.calls).toEqual([[focusedPanelId]]);
  });

  it("shows workspaces as tabs and a new-workspace button", () => {
    const { view, handlers } = renderDock([agent("router", "Router")]);
    const tabs = view.getAllByRole("tab");
    expect(tabs.length).toBe(1);
    expect(tabs[0]?.getAttribute("aria-selected")).toBe("true");
    // One pane: the name alone; the count appears from two panes on.
    expect(tabs[0]?.textContent).toBe("Router");
    expect(tabs[0]?.querySelector(".wstab__count") === null).toBe(true);
    const add = view.getByTestId("wstab-add");
    expect(add.getAttribute("aria-label")).toBe("New workspace");
    fireEvent.click(add);
    expect(handlers.onCreateTab).toHaveBeenCalledTimes(1);
    // One workspace: nothing to close.
    expect(view.queryByTestId(/^wstab-close:/) === null).toBe(true);
  });
});
