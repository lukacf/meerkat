/**
 * Opt in with META_RPC_GATEWAY_BIN; uses two fresh SDK host processes.
 * `stored-occurrence.ts` says which stored occurrence the row waits for and
 * what it still needs of the clock.
 */
import { it } from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { setTimeout as delay } from "node:timers/promises";

import { enterOwnHomes } from "./own-homes.js";
import { assertEarlierOccurrencesSettled, chooseOccurrence, reachedTooLate } from "./stored-occurrence.js";

const gateway = process.env.META_RPC_GATEWAY_BIN;
const host = fileURLToPath(new URL("./fixtures/schedule-fire-restart-host.ts", import.meta.url));
const run = promisify(execFile);

it("handles an existing schedule due while down after a fresh-process build with registered handlers",
{ skip: !gateway && "META_RPC_GATEWAY_BIN is not set", timeout: 180_000 }, async (t) => {
  const evidenceRoot = process.env.META_SCHEDULE_TEST_EVIDENCE_DIR;
  if (evidenceRoot) mkdirSync(evidenceRoot, { recursive: true });
  const directory = mkdtempSync(join(evidenceRoot ?? tmpdir(), "meta-schedule-restart-"));
  writeFileSync(join(directory, "mob.toml"), `[mob]
id = "schedule-restart"
[profiles.reader]
model = "claude-haiku-5-5"
runtime_mode = "turn_driven"
external_addressable = true
`);
  const runHost = async (mode: string, ...rest: string[]) => {
    const result = await run(process.execPath, ["--import", "tsx", host, mode, directory, ...rest], { timeout: 100_000 });
    writeFileSync(join(directory, `${mode}.log`), result.stdout + result.stderr);
    return JSON.parse(readFileSync(join(directory, `${mode}.json`), "utf8"));
  };
  // A host process takes this process's environment, and its gateway takes
  // the host's. Both get homes under the row's directory, so that the
  // gateway writes nothing under the caller's home; the host still reads the
  // gateway's path from the environment.
  const leaveOwnHomes = enterOwnHomes(directory);
  process.env.META_RPC_GATEWAY_BIN = gateway as string;
  try {
    const seed = await runHost("seed");
    // Read once the seed host's process has ended: no gateway runs now.
    const stoppedAt = Date.now();
    assert.equal(seed.first.phase, "completed");
    const { target, ordinal, dueAt, earlier } = chooseOccurrence(seed.later, stoppedAt);
    while (Date.now() < dueAt + 200) await delay(Math.min(1000, dueAt + 200 - Date.now()));
    const restartedAt = Date.now();
    const resumed = await runHost("resume", String(ordinal));
    t.diagnostic(JSON.stringify({ stoppedAt, ordinal, dueAt, restartedAt, seed, resumed }));
    assert.notEqual(seed.pid, resumed.pid, "restart must use a fresh SDK host process");
    const settled = resumed.later[ordinal - 1];
    assert.equal(settled.occurrence.occurrence_id, target.occurrence.occurrence_id);
    assert.equal(settled.occurrence.schedule_id, target.occurrence.schedule_id);
    assert.notEqual(settled.phase, "misfired", reachedTooLate(restartedAt - dueAt));
    assert.equal(settled.phase, "completed");
    assert.equal(settled.occurrence.attempt_count, 1);
    assert.equal(settled.action_at_ms, null);
    assert.equal(settled.receipts.at(-1).stage, "completed");
    const callbacks = resumed.callbacks.map((item: Record<string, unknown>) => item.occurrence_id);
    assert.deepEqual(callbacks, [target.occurrence.occurrence_id]);
    assertEarlierOccurrencesSettled(earlier, resumed.later.slice(0, ordinal - 1), callbacks);
    assert.equal(settled.schedule.phase, "active");
    assert.ok(settled.future_pending > 0);
  } finally {
    leaveOwnHomes();
    if (!evidenceRoot) rmSync(directory, { recursive: true, force: true });
  }
});
