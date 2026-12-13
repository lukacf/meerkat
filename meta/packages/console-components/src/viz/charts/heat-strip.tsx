import { memo, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type PointerEvent } from "react";

import { ChartTooltip } from "../../panel-kit/chart-tooltip";
import { NumberedName } from "../../panel-kit/numbered-name";
import { cx } from "../../panel-kit/cx";

export interface HeatRow {
  key: string;
  label: string;
  values: ReadonlyArray<number>;
  /** Optional direct action on the row label, outside the chart image. */
  onOpen?: () => void;
}

/** The ink-ramp level (1-7) of each positive value by its mid-rank among
 * all positive values; zero is level 0. Uniform data reads mid-ramp. */
export function heatLevels(values: ReadonlyArray<number>): (value: number) => number {
  const positive = values.filter((value) => Number.isFinite(value) && value > 0).sort((a, b) => a - b);
  const n = positive.length;
  // The first index whose value is not below (or, `after`, not at or
  // below) the given one.
  const bound = (value: number, after: boolean) => {
    let lo = 0;
    let hi = n;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (positive[mid] < value || (after && positive[mid] === value)) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  };
  return (value: number) => {
    if (!(value > 0) || n === 0) return 0;
    const less = bound(value, false);
    const equal = bound(value, true) - less;
    const share = (less + equal / 2) / n;
    return Math.min(7, Math.max(1, Math.ceil(share * 7)));
  };
}

/**
 * Magnitude on a grid (spec A3.8): rows (agents, days) by columns (hours),
 * 10 x 10 cells, radius 2, gap 2, in the one-hue ink ramp
 * `--_cc-viz-seq-1..7` by quantile, zero in `--_cc-viz-grid`, with a
 * "less ... more" legend, a tooltip per cell (pointer, or the arrow keys
 * once the grid has focus) and a visually hidden table twin.
 */
