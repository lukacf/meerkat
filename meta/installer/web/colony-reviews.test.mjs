import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import test from "node:test";
import React, { act } from "react";
import { loadTestModule } from "./test-support/bundle.mjs";
import { checkNpmReview, checkSelectedPackage, checkInstallation as checkReceipt } from "./colony-package.mjs";
import { accessOperations, canReadSlackHistory, checkedBuildReview, checkedControls, checkedInstallation, checkedPackageSelection, checkedPublicReads, checkedReview, checkedSlackHistory,
  checkedRevisionReview, checkedRunResults, checkedRunInputs, runSource, dailyReview, replacementDraft, stopActivity,
  validProposedRead } from "./colony-reviews.mjs";

const { JSDOM } = createRequire(new URL("../../console/package.json", import.meta.url))("jsdom");
const { ColonyReviews } = await loadTestModule("colony-reviews.jsx");
const teamSha256 = "d".repeat(64);
const read = {
  identity: "analyst:main", tool: "calendar", operation: "events.list", resource: "today",
  purpose: "briefing", target: { kind: "tool", name: "calendar" }, server: null,
  active: [], complete: true, gated: true,
};
const grant = { grant_id: "ab123456-0000-4000-8000-000000000001", expires_at_ms: 1811111111111 };
const secondGrant = { grant_id: "cd123456-0000-5000-a000-000000000002", expires_at_ms: 1811111111112 };
const controls = {
  reads: [read], schedules: [],
  workflows: { briefing: { definition_digest: "a".repeat(64), all_steps_receive_parameters: true,
    steps: [{ member: read.identity, step: "collect", receives_outputs_from: [] },
      { member: "editor:main", step: "edit", receives_outputs_from: ["collect"] }] } },
};
const review = { review_id: "opaque-host-id", summary: "Review the requested access",
  details: { deployment: "digest", operation: "grant", read } };

const installed = { member: read.identity, tool: read.tool, operation: read.operation, resource: read.resource,
  purpose: read.purpose, receipt_sha256: "b".repeat(64), raw_operation: "get_events", public_arguments: { day: "Monday" } };
const installedRow = { ...read, installed_read: installed };

const retire = { action: "retire_live_read", identity: read.identity, tool: read.tool };
const liveInstalled = { ...installedRow, can_retire: true };
const installedSource = { receipt_sha256: installed.receipt_sha256, raw_operation: installed.raw_operation,
  public_arguments: installed.public_arguments };
const publicSource = { url: "https://example.org/mcp", raw_operation: "get_events", public_result_kib: 16,
  public_arguments: installed.public_arguments, public_definition_sha256: "f".repeat(64) };
const livePublic = { ...read, can_retire: true, public_read: { server: read.tool, ...publicSource } };
const retirement = { review_id: "retire-one", summary: "Retire this read.", details: { deployment: "digest",
  operation: retire.action, member: read.identity, tool: read.tool, read_operation: read.operation,
  resource: read.resource, purpose: read.purpose, row_sha256: "a".repeat(64), source: installedSource } };

test("retirement binds one live tool to its grant-free scope and exact source", () => {
  for (const [row, source] of [[liveInstalled, installedSource], [livePublic, publicSource]]) {
    const check = (change = {}, reads = [row], command = retire) =>
      checkedReview({ ...retirement, details: { ...retirement.details, source, ...change } }, command, { ...controls, reads });
    assert.ok(check());
    for (const change of [{ operation: "revoke" }, { member: "other:main" }, { tool: "other" }, { resource: "other" },
      { purpose: "other" }, { read_operation: "other.read" }, { grant_id: grant.grant_id }, { row_sha256: "wrong" },
      { source: null }, { source: { ...source, public_arguments: {} } }, { source: { ...source, raw_operation: "other" } },
      { source: { ...source, receipt_sha256: "d".repeat(64) } }, { source: { ...source, url: "https://other.org/mcp" } }])
      assert.throws(() => check(change));
    for (const change of [{ can_retire: undefined }, { can_retire: "true" }, { can_retire: false }, { server: "elsewhere" },
      { gated: false }, { complete: false }, { active: [grant] }, { target: { kind: "tool", name: "other" } }])
      assert.throws(() => check({}, [{ ...row, ...change }]));
    assert.throws(() => check({}, [row, row]));
    assert.throws(() => check({}, [row], { ...retire, grant_id: grant.grant_id }));
  }
});

test("revoke, cancel retirement and confirm a fresh decision without automatically adding a replacement", async t => {
  const active = { ...liveInstalled, active: [grant] };
  let reads = [active], attempt = 0;
  const { calls, click, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads };
    if (command.action === "review") return { ...revocation, details: { ...revocation.details, grant_id: grant.grant_id, read: active } };
    if (command.action === "retire_live_read") return { ...retirement, review_id: "retire-" + ++attempt };
    if (command.action === "confirm") reads = command.review_id === revocation.review_id ? [liveInstalled] : [];
    return { message: "Decision recorded." };
  });
  assert.ok(!button("Review retirement"));
  assert.match(text(), /Revoke each active grant/);
  await click("Review revocation");
  await click("Revoke access");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: revocation.review_id }, { action: "controls" }]);
  await click("Review retirement");
  assert.deepEqual(calls.at(-1), retire);
  const panel = document.querySelector('[aria-label="Host review"]');
  assert.match(panel.textContent, /permanently retires.*16 additions.*schedules continue.*grant access separately/s);
  assert.match(panel.textContent, /package stays on disk/);
  assert.ok(panel.textContent.includes(installed.receipt_sha256) && panel.textContent.includes("Monday"));
  await click("Cancel");
  await click("Review retirement");
  await click("Retire read");
  assert.deepEqual(calls.slice(-5), [{ action: "cancel", review_id: "retire-1" }, { action: "controls" },
    retire, { action: "confirm", review_id: "retire-2" }, { action: "controls" }]);
  assert.ok(!button("Review retirement") && !button("Review 10-minute grant"));
  assert.match(text(), /No optional reads configured/);
});

test("a stale public retirement closes access controls and a lost decision cannot be retried", async t => {
  let reads = [installedRow], source = installedSource;
  const { calls, click, button, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads };
    if (command.action === "retire_live_read") return { ...retirement, details: { ...retirement.details, source } };
    throw new Error("Connection lost.");
  });
  for (reads of [[installedRow], [livePublic, livePublic], [{ ...livePublic, complete: false }],
    [{ ...livePublic, gated: false }], [{ ...livePublic, can_retire: "true" }]]) {
    await click("Refresh");
    assert.ok(!button("Review retirement"));
  }
  reads = [livePublic];
  await click("Refresh");
  await click("Review retirement");
  assert.ok(!button("Retire read") && !button("Review 10-minute grant"));
  assert.match(text(), /Refresh.*Nothing was confirmed/s);
  source = publicSource;
  await click("Refresh");
  await click("Review retirement");
  assert.ok(text().includes(publicSource.url));
  await click("Retire read");
  assert.ok(!button("Retire read") && !button("Review retirement") && button("Refresh"));
  assert.deepEqual(calls.filter(row => row.action === "confirm"), [{ action: "confirm", review_id: retirement.review_id }]);
});

test("an installed grant shows the fixed call and cannot switch packages during review", async t => {
  const offer = candidate => ({ ...review, details: { ...review.details, read: candidate } });
  const snapshot = { ...controls, reads: [installedRow] };
  const command = { action: "review", operation: "grant", identity: read.identity, tool: read.tool };
  for (const change of [{ receipt_sha256: "e".repeat(64) }, { member: "other" },
    { raw_operation: "other" }, { public_arguments: { day: "Friday" } }]) {
    assert.throws(() => checkedReview(offer({ ...installedRow, installed_read: { ...installed, ...change } }),
      command, snapshot));
  }
  assert.throws(() => checkedReview(offer(read), command, snapshot));
  const { click, text, button, calls } = await mount(t, request =>
    request.action === "controls" ? snapshot : offer(installedRow));
  assert.match(text(), /Installed package.*get_events.*Monday/s);
  await click("Review 10-minute grant");
  assert.ok(button("Grant access"));
  assert.ok(text().includes(installed.receipt_sha256));
  assert.deepEqual(calls.map(row => row.action), ["controls", "review"]);
});

const checkInstallation = { action: "check_installation", identity: read.identity, tool: read.tool };
const installationReply = { identity: read.identity, tool: read.tool, receipt_sha256: installed.receipt_sha256, verified: true };
const checkLabel = "Check installation";

test("installation results must identify the exact installed read and carry only a boolean verdict", () => {
  assert.equal(checkedInstallation(installationReply, installedRow), true);
  assert.equal(checkedInstallation({ ...installationReply, verified: false }, installedRow), false);
  assert.equal(checkedInstallation(installationReply, read), null);
  for (const reply of [null, [], {}, { identity: read.identity, tool: read.tool, verified: true },
    ...[{ identity: "editor:main" }, { tool: "other" }, { receipt_sha256: "a".repeat(64) },
      { verified: 1 }, { verified: "false" }, { verified: null }, { message: "unexpected" }]
      .map(change => ({ ...installationReply, ...change }))]) {
    assert.equal(checkedInstallation(reply, installedRow), null);
  }
});

test("only a unique installed read offers an installation check, independent of its grant", async t => {
  let reads = [read];
  const { calls, click, button } = await mount(t, () => ({ ...controls, reads }));
  assert.ok(!button(checkLabel));
  for (reads of [[installedRow, read], [{ ...installedRow, tool: "bad name", installed_read: { ...installed, tool: "bad name" } }]]) {
    await click("Refresh");
    assert.ok(!button(checkLabel) && button("Review 10-minute grant"));
  }
  reads = [installedRow];
  await click("Refresh");
  assert.ok(button(checkLabel) && button("Review 10-minute grant"));
  assert.ok(calls.every(command => command.action === "controls"));
});

test("checking an installed read sends only the selection and preserves open results, drafts and grants", async t => {
  const other = { ...read, identity: "editor:main" };
  const snapshot = { ...runs, reads: [other, { ...installedRow, active: [grant] }] };
  const { calls, click, button, edit, document, text } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "run_results") return results;
    return installationReply;
  }, false, () => assert.fail("Unexpected stop review"));
  await edit(onceForm + " textarea", "Keep my draft");
  await click("View results");
  const row = button(checkLabel).closest("li");
  assert.ok(row.textContent.includes(installed.receipt_sha256));
  assert.match(row.textContent, /without running the package or changing access/);
  await click(checkLabel);
  assert.match(row.querySelector('[role="status"]').textContent, /matched at the time of this check.*does not grant access/s);
  assert.equal(document.querySelector(onceForm + " textarea").value, "Keep my draft");
  assert.ok(button("Hide results") && text().includes(html));
  assert.ok(button("Review revocation") && !document.querySelector('[aria-label="Host review"]'));
  await click("Refresh");
  assert.doesNotMatch(text(), /matched at the time of this check/);
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id },
    checkInstallation, { action: "controls" }]);
});

test("a negative installation check differs from an unavailable check and neither prevents revocation", async t => {
  const snapshot = { ...controls, reads: [{ ...installedRow, active: [grant] }] };
  let reply = { ...installationReply, verified: false };
  const { calls, click, button, text } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (reply instanceof Error) throw reply;
    return reply;
  });
  await click(checkLabel);
  const row = button(checkLabel).closest("li");
  assert.match(row.querySelector('[role="alert"]').textContent, /could not verify this installation.*revoke existing grants/s);
  assert.equal(button("Review revocation").disabled, false);
  for (reply of [{ ...installationReply, receipt_sha256: "c".repeat(64) },
    { ...installationReply, message: "private-canary" }, new Error("private-canary")]) {
    await click(checkLabel);
    assert.match(row.querySelector('[role="alert"]').textContent, /Installation check unavailable/);
    assert.doesNotMatch(text(), /private-canary|could not verify this installation|matched at the time of this check/);
    assert.equal(button("Review revocation").disabled, false);
  }
  assert.deepEqual(calls, [{ action: "controls" }, ...Array(4).fill(checkInstallation)]);
});

test("an installation check cannot overlap another action or carry its result into a new deployment", async t => {
  let finish;
  const { calls, render, button, text } = await mount(t, command => command.action === "controls"
    ? { ...controls, reads: [installedRow] } : new Promise(resolve => { finish = resolve; }));
  const check = button(checkLabel);
  await act(async () => { check.click(); check.click(); });
  assert.ok(check.disabled && button("Refresh").disabled && button("Review 10-minute grant").disabled);
  await render("two");
  await act(async () => finish(installationReply));
  assert.doesNotMatch(text(), /matched at the time of this check/);
  assert.deepEqual(calls, [{ action: "controls" }, checkInstallation, { action: "controls" }]);
});

test("each distinct direct grant supports revocation but only one grant permits a member rebuild", () => {
  assert.deepEqual(accessOperations(read), ["grant"]);
  assert.deepEqual(accessOperations({ ...read, active: [grant] }), ["revoke"]);
  assert.deepEqual(accessOperations({ ...read, active: [grant], gated: false }), ["revoke"]);
  assert.deepEqual(accessOperations({ ...read, active: [grant, grant] }), []);
  assert.deepEqual(accessOperations({ ...read, gated: false }), []);
  const server = { ...read, server: "events", active: [grant] };
  assert.deepEqual(accessOperations(server), ["respawn", "revoke", "account", "login", "logout"]);
  assert.deepEqual(accessOperations({ ...server, complete: false }), ["account", "login", "logout"]);
  assert.deepEqual(accessOperations({ ...server, active: [grant, secondGrant] }), ["revoke", "account", "login", "logout"]);
  assert.deepEqual(accessOperations({ ...server, active: [grant, grant] }), ["account", "login", "logout"]);
  assert.deepEqual(accessOperations({ ...server, gated: false }), ["revoke", "account", "login", "logout"]);
});

test("incomplete host views and missing review details fail closed", () => {
  for (const altered of [{ reads: null }, { reads: [{ ...read, active: null }] },
    { reads: [{ ...read, complete: undefined }] }, { workflows: [] }, { schedules: [{}] }]) {
    assert.throws(() => checkedControls({ ...controls, ...altered }), /incomplete/);
  }
  const command = { action: "review", operation: "grant", identity: read.identity, tool: read.tool };
  for (const altered of [{ summary: "" }, { review_id: null }, { details: {} }, { details: [] },
    { details: { ...review.details, operation: "revoke" } },
    { details: { ...review.details, read: { ...read, identity: "other" } } }]) {
    assert.throws(() => checkedReview({ ...review, ...altered }, command, controls), /complete review/);
  }
});

test("daily activation parameters travel as original text, including duplicate keys for host validation", () => {
  const fields = { flow: "briefing", time: "08:30", timezone: "UTC" };
  assert.deepEqual(dailyReview({ ...fields, inputs: "" }), { action: "daily", ...fields });
  const inputs = '{"item":9007199254740993,"item":4}';
  assert.deepEqual(dailyReview({ ...fields, inputs }), { action: "daily", ...fields, params_json: inputs });
  for (const time of ["", "25:00", "9:01", "10:60"]) {
    assert.equal(dailyReview({ ...fields, inputs, time }), null);
  }
});

// Mount the production controls. The boundary here is the parent's typed
// request function. No model, service, or scheduler runs in these tests.
async function mount(t, respond, busy = false, onPrepareRead, priorRun) {
  const dom = new JSDOM('<div id="root"></div>', { url: "http://localhost/" });
  const { window } = dom;
  const { document } = window;
  const globals = { window, document, HTMLElement: window.HTMLElement, IS_REACT_ACT_ENVIRONMENT: true };
  const previous = new Map(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  Object.assign(globalThis, globals);
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.querySelector("#root"));
  t.after(async () => {
    await act(async () => root.unmount());
    window.close();
    for (const [key, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
  });
  const calls = [];
  const request = async command => { calls.push(command); return respond(command); };
  function Harness({ deploymentId, busy }) {
    const [returnRun, setReturnRun] = React.useState(priorRun);
    return React.createElement(ColonyReviews, { request, deploymentId, teamSha256, busy, onPrepareRead,
      returnRun, clearReturnRun: () => setReturnRun(null) });
  }
  const render = (deploymentId, busy = false) => act(async () => root.render(
    React.createElement(Harness, { deploymentId, busy })));
  await render("one", busy);
  const button = label => [...document.querySelectorAll("button")].find(node => node.textContent === label);
  async function click(label) {
    const element = button(label);
    assert.ok(element && !element.disabled, label);
    await act(async () => element.click());
    // Web Crypto hashes the received HTML on a separate worker.
    if (label === "Review private save" || label === "Review revision") {
      for (let i = 0; i < 100 && element.disabled && !document.querySelector('[aria-label="Host review"]'); i++) {
        await act(async () => new Promise(resolve => setTimeout(resolve, 5)));
      }
    }
  }
  async function edit(selector, value) {
    const field = typeof selector === "string" ? document.querySelector(selector) : selector;
    assert.ok(field, selector);
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, value);
    await act(async () => field.dispatchEvent(new window.Event(field.tagName === "SELECT" ? "change" : "input",
      { bubbles: true })));
  }
  return { calls, click, edit, button, render, document, text: () => document.body.textContent };
}

const publicTool = { identity: read.identity, tool: "learn_docs", result_kib: 16 };
const expandedTool = { identity: "editor:main", tool: "reference", result_kib: 64 };
const publicTools = [publicTool, { ...publicTool, tool: "learn_search" }, expandedTool];
const partial = { tool: publicTool.tool, returned_bytes: 16384, total_bytes: 21534, truncated: true };
const receipts = { identity: read.identity, earlier_messages: true, more_reads: false,
  reads: [partial, { tool: "learn_search", returned_bytes: 1024, total_bytes: 1024, truncated: false }] };
const publicSection = '[aria-label="Service access"] [aria-label="Recent public reads"]';

test("public read history is an explicit member check, separate from workflow results and grants", async t => {
  const snapshot = { ...controls, reads: [], public_read_tools: publicTools };
  const expanded = { ...receipts, identity: expandedTool.identity, earlier_messages: false, more_reads: true,
    reads: Array(8).fill({ tool: expandedTool.tool, returned_bytes: 65533, total_bytes: 65537, truncated: true }) };
  const { calls, click, edit, document, text } = await mount(t, command => command.action === "controls" ? snapshot
    : command.identity === expandedTool.identity ? expanded : receipts);
  const section = () => document.querySelector(publicSection);
  assert.deepEqual(calls, [{ action: "controls" }]);
  assert.deepEqual([...section().querySelectorAll("option")].map(node => node.value), [read.identity, expandedTool.identity]);
  assert.match(section().textContent, /8 successful reads.*reviewed public MCP tools, newest first/);
  assert.match(section().textContent, /last 32 messages.*current session/);
  assert.match(section().textContent, /no link to a specific workflow run.*do not establish current access/);
  assert.match(section().textContent, /service may omit results/);
  await click("Check recent reads");
  assert.deepEqual(calls.at(-1), { action: "recent_public_reads", identity: read.identity });
  assert.deepEqual([...section().querySelectorAll("li")].map(node => node.textContent), [
    "learn_docs · Partial text · 16,384 of 21,534 UTF-8 bytes",
    "learn_search · All supplied text · 1,024 of 1,024 UTF-8 bytes",
  ]);
  assert.match(section().textContent, /analyst:main received with the text the service supplied/);
  assert.match(section().textContent, /Earlier messages/);
  assert.doesNotMatch(document.querySelector('[aria-label="Recent workflow runs"]').textContent, /learn_docs/);
  await edit(publicSection + " select", expandedTool.identity);
  assert.doesNotMatch(text(), /Partial text|Earlier messages/);
  assert.equal(calls.length, 2);
  await click("Check recent reads");
  assert.deepEqual(calls.at(-1), { action: "recent_public_reads", identity: expandedTool.identity });
  assert.equal(section().querySelectorAll("li").length, 8);
  assert.match(section().textContent, /65,533 of 65,537 UTF-8 bytes/);
  assert.match(section().textContent, /More matching reads/);
  assert.doesNotMatch(section().textContent, /Earlier messages/);
  await click("Refresh");
  assert.doesNotMatch(text(), /Partial text|More matching reads/);
  assert.equal(calls.length, 4);
});

test("a public read check cannot overlap another action or follow the operator to a new deployment", async t => {
  let finish;
  const { calls, render, button, text } = await mount(t, command => command.action === "controls"
    ? { ...controls, public_read_tools: publicTools } : new Promise(resolve => { finish = resolve; }));
  const check = button("Check recent reads");
  await act(async () => { check.click(); check.click(); });
  assert.ok(check.disabled && button("Refresh").disabled && button("Review 10-minute grant").disabled);
  await render("two");
  await act(async () => finish(receipts));
  assert.doesNotMatch(text(), /Partial text|Earlier messages/);
  assert.deepEqual(calls.map(command => command.action), ["controls", "recent_public_reads", "controls"]);
});

test("absent and malformed public tool inventories leave other controls available", async t => {
  let snapshot = controls;
  const { button, click, text } = await mount(t, () => snapshot);
  assert.doesNotMatch(text(), /Recent public reads/);
  for (const tools of [[], null, "bad", [null], [publicTool, publicTool], [{ ...publicTool, identity: "" }],
    [{ ...publicTool, tool: "bad name" }], [{ ...publicTool, result_kib: "16" }],
    [{ ...publicTool, result_kib: 32 }], [{ ...publicTool, account: "private" }]]) {
    snapshot = { ...controls, public_read_tools: tools };
    await click("Refresh");
    assert.ok(!button("Check recent reads"));
    assert.ok(!button("Review 10-minute grant").disabled);
    assert.ok(!button("Review one-time run").disabled);
    assert.doesNotMatch(text(), /private/);
  }
});

test("public receipts require a known member and tool, exact fields and consistent byte counts", () => {
  const check = (value, identity = read.identity) => checkedPublicReads(value, identity, publicTools);
  assert.deepEqual(check(receipts), receipts);
  const zero = { ...receipts, reads: [{ ...partial, truncated: false, total_bytes: 0, returned_bytes: 0 }] };
  assert.deepEqual(check(zero), zero);
  assert.equal(check({ ...receipts, identity: "other", reads: [] }, "other"), null);
  for (const change of [{ identity: expandedTool.identity }, { session_id: "private" }, { earlier_messages: 0 },
    { more_reads: "false" }, { more_reads: true }, { reads: null }, { reads: [null] }, { reads: Array(9).fill(partial) }])
    assert.equal(check({ ...receipts, ...change }), null);
  for (const change of [{ tool: expandedTool.tool }, { tool: read.tool }, { text: "private" }, { arguments: {} },
    { truncated: false }, { truncated: 1 }, { returned_bytes: -1 }, { returned_bytes: 16385 },
    { returned_bytes: 16380 }, { returned_bytes: 16383.5 }, { total_bytes: 16384 },
    { total_bytes: Number.MAX_SAFE_INTEGER + 1 }, { total_bytes: "21534" },
    { total_bytes: 5, returned_bytes: 4, truncated: false }])
    assert.equal(check({ ...receipts, reads: [partial, { ...partial, ...change }] }), null);
});

test("empty public read history differs from unavailable history and clears on the next action", async t => {
  const snapshot = { ...controls, public_read_tools: publicTools };
  let reply = { ...receipts, reads: [] };
  const { button, click, text, document } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "review") return review;
    if (reply instanceof Error) throw reply;
    return reply;
  });
  await click("Check recent reads");
  assert.match(text(), /No matching successful reads for analyst:main/);
  for (reply of [{ ...receipts, reads: [partial, { ...partial, body: "private" }] }, new Error("private")]) {
    await click("Check recent reads");
    assert.match(document.querySelector(publicSection + ' [role="alert"]').textContent, /unavailable/);
    assert.doesNotMatch(text(), /No matching successful reads|private|Partial text/);
    assert.ok(!button("Review 10-minute grant").disabled);
  }
  reply = receipts;
  await click("Check recent reads");
  assert.match(text(), /Partial text/);
  await click("Review 10-minute grant");
  assert.doesNotMatch(text(), /Partial text/);
  assert.ok(button("Grant access"));
});

test("the service inventory and host grant review show the public read's result text limit", async t => {
  const standard = { ...read, public_read: { definition_sha256: teamSha256 } };
  const larger = { ...standard, tool: "expanded", public_read: { ...standard.public_read, public_result_kib: 64 } };
  const snapshot = { ...controls, reads: [larger, standard] };
  const { document, click, calls } = await mount(t, command => command.action === "controls" ? snapshot
    : { ...review, details: { ...review.details, read: larger } });
  const rows = [...document.querySelectorAll('[aria-label="Service access"] li')];
  assert.match(rows[0].textContent, /Result text limit · 64 KiB per read/);
  assert.match(rows[1].textContent, /Result text limit · 16 KiB per read/);
  await click("Review 10-minute grant");
  assert.match(document.querySelector('[aria-label="Host review"]').textContent, /Result text limit · 64 KiB per read/);
  assert.deepEqual(calls.at(-1), { action: "review", operation: "grant", identity: read.identity, tool: larger.tool });
  const withLimit = public_result_kib => checkedControls({ ...controls,
    reads: [{ ...standard, public_read: { ...standard.public_read, public_result_kib } }] });
  assert.ok(withLimit(16));
  for (const invalid of [32, "64", null]) assert.throws(() => withLimit(invalid), /incomplete/);
});

for (const operation of ["grant", "revoke"]) {
  test(`${operation} review shows the exact approved search choices and rejects a changed list`, async t => {
    const public_search = { parameter: "query", phrases: ["Azure Functions hosting", "Azure Functions containers"] };
    const public_read = { url: "https://service.example/mcp", public_arguments: { limit: 3 }, public_search };
    const current = { ...read, public_read, active: operation === "grant" ? [] : [grant] };
    const snapshot = { ...controls, reads: [current] };
    const offer = { ...review, details: { ...review.details, operation, read: current,
      ...(operation === "revoke" && { grant_id: grant.grant_id }) } };
    const { document, click, calls } = await mount(t, command => command.action === "controls" ? snapshot : offer);
    await click(operation === "grant" ? "Review 10-minute grant" : "Review revocation");
    for (const section of ["Service access", "Host review"]) {
      const view = document.querySelector(`[aria-label="${section}"]`);
      assert.match(view.textContent, /Only these phrases can be sent as query to https:\/\/service.example\/mcp/);
      assert.deepEqual([...view.querySelectorAll("ol li")].map(node => node.textContent), public_search.phrases);
    }
    const changed = { ...current, public_read: { ...public_read,
      public_search: { ...public_search, phrases: public_search.phrases.toReversed() } } };
    assert.throws(() => checkedReview({ ...offer, details: { ...offer.details, read: changed } },
      calls.at(-1), snapshot), /Nothing was confirmed/);
    for (const patch of [{ server: "account" }, { public_search: "untrusted hint" },
      { public_read: { ...public_read, public_search: null } },
      { public_read: { ...public_read, public_arguments: { query: "fixed" } } },
      { public_read: { ...public_read, public_search: { ...public_search, phrases: ["bad  input"] } } }])
      assert.throws(() => checkedControls({ ...controls, reads: [{ ...current, ...patch }] }), /incomplete/);
  });
}

test("grant reviews match the selected target, fixed arguments, public definition and result limit", () => {
  const command = { action: "review", operation: "grant", identity: read.identity, tool: read.tool };
  const selected = { ...read, public_arguments: { region: "east", count: 1 },
    public_read: { definition_sha256: teamSha256 } };
  const check = (changes, reads = [selected]) => checkedReview({
    ...review, details: { ...review.details, read: { ...selected, ...changes } },
  }, command, { ...controls, reads });
  assert.ok(check({ public_arguments: { count: 1, region: "east" } }));
  for (const changes of [
    { target: { ...read.target, name: "other" } }, { public_arguments: { region: "east", count: 2 } },
    { public_read: null }, { public_read: { definition_sha256: "f".repeat(64) } },
    { public_read: { ...selected.public_read, public_result_kib: 64 } },
    { gated: false }, { complete: false }, { active: [grant] },
  ]) assert.throws(() => check(changes), /Nothing was confirmed/);
  for (const reads of [[], [selected, selected], [{ ...selected, public_read: { ...selected.public_read, public_result_kib: 64 } }]])
    assert.throws(() => check({}, reads), /Nothing was confirmed/);
});

const windowControls = { ...controls, grant_windows: ["1h", "8h", "24h"] };
const shortGrant = { action: "review", operation: "grant", identity: read.identity, tool: read.tool };
const windowReview = grant_window => ({ ...review, details: { ...review.details, grant_window } });

test("each longer grant requires a separate member choice and an explicit duration on approval", async t => {
  let snapshot = windowControls;
  const { calls, click, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "review") return command.grant_window ? windowReview(command.grant_window) : review;
    if (command.action === "cancel") return { message: "Cancelled." };
    snapshot = { ...windowControls, reads: [{ ...read, active: [grant] }] };
    return { message: "Core recorded this grant." };
  });
  const longer = [...document.querySelectorAll('[aria-label="Service access"] summary')]
    .find(node => node.textContent === "Longer grants for unattended work");
  assert.ok(longer && !longer.parentElement.open);
  await act(async () => longer.click());
  assert.deepEqual(calls, [{ action: "controls" }]);
  for (const hours of [1, 8, 24]) {
    const label = hours === 1 ? "1 hour" : hours + " hours";
    await click(`Review ${hours}-hour grant`);
    assert.deepEqual(calls.at(-1), { ...shortGrant, grant_window: hours + "h" });
    const panel = document.querySelector('[aria-label="Host review"]');
    assert.ok(panel.textContent.includes("The grant starts on approval and lasts " + label));
    assert.match(panel.textContent, /even if the tool becomes available later/);
    assert.match(panel.textContent, /Any turn by this member can use the read/);
    assert.match(panel.textContent, /does not schedule work or renew automatically/);
    assert.match(panel.textContent, /Core confirms the grant and its expiry/);
    assert.ok(button("Grant access for " + label) && !button("Grant access"));
    const approving = hours === 24;
    await click(approving ? "Grant access for " + label : "Cancel");
    assert.deepEqual(calls.slice(-2), [{ action: approving ? "confirm" : "cancel", review_id: review.review_id },
      { action: "controls" }]);
    if (!approving) {
      await click("Review 10-minute grant");
      assert.deepEqual(calls.at(-1), shortGrant);
      assert.ok(button("Grant access") && !button("Grant access for " + label));
      await click("Cancel");
    }
  }
  assert.match(text(), /Core recorded this grant/);
  assert.equal(document.querySelector('[aria-label="Service access"] time').dateTime,
    new Date(grant.expires_at_ms).toISOString());
  assert.ok(button("Review revocation") && !button("Review 24-hour grant") && !button("Review 10-minute grant"));
});

test("absent or unfamiliar grant windows preserve only the original ten-minute request", async t => {
  let snapshot = controls;
  const { click, calls, button, text } = await mount(t, command => command.action === "controls" ? snapshot
    : command.action === "review" ? review : { message: "Cancelled." });
  assert.ok(!button("Review 1-hour grant"));
  for (const grant_windows of [null, [], "1h", ["1h"], ["1h", "8h", "24h", "48h"], ["8h", "1h", "24h"],
    ["1h", "8h", "8h"], ["1h", "8h", 24]]) {
    snapshot = { ...controls, grant_windows };
    await click("Refresh");
    assert.doesNotMatch(text(), /Longer grants|Review \d+-hour grant/);
    assert.throws(() => checkedReview(windowReview("1h"), { ...shortGrant, grant_window: "1h" }, snapshot));
  }
  await click("Review 10-minute grant");
  assert.deepEqual(calls.at(-1), shortGrant);
  assert.ok(button("Grant access"));
});

test("an altered grant duration never reaches approval or carries over to another member", async t => {
  let snapshot = windowControls;
  const { click, calls, button, text } = await mount(t, command => command.action === "controls" ? snapshot
    : windowReview("24h"));
  await click("Review 8-hour grant");
  assert.match(text(), /Nothing was confirmed/);
  assert.ok(!button("Grant access for 8 hours") && !button("Grant access for 24 hours") && !button("Grant access"));
  snapshot = { ...windowControls, reads: [{ ...read, identity: "editor:main" }] };
  await click("Refresh");
  await click("Review 10-minute grant");
  assert.deepEqual(calls.at(-1), { ...shortGrant, identity: "editor:main" });
  assert.ok(!button("Grant access"));
  assert.deepEqual(calls.map(call => call.action), ["controls", "review", "controls", "review"]);
});

test("grant windows must match the advertised choice and appear only on the selected grant", () => {
  const longer = { ...shortGrant, grant_window: "8h" };
  const extended = windowReview("8h");
  const check = (offer, command = longer, snapshot = windowControls) =>
    assert.throws(() => checkedReview(offer, command, snapshot), /Nothing was confirmed/);
  check(extended, longer, controls);
  check(extended, shortGrant);
  check(review);
  check(windowReview("24h"));
  check({ ...extended, grant_window: "8h" });
  check({ ...extended, details: { ...extended.details, grant_id: grant.grant_id } });
  check({ ...extended, details: { ...extended.details, read: { ...read, grant_window: "8h" } } });
  check(extended, { ...longer, grant_id: grant.grant_id });
  for (const grant_window of [undefined, null, "10m", "8H", "7h", 8, ["8h"]])
    check(windowReview(grant_window), { ...shortGrant, grant_window });
  const daily = { action: "daily", flow: "briefing", time: "07:45", timezone: "UTC" };
  const respawn = { ...shortGrant, operation: "respawn" };
  for (const [command, offer] of [[daily, dailyOffer(daily)], [revoke, revocation],
    [respawn, { ...review, details: { ...review.details, operation: "respawn", read: multiple } }]]) {
    const snapshot = { ...windowControls, reads: [multiple] };
    assert.ok(checkedReview(offer, command, snapshot));
    check(offer, { ...command, grant_window: "8h" }, snapshot);
    check({ ...offer, details: { ...offer.details, grant_window: "8h" } }, command, snapshot);
  }
});

test("an explicit confirmation consumes the host review once and refreshes grants", async t => {
  let finish;
  let snapshot = controls;
  const { calls, button, click, text, render } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "review") return review;
    return new Promise(resolve => { finish = resolve; });
  }, true);
  assert.deepEqual(calls, []);
  await render("one");
  await click("Review 10-minute grant");
  assert.deepEqual(calls, [{ action: "controls" }, { action: "review", operation: "grant",
    tool: read.tool, identity: read.identity }]);
  assert.ok(text().includes(review.summary));
  assert.ok(text().includes(JSON.stringify(review.details, null, 2)));
  const confirm = button("Grant access");
  await act(async () => { confirm.click(); confirm.click(); });
  assert.deepEqual(calls.slice(2), [{ action: "confirm", review_id: review.review_id }]);
  assert.ok(!button("Grant access"));
  snapshot = { ...controls, reads: [{ ...read, active: [grant] }] };
  await act(async () => finish({ message: "Access granted by the host." }));
  assert.deepEqual(calls.slice(3), [{ action: "controls" }]);
  assert.match(text(), /Access granted by the host/);
  assert.ok(text().includes(grant.grant_id));
  assert.ok(button("Review revocation"));
});

const dailyForm = '[aria-label="Daily schedules"]';
const dailyFormat = dailyForm + " label:nth-child(2) select";
function dailyOffer({ flow, time, timezone, params_json = "{}" }, effective = params_json, deployment = "digest", snapshot = controls) {
  const workflow = snapshot.workflows[flow];
  const [hour, minute] = time.split(":").map(Number);
  const any = { kind: "any" };
  const trigger = { type: "calendar", timezone, hour: { kind: "values", values: [hour] },
    minute: { kind: "values", values: [minute] }, day_of_week: any, month: any, day_of_month: any };
  const role_targets = { analyst: ["analyst:main"], editor: ["editor:main"] };
  const spec_json = JSON.stringify({ name: flow, trigger, target: { target_kind: "host_runnable",
    runnable: "portable.reviewed_flow", params: {
    deployment, definition: workflow.definition_digest, request: { flow_id: flow, role_targets, params: null },
  } } }).replace('"params":null', '"params":' + effective);
  return { review_id: "daily", summary: "Daily run", details: {
    ...workflow, deployment, operation: "daily", flow, time, timezone, params_json,
    effective_params_json: effective, spec: JSON.parse(spec_json), spec_json,
  } };
}

test("daily reviews bind recipients and inputs to the schedule the host will install", () => {
  const command = { action: "daily", flow: "briefing", time: "07:45", timezone: "UTC" };
  const offer = dailyOffer(command);
  const [first, second] = offer.details.steps;
  assert.equal(checkedReview(offer, command, controls), offer);
  for (const change of [
    { operation: "run_once" }, { flow: "different" }, { time: "08:45" }, { timezone: "Europe/Oslo" },
    { spec_json: undefined }, { spec_json: "{" }, { spec_json: "{}" }, { spec: {} }, { deployment: "different" },
    { definition_digest: "other" }, { all_steps_receive_parameters: false }, { steps: [first] },
    { steps: [first, { ...second, member: "different" }] }, { steps: [first, { ...second, receives_outputs_from: [] }] },
    { params_json: '{"text":"other"}' }, { effective_params_json: '{"text":"other"}' },
  ]) {
    assert.throws(() => checkedReview({ ...offer, details: { ...offer.details, ...change } }, command, controls),
      /Nothing was confirmed/);
  }
  for (const change of [target => { target.runnable = "other"; },
    target => { delete target.params.request.role_targets; },
    target => { target.params.request.role_targets.editor = ["another"]; },
    target => { target.params.request.role_targets.extra = ["editor:main"]; }]) {
    const spec = structuredClone(offer.details.spec);
    change(spec.target);
    const details = { ...offer.details, spec, spec_json: JSON.stringify(spec) };
    assert.throws(() => checkedReview({ ...offer, details }, command, controls), /Nothing was confirmed/);
  }
  for (const change of [{ timezone: "Europe/Oslo" }, { hour: { kind: "any" } },
    { minute: { kind: "values", values: [45, 46] } }, { day_of_week: { kind: "values", values: [1] } }]) {
    const spec = { ...offer.details.spec, trigger: { ...offer.details.spec.trigger, ...change } };
    const details = { ...offer.details, spec, spec_json: JSON.stringify(spec) };
    assert.throws(() => checkedReview({ ...offer, details }, command, controls), /Nothing was confirmed/);
  }
  assert.throws(() => checkedReview({ error: "private detail" }, command, controls),
    error => error.message.includes("unique keys") && !error.message.includes("private detail"));
});

