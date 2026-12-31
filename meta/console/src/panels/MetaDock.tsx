import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import React from "react";
import { collectConsoleDockPanelIds, consoleCustomPanelTarget, type ConsolePanelDefinition } from "@console-core";
import { Button, EmptyState, IconButton, PanelShell, Popover, ResizeHandle, SearchField, StatusMark, splitTechnicalId, useTabStrip } from "@console-components";
import type {
  ConsoleDockNode,
  ConsoleDockPanelSplitDirection,
  ConsoleDockTabView,
  ConsoleDockViewState,
} from "@console-core";
import type { ConsoleAgent, ConsoleSidebarButtonConfig } from "../types";
import type { MetaDockTarget } from "../lib/adapters";
import { buildControlTarget, buildDockTarget, buildOperatorPanelTarget, operatorPanelPath } from "../lib/adapters";
import { agentDisplayTitle } from "../../../packages/console-core/src/agent-title";
import { agentHealth, isAgentWorking } from "../lib/agent-status";
import { Icon } from "../icon";
import { lowerBound } from "../lib/virtual-rows";
import { NAV_ICON, NAV_LABEL, normalizeNavKind, workbenchNavKinds, type NavKind } from "./Sidebar";

interface MetaDockProps {
  viewState: ConsoleDockViewState<MetaDockTarget>;
  agents: ConsoleAgent[];
  renderPanelBody: (panel: { id: string; target?: MetaDockTarget | null }, browseAgents: () => void) => React.ReactNode;
  visibleControls?: NavKind[];
  customPanels?: readonly ConsolePanelDefinition[];
  sidebarButtons?: readonly ConsoleSidebarButtonConfig[];
  onSelectTab: (tabId: string) => void;
  onCloseTab: (tabId: string) => void;
  onCreateTab: () => void;
  onFocusPanel: (panelId: string) => void;
  maximized?: boolean;
  onMaximize?: (panelId: string | null) => void;
  onSplitPanel: (panelId: string, direction: ConsoleDockPanelSplitDirection) => void;
  onClosePanel: (panelId: string) => void;
  onResizeSplit: (splitId: string, ratio: number) => void;
  onOpenTargetInPanel: (panelId: string, target: MetaDockTarget) => void;
}

function shortcutHint(label: string, key: string, shift = false) {
  const apple = typeof navigator !== "undefined" && /Mac|iPad|iPhone/.test(navigator.platform);
  const modifier = apple ? (shift ? "⌘⇧" : "⌘") : (shift ? "Ctrl+Shift+" : "Ctrl+");
  return `${label} (${modifier}${key})`;
}

function tabPanelCount(node: ConsoleDockNode | null | undefined): number {
  if (!node) return 0;
  if (node.kind === "panel") return 1;
  return tabPanelCount(node.first) + tabPanelCount(node.second);
}

function WorkspaceTabs({
  tabs, activeId, workspaceId, switcher, onSelectTab, onCloseTab, onCreateTab,
}: Pick<MetaDockProps, "onSelectTab" | "onCloseTab" | "onCreateTab"> & {
  tabs: ConsoleDockTabView[];
  activeId?: string;
  workspaceId: string;
  switcher?: React.ReactNode;
}) {
  const strip = useTabStrip(activeId, tabs.length, true);
  const restoreFocus = React.useRef(false);
  React.useLayoutEffect(() => {
    if (!restoreFocus.current) return;
    restoreFocus.current = false;
    strip.ref.current?.querySelector<HTMLButtonElement>('[role="tab"][aria-selected="true"]')?.focus({ preventScroll: true });
  }, [activeId, tabs.length, strip.ref]);

  function close(id: string) {
    restoreFocus.current = true;
    onCloseTab(id);
  }

  return (
    <div className="workspace-bar">
      <div className="cc-tabs wstabs" {...strip} role="tablist" aria-label="Workspaces">
        {tabs.map((t) => {
          const isActive = t.id === activeId;
          const count = tabPanelCount(t.layout);
          const title = t.title || "untitled";
          return (
            <div
              key={t.id}
              data-tab-item=""
              role="presentation"
              className={`wstab cc-reveal-host ${isActive ? "is-active is-selected" : ""}`}
              data-testid={`wstab:${t.id}`}
            >
              <button
                type="button"
                role="tab"
                aria-selected={isActive}
                aria-controls={isActive ? workspaceId : undefined}
                tabIndex={isActive ? 0 : -1}
                onKeyDown={event => {
                  if (event.key !== "Delete" || tabs.length === 1 || event.repeat) return;
                  event.preventDefault();
                  close(t.id);
                }}
                className="wstab__select"
                onClick={() => onSelectTab(t.id)}
                title={title}
              >
                <span className="wstab__mark" aria-hidden="true" />
                <span className="wstab__name"><NumberedName>{title}</NumberedName></span>
                {count > 1 ? (
                  <span className="wstab__count" title={`${count} panes`}>
                    {count}
                    <span className="cc-visually-hidden"> panes</span>
                  </span>
                ) : null}
              </button>
              {tabs.length > 1 ? (
                <IconButton
                  label={`Close workspace ${title}`}
                  title="Close workspace (Delete)"
                  tabIndex={isActive ? 0 : -1}
                  glyph="close"
                  size="sm"
                  reveal
                  className="wstab__close"
                  data-testid={`wstab-close:${t.id}`}
                  onClick={(e) => { e.stopPropagation(); close(t.id); }}
                />
              ) : null}
            </div>
          );
        })}
      </div>
      <IconButton
        label="New workspace"
        title={shortcutHint("New workspace", "T")}
        glyph="plus"
        size="sm"
        className="wstab__add"
        data-testid="wstab-add"
        onClick={() => { restoreFocus.current = true; onCreateTab(); }}
      />
      {switcher}
    </div>
  );
}

