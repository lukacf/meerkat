/** Display-only presentation groups and the independent legacy group label. */

import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  DISPLAY_GROUP_LABEL,
  createAgentsParams,
  parseAgentPage,
  parseAgentRecord,
  updateAgentParams,
} from "../src/identities.js";
import type { AgentSet, AgentSpec } from "../src/identities.js";
import * as sdk from "../src/index.js";

const DIGEST = `sha256:${"a".repeat(64)}`;

function spec(members: Partial<AgentSpec> = {}): Record<string, unknown> {
  const params = createAgentsParams({
    requestId: "req-1",
    agents: [{ name: "scout", profile: "researcher", ...members }],
  });
  return (params.agents as Record<string, unknown>[])[0]!;
}

function set(members: AgentSet): unknown {
  return updateAgentParams({
    requestId: "req-1",
    name: "scout",
    expectedSpecDigest: DIGEST,
    set: members,
  }).set;
}

function record(labels?: Record<string, unknown>, fields: Record<string, unknown> = {}) {
  return parseAgentRecord({
    name: "scout",
    profile: "researcher",
    spec_digest: DIGEST,
    archived: false,
    readiness: "dormant",
    ...(labels !== undefined ? { labels } : {}),
    ...fields,
  });
}

function refused(build: () => unknown, sentence: string): void {
  assert.throws(build, (error: unknown) => {
    assert.ok(error instanceof TypeError);
    assert.equal(error.message, sentence);
    return true;
  });
}

