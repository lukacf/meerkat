import React from "react";
import { ResizeHandle } from "@console-components";
import { findPaneResizeRoot } from "../lib/pane-resize";
import { useBrowserPreference } from "../lib/preference-scope";

type Side = "sidebar" | "rail";
type Layout = "phone" | "tablet" | "desktop";

function layoutFor(width: number): Layout {
  return width < 560 ? "phone" : width < 1100 ? "tablet" : "desktop";
}

/** Narrow workbenches borrow the space of the side panes without changing
 * the user's saved desktop layout. Measure the host, including when embedded. */
export function useWorkbenchLayout(
  scope: string | null,
  sidebarDefault: boolean,
  railDefault: boolean,
  railVisible: boolean,
) {
  const [sidebar, setSidebar] = useBrowserPreference("meta-console-sidebar-collapsed", scope);
  const [rail, setRail] = useBrowserPreference("meta-console-rail-collapsed", scope);
  // Use the host's measured width once attached. A hidden or unmeasured
  // document starts with the saved layout, as it does on the server.
  const [layout, setLayout] = React.useState(() => layoutFor(
    typeof document === "undefined" ? 1280 : document.documentElement.clientWidth || 1280,
  ));
  const [drawer, setDrawer] = React.useState<Side | null>(null);
  const shell = React.useRef<HTMLDivElement | null>(null);
  const observer = React.useRef<ResizeObserver | null>(null);
  const attach = React.useCallback((node: HTMLDivElement | null) => {
    observer.current?.disconnect();
    shell.current = node;
    if (!node) return;
    function measure(width: number) {
      if (width > 0) setLayout(layoutFor(width));
    }
    measure(node.clientWidth);
    if (typeof ResizeObserver !== "undefined") {
      observer.current = new ResizeObserver(([entry]) => measure(entry.contentRect.width));
      observer.current.observe(node);
    }
  }, []);

  React.useLayoutEffect(() => setDrawer(null), [layout, scope, railVisible]);
  const sidebarCollapsed = layout === "phone" ? drawer !== "sidebar" : sidebar == null ? sidebarDefault : sidebar === "1";
  const railCollapsed = layout !== "desktop" ? drawer !== "rail" : rail == null ? railDefault : rail === "1";
  const toggleSidebar = React.useCallback(() => {
    if (layout === "phone") setDrawer(current => current === "sidebar" ? null : "sidebar");
    else {
      setDrawer(null);
      setSidebar(sidebarCollapsed ? "0" : "1");
    }
  }, [layout, setSidebar, sidebarCollapsed]);
  const toggleRail = React.useCallback(() => {
    if (layout !== "desktop") setDrawer(current => current === "rail" ? null : "rail");
    else setRail(railCollapsed ? "0" : "1");
  }, [layout, setRail, railCollapsed]);

  const dismiss = React.useCallback(() => {
    if (!drawer) return;
    setDrawer(null);
    const toggle = drawer === "sidebar" ? ".meta-topbar__toggle--left" : ".meta-topbar__toggle--right";
    shell.current?.parentElement?.querySelector<HTMLElement>(toggle)?.focus({ preventScroll: true });
  }, [drawer]);
  const moveToWorkspace = React.useRef(false);
  const navigate = React.useCallback(() => {
    if (!drawer) return;
    moveToWorkspace.current = true;
    setDrawer(null);
  }, [drawer]);
  React.useLayoutEffect(() => {
    if (drawer || !moveToWorkspace.current) return;
    moveToWorkspace.current = false;
    // The workspace was inert while the drawer was open. A specific
    // destination such as an approval card takes precedence over the pane.
    const main = shell.current?.querySelector<HTMLElement>(".main");
    if (main && !main.contains(main.ownerDocument.activeElement)) main.focus({ preventScroll: true });
  }, [drawer]);

  React.useLayoutEffect(() => {
    if (!drawer) return;
    const pane = shell.current?.querySelector<HTMLElement>("." + drawer);
    pane?.focus({ preventScroll: true });
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      if (shell.current?.parentElement?.querySelector(".cc-popover, [aria-modal=true]")) return;
      dismiss();
    }
    const view = pane?.ownerDocument.defaultView;
    view?.addEventListener("keydown", escape);
    return () => view?.removeEventListener("keydown", escape);
  }, [drawer, dismiss]);

  return { attach, layout, drawer, sidebarCollapsed, railCollapsed, toggleSidebar, toggleRail, dismiss, navigate };
}

const sizing = {
  sidebar: { initial: 260, min: 180, max: 420, property: "--cc-workbench-sidebar-width", label: "Resize sidebar" },
  rail: { initial: 300, min: 200, max: 480, property: "--cc-workbench-activity-width", label: "Resize signals rail" },
};

/** Drag feedback stays in the grid, outside the transcript render path.
 * Only a completed gesture updates the stored per-user preference. */
export function PaneResizer({ side, scope }: { side: Side; scope: string | null }) {
  const { initial, min, max, property, label } = sizing[side];
  const [saved, choose] = useBrowserPreference("meta-console-" + side + "-width", scope);
  const handle = React.useRef<HTMLDivElement>(null);
  const [limit, setLimit] = React.useState(max);
  const clamp = (n: number) => Math.round(Math.max(min, Math.min(n, limit)));
  const value = clamp(Number(saved) || initial);

  React.useLayoutEffect(() => {
    const node = handle.current;
    const root = node && findPaneResizeRoot(node);
    if (!root || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      // Two expanded panes together leave at least 38% for the workspace.
      const share = side === "rail" ? 0.32 : layoutFor(entry.contentRect.width) === "tablet" ? 0.36 : 0.30;
      if (entry.contentRect.width > 0) setLimit(Math.max(min, Math.min(max, Math.floor(entry.contentRect.width * share))));
    });
    observer.observe(root);
    return () => observer.disconnect();
  }, [side, min, max]);

  React.useLayoutEffect(() => {
    const root = handle.current && findPaneResizeRoot(handle.current);
    if (!root) return;
    root.style.setProperty(property, value + "px");
    return () => { root.style.removeProperty(property); };
  }, [value, property]);

  return (
    <ResizeHandle
      ref={handle}
      className={side === "rail" ? "pane-resizer pane-resizer--activity" : "pane-resizer"}
      testId={side === "rail" ? "resize:activity" : "resize:sidebar"}
      label={label}
      axis="x" reverse={side === "rail"} unit="px"
      min={min} max={limit} value={value} step={10}
      onReset={() => choose("")}
      onPreview={(node, width) => findPaneResizeRoot(node)?.style.setProperty(property, width + "px")}
      onCommit={width => choose(String(width))}
    />
  );
}