test("daily messages are shared literally and reviewed with the whole recipient chain", async t => {
  const { click, edit, calls, document, button } = await mount(t, command => {
    if (command.action === "controls") return controls;
    if (command.action === "cancel") return { message: "Cancelled." };
    return dailyOffer(command);
  });
  const message = 'Draft <b>news</b> for "HQ"\nKeep the numbers.';
  await edit('input[type="time"]', "09:35");
  await edit(dailyForm + " label:last-child select", "UTC");
  await edit(dailyForm + " textarea", message);
  await edit(dailyFormat, "json");
  assert.equal(document.querySelector(dailyForm + " textarea").value, "");
  await edit(dailyForm + " textarea", '{"id":1234}');
  await edit(dailyFormat, "text");
  await click("Review daily schedule");
  assert.deepEqual(calls[1], { action: "daily", flow: "briefing", time: "09:35", timezone: "UTC",
    params_json: JSON.stringify({ text: message }) });
  const panel = document.querySelector('[aria-label="Host review"]');
  assert.match(panel.textContent, /09:35 .*UTC.*analyst:main.*editor:main.*Receives collect/s);
  assert.equal(panel.querySelector("pre").textContent, message);
  assert.ok(!panel.querySelector("b") && button("Schedule daily run"));
  await click("Cancel");
  assert.equal(document.querySelector(dailyForm + " textarea").value, message);
  await edit(dailyFormat, "json");
  assert.equal(document.querySelector(dailyForm + " textarea").value, '{"id":1234}');
  assert.ok(calls.every(command => command.action !== "confirm"));
});

test("JSON-looking daily messages are distinguishable from structured inputs before approval", async t => {
  const { click, edit, document, calls } = await mount(t, command => {
    if (command.action === "controls") return controls;
    if (command.action === "cancel") return { message: "Cancelled." };
    return dailyOffer(command);
  });
  const raw = '{"topic":"news"}';
  await edit('input[type="time"]', "03:30");
  for (const format of ["text", "json"]) {
    await edit(dailyFormat, format);
    await edit(dailyForm + " textarea", raw);
    await click("Review daily schedule");
    const panel = document.querySelector('[aria-label="Host review"]');
    assert.equal(panel.querySelector("pre").textContent, raw);
    assert.match(panel.textContent, format === "text" ? /Plain text sent to every step in the text field/ : /JSON inputs shared/);
    assert.equal(calls.at(-1).params_json, format === "text" ? JSON.stringify({ text: raw }) : raw);
    await click("Cancel");
  }
});

test("daily review preserves both original and effective inputs when numbers round", async t => {
  const original = '{"id":123456789012345678901234}';
  const effective = '{"id":1.2345678901234569e23}';
  const { click, edit, document } = await mount(t, command =>
    command.action === "controls" ? controls : dailyOffer(command, effective));
  await edit('input[type="time"]', "14:10");
  await edit(dailyFormat, "json");
  await edit(dailyForm + " textarea", original);
  await click("Review daily schedule");
  const panel = document.querySelector('[aria-label="Host review"]');
  const blocks = panel.querySelectorAll(":scope > pre");
  assert.deepEqual([...blocks].map(block => block.textContent), [original, effective]);
  assert.match(panel.textContent, /Numbers can round/);
  assert.ok(panel.querySelector("details pre").textContent.includes(effective));
});

test("daily schedule and removal use host reviews and show the saved calendar", async t => {
  const schedule = { id: "saved-id", flow: "briefing", time: "07:45", timezone: "UTC",
    current: true, phase: "active", next_due_at_utc: "2027-02-05T07:45:00Z" };
  let snapshot = controls;
  const { calls, button, click, edit, text } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "confirm") {
      snapshot = { ...controls, schedules: [schedule] };
      return { message: "Saved." };
    }
    if (command.action === "cancel") return { message: "Cancelled." };
    if (command.action === "daily") return dailyOffer(command);
    return { review_id: command.action, summary: "Remove schedule", details: { deployment: "digest", ...schedule } };
  });
  assert.ok(button("Review daily schedule").disabled);
  assert.match(text(), /Receives collect/);
  await edit('input[type="time"]', "07:45");
  await edit('[aria-label="Daily schedules"] label:last-child select', "UTC");
  await edit(dailyFormat, "json");
  await edit('[aria-label="Daily schedules"] textarea', '{"id":9007199254740993}');
  await click("Review daily schedule");
  assert.deepEqual(calls.slice(1), [{ action: "daily", flow: "briefing", time: "07:45",
    timezone: "UTC", params_json: '{"id":9007199254740993}' }]);
  assert.ok(text().includes("9007199254740993") && !text().includes("9007199254740992"));
  await click("Schedule daily run");
  assert.deepEqual(calls.slice(2), [{ action: "confirm", review_id: "daily" }, { action: "controls" }]);
  assert.ok(!button("Review daily schedule"));
  assert.ok(text().includes(schedule.next_due_at_utc));
  await click("Review removal");
  await click("Cancel");
  assert.deepEqual(calls.slice(4), [{ action: "unschedule", id: schedule.id },
    { action: "cancel", review_id: "unschedule" }, { action: "controls" }]);
  assert.ok(button("Review removal"));
});

test("next run warnings use the latest reported direct expiry for each workflow member", async t => {
  const due = "2027-02-05T07:45:00+00:00";
  const schedule = { id: "saved", flow: "briefing", current: true, phase: "active", next_due_at_utc: due };
  const early = { ...grant, expires_at_ms: Date.parse(due) - 1 };
  const equal = { ...secondGrant, expires_at_ms: Date.parse(due) };
  const idle = { ...read, identity: "other:main" };
  let snapshot = { ...controls, schedules: [schedule], reads: [idle, { ...read, active: [equal, early] }] };
  const { calls, document, click, button } = await mount(t, () => snapshot);
  const panel = () => document.querySelector('[aria-label="Daily schedules"]').textContent;
  assert.match(panel(), /analyst:main · calendar · All listed direct grants expire by the next run\. Latest expiry · 2027-02-05T07:45:00.000Z/);
  assert.doesNotMatch(panel(), /other:main|07:44:59/);
  snapshot = { ...snapshot, reads: [{ ...read, active: [early, secondGrant] }] };
  await click("Refresh");
  assert.doesNotMatch(panel(), /Check optional reads|active direct grant|Latest expiry/);
  snapshot = { ...snapshot, reads: [read, { ...read, identity: "editor:main", complete: false }] };
  await click("Refresh");
  assert.match(panel(), /analyst:main · calendar · No active direct grant reported/);
  assert.match(panel(), /editor:main · calendar · Grant status unavailable/);
  snapshot = { ...snapshot, reads: [{ ...read, gated: false }] };
  await click("Refresh");
  assert.match(panel(), /Grant status unavailable/);
  assert.doesNotMatch(panel(), /No active direct grant/);
  assert.ok(!button("Review removal").disabled);
  assert.ok(calls.every(call => call.action === "controls"));
});

test("unavailable calendar or stale schedule never implies a grant expiry comparison", async t => {
  const row = { id: "saved", flow: "briefing", phase: "active", current: true };
  let snapshot = { ...controls, schedules: [row] };
  const { click, document, button } = await mount(t, () => snapshot);
  const panel = () => document.querySelector('[aria-label="Daily schedules"]').textContent;
  for (const next_due_at_utc of [null, "unknown", "2027-02-05T07:45:00", "2027-02-30T07:45:00Z"]) {
    snapshot = { ...snapshot, schedules: [{ ...row, next_due_at_utc }] };
    await click("Refresh");
    assert.match(panel(), /Next run time unavailable/);
    assert.doesNotMatch(panel(), /No active direct grant/);
  }
  snapshot = { ...snapshot, schedules: [{ ...row, phase: "paused", next_due_at_utc: "2027-02-05T07:45:00Z" }] };
  await click("Refresh");
  assert.match(panel(), /paused/);
  assert.doesNotMatch(panel(), /Next run|No active direct grant|Latest expiry/);
  for (const fields of [{ current: false }, { flow: "unknown" }, { flow: "constructor" }]) {
    snapshot = { ...snapshot, schedules: [{ ...row, next_due_at_utc: "2027-02-05T07:45:00Z", ...fields }] };
    await click("Refresh");
    assert.doesNotMatch(panel(), /No active direct grant|Check optional reads/);
    assert.ok(!button("Review removal").disabled);
  }
});

const staleSchedule = { id: "previous", revision: 2, phase: "active", current: false,
  flow: "briefing", time: "07:45", timezone: "Etc/UTC" };
const staleControls = { ...controls, schedules: [staleSchedule] };
const { steps: priorSteps, definition_digest: priorDigest } = controls.workflows.briefing;
const priorInputs = '{"id":18446744073709551615,"text":"<b>Forecast</b>"}';
const replacement = { definition_digest: priorDigest, steps: priorSteps, params_json: priorInputs };
const removal = { review_id: "remove", summary: "Stop future runs.",
  details: { ...staleSchedule, deployment: "digest", replacement } };
const prepareReplacement = "Remove and prepare replacement";
const reassigned = { ...controls, workflows: { briefing: { ...controls.workflows.briefing,
  steps: [{ ...priorSteps[0], member: "other:main" }, priorSteps[1]] } } };

test("only an exact stale calendar selection and matching recipients can supply replacement inputs", () => {
  assert.equal(replacementDraft(removal.details, staleControls).params_json, priorInputs);
  const command = { action: "unschedule", id: staleSchedule.id };
  for (const patch of [{ current: true }, { revision: 3 }, { phase: "paused" }, { flow: "other" },
    { time: "10:00" }, { timezone: "UTC" }, { replacement: undefined }, { replacement: null },
    ...[{ definition_digest: "different" }, { steps: [priorSteps[0]] }, { steps: reassigned.workflows.briefing.steps },
      { steps: [priorSteps[0], { ...priorSteps[1], receives_outputs_from: [] }] },
      ...[null, {}, "[]", "{", '{"text":"' + "é".repeat(8192) + '"}'].map(params_json => ({ params_json }))]
      .map(change => ({ replacement: { ...replacement, ...change } }))]) {
    const offer = { ...removal, details: { ...removal.details, ...patch } };
    assert.equal(replacementDraft(offer.details, staleControls), null);
    assert.equal(checkedReview(offer, command, staleControls), offer);
  }
  for (const row of [{ current: true }, { phase: "paused" }, { revision: 9007199254740992 }, { revision: undefined },
    { time: "25:00" }, { timezone: "Europe//Oslo" }]) {
    assert.equal(replacementDraft({ ...removal.details, ...row },
      { ...controls, schedules: [{ ...staleSchedule, ...row }] }), null);
  }
});

test("a confirmed stale removal prefills only the daily form and requires a fresh review and decision", async t => {
  const workflows = { other: controls.workflows.briefing, ...controls.workflows };
  let schedules = [staleSchedule];
  const { calls, document, click, button, edit, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, workflows, schedules };
    if (command.action === "unschedule") return removal;
    if (command.action === "daily") return dailyOffer(command);
    if (command.action === "confirm") {
      schedules = command.review_id === "remove" ? [] : [{ ...staleSchedule, id: "new", current: true }];
      return { message: "Confirmed." };
    }
  });
  const copies = mockClipboard(t);
  await click("Review removal");
  assert.ok(button("Remove schedule") && button(prepareReplacement));
  assert.equal(document.querySelector('[aria-label="Host review"] pre').textContent, priorInputs);
  assert.ok(!document.querySelector("b"));
  await click("Copy inputs");
  assert.deepEqual(copies, [priorInputs]);
  await click(prepareReplacement);
  assert.deepEqual(calls, [{ action: "controls" }, { action: "unschedule", id: staleSchedule.id },
    { action: "confirm", review_id: removal.review_id }, { action: "controls" }]);
  assert.equal(document.activeElement.textContent, "Replacement for briefing");
  assert.equal(document.querySelector(dailyForm + " select").value, staleSchedule.flow);
  assert.equal(document.querySelector(dailyFormat).value, "json");
  assert.equal(document.querySelector(dailyForm + " textarea").value, priorInputs);
  assert.equal(document.querySelector('input[type="time"]').value, staleSchedule.time);
  assert.equal(document.querySelector(dailyForm + " label:last-child select").value, staleSchedule.timezone);
  assert.equal(document.querySelector('[aria-label="Run a workflow once"] textarea').value, "");
  assert.ok(!button("Schedule daily run"));
  await edit('input[type="time"]', "10:30");
  await click("Review daily schedule");
  assert.deepEqual(calls[4], { action: "daily", flow: "briefing", time: "10:30", timezone: staleSchedule.timezone,
    params_json: priorInputs });
  assert.ok(text().includes(priorInputs));
  await click("Schedule daily run");
  assert.deepEqual(calls.slice(5), [{ action: "confirm", review_id: "daily" }, { action: "controls" }]);
  schedules = [];
  await click("Refresh");
  assert.equal(document.querySelector(dailyForm + " textarea").value, "");
  assert.ok(!button("Discard replacement"));
});

test("cancel, ordinary removal and missing replacement data never populate a new schedule", async t => {
  let snapshot = staleControls;
  let offer = removal;
  const { calls, click, button, document } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "unschedule") return offer;
    if (command.action === "confirm") snapshot = controls;
    return { message: "Done." };
  });
  await click("Review removal");
  await click("Cancel");
  assert.ok(!button("Discard replacement") && !button("Review daily schedule"));
  await click("Review removal");
  await click("Remove schedule");
  assert.equal(document.querySelector(dailyForm + " textarea").value, "");
  snapshot = staleControls;
  offer = { ...removal, details: { ...removal.details, replacement: null } };
  await click("Refresh");
  await click("Review removal");
  assert.ok(button("Remove schedule") && !button(prepareReplacement));
  assert.deepEqual(calls.map(row => row.action),
    ["controls", "unschedule", "cancel", "controls", "unschedule", "confirm", "controls", "controls", "unschedule"]);
});

test("lost receipts and conflicting refreshed controls never seed a replacement", async t => {
  let snapshot = staleControls, after;
  const { click, button, document, calls } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "unschedule") return removal;
    snapshot = after ?? controls;
    if (!after) throw new Error("Lost receipt");
    return { message: "Removed." };
  });
  for (after of [null, staleControls, reassigned, { ...controls, schedules: [{ ...staleSchedule, id: "new" }] },
    { ...controls, workflows: { briefing: { ...controls.workflows.briefing, definition_digest: "changed" } } }]) {
    snapshot = staleControls;
    await click("Refresh");
    await click("Review removal");
    await click(prepareReplacement);
    if (!after) await click("Refresh");
    assert.ok(!button("Discard replacement"));
    assert.ok(!document.querySelector(dailyForm + " textarea")?.value);
  }
  assert.ok(!calls.some(command => command.action === "daily"));
});

test("a failed refresh hides confirmed replacement inputs until a matching calendar returns", async t => {
  let removed = false, offline = true;
  const { click, button, document, calls } = await mount(t, command => {
    if (command.action === "controls") {
      if (!removed) return staleControls;
      if (offline) throw new Error("Refresh failed.");
      return controls;
    }
    if (command.action === "unschedule") return removal;
    removed = true;
    return { message: "Removed." };
  });
  await click("Review removal");
  await click(prepareReplacement);
  assert.ok(!button("Discard replacement") && !button("Review daily schedule"));
  offline = false;
  await click("Refresh");
  assert.equal(document.querySelector(dailyForm + " textarea").value, priorInputs);
  assert.deepEqual(calls.map(command => command.action), ["controls", "unschedule", "confirm", "controls", "controls"]);
});

test("cancelled daily reviews and unrelated confirmations retain the latest replacement edits", async t => {
  const second = { ...staleSchedule, id: "second", flow: "other" };
  const workflows = { ...controls.workflows, other: controls.workflows.briefing };
  let schedules = [staleSchedule, second];
  const { click, button, edit, calls, document, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, schedules, workflows };
    if (command.action === "unschedule") return command.id === second.id
      ? { ...removal, details: { ...removal.details, ...second } } : removal;
    if (command.action === "daily") return dailyOffer(command);
    if (command.action === "review") return review;
    if (command.action === "confirm" && command.review_id === removal.review_id) schedules = [second];
    return { message: "Done." };
  });
  await click("Review removal");
  await click(prepareReplacement);
  const edited = '{"id":18446744073709551614}';
  await edit(dailyForm + " textarea", edited);
  await edit('input[type="time"]', "17:30");
  await edit(dailyForm + " label:last-child select", "UTC");
  await click("Review daily schedule");
  const expected = { action: "daily", flow: "briefing", time: "17:30", timezone: "UTC", params_json: edited };
  assert.deepEqual(calls.at(-1), expected);
  await click("Cancel");
  assert.equal(document.querySelector(dailyForm + " textarea").value, edited);
  await click("Review removal");
  assert.ok(button("Remove schedule") && !button(prepareReplacement));
  assert.match(text(), /Finish or discard the draft for briefing/);
  await click("Cancel");
  await click("Review 10-minute grant");
  await click("Grant access");
  await click("Refresh");
  await click("Review daily schedule");
  assert.deepEqual(calls.at(-1), expected);
  assert.equal(calls.filter(command => command.action === "confirm" && command.review_id === "daily").length, 0);
});

test("replacement inputs expire on discard, changed deployment or changed instance", async t => {
  let snapshot = staleControls, mismatch = false;
  const { click, button, render, document } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "unschedule") return removal;
    if (command.action === "daily") return dailyOffer(command, command.params_json, mismatch ? "changed" : "digest");
    snapshot = controls;
    return { message: "Done." };
  });
  for (const action of ["discard", "instance"]) {
    snapshot = staleControls;
    await click("Refresh");
    await click("Review removal");
    await click(prepareReplacement);
    assert.equal(document.querySelector(dailyForm + " textarea").value, priorInputs);
    if (action === "instance") await render("other");
    else await click("Discard replacement");
    assert.equal(document.querySelector(dailyForm + " textarea").value, "");
  }
  snapshot = staleControls;
  await click("Refresh");
  await click("Review removal");
  await click(prepareReplacement);
  mismatch = true;
  await click("Review daily schedule");
  assert.ok(!button("Schedule daily run") && !button("Discard replacement"));
  assert.equal(document.querySelector(dailyForm + " textarea").value, "");
});

test("an uncertain decision never retries or reuses the previous review", async t => {
  const { calls, click, button, text } = await mount(t, command => {
    if (command.action === "controls") return controls;
    if (command.action === "review") return review;
    throw new Error("Connection ended");
  });
  await click("Review 10-minute grant");
  await click("Grant access");
  assert.ok(!button("Grant access") && !button("Review 10-minute grant"));
  assert.match(text(), /Connection ended.*Refresh/);
  await click("Refresh");
  assert.deepEqual(calls.map(call => call.action), ["controls", "review", "confirm", "controls"]);
  assert.ok(!button("Grant access") && button("Review 10-minute grant"));
});

test("a late review from another deployment cannot be confirmed", async t => {
  let finish;
  const { calls, render, click, button, text } = await mount(t, command => command.action === "controls"
    ? controls : new Promise(resolve => { finish = resolve; }));
  await click("Review 10-minute grant");
  await render("two");
  await act(async () => finish(review));
  assert.ok(!button("Grant access") && !text().includes(review.summary));
  assert.deepEqual(calls.map(call => call.action), ["controls", "review", "controls"]);
});

test("sign-in and member rebuild are independent reviews for the selected member and tool", async t => {
  const row = { ...read, server: "events", active: [grant] };
  const phases = { login: "authorization_required", account: "authorized", logout: "authorized" };
  const { click, calls, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [row] };
    if (command.action === "review") return { ...review, review_id: command.operation,
      details: { ...review.details, operation: command.operation, read: { ...row, account_phase: phases[command.operation] },
        ...(command.operation === "revoke" && { grant_id: grant.grant_id }) } };
    return { message: "Checked." };
  });
  for (const [operation, label, decision] of [
    ["login", "Review sign-in", "Sign in"], ["account", "Review account status", "Check account"],
    ["respawn", "Review member rebuild", "Rebuild member"], ["revoke", "Review revocation", "Revoke access"],
    ["logout", "Review sign-out", "Sign out"],
  ]) {
    await click(label);
    assert.deepEqual(calls.at(-1), { action: "review", operation, identity: read.identity, tool: read.tool,
      ...(operation === "revoke" && { grant_id: grant.grant_id }) });
    assert.match(text(), /events/);
    await click(decision);
    assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: operation }, { action: "controls" }]);
  }
});

const accountRead = { ...read, server: "events", complete: false, gated: false,
  target: { kind: "mcp_server", server: "events", tools: ["calendar"] }, public_arguments: { day: 1 } };

const signedIn = { ...accountRead, complete: true, gated: true, running_build: true,
  account_phase: "authorized", can_verify_inputs: true };
const inputCommand = { action: "review", operation: "verify_inputs", identity: read.identity, tool: read.tool };
const inputOffer = row => ({ ...review, details: { ...review.details, operation: "verify_inputs", read: row } });

test("only an account route can identify its service, using the same origins as startup", () => {
  const origin = "https://calendar.example";
  for (const value of [origin, "https://calendar.example:444", "http://127.0.0.2:9000", "http://[::1]"]) {
    const row = { ...signedIn, origin: value };
    const snapshot = checkedControls({ ...controls, reads: [row] });
    assert.deepEqual(accessOperations(row), accessOperations(signedIn));
    assert.ok(checkedReview(inputOffer(row), inputCommand, snapshot));
  }
  for (const row of [
    ...[undefined, null, [origin], "", "http://calendar.example", "http://localhost", "http://127.0.0.1.example",
      "https://user@calendar.example", origin + "/", origin + "/mcp", origin + "?id=1", origin + "#fragment"]
      .map(value => ({ ...signedIn, origin: value })),
    { ...read, origin }, { ...installedRow, origin }, { ...read, public_read: {}, origin },
    { ...accountRead, origin, public_read: {} }, { ...accountRead, origin, target: read.target },
    { ...accountRead, origin, server: "other" }, { ...accountRead, origin, tool: "other" },
  ]) {
    assert.deepEqual(accessOperations(row), []);
    assert.throws(() => checkedControls({ ...controls, reads: [row] }), /incomplete/);
    assert.throws(() => checkedReview(inputOffer(row), inputCommand, { ...controls, reads: [row] }));
  }
});

test("a fresh access review must preserve the selected origin, including its absence on older hosts", () => {
  const origin = "https://events.example";
  for (const operation of ["login", "grant", "verify_inputs", "respawn", "revoke"]) {
    const extra = operation === "revoke" ? { grant_id: grant.grant_id } : {};
    const command = { ...inputCommand, operation, ...extra };
    const legacy = operation === "login" ? { ...accountRead, account_phase: "authorization_required" }
      : ["respawn", "revoke"].includes(operation) ? { ...signedIn, active: [grant] } : signedIn;
    const current = { ...legacy, origin };
    const check = (selected, fresh) => checkedReview({
      ...review, details: { ...review.details, operation, read: fresh, ...extra },
    }, command, { ...controls, reads: [selected] });
    assert.ok(check(current, current));
    assert.ok(check(legacy, legacy));
    assert.throws(() => check(legacy, current), /Nothing was confirmed/);
    assert.throws(() => check(current, legacy), /Nothing was confirmed/);
    assert.throws(() => check(current, { ...current, origin: "https://other.example" }), /Nothing was confirmed/);
  }
});

test("service access and sign-in review show the host origin without sending it as a command", async t => {
  const row = { ...accountRead, account_phase: "authorization_required", origin: "https://calendar.example" };
  const { calls, click, button, document } = await mount(t, command => command.action === "controls"
    ? { ...controls, reads: [row] }
    : { ...review, details: { ...review.details, operation: "login", read: row } });
  assert.match(document.querySelector('[aria-label^="Service access for "]').textContent,
    /Service origin · https:\/\/calendar\.example/);
  await click("Review sign-in");
  assert.match(document.querySelector('[aria-label="Host review"]').textContent,
    /Service origin · https:\/\/calendar\.example/);
  assert.ok(button("Sign in"));
  assert.deepEqual(calls, [{ action: "controls" }, { ...inputCommand, operation: "login" }]);
});

test("checking saved inputs requires an explicit review and submits only the host ID on confirmation", async t => {
  let row = signedIn;
  const { calls, click, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [{ ...read, identity: "other" }, row] };
    if (command.action === "review") return inputOffer(row);
    if (command.action === "cancel") return { message: "Cancelled." };
    row = { ...accountRead, account_phase: "reauth_required" };
    return { message: "Checked the current tool list." };
  });
  assert.deepEqual(calls, [{ action: "controls" }]);
  assert.match(text(), /Local account · Signed in/);
  await click("Review service input check");
  assert.deepEqual(calls.at(-1), inputCommand);
  const panel = document.querySelector('[aria-label="Host review"]');
  assert.match(panel.textContent, /list tools on events with your signed-in account/);
  assert.match(panel.textContent, /won’t run the operation or grant access/);
  assert.match(panel.textContent, /does not guarantee the tool will be available later/);
  assert.match(panel.textContent, /"day": 1/);
  await click("Cancel");
  assert.deepEqual(calls.slice(-2), [{ action: "cancel", review_id: review.review_id }, { action: "controls" }]);
  assert.ok(!calls.some(command => command.action === "confirm"));
  await click("Review service input check");
  await click("Check service inputs");
  assert.deepEqual(calls.slice(-3), [inputCommand, { action: "confirm", review_id: review.review_id }, { action: "controls" }]);
  assert.match(text(), /Checked the current tool list/);
  assert.match(text(), /Local account · Sign in again/);
  assert.ok(!button("Review service input check") && button("Review sign-in"));
});

test("an input check requires a matching, authorized single-tool offer in controls and review", () => {
  const check = (selected, offered) => checkedReview(inputOffer(offered), inputCommand, { ...controls, reads: [selected] });
  const older = { ...accountRead, account_phase: "authorized" };
  const noArguments = { ...signedIn };
  delete noArguments.public_arguments;
  for (const row of [signedIn, noArguments, { ...signedIn, complete: false, gated: false },
    { ...signedIn, slack_prompt: true, can_reload_slack: true }]) {
    assert.ok(check(row, row));
    const command = { ...inputCommand, operation: "logout" };
    const offer = { ...review, details: { ...review.details, operation: "logout", read: row } };
    assert.ok(checkedReview(offer, command, { ...controls, reads: [row] }));
  }
  assert.throws(() => check(signedIn, noArguments));
  for (const row of [accountRead, older]) {
    assert.ok(checkedControls({ ...controls, reads: [row] }));
    assert.ok(accessOperations(row).includes("account") && !accessOperations(row).includes("verify_inputs"));
    assert.throws(() => check(row, signedIn));
    assert.throws(() => check(signedIn, row));
  }
  for (const patch of [{ can_verify_inputs: false }, { can_verify_inputs: "true" }, { can_verify_inputs: 1 },
    { account_phase: "authorization_required" }, { account_phase: undefined }, { account_phase: ["authorized"] },
    { server: null }, { public_read: {} }, { target: read.target }, { target: { ...signedIn.target, server: "other" } },
    { target: { ...signedIn.target, tools: ["calendar", "other"] } }, { public_arguments: null },
    { public_arguments: { day: [] } }, { token: "unexpected" }, { running_build: "yes" }]) {
    const invalid = { ...signedIn, ...patch };
    assert.ok(!accessOperations(invalid).includes("verify_inputs"));
    assert.throws(() => checkedControls({ ...controls, reads: [invalid] }));
    assert.throws(() => check(invalid, invalid));
  }
  for (const patch of [{ operation: "other" }, { identity: "other" }, { resource: "other" },
    { public_arguments: { day: "1" } }, { purpose: "other" }, { can_reload_slack: true }])
    assert.throws(() => check(signedIn, { ...signedIn, ...patch }));
  assert.throws(() => checkedReview(inputOffer(signedIn), { ...inputCommand, grant_window: "1h" },
    { ...windowControls, reads: [signedIn] }));
});

test("setup and login lead the grant choices while grants remain available before sign-in", async t => {
  let row = { ...accountRead, gated: true, complete: true, account_phase: "authorization_required" };
  const { click, button, text, document } = await mount(t, command => command.action === "controls"
    ? { ...windowControls, reads: [row] } : { ...review, details: { ...review.details, read: row } });
  const first = () => document.querySelector('[aria-label="Service access"] li button').textContent;
  assert.match(text(), /Local account · Sign-in required/);
  assert.match(text(), /grant starts on approval, even if sign-in is still pending/);
  assert.equal(first(), "Review sign-in");
  assert.ok(!button("Review 1-hour grant").disabled && !button("Review service input check"));
  row = { ...row, slack_prompt: true, can_set_slack: true };
  await click("Refresh");
  assert.equal(first(), "Review Slack secret setup");
  assert.ok(!button("Review sign-in"));
  await click("Review 10-minute grant");
  assert.match(document.querySelector('[aria-label="Host review"]').textContent, /starts on approval and lasts 10 minutes/);
  assert.ok(!button("Grant access").disabled);
});

test("a refused login stays conclusive when refreshing the account fails", async t => {
  const signedOut = { ...accountRead, account_phase: "authorization_required" };
  let received = false;
  const { click, button, calls, text } = await mount(t, command => {
    if (received) throw new Error("Connection ended.");
    if (command.action === "controls") return { ...controls, reads: [signedOut] };
    if (command.action === "review") return { ...review,
      details: { ...review.details, operation: "login", read: signedOut } };
    received = true;
    return { message: "Sign-in refused. The account did not match the saved setup." };
  });
  await click("Review sign-in");
  await click("Sign in");
  assert.match(text(), /Sign-in refused.*account status could not be refreshed.*Choose Refresh/);
  assert.doesNotMatch(text(), /may have finished/);
  assert.ok(!button("Sign in") && !button("Review sign-in"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "review", "confirm", "controls"]);
});

test("a changed account or lost sign-in receipt calls for a refresh without retrying", async t => {
  let row = signedIn;
  const signedOut = { ...accountRead, account_phase: "authorization_required" };
  const { click, button, calls, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [row] };
    if (command.action === "review") return { ...review,
      details: { ...review.details, operation: command.operation, read: signedOut } };
    throw new Error("Connection ended.");
  });
  await click("Review service input check");
  assert.ok(!button("Check service inputs") && !button("Review service input check"));
  assert.match(text(), /Nothing was confirmed.*Refresh to check the current account/);
  row = signedOut;
  await click("Refresh");
  await click("Review sign-in");
  await click("Sign in");
  assert.match(text(), /Sign-in may have finished.*Refresh to check the account/);
  assert.ok(!button("Sign in") && !button("Review sign-in"));
  row = signedIn;
  await click("Refresh");
  assert.ok(button("Review service input check"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "review", "controls", "review", "confirm", "controls"]);
});

test("account reviews use the latest host phase and skip redundant changes even when grants are unavailable", async t => {
  let phase;
  const { click, calls, button, document } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [accountRead] };
    if (command.action === "review") return { ...review, review_id: command.operation,
      details: { ...review.details, operation: command.operation, read: { ...accountRead, account_phase: phase } } };
    return { message: "Checked." };
  });
  const panel = () => document.querySelector('[aria-label="Host review"]');
  for (const [operation, label, current, status] of [
    ["login", "Review sign-in", "authorized", "Already signed in"],
    ["logout", "Review sign-out", "authorization_required", "Already signed out"],
  ]) {
    phase = current;
    await click(label);
    assert.equal(panel().querySelector("h4").textContent, status);
    assert.equal(panel().querySelectorAll("button").length, 1);
    await click("Back to controls");
    assert.deepEqual(calls.slice(-2), [{ action: "cancel", review_id: operation }, { action: "controls" }]);
  }
  phase = "reauth_required";
  await click("Review sign-in");
  assert.match(panel().querySelector("p").textContent, /Sign in again/);
  await click("Cancel");
  assert.ok(!calls.some(command => command.action === "confirm"));
  await click("Review sign-in");
  await click("Sign in again");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: "login" }, { action: "controls" }]);
  assert.ok(!button("Review 10-minute grant"));
});

test("account decisions require a known phase and one matching account-backed read", async t => {
  const offer = (operation, change) => ({ ...review, details: { ...review.details, operation,
    read: { ...accountRead, account_phase: "reauth_required", ...change } } });
  const snapshot = { ...controls, reads: [accountRead] };
  for (const operation of ["account", "login", "logout"]) {
    const command = { action: "review", operation, identity: read.identity, tool: read.tool };
    for (const change of [{ account_phase: undefined }, { account_phase: "unknown" }, { account_phase: "toString" },
      { account_phase: ["authorized"] }, { server: "other" }, { resource: "tomorrow" }, { purpose: "other" },
      { operation: "other" }, { public_arguments: { day: 2 } }, { target: read.target }])
      assert.throws(() => checkedReview(offer(operation, change), command, snapshot), /Nothing was confirmed/);
    for (const reads of [[], [accountRead, accountRead], [read]])
      assert.throws(() => checkedReview(offer(operation, reads[0]), command, { ...controls, reads }), /Nothing was confirmed/);
  }
  const { click, button, calls, text } = await mount(t, command => command.action === "controls"
    ? snapshot : offer(command.operation, { server: "other" }));
  await click("Review sign-in");
  assert.match(text(), /Nothing was confirmed/);
  assert.ok(!button("Sign in again") && !button("Sign in"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "review"]);
});

const multiple = { ...read, server: "events", active: [grant, secondGrant] };
const revoke = { action: "review", operation: "revoke", identity: read.identity, tool: read.tool, grant_id: secondGrant.grant_id };
const revocation = { review_id: "review-second", summary: "Revoke this direct grant.",
  details: { ...review.details, operation: "revoke", grant_id: secondGrant.grant_id, read: multiple } };

test("revocation binds the complete set of direct grant IDs and deadlines to the original read", () => {
  const snapshot = { ...controls, reads: [multiple] };
  const check = (changes, command = revoke, original = snapshot) =>
    checkedReview({ ...revocation, details: { ...revocation.details, ...changes } }, command, original);
  assert.ok(check({ read: { ...multiple, active: [secondGrant, grant] } }));
  assert.throws(() => checkedControls({ ...controls, reads: [multiple, { ...read, identity: "other", active: [grant] }] }),
    /incomplete/);
  for (const active of [[grant, grant], [grant, { ...grant, expires_at_ms: secondGrant.expires_at_ms }],
    ...["", "invalid", null, grant.grant_id.toUpperCase(), " " + grant.grant_id, grant.grant_id.replace("-4", "-7")]
      .map(grant_id => [{ ...grant, grant_id }]),
    ...[undefined, null, -1, 1.5, "1000", Number.MAX_SAFE_INTEGER].map(expires_at_ms => [{ ...grant, expires_at_ms }]),
  ]) {
    assert.throws(() => checkedControls({ ...controls, reads: [{ ...read, active }] }), /incomplete/);
    assert.deepEqual(accessOperations({ ...read, active }), []);
    assert.throws(() => check({ read: { ...multiple, active } }), /Nothing was confirmed/);
  }
  for (const changed of [{ identity: "other" }, { tool: "other" }, { target: { kind: "other" } },
    { operation: "other" }, { server: "other" }, { complete: false }, { active: [secondGrant] },
    { active: [grant, { ...secondGrant, expires_at_ms: grant.expires_at_ms }] },
    { active: [{ ...grant, expires_at_ms: secondGrant.expires_at_ms }, secondGrant] },
    { active: [{ ...grant, grant_id: grant.grant_id.replace("ab", "ef") }, secondGrant] }])
    assert.throws(() => check({ read: { ...multiple, ...changed } }), /Nothing was confirmed/);
  for (const grant_id of [undefined, grant.grant_id]) {
    assert.throws(() => check({ grant_id }), /Nothing was confirmed/);
    assert.throws(() => check({}, { ...revoke, grant_id }), /Nothing was confirmed/);
  }
  for (const reads of [[], [multiple, multiple], [{ ...multiple, complete: false }]])
    assert.throws(() => check({}, revoke, { ...controls, reads }), /Nothing was confirmed/);
});

test("choosing one of two grants reviews only that ID and refreshes the remaining access after confirmation", async t => {
  let current = multiple;
  const { calls, click, document, button } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [current] };
    if (command.action === "review") return revocation;
    if (command.action === "confirm") current = { ...multiple, active: [grant] };
    return { message: "Decision recorded." };
  });
  const buttons = () => [...document.querySelectorAll('[aria-label="Service access"] button')]
    .filter(node => node.textContent === "Review revocation");
  assert.equal(buttons().length, 2);
  assert.ok(!button("Review member rebuild") && !button("Grant access"));
  for (const [index, item] of multiple.active.entries()) {
    const node = buttons()[index];
    assert.ok(node.getAttribute("aria-label").includes(item.grant_id));
    assert.ok(node.parentElement.textContent.includes(item.grant_id));
    assert.equal(node.parentElement.querySelector("time").textContent, new Date(item.expires_at_ms).toISOString());
  }
  await act(async () => buttons()[1].click());
  assert.deepEqual(calls, [{ action: "controls" }, revoke]);
  const panel = document.querySelector('[aria-label="Host review"]');
  assert.equal(panel.querySelector("time").dateTime, new Date(secondGrant.expires_at_ms).toISOString());
  assert.ok(panel.querySelector("time").parentElement.textContent.includes(secondGrant.grant_id));
  assert.match(panel.textContent, /Other grants may still allow this read/);
  assert.ok(button("Revoke access").getAttribute("aria-label").includes(secondGrant.grant_id));
  await click("Cancel");
  assert.deepEqual(calls.slice(2), [{ action: "cancel", review_id: revocation.review_id }, { action: "controls" }]);
  assert.equal(buttons().length, 2);
  await act(async () => buttons()[1].click());
  await click("Revoke access");
  assert.deepEqual(calls.slice(4), [revoke, { action: "confirm", review_id: revocation.review_id }, { action: "controls" }]);
  assert.equal(buttons().length, 1);
  assert.ok(buttons()[0].getAttribute("aria-label").includes(grant.grant_id));
  assert.ok(button("Review member rebuild"));
});

test("incomplete lists and mismatched host selections never offer a revocation decision", async t => {
  let complete = false;
  const { calls, click, button, text } = await mount(t, command => command.action === "controls"
    ? { ...controls, reads: [{ ...multiple, gated: false, complete }] } : revocation);
  assert.ok(!button("Review revocation") && !button("Review member rebuild"));
  assert.ok(button("Review sign-in"));
  complete = true;
  await click("Refresh");
  await click("Review revocation");
  assert.equal(calls.at(-1).grant_id, grant.grant_id);
  assert.ok(!button("Revoke access"));
  assert.match(text(), /Nothing was confirmed.*Refresh/);
  assert.ok(!button("Review revocation") && !button("Review sign-in"));
  assert.ok(calls.every(command => command.action !== "confirm"));
});

