import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SignalsRail } from "./SignalsRail";
import { ActivityLedgerProvider, createActivityLedger } from "../lib/activity-ledger";
import { ConsoleNavigationProvider } from "../../../packages/console-components/src/panel-kit";
import type { ConsoleFrame } from "../types";

afterEach(() => { cleanup(); });

// A control inside another control: a button or link in a button, or in
// an element that claims the button role.
const NESTED_CONTROLS = [
  "button button", "button a", "button [role='button']",
  "[role='button'] button", "[role='button'] a", "[role='button'] [role='button']",
].join(", ");

const now = Date.now();
const frames: ConsoleFrame[] = [
  {
    id: "reply",
    event: "interaction_complete",
    identity: "incident-commander",
    interactionId: "turn-1",
    timestampMs: now,
    data: { result: "Worker created successfully." },
  },
  {
    id: "prompt",
    event: "user_input",
    identity: "incident-commander",
    interactionId: "turn-1",
    timestampMs: now - 1_000,
    data: { content: "Create a worker." },
  },
  {
    id: "mem-quarantine",
    event: "memory.write.quarantined",
    identity: "distiller",
    timestampMs: now - 2_000,
    data: { realm: "default", author: "agent", reason: "low trust source" },
  },
];

describe("Signals rail rows", () => {
  it("keeps a signal's events and Memory pivot beside its label button, never inside it", () => {
    const onSelect = vi.fn();
    const view = render(<SignalsRail frames={frames} collapsed={false} onSelect={onSelect} />);

    const group = view.getByTestId("signal:interaction:turn-1");
    expect(group.getAttribute("role") === null).toBe(true);
    expect(group.getAttribute("tabindex") === null).toBe(true);
    const open = within(group).getByRole("button", { name: /Turn activity/ });
    expect(open.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(open);
    expect(open.getAttribute("aria-expanded")).toBe("true");
    const events = group.querySelectorAll<HTMLButtonElement>(".signal__event");
    expect(events.length).toBe(2);
    expect(view.container.querySelectorAll(NESTED_CONTROLS).length).toBe(0);

    // An event opens its frame and leaves the group open; a click elsewhere
    // on the row folds it, like the label.
    fireEvent.click(events[0]);
    expect(onSelect.mock.calls.length).toBe(1);
    expect(open.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(group.querySelector(".signal__detail") as HTMLElement);
    expect(open.getAttribute("aria-expanded")).toBe("false");

    const memory = Array.from(view.container.querySelectorAll<HTMLElement>('[data-testid^="signal:"]'))
      .find((row) => (row.textContent || "").includes("Memory write quarantined"));
    expect(memory !== undefined).toBe(true);
    const pivot = within(memory as HTMLElement).getByTestId("signal-memory-pivot");
    const label = within(memory as HTMLElement).getByRole("button", { name: /Memory write quarantined/ });
    expect(label.contains(pivot)).toBe(false);
    fireEvent.click(pivot);
    expect(onSelect.mock.calls.length).toBe(2);
    expect(onSelect.mock.calls[1][0].id).toBe("mem-quarantine");
    expect(view.container.querySelectorAll(NESTED_CONTROLS).length).toBe(0);
  });
});

describe("Signals lead somewhere", () => {
  it("only offers actions that have a destination and returns from empty filters", () => {
    const view = render(<SignalsRail frames={frames} collapsed={false} />);
    const memory = view.getByTestId("signal:single:mem-quarantine");
    expect(within(memory).queryByRole("button", { name: /Memory write quarantined/ })).toBeNull();
    const list = view.container.querySelector<HTMLElement>(".rail__list")!;
    list.scrollTop = 320;
    fireEvent.scroll(list);
    fireEvent.click(view.getByRole("button", { name: "Back to latest" }));
    expect(list.scrollTop).toBe(0);
    expect(list.contains(document.activeElement)).toBe(true);
    list.scrollTop = 220;
    fireEvent.click(view.getByTestId("signals-filter:critical"));
    expect(list.scrollTop).toBe(0);
    fireEvent.click(view.getByRole("button", { name: "Show all signals" }));
    expect(view.getByTestId("signal:interaction:turn-1")).toBeTruthy();
  });

  it("a memory link does not turn unrelated events into empty buttons", () => {
    const onOpenMemory = vi.fn();
    const view = render(<SignalsRail frames={frames} collapsed={false} onOpenMemory={onOpenMemory} />);
    fireEvent.click(view.getByRole("button", { name: /Turn activity/ }));
    expect(view.container.querySelectorAll("button.signal__event").length).toBe(0);
    fireEvent.click(view.getByTestId("signal-memory-pivot"));
    expect(onOpenMemory).toHaveBeenCalledTimes(1);
    expect(onOpenMemory.mock.calls[0][0].id).toBe("mem-quarantine");
  });

  it("counts the events in the pulse independently of grouped signals and lets the keyboard inspect a minute", () => {
    const clock = Date.UTC(2026, 9, 31, 16, 5, 23);
    vi.useFakeTimers();
    vi.setSystemTime(clock);
    try {
      const ledger = createActivityLedger({ now: () => clock, notifyMs: 0 });
      ledger.ingestMany([0, 1, 1, 14, 15].map((minutes, i) => ({
        id: "ev-" + i, event: "member_ready", identity: "member-7", timestampMs: clock - minutes * 60_000, data: {},
      })));
      const view = render(
        <ActivityLedgerProvider ledger={ledger}>
          <SignalsRail frames={[]} collapsed={false} />
        </ActivityLedgerProvider>,
      );
      expect(view.container.querySelector(".rail__sub")?.textContent).toBe("4 events in 15m");
      const pulse = within(view.getByTestId("signals-pulse")).getByRole("img");
      expect(pulse).toHaveAttribute("tabindex", "0");
      fireEvent.focus(pulse);
      expect(pulse.getAttribute("aria-label")).toContain("1 event ·");
      fireEvent.keyDown(pulse, { key: "ArrowLeft" });
      expect(pulse.getAttribute("aria-label")).toContain("2 events ·");
      fireEvent.keyDown(pulse, { key: "Home" });
      expect(pulse.getAttribute("aria-label")).toContain("1 event ·");
      fireEvent.blur(pulse);
      expect(view.container.querySelector(".cc-chart-tip")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("draws the 15-minute pulse and offers Review on an approval waiting for a decision", () => {
    const onOpenApproval = vi.fn();
    const approvals = [{ pendingId: "pending-1", action: "Refund 1,240 EUR on order 77310", actorId: "billing", status: "pending", createdAtMs: now - 60_000, deadlineAtMs: now + 3_600_000 }];
    const view = render(<SignalsRail frames={frames} collapsed={false} approvals={approvals} onOpenApproval={onOpenApproval} />);
    expect(view.getByTestId("signals-pulse")).toBeTruthy();
    const approval = view.getByTestId("signal:single:approval:pending-1");
    expect(approval.getAttribute("data-sev")).toBe("warning");
    expect(approval.textContent).toContain("Approval requested");
    expect(approval.textContent).toContain("Refund 1,240 EUR on order 77310");
    fireEvent.click(within(approval).getByRole("button", { name: "Review" }));
    expect(onOpenApproval).toHaveBeenCalledWith("pending-1");
    expect(view.container.querySelectorAll(NESTED_CONTROLS).length).toBe(0);
  });

  it("searches unmounted requests by agent, risk tier and action without searching private fields", () => {
    const approvals = Array.from({ length: 174 }, (_, i) => ({
      pendingId: "id-" + i, action: "publish-preview", actionId: "publish-preview",
      actorId: "identity:transfer-worker-" + i, riskTier: i === 167 ? "r3" : "r1",
      createdAtMs: now - 1000 * i, secret: "excluded",
    }));
    const onOpenApproval = vi.fn();
    const view = render(<SignalsRail frames={[]} collapsed={false} approvals={approvals} onOpenApproval={onOpenApproval} />);
    const search = view.getByRole("searchbox", { name: "Search signals" });
    expect(view.container.querySelectorAll(".signal").length).toBeLessThan(30);
    expect(view.queryByTestId("signal-review:id-167")).toBeNull();
    fireEvent.change(search, { target: { value: "Transfer High preview 167" } });
    const row = view.getByTestId("signal:single:approval:id-167");
    expect(row.getAttribute("aria-setsize")).toBe("1");
    expect(row.textContent).toContain("High risk · Publish preview");
    expect(view.getByTestId("signals-filter:warning").textContent).toMatch(/Attention\s*1/);
    fireEvent.keyDown(search, { key: "ArrowDown" });
    expect(document.activeElement).toBe(row.querySelector(".signal__hit"));
    fireEvent.click(view.getByTestId("signal-review:id-167"));
    expect(onOpenApproval).toHaveBeenCalledWith("id-167");
    fireEvent.change(search, { target: { value: "excluded" } });
    expect(view.getByText("No signals match this search.")).toBeTruthy();
    fireEvent.keyDown(search, { key: "Escape", isComposing: true });
    expect(view.getByText("No signals match this search.")).toBeTruthy();
    fireEvent.keyDown(search, { key: "Escape" });
    expect(view.queryByText("No signals match this search.")).toBeNull();
  });

  it("keeps route changes readable without an action when Routing is hidden", () => {
    const openPanel = vi.fn();
    const onNavigate = vi.fn();
    const events = [{ id: "route", event: "route_changed", timestampMs: now, data: { reason: "Handoff updated" } }];
    const rail = (routingOffered: boolean) => (
      <ConsoleNavigationProvider value={{ openPanel }}>
        <SignalsRail frames={events} collapsed={false} onNavigate={onNavigate} routingOffered={routingOffered} />
      </ConsoleNavigationProvider>
    );
    const view = render(rail(false));
    fireEvent.click(view.getByText("Handoff updated"));
    expect(view.queryByRole("button", { name: "Open Routing" })).toBeNull();
    expect(onNavigate).not.toHaveBeenCalled();
    expect(openPanel).not.toHaveBeenCalled();
    view.rerender(rail(true));
    fireEvent.click(view.getByRole("button", { name: "Open Routing" }));
    expect(openPanel).toHaveBeenCalledWith("routing");
    expect(onNavigate).toHaveBeenCalledTimes(1);
  });

  it("opens a turn's chat through the console's navigation", () => {
    const openAgent = vi.fn();
    const view = render(
      <ConsoleNavigationProvider value={{ openAgent }}>
        <SignalsRail frames={frames} collapsed={false} />
      </ConsoleNavigationProvider>,
    );
    fireEvent.click(view.getByTestId("signal-open:interaction:turn-1"));
    expect(openAgent).toHaveBeenCalledWith("incident-commander", "chat");
    // The agent's name opens its details.
    fireEvent.click(within(view.getByTestId("signal:interaction:turn-1")).getByRole("button", { name: /Incident commander/ }));
    expect(openAgent).toHaveBeenLastCalledWith("incident-commander", "details");
    expect(view.container.querySelectorAll(NESTED_CONTROLS).length).toBe(0);
  });
});