interface Size { width: number; height: number }
interface Box extends Size { left: number; top: number }

/** Measure only split workspaces. A single pane always fills the surface. */
function useSplitSize(ref: React.RefObject<HTMLDivElement | null>, split: boolean) {
  const [size, setSize] = React.useState<Size | null>(null);
  React.useLayoutEffect(() => {
    const host = ref.current;
    if (!host || !split) return;
    function update({ width, height }: Size) {
      if (!width || !height) return;
      setSize(old => old?.width === width && old.height === height ? old : { width, height });
    }
    update(host.getBoundingClientRect());
    const Observer = host.ownerDocument.defaultView?.ResizeObserver;
    if (!Observer) return;
    const observer = new Observer(([entry]) => update(entry.contentRect));
    observer.observe(host);
    return () => observer.disconnect();
  }, [ref, split]);
  return split ? size : null;
}

function PaneSwitcher({ layout, viewState, onFocusPanel }: Pick<MetaDockProps, "viewState" | "onFocusPanel"> & { layout: ConsoleDockNode }) {
  const ids = collectConsoleDockPanelIds(layout);
  const at = Math.max(0, ids.findIndex(id => id === viewState.focusedPanelId));
  const move = (offset: number) => {
    const id = ids[(at + offset + ids.length) % ids.length];
    if (id) onFocusPanel(id);
  };
  return (
    <div className="pane-switcher" role="group" aria-label="Split panes">
      <IconButton size="sm" label="Previous pane" glyph="chevron" onClick={() => move(-1)} />
      <span aria-live="polite">Pane {at + 1} of {ids.length}</span>
      <IconButton size="sm" label="Next pane" glyph="chevron" onClick={() => move(1)} />
    </div>
  );
}

/** Focus follows a split initiated inside the dock. On closing a pane,
 * return to the control that opened it when that control still exists. */
function useSplitFocus(dock: React.RefObject<HTMLDivElement | null>, tab?: ConsoleDockTabView, focused?: string | null) {
  const previous = React.useRef<{ tab: string; ids: string[]; focused?: string | null } | null>(null);
  const openers = React.useRef(new Map<string, HTMLElement>());
  React.useLayoutEffect(() => {
    const host = dock.current;
    const before = previous.current;
    const ids = collectConsoleDockPanelIds(tab?.layout);
    previous.current = tab ? { tab: tab.id, ids, focused } : null;
    const saved = openers.current;
    if (!host || !tab || !focused || before?.tab !== tab.id) {
      saved.clear();
      return;
    }
    const opening = ids.length > before.ids.length && !before.ids.includes(focused);
    const closing = before.focused && !ids.includes(before.focused) && ids.length < before.ids.length;
    const restore = closing && before.focused ? saved.get(before.focused) : null;
    for (const [id, control] of saved) {
      if (!ids.includes(id) || !host.contains(control)) saved.delete(id);
    }
    if (!opening && !closing) return;
    const current = host.querySelector<HTMLElement>(".pane.is-focused");
    const doc = host.ownerDocument;
    const active = doc.activeElement;
    // Keep an explicit focus choice in a new pane or outside this workspace.
    if (!current || current.contains(active) || (active !== doc.body && !host.contains(active))) return;
    if (opening && doc.defaultView && active instanceof doc.defaultView.HTMLElement && active.closest(".pane")) {
      saved.set(focused, active);
    }
    const target = restore && current.contains(restore) && !restore.matches(":disabled")
      ? restore : current.querySelector<HTMLElement>(".pane__title");
    target?.focus({ preventScroll: true });
    if (target && doc.activeElement !== target) current.querySelector<HTMLElement>(".pane__title")?.focus({ preventScroll: true });
  }, [dock, tab?.id, tab?.layout, focused]);
}

