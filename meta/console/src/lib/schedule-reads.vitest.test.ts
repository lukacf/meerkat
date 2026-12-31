import { expect, it, vi } from "vitest";
import type { ConsoleCommandRequest, ConsoleCommandResult, MetaConsoleTransport } from "./headless";
import { createScheduleReads } from "./schedule-reads";

function fixture() {
  const pending: ((deny?: boolean) => void)[] = [];
  const mobs = {
    enabled: true, table: { launchMobId: "launch" }, listedSource: {},
    heldBack: () => false, sharedKey: () => false,
    door: (identity: string) => ({ mobId: "host", identity }),
  };
  const executeCommand = vi.fn((input: ConsoleCommandRequest) =>
    new Promise<ConsoleCommandResult>((resolve, reject) => pending.push(deny => deny
      ? reject(new Error("denied"))
      : resolve({ command: input.command, accepted: true }))));
  const reads = createScheduleReads({ executeCommand, mobAddressing: mobs } as unknown as MetaConsoleTransport);
  function request({ identity = "team/a", visit = "team", caller = "user", generation = 1,
                     share = true, command = "listSchedules" as ConsoleCommandRequest["command"] } = {}) {
    const target = { id: identity, title: identity, kind: "meta/identity-inspect" as const, identity };
    if (share) reads.allow(target, visit);
    return reads.execute({ command, target, params: { identity }, automatic: true, expectedCallerScope: caller }, generation);
  }
  return { pending, mobs, executeCommand, request };
}

it("forgets successes and refusals and never shares settled data", async () => {
  const { request, executeCommand, pending } = fixture();
  const first = request();
  expect(request()).toBe(first);
  pending[0]();
  await first;
  const next = request();
  expect(request()).toBe(next);
  pending[1](true);
  await expect(next).rejects.toThrow("denied");
  expect(request()).not.toBe(next);
  expect(executeCommand).toHaveBeenCalledTimes(3);
});

it("isolates authority, visit, generation, row, door, roster and connection", () => {
  const { request, mobs, executeCommand } = fixture();
  const first = request();
  expect(request({caller:"other"})).not.toBe(first);
  expect(request({visit:"reopened"})).not.toBe(first);
  expect(request({generation:2})).not.toBe(first);
  expect(request({identity:"team/b"})).not.toBe(first);
  expect(fixture().request()).not.toBe(first);
  mobs.door = identity => ({mobId:"next", identity});
  const moved = request();
  expect(moved).not.toBe(first);
  mobs.listedSource = {};
  expect(request()).not.toBe(moved);
  expect(executeCommand).toHaveBeenCalledTimes(7);
});

it("does not substitute an existing flight for a transport refusal", async () => {
  const { request, mobs, pending } = fixture();
  const first = request();
  mobs.heldBack = () => true;
  const held = request();
  expect(held).not.toBe(first);
  pending[1](true);
  await expect(held).rejects.toThrow("denied");
  mobs.heldBack = () => false;
  const next = request();
  mobs.sharedKey = () => true;
  expect(request()).not.toBe(next);
});

it("forces a read after a write and protects its replacement from late cleanup", async () => {
  const { request, pending, executeCommand } = fixture();
  const old = request();
  const write = request({command:"pauseSchedule", share:false});
  const during = request();
  expect(during).not.toBe(old);
  pending[1]();
  await write;
  const after = request();
  expect(after).not.toBe(during);
  const forced = request({share:false});
  expect(forced).not.toBe(after);
  pending[4]();
  await forced;
  const fresh = request();
  pending[0]();
  await old;
  expect(request()).toBe(fresh);
  expect(executeCommand).toHaveBeenCalledTimes(6);
});
