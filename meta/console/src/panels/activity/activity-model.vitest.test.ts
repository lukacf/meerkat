import { describe, expect, it } from "vitest";

import { createAgentDirectory } from "../../../../packages/console-components/src/panel-kit/agents";
import { classifyFrame } from "../../lib/frame-classifier";
import type { ConsoleFrame } from "../../types";
import { forgetOwnSends, rememberOwnCallerScope, rememberOwnSend } from "../../lib/turn-origin";
import { buildActivityEntries, createActivityProjection, createEntrySearch, entrySentence, mergeFrameSources } from "./activity-model";

const NOW = Date.parse("2026-11-01T10:00:00Z");
let serial = 0;
function frame(identity: string, event: string, secondsAgo: number, data: Record<string, unknown> = {}, extra: Partial<ConsoleFrame> = {}): ConsoleFrame {
  serial += 1;
  return { id: `f-${serial}`, event, identity, timestampMs: NOW - secondsAgo * 1000, sourceKind: "console_event", data, ...extra };
}
const directory = createAgentDirectory([
  { id: "intake", label: "Intake", aliases: ["peer-intake"] },
  { id: "billing", label: "Billing", aliases: ["peer-billing"] },
]);
const nameOf = (key: string) => directory.lookup(key)?.label ?? key;

describe("the activity entries", () => {
  it("keep one entry for a frame and its saved history copy, showing the live copy", () => {
    const live = frame("billing", "user_input", 30, { content: "Refund order 77310.", origin: "console:pane-1", origin_kind: "operator" }, { interactionId: "turn-1", sourceKind: "send" });
    const saved = frame("billing", "user_input", 29, { content: "Refund order 77310." }, { interactionId: "turn-1", sourceKind: "session_history" });
    const entries = buildActivityEntries([saved, live], { directory });
    expect(entries.length).toBe(1);
    expect(entries[0].frames.length).toBe(2);
    expect(entries[0].frame).toBe(live);
    expect(entrySentence(entries[0], nameOf)).toBe("An operator asked Billing");
    expect(entries[0].atMs).toBe(live.timestampMs);
  });

  it("keep one entry for a message: the sender's call and the recipient's notice, joined by the envelope", () => {
    const call = frame("intake", "tool_call_requested", 20, {
      name: "send_message", id: "call-1", args: { peer_id: "peer-billing", body: "Ticket 88101 for Billing." },
    }, { interactionId: "turn-intake" });
    const receipt = frame("intake", "tool_result_received", 19, {
      name: "send_message", id: "call-1",
      result: JSON.stringify({ kind: "peer_message", receipt: { envelope_id: "env-1" }, status: "sent" }),
    }, { interactionId: "turn-intake" });
    const notice = frame("billing", "system_notice", 18, {
      blocks: [{
        type: "comms", kind: "message", direction: "incoming", delivery_id: "env-1",
        peer: { id: "peer-intake", display_name: "team/coordinator/intake" },
        content: [{ type: "text", text: "Peer message from team/coordinator/intake:\nTicket 88101 for Billing." }],
      }],
    }, { sourceKind: "session_history" });
    const entries = buildActivityEntries([notice, receipt, call], { directory }).filter((entry) => entry.family === "message");
    expect(entries.length).toBe(1);
    const [message] = entries;
    expect(message.frame).toBe(call);
    expect(message.actor).toBe("intake");
    expect(message.target).toBe("billing");
    expect(message.frames.length).toBe(2);

    // Reconcile both ends before and after the late receipt. Dropping
    // either end must also remove the resolved envelope or recipient.
    const project = createActivityProjection({ directory });
    for (const [live, history] of [
      [[call], []], [[call], [notice]], [[receipt, call], [notice]],
      [[receipt, call], []], [[call], [notice]], [[], [notice]],
    ]) {
      expect(project(live, history)).toEqual(buildActivityEntries(mergeFrameSources(live, history), { directory }));
    }
    expect(entrySentence(message, nameOf)).toBe("Intake messaged Billing");
  });

  it("join a message's ends by sender and words when no receipt is loaded", () => {
    const call = frame("intake", "tool_call_requested", 20, {
      name: "send_message", id: "call-2", args: { peer_id: "unknown-peer", body: "Ticket 88102: refund request." },
    }, { interactionId: "turn-intake" });
    const notice = frame("billing", "system_notice", 19, {
      blocks: [{
        type: "comms", kind: "message", direction: "incoming", delivery_id: "env-2",
        peer: { id: "peer-intake", display_name: "team/coordinator/intake" },
        content: [{ type: "text", text: "Peer message from team/coordinator/intake:\nTicket 88102: refund request." }],
      }],
    });
    const entries = buildActivityEntries([call, notice], { directory }).filter((entry) => entry.family === "message");
    expect(entries.length).toBe(1);
    // The call could only say "a peer"; the notice names the recipient.
    expect(entrySentence(entries[0], nameOf)).toBe("Intake messaged Billing");
  });

  it("leave plumbing frames out unless asked, and key every row uniquely", () => {
    const frames = [
      frame("billing", "text_delta", 5, { delta: "Hi" }),
      frame("billing", "run_started", 6, { run_id: "run-1" }, { runId: "run-1", interactionId: "turn-1" }),
      frame("billing", "interaction_complete", 4, { result: "Done." }, { runId: "run-1", interactionId: "turn-1" }),
    ];
    expect(buildActivityEntries(frames).map((entry) => entry.frame.event)).toEqual(["interaction_complete"]);
    const all = buildActivityEntries(frames, { includeInternal: true });
    expect(all.length).toBe(3);
    expect(new Set(all.map((entry) => entry.rowKey)).size).toBe(3);
    expect(new Set(all.map((entry) => entry.key)).size).toBe(3);
  });

  it("merge frame sources once, keeping a frame's newest version", () => {
    const first = frame("billing", "user_input", 10, { content: "Hi" }, { frameVersion: 1 });
    const newer = { ...first, frameVersion: 2 };
    const other = frame("intake", "user_input", 9, { content: "Hello" });
    const merged = mergeFrameSources([first, other], [newer, other]);
    expect(merged.length).toBe(2);
    expect(merged.find((candidate) => candidate.id === first.id)?.frameVersion).toBe(2);
  });
});

