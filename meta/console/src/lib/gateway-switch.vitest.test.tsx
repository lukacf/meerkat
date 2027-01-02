import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_REMOTE_REACH_REFUSAL } from "./contract";
import { consolePageOrigin, consoleRequestCredentials, noteListedGateways } from "../../../packages/console-core/src/listed-gateways";
import { createTwoRootGateway, ensureAbortSignalAny, type TwoRootGateway } from "./fixtures/two-root-gateway";

// One console page, two gateways (contract v0.6.0, #/listed_gateways).
//
// The page's own gateway (the address the page was loaded from) lists a
// second gateway, EAST, of another origin. The page asks each gateway
// directly: its own as before, EAST with the browser's own credentials for
// EAST. Each row drives the whole console over two scripted gateways and
// reads what the page sent to each and what it shows.

vi.mock("./use-voice-controller", () => ({
  useVoiceController: vi.fn(() => ({ voice: null, state: { phase: "idle", target: null, microphoneMuted: false, speakerMuted: false, error: null, notice: null } })),
}));
const nativeHost = vi.hoisted(() => ({ created: 0 }));
vi.mock("../mcp-apps/native-host", () => ({
  createNativeMcpAppsHost: vi.fn(() => { nativeHost.created += 1; return { sandboxProxyUrl: "https://sandbox.test/sandbox.html", resolve: async () => null }; }),
}));

const EAST = "https://east.example.test";
const EAST_ENTRY = { id: "east", name: "East operations", base_url: EAST };

/** A request the page sent: to which gateway, for what, with which credentials mode. */
interface Sent { gateway: "home" | "east"; path: string; credentials: unknown }

/** What EAST answers: a scripted gateway, or one answer for every request. */
type East = TwoRootGateway | (() => Response);

/** Routes the page's requests to the two gateways by their address, and records each. */
function twoGateways(home: TwoRootGateway, east: East): Sent[] {
  const sent: Sent[] = [];
  vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    if (url.startsWith(EAST)) {
      const path = url.slice(EAST.length);
      sent.push({ gateway: "east", path, credentials: init.credentials });
      return typeof east === "function" ? east() : east.fetch(path, init);
    }
    sent.push({ gateway: "home", path: url, credentials: init.credentials });
    return home.fetch(input, init);
  });
  return sent;
}

const homeGateway = (experience: Record<string, unknown> = { gateways: [EAST_ENTRY] }) =>
  createTwoRootGateway({ addressing: false, experience });

/** EAST as a gateway of its own: one more member than the page's own gateway has. */
const eastGateway = (experience: Record<string, unknown> = {}) => createTwoRootGateway({
  addressing: false,
  moreLaunchMembers: ["east-only"],
  experience: { access: { available: true, enabled: true, subject: "ada@example.test" }, ...experience },
});

const json = (body: unknown, status: number) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const settle = (ms = 300) => act(async () => { await new Promise((resolve) => window.setTimeout(resolve, ms)); });

/** The console of the page's own gateway is up: its first agent's composer is there. */
const homeIsShown = () => screen.findByTestId("chat-composer:planner");

// The composer publishes its live value after a debounce. Switch gateways
// only after the browser has actually kept the draft for this agent.
async function savePlannerDraft(text: string) {
  const composer = await screen.findByTestId("chat-composer:planner");
  await act(async () => { fireEvent.change(composer, { target: { value: text } }); });
  await waitFor(() => {
    const drafts = Object.keys(window.sessionStorage)
      .filter(key => key.startsWith("meta-composer-draft:v2:"))
      .map(key => JSON.parse(window.sessionStorage.getItem(key)!));
    expect(drafts).toContainEqual(expect.objectContaining({ destination: "planner", text }));
  });
}

async function show(entry: "home" | "east") {
  await act(async () => { fireEvent.click(await screen.findByTestId(`console-gateway-${entry}`)); });
  await settle();
}

let restoreAbortSignal = () => {};
beforeEach(() => {
  restoreAbortSignal = ensureAbortSignalAny();
  nativeHost.created = 0;
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
  let pending = Promise.resolve();
  Object.defineProperty(navigator, "locks", { configurable: true, value: { request: (_key: string, callback: () => unknown) => {
    const next = pending.then(callback); pending = next.then(() => {}, () => {}); return next;
  } } });
});
afterEach(async () => {
  await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 20)); });
  cleanup(); vi.unstubAllGlobals(); restoreAbortSignal();
  // The list is the page's: a later test starts as a page that was told none.
  noteListedGateways([]);
});

describe("a console whose host lists no gateway", () => {
  it("shows no strip and sends nothing to another origin", async () => {
    const sent = twoGateways(homeGateway({}), eastGateway());
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await settle(500);
    expect(screen.queryByTestId("console-gateway-strip")).toBeNull();
    expect(sent.filter((request) => request.gateway === "east")).toEqual([]);
    expect(sent.every((request) => request.credentials === undefined || request.credentials === "same-origin")).toBe(true);
  });
});

