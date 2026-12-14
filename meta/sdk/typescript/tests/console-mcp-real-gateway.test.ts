/**
 * The Console's MCP door against a real gateway. Opt in with
 * META_RPC_GATEWAY_BIN, as in identities-real-gateway.test.ts. No provider
 * key and no model turn are used: every tool a row calls is a read, and the
 * one agent of the roster is sent nothing.
 *
 * A gateway launched with the builder's `consoleMcp()` names the door among
 * its feature capabilities and answers an MCP client at
 * `runtime.consoleMcpUrl` as the caller its Console resolves. A gateway
 * launched without the option has no such path.
 */
import { it } from "node:test";
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import * as sdk from "../src/index.js";
import { Meta } from "../src/index.js";
import type { MetaRuntime } from "../src/index.js";

import { enterOwnHomes } from "./own-homes.js";

const gateway = process.env.META_RPC_GATEWAY_BIN;
const skip = !gateway && "META_RPC_GATEWAY_BIN is not set";

const MOB_TOML = `[mob]
id = "console-mcp-typescript"

[profiles.researcher]
model = "claude-haiku-5-5"
runtime_mode = "turn_driven"
external_addressable = true
`;

// The person the rows sign in as, and the key the gateway trusts for the
// sign-in tokens of its Console. Both exist only in these rows.
const PERSON = "door-rows@example.test";
const SIGNING_KEY = "console-mcp-rows-signing-key";
// The defaults of a gateway's shared-secret sign-in configuration.
const ISSUER = "http://127.0.0.1/meta-gateway";
const AUDIENCE = "persistent-gateway";

// The revision of the protocol the rows speak.
const REVISION = "2025-06-18";

const segment = (value: Buffer | string): string => Buffer.from(value).toString("base64url");

/**
 * A sign-in token of `email` as a front holding the gateway's shared secret
 * mints it, good for five minutes.
 */
function signInToken(email: string = PERSON): string {
  const header = segment(JSON.stringify({ alg: "HS256", typ: "JWT" }));
  const claims = segment(JSON.stringify({
    iss: ISSUER, aud: AUDIENCE, sub: email, email, exp: Math.floor(Date.now() / 1000) + 300,
  }));
  const signature = createHmac("sha256", SIGNING_KEY).update(`${header}.${claims}`).digest();
  return `${header}.${claims}.${segment(signature)}`;
}

/**
 * The runtime of a gateway on the row's own state whose Console signs
 * callers in with the rows' key; `door` asks for the Console's MCP door.
 */
async function started(dir: string, door: boolean): Promise<MetaRuntime> {
  const mob = join(dir, "mob.toml");
  writeFileSync(mob, MOB_TOML);
  const builder = Meta.builder()
    .gateway(gateway as string)
    .mob(mob)
    .persistentState(join(dir, "state"))
    .demoLlm()
    .rosterProvider({
      async roster() {
        return [{ identity: "scout", profile: "researcher", addressability: "addressable",
          displayName: "Scout", labels: {}, context: null, additionalInstructions: [] }];
      },
    })
    .auth({ provider: "jwt", shared_secret: SIGNING_KEY, email_allowlist: [PERSON] });
  if (door) builder.consoleMcp();
  return await builder.build();
}

type Answer = { status: number; body: any };

/**
 * One `POST` of a JSON-RPC request to `url` as an MCP client sends it: the
 * status and the JSON body (null for a body that is no JSON).
 */
