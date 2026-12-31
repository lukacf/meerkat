import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ensureAbortSignalAny } from "../lib/fixtures/two-root-gateway";
import { purgeConsoleSendScope } from "../lib/send-attempt-storage";
import { filesClient, type FileVersion } from "../lib/files";
import { MemberPicker } from "./files/Access";
import { FilesPanel } from "./FilesPanel";

const scope = {
  callerScope: "scope/one",
  callerForRequest: async () => "scope/one",
  reportFailure: vi.fn(),
  baseUrl: "/team",
};
const owner = {
  kind: "human", id: "user", qualification: { kind: "qualified", trust_domain_id: "household" },
} as const;
const agent = { ...owner, id: "member/0001", kind: "shared_agent" };
const item: FileVersion = {
  file: { realm: "home", artifact_id: "report", revision: 3 },
  filename: "report.bin", media_type: "application/octet-stream", detected_media_type: null, size_bytes: 3,
  sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
  owner, created_at_ms: 1000, expires_at_ms: null, sources: [{ realm: "home", artifact_id: "statement", revision: 1 }],
  origin: "worker", rights: ["read", "derive", "reshare"], can_delete: true,
  can_manage_grants: true, can_create_version: true, work_order_id: "order-1",
};
const grant = { grant_id: "g1", grantee: agent, rights: ["read"], expires_at_ms: Date.UTC(2099, 0) };
const args = {
  ...scope, agents: [{ label: "Finance", agent_id: "finance", member_id: "mk--finance", kind: "agent", identity: "team:finance" }],
  writable: true,
};
const json = (object: unknown, status = 200) => new Response(JSON.stringify(object), { status });
const signal = () => new AbortController().signal;
const ticket = { upload_id: "u1", attempt: 1 };
const calls: { route: string; body: unknown; init: RequestInit }[] = [];
const routes: Record<string, (body: any) => Response | Promise<Response>> = {};
let restore: () => void;

beforeEach(() => {
  restore = ensureAbortSignalAny();
  calls.length = 0;
  window.sessionStorage.clear();
  Object.assign(routes, {
    list: () => json({ files: [item], next_cursor: null }),
    usage: () => json({ logical_bytes: 1024, physical_bytes: null, pending_bytes: 12, reclaimable_bytes: 0 }),
    stat: () => json(item),
    grants: () => json({ grants: [grant] }),
    versions: () => json({ files: [item], next_cursor: null }),
    revoke: () => json({ revoked: true }),
    delete: () => json({ deleted: true }),
    member: () => json({ principal: agent }),
    share: () => json(grant),
    limits: () => json({ max_chunk_bytes: 2, max_file_bytes: 100 }),
    begin: () => json({ ...ticket, offset: 0 }),
    "chunks/u1/1/0": () => json({ ...ticket, offset: 2 }),
    "chunks/u1/1/2": () => json({ ...ticket, offset: 3 }),
    finalize: () => json(item),
    cancel: () => json({ cancelled: true }),
    range: ({ offset, length }: { offset: number; length: number }) => new Response("abc".slice(offset, offset + length)),
  });
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit) => {
    const route = url.replace(/^\/team\/console\/files\/v1\//, "");
    const body = typeof init.body === "string" ? JSON.parse(init.body) : init.body;
    calls.push({ route, body, init });
    return routes[route](body);
  }));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.clearAllMocks();
  restore();
});

async function detail(writable = true, sendScope?: string) {
  render(<FilesPanel {...args} writable={writable} sendScope={sendScope} />);
  fireEvent.click(await screen.findByRole("button", { name: /report.bin/ }));
  await screen.findByRole("heading", { name: "report.bin" });
}