describe("a console whose host lists a second gateway", () => {
  it("names both in a strip, its own first, and says what it knows of the listed one", async () => {
    const east = eastGateway();
    const sent = twoGateways(homeGateway(), east);
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    const strip = await screen.findByTestId("console-gateway-strip");
    // The page's own gateway is named by its console's title, and is the one shown.
    const home = screen.getByTestId("console-gateway-home");
    expect(home.textContent).toBe("Operations");
    expect(home.getAttribute("aria-current")).toBe("true");
    // The listed gateway: its name, and how many agents this person sees there.
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("signed_in"));
    const agents = (await east.fetch("/console/experience").then((response) => response.json())).agent_sidebar.live_snapshot.agents.length;
    expect(screen.getByTestId("console-gateway-east").textContent).toBe(`East operations${agents} agents`);
    expect(strip.querySelectorAll("button")).toHaveLength(2);
    // What the page asked of the listed gateway so far: its experience alone,
    // with the browser's credentials for it. Its own gateway is asked as before.
    const toEast = sent.filter((request) => request.gateway === "east");
    expect(toEast.length).toBeGreaterThan(0);
    expect(toEast.every((request) => request.path === "/console/experience" && request.credentials === "include")).toBe(true);
    expect(sent.filter((request) => request.gateway === "home").every((request) => request.credentials !== "include")).toBe(true);
    // The listed gateway's agents are not in the roster of the page's own gateway.
    expect(screen.queryByTestId("sidebar-agent:east-only")).toBeNull();
  });

  it("shows the listed gateway when a person chooses it, asks it for everything with the browser's credentials, and goes back", async () => {
    const home = homeGateway();
    const sent = twoGateways(home, eastGateway());
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    // The console is the listed gateway's now: its roster, with its own agent.
    await screen.findByTestId("sidebar-agent:east-only");
    expect(screen.getByTestId("console-gateway-east").getAttribute("aria-current")).toBe("true");
    expect(screen.getByTestId("console-gateway-home").getAttribute("aria-current")).toBeNull();
    await settle(500);
    const toEast = sent.filter((request) => request.gateway === "east");
    // Every door the console opened there: who it is, the document, the modules, the RPC door, the stream.
    for (const door of ["/console/experience", "/console/modules", "/console/rpc", "/console/timeline/stream"]) {
      expect(toEast.some((request) => request.path.replace(/\?.*$/, "") === door), `the listed gateway was asked ${door}`).toBe(true);
    }
    expect(toEast.every((request) => request.credentials === "include")).toBe(true);
    // While the listed gateway is shown, the page's own is asked nothing new.
    const homeRequests = home.requests.length;
    await settle(500);
    expect(home.requests.length).toBe(homeRequests);

    await show("home");
    await homeIsShown();
    expect(screen.queryByTestId("sidebar-agent:east-only")).toBeNull();
    expect(screen.getByTestId("console-gateway-home").getAttribute("aria-current")).toBe("true");
    expect(sent.filter((request) => request.gateway === "home").every((request) => request.credentials !== "include")).toBe(true);
  });

  it("does at the listed gateway what the person does there: a message written while it is shown is sent to it, with the browser's credentials, and the page's own gateway is asked nothing for it", async () => {
    const home = homeGateway();
    const east = eastGateway();
    twoGateways(home, east);
    const NOTE = "A note for the listed gateway";
    // Every request that carried the note: to which gateway, with which credentials mode.
    const carried: Sent[] = [];
    vi.stubGlobal("fetch", ((routed) => (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(init.body ?? "").includes(NOTE)) {
        carried.push({ gateway: String(input).startsWith(EAST) ? "east" : "home", path: String(input).replace(/\?.*$/, ""), credentials: init.credentials });
      }
      return routed(input, init);
    })(globalThis.fetch));
    const holdsNote = (gateway: TwoRootGateway) => gateway.requests.filter((request) => JSON.stringify(request).includes(NOTE));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    const composer = await screen.findByTestId("chat-composer:planner") as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(composer, { target: { value: NOTE } });
      fireEvent.keyDown(composer, { key: "Enter" });
      await Promise.resolve();
    });
    await waitFor(() => expect(holdsNote(east).length).toBeGreaterThan(0));
    await settle(500);
    expect(carried.length).toBeGreaterThan(0);
    expect(carried.filter((request) => request.gateway !== "east" || request.credentials !== "include")).toEqual([]);
    expect(holdsNote(home)).toEqual([]);

    // Back at the page's own gateway, nothing of it is shown or sent.
    await show("home");
    await homeIsShown();
    await settle(500);
    expect(screen.queryByText(NOTE)).toBeNull();
    expect(holdsNote(home)).toEqual([]);
  });

  it("takes nothing from the listed gateway that names a script, a module or a path of that gateway's own page", async () => {
    const east = eastGateway({
      voice: { readiness_method: "meta/console/voice/readiness" },
      gateways: [{ id: "north", name: "North operations", base_url: "https://north.example.test" }],
      console_config: {
        title: "East operations",
        panel_modules: ["/console/assets/east-panels.js"],
        mcp_apps_sandbox_url: "https://sandbox.east.example.test/sandbox.html",
        sign_out: { href: "/oauth2/sign_out", method: "post" },
        attention: { sources: [{ id: "tickets", label: "Tickets", href: "/attention/tickets.json" }] },
        sidebar: {
          buttons: [
            { id: "east-reviews", label: "East reviews", panel: "/host/reviews" },
            { id: "east-runbook", label: "East runbook", href: "/runbook" },
            { id: "east-board", label: "East board", href: "https://board.east.example.test/", target: "_blank" },
          ],
        },
      },
    });
    const sent = twoGateways(homeGateway(), east);
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await settle(800);
    // No panel module was loaded (a failed load would say so), no MCP Apps
    // host was made for it, and its attention source was not asked.
    expect(screen.queryByText(/Custom panels could not load/)).toBeNull();
    expect(nativeHost.created).toBe(0);
    expect(sent.some((request) => request.path.includes("/attention/") || request.path.includes("east-panels"))).toBe(false);
    expect(sent.some((request) => request.gateway === "east" && /voice/.test(request.path))).toBe(false);
    // Its button for a docked panel and its link without an address of its
    // own would both name this page's origin: neither is offered. Its link
    // to an absolute address is.
    expect(screen.queryByTestId("nav-panel:east-reviews")).toBeNull();
    expect(screen.queryByTestId("nav-custom:east-runbook")).toBeNull();
    expect((await screen.findByTestId("nav-custom:east-board")).getAttribute("href")).toBe("https://board.east.example.test/");
    // The listed gateway's own list is not followed: the strip is the page's own gateway's.
    expect(screen.queryByTestId("console-gateway-north")).toBeNull();
    expect(screen.getByTestId("console-gateway-strip").querySelectorAll("button")).toHaveLength(2);
    expect(sent.some((request) => request.path.includes("north.example.test"))).toBe(false);
  });
});