async function post(url: string, token: string | null, method: string, params: object): Promise<Answer> {
  const response = await fetch(url, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
      ...(token === null ? {} : { authorization: `Bearer ${token}` }),
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  const text = await response.text();
  let body: any = null;
  try {
    body = JSON.parse(text);
  } catch {
    body = null;
  }
  return { status: response.status, body };
}

/** What the door answers `token` for one MCP request: its result. */
async function throughTheDoor(runtime: MetaRuntime, token: string, method: string, params: object): Promise<any> {
  const { status, body } = await post(runtime.consoleMcpUrl as string, token, method, params);
  assert.equal(status, 200, `${method}: ${JSON.stringify(body)}`);
  assert.equal(body.error, undefined, `${method}: ${JSON.stringify(body)}`);
  return body.result;
}

/** What the tool `name` answers `token`: the Console's result. */
async function tool(runtime: MetaRuntime, token: string, name: string, args: object): Promise<any> {
  const result = await throughTheDoor(runtime, token, "tools/call", { name, arguments: args });
  assert.notEqual(result.isError, true, `${name}: ${JSON.stringify(result)}`);
  assert.deepEqual(JSON.parse(result.content[0].text), result.structuredContent, name);
  return result.structuredContent.result;
}

/**
 * What the Console's own door, `POST /console/rpc`, answers `token` for
 * `method`: its result.
 */
async function consoleAnswer(runtime: MetaRuntime, token: string, method: string, params: object): Promise<any> {
  const { status, body } = await post(`${runtime.rustHttpBaseUrl}/console/rpc`, token, method, params);
  assert.equal(status, 200, `${method}: ${JSON.stringify(body)}`);
  assert.equal(body.error, undefined, `${method}: ${JSON.stringify(body)}`);
  return body.result;
}

const agents = (listing: any): string[] =>
  (listing.identities as Array<{ identity: string }>).map((entry) => entry.identity).sort();

it("a gateway launched with the option serves the Console's MCP door", { skip, timeout: 120_000 }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "meta-console-mcp-"));
  const leaveOwnHomes = enterOwnHomes(dir);
  try {
    const runtime = await started(dir, true);
    try {
      const capabilities = await runtime.mobHandle().capabilities();
      assert.equal(sdk.supportsConsoleMcp(capabilities), true, capabilities.featureCapabilities.join(", "));

      const door = runtime.consoleMcpUrl;
      assert.equal(door, `${runtime.rustHttpBaseUrl}/console/mcp`);

      // A request with no credentials is refused before the protocol is
      // spoken.
      assert.equal((await post(door as string, null, "tools/list", {})).status, 401);

      const token = signInToken();
      const opened = await throughTheDoor(runtime, token, "initialize", {
        protocolVersion: REVISION,
        capabilities: {},
        clientInfo: { name: "typescript-rows", version: "0" },
      });
      assert.equal(opened.protocolVersion, REVISION);
      assert.equal(opened.serverInfo.name, "meerkat-meta-console");

      const listed = await throughTheDoor(runtime, token, "tools/list", {});
      const names = (listed.tools as Array<{ name: string }>).map((entry) => entry.name);
      for (const name of ["meta_whoami", "meta_list_agents"]) {
        assert.ok(names.includes(name), `${name} among ${names.sort().join(", ")}`);
      }

      // Each tool answers what the Console's own door answers the caller.
      const who = await tool(runtime, token, "meta_whoami", {});
      assert.deepEqual(who, await consoleAnswer(runtime, token, "meta/console/whoami", {}));
      assert.equal(who.actor.principal, PERSON);

      const listing = await tool(runtime, token, "meta_list_agents", {});
      assert.deepEqual(
        agents(listing),
        agents(await consoleAnswer(runtime, token, "meta/console/list_identities", {})),
      );
      assert.notEqual(agents(listing).length, 0, JSON.stringify(listing));
    } finally {
      await runtime.shutdown();
    }
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
});

it("a gateway launched without the option has no MCP door", { skip, timeout: 120_000 }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "meta-console-mcp-"));
  const leaveOwnHomes = enterOwnHomes(dir);
  try {
    const runtime = await started(dir, false);
    try {
      const capabilities = await runtime.mobHandle().capabilities();
      assert.equal(sdk.supportsConsoleMcp(capabilities), false, capabilities.featureCapabilities.join(", "));

      // The address is the same on every gateway; this one serves nothing
      // there, also to a caller its Console signs in.
      const token = signInToken();
      assert.equal((await post(runtime.consoleMcpUrl as string, token, "tools/list", {})).status, 404);
      // The same caller is answered by the Console's own door.
      const who = await consoleAnswer(runtime, token, "meta/console/whoami", {});
      assert.equal(who.actor.principal, PERSON);
    } finally {
      await runtime.shutdown();
    }
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
});
