import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import example from "../examples/capability-requirements/blueprint.json" with { type: "json" };
import { blueprintDiff, canResizeClass, removeClass, resizeClass } from "./state.mjs";
import { changeReadRequirement, compiledToolPlan, connectionSummary, verifiedPortableTeam } from "./capability-requirements.mjs";
import { manualFeedback } from "./guided-state.mjs";
import { loadTestModule } from "./test-support/bundle.mjs";

const { EvolvingPlan } = await loadTestModule("evolving-plan.jsx", {
  loader: { ".css": "empty" },
  nodePaths: [fileURLToPath(new URL("node_modules", import.meta.url))],
  alias: { "@console-core": fileURLToPath(new URL("../../packages/console-core/src", import.meta.url)) },
});
const { PortableTeamReview } = await loadTestModule("capability-requirements.jsx", { loader: { ".css": "empty" } });

function plan() {
  const value = structuredClone(example);
  const agent = { ...value.agent_classes[0], instances: 1, members: [] };
  return { ...value, target: "linux", connections: [], flows: [], knowledge: { mode: "none" },
    advanced: { port: 4110 }, topology: { entrypoint: "lead:main", mode: "hub", edges: [] },
    agent_classes: [{ ...agent, id: "lead", name: "Lead" }, agent] };
}

test("local review describes the confirmed public request and only offers commands for declared reads", () => {
  const bp = plan();
  const member = "researcher:main", reads = bp.requirements[member];
  const render = (localFinder, localSetup = true) => {
    const portable_team = JSON.stringify({ schema_version: 1, entrypoint: member, roster: [{ identity: member }],
      requirements: { project: bp.project.slug, ...reads } });
    return renderToStaticMarkup(React.createElement(PortableTeamReview, {
      plan: bp, validation: { portable_team }, localSetup, localFinder,
    }));
  };
  for (const [finder, disclosure] of [
    ["model", /Only the model receives them. Web search is off/],
    ["core", /may use the provider’s web search/],
    ["exa", /Exa for one search.*terms and excerpts to the model/],
  ]) {
    const html = render(finder);
    assert.match(html, /\/find.*\/reads.*\/connect N.*grant access separately/);
    assert.match(html, /Confirm only public terms/);
    assert.match(html, disclosure);
    assert.match(html, /no sign-in is needed.*HTTPS endpoint.*read-only operation.*tool definition.*fixed arguments/);
  }
  for (const finder of [undefined, "unknown", ["model"]]) {
    const html = render(finder);
    assert.match(html, /fixed excerpt.*\/http.*\/reads.*\/prepare-read NEW_FILE/);
    assert.doesNotMatch(html, /\/find|\/connect N|Confirm only public terms/);
  }
  const destination = render("exa", false);
  assert.match(destination, /services that require an account.*--startup-login SERVER.*no sign-in is needed/);
  assert.doesNotMatch(destination, /for each live service|\/find|\/connect N|Exa for one search/);
  reads.needs = [];
  assert.match(render("core"), /\/reads.*\/connect N/);
  assert.doesNotMatch(render("core"), /\/find/);
  reads.may_request = [];
  assert.doesNotMatch(render("core"), /\/find|\/reads|\/connect N|Confirm only public terms|HTTPS endpoint/);
});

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

test("standalone plans preserve nonportable effects, exact members and timing regardless of compiler order", () => {
  const bp = plan(), member = "lead:main";
  bp.agent_classes[0].tools = { read_only: false };
  const operation = (effect, operation) => ({ effect, operation, role: "service_connector",
    resource: "studio-daily", purpose: "demo" });
  bp.requirements[member] = { needs: [operation("write", "documents.update")],
    may_request: [operation("destructive", "drafts.remove"), operation("device_actuation", "lights.toggle")]
      .map(row => ({ ...row, review: "operator" })) };
  const flatten = group => Object.entries(bp.requirements)
    .flatMap(([member, entry]) => entry[group].map(row => ({ member, ...row }))).reverse();
  const requirements = { schema_version: 1, project: bp.project.slug, needs: flatten("needs"), may_request: flatten("may_request") };
  const review = result => compiledToolPlan(bp, { valid: true, resolved: { requirements: result } });
  assert.deepEqual(review(requirements), requirements);
  for (const change of [
    result => { result.needs.shift(); },
    result => { result.may_request[0].effect = "read"; },
    result => { result.may_request[0].member = "researcher:main"; },
    result => { result.may_request.push(result.may_request[0]); },
    result => { result.may_request.push({ ...result.needs.pop(), review: "operator" }); },
  ]) {
    const result = structuredClone(requirements);
    change(result);
    assert.equal(review(result), null, String(change));
  }
});