test("a failed revocation review retires stale access actions and keeps schedule drafts until refresh", async t => {
  let snapshot = multiple;
  const { click, calls, button, edit, document } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [snapshot] };
    throw new Error("The selected grant expired.");
  });
  await edit('input[type="time"]', "09:15");
  await click("Review revocation");
  assert.match(document.querySelector('[role="alert"]').textContent, /expired.*Refresh/);
  assert.ok(!button("Review revocation") && !button("Revoke access") && !button("Review sign-in"));
  assert.ok(!button("Review daily schedule").disabled && !button("Review one-time run").disabled);
  assert.equal(document.querySelector('input[type="time"]').value, "09:15");
  assert.deepEqual(calls.map(row => row.action), ["controls", "review"]);
  snapshot = { ...multiple, active: [secondGrant] };
  await click("Refresh");
  assert.deepEqual(calls.map(row => row.action), ["controls", "review", "controls"]);
  assert.ok(button("Review revocation").getAttribute("aria-label").includes(secondGrant.grant_id));
  assert.ok(!document.body.textContent.includes(grant.grant_id));
  assert.ok(button("Review sign-in") && button("Review member rebuild"));
  assert.equal(document.querySelector('input[type="time"]').value, "09:15");
});

test("cancelling a schedule keeps inputs editable without submitting any confirmation", async t => {
  const { click, calls, edit } = await mount(t, command => {
    if (command.action === "controls") return controls;
    if (command.action === "cancel") return { message: "Cancelled." };
    return dailyOffer(command);
  });
  await edit('input[type="time"]', "11:00");
  await edit(dailyFormat, "json");
  await edit('[aria-label="Daily schedules"] textarea', '{"region":"EU"}');
  await click("Review daily schedule");
  await click("Cancel");
  await edit('input[type="time"]', "11:15");
  await click("Review daily schedule");
  assert.deepEqual(calls.at(-1), { ...calls[1], time: "11:15" });
  assert.ok(calls.every(command => command.action !== "confirm"));
});

test("a changed selection in the host response never exposes a confirmation", async t => {
  const { click, calls, button, text } = await mount(t, command => command.action === "controls" ? controls :
    { ...review, details: { ...review.details, read: { ...read, identity: "different:main" } } });
  await click("Review 10-minute grant");
  assert.match(text(), /Nothing was confirmed/);
  assert.ok(!button("Grant access"));
  assert.deepEqual(calls.map(call => call.action), ["controls", "review"]);
});

const html = '<!doctype html><html><script>alert("build")</script><b>☀</b></html>';
const feedback = '<a href="https://example.com">This needs more testing.</a>';
const scope = { member: read.identity, resource: "daily", purpose: "briefing" };
const selection = { ...scope, run_id: "9054f089-a234-4bf2-8ca7-5a188b6ffb90", step: "collect" };
const build = { ...selection, flow: "briefing", completed_at: "2027-01-01T09:15:00Z",
  content_sha256: createHash("sha256").update(html).digest("hex") };
const buildControls = { ...controls, builds: [build], publications: [scope], builds_complete: true };
const offer = { review_id: "held", summary: "Review this private build.", details: {
  operation: "build.publish", review_id: "held", request: scope, team_sha256: teamSha256,
  deployment: "b".repeat(64), content_sha256: build.content_sha256, html, local_file: "/private/build.html",
  workflow: { flow_id: build.flow, step: build.step, run_id: build.run_id, record_sha256: "c".repeat(64),
    definition_sha256: controls.workflows.briefing.definition_digest,
    responses: [{ member: "editor:main", step: "edit", output: feedback }] },
} };

test("the build review binds the selection, producer, independent responses, team and exact HTML", async () => {
  const check = details => checkedBuildReview({ ...offer, details }, build, buildControls, teamSha256);
  const { details } = offer;
  assert.deepEqual(await check(details), offer);
  for (const change of [
    { operation: "other" }, { request: { ...scope, resource: "other" } }, { review_id: "other" }, { grant_window: "8h" },
    { html: html + " " }, { content_sha256: "a".repeat(64) }, { team_sha256: "c".repeat(64) },
  ]) await assert.rejects(check({ ...details, ...change }), /does not match/);
  for (const change of [
    { run_id: "other" }, { step: "edit" }, { flow_id: "other" }, { definition_sha256: "changed" },
    { responses: [] }, { responses: [{ member: read.identity, step: "edit", output: "ok" }] },
  ]) await assert.rejects(check({ ...details, workflow: { ...details.workflow, ...change } }), /does not match/);
});

const revisionControls = { ...buildControls, revise_build: true };
const revisionFeedback = '  Change the title to "Saturday".\n' + feedback + " ☀  ";
const revisionSource = { ...selection, content_sha256: build.content_sha256, feedback: revisionFeedback };
const revisionRequest = { action: "revise_build", flow: build.flow, ...revisionSource };
const revisionField = '[aria-label="Private builds"] textarea[aria-label="Revision feedback"]';
function revisionOffer(source = {}, details = {}) {
  return { review_id: "revision-id", summary: "Run this workflow once with the private HTML and your feedback.",
    details: { operation: "revise_build", deployment: offer.details.deployment, flow: build.flow,
      ...controls.workflows.briefing, record_sha256: offer.details.workflow.record_sha256,
      effective_params_json: JSON.stringify({ private_revision: { ...revisionSource, source_html: html, ...source } }),
      ...details } };
}

test("a private revision binds the exact saved HTML, listed source, feedback and workflow recipients", async () => {
  const check = (value, snapshot = revisionControls) => checkedRevisionReview(value, revisionRequest, snapshot);
  const valid = revisionOffer();
  assert.deepEqual(await check(valid), valid);
  const missingDigest = revisionOffer();
  delete missingDigest.details.record_sha256;
  await assert.rejects(check(missingDigest));
  for (const record_sha256 of [null, "a".repeat(63), "B".repeat(64), "g".repeat(64), "0".repeat(65)]) {
    await assert.rejects(check(revisionOffer({}, { record_sha256 })));
  }
  for (const change of [
    { source_html: html + "\n" }, { content_sha256: "0".repeat(64) }, { feedback: revisionFeedback.trim() },
    { run_id: "9054f089-a234-4bf2-8ca7-5a188b6ffb91" }, { step: "edit" }, { member: "editor:main" },
    { resource: "weekly" }, { purpose: "archive" }, { extra: true },
  ]) await assert.rejects(check(revisionOffer(change)));
  const [first, second] = valid.details.steps;
  const raw = valid.details.effective_params_json;
  for (const change of [
    { operation: "run_once" }, { flow: "other" }, { definition_digest: "other" }, { all_steps_receive_parameters: false },
    { steps: [first, { ...second, member: "other" }] }, { steps: [first, { ...second, receives_outputs_from: [] }] },
    { slack_page: { member: "other", limit: 2 } }, { params_json: raw },
    { effective_params_json: "{" }, { effective_params_json: '{"extra":true,' + raw.slice(1) },
    { effective_params_json: raw.replace('"feedback":', '"feedback":"different","feedback":') },
  ]) await assert.rejects(check(revisionOffer({}, change)));
  for (const snapshot of [buildControls, { ...revisionControls, builds: [] },
    { ...revisionControls, builds: [{ ...build, content_sha256: "0".repeat(64) }] }]) {
    await assert.rejects(check(valid, snapshot));
  }
});

test("only listed builds with explicit revision support offer feedback and enforce the UTF-8 limit", async t => {
  let snapshot = buildControls;
  const { calls, click, edit, button } = await mount(t, () => snapshot);
  assert.ok(!button("Revise build"));
  for (snapshot of [{ ...buildControls, revise_build: "true" }, { ...revisionControls, builds: [] }]) {
    await click("Refresh");
    await edit('[aria-label="Private builds"] input', build.run_id);
    assert.ok(button("Review private save") && !button("Revise build"));
  }
  snapshot = revisionControls;
  await click("Refresh");
  await click("Revise build");
  const limit = "☀".repeat(1365) + "!";
  for (const value of ["", "  \n ", limit + "!"]) {
    await edit(revisionField, value);
    assert.ok(button("Review revision").disabled);
  }
  await edit(revisionField, limit);
  assert.equal(button("Review revision").disabled, false);
  await click("Discard feedback");
  assert.ok(!button("Review revision"));
  assert.ok(calls.every(command => command.action === "controls"));
});

test("saving privately preserves unsent feedback only for the same listed build and deployment", async t => {
  let snapshot = revisionControls;
  const { calls, click, edit, button, document, render } = await mount(t, command => {
    if (command.action === "controls") return structuredClone(snapshot);
    if (command.action === "publish") return offer;
    return { message: "Delivered locally." };
  });
  async function save(next) {
    const start = calls.length;
    await click("Revise build");
    await edit(revisionField, revisionFeedback);
    await click("Review private save");
    snapshot = next;
    await click("Save privately");
    assert.deepEqual(calls.slice(start), [{ action: "publish", ...selection },
      { action: "confirm", review_id: "held" }, { action: "controls" }]);
  }
  await save(revisionControls);
  assert.equal(document.querySelector(revisionField).value, revisionFeedback);
  const row = document.querySelector(revisionField).closest("li");
  assert.doesNotMatch(row.textContent, /Save this build privately first/);
  assert.match(row.textContent, /If you already saved this build, choose Check delivery/);
  assert.equal(button("Review revision").disabled, false);
  await render("other-deployment");
  assert.ok(button("Revise build") && !document.querySelector(revisionField));

  for (const patch of [
    { builds: [] },
    { builds: [{ ...build, content_sha256: "e".repeat(64) }] },
    { builds: [{ ...build, completed_at: "2027-01-01T09:16:00Z" }] },
    { builds: [{ ...build, run_id: "9054f089-a234-4bf2-8ca7-5a188b6ffb91" }] },
    { builds: [{ ...build, purpose: "archive" }], publications: [{ ...scope, purpose: "archive" }] },
    { workflows: { briefing: { ...controls.workflows.briefing, definition_digest: "e".repeat(64) } } },
  ]) {
    await save({ ...revisionControls, ...patch });
    assert.ok(!document.querySelector(revisionField));
    snapshot = revisionControls;
    await click("Refresh");
    assert.ok(button("Revise build") && !document.querySelector(revisionField));
  }
});

test("a private revision displays inert source and feedback and starts once only after confirmation", async t => {
  const { calls, click, edit, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return revisionControls;
    if (command.action === "revise_build") return revisionOffer({}, { slack_page: { member: read.identity, limit: 17 } });
    return { message: "Revision started." };
  });
  await edit(onceForm + " textarea", "Independent draft");
  await click("Revise build");
  await edit(revisionField, revisionFeedback);
  await click("Review revision");
  assert.deepEqual(calls, [{ action: "controls" }, revisionRequest]);
  const panel = document.querySelector('[aria-label="Host review"]');
  const blocks = [...panel.querySelectorAll("pre")].map(node => node.textContent);
  assert.ok(blocks.includes(html) && blocks.includes(revisionFeedback));
  assert.ok(!panel.querySelector("script,iframe,a,b"));
  assert.ok(panel.textContent.includes(build.run_id) && panel.textContent.includes(build.content_sha256));
  assert.ok([...panel.querySelectorAll("code")].some(node => node.textContent === offer.details.workflow.record_sha256));
  assert.match(panel.textContent, /private_revision.*ignore the source or require fresh data/s);
  assert.match(panel.textContent, /Every step receives the complete private HTML source and your feedback/);
  assert.match(panel.textContent, /collect · analyst:main.*edit · editor:main · Receives collect/s);
  assert.match(panel.textContent, /17 recent messages/);
  assert.ok(!button("Save privately"));
  const confirm = button("Run revision once");
  await act(async () => { confirm.click(); confirm.click(); });
  assert.deepEqual(calls.slice(2), [{ action: "confirm", review_id: "revision-id" }, { action: "controls" }]);
  assert.match(text(), /Revision started/);
  assert.equal(document.querySelector(onceForm + " textarea").value, "Independent draft");
  assert.ok(!button("Run revision once") && !text().includes(html));
});

test("an altered revision cannot be confirmed and cancellation sends only the reviewed ID", async t => {
  let response;
  const { calls, click, edit, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return revisionControls;
    if (command.action === "cancel") return { message: "Cancelled." };
    return response;
  });
  await click("Revise build");
  await edit(revisionField, revisionFeedback);
  for (response of [revisionOffer({ source_html: html + "private-canary" }),
    revisionOffer({ feedback: "private-canary" }), { error: "private-canary" }]) {
    await click("Review revision");
    assert.match(text(), /Nothing was confirmed/);
    assert.doesNotMatch(text(), /private-canary/);
    assert.ok(!button("Run revision once"));
    assert.equal(document.querySelector(revisionField).value, revisionFeedback);
  }
  response = revisionOffer();
  await click("Review revision");
  await click("Cancel");
  assert.deepEqual(calls.slice(1), [revisionRequest, revisionRequest, revisionRequest, revisionRequest,
    { action: "cancel", review_id: "revision-id" }, { action: "controls" }]);
  assert.equal(document.querySelector(revisionField).value, revisionFeedback);
});

test("an uncertain revision consumes its review and refresh never starts another run", async t => {
  const { calls, click, edit, button, text } = await mount(t, command => {
    if (command.action === "controls") return revisionControls;
    if (command.action === "revise_build") return revisionOffer();
    throw new Error("private-canary");
  });
  await click("Revise build");
  await edit(revisionField, revisionFeedback);
  await click("Review revision");
  await click("Run revision once");
  assert.match(text(), /Refresh and check Recent workflow runs for briefing.*do not start another run/);
  assert.doesNotMatch(text(), /private-canary/);
  assert.ok(!button("Run revision once") && !button("Revise build"));
  await click("Refresh");
  assert.ok(button("Revise build") && !button("Run revision once"));
  assert.deepEqual(calls, [{ action: "controls" }, revisionRequest,
    { action: "confirm", review_id: "revision-id" }, { action: "controls" }]);
});

test("delivery checks do not approve a build and private save only sends a reviewed ID", async t => {
  const { calls, click, document, text } = await mount(t, command => {
    if (command.action === "controls") return buildControls;
    if (command.action === "delivery") return { message: "Local build absent." };
    if (command.action === "publish") return offer;
    return { message: "Delivered locally." };
  });
  await click("Check delivery");
  assert.deepEqual(calls.slice(1), [{ action: "delivery", ...selection }]);
  assert.match(text(), /Local build absent/);
  await click("Review private save");
  assert.deepEqual(calls.slice(2), [{ action: "publish", ...selection }]);
  assert.ok(text().includes(html) && text().includes(feedback) && text().includes(offer.details.local_file));
  assert.ok(!document.querySelector("script,iframe,a,b"));
  await click("Save privately");
  assert.deepEqual(calls.slice(3), [{ action: "confirm", review_id: "held" }, { action: "controls" }]);
  assert.match(text(), /Delivered locally/);
  assert.ok(!text().includes(html));
});

test("an older build can be checked by run ID and rejected without a write", async t => {
  const { calls, click, edit, text } = await mount(t, command => {
    if (command.action === "controls") return { ...buildControls, builds: [], builds_complete: false };
    if (command.action === "publish") return offer;
    return { message: "Rejected. No file delivered." };
  });
  assert.match(text(), /Some builds could not be listed/);
  await edit('[aria-label="Private builds"] input', selection.run_id);
  await click("Review private save");
  await click("Reject build");
  assert.deepEqual(calls.slice(1), [{ action: "publish", ...selection },
    { action: "cancel", review_id: "held" }, { action: "controls" }]);
  assert.match(text(), /No file delivered/);
});

test("uncertain private save points to a read-only delivery check and never resubmits", async t => {
  const { calls, click, text, button } = await mount(t, command => {
    if (command.action === "controls") return buildControls;
    if (command.action === "publish") return offer;
    if (command.action === "delivery") return { message: "Local file unverified." };
    throw new Error("Decision reply lost.");
  });
  await click("Review private save");
  await click("Save privately");
  assert.match(text(), /Decision reply lost.*Check delivery/);
  assert.ok(text().includes(selection.run_id) && !button("Save privately"));
  await click("Refresh");
  await click("Check delivery");
  assert.deepEqual(calls.map(row => row.action), ["controls", "publish", "confirm", "controls", "delivery"]);
  assert.match(text(), /Local file unverified/);
});

const run = {
  run_id: selection.run_id, flow: "briefing", status: "completed",
  created_at: "2027-01-01T09:00:00Z", completed_at: build.completed_at,
  steps: controls.workflows.briefing.steps.map(({ member, step }) => ({ member, step, status: "completed" })),
};
const runs = { ...controls, runs: [run], runs_complete: true };
const outputs = run.steps.map(({ step, member }, i) => ({ step, member, text: [html, feedback][i] }));
const results = { run_id: run.run_id, flow: run.flow, outputs };

const missing = { identity: read.identity, operation: "documents.read", resource: "minutes", purpose: "check-dates" };
const hint = { ...missing, public_search: "Calendar <b>MCP</b>" };
const withHint = missing_read => ({ ...results, outputs: [{ ...outputs[0], missing_read }, outputs[1]] });
const withProposal = (proposed_read, extra) => ({ ...results,
  outputs: [{ ...outputs[0], proposed_read, ...extra }, outputs[1]] });

const accessRequest = { identity: read.identity, tool: read.tool };
const withAccess = (access_request, extra) => ({ ...results,
  outputs: [{ ...outputs[0], access_request, ...extra }, outputs[1]] });

test("a service access suggestion requires exactly one configured tool for the verified step member", () => {
  const other = { ...read, identity: outputs[1].member };
  const request = withAccess(accessRequest);
  for (const missing_reads of [undefined, [], null, [missing]]) {
    const snapshot = checkedControls({ ...runs, reads: [other, read], missing_reads });
    assert.deepEqual(checkedRunResults(request, run, snapshot).outputs, request.outputs);
  }
  for (const reads of [null, [], [other], [{ ...read, tool: "other" }], [{ ...read, active: null }],
    [read, { ...read, resource: "other" }]]) {
    assert.deepEqual(checkedRunResults(request, run, { ...runs, reads }).outputs, outputs);
  }
  assert.deepEqual(checkedRunResults(request, run).outputs, outputs);
  const snapshot = checkedControls({ ...runs, reads: [other, read], missing_reads: [missing] });
  for (const invalid of [null, [], {}, read.tool, { identity: read.identity }, { tool: read.tool },
    { ...accessRequest, identity: other.identity }, { ...accessRequest, tool: [read.tool] },
    { ...accessRequest, tool: "Calendar" }, { ...accessRequest, grant: true }, { ...accessRequest, public_search: "docs" }]) {
    assert.deepEqual(checkedRunResults(withAccess(invalid), run, snapshot).outputs, outputs);
  }
  for (const tool of ["bad tool", "bad/tool", "x".repeat(65)]) {
    const reply = withAccess({ ...accessRequest, tool });
    assert.deepEqual(checkedRunResults(reply, run, { ...runs, reads: [{ ...read, tool }] }).outputs, outputs);
  }
  assert.equal(checkedRunResults(withAccess(accessRequest, { text: "  " }), run, snapshot).outputs[0].access_request, undefined);
  assert.throws(() => checkedRunResults(withAccess(accessRequest, { member: other.identity }), run, snapshot), /matching results/);
});

test("conflicting access and setup hints leave only the original workflow output", () => {
  const snapshot = checkedControls({ ...runs, missing_reads: [missing] });
  const proposal = { ...hint, resource: "other" };
  for (const conflict of [{ missing_read: hint }, { proposed_read: proposal }, { missing_read: null }, { proposed_read: null }]) {
    for (const access of [accessRequest, null]) {
      assert.deepEqual(checkedRunResults(withAccess(access, conflict), run, snapshot).outputs, outputs);
    }
  }
});

test("Show service access focuses only the matching row without deciding access or stopping the colony", async t => {
  const otherMember = { ...read, identity: outputs[1].member };
  const otherTool = { ...read, tool: "other", resource: "tomorrow" };
  let snapshot = { ...runs, reads: [otherMember, otherTool, { ...read, active: [grant] }], missing_reads: [] };
  const { calls, click, document, button, render, text } = await mount(t, command =>
    command.action === "controls" ? snapshot : withAccess(accessRequest), false, () => assert.fail("Unexpected stop review"));
  const show = "Show service access";
  const suggestion = () => document.querySelector('[aria-label="Suggested service access"]');
  const rows = () => document.querySelectorAll('[aria-label="Service access"] > ul > li');
  await click("View results");
  assert.match(suggestion().textContent, /Untrusted member suggestion.*Configured read/s);
  for (const field of [read.identity, read.tool, read.operation, read.resource, read.purpose])
    assert.ok(suggestion().textContent.includes(field));
  assert.match(suggestion().textContent, /does not establish current access.*Showing access makes no changes/s);
  assert.doesNotMatch(suggestion().textContent, /active direct grant|access granted|access denied|review stop/i);
  assert.equal(suggestion().querySelectorAll("button").length, 1);
  assert.ok(suggestion().contains(button(show)));
  assert.equal(text().split("Missing a service?").length - 1, 1);
  assert.match(button("Review stop for new read").closest("details").textContent, /editor:main/);
  await render("one", true);
  assert.ok(button(show).disabled);
  await render("one");
  await click(show);
  assert.equal(document.activeElement === rows()[2], true);
  assert.ok(document.activeElement.textContent.includes(grant.grant_id));
  assert.ok(button("Hide results") && !document.querySelector('[aria-label="Host review"]'));
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id }]);

  snapshot = { ...runs, reads: [read, otherTool] };
  await click("Refresh");
  assert.ok(!suggestion());
  await click("View results");
  await click(show);
  assert.equal(document.activeElement === rows()[0], true);
  assert.match(document.activeElement.textContent, /No active direct grant/);
  snapshot = { ...runs, reads: [otherMember, otherTool] };
  await click("Refresh");
  await click("View results");
  assert.ok(!button(show) && !suggestion() && text().includes(html));
  assert.deepEqual(calls.map(row => row.action), ["controls", "run_results", "controls", "run_results", "controls", "run_results"]);
});

test("configured access remains reachable without service setup or a missing-read inventory", async t => {
  const { calls, click, document } = await mount(t, command =>
    command.action === "controls" ? runs : withAccess(accessRequest));
  await click("View results");
  await click("Show service access");
  assert.equal(document.activeElement === document.querySelector('[aria-label="Service access"] li'), true);
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id }]);
});

test("wire proposals and local handoffs share the new read grammar but only a handoff has a marker", () => {
  const snapshot = checkedControls({ ...runs, missing_reads: [] });
  for (const scope of [missing, hint, { ...missing, operation: "x".repeat(187) + ".read",
    resource: "a".repeat(80), purpose: "b".repeat(80), public_search: "ö".repeat(128) }]) {
    const local = { ...scope, proposal: true };
    assert.equal(validProposedRead(scope), false);
    assert.equal(validProposedRead(local), true);
    assert.deepEqual(checkedRunResults(withProposal(scope), run, snapshot).outputs, withProposal(scope).outputs);
    assert.deepEqual(checkedRunResults(withProposal(local), run, snapshot).outputs, outputs);
  }
  for (const change of [{ operation: "read" }, { operation: "x..read" }, { operation: "x.2read" },
    { operation: "x".repeat(188) + ".read" }, { operation: "files.write" }, { resource: "my/resource" }, { resource: "A" },
    { purpose: "1name" }, { purpose: "x".repeat(81) }, { identity: " " }, { tool: "read" },
    { public_search: "a\u202eb" }, { public_search: "ö".repeat(129) }, { public_search: null }]) {
    const invalid = { ...hint, ...change };
    assert.equal(validProposedRead({ ...invalid, proposal: true }), false);
    assert.deepEqual(checkedRunResults(withProposal(invalid), run, snapshot).outputs, outputs);
  }
  for (const invalid of [null, [], {}, { ...hint, proposal: false }, { ...hint, proposal: "true" }])
    assert.equal(validProposedRead(invalid), false);
});

test("conflicting, ambiguous and unverified proposals leave the step text intact", () => {
  const other = { ...missing, identity: outputs[1].member };
  const snapshot = checkedControls({ ...runs, missing_reads: [other] });
  assert.deepEqual(checkedRunResults(withProposal(hint), run, snapshot).outputs, withProposal(hint).outputs);
  for (const invalid of [null, [], [hint, hint], other, { ...hint, identity: "other" },
    { ...hint, operation: read.operation, resource: read.resource }]) {
    assert.deepEqual(checkedRunResults(withProposal(invalid), run, snapshot).outputs, outputs);
  }
  for (const missing_reads of [undefined, null, [missing], [{ ...missing, purpose: "another" }], [other, other]]) {
    assert.deepEqual(checkedRunResults(withProposal(hint), run, { ...runs, missing_reads }).outputs, outputs);
  }
  const existing = checkedControls({ ...runs, missing_reads: [missing] });
  const newRead = { ...hint, resource: "other" };
  for (const both of [withProposal(newRead, { missing_read: hint }), withProposal(null, { missing_read: hint }),
    withProposal(newRead, { missing_read: null })]) {
    assert.deepEqual(checkedRunResults(both, run, existing).outputs, outputs);
  }
  assert.equal(checkedRunResults(withProposal(hint, { text: "" }), run, snapshot).outputs[0].proposed_read, undefined);
});

test("a plain reply lets the operator revisit the step member’s existing reads without interpreting the text", async t => {
  const saved = { ...accountRead, origin: "https://calendar.example", account_phase: "authorization_required" };
  const unrelated = { ...read, identity: "other:main", tool: "elsewhere" };
  const duplicate = { ...read, tool: "duplicated" };
  let snapshot = { ...inputControls, reads: [unrelated, duplicate, saved, duplicate] };
  const prose = { ...results, outputs: [{ ...outputs[0], text: "Use elsewhere for other:main" }, outputs[1]] };
  const { click, document, button, calls, render } = await mount(t, command =>
    command.action === "controls" ? snapshot : prose);
  await click("View results");
  const show = "Show access for calendar";
  const panel = button(show).closest("details");
  assert.ok(!panel.open && !button("Show access for duplicated") && !button("Show access for elsewhere"));
  assert.match(panel.textContent, /Check this member’s services.*analyst:main.*https:\/\/calendar.example/s);
  assert.ok(!button("Review stop for new read"));
  await act(async () => panel.querySelector("summary").click());
  await render("one", true);
  assert.ok(button(show).disabled);
  await render("one");
  await click(show);
  assert.ok(document.activeElement.textContent.includes(saved.origin));
  assert.deepEqual(calls.map(row => row.action), ["controls", "run_results"]);
  await click("Hide results");
  assert.match(document.querySelector(onceForm).textContent, /After service access/);
  snapshot = { ...runs, reads: [unrelated] };
  await click("Refresh");
  await click("View results");
  assert.ok(!button(show) && !button("Show access for elsewhere"));
});

test("a planned read chosen from a plain step carries only that member’s scope and the host run reference", async t => {
  const selections = [];
  const unrelated = { ...missing, identity: "other:main", resource: "unrelated" };
  const second = { ...missing, purpose: "follow-up" };
  const snapshot = { ...inputControls, missing_reads: [unrelated, missing, second] };
  const { click, button, render, calls } = await mount(t, command =>
    command.action === "controls" ? snapshot : results, false, (...args) => selections.push(args));
  await click("View results");
  const panel = button("Review stop for new read").closest("details");
  await act(async () => panel.querySelector("summary").click());
  const choices = [...panel.querySelectorAll("button")].filter(row => row.textContent === "Review stop for setup");
  assert.equal(choices.length, 2);
  assert.doesNotMatch(panel.textContent, /unrelated/);
  assert.match(choices[1].closest("li").textContent, /documents.read on minutes.*follow-up/);
  await render("one", true);
  assert.ok(choices.every(row => row.disabled));
  await render("one");
  assert.deepEqual(selections, []);
  await act(async () => choices[1].click());
  assert.deepEqual(selections, [[second, runSource(run, snapshot)]]);
  assert.deepEqual(calls.map(row => row.action), ["controls", "run_results"]);
});

test("manual reads stay with the observed step and cannot duplicate a configured or planned read", async t => {
  const selections = [];
  let snapshot = { ...runs, missing_reads: [missing] };
  const { click, edit, document, button, render, calls } = await mount(t, command =>
    command.action === "controls" ? snapshot : results, false, scope => selections.push(scope));
  const action = "Review stop for new read";
  await click("View results");
  const draft = button(action).closest("details");
  assert.ok(!draft.open && !draft.querySelector("select"));
  assert.match(draft.textContent, /analyst:main.*host must check.*grant access separately/);
  await act(async () => draft.querySelector("summary").click());
  const field = placeholder => `details[open] input[placeholder="${placeholder}"]`;
  await edit(field("fact-check"), "other");
  await edit(field("documents.read"), read.operation);
  await edit(field("learn-docs"), read.resource);
  assert.ok(button(action).disabled && draft.textContent.includes("Check Service access"));
  await edit(field("documents.read"), missing.operation);
  await edit(field("learn-docs"), missing.resource);
  assert.ok(button(action).disabled && draft.textContent.includes("Optional reads awaiting setup"));
  await edit(field("learn-docs"), "bad name");
  assert.ok(button(action).disabled);
  await edit(field("learn-docs"), "report");
  await render("one", true);
  assert.ok(button(action).disabled);
  await render("one");
  await click(action);
  assert.deepEqual(selections, [{ manual: true, identity: outputs[0].member,
    operation: missing.operation, resource: "report", purpose: "other" }]);
  assert.deepEqual(calls.map(row => row.action), ["controls", "run_results"]);
  await click("Hide results");
  await click("View results");
  assert.ok(button(action).disabled);
  snapshot = { ...runs, missing_reads: [hint] };
  await click("Refresh");
  await click("View results");
  assert.ok(!button(action) && button("Copy result"));
});

test("a structured read occupies only its own step alongside the manual fallback", async t => {
  let reply = withHint(hint);
  const { click, button, text } = await mount(t, command =>
    command.action === "controls" ? { ...runs, missing_reads: [missing] } : reply, false, () => {});
  for (reply of [withHint(hint), withProposal({ ...hint, resource: "report" })]) {
    await click("View results");
    assert.ok(button(reply.outputs[0].missing_read ? "Review stop for suggested read" : "Review stop for proposed read"));
    assert.equal(text().split("Missing a service?").length - 1, 1);
    assert.match(button("Review stop for new read").closest("details").textContent, /editor:main/);
    await click("Hide results");
  }
});

test("a new read is an untrusted proposal with only an explicit stop review handoff", async t => {
  const selections = [];
  let snapshot = { ...runs, missing_reads: [] };
  const { calls, click, text, document, button, render } = await mount(t, command =>
    command.action === "controls" ? snapshot : withProposal(hint), false, scope => selections.push(scope));
  const action = "Review stop for proposed read";
  assert.ok(!text().includes(hint.public_search) && !button(action));
  await click("View results");
  const proposal = document.querySelector('[aria-label="Proposed service read"]');
  assert.match(proposal.textContent, /Untrusted member proposal.*outside the team’s plan.*analyst:main.*documents.read on minutes.*check-dates/);
  assert.match(proposal.textContent, /grant access separately.*stop review only/);
  assert.equal(proposal.querySelector("pre").textContent, hint.public_search);
  assert.equal(proposal.querySelectorAll("button").length, 1);
  assert.ok(!document.querySelector("b,script,a,iframe") && !button("Review stop for suggested read"));
  assert.deepEqual(selections, []);
  await render("one", true);
  assert.ok(button(action).disabled);
  await render("one");
  await click(action);
  assert.deepEqual(selections, [{ ...hint, proposal: true }]);
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id }]);
  snapshot = { ...runs, missing_reads: [missing] };
  await click("Refresh");
  await click("View results");
  assert.ok(button("Review stop for setup") && !button(action) && !text().includes(hint.public_search));
});

test("a quoted proposal points to its upstream step without changing either member’s stop review", async t => {
  const request = "Please add read docs-search.read on microsoft-learn-docs for documentation-search-results.";
  const researcher = { identity: "researcher:main", operation: "docs-search.read", resource: "microsoft-learn-docs",
    purpose: "documentation-search-results", public_search: "Microsoft Learn MCP connector" };
  const { public_search, ...scope } = researcher;
  const editor = { ...scope, identity: "editor:main" };
  // Results and the stored workflow may be in different orders.
  const steps = [{ step: "collect", member: researcher.identity, receives_outputs_from: [] },
    { step: "edit", member: editor.identity, receives_outputs_from: ["collect"] }];
  const snapshot = { ...runs, reads: [], missing_reads: [],
    workflows: { briefing: { ...controls.workflows.briefing, steps } },
    runs: [{ ...run, steps: steps.map(step => ({ ...step, status: "completed" })) }] };
  const reply = { ...results, outputs: [
    { step: "edit", member: editor.identity, text: "The researcher reported a gap.\n" + request, proposed_read: editor },
    { step: "collect", member: researcher.identity, text: "Public search " + public_search + "\n" + request, proposed_read: researcher },
  ] };
  const selected = [];
  const { calls, click, document, button, render } = await mount(t, command =>
    command.action === "controls" ? snapshot : reply, false, scope => selected.push(scope));
  await click("View results");
  const [first, second] = document.querySelectorAll('[aria-label="Proposed service read"]');
  assert.ok(!first.querySelector('[role="note"]'));
  assert.match(second.querySelector('[role="note"]').textContent, /editor:main.*may be quoting.*editor:main.*own access/s);
  assert.ok(first.textContent.includes(public_search) && !second.textContent.includes(public_search));
  const jump = "Show request from researcher:main · collect";
  await render("one", true);
  assert.ok(button(jump).disabled);
  await render("one");
  await click(jump);
  assert.equal(document.activeElement === first, true);
  assert.deepEqual(selected, []);
  await click("Review stop for proposed read · editor:main");
  await click("Review stop for proposed read");
  assert.deepEqual(selected, [{ ...editor, proposal: true }, { ...researcher, proposal: true }]);
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id }]);
});

test("an editor can compare every matching input without treating a sibling as its source", async t => {
  const steps = [
    { step: "edit", member: "editor:main", receives_outputs_from: ["collect", "verify"] },
    { step: "collect", member: "researcher:main", receives_outputs_from: [] },
    { step: "verify", member: "reviewer:main", receives_outputs_from: [] },
    { step: "brief", member: "writer:main", receives_outputs_from: [] },
  ];
  const snapshot = { ...runs, missing_reads: [], workflows: { briefing: { ...controls.workflows.briefing, steps } },
    runs: [{ ...run, steps: steps.map(step => ({ ...step, status: "completed" })) }] };
  const reply = { ...results, outputs: steps.map(({ member, step }) => ({ step, member, text: "A request",
    proposed_read: { ...missing, identity: member } })) };
  const { click, document, calls } = await mount(t, command => command.action === "controls" ? snapshot : reply, false, () => assert.fail("Unexpected stop review"));
  await click("View results");
  const proposals = document.querySelectorAll('[aria-label="Proposed service read"]');
  for (const { member, step } of steps) {
    const label = `Review stop for proposed read · ${member} · ${step}`;
    assert.equal(document.querySelectorAll(`button[aria-label="${label}"]`).length, 1);
  }
  const links = proposals[0].querySelectorAll('[role="note"] button');
  assert.equal(links.length, 2);
  for (const [index, link] of [...links].entries()) {
    await act(async () => link.click());
    assert.equal(document.activeElement === proposals[index + 1], true);
  }
  assert.equal(calls.length, 2);
});

test("only checked proposals from different members on direct input steps can match", async t => {
  const [first, second] = outputs;
  const later = { ...missing, identity: second.member };
  const [collect, edit] = controls.workflows.briefing.steps;
  let snapshot = runs, reply;
  const { click, document, text } = await mount(t, command =>
    command.action === "controls" ? snapshot : reply);
  for (const { from = ["collect"], member = first.member, prior = missing, expected = 2 } of [
    { from: [] }, { member: second.member, prior: later },
    { prior: { ...missing, operation: "calendar.read" } }, { prior: { ...missing, purpose: "fact-check" } },
    { prior: { ...missing, resource: "calendar" } }, { prior: later, expected: 1 },
    { prior: null, expected: 1 }, { prior: { ...missing, extra: true }, expected: 1 },
  ]) {
    const steps = [{ ...collect, member }, { ...edit, receives_outputs_from: from }];
    snapshot = { ...runs, missing_reads: [], workflows: { briefing: { ...controls.workflows.briefing, steps } },
      runs: [{ ...run, steps: steps.map(step => ({ ...step, status: "completed" })) }] };
    const line = "Please add read documents.read on minutes for check-dates.";
    reply = { ...results, outputs: [{ ...first, member, text: line, proposed_read: prior },
      { ...second, text: line, proposed_read: later }] };
    await click("Refresh");
    await click("View results");
    assert.equal(document.querySelectorAll('[aria-label="Proposed service read"]').length, expected);
    assert.doesNotMatch(text(), /Check who needs access|Show request from/);
  }
});

test("missing reads are distinct unconfigured scopes without model text, tools or grants", () => {
  assert.equal(checkedControls(controls).missing_reads, undefined);
  assert.deepEqual(checkedControls({ ...controls, missing_reads: [] }).missing_reads, []);
  const configured = { identity: read.identity, operation: read.operation, resource: read.resource, purpose: read.purpose };
  for (const missing_reads of [null, {}, [null], [hint], [configured], [missing, missing],
    [{ ...missing, tool: "other" }], [{ ...missing, purpose: "" }], [{ ...missing, operation: 3 }],
    [{ ...missing, resource: "a/../b" }], [{ ...missing, identity: "a\u202eb" }]]) {
    const checked = checkedControls({ ...runs, missing_reads });
    assert.equal(checked.missing_reads, null);
    assert.deepEqual(checked.reads, [read]);
    assert.deepEqual(checked.runs, [run]);
  }
});

test("only a unique matching host scope and its own step producer can suggest a read", () => {
  const other = { ...missing, identity: outputs[1].member };
  const snapshot = checkedControls({ ...runs, missing_reads: [missing, other] });
  for (const valid of [missing, hint, { ...missing, public_search: "ö".repeat(128) }]) {
    assert.deepEqual(checkedRunResults(withHint(valid), run, snapshot).outputs, withHint(valid).outputs);
  }
  for (const invalid of [null, [], {}, other, { ...hint, operation: "other" }, { ...hint, purpose: "other" },
    { ...hint, resource: "other" }, { ...hint, url: "https://other.example/" }, { ...hint, confirm: true },
    ...[null, 3, [], {}, "", " padded", "a\nb", "ab\u200b", "a\u202eb", "a\u00a0b", "\ud800",
      "ö".repeat(128) + "x"].map(public_search => ({ ...missing, public_search }))]) {
    assert.deepEqual(checkedRunResults(withHint(invalid), run, snapshot).outputs, outputs);
  }
  for (const missing_reads of [undefined, [], [other], [missing, missing], [hint]]) {
    assert.deepEqual(checkedRunResults(withHint(hint), run, { ...runs, missing_reads }).outputs, outputs);
  }
  const blank = withHint(hint);
  blank.outputs[0].text = "";
  assert.equal(checkedRunResults(blank, run, snapshot).outputs[0].missing_read, undefined);
});