describe("a console whose host lists two gateways", () => {
  const WEST = "https://west.example.test";
  const WEST_ENTRY = { id: "west", name: "West operations", base_url: WEST };

  it("goes from one listed gateway straight to the other: each is shown as its own, and a message goes to the one shown, as the person that gateway knows", async () => {
    const home = homeGateway({ gateways: [EAST_ENTRY, WEST_ENTRY] });
    const east = eastGateway();
    const west = createTwoRootGateway({
      addressing: false,
      moreLaunchMembers: ["west-only"],
      experience: { access: { available: true, enabled: true, subject: "ada@example.test" } },
    });
    twoGateways(home, east);
    // WEST beside them, and each listed gateway knows the person by a caller
    // of its own. Every send is recorded with where it went and what it named.
    const sends: Array<{ gateway: string; caller: unknown; credentials: unknown; text: string }> = [];
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      const gateway = url.startsWith(EAST) ? "east" : url.startsWith(WEST) ? "west" : "home";
      let rpc: { id?: unknown; method?: string; params?: Record<string, unknown> } = {};
      try { rpc = typeof init.body === "string" ? JSON.parse(init.body) : {}; } catch { rpc = {}; }
      if (rpc.method === "meta/console/send") {
        sends.push({ gateway, caller: rpc.params?.expected_caller_scope, credentials: init.credentials, text: String(init.body) });
      }
      if (gateway !== "home" && rpc.method === "meta/console/whoami") {
        return json({ jsonrpc: "2.0", id: rpc.id, result: { actor: { kind: "person", principal: "operator@example.test", assurance: "person_authenticated" }, posture: "enforced", can_administer: true, approver_ids: [], caller_scope: `caller-${gateway}` } }, 200);
      }
      return gateway === "west" ? west.fetch(url.slice(WEST.length), init) : routed(input, init);
    })(globalThis.fetch));
    const write = async (text: string) => {
      const composer = await screen.findByTestId("chat-composer:planner") as HTMLTextAreaElement;
      await act(async () => {
        fireEvent.change(composer, { target: { value: text } });
        fireEvent.keyDown(composer, { key: "Enter" });
        await Promise.resolve();
      });
      await settle();
    };
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await settle(500);
    await write("A note for the east gateway");
    await waitFor(() => expect(sends.length).toBe(1));

    // Straight to WEST, without the page's own gateway in between.
    await act(async () => { fireEvent.click(await screen.findByTestId("console-gateway-west")); });
    await screen.findByTestId("sidebar-agent:west-only");
    await settle(500);
    expect(screen.queryByTestId("sidebar-agent:east-only")).toBeNull();
    expect(screen.getByTestId("console-gateway-west").getAttribute("aria-current")).toBe("true");
    expect(screen.queryByText("A note for the east gateway")).toBeNull();
    await write("A note for the west gateway");
    await waitFor(() => expect(sends.length).toBe(2));

    expect(sends.map(({ gateway, caller, credentials }) => ({ gateway, caller, credentials }))).toEqual([
      { gateway: "east", caller: "caller-east", credentials: "include" },
      { gateway: "west", caller: "caller-west", credentials: "include" },
    ]);
    expect(sends[0].text).toContain("A note for the east gateway");
    expect(sends[1].text).toContain("A note for the west gateway");
    // Neither listed gateway holds the other's note, and the page's own holds neither.
    const holds = (gateway: TwoRootGateway, text: string) => gateway.requests.filter((request) => JSON.stringify(request).includes(text));
    expect(holds(east, "west gateway")).toEqual([]);
    expect(holds(west, "east gateway")).toEqual([]);
    expect([...holds(home, "east gateway"), ...holds(home, "west gateway")]).toEqual([]);

    // And straight back: EAST is its own again.
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    expect(screen.queryByTestId("sidebar-agent:west-only")).toBeNull();
  });
});

describe("a console given its own gateway's whole address, as the stock page gives it", () => {
  it("asks its own gateway without the credentials mode and a listed gateway with it, and sends a message to the one shown", async () => {
    const OWN = window.location.origin;
    const home = homeGateway();
    const east = eastGateway();
    const sent = twoGateways(home, east);
    const holds = (gateway: TwoRootGateway, text: string) => gateway.requests.filter((request) => JSON.stringify(request).includes(text));
    const write = async (text: string) => {
      const composer = await screen.findByTestId("chat-composer:planner") as HTMLTextAreaElement;
      await act(async () => {
        fireEvent.change(composer, { target: { value: text } });
        fireEvent.keyDown(composer, { key: "Enter" });
        await Promise.resolve();
      });
      await settle();
    };
    render(<ConsoleApp baseUrl={OWN} />);
    await homeIsShown();
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("signed_in"));
    await write("A note for the page's own gateway");
    await waitFor(() => expect(holds(home, "page's own gateway").length).toBeGreaterThan(0));

    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await settle(500);
    await write("A note for the listed gateway");
    await waitFor(() => expect(holds(east, "listed gateway").length).toBeGreaterThan(0));
    await settle(500);

    const toHome = sent.filter((request) => request.gateway === "home");
    const toEast = sent.filter((request) => request.gateway === "east");
    // Its own gateway was asked by its whole address, never with the mode.
    expect(toHome.length).toBeGreaterThan(0);
    expect(toHome.filter((request) => !request.path.startsWith(OWN))).toEqual([]);
    expect(toHome.filter((request) => request.credentials === "include")).toEqual([]);
    expect(toEast.filter((request) => request.credentials !== "include")).toEqual([]);
    expect(holds(home, "listed gateway")).toEqual([]);
    expect(holds(east, "page's own gateway")).toEqual([]);
  });
});

describe("a listed gateway that asks for a sign-in", () => {
  it("says so in the strip, and shown it offers that gateway's own sign-in and nothing of it", async () => {
    let signedIn = false;
    const east = eastGateway();
    const sent = twoGateways(homeGateway(), east);
    // Until the person signs in at EAST, EAST's front answers 401 to every request.
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(input).startsWith(EAST) && !signedIn) {
        sent.push({ gateway: "east", path: String(input).slice(EAST.length), credentials: init.credentials });
        return json({ error: "unauthorized", message: "sign in" }, 401);
      }
      return routed(input, init);
    })(globalThis.fetch));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("sign_in"));
    expect(screen.getByTestId("console-gateway-east").textContent).toBe("East operationsSign in");

    await show("east");
    const state = await screen.findByTestId("console-sign-in");
    expect(state.textContent).toContain("Sign in at East operations");
    // The sign-in is the listed gateway's own, at its own address, in a tab of its own.
    const link = screen.getByTestId("console-gateway-sign-in") as HTMLAnchorElement;
    expect(link.getAttribute("href")).toBe(`${EAST}/console`);
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noopener noreferrer");
    // Nothing of either gateway's views is shown, and the strip stays above the state.
    expect(screen.queryByTestId("meerkat-console")).toBeNull();
    expect(screen.getByTestId("console-gateway-strip")).toBeTruthy();

    // The person signed in there and comes back to this tab: the gateway is read again.
    signedIn = true;
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await screen.findByTestId("sidebar-agent:east-only");

    await show("home");
    await homeIsShown();
  });

  it("goes back to the page's own gateway from the sign-in state", async () => {
    twoGateways(homeGateway(), () => json({ error: "unauthorized", message: "sign in" }, 401));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("console-sign-in");
    await show("home");
    await homeIsShown();
    expect(screen.queryByTestId("console-sign-in")).toBeNull();
  });
});