describe("Files", () => {
  it("uploads a new revision with the selected expiry and a pinned head across a picker focus change", async () => {
    await detail();
    fireEvent.click(screen.getByRole("button", { name: "Upload new version" }));
    fireEvent(window, new Event("focus"));
    const input = { name: "new.bin", size: 3, type: "application/octet-stream",
      slice: (start: number, end: number) => ({ arrayBuffer: async () => new Uint8Array([97, 98, 99]).slice(start, end).buffer }) };
    fireEvent.change(screen.getByLabelText("Choose file"), { target: { files: [input] } });
    fireEvent.change(screen.getByLabelText("Expires at (optional, local time)"), { target: { value: "2098-02-02T10:00" } });
    const committed = { ...item, filename: input.name, file: { ...item.file, revision: 4 } };
    routes.finalize = () => {
      routes.stat = () => json(committed);
      routes.list = () => json({ files: [committed] });
      return json(committed);
    };
    fireEvent.submit(screen.getByLabelText("Choose file").closest("form")!);
    await screen.findByText("Upload complete.");
    routes.usage = () => json({ code: "unavailable" }, 503);
    fireEvent.click(screen.getByText("All files"));
    await screen.findByText("Storage usage · UNREADABLE");
    expect(screen.getByText("new.bin")).toBeTruthy();
    expect(screen.getByText("v4")).toBeTruthy();
    expect(screen.queryByText("0 B")).toBeNull();
    expect(calls.filter(c => c.route === "finalize")).toHaveLength(1);
    expect(calls.find(c => c.route === "begin")?.body).toMatchObject({
      expected_head: item.file, filename: "new.bin", expires_at_ms: new Date("2098-02-02T10:00").getTime(),
    });
  });

  it("preserves an authorized list when storage cannot be measured", async () => {
    routes.usage = () => json({ logical_bytes: -1 });
    render(<FilesPanel {...args} />);
    await screen.findByText("Storage usage · UNREADABLE");
    expect(screen.getByText("report.bin")).toBeTruthy();
    expect(screen.queryByText("0 B")).toBeNull();
  });

  it.each([[403, "denied"], [409, "caller_changed"], [410, "expired"]] as const)(
    "clears the list if usage reports %s %s", async (status, code) => {
      render(<FilesPanel {...args} />);
      await screen.findByText("report.bin");
      routes.usage = () => json({ code }, status);
      fireEvent.click(screen.getByText("Refresh"));
      await screen.findByRole("alert");
      expect(screen.queryByText("report.bin")).toBeNull();
      expect(screen.queryByText(/UNREADABLE/)).toBeNull();
    },
  );

  it("reads only one page, reports unknown storage separately, then pins the selected revision", async () => {
    routes.list = ({ after }) => json({ files: [item], next_cursor: after ? null : item.file });
    render(<FilesPanel {...args} />);
    expect(await screen.findByText("1 KiB")).toBeTruthy();
    expect(screen.getByText("Unmeasured")).toBeTruthy();
    fireEvent.click(screen.getByText("Next page"));
    fireEvent.click(await screen.findByRole("button", { name: /report.bin/ }));
    await screen.findByText(JSON.stringify(item.file));
    expect(screen.getByLabelText("Copy private file reference")).toBeTruthy();
    expect(screen.getByText("order-1")).toBeTruthy();
    expect(calls.filter(c => c.route === "list").at(-1)?.body).toEqual({ limit: 40, after: item.file });
    expect(calls.find(c => c.route === "stat")?.body).toEqual({ file: item.file });
    routes.stat = () => json({ code: "denied", message: "private content" }, 403);
    fireEvent.click(screen.getByRole("button", { name: /statement/ }));
    expect((await screen.findByRole("alert")).textContent).toContain("File unavailable");
    expect(calls.filter(c => c.route === "stat").at(-1)?.body).toEqual({ file: item.sources[0] });
    expect(screen.queryByText(/report.bin|statement|private content|member\/0001/)).toBeNull();
  });

  it("filters a full page locally without reformatting rows on input or unrelated console updates", async () => {
    const files = Array.from({ length: 40 }, (_, i) => ({
      ...item, filename: `Report-${i}.bin`, file: { ...item.file, artifact_id: `report-${i}` },
    }));
    routes.list = () => json({ files });
    const panel = render(<FilesPanel {...args} />);
    const search = await screen.findByRole("searchbox", { name: "Filter this page by name" });
    const format = vi.spyOn(Date.prototype, "toLocaleString");
    panel.rerender(<FilesPanel {...args} agents={[]} />);
    fireEvent.change(search, { target: { value: "report" } });
    fireEvent.change(search, { target: { value: " REPORT-3 " } });
    expect(format).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toHaveTextContent("11 of 40 files on this page");
    expect(screen.queryByText("Report-2.bin")).toBeNull();
    fireEvent.change(search, { target: { value: "absent" } });
    expect(screen.getByRole("status")).toHaveTextContent("No matching files on this page.");
    fireEvent.change(search, { target: { value: "" } });
    expect(screen.getByText("Report-2.bin")).toBeTruthy();
    expect(calls.map(call => call.route)).toEqual(["list", "usage"]);
    routes.stat = () => json(files[3]);
    fireEvent.click(screen.getByText("Report-3.bin"));
    await screen.findByRole("heading", { name: "Report-3.bin" });
    expect(calls.find(call => call.route === "stat")?.body).toEqual({ file: files[3].file });
  });

  it("returns to the same page from details and rechecks the previous page without replaying earlier pages", async () => {
    const second = { ...item.file, revision: 2 };
    routes.list = ({ after }) => json({ files: [item], next_cursor: !after ? item.file : after.revision === 3 ? second : null });
    render(<FilesPanel {...args} />);
    fireEvent.click(await screen.findByText("Next page"));
    fireEvent.click(await screen.findByText("Next page"));
    fireEvent.click(await screen.findByText("report.bin"));
    await screen.findByRole("heading", { name: "report.bin" });
    fireEvent.click(screen.getByText("All files"));
    await screen.findByText("Previous page");
    routes.list = () => json({ files: [{ ...item, filename: "updated.bin" }] });
    fireEvent.click(screen.getByText("Previous page"));
    await screen.findByText("updated.bin");
    expect(screen.queryByText("report.bin")).toBeNull();
    fireEvent.click(screen.getByText("First page"));
    await screen.findByText("updated.bin");
    expect(calls.filter(call => call.route === "list").map(call => (call.body as { after?: unknown }).after))
      .toEqual([undefined, item.file, second, second, item.file, undefined]);
  });

  it("drops old rows and offers a fresh first page when the return cursor no longer works", async () => {
    routes.list = () => json({ files: [item], next_cursor: item.file });
    render(<FilesPanel {...args} />);
    fireEvent.click(await screen.findByText("Next page"));
    fireEvent.click(await screen.findByText("report.bin"));
    await screen.findByRole("heading", { name: "report.bin" });
    routes.list = ({ after }) => after ? json({ code: "denied" }, 403) : json({ files: [] });
    fireEvent.click(screen.getByText("All files"));
    expect(await screen.findByRole("alert")).toHaveTextContent("File unavailable");
    expect(screen.queryByText("report.bin")).toBeNull();
    fireEvent.click(screen.getByText("First page"));
    await screen.findByText("No files to show.");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps a selection made before the first passive effect and clears a removed member", async () => {
    const onChange = vi.fn();
    const api = filesClient(scope);
    function Picker({ present }: { present: boolean }) {
      React.useLayoutEffect(() => {
        // Deliver the first change after commit but before the picker's mount effect.
        const select = screen.getByLabelText<HTMLSelectElement>("Recipient");
        select.value = "team:finance";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      }, []);
      return <MemberPicker api={api} label="Recipient" onChange={onChange} agents={present ? args.agents : []} />;
    }
    const view = render(<Picker present />);
    expect(screen.getByLabelText("Recipient")).toHaveValue("team:finance");
    await waitFor(() => expect(onChange).toHaveBeenLastCalledWith({ member: "team:finance", principal: agent }));
    view.rerender(<Picker present={false} />);
    expect(onChange).toHaveBeenLastCalledWith(undefined);
    view.rerender(<Picker present />);
    expect(screen.getByLabelText("Recipient")).toHaveValue("");
    expect(calls.filter(c => c.route === "member")).toHaveLength(1);
  });

  it("sends no grant and only retries an interrupted handoff with the original operation and recipient", async () => {
    const populate = async (message: string) => {
      fireEvent.click(screen.getByText("Send to agent"));
      fireEvent.change(screen.getByLabelText("Recipient"), { target: { value: "team:finance" } });
      await waitFor(() => expect(screen.getByRole("status").textContent).toContain("member/0001"));
      fireEvent.change(screen.getByLabelText("Message (optional)"), { target: { value: message } });
    };
    routes.send = () => { throw new Error("lost receipt"); };
    await detail(true, "current");
    await populate("Review this version");
    fireEvent.click(screen.getByText("Send version 3"));
    await screen.findByText(/Delivery unconfirmed/);
    const pending = JSON.stringify(window.sessionStorage);
    expect(pending).not.toMatch(/report.bin|member\/0001|team:finance|Review this version/);
    cleanup();
    await detail(true, "current");
    await populate("Different request");
    expect(screen.getByText("Retry handoff")).toHaveProperty("disabled", true);
    expect(calls.filter(c => c.route === "send")).toHaveLength(1);
    fireEvent.change(screen.getByLabelText("Message (optional)"), { target: { value: "Review this version" } });
    routes.send = () => json({ status: "accepted", interaction_id: "i1", input_frame_id: "f1", identity: "team:finance" });
    fireEvent.click(screen.getByText("Retry handoff"));
    await screen.findByText("Gateway status for team:finance · accepted");
    const requests = calls.filter(c => c.route === "send").map(c => c.body);
    expect(requests).toEqual([{
      operation_id: expect.any(String), files: [item.file], member: "team:finance",
      expected_member: agent, message: "Review this version",
    }, requests[0]]);
    expect(calls.some(c => c.route === "share")).toBe(false);
    expect(window.sessionStorage.length).toBe(0);
    expect(screen.queryByText("Retry handoff")).toBeNull();
  });

  it("clears only the signed-out user’s file retries", async () => {
    const current = "meta-file-send:v1:one:123";
    const other = "meta-file-send:v1:two:123";
    sessionStorage.setItem(current, "retry");
    sessionStorage.setItem(other, "other");
    await purgeConsoleSendScope(null, sessionStorage, "one");
    expect(sessionStorage.getItem(current)).toBeNull();
    expect(sessionStorage.getItem(other)).toBe("other");
  });

  it.each([
    [403, "denied", /gateway refused this handoff/],
    [422, "unsupported", /agent can start with comms and shared_files enabled.*gateway supports durable sends/],
  ] as const)("never silently grants access after a refused handoff (%s)", async (status, code, words) => {
    await detail(true, "test");
    routes.send = () => json({ code }, status);
    fireEvent.click(screen.getByText("Send to agent"));
    fireEvent.change(screen.getByLabelText("Recipient"), { target: { value: "team:finance" } });
    await waitFor(() => expect(screen.getByText("Send version 3")).toHaveProperty("disabled", false));
    fireEvent.click(screen.getByText("Send version 3"));
    await screen.findByText(words);
    expect(screen.queryByText("Retry handoff")).toBeNull();
    expect(calls.some(c => c.route === "share")).toBe(false);
    expect(window.sessionStorage.length).toBe(0);
  });

  it("explains the separate permissions to return a result without expanding an agent’s grant", async () => {
    routes.stat = () => json({ ...item, rights: ["read", "derive", "reshare", "deliver"] });
    await detail();
    fireEvent.click(screen.getByText("Share this version"));
    fireEvent.click(screen.getByLabelText("Read"));
    fireEvent.click(screen.getByLabelText("Derive"));
    expect(screen.getByText(/also requires Reshare and Deliver externally/)).toBeTruthy();
    expect(screen.getByLabelText("Reshare")).toHaveProperty("checked", false);
    expect(screen.getByLabelText("Deliver externally")).toHaveProperty("checked", false);
  });

  it("looks up the actual member and issues only explicitly selected rights", async () => {
    await detail();
    fireEvent.click(screen.getByText("Share this version"));
    fireEvent.change(screen.getByLabelText("Team member"), { target: { value: "team:finance" } });
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("member/0001"));
    expect(calls.find(c => c.route === "member")?.body).toEqual({ member: "team:finance" });
    expect(screen.queryByLabelText("Deliver externally")).toBeNull();
    const button = screen.getByRole("button", { name: "Share version 3" });
    expect(button).toHaveProperty("disabled", true);
    fireEvent.click(screen.getByLabelText("Read"));
    fireEvent.change(screen.getByLabelText("Expires at (local time)"), { target: { value: "2098-02-02T10:00" } });
    fireEvent.click(button);
    await screen.findByText("Version shared.");
    expect(calls.find(c => c.route === "share")?.body).toEqual({
      file: item.file, grantee: agent, rights: ["read"], operation_id: expect.any(String),
      expires_at_ms: new Date("2098-02-02T10:00").getTime(),
    });
  });

  it("distinguishes temporary work authority from a direct share", async () => {
    routes.grants = () => json({ grants: [grant, { ...grant, grant_id: "g2", scoped_order_id: "work-2" }] });
    await detail();
    expect(screen.getByText(/Direct share/)).toBeTruthy();
    expect(screen.getByText(/accepted work on order work-2/)).toBeTruthy();
    expect(screen.getAllByText("Revoke")).toHaveLength(2);
  });

  it("requires confirmation and refreshes after a confirmed revocation or deletion", async () => {
    await detail();
    fireEvent.click(screen.getByText("Revoke"));
    expect(calls.some(c => c.route === "revoke")).toBe(false);
    routes.grants = () => json({ grants: [] });
    fireEvent.click(screen.getByTestId("files-revoke-apply"));
    await screen.findByText("No active shares.");
    expect(calls.find(c => c.route === "revoke")?.body).toEqual({ file: item.file, grant_id: "g1" });
    fireEvent.click(screen.getByText("Delete version"));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByText("Cancel"));
    expect(calls.some(c => c.route === "delete")).toBe(false);
    fireEvent.click(screen.getByText("Delete version"));
    routes.list = () => json({ files: [] });
    fireEvent.click(screen.getByTestId("files-delete-apply"));
    await screen.findByText("No files to show.");
    expect(calls.find(c => c.route === "delete")?.body).toEqual({ file: item.file });
  });

  it("removes every mutation in read-only mode and never requests an unoffered grant list", async () => {
    routes.stat = () => json({ ...item, can_manage_grants: false });
    await detail(false);
    expect(screen.queryByText(/Upload|Share this version|Delete version|Revoke|Send to agent/)).toBeNull();
    expect(calls.some(c => c.route === "grants")).toBe(false);
  });

  it("keeps expiry active during a slow periodic recheck", async () => {
    vi.useFakeTimers();
    routes.list = () => json({ files: [{ ...item, access_expires_at_ms: Date.now() + 31000 }] });
    await act(async () => { render(<FilesPanel {...args} />); });
    routes.list = () => new Promise(() => {});
    await act(async () => { await vi.advanceTimersByTimeAsync(30000); });
    expect(screen.getByText("report.bin")).toBeTruthy();
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(screen.queryByText("report.bin")).toBeNull();
  });

  it("hides expired names before a late refresh and rejects a late success after denial", async () => {
    vi.useFakeTimers();
    routes.list = () => json({ files: [{ ...item, access_expires_at_ms: Date.now() + 100 }] });
    await act(async () => { render(<FilesPanel {...args} />); });
    expect(screen.getByText("report.bin")).toBeTruthy();
    let late!: (r: Response) => void;
    routes.list = () => new Promise(resolve => { late = resolve; });
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(screen.queryByText("report.bin")).toBeNull();
    routes.list = () => json({ code: "denied" }, 403);
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await act(async () => { late(json({ files: [item] })); });
    expect(screen.queryByText("report.bin")).toBeNull();
    expect(screen.getByRole("alert").textContent).toContain("unavailable");
  });
});

