/**
 * The builder's `sessionIdentityConfigRoot` against a real gateway. Opt in
 * with META_RPC_GATEWAY_BIN, as in identities-real-gateway.test.ts. No
 * provider key and no model turn are used: the mob has one long-term agent
 * from a roster.
 *
 * A gateway keeps each agent's comms key pair under its state home unless
 * the launch names a root for them. The row names one with the builder and
 * finds the agent's key pair under `<root>/.rkat/session_comms_identity`,
 * and none under the homes the gateway's process was given: the option
 * reached the gateway, and the gateway looked nowhere else.
 */
import { it } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { Meta } from "../src/index.js";

import { enterOwnHomes } from "./own-homes.js";

const gateway = process.env.META_RPC_GATEWAY_BIN;
const skip = !gateway && "META_RPC_GATEWAY_BIN is not set";

it("keeps the agent's key pair under the root the builder names", { skip, timeout: 120_000 }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "meta-identity-root-"));
  const mob = join(dir, "mob.toml");
  writeFileSync(mob, `[mob]
id = "identity-root-typescript"

[profiles.reader]
model = "claude-haiku-5-5"
runtime_mode = "turn_driven"
external_addressable = true
`);
  const root = join(dir, "volume");
  // The gateway takes this process's environment when the runtime is built:
  // homes under the row's directory, which the row reads afterwards.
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
      .sessionIdentityConfigRoot(root)
      .build();
    await runtime.shutdown();

    const keyPairs = join(root, ".rkat", "session_comms_identity");
    const kept = existsSync(keyPairs) ? readdirSync(keyPairs) : [];
    assert.equal(
      kept.length, 1,
      `key pair directories under the root the builder named: ${kept.join(", ") || "none"}`,
    );
    assert.deepEqual(readdirSync(join(keyPairs, kept[0])).sort(), ["identity.key", "identity.pub"]);
    // Where a gateway without a root keeps the key pairs, on every platform.
    for (const home of ["home", "xdg_state_home", "localappdata"]) {
      assert.deepEqual(readdirSync(join(dir, home)), [], home);
    }
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
});
