// An explicit display group (the label `group`, or the host's `console_group`)
// files a member under the same section in the sidebar, the roster panel and
// the topology, and a member without one is listed as before. Display only.

import { fireEvent, render } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ConsoleAgent, ConsoleAgentListConfig } from "../types";
import { agentDirectoryEntry } from "../lib/agents";
import { agentSectionRule, bucketOf } from "../lib/agent-buckets";
import {
  EMPTY_NEW_AGENT_DRAFT,
  createAgentsRequest,
  editDraftOf,
  refusalFormField,
  updateAgentRequest,
  type AgentRecord,
} from "../lib/identity-changes";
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

describe("the forms write the display group as the label group", () => {
  const record = {
    name: "scout", profile: "worker", specDigest: "d1", instructions: [], peers: [],
    labels: { group: "Ops", team: "records" },
  } as unknown as AgentRecord;

  it("a create sends the trimmed group, and nothing for an empty one", () => {
    const base = { ...EMPTY_NEW_AGENT_DRAFT, profile: "worker", name: "scout" };
    expect(createAgentsRequest({ ...base, group: "  Ops " }).agents).toEqual([{ name: "scout", profile: "worker", labels: { group: "Ops" } }]);
    expect(createAgentsRequest({ ...base, group: "   " }).agents).toEqual([{ name: "scout", profile: "worker" }]);
  });

  it("an edit reads the group into its own field and sends only a change of it", () => {
    const draft = editDraftOf(record);
    expect(draft.group).toBe("Ops");
    expect(draft.labels).toEqual([{ key: "team", value: "records" }]);
    expect(updateAgentRequest(record, draft)).toMatchObject({ changed: false });
    expect(updateAgentRequest(record, { ...draft, group: " Coordinators " }))
      .toMatchObject({ request: { set: { labels: { group: "Coordinators" } } }, changed: true });
    expect(updateAgentRequest(record, { ...draft, group: "" }))
      .toMatchObject({ request: { set: { labels_remove: ["group"] } }, changed: true });
    // A label row of the same key does not override the field.
    expect(updateAgentRequest(record, { ...draft, labels: [...draft.labels, { key: "group", value: "Other" }] }))
      .toMatchObject({ changed: false });
  });

  it("a draft without a Group field keeps the group among its label rows, as before", () => {
    const { group: _group, ...rest } = editDraftOf(record);
    const rows = { ...rest, labels: [{ key: "group", value: "Ops" }, { key: "team", value: "records" }] };
    expect(updateAgentRequest(record, rows)).toMatchObject({ changed: false });
    expect(updateAgentRequest(record, { ...rows, labels: [{ key: "team", value: "records" }] }))
      .toMatchObject({ request: { set: { labels_remove: ["group"] } } });
  });

  it("a refusal of the group's label is shown at the Group field", () => {
    expect(refusalFormField("create", "agents[0].labels")).toBe("group");
    expect(refusalFormField("create", "agents[0].labels.group")).toBe("group");
    expect(refusalFormField("update", "set.labels.group")).toBe("group");
    expect(refusalFormField("update", "set.labels")).toBe("labels");
  });
});
