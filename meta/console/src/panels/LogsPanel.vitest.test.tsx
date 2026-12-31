import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createAgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import type { ConsoleFrame } from "../types";
import * as logs from "./activity/logs-model";
import { LogsPanel } from "./LogsPanel";

afterEach(() => { cleanup(); });

const NOW = Date.now();
const at = (secondsAgo: number) => NOW - secondsAgo * 1000;
const directory = createAgentDirectory([
  { id: "billing", label: "Billing" },
  { id: "shipping", label: "Shipping" },
]);
const frames: ConsoleFrame[] = [
  { id: "ask", event: "user_input", identity: "billing", interactionId: "turn-a", timestampMs: at(300), data: { content: "Refund order 77310." }, sourceKind: "send" },
  // The saved copy of the same input: one row, not two.
  { id: "ask-saved", event: "user_input", identity: "billing", interactionId: "turn-a", timestampMs: at(299), data: { content: "Refund order 77310." }, sourceKind: "session_history" },
  { id: "done", event: "interaction_complete", identity: "billing", interactionId: "turn-a", timestampMs: at(290), data: { result: "Visible answer." } },
  { id: "timeout", event: "tool_execution_timed_out", identity: "shipping", interactionId: "turn-b", timestampMs: at(120), data: { name: "query_carrier", id: "call-1", timeout_ms: 4000 } },
  { id: "failed", event: "interaction_failed", identity: "shipping", interactionId: "turn-b", timestampMs: at(110), data: { error_report: { class: "llm", message: "The provider timed out." } } },
].reverse();

function rows(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>('[data-testid^="log-line:"]'))
    .filter((row) => !/:(toggle|detail|chat)$/.test(row.getAttribute("data-testid") ?? ""));
}

