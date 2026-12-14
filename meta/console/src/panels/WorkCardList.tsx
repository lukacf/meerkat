import React from "react";
import { VirtualRows, type VirtualRowsApi } from "../../../packages/console-components/src/panel-kit/virtual-rows";

export interface CardBookmark { scope: string; key?: string }
export interface CardListHandle { focus: (key?: string) => void }

/** One Tab stop per list. Keep real buttons for touch and screen readers.
 * Up and down move visually, even in a multi-column layout. */
export function WorkCardList<T extends { key: string }>({
  items, label, name, scope, density, height, minWidth, current, onChoose, render, onAcross, apiRef, bookmark,
}: {
  items: readonly T[];
  label: string;
  name: "items" | "groups";
  scope: string;
  density: string;
  height: number;
  minWidth?: number;
  current?: string;
  onChoose: (row: T) => void;
  render: (row: T) => React.ReactNode;
  onAcross?: () => void;
  apiRef: React.Ref<CardListHandle>;
  bookmark?: React.MutableRefObject<CardBookmark | null>;
}) {
  const scroller = React.useRef<HTMLDivElement>(null);
  const api = React.useRef<VirtualRowsApi>(null);
  const [columns, setColumns] = React.useState(1);
  React.useLayoutEffect(() => {
    const node = scroller.current;
    if (!node || !minWidth || typeof ResizeObserver === "undefined") {
      setColumns(1);
      return;
    }
    const resize = () => setColumns(Math.max(1, Math.min(4, Math.floor(node.clientWidth / minWidth))));
    const observer = new ResizeObserver(resize);
    observer.observe(node);
    resize();
    return () => observer.disconnect();
  }, [minWidth]);

  const lines = React.useMemo(() => {
    if (columns === 1) return items;
    const result: T[] = [];
    for (let i = 0; i < items.length; i += columns) result.push(items[i]);
    return result;
  }, [items, columns]);
  const estimate = React.useCallback(() => height, [height]);
  const [cursor, setCursor] = React.useState<string>();
  const pending = React.useRef<string | null>(null);
  const active = cursor ?? current;
  const index = React.useMemo(() => items.findIndex(row => row.key === active), [items, active]);
  const reveal = (item: number, focus = false) => {
    if (!items[item]) return;
    if (focus) {
      const key = items[item].key;
      setCursor(key);
      const button = scroller.current?.querySelector<HTMLButtonElement>(`[data-index="${item}"]`);
      if (button) button.focus({ preventScroll: true });
      else pending.current = key;
    }
    api.current?.scrollToIndex(Math.floor(item / columns), "nearest");
  };
  React.useImperativeHandle(apiRef, () => ({
    focus(key) {
      const target = key ? items.findIndex(row => row.key === key) : index;
      reveal(target < 0 ? Math.max(0, index) : target, true);
    },
  }));

  // Retain a visible item, not a pixel offset, across density changes,
  // drawer docking, dependency traces and trips through other views.
  const local = React.useRef<CardBookmark | null>(null);
  const position = bookmark ?? local;
  function rememberPosition() {
    const node = scroller.current;
    if (!node || !node.clientHeight || !api.current) return;
    const start = api.current.indexAt(node.scrollTop + 1) * columns;
    position.current = { scope, key: items[start]?.key };
  }
  React.useLayoutEffect(() => {
    const saved = position.current;
    const restore = saved && (saved.scope === scope || saved.scope === "");
    const top = restore ? items.findIndex(row => row.key === saved.key) : -1;
    api.current?.scrollToIndex(Math.floor(Math.max(0, top) / columns));
    position.current = { scope, key: items[Math.max(0, top)]?.key };
    if (!restore) setCursor(undefined);
  }, [scope, density, columns, position]);

  React.useLayoutEffect(() => {
    if (!current) return;
    const item = items.findIndex(row => row.key === current);
    if (item < 0) return;
    setCursor(current);
    reveal(item);
  }, [scope, columns, density, current]);

  function move(event: React.KeyboardEvent<HTMLButtonElement>, i: number) {
    if (event.altKey || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing) return;
    const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? 0) / height));
    let target: number;
    switch (event.key) {
      case "Home": target = 0; break;
      case "End": target = items.length - 1; break;
      case "ArrowUp": target = i - columns; break;
      case "ArrowDown": target = i + columns; break;
      case "PageUp": target = i - page * columns; break;
      case "PageDown": target = i + page * columns; break;
      case "ArrowLeft": target = i - 1; break;
      case "ArrowRight": target = i + 1; break;
      default: return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (onAcross && ((name === "groups" && event.key === "ArrowRight") ||
      (name === "items" && event.key === "ArrowLeft" && i % columns === 0))) {
      onAcross();
      return;
    }
    reveal(Math.min(items.length - 1, Math.max(0, target)), true);
  }

  return (
    <div ref={scroller} onScroll={rememberPosition} className={`work-cards__${name}`} role="list" aria-label={label}
      data-testid={`workgraph-card-${name}`} tabIndex={-1}>
      <VirtualRows items={lines} estimate={estimate} density={`${density}:${columns}`} scrollRef={scroller}
        preserveAnchor apiRef={api} overscanPx={340} initialRows={18}>
        {({ start, end, padTop, padBottom, minHeight, measureRef }) => {
          const tab = index >= start * columns && index < end * columns ? index : start * columns;
          return (
            <div role="presentation" style={{ paddingTop: padTop, paddingBottom: padBottom, minHeight }}>
              {lines.slice(start, end).map((line, n) => {
                const first = (start + n) * columns;
                return (
                  <div className="work-cards__line" role="presentation" key={line.key} ref={measureRef(line.key)}
                    style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}>
                    {items.slice(first, first + columns).map((item, k) => {
                      const i = first + k;
                      return (
                        <div role="listitem" key={item.key} aria-posinset={i + 1} aria-setsize={items.length}>
                          <button type="button" className={name === "groups" ? "work-cards__group" : "work-cards__task"}
                            data-index={i} data-item-id={name === "items" ? item.key : undefined}
                            data-group={name === "groups" ? item.key : undefined}
                            aria-pressed={current === item.key} tabIndex={i === tab ? 0 : -1}
                            ref={node => {
                              if (node && pending.current === item.key) {
                                pending.current = null;
                                node.focus({ preventScroll: true });
                              }
                            }}
                            onKeyDown={event => move(event, i)}
                            onFocus={() => setCursor(item.key)} onClick={() => onChoose(item)}>
                            {render(item)}
                          </button>
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </div>
          );
        }}
      </VirtualRows>
    </div>
  );
}
