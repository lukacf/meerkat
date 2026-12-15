/**
 * `MetaRuntime.listIdentities`: the roster as the Console lists it, read
 * over the gateway's Console HTTP route.
 *
 * The gateway serves `meta/console/list_identities` on `POST /console/rpc`
 * alone. These rows stand a scripted `fetch` in for the route and pin what
 * the call sends, how it reads a listing, and what each answer that is no
 * listing becomes. Nothing here starts a gateway.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";

import * as sdk from "../src/index.js";
import {
  ContractMismatchError,
  NotConnectedError,
  RpcError,
  TransportError,
} from "../src/errors.js";
import { MetaRuntime } from "../src/runtime.js";
import { parseConsoleIdentityRecord } from "../src/types.js";
import { runtimeConfig } from "./runtime-config.js";

const METHOD = "meta/console/list_identities";

interface Posted {
  url: string;
  method: string | undefined;
  headers: Record<string, string>;
  body: Record<string, unknown>;
}

/** A runtime whose gateway answers the Console route as `answer` says. */
async function listed(
  answer: (posted: Posted) => Response | Promise<Response>,
  base: string | null = "http://127.0.0.1:9",
): Promise<{ result?: unknown; error?: unknown; posted: Posted[] }> {
  const runtime = new MetaRuntime(runtimeConfig());
  if (base !== null) runtime.setRustHttpBase(base);
  const posted: Posted[] = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = (async (url: string | URL | Request, init?: RequestInit) => {
    const request: Posted = {
      url: String(url),
      method: init?.method,
      headers: { ...(init?.headers as Record<string, string>) },
      body: JSON.parse(String(init?.body)) as Record<string, unknown>,
    };
    posted.push(request);
    return answer(request);
  }) as typeof fetch;
  try {
    return { result: await runtime.listIdentities(), posted };
  } catch (error) {
    return { error, posted };
  } finally {
    globalThis.fetch = originalFetch;
  }
}

/** The route's answer with `result`, under the request's own id. */
function result(value: unknown): (posted: Posted) => Response {
  return (posted) =>
    new Response(JSON.stringify({ jsonrpc: "2.0", id: posted.body.id, result: value }), {
      headers: { "content-type": "application/json" },
    });
}

// Every member has a value of its own, so a read of one member from another
// member's place on the wire shows.
const SCOUT = {
  identity: "scout",
  display_name: "Scout",
  runtime_key: "newsroom",
  runtime_member_id: "rt:scout:0",
  session_id: "0198a1c2-0000-7000-8000-000000000001",
  member_id: "member-scout",
  visibility: "addressable",
  addressable: true,
  health: "ready",
  labels: { role: "researcher", group: "Review" },
  presentation_group: " News ",
  topology_peers: ["editor"],
};