describe("a listed gateway whose access control is off", () => {
  const refusal = () => json({ error: CONSOLE_REMOTE_REACH_REFUSAL.error, reason: CONSOLE_REMOTE_REACH_REFUSAL.reason, message: "words" }, CONSOLE_REMOTE_REACH_REFUSAL.status);

  it("says so in the strip, and shown it says why and shows nothing of it", async () => {
    twoGateways(homeGateway(), refusal);
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("refused"));
    expect(screen.getByTestId("console-gateway-east").textContent).toBe("East operationsAccess control is off there");

    await show("east");
    const state = await screen.findByTestId("console-reach-refused");
    expect(state.getAttribute("data-reason")).toBe("access_control_off");
    expect(state.textContent).toContain("East operations does not answer this console");
    expect(screen.queryByTestId("meerkat-console")).toBeNull();
    expect(screen.queryByTestId("console-sign-in")).toBeNull();
    expect(screen.getByTestId("console-gateway-strip")).toBeTruthy();

    await show("home");
    await homeIsShown();
    expect(screen.queryByTestId("console-reach-refused")).toBeNull();
  });

  it("is read again when the person comes back, and shown once its host switched access control on", async () => {
    let on = false;
    const east = eastGateway();
    twoGateways(homeGateway(), east);
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) =>
      (String(input).startsWith(EAST) && !on ? refusal() : routed(input, init)))(globalThis.fetch));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("console-reach-refused");
    on = true;
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await screen.findByTestId("sidebar-agent:east-only");
    expect(screen.queryByTestId("console-reach-refused")).toBeNull();
  });

  it("is put into that state when it is switched off while it is shown: the page's stream ends there, and its reopening is refused", async () => {
    const east = eastGateway();
    twoGateways(homeGateway(), east);
    // EAST's host switches its access control off: EAST ends the streams it
    // holds open for the page, and answers every request of the page the
    // refusal from then on.
    let off = false;
    const openStreams: Array<() => void> = [];
    const refusedPaths: string[] = [];
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      if (!url.startsWith(EAST)) return routed(input, init);
      if (off) {
        refusedPaths.push(url.slice(EAST.length).replace(/\?.*$/, ""));
        return refusal();
      }
      const response = await routed(input, init);
      if (response.headers.get("content-type") !== "text/event-stream" || !response.body) return response;
      // The stream as EAST serves it, with an end the row can bring about.
      const reader = response.body.getReader();
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          let ended = false;
          openStreams.push(() => {
            if (ended) return;
            ended = true;
            // A stream the page has left already is closed: nothing to end.
            try { controller.close(); } catch { /* closed by the page */ }
            void reader.cancel().catch(() => {});
          });
          void (async () => {
            try {
              for (;;) {
                const { done, value } = await reader.read();
                if (done || ended) break;
                controller.enqueue(value);
              }
            } catch {
              // The stream was ended from either side.
            }
          })();
        },
        cancel() {
          void reader.cancel().catch(() => {});
        },
      });
      return new Response(body, { status: response.status, headers: response.headers });
    })(globalThis.fetch));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await waitFor(() => expect(openStreams.length).toBeGreaterThan(0));

    off = true;
    act(() => { for (const end of openStreams.splice(0)) end(); });
    // The page says so as soon as the stream's reopening is refused: it does
    // not show EAST's views until its next read of EAST, a quarter of a
    // minute later, finds out.
    const state = await screen.findByTestId("console-reach-refused", {}, { timeout: 3_000 });
    expect(state.getAttribute("data-reason")).toBe("access_control_off");
    expect(screen.queryByTestId("meerkat-console")).toBeNull();
    expect(screen.getByTestId("console-gateway-strip")).toBeTruthy();
    expect(refusedPaths.length).toBeGreaterThan(0);
    expect(refusedPaths.every((path) => path === "/console/timeline/stream"), `refused before the state: ${refusedPaths.join(", ")}`).toBe(true);
  });

  it("leaves in the browser what the browser kept for that gateway: a draft left there is not on the page while the gateway refuses it, and is back when the gateway is shown again", async () => {
    let off = false;
    const east = eastGateway();
    twoGateways(homeGateway(), east);
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) =>
      (String(input).startsWith(EAST) && off ? refusal() : routed(input, init)))(globalThis.fetch));
    const DRAFT = "A draft left at the listed gateway";
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await savePlannerDraft(DRAFT);

    // EAST's access control is switched off: its next answer to the page is the refusal.
    off = true;
    act(() => { east.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await screen.findByTestId("console-reach-refused", {}, { timeout: 4_000 });
    expect(screen.queryByDisplayValue(DRAFT)).toBeNull();
    expect(screen.queryByTestId("chat-composer:planner")).toBeNull();

    // Switched on again, and the person comes back to the tab.
    off = false;
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await screen.findByTestId("sidebar-agent:east-only");
    await waitFor(() => expect((screen.getByTestId("chat-composer:planner") as HTMLTextAreaElement).value).toBe(DRAFT));
  });
});

