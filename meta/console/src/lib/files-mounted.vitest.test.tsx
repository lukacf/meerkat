import React from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CONSOLE_RPC_METHODS } from "./contract";
import { ConsoleApp } from "../ConsoleApp";
import { createTwoRootGateway, ensureAbortSignalAny } from "./fixtures/two-root-gateway";

let restore: () => void;
beforeEach(() => {
  restore = ensureAbortSignalAny();
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  restore();
});

describe("Files in the stock Console", () => {
  it("opens the offered view using the current person, even with other teams mounted", async () => {
    const gateway = createTwoRootGateway({ experience: { files: { available: true, can_manage: false } } });
    const requests: unknown[] = [];
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(input).includes("/console/files/v1/")) {
        requests.push({ path: String(input), caller: new Headers(init.headers).get("X-Meerkat-Expected-Caller-Scope") });
        return Response.json(String(input).endsWith("/list")
          ? { files: [] }
          : { logical_bytes: 0, physical_bytes: 0, pending_bytes: 0, reclaimable_bytes: 0 });
      }
      return gateway.fetch(input, init);
    });
    render(<ConsoleApp baseUrl="" />);
    fireEvent.click(await screen.findByTestId("nav:files"));
    await screen.findByText("No files to show.");
    expect(screen.queryByRole("button", { name: "Upload" })).toBeNull();
    expect(requests).toEqual([
      { path: "/console/files/v1/list", caller: "caller-operator" },
      { path: "/console/files/v1/usage", caller: "caller-operator" },
    ]);
  });
  it("opens the matching order from a report on the launch team", async () => {
    const order = {
      id: "order-1", version: 3, state: "closed", kind: "assign", standing: "current",
      subject: { proposed: { title: "Generate totals" } },
      closure: { outcome: "completed", result: "Grouped totals" },
    };
    const gateway = createTwoRootGateway({
      methods: Object.values(CONSOLE_RPC_METHODS),
      features: ["work_orders.v1"],
      experience: {
        files: { available: true, can_manage: false },
        workgraph: { available: true, can_view: true, can_manage: true },
      },
      workOrders: { launch: [order], hosted: "unavailable" },
    });
    const version = {
      file: { realm: "home", artifact_id: "report", revision: 3 },
      filename: "report.bin", media_type: "application/octet-stream", size_bytes: 3,
      sha256: "f".repeat(64), created_at_ms: 1000, origin: "worker",
      owner: { kind: "human", id: "user", qualification: { kind: "qualified", trust_domain_id: "home" } },
      sources: [], rights: ["read"], can_delete: false, can_manage_grants: false,
      can_create_version: false, work_order_id: order.id,
    };
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(input).includes("/console/files/v1/")) {
        if (String(input).endsWith("/stat")) return Response.json(version);
        if (String(input).endsWith("/usage")) return Response.json({
          logical_bytes: 0, physical_bytes: 0, pending_bytes: 0, reclaimable_bytes: 0,
        });
        return Response.json({ files: [version] });
      }
      return gateway.fetch(input, init);
    });
    render(<ConsoleApp baseUrl="" />);
    fireEvent.click(await screen.findByTestId("nav:files"));
    fireEvent.click(await screen.findByText("report.bin"));
    fireEvent.click(await screen.findByRole("button", { name: order.id }));
    expect((await screen.findByTestId("work-order-detail-result")).textContent).toContain("Grouped totals");
  });
  it("keeps Files off an older gateway", async () => {
    vi.stubGlobal("fetch", createTwoRootGateway().fetch);
    render(<ConsoleApp baseUrl="" />);
    await screen.findByTestId("identity-chip");
    expect(screen.queryByTestId("nav:files")).toBeNull();
  });
});
