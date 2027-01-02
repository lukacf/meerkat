import { expect, it } from "vitest";

import type { ConsoleAgent } from "../types";
import { peerDirectory } from "./agent-peers";

function agent(identity: string, member: string, id: string, mob?: string): ConsoleAgent {
  return { identity, member_id: member, agent_id: id, mob_id: mob, label: identity, kind: "identity" };
}

it("preserves the first exact alias while path lookups use the first member", () => {
  const alias = agent("owner", "owner", "shared");
  const duplicate = agent("copy", "copy", "shared");
  const member = agent("worker", "shared", "worker");
  const later = agent("shared", "later", "later");
  const find = peerDirectory([alias, duplicate, member, later]);
  expect(find("shared")).toBe(alias);
  expect(find("team/role/shared")).toBe(member);
  expect(find(" shared ")).toBe(member);
  expect(peerDirectory([member, alias])("shared")).toBe(member);
});

it("keeps exact-only aliases out of nested and bare member fallback", () => {
  const launch = agent("worker", "worker", "worker");
  const alias = agent("owner", "owner", "east/worker");
  const nested = agent("east/lead", "east/lead", "external", "east");
  const find = peerDirectory([launch, alias, nested]);
  expect(find("east/worker")).toBe(alias);
  expect(find("east/role/worker")).toBeUndefined();
  expect(find("east/role/lead")).toBe(nested);
  expect(find("other/worker")).toBe(launch);
  expect(find("other/external")).toBeUndefined();
  expect(find("external")).toBe(nested);
});
