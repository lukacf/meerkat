import { afterEach, describe, expect, it, vi } from "vitest";

import { CONSOLE_GATEWAYS_LIMIT, CONSOLE_REMOTE_REACH_REFUSAL } from "./contract";
import { createHttpConsoleTransport } from "./headless";
import {
  consoleRequestCredentials,
  consoleRequestUrl,
  experienceOfListedGateway,
  gatewayOrigin,
  isRemoteReachRefusal,
  listedGatewayConsoleUrl,
  listedGatewaysOf,
  listedGatewayStateOfExperience,
  listedGatewayStateOfFailure,
  noteListedGateways,
  type ListedGateway,
} from "./listed-gateways";

const PAGE = "https://home.example.test";
const EAST: ListedGateway = { id: "east", name: "East operations", baseUrl: "https://east.example.test" };
const WEST: ListedGateway = { id: "west", name: "West operations", baseUrl: "http://127.0.0.1:8443" };

afterEach(() => {
  noteListedGateways([]);
  vi.unstubAllGlobals();
});

describe("the form of a listed gateway's address", () => {
  it("takes an http or https origin in its serialized form", () => {
    expect(gatewayOrigin("https://east.example.test")).toBe("https://east.example.test");
    expect(gatewayOrigin("http://127.0.0.1:8443")).toBe("http://127.0.0.1:8443");
    expect(gatewayOrigin("https://east.example.test:8443")).toBe("https://east.example.test:8443");
  });

  it("refuses everything that is not such an origin alone", () => {
    for (const value of [
      "https://east.example.test/",
      "https://east.example.test/console",
      "https://east.example.test?x=1",
      "https://east.example.test#top",
      "https://person:secret@east.example.test",
      "https://EAST.example.test",
      "https://east.example.test:443",
      "http://east.example.test:80",
      "ftp://east.example.test",
      "east.example.test",
      "//east.example.test",
      "null",
      "*",
      "",
      null,
      undefined,
      42,
      { href: "https://east.example.test" },
    ]) {
      expect(gatewayOrigin(value), String(value)).toBeNull();
    }
  });
});

describe("the gateways an experience document lists", () => {
  it("reads the list in the host's order", () => {
    const experience = {
      gateways: [
        { id: "east", name: "East operations", base_url: "https://east.example.test" },
        { id: "west", name: " West operations ", base_url: "http://127.0.0.1:8443" },
      ],
    };
    expect(listedGatewaysOf(experience, PAGE)).toEqual([EAST, WEST]);
  });

  it("lists nothing for a document without the list", () => {
    for (const experience of [{}, { gateways: null }, { gateways: {} }, { gateways: "east" }, null, undefined, []]) {
      expect(listedGatewaysOf(experience, PAGE)).toEqual([]);
    }
  });

  it("leaves out an entry outside the form, and keeps the entries around it", () => {
    const experience = {
      gateways: [
        { id: "East", name: "Upper case id", base_url: "https://a.example.test" },
        { id: "-east", name: "Id starts with a hyphen", base_url: "https://b.example.test" },
        { id: "e".repeat(33), name: "Id too long", base_url: "https://c.example.test" },
        { id: "no-name", name: "   ", base_url: "https://d.example.test" },
        { id: "long-name", name: "n".repeat(81), base_url: "https://e.example.test" },
        { id: "path", name: "Address with a path", base_url: "https://f.example.test/console" },
        { id: "slash", name: "Address with a slash", base_url: "https://g.example.test/" },
        { id: "no-address", name: "No address" },
        "east",
        null,
        { id: "east", name: "East operations", base_url: "https://east.example.test" },
      ],
    };
    expect(listedGatewaysOf(experience, PAGE)).toEqual([EAST]);
  });

  it("leaves out a repeated id, a repeated origin and the page's own origin", () => {
    const experience = {
      gateways: [
        { id: "east", name: "East operations", base_url: "https://east.example.test" },
        { id: "east", name: "Same id, another address", base_url: "https://other.example.test" },
        { id: "east-2", name: "Another id, same address", base_url: "https://east.example.test" },
        { id: "home", name: "The page's own gateway", base_url: PAGE },
      ],
    };
    expect(listedGatewaysOf(experience, PAGE)).toEqual([EAST]);
  });

  it("stops at the contract's limit", () => {
    const experience = {
      gateways: Array.from({ length: CONSOLE_GATEWAYS_LIMIT + 4 }, (_, index) => ({
        id: `gw-${index}`,
        name: `Gateway ${index}`,
        base_url: `https://gw-${index}.example.test`,
      })),
    };
    const listed = listedGatewaysOf(experience, PAGE);
    expect(listed).toHaveLength(CONSOLE_GATEWAYS_LIMIT);
    expect(listed[CONSOLE_GATEWAYS_LIMIT - 1].id).toBe(`gw-${CONSOLE_GATEWAYS_LIMIT - 1}`);
  });
});

