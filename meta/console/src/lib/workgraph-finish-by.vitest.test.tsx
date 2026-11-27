import React from "react";
import { render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { WorkGraphCard } from "../../../packages/console-components/src/conversation/work-graph-card";
import { WorkGraphGraphView } from "../panels/WorkGraphGraphView";
import type { ConsoleFrame, WorkGraphWireItem } from "../types";
import { buildWorkGraphOperatorResultFrame, mapFramesToTimelineEntries } from "./adapters";

const AGENT = { agent_id: "planner", label: "Planner" };
const AVAILABLE = "2026-07-08T09:00:00Z";

function item(finishBy?: string): WorkGraphWireItem {
  return {
    id: "finish-target",
    title: "A target with independent availability",
    status: "open",
    revision: 1,
    created_at: AVAILABLE,
    updated_at: AVAILABLE,
    due_at: AVAILABLE,
    ...(finishBy ? { finish_by: finishBy } : {}),
  };
}

function responseFrames(value: WorkGraphWireItem): ConsoleFrame[] {
  // Frame IDs identify immutable bytes in the result cache, including across
  // independent renders. The past/future examples must have distinct IDs.
  const prefix = `finish-${value.finish_by ?? "unset"}-${value.revision}`;
  return [
    {
      id: `${prefix}-call`,
      event: "tool_call_requested",
      interactionId: "finish-turn",
      timestampMs: 1_779_405_464_000,
      data: { id: "finish-tool", name: "workgraph_create", args: { title: value.title } },
    },
    {
      id: `${prefix}-result`,
      event: "tool_execution_completed",
      interactionId: "finish-turn",
      timestampMs: 1_779_405_464_200,
      data: { id: "finish-tool", name: "workgraph_create", result: JSON.stringify({ item: value }) },
    },
  ];
}

function cardFrom(frames: ConsoleFrame[]) {
  const card = mapFramesToTimelineEntries(AGENT, frames).find((entry) => entry.kind === "workgraph");
  if (!card || card.kind !== "workgraph") throw new Error("Expected the response's WorkGraph card");
  return card;
}

describe("finish-by response display", () => {
  // Every row here renders a day, and a day on these views is the viewer's
  // own. So each row runs in a zone it is given, never the host's: UTC here,
  // and the zone row sets another inside itself. The rows then read the same
  // on a host in any zone.
  let hostTimeZone: string | undefined;
  beforeEach(() => {
    hostTimeZone = process.env.TZ;
    process.env.TZ = "UTC";
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  });
  afterEach(() => {
    if (hostTimeZone === undefined) delete process.env.TZ;
    else process.env.TZ = hostTimeZone;
  });

  it.each(["2026-07-01T12:00:00Z", "2030-01-02T12:00:00Z"])(
    "carries target %s from a response through the adapter and card, then removes a cleared target",
    (target) => {
      const frames = responseFrames(item(target));
      const card = cardFrom(frames);
      expect(card.items[0].finishBy).toBe(target);
      expect(card.items[0].dueAt).toBe(AVAILABLE);
      expect(card.items[0].status).toBe("open");
      const view = render(<WorkGraphCard entry={card} />);
      // The chip names the target's day; one of the two targets has passed by
      // the clock this row runs under and carries that word after the day.
      expect(view.getByText(new RegExp(`^Finish by ${target.slice(0, 10)}`)).getAttribute("title"))
        .toBe("Target day to finish. Nothing is held back when it passes.");
      expect(view.getByText("From 2026-07-08").getAttribute("title"))
        .toBe("Available from this day");

      // Current readers omit an unset target. A later successful clear must
      // remove the chip, including when a stale response subsequently arrives.
      const clear = buildWorkGraphOperatorResultFrame({
        method: "meta/workgraph/update",
        params: { id: "finish-target", expected_revision: 1, finish_by: { op: "clear" } },
        result: { item: { ...item(), revision: 2 } },
        identity: "planner",
        timestampMs: 1_779_405_465_000,
        frameId: "finish-clear",
      });
      const cleared = cardFrom([...frames, clear]);
      expect(cleared.items[0].finishBy).toBeNull();
      view.rerender(<WorkGraphCard entry={cleared} />);
      expect(view.queryByText(/^Finish by /)).toBeNull();
      expect(view.getByText("From 2026-07-08")).toBeTruthy();
      expect(cardFrom([...frames, clear, ...responseFrames(item(target))]).items[0].finishBy).toBeNull();
    },
  );

  it("labels both dates in the graph drawer and omits the target for an older item", () => {
    const target = "2030-01-02T12:00:00Z";
    const view = render(<WorkGraphGraphView items={[item(target)]} edges={[]} attention={[]} selectedId="finish-target" />);
    const drawer = view.getByTestId("workgraph-graph-detail");
    expect(drawer.textContent).toContain("Available from");
    expect(drawer.textContent).toContain("Finish by");
    view.rerender(<WorkGraphGraphView items={[item()]} edges={[]} attention={[]} selectedId="finish-target" />);
    expect(view.getByTestId("workgraph-graph-detail").textContent).toContain("Available from");
    expect(view.getByTestId("workgraph-graph-detail").textContent).not.toContain("Finish by");
  });

  // The card and the graph view's details name ONE day for a target: the
  // viewer's own, also where the timestamp's first ten characters name
  // another day.
  it("names the same day on the card and in the graph details, in the viewer's own time, near midnight in another zone", () => {
    const previousTimeZone = process.env.TZ;
    process.env.TZ = "America/Los_Angeles";
    try {
      // 03:30 on 2 January in UTC is 19:30 on 1 January in Los Angeles, and
      // 01:15 on 9 July in UTC is 18:15 on 8 July there.
      const near = { ...item("2030-01-02T03:30:00Z"), due_at: "2026-07-09T01:15:00Z" };
      const card = render(<WorkGraphCard entry={cardFrom(responseFrames(near))} />);
      expect(card.getByText("Finish by 2030-01-01").getAttribute("title"))
        .toBe("Target day to finish. Nothing is held back when it passes.");
      expect(card.queryByText(/2030-01-02/)).toBeNull();
      // The day the item is available from is said the same way.
      expect(card.getByText("From 2026-07-08").getAttribute("title")).toBe("Available from this day");
      card.unmount();

      const graph = render(<WorkGraphGraphView items={[near]} edges={[]} attention={[]} selectedId="finish-target" />);
      const detail = graph.getByTestId("workgraph-graph-detail").textContent ?? "";
      expect(detail).toMatch(/Finish by\s*2030-01-01/);
      expect(detail).not.toContain("2030-01-02");
    } finally {
      if (previousTimeZone === undefined) delete process.env.TZ;
      else process.env.TZ = previousTimeZone;
    }
  });

  // A target that has passed says so, in words, in both places. Nothing is
  // held back by it (the chip's title keeps saying that), and work that is
  // finished is not marked: its target asks nothing of anyone any more.
  it("marks a target that has passed on the card and in the graph details, for work that is not finished", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-08-01T00:00:00Z"));
    try {
      const passed = "2026-07-20T12:00:00Z";
      const ahead = "2026-08-20T12:00:00Z";
      const card = render(<WorkGraphCard entry={cardFrom(responseFrames(item(passed)))} />);
      expect(card.getByText("Finish by 2026-07-20 (passed)").getAttribute("title"))
        .toBe("Target day to finish. Nothing is held back when it passes.");
      card.unmount();
      const later = render(<WorkGraphCard entry={cardFrom(responseFrames(item(ahead)))} />);
      expect(later.getByText("Finish by 2026-08-20")).toBeTruthy();
      expect(later.queryByText(/passed/)).toBeNull();
      later.unmount();
      const finished = render(<WorkGraphCard entry={cardFrom(responseFrames({ ...item(passed), status: "completed", revision: 2 }))} />);
      expect(finished.getByText("Finish by 2026-07-20")).toBeTruthy();
      expect(finished.queryByText(/passed/)).toBeNull();
      finished.unmount();

      const graph = render(<WorkGraphGraphView items={[item(passed)]} edges={[]} attention={[]} selectedId="finish-target" />);
      expect(graph.getByTestId("workgraph-graph-detail").textContent).toMatch(/Finish by\s*2026-07-20 \(passed\)/);
      graph.rerender(<WorkGraphGraphView items={[item(ahead)]} edges={[]} attention={[]} selectedId="finish-target" />);
      expect(graph.getByTestId("workgraph-graph-detail").textContent).toMatch(/Finish by\s*2026-08-20/);
      expect(graph.getByTestId("workgraph-graph-detail").textContent).not.toContain("passed");
      graph.rerender(<WorkGraphGraphView items={[{ ...item(passed), status: "completed" }]} edges={[]} attention={[]} selectedId="finish-target" />);
      expect(graph.getByTestId("workgraph-graph-detail").textContent).toMatch(/Finish by\s*2026-07-20/);
      expect(graph.getByTestId("workgraph-graph-detail").textContent).not.toContain("passed");
    } finally {
      vi.useRealTimers();
    }
  });
});
