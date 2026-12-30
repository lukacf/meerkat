import React from "react";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ConsoleAgent } from "../types";
import { ChatPane } from "./ChatPane";

// The composer's text input is as tall as its draft, from two lines to ten.
// The height comes from a measure of the draft: a hidden copy of it, whose
// height a resize observer reports. jsdom lays nothing out, so these rows
// stand in for the browser: they report a height for the copy and read what
// the composer does with it. What a browser lays out is checked there
// (`typing-lag-browser.cjs --composer-rows`).

const LINE = 20;

interface Observed {
  callback: (entries: Array<{ contentRect: { height: number } }>) => void;
  targets: Element[];
  disconnected: boolean;
}
let observed: Observed[] = [];
let frames: Array<() => void> = [];

class ReportedResizeObserver {
  private readonly record: Observed;
  constructor(callback: Observed["callback"]) {
    this.record = { callback, targets: [], disconnected: false };
    observed.push(this.record);
  }
  observe(target: Element): void { this.record.targets.push(target); }
  unobserve(): void {}
  disconnect(): void { this.record.disconnected = true; }
}

beforeEach(() => {
  observed = [];
  frames = [];
  vi.stubGlobal("ResizeObserver", ReportedResizeObserver);
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => { frames.push(callback); return frames.length; });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => { frames[id - 1] = () => {}; });
  const computed = window.getComputedStyle.bind(window);
  vi.spyOn(window, "getComputedStyle").mockImplementation((element, pseudo) => {
    const style = computed(element, pseudo);
    if (!(element as Element).classList.contains("composer__measure")) return style;
    return new Proxy(style, { get: (target, key) => (key === "lineHeight" ? `${LINE}px` : Reflect.get(target, key)) });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const agent: ConsoleAgent = {
  agent_id: "support/reviewer",
  member_id: "support/reviewer",
  identity: "support/reviewer",
  label: "Support reviewer",
  kind: "mob_agent",
  role: "analyst",
  mob_id: "support",
};
const noop = () => {};

function chat(draft = "", onSend: () => boolean | Promise<boolean> = () => true) {
  const view = render(
    <ChatPane
      agent={agent}
      agentLabel="Support reviewer"
      identity="support/reviewer"
      entries={[]}
      phase={null}
      draft={draft}
      sending={false}
      staged={[]}
      onDraftChange={noop}
      onStagedChange={noop}
      onSend={onSend}
    />,
  );
  const composer = view.container.querySelector(".composer") as HTMLElement;
  const input = view.container.querySelector(".composer__input") as HTMLElement;
  const measure = view.container.querySelector(".composer__measure") as HTMLElement;
  const textarea = view.getByTestId("chat-composer:support/reviewer") as HTMLTextAreaElement;
  const observer = observed.find((record) => record.targets.includes(measure));
  if (!observer) throw new Error("the composer observes its measure");
  /** The browser reports the measure's height for a draft of `lines` lines. */
  const measured = (lines: number) => act(() => observer.callback([{ contentRect: { height: lines * LINE } }]));
  const nextFrame = () => act(() => { const due = frames; frames = []; due.forEach((callback) => callback()); });
  const rows = () => input.style.getPropertyValue("--composer-rows");
  const owed = () => composer.style.getPropertyValue("--composer-rows-owed");
  return { view, composer, input, measure, textarea, observer, measured, nextFrame, rows, owed };
}

describe("the chat composer's height", () => {
  it("is the stylesheet's two lines until the draft is measured", () => {
    const { rows, textarea } = chat();
    expect(rows()).toBe("");
    expect(textarea.rows).toBe(2);
  });

  it("follows the measured draft from two lines to ten, and down again", () => {
    const { measured, rows } = chat();
    const seen: string[] = [];
    for (const lines of [1, 2, 3, 7, 10, 11, 40, 10, 4, 1]) {
      measured(lines);
      seen.push(`${lines}:${rows() || "2"}`);
    }
    expect(seen).toEqual(["1:2", "2:2", "3:3", "7:7", "10:10", "11:10", "40:10", "10:10", "4:4", "1:2"]);
  });

  it("gives the measure the draft as it is typed, pasted and cleared by a send", async () => {
    const { textarea, measure } = chat("a saved draft\nof two lines");
    expect(measure.getAttribute("data-value")).toBe("a saved draft\nof two lines");
    const seven = "1\n2\n3\n4\n5\n6\n7";
    fireEvent.change(textarea, { target: { value: seven } });
    expect(measure.getAttribute("data-value")).toBe(seven);
    // The copy is for its height alone: its text is in no text node.
    expect(measure.textContent).toBe("");
    expect(measure.getAttribute("aria-hidden")).toBe("true");
    await act(async () => { fireEvent.keyDown(textarea, { key: "Enter" }); });
    expect(textarea.value).toBe("");
    expect(measure.getAttribute("data-value")).toBe("");
  });

  it("keeps a new line in the draft on Shift+Enter and sends on Enter", async () => {
    const sent: string[] = [];
    const { textarea } = chat("", (...args: unknown[]) => { sent.push(String(args[1])); return true; });
    fireEvent.change(textarea, { target: { value: "one" } });
    fireEvent.keyDown(textarea, { key: "Enter", shiftKey: true });
    expect(sent).toEqual([]);
    expect(textarea.value).toBe("one");
    await act(async () => { fireEvent.keyDown(textarea, { key: "Enter" }); });
    expect(sent).toEqual(["one"]);
  });

  it("covers the rows it owes the transcript for one frame, growing and shrinking", () => {
    const { measured, nextFrame, rows, owed } = chat();
    measured(7);
    expect([rows(), owed()]).toEqual(["7", "5"]);
    nextFrame();
    expect([rows(), owed()]).toEqual(["7", ""]);
    measured(4);
    expect([rows(), owed()]).toEqual(["4", "-3"]);
    nextFrame();
    expect([rows(), owed()]).toEqual(["4", ""]);
    // Two changes inside one frame are owed together.
    measured(6);
    measured(9);
    expect([rows(), owed()]).toEqual(["9", "5"]);
    nextFrame();
    expect(owed()).toBe("");
    // A measure that changes no row owes nothing and asks for no frame.
    measured(9);
    expect([rows(), owed(), frames.length]).toEqual(["9", "", 0]);
  });

  it("marks a draft that fits, and not one of more than ten lines", () => {
    const { measured, nextFrame, input, rows } = chat();
    // Unmeasured, nothing is marked: the textarea scrolls as a textarea does.
    expect(input.hasAttribute("data-fits")).toBe(false);
    const seen: string[] = [];
    for (const lines of [1, 7, 10, 11, 40, 11, 10, 3]) {
      measured(lines);
      seen.push(`${lines}:${input.hasAttribute("data-fits") ? "fits" : "scrolls"}`);
    }
    expect(seen).toEqual(["1:fits", "7:fits", "10:fits", "11:scrolls", "40:scrolls", "11:scrolls", "10:fits", "3:fits"]);
    // Between ten lines and eleven the input stays ten lines tall: the mark
    // changes where no row does, and it asks for no frame.
    measured(10);
    nextFrame();
    measured(11);
    expect([rows(), input.hasAttribute("data-fits"), frames.length]).toEqual(["10", false, 0]);
    measured(10);
    expect([rows(), input.hasAttribute("data-fits"), frames.length]).toEqual(["10", true, 0]);
    // A measure that says nothing marks nothing.
    measured(0);
    expect(input.hasAttribute("data-fits")).toBe(false);
  });

  it("stops observing, and owes and marks nothing, when the composer goes away", () => {
    const { view, measured, observer, composer, input, owed } = chat();
    measured(5);
    expect(owed()).toBe("3");
    expect(input.hasAttribute("data-fits")).toBe(true);
    view.unmount();
    expect(observer.disconnected).toBe(true);
    expect(composer.style.getPropertyValue("--composer-rows-owed")).toBe("");
    expect(input.hasAttribute("data-fits")).toBe(false);
    // The frame that was asked for does nothing now.
    frames.forEach((callback) => callback());
    expect(composer.style.getPropertyValue("--composer-rows-owed")).toBe("");
  });
});