describe("identity family: an agent's display group", () => {
  it("is the label group, and the package exports its name", () => {
    assert.equal(DISPLAY_GROUP_LABEL, "group");
    assert.equal(sdk.DISPLAY_GROUP_LABEL, DISPLAY_GROUP_LABEL);
  });

  it("a create writes the display group as its label", () => {
    assert.deepEqual(spec({ displayGroup: "Coordinators" }).labels, { group: "Coordinators" });
    // The agent's other labels go with it, as they were.
    assert.deepEqual(spec({ displayGroup: "Coordinators", labels: { team: "north" } }).labels, {
      team: "north",
      group: "Coordinators",
    });
    // Without the member a create is what it was: no label, and no labels at all where there are none.
    assert.equal("labels" in spec(), false);
    assert.equal("labels" in spec({ labels: {} }), false);
    assert.deepEqual(spec({ labels: { team: "north" } }).labels, { team: "north" });
  });

  it("a display group is trimmed at its ends and kept inside", () => {
    // The six characters: space, tab, line feed, carriage return, vertical tab, form feed.
    assert.deepEqual(spec({ displayGroup: " \t\n\r\v\fResearch \t\n\r\v\f" }).labels, {
      group: "Research",
    });
    assert.deepEqual(spec({ displayGroup: "Field  team" }).labels, { group: "Field  team" });
    // Any other character stays, at an end too: a no-break space is part of the name.
    assert.deepEqual(spec({ displayGroup: "\u00a0" }).labels, { group: "\u00a0" });
    assert.deepEqual(spec({ displayGroup: "\u00a0Research" }).labels, { group: "\u00a0Research" });
  });

  const noGroupNames: [string, unknown, string][] = [
    ["a number", 7, "displayGroup is a text"],
    ["a list", ["Research"], "displayGroup is a text"],
    // Left out is unset; null is a value, and no text.
    ["null", null, "displayGroup is a text"],
    ["empty", "", "displayGroup is not empty"],
    ["spaces alone", " \t\n", "displayGroup is not empty"],
    ["bell", "Re\u0007search", "displayGroup holds no control character"],
    ["delete", "Re\u007fsearch", "displayGroup holds no control character"],
    ["next line", "Re\u0085search", "displayGroup holds no control character"],
    // A control character that is none of the six is not trimmed away at an end.
    ["unit separator at the end", "Research\u001f", "displayGroup holds no control character"],
  ];
  for (const [name, value, sentence] of noGroupNames) {
    it(`a display group that is no group name is refused before anything is sent: ${name}`, () => {
      refused(() => spec({ displayGroup: value as string }), sentence);
      refused(() => set({ displayGroup: value as string }), `set.${sentence}`);
    });
  }

  it("the member and the label name one group or are refused", () => {
    const two = "displayGroup and the label 'group' name two display groups; name one";
    refused(() => spec({ displayGroup: "Coordinators", labels: { group: "Specialists" } }), two);
    refused(
      () => set({ displayGroup: "Coordinators", labels: { group: "Specialists" } }),
      `set.${two}`,
    );
    // A label that names no group at all is another value too: empty, or no text.
    for (const label of ["", " \t", 7]) {
      refused(
        () => spec({ displayGroup: "Coordinators", labels: { group: label as string } }),
        two,
      );
    }
    // The same value twice is one group.
    assert.deepEqual(
      spec({ displayGroup: " Coordinators ", labels: { group: "Coordinators" } }).labels,
      { group: "Coordinators" },
    );
    assert.deepEqual(set({ displayGroup: "Coordinators", labels: { group: "Coordinators" } }), {
      labels: { group: "Coordinators" },
    });
    // The label is compared trimmed, as the member is sent, and the member's value is written.
    assert.deepEqual(
      spec({ displayGroup: "Coordinators", labels: { group: " Coordinators\n" } }).labels,
      { group: "Coordinators" },
    );
    assert.deepEqual(
      spec({ displayGroup: " Coordinators ", labels: { group: " Coordinators " } }).labels,
      { group: "Coordinators" },
    );
    assert.deepEqual(set({ displayGroup: "Coordinators", labels: { group: "\tCoordinators" } }), {
      labels: { group: "Coordinators" },
    });
    // Without the member the label goes as it is written.
    assert.deepEqual(spec({ labels: { group: " Coordinators " } }).labels, {
      group: " Coordinators ",
    });
    assert.deepEqual(spec({ labels: { group: "" } }).labels, { group: "" });
  });

  it("an update sets the display group as its label", () => {
    assert.deepEqual(set({ displayGroup: " Field " }), { labels: { group: "Field" } });
    assert.deepEqual(
      set({ displayGroup: "Field", labels: { team: "north" }, labelsRemove: ["shift"] }),
      { labels: { team: "north", group: "Field" }, labels_remove: ["shift"] },
    );
    // An update that names neither is what it was.
    assert.deepEqual(set({}), {});
    assert.deepEqual(set({ labels: {} }), { labels: {} });
    assert.deepEqual(set({ labels: { team: "north" }, labelsRemove: ["shift"] }), {
      labels: { team: "north" },
      labels_remove: ["shift"],
    });
    assert.deepEqual(set({ clearDisplayGroup: false }), {});
  });

  it("an update clears the display group by removing its label", () => {
    assert.deepEqual(set({ clearDisplayGroup: true }), { labels_remove: ["group"] });
    // Beside other removals, and named once where the caller named the label too.
    assert.deepEqual(set({ clearDisplayGroup: true, labelsRemove: ["shift"] }), {
      labels_remove: ["shift", "group"],
    });
    assert.deepEqual(set({ clearDisplayGroup: true, labelsRemove: ["group"] }), {
      labels_remove: ["group"],
    });
    assert.deepEqual(set({ clearDisplayGroup: true, labels: { team: "north" } }), {
      labels: { team: "north" },
      labels_remove: ["group"],
    });
  });

  it("an update that sets and removes the group at once is refused", () => {
    refused(
      () => set({ clearDisplayGroup: true, displayGroup: "Field" }),
      "set.displayGroup is set or cleared, not both",
    );
    refused(
      () => set({ clearDisplayGroup: true, labels: { group: "Field" } }),
      "set.clearDisplayGroup removes the label 'group' that set.labels sets",
    );
    refused(
      () => set({ displayGroup: "Field", labelsRemove: ["group"] }),
      "set.displayGroup sets the label 'group' that set.labelsRemove removes",
    );
  });

  it("an agent's record reads its display group back", () => {
    assert.equal(record({ group: "Field", team: "north" }).displayGroup, "Field");
    // Absent where the agent carries no such label.
    assert.equal("displayGroup" in record({ team: "north" }), false);
    assert.equal("displayGroup" in record(), false);
    // A label that is no text is no label, as before, and so no group.
    assert.equal("displayGroup" in record({ group: 7 }), false);
    // A label written raw is read trimmed, and one that is empty then is no display group.
    assert.equal(record({ group: " Field\n" }).displayGroup, "Field");
    assert.equal("displayGroup" in record({ group: "" }), false);
    assert.equal("displayGroup" in record({ group: " \t" }), false);
    // The labels themselves are read as before, as they are stored.
    assert.deepEqual(record({ group: "Field", team: "north" }).labels, {
      group: "Field",
      team: "north",
    });
    assert.deepEqual(record({ group: " Field\n" }).labels, { group: " Field\n" });
    assert.deepEqual(record({ group: "" }).labels, { group: "" });
  });
});

