import { describe, expect, it } from "vitest";

import { agentDisplayTitle, identityDisplayTitle, stripAgentKeyPrefix } from "./agent-title";

it("strips repeated kind prefixes without folding the name or removing a bare prefix", () => {
  expect(stripAgentKeyPrefix("  AgEnt:MEMBER:identity:İris/Équipe  ")).toBe("İris/Équipe");
  expect(stripAgentKeyPrefix("member:agent:")).toBe("agent:");
  expect(stripAgentKeyPrefix("identity:agent: Role")).toBe(" Role");
  expect(stripAgentKeyPrefix("team/identity:one")).toBe("team/identity:one");
});

it("recognizes a trimmed label matching any alias and uses the first available key for a blank label", () => {
  const keys = {
    identity: " identity:primary-host ", member_id: " member:queue-runner ",
    agent_id: " agent:runtime-1 ", labels: { agent_identity: " durable-name " },
  };
  expect(agentDisplayTitle({ ...keys, label: " member:queue-runner" })).toBe("Queue runner");
  expect(agentDisplayTitle({ ...keys, label: "agent:runtime-1" })).toBe("Runtime 1");
  expect(agentDisplayTitle({ ...keys, label: "durable-name " })).toBe("Durable name");
  expect(agentDisplayTitle({ ...keys, label: "Primary Host" })).toBe("Primary Host");
  expect(agentDisplayTitle({ ...keys, label: " " })).toBe("Primary host");
  expect(agentDisplayTitle({ ...keys, identity: " " })).toBe("Queue runner");
  expect(agentDisplayTitle({ labels: keys.labels })).toBe("Durable name");
  expect(agentDisplayTitle({})).toBe("Agent");
});

it("stops checking aliases when the identity already determines the title", () => {
  let reads = 0;
  const source = { identity: "identity:queue-runner", label: "", get member_id() { reads++; return "other"; } };
  expect(agentDisplayTitle(source)).toBe("Queue runner");
  source.label = source.identity;
  expect(agentDisplayTitle(source)).toBe("Queue runner");
  expect(reads).toBe(0);
});

// A member of a mob other than the console's own carries its mob in its
// identity. Its name for people is its display name, else its member name:
// never the mob and the name in one string.
const nested = (extra: Record<string, unknown> = {}) => ({
  identity: "research-team/reviewer",
  member_id: "research-team/reviewer",
  agent_id: "research-team/reviewer",
  mob_id: "research-team",
  role: "analyst",
  ...extra,
});

describe("the name of a member of a nested mob", () => {
  it("is its display name when the row carries one", () => {
    expect(agentDisplayTitle(nested({ label: "Senior reviewer" }))).toBe("Senior reviewer");
  });

  it("is its member name in words when the row carries no display name", () => {
    expect(agentDisplayTitle(nested())).toBe("Reviewer");
    // A row whose label is just its identity has no display name.
    expect(agentDisplayTitle(nested({ label: "research-team/reviewer" }))).toBe("Reviewer");
    const lane = nested({ identity: "research-team/audit:lane-2", member_id: "research-team/audit:lane-2", agent_id: "research-team/audit:lane-2" });
    expect(agentDisplayTitle(lane)).toBe("Audit lane 2");
  });

  it("is the member's kind and an id tail for a generated member name, without the mob", () => {
    const generated = nested({
      identity: "research-team/0193b2a4-77c1-7d2e-9f10-2b3c4d5e6f70",
      member_id: "research-team/0193b2a4-77c1-7d2e-9f10-2b3c4d5e6f70",
      agent_id: "research-team/0193b2a4-77c1-7d2e-9f10-2b3c4d5e6f70",
    });
    expect(agentDisplayTitle(generated)).toBe("Analyst 5e6f70");
  });

  it("keeps a primary member's name, and an identity whose first part is not its mob, as before", () => {
    expect(agentDisplayTitle({ identity: "reviewer", member_id: "reviewer", mob_id: "ops-team" })).toBe("Reviewer");
    // A runtime namespace prefixes an identity the same way; it is not a mob.
    expect(agentDisplayTitle({ identity: "east/reviewer", member_id: "east/reviewer", mob_id: "ops-team" })).toBe("East reviewer");
    expect(agentDisplayTitle({ identity: "east/reviewer", member_id: "east/reviewer" })).toBe("East reviewer");
  });
});

describe("the name of an identity no row names", () => {
  const listed = new Set(["research-team", "alpha"]);

  it("drops the mob of a listed nested mob and reads the member name in words", () => {
    expect(identityDisplayTitle("research-team/reviewer", listed)).toBe("Reviewer");
    expect(identityDisplayTitle("identity:alpha/queue-agent", listed)).toBe("Queue agent");
    expect(identityDisplayTitle("alpha/0193b2a4-77c1-7d2e-9f10-2b3c4d5e6f70", listed, { role: "helper" })).toBe("Helper 5e6f70");
  });

  it("reads any other identity as before", () => {
    expect(identityDisplayTitle("reviewer", listed)).toBe("Reviewer");
    expect(identityDisplayTitle("east/reviewer", listed)).toBe("East reviewer");
    expect(identityDisplayTitle("research-team/reviewer")).toBe("Research team reviewer");
    expect(identityDisplayTitle("identity:support-triage", null)).toBe("Support triage");
  });
});
