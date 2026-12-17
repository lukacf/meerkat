import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { fileURLToPath } from "node:url";

import { Meta } from "../src/index.js";
import { enterOwnHomes } from "./own-homes.js";

const gateway = process.env.META_RPC_GATEWAY_BIN;
const skip = !gateway && "META_RPC_GATEWAY_BIN is not set";

it("reads delivery receipts and the audit cursor from the gateway", { skip, timeout: 60_000 }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "meta-delivery-"));
  const leave = enterOwnHomes(dir);
  try {
    const fixture = fileURLToPath(new URL("../../fixtures/delivery.py", import.meta.url));
    const log = join(dir, "calls");
    const definition = join(dir, "mob.toml");
    writeFileSync(definition, '[mob]\nid = "receipts"\n[profiles.default]\nmodel = "gpt-5.5"\n');
    const runtime = await Meta.builder()
      .gateway(gateway as string)
      .mob(definition)
      .demoLlm()
      .persistentState(join(dir, "state"))
      .modules(["router", "delivery"].map((id) => ({
        id, boundary: "mcp", command: "python3", args: [fixture, id, log],
      })))
      .build();
    try {
      const mob = runtime.mobHandle();
      const resolution = (await mob.resolveRouting("local", { retry_max: 3, rate_limit_per_minute: 10 })).route;
      for (const status of ["sent", "failed", "unconfirmed"]) {
        const receipt = status === "unconfirmed" ? null : { status, adapter: "local" };
        const options = { resolution, payload: { fixture: receipt }, idempotency_key: status };
        const sent = await mob.sendDelivery(options);
        assert.equal(sent.receiptContract, "adapter_receipt_v1");
        assert.equal(sent.status, status);
        assert.equal(sent.routeId, resolution.route_id);
        assert.equal(sent.firstAttemptMs, sent.finalAttemptMs);
        assert.deepEqual(sent.attempts, [{ attempt: 1, status, backoffMs: 0 }]);
        assert.deepEqual(await mob.sendDelivery(options), sent);
        assert.deepEqual((await mob.deliveryHistory()).deliveries.at(-1), sent);
      }
      assert.equal(readFileSync(log, "utf8"), "dispatch\n".repeat(3));
      await mob.gatingEvaluate("test", "operator", { risk_tier: "r0" });
      const page = await mob.gatingAuditPage(1, "lost");
      assert.equal(page.gap, true);
      assert.equal(page.retention, "durable");
      assert.ok(page.nextCursor);
      assert.equal(page.nextCursor, page.entries.at(-1)?.auditId);
      assert.deepEqual(await mob.gatingAuditPage(1, page.nextCursor), { ...page, gap: false, entries: [] });
    } finally {
      await runtime.shutdown();
    }
  } finally {
    leave();
    rmSync(dir, { recursive: true, force: true });
  }
});