describe("which requests carry the browser's credentials to another origin", () => {
  it("none, before the page was told a list", () => {
    expect(consoleRequestCredentials(`${EAST.baseUrl}/console/experience`, PAGE)).toBeUndefined();
    expect(consoleRequestCredentials("/console/experience", PAGE)).toBeUndefined();
  });

  it("a request to a listed gateway, and no other", () => {
    noteListedGateways([EAST, WEST]);
    expect(consoleRequestCredentials(`${EAST.baseUrl}/console/experience`, PAGE)).toBe("include");
    expect(consoleRequestCredentials(`${WEST.baseUrl}/console/rpc`, PAGE)).toBe("include");
    expect(consoleRequestCredentials(`${EAST.baseUrl}/blobs/b1`, PAGE)).toBe("include");
    // The page's own gateway: by a path, and by its whole address.
    expect(consoleRequestCredentials("/console/experience", PAGE)).toBeUndefined();
    expect(consoleRequestCredentials(`${PAGE}/console/rpc`, PAGE)).toBeUndefined();
    // An origin the host did not list, a near miss included.
    expect(consoleRequestCredentials("https://elsewhere.example.test/console/experience", PAGE)).toBeUndefined();
    expect(consoleRequestCredentials("http://east.example.test/console/experience", PAGE)).toBeUndefined();
    expect(consoleRequestCredentials("https://east.example.test:8443/console/experience", PAGE)).toBeUndefined();
    expect(consoleRequestCredentials("https://east.example.test.evil.example/console/experience", PAGE)).toBeUndefined();
  });

  it("never the page's own origin, listed or not", () => {
    noteListedGateways([{ id: "self", name: "Self", baseUrl: PAGE }]);
    expect(consoleRequestCredentials(`${PAGE}/console/experience`, PAGE)).toBeUndefined();
    expect(consoleRequestCredentials("/console/experience", PAGE)).toBeUndefined();
  });

  it("no request once the list is empty again, and none it cannot read as an address", () => {
    noteListedGateways([EAST]);
    expect(consoleRequestCredentials("not a url", null)).toBeUndefined();
    expect(consoleRequestCredentials("", PAGE)).toBeUndefined();
    noteListedGateways([]);
    expect(consoleRequestCredentials(`${EAST.baseUrl}/console/experience`, PAGE)).toBeUndefined();
  });

  it("keeps a list for each console that names itself: a console's new list and its end leave another console's list as it is", () => {
    const first = {};
    const second = {};
    const mode = (gateway: { baseUrl: string }) => consoleRequestCredentials(`${gateway.baseUrl}/console/experience`, PAGE);
    noteListedGateways([EAST], first);
    noteListedGateways([EAST, WEST], second);
    expect([mode(EAST), mode(WEST)]).toEqual(["include", "include"]);
    // The second console's list changes: what only it listed takes the mode no more.
    noteListedGateways([EAST], second);
    expect([mode(EAST), mode(WEST)]).toEqual(["include", undefined]);
    // The second console ends: the first one's list stands.
    noteListedGateways([], second);
    expect([mode(EAST), mode(WEST)]).toEqual(["include", undefined]);
    // A list told for the page, by a caller that names no console, is one more list.
    noteListedGateways([WEST]);
    expect([mode(EAST), mode(WEST)]).toEqual(["include", "include"]);
    noteListedGateways([]);
    expect([mode(EAST), mode(WEST)]).toEqual(["include", undefined]);
    // The first console ends: no origin takes the mode.
    noteListedGateways([], first);
    expect([mode(EAST), mode(WEST)]).toEqual([undefined, undefined]);
  });

  it("reads the address of each kind of fetch input", () => {
    expect(consoleRequestUrl("https://east.example.test/console/rpc")).toBe("https://east.example.test/console/rpc");
    expect(consoleRequestUrl(new URL("https://east.example.test/console/rpc"))).toBe("https://east.example.test/console/rpc");
    expect(consoleRequestUrl({ url: "https://east.example.test/console/rpc" })).toBe("https://east.example.test/console/rpc");
    expect(consoleRequestUrl(null)).toBe("");
  });
});