export function MetaDock({
  viewState,
  agents,
  renderPanelBody,
  visibleControls,
  customPanels,
  sidebarButtons,
  onSelectTab,
  onCloseTab,
  onCreateTab,
  onFocusPanel,
  maximized,
  onMaximize,
  onSplitPanel,
  onClosePanel,
  onResizeSplit,
  onOpenTargetInPanel,
}: MetaDockProps): React.JSX.Element {
  const workspaceId = React.useId();
  const dockRef = React.useRef<HTMLDivElement>(null);
  const tabs = viewState.tabs;
  const activeTab = tabs.find((t) => t.id === viewState.activeTabId) ?? tabs[0];
  const focusedId = viewState.focusedPanelId;

  const surface = React.useRef<HTMLDivElement>(null);
  const split = activeTab?.layout.kind === "split";
  const size = useSplitSize(surface, split);
  const { sizes, min } = React.useMemo(() => {
    const sizes = new Map<ConsoleDockNode, Size>();
    return { sizes, min: activeTab ? sizeTree(activeTab.layout, sizes) : null };
  }, [activeTab?.layout]);
  const compact = !!size && !!min && (size.width < min.width || size.height < min.height);
  useSplitFocus(dockRef, activeTab, focusedId);

  // Subscribe once. Streaming updates replace the view state and callbacks
  // frequently, even when the workspace and keyboard routing are unchanged.
  const keyHandler = React.useRef<(event: KeyboardEvent) => void>(() => {});
  React.useLayoutEffect(() => {
    keyHandler.current = (event) => {
      if (event.altKey || event.defaultPrevented || event.isComposing || event.keyCode === 229 || event.repeat) return;
      const modifier = event.metaKey || event.ctrlKey;
      const restore = maximized && !modifier && !event.shiftKey && event.key === "Escape";
      if (!modifier && !restore) return;
      const root = dockRef.current;
      if (!root || root.closest("[inert]")) return;
      const target = event.target;
      // Do not take shortcuts from a host page or another embedded console.
      const doc = root.ownerDocument;
      const view = doc.defaultView;
      if (!view) return;
      const scope = root.closest(".meta-shell") ?? root.parentElement;
      if (target instanceof view.Element && target !== doc.body && !scope?.contains(target)) return;
      if (target === doc.body && doc.querySelectorAll(".mkdock").length > 1) return;
      if (target instanceof view.HTMLElement && (
        target.isContentEditable || target.closest("input, textarea, select, [contenteditable], [role=dialog], [role=menu], .cc-popover")
      )) return;
      if (root.ownerDocument.querySelector("[aria-modal=true]")) return;
      const key = event.key.toLowerCase();
      if (onMaximize && focusedId && (restore || (key === "enter" && event.shiftKey))) {
        if (restore && target instanceof view.Element && target !== doc.body && !root.contains(target)) return;
        event.preventDefault();
        onMaximize(maximized ? null : focusedId);
      } else if (key === "k" && !event.shiftKey) {
        const picker = root.querySelector<HTMLButtonElement>(".pane.is-focused .pane__title");
        if (!picker || picker.getAttribute("aria-expanded") === "true") return;
        event.preventDefault();
        picker.click();
      } else if (key === "d" && focusedId) {
        event.preventDefault();
        onSplitPanel(focusedId, event.shiftKey ? "down" : "right");
      } else if (key === "w" && !event.shiftKey && focusedId) {
        event.preventDefault();
        onClosePanel(focusedId);
      } else if (key === "t" && !event.shiftKey) {
        event.preventDefault();
        onCreateTab();
      } else if (event.shiftKey && tabs.length > 1) {
        const forward = key === "]" || key === "}";
        if (!forward && key !== "[" && key !== "{") return;
        event.preventDefault();
        const index = tabs.findIndex((tab) => tab.id === activeTab?.id);
        const next = tabs[(index + (forward ? 1 : -1) + tabs.length) % tabs.length];
        if (next) onSelectTab(next.id);
      }
    };
  });
  React.useEffect(() => {
    const listener = (event: KeyboardEvent) => keyHandler.current(event);
    const view = dockRef.current?.ownerDocument.defaultView;
    view?.addEventListener("keydown", listener);
    return () => view?.removeEventListener("keydown", listener);
  }, []);

  return (
    <div className="mkdock" data-testid="mkdock" data-maximized={maximized || undefined}>
      <WorkspaceTabs
        tabs={tabs}
        activeId={activeTab?.id}
        workspaceId={workspaceId}
        switcher={compact && activeTab && (
          <PaneSwitcher layout={activeTab.layout} viewState={viewState} onFocusPanel={onFocusPanel} />
        )}
        onSelectTab={onSelectTab}
        onCloseTab={onCloseTab}
        onCreateTab={onCreateTab}
      />
      <div className="dock" ref={dockRef} data-compact-split={compact || maximized || undefined} role={maximized ? "region" : "tabpanel"} id={workspaceId} aria-label={activeTab?.title || "Workspace"}>
        <div ref={surface} className="dock__surface">
          {activeTab && (
            <DockLayout
              node={activeTab.layout}
              sizes={sizes}
              size={split ? (compact ? min : size ?? min) : null}
              viewState={viewState}
              agents={agents}
              visibleControls={visibleControls}
              customPanels={customPanels}
              sidebarButtons={sidebarButtons}
              renderPanelBody={renderPanelBody}
              onFocusPanel={onFocusPanel}
              maximized={maximized}
              onMaximize={onMaximize}
              onSplitPanel={onSplitPanel}
              onClosePanel={onClosePanel}
              onResizeSplit={onResizeSplit}
              onOpenTargetInPanel={onOpenTargetInPanel}
            />
          )}
        </div>
      </div>
    </div>
  );
}