describe("the look of the page", () => {
  const themeOf = () => screen.getByTestId("meerkat-console").getAttribute("data-cc-theme");
  const toggleTheme = async () => {
    await act(async () => { fireEvent.click(screen.getByTestId("theme-toggle")); });
    await settle(100);
  };

  it("is the page's whichever gateway is shown: a listed gateway takes it, and a choice made there is the page's", async () => {
    twoGateways(homeGateway(), eastGateway());
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    const first = themeOf();
    await toggleTheme();
    const chosen = themeOf();
    expect(chosen).not.toBe(first);
    // The listed gateway is shown in the look the person chose in this page,
    // not in a look of that gateway's own.
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    expect(themeOf()).toBe(chosen);
    // A choice made while the listed gateway is shown is the page's too.
    await toggleTheme();
    expect(themeOf()).toBe(first);
    await show("home");
    await homeIsShown();
    expect(themeOf()).toBe(first);
  });

  it("frames a listed gateway's state in the page's look while that gateway is shown", async () => {
    let signedIn = true;
    const east = eastGateway();
    twoGateways(homeGateway(), east);
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) =>
      (String(input).startsWith(EAST) && !signedIn ? json({ error: "unauthorized", message: "sign in" }, 401) : routed(input, init)))(globalThis.fetch));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    const first = themeOf();
    await toggleTheme();
    const chosen = themeOf();
    expect(chosen).not.toBe(first);
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    // The person's sign-in at the listed gateway ends while it is shown.
    signedIn = false;
    act(() => { east.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    const state = await screen.findByTestId("console-sign-in");
    expect(state.parentElement?.getAttribute("data-cc-theme")).toBe(chosen);
  });

  it("frames the page's own sign-in state in the look kept for the page's own gateway, also after a listed gateway was shown", async () => {
    // A view without a caller takes the look of the last user of this
    // browser's console at the page's own gateway. A listed gateway that was
    // shown meanwhile does not take that place: it keeps no look of its own
    // in this page.
    let signedIn = true;
    twoGateways(homeGateway(), eastGateway());
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) =>
      (!String(input).startsWith(EAST) && !signedIn ? json({ error: "unauthorized", message: "sign in" }, 401) : routed(input, init)))(globalThis.fetch));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    const first = themeOf();
    await toggleTheme();
    const chosen = themeOf();
    expect(chosen).not.toBe(first);
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await settle(500);
    // The page's own sign-in ends; back at its own gateway the page shows its sign-in state.
    signedIn = false;
    await show("home");
    const state = await screen.findByTestId("console-sign-in");
    expect(state.getAttribute("data-cc-theme")).toBe(chosen);
  });

  describe("configured by the page's own gateway, with no choice of the person's", () => {
    // The page's own gateway configures a look that is not the console's
    // default, and this browser holds no choice: the configured look is the
    // page's. A listed gateway configures none.
    const CONFIGURED = { title: "Operations", layout: { initial_agent: "planner" }, appearance: { default_theme: "dark", default_variant: "terminal" } };
    const configuredHome = () => homeGateway({ gateways: [EAST_ENTRY], console_config: CONFIGURED });
    const lookOf = (node: Element | null | undefined) => [node?.getAttribute("data-cc-theme"), node?.getAttribute("data-cc-variant")];
    const LOOK = ["dark", "terminal"];

    it("shows a listed gateway in it", async () => {
      twoGateways(configuredHome(), eastGateway());
      render(<ConsoleApp baseUrl="" />);
      await homeIsShown();
      expect(lookOf(screen.getByTestId("meerkat-console"))).toEqual(LOOK);
      await show("east");
      await screen.findByTestId("sidebar-agent:east-only");
      expect(lookOf(screen.getByTestId("meerkat-console"))).toEqual(LOOK);
    });

    it("frames a listed gateway that asks for a sign-in in it", async () => {
      twoGateways(configuredHome(), () => json({ error: "unauthorized", message: "sign in" }, 401));
      render(<ConsoleApp baseUrl="" />);
      await homeIsShown();
      await show("east");
      expect(lookOf((await screen.findByTestId("console-sign-in")).parentElement)).toEqual(LOOK);
    });

    it("frames a listed gateway whose access control is off in it", async () => {
      twoGateways(configuredHome(), () => json({ error: CONSOLE_REMOTE_REACH_REFUSAL.error, reason: CONSOLE_REMOTE_REACH_REFUSAL.reason, message: "words" }, CONSOLE_REMOTE_REACH_REFUSAL.status));
      render(<ConsoleApp baseUrl="" />);
      await homeIsShown();
      await show("east");
      expect(lookOf((await screen.findByTestId("console-reach-refused")).parentElement)).toEqual(LOOK);
    });

    it("frames a listed gateway the page cannot read in it", async () => {
      twoGateways(configuredHome(), eastGateway());
      vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
        if (String(input).startsWith(EAST)) throw new TypeError("Failed to fetch");
        return routed(input, init);
      })(globalThis.fetch));
      render(<ConsoleApp baseUrl="" />);
      await homeIsShown();
      await show("east");
      expect(lookOf((await screen.findByTestId("console-gateway-unread")).parentElement)).toEqual(LOOK);
    });

    it("frames a listed gateway that has not answered yet in it", async () => {
      let release = () => {};
      const held = new Promise<void>((resolve) => { release = resolve; });
      let hold = false;
      twoGateways(configuredHome(), eastGateway());
      vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
        if (String(input).startsWith(EAST) && hold) await held;
        return routed(input, init);
      })(globalThis.fetch));
      render(<ConsoleApp baseUrl="" />);
      await homeIsShown();
      await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("signed_in"));
      hold = true;
      await act(async () => { fireEvent.click(screen.getByTestId("console-gateway-east")); });
      expect(lookOf((await screen.findByTestId("console-loading")).parentElement)).toEqual(LOOK);
      await act(async () => { fireEvent.click(screen.getByTestId("console-gateway-home")); });
      await homeIsShown();
      release();
    });
  });
});

describe("the page's own gateway", () => {
  it("names the gateways the page reads: once the sign-in there has ended, the page reads no listed gateway until it names them again", async () => {
    const home = homeGateway();
    const sent = twoGateways(home, eastGateway());
    let signedIn = true;
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) =>
      (!String(input).startsWith(EAST) && !signedIn ? json({ error: "unauthorized", message: "sign in" }, 401) : routed(input, init)))(globalThis.fetch));
    const readsOfEast = () => sent.filter((request) => request.gateway === "east").length;
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("signed_in"));

    // The sign-in at the page's own gateway ends: its next read is answered 401.
    const whenItEnded = readsOfEast();
    signedIn = false;
    act(() => { home.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await screen.findByTestId("console-sign-in");
    expect(screen.queryByTestId("console-gateway-strip")).toBeNull();
    // The person comes back to the tab, which reads a listed gateway at once
    // while a list stands: none does, and nothing is asked of EAST from the
    // moment the sign-in state is on the page.
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await settle();
    expect(readsOfEast()).toBe(whenItEnded);

    // Signed in again, the page's own gateway names the list again.
    signedIn = true;
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await homeIsShown();
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("signed_in"));
    expect(readsOfEast()).toBeGreaterThan(whenItEnded);
  });

  it("is asked nothing while a listed gateway is shown, and names its host's list anew when the person goes back: a gateway that left the list meanwhile is gone with the strip", async () => {
    const sent = twoGateways(homeGateway(), eastGateway());
    // The page's own gateway once its host lists no gateway any more.
    const listsNone = homeGateway({});
    let changed = false;
    let askedSince = 0;
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(input).startsWith(EAST) || !changed) return routed(input, init);
      askedSince += 1;
      return listsNone.fetch(input, init);
    })(globalThis.fetch));
    const readsOfEast = () => sent.filter((request) => request.gateway === "east").length;
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");

    // The host takes EAST off its list while the page shows EAST. The page
    // reads its own gateway for nothing meanwhile, a return to the tab included.
    changed = true;
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await settle(1_000);
    expect(askedSince).toBe(0);
    expect(screen.getByTestId("console-gateway-east").getAttribute("aria-current")).toBe("true");
    expect(screen.getByTestId("sidebar-agent:east-only")).toBeTruthy();

    // Back at the page's own gateway, the list is the one it names now.
    await show("home");
    await homeIsShown();
    await waitFor(() => expect(screen.queryByTestId("console-gateway-strip")).toBeNull());
    expect(askedSince).toBeGreaterThan(0);
    await settle(500);
    const whenItLeft = readsOfEast();
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await settle();
    expect(readsOfEast()).toBe(whenItLeft);
  });

  it("shows its sign-in state when the person goes back to it after its sign-in ended while a listed gateway was shown, and the page then reads no listed gateway", async () => {
    const sent = twoGateways(homeGateway(), eastGateway());
    let signedIn = true;
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) =>
      (!String(input).startsWith(EAST) && !signedIn ? json({ error: "unauthorized", message: "sign in" }, 401) : routed(input, init)))(globalThis.fetch));
    const readsOfEast = () => sent.filter((request) => request.gateway === "east").length;
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");

    // The sign-in at the page's own gateway ends. The listed gateway is its
    // own: what it shows the person signed in there stays on the page.
    signedIn = false;
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await settle(500);
    expect(screen.getByTestId("sidebar-agent:east-only")).toBeTruthy();
    expect(screen.queryByTestId("console-sign-in")).toBeNull();

    await show("home");
    await screen.findByTestId("console-sign-in");
    expect(screen.queryByTestId("console-gateway-strip")).toBeNull();
    await settle(500);
    const whenItEnded = readsOfEast();
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await settle();
    expect(readsOfEast()).toBe(whenItEnded);
  });

  it("is never put into the refused state: its typed refusal is the request's own error, and the console goes on", async () => {
    // A host that lists its own console's origin, behind a front that rewrites
    // the Host header, has its own page's writes refused while its access
    // control is off. That is the host's to cure. The page keeps its console:
    // nothing of it is taken away, and later requests still leave.
    const home = homeGateway({});
    let refusing = false;
    const refused: string[] = [];
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
      // While refusing, the gateway answers a message of the page the refusal.
      if (refusing && (init.method ?? "GET") === "POST" && String(init.body ?? "").includes("Refused note")) {
        refused.push(String(input).replace(/\?.*$/, ""));
        return json({ error: CONSOLE_REMOTE_REACH_REFUSAL.error, reason: CONSOLE_REMOTE_REACH_REFUSAL.reason, message: "words" }, CONSOLE_REMOTE_REACH_REFUSAL.status);
      }
      return home.fetch(input, init);
    });
    const write = async (text: string) => {
      const textarea = await screen.findByTestId("chat-composer:planner") as HTMLTextAreaElement;
      await act(async () => {
        fireEvent.change(textarea, { target: { value: text } });
        fireEvent.keyDown(textarea, { key: "Enter" });
        await Promise.resolve();
      });
      await settle();
    };
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await settle(500);
    refusing = true;
    await write("Refused note");
    await waitFor(() => expect(refused.length, "the page's own gateway refused a write of the page").toBeGreaterThan(0));
    expect(screen.queryByTestId("console-reach-refused")).toBeNull();
    expect(screen.getByTestId("meerkat-console")).toBeTruthy();
    // The console still works: it takes the next frame of its stream and
    // reads its gateway again for it.
    refusing = false;
    home.clear();
    act(() => { home.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await waitFor(() => expect(home.requests.some((request) => request.route === "GET /console/experience")).toBe(true));
    expect(screen.queryByTestId("console-reach-refused")).toBeNull();
  });
});

