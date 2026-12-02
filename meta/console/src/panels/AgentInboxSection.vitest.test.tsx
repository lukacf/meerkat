/**
 * The Inbox section of an agent's details: what the agent was sent and has
 * not finished, as the gateway answered the person who asks. Each part of
 * the answer is in one of three states, and the section keeps them apart:
 * a part that was read lists its rows (or says it holds none), a part that
 * was not read says so with its cause, a part that is not shown says that.
 * Neither of the last two is ever drawn as an empty list.
 */
import React from "react";
import { render, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { AgentInboxSection } from "./AgentDetailsPanel";
import { inboxWithSenderKeys, parseMemberInbox, type MemberInbox } from "../lib/member-inbox";
import {
  AgentDirectoryProvider,
  PanelShell,
  createAgentDirectory,
} from "../../../packages/console-components/src/panel-kit";

// DOM assertions compare booleans and strings, never elements.

const AGENT = "triage";
const DIRECTORY = createAgentDirectory([
  { id: AGENT, label: "Triage" },
  { id: "reviewer", label: "Reviewer Rae" },
]);
const WAIT = { timeout: 5_000 };
const ROW_BOUND_MS = 30_000;

const observed = (value: unknown) => ({ state: "observed", value });
const notObserved = (cause: string) => ({ state: "not_observed", cause });
const HIDDEN = { state: "hidden" };

/** An answer of the gateway, every part read and holding nothing. */
function answer(parts: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    mob_id: "launch",
    agent_identity: AGENT,
    completeness: "complete",
    queued: observed([]),
    waiting: observed([]),
    running: observed([]),
    delivered: observed([]),
    ended: observed([]),
    senders: [],
    ...parts,
  };
}

/** The same answer without one of its members. */
function answerWithout(member: string, parts: Record<string, unknown> = {}): Record<string, unknown> {
  const whole = answer(parts);
  delete whole[member];
  return whole;
}

function read(parts: Record<string, unknown> = {}, whole: Record<string, unknown> = answer(parts)): MemberInbox {
  const inbox = parseMemberInbox(whole);
  if (!inbox) throw new Error("the fixture is an inbox");
  return inbox;
}

function section(load: (identity: string) => Promise<MemberInbox>, showTechnicalIds = false) {
  return render(
    <AgentDirectoryProvider directory={DIRECTORY}>
      <PanelShell showTechnicalIds={showTechnicalIds}>
        <AgentInboxSection identity={AGENT} load={load} />
      </PanelShell>
    </AgentDirectoryProvider>,
  );
}

/** The words of a part of the section, once the read was shown. */
async function partWords(view: ReturnType<typeof render>, part: string): Promise<string> {
  let words = "";
  await waitFor(() => {
    const found = view.queryByTestId(`inspect-inbox-${part}:${AGENT}`);
    if (!found) throw new Error(`the ${part} part is not shown yet`);
    words = found.textContent ?? "";
  }, WAIT);
  return words;
}

/** How many lists and how many rows a part draws. */
function drawn(view: ReturnType<typeof render>, part: string): { lists: number; rows: number } {
  const found = view.getByTestId(`inspect-inbox-${part}:${AGENT}`);
  return { lists: found.querySelectorAll("ol").length, rows: found.querySelectorAll("li").length };
}

function state(view: ReturnType<typeof render>, part: string): string | null {
  return view.getByTestId(`inspect-inbox-${part}:${AGENT}`).querySelector("[data-inbox-part]")?.getAttribute("data-inbox-part") ?? null;
}