test("version 2 verifies every declared read and publication against the selected plan and exact bytes", async () => {
  const bp = plan();
  bp.agent_classes[1].tools = { read_only: false };
  bp.requirements["researcher:main"].may_request.push({
    role: "service_connector", operation: "build.publish", effect: "write", review: "operator",
    resource: "studio-daily", purpose: "daily-preview",
  });
  const compile = draft => {
    const member = "researcher:main", rows = draft.requirements[member];
    return { schema_version: 2, definition_toml: "[mob]\nid = \"launch-brief\"\n", edges: [],
      entrypoint: draft.topology.entrypoint, roster: [{ identity: "lead:main" }, { identity: member }],
      requirements: { schema_version: 1, project: draft.project.slug,
        needs: rows.needs.map(row => ({ ...row, member })),
        may_request: rows.may_request.map(row => ({ ...row, member })).reverse() } };
  };
  const preview = team => {
    const portable_team = JSON.stringify(team, null, 2) + "\n";
    return { valid: true, portable_team, portable_team_sha256: createHash("sha256").update(portable_team).digest("hex") };
  };
  const checked = preview(compile(bp));
  assert.equal((await verifiedPortableTeam(bp, checked)).portable_team, checked.portable_team);
  assert.equal(await verifiedPortableTeam(bp, { ...checked, portable_team: checked.portable_team.trim() }), null);
  for (const change of [
    file => { file.schema_version = 1; },
    file => { file.schema_version = 3; },
    file => { file.requirements.schema_version = 2; },
    file => { file.requirements.project = "different"; },
    file => { file.roster.pop(); },
    file => { file.requirements.needs[0].purpose = "other"; },
    file => { file.requirements.may_request[0].member = "lead:main"; },
    file => { file.requirements.may_request[0].resource = "other"; },
    file => { file.requirements.may_request[0].purpose = "other"; },
    file => { file.requirements.may_request.pop(); },
    file => { file.requirements.may_request.shift(); },
    file => { file.requirements.may_request.push(file.requirements.may_request[0]); },
  ]) {
    const file = compile(bp);
    change(file);
    assert.equal(await verifiedPortableTeam(bp, preview(file)), null, String(change));
  }
  const old = compile(plan());
  old.schema_version = 1;
  assert.ok(await verifiedPortableTeam(plan(), preview(old)));
  for (const change of [
    file => { file.requirements.needs = []; },
    file => { file.requirements.needs[0].member = "lead:main"; },
    file => { file.requirements.may_request[0].purpose = "different"; },
  ]) {
    const file = structuredClone(old);
    change(file);
    assert.equal(await verifiedPortableTeam(plan(), preview(file)), null, String(change));
  }
  assert.equal(await verifiedPortableTeam(bp, preview(old)), null, "A v1 response cannot omit a publication");
  assert.equal(await verifiedPortableTeam(plan(), preview(compile(plan()))), null, "A read-only declaration requires v1");
  for (const patch of [{ operation: "documents.write" }, { effect: "destructive" }, { review: "automatic" },
    { role: "frontend" }, { purpose: "" }]) {
    const draft = structuredClone(bp);
    Object.assign(draft.requirements["researcher:main"].may_request[1], patch);
    assert.equal(await verifiedPortableTeam(draft, preview(compile(draft))), null, JSON.stringify(patch));
  }
  const startup = structuredClone(bp);
  const rows = startup.requirements["researcher:main"];
  const write = rows.may_request.pop();
  delete write.review;
  rows.needs.push(write);
  assert.equal(await verifiedPortableTeam(startup, preview(compile(startup))), null);
});

test("version 3 binds reviewed service writes to workflow members and keeps private publications separate", async () => {
  const bp = plan();
  const member = "researcher:main";
  bp.agent_classes[1].tools = {};
  bp.flows.push({ id: "daily", name: "Daily", steps: [{ id: "file", agent: member, prompt: "Propose a ticket." }] });
  const rows = bp.requirements[member];
  const write = { role: "service_connector", operation: "issues.create", resource: "tracker",
    purpose: "record-bug", effect: "write", review: "operator" };
  rows.may_request.push(write, { ...write, operation: "build.publish", resource: "studio" });
  const team = { schema_version: 3, definition_toml: "[mob]", entrypoint: bp.topology.entrypoint,
    roster: [{ identity: "lead:main" }, { identity: member }], requirements: {
      schema_version: 1, project: bp.project.slug, needs: rows.needs.map(row => ({ member, ...row })),
      may_request: rows.may_request.map(row => ({ member, ...row })),
    } };
  const preview = value => {
    const portable_team = JSON.stringify(value);
    return { valid: true, portable_team, portable_team_sha256: createHash("sha256").update(portable_team).digest("hex") };
  };
  assert.ok(await verifiedPortableTeam(bp, preview(team)));
  assert.equal(await verifiedPortableTeam(bp, preview({ ...team, schema_version: 2 })), null);
  assert.equal(await verifiedPortableTeam({ ...bp, flows: [] }, preview(team)), null);
  const html = renderToStaticMarkup(React.createElement(PortableTeamReview, {
    plan: bp, validation: preview(team), localSetup: true, browser: true,
  }));
  assert.match(html, /Service write requests.*issues\.create.*Each approval permits one call/);
  assert.match(html, /Build publication requests.*studio/);
  assert.doesNotMatch(html, /publish an HTML build for <strong>tracker/);
  bp.agent_classes[1].tools.read_only = true;
  assert.equal(await verifiedPortableTeam(bp, preview(team)), null);
});

test("a host offering the local game studio separates startup from automatic releases", () => {
  const bp = plan();
  const member = "producer:main";
  const portable_team = JSON.stringify({ schema_version: 2, entrypoint: member, roster: [{ identity: member }],
    requirements: { project: bp.project.slug, may_request: [{ member, operation: "build.publish", effect: "write",
      review: "operator", resource: "studio-daily", purpose: "game-release" }] } });
  const render = (browser, studioAvailable) => renderToStaticMarkup(React.createElement(PortableTeamReview, {
    plan: bp, validation: { portable_team }, localSetup: true, browser, studioAvailable,
  }));
  const html = render(true, true);
  assert.match(html, /Game studio usage.*play counts.*review studio access and daily schedules separately/);
  assert.match(html, /independent source review without another prompt/);
  assert.doesNotMatch(render(true, false), /Game studio usage/);
  assert.doesNotMatch(render(false, true), /Game studio usage/);
});
