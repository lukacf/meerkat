import React from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { vi } from "vitest";

import type { ConversationWorkGraphEntry } from "@console-core";

import { WorkGraphCard, __workGraphCardUiState } from "./work-graph-card";

function entryFixture(overrides: Partial<ConversationWorkGraphEntry> = {}): ConversationWorkGraphEntry {
  return {
    kind: "workgraph",
    id: "workgraph:goal-1",
    identity: { id: "planner", label: "Planner", role: "assistant" },
    rootId: "goal-1",
    title: "Release 0.7.30",
    objective: "Ship WorkGraph end to end",
    status: "active",
    progress: { completed: 1, total: 3 },
    items: [
      {
        itemId: "goal-1",
        title: "Release 0.7.30",
        status: "in_progress",
        revision: 4,
        depth: 0,
        description: "Ship WorkGraph end to end",
        updatedAt: "2026-07-08T09:00:00Z",
      },
      {
        itemId: "child-1",
        title: "Console card",
        status: "completed",
        revision: 2,
        depth: 1,
        parentId: "goal-1",
        ownerLabel: "Planner",
      },
      {
        itemId: "child-2",
        title: "SDK parity",
        status: "open",
        revision: 1,
        depth: 1,
        parentId: "goal-1",
        priority: "high",
      },
    ],
    attention: [
      {
        bindingId: "attention-1",
        mode: "pursue",
        statusLabel: "active",
        targetLabel: "sess-42",
        revision: 7,
      },
    ],
    recentEvents: ["item claimed · 09:15"],
    ...overrides,
  };
}

