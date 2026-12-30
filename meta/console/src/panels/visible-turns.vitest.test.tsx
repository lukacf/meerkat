import React from "react";
import { act, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useVisibleTurns } from "./visible-turns";

function Feed({ first, held = false }: { first: number; held?: boolean }) {
  const ref = React.useRef<HTMLDivElement>(null);
  const slots = React.useMemo(() => [first, first + 1].map(index => ({ kind: "turn" as const, index })), [first, held]);
  const indexes = useVisibleTurns(ref, true, slots);
  return (
    <div data-testid="feed" ref={ref} data-active={indexes.join()}>
      <div key="heading" />
      <div key="a" hidden={held} data-chat-turn-index={first} />
      <div key="b" data-chat-turn-index={first + 1} />
      <div key="space" data-conversation-spacer="2-10" />
    </div>
  );
}

describe("visible transcript turns", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("observes only mounted turns and follows the same nodes through a prepend", () => {
    const target = new Set<Element>();
    let notify!: (entries: Partial<IntersectionObserverEntry>[]) => void;
    vi.stubGlobal("IntersectionObserver", class {
      constructor(read: typeof notify) { notify = read; }
      observe(node: Element) { target.add(node); }
      unobserve(node: Element) { target.delete(node); }
      disconnect() { target.clear(); }
    });
    const view = render(<Feed first={0} />);
    const root = view.getByTestId("feed");
    const a = root.children[1]!;
    const b = root.children[2]!;
    expect([...target]).toEqual([a, b]);
    act(() => notify([{ target: b, isIntersecting: true }, { target: a, isIntersecting: true }]));
    expect(root.dataset.active).toBe("0,1");
    view.rerender(<Feed first={10} />);
    expect(root.dataset.active).toBe("10,11");
    view.rerender(<Feed first={10} held />);
    expect([...target]).toEqual([b]);
    expect(root.dataset.active).toBe("11");
    // A queued notification for a parked turn during a long jump must
    // not switch the rail to that offscreen turn.
    act(() => notify([{ target: b, isIntersecting: false }, { target: a, isIntersecting: true }]));
    expect(root.dataset.active).toBe("11");
    view.rerender(<Feed first={10} />);
    act(() => notify([{ target: a, isIntersecting: true }]));
    expect(root.dataset.active).toBe("10");
    view.unmount();
    expect(target.size).toBe(0);
  });

  it("measures the visible band when intersection observation is unavailable", () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (fn: FrameRequestCallback) => frames.push(fn));
    const view = render(<Feed first={4} />);
    const root = view.getByTestId("feed");
    root.getBoundingClientRect = () => new DOMRect(0, 0, 200, 200);
    root.children[1]!.getBoundingClientRect = () => new DOMRect(0, -180, 200, 120);
    root.children[2]!.getBoundingClientRect = () => new DOMRect(0, 110, 200, 120);
    act(() => frames.shift()!(0));
    expect(root.dataset.active).toBe("5");
    root.children[1]!.getBoundingClientRect = () => new DOMRect(0, -10, 200, 120);
    act(() => {
      root.dispatchEvent(new Event("scroll"));
      frames.shift()!(0);
    });
    expect(root.dataset.active).toBe("4,5");
  });
});
