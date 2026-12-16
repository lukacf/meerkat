import { fireEvent, render, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ConsoleAgent, ConsoleFrame } from "../types";
import { TimelinePanel } from "./TimelinePanel";
import { trendFrames } from "../lib/trend-frames";
import { CoordinationTrends, type CoordinationInput } from "./CoordinationTrends";

const now = new Date("2026-06-10T12:00:00").getTime();
const minute = 60_000;
const range = { start: now - 60 * minute, end: now };
const marker = now - 15 * minute;
function member(identity: string): ConsoleAgent {
  return { identity, member_id: identity, agent_id: identity, kind: "agent", label: identity };
}
function frame(id: string, event: string, ago: number, data: ConsoleFrame["data"], identity = "scout"): ConsoleFrame {
  return { id, event, data, identity, timestampMs: now - ago * minute };
}
function call(id: string, name: string, minutesAgo: number, identity?: string) {
  return frame(id, "tool_call_requested", minutesAgo, { id, name, args: {} }, identity);
}
function input(frames: readonly ConsoleFrame[], markers: number[] = []): CoordinationInput {
  return () => ({ frames, instructionMarkers: markers, currentCoverage: "partial", previousCoverage: "partial" });
}
function drawer(observe: CoordinationInput, agents = [member("scout")]) {
  return <CoordinationTrends input={observe} range={range} agents={agents} initialAgent="scout"
    coverage={null} nameOf={key => key} onClose={vi.fn()} />;
}
function columns(root: HTMLElement, label: string) {
  const table = within(root).getByRole("table", { name: "Coordination calls by interval" });
  const row = within(table).getByRole("rowheader", { name: label }).closest("tr")!;
  return within(row).getAllByRole("cell").map(cell => cell.textContent);
}

beforeEach(() => {
  localStorage.clear();
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(now);
});
afterEach(() => vi.useRealTimers());