describe("a listed gateway's refusal while its access control is off", () => {
  const body = (value: unknown) => JSON.stringify(value);
  const refusal = { error: CONSOLE_REMOTE_REACH_REFUSAL.error, reason: CONSOLE_REMOTE_REACH_REFUSAL.reason, message: "words for a person" };

  it("is the contract's status and its two words", () => {
    expect(isRemoteReachRefusal(403, body(refusal))).toBe(true);
    expect(isRemoteReachRefusal(403, body({ ...refusal, message: undefined }))).toBe(true);
  });

  it("is nothing else", () => {
    expect(isRemoteReachRefusal(401, body(refusal))).toBe(false);
    expect(isRemoteReachRefusal(200, body(refusal))).toBe(false);
    expect(isRemoteReachRefusal(403, body({ ...refusal, error: "access_denied" }))).toBe(false);
    expect(isRemoteReachRefusal(403, body({ ...refusal, reason: "another_reason" }))).toBe(false);
    expect(isRemoteReachRefusal(403, body({ error: { code: -32030, message: "remote_reach_refused access_control_off" } }))).toBe(false);
    expect(isRemoteReachRefusal(403, body({ message: "remote_reach_refused: access_control_off" }))).toBe(false);
    expect(isRemoteReachRefusal(403, "remote_reach_refused access_control_off")).toBe(false);
    expect(isRemoteReachRefusal(403, "")).toBe(false);
    expect(isRemoteReachRefusal(403, "[]")).toBe(false);
  });
});

describe("what the page knows of a listed gateway", () => {
  // Two agents, a module, and a row that names no kind (read as a module's).
  const rows = [
    { kind: "mob_agent", identity: "planner" },
    { kind: "member", identity: "ops/reviewer" },
    { kind: "module_agent", identity: "scheduler" },
    { identity: "unnamed" },
  ];

  it("an answered read with a named person is signed in, with the agents the document lists", () => {
    const experience = {
      access: { available: true, enabled: true, subject: "ada@example.test" },
      agent_sidebar: { live_snapshot: { agents: rows } },
    };
    expect(listedGatewayStateOfExperience(experience)).toEqual({ kind: "signed_in", agents: 2 });
    expect(listedGatewayStateOfExperience({ access: { enabled: true, subject: "ada@example.test" } })).toEqual({ kind: "signed_in", agents: 0 });
  });

  it("an answered read that names no one, where people are told apart, asks for a sign-in", () => {
    for (const subject of [null, undefined, "", "   "]) {
      const experience = { access: { available: true, enabled: true, subject }, agent_sidebar: { live_snapshot: { agents: rows } } };
      expect(listedGatewayStateOfExperience(experience)).toEqual({ kind: "sign_in" });
    }
  });

  it("an answered read of a document without an enforced access section is read as it is", () => {
    expect(listedGatewayStateOfExperience({ agent_sidebar: { live_snapshot: { agents: rows } } })).toEqual({ kind: "signed_in", agents: 2 });
    expect(listedGatewayStateOfExperience({ access: { enabled: false, subject: null }, agent_sidebar: { live_snapshot: { agents: rows } } })).toEqual({ kind: "signed_in", agents: 2 });
  });

  it("a failed read is the refusal, a sign-in, or no answer the page can read", () => {
    expect(listedGatewayStateOfFailure({ httpStatus: 403, remoteReachRefused: true })).toEqual({ kind: "refused" });
    expect(listedGatewayStateOfFailure({ httpStatus: 401 })).toEqual({ kind: "sign_in" });
    expect(listedGatewayStateOfFailure({ transportFailure: "sign_in_redirect" })).toEqual({ kind: "sign_in" });
    expect(listedGatewayStateOfFailure({ transportFailure: "connection_failed" })).toEqual({ kind: "unreachable" });
    expect(listedGatewayStateOfFailure({ transportFailure: "timeout" })).toEqual({ kind: "unreachable" });
    expect(listedGatewayStateOfFailure({ httpStatus: 403 })).toEqual({ kind: "unreachable" });
    expect(listedGatewayStateOfFailure({ httpStatus: 500 })).toEqual({ kind: "unreachable" });
    expect(listedGatewayStateOfFailure(new Error("anything"))).toEqual({ kind: "unreachable" });
    expect(listedGatewayStateOfFailure(null)).toEqual({ kind: "unreachable" });
  });

  it("a sign-in happens at the gateway's own Console", () => {
    expect(listedGatewayConsoleUrl(EAST)).toBe("https://east.example.test/console");
  });
});

