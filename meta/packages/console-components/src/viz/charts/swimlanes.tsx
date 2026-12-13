import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  type RefObject,
} from "react";

import { NumberedName } from "../../panel-kit/numbered-name";
import { ChartTooltip } from "../../panel-kit/chart-tooltip";
import { cx } from "../../panel-kit/cx";
import { StatusMark } from "../../panel-kit/status-mark";
import type { Tone } from "../../panel-kit/tone";
import { createTimeScale, nowMarker } from "./time-axis";
import { groupLaneMarks, MESSAGES, MIN_BAR, needsMessageLane, toolTickXs, type Placed } from "./swimlane-layout";

// Day swimlanes (console v2 spec B4): one lane per agent on a shared time
// axis. Turns are span bars (ink when done, the accent while open, the
// negative ink when failed) with their tool calls as 1 px ticks; a message
// is a vertical connector between two lanes with a chevron at the
// recipient; approvals are hollow diamonds, lifecycle events small squares;
// an optional PROBLEMS lane on top lines up the warnings and failures in
// time. SVG, one tab stop with arrow keys, a tooltip per mark, and every
// mark named in words. A model and callback renderer: the panel builds the
// lanes and handles selection.

export interface SwimlaneLane {
  id: string;
  label: ReactNode;
  /** The label in words (tooltip and the lane's accessible name). */
  title?: string;
  /** Working now: a live mark before the label. */
  live?: boolean;
  /** A lane the user located by name. */
  highlighted?: boolean;
  /** The folded lane of quieter agents: spans draw as ticks. */
  folded?: boolean;
  /** Makes the label a button (open the agent). */
  onActivate?: () => void;
  activateLabel?: string;
}

export type SwimlaneSpanState = "done" | "live" | "failed" | "cancelled";

export interface SwimlaneSpan {
  id: string;
  lane: string;
  start: number;
  /** Absent while the span runs: it reaches `now` (or the end). */
  end?: number;
  state: SwimlaneSpanState;
  /** Times of the 1 px ticks inside the bar (tool calls). */
  ticks?: readonly number[];
  /** The span in words. */
  label: string;
}

export interface SwimlaneLink {
  id: string;
  from: string;
  to: string;
  at: number;
  label: string;
}

export type SwimlaneMarkShape = "diamond" | "triangle" | "hollow-diamond" | "square" | "dot";

export interface SwimlaneMark {
  id: string;
  lane: string;
  at: number;
  shape: SwimlaneMarkShape;
  tone?: Tone;
  label: string;
}

export type SwimlaneItem =
  | { kind: "span"; id: string; span: SwimlaneSpan }
  | { kind: "link"; id: string; link: SwimlaneLink; count: number }
  | { kind: "mark"; id: string; mark: SwimlaneMark }
  | { kind: "problem"; id: string; mark: SwimlaneMark };

const PROBLEMS = "__problems";
const AXIS_H = 20;
const HIT_PX = 6;
const NO_ITEMS = [] as const;

