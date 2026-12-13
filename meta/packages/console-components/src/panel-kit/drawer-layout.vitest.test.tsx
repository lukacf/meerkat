import { render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DetailDrawer, DrawerLayout, drawerLayoutCoversMain } from "./drawer";

// Whether an open drawer lies over the main view is a fact of the page's
// layout, which a unit environment does not compute. The rows give the two
// boxes the places a browser gives them at each width.

type Box = { left: number; width: number; height?: number };

function lay(boxes: { drawer?: Box; main?: Box }) {
  const rect = ({ left, width, height = 480 }: Box) =>
    ({ left, right: left + width, top: 0, bottom: height, width, height, x: left, y: 0, toJSON: () => ({}) }) as DOMRect;
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this.classList.contains("cc-drawer-layout__drawer") && boxes.drawer) return rect(boxes.drawer);
    if (this.classList.contains("cc-drawer-layout__main") && boxes.main) return rect(boxes.main);
    return rect({ left: 0, width: 0, height: 0 });
  });
}

function layout(open: boolean) {
  return render(
    <div data-testid="pane">
      <DrawerLayout main={<p>the list</p>} drawer={<p>the detail</p>} open={open} testId="layout" />
    </div>,
  );
}

afterEach(() => vi.restoreAllMocks());

describe("DetailDrawer", () => {
  it("only pins a heading when there is room beneath it, including after a reflow", () => {
    let report!: (entries: Partial<ResizeObserverEntry>[]) => void;
    const disconnect = vi.fn();
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: typeof report) { report = callback; }
      observe() {}
      disconnect = disconnect;
    });
    try {
      const view = render(<DetailDrawer title="Delivery terms" testId="drawer"><button>Review</button></DetailDrawer>);
      const root = view.getByTestId("drawer");
      const heading = root.querySelector(".cc-drawer__head")!;
      const resize = (target: Element, blockSize: number) => ({
        target, borderBoxSize: [{ inlineSize: 300, blockSize }],
      });
      report([resize(root, 520), resize(heading, 74.4)]);
      expect(root.hasAttribute("data-pinned-heading")).toBe(true);
      expect(root.style.getPropertyValue("--_cc-drawer-offset")).toBe("75px");
      const action = view.getByRole("button", { name: "Review" });
      action.scrollIntoView = vi.fn();
      action.focus();
      report([resize(heading, 230)]);
      expect(action.scrollIntoView).not.toHaveBeenCalled();
      expect(root.hasAttribute("data-pinned-heading")).toBe(false);
      report([resize(root, 156), resize(heading, 48)]);
      expect(action.scrollIntoView).toHaveBeenCalledWith({ block: "nearest", inline: "nearest" });
      expect(root.style.getPropertyValue("--_cc-drawer-offset")).toBe("0px");
      report([resize(root, 440)]);
      expect(root.hasAttribute("data-pinned-heading")).toBe(true);
      view.unmount();
      expect(disconnect).toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("drawerLayoutCoversMain", () => {
  it("is false where the drawer is a column beside the main view", () => {
    const view = layout(true);
    // From 900 px: the main view ends where the drawer begins.
    lay({ main: { left: 0, width: 680 }, drawer: { left: 680, width: 340 } });
    expect(drawerLayoutCoversMain(view.getByTestId("layout"))).toBe(false);
    // The 6 px handle between the two does not count as lying over.
    lay({ main: { left: 0, width: 674 }, drawer: { left: 680, width: 340 } });
    expect(drawerLayoutCoversMain(view.getByTestId("layout"))).toBe(false);
  });

  it("is true where the drawer lies over the right of the main view", () => {
    const view = layout(true);
    // From 600 to 900 px: the main view keeps the whole width, the drawer
    // lies over its right 340 px.
    lay({ main: { left: 0, width: 860 }, drawer: { left: 520, width: 340 } });
    expect(drawerLayoutCoversMain(view.getByTestId("layout"))).toBe(true);
    // Asked of an element that holds the layout: the same.
    expect(drawerLayoutCoversMain(view.getByTestId("pane"))).toBe(true);
  });

  it("is true where the drawer lies over all of the main view", () => {
    const view = layout(true);
    // Under 600 px: the drawer is as wide as the pane. The main view is
    // hidden under it and keeps its box.
    lay({ main: { left: 0, width: 560 }, drawer: { left: 0, width: 560 } });
    expect(drawerLayoutCoversMain(view.getByTestId("layout"))).toBe(true);
    // A main view with no box of its own (the kit's stylesheet gives it one
    // at every width): the drawer is all there is to see.
    lay({ main: { left: 0, width: 0, height: 0 }, drawer: { left: 0, width: 560 } });
    expect(drawerLayoutCoversMain(view.getByTestId("layout"))).toBe(true);
  });

  it("is false with no drawer open, with nothing laid out, and with no layout", () => {
    const closed = layout(false);
    lay({ main: { left: 0, width: 860 }, drawer: { left: 520, width: 340 } });
    expect(drawerLayoutCoversMain(closed.getByTestId("layout"))).toBe(false);
    closed.unmount();
    // A unit environment lays nothing out: every box is empty.
    const unlaid = layout(true);
    lay({});
    expect(drawerLayoutCoversMain(unlaid.getByTestId("layout"))).toBe(false);
    expect(drawerLayoutCoversMain(null)).toBe(false);
    expect(drawerLayoutCoversMain(document.createElement("div"))).toBe(false);
  });
});
