import { createRef } from "react";
import { cleanup, fireEvent, render } from "@testing-library/react";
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
    apiRef.current!.scrollToIndex(1, "center");
    expect(scrollRef.current.scrollTop).toBe(90);
    // Same count and total height, different offsets.
    view.rerender(rows([60, 100, 40]));
    // Keep the jump centered through remeasurement, until a manual scroll.
    expect(scrollRef.current.scrollTop).toBe(110);
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 40 } });
    view.rerender(rows([80, 80, 40]));
    expect(scrollRef.current.scrollTop).toBe(40);
    apiRef.current!.scrollToIndex(99);
    expect(scrollRef.current.scrollTop).toBe(260);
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
    expect(window).toHaveBeenLastCalledWith(expect.objectContaining({ start: 235, padTop: 9_400, end: 271 }));
    fireEvent.scroll(scrollRef.current, { target: { scrollTop: 39_800 } });
    expect(window).toHaveBeenLastCalledWith(expect.objectContaining({ end: 1_000, padBottom: 0 }));
    expect(estimate).not.toHaveBeenCalled();
  });
});