describe("what this browser keeps for a gateway", () => {
  it("is kept under that gateway: a message that waits at the page's own gateway is neither shown nor sent at a listed gateway that names the same storage scope and an agent of the same name", async () => {
    const home = homeGateway();
    const east = eastGateway();
    twoGateways(home, east);
    // The two gateways share nothing, and yet name one storage scope and one
    // agent name: nothing but the gateway's address tells their rows apart.
    const scopeOf = async (gateway: TwoRootGateway) => (await gateway.fetch("/console/experience").then((response) => response.json())).storage_scope;
    expect(await scopeOf(home)).toBe(await scopeOf(east));
    expect(typeof await scopeOf(home)).toBe("string");
    const NOTE = "A note that waits at the page's own gateway";
    // The page's own gateway takes the message and does not answer.
    vi.stubGlobal("fetch", ((routed) => (input: RequestInfo | URL, init: RequestInit = {}) => (
      !String(input).startsWith(EAST) && (init.method ?? "GET") === "POST" && String(init.body ?? "").includes(NOTE)
        ? new Promise<Response>(() => {})
        : routed(input, init)
    ))(globalThis.fetch));
    render(<ConsoleApp baseUrl="" />);
    const composer = await homeIsShown() as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(composer, { target: { value: NOTE } });
      fireEvent.keyDown(composer, { key: "Enter" });
      await Promise.resolve();
    });
    await screen.findByText("Saved in this browser until sent");

    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await screen.findByTestId("chat-composer:planner");
    await settle(1_500);
    // The listed gateway's agent of the same name has no waiting message,
    // and that gateway was asked nothing that carries the note.
    expect(screen.queryByText("Saved in this browser until sent")).toBeNull();
    expect(screen.queryByText(NOTE)).toBeNull();
    expect(east.requests.filter((request) => JSON.stringify(request).includes(NOTE))).toEqual([]);

    // Back at the page's own gateway the message still waits there.
    await show("home");
    await homeIsShown();
    await screen.findByText("Saved in this browser until sent");
    expect(east.requests.filter((request) => JSON.stringify(request).includes(NOTE))).toEqual([]);
  });

  it("is kept under that gateway also where the host names a storage namespace for the page: a draft written for an agent of the page's own gateway is not in the composer of the same-named agent of a listed gateway", async () => {
    // The namespace is the host's for its own gateway. A listed gateway's
    // console is given the gateway's address and nothing else of the host's,
    // so what it keeps is keyed by that address, not by the namespace.
    twoGateways(homeGateway(), eastGateway());
    const HOME_DRAFT = "A draft for the planner of the page's own gateway";
    const EAST_DRAFT = "A draft for the planner of the listed gateway";
    render(<ConsoleApp baseUrl="" storageNamespace="host-namespace" />);
    await savePlannerDraft(HOME_DRAFT);

    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    const there = await screen.findByTestId("chat-composer:planner") as HTMLTextAreaElement;
    expect(there.value).toBe("");
    await savePlannerDraft(EAST_DRAFT);

    await show("home");
    const back = await homeIsShown() as HTMLTextAreaElement;
    await waitFor(() => expect(back.value).toBe(HOME_DRAFT));
  });
});