describe("identity listing over the Console route", () => {
  it("posts one JSON-RPC request to the Console route and reads the listing", async () => {
    const { result: records, posted } = await listed(result({ identities: [SCOUT] }));
    assert.equal(posted.length, 1);
    assert.equal(posted[0].url, "http://127.0.0.1:9/console/rpc");
    assert.equal(posted[0].method, "POST");
    assert.deepEqual(posted[0].headers, {
      "content-type": "application/json",
      accept: "application/json",
    });
    assert.equal(posted[0].body.jsonrpc, "2.0");
    assert.equal(posted[0].body.method, METHOD);
    assert.deepEqual(posted[0].body.params, {});
    assert.equal(typeof posted[0].body.id, "string");
    assert.deepEqual(records, [
      {
        identity: "scout",
        displayName: "Scout",
        runtimeKey: "newsroom",
        runtimeMemberId: "rt:scout:0",
        visibility: "addressable",
        addressable: true,
        health: "ready",
        sessionId: "0198a1c2-0000-7000-8000-000000000001",
        topologyPeers: ["editor"],
        labels: { role: "researcher", group: "Review" },
        memberId: "member-scout",
        presentationGroup: "News",
      },
    ]);
  });

  it("joins a base that ends in a slash once", async () => {
    const { posted } = await listed(result({ identities: [] }), "http://127.0.0.1:9/");
    assert.equal(posted[0].url, "http://127.0.0.1:9/console/rpc");
  });

  it("reads a member the gateway says little of", async () => {
    // What the gateway leaves out: a member without a session or a binding,
    // without peers, without labels.
    const { result: records } = await listed(result({ identities: [{ identity: "editor" }] }));
    assert.deepEqual(records, [
      {
        identity: "editor",
        displayName: "",
        runtimeKey: "",
        runtimeMemberId: "",
        visibility: "",
        addressable: false,
        health: "",
        sessionId: null,
        topologyPeers: [],
        labels: {},
        memberId: null,
      },
    ]);
  });

  it("keeps what is a text and leaves out what is not", () => {
    const record = parseConsoleIdentityRecord({
      identity: "scout",
      session_id: 7,
      member_id: ["scout"],
      addressable: "yes",
      labels: { role: "researcher", rank: 3 },
      topology_peers: ["editor", 4],
    });
    assert.equal(record.sessionId, null);
    assert.equal(record.memberId, null);
    assert.equal(record.addressable, false);
    assert.deepEqual(record.labels, { role: "researcher" });
    assert.deepEqual(record.topologyPeers, ["editor"]);
    // The gateway writes `null` for neither; it reads as none all the same.
    const none = parseConsoleIdentityRecord({ identity: "scout", session_id: null, member_id: null });
    assert.deepEqual([none.sessionId, none.memberId], [null, null]);
  });

  it("refuses malformed presentation groups", () => {
    assert.throws(
      () => parseConsoleIdentityRecord({ identity: "editor", presentation_group: 7 }),
      ContractMismatchError,
    );
  });

  it("refuses a record that names no identity", async () => {
    for (const record of [{}, { identity: 7 }, { display_name: "Scout" }]) {
      assert.throws(() => parseConsoleIdentityRecord(record), ContractMismatchError);
    }
    const { error } = await listed(result({ identities: [SCOUT, { display_name: "nobody" }] }));
    assert.ok(error instanceof ContractMismatchError, String(error));
    assert.equal(error.message, "a Console identity record names no identity");
  });

  it("reads an answer that lists nothing as no member", async () => {
    for (const value of [{}, { identities: null }, { identities: "scout" }, null, []]) {
      const { result: records, error } = await listed(result(value));
      assert.equal(error, undefined, JSON.stringify(value));
      assert.deepEqual(records, [], JSON.stringify(value));
    }
    // An entry that is no record is passed over.
    const { result: records } = await listed(result({ identities: ["scout", null, 7, SCOUT] }));
    assert.deepEqual((records as { identity: string }[]).map((one) => one.identity), ["scout"]);
  });

  it("needs the gateway's HTTP base, and asks nothing without it", async () => {
    const { error, posted } = await listed(result({ identities: [] }), null);
    assert.ok(error instanceof NotConnectedError, String(error));
    assert.equal(
      error.message,
      `${METHOD} is served over the Console HTTP route and requires rustHttpBaseUrl: ` +
        "start the gateway or call runtime.setRustHttpBase(...)",
    );
    assert.deepEqual(posted, []);
  });

  it("throws the gateway's JSON-RPC error as the SDK's typed error", async () => {
    const { error } = await listed(
      (posted) =>
        new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: posted.body.id,
            error: { code: -32601, message: "Method not found", data: { kind: "unknown_method" } },
          }),
        ),
    );
    assert.ok(error instanceof RpcError, String(error));
    assert.equal(error.code, -32601);
    assert.equal(error.message, "Method not found");
    assert.equal(error.method, METHOD);
    assert.deepEqual(error.data, { kind: "unknown_method" });
  });

  it("throws the refusal of a caller the Console does not admit as that error too", async () => {
    // The route answers a caller without a valid token with the status 401
    // and a JSON-RPC error: the error is what the caller is told.
    let requestId: unknown;
    const { error } = await listed((posted) => {
      requestId = posted.body.id;
      return new Response(
        JSON.stringify({
          jsonrpc: "2.0",
          id: posted.body.id,
          error: {
            code: -32600,
            message: "unauthorized: console rpc requires a valid auth token",
            data: { kind: "unauthenticated", http_status: 401 },
          },
        }),
        { status: 401 },
      );
    });
    assert.ok(error instanceof RpcError, String(error));
    assert.equal(error.code, -32600);
    assert.equal(error.message, "unauthorized: console rpc requires a valid auth token");
    assert.deepEqual(error.data, { kind: "unauthenticated", http_status: 401 });
    assert.equal(error.requestId, requestId);
  });

  const noResult: [string, () => Response, string][] = [
    [
      "a status and a text",
      () => new Response("upstream gone", { status: 502 }),
      `console RPC ${METHOD} failed (status=502): upstream gone`,
    ],
    [
      "a status and nothing",
      () => new Response("", { status: 503, statusText: "Service Unavailable" }),
      `console RPC ${METHOD} failed (status=503): Service Unavailable`,
    ],
    [
      "a status and a JSON object that is no error",
      () => new Response(JSON.stringify({ detail: "busy" }), { status: 500 }),
      `console RPC ${METHOD} failed (status=500): {"detail":"busy"}`,
    ],
    [
      "a status and a JSON value that is no object",
      () => new Response("[]", { status: 500 }),
      `console RPC ${METHOD} failed (status=500): []`,
    ],
    [
      "a text that is no JSON",
      () => new Response("<html></html>"),
      `console RPC ${METHOD} returned non-JSON response`,
    ],
    [
      "a JSON value that is no object",
      () => new Response('"scout"'),
      `console RPC ${METHOD} returned a response that is no JSON object`,
    ],
    [
      "a JSON list",
      () => new Response("[]"),
      `console RPC ${METHOD} returned a response that is no JSON object`,
    ],
    ["nothing", () => new Response("  "), `console RPC ${METHOD} returned an empty response`],
  ];
  for (const [name, answer, sentence] of noResult) {
    it(`throws a transport error for an answer that is no result: ${name}`, async () => {
      const { error } = await listed(answer);
      assert.ok(error instanceof TransportError, String(error));
      assert.equal(error.message, sentence);
    });
  }

  it("throws a transport error with its cause when the route cannot be reached", async () => {
    const refused = new TypeError("fetch failed");
    const { error } = await listed(() => {
      throw refused;
    });
    assert.ok(error instanceof TransportError, String(error));
    assert.equal(error.message, `console RPC ${METHOD} failed: fetch failed`);
    assert.equal(error.cause, refused);
  });

  it("is exported from the package", () => {
    assert.equal(typeof sdk.parseConsoleIdentityRecord, "function");
    assert.equal(typeof sdk.MetaRuntime.prototype.listIdentities, "function");
  });
});
