// An explicit display group (host declaration, presentation field or legacy label)
// files a member under the same section in the sidebar, the roster panel and
// the topology, and a member without one is listed as before. Display only.

import { fireEvent, render } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ConsoleAgent, ConsoleAgentListConfig } from "../types";
import { agentDirectoryEntry, normalizeAgents } from "../lib/agents";
import { agentSectionRule, bucketOf } from "../lib/agent-buckets";
import {
  EMPTY_NEW_AGENT_DRAFT,
  createAgentsRequest,
  editDraftOf,
  parseAgentPage,
  parseAgentRecord,
  refusalFormField,
  updateAgentRequest,
  type AgentRecord,
} from "../lib/identity-changes";
import { topologyGrouping } from "../lib/topology-relations";
import { buildGraph, type TopoAgent } from "../../../packages/console-components/src/topology/data";
import { buildTopologyView, fallbackTopologyStatus } from "../../../packages/console-components/src/topology/view-model";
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

/** The topology's lane of each member, as the map draws it: through the map's
 * own view model, so a helper's lane is the one the map gives it. */
function topologySections(agents: ConsoleAgent[], config?: ConsoleAgentListConfig): Record<string, string> {
  const grouping = topologyGrouping(config);
  const nodes = agents.map((agent) => ({
    identity: `mk1|ops|${agent.member_id}`,
    ref: { id: `mk1|ops|${agent.member_id}`, authority: "ops", identity: agent.member_id },
    role: agent.role || "",
    labels: { ...(agent.labels || {}) },
    wired_to: [],
  }));
  const graph = buildGraph(nodes, agents, {});
  const view = buildTopologyView(graph, {
    statusOf: (entry: TopoAgent) => fallbackTopologyStatus(entry, false),
    sectionOf: (entry: TopoAgent) => grouping.sectionOf(entry.agent ?? (entry as unknown as ConsoleAgent)),
    sectionOrder: [...grouping.order],
  });
  return Object.fromEntries(view.nodes
    .filter((node) => node.kind !== "source" && node.lane)
    .map((node) => [node.id, String(node.lane)]));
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
  // A roster with helpers uses the searchable group picker. Read the
  // actual options and visit each section, as we do for the segment bar.
  const recordRows = (section: string) => {
    const rows = view.container.querySelectorAll<HTMLElement>("[data-testid^='roster-row:']");
    for (const row of Array.from(rows)) {
      const id = row.getAttribute("data-testid")!.slice("roster-row:".length);
      expect(out[id], `${id} appears under more than one group`).toBeUndefined();
      out[id] = section;
    }
  };
  const picker = view.queryByTestId("roster-group-picker");
  if (picker) {
    fireEvent.click(picker);
    const sections = view.getAllByRole("option").map(option => option.title).filter(name => name !== "All groups");
    for (const [index, section] of sections.entries()) {
      if (index) fireEvent.click(picker);
      fireEvent.click(view.getByTitle(section));
      recordRows(section);
    }
  } else {
    const options = view.container.querySelectorAll<HTMLElement>("[data-testid^='roster-group:']");
    for (const option of Array.from(options)) {
      if (option.getAttribute("data-testid") === "roster-group:all") continue;
      const section = option.getAttribute("aria-label") || option.textContent || "";
      fireEvent.click(option);
      recordRows(section);
    }
  }
  view.unmount();
  return out;
}