describe("identity family: presentation groups", () => {
  it("sends and reads a display-only group independently of the group label", () => {
    const presentationGroup = " \t\n\r\v\f\u00a0Field  Team \t\n\r\v\f";
    assert.deepEqual(spec({ presentationGroup }), {
      name: "scout", profile: "researcher", presentation_group: "\u00a0Field  Team",
    });
    assert.equal("presentation_group" in spec({ displayGroup: "Policy" }), false);
    const created = spec({ displayGroup: "Policy", presentationGroup: " Editorial " });
    assert.deepEqual(created.labels, { group: "Policy" });
    assert.equal(created.presentation_group, "Editorial");
    const agent = record({ group: "Policy" }, { presentation_group: " Editorial " });
    assert.equal(agent.presentationGroup, "Editorial");
    assert.equal(agent.displayGroup, "Policy");
    assert.equal("presentationGroup" in record({ group: "Policy" }), false);
    assert.equal("presentationGroup" in record(undefined, { presentation_group: null }), false);
    assert.equal(record(undefined, { presentation_group: "Editorial" }).displayGroup, undefined);
  });

  it("reads presentation groups on list summaries and supports older gateways", () => {
    const base = {
      name: "scout", profile: "researcher", spec_digest: DIGEST, archived: false, readiness: "dormant",
    };
    const { agents } = parseAgentPage({ agents: [base, { ...base, presentation_group: " Team " }] });
    assert.equal("presentationGroup" in agents[0], false);
    assert.equal(agents[1].presentationGroup, "Team");
  });

  it("sets, clears and omits the presentation group independently of legacy operations", () => {
    assert.deepEqual(set({ presentationGroup: " Team " }), { presentation_group: "Team" });
    assert.deepEqual(set({ clearPresentationGroup: true }), { clear_presentation_group: true });
    assert.deepEqual(set({ clearPresentationGroup: false }), {});
    assert.deepEqual(set({ presentationGroup: "Team", clearDisplayGroup: true }), {
      presentation_group: "Team", labels_remove: ["group"],
    });
    assert.deepEqual(set({ clearPresentationGroup: true, displayGroup: "Policy" }), {
      clear_presentation_group: true, labels: { group: "Policy" },
    });
    assert.throws(() => set({ presentationGroup: "Team", clearPresentationGroup: true }), /clearPresentationGroup/);
    assert.throws(() => set({ clearPresentationGroup: 1 as unknown as boolean }), /clearPresentationGroup/);
  });

  it("rejects invalid presentation group text", () => {
    for (const value of [
      7, false, ["Team"], "", " \n\t", "\u00a0", " \u2003\u3000 ", "A\tB", "A\x85B", "A\x1f",
    ]) {
      const presentationGroup = value as unknown as string;
      assert.throws(() => spec({ presentationGroup }), /presentationGroup/);
      assert.throws(() => set({ presentationGroup }), /presentationGroup/);
      assert.throws(() => record(undefined, { presentation_group: value }), sdk.ContractMismatchError);
    }
  });
});
