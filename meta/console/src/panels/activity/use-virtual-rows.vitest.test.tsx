import { createRef, useLayoutEffect } from "react";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { VirtualRows, type VirtualRowsApi } from "../../../../packages/console-components/src/panel-kit/virtual-rows";

afterEach(cleanup);

function scroller() {
  const element = document.createElement("div");
  Object.defineProperties(element, {
    clientWidth: { value: 500 },
    clientHeight: { value: 200 },
    scrollHeight: { value: 40_000 },
  });
  return { current: element };
}

describe("VirtualRows", () => {
  it("uses the current row heights and adds the space above the list exactly once", () => {
    const scrollRef = scroller();
    const listRef = { current: document.createElement("div") };
    listRef.current.getBoundingClientRect = () => ({ top: 100 - scrollRef.current.scrollTop } as DOMRect);
    const apiRef = createRef<VirtualRowsApi>();
    const rows = (heights: number[]) => (
      <VirtualRows
        items={heights.map((height, index) => ({ key: String(index), height }))}
        estimate={item => item.height} density="compact"
        scrollRef={scrollRef} listRef={listRef} apiRef={apiRef}
      >
        {() => null}
      </VirtualRows>
    );
    const view = render(rows([40, 100, 60]));
    act(() => apiRef.current!.scrollToIndex(1, "center"));
    expect(scrollRef.current.scrollTop).toBe(90);
    // Same count and total height, different offsets.
    view.rerender(rows([60, 100, 40]));
    // Keep the jump centered through remeasurement, until a manual scroll.
    expect(scrollRef.current.scrollTop).toBe(110);
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 40 } });
    view.rerender(rows([80, 80, 40]));
    expect(scrollRef.current.scrollTop).toBe(40);
    act(() => apiRef.current!.scrollToIndex(99));
    expect(scrollRef.current.scrollTop).toBe(260);
  });

  it("keeps a requested row visible when replacing a window temporarily shortens the list", () => {
    const scrollRef = scroller();
    const apiRef = createRef<VirtualRowsApi>();
    const items = Array.from({ length: 1_000 }, (_, i) => ({ key: String(i) }));
    const estimate = () => 40;
    const windowMounted = vi.fn();
    function Window({ end }: { end: number }) {
      useLayoutEffect(() => {
        windowMounted(end);
        // WebKit can clamp the scroll position during the same commit
        // that mounts the target, before a scroll event is dispatched.
        if (end === items.length) scrollRef.current.scrollTop = 39_100;
      }, [end]);
      return null;
    }
    const rows = (
      <VirtualRows items={items} estimate={estimate} density="cards" scrollRef={scrollRef} apiRef={apiRef}>
        {({ end }) => <Window end={end} />}
      </VirtualRows>
    );
    render(rows);
    // The target must mount in the key event's update, before the next
    // keystroke. A native scroll event may arrive several frames later.
    act(() => apiRef.current!.scrollToIndex(999, "nearest"));
    expect(windowMounted).toHaveBeenLastCalledWith(1_000);
    expect(scrollRef.current.scrollTop).toBe(39_800);
    // An actual scroll away from that row must still win.
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 16_000 } });
    expect(scrollRef.current.scrollTop).toBe(16_000);
  });

  it("keeps a reader above the same key across prepends, moves, removals and measured heights", () => {
    const scrollRef = scroller();
    const window = vi.fn(() => null);
    const rows = (items: { key: string; height: number }[]) => (
      <VirtualRows items={items} estimate={row => row.height} scrollRef={scrollRef}
        density="comfortable" preserveAnchor overscanPx={180}>
        {window}
      </VirtualRows>
    );
    const items = Array.from({ length: 240 }, (_, i) => ({ key: String(i), height: 40 }));
    const view = render(rows(items));
    const burst = Array.from({ length: 53 }, (_, i) => ({ key: "new" + i, height: 50 }));
    view.rerender(rows([...burst, ...items]));
    expect(scrollRef.current.scrollTop).toBe(0);
    view.rerender(rows(items));
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 4_017 } });
    view.rerender(rows([...burst, ...items]));
    expect(scrollRef.current.scrollTop).toBe(6_667);
    expect(window).toHaveBeenLastCalledWith(expect.objectContaining({ start: 148 }));
    view.rerender(rows([{ key: "100", height: 40 }, ...burst, ...items.filter(item => item.key !== "100")]));
    expect(scrollRef.current.scrollTop).toBe(6_667);
    const shorter = items.filter(item => item.key !== "100");
    view.rerender(rows(shorter));
    expect(scrollRef.current.scrollTop).toBe(3_977);
    view.rerender(rows(shorter.map((item, i) => i === 9 ? { ...item, height: 80 } : item)));
    expect(scrollRef.current.scrollTop).toBe(4_017);
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 0 } });
    view.rerender(rows([...burst, ...items]));
    expect(scrollRef.current.scrollTop).toBe(0);
  });

  it("holds the first visible heading while its children open or its details grow", () => {
    const scrollRef = scroller();
    const rows = (items: { key: string; height: number }[]) => (
      <VirtualRows items={items} estimate={row => row.height} scrollRef={scrollRef}
        density="comfortable" preserveAnchor overscanPx={180}>
        {() => null}
      </VirtualRows>
    );
    const items = Array.from({ length: 240 }, (_, i) => ({ key: String(i), height: 40 }));
    const view = render(rows(items));
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 4_000 } });
    const children = Array.from({ length: 50 }, (_, i) => ({ key: "child-" + i, height: 40 }));
    view.rerender(rows([...items.slice(0, 101), ...children, ...items.slice(101)]));
    expect(scrollRef.current.scrollTop).toBe(4_000);
    view.rerender(rows(items.map((item, i) => i === 100 ? { ...item, height: 420 } : item)));
    expect(scrollRef.current.scrollTop).toBe(4_000);
    view.rerender(rows([...children, ...items]));
    expect(scrollRef.current.scrollTop).toBe(6_000);
  });

  it("reuses offsets while scrolling and moves the mounted window only after using some overscan", () => {
    const scrollRef = scroller();
    const estimate = vi.fn(() => 40);
    const items = Array.from({ length: 1_000 }, (_, index) => ({ key: String(index) }));
    const window = vi.fn(() => null);
    render(<VirtualRows items={items} estimate={estimate} scrollRef={scrollRef} density="comfortable">
      {window}
    </VirtualRows>);
    estimate.mockClear();
    window.mockClear();
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 100 } });
    expect(window).not.toHaveBeenCalled();
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 10_000 } });
    expect(window).toHaveBeenLastCalledWith(expect.objectContaining({ start: 235, padTop: 9_400, end: 271, minHeight: 40_000 }));
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 39_800 } });
    expect(window).toHaveBeenLastCalledWith(expect.objectContaining({ end: 1_000, padBottom: 0, minHeight: 40_000 }));
    expect(estimate).not.toHaveBeenCalled();
  });
});