const triageOps = { ...member("triage-ops", "triage-lead", { group: "Legacy" }), presentation_group: "Ops" };
const routerSpecialist = member("router-specialist", "router", { group: "Specialists" });
const declared = { ...member("declared", "monitor", { group: "Ops", console_group: "Coordinators" }), presentation_group: "Back office" };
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

  it("takes the host's console_group over both the display field and legacy label", () => {
    expect(rule.sectionOf([declared])).toBe("Coordinators");
  });

  it("preserves both group values from the gateway and leaves selectors on their original inputs", () => {
    const [agent] = normalizeAgents({ agent_sidebar: { live_snapshot: { agents: [triageOps] } } }, []);
    expect(agent.presentation_group).toBe("Ops");
    expect(rule.sectionOf([agent])).toBe("Ops");
    expect(rule.sectionOf([{ ...agent, presentation_group: "  " }])).toBe("Legacy");
    for (const selector of ["group", "labels.group", "label:group"]) {
      expect(agentSectionRule({ group_by: [selector] }).sectionOf([agent])).toBe("Legacy");
    }
  });

  it("reads an empty or blank group label as no label at all", () => {
    // The gateway sends a present label's value as `group` and the role when
    // the label is absent; a blank label must file the member as an absent
    // one does. "internal-audit" is filed by its group words only, so a rule
    // that read the blank `group` field would answer "Domains".
    const absent = member("m", "internal-audit");
    expect(rule.sectionOf([absent])).toBe("Internal");
    for (const blank of ["", "  ", "\t"]) {
      expect(rule.sectionOf([member("m", "internal-audit", { group: blank })]), JSON.stringify(blank)).toBe("Internal");
    }
    expect(rule.sectionOf([member("m", "scribe", { console_group: "", group: "" })])).toBe("Internal");
    const configured = agentSectionRule({ group_by: ["group"], fallback_group: "Unfiled" });
    expect(configured.sectionOf([member("m", "internal-audit", { group: "  " })])).toBe("internal-audit");
  });

  it("keeps today's answer for a member without an explicit group", () => {
    for (const plain of [plainRouter, plainScribe, plainLead]) expect(rule.sectionOf([plain])).toBe(bucketOf(plain));
  });

  it("answers exactly as main's bucket rule for every member without an explicit group", () => {
    // Main's rule before this change (console/src/lib/agent-buckets.ts at
    // 87e56a7cb2), copied verbatim: the no-explicit path must answer as it.
    const mainBucketOf = (a: { group?: string | null; role?: string | null; kind?: string | null }) => {
      const g = (a.group || "").toLowerCase();
      const p = (a.role || a.kind || "").toLowerCase();
      if (g.includes("coordinator")) return "Coordinators";
      if (g.includes("personal")) return "Personal";
      if (g.includes("internal")) return "Internal";
      if (g.includes("domain") || g.includes("responder") || g.includes("communication") || g.includes("specialist")) return "Domains";
      if (p.includes("coord") || p.includes("triage") || p.includes("router") || p.includes("commander")) return "Coordinators";
      if (p.includes("personal") || p.includes("identity") || p.includes("lead")) return "Personal";
      if (p.includes("gate") || p.includes("monitor") || p.includes("scribe")) return "Internal";
      return "Domains";
    };
    // The gateway's `group` without a label is the role; a member from an
    // older gateway may carry neither, or a kind only. Every word main's rule
    // reads, in every field it reads them from.
    const words = ["", "coordinator", "triage", "router", "commander", "personal", "identity", "lead",
      "gate", "monitor", "scribe", "internal", "domain", "responder", "communication", "specialist",
      "Coordinators", "Other", "ops", "analyst"];
    let checked = 0;
    for (const role of words) {
      for (const group of [undefined, role, ...words]) {
        for (const kind of [undefined, "health_monitor", "agent"]) {
          const agent = { role: role || undefined, group, kind, labels: {} };
          expect(rule.sectionOf([agent]), JSON.stringify(agent)).toBe(mainBucketOf(agent));
          checked += 1;
        }
      }
    }
    expect(checked).toBeGreaterThan(1000);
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
  // A helper started by the triage lead, with an explicit group of its own
  // that differs from its starter's: every view lists it with its starter.
  const helper = { ...member("helper-1", "scribe", { group: "Internal", spawned_by: "triage-ops" }), presentation_group: "Other" };
  // A blank group label is no group: filed as without the label.
  const blankGroup = member("blank-group", "internal-audit", { group: "   " });
  const agents = [triageOps, routerSpecialist, declared, plainRouter, plainScribe, plainLead, helper, blankGroup];

  it("without selectors", () => {
    const expected = {
      "triage-ops": "Ops",
      "router-specialist": "Domains",
      declared: "Coordinators",
      "plain-router": "Coordinators",
      "plain-scribe": "Internal",
      "plain-lead": "Personal",
      "helper-1": "Ops",
      "blank-group": "Internal",
    };
    expect(sidebarSections(agents)).toEqual(expected);
    expect(topologySections(agents)).toEqual(expected);
    expect(rosterSections(agents)).toEqual(expected);
  });

  it("with selectors", () => {
    const config: ConsoleAgentListConfig = { group_by: ["labels.desk"], fallback_group: "Unfiled" };
    const desked = { ...member("desked", "router", { desk: "Front", console_group: "Admin", group: "Ops" }), presentation_group: "Other" };
    const all = [...agents, desked];
    const expected = {
      "triage-ops": "Ops",
      "router-specialist": "Domains",
      declared: "Coordinators",
      "plain-router": "Unfiled",
      "plain-scribe": "Unfiled",
      "plain-lead": "Unfiled",
      desked: "Front",
      "helper-1": "Ops",
      "blank-group": "Unfiled",
    };
    expect(sidebarSections(all, config)).toEqual(expected);
    expect(topologySections(all, config)).toEqual(expected);
    expect(rosterSections(all, config)).toEqual(expected);
  });

  it("with a selector of the group field", () => {
    // The `group` selector reads the gateway's group field: the label where
    // set, else the role, and for a blank label the role too.
    const config: ConsoleAgentListConfig = { group_by: ["group"], fallback_group: "Unfiled" };
    const expected = {
      "triage-ops": "Legacy",
      "router-specialist": "Specialists",
      declared: "Ops",
      "plain-router": "router",
      "plain-scribe": "scribe",
      "plain-lead": "lead",
      "helper-1": "Legacy",
      "blank-group": "internal-audit",
    };
    expect(sidebarSections(agents, config)).toEqual(expected);
    expect(topologySections(agents, config)).toEqual(expected);
    expect(rosterSections(agents, config)).toEqual(expected);
  });
});

