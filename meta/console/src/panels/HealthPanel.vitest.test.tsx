import { fireEvent, render, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { identityStateLabel, type IdentityStatusRow } from "@console-core";
import { ActivityLedgerProvider, createActivityLedger } from "../lib/activity-ledger";
import { HealthPanel } from "./HealthPanel";

describe("Health observations", () => {
  it("keeps missing health distinct from zero through a failed retry and recovery", async () => {
    const onRetry = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce([]);
    const props = { stateLabel: identityStateLabel, onRetry };
    const view = render(<HealthPanel {...props} identities={undefined} />);
    expect(view.getByRole("status").textContent).toContain("Agent health is unavailable");
    expect(view.queryByTestId("health-summary:agents")).toBeNull();
    expect(view.queryByText("No agents to report on yet")).toBeNull();
    const retry = view.getByRole("button", { name: "Retry" });
    fireEvent.click(retry);
    expect((retry as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(retry);
    expect(onRetry).toHaveBeenCalledTimes(1);
    await view.findByText(/Couldn’t refresh health/);
    fireEvent.click(retry);
    await view.findByRole("button", { name: "Retry" });
    expect(onRetry).toHaveBeenCalledTimes(2);
    expect(view.queryByTestId("health-summary:agents")).toBeNull();

    view.rerender(<HealthPanel {...props} identities={[]} team={{ running: null, unobserved: { reason: "not_observed", fields: ["running"] } }} />);
    expect(view.getByTestId("health-summary:agents").textContent).toBe("0 agents");
    expect(view.getByText("No agents to report on yet")).toBeTruthy();
    expect(view.queryByRole("button", { name: "Retry" })).toBeNull();

    view.rerender(<HealthPanel {...props} identities={[]} team={{ running: true, unobserved: { reason: "refresh_pending", fields: ["identities"] } }} />);
    expect(view.queryByTestId("health-summary:agents")).toBeNull();
    expect(view.getByTestId("health-summary:team").textContent).toBe("team running");
  });

  it("reads only visible card trends and ranks the full hourly view once across pages", () => {
    const now = () => Date.UTC(2026, 10, 2, 12);
    const ledger = createActivityLedger({ now, notifyMs: 0 });
    const series = vi.spyOn(ledger, "series");
    const totals = vi.spyOn(ledger, "totals");
    const identities = Array.from({ length: 520 }, (_, index): IdentityStatusRow => ({
      identity: `worker-${index}`, display_name: `Worker ${String(index).padStart(3, "0")}`,
      state: "active", addressability: "addressable", labels: {},
    }));
    ledger.ingest({ id: "recent", event: "user_input", identity: "worker-519", timestampMs: now() - 60_000, data: {} });
    const view = render(
      <ActivityLedgerProvider ledger={ledger}>
        <HealthPanel identities={identities} stateLabel={identityStateLabel} now={now} />
      </ActivityLedgerProvider>,
    );
    expect(series).toHaveBeenCalledTimes(24);
    expect(series.mock.calls.every(([, metric]) => metric === "events")).toBe(true);
    expect(view.queryByTestId("health-identity:worker-519")).toBeNull();

    series.mockClear();
    fireEvent.change(view.getByTestId("health-search"), { target: { value: "worker-519" } });
    expect(series).toHaveBeenCalledTimes(1);
    expect(series.mock.calls[0][0]).toBe("worker-519");
    fireEvent.click(view.getByTestId("health-clear"));
    series.mockClear();
    fireEvent.click(view.getByTestId("health-view:hourly"));
    const heat = within(view.getByTestId("health-heat"));
    expect(heat.getAllByRole("rowheader")[0].textContent).toBe("Worker 519");
    expect(series).toHaveBeenCalledTimes(520);
    fireEvent.click(view.getByRole("button", { name: "Next agents" }));
    expect(heat.getAllByRole("rowheader")[0].textContent).toBe("Worker 023");
    expect(series).toHaveBeenCalledTimes(520);
    expect(totals).not.toHaveBeenCalled();
  });
});
