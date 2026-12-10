// An explicit display group (the label `group`, or the host's `console_group`)
// files a member under the same section in the sidebar, the roster panel and
// the topology, and a member without one is listed as before. Display only.

import { fireEvent, render } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ConsoleAgent, ConsoleAgentListConfig } from "../types";
import { agentDirectoryEntry } from "../lib/agents";
import { agentSectionRule, bucketOf } from "../lib/agent-buckets";
import { topologyGrouping } from "../lib/topology-relations";
import { AgentDirectoryProvider, createAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import { RosterPanel } from "./RosterPanel";
import { __sidebarTest } from "./Sidebar";

beforeEach(() => {
  localStorage.clear();
});

/** A member as the gateway sends it: `group` is the label `group`, else the role. */
function member(id: string, role: string, labels: Record<string, string> = {}): ConsoleAgent {
  return {
    agent_id: id,
    member_id: id,
    identity: id,
    label: id,
    kind: "mob_agent",
    state: "active",
    role,
    group: labels.group ?? role,
    labels,
  } as ConsoleAgent;
}

/** Each view's section for each member, by member id. */
function sidebarSections(agents: ConsoleAgent[], config?: ConsoleAgentListConfig): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [section, rows] of __sidebarTest.groupSidebarAgents(agents, config).entries()) {
    for (const row of rows) out[row.agent.member_id] = section;
  }
  return out;
}

function topologySections(agents: ConsoleAgent[], config?: ConsoleAgentListConfig): Record<string, string> {
  const grouping = topologyGrouping(config);
  return Object.fromEntries(agents.map((agent) => [agent.member_id, grouping.sectionOf(agent)]));
}

function rosterSections(agents: ConsoleAgent[], config?: ConsoleAgentListConfig): Record<string, string> {
  const directory = createAgentDirectory(agents.map(agentDirectoryEntry));
  const view = render(
    <AgentDirectoryProvider directory={directory}>
      <RosterPanel
        agents={agents}
        agentListConfig={config}
        onSelect={vi.fn()}
        onChat={vi.fn()}
        onDetails={vi.fn()}
        onLifecycle={vi.fn()}
      />
    </AgentDirectoryProvider>,
  );
  const out: Record<string, string> = {};
  // The roster's group filter lists one segment per section; choosing one
  // lists exactly that section's members.
  const options = Array.from(view.container.querySelectorAll<HTMLElement>("[data-testid^='roster-group:']"))
    .filter((option) => option.getAttribute("data-testid") !== "roster-group:all");
  for (const option of options) {
    const section = option.getAttribute("aria-label") || option.textContent || "";
    fireEvent.click(option);
    for (const row of Array.from(view.container.querySelectorAll<HTMLElement>("[data-testid^='roster-row:']"))) {
      out[row.getAttribute("data-testid")!.slice("roster-row:".length)] = section;
    }
  }
  view.unmount();
  return out;
}

const triageOps = member("triage-ops", "triage-lead", { group: "Ops" });
const routerSpecialist = member("router-specialist", "router", { group: "Specialists" });
const declared = member("declared", "monitor", { group: "Ops", console_group: "Coordinators" });
const plainRouter = member("plain-router", "router");
const plainScribe = member("plain-scribe", "scribe");
const plainLead = member("plain-lead", "lead");

describe("the section rule", () => {
  const rule = agentSectionRule(null);

  it("files an explicit group by its own words, never by the role's", () => {
    expect(rule.sectionOf([routerSpecialist])).toBe("Domains");
    expect(rule.sectionOf([member("m", "triage", { group: "coordinator" })])).toBe("Coordinators");
    expect(rule.sectionOf([member("m", "router", { group: "personal" })])).toBe("Personal");
    expect(rule.sectionOf([member("m", "router", { group: "Other" })])).toBe("Other");
  });

  it("lists a group that names no section under the group's own name", () => {
    expect(rule.sectionOf([triageOps])).toBe("Ops");
  });

  it("takes the host's console_group over the label group", () => {
    expect(rule.sectionOf([declared])).toBe("Coordinators");
  });

  it("ignores an empty or blank explicit group", () => {
    expect(rule.sectionOf([member("m", "router", { group: "  " })])).toBe(bucketOf({ group: "  ", role: "router" }));
    expect(rule.sectionOf([member("m", "scribe", { console_group: "", group: "" })])).toBe("Internal");
  });

  it("keeps today's answer for a member without an explicit group", () => {
    for (const plain of [plainRouter, plainScribe, plainLead]) expect(rule.sectionOf([plain])).toBe(bucketOf(plain));
  });

  it("files a spawned member with its chain's root", () => {
    const worker = member("worker", "scribe", { group: "Ops" });
    expect(rule.sectionOf([plainRouter, worker])).toBe("Coordinators");
  });

  it("puts the host's selectors first, then the explicit group, then the fallback", () => {
    const configured = agentSectionRule({ group_by: ["labels.desk"], fallback_group: "Unfiled" });
    expect(configured.sectionOf([member("m", "router", { desk: "Front", group: "Ops" })])).toBe("Front");
    expect(configured.sectionOf([triageOps])).toBe("Ops");
    expect(configured.sectionOf([plainRouter])).toBe("Unfiled");
  });
});

describe("the three views agree", () => {
  const agents = [triageOps, routerSpecialist, declared, plainRouter, plainScribe, plainLead];

  it("without selectors", () => {
    const expected = {
      "triage-ops": "Ops",
      "router-specialist": "Domains",
      declared: "Coordinators",
      "plain-router": "Coordinators",
      "plain-scribe": "Internal",
      "plain-lead": "Personal",
    };
    expect(sidebarSections(agents)).toEqual(expected);
    expect(topologySections(agents)).toEqual(expected);
    expect(rosterSections(agents)).toEqual(expected);
  });

  it("with selectors", () => {
    const config: ConsoleAgentListConfig = { group_by: ["labels.desk"], fallback_group: "Unfiled" };
    const desked = member("desked", "router", { desk: "Front", group: "Ops" });
    const all = [...agents, desked];
    const expected = {
      "triage-ops": "Ops",
      "router-specialist": "Domains",
      declared: "Coordinators",
      "plain-router": "Unfiled",
      "plain-scribe": "Unfiled",
      "plain-lead": "Unfiled",
      desked: "Front",
    };
    expect(sidebarSections(all, config)).toEqual(expected);
    expect(topologySections(all, config)).toEqual(expected);
    expect(rosterSections(all, config)).toEqual(expected);
  });
});
