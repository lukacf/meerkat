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
  vi.unstubAllGlobals();
});

it("keeps the live reply mounted when its prompt arrives with history", () => {
  const entries = history("A", 18, 900);
  const answer = entries.at(-1)!;
  const view = render(chat("A", [answer], { isLoadingHistory: true }));
  const live = view.getByTestId("chat-turn:A:0");
  const text = live.querySelector(".cc-markdown-document p")!;
  act(() => live.focus());
  const selection = window.getSelection()!;
  selection.selectAllChildren(text);
  view.rerender(chat("A", entries));
  expect(view.getByTestId("chat-turn:A:17")).toBe(live);
  expect(live.dataset.conversationTurnId).toBe("turn-q17");
  expect(live).toHaveTextContent("Question 17");
  expect(live).toHaveFocus();
  act(() => { vi.advanceTimersToNextFrame(); });
  view.rerender(chat("A", history("A", 19, 900)));
  expect(view.getByTestId("chat-turn:A:17")).toBe(live);
  expect(live.querySelector(".cc-markdown-document p")).toBe(text);
  expect(selection.toString()).toContain("A reply 17");
});

// Only deliver an unchanged size when observation starts again, like a
// browser attaching the prompt without changing the answer's total height.
function attachPrompt(pin?: "focus" | "selection" | "jump") {
  let measure!: () => void;
  vi.stubGlobal("ResizeObserver", class {
    private turns = new Set<Element>();
    private pending = new Set<Element>();
    constructor(private deliver: (entries: { target: Element; borderBoxSize: { blockSize: number }[] }[]) => void) {}
    observe(target: Element) {
      if (!target.hasAttribute("data-conversation-turn-id") || this.turns.has(target)) return;
      this.turns.add(target);
      this.pending.add(target);
      measure = () => {
        const entries = Array.from(this.pending, target => ({
          target, borderBoxSize: [{ blockSize: target.getAttribute("data-chat-turn-index") === "0" ? 3000 : 100 }],
        }));
        this.pending.clear();
        if (entries.length) this.deliver(entries);
      };
    }
    unobserve(target: Element) { this.turns.delete(target); this.pending.delete(target); }
    disconnect() { this.turns.clear(); this.pending.clear(); }
  });
  const entries = history("A", 40);
  const view = render(chat("A", [entries[1]], { isLoadingHistory: true }));
  const live = view.getByTestId("chat-turn:A:0");
  const body = live.parentElement!;
  body.style.padding = "0";
  Object.defineProperties(body, { clientWidth: { value: 500 }, clientHeight: { value: 500 } });
  act(measure);
  if (pin === "focus") act(() => live.focus());
  if (pin === "selection") {
    window.getSelection()!.selectAllChildren(live.querySelector(".cc-markdown-document p")!);
    fireEvent(document, new Event("selectionchange"));
  }
  if (pin === "jump") fireEvent(live, new Event("beforematch"));
  view.rerender(chat("A", entries.slice(0, 2)));
  expect(view.getByTestId("chat-turn:A:0")).toBe(live);
  expect(live.dataset.conversationTurnId).toBe("turn-q0");
  act(measure);
  view.rerender(chat("A", entries));
  act(measure);
  const scroll = (top: number) => {
    body.scrollTop = top;
    fireEvent.scroll(body);
    act(() => { vi.advanceTimersToNextFrame(); });
  };
  return { view, live, scroll };
}

it("includes the renamed opening turn's height when scrolling through later replies", () => {
  const { view, scroll } = attachPrompt();
  scroll(3600);
  // The first 3000px belong to turn 0, then turns 1–6 occupy the next 600px.
  for (let i = 7; i <= 11; i++) expect(view.getByTestId(`chat-turn:A:${i}`)).toBeVisible();
  scroll(6400);
  expect(view.queryByTestId("chat-turn:A:0")).toBeNull();
});

it.each(["focus", "selection", "jump"] as const)("keeps the opening %s pinned under the prompt ID", pin => {
  const { live, scroll } = attachPrompt(pin);
  scroll(6400);
  expect(live).toBeVisible();
  if (pin === "focus") expect(live).toHaveFocus();
  if (pin === "selection") expect(window.getSelection()!.toString()).toContain("A reply 0");
});