describe("file transfer", () => {
  const api = filesClient(scope);
  const input = {
    size: 3, name: "input.bin", type: "",
    slice: (start: number, end: number) => ({ arrayBuffer: async () => new Uint8Array([97, 98, 99]).slice(start, end).buffer }),
  } as File;

  it("posts raw bounded chunks under current Console authority and recovers a lost receipt", async () => {
    routes.finalize = () => { throw new Error("connection lost"); };
    routes.status = () => json({ status: "committed", version: item });
    const saved = await api.send(input, item.file, vi.fn(), signal());
    expect(saved.file).toEqual(item.file);
    expect(calls.map(c => c.route)).toEqual(["limits", "begin", "chunks/u1/1/0", "chunks/u1/1/2", "finalize", "status"]);
    expect(calls[1].body).toEqual({
      operation_id: expect.any(String), filename: "input.bin", media_type: "application/octet-stream",
      expected_head: item.file, size_bytes: 3,
    });
    expect(calls[2].body).toEqual(new Uint8Array([97, 98]).buffer);
    expect(calls[3].body).toEqual(new Uint8Array([99]).buffer);
    expect(calls[4].body).toEqual({ ...ticket, size_bytes: 3, sha256: item.sha256 });
    for (const { init } of calls) {
      expect(init).toMatchObject({
        redirect: "manual", credentials: "same-origin", mode: "same-origin", cache: "no-store",
        headers: { "X-Meerkat-Expected-Caller-Scope": "scope/one" },
      });
    }
  });
  it("cancels partial uploads without publishing a version", async () => {
    const task = new AbortController();
    await expect(api.send(input, undefined, () => task.abort(), task.signal)).rejects.toMatchObject({ kind: "cancelled" });
    expect(calls.map(c => c.route)).toEqual(["limits", "begin", "chunks/u1/1/0", "cancel"]);
  });
  it("closes a verified stream and aborts the output on corrupt content", async () => {
    const output = { write: vi.fn(), close: vi.fn(), abort: vi.fn() };
    await api.save(item, output, vi.fn(), signal());
    expect(output.close).toHaveBeenCalledOnce();
    expect(calls.filter(c => c.route === "range").map(c => c.body)).toEqual([
      { file: item.file, offset: 0, length: 2 }, { file: item.file, offset: 2, length: 1 },
    ]);
    routes.range = ({ length }) => new Response("x".repeat(length));
    await expect(api.save(item, output, vi.fn(), signal())).rejects.toMatchObject({ kind: "integrity" });
    expect(output.abort).toHaveBeenCalledOnce();
    expect(output.close).toHaveBeenCalledOnce();
  });
  it("aborts oversized range responses before writing any bytes", async () => {
    const output = { write: vi.fn(), close: vi.fn(), abort: vi.fn() };
    routes.range = () => new Response("four");
    await expect(api.save(item, output, vi.fn(), signal())).rejects.toMatchObject({ kind: "integrity" });
    expect(output.abort).toHaveBeenCalledOnce();
    expect(output.write).not.toHaveBeenCalled();
  });
  it("refuses a changed caller and reports a gateway caller change to Console", async () => {
    const changed = filesClient({ ...scope, callerForRequest: async () => "scope/two" });
    await expect(changed.delete(item.file, signal())).rejects.toThrow();
    expect(calls).toEqual([]);
    routes.stat = () => json({ code: "caller_changed" }, 409);
    await expect(api.stat(item.file, signal())).rejects.toMatchObject({ kind: "caller_changed" });
    expect(scope.reportFailure).toHaveBeenCalledWith(expect.objectContaining({ kind: "caller_changed" }));
  });
});