describe("a listed gateway the page cannot read", () => {
  /** EAST gives the page no answer it may read until `answers` is set. The
   * browser reports a failed request, the same for a gateway that is down
   * and for an answer that a page of another origin is not shown (a sign-in
   * in front of the gateway that answers without the cross-origin headers). */
  function unreadEast(): { answers: boolean } {
    const east = { answers: false };
    twoGateways(homeGateway(), eastGateway());
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(input).startsWith(EAST) && !east.answers) throw new TypeError("Failed to fetch");
      return routed(input, init);
    })(globalThis.fetch));
    return east;
  }

  it("says so in the strip, and the page's own gateway is untouched", async () => {
    unreadEast();
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("unreachable"));
    expect(screen.getByTestId("console-gateway-east").textContent).toBe("East operationsCannot be read");
    expect(screen.getByTestId("meerkat-console")).toBeTruthy();
    expect(screen.queryByTestId("console-sign-in")).toBeNull();
  });

  it("shown, it keeps the strip, says that it cannot be read and offers that gateway's own console", async () => {
    unreadEast();
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    const state = await screen.findByTestId("console-gateway-unread");
    expect(state.textContent).toContain("East operations cannot be read from this console");
    // The page cannot tell a gateway that is down from a sign-in it is not
    // shown: that gateway's own console, in a tab of its own, says which.
    const link = screen.getByTestId("console-gateway-open") as HTMLAnchorElement;
    expect(link.getAttribute("href")).toBe(`${EAST}/console`);
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noopener noreferrer");
    // Nothing of either gateway's views is shown, no bare error stands in for
    // the page, and the strip stays above the state.
    expect(screen.queryByTestId("meerkat-console")).toBeNull();
    expect(screen.queryByTestId("console-error")).toBeNull();
    expect(screen.getByTestId("console-gateway-strip")).toBeTruthy();
    expect(screen.getByTestId("console-gateway-east").getAttribute("aria-current")).toBe("true");

    await show("home");
    await homeIsShown();
    expect(screen.queryByTestId("console-gateway-unread")).toBeNull();
  });

  it("is read again when the person comes back to the tab, and shown once it answers", async () => {
    const east = unreadEast();
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("console-gateway-unread");
    // Still no answer: coming back changes nothing.
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await settle();
    expect(screen.getByTestId("console-gateway-unread")).toBeTruthy();
    // The person signed in at EAST (or EAST came back) and returns to this tab.
    east.answers = true;
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await screen.findByTestId("sidebar-agent:east-only");
    expect(screen.queryByTestId("console-gateway-unread")).toBeNull();
    expect(screen.getByTestId("console-gateway-strip")).toBeTruthy();
  });

  it("is read again when the person asks", async () => {
    const east = unreadEast();
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    const state = await screen.findByTestId("console-gateway-unread");
    east.answers = true;
    await act(async () => { fireEvent.click(state.querySelector("button")!); });
    await screen.findByTestId("sidebar-agent:east-only");
    expect(screen.queryByTestId("console-gateway-unread")).toBeNull();
  });
});

describe("a listed gateway that has not answered yet", () => {
  it("is shown under the strip while it loads, and the person can go back", async () => {
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    let hold = false;
    twoGateways(homeGateway(), eastGateway());
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      if (String(input).startsWith(EAST) && hold) await held;
      return routed(input, init);
    })(globalThis.fetch));
    render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await waitFor(() => expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("signed_in"));
    // From here EAST takes its time over every answer.
    hold = true;
    await act(async () => { fireEvent.click(screen.getByTestId("console-gateway-east")); });
    await screen.findByTestId("console-loading");
    expect(screen.getByTestId("console-gateway-strip")).toBeTruthy();
    expect(screen.getByTestId("console-gateway-east").getAttribute("aria-current")).toBe("true");
    expect(screen.queryByTestId("meerkat-console")).toBeNull();

    await act(async () => { fireEvent.click(screen.getByTestId("console-gateway-home")); });
    await homeIsShown();
    expect(screen.getByTestId("console-gateway-home").getAttribute("aria-current")).toBe("true");
    release();
  });
});

describe("a console whose host gives it another gateway while a listed gateway is shown", () => {
  // A product that embeds the console may change what it gives the console:
  // here the address of the console's own gateway. The list, the choice and
  // the note of which origins take the browser's credentials were the earlier
  // gateway's, and end with it.
  const OTHER = "https://other.example.test";

  it("is that gateway's console at once: the earlier host's list and choice are gone, and neither the listed gateway nor the earlier host is asked anything more", async () => {
    const home = homeGateway();
    const other = createTwoRootGateway({ addressing: false, moreLaunchMembers: ["other-only"], experience: {} });
    const sent = twoGateways(home, eastGateway());
    const toOther: string[] = [];
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      if (!url.startsWith(OTHER)) return routed(input, init);
      toOther.push(url.slice(OTHER.length));
      return other.fetch(url.slice(OTHER.length), init);
    })(globalThis.fetch));
    const view = render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await settle(500);
    const askedOfEast = sent.filter((request) => request.gateway === "east").length;
    const askedOfHome = home.requests.length;

    await act(async () => { view.rerender(<ConsoleApp baseUrl={OTHER} />); });
    // The console is the new gateway's: its roster, and no strip, for it lists none.
    await screen.findByTestId("sidebar-agent:other-only");
    await settle(700);
    expect(screen.queryByTestId("sidebar-agent:east-only")).toBeNull();
    expect(screen.queryByTestId("console-gateway-strip")).toBeNull();
    // The gateway the earlier host listed is asked nothing more, and neither is that host.
    expect(sent.filter((request) => request.gateway === "east").length).toBe(askedOfEast);
    expect(home.requests.length).toBe(askedOfHome);
    // The new gateway was asked for its console.
    expect(toOther.some((path) => path.replace(/\?.*$/, "") === "/console/experience")).toBe(true);
  });

  it("takes no list from an answer of the earlier host that comes after the change", async () => {
    const home = homeGateway();
    const sent = twoGateways(home, eastGateway());
    // The earlier host's gateway takes its time over its document, which lists EAST.
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    vi.stubGlobal("fetch", ((routed) => async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      const response = await routed(input, init);
      if (!url.startsWith(EAST) && url.replace(/\?.*$/, "").endsWith("/console/experience")) await held;
      return response;
    })(globalThis.fetch));
    const view = render(<ConsoleApp baseUrl="" />);
    await waitFor(() => expect(sent.some((request) => request.gateway === "home" && request.path.replace(/\?.*$/, "") === "/console/experience")).toBe(true));
    expect(screen.queryByTestId("console-gateway-strip")).toBeNull();

    // The host gives the console the gateway that document lists, as its own.
    await act(async () => { view.rerender(<ConsoleApp baseUrl={EAST} />); });
    await screen.findByTestId("sidebar-agent:east-only");
    // Now the earlier host's document arrives.
    await act(async () => { release(); });
    await settle(500);
    // It names nothing to this console: there is no strip, and a request to
    // the console's own gateway takes no credentials mode.
    expect(screen.queryByTestId("console-gateway-strip")).toBeNull();
    expect(consoleRequestCredentials(`${EAST}/console/experience`, consolePageOrigin())).toBeUndefined();
  });

  it("asks the gateway it is given as its own gateway from the first request on, also when that is the gateway the earlier host listed and the page showed", async () => {
    const home = homeGateway();
    const sent = twoGateways(home, eastGateway());
    const view = render(<ConsoleApp baseUrl="" />);
    await homeIsShown();
    await show("east");
    await screen.findByTestId("sidebar-agent:east-only");
    await settle(500);
    expect(sent.filter((request) => request.gateway === "east").every((request) => request.credentials === "include")).toBe(true);
    const before = sent.length;
    const askedOfHome = home.requests.length;

    // The host now gives the console that same gateway as its own.
    await act(async () => { view.rerender(<ConsoleApp baseUrl={EAST} />); });
    await settle(700);
    await screen.findByTestId("sidebar-agent:east-only");
    // It is the console's own gateway, not a listed one: it lists none, so there is no strip.
    expect(screen.queryByTestId("console-gateway-strip")).toBeNull();
    // It was asked anew, and no request since the change took the credentials
    // mode: that mode is for a gateway the console's own gateway lists.
    const since = sent.slice(before);
    expect(since.filter((request) => request.gateway === "east" && request.path.replace(/\?.*$/, "") === "/console/experience").length).toBeGreaterThan(0);
    expect(since.filter((request) => request.credentials === "include")).toEqual([]);
    expect(home.requests.length).toBe(askedOfHome);
  });
});