interface DockLayoutProps extends Pick<MetaDockProps,
  "viewState" | "agents" | "renderPanelBody" |
  "maximized" | "onMaximize" | "visibleControls" | "customPanels" | "sidebarButtons" | "onFocusPanel" | "onSplitPanel" | "onClosePanel" | "onResizeSplit" | "onOpenTargetInPanel"
> {
  node: ConsoleDockNode;
  sizes: Map<ConsoleDockNode, Size>;
  size: Size | null;
}

/** Compute each branch's minimum size once per layout, bottom up. */
function sizeTree(node: ConsoleDockNode, sizes: Map<ConsoleDockNode, Size>): Size {
  if (node.kind === "panel") return { width: 264, height: 320 };
  const first = sizeTree(node.first, sizes);
  const second = sizeTree(node.second, sizes);
  sizes.set(node.first, first);
  sizes.set(node.second, second);
  return node.direction === "horizontal"
    ? { width: first.width + second.width + 6, height: Math.max(first.height, second.height) }
    : { width: Math.max(first.width, second.width), height: first.height + second.height + 6 };
}

/**
 * Each pane stays in a keyed slot at the same depth. Nesting React
 * subtrees as the split tree changes would unmount live chats, inputs,
 * embedded apps and scroll positions when a neighbour opens or closes.
 * Only slot geometry changes during a drag. A memoized pane does no work.
 */
function DockLayout({ node, size, sizes, onResizeSplit, ...props }: DockLayoutProps): React.JSX.Element {
  const [preview, setPreview] = React.useState<{ id: string; percent: number } | null>(null);
  const elements: React.ReactNode[] = [];
  function place(branch: ConsoleDockNode, box: Box) {
    if (branch.kind === "panel") {
      elements.push(
        <div className="dock__slot" key={`pane:${branch.panelId}`} style={size ? box : undefined}>
          <StablePane {...props} panelId={branch.panelId} />
        </div>,
      );
      return;
    }
    const horizontal = branch.direction === "horizontal";
    const axis = horizontal ? "width" : "height";
    const start = horizontal ? "left" : "top";
    const first = sizes.get(branch.first)![axis];
    const second = sizes.get(branch.second)![axis];
    const percent = typeof branch.ratio === "number" && Number.isFinite(branch.ratio)
      ? Math.round(Math.max(12, Math.min(88, branch.ratio * 100))) : 50;
    const span = box[axis] - 6;
    const ratio = (preview?.id === branch.id ? preview.percent : percent) / 100;
    const offset = Math.max(first, Math.min(span - second, span * ratio));
    const property = horizontal ? "gridTemplateColumns" : "gridTemplateRows";
    place(branch.first, { ...box, [axis]: offset });
    elements.push(
      <div
        key={`split:${branch.id}`}
        className={horizontal ? "split split--h" : "split split--v"}
        style={{ ...box, [property]: `${offset}px 6px auto` }}
      >
        <ResizeHandle
          className={horizontal ? "split__handle split__handle--h" : "split__handle split__handle--v"}
          testId={`split-handle:${branch.id}`}
          axis={horizontal ? "x" : "y"} label={horizontal ? "Resize columns" : "Resize rows"}
          min={12} max={88} unit="%" value={percent} step={2} minimumPixels={[first, second]}
          onPreview={(_, next, original) => setPreview(next === original ? null : { id: branch.id, percent: next })}
          onCommit={next => { setPreview(null); onResizeSplit(branch.id, next / 100); }}
          onReset={() => { setPreview(null); onResizeSplit(branch.id, 0.5); }}
        />
      </div>,
    );
    place(branch.second, { ...box, [start]: box[start] + offset + 6, [axis]: span - offset });
  }
  place(node, { left: 0, top: 0, width: size?.width ?? 0, height: size?.height ?? 0 });
  return <>{elements}</>;
}

interface PaneViewProps extends Pick<MetaDockProps,
  "viewState" | "agents" | "renderPanelBody" |
  "maximized" | "onMaximize" | "visibleControls" | "customPanels" | "sidebarButtons" | "onFocusPanel" | "onSplitPanel" | "onClosePanel" | "onOpenTargetInPanel"
> {
  panelId: string;
}

/** The pane title's icon: the view's own, a chat for an agent, a cube for a custom panel. */
function paneTargetIcon(target: MetaDockTarget | null | undefined): string | null {
  if (!target) return null;
  const nav = normalizeNavKind(target.kind);
  if (nav) return NAV_ICON[nav];
  if (target.kind === "agent-chat") return "i-chat";
  if (target.kind === "identity-inspect") return "i-person";
  if (target.kind === "custom/panel") return "i-cube";
  if (target.kind === "operator-panel") return "i-open";
  return null;
}

const StablePane = React.memo(PaneView);

