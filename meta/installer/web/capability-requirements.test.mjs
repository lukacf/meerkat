import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import example from "../examples/capability-requirements/blueprint.json" with { type: "json" };
import { blueprintDiff, canResizeClass, removeClass, resizeClass } from "./state.mjs";
import { changeReadRequirement, connectionSummary } from "./capability-requirements.mjs";
import { manualFeedback } from "./guided-state.mjs";
import { loadTestModule } from "./test-support/bundle.mjs";

const { EvolvingPlan } = await loadTestModule("evolving-plan.jsx", {
  loader: { ".css": "empty" },
  nodePaths: [fileURLToPath(new URL("node_modules", import.meta.url))],
  alias: { "@console-core": fileURLToPath(new URL("../../packages/console-core/src", import.meta.url)) },
});

function plan() {
  const value = structuredClone(example);
  const agent = { ...value.agent_classes[0], instances: 1, members: [] };
  return { ...value, target: "linux", connections: [], flows: [], knowledge: { mode: "none" },
    advanced: { port: 4110 }, topology: { entrypoint: "lead:main", mode: "hub", edges: [] },
    agent_classes: [{ ...agent, id: "lead", name: "Lead" }, agent] };
}

test("the visible design separates prerequisites from later requests without implying access", t => {
  const beforeMedia = globalThis.matchMedia;
  globalThis.matchMedia = () => ({ matches: false });
  t.after(() => {
    if (beforeMedia) globalThis.matchMedia = beforeMedia;
    else delete globalThis.matchMedia;
  });
  const blueprint = plan(), before = structuredClone(blueprint);
  const state = { blueprint, status: "ready", id: "guide", version: 1, brief: { facts: {} },
    package_availability: { guide_id: "guide", guide_version: 1, source: "blueprint", available: false,
      blueprint_hash: "a".repeat(64), reason: "This target cannot resolve requirements." } };
  const render = (visible) => renderToStaticMarkup(React.createElement(EvolvingPlan, {
    state, plan: visible, onResize: () => assert.fail("read-only presentation"),
  }));
  const html = render(blueprint);
  const section = html.slice(html.indexOf('aria-label="Capability requirements"'), html.indexOf('class="ep-details-grid"'));
  assert.match(section, /These declarations grant no access/);
  assert.match(section, /This target cannot resolve requirements/);
  const [required, optional] = section.split('aria-label="Optional requests for operator review"');
  assert.match(required, /Required at startup.*researcher:main.*messages\.history.*launch-channel.*read.*weekly-summary/);
  assert.match(optional, /researcher:main.*documents\.read.*project-documents.*read.*decision-context/);
  assert.doesNotMatch(section, /lead:main|<button|<input/);
  assert.doesNotMatch(html, /Conversation and read access|ready to package/);
  assert.match(html, /<button disabled="" aria-label="Ask guide for more Researcher agents"/);
  assert.deepEqual(blueprint, before);
  const draft = plan();
  delete draft.requirements["researcher:main"].needs;
  const edited = render(draft);
  assert.match(edited, /project-documents/);
  assert.doesNotMatch(edited, /launch-channel|Required at startup|This target cannot resolve requirements|ready to package/);
  delete draft.requirements;
  assert.doesNotMatch(render(draft), /Capability requirements|project-documents/);
});

test("requirements-only edits travel through manual feedback, including explicit removal", () => {
  const original = plan(), next = plan();
  next.requirements["researcher:main"].needs[0].resource = "decisions";
  const feedback = manualFeedback(original, next);
  assert.deepEqual(feedback.changes, ["Capability requirements"]);
  assert.deepEqual(feedback.blueprint, next);
  delete next.requirements;
  assert.deepEqual(blueprintDiff(original, next), ["Capability requirements"]);
  assert.deepEqual(blueprintDiff(next, original), ["Capability requirements"]);
  assert.deepEqual(blueprintDiff(original, plan()), []);
});