export function HeatStrip({
  rows,
  columns,
  columnTick,
  label,
  legend = true,
  cell = 10,
  gap = 2,
  rowLabelWidth = 96,
  scale,
  stretch = false,
  selectedCell,
  onSelectCell,
  formatCell,
  caption,
  className,
  testId,
}: {
  rows: ReadonlyArray<HeatRow>;
  /** Each column's name for the tooltip and the table ("14:00"). */
  columns?: ReadonlyArray<string>;
  /** The tick above a column, or null for none (default: every sixth). */
  columnTick?: (index: number) => string | null;
  /** The numbers in words ("Activity per agent per hour, busiest Triage at 14:00"). */
  label: string;
  legend?: boolean;
  cell?: number;
  gap?: number;
  /** Room for the row labels at the left; 0 hides them. */
  rowLabelWidth?: number;
  /** Share a color scale across pages. Defaults to the visible data. */
  scale?: (value: number) => number;
  /** Stretch the columns across the available width without changing row height. */
  stretch?: boolean;
  /** Pin a cell while the reader inspects other cells with the pointer or arrow keys. */
  selectedCell?: { key: string; column: number };
  onSelectCell?: (row: HeatRow, column: number) => void;
  formatCell?: (row: HeatRow, column: number, value: number) => string;
  /** The table twin's caption; `label` otherwise. */
  caption?: string;
  className?: string;
  testId?: string;
}) {
  const [active, setActive] = useState<{ row: number; column: number } | null>(null);
  const columnCount = rows.reduce((acc, row) => Math.max(acc, row.values.length), columns?.length ?? 0);
  const level = useMemo(() => scale ?? heatLevels(rows.flatMap(row => row.values)), [scale, rows]);
  const step = rows.some(row => row.onOpen) ? Math.max(24, cell + gap) : cell + gap;
  const tickH = 12;
  // Preserve row height for readable labels. Fit all columns to the
  // available width, including in the space left by a resizable drawer.
  // Observe the natural box, never the fitted svg (which would feed back).
  const boxRef = useRef<HTMLSpanElement>(null);
  const [available, setAvailable] = useState<number | null>(null);
  useLayoutEffect(() => {
    const box = boxRef.current;
    if (!box || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry.contentRect.width > 0) setAvailable(entry.contentRect.width);
    });
    observer.observe(box);
    return () => observer.disconnect();
  }, []);
  const naturalWidth = Math.max(1, rowLabelWidth + columnCount * (cell + gap) - gap);
  const width = stretch ? available ?? naturalWidth : Math.min(naturalWidth, available ?? naturalWidth);
  const labelWidth = width < naturalWidth ? Math.min(rowLabelWidth, Math.floor(width * 0.4)) : rowLabelWidth;
  const columnGap = width < naturalWidth ? Math.min(2, gap) : gap;
  const columnStep = (width - labelWidth + columnGap) / Math.max(1, columnCount);
  const cellWidth = Math.max(1, columnStep - columnGap);
  const cellY = tickH + Math.max(0, (step - gap - cell) / 2);
  const height = tickH + Math.max(0, rows.length * step - gap);
  const tickAt = columnTick ?? ((index: number) => (index % 6 === 0 ? columns?.[index]?.slice(0, 2) ?? String(index) : null));
  const describe = (rowIndex: number, column: number) => {
    const row = rows[rowIndex];
    const value = row?.values[column] ?? 0;
    return formatCell ? formatCell(row, column, value) : `${row?.label ?? ""} · ${columns?.[column] ?? column + 1} · ${value}`;
  };
  const cellAt = (event: MouseEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    const x = ((event.clientX - box.left) / Math.max(1, box.width)) * width - labelWidth;
    const y = ((event.clientY - box.top) / Math.max(1, box.height)) * height - tickH;
    const column = Math.floor(x / columnStep);
    const row = Math.floor(y / step);
    return row < 0 || row >= rows.length || column < 0 || column >= columnCount ? null : { row, column };
  };
  const pick = (event: PointerEvent<SVGSVGElement>) => {
    const next = cellAt(event);
    setActive(current => current?.row === next?.row && current?.column === next?.column ? current : next);
  };
  const pinnedRow = selectedCell ? rows.findIndex(row => row.key === selectedCell.key) : -1;
  const pinned = selectedCell && pinnedRow >= 0 && selectedCell.column >= 0 && selectedCell.column < columnCount
    ? { row: pinnedRow, column: selectedCell.column } : null;
  const selected = active && rows[active.row] && active.column < columnCount ? active : null;
  const onKeyDown = (event: KeyboardEvent<SVGSVGElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing || !rows.length || !columnCount) return;
    let { row, column } = selected ?? pinned ?? { row: 0, column: 0 };
    switch (event.key) {
      case "ArrowUp": row--; break;
      case "ArrowDown": row++; break;
      case "ArrowLeft": column--; break;
      case "ArrowRight": column++; break;
      case "Home": column = 0; break;
      case "End": column = columnCount - 1; break;
      case "Enter":
      case " ":
        if (!onSelectCell && !rows[row].onOpen) return;
        if (!event.repeat) {
          if (onSelectCell) onSelectCell(rows[row], column);
          else rows[row].onOpen?.();
        }
        break;
      case "Escape": setActive(null); return;
      default: return;
    }
    event.preventDefault();
    row = Math.min(rows.length - 1, Math.max(0, row));
    column = Math.min(columnCount - 1, Math.max(0, column));
    setActive({ row, column });
    event.currentTarget.querySelectorAll("g")[row]?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  };
  // Only the cursor and tooltip move when the reader explores the grid.
  const cells = useMemo(() => rows.map((row, i) => (
    <g key={row.key}>
      {Array.from({ length: columnCount }, (_, column) => (
        <rect
          key={column} className="cc-heat__cell" data-level={level(row.values[column] ?? 0)}
          x={labelWidth + column * columnStep} y={cellY + i * step}
          width={cellWidth} height={cell} rx={2}
        />
      ))}
    </g>
  )), [rows, columnCount, level, labelWidth, columnStep, cellY, step, cellWidth, cell]);
  const labels = useMemo(() => labelWidth > 0 && rows.map((row, i) => {
    const style = { width: Math.max(1, labelWidth - 6), height: step, lineHeight: `${step}px`, top: tickH + i * step - gap / 2 };
    const text = <NumberedName>{row.label}</NumberedName>;
    return row.onOpen
      ? <button type="button" className="cc-heat__label" key={row.key} style={style} title={row.label} onClick={row.onOpen}>{text}</button>
      : <span className="cc-heat__label" key={row.key} style={style} title={row.label}>{text}</span>;
  }), [rows, labelWidth, step, tickH, gap]);
  return (
    <div className={cx("cc-heat", className)} data-testid={testId}>
      <span ref={boxRef} className="cc-heat__box" style={{ width: stretch ? "100%" : naturalWidth, height }}>
        <svg
          className={cx("cc-heat__svg", onSelectCell && "is-interactive")}
          width={width}
          height={height}
          style={{ width, height }}
          viewBox={`0 0 ${width} ${height}`}
          role="img"
          aria-label={label}
          aria-keyshortcuts={onSelectCell ? "Enter Space" : undefined}
          tabIndex={rows.length && columnCount ? 0 : undefined}
          onClick={onSelectCell ? event => {
            const hit = cellAt(event);
            if (hit) onSelectCell(rows[hit.row], hit.column);
          } : undefined}
          onPointerDown={pick}
          onPointerMove={pick}
          onPointerLeave={(event) => { if (event.pointerType !== "touch") setActive(null); }}
          onFocus={() => setActive((current) => current ?? pinned ?? (rows.length ? { row: 0, column: 0 } : null))}
          onBlur={() => setActive(null)}
          onKeyDown={onKeyDown}
        >
          {Array.from({ length: columnCount }, (_, column) => {
            const tick = tickAt(column);
            return tick ? (
              <text key={`tick-${column}`} className="cc-viz-tick" x={labelWidth + column * columnStep} y={tickH - 3}>
                {tick}
              </text>
            ) : null;
          })}
          {cells}
          {pinned && (
            <rect className="cc-heat__pin"
              x={labelWidth + pinned.column * columnStep} y={cellY + pinned.row * step}
              width={cellWidth} height={cell} rx={2}
            />
          )}
          {selected && (
            <rect className="cc-heat__cursor"
              x={labelWidth + selected.column * columnStep} y={cellY + selected.row * step}
              width={cellWidth} height={cell} rx={2}
            />
          )}
        </svg>
        {labels}
        {selected && (
          <ChartTooltip x={labelWidth + selected.column * columnStep + cellWidth / 2} y={cellY + selected.row * step} width={width}>
            {describe(selected.row, selected.column)}
          </ChartTooltip>
        )}
        <span className="cc-visually-hidden" role="status">{selected ? describe(selected.row, selected.column) : ""}</span>
      </span>
      {legend ? (
        <span className="cc-heat__legend" aria-hidden="true">
          Less
          {[0, 1, 2, 3, 4, 5, 6, 7].map((value) => (
            <i key={value} className="cc-heat__swatch" data-level={value} />
          ))}
          More
        </span>
      ) : null}
      <HeatTable rows={rows} columns={columns} columnCount={columnCount} caption={caption ?? label} />
    </div>
  );
}

const HeatTable = memo(function HeatTable({ rows, columns, columnCount, caption }: {
  rows: ReadonlyArray<HeatRow>;
  columns?: ReadonlyArray<string>;
  columnCount: number;
  caption: string;
}) {
  return (
    <table className="cc-visually-hidden">
      <caption>{caption}</caption>
      <thead>
        <tr>
          <th scope="col">Row</th>
          {Array.from({ length: columnCount }, (_, column) => (
            <th key={column} scope="col">
              {columns?.[column] ?? column + 1}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map((row) => (
          <tr key={row.key}>
            <th scope="row">{row.label}</th>
            {Array.from({ length: columnCount }, (_, column) => (
              <td key={column}>{row.values[column] ?? 0}</td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
});