describe("Coordination in Today", () => {
  it("opens only on request, follows Today’s time span and splits at a recorded instruction change", () => {
    const read = vi.fn(input([call("s", "send_message", 25), call("tool", "shell", 10)], [marker]));
    const page = render(<TimelinePanel agents={[member("scout")]} frames={[]} coordination={read} />);
    expect(read).not.toHaveBeenCalled();
    fireEvent.click(page.getByTestId("timeline-glance:tools"));
    expect(read).toHaveBeenLastCalledWith("scout", {
      fromMs: now - 12 * 60 * minute, splitMs: now - 6 * 60 * minute, untilMs: now + 1,
    });
    fireEvent.click(page.getByTestId("timeline-view:3h"));
    expect(read).toHaveBeenLastCalledWith("scout", {
      fromMs: now - 180 * minute, splitMs: now - 90 * minute, untilMs: now + 1,
    });
    fireEvent.click(page.getByTestId("timeline-view:1h"));
    expect(columns(page.container, "Share")).toEqual(["Unavailable", "50%"]);
    fireEvent.change(page.getByTestId("coordination-split"), { target: { value: String(marker) } });
    expect(read).toHaveBeenLastCalledWith("scout", { fromMs: range.start, splitMs: marker, untilMs: now + 1 });
    expect(columns(page.container, "Share")).toEqual(["100%", "0%"]);
    expect(columns(page.container, "Instruction changes")).toEqual(["None seen", "11:45"]);
    fireEvent.click(page.getByRole("button", { name: "Close coordination" }));
    expect(page.queryByTestId("coordination-trends")).toBeNull();
    fireEvent.click(page.getByTestId("timeline-menu"));
    fireEvent.click(page.getByTestId("timeline-menu:coordination"));
    expect(page.queryByTestId("coordination-trends")).not.toBeNull();
  });

  it("combines scoped live and history frames once and drops results when the identity becomes ambiguous", () => {
    const roster = [member("scout")];
    const sent = call("one", "send_message", 55);
    const changed = frame("change", "operator_instructions_applied", 15, {
      kind: "delta", entry_sequence: 3, changes: [{ change: "activate" }],
    });
    const source = (shared: boolean): CoordinationInput => (identity, bounds) => trendFrames(
      identity, bounds, roster, [sent, changed], [sent, call("hidden", "shell", 54, "another")], shared,
    );
    const page = render(drawer(source(false), roster));
    expect(columns(page.container, "Coordination / observed")).toEqual(["1 / 1", "0 / 0"]);
    expect(columns(page.container, "Instruction changes")).toEqual(["None seen", "11:45"]);
    page.rerender(drawer(source(true), roster));
    expect(page.queryByRole("table")).toBeNull();
    expect(page.container.textContent).not.toContain("11:45");
  });

  it("shows exact shares, mixed and unattributed calls, activity and measured quantities separately", () => {
    const frames = [
      call("s", "send_message", 47),
      frame("end", "tool_execution_completed", 46, { id: "s", name: "send_message", duration_ms: 82 }),
      call("tool", "shell", 44),
      call("unknown", "custom_extension", 43),
      call("mixed", "send_message", 42),
      frame("mend", "tool_execution_completed", 41, { id: "mixed", name: "shell" }),
      frame("turn", "turn_completed", 10, { usage: { input_tokens: 70, output_tokens: 10, accounting: {
        presented_tokens: 90, provider: "openai", model: "gpt-5.5", convention: "test", aggregation: "test",
      } } }),
      frame("missing", "turn_completed", 9, {}),
      call("other", "send_message", 12, "another"),
    ];
    const page = render(drawer(input(frames)));
    expect(columns(page.container, "Coverage")).toEqual(["Partial", "Partial"]);
    expect(columns(page.container, "Coordination / observed")).toEqual(["1 / 4", "0 / 0"]);
    expect(columns(page.container, "Share")).toEqual(["25%", "Unavailable"]);
    expect(columns(page.container, "Mixed")).toEqual(["1", "0"]);
    expect(columns(page.container, "Unattributed")).toEqual(["1", "0"]);
    expect(columns(page.container, "Other")).toEqual(["1", "0"]);
    expect(page.getByRole("img", { name: "1 coordination call out of 4 observed tool calls" })).toBeTruthy();
    expect(columns(page.container, "Tool duration")).toEqual(["82 ms 1 of 4 calls", "—"]);
    expect(columns(page.container, "Tokens")).toEqual(["—", "100 1 of 2 turns"]);
    expect(page.queryByText("Cost (USD)")).toBeNull();
    expect(page.container.textContent).toContain("Charge data is unavailable in this view.");
    expect(page.container.textContent).not.toContain("gpt-5.5");
    expect(page.container.textContent).not.toContain("another");
    expect(page.container.textContent).toContain("cannot establish cause or measure performance");
  });

  it("keeps absent coverage and no observed calls distinct from zero share", () => {
    const page = render(drawer(() => ({
      frames: [call("one", "shell", 1)], previousCoverage: "unavailable", currentCoverage: "partial",
    })));
    expect(columns(page.container, "Coverage")).toEqual(["Unavailable", "Partial"]);
    expect(columns(page.container, "Share")).toEqual(["Unavailable", "0%"]);
    expect(columns(page.container, "Coordination / observed")).toEqual(["Unknown", "0 / 1"]);
    for (const metric of ["Tokens", "Cost (USD)", "Tool duration", "Possible stall"]) {
      expect(page.queryByText(metric)).toBeNull();
    }
    expect(page.container.textContent).toContain("Charge data is unavailable in this view.");
    page.rerender(drawer(() => null));
    expect(page.queryByRole("table")).toBeNull();
    expect(page.container.textContent).toContain("Comparison unavailable");
  });

  it("separates token estimates from measured totals and explains the rates and partial coverage", () => {
    const usage = {
      input_tokens: 12_000, cache_read_tokens: 4_000, cache_creation_tokens: 7_000, output_tokens: 1_000,
      accounting: {
        provider: "openai", model: "gpt-6.3-astra", convention: "open_ai_input_includes_cached_subset",
        aggregation: "provider_inclusive_input_total", presented_tokens: 12_000,
      },
    };
    const page = render(drawer(input([
      frame("earlier", "turn_completed", 45, { usage: { ...usage, cache_creation_tokens: 0 } }),
      frame("priced", "turn_completed", 2, { usage }),
      frame("unknown", "turn_completed", 1, {}),
    ])));
    expect(columns(page.container, "Est. token cost (USD)")).toEqual(["0.1056 1 of 1 turn", "0.1196–0.1896 1 of 2 turns"]);
    expect(page.getByRole("link", { name: /OpenAI Standard/ }).getAttribute("href"))
      .toBe("https://developers.openai.com/api/docs/pricing");
    expect(page.getByRole("link", { name: /Anthropic/ }).getAttribute("href"))
      .toBe("https://platform.claude.com/docs/en/about-claude/pricing");
    expect(page.container.textContent).toContain("15 Dec 2026");
    expect(page.container.textContent).toContain("cache writes");
    expect(page.container.textContent).not.toContain("gpt-6.3-astra");
    expect(page.container.textContent).not.toContain("Charge data is unavailable in this view.");
  });

  it("shows only roster members, rejects duplicate keys and drops a previous selection immediately", () => {
    const read = vi.fn(input([call("s", "send_message", 1), call("d", "shell", 1, "desk/scout")]));
    const agents = [member("scout"), member("desk/scout"), member("ambiguous"), member("ambiguous")];
    const page = render(drawer(read, agents));
    expect(columns(page.container, "Share")[1]).toBe("100%");
    fireEvent.click(page.getByTestId("coordination-agent"));
    expect(page.queryByRole("option", { name: "ambiguous" })).toBeNull();
    fireEvent.click(page.getByRole("option", { name: "desk/scout" }));
    expect(columns(page.container, "Share")[1]).toBe("0%");
    expect(read).toHaveBeenLastCalledWith("desk/scout", expect.anything());
    read.mockClear();
    page.rerender(drawer(read, [member("scout")]));
    expect(page.queryByRole("table")).toBeNull();
    expect(page.container.textContent).not.toContain("desk/scout");
    expect(read).not.toHaveBeenCalled();
  });

  it("keeps an unavailable history explicit while presenting the live calls that were seen", async () => {
    const loadHistory = vi.fn(async () => "unavailable" as const);
    const page = render(
      <TimelinePanel frames={[]} agents={[member("scout")]} coordination={input([call("s", "send_message", 1)])}
        loadHistory={loadHistory} />,
    );
    fireEvent.click(page.getByTestId("timeline-glance:tools"));
    await within(page.getByTestId("coordination-trends")).findByText("History unavailable");
    expect(columns(page.container, "Share")[1]).toBe("100%");
    expect(columns(page.container, "Coverage")[1]).toBe("Partial");
    expect(loadHistory).toHaveBeenCalledTimes(1);
  });

  it("drops a split when the instruction marker is no longer observable", () => {
    const page = render(drawer(input([], [marker])));
    fireEvent.change(page.getByTestId("coordination-split"), { target: { value: String(marker) } });
    page.rerender(drawer(input([])));
    expect(page.queryByRole("table")).toBeNull();
    expect(page.container.textContent).not.toContain("11:45");
    fireEvent.change(page.getByTestId("coordination-split"), { target: { value: "" } });
    expect(columns(page.container, "Share")).toEqual(["Unavailable", "Unavailable"]);
  });

  it("flags a possible stall as uncertain and preserves gaps in history", () => {
    const run = { ...frame("start", "run_started", 10, { run_id: "run" }), runId: "run" };
    const page = render(drawer(input([run])));
    expect(columns(page.container, "Possible stall")[1]).toBe("Uncertain");
    expect(page.container.textContent).toContain("Gaps in activity can look like a stall");
    expect(page.container.textContent).not.toContain("Stalled");
  });
});