test("setup buttons only open stop review and pass an unsent search draft solely from explicit results", async t => {
  const selections = [];
  let snapshot = { ...runs, missing_reads: [missing] };
  const { calls, click, text, document, button, render } = await mount(t, command =>
    command.action === "controls" ? snapshot : withHint(hint), false, scope => selections.push(scope));
  const inventory = document.querySelector('[aria-label="Optional reads awaiting setup"]');
  assert.match(inventory.textContent, /analyst:main.*documents.read on minutes.*check-dates/);
  assert.match(inventory.textContent, /stopping the colony.*grant access separately.*stop review only/);
  assert.equal(inventory.querySelectorAll("button").length, 1);
  assert.ok(button("Review 10-minute grant") && !text().includes(hint.public_search));
  assert.deepEqual(selections, []);
  await click("Review stop for setup");
  assert.deepEqual(selections, [missing]);
  assert.deepEqual(calls, [{ action: "controls" }]);
  await click("View results");
  const suggestion = document.querySelector('[aria-label="Suggested service read"]');
  assert.equal(suggestion.querySelector("pre").textContent, hint.public_search);
  assert.match(suggestion.textContent, /Untrusted model text.*Nothing has been sent/);
  assert.ok(!document.querySelector("b,script,a,iframe"));
  assert.deepEqual(selections, [missing]);
  await render("one", true);
  assert.ok(button("Review stop for setup").disabled && button("Review stop for suggested read").disabled);
  await render("one");
  await click("Review stop for suggested read");
  assert.deepEqual(selections, [missing, hint]);
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id }]);
  await click("Hide results");
  assert.ok(!text().includes(hint.public_search) && !button("Review stop for suggested read"));
  snapshot = { ...runs, missing_reads: [] };
  await click("Refresh");
  await click("View results");
  assert.ok(text().includes(html) && !text().includes(hint.public_search));
  assert.ok(!button("Review stop for setup") && !button("Review stop for suggested read"));
});

test("missing or malformed service inventory and absent setup callbacks leave normal controls available", async t => {
  let snapshot = { ...runs, missing_reads: [missing] };
  const { click, text, button } = await mount(t, command => command.action === "controls" ? snapshot : withHint(hint));
  await click("View results");
  assert.ok(text().includes(hint.public_search));
  assert.ok(!text().includes("Missing a service?"));
  assert.ok(!button("Review stop for setup") && !button("Review stop for suggested read"));
  for (snapshot of [{ ...runs, missing_reads: [hint] }, runs]) {
    await click("Refresh");
    await click("View results");
    assert.ok(button("Review 10-minute grant") && text().includes(html));
    assert.ok(!text().includes(hint.public_search));
    assert.equal(text().includes("could not verify which optional reads"), !!snapshot.missing_reads);
  }
});

test("missing or invalid run history stays visibly incomplete without losing existing controls", async t => {
  for (const change of [{ runs: undefined }, { runs: [run, run] }, { runs: [{ ...run, flow: "unreviewed" }] },
    { runs: [{ ...run, created_at: "yesterday" }] }, { runs: [{ ...run, status: "unknown" }] },
    { runs: [{ ...run, steps: [] }] }, { runs: [{ ...run, steps: [run.steps[0], run.steps[0]] }] },
    { runs: [{ ...run, steps: [run.steps[0], { ...run.steps[1], member: read.identity }] }] }]) {
    const value = checkedControls({ ...runs, ...change });
    assert.equal(value.runs_complete, false);
    assert.deepEqual(value.runs, []);
  }
  let response = controls;
  const { button, click, text } = await mount(t, () => response);
  assert.match(text(), /Run history is unavailable/);
  assert.doesNotMatch(text(), /No runs recorded/);
  assert.ok(button("Review 10-minute grant"));
  response = { ...runs, runs: [] };
  await click("Refresh");
  assert.match(text(), /No runs recorded yet/);
  assert.doesNotMatch(text(), /Run history is unavailable/);
});

test("failed, canceled, pending and running records identify the reported step states without retries", async t => {
  const records = ["failed", "canceled", "pending", "running"].map(status => ({
    ...run, run_id: status + "-id", status,
    completed_at: ["pending", "running"].includes(status) ? null : run.completed_at,
    steps: [{ ...run.steps[0], status: { failed: "failed", canceled: "canceled", pending: null,
      running: "dispatched" }[status] }, { ...run.steps[1], status: status === "failed" ? "skipped" : null }],
  }));
  const { document, button, calls, text } = await mount(t, () => ({ ...runs, runs: records, runs_complete: false }));
  const history = document.querySelector('[aria-label="Recent workflow runs"]');
  assert.match(history.textContent, /Run history is incomplete/);
  assert.match(history.querySelector("li [role=alert]").textContent, /Failed step collect · analyst:main/);
  for (const status of ["failed", "pending", "running", "dispatched", "canceled", "skipped", "Status unavailable"]) {
    assert.ok(history.textContent.includes(status), status);
  }
  assert.equal(history.querySelector("time").dateTime, run.created_at);
  assert.equal(history.querySelectorAll("time").length, 6);
  assert.doesNotMatch(history.textContent, /completed|retry/i);
  assert.ok(!button("View results") && !text().includes(html));
  assert.deepEqual(calls, [{ action: "controls" }]);
});

test("look up older runs separately from loading outputs and restore recent history", async t => {
  const history = { ...runs, runs: [], runs_complete: false };
  const { calls, click, edit, button, text, document } = await mount(t, command => {
    if (command.action === "controls") return history;
    if (command.action === "run_status") return { ...run, outputs };
    return results;
  });
  const field = '[aria-label="Recent workflow runs"] input';
  await edit(field, "invalid");
  assert.ok(button("Find run").disabled);
  assert.equal(calls.length, 1);
  await edit(field, " " + run.run_id.toUpperCase() + " ");
  await click("Find run");
  assert.deepEqual(calls[1], { action: "run_status", run_id: run.run_id });
  assert.equal(calls.length, 2);
  assert.ok(!text().includes(html) && text().includes(run.run_id));
  assert.doesNotMatch(text(), /Run history is unavailable/);
  await click("View results");
  assert.deepEqual(calls[2], { action: "run_results", run_id: run.run_id });
  assert.equal(document.querySelector('[aria-label="Recent workflow runs"] pre').textContent, html);
  await edit(field, "");
  assert.ok(!text().includes(html) && !button("View results"));
  await edit(field, run.run_id);
  await click("Find run");
  await click("Back to recent runs");
  assert.match(text(), /Run history is unavailable/);
  assert.equal(document.querySelector(field).value, "");
  assert.equal(calls.length, 4);
});

test("lookup discards stale results and rejects mismatched summaries", async t => {
  let record = run;
  const { calls, click, edit, button, text } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, runs: [] };
    return command.action === "run_status" ? record : results;
  });
  await edit('[aria-label="Recent workflow runs"] input', run.run_id);
  await click("Find run");
  await click("View results");
  assert.ok(text().includes(html));
  for (record of [{ ...run, run_id: "another" }, { ...run, flow: "other" },
    { ...run, steps: [run.steps[0], { ...run.steps[1], member: "other" }] }, { error: "missing" }]) {
    await click("Find run");
    assert.match(text(), /could not verify this run/);
    assert.ok(!button("View results") && !text().includes(html));
  }
  record = { ...run, status: "canceled" };
  await click("Find run");
  assert.match(text(), /canceled/);
  assert.ok(!button("View results"));
  await click("Refresh");
  assert.ok(!button("Back to recent runs"));
  assert.equal(calls.filter(command => command.action !== "run_status" && command.action !== "controls").length, 1);
});

test("results must match every completed step and producer of the selected run, excluding skipped steps", () => {
  const [first, second] = outputs;
  for (const changed of [{ run_id: "other" }, { flow: "other" }, { outputs: null }, { outputs: [] },
    { outputs: [first] }, { outputs: [first, first] }, { outputs: [first, second, first] },
    { outputs: [first, { ...second, step: "other" }] }, { outputs: [first, { ...second, member: first.member }] },
    { outputs: [first, { ...second, text: null }] }]) {
    assert.throws(() => checkedRunResults({ ...results, ...changed }, run), /matching results/);
  }
  assert.throws(() => checkedRunResults(results, { ...run, status: "failed" }), /matching results/);
  const skipped = { ...run, steps: [run.steps[0], { ...run.steps[1], status: "skipped" }] };
  assert.throws(() => checkedRunResults(results, skipped), /matching results/);
  assert.deepEqual(checkedRunResults({ ...results, outputs: [first] }, skipped).outputs, [first]);
  assert.deepEqual(checkedRunResults({ ...results, outputs: [second, first] }, run).outputs, outputs);
});

function mockClipboard(t) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const copies = [];
  Object.defineProperty(globalThis, "navigator", { configurable: true,
    value: { clipboard: { writeText: async value => copies.push(value) } } });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, "navigator", previous);
    else delete globalThis.navigator;
  });
  return copies;
}

test("only explicit results requests reveal inert copyable text, cleared on hide, refresh and review", async t => {
  const { calls, document, click, text, button } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, runs: [{ ...run, outputs }] };
    if (command.action === "review") return review;
    return results;
  });
  assert.deepEqual(calls, [{ action: "controls" }]);
  assert.ok(!text().includes(html));
  await click("View results");
  assert.deepEqual(calls[1], { action: "run_results", run_id: run.run_id });
  assert.ok(text().includes(html) && text().includes(feedback));
  assert.ok(!document.querySelector("script,iframe,a,b"));
  assert.equal(document.querySelector('[aria-label="Recent workflow runs"] pre').textContent, html);
  const copies = mockClipboard(t);
  assert.deepEqual(copies, []);
  await click("Copy result");
  assert.deepEqual(copies, [html]);
  await click("Hide results");
  assert.ok(!text().includes(html));
  assert.equal(calls.length, 2);
  await click("View results");
  await click("Refresh");
  assert.ok(!text().includes(html));
  await click("View results");
  await click("Review 10-minute grant");
  assert.ok(!text().includes(html) && button("View results").disabled);
  assert.ok(button("Grant access"));
});

test("result retrieval locks other actions and ignores a late reply after switching deployments", async t => {
  let finish;
  const { render, calls, button, text } = await mount(t, command => command.action === "controls"
    ? runs : new Promise(resolve => { finish = resolve; }));
  const view = button("View results");
  await act(async () => { view.click(); view.click(); });
  for (const buttonName of ["View results", "Refresh", "Review 10-minute grant"]) {
    assert.ok(button(buttonName).disabled);
  }
  await render("another");
  await act(async () => finish(results));
  assert.ok(!text().includes(html) && !button("Hide results"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "run_results", "controls"]);
});

test("a mismatched result never shows its text and does not trigger an automatic retry", async t => {
  const { calls, click, text, button } = await mount(t, command => command.action === "controls"
    ? runs : { ...results, run_id: "another" });
  await click("View results");
  assert.match(text(), /did not return matching results/);
  assert.ok(!text().includes(html) && !button("Hide results"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "run_results"]);
});

const sourceWorkflow = { ...controls.workflows.briefing, definition_digest: "sha256:" + "a".repeat(64) };
const inputControls = { ...runs, workflows: { other: controls.workflows.briefing, briefing: sourceWorkflow } };
const inputSelection = { run_id: run.run_id, flow: run.flow, definition_digest: sourceWorkflow.definition_digest };
const oldRunInputs = '{"ticket":18446744073709551615,"nested":{"text":"<b>not markup</b>"}}';

test("a completed run can supply inputs only for its current definition, recipients and dependencies", () => {
  const source = runSource(run, inputControls);
  const reply = { ...inputSelection, params_json: oldRunInputs };
  assert.equal(checkedRunInputs(reply, source, inputControls).drafts.json, oldRunInputs);
  for (const patch of [{ run_id: "other" }, { flow: "other" }, { definition_digest: "sha256:" + "c".repeat(64) },
    { extra: true }, ...["null", "[]", '{"x":', null, { key: "oops" }, JSON.stringify({ x: "é".repeat(8200) })]
      .map(params_json => ({ params_json }))])
    assert.throws(() => checkedRunInputs({ ...reply, ...patch }, source, inputControls));
  for (const change of [{ definition_digest: "sha256:" + "b".repeat(64) },
    { steps: source.steps.map(step => ({ ...step, member: "other:main" })) },
    { steps: source.steps.map(step => ({ ...step, receives_outputs_from: [] })) }])
    assert.throws(() => checkedRunInputs(reply, source, { workflows: { briefing: { ...sourceWorkflow, ...change } } }));
  for (const status of ["failed", "pending", "running", "canceled"])
    assert.equal(runSource({ ...run, status }, inputControls), null);
});

test("after granting access the original run can supply a draft only through an explicit host check", async t => {
  let snapshot = inputControls;
  const { calls, click, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "run_results") return withAccess(accessRequest);
    if (command.action === "review") return review;
    if (command.action === "confirm") {
      // The original run has moved out of recent history by the time access is granted.
      snapshot = { ...inputControls, reads: [{ ...read, active: [grant] }], runs: [], runs_complete: false };
      return { message: "Access granted by the host." };
    }
    if (command.action === "run_inputs") return { ...inputSelection, params_json: oldRunInputs };
    throw new Error("Unexpected run");
  });
  const form = () => document.querySelector(onceForm);
  await click("View results");
  await click("Show service access");
  assert.doesNotMatch(form().textContent, /After service access|Copy inputs to new run/);
  assert.ok(button("Hide results") && !button("Dismiss previous run"));
  await click("Review 10-minute grant");
  await click("Grant access");
  assert.match(form().textContent, /After service access.*briefing/s);
  assert.ok(form().textContent.includes(run.run_id) && form().contains(button("Copy inputs to new run")));
  assert.ok(!text().includes(html) && button("Review revocation"));
  assert.equal(form().querySelector("textarea").value, "");
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id },
    { action: "review", operation: "grant", ...accessRequest }, { action: "confirm", review_id: review.review_id },
    { action: "controls" }]);
  await click("Copy inputs to new run");
  assert.deepEqual(calls.slice(5), [{ action: "run_inputs", ...inputSelection }]);
  assert.equal(form().querySelector("select").value, run.flow);
  assert.equal(form().querySelector("textarea").value, oldRunInputs);
  assert.ok(button("Review one-time run") && !button("Run once") && !button("Dismiss previous run"));
});

test("the access reminder needs a deliberate jump and clears on dismissal or deployment change", async t => {
  const { calls, click, button, render, text } = await mount(t, command =>
    command.action === "controls" ? inputControls : withAccess(accessRequest));
  await click("View results");
  await click("Refresh");
  assert.ok(!button("Dismiss previous run"));
  for (const action of ["dismiss", "switch"]) {
    await click("View results");
    await click("Show service access");
    assert.doesNotMatch(text(), /After service access/);
    await click("Refresh");
    assert.match(text(), /After service access/);
    assert.ok(button("Copy inputs to new run"));
    if (action === "dismiss") {
      const before = calls.length;
      await click("Dismiss previous run");
      assert.equal(calls.length, before);
      await click("Refresh");
    } else await render("two");
    assert.doesNotMatch(text(), /After service access/);
    assert.ok(!button("Copy inputs to new run") && !button("Dismiss previous run"));
  }
  assert.ok(calls.every(command => ["controls", "run_results"].includes(command.action)));
});

for (const copy_inputs of [true, false]) {
  test(`following access replaces an earlier setup reminder even when copy_inputs is ${copy_inputs}`, async t => {
    const prior = { ...runSource(run, inputControls), run_id: "00000000-0000-4000-8000-000000000000" };
    const snapshot = { ...inputControls, runs: [{ ...run, copy_inputs }] };
    const { calls, click, button, document } = await mount(t, command =>
      command.action === "controls" ? snapshot : withAccess(accessRequest), false, undefined, prior);
    const form = () => document.querySelector(onceForm).textContent;
    assert.ok(form().includes(prior.run_id));
    await click("View results");
    await click("Show service access");
    await click("Hide results");
    if (copy_inputs) {
      assert.ok(form().includes(run.run_id));
      await click("Dismiss previous run");
    }
    assert.ok(!form().includes(prior.run_id));
    assert.ok(!button("Dismiss previous run") && !button("Copy inputs to new run"));
    assert.deepEqual(calls.map(row => row.action), ["controls", "run_results"]);
  });
}

test("a changed workflow blocks copying the original run after service access", async t => {
  let snapshot = inputControls;
  const { calls, click, button, document } = await mount(t, command =>
    command.action === "controls" ? snapshot : withAccess(accessRequest));
  await click("View results");
  await click("Show service access");
  snapshot = { ...inputControls, workflows: { briefing: { ...sourceWorkflow, definition_digest: "sha256:" + "b".repeat(64) } } };
  await click("Refresh");
  assert.match(document.querySelector(onceForm).textContent, /workflow changed/i);
  assert.ok(!button("Copy inputs to new run"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "run_results", "controls"]);
});

test("a run that forbids input copying still links to access without leaving a reminder", async t => {
  const snapshot = { ...inputControls, runs: [{ ...run, copy_inputs: false }] };
  const { calls, click, button, text } = await mount(t, command =>
    command.action === "controls" ? snapshot : withAccess(accessRequest));
  await click("View results");
  await click("Show service access");
  await click("Refresh");
  assert.doesNotMatch(text(), /After service access/);
  assert.ok(!button("Dismiss previous run") && !button("Copy inputs to new run"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "run_results", "controls"]);
});

test("copying a message after service setup keeps it editable as plain text until a new review", async t => {
  const message = "  Read \"launch\" 📨\nMake a table.  ";
  const params_json = JSON.stringify({ text: message });
  const previous = runSource(run, inputControls);
  const { calls, click, edit, document, text } = await mount(t, command => {
    if (command.action === "controls") return inputControls;
    if (command.action === "run_results") return results;
    if (command.action === "run_inputs") return { ...inputSelection, params_json };
    if (command.action === "run_once") {
      const offer = oneTimeOffer(command);
      return { ...offer, details: { ...offer.details, ...sourceWorkflow } };
    }
    throw new Error("Unexpected decision");
  });
  await click("View results");
  await click("Copy inputs to new run");
  assert.equal(document.querySelector(onceForm + " textarea").value, message);
  assert.equal(calls.at(-1).action, "run_inputs");
  const edited = message + "\nInclude a total.";
  await edit(onceForm + " textarea", edited);
  await click("Review one-time run");
  assert.deepEqual(calls.at(-1), { action: "run_once", flow: previous.flow, params_json: JSON.stringify({ text: edited }) });
  assert.match(text(), /Plain text sent to every step/);
  assert.ok(!calls.some(command => command.action === "confirm"));
});

test("inputs that cannot round trip as one plain message stay byte-for-byte JSON", () => {
  const source = runSource(run, inputControls);
  for (const params_json of ['{"text":"x","text":"y"}', '{"text":"x","id":18446744073709551615}',
    '{"text":"\\r\\nhello"}', '{"text":""}', '{"text":" "}', '{"text":3}', '{"text": "x"}', '{}']) {
    const draft = checkedRunInputs({ ...inputSelection, params_json }, source, inputControls);
    assert.equal(draft.format, "json");
    assert.deepEqual(draft.drafts, { json: params_json });
  }
});

test("preparing a replacement schedule restores its plain message without scheduling anything", async t => {
  let schedules = [staleSchedule];
  const params_json = JSON.stringify({ text: "Weekly summary" });
  const { calls, click, document } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, schedules };
    if (command.action === "unschedule") return { ...removal, details: {
      ...removal.details, replacement: { ...replacement, params_json },
    } };
    if (command.action === "confirm") {
      schedules = [];
      return { message: "Removed." };
    }
    throw new Error("Unexpected decision");
  });
  await click("Review removal");
  await click(prepareReplacement);
  assert.equal(document.querySelector(dailyForm + " textarea").value, "Weekly summary");
  assert.equal(document.querySelector(onceForm + " textarea").value, "");
  assert.deepEqual(calls.map(c => c.action), ["controls", "unschedule", "confirm", "controls"]);
});

test("private revisions cannot be copied into an ordinary run", async t => {
  const { calls, click, text, button } = await mount(t, command => {
    if (command.action === "controls") return { ...inputControls,
      runs: inputControls.runs.map(row => ({ ...row, copy_inputs: false })) };
    if (command.action === "run_results") return results;
    throw new Error("Unexpected request");
  });
  await click("View results");
  assert.match(text(), /choose a saved build under Private builds/);
  assert.ok(!button("Copy inputs to new run"));
  assert.deepEqual(calls.map(c => c.action), ["controls", "run_results"]);
});

test("a fresh reviewed run uses exact editable JSON from the selected run, never schedule inputs", async t => {
  let snapshot = inputControls;
  const { calls, click, edit, text, document, button } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "run_results") return results;
    if (command.action === "run_inputs") return { ...inputSelection, params_json: oldRunInputs };
    if (command.action === "run_once") {
      const offer = oneTimeOffer(command);
      return { ...offer, details: { ...offer.details, ...sourceWorkflow } };
    }
    if (command.action === "cancel") return { message: "Cancelled" };
    throw new Error("Unrequested decision");
  });
  const textarea = () => document.querySelector(onceForm + " textarea");
  assert.equal(document.querySelector(onceForm + " select").value, "other");
  await edit(onceForm + " textarea", "another draft");
  assert.ok(!button("Copy inputs to new run"));
  await click("View results");
  await click("Copy inputs to new run");
  assert.deepEqual(calls.map(c => c.action), ["controls", "run_results", "run_inputs"]);
  assert.deepEqual(calls.at(-1), { action: "run_inputs", ...inputSelection });
  assert.equal(textarea().value, oldRunInputs);
  assert.equal(document.querySelector(onceForm + " select").value, run.flow);
  assert.equal(document.querySelectorAll("textarea")[1].value, "");
  assert.match(document.activeElement.textContent, /New run from briefing/);
  await click("Discard copied inputs");
  assert.equal(textarea().value, "another draft");
  await click("View results");
  await click("Copy inputs to new run");
  const edited = oldRunInputs.replace("ticket", "order");
  await edit(onceForm + " textarea", edited);
  await click("Review one-time run");
  assert.deepEqual(calls.at(-1), { action: "run_once", flow: "briefing", params_json: edited });
  assert.ok(button("Run once") && !document.querySelector("b"));
  await click("Cancel");
  assert.equal(textarea().value, edited);
  snapshot = controls;
  await click("Refresh");
  assert.equal(textarea().value, "");
  assert.match(text(), /workflow changed/);
  assert.ok(!calls.some(c => c.action === "confirm"));
});

test("unverifiable inputs leave the manual draft intact and suppress host error bodies", async t => {
  const { click, edit, document, text } = await mount(t, command => command.action === "controls" ? inputControls :
    command.action === "run_results" ? results : { error: "private failure" });
  await edit(onceForm + " textarea", "still here");
  await click("View results");
  await click("Copy inputs to new run");
  assert.match(text(), /Could not verify the previous inputs/);
  assert.doesNotMatch(text(), /private failure/);
  assert.equal(document.querySelector(onceForm + " textarea").value, "still here");
});

const onceForm = '[aria-label="Run a workflow once"]';
function oneTimeOffer({ flow, params_json = "{}" }, review_id = "run-review") {
  return { review_id, summary: "Run this workflow once now.", details: {
    operation: "run_once", deployment: "digest", flow, params_json, effective_params_json: params_json,
    ...controls.workflows[flow],
  } };
}

test("one-time run binds every input, step, recipient and dependency to this workflow", () => {
  const command = { action: "run_once", flow: "briefing" };
  assert.throws(() => checkedReview({ error: "private detail" }, command, controls),
    error => error.message.includes("unique keys") && !error.message.includes("private detail"));
  const offer = oneTimeOffer(command);
  const [first, second] = offer.details.steps;
  assert.equal(checkedReview(offer, command, controls), offer);
  for (const change of [
    { operation: "daily" }, { flow: "another" }, { params_json: '{"text":"changed"}' },
    { effective_params_json: undefined }, { effective_params_json: "" }, { effective_params_json: {} },
    { definition_digest: "other" }, { all_steps_receive_parameters: false }, { steps: [first] },
    { steps: [first, { ...second, step: "other" }] }, { steps: [first, { ...second, member: "other" }] },
    { steps: [first, { ...second, receives_outputs_from: [] }] },
  ]) {
    assert.throws(() => checkedReview({ ...offer, details: { ...offer.details, ...change } }, command, controls),
      /Nothing was confirmed/);
  }
});

test("a grant lasting past the next run does not hide a missing sign-in", async t => {
  const schedule = { id: "saved", flow: "briefing", phase: "active", current: true,
    next_due_at_utc: "2027-02-05T07:45:00+00:00" };
  const origin = "https://mcp.slack.com";
  const pending = { ...accountRead, origin, complete: true, gated: true, active: [secondGrant],
    account_phase: "authorization_required" };
  let snapshot = { ...runs, schedules: [schedule], reads: [
    { ...pending, slack_prompt: true, can_set_slack: true }, { ...accountRead, identity: "other:main" }] };
  const { document, button, click, calls } = await mount(t, () => snapshot);
  const notices = () => [onceForm, dailyForm].map(form => document.querySelector(form).textContent);
  for (const panel of notices()) {
    assert.match(panel, /analyst:main · calendar · https:\/\/mcp\.slack\.com · Sign-in required · Review Slack secret setup/);
    assert.doesNotMatch(panel, /other:main|no active direct grant|All listed direct grants expire/i);
  }
  assert.equal(button("Review one-time run").disabled, false);
  snapshot = { ...snapshot, reads: [{ ...pending, account_phase: "reauth_required" }] };
  await click("Refresh");
  for (const panel of notices()) assert.match(panel, /Sign in again · Review sign-in/);
  snapshot = { ...snapshot, schedules: [], reads: [{ ...pending, account_phase: undefined }] };
  await click("Refresh");
  for (const panel of notices()) assert.match(panel, /Sign-in status unavailable · Review account status/);
  snapshot = { ...snapshot, reads: [{ ...signedIn, origin, active: [secondGrant] }] };
  await click("Refresh");
  for (const panel of notices()) assert.doesNotMatch(panel, /check Service access|Review sign-in/);
  assert.ok(calls.every(call => call.action === "controls"));
});

test("optional read reminders follow workflow membership and refreshed host grants without blocking a run", async t => {
  const other = { ...read, identity: "unrelated:main", tool: "other" };
  let reads = [read, other];
  const { document, button, click, calls } = await mount(t, () => ({ ...runs, reads }));
  const notice = () => document.querySelector(onceForm).textContent;
  assert.match(notice(), /no active direct grant for analyst:main · calendar/);
  assert.doesNotMatch(notice(), /unrelated/);
  assert.match(document.body.textContent, /Scheduling does not renew service grants/);
  assert.equal(button("Review one-time run").disabled, false);
  reads = [{ ...read, active: [grant] }, other];
  await click("Refresh");
  assert.doesNotMatch(notice(), /no active direct grant|unrelated/);
  reads = [{ ...read, complete: false }];
  await click("Refresh");
  assert.doesNotMatch(notice(), /no active direct grant/);
  assert.ok(calls.every(call => call.action === "controls"));
});

test("a scheduled workflow can run once with plain text and refreshes progress after one explicit confirmation", async t => {
  const scheduled = { ...runs, runs: [], schedules: [{
    id: "saved", phase: "active", flow: "briefing", time: "12:00", timezone: "UTC", current: true,
  }] };
  const started = { ...run, completed_at: null, status: "running",
    steps: run.steps.map(step => ({ ...step, status: null })) };
  const message = 'Look up "Plan A".\nKeep <b>this</b> as text.';
  let finish;
  const { calls, document, click, button, edit, text } = await mount(t, command => {
    if (command.action === "controls") return finish ? { ...scheduled, runs: [started] } : scheduled;
    if (command.action === "run_once") return oneTimeOffer(command);
    return new Promise(resolve => { finish = resolve; });
  });
  assert.ok(!button("Review daily schedule") && button("Review one-time run"));
  await edit(onceForm + " textarea", message);
  await click("Review one-time run");
  assert.deepEqual(calls.slice(1), [{ action: "run_once", flow: "briefing", params_json: JSON.stringify({ text: message }) }]);
  const review = document.querySelector('[aria-label="Host review"]');
  assert.equal(review.querySelector("pre").textContent, message);
  assert.ok(!review.querySelector("b"));
  assert.match(review.querySelector("ul").textContent, /collect · analyst:main.*edit · editor:main · Receives collect/);
  const confirm = button("Run once");
  await act(async () => { confirm.click(); confirm.click(); });
  assert.deepEqual(calls.slice(2), [{ action: "confirm", review_id: "run-review" }]);
  await act(async () => finish({ message: "Workflow started. Run ID " + run.run_id }));
  assert.deepEqual(calls.slice(3), [{ action: "controls" }]);
  assert.match(text(), /Workflow started.*Run ID/);
  assert.match(document.querySelector('[aria-label="Recent workflow runs"]').textContent, /running/);
  assert.ok(!button("View results") && button("Review removal"));
});

test("JSON stays exact, cancellation preserves the draft and once and daily inputs stay separate", async t => {
  const { calls, click, edit, document } = await mount(t, command => {
    if (command.action === "controls") return controls;
    if (command.action === "run_once") return oneTimeOffer(command);
    return { message: "Cancelled." };
  });
  const raw = ' { "item": 9007199254740993 } ';
  await edit('[aria-label="Daily schedules"] textarea', '{"daily":true}');
  await edit(onceForm + " label:last-child select", "json");
  await edit(onceForm + " textarea", raw);
  await click("Review one-time run");
  assert.deepEqual(calls.at(-1), { action: "run_once", flow: "briefing", params_json: raw });
  assert.equal(document.querySelector('[aria-label="Host review"] pre').textContent, raw);
  await click("Cancel");
  assert.deepEqual(calls.slice(2), [{ action: "cancel", review_id: "run-review" }, { action: "controls" }]);
  assert.equal(document.querySelector(onceForm + " textarea").value, raw);
  assert.equal(document.querySelector('[aria-label="Daily schedules"] textarea').value, '{"daily":true}');
});

test("one-time review displays original and effective JSON verbatim when the host changes a number", async t => {
  const original = '{"id":123456789012345678901234,"note":"<b>text</b>"}';
  const effective = '{"id":1.2345678901234569e23,"note":"<b>text</b>"}';
  const { click, edit, document, calls } = await mount(t, command => {
    if (command.action === "controls") return controls;
    const offer = oneTimeOffer(command);
    offer.details.effective_params_json = effective;
    return offer;
  });
  await edit(onceForm + " label:last-child select", "json");
  await edit(onceForm + " textarea", original);
  await click("Review one-time run");
  const review = document.querySelector('[aria-label="Host review"]');
  const blocks = review.querySelectorAll(":scope > pre");
  assert.equal(blocks.length, 2);
  assert.equal(blocks[0].textContent, original);
  assert.equal(blocks[1].textContent, effective);
  assert.match(review.textContent, /Inputs the host will send.*Numbers can round.*quote them as strings/);
  assert.ok(!review.querySelector("b"));
  assert.deepEqual(calls.slice(1), [{ action: "run_once", flow: "briefing", params_json: original }]);
});

test("an uncertain start consumes its review, requires a status refresh and cannot be replayed", async t => {
  let offered = 0;
  const { calls, click, button, text } = await mount(t, command => {
    if (command.action === "controls") return controls;
    if (command.action === "run_once") return oneTimeOffer(command, "offer-" + ++offered);
    throw new Error("Lost connection.");
  });
  await click("Review one-time run");
  assert.deepEqual(calls.at(-1), { action: "run_once", flow: "briefing" });
  assert.match(text(), /No inputs/);
  await click("Run once");
  assert.match(text(), /Refresh and check Recent workflow runs/);
  assert.match(text(), /scheduled runs.*do not start another run/);
  assert.ok(!button("Run once") && !button("Review one-time run"));
  await click("Refresh");
  assert.ok(!button("Run once"));
  await click("Review one-time run");
  assert.deepEqual(calls.map(command => command.action), ["controls", "run_once", "confirm", "controls", "run_once"]);
  assert.equal(offered, 2);
});

const promptSetup = { ...accountRead, slack_prompt: true, can_set_slack: true };
const promptReload = { ...accountRead, slack_prompt: true, can_reload_slack: true };

test("cancelling the separate Slack window consumes the review and refreshes without signing in", async t => {
  const { click, calls, text, button } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [promptSetup] };
    if (command.action === "review") return { ...review, review_id: command.operation,
      details: { ...review.details, operation: command.operation, read: { ...promptSetup, account_phase: "authorization_required" } } };
    if (command.action === "confirm") return { message: "Slack client setup cancelled or expired. Review the account before retrying." };
    assert.fail("Unexpected account action");
  });
  await click("Review Slack secret setup");
  await click("Set Slack secret");
  assert.match(text(), /Slack client setup cancelled or expired/);
  assert.deepEqual(calls.map(c => c.action), ["controls", "review", "confirm", "controls"]);
  assert.ok(button("Review Slack secret setup") && !button("Set Slack secret") && !button("Review sign-in"));
});

test("Slack browser setup and replacement open the host prompt only after separate confirmation", async t => {
  let row = promptSetup, finish;
  const { click, calls, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return { ...controls, reads: [row] };
    if (command.action === "review") return { ...review, review_id: command.operation,
      details: { ...review.details, operation: command.operation, read: { ...row, account_phase: "authorization_required" } } };
    if (command.action === "cancel") return { message: "Cancelled." };
    if (command.action === "confirm") return new Promise(resolve => { finish = resolve; });
    assert.fail("Unexpected host action");
  });
  assert.ok(!button("Review sign-in") && !button("Review Slack secret reload"));
  await click("Review Slack secret setup");
  await click("Cancel");
  assert.deepEqual(calls.slice(-2), [{ action: "cancel", review_id: "set_slack" }, { action: "controls" }]);
  for (const [operation, label, decision] of [
    ["set_slack", "Review Slack secret setup", "Set Slack secret"],
    ["reload_slack", "Review Slack secret reload", "Reload Slack secret"],
  ]) {
    await click(label);
    assert.deepEqual(calls.at(-1), { action: "review", operation, identity: row.identity, tool: row.tool });
    const panel = document.querySelector('[aria-label="Host review"]');
    assert.match(panel.textContent, /separate browser window/);
    assert.doesNotMatch(panel.textContent, /private file/);
    assert.equal(panel.querySelector("input,textarea,form") === null, true);
    await click(decision);
    assert.match(text(), /Complete Slack secret entry/);
    assert.deepEqual(calls.at(-1), { action: "confirm", review_id: operation });
    assert.ok(!button(decision) && !button("Review sign-in"));
    row = promptReload;
    await act(async () => finish({ message: "Saved." }));
    assert.deepEqual(calls.at(-1), { action: "controls" });
    assert.ok(button("Review sign-in") && button("Review Slack secret reload") && !button("Review Slack secret setup"));
  }
  assert.ok(calls.every(command => !["login", "grant"].includes(command.operation)));
});

test("Slack account decisions match the exact host source, setup state, access and account phase", () => {
  const fileReload = { ...accountRead, can_reload_slack: true };
  const check = (operation, selected, row, phase = "authorization_required") => checkedReview({
    ...review, details: { ...review.details, operation, read: { ...row, account_phase: phase } },
  }, { action: "review", operation, identity: selected.identity, tool: selected.tool },
  { ...controls, reads: [selected] });
  for (const [operation, selected] of [
    ["set_slack", promptSetup], ["reload_slack", promptReload], ["reload_slack", fileReload],
    ["account", promptReload], ["login", promptReload], ["logout", promptReload],
  ]) {
    assert.ok(check(operation, selected, selected));
    for (const other of [accountRead, promptSetup, promptReload, fileReload].filter(row => row !== selected))
      assert.throws(() => check(operation, selected, other));
    for (const change of [{ server: "other" }, { public_arguments: { day: 2 } }, { purpose: "different" },
      { client_secret: "unexpected" }, { prompt_url: "unexpected" }])
      assert.throws(() => check(operation, selected, { ...selected, ...change }));
    assert.throws(() => check(operation, selected, selected, "unknown"));
    assert.throws(() => check(operation, { ...selected, account_phase: "authorized" }, selected));
  }
  assert.throws(() => check("login", promptSetup, promptSetup));
  for (const row of [{ ...accountRead, can_set_slack: true }, { ...promptSetup, can_reload_slack: true },
    { ...accountRead, slack_prompt: true }, { ...promptSetup, can_set_slack: "true" },
    { ...promptReload, slack_prompt: false }, { ...promptReload, server: null }]) {
    for (const operation of ["login", "set_slack", "reload_slack"]) {
      assert.ok(!accessOperations(row).includes(operation));
      assert.throws(() => check(operation, row, row));
    }
  }
});

test("Slack secret reload needs the saved client in both host observations and separate confirmation", async t => {
  const saved = { ...accountRead, can_reload_slack: true };
  const command = { action: "review", operation: "reload_slack", tool: saved.tool, identity: saved.identity };
  const offer = { ...review, details: { ...review.details, operation: command.operation,
    read: { ...saved, account_phase: "authorization_required" } } };
  const snapshot = { ...controls, reads: [saved] };
  assert.throws(() => checkedReview(offer, command, { ...controls, reads: [accountRead] }));
  assert.throws(() => checkedReview({ ...offer, details: { ...offer.details,
    read: { ...offer.details.read, can_reload_slack: false } } }, command, snapshot));
  const { click, calls, document } = await mount(t, request => {
    if (request.action === "controls") return snapshot;
    if (request.action === "review") return offer;
    return { message: "Reloaded." };
  });
  await click("Review Slack secret reload");
  const panel = document.querySelector('[aria-label="Host review"]');
  assert.match(panel.textContent, /approved private file/);
  assert.doesNotMatch(panel.textContent, /separate browser window/);
  assert.deepEqual(calls.at(-1), command);
  await click("Reload Slack secret");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: offer.review_id }, { action: "controls" }]);
});

test("Excel preview labels one numeric row and column in the singular", async t => {
  const table = { headers: ["Number"], rows: [[741]] };
  const { click, document } = await mount(t, command => command.action === "controls" ? runs :
    { ...results, outputs: [{ ...outputs[0], text: JSON.stringify(table) }, outputs[1]] });
  await click("View results");
  await click("Review Excel download");
  const panel = document.querySelector('[aria-label="Excel preview"]');
  assert.match(panel.textContent, /1 data row · 1 column(?!s)/);
  assert.match(panel.textContent, /Row 1 of 1/);
  assert.equal(panel.querySelector("td[data-numeric=true]").textContent, "741");
});

