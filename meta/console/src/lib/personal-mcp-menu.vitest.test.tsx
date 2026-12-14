import React from "react";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import { createTwoRootGateway, ensureAbortSignalAny } from "./fixtures/two-root-gateway";

let restoreAbort = () => {};
beforeEach(() => {
  restoreAbort = ensureAbortSignalAny();
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  restoreAbort();
});

describe("stock Console personal MCP menu", () => {
  it("binds issuance to the signed-in subject and drops the displayed value on close", async () => {
    const gateway = createTwoRootGateway({ features: ["console_mcp", "console_mcp_personal"] });
    const requests: unknown[] = [];
    const secret = "mcp_pat_" + "s".repeat(43);
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(input) === window.location.origin + "/console/mcp/token") {
        const request = JSON.parse(String(init.body));
        requests.push(request);
        return Response.json(request.action === "issue"
          ? { token: secret, expires_at: Math.floor(Date.now() / 1000) + 600 }
          : { expires_at: null });
      }
      return gateway.fetch(input, init);
    });
    render(<ConsoleApp baseUrl="" />);
    const chip = await screen.findByTestId("identity-chip");
    fireEvent.click(within(chip).getByRole("button"));
    fireEvent.click(await screen.findByRole("button", { name: "Personal MCP token" }));
    fireEvent.click(await screen.findByRole("button", { name: "Generate token" }));
    const input = await screen.findByLabelText("Personal MCP token");
    expect(input).toHaveValue(secret);
    expect(input).toHaveFocus();
    expect(requests).toEqual([
      { action: "status", expected_caller_scope: "caller-operator" },
      { action: "issue", expected_caller_scope: "caller-operator" },
    ]);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.queryByDisplayValue(secret)).toBeNull();
  });
});
