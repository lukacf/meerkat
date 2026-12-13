import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";

import { IconButton } from "./button";
import { Count } from "./chip";
import { cx } from "./cx";
import { usePanelPreference } from "./preferences";
import { ResizeHandle } from "./resize-handle";
import { TechnicalDetails, type TechnicalDetail } from "./technical-details";

/**
 * The layout of a list or canvas with its detail drawer (spec A3.10,
 * SplitDetail v2), by its own width: from 900 px the drawer is a docked
 * right column (340 px by default, resizable 300-440 with a 6 px handle,
 * persisted per panel) that pushes the main view; from 600 to 900 px it
 * overlays the right of the main view (e3); under 600 px it replaces the
 * main view under a Back row, and the main view keeps its scroll.
 */
export function DrawerLayout({
  main,
  drawer,
  open,
  onClose,
  persistKey,
  defaultWidth = 340,
  minWidth = 300,
  maxWidth = 440,
  backLabel = "Back",
  backTestId,
  className,
  testId,
}: {
  main: ReactNode;
  /** Usually a DetailDrawer. */
  drawer?: ReactNode;
  open: boolean;
  /** The Back row (narrow) and the drawer's own close. */
  onClose?: () => void;
  /** Keeps the drawer width per panel: `meta-console-drawer:<key>`. */
  persistKey?: string;
  defaultWidth?: number;
  minWidth?: number;
  maxWidth?: number;
  /** The Back row's words under 600 px ("All agents"). */
  backLabel?: string;
  backTestId?: string;
  className?: string;
  testId?: string;
}) {
  const [stored, setStored] = usePanelPreference<string>(`meta-console-drawer:${persistKey ?? "default"}`, String(defaultWidth));
  const persisted = Number(stored);
  const clamp = (value: number) => Math.min(maxWidth, Math.max(minWidth, Math.round(value)));
  const [width, setWidth] = useState(() => clamp(Number.isFinite(persisted) ? persisted : defaultWidth));
  useEffect(() => {
    if (Number.isFinite(persisted)) setWidth(clamp(persisted));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [persisted]);
  const commit = (next: number) => {
    const value = clamp(next);
    setWidth(value);
    if (persistKey) setStored(String(value));
  };
  const style = { "--_cc-drawer-w": `${width}px` } as CSSProperties;
  const showDrawer = Boolean(open && drawer);
  const opener = useRef<HTMLElement | SVGElement | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const listTop = useRef(0);
  const replacedList = useRef(false);
  useLayoutEffect(() => {
    // At narrow widths the list is hidden until React commits the close.
    // Back bypasses DetailDrawer.close, and an earlier focus() on a hidden
    // opener has no effect. Respect any explicit focus move by the caller.
    const main = list.current;
    if (showDrawer) {
      replacedList.current = !!main && main.ownerDocument.defaultView?.getComputedStyle(main).visibility === "hidden";
      return;
    }
    // A taller, hidden list can have its scrollTop clamped by the browser.
    if (replacedList.current && main) main.scrollTop = listTop.current;
    replacedList.current = false;
    const target = opener.current;
    opener.current = null;
    if (target?.isConnected && target.ownerDocument.activeElement === target.ownerDocument.body) {
      target.focus({ preventScroll: true });
    }
  }, [showDrawer]);
  return (
    <div className={cx("cc-drawer-layout", showDrawer && "has-drawer", className)} data-testid={testId} style={style}>
      <div className="cc-drawer-layout__inner">
        <div
          className="cc-drawer-layout__main"
          ref={list}
          onScroll={event => {
            const main = event.currentTarget;
            if (!showDrawer || main.ownerDocument.defaultView?.getComputedStyle(main).visibility !== "hidden") {
              listTop.current = main.scrollTop;
            }
          }}
          onClickCapture={event => { listTop.current = event.currentTarget.scrollTop; }}
        >
          {main}
        </div>
        {showDrawer ? (
          <>
            <ResizeHandle
              className="cc-drawer-layout__handle"
              label="Resize details"
              axis="x"
              unit="px"
              reverse
              min={minWidth}
              max={maxWidth}
              value={width}
              step={16}
              onPreview={(handle, next) => handle.closest<HTMLElement>(".cc-drawer-layout")?.style.setProperty("--_cc-drawer-w", `${next}px`)}
              onCommit={commit}
              onReset={() => commit(defaultWidth)}
            />
            <div
              className="cc-drawer-layout__drawer"
              onFocusCapture={event => {
                const from = event.relatedTarget;
                const view = event.currentTarget.ownerDocument.defaultView;
                if (view && (from instanceof view.HTMLElement || from instanceof view.SVGElement) && !event.currentTarget.contains(from)) {
                  opener.current = from;
                }
              }}
            >
              {onClose ? (
                <button type="button" className="cc-drawer-layout__back" onClick={onClose} data-testid={backTestId}>
                  <span className="cc-split__back-mark" aria-hidden="true" />
                  {backLabel}
                </button>
              ) : null}
              {drawer}
            </div>
          </>
        ) : null}
      </div>
    </div>
  );
}

/**
 * Whether the open drawer of a DrawerLayout lies over its main view as the
 * page is laid out now: over its right from 600 to 900 px of the layout's
 * width, over all of it under 600 px (the main view is hidden there and
 * keeps its box). False where the drawer is a column beside the main view,
 * where no drawer is open, and where nothing is laid out (no browser).
 * `root` is the layout's element or one that holds it. Read from where the
 * two boxes are, so a caller needs no copy of the widths at which the layout
 * changes.
 */
export function drawerLayoutCoversMain(root: Element | null | undefined): boolean {
  if (!root) return false;
  const layout = root.matches(".cc-drawer-layout") ? root : root.querySelector(".cc-drawer-layout");
  const inner = layout?.querySelector(":scope > .cc-drawer-layout__inner");
  const drawer = inner?.querySelector(":scope > .cc-drawer-layout__drawer");
  const main = inner?.querySelector(":scope > .cc-drawer-layout__main");
  if (!drawer || !main) return false;
  const drawerBox = drawer.getBoundingClientRect();
  // No drawer on the page (or no page): nothing lies over anything.
  if (drawerBox.width <= 0 || drawerBox.height <= 0) return false;
  const mainBox = main.getBoundingClientRect();
  // A main view with no box of its own, which no rule of the kit's
  // stylesheet gives it: the drawer is all there is to see.
  if (mainBox.width <= 0 || mainBox.height <= 0) return true;
  // Beside it the drawer begins where the main view ends (the handle may
  // lie between); over it the drawer begins before that.
  return drawerBox.left < mainBox.right - 1;
}

/**
 * The detail drawer itself (spec A3.10): a header with the entity mark, the
 * entity-size title (the drawer's one heading), the status pill, "Open in
 * pane" and Close; then the body (micro-label sections, as children), the
 * actions and Technical details. Opening moves focus to the heading;
 * Escape or Close calls `onClose` and returns focus to the element that had
 * it when the drawer opened (the node or row), or calls `returnFocus`.
 */
export function DetailDrawer({
  title,
  mark,
  status,
  subtitle,
  onClose,
  closeLabel = "Close details",
  closeTestId,
  onOpenInPane,
  openInPaneLabel = "Open in pane",
  actions,
  technical,
  headingLevel = 3,
  titleClassName,
  returnFocus,
  autoFocus = true,
  ariaLabel,
  className,
  testId,
  children,
}: {
  title: ReactNode;
  mark?: ReactNode;
  status?: ReactNode;
  subtitle?: ReactNode;
  onClose?: () => void;
  closeLabel?: string;
  closeTestId?: string;
  onOpenInPane?: () => void;
  openInPaneLabel?: string;
  /** The action row after the sections (Open chat, Details, Connect to...). */
  actions?: ReactNode;
  /** Technical details at the end (ids, keys, sessions). */
  technical?: ReadonlyArray<TechnicalDetail | null | false | undefined>;
  headingLevel?: 2 | 3 | 4;
  /** Keeps a pinned class on the heading. */
  titleClassName?: string;
  /** Where focus goes on close; the element focused at open otherwise. */
  returnFocus?: () => void;
  /** Move focus to the heading when the drawer opens (default). */
  autoFocus?: boolean;
  ariaLabel?: string;
  className?: string;
  testId?: string;
  children?: ReactNode;
}) {
  const rootRef = useRef<HTMLElement | null>(null);
  const headingRef = useRef<HTMLHeadingElement | null>(null);
  const headerRef = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const drawer = rootRef.current;
    const header = headerRef.current;
    if (!drawer || !header || typeof ResizeObserver === "undefined") return;
    // Keep a single scroller across rotations and pane resizes. A pinned
    // heading must leave space for the actual fields and the keyboard
    // focus ring, even if a title or a translated status wraps.
    let height = 0;
    let head = 0;
    const observer = new ResizeObserver(entries => {
      let resized = false;
      for (const entry of entries) {
        const size = entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height;
        if (entry.target === header) head = size;
        if (entry.target === drawer) {
          resized = height > 0 && size > 0;
          height = size;
        }
      }
      const pin = head > 0 && head <= height / 3 && height - head >= 220;
      drawer.toggleAttribute("data-pinned-heading", pin);
      drawer.style.setProperty("--_cc-drawer-offset", pin ? `${Math.ceil(head)}px` : "0px");
      // A focused field or result can leave the viewport after rotation,
      // a pane resize, or the on-screen keyboard opening. The initial
      // heading focus must never pull a manually scrolled drawer back up.
      const active = drawer.ownerDocument.activeElement;
      if (resized && active && active !== headingRef.current && drawer.contains(active)) {
        active.scrollIntoView?.({ block: "nearest", inline: "nearest" });
      }
    });
    observer.observe(drawer);
    observer.observe(header);
    return () => observer.disconnect();
  }, []);
  const opener = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const doc = rootRef.current?.ownerDocument;
    const active = doc?.activeElement as HTMLElement | null;
    opener.current = active && active !== doc?.body && !rootRef.current?.contains(active) ? active : null;
    if (autoFocus) headingRef.current?.focus({ preventScroll: true });
    // Once per opening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const close = () => {
    onClose?.();
    if (returnFocus) returnFocus();
    else if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
  };
  const Heading = headingLevel === 2 ? "h2" : headingLevel === 4 ? "h4" : "h3";
  return (
    <section
      ref={rootRef}
      className={cx("cc-drawer", className)}
      aria-label={ariaLabel ?? (typeof title === "string" ? title : undefined)}
      data-testid={testId}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !onClose || event.defaultPrevented || event.nativeEvent.isComposing) return;
        event.preventDefault();
        event.stopPropagation();
        close();
      }}
    >
      <header ref={headerRef} className="cc-drawer__head">
        {mark ? <span className="cc-drawer__mark">{mark}</span> : null}
        <div className="cc-drawer__titles">
          <div className="cc-drawer__title-row">
            <Heading ref={headingRef} className={cx("cc-drawer__title", titleClassName)} tabIndex={-1}>
              {title}
            </Heading>
            {status ? <span className="cc-drawer__status">{status}</span> : null}
          </div>
          {subtitle ? <div className="cc-drawer__sub">{subtitle}</div> : null}
        </div>
        <span className="cc-drawer__tools">
          {onOpenInPane ? <IconButton glyph="open" label={openInPaneLabel} size="sm" onClick={onOpenInPane} /> : null}
          {onClose ? <IconButton glyph="close" label={closeLabel} size="sm" onClick={close} data-testid={closeTestId} /> : null}
        </span>
      </header>
      <div className="cc-drawer__body">
        {children}
        {actions ? <div className="cc-drawer__actions">{actions}</div> : null}
        {technical ? <TechnicalDetails items={technical} className="cc-drawer__tech" /> : null}
      </div>
    </section>
  );
}

/** A section of a drawer body: a micro-label (a div, never a heading: the
 * drawer has one heading) with an optional count and action, then its
 * content. */
export function DrawerSection({
  label,
  count,
  action,
  className,
  testId,
  children,
}: {
  label: ReactNode;
  count?: number | string | null;
  /** Right-aligned words or a control ("46 turns", "Show all"). */
  action?: ReactNode;
  className?: string;
  testId?: string;
  children?: ReactNode;
}) {
  return (
    <section className={cx("cc-drawer__section", className)} data-testid={testId}>
      <div className="cc-drawer__section-head">
        <span className="cc-drawer__section-label">
          {label}
          {count !== null && count !== undefined && count !== "" ? (
            <>
              {" "}
              <Count value={count} />
            </>
          ) : null}
        </span>
        {action ? <span className="cc-drawer__section-action">{action}</span> : null}
      </div>
      {children}
    </section>
  );
}