function useElementWidth(fallback: number): [RefObject<HTMLDivElement | null>, number] {
  const ref = useRef<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(fallback);
  useEffect(() => {
    const element = ref.current;
    if (!element) return undefined;
    const read = () => {
      const next = Math.round(element.getBoundingClientRect().width);
      if (next > 0) setWidth((current) => (Math.abs(current - next) >= 1 ? next : current));
    };
    read();
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(read);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, width];
}

function markPath(shape: SwimlaneMarkShape, x: number, y: number, size: number): string {
  const h = size / 2;
  switch (shape) {
    case "diamond":
    case "hollow-diamond":
      return `M${x} ${y - h}L${x + h} ${y}L${x} ${y + h}L${x - h} ${y}Z`;
    case "triangle":
      return `M${x} ${y - h}L${x + h} ${y + h * 0.8}L${x - h} ${y + h * 0.8}Z`;
    case "square":
      return `M${x - h * 0.8} ${y - h * 0.8}h${size * 0.8}v${size * 0.8}h${-size * 0.8}Z`;
    default:
      return `M${x - h} ${y}a${h} ${h} 0 1 0 ${size} 0a${h} ${h} 0 1 0 ${-size} 0`;
  }
}

/**
 * Agents' lanes over a time window. `onSelect` receives the span, link or
 * mark clicked or chosen with Enter; `selectedId` rings the selected one.
 * Test ids from `testIdPrefix` "p": root `p-swimlanes`, lane `p-lane:<id>`,
 * span `p-span:<id>`, link `p-link:<id>`, mark `p-mark:<id>`, problem
 * `p-problem:<id>`.
 */
export function Swimlanes({
  lanes,
  spans = NO_ITEMS,
  links = NO_ITEMS,
  marks = NO_ITEMS,
  problems,
  problemsLabel = "Problems",
  start,
  end,
  now,
  label,
  labelWidth: preferredWidth = 136,
  laneHeight = 28,
  defaultWidth = 720,
  onSelect,
  onSelectGroup,
  selectedId,
  testIdPrefix,
  className,
  testId,
}: {
  lanes: ReadonlyArray<SwimlaneLane>;
  spans?: ReadonlyArray<SwimlaneSpan>;
  links?: ReadonlyArray<SwimlaneLink>;
  marks?: ReadonlyArray<SwimlaneMark>;
  /** Marks of the PROBLEMS lane on top; the lane shows when any are given. */
  problems?: ReadonlyArray<SwimlaneMark>;
  problemsLabel?: string;
  start: number;
  end: number;
  /** The "now" marker, and where open spans end. */
  now?: number;
  /** The chart in words ("6 agents, 46 turns, 2 problems"). */
  label: string;
  labelWidth?: number | "auto";
  laneHeight?: number;
  /** The width before the first measure (and without ResizeObserver). */
  defaultWidth?: number;
  onSelect?: (item: SwimlaneItem) => void;
  /** A time bucket can stand for several selectable events. */
  onSelectGroup?: (item: SwimlaneItem, group: readonly SwimlaneItem[]) => void;
  selectedId?: string | null;
  testIdPrefix?: string;
  className?: string;
  testId?: string;
}) {
  const [rootRef, measured] = useElementWidth(defaultWidth);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  const tid = (part: string, id?: string) => (testIdPrefix ? `${testIdPrefix}-${part}${id === undefined ? "" : `:${id}`}` : undefined);

  const labelWidth = preferredWidth === "auto"
    ? Math.min(196, Math.max(104, Math.floor(measured * 0.26)), Math.max(124, 38 + 7 * Math.max(0, ...lanes.map(lane =>
        typeof lane.label === "string" ? lane.label.length : 16))))
    : preferredWidth;
  const plotW = Math.max(100, measured - labelWidth);
  // Dense routes obscure the turns and each other. Keep their volume
  // on the same axis and trace one exact handoff on hover or focus.
  const scale = useMemo(() => createTimeScale({ start, end, range: [8, plotW - 8] }), [start, end, plotW]);
  const messageRow = useMemo(() => needsMessageLane(links, lanes, scale), [links, lanes, scale]);
  const showProblems = Boolean(problems && problems.length > 0);
  const rows = useMemo(() => {
    const list: Array<{ id: string; lane: SwimlaneLane | null }> = [];
    if (showProblems) list.push({ id: PROBLEMS, lane: null });
    if (messageRow) list.push({ id: MESSAGES, lane: null });
    for (const lane of lanes) list.push({ id: lane.id, lane });
    return list;
  }, [lanes, showProblems, messageRow]);
  const problemsH = Math.round(laneHeight * 0.8);
  const rowTop = useMemo(() => {
    const tops = new Map<string, number>();
    let y = AXIS_H;
    for (const row of rows) {
      tops.set(row.id, y);
      y += row.id === PROBLEMS ? problemsH : laneHeight;
    }
    return tops;
  }, [rows, laneHeight, problemsH]);
  const height = AXIS_H + rows.reduce((sum, row) => sum + (row.id === PROBLEMS ? problemsH : laneHeight), 0) + 2;
  const rowCenter = (id: string) => (rowTop.get(id) ?? AXIS_H) + (id === PROBLEMS ? problemsH : laneHeight) / 2;
  const nowMs = now ?? end;
  const marker = nowMarker(scale, nowMs);
  const ticks = scale.ticks({ count: Math.max(2, Math.floor(plotW / 96)) }).filter((tick) => tick.x > 19 && tick.x < plotW - 19 && (!marker || Math.abs(marker.x - tick.x) > 46));
  const laneIds = useMemo(() => new Set(lanes.map((lane) => lane.id)), [lanes]);
  const folded = useMemo(() => new Set(lanes.filter((lane) => lane.folded).map((lane) => lane.id)), [lanes]);

  const placed = useMemo<Placed[]>(() => {
    const out: Placed[] = [];
    for (const span of spans) {
      if (!laneIds.has(span.lane)) continue;
      out.push({ item: { kind: "span", id: span.id, span }, lane: span.lane, t: span.start, x: scale.x(span.start), y: rowCenter(span.lane) });
    }
    for (const link of links) {
      if (!laneIds.has(link.from) || !laneIds.has(link.to)) continue;
      const lane = messageRow ? MESSAGES : link.from;
      out.push({ item: { kind: "link", id: link.id, link, count: 1 }, lane, t: link.at, x: scale.x(link.at), y: rowCenter(lane) });
    }
    for (const mark of marks) {
      if (!laneIds.has(mark.lane)) continue;
      out.push({ item: { kind: "mark", id: mark.id, mark }, lane: mark.lane, t: mark.at, x: scale.x(mark.at), y: rowCenter(mark.lane) });
    }
    if (showProblems) {
      for (const mark of problems ?? []) {
        out.push({ item: { kind: "problem", id: mark.id, mark }, lane: PROBLEMS, t: mark.at, x: scale.x(mark.at), y: rowCenter(PROBLEMS) });
      }
    }
    const order = new Map(rows.map((row, index) => [row.id, index]));
    return out.sort((a, b) => (order.get(a.lane)! - order.get(b.lane)!) || a.t - b.t || (a.item.id < b.item.id ? -1 : 1));
    // The scale and centres follow from these inputs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [spans, links, marks, problems, showProblems, messageRow, laneIds, rows, start, end, plotW, laneHeight]);
  const { byId, byLane } = useMemo(() => {
    const byId = new Map<string, Placed>();
    const byLane = new Map<string, Placed[]>();
    for (const entry of placed) {
      byId.set(entry.item.id, entry);
      const lane = byLane.get(entry.lane);
      if (lane) lane.push(entry);
      else byLane.set(entry.lane, [entry]);
    }
    return { byId, byLane };
  }, [placed]);
  const tabStop = focusId && byId.has(focusId) ? focusId : placed[0]?.item.id ?? null;

  const spanEnd = (span: SwimlaneSpan) => scale.x(span.end ?? Math.min(nowMs, end));
  const combineTurns = Boolean(onSelectGroup);
  const { painted, groups } = useMemo(
    () => groupLaneMarks(placed, byLane, folded, scale, nowMs, combineTurns),
    [placed, byLane, folded, scale, nowMs, combineTurns],
  );
  const choose = (item: SwimlaneItem) => {
    const group = groups.get(item.id)?.items;
    if (onSelectGroup && group && group.length > 1) onSelectGroup(item, group);
    else if (item.kind === "link" && group && group.length > 1) onSelect?.({ ...item, count: group.length });
    else onSelect?.(item);
  };
  const bars = useMemo(() => {
    const visible = new Set(painted.map(entry => entry.item.id));
    const extra: Placed[] = [];
    for (const id of [selectedId, tabStop]) {
      const entry = id && byId.get(id);
      if (entry && !visible.has(entry.item.id)) {
        visible.add(entry.item.id);
        extra.push(entry);
      }
    }
    return extra.length ? [...painted, ...extra] : painted;
  }, [painted, selectedId, tabStop, byId]);
  const itemLabel = (item: SwimlaneItem) => {
    const group = groups.get(item.id)!;
    const count = group.items.length;
    if (item.kind === "span") {
      if (count === 1) return item.span.label;
      const failed = group.failed ? `, ${group.failed} failed` : "";
      const live = group.live ? `, ${group.live} running` : "";
      return `${count} turns here${failed}${live}. ${item.span.label}`;
    }
    if (item.kind === "link") return count > 1 ? `${count} messages. ${item.link.label}` : item.link.label;
    const label = item.kind === "problem" ? "problems" : "events";
    return count > 1 ? `${count} ${label} here. ${item.mark.label}` : item.mark.label;
  };

  const hitTest = (target: EventTarget, clientX: number, clientY: number): string | null => {
    // Prefer the actual painted mark (or assistive-tech activation) over
    // nearby marks sharing its coordinates. Keep the larger hit area in
    // the gaps between narrow bars.
    const direct = target instanceof Element ? target.closest("[data-item]")?.getAttribute("data-item") : null;
    if (direct && byId.has(direct)) return direct;
    const box = svgRef.current?.getBoundingClientRect();
    if (!box) return null;
    const x = clientX - box.left;
    const y = clientY - box.top;
    let best: string | null = null;
    let bestDistance = Infinity;
    for (const entry of painted) {
      const { item } = entry;
      let distance = Infinity;
      const cell = groups.get(item.id)?.cell;
      if (cell) {
        const dy = Math.abs(y - entry.y);
        if (dy <= laneHeight / 2) distance = Math.abs(x - cell.x - cell.width / 2) + dy / 6;
      } else if (item.kind === "span" && !folded.has(entry.lane)) {
        const x0 = entry.x;
        const x1 = Math.max(x0 + MIN_BAR, spanEnd(item.span));
        const dy = Math.abs(y - entry.y);
        if (dy <= laneHeight / 2) distance = x < x0 ? x0 - x : x > x1 ? x - x1 : 0;
        distance += dy / 4;
      } else if (item.kind === "link") {
        const y0 = Math.min(rowCenter(item.link.from), rowCenter(item.link.to));
        const y1 = Math.max(rowCenter(item.link.from), rowCenter(item.link.to));
        if (y >= y0 - 4 && y <= y1 + 4) distance = Math.abs(x - entry.x) + 1;
      } else {
        const dy = Math.abs(y - entry.y);
        if (dy <= laneHeight / 2) distance = Math.abs(x - entry.x) + dy / 4;
      }
      if (distance < bestDistance) {
        bestDistance = distance;
        best = item.id;
      }
    }
    return bestDistance <= HIT_PX ? best : null;
  };

  const requestedFocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    // A turn hidden behind another bar mounts on demand.
    if (!requestedFocus.current || requestedFocus.current !== tabStop) return;
    requestedFocus.current = null;
    svgRef.current?.querySelector<SVGElement>('[data-item][tabindex="0"]')?.focus({ preventScroll: true });
  }, [tabStop]);

  const onKeyDown = (event: KeyboardEvent<SVGSVGElement>) => {
    if (!placed.length) return;
    const current = byId.get(tabStop ?? "") ?? placed[0];
    const sameLane = byLane.get(current.lane)!;
    const index = sameLane.indexOf(current);
    let next: Placed | undefined;
    switch (event.key) {
      case "ArrowRight": next = sameLane[Math.min(sameLane.length - 1, index + 1)]; break;
      case "ArrowLeft": next = sameLane[Math.max(0, index - 1)]; break;
      case "Home": next = sameLane[0]; break;
      case "End": next = sameLane[sameLane.length - 1]; break;
      case "ArrowDown":
      case "ArrowUp": {
        const rowIndex = rows.findIndex((row) => row.id === current.lane);
        const step = event.key === "ArrowDown" ? 1 : -1;
        for (let r = rowIndex + step; r >= 0 && r < rows.length; r += step) {
          const candidates = byLane.get(rows[r].id);
          if (!candidates) continue;
          next = candidates.reduce((best, entry) => (Math.abs(entry.t - current.t) < Math.abs(best.t - current.t) ? entry : best));
          break;
        }
        break;
      }
      case "Enter":
      case " ":
        if (onSelect) {
          event.preventDefault();
          choose(current.item);
        }
        return;
      case "Escape":
        setActive(null);
        return;
      default:
        return;
    }
    event.preventDefault();
    if (next) {
      if (next.item.id !== tabStop) requestedFocus.current = next.item.id;
      setFocusId(next.item.id);
      setActive(next.item.id);
    }
  };

  const common = (item: SwimlaneItem, testKind: string) => ({
    "data-item": item.id,
    "data-kind": item.kind,
    "data-testid": tid(testKind, item.id),
    className: cx("cc-lanes__item", active === item.id && "is-active", selectedId === item.id && "is-selected"),
    role: onSelect ? "button" : "img",
    "aria-label": itemLabel(item),
    tabIndex: tabStop === item.id ? 0 : -1,
    onFocus: () => {
      setFocusId(item.id);
      setActive(item.id);
    },
  });

  function connector(link: SwimlaneLink, at: number, count: number) {
    const x = Math.round(at) + 0.5;
    const source = rowCenter(link.from);
    const target = rowCenter(link.to);
    if (source === target) return <circle className="cc-lanes__link-end" cx={x} cy={source} r={4} />;
    const sign = target > source ? 1 : -1;
    const gap = Math.min(7, laneHeight / 4);
    const y0 = source + sign * gap;
    const y1 = target - sign * gap;
    const wing = y1 - 3 * sign;
    const alignRight = x + 24 > plotW;
    return (
      <>
        <line className="cc-lanes__link-hit" x1={x} x2={x} y1={y0} y2={y1} />
        <line className="cc-lanes__link" x1={x} x2={x} y1={y0} y2={y1} />
        <circle className="cc-lanes__link-end" cx={x} cy={y0} r={1.5} />
        <path className="cc-lanes__chevron" d={`M${x - 3} ${wing}L${x} ${y1}L${x + 3} ${wing}`} />
        {count > 1 ? (
          <text className="cc-lanes__count" x={x + (alignRight ? -5 : 5)} textAnchor={alignRight ? "end" : "start"} y={y0 + sign * (laneHeight / 2 - gap) + 3}>
            {count}
          </text>
        ) : null}
      </>
    );
  }

  const activeEntry = active ? byId.get(active) : undefined;
  const emphasis = activeEntry ?? (selectedId ? byId.get(selectedId) : undefined);
  const route = emphasis?.item.kind === "link" ? emphasis.item.link : undefined;
  const activeCell = activeEntry && groups.get(activeEntry.item.id)?.cell;
  const tooltipX = labelWidth + (activeCell ? activeCell.x + activeCell.width / 2 : activeEntry ? activeEntry.x : 0);
  const tooltipY = activeEntry ? activeEntry.y - 6 : 0;

  return (
    <div
      ref={rootRef}
      className={cx("cc-lanes", onSelect && "is-selectable", className)}
      data-testid={testId ?? tid("swimlanes")}
      style={{ height, "--_cc-lanes-label-w": `${labelWidth}px` } as CSSProperties}
    >
      <div className="cc-lanes__labels" aria-hidden={false}>
        {rows.map((row) => {
          const top = rowTop.get(row.id) ?? 0;
          const h = row.id === PROBLEMS ? problemsH : laneHeight;
          if (row.id === MESSAGES) {
            return (
              <div key={row.id} className="cc-lanes__label cc-lanes__label--messages" style={{ top, height: h }} data-testid={tid("lane", "messages")}>
                <span className="cc-lanes__label-text">Messages</span>
              </div>
            );
          }
          if (row.id === PROBLEMS) {
            return (
              <div key={row.id} className="cc-lanes__label cc-lanes__label--problems" style={{ top, height: h }} data-testid={tid("lane", "problems")}>
                <span className="cc-lanes__label-text">{problemsLabel}</span>
              </div>
            );
          }
          const lane = row.lane!;
          const words = lane.title ?? (typeof lane.label === "string" ? lane.label : undefined);
          return (
            <div
              key={row.id}
              className={cx("cc-lanes__label", lane.folded && "cc-lanes__label--folded", lane.live && "is-live", lane.highlighted && "is-located",
                (row.id === emphasis?.lane || row.id === route?.from || row.id === route?.to) && "is-highlighted")}
              style={{ top, height: h }}
              title={words}
              data-testid={tid("lane", lane.id)}
              data-live={lane.live ? "true" : undefined}
            >
              {lane.live ? <StatusMark tone="live" className="cc-lanes__live" /> : null}
              {lane.onActivate ? (
                <button type="button" className="cc-lanes__label-btn" onClick={lane.onActivate} aria-label={lane.activateLabel}>
                  <span className="cc-lanes__label-text"><NumberedName>{lane.label}</NumberedName></span>
                </button>
              ) : (
                <span className="cc-lanes__label-text"><NumberedName>{lane.label}</NumberedName></span>
              )}
            </div>
          );
        })}
      </div>
      <svg
        ref={svgRef}
        className="cc-lanes__svg"
        width={plotW}
        height={height}
        style={{ width: plotW, height }}
        viewBox={`0 0 ${plotW} ${height}`}
        role="group"
        aria-label={label}
        onPointerMove={(event: PointerEvent<SVGSVGElement>) => setActive(hitTest(event.target, event.clientX, event.clientY))}
        onPointerLeave={() => setActive(null)}
        onClick={(event) => {
          if (!onSelect) return;
          const id = hitTest(event.target, event.clientX, event.clientY);
          const entry = id ? byId.get(id) : undefined;
          if (entry) {
            setFocusId(entry.item.id);
            choose(entry.item);
          }
        }}
        onKeyDown={onKeyDown}
        onBlur={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setActive(null);
        }}
      >
        {/* Lane rules and time gridlines. */}
        {rows.map((row) => {
          const top = rowTop.get(row.id) ?? 0;
          return <line key={`rule:${row.id}`} className="cc-lanes__rule" x1={0} x2={plotW} y1={top + 0.5} y2={top + 0.5} />;
        })}
        <line className="cc-lanes__rule" x1={0} x2={plotW} y1={height - 1.5} y2={height - 1.5} />
        {ticks.map((tick) => (
          <g key={`tick:${tick.t}`}>
            <line className="cc-lanes__grid" x1={tick.x} x2={tick.x} y1={AXIS_H - 4} y2={height - 2} />
            <text className="cc-viz-tick" x={tick.x} y={AXIS_H - 8} textAnchor="middle">
              {tick.label}
            </text>
          </g>
        ))}
        {marker ? (
          <g className="cc-lanes__now">
            <line x1={marker.x} x2={marker.x} y1={AXIS_H - 4} y2={height - 2} />
            <text className="cc-viz-tick" x={Math.min(plotW - 2, marker.x + 3)} y={AXIS_H - 8} textAnchor={marker.x > plotW - 30 ? "end" : "start"}>
              now
            </text>
          </g>
        ) : null}

        {/* Only the closest distinct tool calls need ticks at this zoom. */}
        {bars.map(({ item, lane, x, y }) => {
          if (item.kind !== "span") return null;
          const span = item.span;
          const { cell, items, failed, live } = groups.get(item.id)!;
          const state = failed === items.length ? "failed" : live ? "live" : failed ? "done" : span.state;
          const mixedFailure = failed > 0 && failed < items.length;
          const props = common(item, "span");
          const level = Math.min(4, Math.floor(Math.log2(items.length)));
          if (folded.has(lane)) {
            const h = 5 + level * 2;
            return (
              <g key={item.id}>
                <rect {...props} data-state={state} className={cx("cc-lanes__fold-tick", props.className)}
                  x={cell?.x ?? x - 1} y={Math.round(y - h / 2)} width={cell?.width ?? 2} height={h} rx={1.5} />
                {mixedFailure && <rect className="cc-lanes__failure" x={cell?.x ?? x - 1}
                  y={Math.round(y - h / 2)} width={cell?.width ?? 2} height={3} rx={1} />}
              </g>
            );
          }
          const endX = Math.round(spanEnd(span));
          const brief = endX - x < MIN_BAR;
          const left = cell?.x ?? Math.round(brief ? x - MIN_BAR / 2 : x);
          const width = cell?.width ?? Math.max(MIN_BAR, endX - left);
          const barH = cell ? 6 + 2 * level : brief ? 8 : Math.max(8, Math.round(laneHeight * 0.36));
          const ticks = cell ? NO_ITEMS : toolTickXs(span.ticks, scale, left, endX);
          return (
            <g key={item.id} {...props} data-state={state} data-volume={cell ? level : undefined}>
              <rect className="cc-lanes__span" x={left} y={y - barH / 2} width={width} height={barH} rx={1.5} />
              {mixedFailure && <rect className="cc-lanes__failure" x={left} y={y - barH / 2} width={width} height={3} rx={1} />}
              {ticks.map(tx => (
                <line key={tx} className="cc-lanes__tick" x1={tx} x2={tx} y1={y - barH / 2} y2={y + barH / 2} />
              ))}
              {state === "live" ? <circle className="cc-lanes__live-end" cx={items.length > 1 ? scale.x(Math.min(nowMs, end)) : endX} cy={y} r={3.5} /> : null}
            </g>
          );
        })}

        {/* Short routes end outside the two bars. When there is no
            separation left, show a time histogram and trace the route
            below it only for the active or selected message. */}
        {bars.map(({ item, x, y }) => {
          if (item.kind !== "link") return null;
          const { cell, items } = groups.get(item.id)!;
          const count = items.length;
          if (cell) {
            const h = Math.min(laneHeight - 7, 5 + Math.round(4 * Math.log2(count)));
            return (
              <g key={item.id} {...common(item, "link")}>
                <rect className="cc-lanes__volume" x={cell.x} y={y + laneHeight / 2 - 4 - h} width={cell.width} height={h} rx={1.5} />
              </g>
            );
          }
          return (
            <g key={item.id} {...common(item, "link")}>
              {connector(item.link, x, count)}
            </g>
          );
        })}

        {/* Approvals, lifecycle events and problems. */}
        {bars.map(({ item, x, y }) => {
          if (item.kind !== "mark" && item.kind !== "problem") return null;
          const mark = item.mark;
          const props = common(item, item.kind);
          return (
            <path
              key={item.id}
              {...props}
              data-shape={mark.shape}
              data-tone={mark.tone}
              className={cx("cc-lanes__mark", props.className)}
              d={markPath(mark.shape, x, y, mark.shape === "square" ? 7 : 9)}
            />
          );
        })}
        {messageRow && route && (
          <g className="cc-lanes__trace" aria-hidden="true" pointerEvents="none">
            {connector(route, scale.x(route.at), 1)}
          </g>
        )}
      </svg>
      {activeEntry ? (
        <ChartTooltip x={tooltipX} y={tooltipY} width={measured} className={tooltipY < 70 ? "is-below" : undefined}>
          {itemLabel(activeEntry.item)}
        </ChartTooltip>
      ) : null}
    </div>
  );
}
