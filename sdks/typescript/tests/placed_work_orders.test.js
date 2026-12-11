/**
 * A profile's `tools.placed_work_orders` key through the TypeScript SDK.
 *
 * A mob definition gives a profile's members that are placed on another host
 * the four work order tools with `tools.placed_work_orders`. The typed forms
 * are held by `placed-work-orders-types.test.ts`. The first rows hold what
 * the client writes: a definition's profile and a spawn's own profile. The
 * other rows start the built `rkat-rpc` and hold that a server takes the key
 * from this client: a realm profile that states it is stored and read back
 * whole, and a definition that states it is accepted. No model is called
 * and no key is read.
 *
 * The binary is the caller's, built from this tree and named exactly. It is
 * the `rkat-rpc` the suite's skill resources rows drive, taken by the name
 * those rows gave it, `MEERKAT_SKILL_RESOURCES_RPC`: one built binary serves
 * them all, and a lane that names it runs them all. `MEERKAT_BIN_PATH` is not
 * read here: the client under test reads it wherever a row gives it no
 * binary, so a lane that names it for the whole suite changes what other
 * rows start. Without the name the rows are skipped with their reason; with
 * `MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS=1` they fail instead.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { accessSync, constants, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";

import { MeerkatClient, MeerkatError } from "../dist/index.js";

const RPC = "MEERKAT_SKILL_RESOURCES_RPC";
const REQUIRE = "MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS";

const MODEL = "claude-sonnet-4-6";
const CLAIM_TOKEN = "mct_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

// Names a child process must not inherit: the rows call no model, and a
// server that found a key could.
const PROVIDER_KEYS = [
  "ANTHROPIC_API_KEY",
  "RKAT_ANTHROPIC_API_KEY",
  "OPENAI_API_KEY",
  "RKAT_OPENAI_API_KEY",
  "GEMINI_API_KEY",
  "RKAT_GEMINI_API_KEY",
  "GOOGLE_API_KEY",
  "RKAT_TEST_CLIENT",
];

const binary = process.env[RPC]?.trim() ?? "";
const notRun = binary
  ? false
  : `NOT RUN, so these rows cover nothing here: they need rkat-rpc built from this tree, named by ${RPC}`;
const required = process.env[REQUIRE]?.trim() === "1";
const options = { skip: notRun && !required ? notRun : false };

/** A client of `realm` over the built `rkat-rpc`, for the time `row(client)` runs. */
async function withRealm(realm, row) {
  assert.equal(notRun, false, String(notRun));
  accessSync(binary, constants.X_OK);
  const root = mkdtempSync(path.join(os.tmpdir(), "placed-work-orders-row-"));
  const home = path.join(root, "home");
  for (const directory of [home, path.join(root, "project"), path.join(root, "realms")]) {
    mkdirSync(directory, { recursive: true });
  }

  // The child inherits this process's environment: keep what it writes for
  // its user inside the row's own directory, and give it no provider key.
  const environment = {
    HOME: home,
    XDG_CONFIG_HOME: path.join(home, "config"),
    XDG_STATE_HOME: path.join(home, "state"),
    XDG_CACHE_HOME: path.join(home, "cache"),
    ...Object.fromEntries(PROVIDER_KEYS.map((name) => [name, undefined])),
  };
  const saved = Object.fromEntries(
    Object.keys(environment).map((name) => [name, process.env[name]]),
  );
  const setEnvironment = (values) => {
    for (const [name, value] of Object.entries(values)) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
  };

  setEnvironment(environment);
  const client = new MeerkatClient(binary);
  try {
    await client.connect({
      realmId: realm,
      stateRoot: path.join(root, "realms"),
      contextRoot: path.join(root, "project"),
      userConfigRoot: home,
    });
    await row(client);
  } finally {
    await client.close();
    setEnvironment(saved);
    rmSync(root, { recursive: true, force: true });
  }
}