describe("Logs v2", () => {
  it("lists one row per event, with its level, agent, words and a severity strip", () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const view = render(<LogsPanel frames={frames} agentDirectory={directory} />);
    expect(errors.mock.calls.filter((call) => /same key|key/.test(String(call[0]))).length).toBe(0);
    errors.mockRestore();
    const listed = rows(view.container);
    expect(listed.length).toBe(4);
    expect(listed.map((row) => row.className.match(/logline--(\w+)/)?.[1])).toEqual(["error", "warn", "info", "info"]);
    expect(listed[0].textContent).toContain("Shipping");
    expect(listed[0].textContent).toContain("Error");
    expect(view.getByTestId("logs-severity-strip")).toBeTruthy();
    expect(view.getByTestId("logs-strip-bin:0")).toBeTruthy();
    expect(view.getByTestId("logs-strip-bin:59")).toBeTruthy();
    expect(view.getByTestId("logs-summary").textContent).toMatch(/4 events.*1 warning.*1 error.*Live/);
  });

  it("keeps the key fields and the data in the expanded detail", () => {
    const view = render(<LogsPanel frames={frames} agentDirectory={directory} />);
    fireEvent.click(view.getByTestId("log-line:done:toggle"));
    const detail = view.getByTestId("log-line:done:detail");
    expect(detail.textContent).toContain("result=Visible answer.");
    expect(detail.textContent).toContain("interaction_complete");
  });

  it("formats only the new row when events arrive above an expanded, focused detail", () => {
    const event = (i: number): ConsoleFrame => ({
      id: `event-${i}`, interactionId: `turn-${i}`, identity: "billing",
      timestampMs: at(i), event: "interaction_complete", data: { result: `Response ${i}` },
    });
    const history = Array.from({ length: 2_000 }, (_, i) => event(i + 1));
    const open = vi.fn();
    const view = render(<LogsPanel frames={history} agentDirectory={directory} onOpenAgent={open} />);
    fireEvent.click(view.getByTestId("log-line:event-2:toggle"));
    const chat = view.getByTestId("log-line:event-2:chat");
    chat.focus();

    const times = vi.spyOn(logs, "formatLogTime");
    const details = vi.spyOn(logs, "formatFrameData");
    const updated = [event(0), ...history];
    view.rerender(<LogsPanel frames={updated} agentDirectory={directory} onOpenAgent={open} />);
    expect(view.getByTestId("log-line:event-0").textContent).toContain("Response 0");
    expect({ times: times.mock.calls.length, details: details.mock.calls.length }).toEqual({ times: 1, details: 0 });
    expect(document.activeElement).toBe(chat);
    const position = chat.closest('[role="listitem"]');
    expect(position?.getAttribute("aria-posinset")).toBe("3");
    expect(position?.getAttribute("aria-setsize")).toBe("2001");
    fireEvent.click(chat);
    expect(open).toHaveBeenCalledWith("billing", "chat");

    const nextOpen = vi.fn();
    view.rerender(<LogsPanel frames={updated} agentDirectory={directory} onOpenAgent={nextOpen} />);
    fireEvent.click(chat);
    expect(nextOpen).toHaveBeenCalledWith("billing", "chat");

    // Even a correction with the same row key must replace the visible data.
    const corrected = updated.slice();
    corrected[2] = { ...corrected[2], data: { result: "Corrected response" } };
    view.rerender(<LogsPanel frames={corrected} agentDirectory={directory} onOpenAgent={nextOpen} />);
    expect(view.getByTestId("log-line:event-2:toggle").textContent).toContain("Corrected response");
    expect(view.getByTestId("log-line:event-2:detail").textContent).toContain("Corrected response");
    fireEvent.change(view.getByTestId("logs-search"), { target: { value: "Response 2000" } });
    expect(rows(view.container)).toEqual([view.getByTestId("log-line:event-2000")]);
  });

  it("orders numbered agents by name and keeps an active filter when its entries leave the live window", () => {
    const names = createAgentDirectory([{ id: "billing", label: "Worker 10" }, { id: "shipping", label: "Worker 2" }]);
    const view = render(<LogsPanel frames={frames} agentDirectory={names} />);
    const select = view.getByTestId("logs-agent-filter") as HTMLSelectElement;
    expect(Array.from(select.options, option => option.value)).toEqual(["", "shipping", "billing"]);
    fireEvent.change(select, { target: { value: "billing" } });
    view.rerender(<LogsPanel frames={frames.filter(frame => frame.identity === "shipping")} agentDirectory={names} />);
    expect(select.value).toBe("billing");
    expect(select.selectedOptions[0].textContent).toBe("Worker 10 (0)");
    expect(rows(view.container)).toHaveLength(0);
    fireEvent.change(select, { target: { value: "" } });
    expect(rows(view.container)).toHaveLength(2);
  });

  it("filters by level, agent and a range picked from the strip", () => {
    const view = render(<LogsPanel frames={frames} agentDirectory={directory} />);
    fireEvent.click(view.getByTestId("logs-level:error"));
    expect(rows(view.container).map((row) => row.getAttribute("data-testid"))).toEqual(["log-line:failed"]);
    expect(view.getByTestId("logs-severity-strip").querySelector("svg")?.getAttribute("aria-label"))
      .toMatch(/1 event over .*0 warnings, 1 error/);
    fireEvent.click(view.getByTestId("logs-level:all"));
    const agent = view.getByTestId("logs-agent-filter");
    expect(agent.tagName).toBe("SELECT");
    fireEvent.change(agent, { target: { value: "billing" } });
    expect(rows(view.container).length).toBe(2);
    expect(view.getByTestId("logs-summary").textContent).toContain("2 of 4 events");
    expect(view.getByTestId("logs-summary").textContent).not.toMatch(/warning|error/);
    fireEvent.change(agent, { target: { value: "" } });
    const toggle = view.getByRole("button", { name: "Show chart" });
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    // Keyboard on the strip: Space picks the focused bin as the range.
    const strip = view.getByTestId("logs-severity-strip").querySelector("svg")!;
    fireEvent.focus(strip);
    fireEvent.keyDown(strip, { key: "Home" });
    fireEvent.keyDown(strip, { key: " " });
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(view.getByTestId("logs-range")).toBeTruthy();
    expect(rows(view.container).length).toBe(1);
    fireEvent.click(view.getByRole("button", { name: /Clear the time range/ }));
    expect(view.queryByTestId("logs-range")).toBeNull();
    expect(rows(view.container).length).toBe(4);
  });

  it("matches the selected bin at internal boundaries and includes the end of the last bin", () => {
    const clock = vi.spyOn(Date, "now").mockReturnValue(NOW);
    const events = [0, 1, 59, 60].map((second): ConsoleFrame => ({
      id: String(second), identity: "billing", event: "interaction_complete",
      timestampMs: at(60 - second), data: { result: String(second) },
    })).reverse();
    try {
      const view = render(<LogsPanel frames={events} agentDirectory={directory} />);
      const strip = view.getByTestId("logs-severity-strip").querySelector("svg")!;
      const selected = () => rows(view.container).map(row => row.getAttribute("data-testid"));
      fireEvent.keyDown(strip, { key: "Home" });
      fireEvent.keyDown(strip, { key: " " });
      expect(selected()).toEqual(["log-line:0"]);
      const range = view.getByTestId("logs-range");
      expect(range.title).toBe(`Clear the time range ${range.textContent}`);
      expect(range.textContent).toMatch(/\d\d:\d\d:\d\d-\d\d:\d\d:\d\d/);
      fireEvent.keyDown(strip, { key: "End" });
      fireEvent.keyDown(strip, { key: " " });
      expect(selected()).toEqual(["log-line:60", "log-line:59"]);
    } finally {
      clock.mockRestore();
    }
  });

  it("counts late arrivals once while paused, holds the same row, and jumps back to live", () => {
    const view = render(<LogsPanel frames={frames} agentDirectory={directory} />);
    const stream = view.container.querySelector<HTMLElement>(".logs__stream")!;
    stream.scrollTop = 470;
    fireEvent.scroll(stream);
    fireEvent.click(view.getByTestId("logs-follow"));
    const updated = { ...frames[0], frameVersion: 3, timestampMs: at(1) };
    const arrival = (id: string, time: number): ConsoleFrame => ({
      id, identity: "shipping", event: "interaction_complete", runId: id, interactionId: id,
      timestampMs: time, data: { result: id },
    });
    const late = arrival("late", at(175));
    const same = arrival("same", frames[0].timestampMs!);
    view.rerender(<LogsPanel frames={[same, updated, late, ...frames]} historyFrames={[late]} agentDirectory={directory} />);
    expect(view.getByTestId("logs-follow").textContent).toContain("2 new");
    expect(view.queryByTestId("log-line:late")).toBeNull();
    expect(view.queryByTestId("log-line:same")).toBeNull();
    expect(stream.scrollTop).toBe(470);
    const jump = view.getByRole("button", { name: "Resume live updates, 2 new events" });
    jump.focus();
    fireEvent.click(jump);
    expect(document.activeElement).toBe(view.getByTestId("logs-follow"));
    expect(stream.scrollTop).toBe(0);
    expect(view.getByTestId("log-line:late")).toBeTruthy();
    expect(view.getByTestId("log-line:same")).toBeTruthy();
    expect(view.queryByTestId("logs-new")).toBeNull();
  });

  it("offers a jump for new matching events while reading older rows in the live list", () => {
    const view = render(<LogsPanel frames={frames} agentDirectory={directory} />);
    fireEvent.click(view.getByTestId("logs-level:error"));
    const stream = view.container.querySelector<HTMLElement>(".logs__stream")!;
    stream.scrollTop = 260;
    fireEvent.scroll(stream);
    const additional = frames.slice(0, 3).map((frame, i) => ({
      ...frame, id: "new-" + i, runId: "new-" + i, interactionId: "new-" + i, timestampMs: at(1),
    }));
    view.rerender(<LogsPanel frames={[...additional, ...frames]} agentDirectory={directory} />);
    expect(view.getByTestId("logs-new").getAttribute("aria-label")).toBe("Jump to latest, 1 new event");
    expect(view.getByTestId("logs-follow").textContent).toBe("Pause");
    view.getByTestId("logs-new").focus();
    fireEvent.click(view.getByTestId("logs-new"));
    expect(document.activeElement).toBe(view.getByTestId("logs-follow"));
    expect(stream.scrollTop).toBe(0);
    expect(view.queryByTestId("logs-new")).toBeNull();
  });

  it("keeps the complete snapshot at pause time when the internal filter changes", () => {
    const token = (id: string): ConsoleFrame => ({
      id, identity: "billing", event: "text_delta", timestampMs: at(1), data: { delta: id },
    });
    let detailed = [...frames, token("before")];
    const historyFrames = (include: boolean) => include ? detailed : frames;
    const view = render(<LogsPanel frames={[]} historyFrames={historyFrames} agentDirectory={directory} />);
    expect(view.queryByTestId("log-line:before")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Pause live updates" }));
    detailed = [...detailed, token("after")];
    fireEvent.click(view.getByTestId("logs-menu"));
    fireEvent.click(view.getByTestId("logs-menu:internal"));
    expect(view.getByTestId("log-line:before")).toBeTruthy();
    expect(view.queryByTestId("log-line:after")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: /^Resume live updates/ }));
    expect(view.getByTestId("log-line:after")).toBeTruthy();
    window.localStorage.removeItem("meta-console-logs-internal:default");
  });

  it("expands an interaction without regrouping history and updates only changed group summaries", () => {
    window.localStorage.setItem("meta-console-logs-group:default", "on");
    try {
      const view = render(<LogsPanel frames={frames} agentDirectory={directory} />);
      const regroup = vi.spyOn(logs, "groupByInteraction");
      const group = view.getByTestId("logs-group:turn-b");
      fireEvent.click(within(group).getByRole("button"));
      const regroupings = regroup.mock.calls.length;
      const times = vi.spyOn(logs, "formatLogTime");
      const extra = { ...frames[1], id: "retry", timestampMs: at(1), data: { name: "retry", id: "call-2" } };
      view.rerender(<LogsPanel frames={[extra, ...frames]} agentDirectory={directory} />);
      expect(group.textContent).toContain("3 events");
      expect(view.getByTestId("log-line:retry")).toBeTruthy();
      // Format the new event and its group.
      expect({ regroupings, times: times.mock.calls.length }).toEqual({ regroupings: 0, times: 2 });
    } finally {
      window.localStorage.removeItem("meta-console-logs-group:default");
    }
  });

  it("groups a turn's events by interaction", () => {
    window.localStorage.setItem("meta-console-logs-group:default", "on");
    const view = render(<LogsPanel frames={frames} agentDirectory={directory} />);
    const group = view.getByTestId("logs-group:turn-b");
    expect(group.textContent).toContain("2 events");
    expect(rows(view.container).length).toBe(0);
    fireEvent.click(within(group).getByRole("button"));
    expect(rows(view.container).length).toBe(2);
    window.localStorage.removeItem("meta-console-logs-group:default");
  });
});
