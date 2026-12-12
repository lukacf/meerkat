import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CONSOLE_REMOTE_REACH_REFUSAL } from "./contract";
import { consoleCallerFailure } from "./console-caller";
import { fetchJson } from "./network";
import { noteListedGateways, type ListedGateway } from "../../../packages/console-core/src/listed-gateways";
import { LISTED_GATEWAY_READ_INTERVAL_MS, readListedGatewayState, useListedGatewayStates } from "./use-listed-gateway-states";

const EAST: ListedGateway = { id: "east", name: "East operations", baseUrl: "https://east.example.test" };
const WEST: ListedGateway = { id: "west", name: "West operations", baseUrl: "https://west.example.test" };

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const signedIn = (agents: number) => json({
  access: { available: true, enabled: true, subject: "ada@example.test" },
  agent_sidebar: { live_snapshot: { agents: Array.from({ length: agents }, (_, index) => ({ kind: "mob_agent", identity: `agent-${index}` })) } },
});
const refusal = () => json({ error: CONSOLE_REMOTE_REACH_REFUSAL.error, reason: CONSOLE_REMOTE_REACH_REFUSAL.reason, message: "words" }, 403);

/** What each gateway answers its experience read with, by its address; read at each request. */
type Answers = Record<string, () => Response | Promise<Response>>;

function gateways(answers: Answers) {
  const requests: Array<{ url: string; credentials: unknown }> = [];
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    requests.push({ url, credentials: init.credentials });
    const origin = new URL(url).origin;
    const answer = answers[origin];
    if (!answer) throw new TypeError("Failed to fetch");
    return answer();
  });
  vi.stubGlobal("fetch", fetchImpl);
  return { requests, readsOf: (gateway: ListedGateway) => requests.filter((request) => request.url.startsWith(gateway.baseUrl)).length };
}

/** Let the reads in flight answer, under fake timers. */
const answered = () => act(async () => { await vi.advanceTimersByTimeAsync(0); });

