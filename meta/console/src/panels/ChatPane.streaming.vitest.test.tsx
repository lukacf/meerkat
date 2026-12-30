import React from "react";
import { render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import type { ConversationMessageEntry, ConversationRichToolCallBlock } from "@console-core";
import { installRenderCounts, resetRenderCounts, uninstallRenderCounts } from "../lib/render-counts";
import { ChatPane, __chatPaneTest } from "./ChatPane";

const assistant = { id: "agent", label: "Agent", role: "assistant" as const };
const user = { id: "user", label: "You", role: "user" as const };
const noop = () => {};

afterEach(uninstallRenderCounts);

it("changes the work duration only in the turn that owns the active reply", () => {
  const entries = Array.from({ length: 120 }, (_, i): ConversationMessageEntry[] => [
    { kind: "message", variant: "plain", id: "q" + i, identity: user, text: "Question " + i },
    { kind: "message", variant: "plain", id: "a" + i, identity: assistant, text: "Answer " + i,
      runId: "r" + i, runDurationMs: 3000 },
  ]).flat();
  const chat = (phase: "generating" | null, rows = entries) => (
    <ChatPane agent={null} agentLabel="Agent" identity="agent" entries={rows}
      phase={phase} draft="" sending={false} staged={[]} onDraftChange={noop}
      onStagedChange={noop} onSend={() => true} />
  );
  const view = render(chat(null));
  const counts = installRenderCounts();
  view.rerender(chat("generating"));
  expect(view.getByTestId("chat-turn:agent:119")).not.toHaveTextContent("Worked for");
  expect(view.getByTestId("chat-turn:agent:118")).toHaveTextContent("Worked for 3s");
  expect(counts.TranscriptTurn).toBe(1);

  resetRenderCounts();
  const continued = [...entries, { ...entries.at(-1)!, id: "next", text: "Continued", runDurationMs: undefined }];
  view.rerender(chat("generating", continued));
  expect(view.getByTestId("chat-turn:agent:119")).toHaveTextContent("Worked for 3s");
  expect(view.getByTestId("chat-turn:agent:119")).toHaveTextContent("Continued");
  expect(counts.TranscriptTurn).toBe(1);

  // Ending an untimed reply has no duration to reveal.
  resetRenderCounts();
  view.rerender(chat(null, continued));
  expect(view.queryByTestId("chat-typing:agent")).toBeNull();
  expect(counts.TranscriptTurn ?? 0).toBe(0);
});

function tool(id: string, overrides: Partial<ConversationRichToolCallBlock> = {}): ConversationRichToolCallBlock {
  return { type: "tool-call", name: "read", toolCallId: id, status: "success", arguments: "{}", ...overrides };
}

function calls(id: string, blocks: ConversationRichToolCallBlock[], interactionId = "one"): ConversationMessageEntry {
  return { kind: "message", variant: "rich", id, identity: assistant, interactionId, blocks };
}

it("groups a long run of calls without rescanning the accumulated blocks", () => {
  let reads = 0;
  const entries = Array.from({ length: 512 }, (_, i) =>
    calls(String(i), [{ ...tool(String(i)), get name() { reads++; return "read"; } }]));
  const state = __chatPaneTest.extendChatMessages(null, entries);
  expect(state.messages).toHaveLength(1);
  expect(state.messages[0].blocks).toHaveLength(entries.length);
  expect(reads).toBeLessThanOrEqual(entries.length * 4);

  const extended = __chatPaneTest.extendChatMessages(state, [...entries, calls("last", [tool("last")])]);
  expect(extended.messages[0].blocks).toHaveLength(entries.length + 1);
  expect(state.messages[0].blocks).toHaveLength(entries.length);
  expect(__chatPaneTest.buildChatMessages([entries[0]])[0].blocks).toHaveLength(1);
});

it("replays a whole group across edits and trims, including the other rows of its first entry", () => {
  const question: ConversationMessageEntry = {
    id: "question", kind: "message", variant: "plain", identity: user, text: "Please check.",
  };
  const first: ConversationMessageEntry = { ...calls("a", []),
    blocks: [{ type: "paragraph", text: "Checking" }, tool("a")] };
  const entries = [question, first, calls("b", [tool("b")]), calls("c", [tool("c")]), calls("d", [tool("d")])];
  let state = __chatPaneTest.extendChatMessages(null, entries);
  for (const next of [
    [...entries.slice(0, -1), calls("d", [tool("d", { status: "error" })])],
    entries.slice(0, -1),
    entries,
    entries.slice(2),
  ]) {
    state = __chatPaneTest.extendChatMessages(state, next);
    expect(state).toEqual(__chatPaneTest.extendChatMessages(null, next));
  }
});

it("keeps tool groups separate across peer directions, interactions and mixed names", () => {
  const incoming = { peerTarget: "Peer", peerIncoming: true };
  const rows = __chatPaneTest.buildChatMessages([
    calls("a", [tool("a", { peerTarget: "Peer" })]),
    calls("b", [tool("b", incoming)]),
    calls("c", [tool("c", incoming)]),
    calls("d", [tool("d", incoming)], "two"),
    calls("e", [tool("e1"), tool("e2", { name: "write" })], "two"),
    calls("f", [tool("f")], "two"),
  ]);
  expect(rows.map(row => row.id)).toEqual(["a:0-0", "b:0-0+c:0-0", "d:0-0", "e:0-1", "f:0-0"]);
});
