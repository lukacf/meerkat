import { describe, expect, it } from "vitest";

import type { ConsoleAgent } from "../types";
import { findSpawnHost, isSpawnedDelegateLike } from "./agent-hosts";

function member(id: string, extra: Partial<ConsoleAgent> = {}): ConsoleAgent {
  return { identity: id, member_id: id, agent_id: id, label: id, kind: "member", ...extra };
}

describe("sidebar host references", () => {
  it("keeps all compact and token matches in roster order before applying wired priority", () => {
    const early = member("qa-post");
    const literal = member("team/qa:post");
    const commander = member("TEAM", { role: "commander" });
    const worker = member("worker", { wired_to: ["team/qa:post"] });
    const agents = [early, literal, commander, worker];
    expect(findSpawnHost({ ...worker, side_chat_of: "team/qa:post" }, agents, null)).toBe(early);
    expect(findSpawnHost(worker, agents, null)).toBe(commander);
    expect(findSpawnHost({ ...worker, labels: { spawned_by: "team/qa:post" } }, agents, null)).toBe(early);
  });

  it("skips the caller's member id even when several aliases share a compact spelling", () => {
    const first = member("a-b", { identity: "AB", agent_id: "a.b" });
    const duplicate = member("a-b", { identity: "a_b" });
    const last = member("other", { agent_id: "A:B" });
    const agents = [first, duplicate, last];
    expect(findSpawnHost({ ...first, side_chat_of: "ab" }, agents, null)).toBe(last);
    expect(findSpawnHost({ ...last, side_chat_of: "ab" }, agents, null)).toBe(first);
  });

  it("preserves whole names and individual tokens without ASCII letters or digits", () => {
    const whole = member("東京:Ω");
    const symbol = member("ω");
    const punctuation = member("---");
    const joined = member("ab");
    const agents = [whole, symbol, punctuation, joined];
    const parent = (reference: string) => findSpawnHost(member("child", { side_chat_of: reference }), agents, null);
    expect(parent("東京:ω")).toBe(whole);
    expect(parent("a:Ω:b")).toBe(symbol);
    expect(parent("prefix/---#end")).toBe(punctuation);
    expect(parent("a:京都:b")).toBe(joined);
    expect(parent("京都")).toBeNull();
    expect(parent("")).toBeNull();
  });

  it("keeps exact nested candidates separate from compact and bare aliases", () => {
    const local = member("qa");
    const similar = member("alpha/qa", { mob_id: "alpha" });
    const short = member("alpha/Q-A", { mob_id: "alpha" });
    const full = member("alpha/role/Q-A", { mob_id: "alpha" });
    const agents = [local, similar, short, full];
    const worker = member("worker", { group: "Research", wired_to: ["alpha/role/Q-A"] });
    expect(findSpawnHost(worker, agents, null)).toBe(short);
    expect(findSpawnHost({ ...worker, wired_to: ["alpha/role/QA"] }, agents, null)).toBeNull();
    expect(isSpawnedDelegateLike(worker, short)).toBe(true);
    expect(isSpawnedDelegateLike(worker, similar)).toBe(false);
  });
});