beforeEach(() => {
  vi.useFakeTimers();
  noteListedGateways([EAST, WEST]);
});
afterEach(() => {
  cleanup();
  noteListedGateways([]);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("one read of a listed gateway", () => {
  it("is one GET of its experience with the browser's credentials for it", async () => {
    const { requests } = gateways({ [EAST.baseUrl]: () => signedIn(2) });
    await expect(readListedGatewayState(EAST)).resolves.toEqual({ kind: "signed_in", agents: 2 });
    expect(requests).toEqual([{ url: "https://east.example.test/console/experience", credentials: "include" }]);
  });

  it("says a sign-in is needed, that the gateway refuses the page, or that it cannot be read, and never rejects", async () => {
    gateways({
      [EAST.baseUrl]: () => json({ error: "unauthorized", message: "sign in" }, 401),
      [WEST.baseUrl]: refusal,
    });
    await expect(readListedGatewayState(EAST)).resolves.toEqual({ kind: "sign_in" });
    await expect(readListedGatewayState(WEST)).resolves.toEqual({ kind: "refused" });
    await expect(readListedGatewayState({ id: "north", name: "North", baseUrl: "https://north.example.test" })).resolves.toEqual({ kind: "unreachable" });
  });

  it("a front's redirect to its sign-in page reads as a sign-in", async () => {
    gateways({ [EAST.baseUrl]: () => ({ type: "opaqueredirect", ok: false, status: 0 }) as unknown as Response });
    await expect(readListedGatewayState(EAST)).resolves.toEqual({ kind: "sign_in" });
  });

  it("the refusal of a listed gateway is the console's remote_reach_refused, and no other failure is", async () => {
    gateways({ [EAST.baseUrl]: refusal, [WEST.baseUrl]: () => json({ error: "access_denied", message: "no" }, 403) });
    const refused = await fetchJson(EAST.baseUrl, "/console/experience").then(() => null, (error: unknown) => error);
    const denied = await fetchJson(WEST.baseUrl, "/console/experience").then(() => null, (error: unknown) => error);
    expect(consoleCallerFailure(refused)).toBe("remote_reach_refused");
    expect(consoleCallerFailure(denied)).toBeNull();
  });
});

describe("the states of the listed gateways", () => {
  it("reads every listed gateway once when it is listed", async () => {
    const { readsOf } = gateways({ [EAST.baseUrl]: () => signedIn(3), [WEST.baseUrl]: () => json({ error: "unauthorized" }, 401) });
    const hook = renderHook(() => useListedGatewayStates([EAST, WEST], null));
    expect(hook.result.current).toEqual({});
    await answered();
    expect(hook.result.current).toEqual({ east: { kind: "signed_in", agents: 3 }, west: { kind: "sign_in" } });
    expect([readsOf(EAST), readsOf(WEST)]).toEqual([1, 1]);
  });

  it("does not read the gateway the page shows", async () => {
    const { readsOf } = gateways({ [EAST.baseUrl]: () => signedIn(3), [WEST.baseUrl]: () => signedIn(1) });
    const hook = renderHook(({ shown }: { shown: string | null }) => useListedGatewayStates([EAST, WEST], shown), { initialProps: { shown: "east" as string | null } });
    await answered();
    expect(hook.result.current).toEqual({ west: { kind: "signed_in", agents: 1 } });
    expect([readsOf(EAST), readsOf(WEST)]).toEqual([0, 1]);
    // Back at the page's own gateway, the one that was shown is read again.
    hook.rerender({ shown: null });
    await answered();
    expect(hook.result.current).toEqual({ east: { kind: "signed_in", agents: 3 }, west: { kind: "signed_in", agents: 1 } });
    expect(readsOf(EAST)).toBe(1);
  });

  it("reads again once a minute while the tab is visible, and takes the newer answer", async () => {
    let agents = 3;
    const { readsOf } = gateways({ [EAST.baseUrl]: () => signedIn(agents) });
    const hook = renderHook(() => useListedGatewayStates([EAST], null));
    await answered();
    expect(readsOf(EAST)).toBe(1);
    agents = 5;
    await act(async () => { await vi.advanceTimersByTimeAsync(LISTED_GATEWAY_READ_INTERVAL_MS - 1); });
    expect(readsOf(EAST)).toBe(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(readsOf(EAST)).toBe(2);
    expect(hook.result.current).toEqual({ east: { kind: "signed_in", agents: 5 } });
  });

  it("does not read on the minute while the tab is hidden, and reads at once when the person comes back", async () => {
    let answer: () => Response = () => json({ error: "unauthorized" }, 401);
    const { readsOf } = gateways({ [EAST.baseUrl]: () => answer() });
    const visibility = vi.spyOn(document, "visibilityState", "get");
    const hook = renderHook(() => useListedGatewayStates([EAST], null));
    await answered();
    expect(hook.result.current).toEqual({ east: { kind: "sign_in" } });
    visibility.mockReturnValue("hidden");
    await act(async () => { await vi.advanceTimersByTimeAsync(LISTED_GATEWAY_READ_INTERVAL_MS * 3); });
    expect(readsOf(EAST)).toBe(1);
    // The person signed in at the listed gateway in another tab and comes back.
    answer = () => signedIn(4);
    visibility.mockReturnValue("visible");
    await act(async () => { window.dispatchEvent(new Event("focus")); await vi.advanceTimersByTimeAsync(0); });
    expect(readsOf(EAST)).toBe(2);
    expect(hook.result.current).toEqual({ east: { kind: "signed_in", agents: 4 } });
    visibility.mockRestore();
  });

  it("keeps the answer of the newest read: an older read that answers later changes nothing", async () => {
    // A read is still unanswered when the person signs in at the listed
    // gateway in another tab and comes back. The read made on the return
    // answers first; the older one answers after it, with what was true
    // when it was made.
    let release: (answer: Response) => void = () => {};
    const slow = new Promise<Response>((resolve) => { release = resolve; });
    const answers: Array<() => Response | Promise<Response>> = [
      () => json({ error: "unauthorized" }, 401),
      () => slow,
      () => signedIn(4),
    ];
    const { readsOf } = gateways({ [EAST.baseUrl]: () => (answers.shift() ?? (() => signedIn(4)))() });
    const hook = renderHook(() => useListedGatewayStates([EAST], null));
    await answered();
    expect(hook.result.current).toEqual({ east: { kind: "sign_in" } });
    await act(async () => { window.dispatchEvent(new Event("focus")); await vi.advanceTimersByTimeAsync(0); });
    expect(hook.result.current).toEqual({ east: { kind: "sign_in" } });
    await act(async () => { window.dispatchEvent(new Event("focus")); await vi.advanceTimersByTimeAsync(0); });
    expect(readsOf(EAST)).toBe(3);
    expect(hook.result.current).toEqual({ east: { kind: "signed_in", agents: 4 } });
    release(json({ error: "unauthorized" }, 401));
    await answered();
    expect(hook.result.current).toEqual({ east: { kind: "signed_in", agents: 4 } });
  });

  it("takes no answer of a read made for a list or a view that has ended: a gateway that left the list stays forgotten, and the one the page came to show keeps what it had", async () => {
    // Both reads are unanswered when WEST leaves the list and the page comes
    // to show EAST. Each answers afterwards, with what was true of a list
    // and a view that are no more.
    let releaseEast: (answer: Response) => void = () => {};
    let releaseWest: (answer: Response) => void = () => {};
    const { readsOf } = gateways({
      [EAST.baseUrl]: () => new Promise<Response>((resolve) => { releaseEast = resolve; }),
      [WEST.baseUrl]: () => new Promise<Response>((resolve) => { releaseWest = resolve; }),
    });
    const hook = renderHook(
      ({ listed, shown }: { listed: ListedGateway[]; shown: string | null }) => useListedGatewayStates(listed, shown),
      { initialProps: { listed: [EAST, WEST], shown: null as string | null } },
    );
    await answered();
    expect([readsOf(EAST), readsOf(WEST)]).toEqual([1, 1]);
    expect(hook.result.current).toEqual({});
    hook.rerender({ listed: [EAST], shown: "east" });
    await answered();
    releaseWest(signedIn(9));
    releaseEast(json({ error: "unauthorized" }, 401));
    await answered();
    expect(hook.result.current).toEqual({});
    expect([readsOf(EAST), readsOf(WEST)]).toEqual([1, 1]);
  });

  it("forgets a gateway that leaves the list, and reads nothing once the list is empty", async () => {
    const { requests, readsOf } = gateways({ [EAST.baseUrl]: () => signedIn(3), [WEST.baseUrl]: () => signedIn(1) });
    const hook = renderHook(({ listed }: { listed: ListedGateway[] }) => useListedGatewayStates(listed, null), { initialProps: { listed: [EAST, WEST] } });
    await answered();
    expect(Object.keys(hook.result.current).sort()).toEqual(["east", "west"]);
    hook.rerender({ listed: [EAST] });
    await answered();
    expect(hook.result.current).toEqual({ east: { kind: "signed_in", agents: 3 } });
    const westReads = readsOf(WEST);
    hook.rerender({ listed: [] });
    await answered();
    expect(hook.result.current).toEqual({});
    const before = requests.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(LISTED_GATEWAY_READ_INTERVAL_MS * 2); });
    expect(requests.length).toBe(before);
    expect(readsOf(WEST)).toBe(westReads);
  });

  it("a list given again with the same gateways starts no new read", async () => {
    const { requests } = gateways({ [EAST.baseUrl]: () => signedIn(3) });
    const hook = renderHook(({ listed }: { listed: ListedGateway[] }) => useListedGatewayStates(listed, null), { initialProps: { listed: [EAST] } });
    await answered();
    hook.rerender({ listed: [{ ...EAST }] });
    await answered();
    expect(requests.length).toBe(1);
  });
});
