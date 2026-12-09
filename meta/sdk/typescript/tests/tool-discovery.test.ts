/**
 * Discovery of SDK callback tools: `registerTool(..., { discovery: "deferred" })`
 * opts a callback tool into the member's deferred tool catalog, so the gateway
 * sends its definition to the model only after the model has found the tool and
 * loaded it. Without the option the tool is sent with every request, as before,
 * and its wire shape does not change. The choice crosses the build wire as the
 * tool object's `discovery` key; the gateway decides what it means.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  SessionBuildOptions,
  parseAgentBuildDraft,
  agentBuildDraftToDict,
  parseExternalToolDef,
} from "../dist/index.js";

describe("callback tool discovery", () => {
  it("registerTool carries the discovery on the build wire", () => {
    const opts = new SessionBuildOptions();
    opts.registerTool("weekly_report", (args) => args, { discovery: "deferred" });
    opts.registerTool("monthly_report", (args) => args, {
      description: "Monthly",
      discovery: "deferred",
    });
    assert.deepEqual(opts.toDict().tools, [
      { name: "weekly_report", discovery: "deferred" },
      { name: "monthly_report", description: "Monthly", discovery: "deferred" },
    ]);
  });

  it("a tool without a discovery keeps its wire shape", () => {
    const opts = new SessionBuildOptions();
    opts.registerTool("plain", (args) => args);
    opts.registerTool("described", (args) => args, { description: "Described" });
    assert.deepEqual(opts.toDict().tools, [
      "plain",
      { name: "described", description: "Described" },
    ]);

    const draft = parseAgentBuildDraft({});
    draft.registerTool("plain", (args) => args);
    assert.deepEqual(agentBuildDraftToDict(draft).external_tools, [
      { name: "plain", description: "", input_schema: { type: "object" } },
    ]);
  });

  it("a discovery said as inline crosses as said", () => {
    const opts = new SessionBuildOptions();
    opts.registerTool("said_inline", (args) => args, { discovery: "inline" });
    assert.deepEqual(opts.toDict().tools, [{ name: "said_inline", discovery: "inline" }]);

    const draft = parseAgentBuildDraft({});
    draft.registerTool("said_inline", (args) => args, { discovery: "inline" });
    const wire = agentBuildDraftToDict(draft).external_tools as Record<string, unknown>[];
    assert.equal(wire[0].discovery, "inline");
  });

  it("the customizer draft round-trips the discovery", () => {
    const draft = parseAgentBuildDraft({});
    draft.registerTool("weekly_report", (args) => args, { discovery: "deferred" });
    draft.registerTool("plain", (args) => args);
    const wire = agentBuildDraftToDict(draft).external_tools as Record<string, unknown>[];
    assert.deepEqual(wire[0], {
      name: "weekly_report",
      description: "",
      input_schema: { type: "object" },
      discovery: "deferred",
    });
    assert.equal("discovery" in wire[1], false);
    assert.equal(parseExternalToolDef(wire[0]).discovery, "deferred");
    assert.equal(parseExternalToolDef(wire[1]).discovery, undefined);
    assert.deepEqual(
      parseAgentBuildDraft(agentBuildDraftToDict(draft)).externalTools,
      draft.externalTools,
    );
  });

  it("an unknown discovery is refused", () => {
    for (const bad of ["lazy", "Deferred", "", true, 1]) {
      assert.throws(
        () =>
          new SessionBuildOptions().registerTool("report", (a) => a, {
            discovery: bad as never,
          }),
        String(bad),
      );
      assert.throws(
        () =>
          parseAgentBuildDraft({}).registerTool("report", (a) => a, {
            discovery: bad as never,
          }),
        String(bad),
      );
    }
  });

  it("a replaced handler never inherits the previous discovery", () => {
    const opts = new SessionBuildOptions();
    opts.registerTool("report", () => 1, { discovery: "deferred" });
    opts.registerTool("report", () => 2);
    assert.deepEqual(opts.toDict().tools, ["report"]);

    const draft = parseAgentBuildDraft({});
    draft.registerTool("report", () => 1, { discovery: "deferred" });
    draft.registerTool("report", () => 2);
    assert.deepEqual(draft.externalTools.map((tool) => tool.name), ["report"]);
    assert.equal(draft.externalTools[0].discovery, undefined);
  });

  it("a refused replacement leaves the prior registration intact", () => {
    const original = () => 1;

    const opts = new SessionBuildOptions();
    opts.registerTool("report", original, { discovery: "deferred" });
    assert.throws(() => opts.registerTool("report", () => 2, { discovery: "lazy" as never }));
    assert.equal(opts.toolHandlers.get("report"), original);
    assert.deepEqual(opts.toDict().tools, [{ name: "report", discovery: "deferred" }]);

    const draft = parseAgentBuildDraft({});
    draft.registerTool("report", original, { discovery: "deferred" });
    assert.throws(() => draft.registerTool("report", () => 2, { discovery: "lazy" as never }));
    assert.equal(draft.toolHandlers.get("report"), original);
    assert.equal(draft.externalTools[0].discovery, "deferred");
  });
});
