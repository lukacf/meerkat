import React from "react";
import { flushSync } from "react-dom";
import { act, fireEvent, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { ConversationMessageEntry } from "@console-core";
import { ChatPane } from "./ChatPane";

// Hold the first reply outside the committed two-turn tail. Leave the
// controller, transcript window, and React transition scheduler intact.
const gate = { blocked: false, attempted: false, pending: new Promise<void>(() => {}) };
vi.mock("react-markdown", () => ({
  default: ({ children }: { children: string }) => {
    if (gate.blocked && children.startsWith("**Answer 0**")) {
      gate.attempted = true;
      throw gate.pending;
    }
    return <p>{children}</p>;
  },
}));

afterEach(() => { vi.useRealTimers(); });

const noop = () => {};
function chat(identity: string, onLoadOlder = vi.fn(), windowed = true) {
  const entries = Array.from({ length: 12 }, (_, i): ConversationMessageEntry[] => [
    { kind: "message", variant: "plain", id: `q${i}`, identity: { role: "user", id: "user", label: "You" }, text: `Question ${i}` },
    { kind: "message", variant: "rich", id: `a${i}`, identity: { role: "assistant", id: identity, label: identity },
      blocks: [{ type: "markdown", id: `md${i}`, source: `**Answer ${i}** ${identity} ` + "body ".repeat(256), streaming: false }] },
  ]).flat();
  return <React.Suspense fallback={null}>
    <ChatPane identity={identity} agentLabel={identity} agent={null} entries={entries} phase={null} draft="" sending={false}
      windowed={windowed} hasOlderHistory onLoadOlder={onLoadOlder}
      staged={[]} onDraftChange={noop} onStagedChange={noop} onSend={() => true} />
  </React.Suspense>;
}

function openTail() {
  vi.useFakeTimers();
  gate.attempted = false;
  gate.blocked = false;
  const onLoadOlder = vi.fn();
  const view = render(chat("A", onLoadOlder));
  const body = view.container.querySelector(".conv__body")!;
  Object.defineProperties(body, { clientHeight: { value: 300 }, scrollHeight: { value: 3000 } });
  return { view, body, onLoadOlder };
}

function suspendExpansion() {
  const result = openTail();
  gate.blocked = true;
  act(() => { result.view.getByTestId("chat-turn:A:10").focus(); });
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(gate.attempted).toBe(true);
  expect(result.body.querySelectorAll("[data-conversation-turn-id]")).toHaveLength(2);
  // Allow the next render to finish without waking the suspended transition.
  // Check the urgent commit inside act, before React retries that transition.
  gate.blocked = false;
  return result;
}

it("reveals a rail target against the committed tail while expansion is suspended", () => {
  const { view } = suspendExpansion();
  act(() => {
    flushSync(() => { fireEvent.click(view.getByTestId("chat-turn-rail:A:6")); });
    expect(view.queryByTestId("chat-turn:A:6")).toBeInTheDocument();
  });
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(view.queryByText(/Earlier position is unavailable/)).toBeNull();
});

it("reveals local turns before requesting history when scrolling to the top during expansion", () => {
  const { view, body, onLoadOlder } = suspendExpansion();
  fireEvent.scroll(body, { target: { scrollTop: 0 } });
  expect(onLoadOlder).not.toHaveBeenCalled();
  expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  fireEvent.scroll(body, { target: { scrollTop: 0 } });
  expect(onLoadOlder).toHaveBeenCalledOnce();
});

it("moves focus to the previous turn on PageUp at the start of the visible tail", () => {
  const { view } = suspendExpansion();
  act(() => {
    flushSync(() => { fireEvent.keyDown(view.getByTestId("chat-turn:A:10"), { key: "PageUp" }); });
    expect(document.activeElement).toHaveAttribute("data-testid", "chat-turn:A:9");
  });
});

it("restores a saved rail target using the returning conversation's tail", () => {
  const { view } = openTail();
  fireEvent.click(view.getByTestId("chat-turn-rail:A:6"));
  view.rerender(chat("B"));
  fireEvent.click(view.getByTestId("chat-turn-rail:B:4"));
  view.rerender(chat("A"));
  expect(view.queryByTestId("chat-turn:A:6")).toBeInTheDocument();
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(view.queryByText(/Earlier position is unavailable/)).toBeNull();
});

it("requests history for the visible conversation while a switch is suspended", () => {
  const { view, body, onLoadOlder } = openTail();
  fireEvent.click(view.getByTestId("chat-reveal-earlier:A"));
  gate.blocked = true;
  // Render B in full so its first reply suspends before the switch commits.
  const loadOther = vi.fn();
  act(() => { React.startTransition(() => view.rerender(chat("B", loadOther, false))); });
  expect(gate.attempted).toBe(true);
  expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  fireEvent.scroll(body, { target: { scrollTop: 0 } });
  expect(loadOther).not.toHaveBeenCalled();
  expect(onLoadOlder).toHaveBeenCalledOnce();
});

it("ignores a suspended saved expansion that wakes after switching chats", async () => {
  vi.useFakeTimers();
  const saved = (identity: string) => {
    const entries = Array.from({ length: 100 }, (_, i): ConversationMessageEntry[] => [
      { kind: "message", variant: "rich", id: `q${i}`, identity: { role: "user", id: "user", label: "You" },
        blocks: [{ type: "markdown", id: `q${i}`, source: `Question ${i}`, streaming: false }] },
      { kind: "message", variant: "rich", id: `a${i}`, identity: { role: "assistant", id: identity, label: identity },
        blocks: [{ type: "markdown", id: `md${i}`, source: `**Answer ${i}** from ${identity} [link](./more)`, streaming: false }] },
    ]).flat();
    return <React.Suspense fallback={null}>
      <ChatPane key={`one:here:${identity}`} identity={identity} agentLabel={identity} agent={null} entries={entries}
        viewportKey={{ authority: "one", identity, conversation: identity, pane: "here" }} windowed
        phase={null} draft="" sending={false} staged={[]} onDraftChange={noop} onStagedChange={noop} onSend={() => true} />
    </React.Suspense>;
  };
  const prior = gate.pending;
  let release!: () => void;
  gate.pending = new Promise<void>(resolve => { release = resolve; });
  gate.attempted = false;
  gate.blocked = true;
  try {
    const view = render(saved("A"));
    const turns = () => view.container.querySelectorAll("[data-chat-turn-index]");
    expect(turns()).toHaveLength(4);
    act(() => { vi.advanceTimersToNextFrame(); });
    expect(gate.attempted).toBe(true);
    expect(turns()).toHaveLength(4);
    expect(view.getByTestId("chat-turn:A:96")).toHaveTextContent("from A");
    view.rerender(saved("B"));
    const newest = view.getByTestId("chat-turn:B:99");
    act(() => newest.focus());
    gate.blocked = false;
    await act(async () => { release(); await gate.pending; });
    expect(turns()).toHaveLength(4);
    expect(view.container).not.toHaveTextContent("from A");
    expect(newest).toHaveFocus();
    act(() => { vi.advanceTimersToNextFrame(); });
    expect(turns()).toHaveLength(100);
    expect(view.getByTestId("chat-turn:B:0")).toHaveTextContent("from B");
    expect(view.container).not.toHaveTextContent("from A");
    expect(newest).toHaveFocus();
  } finally {
    gate.blocked = false;
    gate.pending = prior;
  }
});