function PaneView({
  panelId, viewState, agents, renderPanelBody, visibleControls, customPanels, sidebarButtons,
  maximized, onMaximize, onFocusPanel, onSplitPanel, onClosePanel, onOpenTargetInPanel,
}: PaneViewProps): React.JSX.Element | null {
  // Every hook before the first return.
  const [menu, setMenu] = React.useState<"all" | "agents" | null>(null);
  const menuOpen = menu !== null;
  const browseAgents = React.useCallback(() => setMenu("agents"), []);
  const titleRef = React.useRef<HTMLButtonElement | null>(null);
  const menuId = `${React.useId()}-pane-menu`;
  const panel = viewState.panels.find((p) => p.id === panelId);
  if (!panel) return null;

  const isFocused = viewState.focusedPanelId === panelId;
  const title = panel.title || panel.target?.title || "untitled";
  const target = panel.target;
  const subId = target?.kind === "agent-chat"
    ? (target.identity || target.memberId)
    : target?.kind === "identity-inspect"
      ? target.identity
      : undefined;
  const icon = paneTargetIcon(target);
  const expanded = isFocused && maximized;
  const expandLabel = expanded ? "Restore layout" : "Maximize pane";

  return (
    <div
      className={`pane ${isFocused ? "is-focused" : ""}`}
      role="region"
      aria-label={`${title} pane${viewState.panels.length > 1 ? ` ${viewState.panels.indexOf(panel) + 1}` : ""}`}
      onMouseDown={() => { if (!isFocused) onFocusPanel(panelId); }}
      onFocus={() => { if (!isFocused) onFocusPanel(panelId); }}
      data-testid={`pane:${panelId}`}
      data-focused={isFocused ? "true" : undefined}
    >
      {/* The pane bar (B16): the title opens the pane menu; split and close
          show on hover or focus of the bar. */}
      <div className="pane__bar cc-reveal-host">
        <button
          ref={titleRef}
          type="button"
          className="pane__title"
          aria-haspopup="dialog"
          aria-expanded={menuOpen}
          aria-controls={menuOpen ? menuId : undefined}
          onClick={(e) => { e.stopPropagation(); setMenu(menuOpen ? null : "all"); }}
          data-testid={`pane-title:${panelId}`}
          aria-keyshortcuts={isFocused ? "Control+k Meta+k" : undefined}
          title={shortcutHint("Choose a view or agent", "K")}
        >
          {icon ? <Icon name={icon} className="pane__title-icon" /> : null}
          <span className="pane__title-text" title={subId}><NumberedName>{title}</NumberedName></span>
          <Icon name="i-chevron" className="pane__caret" />
        </button>
        <PaneMenu
          open={menuOpen}
          id={menuId}
          testId={`pane-menu:${panelId}`}
          anchorRef={titleRef}
          agents={agents}
          visibleControls={visibleControls}
          customPanels={customPanels}
          sidebarButtons={sidebarButtons}
          agentsOnly={menu === "agents"}
          onClose={() => setMenu(null)}
          onPick={(picked) => {
            setMenu(null);
            titleRef.current?.focus({ preventScroll: true });
            onOpenTargetInPanel(panelId, picked);
          }}
        />
        <span className="pane__spacer" />
        {onMaximize ? (
          <IconButton
            label={expandLabel}
            title={shortcutHint(expandLabel, "Enter", true)}
            icon={<Icon name={expanded ? "i-collapse" : "i-expand"} />}
            size="sm"
            reveal={!isFocused}
            className="pane__btn pane__maximize"
            data-testid={`pane-maximize:${panelId}`}
            aria-keyshortcuts={isFocused ? "Control+Shift+Enter Meta+Shift+Enter" : undefined}
            onClick={(event) => {
              event.stopPropagation();
              if (!isFocused) onFocusPanel(panelId);
              onMaximize(expanded ? null : panelId);
            }}
          />
        ) : null}
        <IconButton
          label="Split right"
          title={shortcutHint("Split right", "D")}
          icon={<Icon name="i-split-right" />}
          size="sm"
          reveal
          className="pane__btn"
          data-testid={`pane-split-right:${panelId}`}
          onClick={(e) => { e.stopPropagation(); onSplitPanel(panelId, "right"); }}
        />
        <IconButton
          label="Split down"
          title={shortcutHint("Split down", "D", true)}
          icon={<Icon name="i-split-down" />}
          size="sm"
          reveal
          className="pane__btn"
          data-testid={`pane-split-down:${panelId}`}
          onClick={(e) => { e.stopPropagation(); onSplitPanel(panelId, "down"); }}
        />
        <IconButton
          label="Close pane"
          title={shortcutHint("Close pane", "W")}
          glyph="close"
          size="sm"
          reveal
          className="pane__btn pane__close"
          data-testid={`pane-close:${panelId}`}
          onClick={(e) => { e.stopPropagation(); onClosePanel(panelId); }}
        />
      </div>
      <div className="pane__body">
        {target ? renderPanelBody({ id: panelId, target }, browseAgents) : (
          <PanelShell>
            <EmptyState
              title="Choose a view or agent"
              body="Open a panel or start a conversation in this pane."
              action={<Button onClick={() => setMenu("all")}>Browse views and agents</Button>}
            />
          </PanelShell>
        )}
      </div>
    </div>
  );
}

