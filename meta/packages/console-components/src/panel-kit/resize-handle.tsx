import React from "react";

interface ResizeHandleProps {
  ref?: React.Ref<HTMLDivElement>;
  className: string;
  testId?: string;
  label: string;
  axis: "x" | "y";
  value: number;
  min: number;
  max: number;
  step: number;
  unit: "px" | "%";
  reverse?: boolean;
  minimumPixels?: [number, number];
  onPreview: (handle: HTMLDivElement, value: number, original: number) => void;
  onCommit: (value: number) => void;
  onReset: () => void;
}

/** Pointer capture keeps a drag local even when it crosses an iframe. Only
 * commit a preference when released. Cancellation restores the saved size. */
export function ResizeHandle({
  ref, className, testId, label, axis, value: saved, min: lower, max: upper, step, unit, reverse, minimumPixels,
  onPreview, onCommit, onReset,
}: ResizeHandleProps) {
  const drag = React.useRef<{ id: number; offset: number; start: number; scale: number; latest: number } | null>(null);
  const ownRef = React.useRef<HTMLDivElement>(null);
  const [span, setSpan] = React.useState(0);
  const horizontal = axis === "x";
  React.useLayoutEffect(() => {
    const node = ownRef.current;
    const host = node?.parentElement;
    if (unit !== "%" || !node || !host || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect;
      setSpan(horizontal ? width - node.offsetWidth : height - node.offsetHeight);
    });
    observer.observe(host);
    return () => observer.disconnect();
  }, [unit, horizontal]);
  const min = minimumPixels && span > 0 ? Math.max(lower, Math.round(100 * minimumPixels[0] / span)) : lower;
  const max = minimumPixels && span > 0 ? Math.max(min, Math.min(upper, Math.round(100 * (1 - minimumPixels[1] / span)))) : upper;
  const clamp = (n: number) => Math.round(Math.max(min, Math.min(n, max)));
  const sign = reverse ? -1 : 1;
  const value = clamp(saved);
  function preview(handle: HTMLDivElement, next: number) {
    onPreview(handle, next, value);
    handle.setAttribute("aria-valuenow", String(next));
    handle.setAttribute("aria-valuetext", next + unit);
  }
  function cancel(event: React.PointerEvent<HTMLDivElement>) {
    if (drag.current?.id !== event.pointerId) return;
    drag.current = null;
    preview(event.currentTarget, value);
  }

  return (
    <div
      ref={ref ?? ownRef}
      className={className}
      data-testid={testId}
      role="separator" aria-orientation={horizontal ? "vertical" : "horizontal"} aria-label={label}
      aria-valuemin={min} aria-valuemax={max} aria-valuenow={value} aria-valuetext={value + unit}
      tabIndex={0} title={label + " · Arrow keys to adjust · Double-click to reset"}
      onDoubleClick={onReset}
      onKeyDown={event => {
        if (event.altKey || event.ctrlKey || event.metaKey || drag.current) return;
        const delta = sign * step * (event.shiftKey ? 4 : 1);
        const next = event.key === (horizontal ? "ArrowRight" : "ArrowDown") ? value + delta
          : event.key === (horizontal ? "ArrowLeft" : "ArrowUp") ? value - delta
          : event.key === "Home" ? min : event.key === "End" ? max : null;
        if (next === null) return;
        event.preventDefault();
        if (clamp(next) !== value) onCommit(clamp(next));
      }}
      onPointerDown={event => {
        if (event.button !== 0 || drag.current) return;
        const handle = event.currentTarget;
        const host = handle.parentElement;
        if (!host) return;
        event.preventDefault();
        handle.setPointerCapture?.(event.pointerId);
        const span = horizontal ? host.clientWidth - handle.offsetWidth : host.clientHeight - handle.offsetHeight;
        drag.current = {
          id: event.pointerId,
          offset: horizontal ? event.clientX : event.clientY,
          start: value,
          scale: unit === "%" ? 100 / Math.max(1, span) : 1,
          latest: value,
        };
      }}
      onPointerMove={event => {
        const current = drag.current;
        if (!current || current.id !== event.pointerId) return;
        const offset = horizontal ? event.clientX : event.clientY;
        const next = clamp(current.start + sign * (offset - current.offset) * current.scale);
        if (next === current.latest) return;
        current.latest = next;
        preview(event.currentTarget, next);
      }}
      onPointerUp={event => {
        const current = drag.current;
        if (!current || current.id !== event.pointerId) return;
        drag.current = null;
        if (current.latest !== value) onCommit(current.latest);
      }}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
    />
  );
}
