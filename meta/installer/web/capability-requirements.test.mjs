import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import example from "../examples/capability-requirements/blueprint.json" with { type: "json" };
import { blueprintDiff, canResizeClass, removeClass, resizeClass } from "./state.mjs";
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