/**
 * An agent's identity in the pane menu, as demoted detail: it tells apart
 * agents that share a title. Muted small mono, middle-truncated so the
 * distinguishing tail stays visible, the full value in the tooltip. The
 * text content stays exactly the identity.
 */
function PaneMenuIdentity({ value }: { value: string }): React.JSX.Element {
  const parts = splitTechnicalId(value);
  return (
    <span className="pane-menu__id" title={value}>
      <span className="pane-menu__id-head">{parts.head}</span>
      {parts.tail ? <span className="pane-menu__id-tail">{parts.tail}</span> : null}
    </span>
  );
}

/** One line of the pane menu: a group's label, or something it can show. */
type PaneMenuRow =
  | { kind: "label"; key: string; text: string; count?: number }
  | { kind: "view"; key: string; nav: NavKind }
  | { kind: "custom"; key: string; panel: ConsolePanelDefinition }
  | { kind: "operator"; key: string; button: ConsoleSidebarButtonConfig }
  | { kind: "agent"; key: string; agent: ConsoleAgent };

type PaneMenuOption = Exclude<PaneMenuRow, { kind: "label" }>;

/** Row heights the menu's list lays out with; dock.css matches them. */
const PANE_MENU_ROW_HEIGHT = 30;
const PANE_MENU_LABEL_HEIGHT = 28;
const PANE_MENU_MARGIN = 4;
/** The list's height when it cannot be measured (no layout). */
const PANE_MENU_FALLBACK_HEIGHT = 440;
const PANE_MENU_OVERSCAN = 6;
const NO_PANELS: readonly ConsolePanelDefinition[] = [];

function paneMenuRowHeight(row: PaneMenuRow): number {
  return row.kind === "label" ? PANE_MENU_LABEL_HEIGHT : PANE_MENU_ROW_HEIGHT;
}

interface PaneMenuProps {
  open: boolean;
  agentsOnly: boolean;
  id: string;
  testId: string;
  anchorRef: React.RefObject<HTMLElement | null>;
  agents: ConsoleAgent[];
  visibleControls?: NavKind[];
  customPanels?: readonly ConsolePanelDefinition[];
  sidebarButtons?: readonly ConsoleSidebarButtonConfig[];
  onClose: () => void;
  onPick: (target: MetaDockTarget) => void;
}

/**
 * The pane menu (B16): every view the sidebar lists, in its order and with
 * its icons, the custom panels, then every agent, under a search field. The
 * list is a listbox the search field drives (arrows move, Enter shows the
 * choice in the pane, Escape closes); a long roster renders only the rows in
 * sight.
 */
function PaneMenu({ open, ...rest }: PaneMenuProps): React.JSX.Element | null {
  if (!open) return null;
  return <PaneMenuBody {...rest} />;
}