test("Excel preview stays local to opened results and closing results clears it", async t => {
  const data = { headers: ["Item", "Qty"], rows: [["<b>123</b>", 2], ["=1+2", 3]], sum_columns: ["Qty"] };
  const { click, calls, button, document } = await mount(t, command => command.action === "controls" ? runs :
    { ...results, outputs: [{ ...outputs[0], text: JSON.stringify(data) }, outputs[1]] });
  assert.ok(!button("Review Excel download"));
  await click("View results");
  assert.ok(!button("Download Excel workbook"));
  await click("Review Excel download");
  const panel = document.querySelector('[aria-label="Excel preview"]');
  assert.match(panel.textContent, /2 data rows · 2 columns/);
  assert.deepEqual([...panel.querySelectorAll("td")].map(x => x.textContent), ["<b>123</b>", "2", "=1+2", "3", "", "5"]);
  assert.ok(!panel.querySelector("b,script,a,iframe"));
  let file;
  document.defaultView.HTMLAnchorElement.prototype.click = function () {
    file = { name: this.download, url: this.href };
  };
  await click("Download Excel workbook");
  assert.equal(file.name, "report.xlsx");
  const blob = await (await fetch(file.url)).blob();
  assert.equal(blob.type, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet");
  const bytes = new TextDecoder().decode(await blob.arrayBuffer());
  assert.ok(bytes.startsWith("PK") && bytes.includes("<v>5</v>") && bytes.includes("=1+2"));
  assert.ok(!bytes.includes("<f>"));
  assert.deepEqual(calls.map(cmd => cmd.action), ["controls", "run_results"]);
  await click("Hide results");
  await click("View results");
  assert.ok(!button("Download Excel workbook"));
});

test("public text fingerprints are optional and only valid on complete receipts", () => {
  const check = row => checkedPublicReads({ ...receipts, reads: [row] }, read.identity, publicTools);
  const complete = receipts.reads[1];
  const text_sha256 = "a".repeat(64);
  assert.ok(check(complete));
  assert.ok(check({ ...complete, text_sha256 }));
  assert.equal(check({ ...partial, text_sha256 }), null);
  for (const value of [null, undefined, 7, [text_sha256], text_sha256.toUpperCase(), text_sha256.slice(1)])
    assert.equal(check({ ...complete, text_sha256: value }), null);
  assert.equal(check({ ...complete, text_sha256, content: "private" }), null);
});

test("Excel compares only copied source lines against selected local receipts without sharing the workbook", async t => {
  const data = { headers: ["Heading", "Source", "Derived"], rows: [["Bern", "Zürich", 7], ["Bern", "Biel", 999]] };
  const source = "Bern\nZürich\nBiel";
  const bytes = Buffer.byteLength(source);
  const fingerprint = text => createHash("sha256").update(text).digest("hex");
  const receipt = { tool: publicTool.tool, truncated: false, total_bytes: bytes, returned_bytes: bytes,
    text_sha256: fingerprint(source) };
  let reply = { ...receipts, reads: [partial, receipt] };
  const { calls, click, button, edit, document, text } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, public_read_tools: publicTools };
    if (command.action === "run_results") return { ...results, outputs: [{ ...outputs[0], text: JSON.stringify(data) }, outputs[1]] };
    if (reply instanceof Error) throw reply;
    return reply;
  });
  const compare = "Compare source lines";
  const selector = '[aria-label="Compare workbook source"] select';
  async function check() {
    await click(compare);
    for (let i = 0; i < 100 && button(compare)?.disabled; i++) {
      await act(async () => new Promise(resolve => setTimeout(resolve, 5)));
    }
    assert.ok(!button(compare).disabled && button("Download Excel workbook"));
    assert.deepEqual(calls.at(-1), { action: "public_read_fingerprints", identity: read.identity });
  }
  await click("View results");
  await click("Review Excel download");
  assert.ok(button(compare).disabled);
  await edit(selector, read.identity);
  assert.equal(calls.length, 2);
  await check();
  assert.match(text(), /Exact source text match for analyst:main · learn_docs/);
  assert.match(text(), /Compared 1 of 2.*Earlier history was outside this check/);
  assert.match(text(), /different run.*other columns/);
  assert.ok(!text().includes(receipt.text_sha256));
  await edit(selector, expandedTool.identity);
  assert.doesNotMatch(text(), /Exact source text match/);
  await edit(selector, read.identity);
  for (const changed of [{ text_sha256: fingerprint("Bern\nBiel\nZürich") }, { total_bytes: bytes + 1, returned_bytes: bytes + 1 }]) {
    reply = { ...receipts, reads: [{ ...receipt, ...changed }] };
    await check();
    assert.match(text(), /No exact match/);
  }
  reply = receipts;
  await check();
  assert.match(text(), /No complete public read/);
  for (reply of [{ ...receipts, identity: "private" }, new Error("private response")]) {
    await check();
    assert.match(text(), /Source comparison unavailable/);
    assert.doesNotMatch(document.querySelector('[aria-label="Compare workbook source"]').textContent, /private/);
  }
  await click("Close preview");
  assert.ok(!button(compare));
  await click("Review Excel download");
  assert.equal(document.querySelector(selector).value, "");
  assert.doesNotMatch(text(), /Source comparison unavailable/);
});

const extraction = {
  lines: [
    { id: "00031", original: "Zürich 12.5 then -3 and -3", numbers: ["12.5", "-3", "-3"] },
    { id: "00033", original: "=Total is 7", numbers: ["7"] },
  ],
  gaps: [],
};
const numberHeaders = ["ID", "Original", "Value"];
const correctRows = extraction.lines.flatMap(line => line.numbers.map(token => [line.id, line.original, Number(token)]));

async function numberPreview(t, rows, source = extraction, snapshot = runs, sum_columns = []) {
  const ui = await mount(t, command => command.action === "controls" ? snapshot : { ...results,
    outputs: [{ ...outputs[0], text: JSON.stringify(source) },
      { ...outputs[1], text: JSON.stringify({ headers: numberHeaders, rows, sum_columns }) }] });
  await ui.click("View results");
  const previews = [...ui.document.querySelectorAll("button")].filter(b => b.textContent === "Review Excel download");
  await act(async () => previews[1].click());
  return ui;
}

test("Excel holds a writer’s mismatched table for review and downloads exactly the chosen rebuild", async t => {
  const wrong = correctRows.map(([id, , value]) => [id, String(value), value]);
  const { click, button, document, calls, text } = await numberPreview(t, wrong);
  const cells = () => [...document.querySelectorAll(".workbook-preview td")].map(td => td.textContent);
  assert.match(text(), /First difference at row 1 in Original/);
  assert.ok(button("Download Excel workbook").disabled);
  assert.deepEqual(cells(), wrong.flat().map(String));
  await click("Review rebuilt table");
  assert.deepEqual(cells(), correctRows.flat().map(String));
  await click("Show member table");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Review rebuilt table");
  let url;
  document.defaultView.HTMLAnchorElement.prototype.click = function () { url = this.href; };
  await click("Download Excel workbook");
  const bytes = new TextDecoder().decode(await (await fetch(url)).arrayBuffer());
  assert.equal(bytes.split("Zürich 12.5 then -3 and -3").length - 1, 3);
  assert.ok(bytes.includes("00031") && bytes.includes("=Total is 7") && !bytes.includes("<f>"));
  assert.deepEqual(calls.map(cmd => cmd.action), ["controls", "run_results"]);
});

test("Excel distinguishes agreement between members from a check of pasted evidence", async t => {
  const { click, edit, button, document, calls, text } = await numberPreview(t, correctRows);
  const input = '[aria-label="Check number table"] textarea';
  assert.match(text(), /All rows match the reader’s extract/);
  assert.ok(!button("Download Excel workbook").disabled);
  await edit(input, "042\tBonus 4");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Check pasted messages");
  assert.match(text(), /First difference at row 1 in ID/);
  await click("Review rebuilt table");
  assert.match(text(), /Showing rows rebuilt from the pasted messages/);
  assert.equal(document.querySelector(".workbook-preview td").textContent, "042");
  await edit(input, "bad input");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Check pasted messages");
  assert.ok(button("Download Excel workbook").disabled && !button("Review rebuilt table"));
  await click("Clear messages");
  assert.match(text(), /All rows match the reader’s extract/);
  assert.equal(document.querySelector(".workbook-preview td").textContent, "00031");
  await edit(input, "00031\tZürich 12.5 then -3 and -3\n00033\t=Total is 7");
  await click("Check pasted messages");
  assert.match(text(), /All rows match the pasted messages/);
  await click("Close preview");
  assert.ok(!document.querySelector(input));
  assert.deepEqual(calls.map(cmd => cmd.action), ["controls", "run_results"]);
});

test("Excel ignores an unrelated step from the same run", async t => {
  const flow = controls.workflows.briefing;
  const steps = flow.steps.map(s => ({ ...s, receives_outputs_from: [] }));
  const { text, button } = await numberPreview(t, correctRows, extraction,
    { ...runs, workflows: { briefing: { ...flow, steps } } });
  assert.match(text(), /Unchecked member table/);
  assert.ok(!button("Download Excel workbook").disabled);
});

test("Excel refuses a partial reader message and accepts independent pasted evidence", async t => {
  const { click, edit, button, text } = await numberPreview(t, correctRows, { ...extraction, gaps: ["unavailable"] });
  assert.ok(button("Download Excel workbook").disabled);
  assert.match(text(), /reader reported gaps/);
  await edit('[aria-label="Check number table"] textarea', "00031\tZürich 12.5 then -3 and -3");
  await click("Check pasted messages");
  assert.match(text(), /Expected 3 rows and found 4/);
  await click("Review rebuilt table");
  assert.ok(!button("Download Excel workbook").disabled);
});

test("Excel compares the data rows, preserves the chosen rebuild across renders and recomputes totals", async t => {
  const { click, edit, button, document } = await numberPreview(t, correctRows.slice(0, 1), extraction, runs, ["Value"]);
  assert.ok(button("Download Excel workbook").disabled);
  await click("Review rebuilt table");
  await edit('[aria-label="Recent workflow runs"] input[type="search"]', "abc");
  assert.ok(!button("Download Excel workbook").disabled);
  assert.equal(document.querySelector(".workbook-preview tr:last-child td:last-child").textContent, "13.5");
});

test("run and schedule reviews show the host's Slack page bound even for startup reads", async t => {
  const { click, edit, document, calls } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, reads: [] };
    if (command.action === "cancel") return { message: "Cancelled." };
    const daily = command.action === "daily";
    const offer = daily ? dailyOffer(command) : oneTimeOffer(command);
    offer.details.slack_page = { member: read.identity, limit: daily ? 37 : 1 };
    return offer;
  });
  const reviewText = () => document.querySelector('[aria-label="Host review"]').textContent;
  await click("Review one-time run");
  assert.match(reviewText(), /If analyst:main reads Slack, each read requests one page of up to 1 recent message\./);
  assert.match(reviewText(), /Older messages and thread replies may be missing/);
  assert.doesNotMatch(reviewText(), /A daily run can miss/);
  await click("Cancel");
  await edit('input[type="time"]', "03:30");
  await click("Review daily schedule");
  assert.match(reviewText(), /up to 37 recent messages/);
  assert.match(reviewText(), /A daily run can miss messages or repeat/);
  assert.ok(calls.every(command => !Object.hasOwn(command, "slack_page")));
});

test("workflow review rejects malformed Slack limits and unrelated members", () => {
  const command = { action: "run_once", flow: "briefing" };
  const offer = oneTimeOffer(command);
  const page = { member: read.identity, limit: 100 };
  const check = slack_page => checkedReview({ ...offer, details: { ...offer.details, slack_page } }, command, controls);
  assert.ok(check(page));
  for (const invalid of [null, {}, [], { ...page, member: "absent:main" }, { ...page, channel: "extra" },
    ...[0, 101, 0.5, "50", true, null].map(limit => ({ ...page, limit }))]) {
    assert.throws(() => check(invalid), /Nothing was confirmed/);
  }
});

async function reviewExtract(t, text) {
  const ui = await mount(t, command => command.action === "controls" ? runs :
    { ...results, outputs: [{ ...outputs[0], text }, outputs[1]] });
  await ui.click("View results");
  await ui.click("Review Excel download");
  return ui;
}

const markdownSequence = "| Sequence | Value |\n|---|---|\n| 1 | 307 |\n| 2 | 215 |\n| 3 | -11 |\n| 4 | 307 |";

test("Excel requires a format choice and keeps Markdown numbers in their original row order", async t => {
  const { click, button, document, calls } = await reviewExtract(t, markdownSequence);
  assert.ok(!button("Download Excel workbook"));
  await click("Review table columns");
  const table = document.querySelector(".workbook-preview table");
  assert.deepEqual([...table.querySelectorAll("th")].map(cell => cell.textContent), ["Sequence", "Value"]);
  const values = ["307", "215", "-11", "307"];
  assert.deepEqual([...table.querySelectorAll("tbody tr")].map(row =>
    [...row.querySelectorAll('td[data-numeric="true"]')].map(cell => cell.textContent)),
    values.map((value, i) => [String(i + 1), value]));
  let url;
  document.defaultView.HTMLAnchorElement.prototype.click = function () { url = this.href; };
  await click("Download Excel workbook");
  const bytes = new TextDecoder().decode(await (await fetch(url)).arrayBuffer());
  values.forEach((value, i) => assert.ok(bytes.includes(`<c r="B${i + 2}"><v>${value}</v></c>`)));
  assert.deepEqual(calls.map(cmd => cmd.action), ["controls", "run_results"]);
});

test("Excel can keep the original Markdown lines as text and forgets the choice on close", async t => {
  const { click, button, document } = await reviewExtract(t, markdownSequence);
  await click("Review reply as text");
  const table = document.querySelector(".workbook-preview table");
  assert.deepEqual([...table.querySelectorAll("th")].map(cell => cell.textContent), ["Source"]);
  assert.deepEqual([...table.querySelectorAll('td[data-numeric="false"]')].map(cell => cell.textContent),
    markdownSequence.split("\n"));
  await click("Close preview");
  assert.ok(!document.querySelector('[aria-label="Excel preview"]'));
  await click("Review Excel download");
  assert.ok(button("Review reply as text") && button("Review table columns"));
  assert.ok(!button("Download Excel workbook"));
});

test("Excel checks a parsed Markdown number table against pasted messages before downloading", async t => {
  const reply = "| ID | Original | Value |\n|---|---|---|\n| 035 | Count 9 | 7 |";
  const { click, button, document, edit, text } = await reviewExtract(t, reply);
  await click("Review table columns");
  await edit('[aria-label="Check number table"] textarea', "035\tCount 9");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Check pasted messages");
  assert.match(text(), /First difference at row 1 in Value/);
  assert.ok(button("Download Excel workbook").disabled);
  await click("Review rebuilt table");
  assert.deepEqual([...document.querySelectorAll(".workbook-preview td")].map(cell => cell.textContent),
    ["035", "Count 9", "9"]);
  assert.ok(!button("Download Excel workbook").disabled);
});

test("a reader alone can supply Excel rows without certifying its own extract", async t => {
  const { click, button, document, calls, text, edit } = await reviewExtract(t, JSON.stringify(extraction));
  const cells = () => [...document.querySelectorAll(".workbook-preview td")].map(td => td.textContent);
  assert.ok(!button("Download Excel workbook"));
  await click("Review reply as text");
  assert.deepEqual(cells(), [JSON.stringify(extraction)]);
  await click("Close preview");
  await click("Review Excel download");
  await click("Review number table");
  assert.deepEqual(cells(), correctRows.flat().map(String));
  assert.match(text(), /No independent check yet/);
  assert.match(text(), /older messages and thread replies/);
  assert.doesNotMatch(text(), /All rows match/);
  let url;
  document.defaultView.HTMLAnchorElement.prototype.click = function () { url = this.href; };
  await click("Download Excel workbook");
  const bytes = new TextDecoder().decode(await (await fetch(url)).arrayBuffer());
  assert.equal(bytes.split("<v>-3</v>").length - 1, 2);
  assert.ok(bytes.includes("00031") && bytes.includes("=Total is 7") && !bytes.includes("<f>"));
  await edit('[aria-label="Check number table"] textarea', "035\tCount 9");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Check pasted messages");
  assert.match(text(), /extracted table differs from the pasted messages/);
  assert.ok(button("Download Excel workbook").disabled);
  await click("Review rebuilt table");
  assert.deepEqual(cells(), ["035", "Count 9", "9"]);
  await click("Show extracted table");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Close preview");
  await click("Review Excel download");
  assert.ok(button("Review number table") && !button("Download Excel workbook"));
  assert.deepEqual(calls.map(cmd => cmd.action), ["controls", "run_results"]);
});

test("a long single-line extract can fit in separate Excel cells even if its JSON cannot", async t => {
  const lines = Array.from({ length: 80 }, () => extraction.lines[1]);
  const { click, button, text } = await reviewExtract(t, JSON.stringify({ lines, gaps: [] }));
  assert.match(text(), /raw reply is too large/);
  assert.ok(!button("Download Excel workbook"));
  await click("Review number table");
  assert.match(text(), /80 data rows/);
  await click("Next rows");
  assert.match(text(), /Rows 11–20/);
  assert.ok(!button("Download Excel workbook").disabled);
});

test("reported gaps leave only the original text export", async t => {
  const raw = JSON.stringify({ ...extraction, gaps: ["more messages"] });
  const { text, document, button } = await reviewExtract(t, raw);
  assert.match(text(), /reader reported gaps/);
  assert.ok(!button("Review number table"));
  assert.equal(document.querySelector(".workbook-preview td").textContent, raw);
});

test("building from the selected extract does not treat earlier steps as its source", async t => {
  const { click, button, document, text } = await mount(t, command => command.action === "controls" ? runs :
    { ...results, outputs: [{ ...outputs[0], text: '{"lines":["unrelated"]}' },
      { ...outputs[1], text: JSON.stringify(extraction) }] });
  await click("View results");
  const previews = [...document.querySelectorAll("button")].filter(b => b.textContent === "Review Excel download");
  await act(async () => previews[1].click());
  await click("Review number table");
  assert.match(text(), /Earlier steps were not checked/);
  assert.match(text(), /No independent check yet/);
  assert.ok(!button("Download Excel workbook").disabled && !button("Review rebuilt table"));
});

test("the stop preview shows full counts even when recent history excludes earlier revisions", () => {
  const step = { member: "lead:main", step: "lookup", receives_outputs_from: [] };
  const workflows = { report: { definition_digest: "a".repeat(64), all_steps_receive_parameters: true, steps: [step] } };
  const input = { reads: [], workflows, schedules: [], runs_complete: false, runs: [{
    run_id: "1", flow: "report", status: "running", created_at: "2026-12-18T10:00:00Z", completed_at: null,
    steps: [{ ...step, status: "dispatched" }], params: "private task",
  }] };
  const snapshot = patch => stopActivity(checkedControls({ ...input, ...patch }));
  const counts = { pending: 2, running: 3 };
  assert.deepEqual(snapshot({ workflow_activity: counts }),
    { ...counts, known: true, saved: 0, outdated: 0, next: null });
  for (const value of [undefined, null, {}, 0, { ...counts, running: 0 }, { ...counts, pending: -1 },
    { ...counts, pending: 1.5 }, { ...counts, running: Number.MAX_SAFE_INTEGER + 1 },
    { ...counts, pending: "3" }, { ...counts, private: "private task" }]) {
    assert.deepEqual(snapshot({ workflow_activity: value }),
      { pending: 0, running: 1, known: false, saved: 0, outdated: 0, next: null });
  }
  assert.equal(snapshot({ workflow_activity: counts, runs_complete: true }).known, false);
  const idle = { runs: [], runs_complete: true };
  assert.equal(snapshot(idle).known, false);
  assert.equal(snapshot({ ...idle, workflow_activity: { pending: 0, running: 0 } }).known, true);
  assert.equal(stopActivity(null), null);
});

test("the stop preview counts stale schedules and displays only the earliest reported current run", () => {
  const row = { current: true, phase: "active", flow: "report", params_json: "private" };
  const schedules = [
    { ...row, id: "a", next_due_at_utc: "2026-12-20T17:00:00Z" },
    { ...row, id: "b", next_due_at_utc: "2026-12-20T08:00:00Z", current: false },
    { ...row, id: "c", next_due_at_utc: "2026-12-20T12:00:00Z" },
    { ...row, id: "d", next_due_at_utc: null },
    { ...row, id: "e", next_due_at_utc: "unknown" },
    { ...row, id: "f", next_due_at_utc: "2026-12-20T06:00:00Z", phase: "paused" },
    { ...row, id: "g", next_due_at_utc: "2026-12-20T07:00:00" },
  ];
  assert.deepEqual(stopActivity(checkedControls({ reads: [], workflows: {}, schedules })),
    { pending: 0, running: 0, known: false, saved: 7, outdated: 1,
      next: { flow: "report", at: "2026-12-20T12:00:00Z" } });
});

const runningLead = { name: "com.example.maps/maps", version: "1.0", endpoint: "https://maps.example.com/mcp" };
const runningPackage = { name: runningLead.name, version: runningLead.version,
  archive_url: "https://releases.example.org/maps.mcpb", archive_sha256: "3".repeat(64) };

test("running registry shows packages and servers with one charge per page and keeps only the chosen release", async t => {
  const selections = [];
  const first = { action: "registry", keyword: "maps", confirm: "search" };
  const after = "a".repeat(64);
  const changed = { ...runningPackage, archive_sha256: "4".repeat(64) };
  const { calls, click, text, edit, document, button } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, missing_reads: [missing], registry_remaining: 2 };
    return command.after ? { registry_remaining: 0, listings: [runningLead], packages: [runningPackage, changed] }
      : { registry_remaining: 1, listings: [], packages: [runningPackage], next_after: after };
  }, false, scope => selections.push(scope));
  await edit(".colony-running-registry input", "maps");
  await click("Search public registry for “maps”");
  assert.doesNotMatch(text(), /No new eligible/);
  assert.ok(text().includes(runningPackage.archive_url) && !button("Keep for setup"));
  await click("Load more");
  assert.ok(button("Search public registry for “maps”").disabled);
  assert.ok(text().includes(runningLead.endpoint) && button("Keep for setup"));
  const packages = [...document.querySelectorAll("button")].filter(b => b.textContent === "Keep package for setup");
  assert.equal(packages.length, 2);
  await act(async () => packages[1].click());
  assert.deepEqual(selections, []);
  assert.ok(text().includes(changed.archive_sha256) && !text().includes(runningPackage.archive_sha256));
  await click("Refresh");
  await click("Review stop for setup");
  await click("Remove package");
  await click("Review stop for setup");
  assert.deepEqual(selections, [{ ...missing, registryLead: changed }, missing]);
  assert.deepEqual(calls, [{ action: "controls" }, first, { ...first, after }, { action: "controls" }]);
});

test("running registry rejects malformed package pages without offering a package for setup", async t => {
  let packages;
  const { click, text, edit, button } = await mount(t, command => command.action === "controls"
    ? { ...runs, missing_reads: [missing], registry_remaining: 8 }
    : { registry_remaining: 7, listings: [], packages }, false, () => assert.fail("unexpected stop"));
  for (packages of [null, {}, Array(21).fill(runningPackage), [{ ...runningPackage, pin: runningPackage.archive_sha256 }],
    [{ ...runningPackage, archive_url: "https://releases.example.org/private-canary.mcpb?secret" }]]) {
    await edit(".colony-running-registry input", "maps");
    await click("Search public registry for “maps”");
    assert.match(text(), /could not confirm the public search/);
    assert.doesNotMatch(text(), /private-canary/);
    assert.ok(!button("Keep package for setup"));
    await click("Refresh");
  }
});

test("a running search keeps the chosen public listing local to the originating read", async t => {
  const selections = [];
  const first = { action: "registry", keyword: "maps", confirm: "search" };
  const after = "a".repeat(64);
  const { calls, click, text, edit, document, button } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, missing_reads: [missing], registry_remaining: 8 };
    if (command.action === "run_results") return withHint(hint);
    return command.after ? { registry_remaining: 6, listings: [runningLead] }
      : { registry_remaining: 7, listings: [], next_after: after };
  }, false, scope => selections.push(scope));
  await click("View results");
  const selector = '[aria-label="Suggested service read"] .colony-running-registry input';
  assert.equal(document.querySelector(selector).value, "");
  await edit(selector, "maps");
  await click("Search public registry for “maps”");
  assert.ok(text().includes("7 remaining") && text().includes(hint.public_search));
  await click("Load more");
  await click("Keep for setup");
  assert.ok(text().includes("6 remaining") && text().includes(runningLead.endpoint));
  assert.deepEqual(selections, []);
  await click("Review stop for setup");
  await click("Review stop for suggested read");
  assert.deepEqual(selections, [missing, { ...hint, registryLead: runningLead }]);
  await click("Remove address");
  await click("Review stop for suggested read");
  assert.deepEqual(selections.at(-1), hint);
  assert.deepEqual(calls, [{ action: "controls" }, { action: "run_results", run_id: run.run_id }, first, { ...first, after }]);
  await click("Hide results");
  assert.ok(!text().includes(runningLead.endpoint) && !button("Keep for setup"));
});

test("a kept address cannot cross changed search suggestions or an explicit hide", async t => {
  let current = hint;
  const { click, text, edit } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, missing_reads: [missing], registry_remaining: 8 };
    if (command.action === "run_results") return withHint(current);
    return { registry_remaining: 7, listings: [runningLead] };
  }, false, () => assert.fail("unexpected setup"));
  await click("View results");
  await edit('[aria-label="Suggested service read"] .colony-running-registry input', "maps");
  await click("Search public registry for “maps”");
  await click("Keep for setup");
  assert.ok(text().includes(runningLead.endpoint));
  await click("Refresh");
  current = { ...hint, public_search: "Different service" };
  await click("View results");
  assert.ok(!text().includes(runningLead.endpoint));
  await click("Hide results");
  current = hint;
  await click("View results");
  assert.ok(!text().includes(runningLead.endpoint));
});

test("running registry handles a failed request and malformed reply without sending the read", async t => {
  const responses = [{ registry_failed: true, registry_remaining: 3 },
    { registry_remaining: 2, listings: [{ ...runningLead, endpoint: "https://different.org/" }] }];
  const { calls, edit, click, text, button, document } = await mount(t, command =>
    command.action === "controls" ? { ...runs, missing_reads: [missing], registry_remaining: 4 } : responses.shift(),
  false, () => assert.fail("Unexpected stop review"));
  await edit(".colony-running-registry input", "maps");
  await click("Search public registry for “maps”");
  assert.match(text(), /registry search failed/);
  assert.match(text(), /3 remaining/);
  await click("Search public registry for “maps”");
  assert.match(text(), /could not confirm the public search/);
  assert.ok(!button("Keep for setup") && !document.querySelector(".colony-running-registry"));
  assert.ok(button("Review stop for setup"));
  await click("Refresh");
  assert.equal(document.querySelector(".colony-running-registry input").value, "");
  assert.deepEqual(calls.map(row => row.action), ["controls", "registry", "registry", "controls"]);
});
async function keepForPreview(t, respond, supported = true, lead = runningLead) {
  const selections = [];
  const ui = await mount(t, command => {
    if (command.action === "controls") return { ...runs, missing_reads: [missing], registry_remaining: 8,
      ...(supported && { preview_public: supported }) };
    if (command.action === "run_results") return withHint(hint);
    if (command.action === "registry") return { registry_remaining: 7, listings: [lead] };
    return respond(command);
  }, false, scope => selections.push(scope));
  await ui.click("View results");
  await ui.edit('[aria-label="Suggested service read"] .colony-running-registry input', "maps");
  await ui.click("Search public registry for “maps”");
  await ui.click("Keep for setup");
  return { ...ui, selections };
}

const preview = '[aria-label="Preview public tools"]';
const listMaps = "List tools at maps.example.com";
const previewCommand = { action: "discover", url: runningLead.endpoint, confirm: "inspect maps.example.com" };
const mapListing = { inventory_id: "f2fe0895-f6c6-4600-bfe0-b1bd133943f8", url: runningLead.endpoint, operations: ["maps.lookup", "maps.routes"] };
const mapDetails = { url: runningLead.endpoint, operation: "maps.lookup", description: "Official <i>maps</i>",
  definition_sha256: "a".repeat(64), input_schema: { type: "object", properties: { query: { type: "string" } } } };

test("preview a kept public service while running and carry only the address through the stop review", async t => {
  const { click, edit, button, document, text, calls, selections } = await keepForPreview(t, command =>
    command.action === "discover" ? mapListing : mapDetails);
  assert.ok(button(listMaps).disabled);
  await edit(preview + " input", "inspect another.example.com");
  assert.ok(button(listMaps).disabled);
  assert.equal(calls.length, 3);
  await edit(preview + " input", previewCommand.confirm);
  await click(listMaps);
  assert.ok(button(listMaps).disabled);
  assert.ok(button("Preview tool definition").disabled);
  await edit(preview + " select", mapDetails.operation);
  await click("Preview tool definition");
  assert.ok(text().includes(mapDetails.description) && text().includes(mapDetails.definition_sha256));
  assert.equal(document.querySelector(preview + " i") === null, true);
  assert.equal(button("Preview tool definition") === undefined, true);
  assert.ok(button("Hide results") && !selections.length);
  assert.deepEqual(calls.slice(3), [previewCommand, { action: "inspect", url: runningLead.endpoint, operation: "maps.lookup", inventory_id: mapListing.inventory_id }]);
  await click("Review stop for suggested read");
  assert.deepEqual(selections, [{ ...hint, registryLead: runningLead }]);
  await click("Remove address");
  assert.ok(!text().includes(mapDetails.description) && !button(listMaps));
});

test("a preview needs the running host's explicit capability", async t => {
  const { button, calls } = await keepForPreview(t, () => assert.fail(), "true");
  assert.ok(!button(listMaps) && button("Remove address"));
  assert.equal(calls.length, 3);
});

test("stale, failed or unrelated previews cannot replace a kept address or leak a response", async t => {
  const replies = [
    { ...mapListing, url: "https://elsewhere.example.com" },
    { ...mapListing, inventory_id: undefined },
    { ...mapListing, inventory_id: "stale" },
    { ...mapListing, operations: ["maps.lookup", "maps.lookup"] },
    { ...mapListing, operations: ["<script>"] },
    mapListing, { ...mapDetails, operation: "maps.routes" },
    mapListing, { ...mapDetails, definition_sha256: "unknown" },
    mapListing, new Error("private host failure"),
  ];
  const { click, edit, text, button, document } = await keepForPreview(t, () => {
    const result = replies.shift();
    if (result instanceof Error) throw result;
    return result;
  });
  while (replies.length) {
    await edit(preview + " input", previewCommand.confirm);
    await click(listMaps);
    if (document.querySelector(preview + " select")) {
      await edit(preview + " select", mapDetails.operation);
      await click("Preview tool definition");
    }
    assert.ok(text().includes("Could not verify the public preview"));
    assert.ok(!text().includes("private host failure") && !text().includes(mapDetails.description));
    assert.ok(button(listMaps).disabled && button("Remove address") && button("Hide results"));
  }
});

test("running Slack leads point to account setup instead of offering a public preview", async t => {
  const lead = { name: "com.slack/slack", version: "1.0", endpoint: "https://mcp.slack.com/mcp" };
  const { text, button, calls } = await keepForPreview(t, () => assert.fail(), true, lead);
  assert.ok(text().includes("Slack channel history") && !button("List tools at mcp.slack.com"));
  assert.equal(calls.length, 3);
});

test("a public contact limit explains why searching again cannot help", async t => {
  const { edit, click, text } = await keepForPreview(t, () => ({
    error: "This colony has reached its limit of 8 public service contacts in 15 minutes.",
  }));
  await edit(preview + " input", previewCommand.confirm);
  await click(listMaps);
  assert.match(text(), /Wait up to 15 minutes/);
});

test("listing for another read retires the previous operation selector on the same server", async t => {
  let counter = 0;
  const { edit, click, document } = await keepForPreview(t, () => ({
    ...mapListing, inventory_id: mapListing.inventory_id.slice(0, -1) + (++counter),
  }));
  const upstream = '[aria-label="Suggested service read"] ' + preview;
  await edit(upstream + " input", previewCommand.confirm);
  await click(listMaps);
  assert.ok(document.querySelector(upstream + " select"));
  const local = '[aria-label="Optional reads awaiting setup"] ';
  await edit(local + ".colony-running-registry input", "maps");
  await click("Search public registry for “maps”");
  await click("Keep for setup");
  await edit(local + preview + " input", previewCommand.confirm);
  await act(async () => [...document.querySelectorAll(local + "button")].find(b => b.textContent === listMaps).click());
  assert.ok(document.querySelector(local + preview + " select"));
  assert.equal(document.querySelector(upstream + " select") === null, true);
});

test("a manual read can check a registry result while running, bound to the exact draft", async t => {
  const selections = [];
  const { click, edit, document, button, text, calls } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, missing_reads: [], registry_remaining: 8, preview_public: true };
    if (command.action === "run_results") return results;
    if (command.action === "registry") return { registry_remaining: 7, listings: [runningLead] };
    if (command.action === "discover") return mapListing;
    if (command.action === "inspect") return mapDetails;
    assert.fail(command.action);
  }, false, scope => selections.push(scope));
  const stop = "Review stop for new read";
  await click("View results");
  const draft = button(stop).closest("details");
  await act(async () => draft.querySelector("summary").click());
  const field = placeholder => `details[open] input[placeholder="${placeholder}"]`;
  await edit(field("documents.read"), "maps.read");
  await edit(field("learn-docs"), "routes");
  assert.ok(!draft.querySelector(".colony-running-registry"));
  await edit(field("fact-check"), "report");
  const search = "details[open] .colony-running-registry input";
  assert.equal(document.querySelector(search)?.value, "");
  await edit(search, "maps");
  await click("Search public registry for “maps”");
  await click("Keep for setup");
  await edit(preview + " input", previewCommand.confirm);
  await click(listMaps);
  await edit(preview + " select", mapDetails.operation);
  await click("Preview tool definition");
  assert.ok(text().includes(mapDetails.definition_sha256));
  assert.deepEqual(selections, []);
  await click(stop);
  const manual = { manual: true, identity: outputs[0].member, operation: "maps.read", resource: "routes", purpose: "report" };
  assert.deepEqual(selections, [{ ...manual, registryLead: runningLead }]);
  await edit(field("fact-check"), "other");
  await edit(field("fact-check"), "report");
  assert.equal(document.querySelector(search).value, "");
  assert.ok(!draft.textContent.includes(runningLead.endpoint));
  await click(stop);
  assert.deepEqual(selections.at(-1), manual);
  assert.deepEqual(calls.slice(2), [{ action: "registry", keyword: "maps", confirm: "search" }, previewCommand,
    { action: "inspect", url: runningLead.endpoint, operation: mapDetails.operation, inventory_id: mapListing.inventory_id }]);
});

const liveSnapshot = { ...runs, missing_reads: [missing], registry_remaining: 8, preview_public: true,
  live_public_reads: true, schedules: [{ id: "daily-map", flow: "briefing", current: true, phase: "active" }] };
const inspected = { ...mapDetails, inventory_id: mapListing.inventory_id };
const liveCommand = { action: "add_public_read", inventory_id: mapListing.inventory_id, url: mapDetails.url,
  operation: mapDetails.operation, definition_sha256: mapDetails.definition_sha256,
  member: missing.identity, read_operation: missing.operation, resource: missing.resource, purpose: missing.purpose,
  arguments_json: "{}", result_kib: "16" };
const liveButton = "Review public read for " + missing.identity;

function liveOffer({ action, operation, ...fields }) {
  return { review_id: "review-public", summary: "Review a new public read", details: {
    deployment: "digest", operation: action, raw_operation: operation, tool: "map_read", ...fields,
  } };
}

async function liveControls(t, { snapshot = liveSnapshot, output = results, inspection = inspected,
  offer = liveOffer, canStop = true, respond, savedRead = { url: mapDetails.url, public_result_kib: 64 } } = {}) {
  let current = snapshot;
  return mount(t, command => {
    const response = respond?.(command, current);
    if (response) return response;
    switch (command.action) {
      case "controls": return current;
      case "run_results": return output;
      case "registry": return { registry_remaining: 7, listings: [runningLead], packages: [runningPackage] };
      case "discover": return mapListing;
      case "inspect": return inspection;
      case "add_public_read": return offer(command);
      case "cancel": return { message: "Review canceled." };
      case "confirm":
        current = { ...current, missing_reads: [], reads: [{ ...read, ...missing, tool: "map_read",
          target: { kind: "tool", name: "map_read" }, public_read: savedRead }] };
        return { message: "Saved the optional read." };
      default: assert.fail(command.action);
    }
  }, false, canStop ? () => assert.fail("Unexpected stop review") : undefined);
}

async function inspectLive({ edit, click }, section = '[aria-label="Optional reads awaiting setup"]') {
  await edit(section + " .colony-running-registry input", "maps");
  await click("Search public registry for “maps”");
  await click("Keep for setup");
  await edit(preview + " input", previewCommand.confirm);
  await click(listMaps);
  await edit(preview + " select", mapDetails.operation);
  await click("Preview tool definition");
}

const verifyRead = ui => act(async () => ui.document.querySelector(preview + " input[type=checkbox]").click());

const finderSnapshot = { ...liveSnapshot, finder_models: ["team-model"], finder_providers: { "team-model": "openai" } };
const finderFields = { model: "team-model", need: "Find a public route map" };
const finderId = "eafeb21e-e6e1-4bff-91dc-4239ad9815b1";
const finderQuery = { action: "finder_query", review_id: finderId, confirm: "find" };
const finderInventory = { url: mapListing.url, inventory_id: mapListing.inventory_id };
const finderLead = { operation: mapDetails.operation, source: "https://maps.example.com/docs", provider: "Maps",
  rationale: "Reported by <i>Maps</i>", public_arguments: { query: "not from schema review" } };
const finderQuestion = mode => ({
  review_id: finderId, provider: "openai", mode, ...finderFields,
  ...(mode === "select" && { url: mapListing.url, operations: mapListing.operations }),
  ...(mode === "draft" && { operation: mapDetails.operation, definition_sha256: mapDetails.definition_sha256,
    input_schema_json: JSON.stringify(mapDetails.input_schema, null, 2) }),
});
const keywordHelp = "Suggest registry keywords", selectionHelp = "Help me choose an operation",
  draftingHelp = "Help me draft arguments";
const finderPanel = label => `[aria-label="${label}"]`;

