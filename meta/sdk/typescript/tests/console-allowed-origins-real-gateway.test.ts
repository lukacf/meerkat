/**
 * The builder's `consoleAllowedOrigins` against a real gateway. Opt in with
 * META_RPC_GATEWAY_BIN, as in identities-real-gateway.test.ts. No provider
 * key and no model turn are used: the mob has one long-term agent from a
 * roster.
 *
 * A gateway's console answers the page of another origin only for the
 * origins its launch lists. The first row lists one with the builder and
 * asks the gateway's console as a browser of that origin would: the
 * preflight is answered for the listed origin and for no other, and, since
 * this launch has no access control, the request itself is refused with the
 * typed refusal, which the listed origin's page may read. The option reached
 * the gateway, and the gateway acts on it. The second row lists a value that
 * is no origin: the builder passes it on as given, and the gateway, the one
 * parser, refuses the launch and names the option.
 */
import { it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { Meta } from "../src/index.js";
import type { MetaRuntime } from "../src/index.js";

import { enterOwnHomes } from "./own-homes.js";

const gateway = process.env.META_RPC_GATEWAY_BIN;
const skip = !gateway && "META_RPC_GATEWAY_BIN is not set";

/** The origin the launch lists: another gateway's console page. */
const LISTED = "https://console.example.test";
/** An origin the launch does not list. */
const UNLISTED = "https://elsewhere.example.test";

const MOB_TOML = `[mob]
id = "console-origins-typescript"

[profiles.reader]
model = "claude-haiku-5-5"
runtime_mode = "turn_driven"
external_addressable = true
`;

/** A gateway whose launch lists `origins`, with an open console and no access control. */
async function withGateway(origins: readonly string[], run: (runtime: MetaRuntime) => Promise<void>): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), "meta-console-origins-"));
  const mob = join(dir, "mob.toml");
  writeFileSync(mob, MOB_TOML);
  // The gateway takes this process's environment when the runtime is built:
  // homes under the row's directory, so that it writes nothing elsewhere.
  const leaveOwnHomes = enterOwnHomes(dir);
  try {
    const runtime = await Meta.builder()
      .gateway(gateway as string)
      .mob(mob)
      .persistentState(join(dir, "state"))
      .demoLlm()
      .rosterProvider({
        async roster() {
          return [{ identity: "reader", profile: "reader", addressability: "addressable",
            displayName: "Reader", labels: {}, context: null, additionalInstructions: [] }];
        },
      })
      .consoleAuthRequired(false)
      .consoleAllowedOrigins(origins)
      .build();
    try {
      await run(runtime);
    } finally {
      await runtime.shutdown();
    }
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
}

it("answers a listed origin's preflight and refuses its request while access control is off", { skip, timeout: 120_000 }, async () => {
  await withGateway([LISTED], async (runtime) => {
    const experience = `${runtime.rustHttpBaseUrl}/console/experience`;
    const preflight = (origin: string) => fetch(experience, {
      method: "OPTIONS",
      headers: { origin, "access-control-request-method": "GET" },
    });

    // The browser's preflight for the listed origin is answered, with its
    // credentials allowed and that origin alone named.
    const listed = await preflight(LISTED);
    assert.equal(listed.status, 204);
    assert.equal(listed.headers.get("access-control-allow-origin"), LISTED);
    assert.equal(listed.headers.get("access-control-allow-credentials"), "true");

    // No other origin's preflight is answered.
    const unlisted = await preflight(UNLISTED);
    assert.equal(unlisted.headers.get("access-control-allow-origin"), null);
    assert.equal(unlisted.headers.get("access-control-allow-credentials"), null);

    // This launch has no access control, so nothing would decide what the
    // listed origin's page gets: its request is refused before the route,
    // with the headers that let that page read the refusal.
    const refused = await fetch(experience, { headers: { origin: LISTED } });
    assert.equal(refused.status, 403);
    assert.equal(refused.headers.get("access-control-allow-origin"), LISTED);
    assert.equal(refused.headers.get("access-control-allow-credentials"), "true");
    const refusal = await refused.json() as { error?: unknown; reason?: unknown; message?: unknown };
    assert.equal(refusal.error, "remote_reach_refused");
    assert.equal(refusal.reason, "access_control_off");
    assert.equal(typeof refusal.message, "string");

    // A request that names no origin, and one of an origin that is not
    // listed, are answered as before: the open console's document, with no
    // header that would show it to another origin's page.
    for (const headers of [{}, { origin: UNLISTED }] as Array<Record<string, string>>) {
      const answered = await fetch(experience, { headers });
      assert.equal(answered.status, 200, JSON.stringify(headers));
      assert.equal(answered.headers.get("access-control-allow-origin"), null, JSON.stringify(headers));
      const document = await answered.json() as Record<string, unknown>;
      assert.equal(typeof document.agent_sidebar, "object", JSON.stringify(headers));
    }
  });
});

it("a launch that lists a value that is no origin is refused by the gateway", { skip, timeout: 120_000 }, async () => {
  // The builder passes the strings on as given: the gateway is the one
  // parser, and a launch it cannot read fails at init, naming the option.
  for (const value of [`${LISTED}/`, "*", "console.example.test"]) {
    let failure: unknown;
    try {
      await withGateway([value], async () => {});
    } catch (error) {
      failure = error;
    }
    assert.ok(failure instanceof Error, value);
    const startup = (failure as { startupError?: unknown }).startupError ?? failure;
    assert.ok(
      String((startup as Error).message).includes("runtime_options.console_allowed_origins"),
      `${value}: ${String(startup)}`,
    );
  }
});
