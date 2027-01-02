import * as React from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { recentlyMeasured, RETURN_TURNS, TURN_FIND_BAND, useTurnWindow, type TurnWindow } from "./transcript-window";
import { installRenderCounts, uninstallRenderCounts } from "../lib/render-counts";

const history = Array.from({ length: 100 }, (_, i) => ({ id: String(i) }));
const tail = history.slice(-2);
const key = (turn: { id: string }) => turn.id;
let measure: (height?: number) => void;
beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("ResizeObserver", class {
    constructor(deliver: (entries: { target: Element; borderBoxSize: { blockSize: number }[] }[]) => void) {
      measure = (height = 100) => deliver(Array.from(document.querySelectorAll("[data-conversation-turn-id]:not([hidden])"), target => ({
        target, borderBoxSize: [{ blockSize: height }],
      })));
    }
    observe() {}
    unobserve() {}
    disconnect() {}
  });
});
afterEach(() => {
  document.body.querySelectorAll(":scope > .meta-shell").forEach(node => node.remove());
  uninstallRenderCounts();
  window.getSelection()?.removeAllRanges();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function suspendOpening() {
  let unblock!: () => void;
  const waiting = new Promise<void>(resolve => { unblock = resolve; });
  let blocked = true;
  let attempted = false;
  let expand!: () => void;
  let committed!: TurnWindow;
  function Pane() {
    const [turns, setTurns] = React.useState(tail);
    const ref = React.useRef<HTMLDivElement>(null);
    const view = useTurnWindow(ref, turns, true, key);
    React.useLayoutEffect(() => {
      committed = view;
      expand = () => setTurns(history);
    });
    if (turns === history && blocked) {
      attempted = true;
      throw waiting;
    }
    return <div ref={ref} data-testid="body" style={{ padding: 0 }}>
      {view.slots.map(slot => slot.kind === "spacer"
        ? <div key={"spacer-" + slot.from} data-conversation-spacer="" style={{height:slot.height}} />
        : <button key={turns[slot.index].id} data-conversation-turn-id={turns[slot.index].id}
            hidden={slot.kind === "parked"}>{turns[slot.index].id}</button>)}
    </div>;
  }
  render(<React.Suspense fallback={null}><Pane /></React.Suspense>);
  const body = screen.getByTestId("body");
  Object.defineProperties(body, { clientWidth: { value: 500 }, clientHeight: { value: 100 } });
  body.scrollTop = 100;
  act(measure);
  const counts = installRenderCounts();
  act(() => React.startTransition(expand));
  expect(attempted).toBe(true);
  expect(body.querySelectorAll("button")).toHaveLength(2);
  const finish = async () => {
    await act(async () => { blocked = false; unblock(); await waiting; });
    expect(body.querySelectorAll("button")).toHaveLength(100);
    body.scrollTop = 9900;
    act(measure);
    expect(screen.getByText("99")).toBeVisible();
  };
  return {body, counts, finish, current: () => committed};
}

it("keeps scroll and resize on the measured tail while expansion is suspended", async () => {
  const { body, counts, finish } = suspendOpening();
  fireEvent.scroll(body);
  act(() => { vi.advanceTimersToNextFrame(); });
  act(measure);
  expect(counts.TurnWindowPlans ?? 0).toBe(0);
  await finish();
  expect(counts.TurnWindowPlans).toBe(1);
});

it("only acknowledges jumps into the committed list", async () => {
  const {current, finish} = suspendOpening();
  let mounted = false;
  act(() => { mounted = current().mount(98); });
  expect(mounted).toBe(false);
  await finish();
  act(() => { mounted = current().mount(98); });
  expect(mounted).toBe(true);
});

it("pins focus and selection across expansion and a scroll away from the live edge", async () => {
  const { body, finish } = suspendOpening();
  const focused = screen.getByText("98");
  const selected = screen.getByText("99");
  act(() => focused.focus());
  const selection = window.getSelection()!;
  selection.selectAllChildren(selected);
  fireEvent(document, new Event("selectionchange"));
  await finish();
  body.scrollTop = 0;
  fireEvent.scroll(body);
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(screen.getByText("0")).toBeVisible();
  expect(focused).toHaveFocus();
  expect(selected).toBeVisible();
  expect(selection.toString()).toBe("99");
});

function measuredPage(bottomInset?: number, openingHeight?: number) {
  const shell = document.createElement("div");
  shell.className = "meta-shell";
  document.body.appendChild(shell);
  const page = { source: {}, count: history.length, scope: "person-a" };
  function Pane({ turns, saved = page, renderKey = key }: {
    turns: typeof history; saved?: typeof page; renderKey?: typeof key;
  }) {
    const ref = React.useRef<HTMLDivElement>(null);
    const view = useTurnWindow(ref, turns, true, renderKey, undefined, saved);
    return <div ref={ref} data-testid="body" style={{ padding: 0 }}>
      {view.slots.map(slot => slot.kind === "spacer"
        ? <div key={`gap-${slot.from}`} data-testid="gap" style={{ height: slot.height }} />
        : <button key={turns[slot.index].id} data-conversation-turn-id={turns[slot.index].id}
            hidden={slot.kind === "parked"}>{turns[slot.index].id}</button>)}
    </div>;
  }
  function size(width: number) {
    const body = screen.getByTestId("body");
    Object.defineProperties(body, { clientWidth: { value: width }, clientHeight: { value: 100 } });
    return body;
  }
  const original = render(<Pane turns={openingHeight === undefined ? history : history.slice(-1)} />, { container: shell.appendChild(document.createElement("div")) });
  const body = size(500);
  if (openingHeight !== undefined) {
    act(() => measure(openingHeight));
    // An equivalent descriptor can be recreated while the pane settles.
    original.rerender(<Pane turns={history} saved={{ ...page }} />);
  }
  if (bottomInset !== undefined) {
    Object.defineProperty(body, "scrollHeight", { value: 10000 });
    body.scrollTop = 9900;
    const last = screen.getByText("99");
    vi.spyOn(last, "getBoundingClientRect").mockReturnValue({ bottom: -bottomInset } as DOMRect);
  }
  act(measure);
  original.unmount();
  return { page, Pane, size, shell };
}

it("reuses a measured prefix only after observing the new tail, preserving focus and selection", () => {
  const { Pane, size, shell } = measuredPage();
  const view = render(<Pane turns={tail} />, { container: shell.appendChild(document.createElement("div")) });
  const body = size(500);
  body.scrollTop = 100;
  act(measure);
  const focused = screen.getByText("98");
  act(() => focused.focus());
  const selection = window.getSelection()!;
  selection.selectAllChildren(screen.getByText("99"));
  fireEvent(document, new Event("selectionchange"));
  view.rerender(<Pane turns={history} />);
  expect(screen.getByTestId("gap")).toHaveStyle({ height: "7600px" });
  expect(body.querySelectorAll("button")).toHaveLength(24);
  body.scrollTop = 9900;
  act(measure);
  body.scrollTop = 0;
  fireEvent.scroll(body);
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(screen.getByText("0")).toBeVisible();
  expect(focused).toHaveFocus();
  expect(selection.toString()).toBe("99");
});

it.each(["page", "scope", "root", "width", "theme", "density", "day", "edit", "unmeasured"])(
  "remeasures every turn when returning with changed %s", change => {
    const { page, Pane, size, shell } = measuredPage();
    const saved = change === "page" ? { ...page, source: {} }
      : change === "scope" ? { ...page, scope: "person-b" } : page;
    const renderKey = (turn: typeof history[number]) =>
      change === "edit" && turn.id === "23" ? "32" : change === "day" && turn.id === "0" ? "today" : turn.id;
    const host = change === "root" ? document.body.appendChild(shell.cloneNode(false) as HTMLElement) : shell;
    const view = render(<Pane turns={tail} saved={saved} renderKey={renderKey} />, {
      container: host.appendChild(document.createElement("div")),
    });
    const body = size(change === "width" ? 400 : 500);
    if (change === "theme") shell.setAttribute("data-cc-theme", "light");
    if (change === "density") shell.setAttribute("data-cc-density", "compact");
    if (change !== "unmeasured") act(measure);
    view.rerender(<Pane turns={history} saved={saved} renderKey={renderKey} />);
    expect(body.querySelectorAll("button")).toHaveLength(100);
    expect(screen.queryByTestId("gap")).toBeNull();
  },
);

it("stages the wider return only for the measured page and scope and rechecks its shell", () => {
  const { page, Pane, size, shell } = measuredPage();
  expect(recentlyMeasured(page.source, page.scope)).toBe(true);
  expect(recentlyMeasured(page.source, "person-b")).toBe(false);
  expect(recentlyMeasured({}, page.scope)).toBe(false);
  const saved = { ...page, returning: true };
  for (const sameShell of [true, false]) {
    const host = sameShell ? shell : document.body.appendChild(document.createElement("div"));
    host.className = "meta-shell";
    const view = render(<Pane turns={history.slice(-RETURN_TURNS)} saved={saved} />, {
      container: host.appendChild(document.createElement("div")),
    });
    const body = size(500);
    act(measure);
    view.rerender(<Pane turns={history} saved={saved} />);
    expect(Boolean(body.querySelector("[data-testid=gap]"))).toBe(sameShell);
    expect(body.querySelectorAll("button").length).toBe(sameShell ? 28 : 100);
    view.unmount();
  }
});

for (const returning of [false, true]) {
  it.each(["theme", "density", "variant", "width"])(
    `rejects late %s changes after measuring the ${returning ? "wide" : "short"} suffix`, change => {
      const { page, Pane, size, shell } = measuredPage();
      const saved = { ...page, returning };
      const view = render(<Pane turns={returning ? history.slice(-RETURN_TURNS) : tail} saved={saved} />, {
        container: shell.appendChild(document.createElement("div")),
      });
      const body = size(500);
      act(measure);
      if (change === "width") body.style.paddingLeft = "8px";
      if (change === "theme") shell.setAttribute("data-cc-theme", "light");
      if (change === "density") shell.setAttribute("data-cc-density", "compact");
      if (change === "variant") shell.setAttribute("data-cc-variant", "terminal");
      view.rerender(<Pane turns={history} saved={saved} />);
      expect(body.querySelectorAll("button")).toHaveLength(100);
      expect(screen.queryByTestId("gap")).toBeNull();
    },
  );
}

it.each([1.25, 1.5, 2])("keeps ordinary short-text opening at device scale %s", scale => {
  const { page } = measuredPage();
  expect(recentlyMeasured(page.source, page.scope)).toBe(true);
  vi.stubGlobal("devicePixelRatio", scale);
  try {
    expect(recentlyMeasured(page.source, page.scope)).toBe(false);
  } finally {
    vi.unstubAllGlobals();
  }
});

it.each([1.25, 1.5, 2])("aligns only the staged rows with a settled end at scale %s", scale => {
  vi.stubGlobal("devicePixelRatio", scale);
  const { page, Pane, size, shell } = measuredPage(8.25);
  expect(recentlyMeasured(page.source, page.scope)).toBe(true);
  const saved = { ...page, returning: true };
  const view = render(<Pane turns={history.slice(-RETURN_TURNS)} saved={saved} />, {
    container: shell.appendChild(document.createElement("div")),
  });
  const body = size(500);
  Object.defineProperty(body, "scrollHeight", { value: 800 });
  body.scrollTop = 700;
  const last = screen.getByText("99");
  vi.spyOn(last, "getBoundingClientRect").mockReturnValue({ bottom: -8 } as DOMRect);
  act(measure);
  expect(body.style.getPropertyValue("--conv-return-translate")).toBe("0 -0.25px");
  expect(body.scrollTop).toBe(700);
  view.rerender(<Pane turns={history} saved={saved} />);
  expect(body.style.getPropertyValue("--conv-return-translate")).toBe("");
  expect(Array.from(body.querySelectorAll("button")).slice(0, TURN_FIND_BAND).every(button => button.hidden)).toBe(true);
  expect(screen.getByText("99")).toBeVisible();
  body.scrollTop = 0;
  fireEvent.scroll(body);
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(screen.getByText("0")).toBeVisible();
});

it("waits for a settled end before scheduling a scaled return", () => {
  vi.stubGlobal("devicePixelRatio", 2);
  const {page} = measuredPage();
  expect(recentlyMeasured(page.source, page.scope)).toBe(false);
});

it.each([1, 2])("reserves only the rounded device-pixel shortfall at scale %s", scale => {
  vi.stubGlobal("devicePixelRatio", scale);
  const page = { source: {}, count: history.length, scope: "test", returning: true };
  function Opening({ active }: { active: boolean }) {
    const ref = React.useRef<HTMLDivElement>(null);
    const turns = history.slice(-RETURN_TURNS);
    const view = useTurnWindow(ref, turns, true, key, undefined, active ? page : undefined);
    return <div ref={element => {
      ref.current = element;
      if (!element) return;
      Object.defineProperties(element, {
        clientHeight: { value: 100 }, scrollHeight: { value: 801 },
        getBoundingClientRect: { configurable: true, value: () => ({ bottom: 100 }) },
      });
      const last = element.lastElementChild!;
      last.getBoundingClientRect = () => ({ bottom: 800.625 }) as DOMRect;
    }} style={{ padding: 0 }}>
      <div className="conv__updates" data-testid="earlier" />
      {view.slots.map((_, i) => <button key={i} data-conversation-turn-id={i} />)}
    </div>;
  }
  const view = render(<Opening active />);
  const earlier = screen.getByTestId("earlier");
  expect(earlier.style.marginBlockStart).toBe(scale === 2 ? "0.5px" : "");
  view.rerender(<Opening active={false} />);
  expect(earlier.style.marginBlockStart).toBe("");
});

it.each([
  { initial: 130, current: 130, mounted: 24 },
  { initial: 130, current: 100, mounted: 100 },
  { initial: undefined, current: 130, mounted: 100 },
])("checks the single reply with its opening separator ($initial to $current)", ({ initial, current, mounted }) => {
  const { Pane, size, shell } = measuredPage(undefined, initial);
  const view = render(<Pane turns={history.slice(-1)} />, { container: shell.appendChild(document.createElement("div")) });
  const body = size(500);
  act(() => measure(current));
  view.rerender(<Pane turns={history} />);
  expect(body.querySelectorAll("button")).toHaveLength(mounted);
});
