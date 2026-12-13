import React from "react";
import { act, cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { decisionCardsOf, keepDecisionRenderings, refreshDecisionWindow } from "./decision-cards";
import { DecisionCardList } from "./DecisionCard";
import { GatingInboxPanel } from "./GatingInboxPanel";

afterEach(cleanup);

const RENDERING = [
  "Release build 7 to production.",
  "Change log: 14 commits, 2 migrations.",
  "Rollback: redeploy build 6.",
].join("\n");

const HELD = {
  decisionId: `decision:${"c".repeat(64)}`,
  kind: "route.release",
  phase: "open",
  approverId: "team:owners",
  approverName: "Owners",
  requester: 'principal:["human","oidc-issuer:https://id.example","carol"]',
  requesterName: "Carol",
  deadlineAtMs: Date.UTC(2030, 0, 1),
  rendering: RENDERING,
  presentations: [{ channelRef: "chat:owners", messageRef: "message-1", atMs: Date.UTC(2029, 0, 1) }],
  statusOnly: false,
};

describe("GatingInboxPanel decision cards", () => {
  it("decision_card_renders_the_whole_rendering_and_hides_actions_without_sign_in", () => {
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} decisions={[HELD]} signedIn={false} />,
    );
    const card = view.getByTestId(`decision-card:${HELD.decisionId}`);
    const shown = within(card).getByTestId("decision-card-rendering");
    expect(shown.textContent).toBe(RENDERING);
    expect(within(card).getByText("Owners")).toBeTruthy();
    expect(within(card).queryByRole("button", { name: /approve/i })).toBeNull();
    expect(within(card).queryByRole("button", { name: /reject/i })).toBeNull();
    expect(within(card).getByText(/decide where it was presented/i)).toBeTruthy();
  });

  it("a_requesters_card_shows_status_only", () => {
    const status = {
      decisionId: HELD.decisionId,
      kind: HELD.kind,
      phase: "open",
      deadlineAtMs: HELD.deadlineAtMs,
      statusOnly: true,
    };
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} decisions={[status]} signedIn />,
    );
    const card = view.getByTestId(`decision-card:${HELD.decisionId}`);
    expect(within(card).getByTestId("decision-card-status").textContent).toMatch(/open/i);
    expect(within(card).queryByTestId("decision-card-rendering")).toBeNull();
    expect(card.textContent).not.toContain("Release build 7");
    expect(within(card).queryByRole("button", { name: /approve/i })).toBeNull();
  });

  it("a_status_card_says_whose_request_it_is_and_points_to_no_decision", () => {
    const status = {
      decisionId: HELD.decisionId,
      kind: HELD.kind,
      phase: "open",
      deadlineAtMs: HELD.deadlineAtMs,
      statusOnly: true,
    };
    const view = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} decisions={[status]} signedIn />,
    );
    const card = view.getByTestId(`decision-card:${HELD.decisionId}`);
    expect(within(card).getByText(/you asked for this decision/i)).toBeTruthy();
    expect(within(card).queryByText(/decide where it was presented/i)).toBeNull();
  });

  it("only requests details for the visible whole cards, once per list snapshot", async () => {
    const read = vi.fn(async (id: string) => "Private content of " + id);
    const decisions = Array.from({ length: 519 }, (_, index) => ({
      decision_id: "held-" + (index + 1), kind: "route.release", phase: "open", deadline_at_ms: 10000 + index,
      requester: "principal:" + JSON.stringify(["human", "staff", "Reviewer " + (index + 1)]),
      approver_id: "team:owners",
    }));
    const cards = decisionCardsOf({
      decisions,
      statuses: [{ decision_id: "mine", kind: "route.release", phase: "open", deadline_at_ms: 20000, requester: "Not shared" }],
    }, read);
    expect(read).not.toHaveBeenCalled();
    const view = render(<DecisionCardList cards={cards} />);
    await view.findByText("Private content of held-5");
    expect(read).toHaveBeenCalledTimes(5);
    expect(view.getAllByRole("article")).toHaveLength(5);
    const range = view.getByLabelText("Select range of loaded decisions");
    fireEvent.change(range, { target: { value: "103" } });
    await view.findByText("Private content of held-519");
    expect(view.getByTestId("decision-card:mine")).toBeTruthy();
    expect(read).toHaveBeenCalledTimes(9);
    const filter = (value: string) => fireEvent.change(view.getByTestId("decision-search"), { target: { value } });
    filter("Owners Reviewer 519");
    expect(view.getAllByRole("article")).toHaveLength(1);
    expect(view.getByText("Private content of held-519")).toBeTruthy();
    filter("Private content");
    expect(view.queryByRole("article")).toBeNull();
    filter("Not shared");
    expect(view.queryByRole("article")).toBeNull();
    filter("mine");
    expect(view.getByTestId("decision-card:mine")).toBeTruthy();
    expect(read).not.toHaveBeenCalledWith("mine");
    filter("");
    await view.findByText("Private content of held-1");
    expect(read).toHaveBeenCalledTimes(9);
  });

  it("never carries a rendering across a new snapshot, a late answer or reduced access", async () => {
    const page = { decisions: [{ decision_id: "held", kind: "route.release", phase: "open" }] };
    let finish!: (answer: string) => void;
    const slow = decisionCardsOf(page, () => new Promise(resolve => { finish = resolve; }));
    const view = render(<DecisionCardList cards={slow} />);
    const fresh = decisionCardsOf(page, async () => "Current rendering");
    view.rerender(<DecisionCardList cards={fresh} />);
    await view.findByText("Current rendering");
    await act(async () => finish("Old rendering"));
    expect(view.getByText("Current rendering")).toBeTruthy();
    expect(view.queryByText("Old rendering")).toBeNull();
    const forbidden = vi.fn();
    const status = decisionCardsOf({ statuses: page.decisions }, forbidden);
    view.rerender(<DecisionCardList cards={status} />);
    expect(forbidden).not.toHaveBeenCalled();
    expect(view.queryByTestId("decision-card-rendering")).toBeNull();
    expect(view.queryByText("Current rendering")).toBeNull();
  });

  it("retries the failed detail independently and leaves a failed cursor available", async () => {
    const read = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue("Recovered");
    const more = vi.fn();
    const cards = decisionCardsOf({ decisions: [{ decision_id: "held", kind: "route.release", phase: "open" }] }, read);
    const view = render(<DecisionCardList cards={cards} nextAfter="held" moreFailed onLoadMore={more} />);
    fireEvent.click(await view.findByRole("button", { name: "Try again" }));
    await view.findByText("Recovered");
    expect(read).toHaveBeenCalledTimes(2);
    expect(more).not.toHaveBeenCalled();
    fireEvent.click(view.getByRole("button", { name: "Retry loading decisions" }));
    expect(more).toHaveBeenCalledWith("held");
  });

  it("uses a confirmed rendering digest only for the same authorized whole decision", async () => {
    const whole = {
      decision_id: "one", kind: "route.release", phase: "open", subject_digest: "digest-one",
      requester: "sam", approver_id: "team:owners",
    };
    const previous = decisionCardsOf({ decisions: [whole] }, async () => "First");
    const another = (override: Partial<typeof whole> = {}) => decisionCardsOf({
      decisions: [{ ...whole, ...override, deadline_at_ms: 20_000 }],
    }, async () => "Another");
    const unchanged = keepDecisionRenderings(previous, another());
    expect(unchanged[0].deadlineAtMs).toBe(20_000);
    expect(unchanged[0].readRendering).toBe(previous[0].readRendering);
    for (const change of [
      { subject_digest: "second" }, { subject_digest: "" }, { decision_id: "two" }, { requester: "other" },
      { approver_id: "team:new" }, { kind: "other" }, { phase: "approved" },
    ]) {
      const current = keepDecisionRenderings(previous, another(change));
      expect(await current[0].readRendering?.()).toBe("Another");
    }
    const limited = decisionCardsOf({ statuses: [whole] }, vi.fn());
    expect(keepDecisionRenderings(previous, limited)[0].readRendering).toBeUndefined();
    expect(keepDecisionRenderings(limited, another())[0].readRendering).toBeDefined();
  });

  it("refreshes only the range already requested, including beyond a 500-row gateway page", async () => {
    const current = Array.from({ length: 521 }, (_, i) => ({ ...HELD, decisionId: "id-" + (i + 1), deadlineAtMs: 2000 - i }));
    const read = vi.fn(async (after: string | undefined, limit: number) => {
      const start = after ? current.findIndex(card => card.decisionId === after) + 1 : 0;
      const cards = current.slice(start, start + limit);
      return { cards, nextAfter: cards.at(-1)?.decisionId };
    });
    const refreshed = await refreshDecisionWindow(520, 100, read);
    expect(read.mock.calls).toEqual([[undefined, 500], ["id-500", 20]]);
    expect(refreshed.cards).toHaveLength(520);
    expect(refreshed.cards[0].decisionId).toBe("id-520");
    expect(refreshed.nextAfter).toBe("id-520");
    read.mockClear();
    expect((await refreshDecisionWindow(0, 100, read)).cards).toHaveLength(100);
    expect(read.mock.calls).toEqual([[undefined, 100]]);
    const shorter = vi.fn(async () => ({ cards: [HELD] }));
    expect((await refreshDecisionWindow(1100, 100, shorter)).cards).toEqual([HELD]);
    expect(shorter).toHaveBeenCalledTimes(1);
  });

  it("a_returned_cursor_shows_load_more_and_the_control_fetches_the_next_page", async () => {
    const { decisionPageParams } = await import("./decision-cards");
    // Without a cursor the list ends: no control.
    const ended = render(
      <GatingInboxPanel pending={[]} audit={[]} onDecide={vi.fn()} decisions={[HELD]} signedIn />,
    );
    expect(within(ended.getByTestId("decision-card-list")).queryByRole("button", { name: /load more/i })).toBeNull();
    cleanup();

    // A page that names a cursor shows the control; the control asks for
    // the page after it, never every page at once.
    const requested: Record<string, unknown>[] = [];
    const onLoadMore = vi.fn((after: string) => {
      requested.push(decisionPageParams(100, after));
    });
    const view = render(
      <GatingInboxPanel
        pending={[]}
        audit={[]}
        onDecide={vi.fn()}
        decisions={[HELD]}
        decisionsNextAfter={HELD.decisionId}
        onLoadMoreDecisions={onLoadMore}
        signedIn
      />,
    );
    const more = within(view.getByTestId("decision-card-list")).getByRole("button", { name: /load more/i });
    fireEvent.click(more);
    expect(onLoadMore).toHaveBeenCalledTimes(1);
    expect(onLoadMore).toHaveBeenCalledWith(HELD.decisionId);
    expect(requested).toEqual([{ phase: "open", limit: 100, after: HELD.decisionId }]);
    expect(decisionPageParams(100)).toEqual({ phase: "open", limit: 100 });
  });
});