it.each(["identity", "conversation", "row", "authority", "pane"])("does not transfer a live answer across a changed %s", change => {
  const entries = history("A", 3);
  const viewportKey = { authority: "one", identity: "A", conversation: "one", pane: "here" };
  const view = render(chat("A", entries.slice(-1), { conversationId: "one", viewportKey }));
  const live = view.getByTestId("chat-turn:A:0");
  const identity = change === "identity" ? "B" : "A";
  const updated = history(identity, 3);
  if (change === "row") updated[5] = { ...updated[5], renderKey: "other" };
  view.rerender(chat(identity, updated, {
    conversationId: change === "conversation" ? "two" : "one",
    viewportKey: change === "authority" || change === "pane" ? { ...viewportKey, [change]: "two" } : viewportKey,
  }));
  expect(view.getByTestId(`chat-turn:${identity}:2`)).not.toBe(live);
  expect(live.isConnected).toBe(false);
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

it.each([900, 256])("keeps the PageUp destination visible across a staged opening (%i repeats)", repeats => {
  const rows = history("A", 9, repeats);
  const reply = rows.at(-1)!;
  if (reply.variant === "rich" && reply.blocks[0].type === "markdown") reply.blocks[0].streaming = true;
  const view = render(chat("A", [], { isLoadingHistory: true }));
  const body = view.container.querySelector<HTMLElement>(".conv__body")!;
  const mounted = () => Array.from(body.querySelectorAll("[data-conversation-row-id]"));
  Object.defineProperties(body, {
    clientHeight: { value: 300 },
    scrollHeight: { get: () => mounted().length * 400 },
  });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const index = mounted().indexOf(this);
    return index < 0 ? new DOMRect() : new DOMRect(0, index * 400 - body.scrollTop, 600, 400);
  });
  view.rerender(chat("A", rows));
  // Read the answer in the first mounted turn. Its predecessor is still hidden.
  const turn = body.querySelector<HTMLElement>("[data-chat-turn-index]")!;
  const start = Number(turn.dataset.chatTurnIndex);
  expect(start).toBeGreaterThan(0);
  act(() => turn.focus());
  fireEvent.scroll(body, { target: { scrollTop: 400 } });
  fireEvent.keyDown(turn, { key: "PageUp" });
  act(() => { vi.advanceTimersToNextFrame(); });
  const destination = view.getByTestId(`chat-turn:A:${start - 1}`);
  expect(destination).toHaveFocus();
  const row = destination.querySelector("[data-conversation-row-id]")!.getBoundingClientRect();
  expect(row.bottom).toBeGreaterThan(0);
  expect(row.top).toBeLessThan(body.clientHeight);
});

function savedHistory(agent: string): ConversationMessageEntry[] {
  return history(agent, 100, 1).map((entry): ConversationMessageEntry => {
    if (entry.variant !== "plain") return entry;
    return {
      kind: "message", variant: "rich", id: entry.id, identity: entry.identity,
      blocks: [{ type: "markdown", id: entry.id, source: entry.text, streaming: false }],
    };
  });
}

it("keeps the whole window when prompts are plain entries without saved Markdown blocks", () => {
  const viewportKey = { authority: "one", identity: "A", conversation: "one", pane: "here" };
  const view = render(chat("A", history("A", 100, 1), { viewportKey, windowed: true }));
  expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
});

it("opens the newest four short turns on a long saved page and preserves focus and selection through expansion", () => {
  const viewportKey = { authority: "one", identity: "A", conversation: "one", pane: "here" };
  const view = render(chat("A", savedHistory("A"), { viewportKey, windowed: true }));
  expect(view.queryByTestId("chat-turn:A:95")).toBeNull();
  const first = view.getByTestId("chat-turn:A:96");
  const text = first.querySelector(".msg--agent .cc-markdown-document p")!;
  act(() => first.focus());
  const selection = window.getSelection()!;
  selection.selectAllChildren(text);
  expect(selection.toString()).toContain("A reply 96");
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  expect(view.getByTestId("chat-turn:A:96")).toBe(first);
  expect(first).toHaveFocus();
  expect(selection.toString()).toContain("A reply 96");
});

it("expands a short saved page immediately when four turns leave too little scroll room", () => {
  const viewportKey = { authority: "one", identity: "A", conversation: "one", pane: "here" };
  const height = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(600);
  const content = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(620);
  try {
    const view = render(chat("A", savedHistory("A"), { viewportKey, windowed: true }));
    expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  } finally {
    height.mockRestore();
    content.mockRestore();
  }
});

it("keeps short submitted and unscoped turns available immediately", () => {
  const view = render(chat("A", savedHistory("A"), { windowed: true }));
  expect(view.getByTestId("chat-turn:A:0")).toBeInTheDocument();
  const viewportKey = { authority: "one", identity: "B", conversation: "one", pane: "here" };
  view.rerender(chat("B", savedHistory("B"), { viewportKey, windowed: true, submittedRowId: "q0" }));
  expect(view.getByTestId("chat-turn:B:0")).toBeInTheDocument();
});

it("cancels deferred frames when switching saved chats twice before paint", () => {
  // Match ConsoleApp's pane remounts. All three pages reuse q0…q99 and a0…a99.
  const page = (identity: string, label: string) => {
    const viewportKey = { authority: "one", identity, conversation: identity, pane: "here" };
    const entries = savedHistory(label);
    for (const row of entries) {
      if (row.identity.role === "assistant") row.identity = { role: "assistant", id: identity, label: identity };
    }
    return React.cloneElement(chat(identity, entries, { viewportKey, windowed: true }), { key: `one:here:${identity}` });
  };
  const request = vi.spyOn(window, "requestAnimationFrame");
  const cancel = vi.spyOn(window, "cancelAnimationFrame");
  try {
    const view = render(page("A", "Old"));
    const replies = () => Array.from(view.container.querySelectorAll(".msg--agent .cc-markdown-document p"),
      node => node.textContent?.trim());
    const tail = (label: string) => [96, 97, 98, 99].map(i => `${label} reply ${i} body`);
    expect(replies()).toEqual(tail("Old"));
    const switchTo = (identity: string, label: string) => {
      const pending = request.mock.results.map(result => result.value);
      expect(pending.length).toBeGreaterThan(0);
      request.mockClear();
      cancel.mockClear();
      view.rerender(page(identity, label));
      for (const handle of pending) expect(cancel).toHaveBeenCalledWith(handle);
      expect(replies()).toEqual(tail(label));
    };
    switchTo("B", "Other");
    switchTo("A", "Fresh");
    act(() => { vi.advanceTimersToNextFrame(); });
    expect(replies()).toEqual(Array.from({ length: 100 }, (_, i) => `Fresh reply ${i} body`));
  } finally {
    request.mockRestore();
    cancel.mockRestore();
  }
});