function PaneMenuBody({
  agentsOnly,
  id,
  testId,
  anchorRef,
  agents,
  visibleControls,
  customPanels = NO_PANELS,
  sidebarButtons,
  onClose,
  onPick,
}: Omit<PaneMenuProps, "open">): React.JSX.Element {
  const [query, setQuery] = React.useState("");
  // Roster order can change while the picker is open. Keep the chosen
  // identity selected even if its row moves before Enter.
  const [activeKey, setActiveKey] = React.useState<string | null>(null);
  const pointer = React.useRef(false);
  const [scrollTop, setScrollTop] = React.useState(0);
  const [listHeight, setListHeight] = React.useState(0);
  const listRef = React.useRef<HTMLDivElement | null>(null);
  const needle = query.trim().toLowerCase();
  const prompt = agentsOnly ? "Find an agent" : "Find a view or an agent";
  const navKinds = React.useMemo(() => agentsOnly ? [] : workbenchNavKinds(visibleControls), [agentsOnly, visibleControls]);
  const operatorPanels = React.useMemo(() => (sidebarButtons ?? []).filter(button =>
    button.id && button.label && operatorPanelPath(button.panel)), [sidebarButtons]);
  // Opening a large roster only needs names for the visible rows. Build the
  // search index once the user starts typing, then reuse it across keys.
  const searching = Boolean(needle);
  const agentIndex = React.useMemo(() => searching ? agents.map(agent => {
    const name = agentDisplayTitle(agent).toLowerCase();
    const search = [name, agent.label, agent.identity, agent.member_id, agent.role, agent.group,
      agent.presentation_group, agent.labels?.console_group, agent.labels?.group, agent.mob_id].join(" ").toLowerCase();
    return { agent, name, search };
  }) : null, [agents, searching]);
  const rows = React.useMemo<PaneMenuRow[]>(() => {
    const words = needle.split(/\s+/);
    const text = words.join(" ");
    const matches = (value: string) => words.every(word => value.includes(word));
    const views = navKinds.filter(kind => !needle || matches(NAV_LABEL[kind].toLowerCase()));
    const panels = agentsOnly ? [] : customPanels.filter(panel => !needle || matches(panel.title.toLowerCase()));
    const operators = agentsOnly ? [] : operatorPanels.filter(button => !needle || matches(button.label.toLowerCase()));
    let matching = agents;
    if (agentIndex) {
      // Enter chooses the first match. Keep exact names and IDs ahead of
      // longer prefixes, retaining roster order within each group.
      const exact: ConsoleAgent[] = [];
      const partial: ConsoleAgent[] = [];
      for (const { agent, name, search } of agentIndex) {
        if (!matches(search)) continue;
        const full = name === text || agent.identity?.toLowerCase() === text || agent.member_id.toLowerCase() === text;
        (full ? exact : partial).push(agent);
      }
      matching = exact.concat(partial);
    }
    const out: PaneMenuRow[] = [];
    if (views.length || panels.length || operators.length) {
      out.push({ kind: "label", key: "label:views", text: "Views" });
      for (const nav of views) out.push({ kind: "view", key: `view:${nav}`, nav });
      for (const panel of panels) out.push({ kind: "custom", key: `custom:${panel.id}`, panel });
      for (const button of operators) out.push({ kind: "operator", key: `operator:${button.id}`, button });
    }
    if (matching.length > 0) {
      out.push({ kind: "label", key: "label:agents", text: "Agents", count: matching.length });
      for (const agent of matching) out.push({ kind: "agent", key: `agent:${agent.identity || agent.member_id}`, agent });
    }
    return out;
  }, [agentsOnly, customPanels, navKinds, needle, operatorPanels, agents, agentIndex]);
  const { options, tops, optionIndexes, byKey, total } = React.useMemo(() => {
    const options: Array<{ row: PaneMenuOption; index: number }> = [];
    const optionIndexes: number[] = [];
    const byKey = new Map<string, number>();
    const tops: number[] = [];
    let total = 0;
    rows.forEach((row, index) => {
      tops.push(total);
      optionIndexes.push(options.length);
      if (row.kind !== "label") {
        byKey.set(row.key, options.length);
        options.push({ row, index });
      }
      total += paneMenuRowHeight(row);
    });
    return { options, tops, optionIndexes, byKey, total };
  }, [rows]);
  const activeIndex = activeKey ? byKey.get(activeKey) ?? 0 : 0;
  const setActive = (index: number) => setActiveKey(options[index]?.row.key ?? null);
  const activeOption = options[activeIndex];

  React.useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const measure = () => setListHeight(list.clientHeight);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(list);
    return () => observer.disconnect();
  }, []);

  const viewport = listHeight || PANE_MENU_FALLBACK_HEIGHT;
  const activeTop = activeOption ? tops[activeOption.index] : undefined;
  // After a wheel or touch scroll, shrinking the viewport can hide the
  // selected row. Reveal it again only on resize or keyboard movement,
  // leaving the operator's scroll alone while the live roster updates.
  React.useLayoutEffect(() => { pointer.current = false; }, [viewport]);
  React.useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || activeTop === undefined || pointer.current) return;
    const bottom = activeTop + PANE_MENU_ROW_HEIGHT + 2 * PANE_MENU_MARGIN;
    if (activeTop < list.scrollTop) list.scrollTop = activeIndex === 0 ? 0 : activeTop;
    else if (bottom > list.scrollTop + viewport) list.scrollTop = bottom - viewport;
    setScrollTop(list.scrollTop);
  }, [activeTop, activeIndex, viewport]);

  const start = Math.max(0, lowerBound(tops, scrollTop) - 1 - PANE_MENU_OVERSCAN);
  const end = Math.min(rows.length, lowerBound(tops, scrollTop + viewport) + PANE_MENU_OVERSCAN);
  const pageSize = Math.max(1, Math.floor(viewport / PANE_MENU_ROW_HEIGHT) - 1);
  const pick = (row: PaneMenuOption) => {
    if (row.kind === "view") onPick(buildControlTarget(row.nav));
    else if (row.kind === "custom") onPick(consoleCustomPanelTarget(row.panel));
    else if (row.kind === "operator") onPick(buildOperatorPanelTarget(row.button));
    else onPick(buildDockTarget(row.agent));
  };
  const optionId = (index: number) => `${id}-option-${index}`;

  // Wheel and touch scrolling can unmount the active option. Follow the
  // closest fully visible choice so Enter always opens a visible result.
  const followScroll = (event: React.UIEvent<HTMLDivElement>) => {
    const scroll = event.currentTarget.scrollTop;
    setScrollTop(scroll);
    if (activeTop === undefined) return;
    const first = scroll - PANE_MENU_MARGIN;
    const last = first + viewport - PANE_MENU_ROW_HEIGHT;
    if (activeTop >= first && activeTop <= last) return;
    // optionIndexes maps a group heading to its following option. Looking
    // just past the last fitting row also skips headings at the lower edge.
    const above = activeTop < first;
    const edge = lowerBound(tops, above ? first : Math.floor(last) + 1);
    const next = (optionIndexes[edge] ?? options.length) - (above ? 0 : 1);
    if (options[next] && next !== activeIndex) {
      pointer.current = true;
      setActive(next);
    }
  };

  const onSearchKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.defaultPrevented || event.altKey || event.metaKey || event.ctrlKey) return;
    if (event.nativeEvent.isComposing || event.keyCode === 229 || options.length === 0) return;
    pointer.current = false;
    if (!query && (event.key === "Home" || event.key === "End")) {
      event.preventDefault();
      setActive(event.key === "Home" ? 0 : options.length - 1);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      setActive((activeIndex + 1) % options.length);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActive((activeIndex - 1 + options.length) % options.length);
    } else if (event.key === "PageDown") {
      event.preventDefault();
      setActive(Math.min(options.length - 1, activeIndex + pageSize));
    } else if (event.key === "PageUp") {
      event.preventDefault();
      setActive(Math.max(0, activeIndex - pageSize));
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (activeOption && !event.repeat) pick(activeOption.row);
    }
  };

  return (
    <Popover
      open
      anchorRef={anchorRef}
      onClose={onClose}
      role="dialog"
      ariaLabel="Show in this pane"
      placement="bottom-start"
      width={320}
      id={id}
      testId={testId}
      className="pane-menu"
      initialFocus={(popover) => popover.querySelector<HTMLElement>("input")}
    >
      <div className="pane-menu__search">
        <SearchField
          label={prompt}
          placeholder={prompt}
          autoComplete="off"
          value={query}
          onChange={(value) => {
            setQuery(value);
            pointer.current = false;
            setActiveKey(null);
            if (listRef.current) listRef.current.scrollTop = 0;
            setScrollTop(0);
          }}
          role="combobox"
          aria-expanded={rows.length > 0}
          aria-controls={rows.length ? `${id}-list` : undefined}
          aria-autocomplete="list"
          aria-activedescendant={activeOption && activeOption.index >= start && activeOption.index < end
            ? optionId(activeOption.index) : undefined}
          onKeyDown={onSearchKeyDown}
          testId="pane-menu-search"
        />
      </div>
      <div
        ref={listRef}
        id={`${id}-list`}
        className="pane-menu__list"
        role={rows.length ? "listbox" : undefined}
        aria-label={rows.length ? (agentsOnly ? "Agents" : "Views and agents") : undefined}
        onScroll={followScroll}
      >
        {rows.length === 0 ? (
          <div className="pane-menu__empty" role="status">
            {needle ? `Nothing matches "${query.trim()}".` : agentsOnly ? "No agents available." : "No views or agents available."}
          </div>
        ) : (
          <div className="pane-menu__space" style={{ height: `${total}px` }}>
            {rows.slice(start, end).map((row, offset) => {
              const index = start + offset;
              const top = tops[index] ?? 0;
              const style: React.CSSProperties = { transform: `translateY(${top}px)` };
              if (row.kind === "label") {
                return (
                  <div key={row.key} className="pane-menu__label" style={style} role="presentation">
                    <span>{row.text}</span>
                    {row.count !== undefined ? <span className="pane-menu__count">{row.count}</span> : null}
                  </div>
                );
              }
              const optionIndex = optionIndexes[index]!;
              const isActive = activeOption?.index === index;
              const common = {
                id: optionId(index),
                role: "option" as const,
                "aria-selected": isActive,
                "aria-setsize": options.length,
                "aria-posinset": optionIndex + 1,
                className: `pane-menu__item${isActive ? " is-active" : ""}`,
                style,
                onMouseDown: (event: React.MouseEvent) => event.preventDefault(),
                onMouseMove: () => {
                  if (optionIndex !== activeIndex) {
                    pointer.current = true;
                    setActive(optionIndex);
                  }
                },
                onClick: () => pick(row),
              };
              if (row.kind === "view") {
                return (
                  <div key={row.key} {...common} data-testid={`pane-menu-view:${row.nav}`}>
                    <Icon name={NAV_ICON[row.nav]} className="pane-menu__icon" />
                    <span className="pane-menu__name">{NAV_LABEL[row.nav]}</span>
                  </div>
                );
              }
              if (row.kind === "custom") {
                return (
                  <div key={row.key} {...common} data-testid={`pane-menu-custom-panel:${row.panel.id}`}>
                    <Icon name="i-cube" className="pane-menu__icon" />
                    <span className="pane-menu__name">{row.panel.title}</span>
                  </div>
                );
              }
              if (row.kind === "operator") {
                return (
                  <div key={row.key} {...common} data-testid={`pane-menu-operator:${row.button.id}`}>
                    <Icon name="i-open" className="pane-menu__icon" />
                    <span className="pane-menu__name">{row.button.label}</span>
                  </div>
                );
              }
              const health = agentHealth(row.agent);
              const working = isAgentWorking(row.agent);
              return (
                <div
                  key={row.key}
                  {...common}
                  data-state={(row.agent.state || "").toLowerCase()}
                  data-testid={`pane-menu-agent:${row.agent.member_id}`}
                >
                  <StatusMark
                    tone={health.problem ? health.tone : working ? "live" : health.tone}
                    className="pane-menu__mark"
                  />
                  <span className="pane-menu__name"><NumberedName>{agentDisplayTitle(row.agent)}</NumberedName></span>
                  <PaneMenuIdentity value={row.agent.identity || row.agent.member_id} />
                </div>
              );
            })}
          </div>
        )}
      </div>
    </Popover>
  );
}