async function openLiveFinder(ui, label, copy) {
  await ui.click(label);
  const form = ui.document.querySelector(finderPanel(label));
  const field = form.querySelector("input");
  assert.equal(form.querySelectorAll("select").length, 1);
  assert.equal(field.value, "");
  assert.ok(ui.button("Review Finder request").disabled);
  assert.match(form.textContent, /Web search is off/);
  if (copy) {
    await ui.click(copy);
    assert.equal(field.value, copy === "Reuse public request" ? finderFields.need : hint.public_search);
  }
  await ui.edit(field, finderFields.need);
  await ui.edit(form.querySelector("select"), finderFields.model);
  return form;
}

test("running Finder discloses each public question and copies only the chosen keyword, listed name and draft", async t => {
  const answers = [{ keywords: ["maps", "routes"] }, { lead: finderLead }, { public_arguments: { query: "roads" } }];
  const ui = await liveControls(t, { snapshot: finderSnapshot, canStop: false, output: withHint(hint), respond(command) {
    if (command.action === "finder_query") return answers.shift();
    if (command.action.startsWith("finder_")) return { finder: finderQuestion(command.mode ?? command.action.slice(7)) };
  } });
  const { click, calls, document, button, edit } = ui;
  await click("View results");
  const source = document.querySelector('[aria-label="Suggested service read"]');
  const form = await openLiveFinder(ui, keywordHelp, "Copy to public request");
  assert.ok(source.contains(form) && !source.querySelector("b"));
  assert.deepEqual(calls.map(c => c.action), ["controls", "run_results"]);
  await click("Review Finder request");
  assert.deepEqual(calls.at(-1), { action: "finder_preview", mode: "keywords", ...finderFields });
  const disclosure = () => source.querySelector('[aria-label="Finder request review"]');
  const payload = () => [...disclosure().querySelectorAll("pre")].map(node => node.textContent);
  assert.deepEqual(payload(), [finderFields.need]);
  assert.match(disclosure().textContent, /openai · team-model.*Provider charges may apply/s);
  assert.doesNotMatch(disclosure().textContent, /analyst|Calendar|check-dates|Untrusted server/);
  await click("Send to model");
  assert.deepEqual(calls.at(-1), finderQuery);
  const keyword = source.querySelector("details input");
  assert.equal(keyword.value, "");
  assert.ok(!button("Send to model"));
  await click("Copy “maps” to registry search");
  assert.ok(document.activeElement === keyword);
  assert.equal(keyword.value, "maps");
  assert.equal(document.querySelector('[aria-label="Optional reads awaiting setup"] input').value, "");
  assert.equal(calls.length, 4);
  await click("Search public registry for “maps”");
  await click("Keep for setup");
  assert.deepEqual(calls.at(-1), { action: "registry", keyword: "maps", confirm: "search" });
  await edit(preview + " input", previewCommand.confirm);
  await click(listMaps);
  await openLiveFinder(ui, selectionHelp, "Reuse public request");
  await click("Review Finder request");
  assert.deepEqual(calls.at(-1), { action: "finder_select", ...finderFields, ...finderInventory });
  assert.deepEqual(payload(), [finderFields.need, JSON.stringify({ url: mapListing.url, operations: mapListing.operations }, null, 2)]);
  assert.ok(!disclosure().textContent.includes(mapListing.inventory_id));
  await click("Send to model");
  assert.deepEqual(calls.at(-1), finderQuery);
  assert.ok(button("Preview tool definition").disabled && !source.querySelector("i"));
  assert.doesNotMatch(source.textContent, /not from schema review/);
  await click("Copy operation name");
  assert.equal(document.querySelector(preview + " select").value, mapDetails.operation);
  assert.equal(calls.length, 8);
  await click("Preview tool definition");
  await openLiveFinder(ui, draftingHelp, "Reuse public request");
  await click("Review Finder request");
  assert.deepEqual(calls.at(-1), { action: "finder_draft", ...finderFields, ...finderInventory,
    operation: mapDetails.operation, definition_sha256: mapDetails.definition_sha256 });
  assert.deepEqual(payload(), [finderFields.need, finderQuestion("draft").input_schema_json]);
  assert.match(disclosure().textContent, /Operation · maps.lookup.*Host verification only/s);
  assert.ok(disclosure().textContent.includes(mapDetails.definition_sha256));
  assert.doesNotMatch(disclosure().textContent, /Official|maps.example.com|analyst|check-dates/);
  await click("Send to model");
  assert.deepEqual(calls.at(-1), finderQuery);
  assert.ok(!button("Remove"));
  await click("Fill public arguments");
  const query = source.querySelector(".portable-daily-fields label:nth-of-type(3) input");
  assert.equal(query.value, "roads");
  assert.ok(!button(draftingHelp) && button(liveButton).disabled);
  await edit(query, "roads-2");
  assert.deepEqual(calls.map(row => row.action), ["controls", "run_results", "finder_preview", "finder_query",
    "registry", "discover", "finder_select", "finder_query", "inspect", "finder_draft", "finder_query"]);
  await verifyRead(ui);
  await click(liveButton);
  assert.deepEqual(calls.at(-1), { ...liveCommand, arguments_json: '{"query":"roads-2"}' });
  assert.ok(button("Add public read"));
});

test("running Finder keeps alternate keywords after an empty search without replacing manual edits", async t => {
  const ui = await liveControls(t, { snapshot: finderSnapshot, respond(command) {
    if (command.action === "finder_preview") return { finder: finderQuestion("keywords") };
    if (command.action === "finder_query") return { keywords: ["maps", "routes", "travel"] };
    if (command.action === "registry") return command.keyword === "maps"
      ? { listings: [], registry_remaining: 7 } : { listings: [runningLead], registry_remaining: 6 };
  } });
  const { click, edit, button, document, calls } = ui;
  await openLiveFinder(ui, keywordHelp);
  await click("Review Finder request");
  await click("Send to model");
  const keyword = document.querySelector(".colony-running-registry details input");
  await click("Copy “travel” to registry search");
  await act(async () => keyword.closest("details").querySelector("summary").click());
  await click("Copy “maps” to registry search");
  assert.ok(keyword.closest("details").open && document.activeElement === keyword);
  await click("Search public registry for “maps”");
  assert.match(ui.text(), /No new eligible servers or packages/);
  await click("Copy “routes” to registry search");
  assert.equal(keyword.value, "routes");
  assert.ok(document.activeElement === keyword && !button("Keep for setup"));
  assert.doesNotMatch(ui.text(), /No new eligible/);
  assert.equal(calls.length, 4);
  await click("Search public registry for “routes”");
  assert.ok(button("Keep for setup") && button("Copy “travel” to registry search"));
  await edit(keyword, "manual");
  assert.ok(!button("Copy “travel” to registry search") && button("Search public registry for “manual”"));
  assert.deepEqual(calls.slice(1), [{ action: "finder_preview", mode: "keywords", ...finderFields }, finderQuery,
    { action: "registry", keyword: "maps", confirm: "search" }, { action: "registry", keyword: "routes", confirm: "search" }]);
});

test("running Finder requires explicit live controls and a usable team route, leaving manual search available", async t => {
  let snapshot = liveSnapshot;
  const { click, button, calls } = await mount(t, () => snapshot, false, () => assert.fail());
  assert.ok(!button(keywordHelp) && button("Search public registry"));
  for (const change of [{ live_public_reads: false }, { preview_public: "true" }, { finder_models: [] },
    { finder_models: ["team-model", "team-model"] }, { finder_providers: {} }, { finder_providers: { "team-model": " " } },
    { registry_remaining: 0 }]) {
    snapshot = { ...finderSnapshot, ...change };
    await click("Refresh");
    assert.ok(!button(keywordHelp) && button("Search public registry"));
  }
  snapshot = finderSnapshot;
  await click("Refresh");
  assert.ok(button(keywordHelp) && calls.every(row => row.action === "controls"));
});

test("running Finder rejects different disclosures, mixed suggestions and names outside this inventory", async t => {
  let reply;
  const ui = await liveControls(t, { snapshot: finderSnapshot, respond(command) {
    if (command.action.startsWith("finder_")) return reply;
  } });
  const { click, edit, button, calls, document } = ui;
  async function refuse(mode, changes) {
    await openLiveFinder(ui, { keywords: keywordHelp, select: selectionHelp, draft: draftingHelp }[mode]);
    for (const change of changes) {
      reply = { finder: { ...finderQuestion(mode), ...change } };
      await click("Review Finder request");
      assert.ok(!button("Send to model"));
      assert.match(ui.text(), /Could not verify the Finder request/);
    }
  }
  async function reject(mode, result) {
    reply = { finder: finderQuestion(mode) };
    await click("Review Finder request");
    reply = result;
    await click("Send to model");
    assert.ok(!button("Send to model") && !button("Copy operation name") && !button("Fill public arguments"));
    assert.match(ui.text(), /no usable suggestion.*If the listing expired, list the tools again/);
  }
  await refuse("keywords", [{ provider: "other" }, { model: "other" }, { mode: "web" }, { need: "another request" },
    { review_id: "invalid" }, { context: "extra" }]);
  await reject("keywords", { keywords: ["maps"], lead: finderLead });
  await reject("keywords", { keywords: ["maps", "bad keyword"] });
  assert.ok(!button("Copy “maps” to registry search"));
  await edit(".colony-running-registry details input", "manual");
  assert.ok(!button("Close Finder"));
  await click("Search public registry for “manual”");
  await click("Keep for setup");
  await edit(preview + " input", previewCommand.confirm);
  await click(listMaps);
  await refuse("select", [{ url: "https://different.org/" }, { operations: [...mapListing.operations].reverse() }]);
  await reject("select", { lead: { ...finderLead, operation: "maps.unlisted" } });
  await reject("select", { lead: finderLead, public_arguments: {} });
  assert.ok(button("Preview tool definition").disabled);
  await edit(preview + " > label select", mapDetails.operation);
  assert.ok(!button("Close Finder"));
  await click("Preview tool definition");
  await refuse("draft", [{ definition_sha256: "e".repeat(64) }, { operation: "maps.routes" }, { input_schema_json: "{}" }]);
  await reject("draft", { public_arguments: { query: 3 } });
  reply = { finder: finderQuestion("draft") };
  await click("Review Finder request");
  reply = { public_arguments: { query: "valid" } };
  await click("Send to model");
  assert.ok(button("Fill public arguments"));
  await click("Add argument");
  assert.ok(!button("Fill public arguments") && !button(draftingHelp));
  assert.equal(document.querySelector(preview + " .portable-daily-fields input").value, "");
  assert.ok(calls.every(row => ["controls", "registry", "discover", "inspect", "finder_preview", "finder_select",
    "finder_draft", "finder_query"].includes(row.action)));
});

test("running Finder keeps one review in its originating editor and drops stale or failed requests", async t => {
  let finish;
  const repeated = { finder: finderQuestion("keywords") };
  const ui = await liveControls(t, { snapshot: finderSnapshot, output: withHint(hint), respond(command) {
    if (command.action === "finder_preview") return repeated;
    if (command.action === "finder_query") return new Promise(resolve => { finish = resolve; });
  } });
  const { click, edit, button, calls, document } = ui;
  await click("View results");
  const first = await openLiveFinder(ui, keywordHelp);
  await click("Review Finder request");
  assert.ok(first.contains(button("Send to model")));
  await click(keywordHelp);
  const second = document.querySelector('[aria-label="Optional reads awaiting setup"] ' + finderPanel(keywordHelp));
  await edit(second.querySelector("input"), finderFields.need);
  await edit(second.querySelector("select"), finderFields.model);
  await click("Review Finder request");
  assert.ok(second.contains(button("Send to model")) && !first.querySelector('[aria-label="Finder request review"]'));
  await edit(second.querySelector("input"), "Changed");
  await edit(second.querySelector("input"), finderFields.need);
  assert.ok(!button("Send to model"));
  await click("Review Finder request");
  await click("Send to model");
  assert.ok(!button("Send to model"));
  await edit(first.querySelector("input"), "Changed while waiting");
  await act(async () => finish({ keywords: ["maps"] }));
  assert.ok(!button("Copy “maps” to registry search"));
  await edit(first.querySelector("input"), finderFields.need);
  await click("Review Finder request");
  await click("Send to model");
  await act(async () => finish({ finder_error: "private diagnostic" }));
  assert.ok(!button("Send to model") && !ui.text().includes("private diagnostic"));
  await click("Review Finder request");
  await click("Refresh");
  assert.ok(!button("Send to model"));
  assert.deepEqual(calls.filter(row => row.action === "finder_query"), [finderQuery, finderQuery]);
});

test("running Finder discards a late preview when the manual read scope changes and changes back", async t => {
  let finish;
  const ui = await liveControls(t, {
    snapshot: { ...finderSnapshot, missing_reads: [] }, respond(command) {
      if (command.action === "finder_preview") return new Promise(resolve => { finish = resolve; });
    },
  });
  const { click, edit, button, calls } = ui;
  await click("View results");
  const manual = button("Review stop for new read").closest("details");
  const field = placeholder => manual.querySelector(`input[placeholder="${placeholder}"]`);
  await edit(field("documents.read"), "maps.read");
  await edit(field("learn-docs"), "routes");
  await edit(field("fact-check"), "report");
  await openLiveFinder(ui, keywordHelp);
  await click("Review Finder request");
  await edit(field("fact-check"), "other");
  await edit(field("fact-check"), "report");
  await act(async () => finish({ finder: finderQuestion("keywords") }));
  assert.ok(!button("Send to model") && button(keywordHelp));
  await click(keywordHelp);
  assert.equal(manual.querySelector(finderPanel(keywordHelp) + " input").value, "");
  assert.deepEqual(calls.map(c => c.action), ["controls", "run_results", "finder_preview"]);
});

test("replacing a retired read requires fresh inspection, binding and grant decisions", async t => {
  const old = { ...livePublic, ...missing };
  const snapshot = { ...liveSnapshot, reads: [old], missing_reads: [] };
  const ui = await liveControls(t, { snapshot, respond(command, current) {
    if (command.action === "retire_live_read") return { ...retirement, details: { ...retirement.details,
      read_operation: old.operation, resource: old.resource, purpose: old.purpose, source: publicSource } };
    if (command.action === "confirm" && command.review_id === retirement.review_id) {
      current.reads = [];
      current.missing_reads = [missing];
      return { message: "Read retired." };
    }
    if (command.action === "review") return { ...review, details: { ...review.details, read: current.reads[0] } };
    if (command.action === "confirm" && command.review_id === review.review_id) {
      current.reads = [{ ...current.reads[0], active: [grant] }];
      return { message: "Access granted." };
    }
  } });
  await ui.click("Review retirement");
  await ui.click("Retire read");
  assert.deepEqual(ui.calls, [{ action: "controls" }, retire, { action: "confirm", review_id: retirement.review_id },
    { action: "controls" }]);
  await inspectLive(ui);
  await verifyRead(ui);
  await ui.click(liveButton);
  assert.deepEqual(ui.calls.at(-1), liveCommand);
  await ui.click("Add public read");
  assert.deepEqual(ui.calls.slice(-2), [{ action: "confirm", review_id: "review-public" }, { action: "controls" }]);
  await ui.click("Review 10-minute grant");
  assert.deepEqual(ui.calls.at(-1), { action: "review", operation: "grant", identity: missing.identity, tool: "map_read" });
  await ui.click("Grant access");
  assert.deepEqual(ui.calls.slice(-2), [{ action: "confirm", review_id: review.review_id }, { action: "controls" }]);
  assert.ok(ui.button("Review revocation"));
});

test("a declared read uses exact fixed arguments and the host's separate live review, then reloads access", async t => {
  const ui = await liveControls(t, { inspection: { ...inspected,
    input_schema: { ...inspected.input_schema, required: ["query"] },
    fields: [{ name: "query", type: "string", required: true }] } });
  const { click, edit, button, document, calls } = ui;
  await inspectLive(ui);
  assert.ok(button(liveButton).disabled && button("Review stop for setup"));
  assert.ok(!button("Add public search phrases") && !ui.text().includes("approve exact search phrases"));
  await verifyRead(ui);
  assert.ok(button(liveButton).disabled);
  await click("Fill required fields");
  const value = preview + " .portable-daily-fields label:nth-of-type(3) input";
  assert.equal(document.querySelector(value).value, "");
  await edit(value, "route");
  await verifyRead(ui);
  await edit(preview + " > label select", "64");
  assert.ok(button(liveButton).disabled);
  await verifyRead(ui);
  await edit(value, "private input");
  await verifyRead(ui);
  assert.ok(button(liveButton).disabled);
  await edit(value, "routes");
  assert.ok(button(liveButton).disabled);
  assert.deepEqual(calls.map(c => c.action), ["controls", "registry", "discover", "inspect"]);
  await verifyRead(ui);
  await click(liveButton);
  assert.deepEqual(calls.at(-1), { ...liveCommand, arguments_json: '{"query":"routes"}', result_kib: "64" });
  const review = document.querySelector('[aria-label="Host review"]');
  assert.ok(review.textContent.includes("map_read") && review.textContent.includes("maps.lookup"));
  assert.ok(review.textContent.includes("existing schedules stay unchanged") && review.textContent.includes("grants no access"));
  assert.match(review.textContent, /five minutes after the host received the tool list, or sooner if the registry resets/);
  assert.doesNotMatch(review.textContent, /This review expires after five minutes/);
  assert.equal(review.querySelector("pre").textContent, '{"query":"routes"}');
  await click("Add public read");
  assert.deepEqual(calls.slice(5), [{ action: "confirm", review_id: "review-public" }, { action: "controls" }]);
  assert.ok(document.querySelector('[aria-label="Service access for analyst:main · map_read"]').textContent.includes("No active direct grant"));
  assert.ok(button("Review 10-minute grant") && ui.text().includes("daily-map"));
  assert.ok(!button("Add public read") && !button("Review stop for setup"));
});

const searchSnapshot = { ...liveSnapshot, live_public_search: true };
const routeSearch = { parameter: "query", phrases: ["Road works", "road works"] };
const addSearch = "Add public search phrases";
const searchName = preview + " input[autocapitalize=none]";
const searchPhrases = preview + " textarea";

test("a running public read reviews each exact phrase and keeps fixed arguments and access separate", async t => {
  const ui = await liveControls(t, { snapshot: searchSnapshot, canStop: false,
    inspection: { ...inspected,
      input_schema: { type: "object", required: ["query", "area"], properties: {
        query: { type: "string", enum: routeSearch.phrases }, area: { type: "string" } } },
      fields: ["query", "area"].map(name => ({ name, type: "string", required: true })) },
    savedRead: { url: mapDetails.url, public_arguments: { area: "north" }, public_search: routeSearch } });
  const { click, edit, document, button, calls, text } = ui;
  assert.ok(!button(addSearch) && text().includes("approve exact search phrases"));
  await inspectLive(ui);
  await click("Add argument");
  const fields = preview + " .portable-daily-fields ";
  await edit(fields + "input", "area");
  await edit(fields + "label:nth-of-type(3) input", "north");
  await click(addSearch);
  await edit(searchName, "area");
  await edit(searchPhrases, "Road works");
  assert.match(text(), /different from every fixed argument/);
  await edit(searchName, "query");
  for (const invalid of ["Road works\nRoad works", "Road works\n", "Road works\nOther"]) {
    await edit(searchPhrases, invalid);
    await verifyRead(ui);
    assert.ok(button(liveButton).disabled);
  }
  await edit(searchPhrases, "Road works");
  await verifyRead(ui);
  assert.ok(!button(liveButton).disabled);
  await edit(searchPhrases, routeSearch.phrases.join("\n"));
  assert.ok(button(liveButton).disabled);
  assert.deepEqual(calls.map(c => c.action), ["controls", "registry", "discover", "inspect"]);
  await verifyRead(ui);
  await click(liveButton);
  assert.deepEqual(calls.at(-1), { ...liveCommand, arguments_json: '{"area":"north"}', public_search: routeSearch });
  const review = document.querySelector('[aria-label="Host review"]');
  assert.equal(review.querySelector("pre").textContent, '{"area":"north"}');
  assert.ok(review.textContent.includes("as query to " + mapDetails.url));
  assert.deepEqual([...review.querySelectorAll("ol li")].map(li => li.textContent), routeSearch.phrases);
  await click("Add public read");
  assert.deepEqual(calls.slice(5), [{ action: "confirm", review_id: "review-public" }, { action: "controls" }]);
  const access = document.querySelector('[aria-label="Service access for analyst:main · map_read"]');
  assert.deepEqual([...access.querySelectorAll("ol li")].map(li => li.textContent), routeSearch.phrases);
  assert.ok(button("Review 10-minute grant") && text().includes("daily-map"));
});

test("a model hint cannot populate live phrases and removing a search requires fresh verification", async t => {
  const ui = await liveControls(t, { snapshot: searchSnapshot, output: withProposal({ ...hint, resource: "routes" }) });
  await ui.click("View results");
  await inspectLive(ui, '[aria-label="Proposed service read"]');
  await ui.click(addSearch);
  assert.equal(ui.document.querySelector(searchName).value, "");
  assert.equal(ui.document.querySelector(searchPhrases).value, "");
  await ui.edit(searchName, "query");
  await ui.edit(searchPhrases, "Parks");
  await verifyRead(ui);
  await ui.click("Remove public search phrases");
  assert.ok(ui.button(liveButton).disabled);
  await verifyRead(ui);
  await ui.click(liveButton);
  assert.deepEqual(ui.calls.at(-1), { ...liveCommand, resource: "routes" });
  assert.ok(!JSON.stringify(ui.calls).includes(hint.public_search));
});

test("a changed live search cannot be approved and the operator can retry the original phrases", async t => {
  let changed = true;
  const ui = await liveControls(t, { snapshot: searchSnapshot,
    offer: command => liveOffer(changed ? { ...command, public_search: { ...routeSearch, phrases: ["Substituted"] } } : command) });
  await inspectLive(ui);
  await ui.click(addSearch);
  await ui.edit(searchName, routeSearch.parameter);
  await ui.edit(searchPhrases, routeSearch.phrases.join("\n"));
  await verifyRead(ui);
  await ui.click(liveButton);
  assert.ok(!ui.button("Add public read") && ui.button(liveButton).disabled);
  assert.ok(ui.text().includes("Nothing was confirmed") && !ui.text().includes("Substituted"));
  assert.equal(ui.document.querySelector(searchPhrases).value, routeSearch.phrases.join("\n"));
  changed = false;
  await verifyRead(ui);
  await ui.click(liveButton);
  assert.deepEqual(ui.calls.slice(-2), Array(2).fill({ ...liveCommand, public_search: routeSearch }));
  assert.ok(ui.button("Add public read"));
});

test("live search offers require a capable host and the exact validated set of phrases in order", () => {
  const command = { ...liveCommand, public_search: routeSearch };
  const offer = liveOffer(command);
  assert.equal(checkedReview(offer, command, searchSnapshot), offer);
  for (const live_public_search of [undefined, false, "true"]) {
    assert.throws(() => checkedReview(offer, command, { ...searchSnapshot, live_public_search }));
  }
  assert.throws(() => checkedReview(offer, liveCommand, searchSnapshot));
  assert.throws(() => checkedReview(liveOffer(liveCommand), command, searchSnapshot));
  for (const public_search of [{ ...routeSearch, phrases: routeSearch.phrases.toReversed() },
    { ...routeSearch, parameter: "other" }, { ...routeSearch, phrases: ["Road works"] }]) {
    assert.throws(() => checkedReview(liveOffer({ ...command, public_search }), command, searchSnapshot));
  }
  for (const patch of [{ public_search: null }, { public_search: { ...routeSearch, extra: true } },
    { public_search: { ...routeSearch, phrases: ["Bad  phrase"] } }, { arguments_json: '{"query":"fixed"}' },
    { arguments_json: "bad" }]) {
    const invalid = { ...command, ...patch };
    assert.throws(() => checkedReview(liveOffer(invalid), invalid, searchSnapshot));
  }
});

test("a proposed read keeps its exact member and scope, excludes model search text and can be canceled", async t => {
  const ui = await liveControls(t, { output: withProposal({ ...hint, resource: "routes" }) });
  await ui.click("View results");
  await inspectLive(ui, '[aria-label="Proposed service read"]');
  await verifyRead(ui);
  await ui.click(liveButton);
  assert.deepEqual(ui.calls.at(-1), { ...liveCommand, resource: "routes" });
  await ui.click("Cancel");
  assert.deepEqual(ui.calls.slice(-2), [{ action: "cancel", review_id: "review-public" }, { action: "controls" }]);
  assert.ok(ui.button("Review stop for setup") && !ui.button("Add public read") && !ui.button(liveButton));
});

test("manual live reads stay bound to the edited names and the inspected definition", async t => {
  const ui = await liveControls(t, { snapshot: { ...liveSnapshot, missing_reads: [] } });
  const { click, edit, calls, button } = ui;
  await click("View results");
  const draft = button("Review stop for new read").closest("details");
  await act(async () => draft.querySelector("summary").click());
  const section = "details[open]";
  await edit(section + ' input[placeholder="documents.read"]', "maps.read");
  await edit(section + ' input[placeholder="learn-docs"]', "routes");
  await edit(section + ' input[placeholder="fact-check"]', "planning");
  await inspectLive(ui, section);
  await verifyRead(ui);
  await edit(section + ' input[placeholder="fact-check"]', "report");
  assert.ok(!button(liveButton));
  await inspectLive(ui, section);
  assert.ok(button(liveButton).disabled);
  await verifyRead(ui);
  await click(liveButton);
  assert.deepEqual(calls.at(-1), { ...liveCommand, read_operation: "maps.read", resource: "routes", purpose: "report" });
});

test("an unavailable stop leaves declared and proposed public reads on the running host", async t => {
  const ui = await liveControls(t, { canStop: false, output: withProposal({ ...hint, resource: "routes" }) });
  const { button, click, calls, edit, text } = ui;
  assert.ok(!button("Review stop for setup") && !text().includes("Setup requires stopping"));
  await edit(".colony-running-registry input", "maps");
  await click("Search public registry for “maps”");
  assert.ok(!button("Keep package for setup") && button("Keep for setup"));
  await click("View results");
  assert.ok(!button("Review stop for proposed read"));
  await inspectLive(ui, '[aria-label="Proposed service read"]');
  await verifyRead(ui);
  await click(liveButton);
  assert.deepEqual(calls.at(-1), { ...liveCommand, resource: "routes" });
  await click("Cancel");
  await inspectLive(ui);
  await verifyRead(ui);
  await click(liveButton);
  assert.deepEqual(calls.at(-1), liveCommand);
  await click("Add public read");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: "review-public" }, { action: "controls" }]);
});

test("no stop callback on an older host offers neither live reads nor stop setup", async t => {
  const ui = await liveControls(t, { canStop: false, snapshot: { ...liveSnapshot, live_public_reads: false } });
  await ui.click("View results");
  assert.ok(!ui.text().includes("Review stop") && !ui.text().includes("Missing a service?"));
  assert.equal(ui.document.querySelector(".colony-running-registry") === null, true);
  assert.deepEqual(ui.calls.map(row => row.action), ["controls", "run_results"]);
});

test("a rejected manual review keeps the run, draft, inspection and arguments without a stop callback", async t => {
  const ui = await liveControls(t, { canStop: false, snapshot: { ...liveSnapshot, missing_reads: [] },
    offer: command => command.arguments_json === '{"query":"road"}' ? liveOffer(command) :
      { error: "The fixed arguments do not match the inspected input schema." } });
  const { click, edit, calls, button, document } = ui;
  await click("View results");
  assert.ok(!button("Review stop for new read"));
  const draft = document.querySelector('input[placeholder="documents.read"]').closest("details");
  await act(async () => draft.querySelector("summary").click());
  const section = "details[open]";
  await edit(section + ' input[placeholder="documents.read"]', "maps.read");
  await edit(section + ' input[placeholder="learn-docs"]', "routes");
  await edit(section + ' input[placeholder="fact-check"]', "report");
  await inspectLive(ui, section);
  await click("Add argument");
  const fields = preview + " .portable-daily-fields ";
  const value = fields + "label:nth-of-type(3) input";
  await edit(fields + "input", "query");
  await edit(value, "roads");
  await verifyRead(ui);
  await click(liveButton);
  assert.ok(!button("Add public read") && button(liveButton).disabled);
  assert.ok(draft.open && button("Hide results") && button("Remove address"));
  assert.equal(document.querySelector(value).value, "roads");
  await verifyRead(ui);
  await edit(value, "road");
  assert.ok(button(liveButton).disabled);
  await verifyRead(ui);
  await click(liveButton);
  assert.ok(button("Add public read"));
  assert.deepEqual(calls.at(-1), { ...liveCommand, read_operation: "maps.read", resource: "routes",
    purpose: "report", arguments_json: '{"query":"road"}' });
  assert.deepEqual(calls.map(row => row.action), ["controls", "run_results", "registry", "discover", "inspect",
    "add_public_read", "add_public_read"]);
});

test("a live review requires exact host capabilities, echoed command fields and a host tool", () => {
  const offer = liveOffer(liveCommand);
  assert.equal(checkedReview(offer, liveCommand, liveSnapshot), offer);
  for (const change of [{ live_public_reads: "true" }, { live_public_reads: false }, { preview_public: false }]) {
    assert.throws(() => checkedReview(offer, liveCommand, { ...liveSnapshot, ...change }));
  }
  for (const field of Object.keys(offer.details).filter(name => !["deployment", "tool"].includes(name))) {
    const details = { ...offer.details, [field]: offer.details[field] + "x" };
    assert.throws(() => checkedReview({ ...offer, details }, liveCommand, liveSnapshot), field);
  }
  for (const change of [{ tool: "" }, { tool: 1 }, { result_kib: 16 }, { grant: true }]) {
    assert.throws(() => checkedReview({ ...offer, details: { ...offer.details, ...change } }, liveCommand, liveSnapshot));
  }
});

for (const [reason, live_public_reads, inspection] of [
  ["a non-boolean capability", "true", inspected],
  ["a missing listing ID", true, mapDetails],
  ["an unrelated listing", true, { ...inspected, inventory_id: mapListing.inventory_id.slice(0, -1) + "9" }],
]) {
  test(`a preview cannot authorize a live read with ${reason}`, async t => {
    const ui = await liveControls(t, { snapshot: { ...liveSnapshot, live_public_reads }, inspection });
    await inspectLive(ui);
    assert.ok(!ui.button(liveButton) && ui.button("Review stop for setup"));
    assert.ok(ui.text().includes(live_public_reads === true ? "Could not verify" : "Only the address carries over"));
  });
}

test("refresh retires a live inspection and a substituted review exposes no confirmation", async t => {
  const ui = await liveControls(t, { offer: command => liveOffer({ ...command, member: "other:main" }) });
  await inspectLive(ui);
  await verifyRead(ui);
  await ui.click("Refresh");
  assert.ok(!ui.button(liveButton));
  await ui.click("Remove address");
  await inspectLive(ui);
  await verifyRead(ui);
  await ui.click(liveButton);
  assert.ok(ui.text().includes("Nothing was confirmed") && !ui.button("Add public read"));
  assert.deepEqual(ui.calls.at(-1), liveCommand);
});

const packageSnapshot = { ...searchSnapshot, live_installed_reads: true, reads: [] };
const packageScope = { member: missing.identity, read_operation: missing.operation, resource: missing.resource, purpose: missing.purpose };
const selectedPackage = { ...packageScope, selection_id: "d018eb31-c95d-4233-b47e-f068b5685488", tool: "live_minutes" };
const launch = { review_id: "8c0115e0-423a-4d23-a9b8-3ea6a5432f1b", review_sha256: "1".repeat(64),
  tool: selectedPackage.tool, local_mirror: false, license: "MIT", description: "Look up a route", files: ["manifest.json", "maps.js"],
  software: { publisher: "example", name: "maps", version: "1.0", source: "https://maps.example.org/releases",
    archive_url: runningPackage.archive_url, archive_sha256: runningPackage.archive_sha256,
    entrypoint: "maps.js", node_sha256: "a".repeat(64), node_version: "v22.2.0" } };
const packageTool = { operation: "get_map", input_schema_json: '{"type":"object","required":["area"],"properties":{"area":{"type":"string"}}}' };
const listed = { review_id: "85ea26b9-5a14-47a2-b31f-e9c33c809629", review_sha256: "2".repeat(64),
  tool: selectedPackage.tool, operations: [packageTool] };
const install = { ...launch, review_id: "129042af-535a-40d6-8966-b7ed1ea4fa23", review_sha256: "5".repeat(64),
  input_schema_json: packageTool.input_schema_json, fields: [{ name: "area", type: "string", required: true }],
  software: { ...launch.software, raw_operation: packageTool.operation, schema_sha256: "b".repeat(64) } };
const receipt = { tool: selectedPackage.tool, receipt_sha256: "6".repeat(64), software: install.software };
const bind = { action: "add_installed_read", selection_id: selectedPackage.selection_id, ...packageScope,
  receipt_sha256: receipt.receipt_sha256, raw_operation: packageTool.operation, arguments_json: '{"area":"south"}' };
const beginPackage = "Set up a package without stopping";
const reviewPackage = "Review installed read for " + missing.identity;
const packageSection = '[aria-label="Running package setup"]';

function bindingReview({ action, ...command }) {
  return { review_id: "bind-installed", summary: "Review installed read",
    details: { deployment: "digest", operation: action, tool: receipt.tool, software: receipt.software, ...command } };
}

async function runningPackages(t, overrides = {}, snapshot = packageSnapshot) {
  let current = snapshot;
  const ui = await mount(t, command => {
    if (overrides[command.action]) return overrides[command.action](command);
    switch (command.action) {
      case "controls": return current;
      case "registry": return { registry_remaining: 7, listings: [runningLead], packages: [runningPackage] };
      case "begin_live_package": return selectedPackage;
      case "preview_package_listing": return launch;
      case "list_package_tools": return listed;
      case "inspect_package":
      case "select_package_tool": return install;
      case "install_package": return receipt;
      case "add_installed_read": return bindingReview(command);
      case "confirm":
        current = { ...current, missing_reads: [], reads: [{ ...read, ...missing, tool: receipt.tool,
          target: { kind: "tool", name: receipt.tool }, installed_read: { ...installed, tool: receipt.tool,
            operation: missing.operation, resource: missing.resource, purpose: missing.purpose, raw_operation: bind.raw_operation,
            receipt_sha256: bind.receipt_sha256, public_arguments: JSON.parse(bind.arguments_json) } }] };
        return { message: "Saved a fixed installed read." };
      case "review": return { ...review, details: { ...review.details, read: current.reads[0] } };
      case "cancel": return { message: "Review canceled." };
      default: assert.fail(command.action);
    }
  });
  const field = label => [...ui.document.querySelectorAll(packageSection + " label")]
    .find(node => node.firstElementChild.textContent === label)?.querySelector("input, select, textarea");
  return { ...ui, field, enter: (label, value) => ui.edit(field(label), value),
    verify: () => act(async () => ui.document.querySelector(packageSection + " input[type=checkbox]").click()) };
}

async function inspectRelease({ enter, click, button }, { manual = false, kept = false } = {}) {
  await click(beginPackage);
  if (kept) await click("Fill archive URL and directory digest");
  else {
    await enter("HTTPS release archive URL", runningPackage.archive_url);
    await enter("Directory or release SHA-256", runningPackage.archive_sha256);
  }
  await enter("Publisher ID", launch.software.publisher);
  await enter("License", launch.license);
  await enter("HTTPS publisher citation", launch.software.source);
  if (manual) {
    await enter("Operation setup", "manual");
    await enter("Raw read operation", packageTool.operation);
    await enter("Public input schema JSON", packageTool.input_schema_json);
  }
  await enter("Type releases.example.org to confirm the download host", "releases.example.org");
  assert.ok(button("Download and inspect package").disabled);
  await enter("Independent SHA-256 pin", runningPackage.archive_sha256);
  await click("Download and inspect package");
}

async function installRelease({ enter, click, button }) {
  assert.ok(button("Install and allow launch").disabled);
  await enter("Type install and allow launch to approve this installation", "install and allow launch");
  await click("Install and allow launch");
}

const packageFinderSnapshot = { ...finderSnapshot, live_installed_reads: true, live_package_finder: true };
const packageHelp = "Help me choose a package";
const keepSuggestion = "Keep suggested package for setup";
const searchMaps = "Search public registry for “maps”";
const packagePage = { listings: [runningLead], packages: [runningPackage], package_ids: ["a".repeat(64)], registry_remaining: 7 };
const packageQuestion = { ...finderQuestion("packages"), packages: packagePage.packages };
const packageAnswer = { package: runningPackage, rationale: "Look up <b>maps</b>." };

test("running package Finder reuses a public request only by choice and keeps a suggestion without starting setup", async t => {
  const answers = [{ keywords: ["maps"] }, packageAnswer];
  const ui = await runningPackages(t, {
    registry: () => packagePage, finder_preview: () => ({ finder: finderQuestion("keywords") }),
    finder_packages: () => ({ finder: packageQuestion }), finder_query: () => answers.shift(),
  }, packageFinderSnapshot);
  const { calls, click, button, document, field } = ui;
  await openLiveFinder(ui, keywordHelp);
  await click("Review Finder request");
  await click("Send to model");
  await click("Copy “maps” to registry search");
  await click("Close Finder");
  await click(searchMaps);
  await openLiveFinder(ui, packageHelp, "Reuse public request");
  assert.ok(button("Keep for setup") && button("Keep package for setup"));
  await click("Review Finder request");
  assert.deepEqual(calls.at(-1), { action: "finder_packages", ...finderFields, package_ids: packagePage.package_ids });
  const review = document.querySelector(finderPanel("Finder request review"));
  assert.deepEqual([...review.querySelectorAll("pre")].map(node => node.textContent),
    [finderFields.need, JSON.stringify({ packages: packagePage.packages }, null, 2)]);
  for (const value of [runningLead.endpoint, packagePage.package_ids[0], missing.identity, missing.purpose])
    assert.ok(!review.textContent.includes(value));
  await click("Send to model");
  assert.deepEqual(calls.at(-1), finderQuery);
  const suggestion = document.querySelector(finderPanel("Suggested package"));
  assert.ok(suggestion.textContent.includes(packageAnswer.rationale) && !suggestion.querySelector("b"));
  assert.ok(!button("Remove package") && !button("Send to model"));
  await click(keepSuggestion);
  assert.ok(button("Remove package") && !button(keepSuggestion) && !field("HTTPS release archive URL"));
  assert.deepEqual(calls.map(row => row.action), ["controls", "finder_preview", "finder_query", "registry", "finder_packages", "finder_query"]);
  await click(beginPackage);
  assert.deepEqual(calls.at(-1), { action: "begin_live_package", ...packageScope });
  await click("Fill archive URL and directory digest");
  assert.equal(field("HTTPS release archive URL").value, runningPackage.archive_url);
  assert.equal(field("Directory or release SHA-256").value, runningPackage.archive_sha256);
  assert.equal(field("Independent SHA-256 pin").value, "");
  assert.ok(button("Download and inspect package").disabled && !button("Install and allow launch"));
  assert.equal(calls.length, 7);
});

