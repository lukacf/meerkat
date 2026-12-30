import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Topbar } from "./Topbar";

const identity = {
  kind: "person", label: "Pat", detail: "Signed in",
  personalMcp: { baseUrl: "", callerScope: "operator-1" },
};
function viewFor(person = identity) {
  const view = render(<Topbar identity={person}
    mobName="Team" mobStatus="running" environment="test" theme="light"
    onToggleTheme={vi.fn()} sidebarCollapsed={false} railCollapsed={false}
    onToggleSidebar={vi.fn()} onToggleRail={vi.fn()} />);
  fireEvent.click(view.getByRole("button", { name: "Pat, Signed in" }));
  return view;
}
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe("Personal MCP tokens", () => {
  it("shows the secret once, checks the caller and revokes it without browser storage", async () => {
    const secret = "mcp_pat_" + "z".repeat(43);
    const actions: string[] = [];
    let expires: number | null = null;
    const fetch = vi.fn(async (url: string, init: RequestInit) => {
      expect(url).toBe(window.location.origin + "/console/mcp/token");
      expect(init).toMatchObject({
        method: "POST", credentials: "same-origin", mode: "same-origin", redirect: "error", cache: "no-store",
        headers: { "content-type": "application/json", "x-meerkat-console": "personal-mcp" },
      });
      const { action, expected_caller_scope } = JSON.parse(String(init.body));
      expect(expected_caller_scope).toBe("operator-1");
      actions.push(action);
      if (action === "issue") expires = Math.floor(Date.now() / 1000) + 3600;
      if (action === "revoke") expires = null;
      return Response.json({ expires_at: expires, ...(action === "issue" ? { token: secret } : {}) });
    });
    vi.stubGlobal("fetch", fetch);
    const view = viewFor();
    fireEvent.click(view.getByRole("button", { name: "Personal MCP token" }));
    fireEvent.click(await view.findByRole("button", { name: "Generate token" }));
    expect(await view.findByLabelText("Personal MCP token")).toHaveValue(secret);
    expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(secret);
    fireEvent.keyDown(view.getByTestId("identity-popover"), { key: "Escape" });
    expect(view.queryByDisplayValue(secret)).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Pat, Signed in" }));
    fireEvent.click(view.getByRole("button", { name: "Personal MCP token" }));
    fireEvent.click(await view.findByRole("button", { name: "Revoke token" }));
    expect(await view.findByRole("button", { name: "Generate token" })).toBeEnabled();
    expect(actions).toEqual(["status", "issue", "status", "revoke"]);
    expect(view.queryByDisplayValue(secret)).toBeNull();
  });

  it("exposes no credential controls for a shared account or another gateway", () => {
    const view = viewFor({ ...identity, kind: "token_principal" });
    expect(view.queryByText("Personal MCP token")).toBeNull();
    cleanup();
    expect(viewFor({ ...identity, personalMcp: { ...identity.personalMcp, baseUrl: "https://remote.example.test" } }).queryByText("Personal MCP token")).toBeNull();
  });

  it("never renders a failed response body", async () => {
    vi.stubGlobal("fetch", async () => new Response("private server text", { status: 403 }));
    const view = viewFor();
    fireEvent.click(view.getByRole("button", { name: "Personal MCP token" }));
    expect(await view.findByRole("alert")).toHaveTextContent("Could not confirm token status");
    expect(view.queryByText(/private server/)).toBeNull();
  });
});
