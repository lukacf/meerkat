import React from "react";
import { act, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ConversationMessageEntry } from "@console-core";
import { ChatPane, TRANSCRIPT_WINDOW_TURNS } from "./ChatPane";

const noop = () => {};
function history(agent: string, count: number, repeats = 64) {
  return Array.from({ length: count }, (_, i): ConversationMessageEntry[] => [
    { kind: "message", variant: "plain", id: `q${i}`, identity: { role: "user", id: "user", label: "You" }, text: `Question ${i}` },
    { kind: "message", variant: "rich", id: `a${i}`, identity: { role: "assistant", id: agent, label: agent },
      blocks: [{ type: "markdown", id: `md${i}`, source: `${agent} reply ${i} ` + "body ".repeat(repeats), streaming: false }] },
  ]).flat();
}

function chat(identity: string, entries: ConversationMessageEntry[], props: Partial<React.ComponentProps<typeof ChatPane>> = {}) {
  return <ChatPane identity={identity} agentLabel={identity} agent={null} entries={entries}
    phase={null} draft="" sending={false} staged={[]} onDraftChange={noop} onStagedChange={noop}
    onSend={() => true} {...props} />;
}

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => {
  window.getSelection()?.removeAllRanges();
  vi.useRealTimers();
});

it("paints the newest complete turns first and expands to the normal window without replacing the selected row", () => {
  const count = TRANSCRIPT_WINDOW_TURNS + 2;
  const view = render(chat("A", []));
  act(() => { vi.advanceTimersToNextFrame(); });
  const entries = history("A", count);
  view.rerender(chat("A", entries));
  const indexes = () => Array.from(view.container.querySelectorAll<HTMLElement>("[data-chat-turn-index]"),
    element => Number(element.dataset.chatTurnIndex));
  expect(indexes()).toEqual([count - 4, count - 3, count - 2, count - 1]);
  const last = view.getByTestId(`chat-turn:A:${count - 1}`);
  const text = last.querySelector(".cc-markdown-document p")!;
  act(() => last.focus());
  const selection = window.getSelection()!;
  selection.selectAllChildren(text);
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(indexes()).toEqual(Array.from({ length: TRANSCRIPT_WINDOW_TURNS }, (_, i) => i + 2));
  expect(last).toHaveFocus();
  expect(selection.toString()).toContain(`A reply ${count - 1}`);
  expect(view.getByTestId("chat-reveal-earlier:A")).toBeInTheDocument();
});

it("shows a very long newest turn on its own and keeps its selection as earlier turns mount", () => {
  const view = render(chat("A", history("A", 9, 900)));
  const last = view.getByTestId("chat-turn:A:8");
  expect(view.queryByTestId("chat-turn:A:7")).toBeNull();
  act(() => last.focus());
  const selection = window.getSelection()!;
  selection.selectAllChildren(last.querySelector(".cc-markdown-document p")!);
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  expect(last).toHaveFocus();
  expect(selection.toString()).toContain("A reply 8");
});

it("starts with two complete turns for long replies and retains focus through expansion", () => {
  const view = render(chat("A", history("A", 9, 256)));
  const previous = view.getByTestId("chat-turn:A:7");
  expect(view.queryByTestId("chat-turn:A:6")).toBeNull();
  expect(view.getByTestId("chat-turn:A:8")).toHaveTextContent("A reply 8");
  act(() => previous.focus());
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  expect(previous).toHaveFocus();
});

it("keeps the opening range when a reply grows before the next frame", () => {
  const entries = history("A", 9, 88);
  const view = render(chat("A", entries));
  const first = view.getByTestId("chat-turn:A:6");
  expect(view.queryByTestId("chat-turn:A:5")).toBeNull();
  const selection = window.getSelection()!;
  selection.selectAllChildren(first.querySelector(".cc-markdown-document p")!);
  view.rerender(chat("A", [...entries.slice(0, -1), history("A", 9, 256).at(-1)!]));
  expect(view.getByTestId("chat-turn:A:6")).toBe(first);
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(selection.toString()).toContain("A reply 6");
});

it("initializes completed tool disclosures before the reader can leave the live edge", () => {
  const entries = history("A", 9, 256);
  entries.splice(13, 0, {
    kind: "message", variant: "rich", id: "tools", identity: { role: "assistant", id: "A", label: "A" },
    blocks: ["read1", "read2"].map(toolCallId => ({
      type: "tool-call", toolCallId, name: "read_file", arguments: "{}", status: "success", result: "output",
      completionEvidence: { outcome: "success", source: "session-history", toolCallId },
    })),
  });
  const view = render(chat("A", entries));
  expect(view.queryByTestId("chat-turn:A:5")).toBeNull();
  const details = view.getByText("2 completed tool calls").closest("details");
  expect(details).not.toHaveAttribute("open");
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(view.getByText("2 completed tool calls").closest("details")).toBe(details);
});