describe("two consoles on one page", () => {
  it("each keeps its own note of the gateways its host lists: when one ends, the other goes on asking the listed gateway it shows with the browser's credentials", async () => {
    const home = homeGateway();
    const east = eastGateway();
    const sent = twoGateways(home, east);
    const first = render(<ConsoleApp baseUrl="" />);
    const second = render(<ConsoleApp baseUrl="" />);
    const inFirst = within(first.container);
    await inFirst.findByTestId("chat-composer:planner");
    await within(second.container).findByTestId("chat-composer:planner");
    // The first console shows the listed gateway.
    await act(async () => { fireEvent.click(await inFirst.findByTestId("console-gateway-east")); });
    await inFirst.findByTestId("sidebar-agent:east-only");
    await settle(500);

    // The second console ends.
    await act(async () => { second.unmount(); });
    await settle();
    const before = sent.length;
    // What the person does in the first console is still done at the listed
    // gateway with the browser's credentials.
    const composer = await inFirst.findByTestId("chat-composer:planner") as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(composer, { target: { value: "A note after the other console ended" } });
      fireEvent.keyDown(composer, { key: "Enter" });
      await Promise.resolve();
    });
    await waitFor(() => expect(east.requests.filter((request) => JSON.stringify(request).includes("after the other console ended")).length).toBeGreaterThan(0));
    const since = sent.slice(before).filter((request) => request.gateway === "east");
    expect(since.length).toBeGreaterThan(0);
    expect(since.filter((request) => request.credentials !== "include")).toEqual([]);

    // When the first console ends too, no origin takes the credentials mode.
    await act(async () => { first.unmount(); });
    expect(consoleRequestCredentials(`${EAST}/console/experience`, consolePageOrigin())).toBeUndefined();
  });
});

describe("anonymous team ordinal lifetime", () => {
  const A = "1f1c2d3e-4a5b-4c6d-8e7f-9a0b1c2d3e4f";
  const B = "6f1c2d3e-4a5b-4c6d-8e7f-9a0b1c2d3e4f";
  const C = "9b8a7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";
  const teams = (...ids: string[]) => ({
    topology: { live_snapshot: { mob_id: "ops-team", mobs: [
      { mob_id: "ops-team", state: "running", member_count: 2 },
      { mob_id: "research", parent_mob_id: "ops-team", host_identity: "planner", state: "running", member_count: 1 },
      ...ids.map(mob_id => ({ mob_id, state: "running", member_count: 0 })),
    ] } },
  });
  const displayed = (root: HTMLElement, id: string) =>
    within(root).queryByTestId(`sidebar-mob-toggle:${id}`)?.querySelector(".sidebar__mob-label")?.textContent;
  const expectNumber = (root: HTMLElement, id: string, n: number) =>
    waitFor(() => expect(displayed(root, id)).toBe(`Team ${n}`));

  it("keeps a returning team's number through roster reloads, but resets on a new storage scope", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      const home = homeGateway(teams(A, B));
      twoGateways(home, eastGateway());
      const { container } = render(<ConsoleApp baseUrl="" />);
      await expectNumber(container, B, 2);
      const refresh = async (experience: Record<string, unknown>) => {
        home.set({ experience });
        await act(async () => { await vi.advanceTimersByTimeAsync(15_000); });
      };
      await refresh(teams(B, C));
      await expectNumber(container, C, 3);
      expect(displayed(container, A)).toBeUndefined();
      await refresh(teams(C, A));
      await expectNumber(container, A, 1);
      expect(displayed(container, C)).toBe("Team 3");
      await refresh({ ...teams(C, A), storage_scope: "console-storage:v1:replacement" });
      await expectNumber(container, C, 2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("restarts numbering for a listed gateway and when switching back home", async () => {
    const home = homeGateway({ gateways: [EAST_ENTRY], ...teams(A, B) });
    twoGateways(home, eastGateway(teams(B, C)));
    const { container } = render(<ConsoleApp baseUrl="" />);
    await expectNumber(container, B, 2);
    await show("east");
    await expectNumber(container, B, 1);
    await expectNumber(container, C, 2);
    home.set({ experience: { gateways: [EAST_ENTRY], ...teams(B, C) } });
    await show("home");
    await homeIsShown();
    await expectNumber(container, B, 1);
    expect(screen.getByTestId("console-gateway-home").getAttribute("aria-current")).toBe("true");
  });

  it("isolates two consoles using the same storage and starts fresh after unmount", async () => {
    const home = homeGateway(teams(A, B));
    twoGateways(home, eastGateway());
    const first = render(<ConsoleApp baseUrl="" />);
    await expectNumber(first.container, B, 2);
    home.set({ experience: teams(B, C) });
    const second = render(<ConsoleApp baseUrl="" />);
    await expectNumber(second.container, B, 1);
    expect(displayed(first.container, B)).toBe("Team 2");
    first.unmount();
    const third = render(<ConsoleApp baseUrl="" />);
    await expectNumber(third.container, B, 1);
    expect(displayed(second.container, C)).toBe("Team 2");
  });

  it("starts fresh when the host changes the namespace on an existing root", async () => {
    const home = homeGateway(teams(A, B));
    twoGateways(home, eastGateway());
    const app = render(<ConsoleApp baseUrl="" storageNamespace="first" />);
    await expectNumber(app.container, B, 2);
    home.set({ experience: teams(B, C) });
    app.rerender(<ConsoleApp baseUrl="" storageNamespace="second" />);
    await expectNumber(app.container, B, 1);
  });
});