describe("refused sends", () => {
  it("mark a send whose result refused it, so it draws no connector", () => {
    const call = frame("intake", "tool_call_requested", 20, { name: "send_message", id: "call-r", args: { to: "billing", body: "Ticket 9" } }, { interactionId: "t-r" });
    const result = frame("intake", "tool_result_received", 19, {
      name: "send_message", id: "call-r", is_error: true,
      result: JSON.stringify({ error: "access_denied", message: "Tool 'send_message' is not allowed by policy" }),
    }, { interactionId: "t-r" });
    const entries = buildActivityEntries([call, result], { directory });
    const message = entries.find((entry) => entry.family === "message");
    expect(message?.refused).toBe(true);
    const failure = entries.find((entry) => entry.severity === "warn");
    expect(failure?.title).toMatch(/failed/i);
  });
});

describe("live activity projection", () => {
  it("reuses unchanged events and search text while a live copy replaces its history row", () => {
    const saved = frame("billing", "user_input", 30, { content: "Refund" }, { interactionId: "refund", sourceKind: "session_history" });
    const first = frame("intake", "user_input", 50, { content: "Verify" }, { interactionId: "verify" });
    const live = frame("billing", "user_input", 31, { content: "Refund in full" }, { interactionId: "refund" });
    const project = createActivityProjection({ directory });
    const before = project([], [saved, first]);
    let reads = 0;
    const search = createEntrySearch(nameOf, () => { reads++; return "detail"; });
    expect(search(before[1], "detail")).toBe(true);
    const after = project([live], [saved, first, live]);
    expect(after).toEqual(buildActivityEntries([live, saved, first], { directory }));
    expect(after[0].frame).toBe(live);
    expect(after[1]).toBe(before[1]);
    expect(search(after[1], "detail")).toBe(true);
    expect(reads).toBe(1);
    expect(before[0].frames).toEqual([saved]);
    const fresh = frame("intake", "user_input", 3, { content: "New" });
    expect(project([fresh, live], [saved, fresh, first, live])[1]).toBe(after[0]);
  });

  it("reuses the ledger's saved answer without rereading its text on first open", () => {
    let reads = 0;
    const reply = frame("billing", "interaction_complete", 1, {
      get result() { reads++; return "Checked the invoice."; },
    });
    const prepared = classifyFrame(reply);
    reads = 0;
    const [row] = createActivityProjection({ directory })([], [reply]);
    expect(reads).toBe(0);
    expect(row.classified).toBe(prepared);
    expect(row.snippet).toBe("Checked the invoice.");
  });

  it("keeps directory-specific names on failures and peer sends after ledger ingestion", () => {
    const names = createAgentDirectory([
      { id: "intake", label: "Accounts" },
      { id: "billing", label: "Billing", aliases: ["other"] },
    ]);
    const send = frame("intake", "tool_call_requested", 3, {
      name: "send_message", id: "call", args: { peer_id: "other", body: "Check" },
    });
    const failed = frame("intake", "tool_execution_completed", 2, {
      name: "send_message", id: "call", is_error: true, result: "Refused",
    });
    const problem = frame("intake", "tool_result_received", 1, {
      name: "lookup", id: "lookup", is_error: true, result: "Offline",
    });
    const history = [send, failed, problem];
    for (const item of history) classifyFrame(item);
    const rows = createActivityProjection({ directory: names })([], history);
    const message = rows.find(row => row.family === "message");
    expect(message?.target).toBe("billing");
    expect(message?.refused).toBe(true);
    for (const item of [failed, problem]) {
      const row = rows.find(entry => entry.frame === item)!;
      expect(entrySentence(row, () => "Accounts")).toMatch(/^Accounts' /);
    }
  });

  it("indexes only new history between agents and still resolves a later revision", () => {
    let reads = 0;
    const first = frame("intake", "member_ready", 10);
    const last = frame("billing", "member_ready", 20);
    const tracked = { ...first, get id() { reads++; return first.id; } };
    const project = createActivityProjection({ directory });
    const before = project([], [tracked, last]);
    const page = Array.from({ length: 1_000 }, (_, i) => frame("support", "member_ready", i));
    const history = [tracked, ...page, last];
    reads = 0;
    const after = project([], history);
    expect(reads).toBe(0);
    expect(after).toEqual(buildActivityEntries(history, { directory }));
    expect(before.map(entry => entry.frame)).toEqual([tracked, last]);

    const revised = { ...first, frameVersion: 2, timestampMs: NOW + 1 };
    const next = [...history, ...page.slice(0, 200), revised];
    expect(project([], next)).toEqual(buildActivityEntries(mergeFrameSources(next), { directory }));
    expect(after.find(entry => entry.frame.id === first.id)?.frame).toBe(tracked);
  });

  it("resolves a large page with a late receipt without reindexing unrelated frames", () => {
    let reads = 0;
    const marker = frame("intake", "member_ready", 30);
    const tracked = { ...marker, get id() { reads++; return marker.id; } };
    const call = frame("intake", "tool_call_requested", 20, {
      name: "send_message", id: "call", args: { peer_id: "peer-billing", body: "Ticket" },
    });
    const receipt = frame("intake", "tool_result_received", 18, {
      name: "send_message", id: "call", result: JSON.stringify({ receipt: { envelope_id: "env" } }),
    });
    const notice = frame("billing", "system_notice", 17, {
      blocks: [{ type: "comms", kind: "message", direction: "incoming", delivery_id: "env",
        peer: { id: "peer-intake" }, content: [{ type: "text", text: "Different words" }] }],
    });
    const project = createActivityProjection({ directory });
    const before = project([], [tracked, call, notice]);
    const extra = Array.from({ length: 999 }, (_, i) => frame("support", "member_ready", i));
    const history = [tracked, ...extra, receipt, call, notice];
    reads = 0;
    const after = project([], history);
    expect(reads).toBe(0);
    expect(after).toEqual(buildActivityEntries(history, { directory }));
    expect(after.find(row => row.family === "message")?.frames).toEqual([call, notice]);
    expect(before).toEqual(buildActivityEntries([tracked, call, notice], { directory }));
    const refusal = { ...receipt, frameVersion: 2, data: { name: "send_message", id: "call", is_error: true } };
    const revised = [...history, refusal];
    expect(project([], revised)).toEqual(buildActivityEntries(mergeFrameSources(revised), { directory }));
  });

  it("keeps current copies when a large history page has only hidden receipts", () => {
    const saved = frame("billing", "user_input", 30, { content: "First" }, { interactionId: "i" });
    const live = frame("billing", "user_input", 29, { content: "Updated" }, { interactionId: "i" });
    const hidden = Array.from({ length: 200 }, (_, i) => frame("intake", "tool_result_received", i,
      { name: "send_message", id: "unmatched-" + i, result: "OK" }));
    const project = createActivityProjection({ directory });
    project([], [saved]);
    const history = [saved, ...hidden];
    expect(project([], history)).toEqual(buildActivityEntries(history, { directory }));
    project([live], history);
    const more = hidden.map(item => ({ ...item, id: item.id + "-next" }));
    expect(project([live], [...more, ...history])).toEqual(buildActivityEntries([live, ...more, ...history], { directory }));
  });

  it("keeps prepared rows across history switches and releases departed rows on clear", () => {
    const project = createActivityProjection({ directory });
    const live = frame("intake", "member_ready", 1);
    const saved = frame("billing", "user_input", 2, { content: "Check" });
    const other = frame("support", "user_input", 3, { content: "Other" });
    const before = project([live], [saved]);
    const switched = project([live], [other]);
    expect(switched[0]).toBe(before[0]);
    expect(switched).toEqual(buildActivityEntries([live, other], { directory }));
    const back = project([live], [saved]);
    expect(back).toEqual(before);
    expect(back[1]).toBe(before[1]);
    expect(project([live])[0]).toBe(before[0]);
    const restored = project([live], [saved]);
    expect(restored[0]).toBe(before[0]);
    expect(restored[1] === back[1]).toBe(false);
    expect(restored).toEqual(before);
  });

  it("reuses frame keys during repeated message merges without losing newer versions", () => {
    let reads = 0;
    const first = frame("intake", "tool_call_requested", 20, {
      name: "send_message", id: "call", args: { peer_id: "peer-billing", body: "Ticket" },
    });
    const tracked = { ...first, get id() { reads++; return first.id; } };
    const receipt = frame("intake", "tool_result_received", 18, {
      name: "send_message", id: "call", result: JSON.stringify({ receipt: { envelope_id: "env" } }),
    });
    const project = createActivityProjection({ directory });
    project([], [tracked]);
    const sent = project([], [tracked, receipt]);
    const revised = { ...first, frameVersion: 2, timestampMs: NOW - 30_000 };
    reads = 0;
    const after = project([], [tracked, receipt, revised]);
    expect(reads).toBe(0);
    expect(after).toEqual(buildActivityEntries([revised, receipt], { directory }));
    expect(sent.find(entry => entry.family === "message")?.frame).toBe(tracked);
  });

  it("reconciles trimmed, reordered and revised sources with visibility applied after version selection", () => {
    const a = frame("billing", "user_input", 2, { content: "Original" }, { interactionId: "i" });
    const b = frame("billing", "user_input", 2, { content: "Copy" }, { interactionId: "i" });
    const revised = { ...a, frameVersion: 1, data: { content: "Revised" } };
    const hidden = { ...a, frameVersion: 2 };
    const internal = frame("billing", "text_delta", 2, { delta: "Hi" });
    const visible = (item: ConsoleFrame) => item !== hidden;
    for (const includeInternal of [true, false]) {
      const options = { directory, includeInternal };
      const project = createActivityProjection(options, visible);
      for (const [live, history] of [
        [[], [b, a]], [[], [a, b]], [[b], [a, b]], [[a, b], [revised]],
        [[internal, a, b], [revised]], [[internal, a], [hidden]], [[], [a]], [[], []],
      ]) {
        const expected = buildActivityEntries(mergeFrameSources(live, history).filter(visible), options);
        expect(project(live, history)).toEqual(expected);
      }
    }
  });

  it("reconciles an interaction with repeated live copies while the oldest frames leave the buffer", () => {
    const original = frame("billing", "user_input", 30, { content: "Refund" }, { interactionId: "i" });
    const displaced = frame("intake", "user_input", 14, { content: "Verify" }, { interactionId: "v" });
    const first = frame("billing", "user_input", 11, { content: "First" }, { interactionId: "i" });
    const second = frame("billing", "user_input", 10, { content: "Second" }, { interactionId: "i" });
    const other = frame("intake", "user_input", 7, { content: "Another" }, { interactionId: "z" });
    const project = createActivityProjection({ directory });
    const old = project([original, displaced], [original, displaced]);
    const once = project([first, original], [original, displaced, first]);
    expect(once[0]).toBe(old[0]);
    const history = [original, displaced, first, second];
    const twice = project([second, first, original], history);
    expect(twice[1].frame).toBe(second);
    expect(twice[1].frames).toEqual([original, first, second]);
    expect(once[1].frames).toEqual([original, first]);
    // The displaced frame participates in a tie, so its changed position
    // in the merge must be respected. It can later leave both sources.
    for (const [live, saved] of [
      [[other, second, first], history],
      [[other, second], history.slice(1)],
      [[other], [displaced]],
    ]) {
      expect(project(live, saved)).toEqual(buildActivityEntries(mergeFrameSources(live, saved), { directory }));
    }
  });

  it("relabels loaded inputs only when the caller or remembered sends change", () => {
    const project = createActivityProjection({ directory });
    let reads = 0;
    const question = frame("billing", "user_input", 4, {
      get origin_kind() { reads++; return "operator"; },
      content: "Refund", sender: { kind: "operator", caller_scope: "caller" },
    });
    try {
      expect(entrySentence(project([question])[0], nameOf)).toBe("An operator asked Billing");
      const initial = reads;
      const ready = frame("billing", "member_ready", 2);
      project([ready, question]);
      expect(reads).toBe(initial);
      rememberOwnCallerScope("caller");
      expect(entrySentence(project([ready, question])[1], nameOf)).toBe("You asked Billing");
      const after = reads;
      rememberOwnCallerScope("caller");
      project([ready, question]);
      expect(reads).toBe(after);
      rememberOwnCallerScope("other");
      expect(entrySentence(project([ready, question])[1], nameOf)).toBe("An operator asked Billing");
    } finally {
      forgetOwnSends();
    }
  });

  it("re-evaluates the speaker after caller changes, including while a frame is off screen", () => {
    const project = createActivityProjection({ directory });
    const question = frame("billing", "user_input", 4, {
      origin_kind: "operator", idempotency_key: "test-send", content: "Refund",
    });
    try {
      expect(entrySentence(project([question])[0], nameOf)).toBe("An operator asked Billing");
      rememberOwnSend("test-send");
      expect(entrySentence(project([question])[0], nameOf)).toBe("You asked Billing");
      project([]);
      forgetOwnSends();
      expect(entrySentence(project([question])[0], nameOf)).toBe("An operator asked Billing");
    } finally {
      forgetOwnSends();
    }
  });
});