it.each([256, 900])("falls back to four turns before paint for a short rendered tail (%i repeats)", repeats => {
  const height = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(500);
  const content = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(1032);
  try {
    const view = render(chat("A", history("A", 9, repeats)));
    expect(view.queryByTestId("chat-turn:A:4")).toBeNull();
    expect(view.getByTestId("chat-turn:A:5")).toBeInTheDocument();
    act(() => { vi.advanceTimersToNextFrame(); });
    expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  } finally {
    height.mockRestore();
    content.mockRestore();
  }
});

it("cancels the previous opening when the identity changes and honors an immediate reveal", () => {
  const view = render(chat("A", history("A", 10)));
  view.rerender(chat("B", history("B", 9)));
  expect(view.queryByTestId("chat-turn:B:0")).toBeNull();
  fireEvent.click(view.getByTestId("chat-reveal-earlier:B"));
  expect(view.getByTestId("chat-turn:B:0")).toHaveTextContent("B reply 0");
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(view.container).not.toHaveTextContent("A reply");
  expect(view.getByTestId("chat-turn:B:8")).toHaveTextContent("B reply 8");
});

it("does not hide mounted turns on append, or defer submitted, unwindowed or actionable history", () => {
  const rows = history("A", 9);
  const view = render(chat("A", rows.slice(0, 6)));
  const first = view.getByTestId("chat-turn:A:0");
  view.rerender(chat("A", rows));
  expect(view.getByTestId("chat-turn:A:0")).toBe(first);
  view.rerender(chat("B", history("B", 9), { submittedRowId: "q0" }));
  expect(view.getByTestId("chat-turn:B:0")).toBeInTheDocument();
  view.rerender(chat("C", history("C", 9), { windowed: false }));
  expect(view.getByTestId("chat-turn:C:0")).toBeInTheDocument();
  view.rerender(chat("D", history("D", 9), {
    approvalSnapshot: { scopeKey: "scope", status: "ready", decisions: {}, readOnly: false, requests: [{
      pendingId: "pending", actionId: "action", action: "approve", status: "pending", actions: ["approve"],
      escalation: "unknown", origin: { identity: "D", interactionId: "interaction" }, raw: {},
    }] },
  }));
  expect(view.getByTestId("chat-turn:D:0")).toBeInTheDocument();
});

it("fills a tall viewport without briefly showing a short tail or a reveal button", () => {
  const height = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(1200);
  const content = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(1210);
  try {
    const view = render(chat("A", history("A", 12)));
    expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
    expect(view.queryByTestId("chat-reveal-earlier:A")).toBeNull();
  } finally {
    height.mockRestore();
    content.mockRestore();
  }
});

it("keeps a long tool result keyboard accessible before layout and rechecks shorter replacements", () => {
  const transcript = (result: string) => chat("A", [{
    kind: "message", variant: "rich", id: "output", identity: { role: "assistant", id: "A", label: "A" },
    blocks: [{ type: "tool-call", name: "read", toolCallId: "call", status: "error", arguments: '{"path":"file"}', result }],
  }]);
  const lines = "error details\n".repeat(32) + "last line";
  const view = render(transcript(lines));
  const [input, output] = view.container.querySelectorAll<HTMLPreElement>(".cc-tool-call__pre");
  expect(input).not.toHaveAttribute("data-clipped-lines");
  expect(output).toHaveAttribute("data-clipped-lines");
  expect(output).toHaveAttribute("tabindex", "0");
  expect(output.textContent).toBe(lines);

  const visibility = (skipped: boolean) => output.dispatchEvent(
    Object.assign(new Event("contentvisibilityautostatechange"), { skipped }),
  );
  visibility(true);
  expect(output).toHaveAttribute("data-clipped-lines");
  visibility(false);
  expect(output).not.toHaveAttribute("data-clipped-lines");
  expect(output.textContent).toBe(lines);
  const observe = vi.spyOn(ResizeObserver.prototype, "observe");
  view.rerender(transcript("x".repeat(4096)));
  expect(output).not.toHaveAttribute("data-clipped-lines");
  expect(output.textContent).toBe("x".repeat(4096));
  expect(observe).toHaveBeenCalledWith(output);
  view.rerender(transcript(lines.repeat(1024)));
  expect(output).not.toHaveAttribute("data-clipped-lines");
});

it("reserves reply space only on the last turn with an accepted prompt", () => {
  const rows = history("A", 3);
  const accepted = { submittedRowId: "q1" };
  const view = render(chat("A", rows.slice(0, 3)));
  const marked = () => Array.from(view.container.querySelectorAll("[data-submitted]"));
  expect(marked()).toEqual([]);
  view.rerender(chat("A", rows.slice(0, 3), { submittedRowId: "pending" }));
  expect(marked()).toEqual([]);
  view.rerender(chat("A", rows.slice(0, 3), accepted));
  const submitted = view.getByTestId("chat-turn:A:1");
  expect(marked()).toEqual([submitted]);
  view.rerender(chat("A", rows.slice(0, 4), accepted));
  expect(marked()).toEqual([submitted]);
  view.rerender(chat("A", rows, accepted));
  expect(marked()).toEqual([]);
  view.rerender(chat("A", rows, { submittedRowId: "q2" }));
  expect(marked()).toEqual([view.getByTestId("chat-turn:A:2")]);
});
