import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  expirationFor, mcpAvailability, mcpEndpoint, presets, type Inventory, type McpAvailability, type McpToken,
} from "../../lib/personal-mcp";
import { Topbar } from "../Topbar";
import { McpAccessDialog } from "./McpAccessDialog";
import { Connection } from "./Connection";

const secret = "mcp_pat_" + "Z".repeat(43);
const now = Math.floor(Date.now() / 1000);
const url = new URL("/ops/console/mcp", window.location.href);
const owner = { callerScope: "pat", baseUrl: "/ops", availability: "scoped" as const };
const button = (name: string) => screen.getByRole("button", { name });
const click = (name: string) => fireEvent.click(button(name));
const change = (name: string, value: string) => fireEvent.change(screen.getByLabelText(name), { target: { value } });
function token(fields: Partial<McpToken>): McpToken {
  return {
    id: "original", name: "Desktop", permissions: ["agents_read"], status: "active",
    created_at: now - 60, expires_at: null, revoked_at: null, last_used_at: null, ...fields,
  };
}
function list(tokens: McpToken[] = [], extra?: Partial<Inventory>) {
  return Response.json({ tokens, durable: true, legacy_expires_at: null, ...extra });
}
function open(availability: McpAvailability = "scoped", endpoint: URL | null = url) {
  return render(<McpAccessDialog owner={{ ...owner, availability }} endpoint={endpoint} user="Pat" onClose={vi.fn()} />);
}
function server(...responses: Response[]) {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => responses.shift() ?? Promise.reject(new Error(secret)));
  vi.stubGlobal("fetch", fetch);
  return fetch;
}
async function start() {
  await screen.findByText("No personal tokens yet");
  click("New token");
  change("Token name", "  Research  ");
}
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("MCP access", () => {
  it("only sends credentials to a secure, local, prefix-preserving endpoint", () => {
    expect(mcpEndpoint("/ops///")?.href).toBe(url.href);
    expect(mcpEndpoint("//other.example")).toBeNull();
    expect(mcpEndpoint("/ops?key=x")).toBeNull();
    expect(mcpEndpoint("/ops#private")).toBeNull();
    expect(mcpEndpoint(window.location.origin.replace("://", "://pat:test@"))).toBeNull();
    expect(mcpAvailability([])).toBe("disabled");
    expect(mcpAvailability(["console_mcp"])).toBe("restricted");
    expect(mcpAvailability(["console_mcp", "console_mcp_personal"])).toBe("legacy");
    expect(mcpAvailability(["console_mcp", "console_mcp_personal", "console_mcp_scoped"])).toBe("scoped");
  });

  it.each([
    ["restricted", /does not offer personal tokens/],
    ["disabled", /MCP is off/],
    ["unknown", /Could not check/],
    ["scoped", /HTTPS or localhost/],
  ] as const)("explains %s availability before any network access", (availability, message) => {
    const fetch = server();
    open(availability, availability === "scoped" ? null : url);
    expect(screen.getByText(message)).toBeVisible();
    expect(screen.queryByText("New token")).toBeNull();
    expect(fetch).not.toHaveBeenCalled();
  });

  it("offers combinations within the token's permissions and keeps both clients in sync", () => {
    render(<Connection endpoint={url.href} permissions={["messages_send", "agents_read", "approvals_read"]} expanded />);
    expect(screen.getByText("Agents + conversations")).toBeInTheDocument();
    expect(screen.queryByText("WorkGraph + approvals")).toBeNull();
    const example = () => screen.getByLabelText("Client configuration example").textContent ?? "";
    expect(example()).not.toContain("X-Meerkat-MCP-Areas");
    change("Show tools", "agents,conversations");
    expect(example()).toContain('"X-Meerkat-MCP-Areas" = "agents,conversations"');
    click("VS Code");
    expect(JSON.parse(example()).servers.meerkat.headers["X-Meerkat-MCP-Areas"]).toBe("agents,conversations");
    change("Show tools", "");
    expect(example()).not.toContain("X-Meerkat-MCP-Areas");
  });

  it("loads, redacts failed replies and retries without changing credentials", async () => {
    const fetch = server(Response.json({ error: secret }, { status: 401 }), list([], { durable: false }));
    open();
    expect(screen.getByText("Loading tokens…")).toBeVisible();
    expect(button("New token")).toBeDisabled();
    expect(await screen.findByRole("alert")).toHaveTextContent("Sign in again");
    expect(document.body.innerHTML).not.toContain(secret);
    click("Retry");
    expect(await screen.findByText(/keeps tokens in memory/)).toBeVisible();
    expect(button("New token")).toBeEnabled();
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("pauses token actions during refresh and removes the previous account's inventory on refusal", async () => {
    server(list([token({})]), new Response(null, { status: 409 }), list([]));
    open();
    fireEvent.click(await screen.findByText("Desktop"));
    expect(button("Rotate token")).toBeEnabled();
    click("Refresh tokens");
    expect(button("Rotate token")).toBeDisabled();
    expect(button("Revoke")).toBeDisabled();
    expect(await screen.findByRole("alert")).toHaveTextContent("Your account changed");
    expect(screen.queryByText("Desktop")).not.toBeInTheDocument();
    expect(button("New token")).toBeDisabled();
    click("Retry");
    expect(await screen.findByText("No personal tokens yet")).toBeVisible();
  });

  it("defaults to read-only for an hour, checks a custom date, reviews dangerous access and hides the secret", async () => {
    const date = new Date(Date.now() + 86400_000);
    const localDate = new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
    const seconds = Date.parse(localDate) / 1000;
    const fetch = server(list(), Response.json({ id: "new", token: secret, created_at: now, expires_at: seconds }), list());
    open();
    await start();
    expect(screen.getByLabelText("Expiration")).toHaveValue("3600");
    expect(button("Read only")).toHaveAttribute("aria-pressed", "true");
    change("Expiration", "custom");
    expect(button("Review access")).toBeDisabled();
    const dateField = screen.getByLabelText(/Expires at/);
    fireEvent.change(dateField, { target: { value: "2020-01-01T10:00" } });
    expect(screen.getByText(/Choose a future time/)).toBeVisible();
    expect(button("Review access")).toBeDisabled();
    fireEvent.change(dateField, { target: { value: localDate } });
    click("Full access");
    click("Custom");
    const approvalRead = screen.getByRole("checkbox", { name: "Requests and decisions, Read approvals" });
    fireEvent.click(approvalRead);
    expect(screen.getByText(/Add Read approvals to see quarantined memories/)).toBeVisible();
    fireEvent.click(approvalRead);
    expect(screen.queryByText(/Add Read approvals/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("Change links"));
    expect(screen.getByText(/Connecting agents/)).toBeVisible();
    fireEvent.click(screen.getByLabelText("Change links"));
    expect(screen.queryByText(/Connecting agents/)).not.toBeInTheDocument();
    click("Review access");
    expect(screen.getByText("Research")).toBeVisible();
    expect(screen.getByText(/approve or reject requests/)).toBeVisible();
    expect(fetch).toHaveBeenCalledTimes(1);
    click("Create token");
    await screen.findByText("Token created");
    const [target, init] = fetch.mock.calls[1]!;
    expect(target).toBe(url.href + "/token");
    expect(init).toMatchObject({
      mode: "same-origin", credentials: "same-origin", redirect: "error", referrerPolicy: "no-referrer", cache: "no-store",
      headers: { "content-type": "application/json", "x-meerkat-console": "personal-mcp" },
    });
    const body = JSON.parse(String(init.body));
    expect(body).toMatchObject({ name: "Research", action: "create", expected_caller_scope: "pat",
      expiration: { kind: "at", epoch_seconds: seconds } });
    expect(body.permissions.sort()).toEqual([...presets.full].sort());
    expect(document.body.innerHTML).not.toContain(secret);
    click("Reveal");
    expect(screen.getByLabelText("Personal MCP token")).toHaveValue(secret);
    click("Hide");
    expect(screen.queryByDisplayValue(secret)).toBeNull();
    click("Done");
    await screen.findByText("No personal tokens yet");
    expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(secret);
    expect(expirationFor("custom", new Date(Date.now() + 367 * 86400_000).toISOString())).toBeUndefined();
  });

  it("does not automatically retry creation when the gateway response cannot be trusted", async () => {
    const fetch = server(list(), Response.json({ token: secret }), list([token({ name: "Research" })]));
    open();
    await start();
    change("Token name", secret);
    expect(button("Review access")).toBeDisabled();
    change("Token name", "Research");
    click("Review access");
    click("Create token");
    expect(await screen.findByRole("alert")).toHaveTextContent("Check the token list");
    expect(button("Create token")).toBeDisabled();
    expect(document.body.innerHTML).not.toContain(secret);
    click("Check tokens");
    expect(await screen.findByText("Research")).toBeVisible();
    expect(fetch.mock.calls.map(([,init]) => JSON.parse(String(init.body)).action)).toEqual(["list", "create", "list"]);
  });

  it("identifies same-name credentials and keeps a custom cutoff when rotating", async () => {
    const cutoff = Math.floor((now + 5 * 86400) / 60) * 60;
    server(list([
      token({ name: "Desktop", id: "cafe-f00d0001", expires_at: cutoff }),
      token({ name: "Desktop", id: "cafe-f00d0002", expires_at: cutoff }),
    ]));
    open();
    const id = await screen.findByText("…f00d0002");
    expect(screen.getByText("…f00d0001")).toBeVisible();
    fireEvent.click(id);
    fireEvent.click(within(id.closest("li")!).getByRole("button", { name: "Rotate token" }));
    expect(screen.getByLabelText("Expiration")).toHaveValue("custom");
    const localDate = (screen.getByLabelText(/Expires at/) as HTMLInputElement).value;
    expect(expirationFor("custom", localDate)).toEqual({ kind: "at", epoch_seconds: cutoff });
  });

  it("distinguishes expired, restricted, legacy and revoked credentials and can copy an expired grant", async () => {
    server(list([
      token({ name: "Old", expires_at: now - 30, status: "expired" }),
      token({ id: "revoked", name: "Retired", status: "revoked", revoked_at: now - 2 }),
      token({ id: "blocked", name: "Blocked", status: "restricted" }),
    ], { legacy_expires_at: now + 300 }));
    open();
    await screen.findByText("Legacy token");
    for (const word of ["Expired", "Restricted", "Revoked"]) expect(screen.getByText(word)).toBeVisible();
    fireEvent.click(screen.getByText("Old"));
    fireEvent.click(within(screen.getByText("Old").closest("li")!).getByRole("button", { name: "Create similar" }));
    expect(screen.getByText("New personal token")).toBeVisible();
    expect(screen.getByLabelText("Token name")).toHaveValue("Old");
    expect(screen.queryByText(/the old token/)).toBeNull();
  });

  it("rotates without revoking until confirmed, then reloads the new and old rows", async () => {
    const original = token({});
    const fetch = server(list([original]), Response.json({ id: "new", token: secret, created_at: now, expires_at: null }),
      Response.json({ id: "original", revoked_at: now }),
      list([token({ id: "new" }), token({ status: "revoked", revoked_at: now })]));
    open();
    fireEvent.click(await screen.findByText("Desktop"));
    click("Rotate token");
    expect(screen.getByLabelText("Expiration")).toHaveValue("never");
    click("Review access");
    click("Create token");
    fireEvent.click(await screen.findByRole("button", { name: "Revoke old token" }));
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(document.body.innerHTML).not.toContain(secret);
    click("Revoke token");
    expect(await screen.findByText("Revoked")).toBeVisible();
    expect(screen.getByText("Active")).toBeVisible();
    expect(screen.getAllByText("Desktop")).toHaveLength(2);
    expect(JSON.parse(String(fetch.mock.calls[2]![1].body))).toEqual({
      action: "revoke_named", id: original.id, expected_caller_scope: owner.callerScope,
    });
  });

  it("aborts pending creation and clears the dialog on a caller switch", async () => {
    const fetch = vi.fn(async (_url: string, _init: RequestInit) => new Promise<Response>(() => {}))
      .mockResolvedValueOnce(list());
    vi.stubGlobal("fetch", fetch);
    const bar = (scope: string) => <Topbar
      identity={{ kind: "person", label: scope, detail: "Signed in", personalMcp: { ...owner, callerScope: scope } }}
      mobName="Team" mobStatus="running" environment="test" theme="light"
      onToggleTheme={vi.fn()} sidebarCollapsed={false} railCollapsed={false}
      onToggleSidebar={vi.fn()} onToggleRail={vi.fn()} />;
    const view = render(bar("Pat"));
    click("Pat, Signed in");
    click("MCP access");
    await start();
    click("Review access");
    click("Create token");
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2));
    view.rerender(bar("Rae"));
    expect(fetch.mock.calls[1]![1].signal?.aborted).toBe(true);
    expect(screen.queryByText("Creating…")).toBeNull();
  });
});