describe("WorkGraphCard", () => {
  beforeEach(() => {
    __workGraphCardUiState.reset();
  });

  test("renders the goal header, progress, status badge, item tree, and attention modes", () => {
    render(<WorkGraphCard entry={entryFixture()} />);

    const card = screen.getByTestId("workgraph-card:goal-1");
    expect(card).toHaveAttribute("data-status", "active");
    expect(card).toHaveAttribute("data-root-id", "goal-1");
    expect(card.querySelector(".cc-work-graph__title")).toHaveTextContent("Release 0.7.30");
    // The same title also appears as the root item row, which is why a bare
    // getByText is ambiguous here - assert the header slot, not "somewhere".
    expect(screen.getByText("Ship WorkGraph end to end")).toBeInTheDocument();
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "1");
    expect(screen.getByText("1/3")).toBeInTheDocument();
    expect(screen.getByText("Console card")).toBeInTheDocument();
    expect(screen.getByText("SDK parity")).toBeInTheDocument();
    expect(screen.getByText("pursue")).toBeInTheDocument();
    expect(screen.getByText("high")).toBeInTheDocument();
  });

  test("renders terminal states without a live pulse", () => {
    const { container } = render(
      <WorkGraphCard
        entry={entryFixture({
          status: "completed",
          progress: { completed: 3, total: 3 },
        })}
      />,
    );
    expect(screen.getByTestId("workgraph-card:goal-1")).toHaveAttribute("data-status", "completed");
    expect(container.querySelector(".cc-work-graph__pulse")).toBeNull();
    expect(container.querySelector(".cc-work-graph__badge")).toHaveTextContent("Done");
  });

  test("renders blocked state with blocked markers", () => {
    render(
      <WorkGraphCard
        entry={entryFixture({
          status: "blocked",
          items: [
            {
              itemId: "goal-1",
              title: "Release 0.7.30",
              status: "blocked",
              revision: 4,
              depth: 0,
              blocked: true,
            },
          ],
          attention: [],
        })}
      />,
    );
    expect(screen.getByTestId("workgraph-card:goal-1")).toHaveAttribute("data-status", "blocked");
    expect(screen.getByText("blocked")).toBeInTheDocument();
  });

  test("expands a row to reveal detail and collapses the whole card from the header toggle", () => {
    render(<WorkGraphCard entry={entryFixture()} />);

    fireEvent.click(screen.getByTestId("workgraph-item:goal-1"));
    expect(screen.getByText(/rev 4/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("workgraph-card:goal-1:toggle"));
    expect(screen.queryByText("Console card")).toBeNull();
  });

  test("renders no operator buttons without callbacks (undefined-handler convention)", () => {
    render(<WorkGraphCard entry={entryFixture()} />);
    expect(screen.queryByTestId("workgraph-action:child-2:claim")).toBeNull();
    expect(screen.queryByTestId("workgraph-attention:attention-1:pause")).toBeNull();
  });

  test("invokes provided callbacks with CAS revisions and gates buttons per row state", () => {
    const onClaim = vi.fn();
    const onClose = vi.fn();
    const onAttentionPause = vi.fn();
    render(
      <WorkGraphCard
        entry={entryFixture()}
        actions={{ onClaim, onClose, onAttentionPause }}
      />,
    );

    // Claim renders only for the open, unowned item.
    expect(screen.queryByTestId("workgraph-action:child-1:claim")).toBeNull();
    fireEvent.click(screen.getByTestId("workgraph-action:child-2:claim"));
    expect(onClaim).toHaveBeenCalledWith({ itemId: "child-2", revision: 1 });

    fireEvent.click(screen.getByTestId("workgraph-action:goal-1:close"));
    expect(onClose).toHaveBeenCalledWith({ itemId: "goal-1", revision: 4 });

    fireEvent.click(screen.getByTestId("workgraph-attention:attention-1:pause"));
    expect(onAttentionPause).toHaveBeenCalledWith({ bindingId: "attention-1", revision: 7 });

    // Resume never renders while the binding is active.
    expect(screen.queryByTestId("workgraph-attention:attention-1:resume")).toBeNull();
  });

  // A row whose text was not read at its revision (a short row or a receipt
  // moved it) shows none, and its whole item is read when its detail opens.
  function owedEntry(revision: number): ConversationWorkGraphEntry {
    const entry = entryFixture();
    return {
      ...entry,
      items: [
        ...entry.items,
        { itemId: "child-9", title: "Moved by a list", status: "open", revision, depth: 1, parentId: "goal-1", detailOwed: true },
      ],
    };
  }

  test("a row that owes a whole read asks for it when its detail opens, once while it stays open", () => {
    const onReadItem = vi.fn();
    const { rerender } = render(<WorkGraphCard entry={owedEntry(4)} actions={{ onReadItem }} />);
    expect(onReadItem).not.toHaveBeenCalled();

    // The row has no text to show and can still be opened.
    fireEvent.click(screen.getByTestId("workgraph-item:child-9"));
    expect(onReadItem).toHaveBeenCalledTimes(1);
    expect(onReadItem).toHaveBeenCalledWith({ itemId: "child-9", revision: 4 });
    expect(screen.getByTestId("workgraph-item:child-9:detail-owed")).toBeInTheDocument();

    // Drawn again while open, at the same revision: nothing more is asked.
    rerender(<WorkGraphCard entry={owedEntry(4)} actions={{ onReadItem }} />);
    expect(onReadItem).toHaveBeenCalledTimes(1);

    // The read never came. A person closes the row and opens it again: asked once more.
    fireEvent.click(screen.getByTestId("workgraph-item:child-9"));
    fireEvent.click(screen.getByTestId("workgraph-item:child-9"));
    expect(onReadItem).toHaveBeenCalledTimes(2);

    // The open row is moved on again without its text: it is read again.
    rerender(<WorkGraphCard entry={owedEntry(6)} actions={{ onReadItem }} />);
    expect(onReadItem).toHaveBeenCalledTimes(3);
    expect(onReadItem).toHaveBeenLastCalledWith({ itemId: "child-9", revision: 6 });

    // The read came: the row shows its text and says nothing of a read owed.
    const read = owedEntry(6);
    read.items = read.items.map((row) => (
      row.itemId === "child-9" ? { ...row, detailOwed: undefined, description: "Read whole." } : row
    ));
    rerender(<WorkGraphCard entry={read} actions={{ onReadItem }} />);
    expect(screen.getByText("Read whole.")).toBeInTheDocument();
    expect(screen.queryByTestId("workgraph-item:child-9:detail-owed")).toBeNull();
    expect(onReadItem).toHaveBeenCalledTimes(3);
  });

  test("a row's read is asked through each card's own handler", () => {
    const first = vi.fn();
    const second = vi.fn();
    const { rerender } = render(<WorkGraphCard entry={owedEntry(4)} actions={{ onReadItem: first }} />);
    fireEvent.click(screen.getByTestId("workgraph-item:child-9"));
    expect(first).toHaveBeenCalledTimes(1);
    // Two work graphs can hold an item of the same id, each read through its
    // own handler: what one handler was asked says nothing of the other.
    rerender(<WorkGraphCard entry={owedEntry(4)} actions={{ onReadItem: second }} />);
    expect(second).toHaveBeenCalledTimes(1);
    expect(second).toHaveBeenCalledWith({ itemId: "child-9", revision: 4 });
    expect(first).toHaveBeenCalledTimes(1);
  });

  test("a row that owes no read asks for none, and a reader's card offers no button", () => {
    const onReadItem = vi.fn();
    render(<WorkGraphCard entry={owedEntry(4)} actions={{ onReadItem }} />);
    fireEvent.click(screen.getByTestId("workgraph-item:goal-1"));
    expect(onReadItem).not.toHaveBeenCalled();
    expect(screen.queryByTestId("workgraph-action:child-2:claim")).toBeNull();
    expect(screen.queryByTestId("workgraph-action:goal-1:close")).toBeNull();
  });

  test("goal actions on an unfolded bound item carry no revision — never another item's CAS token", () => {
    const onGoalConfirm = vi.fn();
    render(
      <WorkGraphCard
        entry={entryFixture({
          attention: [
            {
              bindingId: "b-unfolded",
              mode: "pursue",
              statusLabel: "active",
              revision: 7,
              // Bound goal item never folded into the card's rows: the goal
              // revision must stay absent so the handler resolves the live
              // one instead of CASing with the root's revision 4.
              itemId: "goal-unfolded",
            },
          ],
        })}
        actions={{ onGoalConfirm }}
      />,
    );

    fireEvent.click(screen.getByTestId("workgraph-attention:b-unfolded:confirm"));
    expect(onGoalConfirm).toHaveBeenCalledWith({ bindingId: "b-unfolded", revision: undefined });
  });

  test("renders the overflow row when the adapter capped the item rows", () => {
    render(
      <WorkGraphCard
        entry={entryFixture({
          progress: { completed: 12, total: 40 },
          itemOverflowCount: 10,
        })}
      />,
    );
    expect(screen.getByTestId("workgraph-card:goal-1:overflow")).toHaveTextContent("+10 more items");
    expect(screen.getByText("12/40")).toBeInTheDocument();
  });

  test("the last-failed chip says Failed beside its mark", () => {
    render(<WorkGraphCard entry={entryFixture({ lastActionFailed: true })} />);
    const chip = screen.getByTestId("workgraph-card:goal-1:last-action-failed");
    expect(chip).toHaveTextContent("Failed");
    expect(chip).toHaveAttribute("title", "The last WorkGraph action failed");
    const mark = chip.querySelector(".cc-work-graph__last-failed-mark");
    expect(mark).toHaveTextContent("✗");
    expect(mark).toHaveAttribute("aria-hidden", "true");
  });

  test("a failed line is a sentence with the crit mark and its raw JSON behind technical details", () => {
    const raw = "{\"error\":\"access_denied\",\"message\":\"Tool 'workgraph_ready' is not allowed by policy\"}";
    render(
      <WorkGraphCard
        entry={entryFixture({
          recentEvents: ["item claimed · 09:15", "Couldn't list ready work items: access denied"],
          recentEventDetails: [null, { failed: true, tool: "workgraph_ready", technical: raw }],
        })}
      />,
    );

    const plain = screen.getByTestId("workgraph-card:goal-1:event:0");
    expect(plain).toHaveTextContent(/^item claimed · 09:15$/);
    expect(plain.querySelector(".cc-mark")).toBeNull();
    expect(screen.queryByTestId("workgraph-card:goal-1:event:0:details")).toBeNull();

    const failed = screen.getByTestId("workgraph-card:goal-1:event:1");
    expect(failed).toHaveClass("is-failed");
    expect(failed).toHaveTextContent(/^Couldn't list ready work items: access denied$/);
    expect(failed.querySelector(".cc-mark[data-tone='crit']")).not.toBeNull();

    const details = screen.getByTestId("workgraph-card:goal-1:event:1:details");
    expect(details.tagName).toBe("DETAILS");
    expect(details).not.toHaveAttribute("open");
    expect(details.querySelector(".cc-tech__summary")).toHaveTextContent("Technical details");
    expect(screen.getByTestId("workgraph-card:goal-1:event:1:response")).toHaveTextContent(raw);
    expect(details).toHaveTextContent("workgraph_ready");
  });
});