test("roster changes cannot transfer, orphan or implicitly duplicate requirements", () => {
  const current = plan();
  assert.equal(canResizeClass(current, "researcher", 0), false);
  assert.equal(canResizeClass(current, "researcher", 2), false);
  assert.deepEqual(resizeClass(current, "researcher", 2), current);
  assert.deepEqual(removeClass(current, "researcher"), current);
  assert.deepEqual(resizeClass(current, "lead", 2).requirements, current.requirements);

  const numbered = plan();
  numbered.agent_classes[1].instances = 3;
  numbered.requirements = { "researcher:2": current.requirements["researcher:main"] };
  assert.equal(canResizeClass(numbered, "researcher", 1), false);
  assert.equal(canResizeClass(numbered, "researcher", 2), true);
  assert.deepEqual(resizeClass(numbered, "researcher", 2).requirements, numbered.requirements);

  const named = plan();
  named.agent_classes[1].members = [{ key: "launch", name: "Launch" }];
  named.requirements = { "researcher:launch": current.requirements["researcher:main"] };
  const expanded = resizeClass(named, "researcher", 2);
  assert.equal(expanded.agent_classes[1].instances, 2);
  assert.deepEqual(expanded.requirements, named.requirements);
  assert.equal(canResizeClass(expanded, "researcher", 1), true);
  expanded.agent_classes[1].members.reverse();
  assert.equal(canResizeClass(expanded, "researcher", 1), false);
});

test("changing timing and identity is atomic, keeps imported effects and removes empty declarations", () => {
  const bp = plan();
  bp.agent_classes[0].tools = { read_only: false };
  bp.agent_classes[0].members = [{ key: "launch", name: "Launch" }];
  const write = { role: "service_connector", operation: "documents.update", resource: "doc",
    purpose: "revision", effect: "write", review: "operator" };
  bp.requirements["lead:launch"] = { may_request: [write] };
  const before = structuredClone(bp);
  const original = { member: "researcher:main", group: "may_request",
    row: bp.requirements["researcher:main"].may_request[0] };
  const draft = { ...original.row, member: "lead:launch", group: "needs", purpose: "research" };
  const changed = changeReadRequirement(bp, original, draft);
  assert.deepEqual(bp, before);
  assert.deepEqual(changed.requirements["researcher:main"].may_request, []);
  const lead = changed.requirements["lead:launch"];
  assert.deepEqual(lead.may_request, [write]);
  assert.deepEqual(lead.needs, [{ role: "service_connector", operation: "documents.read",
    resource: "project-documents", purpose: "research", effect: "read" }]);
  assert.throws(() => changeReadRequirement(bp, { member: "lead:launch", group: "may_request", row: write }, null), /current read/);
  assert.throws(() => changeReadRequirement(bp, null, { ...draft, operation: write.operation }), /different effect/);
  assert.throws(() => changeReadRequirement(changed, original, null), /current read/);
  assert.deepEqual(changed.agent_classes, bp.agent_classes);
});

test("read form matches operation, logical name, scope, member and list constraints", () => {
  const bp = plan();
  const draft = { member: "researcher:main", group: "needs", operation: "calendar.events.list",
    resource: "team_calendar", purpose: "morning-brief" };
  const before = structuredClone(bp);
  for (const [patch, error] of [
    [{ member: "researcher:1" }, /existing member/],
    [{ group: "optional" }, /when/],
    [{ operation: "unknown" }, /dotted operation/],
    [{ operation: "read.1thing" }, /dotted operation/],
    [{ operation: "x." + "y".repeat(191) }, /dotted operation/],
    [{ resource: " bad" }, /Resource/],
    [{ purpose: "a".repeat(81) }, /Purpose/],
    [{ operation: "documents.read", resource: "project-documents" }, /already has/],
  ]) assert.throws(() => changeReadRequirement(bp, null, { ...draft, ...patch }), error);
  assert.deepEqual(bp, before);
  const rows = bp.requirements[draft.member].needs;
  for (let i = 1; i < 128; i++) rows.push({ ...rows[0], resource: "scope-" + i });
  assert.throws(() => changeReadRequirement(bp, null, draft), /128/);
  const replaced = changeReadRequirement(bp, { member: draft.member, group: draft.group, row: rows[0] }, draft);
  assert.equal(replaced.requirements[draft.member].needs.length, 128);
  assert.equal(replaced.requirements[draft.member].needs[0].operation, draft.operation);
});

test("editor counts requirements separately from configured connections", () => {
  const empty = { connections: [] };
  assert.equal(connectionSummary(empty), "0 MCP connections");
  assert.equal(connectionSummary({ ...empty, requirements: example.requirements }), "2 requirements");
  const mixed = { connections: [{}], requirements: { "reader:main": { may_request: [{}] } } };
  assert.equal(connectionSummary(mixed), "1 requirement · 1 MCP connection");
  mixed.requirements["editor:main"] = { needs: [{}] };
  assert.equal(connectionSummary(mixed), "2 requirements · 1 MCP connection");
});