describe("the forms keep Group independent of labels", () => {
  const record = {
    name: "scout", profile: "worker", specDigest: "d1", instructions: [], peers: [],
    presentationGroup: "Ops", labels: { group: "Legacy", team: "records", console_group: "Host" },
  } as unknown as AgentRecord;
  const draft = editDraftOf(record);
  const update = (set: Record<string, unknown>) => ({
    request: { name: "scout", expected_spec_digest: "d1", set },
    changed: Object.keys(set).length > 0,
  });

  it("creates with the trimmed group, omitting it when blank", () => {
    const base = { ...EMPTY_NEW_AGENT_DRAFT, profile: "worker", name: "scout" };
    expect(createAgentsRequest({ ...base, group: "  Ops " }).agents).toEqual([{ name: "scout", profile: "worker", presentation_group: "Ops" }]);
    expect(createAgentsRequest({ ...base, group: "   " }).agents).toEqual([{ name: "scout", profile: "worker" }]);
  });

  it("preserves the gateway's group on list, read and an unchanged edit", () => {
    const raw = { name: "scout", profile: "worker", spec_digest: "d1", presentation_group: "\u00a0Field team", labels: record.labels };
    expect(parseAgentPage({ agents: [raw] }).agents[0].presentationGroup).toBe(raw.presentation_group);
    const current = parseAgentRecord(raw)!;
    expect(current.presentationGroup).toBe(raw.presentation_group);
    expect(updateAgentRequest(current, editDraftOf(current))).toEqual(update({}));
  });

  it("only sets or clears the presentation field, even with a host group", () => {
    expect(draft.group).toBe("Ops");
    expect(draft.labels).toEqual([{ key: "group", value: "Legacy" }, { key: "team", value: "records" }]);
    expect(updateAgentRequest(record, draft)).toEqual(update({}));
    expect(updateAgentRequest(record, { ...draft, group: " Coordinators " })).toEqual(update({ presentation_group: "Coordinators" }));
    expect(updateAgentRequest(record, { ...draft, group: "  " })).toEqual(update({ clear_presentation_group: true }));
    const { group: _group, ...rows } = draft;
    expect(updateAgentRequest(record, rows)).toEqual(update({}));
  });

  it("keeps legacy group labels editable independently and protects console_group", () => {
    const { presentationGroup: _presentationGroup, ...legacy } = record;
    expect(editDraftOf(legacy).group).toBe("");
    expect(updateAgentRequest(legacy, editDraftOf(legacy))).toEqual(update({}));
    const team = { key: "team", value: "records" };
    expect(updateAgentRequest(record, { ...draft, labels: [team, { key: "group", value: "Ops" }] }))
      .toEqual(update({ labels: { group: "Ops" } }));
    expect(updateAgentRequest(record, { ...draft, labels: [team] })).toEqual(update({ labels_remove: ["group"] }));
    expect(updateAgentRequest(record, { ...draft, labels: [{ key: " console_group ", value: "Ops" }] }))
      .toHaveProperty("labelsError");
  });

  it("directs refusals to the field that made the change", () => {
    expect(refusalFormField("create", "agents[0].presentation_group")).toBe("group");
    expect(refusalFormField("create", "agents[0].labels.group")).toBeNull();
    expect(refusalFormField("update", "set.presentation_group")).toBe("group");
    expect(refusalFormField("update", "set.clear_presentation_group")).toBe("group");
    expect(refusalFormField("update", "set.labels.group")).toBe("labels");
    expect(refusalFormField("update", "set.labels")).toBe("labels");
  });
});