describe("AgentInboxSection", () => {
  it("lists a part that was read by sender, the name first and the id only when asked for", async () => {
    const parts = {
      queued: observed([
        {
          from: { kind: "member", agent_identity: "reviewer" },
          kind: "request",
          interaction_id: "0190a6f2-interaction",
          queued_at: "2026-05-04T08:00:00.000Z",
        },
      ]),
      running: observed([
        {
          input_id: "input-0190a6f2-running",
          from: { kind: "no_peer" },
          phase: "applied",
          admitted_at: "2026-05-04T07:59:00.000Z",
          updated_at: "2026-05-04T07:59:30.000Z",
        },
      ]),
      senders: [
        {
          from: { kind: "member", agent_identity: "reviewer" },
          queued: observed(1),
          waiting: observed(0),
          running: observed(0),
          delivered_kept: observed(2),
        },
      ],
    };
    const view = section(async () => read(parts));
    const queued = await partWords(view, "queued");
    expect(queued.includes("Reviewer Rae")).toBe(true);
    expect(queued.includes("Request")).toBe(true);
    expect(queued.includes("0190a6f2-interaction")).toBe(false);
    expect(drawn(view, "queued")).toEqual({ lists: 1, rows: 1 });
    expect((await partWords(view, "running")).includes("Not from an agent")).toBe(true);
    expect((await partWords(view, "senders")).includes("1 queued · 2 delivered")).toBe(true);
    // A part that was read and holds nothing says so: it is a fact of the read.
    expect(state(view, "waiting")).toBe("none");
    expect((await partWords(view, "waiting")).includes("Nothing is waiting.")).toBe(true);
    view.unmount();

    const withIds = section(async () => read(parts), true);
    expect((await partWords(withIds, "queued")).includes("0190a6f2-interaction")).toBe(true);
    expect((await partWords(withIds, "running")).includes("input-0190a6f2-running")).toBe(true);
  }, ROW_BOUND_MS);

  it("says of a part that was not read that it was not read, with its cause, and draws no list for it", async () => {
    const view = section(async () => read({
      queued: notObserved("comms_read_failed"),
      // A cause this console does not know is still a part that was not read.
      waiting: notObserved("a_later_cause"),
      // So is a part in a form this console does not know.
      running: { state: "a_later_state", value: [] },
      senders: [
        {
          from: { kind: "member", agent_identity: "reviewer" },
          queued: notObserved("comms_read_failed"),
          waiting: observed(0),
          running: observed(1),
          // A bare number is no count of this answer's form: it is not read
          // as one.
          delivered_kept: 7,
        },
      ],
    }));
    expect(await partWords(view, "queued")).toContain("Not read: its message queue could not be read.");
    expect(await partWords(view, "waiting")).toContain("Not read: a later cause.");
    expect(await partWords(view, "running")).toContain("Not read: this console does not know the form of the gateway's answer.");
    for (const part of ["queued", "waiting", "running"]) {
      expect(state(view, part)).toBe("not-read");
      expect(drawn(view, part)).toEqual({ lists: 0, rows: 0 });
      expect((await partWords(view, part)).includes("Nothing")).toBe(false);
    }
    // A sender's count of a part that was not read is not a zero.
    const senders = await partWords(view, "senders");
    expect(senders.includes("queued not read")).toBe(true);
    expect(senders.includes("1 running")).toBe(true);
    expect(senders.includes("delivered not read")).toBe(true);
    expect(senders.includes("7")).toBe(false);
    view.unmount();

    // With nothing of what is queued, waiting and running read, the gateway
    // leaves the sender list out. That is not an empty list.
    const unread = {
      queued: notObserved("member_not_built"),
      waiting: notObserved("member_not_built"),
      running: notObserved("member_not_built"),
    };
    const leftOut = section(async () => read(unread, answerWithout("senders", unread)));
    const words = await partWords(leftOut, "senders");
    expect(words).toContain("Not read: none of what is queued, waiting and running was read.");
    expect(words.includes("No sender")).toBe(false);
    expect(state(leftOut, "senders")).toBe("not-read");
    expect(drawn(leftOut, "senders")).toEqual({ lists: 0, rows: 0 });
  }, ROW_BOUND_MS);

  it("says of a part that is not shown that it is not shown, and does not draw it as empty", async () => {
    const view = section(async () => read({ completeness: "may_be_incomplete", delivered: HIDDEN, ended: HIDDEN }));
    for (const part of ["delivered", "ended"]) {
      const words = await partWords(view, part);
      expect(words.includes("Not shown to you.")).toBe(true);
      expect(words.includes("Nothing")).toBe(false);
      expect(words.includes("No delivered")).toBe(false);
      expect(state(view, part)).toBe("hidden");
      expect(drawn(view, part)).toEqual({ lists: 0, rows: 0 });
    }
  }, ROW_BOUND_MS);

  it("says the answer may be incomplete whenever it does not say complete", async () => {
    const said = async (completeness: unknown) => {
      const view = section(async () => read({ completeness }));
      await partWords(view, "queued");
      const note = view.queryByTestId(`inspect-inbox-incomplete:${AGENT}`)?.textContent ?? null;
      view.unmount();
      return note;
    };
    expect(await said("complete")).toBe(null);
    expect(await said("may_be_incomplete")).toContain("May be incomplete.");
    // A word this console does not know, or none, is never read as complete.
    expect(await said("a_later_word")).toContain("May be incomplete.");
    expect(await said(undefined)).toContain("May be incomplete.");
  }, ROW_BOUND_MS);

  it("shows a read the gateway refused as not read, with no part drawn", async () => {
    const view = section(async () => { throw new Error("unknown identity: triage"); });
    let words = "";
    await waitFor(() => {
      const found = view.queryByTestId(`inspect-inbox-failed:${AGENT}`);
      if (!found) throw new Error("the refusal is not shown yet");
      words = found.textContent ?? "";
    }, WAIT);
    expect(words).toContain("The inbox was not read: unknown identity: triage");
    expect(view.queryByTestId(`inspect-inbox-queued:${AGENT}`)).toBe(null);
    expect(view.container.querySelectorAll("ol").length).toBe(0);
  }, ROW_BOUND_MS);

  it("shows a sender under the roster's key of its own team, and never another team's agent of the same name", async () => {
    // The answer names a sender by its name in the inbox's own team. Here
    // that team is another one than the roster's "reviewer" sits in.
    const parts = {
      queued: observed([
        { from: { kind: "member", agent_identity: "reviewer" }, kind: "message" },
        { from: { kind: "member", agent_identity: "scout" }, kind: "message" },
        { from: { kind: "peer", peer_id: "peer-1", display_name: "A partner" }, kind: "message" },
      ]),
      senders: [
        { from: { kind: "member", agent_identity: "reviewer" }, queued: observed(1), waiting: observed(0), running: observed(0), delivered_kept: observed(0) },
      ],
    };
    const keys: Record<string, string> = { reviewer: AGENT };
    const keyed = inboxWithSenderKeys(read(parts), (name) => keys[name] ?? null);
    const view = section(async () => keyed);
    const queued = await partWords(view, "queued");
    // The sender the roster keys is shown as the roster's agent of that key.
    expect(queued.includes("Triage")).toBe(true);
    // The roster's own "reviewer" is another team's agent: it is not shown.
    expect(queued.includes("Reviewer Rae")).toBe(false);
    // A sender the roster has no row of is shown by its name, and is no link.
    expect(queued.includes("scout")).toBe(true);
    expect(queued.includes("A partner")).toBe(true);
    const senders = await partWords(view, "senders");
    expect(senders.includes("Triage")).toBe(true);
    expect(senders.includes("Reviewer Rae")).toBe(false);
    // Parts that were not read stay as they are, and nothing else moves.
    const unread = inboxWithSenderKeys(read({ queued: notObserved("comms_read_failed"), delivered: HIDDEN }), () => null);
    expect(unread.queued).toEqual({ state: "not_observed", cause: "comms_read_failed" });
    expect(unread.delivered).toEqual({ state: "hidden" });
  }, ROW_BOUND_MS);

  it("reads an answer that names no agent as no inbox", () => {
    expect(parseMemberInbox({ ...answer(), agent_identity: "" })).toBe(null);
    expect(parseMemberInbox(null)).toBe(null);
    // One row the reader does not know makes its part unreadable: the part
    // is not shown with the rows it could read.
    expect(read({ queued: observed([{ from: { kind: "no_peer" } }]) }).queued).toEqual({ state: "unreadable" });
  });
});