describe("a profile's placed_work_orders key, as the client writes it", () => {
  it("createMob sends a definition's profile with the key as written", async () => {
    const client = new MeerkatClient();
    client.requireCapability = () => {};
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { mob_id: "mob-1", claim_token: CLAIM_TOKEN };
    };

    await client.createMob({
      definition: {
        id: "mob-1",
        profiles: {
          keeper: { model: MODEL, tools: { comms: true, placed_work_orders: true } },
          clerk: { model: MODEL, tools: { comms: true } },
        },
      },
    });

    assert.deepEqual(
      calls.map((call) => call.method),
      ["mob/create"],
    );
    assert.deepEqual(calls[0].params.definition.profiles, {
      keeper: { model: MODEL, tools: { comms: true, placed_work_orders: true } },
      // A tool table that does not set the key sends none.
      clerk: { model: MODEL, tools: { comms: true } },
    });
  });

  it("a spawn's own profile carries the key as written", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        mob_id: params.mob_id,
        agent_identity: params.agent_identity,
        member_ref: "ref-1",
      };
    };

    await client.spawnMobMember("mob-1", {
      profile: "keeper",
      agentIdentity: "outpost",
      overrideProfile: { model: MODEL, tools: { comms: true, placed_work_orders: true } },
    });

    assert.deepEqual(
      calls.map((call) => call.method),
      ["mob/spawn"],
    );
    // The key is carried as written. It gives a member nothing there: the
    // role's profile in the definition decides.
    assert.deepEqual(calls[0].params.override_profile, {
      model: MODEL,
      tools: { comms: true, placed_work_orders: true },
    });
  });
});

describe("a profile's placed_work_orders key, against a server", () => {
  it("a realm profile that states the key is stored and read back whole", options, async () => {
    await withRealm("placed-orders", async (client) => {
      const stored = await client.createMobProfile("order-taker", {
        model: MODEL,
        tools: { comms: true, placed_work_orders: true },
      });
      const plain = await client.createMobProfile("clerk", {
        model: MODEL,
        tools: { comms: true },
      });
      const read = await client.getMobProfile("order-taker");
      const listed = await client.listMobProfiles();
      // A profile written again without the key no longer states it, and a
      // stated false is the same as no word.
      const cleared = await client.updateMobProfile(
        "order-taker",
        { model: MODEL, tools: { comms: true, placed_work_orders: false } },
        stored.revision,
      );
      const readAgain = await client.getMobProfile("order-taker");

      assert.equal(stored.notFound, false);
      assert.equal(stored.name, "order-taker");
      assert.equal(stored.profile.tools.placed_work_orders, true);
      // The read and the listing give the profile as it was stored.
      assert.deepEqual(read, stored);
      assert.deepEqual(
        listed.find((entry) => entry.name === "order-taker")?.profile,
        stored.profile,
      );
      // The key is the whole difference from the profile that does not
      // state it, and that one is shown without the member.
      assert.equal("placed_work_orders" in plain.profile.tools, false);
      const { placed_work_orders: _key, ...withoutTheKey } = stored.profile.tools;
      assert.deepEqual(withoutTheKey, plain.profile.tools);
      assert.equal("placed_work_orders" in cleared.profile.tools, false);
      assert.deepEqual(readAgain.profile, cleared.profile);
      assert.deepEqual(cleared.profile.tools, plain.profile.tools);
    });
  });

  it("a definition that states the key is accepted by the server", options, async () => {
    await withRealm("placed-orders", async (client) => {
      await client.createMobProfile("order-taker", {
        model: MODEL,
        tools: { comms: true, placed_work_orders: true },
      });
      const mob = await client.createMob({
        definition: {
          id: "placed-orders-mob",
          profiles: {
            // A role may state the key in place ...
            keeper: { model: MODEL, tools: { comms: true, placed_work_orders: true } },
            // ... or name a realm profile that states it.
            outpost: { realm_profile: "order-taker" },
            clerk: { model: MODEL, tools: { comms: true } },
          },
        },
      });
      const listed = (await client.listMobs()).map((entry) => entry.mobId);
      // The tool table of a definition is read strictly: a member the
      // server does not know is refused, so the accepted key is one it
      // knows.
      await assert.rejects(
        client.createMob({
          definition: {
            id: "misspelled-key-mob",
            profiles: {
              keeper: { model: MODEL, tools: { comms: true, placed_work_order: true } },
            },
          },
        }),
        (error) => error instanceof MeerkatError && error.code === "-32602",
      );
      const listedAfter = (await client.listMobs()).map((entry) => entry.mobId);

      assert.equal(mob.mobId, "placed-orders-mob");
      assert.deepEqual(listed, ["placed-orders-mob"]);
      assert.deepEqual(listedAfter, ["placed-orders-mob"]);
    });
  });
});