test("running package Finder needs both package controls and unambiguous host IDs, independently of public reads", async t => {
  let snapshot = { ...packageFinderSnapshot, live_public_reads: false, preview_public: false };
  let page = packagePage;
  const { click, edit, button, calls } = await runningPackages(t, { controls: () => snapshot, registry: () => page });
  async function search() {
    await edit(".colony-running-registry input", "maps");
    await click(searchMaps);
    assert.ok(button("Keep package for setup"));
  }
  await search();
  assert.ok(button(packageHelp) && !button(keywordHelp) && !button("Keep for setup"));
  const other = { ...runningPackage, version: "2.0" };
  const [id] = packagePage.package_ids;
  for (const package_ids of [undefined, [], [id], ["invalid", id], [id, id]]) {
    page = { ...packagePage, packages: [runningPackage, other], package_ids };
    await click(searchMaps);
    assert.ok(!button(packageHelp) && button("Keep package for setup"));
  }
  page = packagePage;
  for (const change of [{ live_package_finder: undefined }, { live_package_finder: "true" },
    { finder_models: [] }, { finder_providers: {} }]) {
    snapshot = { ...packageFinderSnapshot, ...change };
    await click("Refresh");
    await search();
    assert.ok(!button(packageHelp));
  }
  snapshot = { ...packageFinderSnapshot, live_installed_reads: "true" };
  await click("Refresh");
  await edit(".colony-running-registry input", "maps");
  await click(searchMaps);
  assert.ok(!button(packageHelp) && !button(beginPackage) && button("Keep for setup"));
  assert.ok(calls.every(row => ["controls", "registry"].includes(row.action)));
});

test("running package Finder binds paged packages to their IDs and rejects stale, mixed or substituted replies", async t => {
  const packages = Array.from({ length: 17 }, (_, i) => ({ ...runningPackage, version: "1." + i }));
  const package_ids = packages.map((_, i) => i.toString(16).padStart(64, "0"));
  const finder = { ...packageQuestion, packages: packages.slice(0, 16) };
  let preview = { finder }, result;
  const ui = await runningPackages(t, {
    registry: command => command.after ? { ...packagePage, packages, package_ids, registry_remaining: 0 }
      : { ...packagePage, packages: [packages[0]], package_ids: [package_ids[0]], next_after: "b".repeat(64) },
    finder_packages: () => preview, finder_query: () => result,
  }, packageFinderSnapshot);
  const { click, edit, button, calls, text } = ui;
  await edit(".colony-running-registry input", "maps");
  await click(searchMaps);
  await click("Load more");
  const form = await openLiveFinder(ui, packageHelp);
  assert.match(form.textContent, /Only the first 16 packages/);
  for (preview of [{ finder: { ...finder, tool: "extra" } }, { finder, lead: finderLead },
    { finder: { ...finder, packages: [...finder.packages].reverse() } }]) {
    await click("Review Finder request");
    assert.deepEqual(calls.at(-1), { action: "finder_packages", ...finderFields, package_ids: package_ids.slice(0, 16) });
    assert.ok(!button("Send to model") && button("Keep package for setup"));
  }
  preview = { finder };
  const answer = { ...packageAnswer, package: packages[1] };
  for (result of [{ ...answer, package: packages[16] }, { ...answer, lead: finderLead },
    { ...answer, finder_error: "private diagnostic" }, { ...answer, rationale: "" }]) {
    await click("Review Finder request");
    await click("Send to model");
    assert.ok(!button(keepSuggestion) && !button("Send to model") && !text().includes("private diagnostic"));
  }
  result = answer;
  await click("Review Finder request");
  await click("Send to model");
  assert.ok(button(keepSuggestion));
  await click("Refresh");
  assert.ok(!button(keepSuggestion) && !button(packageHelp));
  await edit(".colony-running-registry input", "maps");
  await click(searchMaps);
  await openLiveFinder(ui, packageHelp);
  preview = { finder: { ...finder, packages: [packages[0]] } };
  await click("Review Finder request");
  assert.ok(button("Send to model"));
  await click(searchMaps);
  assert.ok(!button("Send to model") && !button(keepSuggestion));
});

const npmControls = { ...packageFinderSnapshot, live_npm_packages: true };
const npmLead = { name: runningPackage.name, package: "@maps/read", package_version: "2.1.0", version: runningPackage.version };
const npmId = item => createHash("sha256").update(JSON.stringify(item, Object.keys(item).sort())).digest("hex");
const npmPage = { ...packagePage, npm_packages: [npmLead], npm_package_ids: [npmId(npmLead)] };
const npmPreview = { action: "preview_npm_listing", tool: selectedPackage.tool, selection_id: selectedPackage.selection_id,
  npm_package_id: npmId(npmLead), confirm: "registry.npmjs.org" };
const npmDependency = { package: "geo", version: "1.0.0", path: "node_modules/geo", sha256: "5".repeat(64),
  integrity: "sha512-" + "A".repeat(86) + "==" };
const npmDetails = { package: "@maps/read", version: "2.1.0", license: "MIT", description: "npm package @maps/read@2.1.0",
  source: "https://www.npmjs.com/package/@maps/read/v/2.1.0", entrypoint: "node_modules/@maps/read/dist/index.mjs",
  archive_sha256: "4".repeat(64), lock_sha256: "e".repeat(64), server: "npm-" + "e".repeat(24),
  packages: [npmDependency, { ...npmDependency, package: "@maps/read", version: "2.1.0", path: "node_modules/@maps/read",
    sha256: "8".repeat(64), integrity: "sha512-" + "B".repeat(85) + "A==" }] };
const npmLaunch = { ...launch, npm: npmDetails, local_mirror: true, description: npmDetails.description,
  files: ["manifest.json", "package-lock.json", ...npmDetails.packages.map(row => row.path + "/package.json"), npmDetails.entrypoint],
  software: { ...launch.software, publisher: "local-npm-import", name: npmDetails.server, version: npmDetails.version,
    source: npmDetails.source, entrypoint: npmDetails.entrypoint, archive_url: null, archive_sha256: npmDetails.archive_sha256 } };
const npmInstall = { ...install, files: npmLaunch.files, local_mirror: true, description: npmDetails.description, npm: npmDetails,
  software: { ...install.software, ...npmLaunch.software } };
const npmReceipt = { ...receipt, software: npmInstall.software };
const npmDownload = "Download and inspect npm package";
const npmConfirm = "Type registry.npmjs.org to approve the npm download";
const npmKeep = "Keep npm package for setup";
const launchTools = "Launch once to list tools";

async function searchNpm(ui, action = searchMaps) {
  if (action === searchMaps) await ui.edit(".colony-running-registry input", "maps");
  await ui.click(action);
  // The browser checks each npm listing ID using Web Crypto.
  for (let i = 0; i < 100 && ui.text().includes("Searching the public MCP Registry"); i++)
    await act(async () => new Promise(resolve => setTimeout(resolve, 5)));
}

test("running npm Finder separates registry choice, download, pinned launch, installation and binding", async t => {
  const ui = await runningPackages(t, {
    registry: command => command.after ? npmPage : { ...packagePage, next_after: "b".repeat(64) },
    finder_packages: () => ({ finder: { ...packageQuestion, packages: [runningPackage, npmLead] } }),
    finder_query: () => ({ ...packageAnswer, package: npmLead }),
    preview_npm_listing: () => npmLaunch, list_npm_package_tools: () => listed,
    select_package_tool: () => npmInstall, install_package: () => npmReceipt,
    add_installed_read: command => {
      const review = bindingReview(command);
      return { ...review, details: { ...review.details, software: npmReceipt.software } };
    },
  }, npmControls);
  const { calls, click, button, enter, verify, text, document } = ui;
  await searchNpm(ui);
  await searchNpm(ui, "Load more");
  assert.ok(button(npmKeep) && button("Keep package for setup") && button("Keep for setup"));
  await openLiveFinder(ui, packageHelp);
  await click("Review Finder request");
  assert.deepEqual(calls.at(-1), { action: "finder_packages", ...finderFields,
    package_ids: [...packagePage.package_ids, npmId(npmLead)] });
  const disclosure = document.querySelector(finderPanel("Finder request review"));
  assert.ok(disclosure.textContent.includes(npmLead.package) && !disclosure.textContent.includes(npmId(npmLead)));
  await click("Send to model");
  assert.ok(document.querySelector(finderPanel("Suggested package")).textContent.includes("@maps/read@2.1.0"));
  await click(keepSuggestion);
  assert.deepEqual(calls.at(-1), finderQuery);
  await click(beginPackage);
  assert.deepEqual(calls.at(-1), { action: "begin_live_package", ...packageScope });
  const setup = document.querySelector(packageSection);
  for (const value of [...Object.values(packageScope), npmLead.name, npmLead.package, npmPreview.confirm])
    assert.ok(setup.textContent.includes(value), value);
  assert.ok(button(npmDownload).disabled && !button(launchTools));
  await enter(npmConfirm, npmPreview.confirm);
  await click(npmDownload);
  assert.deepEqual(calls.at(-1), npmPreview);
  for (const value of [npmDetails.source, npmDetails.lock_sha256, npmDetails.archive_sha256, npmDependency.integrity,
    npmDependency.path, npmDependency.sha256, npmDetails.entrypoint, "without a sandbox"]) assert.ok(text().includes(value), value);
  await enter("Type launch once to list tools to approve this launch", "launch once to list tools");
  await enter("Confirm host-built archive SHA-256", npmDetails.lock_sha256);
  assert.ok(button(launchTools).disabled);
  await enter("Confirm host-built archive SHA-256", npmDetails.archive_sha256);
  await click(launchTools);
  assert.deepEqual(calls.at(-1), { action: "list_npm_package_tools", review_id: npmLaunch.review_id,
    review_sha256: npmLaunch.review_sha256, pin: npmDetails.archive_sha256, confirm: "launch once to list tools" });
  await enter("Operation reported by the package", packageTool.operation);
  await click("Review installation");
  assert.ok(text().includes(npmDetails.lock_sha256) && !button(launchTools));
  await installRelease(ui);
  await click("Fill required fields");
  await enter("Value", "south");
  await verify();
  await click(reviewPackage);
  assert.deepEqual(calls.at(-1), bind);
  assert.ok(button("Add installed read") && !button("Grant access"));
  assert.ok(document.querySelector(finderPanel("Host review")).textContent.includes(npmDetails.source));
  await click("Add installed read");
  assert.ok(button("Review 10-minute grant") && !button("Grant access"));
});

for (const [reason, error, beforeLaunch] of [
  ["expired registry window", "Choose packages from a current registry search.", true],
  ["changed registry entry", "Choose an exact npm release from a current registry search.", true],
  ["unconfirmed launch", "The host could not confirm the npm archive or list its tools. Inspect the package again.", false],
]) {
  test(`npm listing handles ${reason} and consumes the launch approval`, async t => {
    const ui = await runningPackages(t, {
      registry: () => npmPage, preview_npm_listing: () => npmLaunch,
      list_npm_package_tools: () => ({ error }),
    }, npmControls);
    await searchNpm(ui);
    await ui.click(npmKeep);
    assert.match(ui.text(), /shared 15-minute search window/);
    await ui.click(beginPackage);
    await ui.enter(npmConfirm, npmPreview.confirm);
    await ui.click(npmDownload);
    assert.match(ui.text(), /five minutes and before the colony’s shared 15-minute registry window/);
    await ui.enter("Type launch once to list tools to approve this launch", "launch once to list tools");
    await ui.enter("Confirm host-built archive SHA-256", npmDetails.archive_sha256);
    await ui.click(launchTools);
    assert.ok(!ui.button(launchTools));
    if (beforeLaunch) {
      assert.match(ui.text(), /Close package setup, then Remove package and repeat the registry search/);
      assert.doesNotMatch(ui.text(), /package may have run/);
      await ui.click("Close package setup");
      await ui.click("Remove package");
      assert.ok(!ui.button("Remove package"));
    } else {
      assert.match(ui.text(), /package may have run/);
      assert.doesNotMatch(ui.text(), /could not confirm the registry entry before launch/);
    }
  });
}

for (const [reason, error] of [
  ["the host minimum", "Check the destination Node executable. npm servers require Node 22 or newer."],
  ["a dependency requirement", "The npm package or a dependency requires a newer Node runtime on the destination host."],
]) {
  test(`npm download reports ${reason} without suggesting another search`, async t => {
    const ui = await runningPackages(t, {
      registry: () => npmPage, preview_npm_listing: () => ({ error }),
    }, npmControls);
    await searchNpm(ui);
    await ui.click(npmKeep);
    await ui.click(beginPackage);
    await ui.enter(npmConfirm, npmPreview.confirm);
    await ui.click(npmDownload);
    assert.ok(ui.text().includes(error));
    assert.doesNotMatch(ui.text(), /repeat the registry search/);
    assert.ok(!ui.button(launchTools) && ui.button(npmDownload).disabled);
  });
}

test("running npm setup verifies the release ID without Finder and consumes the download approval on failure", async t => {
  let snapshot = { ...npmControls, live_package_finder: false }, page = npmPage;
  const ui = await runningPackages(t, { controls: () => snapshot, registry: () => page,
    preview_npm_listing: () => ({ ...npmLaunch, npm: { ...npmDetails, package: "other" },
      error: "Check the destination Node executable. npm servers require Node 22 or newer. PRIVATE_PATH" }) });
  const { button, click, text, enter } = ui;
  await searchNpm(ui);
  assert.ok(button(npmKeep) && !button(packageHelp));
  await click(npmKeep);
  await click(beginPackage);
  await enter(npmConfirm, npmPreview.confirm);
  await click(npmDownload);
  assert.match(text(), /Could not verify this npm release/);
  assert.doesNotMatch(text(), /PRIVATE_PATH/);
  assert.ok(!button(launchTools) && button(npmDownload).disabled);
  await click("Refresh");
  assert.ok(!button(npmDownload) && !button("Remove package"));
  for (const patch of [{ npm_package_ids: [] }, { npm_package_ids: ["a".repeat(64)] },
    { npm_packages: [{ ...npmLead, package_version: "latest" }] }, { npm_packages: [{ ...npmLead, command: "extra" }] }]) {
    page = { ...npmPage, ...patch };
    await searchNpm(ui);
    assert.ok(!button(npmKeep) && !text().includes(npmLead.package));
    await click("Refresh");
  }
  page = npmPage;
  for (const change of [{ live_npm_packages: "true" }, { live_installed_reads: false }]) {
    snapshot = { ...npmControls, ...change };
    await click("Refresh");
    await searchNpm(ui);
    assert.ok(!button(npmKeep) && !text().includes(npmLead.package) && button("Keep for setup"));
  }
});

test("conflicting npm releases on successive pages leave only unambiguous packages for Finder and manual setup", async t => {
  const conflict = { ...npmLead, package_version: "2.1.1" };
  const ui = await runningPackages(t, {
    registry: command => command.after ? { ...npmPage, npm_packages: [conflict], npm_package_ids: [npmId(conflict)] }
      : { ...npmPage, next_after: "c".repeat(64) },
    finder_packages: () => ({ finder: packageQuestion }),
  }, npmControls);
  await searchNpm(ui);
  assert.ok(ui.button(npmKeep));
  await searchNpm(ui, "Load more");
  assert.match(ui.text(), /conflicting npm releases/);
  assert.ok(!ui.button(npmKeep) && ui.button("Keep package for setup"));
  await openLiveFinder(ui, packageHelp);
  await ui.click("Review Finder request");
  assert.deepEqual(ui.calls.at(-1), { action: "finder_packages", ...finderFields, package_ids: packagePage.package_ids });
});

test("npm approval binds the release, full dependency inventory, archive and selected operation", () => {
  const check = changes => checkNpmReview({ ...npmLaunch, ...changes }, npmPreview, npmLead);
  assert.ok(check({}));
  for (const patch of [{ tool: "other" }, { local_mirror: false }, { files: npmLaunch.files.slice(1) },
    { software: { ...npmLaunch.software, archive_url: runningPackage.archive_url } },
    { software: { ...npmLaunch.software, entrypoint: "other.js" } }]) assert.throws(() => check(patch));
  for (const patch of [{ version: "1.0.0" }, { archive_sha256: "f".repeat(64) }, { lock_sha256: "f".repeat(64) },
    { packages: [] }, { packages: [...npmDetails.packages, npmDependency] }, { packages: [npmDependency] },
    { packages: [{ ...npmDependency, integrity: "wrong" }, npmDetails.packages[1]] }])
    assert.throws(() => check({ npm: { ...npmDetails, ...patch } }));
  const changed = { ...npmDetails, packages: [{ ...npmDependency, sha256: "d".repeat(64) }, npmDetails.packages[1]] };
  assert.throws(() => checkSelectedPackage({ ...npmInstall, npm: changed }, npmLaunch, listed, packageTool.operation));
  assert.throws(() => checkReceipt(receipt, npmInstall));
  assert.throws(() => checkReceipt(npmReceipt, install));
});

test("a running registry package requires distinct launch, installation, binding and member grant decisions", async t => {
  const ui = await runningPackages(t);
  const { calls, edit, enter, click, document, button, verify, text } = ui;
  await edit(".colony-running-registry input", "maps");
  await click("Search public registry for “maps”");
  assert.ok(button("Keep for setup") && !button("Review stop for setup"));
  await click("Keep package for setup");
  assert.deepEqual(calls.map(row => row.action), ["controls", "registry"]);
  await inspectRelease(ui, { kept: true });
  assert.deepEqual(calls.slice(2), [{ action: "begin_live_package", ...packageScope },
    { action: "preview_package_listing", selection_id: selectedPackage.selection_id, tool: selectedPackage.tool,
      publisher: launch.software.publisher, license: launch.license, source: launch.software.source,
      archive_url: runningPackage.archive_url, archive_sha256: runningPackage.archive_sha256,
      pin: runningPackage.archive_sha256, confirm: "releases.example.org" }]);
  assert.ok(button("Launch once to list tools").disabled && !button("Install and allow launch"));
  await enter("Type launch once to list tools to approve this launch", "launch once to list tools");
  await click("Launch once to list tools");
  assert.deepEqual(calls.at(-1), { action: "list_package_tools", review_id: launch.review_id,
    review_sha256: launch.review_sha256, confirm: "launch once to list tools" });
  assert.ok(button("Review installation").disabled);
  await enter("Operation reported by the package", packageTool.operation);
  await click("Review installation");
  assert.deepEqual(calls.at(-1), { action: "select_package_tool", review_id: listed.review_id,
    review_sha256: listed.review_sha256, operation: packageTool.operation });
  await installRelease(ui);
  assert.deepEqual(calls.at(-1), { action: "install_package", review_id: install.review_id,
    review_sha256: install.review_sha256, confirm: "install and allow launch" });
  assert.ok(!text().includes("after deployment") && !button("Add installed read") && !button("Grant access"));
  assert.ok(!ui.field("Result text limit per read") && !button(addSearch));
  await verify();
  assert.ok(button(reviewPackage).disabled);
  await click("Fill required fields");
  await enter("Value", "south");
  assert.ok(button(reviewPackage).disabled);
  await verify();
  await click(reviewPackage);
  assert.deepEqual(calls.at(-1), bind);
  const decision = document.querySelector('[aria-label="Host review"]');
  assert.equal(decision.querySelector("pre").textContent, bind.arguments_json);
  for (const detail of [receipt.tool, install.software.node_sha256, receipt.receipt_sha256, "without a sandbox",
    "grants no access", missing.identity, "existing schedules stay unchanged"]) assert.ok(decision.textContent.includes(detail), detail);
  await click("Add installed read");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: "bind-installed" }, { action: "controls" }]);
  assert.match(text(), /No active direct grant/);
  assert.ok(button("Check installation") && button("Review 10-minute grant") && !button(reviewPackage));
  await click("Review 10-minute grant");
  assert.deepEqual(calls.at(-1), { action: "review", operation: "grant", identity: missing.identity, tool: receipt.tool });
  assert.ok(button("Grant access"));
});

test("manual package schema avoids a launch and lets a rejected binding be corrected, then canceled", async t => {
  const ui = await runningPackages(t, { add_installed_read: command => command.arguments_json === bind.arguments_json
    ? bindingReview(command) : { error: "unverified-canary" } },
  { ...packageSnapshot, live_public_reads: false, registry_remaining: 0 });
  await inspectRelease(ui, { manual: true });
  assert.equal(ui.calls.at(-1).action, "inspect_package");
  assert.equal(ui.calls.at(-1).selection_id, selectedPackage.selection_id);
  assert.equal(ui.calls.at(-1).input_schema_json, packageTool.input_schema_json);
  await installRelease(ui);
  await ui.click("Fill required fields");
  await ui.enter("Value", "north");
  await ui.verify();
  await ui.click(reviewPackage);
  assert.ok(!ui.button("Add installed read") && ui.button(reviewPackage).disabled);
  assert.ok(!ui.text().includes("unverified-canary"));
  assert.equal(ui.field("Value").value, "north");
  await ui.enter("Value", "south");
  await ui.verify();
  await ui.click(reviewPackage);
  await ui.click("Cancel");
  assert.deepEqual(ui.calls.map(row => row.action), ["controls", "begin_live_package", "inspect_package",
    "install_package", "add_installed_read", "add_installed_read", "cancel", "controls"]);
  assert.ok(ui.button(beginPackage) && !ui.button(reviewPackage));
});

test("running package selection and binding must match every scope field, receipt, software pin and fixed argument", () => {
  const command = { action: "begin_live_package", ...packageScope };
  const offer = bindingReview(bind);
  const selection = { selected: selectedPackage, installed: receipt };
  assert.equal(checkedPackageSelection(selectedPackage, command), selectedPackage);
  assert.equal(checkedReview(offer, bind, packageSnapshot, selection), offer);
  for (const key of Object.keys(selectedPackage)) {
    const changed = { ...selectedPackage, [key]: key === "tool" ? "bad name" : selectedPackage[key] + "x" };
    assert.throws(() => checkedPackageSelection(changed, command), key);
    assert.throws(() => checkedReview(offer, bind, packageSnapshot, { ...selection, selected: changed }), key);
  }
  assert.throws(() => checkedReview(offer, bind, { ...packageSnapshot, live_installed_reads: "true" }, selection));
  assert.throws(() => checkedReview(offer, bind, packageSnapshot));
  for (const patch of [{ software: { ...receipt.software, node_sha256: "a".repeat(63) + "b" } },
    { grant: true }, { tool: "other" }, { member: "other" }, { arguments_json: "{}" },
    { receipt_sha256: "a".repeat(64) }, { raw_operation: "other" }, { selection_id: listed.review_id }])
    assert.throws(() => checkedReview({ ...offer, details: { ...offer.details, ...patch } }, bind, packageSnapshot, selection));
});

test("a stale launch approval cannot cross another package selection, refresh or an unverified listing", async t => {
  const ui = await runningPackages(t, { list_package_tools: () => ({ ...listed, tool: "unverified-canary" }) },
    { ...packageSnapshot, missing_reads: [missing, { ...missing, resource: "other" }] });
  await inspectRelease(ui);
  await ui.enter("Type launch once to list tools to approve this launch", "launch once to list tools");
  await ui.click(beginPackage);
  assert.ok(!ui.button("Launch once to list tools") && !ui.button("Download and inspect package"));
  await inspectRelease(ui);
  await ui.click("Refresh");
  assert.ok(!ui.button("Launch once to list tools"));
  await inspectRelease(ui);
  await ui.enter("Type launch once to list tools to approve this launch", "launch once to list tools");
  await ui.click("Launch once to list tools");
  assert.ok(!ui.button("Review installation") && !ui.button("Launch once to list tools"));
  assert.ok(ui.text().includes("may have run") && !ui.text().includes("unverified-canary"));
});

test("only an explicit running package capability opens setup, even if the registry or stop path is unavailable", async t => {
  let snapshot = { ...packageSnapshot, live_installed_reads: "true" };
  const ui = await runningPackages(t, { controls: () => snapshot });
  assert.ok(!ui.button(beginPackage));
  snapshot = { ...snapshot, live_installed_reads: true, registry_remaining: undefined };
  await ui.click("Refresh");
  assert.ok(ui.button(beginPackage) && !ui.button("Search public registry"));
  await ui.click(beginPackage);
  assert.deepEqual(ui.calls.at(-1), { action: "begin_live_package", ...packageScope });
  await ui.click("Close package setup");
  assert.ok(ui.button(beginPackage) && !ui.button("Download and inspect package"));
});

test("a proposed live package keeps the member and scope but cannot transfer model text or an unverified receipt", async t => {
  const ui = await runningPackages(t, {
    run_results: () => withProposal({ ...hint, resource: "routes" }),
    begin_live_package: () => ({ ...selectedPackage, resource: "routes" }),
    install_package: () => ({ ...receipt, software: { ...receipt.software, name: "private-canary" } }),
  }, { ...packageSnapshot, missing_reads: [] });
  await ui.click("View results");
  await inspectRelease(ui, { manual: true });
  assert.deepEqual(ui.calls[2], { action: "begin_live_package", ...packageScope, resource: "routes" });
  assert.equal(ui.calls[3].input_schema_json, packageTool.input_schema_json);
  await installRelease(ui);
  assert.ok(ui.text().includes("may have been installed") && !ui.text().includes("private-canary"));
  assert.ok(!ui.button(reviewPackage) && !ui.button("Install and allow launch") && ui.button("Hide results"));
  assert.ok(!JSON.stringify(ui.calls).includes(hint.public_search));
});

test("a local release sends only the chosen bytes and provenance for this running selection", async t => {
  const ui = await runningPackages(t, { preview_package_listing: () => ({ ...launch, local_mirror: true }) });
  const { click, enter, field, document, calls, button } = ui;
  await click(beginPackage);
  await enter("HTTPS release archive URL", runningPackage.archive_url);
  await enter("Directory or release SHA-256", runningPackage.archive_sha256);
  await enter("Independent SHA-256 pin", runningPackage.archive_sha256);
  await enter("Publisher ID", launch.software.publisher);
  await enter("License", launch.license);
  await enter("HTTPS publisher citation", launch.software.source);
  await enter("Archive source", "local");
  const input = field("Local MCPB archive");
  const window = document.defaultView;
  Object.defineProperty(input, "files", { value: [new window.File([new Uint8Array([0, 255])], "private-name.mcpb")] });
  await act(async () => input.dispatchEvent(new window.Event("change", { bubbles: true })));
  await act(async () => new Promise(resolve => setImmediate(() => setImmediate(resolve))));
  assert.ok(button("Inspect local copy").disabled && !button("Download and inspect package"));
  await enter("Type releases.example.org to confirm the provenance host", "releases.example.org");
  await click("Inspect local copy");
  assert.deepEqual(calls.map(row => row.action), ["controls", "begin_live_package", "preview_package_listing"]);
  assert.equal(calls.at(-1).mirror_base64, "AP8=");
  assert.equal(calls.at(-1).selection_id, selectedPackage.selection_id);
  assert.ok(!JSON.stringify(calls).includes("private-name") && ui.text().includes("Local archive copy"));
  assert.ok(button("Launch once to list tools").disabled);
});

const hostedPin = { identity: { publisher: "example", name: "minutes", version: "1" },
  strategy: "remote", library_digest: "a".repeat(64) };
const accountUrl = "https://minutes.example/mcp";
const accountSnapshot = { ...controls, reads: [], missing_reads: [missing], live_account_reads: true,
  live_slack_available: true, hosted: [{ hosted: hostedPin, endpoint: accountUrl }] };
const accountDetails = { deployment: "digest", operation: "add_account_read", ...packageScope, tool: "calendar",
  server: "events", session: null, url: accountUrl, raw_operation: "get_minutes", arguments_json: "{}", account: "subject" };
const accountSetup = '[aria-label="Account service setup"]';
const accountButton = "Review account read for " + missing.identity;

function accountField(ui, name, value) {
  const label = [...ui.document.querySelectorAll(accountSetup + " label")].find(node => node.firstChild.textContent === name);
  assert.ok(label, name);
  return ui.edit(label.querySelector("input, select"), value);
}

function verifyAccount(ui) {
  return act(async () => ui.document.querySelector(accountSetup + " input[type=checkbox]").click());
}

test("live account discovery, binding, sign-in and grant stay separate before a rebuild", async t => {
  let current = accountSnapshot;
  const source = { ...accountRead, ...missing, complete: true, gated: true, live_account: true, public_arguments: {} };
  const saved = { ...source, account_phase: "authorization_required" };
  const ui = await mount(t, command => {
    if (command.action === "controls") return current;
    if (command.action === "lookup_account") return { url: accountUrl, account: "subject", operations: ["get_minutes"] };
    if (command.action === "add_account_read") return { ...review, review_id: "binding", details: accountDetails };
    if (command.action === "review") return { ...review, review_id: command.operation, details: {
      ...review.details, operation: command.operation, read: command.operation === "grant"
        ? { ...source, session: "member-session" } : saved,
    } };
    if (command.action === "confirm") {
      const row = command.review_id === "binding" ? saved : { ...saved, account_phase: "authorized",
        running_build: true, active: command.review_id === "grant" ? [grant] : [] };
      current = { ...current, missing_reads: [], reads: [row] };
      return { message: command.review_id === "grant" ? "Applies at next build." : "Saved." };
    }
    assert.fail(command.action);
  });
  const { calls, button, click, text } = ui;
  await accountField(ui, "Source", "oauth");
  await accountField(ui, "HTTPS MCP endpoint", accountUrl);
  await accountField(ui, "Type “sign in minutes.example” to confirm", "sign in minutes.example");
  await click("Sign in and list tools");
  assert.deepEqual(calls.at(-1), { action: "lookup_account", url: accountUrl, confirm: "sign in minutes.example" });
  await accountField(ui, "Available operations", "get_minutes");
  await click("Fill account and operation");
  assert.ok(button(accountButton).disabled && !button("Review 10-minute grant"));
  await verifyAccount(ui);
  await click(accountButton);
  const { binding_json, ...command } = calls.at(-1);
  assert.deepEqual(command, { action: "add_account_read", ...packageScope });
  assert.deepEqual(JSON.parse(binding_json), { kind: "oauth", url: accountUrl, operation: "get_minutes",
    account: "subject", public_arguments: {}, confirm: "read" });
  assert.match(text(), /Account · subject/);
  assert.ok(!button("Review sign-in"));
  await click("Add account read");
  assert.ok(button("Review sign-in") && !button("Review 10-minute grant"));
  await click("Review sign-in");
  await click("Sign in");
  await click("Review 10-minute grant");
  await click("Grant access");
  assert.match(text(), /Applies at next build/);
  assert.ok(button("Review member rebuild"));
  assert.deepEqual(calls.filter(c => c.action === "confirm").map(c => c.review_id), ["binding", "login", "grant"]);
});

test("live hosted reads compare the exact pin, endpoint, scope and fixed inputs before offering approval", async t => {
  const details = { ...accountDetails, hosted: hostedPin };
  const ui = await mount(t, command => command.action === "controls" ? accountSnapshot : { ...review, details });
  await accountField(ui, "Source", "hosted:0");
  await accountField(ui, "Read-only operation on the server", details.raw_operation);
  await accountField(ui, "Verified account subject ID", details.account);
  await verifyAccount(ui);
  await ui.click(accountButton);
  const command = ui.calls.at(-1);
  assert.deepEqual(JSON.parse(command.binding_json).hosted, hostedPin);
  assert.ok(ui.button("Add account read"));
  for (const change of [{ hosted: { ...hostedPin, strategy: "different" } }, { url: accountUrl + "/other" },
    { member: "other" }, { raw_operation: "other" }, { arguments_json: '{"extra":true}' },
    { account: "other" }, { secret: "extra" }, { session: {} }]) {
    assert.throws(() => checkedReview({ ...review, details: { ...details, ...change } }, command, accountSnapshot));
  }
  assert.throws(() => checkedReview({ ...review, details }, command, { ...accountSnapshot, live_account_reads: false }));
});

test("live Slack setup offers only the protected prompt and rejects substituted registrations", async t => {
  const slack = { app_id: "A123", client_id: "123.456", callback_port: 3118, browser_prompt: true };
  const details = { ...accountDetails, url: "https://mcp.slack.com/mcp", raw_operation: "slack_read_channel",
    account: "T123:U456", slack, arguments_json: '{"channel_id":"C789","limit":20}' };
  let current = { ...accountSnapshot, live_account_reads: false };
  const ui = await mount(t, command => command.action === "controls" ? current : { ...review, details });
  assert.ok(!ui.button(accountButton));
  current = { ...accountSnapshot, live_slack_available: false };
  await ui.click("Refresh");
  assert.ok(ui.document.querySelector(accountSetup + ' option[value="slack"]').disabled);
  current = accountSnapshot;
  await ui.click("Refresh");
  await accountField(ui, "Source", "slack");
  assert.doesNotMatch(ui.text(), /Private file on the host|Absolute path to the client secret file/);
  for (const [label, value] of [["Registered callback port", "3118"], ["Slack app ID", "A123"],
    ["Slack client ID", "123.456"], ["Slack workspace ID", "T123"], ["Your Slack member ID", "U456"],
    ["Public Slack channel ID", "C789"], ["Message limit (1–100)", "20"]]) await accountField(ui, label, value);
  await verifyAccount(ui);
  await ui.click(accountButton);
  assert.ok(ui.button("Add account read"));
  const registration = ui.document.querySelector('[aria-label="Host review"]').textContent;
  assert.match(registration, /Slack account · T123:U456 · App A123 · Client 123.456/);
  assert.ok(registration.includes("http://127.0.0.1:3118/mcp/oauth/callback"));
  assert.ok(registration.includes("channels:history") && registration.includes("only Slack read"));
  const command = ui.calls.at(-1);
  assert.deepEqual(JSON.parse(command.binding_json), { kind: "slack", slack, account: details.account,
    channel: "C789", limit: 20, confirm: "read" });
  for (const change of [{ client_id: "different" }, { secret_file: "/secret" }, { browser_prompt: false }]) {
    assert.throws(() => checkedReview({ ...review, details: { ...details, slack: { ...slack, ...change } } },
      command, accountSnapshot));
  }
});

test("a stale live grant review clears account controls until the host confirms sign-in again", async t => {
  const row = { ...signedIn, live_account: true };
  const snapshot = { ...controls, reads: [row] };
  const offer = { ...review, details: { ...review.details, read: { ...accountRead, complete: true, gated: true,
    live_account: true, session: "member-session", account_phase: "reauth_required" } } };
  const ui = await mount(t, command => command.action === "controls" ? snapshot : offer);
  await ui.click("Review 10-minute grant");
  assert.ok(!ui.button("Grant access") && !ui.button("Review 10-minute grant"));
  assert.match(ui.text(), /Refresh to check the current account/);
  await ui.click("Refresh");
  assert.ok(ui.button("Review 10-minute grant"));
  assert.deepEqual(ui.calls.map(command => command.action), ["controls", "review", "controls"]);
});

test("retirement checks the exact public search and never offers to retire an account route", async t => {
  const source = { ...publicSource, public_search: routeSearch };
  const row = { ...livePublic, public_read: { ...livePublic.public_read, public_search: routeSearch } };
  const account = { ...accountRead, live_account: true, gated: true, complete: true, can_retire: true };
  let reads = [account];
  const { click, button, document, calls, text } = await mount(t, command => {
    if (command.action === "controls") return { ...accountSnapshot, reads };
    if (command.action === "retire_live_read") return { ...retirement, details: { ...retirement.details, source } };
    return { message: "Canceled." };
  });
  assert.ok(!button("Review retirement"));
  assert.throws(() => checkedReview(retirement, retire, { ...accountSnapshot, reads }));
  reads = [{ ...account, active: [grant] }];
  await click("Refresh");
  assert.doesNotMatch(text(), /before reviewing retirement/);
  reads = [row];
  await click("Refresh");
  for (const changed of [publicSource, { ...source, public_search: { ...routeSearch, phrases: ["Changed"] } }]) {
    assert.throws(() => checkedReview({ ...retirement, details: { ...retirement.details, source: changed } },
      retire, { ...accountSnapshot, reads }));
  }
  await click("Review retirement");
  assert.deepEqual([...document.querySelectorAll('[aria-label="Host review"] ol li')].map(li => li.textContent),
    routeSearch.phrases);
  await click("Cancel");
  assert.deepEqual(calls.slice(-3), [retire, { action: "cancel", review_id: retirement.review_id }, { action: "controls" }]);
});

test("canceling account setup discards the prior public inspection and its search approval", async t => {
  const ui = await mount(t, command => {
    switch (command.action) {
      case "controls": return { ...searchSnapshot, ...accountSnapshot };
      case "registry": return { registry_remaining: 7, listings: [runningLead] };
      case "discover": return mapListing;
      case "inspect": return inspected;
      case "add_account_read": return { ...review, details: { ...accountDetails, url: runningLead.endpoint } };
      case "cancel": return { message: "Canceled." };
      default: assert.fail(command.action);
    }
  });
  await inspectLive(ui);
  await ui.click(addSearch);
  await ui.edit(searchName, "query");
  await ui.edit(searchPhrases, routeSearch.phrases.join("\n"));
  await verifyRead(ui);
  assert.ok(!ui.button(liveButton).disabled);
  await accountField(ui, "Read-only operation on the server", accountDetails.raw_operation);
  await accountField(ui, "Verified account subject ID", accountDetails.account);
  await verifyAccount(ui);
  await ui.click(accountButton);
  const command = ui.calls.at(-1);
  assert.equal(command.action, "add_account_read");
  assert.ok(!JSON.stringify(command).includes("Road works"));
  assert.ok(ui.button("Add account read") && !ui.button("Add public read"));
  await ui.click("Cancel");
  assert.ok(!ui.button(liveButton) && !ui.button(addSearch) && ui.button(accountButton).disabled);
  assert.deepEqual(ui.calls.slice(-2), [{ action: "cancel", review_id: review.review_id }, { action: "controls" }]);
});

const slackListing = { name: "com.slack/slack", version: "1.0", endpoint: "https://mcp.slack.com/mcp" };
const directSlack = "Use built-in Slack channel history";