describe("the document of a listed gateway as this page takes it", () => {
  const answered = {
    contract_version: "0.6.0",
    runtime_id: "east-runtime",
    console_bundle: "console-app.east-build.js",
    gateways: [{ id: "north", name: "North", base_url: "https://north.example.test" }],
    voice: { available: false, readiness_method: "meta/console/voice/readiness" },
    access: { available: true, enabled: true, subject: "ada@example.test" },
    console_config: {
      title: "East operations",
      panel_modules: ["/console/assets/east-panels.js"],
      mcp_apps_sandbox_url: "https://sandbox.east.example.test/",
      sign_out: { href: "/oauth2/sign_out", method: "post" },
      attention: { sources: [{ id: "tickets", href: "/attention/tickets.json" }] },
      brand: { label: "East", logo_url: "/console/assets/east.svg", logo_alt: "East" },
      agent_list: { group_by: "team" },
      actions: { show_retire: false },
    },
    agent_sidebar: { live_snapshot: { agents: [{ kind: "mob_agent", identity: "planner" }] } },
  };

  it("leaves out what names a script, a module or a path of that gateway's own page, its voice door and its own list", () => {
    const taken = experienceOfListedGateway(answered) as Record<string, any>;
    expect(taken.gateways).toBeUndefined();
    expect(taken.voice).toBeUndefined();
    expect(taken.console_config.panel_modules).toBeUndefined();
    expect(taken.console_config.mcp_apps_sandbox_url).toBeUndefined();
    expect(taken.console_config.sign_out).toBeUndefined();
    expect(taken.console_config.attention).toBeUndefined();
    expect(taken.console_config.brand).toEqual({ label: "East", logo_alt: "East" });
  });

  it("leaves out the bundle that gateway serves its own page: this page runs its own gateway's", () => {
    // The page compares the bundle it runs with the one its gateway serves and
    // asks for a reload when they differ. A listed gateway of another build
    // would raise that notice, and a reload would not cure it.
    const taken = experienceOfListedGateway(answered) as Record<string, any>;
    expect("console_bundle" in taken).toBe(false);
  });

  it("keeps everything else as the gateway answered it, and does not change the document given", () => {
    const before = JSON.stringify(answered);
    const taken = experienceOfListedGateway(answered) as Record<string, any>;
    expect(taken.contract_version).toBe("0.6.0");
    expect(taken.runtime_id).toBe("east-runtime");
    expect(taken.access).toBe(answered.access);
    expect(taken.agent_sidebar).toBe(answered.agent_sidebar);
    expect(taken.console_config.title).toBe("East operations");
    expect(taken.console_config.agent_list).toEqual({ group_by: "team" });
    expect(taken.console_config.actions).toEqual({ show_retire: false });
    expect(JSON.stringify(answered)).toBe(before);
  });

  it("takes a document without those members as it is, and anything that is no document unchanged", () => {
    expect(experienceOfListedGateway({ contract_version: "0.6.0" })).toEqual({ contract_version: "0.6.0" });
    expect(experienceOfListedGateway({ console_config: { title: "East" } })).toEqual({ console_config: { title: "East" } });
    expect(experienceOfListedGateway(null)).toBeNull();
    expect(experienceOfListedGateway("text")).toBe("text");
  });

  it("is what this package's transport of a listed gateway hands on, while its transport of the page's own gateway hands on the document as answered", async () => {
    const asked: string[] = [];
    vi.stubGlobal("fetch", async (input: RequestInfo | URL) => {
      asked.push(String(input));
      return new Response(JSON.stringify(answered), { status: 200, headers: { "content-type": "application/json" } });
    });
    const listed = await createHttpConsoleTransport({ baseUrl: EAST.baseUrl, listedGateway: true }).loadExperience() as Record<string, any>;
    expect(listed).toEqual(experienceOfListedGateway(answered));
    expect(listed.console_config.panel_modules).toBeUndefined();
    expect(listed.gateways).toBeUndefined();
    const own = await createHttpConsoleTransport({ baseUrl: "" }).loadExperience();
    expect(own).toEqual(answered);
    expect(asked).toHaveLength(2);
    expect(asked[0].startsWith(`${EAST.baseUrl}/console/experience`)).toBe(true);
    expect(asked[1].startsWith("/console/experience")).toBe(true);
  });

  it("leaves out a sidebar button that names a page of that gateway, and keeps its other buttons", () => {
    // A docked panel is a same-origin path that runs with the page's own
    // session, and a relative link names the page's own origin: in this page
    // both would be this page's, chosen by another gateway's configuration.
    const withButtons = {
      ...answered,
      console_config: {
        ...answered.console_config,
        sidebar: {
          visible_controls: ["roster", "logs"],
          buttons: [
            { id: "reviews", label: "Reviews", panel: "/host/reviews" },
            { id: "relative", label: "Runbook", href: "/runbook" },
            { id: "bare", label: "Notes", href: "notes.html" },
            { id: "no-scheme", label: "Elsewhere", href: "//elsewhere.example.test/ops" },
            { id: "script", label: "Script", href: "javascript:void(0)" },
            { id: "number", label: "Number", href: 42 },
            { id: "board", label: "Ops board", href: "https://example.test/ops", target: "_blank" },
            { id: "plain", label: "Plain board", href: "http://example.test/ops" },
            { id: "logs", label: "Logs", control: "logs" },
            { id: "both", label: "Both", href: "https://example.test/ops", panel: "/host/reviews" },
            "not a button",
          ],
        },
      },
    };
    const before = JSON.stringify(withButtons);
    const taken = experienceOfListedGateway(withButtons) as Record<string, any>;
    expect(taken.console_config.sidebar.visible_controls).toEqual(["roster", "logs"]);
    expect(taken.console_config.sidebar.buttons).toEqual([
      { id: "board", label: "Ops board", href: "https://example.test/ops", target: "_blank" },
      { id: "plain", label: "Plain board", href: "http://example.test/ops" },
      { id: "logs", label: "Logs", control: "logs" },
    ]);
    expect(JSON.stringify(withButtons)).toBe(before);
  });

  it("takes a sidebar without buttons as it is, and leaves out buttons that are no list", () => {
    expect(experienceOfListedGateway({ console_config: { sidebar: { visible_controls: ["roster"] } } }))
      .toEqual({ console_config: { sidebar: { visible_controls: ["roster"] } } });
    expect(experienceOfListedGateway({ console_config: { sidebar: { hidden_controls: ["logs"], buttons: "all" } } }))
      .toEqual({ console_config: { sidebar: { hidden_controls: ["logs"] } } });
  });
});