test("Slack can open the protected form without sharing a registry keyword or discarding another draft", async t => {
  const ui = await mount(t, command => {
    assert.equal(command.action, "controls");
    return { ...accountSnapshot, registry_remaining: 8 };
  });
  const keyword = ".colony-running-registry input";
  await ui.edit(keyword, "unrelated");
  assert.ok(!ui.button(directSlack));
  await ui.edit(keyword, "Slack");
  await accountField(ui, "Source", "oauth");
  await accountField(ui, "HTTPS MCP endpoint", accountUrl);
  assert.ok(!ui.button(directSlack));
  await accountField(ui, "Source", "");
  await ui.click(directSlack);
  assert.ok(ui.document.querySelector(accountSetup).open);
  assert.equal(ui.document.querySelector(accountSetup + " select").value, "slack");
  assert.doesNotMatch(ui.text(), /Absolute path to the client secret file/);
  assert.ok(ui.button(accountButton).disabled);
  assert.deepEqual(ui.calls.map(c => c.action), ["controls"]);
});

test("a running colony without stop permission can keep the exact Slack listing for registered setup", async t => {
  const ui = await mount(t, command => {
    if (command.action === "controls")
      return { ...accountSnapshot, registry_remaining: 8, preview_public: true, live_public_reads: true };
    assert.equal(command.action, "registry");
    return { registry_remaining: 7, listings: [{ ...slackListing, endpoint: "https://mcp.slack.com/other" }, slackListing] };
  });
  await ui.edit(".colony-running-registry input", "slack");
  await ui.click("Search public registry for “slack”");
  assert.ok(!ui.text().includes("mcp.slack.com/other"));
  await ui.click("Keep for setup");
  const panel = ui.document.querySelector(accountSetup);
  assert.ok(panel.open && !ui.button("List tools at mcp.slack.com"));
  assert.equal(panel.querySelector("select").value, "slack");
  assert.ok([...panel.querySelectorAll("input")].every(field => field.type === "checkbox" ? !field.checked : !field.value));
  assert.doesNotMatch(ui.text(), /Use Slack channel history during setup/);
  assert.ok(ui.button(accountButton).disabled);
  await ui.click("Remove address");
  assert.equal(ui.document.querySelector(accountSetup + " select").value, "");
  assert.deepEqual(ui.calls.map(c => c.action), ["controls", "registry"]);
});

for (const canStop of [false, true]) test(`a reserved Slack slot hides the shortcut and Slack registry lead (stop ${canStop})`, async t => {
  const ui = await mount(t, command => command.action === "controls"
    ? { ...accountSnapshot, registry_remaining: 8, live_slack_available: false }
    : { registry_remaining: 7, listings: [slackListing] }, false, canStop ? () => assert.fail() : undefined);
  await ui.edit(".colony-running-registry input", "slack");
  assert.ok(!ui.button(directSlack));
  await ui.click("Search public registry for “slack”");
  assert.ok(!ui.button("Keep for setup") && !ui.button(directSlack));
  assert.ok(ui.document.querySelector(accountSetup + ' option[value="slack"]').disabled);
});

for (const kept of [false, true]) test(`refresh drops a Slack result after another operator uses the slot (kept ${kept})`, async t => {
  let available = true;
  const ui = await mount(t, command => command.action === "controls"
    ? { ...accountSnapshot, registry_remaining: 7, live_slack_available: available }
    : { registry_remaining: 7, listings: [slackListing] }, false, () => assert.fail());
  await ui.edit(".colony-running-registry input", "slack");
  await ui.click("Search public registry for “slack”");
  assert.ok(ui.button("Keep for setup"));
  if (kept) await ui.click("Keep for setup");
  available = false;
  await ui.click("Refresh");
  assert.ok(!ui.button("Keep for setup") && !ui.button("Remove address"));
  assert.ok(!ui.text().includes("mcp.slack.com"));
  assert.ok(ui.document.querySelector(accountSetup + ' option[value="slack"]').disabled);
});

test("losing the Slack slot preserves a different service chosen for setup", async t => {
  let available = true;
  const ui = await mount(t, command => command.action === "controls"
    ? { ...accountSnapshot, registry_remaining: 7, live_slack_available: available }
    : { registry_remaining: 7, listings: [runningLead] }, false, () => assert.fail());
  await ui.edit(".colony-running-registry input", "maps");
  await ui.click("Search public registry for “maps”");
  await ui.click("Keep for setup");
  available = false;
  await ui.click("Refresh");
  assert.ok(ui.button("Remove address") && ui.text().includes(runningLead.endpoint));
});

const fullMessages = [{ id: "007", text: "=Sale -3\nNext +2" }, { id: "042", text: "none" }];

test("Excel extracts multiline numbers locally and requires a fresh comparison after a format change", async t => {
  const { click, button, document, edit, text, calls } = await reviewExtract(t, JSON.stringify({ messages: fullMessages, gaps: [] }));
  await click("Review number table");
  const cells = () => [...document.querySelectorAll(".workbook-preview td")].map(cell => cell.textContent);
  assert.deepEqual(cells(), ["007", fullMessages[0].text, "-3", "007", fullMessages[0].text, "2"]);
  assert.match(text(), /No independent check yet/);
  const panel = '[aria-label="Check number table"] ';
  await edit(panel + "select", "json");
  await edit(panel + "textarea", JSON.stringify(fullMessages));
  await click("Check pasted messages");
  assert.match(text(), /All rows match the pasted messages/);
  await edit(panel + "select", "lines");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Check pasted messages");
  assert.ok(button("Download Excel workbook").disabled);
  await edit(panel + "select", "json");
  await edit(panel + "textarea", JSON.stringify([{ id: "007", text: "=Sale -3\nNext +5" }]));
  await click("Check pasted messages");
  assert.ok(button("Download Excel workbook").disabled);
  await click("Review rebuilt table");
  assert.equal(cells().at(-1), "5");
  let url;
  document.defaultView.HTMLAnchorElement.prototype.click = function () { url = this.href; };
  await click("Download Excel workbook");
  const bytes = new TextDecoder().decode(await (await fetch(url)).arrayBuffer());
  assert.ok(bytes.includes("=Sale -3\nNext +5") && bytes.includes("<v>5</v>") && !bytes.includes("<f>"));
  assert.deepEqual(calls.map(cmd => cmd.action), ["controls", "run_results"]);
});

test("the writer has to match every number in the original messages, including the second line", async t => {
  const { click, button, text, document } = await numberPreview(t,
    [["007", fullMessages[0].text, -3]], { messages: fullMessages, gaps: [] });
  assert.match(text(), /Expected 2 rows and found 1/);
  assert.ok(button("Download Excel workbook").disabled);
  await click("Review rebuilt table");
  assert.equal(document.querySelectorAll(".workbook-preview tbody tr").length, 2);
});

test("the reader's coverage statement remains mandatory for multiline number tables", async t => {
  const { button, text } = await reviewExtract(t, JSON.stringify({ messages: fullMessages, gaps: ["older history"] }));
  assert.match(text(), /reader reported gaps/);
  assert.ok(!button("Review number table"));
});

const slackRow = { ...signedIn, origin: "https://mcp.slack.com", slack_prompt: true, can_reload_slack: true,
  can_read_slack_history: true, active: [grant], public_arguments: { channel_id: "C789", limit: 20 } };
const historySelection = { action: "review", operation: "slack_history", ...accessRequest };
const historyScope = { ...slackRow.public_arguments, max_requests: 100, max_messages: 1000, max_bytes: 524288,
  operations: ["slack_read_channel", "slack_read_thread"] };
const historyOffer = { review_id: "history-review", summary: "Read channel and threads once.",
  details: { deployment: "digest", operation: "slack_history", read: slackRow, history: historyScope } };
const parentMessage = { id: "1800011111.000001", text: "No sales" };
const replyMessage = { id: "1800011111.000002", text: "=Sale -3\nNext +2", thread_ts: parentMessage.id };
const approvedHistory = { review_id: historyOffer.review_id, ...accessRequest, channel_id: "C789", complete: true,
  reason: "exhausted", requests: 2, messages: [parentMessage, replyMessage] };

test("Slack history needs a unique registered read and exact approval, including its active grant and bounds", () => {
  const check = (reads, details = {}, command = historySelection) => checkedReview(
    { ...historyOffer, details: { ...historyOffer.details, ...details } }, command, { ...runs, reads });
  assert.ok(canReadSlackHistory(slackRow) && check([slackRow]));
  assert.throws(() => check([slackRow, slackRow]));
  assert.throws(() => check([slackRow], {}, { ...historySelection, channel_id: "C999" }));
  for (const change of [{ can_read_slack_history: undefined }, { can_read_slack_history: "true" },
    { account_phase: "reauth_required" }, { can_reload_slack: false }, { origin: "https://example.org" },
    { gated: false }, { complete: false }, { active: [] }, { active: [grant, secondGrant] },
    { public_arguments: { channel_id: "C789", limit: 101 } }, { public_arguments: { channel_id: "G789", limit: 1 } }]) {
    const row = { ...slackRow, ...change };
    assert.ok(!canReadSlackHistory(row));
    assert.throws(() => check([row], { read: row }));
  }
  for (const change of [{ active: [secondGrant] }, { tool: "other" }, { identity: "other:main" }, { prompt_url: "other" }])
    assert.throws(() => check([slackRow], { read: { ...slackRow, ...change } }));
  for (const change of [{ channel_id: "C999" }, { limit: 10 }, { max_requests: 101 }, { max_messages: 500 },
    { max_bytes: 1048576 }, { operations: ["slack_read_channel"] }, { thread_ts: parentMessage.id }])
    assert.throws(() => check([slackRow], { history: { ...historyScope, ...change } }));
});

test("only the approved Slack receipt with complete chronological records can reach the table", () => {
  const check = change => checkedSlackHistory({ slack_history: { ...approvedHistory, ...change } }, historyOffer);
  assert.deepEqual(check({}), approvedHistory);
  for (const change of [{ review_id: "previous" }, { channel_id: "C999" }, { tool: "other" }, { identity: "other:main" },
    { complete: false }, { reason: "request_limit" }, { requests: 0 }, { requests: 1 }, { requests: 101 }, { requests: 1.5 },
    { unexpected: true }, { messages: [replyMessage] }, { messages: [parentMessage, parentMessage] },
    { messages: [replyMessage, parentMessage] }, { messages: [{ id: 1, text: "7" }] },
    { messages: [{ ...parentMessage, extra: true }] }, { messages: [{ ...parentMessage, text: "界".repeat(180000) }] },
    { messages: [parentMessage, replyMessage, { ...replyMessage, id: "1800011111.000003", thread_ts: replyMessage.id }] }])
    assert.equal(check(change), null);
  assert.ok(check({ complete: false, messages: [], reason: "coverage_gap" }).problem);
});

test("an eligible Slack source keeps separate account checks, revocation and rebuild available", () => {
  const snapshot = checkedControls({ ...runs, reads: [slackRow] });
  for (const operation of ["account", "verify_inputs", "login", "logout", "reload_slack", "revoke", "respawn"]) {
    assert.ok(accessOperations(slackRow).includes(operation));
    const row = { ...slackRow };
    if (operation === "revoke" || operation === "respawn") {
      for (const key of ["can_read_slack_history", "can_verify_inputs", "can_reload_slack", "account_phase", "slack_prompt"])
        delete row[key];
    }
    const extra = operation === "revoke" ? { grant_id: grant.grant_id } : {};
    const command = { ...historySelection, operation, ...extra };
    const details = { deployment: "digest", operation, read: row, ...extra };
    assert.ok(checkedReview({ ...review, details }, command, snapshot));
  }
});

test("a Slack history confirmation is single-use and its messages cannot follow a change of deployment", async t => {
  let finish;
  const { calls, click, render, button, text } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, reads: [slackRow] };
    if (command.action === "review") return historyOffer;
    return new Promise(resolve => { finish = resolve; });
  });
  await click("Review Slack history");
  const confirm = button("Read history and threads");
  await act(async () => { confirm.click(); confirm.click(); });
  assert.equal(calls.filter(command => command.action === "confirm").length, 1);
  await render("another");
  await act(async () => finish({ slack_history: approvedHistory }));
  assert.ok(!button("Review number table") && !text().includes(replyMessage.id));
});

test("a configured member request leads to an independent, confirmed Slack history workbook without model input", async t => {
  const { click, button, calls, document, text } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, reads: [slackRow] };
    if (command.action === "run_results") return withAccess(accessRequest, { text: "Claimed amount 999" });
    if (command.action === "review") return historyOffer;
    return { slack_history: approvedHistory };
  });
  await click("View results");
  assert.ok(document.querySelector('[aria-label="Suggested service access"]').contains(button("Review Slack history")));
  await click("Review Slack history");
  assert.deepEqual(calls.at(-1), historySelection);
  assert.match(text(), /C789.*slack_read_channel.*slack_read_thread.*100 requests.*1000 messages.*512 KiB.*No model/s);
  assert.ok(!button("Download Excel workbook"));
  await click("Read history and threads");
  const panel = document.querySelector('[aria-label="Slack history for Excel"]');
  assert.deepEqual(JSON.parse(panel.querySelector("pre").textContent), approvedHistory.messages);
  assert.ok(!panel.querySelector("textarea") && !button("Download Excel workbook"));
  await click("Review number table");
  assert.deepEqual([...panel.querySelectorAll("td")].map(td => td.textContent),
    [replyMessage.id, replyMessage.text, "-3", replyMessage.id, replyMessage.text, "2"]);
  let url;
  document.defaultView.HTMLAnchorElement.prototype.click = function () { url = this.href; };
  await click("Download Excel workbook");
  const bytes = new TextDecoder().decode(await (await fetch(url)).arrayBuffer());
  assert.ok(bytes.includes(replyMessage.text) && bytes.includes("<v>2</v>") && !bytes.includes("<f>") && !bytes.includes("Claimed amount"));
  assert.deepEqual(calls.map(command => command.action), ["controls", "run_results", "review", "confirm"]);
  assert.deepEqual(calls.at(-1), { action: "confirm", review_id: historyOffer.review_id });
  await click("Close Slack history");
  assert.ok(!text().includes(replyMessage.id) && button("Review Slack history"));
});

test("cancel, gaps, bad source data and a lost decision never export partial or stale Slack history", async t => {
  let response;
  const { click, button, text, calls } = await mount(t, command => {
    if (command.action === "controls") return { ...runs, reads: [slackRow] };
    if (command.action === "review") return historyOffer;
    if (command.action === "cancel") return { message: "Cancelled" };
    if (!response) throw new Error("unverified Slack details");
    return { slack_history: { ...approvedHistory, ...response } };
  });
  await click("Review Slack history");
  await click("Cancel");
  assert.ok(!calls.some(command => command.action === "confirm"));
  for (const [change, problem] of [
    [{ complete: false, messages: [], reason: "message_limit" }, /Incomplete Slack history.*message limit/],
    [{ messages: [{ ...parentMessage, text: "1e3" }] }, /unsupported number notation/],
    [{ messages: [parentMessage] }, /No numbers/],
    [{ channel_id: "C999" }, /could not be verified/], [null, /could not be verified/],
  ]) {
    response = change;
    await click("Review Slack history");
    await click("Read history and threads");
    assert.match(text(), problem);
    assert.doesNotMatch(text(), /unverified Slack details|C999/);
    assert.ok(!button("Review number table") && !button("Download Excel workbook") && !button("Read history and threads"));
    await click("Refresh");
  }
});

test("Excel holds the writer download when a message extract ends before its coverage statement", async t => {
  const ui = await mount(t, command => command.action === "controls" ? runs : { ...results,
    outputs: [{ ...outputs[0], text: '{"messages":[{"id":"007","text":"Sale -3"}]' },
      { ...outputs[1], text: JSON.stringify({ headers: numberHeaders, rows: [["007", "Sale -3", -3]] }) }] });
  await ui.click("View results");
  const previews = [...ui.document.querySelectorAll("button")].filter(b => b.textContent === "Review Excel download");
  await act(async () => previews[1].click());
  assert.ok(ui.button("Download Excel workbook").disabled);
  assert.match(ui.text(), /empty gaps array/);
});

const writeScope = { member: read.identity, operation: "issues.create", resource: "tracker", purpose: "record-bug" };
const writeSource = { identity: read.identity, tool: "issues_read", origin: "https://issues.example", account_required: true };
const writeTool = { server: "issues", tool: "connect_write_" + "1".repeat(32), raw_operation: "create_issue" };
const writeRoute = { ...writeScope, ...writeTool, origin: writeSource.origin, account_required: true };
const writeProvenance = { request_id: "b".repeat(64), proposal_id: "a".repeat(64),
  run_id: "f9b7c1d0-9305-49ba-b5c4-2ce3e5cd5fea", step: "collect" };
const writeSnapshot = { ...controls, write_sources: [writeSource], write_scopes: [writeScope],
  write_routes: [writeRoute], write_proposals: [{ ...writeScope, ...writeProvenance, status: "pending" }] };
const writeSetup = { ...writeSnapshot, write_routes: [], write_proposals: [] };
const writeSetupCommand = { action: "add_write_route", ...writeScope, identity: writeSource.identity,
  tool: writeSource.tool, raw_operation: writeRoute.raw_operation, confirm: "inspect issues.example" };
const writeDetails = { deployment: "digest", definition_sha256: "d".repeat(64),
  provider_description: "<iframe>Untrusted</iframe>", input_schema_json: '{"type":"object","maximum":9007199254740993}',
  destination: { project: "tracker", ...writeScope, ...writeTool, url: "https://issues.example/mcp", account: "subject" } };
const writeOffer = { review_id: "54af1b67-75cf-4d1a-bb53-8135547c3a10", summary: "Host review",
  details: { ...writeDetails, ...writeProvenance, operation: "review_write", session: "76ab11cf-3e85-449f-89a8-2546711459dc",
    arguments_json: JSON.stringify({ title: "<img src=x>", labels: ["one", "two"], content: "before\u202eafter" }) } };
const routeOffer = { ...writeOffer, details: { ...writeDetails, operation: "add_write_route",
  source: { identity: writeSource.identity, tool: writeSource.tool } } };
const reviewWrite = { action: "review_write", proposal_id: writeProvenance.proposal_id };
const writeSection = '[aria-label="Service writes"]';
const writeConfirm = { action: "confirm", review_id: writeOffer.review_id };
const receiptFor = status => ({ message: "server message", write_receipt: { status,
  request_id: writeProvenance.request_id, digest: writeProvenance.proposal_id } });
const checkWrite = ui => act(async () => ui.document.querySelector('[aria-label="Host review"] input[type=checkbox]').click());

test("write setup keeps account destinations with their own member and requires explicit inspection and approval", async t => {
  let current = { ...writeSetup, write_sources: [writeSource, { ...writeSource, identity: "editor:main" }] };
  const ui = await mount(t, command => {
    if (command.action === "controls") return current;
    if (command.action === "add_write_route") return routeOffer;
    current = writeSnapshot;
    return { message: "Destination saved." };
  });
  const { edit, click, calls, button, document } = ui;
  assert.doesNotMatch(document.querySelector(writeSection).textContent, /editor:main/);
  await edit(writeSection + " select", "0");
  await edit(writeSection + " input", "create_issue");
  const confirmation = writeSection + " label:last-of-type input";
  await edit(confirmation, "inspect wrong.example");
  assert.ok(button("Inspect write destination").disabled);
  await edit(confirmation, "inspect issues.example");
  await click("Inspect write destination");
  assert.deepEqual(calls.at(-1), writeSetupCommand);
  const panel = document.querySelector('[aria-label="Host review"]');
  assert.match(panel.textContent, /create_issue.*https:\/\/issues.example\/mcp.*subject.*9007199254740993/s);
  assert.ok(!panel.querySelector("iframe") && !button("Approve one write"));
  await click("Save write destination");
  assert.deepEqual(calls.slice(-2), [writeConfirm, { action: "controls" }]);
  assert.ok(button("Review proposed write"));
});

test("write approval shows the full inert call and sends only one reviewed ID even on double click", async t => {
  const ui = await mount(t, command => command.action === "controls" ? writeSnapshot
    : command.action === "review_write" ? writeOffer : receiptFor("acknowledged"));
  const { click, document, button, calls, text } = ui;
  await click("Review proposed write");
  assert.deepEqual(calls.at(-1), reviewWrite);
  const panel = document.querySelector('[aria-label="Host review"]');
  assert.equal(panel.querySelector("pre").textContent, writeOffer.details.arguments_json.replace("\u202e", "\\u202e"));
  assert.ok(!panel.querySelector("img, iframe"));
  assert.ok(button("Approve one write").disabled);
  await checkWrite(ui);
  const approve = button("Approve one write");
  await act(async () => { approve.click(); approve.click(); });
  assert.deepEqual(calls, [{ action: "controls" }, reviewWrite, writeConfirm, { action: "controls" }]);
  assert.match(text(), /acknowledged the call.*Verify the change/);
  assert.ok(!button("Review proposed write") && !button("Approve one write"));
});

test("canceling a write decision preserves the proposal, rejecting it is a separate review", async t => {
  const reject = { ...writeOffer, review_id: "12cc4fce-2c19-4036-89e6-60922c28111c",
    details: { ...writeOffer.details, operation: "reject_write", session: null } };
  const ui = await mount(t, command => {
    if (command.action === "controls") return writeSnapshot;
    if (command.action === "review_write") return writeOffer;
    if (command.action === "reject_write") return reject;
    if (command.action === "cancel") return { message: "Canceled." };
    return receiptFor("rejected");
  });
  await ui.click("Review proposed write");
  await ui.click("Cancel");
  await ui.click("Review rejection");
  assert.ok(!ui.button("Approve one write"));
  await ui.click("Reject proposal");
  assert.match(ui.text(), /Rejected. No call was made/);
  assert.deepEqual(ui.calls.slice(2), [{ action: "cancel", review_id: writeOffer.review_id }, { action: "controls" },
    { action: "reject_write", proposal_id: writeProvenance.proposal_id },
    { action: "confirm", review_id: reject.review_id }, { action: "controls" }]);
});

test("a lost write receipt blocks replay and refresh can recover the destination's recorded status", async t => {
  let snapshot = writeSnapshot;
  const ui = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "review_write") return writeOffer;
    throw new Error("private-canary");
  });
  await ui.click("Review proposed write");
  await checkWrite(ui);
  await ui.click("Approve one write");
  assert.match(ui.text(), /Outcome uncertain.*may have reached/);
  assert.doesNotMatch(ui.text(), /private-canary/);
  snapshot = { ...writeSnapshot, write_proposals_complete: false, write_proposals: [] };
  await ui.click("Refresh");
  assert.match(ui.text(), /This list is incomplete/);
  assert.match(ui.text(), /oldest pending requests first/);
  assert.match(ui.text(), /Outcome uncertain/);
  assert.ok(!ui.button("Review proposed write") && !ui.button("Approve one write"));
  snapshot = { ...writeSnapshot, write_proposals: [{ ...writeSnapshot.write_proposals[0], status: "refused" }] };
  await ui.click("Refresh");
  assert.match(ui.text(), /Core refused the call before dispatch/);
  assert.doesNotMatch(ui.text(), /Outcome uncertain/);
  assert.equal(ui.calls.filter(c => c.action === "confirm").length, 1);
});

test("a missing confirmation permits a fresh review only after the host reports the same request still pending", async t => {
  let snapshot = writeSnapshot;
  let review = writeOffer;
  const ui = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "review_write") return review;
    throw new Error("expired confirmation");
  });
  await ui.click("Review proposed write");
  await checkWrite(ui);
  await ui.click("Approve one write");
  assert.ok(!ui.button("Review proposed write"));
  for (const change of [{ request_id: "c".repeat(64) }, { proposal_id: "d".repeat(64) }]) {
    snapshot = { ...writeSnapshot, write_proposals: [{ ...writeSnapshot.write_proposals[0], ...change }] };
    await ui.click("Refresh");
    assert.ok(!ui.button("Review proposed write"));
  }
  snapshot = writeSnapshot;
  await ui.click("Refresh");
  assert.match(ui.text(), /earlier approval may still be in progress/);
  review = { ...writeOffer, review_id: "2a8afd30-2a54-4968-a478-4f6227e0bd5b" };
  await ui.click("Review proposed write");
  assert.match(ui.document.querySelector('[aria-label="Host review"]').textContent, /earlier approval may still be in progress/);
  assert.ok(ui.button("Approve one write").disabled);
  assert.equal(ui.calls.filter(c => c.action === "confirm").length, 1);
});

test("a recorded uncertain write cannot be re-approved from a stale pending snapshot", async t => {
  const ui = await mount(t, command => command.action === "controls" ? writeSnapshot
    : command.action === "review_write" ? writeOffer : receiptFor("uncertain"));
  await ui.click("Review proposed write");
  await checkWrite(ui);
  await ui.click("Approve one write");
  await ui.click("Refresh");
  assert.match(ui.text(), /Outcome uncertain/);
  assert.ok(!ui.button("Review proposed write") && !ui.button("Review rejection"));
});

test("write review and receipts must match the host-held proposal, destination, source and decision", async () => {
  const { checkedWriteReview, writeReceipt, writeControls, routeCommand } = await import("./colony-writes.mjs");
  assert.ok(checkedWriteReview(writeOffer, reviewWrite, writeSnapshot));
  for (const change of [{ proposal_id: "f".repeat(64) }, { run_id: writeOffer.review_id }, { step: "other" },
    { request_id: "f".repeat(64) }, { operation: "reject_write" }, { session: null }, { input_schema_json: "[]" },
    { arguments_json: '{"x":{"_meta":{}}}' }, { arguments_json: '{"x":9007199254740993}' },
    { arguments_json: '{"a":1.5}' }, { unexpected: true },
    ...[{ raw_operation: "change" }, { member: "editor:main" }, { tool: "other" }, { account: null },
      { url: "https://other.example/mcp" }].map(patch => ({ destination: { ...writeDetails.destination, ...patch } }))]) {
    assert.throws(() => checkedWriteReview({ ...writeOffer, details: { ...writeOffer.details, ...change } },
      reviewWrite, writeSnapshot));
  }
  assert.throws(() => checkedWriteReview(routeOffer, { ...writeSetupCommand, tool: "other" }, writeSetup));
  const publicCommand = { action: "add_write_route", ...writeScope, raw_operation: writeTool.raw_operation,
    url: writeDetails.destination.url, confirm: writeSetupCommand.confirm };
  const direct = { ...routeOffer, details: { ...routeOffer.details, source: { url: publicCommand.url },
    destination: { ...writeDetails.destination, account: null } } };
  assert.ok(checkedWriteReview(direct, publicCommand, { ...writeSetup, write_sources: [] }));
  assert.throws(() => checkedWriteReview(direct, { ...publicCommand, url: publicCommand.url + "/other" }, writeSetup));
  const slack = { ...writeSource, origin: "https://mcp.slack.com" };
  assert.ok(routeCommand(writeScope, slack, "post_message", "inspect mcp.slack.com"));
  assert.equal(routeCommand(writeScope, { url: slack.origin + "/mcp" }, "post_message", "inspect mcp.slack.com"), undefined);
  assert.equal(writeControls({ ...writeSnapshot, write_error: "unavailable" }), null);
  assert.equal(writeControls({ ...writeSnapshot, write_proposals: [...writeSnapshot.write_proposals, ...writeSnapshot.write_proposals] }), null);
  for (const status of ["uncertain", "refused", "acknowledged"])
    assert.equal(writeReceipt(receiptFor(status), writeOffer.details).status, status);
  for (const status of ["rejected", "done"]) assert.equal(writeReceipt(receiptFor(status), writeOffer.details), null);
  const stale = receiptFor("acknowledged");
  stale.write_receipt.digest = "f".repeat(64);
  assert.equal(writeReceipt(stale, writeOffer.details), null);
});

const studioId = "2cae529a-580d-45b8-bc76-c167beec50ea";
const studioBinding = "b".repeat(64);
const studioPlan = { ...controls, studio: { active: false }, workflows: {
  prototype: controls.workflows.briefing, improve: controls.workflows.briefing },
  publications: [{ member: "producer:main", resource: "studio-daily", purpose: "game-release" }],
  builds: [], builds_complete: true };
const studioActive = { active: true, id: studioId };
const studioLimits = { listen: "127.0.0.1:0", max_releases: 8, sample_per_arm: 20, min_lift_bps: 1000 };
const studioPolicy = { ...studioLimits, binding: studioBinding, expires_unix: 1900000000 };
const studioOffer = details => ({ review_id: "studio-review", summary: "Check studio settings",
  details: { deployment: studioBinding, ...details } });
const startReview = { operation: "studio_start", policy: studioPolicy, days: 1, preview: { games: [], experiments: [] },
  workflows: studioPlan.workflows, schedules: [], publications: studioPlan.publications };
const arm = { content_sha256: "d".repeat(64), visits: 12, replays: 3 };
const trial = { control: arm, candidate: { content_sha256: "e".repeat(64), visits: 10, replays: 5 } };
const game = { ...arm, game: "game-0123456789abcdef", title: "Pebbles", rollback_sha256: "c".repeat(64), trial };
const player = { ...studioActive, policy: studioPolicy, url: "http://127.0.0.1:5100/#b7a9e976-68c7-419a-822a-e53923e3b450",
  games: [game], releases: 2, deliveries: [], experiments: [{ game: game.game, ...trial, outcome: "retained" }] };

test("studio review binds the limits, catalog, approved publications and current schedules", () => {
  const command = { action: "studio_start", days: 1, ...studioLimits };
  const schedule = { id: "job", flow: "prototype", revision: 1, phase: "active", current: true, time: "09:00", timezone: "UTC" };
  const snapshot = { ...studioPlan, schedules: [{ ...schedule, next_due_at_utc: null },
    { ...schedule, id: "old", current: false }, { ...schedule, id: "other", flow: "briefing" }] };
  const verify = patch => checkedReview(studioOffer({ ...startReview, schedules: [schedule], ...patch }), command, snapshot);
  assert.ok(verify({}));
  for (const change of [{ operation: "studio_stop" }, { deployment: teamSha256 }, { days: 2 }, { publications: [] },
    { workflows: {} }, { preview: {} }, { schedules: [] }, { schedules: [{ ...schedule, time: "01:00" }] },
    { preview: { games: [game], experiments: [] } }, { confirm: true }]) assert.throws(() => verify(change));
  for (const change of [{ listen: "10.0.0.1:5000" }, { max_releases: 64 }, { sample_per_arm: 5 }, { min_lift_bps: 1 },
    { binding: teamSha256 }, { expires_unix: "never" }]) assert.throws(() => verify({ policy: { ...studioPolicy, ...change } }));
});

test("studio authorization is explicit, private by default, and separate from daily work", async t => {
  let snapshot = studioPlan;
  let offer = startReview;
  const { calls, click, button, document, edit, text } = await mount(t, command => {
    if (command.action === "controls") return snapshot;
    if (command.action === "studio_start") return studioOffer(offer);
    if (command.action === "confirm") snapshot = { ...snapshot, studio: studioActive };
    return { message: "Decision received." };
  });
  assert.deepEqual(calls, [{ action: "controls" }]);
  await click("Review studio access");
  assert.deepEqual(calls.at(-1), { action: "studio_start", days: 1, ...studioLimits });
  assert.match(text(), /8 releases.*10 percentage points.*20 visits.*producer:main.*studio-daily/s);
  await click("Cancel");
  const section = '[aria-label="Game studio"] ';
  await edit(section + "select", "lan");
  const address = section + 'input[placeholder="192.168.1.20"]';
  for (const ip of ["8.8.8.8", "192.168.1.300", "127.0.0.1", "0.0.0.0"]) {
    await edit(address, ip);
    assert.ok(button("Review studio access").disabled);
  }
  await edit(address, "10.1.2.3");
  await edit(section + 'input[step="0.01"]', "2.25");
  const policy = { ...studioPolicy, listen: "10.1.2.3:0", min_lift_bps: 225 };
  offer = { ...offer, policy, preview: { games: [{ ...game, trial: { ...trial, sample_per_arm: 8, min_lift_bps: 25 } }],
    experiments: [] } };
  await click("Review studio access");
  assert.match(text(), /unfinished trial.*8 visits.*0.25 percentage points/s);
  assert.ok(!button("Approve and start studio"));
  await click("Cancel");
  offer = { ...startReview, policy };
  await click("Review studio access");
  assert.deepEqual(calls.at(-1), { action: "studio_start", days: 1, ...studioLimits, listen: policy.listen, min_lift_bps: 225 });
  assert.match(document.querySelector('[aria-label="Host review"]').textContent, /unencrypted.*2.25 percentage points/s);
  await click("Approve and start studio");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: "studio-review" }, { action: "controls" }]);
  assert.ok(!calls.some(command => ["studio_status", "daily", "run_once"].includes(command.action)));
  assert.ok(button("Show player link and metrics") && button("Review studio stop"));
  await click("Set up daily improve");
  assert.equal(document.querySelector(dailyForm + " select").value, "improve");
  assert.equal(document.querySelector(dailyForm + " input[type=time]").value, "17:00");
  assert.equal(calls.at(-1).action, "controls");
});

test("studio status keeps the private player link out of automatic controls and every decision", async t => {
  let status = player;
  const { calls, click, button, document, text } = await mount(t, command => {
    if (command.action === "controls") return { ...studioPlan, studio: studioActive };
    if (command.action === "studio_status") return status;
    if (command.action === "studio_stop") return studioOffer({ operation: command.action, id: studioId });
    if (command.action === "studio_rollback") return studioOffer({ operation: command.action, id: studioId, game: game.game,
      current: command.current, restore: status.games[0].trial ? game.content_sha256 : game.rollback_sha256 });
    return { message: "Recorded." };
  });
  const show = "Show player link and metrics";
  const link = () => document.querySelector('[aria-label="Game studio"] a');
  assert.ok(!link());
  await click(show);
  assert.deepEqual(calls.at(-1), { action: "studio_status" });
  assert.equal(link().href, player.url);
  assert.equal(link().rel, "noopener noreferrer");
  assert.ok(!button("Review game retirement"));
  assert.match(text(), /Pebbles.*12 visits · 3 replays · 25.0%.*10 visits · 5 replays · 50.0%.*Control retained/s);
  await click("Review ending trial");
  assert.ok(!link() && !text().includes(player.url));
  assert.deepEqual(calls.at(-1), { action: "studio_rollback", game: game.game, current: trial.candidate.content_sha256 });
  assert.match(text(), /Remove.*eeee.*Restore.*dddd/s);
  assert.match(text(), /Runs already in progress cannot publish games/);
  await click("Roll back game");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: "studio-review" }, { action: "controls" }]);
  status = { ...player, games: [{ ...game, trial: null }] };
  await click(show);
  await click("Review rollback");
  assert.deepEqual(calls.at(-1), { action: "studio_rollback", game: game.game, current: game.content_sha256 });
  await click("Cancel");
  await click("Review studio stop");
  assert.ok(!link() && button("Stop studio"));
  assert.deepEqual(calls.at(-1), { action: "studio_stop" });
  await click("Stop studio");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: "studio-review" }, { action: "controls" }]);
});

test("unverified player replies cannot become links, rollbacks or raw error messages", async t => {
  let reply;
  const { click, button, document, text } = await mount(t, command => command.action === "controls"
    ? { ...studioPlan, studio: studioActive } : reply);
  const token = player.url.split("#")[1];
  for (const change of [{ id: token }, { games: [game, game] }, { games: [{ ...game, replays: 500 }] },
    { url: "http://10.0.0.1:5100/#" + token }, { url: "javascript:alert(1)" },
    { url: player.url + "?x" }, { policy: { ...studioPolicy, listen: "127.0.0.1:8080" } }]) {
    reply = { ...player, ...change };
    await click("Show player link and metrics");
    assert.ok(!document.querySelector('[aria-label="Game studio"] a') && !button("Review ending trial"));
    assert.ok(!text().includes(token) && button("Review studio stop"));
  }
  reply = studioOffer({ operation: "studio_stop", id: token });
  await click("Review studio stop");
  assert.ok(!button("Stop studio") && !text().includes(token));
});


test("studio retirement frees one slot only after verifying the exact live game and decision", async t => {
  const delivery = { run_id: "12345678-90ab-71c2-abcd-000000000001", flow: "prototype", game: game.game,
    content_sha256: game.content_sha256, outcome: "delivered" };
  const skipped = { run_id: "12345678-90ab-71c2-abcd-000000000002", flow: "improve", game: null,
    content_sha256: null, outcome: "skipped" };
  const failed = { ...skipped, run_id: "12345678-90ab-71c2-abcd-000000000003", outcome: "failed" };
  let deliveries = [failed, skipped, delivery];
  let current = game.rollback_sha256;
  const { calls, click, button, text } = await mount(t, command => {
    if (command.action === "controls") return { ...studioPlan, studio: studioActive };
    if (command.action === "studio_status") return { ...player, games: [{ ...game, trial: null }], deliveries };
    if (command.action === "studio_retire") return studioOffer({ operation: command.action, id: studioId, game: game.game, current });
    return { message: "Recorded." };
  });
  await click("Show player link and metrics");
  assert.match(text(), /Latest improve · Failed.*Check the run.*No game qualified.*Game published/s);
  assert.ok(text().includes(delivery.run_id) && text().includes(delivery.content_sha256));
  await click("Review game retirement");
  assert.deepEqual(calls.at(-1), { action: "studio_retire", game: game.game, current: game.content_sha256 });
  assert.ok(!button("Retire game") && !text().includes(delivery.run_id));
  current = game.content_sha256;
  deliveries = [{ ...delivery, outcome: "arbitrary untrusted message" }];
  await click("Show player link and metrics");
  assert.match(text(), /Delivery history unavailable/);
  assert.ok(!text().includes("arbitrary untrusted message"));
  await click("Review game retirement");
  assert.match(text(), /free one game slot.*release budget/s);
  assert.match(text(), /Runs already in progress cannot publish games/);
  await click("Retire game");
  assert.deepEqual(calls.slice(-2), [{ action: "confirm", review_id: "studio-review" }, { action: "controls" }]);
});

test("a studio schedule requires the publishing notice from the host even while stopped", async t => {
  const { calls, click, text, button } = await mount(t, command => {
    if (command.action === "controls") return studioPlan;
    const offer = dailyOffer(command, "{}", studioBinding, studioPlan);
    if (command.flow === "improve") offer.details.studio = true;
    return offer;
  });
  await click("Set up daily prototype");
  await click("Review daily schedule");
  assert.ok(!button("Schedule daily run"));
  assert.match(text(), /Nothing was confirmed/);
  await click("Set up daily improve");
  await click("Review daily schedule");
  assert.match(text(), /publish games or start comparisons automatically/);
  assert.ok(button("Schedule daily run"));
  assert.deepEqual(calls.map(call => call.action), ["controls", "daily", "daily"]);
});
