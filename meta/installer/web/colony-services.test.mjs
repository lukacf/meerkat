import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { test } from "node:test";
import React, { act } from "react";
import { checkPreview, endpointHost, fixedArguments, prepareReads, requiredArgumentRows, savedSourceSummary, scopeKey, slackChannelIds, suggestedRows,
  validRegistryLead, validRegistryPackage } from "./colony-services.mjs";
import { checkPackageReview, checkPackageTools, checkSelectedPackage, packageError } from "./colony-package.mjs";
import { loadTestModule } from "./test-support/bundle.mjs";

const { JSDOM } = createRequire(new URL("../../console/package.json", import.meta.url))("jsdom");
const { ColonyServices } = await loadTestModule("colony-services.jsx");
const need = { member: "writer:main", resource: "trail-map", purpose: "update", operation: "map.read" };
const scope = { ...need, tool: "map", server: "connect-1" };
const hosted = { identity: { publisher: "example", name: "maps", version: "1" },
  strategy: "hosted", library_digest: "a".repeat(64) };
const endpoint = "https://maps.example/mcp", operation = "get_map", definition_sha256 = "b".repeat(64);
const services = { required: [scope], authorized: false, ready: false, accounts: {}, servers: [],
  allow_report: true, allow_public: true, hosted: [{ hosted, endpoint }],
  profiles: [{ endpoint, operation, definition_sha256 }] };
const preview = { review_id: "single-use", destination_sha256: "c".repeat(64),
  review: { project: "trails", snapshots: [{ ...need, tool: "map", operator_reviewed: false, data: { text: "Path closed" } }] } };

test("only the chosen bindings travel in host order, with exact public argument types", () => {
  const args = [{ name: "number", type: "integer", value: "42" },
    { name: "open", type: "boolean", value: "false" }, { name: "slug", type: "identifier", value: "a/b" }];
  const account = "subject", confirmed = true;
  const drafts = [{ kind: "report", path: "/private/report.json", age: "60", text: "unused" },
    { kind: "hosted", hosted, account, operation, args, confirmed, url: "unused", resultKib: 64 },
    { kind: "oauth", account, operation, confirmed, url: endpoint, hosted, resultKib: 64 }];
  assert.deepEqual(prepareReads({ ...services, required: [scope, scope, scope] }, drafts), {
    action: "prepare",
    bindings: [{ kind: "report", path: "/private/report.json", max_age_seconds: 60 },
      { kind: "hosted", hosted, operation, account, public_arguments: { number: 42, open: false, slug: "a/b" }, confirm: "read" },
      { kind: "oauth", url: endpoint, operation, account, public_arguments: {}, confirm: "read" }],
  });
  for (const draft of [{ ...drafts[0], age: "604801" }, { ...drafts[1], confirmed: false },
    { ...drafts[2], url: "https://user@example.com" }, { kind: "text", text: " " }])
    assert.throws(() => prepareReads(services, [draft]), /trail-map/);
  for (const row of [{ ...args[0], value: "9007199254740992" }, { ...args[0], value: "1.2" },
    { ...args[1], value: "" }, { ...args[2], value: "free text" }, { ...args[2], name: "number" }])
    assert.throws(() => fixedArguments([args[0], row]));
  for (const url of ["http://example.com/", endpoint + "?", endpoint + "#fragment", "https://x/a/../b"])
    assert.equal(endpointHost(url), "");
  for (const snapshots of [[], [scope, scope], [{ ...scope, member: "other:main" }]])
    assert.throws(() => checkPreview({ ...preview, review: { project: "trails", snapshots } },
      services, [{ kind: "text", text: "Path closed" }]), /does not match/);
});

// Exercise the mounted controls at their host request boundary. No provider,
// account, file or network is touched.
async function mount(t, initial = services, refresh) {
  const { window } = new JSDOM("<main></main>", { url: "http://localhost/" });
  const { document } = window;
  const globals = { window, document, IS_REACT_ACT_ENVIRONMENT: true };
  const saved = Object.keys(globals).map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)]);
  Object.assign(globalThis, globals);
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.querySelector("main"));
  t.after(async () => {
    await act(async () => root.unmount());
    window.close();
    for (const [name, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  });
  const calls = [], ready = [];
  let reply;
  const request = async command => {
    calls.push(command);
    if (reply instanceof Error) throw reply;
    return reply;
  };
  const onReady = value => ready.push(value);
  const render = (value, requestedRead) => act(async () => root.render(React.createElement(ColonyServices,
    { services: value, project: "trails", request, refresh, busy: false, onReady, requestedRead })));
  await render(initial);
  const button = label => [...document.querySelectorAll("button")].find(node => node.textContent === label);
  const click = async (label, response) => {
    reply = response;
    assert.ok(button(label) && !button(label).matches(":disabled"), label);
    await act(async () => button(label).click());
  };
  const edit = async (label, value, index = 0) => {
    const field = [...document.querySelectorAll("label")].filter(node => node.firstElementChild.textContent === label)[index];
    assert.ok(field, label);
    const input = field.querySelector("input, select, textarea");
    await act(async () => {
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value").set.call(input, value);
      input.dispatchEvent(new window.Event(input.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
    });
  };
  return { document, window, ready, render, calls, click, edit, button };
}

test("a private preview can be edited, requires typed approval, and never enables deploy on its own", async t => {
  const { edit, click, calls, ready, button, document, render, window } = await mount(t,
    { ...services, allow_report: false, allow_public: false });
  assert.doesNotMatch(document.body.textContent, /Public MCP|Local JSON|maps.example/);
  assert.deepEqual(calls, []);
  await edit("Source", "text");
  await edit("Fixed excerpt", "Path closed");
  await click("Review service access", preview);
  assert.deepEqual(calls, [{ action: "prepare", bindings: [{ kind: "text", text: "Path closed" }] }]);
  assert.match(document.body.textContent, /Path closed/);
  assert.match(document.body.textContent, /Replacing an approved source requires a separate project/);
  const label = "Type trails to approve this service setup";
  await edit(label, "trails");
  await click("Edit sources");
  assert.equal(calls.length, 1);
  await click("Review service access", { ...preview, review_id: "another" });
  assert.ok(button("Approve service setup").disabled);
  await edit(label, "trails");
  await click("Approve service setup", new Error("Expired review"));
  assert.match(document.body.textContent, /Expired review/);
  assert.ok(!button("Approve service setup"));
  await click("Review service access", { ...preview, review_id: "latest" });
  await edit(label, "trails");
  await click("Approve service setup", { destination_sha256: preview.destination_sha256 });
  assert.deepEqual(calls.at(-1), { action: "authorize", destination_sha256: preview.destination_sha256,
    review_id: "latest", confirm: "trails" });
  assert.ok(!ready.includes(true));
  await render({ ...services, ready: true, authorized: true, destination_sha256: preview.destination_sha256 });
  assert.equal(ready.at(-1), true);
  assert.doesNotMatch(document.body.textContent, /Path closed/);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

for (const optional of [false, true]) {
  test(`${optional ? "optional" : "startup"} fixed excerpts preserve pasted lines and columns through review and editing`, async t => {
    const { edit, click, calls, button, document } = await mount(t,
      optional ? { ...services, required: [], optional: [scope] } : services);
    const text = "\n  Alex: Path closed\nSam: Use the east trail\n\n" + "Trail\tDistance\tUnit\nEast\t3\tkm\n".repeat(160) + "\t  ";
    const review = value => ({ ...preview, review: { project: "trails", snapshots: [
      { ...preview.review.snapshots[0], operator_reviewed: optional, data: { text: value } },
    ] } });
    await edit("Source", "text");
    assert.ok(!document.querySelector("textarea").hasAttribute("maxlength"));
    await edit("Fixed excerpt", text.replaceAll("\n", "\r\n"));
    assert.equal(document.querySelector("textarea").value, text);
    assert.deepEqual(calls, []);
    for (const altered of [text.replaceAll("\n", ""), text.replaceAll("\t", " "), text.trim()]) {
      await click("Review service access", review(altered));
      assert.match(document.body.textContent, /does not match the selected reads/);
      assert.ok(!button("Approve service setup"));
    }
    await click("Review service access", review(text));
    assert.deepEqual(calls, Array(4).fill({ action: "prepare", bindings: [{ kind: "text", text }] }));
    assert.equal(document.querySelector('[aria-label="Service access review"] pre').textContent, text);
    assert.ok(button("Approve service setup").disabled);
    await click("Edit sources");
    assert.equal(document.querySelector("textarea").value, text);
  });
}

test("fixed excerpts reject whitespace alone and control characters except line feeds and tabs", async t => {
  const { edit, click, calls, document } = await mount(t);
  await edit("Source", "text");
  for (const text of [" \t\n\u00a0", "abc\u0000def", "abc\u0085def"]) {
    await edit("Fixed excerpt", text);
    await click("Review service access");
    assert.match(document.querySelector('[role="alert"]').textContent, /whitespace|control characters/);
  }
  assert.deepEqual(calls, []);
  for (let code = 0; code <= 159; code++) {
    if (code === 9 || code === 10 || (code >= 32 && code < 127)) continue;
    const text = "one" + String.fromCharCode(code) + "two";
    assert.throws(() => prepareReads(services, [{ kind: "text", text }]), /control characters/);
  }
});

test("registry selection never sends an inspection or grants a read implicitly", async t => {
  const { edit, click, calls, button, document } = await mount(t);
  await edit("Source", "public");
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", { listings: [{ name: "Maps", endpoint, version: "1" }] });
  await click("Use this address");
  assert.deepEqual(calls, [{ action: "registry", keyword: "maps", confirm: "search" }]);
  assert.ok(button("List tools at maps.example").disabled);
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await click("List tools at maps.example", { url: endpoint, operations: [operation] });
  assert.deepEqual(calls.at(-1), { action: "discover", url: endpoint, confirm: "inspect maps.example" });
  assert.ok(button("Review tool definition").disabled);
  await edit("Operation reported by the server", operation);
  await click("Review tool definition", { url: endpoint, operation, definition_sha256,
    description: "<img src=x>", input_schema: { type: "object" } });
  assert.deepEqual(calls.at(-1), { action: "inspect", url: endpoint, operation });
  assert.equal(document.querySelectorAll("img").length, 0);
  const check = () => document.querySelector('[type="checkbox"]');
  await act(async () => check().click());
  await click("Add argument");
  assert.equal(check().checked, false);
  await edit("Name", "trail");
  await edit("Type", "integer");
  await edit("Value", "42");
  await click("Review service access");
  assert.equal(calls.length, 3);
  await act(async () => check().click());
  await click("Review service access", new Error("Host rejected these arguments"));
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [{ kind: "public", url: endpoint, operation,
    definition_sha256, public_arguments: { trail: 42 }, confirm: "read" }] });
  assert.match(document.body.textContent, /Host rejected these arguments/);
  await edit("Public HTTPS MCP endpoint", "https://new.example/");
  assert.ok(!check());
  assert.doesNotMatch(document.body.textContent, /Definition SHA-256/);
});

test("registry pages require a click even after an empty page and preserve distinct listings", async t => {
  const { edit, click, calls, button, document } = await mount(t);
  const first = "a".repeat(64), second = "b".repeat(64);
  const search = { action: "registry", keyword: "maps", confirm: "search" };
  const listing = { name: "Maps", endpoint, version: "1" };
  const choices = () => [...document.querySelectorAll("button")].filter(b => b.textContent === "Use this address");
  await edit("Source", "public");
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", { listings: [], next_after: first });
  assert.deepEqual(calls, [search]);
  assert.match(document.body.textContent, /8 public searches.*No new eligible servers/);
  assert.ok(!document.body.innerHTML.includes(first));
  assert.ok(!button("Use this address"));
  await click("Load more", { listings: [listing, { ...listing }], next_after: second });
  assert.deepEqual(calls, [search, { ...search, after: first }]);
  assert.ok(!document.body.innerHTML.includes(second));
  assert.equal(choices().length, 1);
  await click("Load more", { listings: [
    { endpoint, version: "1", name: "Maps" }, { ...listing, version: "2" },
    { ...listing, name: "Trails" }, { ...listing, website: "https://maps.example/docs" },
  ] });
  assert.equal(choices().length, 4);
  assert.match(document.body.textContent, /Maps · 1.*Maps · 2.*Trails · 1.*maps.example\/docs/);
  assert.ok(!button("Load more"));
  assert.ok(!button("List tools at maps.example"));
  await click("Use this address");
  assert.ok(button("List tools at maps.example").disabled);
  assert.deepEqual(calls, [search, { ...search, after: first }, { ...search, after: second }]);
});

test("registry continuation failures preserve choices and require an explicit retry until the keyword changes", async t => {
  const { edit, click, calls, button, document } = await mount(t);
  const after = "f".repeat(64);
  const search = { action: "registry", keyword: "maps", confirm: "search" };
  const listing = { name: "Maps", endpoint, version: "1" };
  await edit("Source", "public");
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", { listings: [listing], next_after: after });
  await click("Load more", new Error("Registry unavailable"));
  assert.match(document.body.textContent, /Registry unavailable/);
  assert.ok(button("Use this address"));
  assert.deepEqual(calls, [search, { ...search, after }]);
  await click("Load more", { listings: [listing], next_after: "e".repeat(64) });
  assert.deepEqual(calls, [search, { ...search, after }, { ...search, after }]);
  assert.ok(button("Load more"));
  assert.ok(button("Use this address"));
  await edit("Public keyword", "trains");
  assert.ok(!button("Use this address"));
  assert.ok(!button("Load more"));
  await click("Search public registry for “trains”", { listings: [] });
  assert.deepEqual(calls.at(-1), { ...search, keyword: "trains" });
});

test("the host's last registry search disables paging across reads but leaves endpoint choices available", async t => {
  const optional = { ...scope, resource: "train-times", tool: "trains", server: "connect-2" };
  const view = registry_remaining => ({ ...services, optional: [optional], registry_remaining });
  const { edit, click, render, calls, button, document } = await mount(t, view(2));
  await edit("Source", "public");
  await edit("Source", "public", 1);
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", {
    listings: [{ name: "Maps", endpoint, version: "1" }], next_after: "a".repeat(64),
  });
  await render(view(1));
  assert.ok(!button("Load more").disabled);
  assert.match(document.body.textContent, /1 remaining/);
  await edit("Public keyword", "trains", 1);
  await click("Search public registry for “trains”", { listings: [] });
  await render(view(0));
  assert.ok(button("Load more").disabled);
  assert.ok(button("Search public registry for “maps”").disabled);
  assert.ok(button("Search public registry for “trains”").disabled);
  assert.match(document.body.textContent, /No public registry searches remain.*choose earlier results or enter a verified endpoint/);
  assert.doesNotMatch(document.body.textContent, /Try another keyword|again for the next page/);
  await click("Use this address");
  await edit("Public HTTPS MCP endpoint", "https://trains.example/mcp", 1);
  assert.ok(button("List tools at maps.example").disabled);
  assert.ok(button("List tools at trains.example").disabled);
  assert.equal(calls.length, 2);
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await click("List tools at maps.example", { url: endpoint, operations: [operation] });
  assert.deepEqual(calls.at(-1), { action: "discover", url: endpoint, confirm: "inspect maps.example" });
});

test("a failed repeat search keeps prior choices through the final registry attempt", async t => {
  const { edit, click, render, button, document, calls } = await mount(t, { ...services, registry_remaining: 3 });
  const search = "Search public registry for “maps”";
  await edit("Source", "public");
  await edit("Public keyword", "maps");
  await click(search, { listings: [{ name: "Maps", endpoint, version: "1" }], next_after: "a".repeat(64) });
  await click(search, { registry_failed: true });
  await render({ ...services, registry_remaining: 1 });
  assert.match(document.body.textContent, /1 remaining/);
  assert.match(document.body.textContent, /last public registry search failed/);
  assert.ok(button("Use this address"));
  assert.ok(!button("Load more").disabled);
  await click(search, { registry_failed: true });
  await render({ ...services, registry_remaining: 0 });
  assert.match(document.body.textContent, /last public registry search failed/);
  assert.ok(button(search).disabled);
  assert.ok(button("Load more").disabled);
  await click("Use this address");
  assert.ok(button("List tools at maps.example").disabled);
  assert.equal(calls.length, 3);
});

test("malformed or repeated registry continuations never become actions or displayed metadata", async t => {
  const { edit, click, calls, button, document } = await mount(t);
  const after = "c".repeat(64);
  await edit("Source", "public");
  await edit("Public keyword", "maps");
  for (const next_after of ["private-cursor", after.toUpperCase(), after.slice(1), after + "f", [after], null]) {
    await click("Search public registry for “maps”", { listings: [], next_after });
    assert.ok(!button("Load more"));
    assert.ok(!document.body.innerHTML.includes(String(next_after)));
  }
  assert.ok(calls.every(call => !Object.hasOwn(call, "after")));
  await click("Search public registry for “maps”", { listings: [], next_after: after });
  await click("Load more", { listings: [], next_after: after });
  assert.ok(!button("Load more"));
});

test("a profile pin mismatch consumes the listing and withholds read confirmation", async t => {
  const { edit, click, button, document } = await mount(t);
  await edit("Source", "profile:0");
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await click("List tools at maps.example", { url: endpoint, operations: [operation] });
  await click("Review tool definition", { url: endpoint, operation, definition_sha256: "e".repeat(64) });
  assert.match(document.body.textContent, /definition does not match/);
  assert.ok(!button("Review tool definition"));
  assert.ok(button("List tools at maps.example").disabled);
  assert.equal(document.querySelectorAll('[type="checkbox"]').length, 0);
});

function startupAccount(ready) {
  return { ...services, ready, authorized: true, destination_sha256: preview.destination_sha256,
    servers: ["existing"], accounts: { existing: ready ? "authorized" : "authorization_required" },
    account_targets: { existing: { ...need, origin: "https://maps.example" } } };
}

test("recovered accounts need the exact server and a fresh host state before deployment", async t => {
  const server = "existing";
  const { edit, click, calls, ready, button, render, document } = await mount(t, startupAccount(false));
  assert.match(document.body.textContent, /maps.example/);
  const label = "Type existing to sign in or out";
  assert.ok(button("Sign in").disabled);
  await edit(label, server);
  await click("Sign in", { message: "Check browser" });
  assert.deepEqual(calls.at(-1), { action: "account", command: "login", server, confirm: server });
  assert.equal(ready.at(-1), false);
  await render(startupAccount(true));
  assert.equal(ready.at(-1), true);
  assert.ok(button("Sign out").disabled);
  await edit(label, server);
  await click("Sign out", new Error("Connection lost"));
  assert.equal(ready.at(-1), false);
  await render(startupAccount(false));
  await click("Check account", {});
  assert.equal(ready.at(-1), false);
  assert.deepEqual(calls.map(row => row.command), ["login", "logout", "status"]);
});

test("a startup input check needs its own exact confirmation for each provider contact", async t => {
  const view = startupAccount(true);
  const { edit, click, calls, ready, button, render, document } = await mount(t, view);
  const label = "Type check existing to check service inputs";
  const check = "Check service inputs";
  const command = { action: "account", server: "existing", command: "verify_inputs", confirm: "check existing" };
  assert.match(document.body.textContent, /contacts https:\/\/maps.example with your account to list tools/);
  assert.match(document.body.textContent, /won’t run a tool, grant access or start the colony/);
  assert.ok(button(check).disabled);
  for (const value of ["existing", "check other", "check existing "]) {
    await edit(label, value);
    assert.ok(button(check).disabled);
  }
  await edit(label, command.confirm);
  assert.ok(button("Sign out").disabled);
  assert.deepEqual(calls, []);
  await click(check, new Error("Provider unavailable"));
  assert.match(document.body.textContent, /Provider unavailable/);
  await render({ ...view });
  assert.ok(button(check).disabled);
  assert.deepEqual(calls, [command]);
  assert.equal(ready.at(-1), false);
  assert.match(document.body.textContent, /Check the account again before deploying/);
  await click("Check account", {});
  assert.equal(ready.at(-1), true);
  await render({ ...view, ready: false });
  await edit(label, command.confirm);
  await click(check, { message: "Saved inputs match." });
  assert.match(document.body.textContent, /Saved inputs match\./);
  assert.ok(button(check).disabled);
  assert.deepEqual(calls, [command, { action: "account", server: "existing", command: "status", confirm: "existing" }, command]);
  assert.equal(ready.at(-1), false);
});

test("a successful input check cannot resolve an earlier account failure", async t => {
  const { edit, click, ready, document } = await mount(t, startupAccount(true));
  await click("Check account", new Error("Connection lost"));
  await edit("Type check existing to check service inputs", "check existing");
  await click("Check service inputs", { message: "Saved inputs match." });
  assert.equal(ready.at(-1), false);
  assert.match(document.body.textContent, /Check the account again before deploying/);
  await click("Check account", {});
  assert.equal(ready.at(-1), true);
});

test("input checks require a signed-in startup account with a known provider and completed Slack setup", async t => {
  const view = startupAccount(true);
  const { render, button, calls, edit } = await mount(t, view);
  const check = "Check service inputs";
  await edit("Type check existing to check service inputs", "check existing");
  await render({ ...slackStartup({ can_reload_slack: true }), accounts: view.accounts });
  assert.ok(button(check).disabled && button("Reload Slack secret").disabled);
  for (const phase of ["authorization_required", "reauth_required", "unknown"]) {
    await render({ ...view, accounts: { existing: phase } });
    assert.ok(!button(check));
  }
  await render({ ...view, account_targets: {} });
  assert.ok(!button(check));
  for (const flags of [{ slack_prompt: true }, { slack_prompt: true, can_set_slack: true }]) {
    await render({ ...slackStartup(flags), accounts: view.accounts });
    assert.ok(!button(check));
  }
  assert.deepEqual(calls, []);
});

test("mixed sources stay attached to their member when the host returns a different order", async t => {
  const report = { ...need, member: "researcher:main", tool: "local_report" };
  const { edit, click, calls, render, document, button } = await mount(t, { ...services, required: [scope, report] });
  await edit("Source", "report", 1);
  await edit("Absolute path on the host", "/private/latest.json");
  await edit("Maximum age in seconds (1–604800)", "3600");
  await edit("Source", "hosted:0");
  await edit("Read-only operation on the server", operation);
  await edit("Verified account subject ID", "subject");
  await act(async () => document.querySelector('[type="checkbox"]').click());
  await render({ ...services, required: [report, scope] });
  await click("Review service access", { ...preview, review: { project: "trails",
    startup_http_reads: [{ ...scope, hosted, raw_operation: operation, public_arguments: {}, account: "subject" }],
    startup_reports: [{ ...report, path: "/private/latest.json", max_age_seconds: 3600 }] } });
  assert.deepEqual(calls, [{ action: "prepare", bindings: [
    { kind: "report", path: "/private/latest.json", max_age_seconds: 3600 },
    { kind: "hosted", hosted, operation, account: "subject", public_arguments: {}, confirm: "read" },
  ] }]);
  assert.match(document.body.textContent, /researcher:main.*private\/latest.json.*writer:main.*maps.example.*subject/);
  assert.ok(button("Approve service setup").disabled);
});

test("optional-only setup requires a deliberate skip and waits for the host", async t => {
  const view = { ...services, required: [], optional: [scope] };
  const { document, calls, click, ready, render } = await mount(t, view);
  assert.doesNotMatch(document.body.textContent, /Required services|Local JSON report/);
  assert.deepEqual(calls, []);
  await click("Continue without optional sources", {});
  assert.deepEqual(calls, [{ action: "skip" }]);
  assert.equal(ready.at(-1), false);
  await render({ ...view, authorized: true, ready: true, destination_sha256: null });
  assert.equal(ready.at(-1), true);
  assert.match(document.body.textContent, /No optional sources configured/);
});

test("an interrupted selection cannot skip re-entry or promote an optional source to startup", async t => {
  const view = { ...services, required: [], optional: [scope], interrupted: true };
  const { document, calls, click, ready, edit, button } = await mount(t, view);
  assert.match(document.body.textContent, /Re-enter and approve the same choices/);
  assert.ok(!button("Continue without optional sources"));
  assert.ok(button("Review service access").disabled);
  await edit("Source", "text");
  await edit("Fixed excerpt", "Path closed");
  await click("Review service access", preview);
  assert.match(document.body.textContent, /does not match the selected reads/);
  assert.ok(!button("Approve service setup"));
  await click("Review service access", { ...preview, review: { project: "trails",
    snapshots: [{ ...preview.review.snapshots[0], operator_reviewed: true }] } });
  assert.match(document.body.textContent, /stay off until you grant access separately/);
  assert.doesNotMatch(document.body.textContent, /Available at startup/);
  assert.deepEqual(calls.map(row => row.action), ["prepare", "prepare"]);
  assert.equal(ready.at(-1), false);
});

test("optional service selections preserve skipped slots and require a later grant", async t => {
  const extra = { ...scope, resource: "park", tool: "park", server: "connect-2" };
  const optional = { ...scope, resource: "routes", tool: "routes", server: "connect-3" };
  const { edit, click, document, calls, button, ready } = await mount(t, { ...services, optional: [extra, optional] });
  await edit("Source", "text");
  await edit("Fixed excerpt", "Path closed");
  await edit("Source", "oauth", 2);
  await edit("HTTPS MCP endpoint", endpoint);
  await edit("Read-only operation on the server", operation);
  await edit("Verified account subject ID", "subject");
  await act(async () => document.querySelector('[type="checkbox"]').click());
  const response = account => ({ ...preview, review: { ...preview.review,
    http_reads: [{ ...optional, raw_operation: operation, public_arguments: {}, account, url: endpoint }] } });
  await click("Review service access", response("wrong-subject"));
  assert.match(document.body.textContent, /does not match the selected reads/);
  assert.doesNotMatch(document.body.textContent, /wrong-subject/);
  assert.ok(!button("Approve service setup"));
  assert.equal(ready.at(-1), false);
  await click("Review service access", response("subject"));
  assert.deepEqual(calls.map(row => row.action), ["prepare", "prepare"]);
  assert.deepEqual(calls[0].bindings, [{ kind: "text", text: "Path closed" }, { kind: "skip" },
    { kind: "oauth", operation, account: "subject", url: endpoint, public_arguments: {}, confirm: "read" }]);
  assert.match(document.body.textContent, /Available at startup.*Path closed.*Optional sources.*grant access separately.*routes.*Left unconfigured.*park/);
});

const skipped = { ...scope, resource: "routes", tool: "routes", server: "connect-2" };
const later = { ...scope, resource: "traffic", tool: "traffic", server: "connect-3" };
const epoch = "9007199254740993";
const stopped = { ...services, optional: [skipped, later], authorized: true, ready: true,
  destination_sha256: preview.destination_sha256, additions_sha256: [],
  addition: { epoch, missing: [skipped, later], pending: false, retry_sha256: null } };
const update = { review_id: "addition", epoch, destination_sha256: "d".repeat(64),
  review: { project: "trails", snapshots: [{ ...need, resource: "routes", tool: "routes",
    operator_reviewed: true, data: { text: "Alternative route" } }] } };
const pending = { ...stopped, ready: false, addition: { ...stopped.addition, pending: true } };

test("account previews match the entire chosen read at startup, in optional setup and in stopped additions", () => {
  const account = "subject";
  const args = [{ name: "id", type: "integer", value: "42" }, { name: "open", type: "boolean", value: "false" }];
  const alias = { ...hosted, identity: { ...hosted.identity, name: "other" } };
  const allocated = { ...skipped, tool: "routes_2", server: "connect-2_2" };
  const addition = { ...stopped, required: [], optional: [later, allocated],
    addition: { ...stopped.addition, missing: [later, allocated], retry_sha256: update.destination_sha256 } };
  for (const choices of [services, { ...services, required: [], optional: [scope] }, addition]) {
    const required = choices.required.length > 0;
    const section = required ? "startup_http_reads" : "http_reads";
    const slot = choices.addition ? allocated : scope;
    const route = { ...slot, raw_operation: operation, account, public_arguments: { open: false, id: 42 } };
    for (const kind of ["oauth", "hosted"]) {
      const location = kind === "hosted" ? { hosted } : { url: endpoint };
      const draft = { kind, ...location, account, operation, args, confirmed: true };
      const { bindings } = prepareReads(choices, choices.addition ? [{}, draft] : [draft]);
      const row = { ...route, ...location };
      const check = (read, fields = {}) => checkPreview({ ...(choices.addition ? update : preview),
        review: { project: "trails", [section]: [read], ...fields } }, choices, bindings, "trails");
      assert.ok(check(row));
      assert.ok(check(row, { snapshots: [], startup_reports: [] }));
      const anonymous = { ...row };
      delete anonymous.account;
      for (const wrong of [anonymous, { ...route, ...(kind === "hosted" ? { url: endpoint } : { hosted }) },
        ...[{ account: "other" }, { url: endpoint + "/other" }, { hosted: alias },
          { hosted: { ...hosted, library_digest: "d".repeat(64) } }, { hosted: { ...hosted, strategy: "other" } },
          { hosted, url: endpoint },
          { raw_operation: "list_maps" }, { server: "other" }, { tool: "other" }, { member: "other:main" },
          { operation: "other.read" }, { purpose: "other" }, { resource: "other" },
          { public_arguments: { open: false, id: "42" } }, { public_arguments: { id: 42 } },
          { public_definition_sha256: null }, { public_result_kib: 16 }, { public_search: null },
          { data: { text: "unselected" } }, { extra: true }].map(patch => ({ ...row, ...patch }))])
        assert.throws(() => check(wrong), /does not match/);
      for (const field of ["snapshots", "startup_reports", required ? "http_reads" : "startup_http_reads"])
        assert.throws(() => check(row, { [section]: [], [field]: [row] }), /does not match/);
      assert.throws(() => check(row, { project: "another" }), /does not match/);
      assert.throws(() => check(row, { [section]: [row, row] }), /does not match/);
    }
  }
  assert.throws(() => prepareReads(services, [{ kind: "hosted", hosted: alias, account, operation, confirmed: true }]),
    /Choose an available hosted service/);
});

test("local selections cannot be replaced with account reads, even in the selected section", () => {
  const route = { ...scope, raw_operation: operation, url: endpoint, account: "subject", public_arguments: {} };
  for (const [section, binding] of [["snapshots", { kind: "text", text: "Path closed" }],
    ["startup_reports", { kind: "report", path: "/private/latest.json", max_age_seconds: 60 }]]) {
    for (const review of [{ startup_http_reads: [route] }, { [section]: [route] }])
      assert.throws(() => checkPreview({ ...preview, review: { project: "trails", ...review } },
        services, [binding], "trails"), /does not match/);
  }
});

test("stopped updates select only missing optional reads and bind approval to the exact host revision", async t => {
  const { edit, click, render, button, ready, calls, document } = await mount(t, stopped);
  assert.equal(ready.at(-1), true);
  await click("Add optional services");
  assert.equal(ready.at(-1), false);
  assert.ok(button("Review additional services").disabled);
  assert.doesNotMatch(document.body.textContent, /Required services|trail-map|Local JSON report/);
  await edit("Source", "text");
  await edit("Fixed excerpt", "Alternative route");
  await click("Review additional services", update);
  await render(pending);
  assert.deepEqual(calls, [{ action: "prepare", bindings: [{ kind: "text", text: "Alternative route" }, { kind: "skip" }] }]);
  assert.match(document.body.textContent, /stays stopped.*Existing daily schedules cannot run.*grant access separately/);
  assert.doesNotMatch(document.body.textContent, /Available at startup/);
  const label = `Type apply ${epoch} to approve this service setup`;
  for (const value of ["trails", "apply 9007199254740992", "apply " + epoch + " "]) {
    await edit(label, value);
    assert.ok(button("Apply additional services").disabled);
  }
  await edit(label, "apply " + epoch);
  await click("Apply additional services", {});
  assert.deepEqual(calls.at(-1), { action: "authorize", review_id: update.review_id,
    destination_sha256: update.destination_sha256, confirm: "apply " + epoch });
  assert.equal(ready.at(-1), false);
  await render({ ...stopped, additions_sha256: [update.destination_sha256],
    addition: { ...stopped.addition, epoch: "9007199254740994", missing: [later] } });
  assert.equal(ready.at(-1), true);
  assert.match(document.body.textContent, /Approved update SHA-256.*separate grant/);
  assert.doesNotMatch(document.body.textContent, /Alternative route/);
  await click("Add optional services");
  assert.match(document.body.textContent, /traffic/);
  assert.doesNotMatch(document.body.textContent, /routes/);
  await click("Discard service update", {});
  assert.deepEqual(calls.map(row => row.action), ["prepare", "authorize", "skip"]);
  assert.equal(ready.at(-1), true);
});

test("a pending update can be discarded after refresh without exposing prior choices or authorizing them", async t => {
  const { click, calls, ready, render, document } = await mount(t, pending);
  assert.match(document.body.textContent, /earlier review is pending/);
  assert.doesNotMatch(document.body.textContent, /Alternative route/);
  await click("Discard service update", new Error("Reply lost"));
  assert.equal(ready.at(-1), false);
  await click("Discard service update", {});
  await render(stopped);
  assert.equal(ready.at(-1), true);
  assert.deepEqual(calls, [{ action: "skip" }, { action: "skip" }]);
});

test("a lost discard reply cannot restore a source or confirmation when the same optional slot reopens", async t => {
  let checks = 0;
  const ui = await mount(t, stopped, async () => {
    checks++;
    await ui.render(stopped);
  });
  const { click, edit, document, render, ready, button, calls } = ui;
  await click("Add optional services");
  await edit("Source", "public");
  await edit("Public HTTPS MCP endpoint", endpoint);
  await inspectPublic(ui, operation, { type: "object" });
  await act(async () => document.querySelector('[type="checkbox"]').click());
  const row = { ...skipped, url: endpoint, raw_operation: operation, public_definition_sha256: definition_sha256,
    public_arguments: {} };
  await click("Review additional services", { ...update, review: { project: "trails", http_reads: [row] } });
  await render(pending);
  await edit(`Type apply ${epoch} to approve this service setup`, "apply " + epoch);
  assert.equal(button("Apply additional services").disabled, false);
  await click("Discard service update", new Error("Reply lost"));
  assert.equal(ready.at(-1), false);
  assert.ok(!button("Apply additional services"));
  await click("Check setup status");
  assert.equal(checks, 1);
  assert.equal(ready.at(-1), true);
  await click("Add optional services");
  assert.equal(document.querySelector("select").value, "");
  assert.ok(button("Review additional services").disabled);
  assert.ok(!document.querySelector('[type="checkbox"]'));
  await edit("Source", "public");
  await edit("Public HTTPS MCP endpoint", endpoint);
  assert.ok(button("List tools at maps.example").disabled);
  assert.ok(!button("Review tool definition"));
  assert.deepEqual(calls.map(row => row.action), ["discover", "inspect", "prepare", "skip"]);
});

test("interrupted additions require exact re-entry and refuse a different revision, digest or scope", async t => {
  const retry = { ...stopped, ready: false, addition: { ...stopped.addition, retry_sha256: update.destination_sha256 } };
  const { edit, click, button, document, calls, ready, render } = await mount(t, retry);
  assert.match(document.body.textContent, /service update was interrupted/);
  assert.ok(!button("Discard service update"));
  await edit("Source", "text");
  await edit("Fixed excerpt", "Alternative route");
  for (const bad of [{ epoch: "9" }, { epoch: null }, { destination_sha256: "e".repeat(64) }, { review: preview.review }]) {
    await click("Review additional services", { ...update, ...bad });
    assert.ok(!button("Apply additional services"));
    assert.equal(ready.at(-1), false);
  }
  await click("Review additional services", update);
  assert.ok(button("Apply additional services"));
  assert.ok(!button("Discard service update"));
  await render({ ...retry, addition: { ...retry.addition, epoch: "10" } });
  assert.ok(!button("Apply additional services"));
  assert.ok(calls.every(row => row.action === "prepare"));
});

test("the stopped host may rename a tool but may only offer declared optional scopes", async t => {
  const { render, button, ready, document } = await mount(t, stopped);
  for (const missing of [[scope], [skipped, skipped], [{ ...later, purpose: "different" }]]) {
    await render({ ...stopped, addition: { ...stopped.addition, missing } });
    assert.equal(ready.at(-1), false);
    assert.ok(!button("Add optional services"));
    assert.match(document.body.textContent, /don’t match this team/);
  }
  await render({ ...stopped, addition: { ...stopped.addition, missing: [{ ...later, tool: "other_name" }] } });
  assert.ok(button("Add optional services"));
});

const finderModel = "team-model";
const finderServices = { ...services, finder_models: [finderModel], finder_providers: { [finderModel]: "provider" } };
const needText = "Find public train times for Zurich";
function finderReview(mode) {
  return { finder: { mode, need: needText, model: finderModel, provider: "provider", review_id: "once" } };
}

async function openFinder(ui, mode) {
  await ui.click("Help me find a service");
  await ui.edit("Public request", needText);
  await ui.edit("Finder model", finderModel);
  await ui.edit("Research method", mode);
}

const stoppedFinder = { ...finderServices, ...stopped,
  addition: { ...stopped.addition, missing: [skipped, { ...later, tool: "new_traffic" }] } };
const selectedRead = { identity: later.member, operation: later.operation, resource: later.resource, purpose: later.purpose };
const memberHint = { ...selectedRead, public_search: "Traffic around <b>Zurich</b>" };
const copySearch = "Copy to public request";

const localRead = { member: need.member, operation: "documents.read", resource: "learn-docs", purpose: "fact-check" };
const extension = { ...localRead, tool: "learn_docs", server: "connect-4" };
const emptyTeam = { ...stoppedFinder, required: [], optional: [], saved_sources: [], destination_sha256: null,
  extend_members: [need.member, "editor:main"], addition: { ...stopped.addition, missing: [] } };
const extending = { ...emptyTeam, ready: false, addition: { ...emptyTeam.addition, extension } };
const excerpt = { ...localRead, tool: extension.tool, operator_reviewed: true, data: { text: "Read this" } };
const proposal = { ...update, review: { local_read_v1: localRead, source: { project: "trails", snapshots: [excerpt] } } };
const proposedRead = { identity: localRead.member, operation: localRead.operation, resource: localRead.resource,
  purpose: localRead.purpose, public_search: "Find <b>public</b> documentation", proposal: true };
// Actual stopped host projection with no unresolved declared reads.
const noSlots = { ...emptyTeam, addition: null, extend_epoch: epoch };
const copyRead = "Copy to new read";

const registryLead = { name: "com.example/maps", version: "1.0.0",
  endpoint: "https://maps.example.com/mcp", website: "https://maps.example.com/docs" };

test("a registry lead requires a canonical directory listing and same-origin website", () => {
  const { website, ...listing } = registryLead;
  assert.ok(validRegistryLead(listing) && validRegistryLead(registryLead));
  for (const item of [null, [], {}, "maps", ...[
    { confirm: "read" }, { name: "com.example/maps/other" }, { name: "com.example/hidden\u202e" },
    { name: "com.unrelated/maps" }, { version: "a".repeat(81) }, { version: 1 }, { website: null },
    { website: listing.endpoint }, { website: "https://elsewhere.example.com/" }, { website: website + "#why" },
    { endpoint: "https://aexample.com/mcp" }, { endpoint: "https://maps.example.com:3000/mcp" },
    { endpoint: "https://user@maps.example.com/mcp" }, { endpoint: "https://maps.example.com/./mcp" },
    { endpoint: "https://maps.example.com/mcp?key" }, { endpoint: "http://maps.example.com/mcp" },
    { name: "internal.maps/maps", endpoint: "https://maps.internal/mcp", website: "https://maps.internal/" },
  ].map(patch => ({ ...registryLead, ...patch }))]) assert.equal(validRegistryLead(item), false);
});

test("the registry address stays with the selected missing read and requires explicit copying and inspection", async t => {
  const { render, click, edit, button, document, calls, window } = await mount(t);
  await render(stoppedFinder, { ...memberHint, registryLead });
  assert.ok(!document.body.textContent.includes(registryLead.endpoint));
  await click("Add optional services");
  const selected = document.querySelector("mark").closest("section");
  assert.equal(selected.ariaLabel, "writer:main · traffic");
  assert.ok(button("Use this address").closest("section") === selected);
  assert.match(selected.textContent, /Unverified registry lead.*com.example\/maps · 1.0.0.*maps.example.com\/docs/);
  assert.ok(!selected.querySelector("a"));
  assert.equal(selected.querySelector("select").value, "");
  await click("Help me find a service");
  const finder = document.querySelector('[aria-label="Connect Finder"]');
  assert.equal(finder.querySelector("pre").textContent, memberHint.public_search);
  await edit("Public request", "Keep this Finder draft");
  await edit("Source", "text", 1);
  await edit("Fixed excerpt", "Keep this excerpt");
  assert.ok(!button("Use this address"));
  await edit("Source", "public", 1);
  await edit("Public keyword", "roads");
  await edit("Public HTTPS MCP endpoint", endpoint);
  assert.ok(!button("Use this address"));
  await edit("Public HTTPS MCP endpoint", "");
  await click("Use this address");
  assert.ok(!button("Use this address"));
  assert.deepEqual([...document.querySelectorAll("select")].slice(-2).map(field => field.value), ["", "public"]);
  assert.deepEqual([...selected.querySelectorAll("input")].map(field => field.value), ["roads", registryLead.endpoint, ""]);
  assert.equal(finder.querySelector("input").value, "Keep this Finder draft");
  assert.ok(button("List tools at maps.example.com").disabled);
  await click("Review additional services");
  assert.deepEqual(calls, []);
  await edit("Type inspect maps.example.com to allow this connection", "inspect maps.example.com");
  await click("List tools at maps.example.com", { url: registryLead.endpoint, operations: [operation] });
  assert.deepEqual(calls, [{ action: "discover", url: registryLead.endpoint, confirm: "inspect maps.example.com" }]);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("a malformed lead or a mismatched, interrupted or unavailable public read offers no address", async t => {
  const { render, click, button, document, calls } = await mount(t, stoppedFinder);
  await click("Add optional services");
  for (const [patch, hint] of [
    [{}, { registryLead: { ...registryLead, operation } }], [{}, { purpose: "different" }], [{}, { tool: "traffic" }],
    [{ allow_public: false }, {}], [{ interrupted: true }, {}],
    [{ addition: { ...stoppedFinder.addition, pending: true } }, {}],
    [{ addition: { ...stoppedFinder.addition, missing: [skipped] } }, {}],
  ]) {
    await render({ ...stoppedFinder, ...patch }, { ...memberHint, registryLead, ...hint });
    assert.ok(!button("Use this address"));
    assert.ok(!document.body.textContent.includes(registryLead.endpoint));
  }
  assert.deepEqual(calls, []);
});

test("only the copied proposal at the same host revision can show its original registry lead", async t => {
  const { render, click, button, document, calls } = await mount(t);
  const hint = { ...proposedRead, registryLead };
  await render(extending, hint);
  assert.ok(!button("Use this address"));
  for (const [addition, lead] of [
    [{ epoch: "10" }, registryLead], [{ extension: { ...extension, purpose: "different" } }, registryLead],
    [{}, { ...registryLead, version: "2" }], [{}, registryLead],
  ]) {
    await render(noSlots, hint);
    await click(copyRead);
    assert.ok(!document.body.textContent.includes(registryLead.endpoint));
    await click("Choose a source", {});
    await render({ ...extending, addition: { ...extending.addition, ...addition } }, { ...hint, registryLead: lead });
    assert.equal(!!button("Use this address"), !Object.keys(addition).length && lead === registryLead);
  }
  await click("Use this address");
  assert.ok(button("List tools at maps.example.com").disabled);
  await click("Help me find a service");
  assert.ok(button(copySearch));
  assert.deepEqual(calls, Array(4).fill({ action: "extend_read", ...localRead }));
});

test("a manual handoff requires an eligible member and host epoch, with no model or search fields", async t => {
  const { render, click, button, calls } = await mount(t, noSlots);
  const manual = { manual: true, identity: localRead.member, operation: localRead.operation,
    resource: localRead.resource, purpose: localRead.purpose };
  for (const change of [{ manual: false }, { proposal: true }, { public_search: "ignored" },
    { identity: "missing:main" }, { resource: "bad name" }]) {
    await render(noSlots, { ...manual, ...change });
    assert.ok(!button(copyRead));
  }
  await render({ ...noSlots, extend_epoch: undefined }, manual);
  assert.ok(!button(copyRead));
  await render(noSlots, manual);
  await click(copyRead);
  assert.ok(button("Choose a source"));
  await render({ ...noSlots, extend_members: ["other:main"] }, manual);
  assert.ok(!button("Choose a source") && !button(copyRead));
  assert.deepEqual(calls, []);
});

test("a member proposal takes two explicit copies and keeps Finder out of the local read command", async t => {
  const { render, click, edit, button, document, calls, ready, window } = await mount(t, noSlots);
  await render(noSlots, proposedRead);
  assert.match(document.querySelector('[aria-label="Proposed new read"]').textContent,
    /Untrusted member proposal.*writer:main · documents.read on learn-docs for fact-check/);
  assert.ok(button("Add a read") && !button("Choose a source"));
  assert.match(document.body.textContent, /without adding the proposed read/);
  assert.equal(ready.at(-1), true);
  await click(copyRead);
  assert.equal(ready.at(-1), false);
  const draft = document.querySelector('[aria-label="Add a read"]');
  assert.deepEqual([...draft.querySelectorAll("input, select")].map(field => field.value), Object.values(localRead));
  assert.ok(!document.body.textContent.includes(proposedRead.public_search));
  assert.deepEqual(calls, []);
  await click("Choose a source", {});
  await render(extending, { ...proposedRead });
  assert.deepEqual(calls, [{ action: "extend_read", ...localRead }]);
  assert.ok(button("Review additional services").disabled);
  assert.ok(!document.body.textContent.includes(proposedRead.public_search));
  await click("Help me find a service");
  const form = document.querySelector('[aria-label="Connect Finder"]');
  assert.equal(form.querySelector("pre").textContent, proposedRead.public_search);
  assert.ok(!form.querySelector("b"));
  assert.ok([...form.querySelectorAll("input, select")].every(field => !field.value));
  await edit("Public request", "My own draft");
  assert.ok(!button(copySearch));
  await edit("Public request", "");
  await click(copySearch);
  assert.deepEqual([...form.querySelectorAll("input, select")].map(field => field.value),
    [proposedRead.public_search, "", ""]);
  assert.ok(button("Review Finder request").disabled && button("Review additional services").disabled);
  assert.equal(calls.length, 1);
  await click("Discard service update", {});
  await render(noSlots, proposedRead);
  await click("Add a read");
  assert.ok([...document.querySelectorAll("input, select")].every(field => !field.value));
  assert.deepEqual(calls.at(-1), { action: "skip" });
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("canceled, manual and edited new reads never inherit a member search", async t => {
  const { render, click, edit, button, document, calls } = await mount(t, emptyTeam);
  await render(emptyTeam, proposedRead);
  await click(copyRead);
  await click("Cancel new read");
  await click("Add a read");
  assert.ok([...document.querySelectorAll("input, select")].every(field => !field.value));
  assert.ok(button("Choose a source").disabled && !button(copyRead));
  for (const [field, value] of Object.entries(localRead)) await edit(field[0].toUpperCase() + field.slice(1), value);
  await click("Choose a source", {});
  await render(extending, proposedRead);
  await click("Help me find a service");
  assert.ok(!button(copySearch));
  await click("Discard service update", {});
  await render(emptyTeam, proposedRead);
  await click(copyRead);
  await edit("Purpose", "my-purpose");
  await click("Choose a source", {});
  assert.deepEqual(calls.at(-1), { action: "extend_read", ...localRead, purpose: "my-purpose" });
  await render({ ...extending, addition: { ...extending.addition, extension: { ...extension, purpose: "my-purpose" } } }, proposedRead);
  await click("Help me find a service");
  assert.ok(!button(copySearch));
  assert.ok(!document.body.textContent.includes(proposedRead.public_search));
});

test("a new read proposal must still be eligible for this stopped team and cannot reuse any existing target", async t => {
  const { render, button, click, document, calls } = await mount(t, emptyTeam);
  for (const patch of [{ proposal: false }, { identity: "absent:main" }, { resource: "not valid" },
    { public_search: "hidden\u202e" }, { public_search: "é".repeat(129) }, { tool: extension.tool }]) {
    await render(emptyTeam, { ...proposedRead, ...patch });
    assert.ok(!button(copyRead));
  }
  const conflict = { ...extension, purpose: "other" };
  const eligible = { ...stoppedFinder, extend_members: emptyTeam.extend_members };
  for (const patch of [{ addition: null }, { addition: null, extend_epoch: 1 }, { addition: null, extend_epoch: "0" }, { extend_members: [] }, { interrupted: true },
    { addition: { ...eligible.addition, pending: true } },
    { addition: { ...eligible.addition, retry_sha256: proposal.destination_sha256 } },
    { required: [conflict] }, { optional: [...eligible.optional, conflict] }]) {
    await render({ ...eligible, ...patch }, proposedRead);
    assert.ok(!button(copyRead));
    assert.doesNotMatch(document.body.textContent, /Untrusted member proposal/);
  }
  await render(eligible, proposedRead);
  assert.ok(button("Add optional services") && button(copyRead));
  await click(copyRead);
  await render({ ...eligible, extend_members: ["editor:main"] }, proposedRead);
  assert.ok(!button("Choose a source") && !button(copyRead));
  assert.deepEqual(calls, []);
});

test("a mismatched, interrupted or stale host extension drops the copied search", async t => {
  const { render, click, button, document } = await mount(t, emptyTeam);
  const { addition } = extending;
  for (const patch of [{ epoch: "10" }, { pending: true }, { retry_sha256: proposal.destination_sha256 },
    { extension: { ...extension, member: "editor:main" } }, { extension: { ...extension, purpose: "changed" } }]) {
    await render(emptyTeam, proposedRead);
    await click(copyRead);
    await click("Choose a source", {});
    await render({ ...extending, addition: { ...addition, ...patch } }, proposedRead);
    if (button("Help me find a service")) await click("Help me find a service");
    assert.ok(!button(copySearch));
    assert.ok(!document.body.textContent.includes(proposedRead.public_search));
  }
  await render(emptyTeam, proposedRead);
  await click(copyRead);
  await click("Choose a source", {});
  await render(extending, proposedRead);
  await click("Help me find a service");
  await click(copySearch);
  // Even an identical host projection cannot resume a withdrawn choice.
  await render(emptyTeam, proposedRead);
  await render(extending, proposedRead);
  await click("Help me find a service");
  assert.ok(!button(copySearch));
  assert.equal(document.querySelector('[aria-label="Connect Finder"] input').value, "");
});

test("a stopped team without services can add one local read, then review its source without granting it", async t => {
  const { edit, click, render, button, ready, calls, document, window } = await mount(t, emptyTeam);
  assert.equal(ready.at(-1), true);
  assert.ok(!button("Add optional services"));
  await click("Add a read");
  assert.equal(ready.at(-1), false);
  assert.match(document.body.textContent, /startup access stay the same.*grant access separately.*replace existing daily schedules/);
  assert.ok(button("Choose a source").disabled);
  await click("Cancel new read");
  assert.equal(ready.at(-1), true);
  await click("Add a read");
  await edit("Member", localRead.member);
  await edit("Operation", localRead.operation);
  await edit("Resource", localRead.resource);
  assert.ok(button("Choose a source").disabled);
  await edit("Purpose", localRead.purpose);
  for (const [field, bad, message] of [["Operation","read",/dotted operation/],["Resource","Learn Docs",/Use a resource/],["Purpose","a".repeat(81),/Use a purpose/]]) {
    await edit(field,bad);
    assert.ok(button("Choose a source").disabled);
    assert.match(document.body.textContent,message);
    await edit(field,localRead[field.toLowerCase()]);
  }
  assert.deepEqual(calls, []);
  await click("Choose a source", new Error("Host declined this read"));
  assert.match(document.body.textContent, /Host declined/);
  await click("Choose a source", {});
  assert.deepEqual(calls, Array(2).fill({ action: "extend_read", ...localRead }));
  await render(extending);
  assert.ok(button("Review additional services").disabled);
  assert.doesNotMatch(document.body.textContent, /Leave unconfigured|Local JSON report/);
  await edit("Source", "text");
  await edit("Fixed excerpt", "Read this");
  await click("Review additional services", proposal);
  await render({ ...extending, addition: { ...extending.addition, pending: true } });
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [{ kind: "text", text: "Read this" }] });
  assert.match(document.body.textContent, /trails.*stays stopped.*New local read and source.*Grant this read separately.*writer:main.*learn-docs.*documents.read.*fact-check.*Read this/);
  assert.ok(button("Apply additional services").disabled);
  await edit(`Type apply ${epoch} to approve this service setup`, "apply " + epoch);
  await click("Apply additional services", {});
  assert.deepEqual(calls.at(-1), { action: "authorize", review_id: proposal.review_id,
    destination_sha256: proposal.destination_sha256, confirm: "apply " + epoch });
  assert.equal(ready.at(-1), false);
  await render({ ...emptyTeam, optional: [extension], additions_sha256: [proposal.destination_sha256],
    addition: { ...emptyTeam.addition, epoch: "9007199254740994" },
    local_reads: [{ ...localRead, sha256: proposal.destination_sha256 }],
    saved_sources: [{ ...localRead, tool: extension.tool, operator_reviewed: true, kind: "excerpt" }] });
  assert.equal(ready.at(-1), true);
  assert.match(document.body.textContent, /Reads added on this computer.*learn-docs.*Update SHA-256/);
  assert.doesNotMatch(document.body.textContent, /Read this/);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("a local update isolates Finder and drafts from declared optional reads at the same revision", async t => {
  const view = { ...stoppedFinder, extend_members: [need.member] };
  const editing = { ...view, addition: { ...view.addition, extension } };
  const ui = await mount(t, view);
  const { render, click, edit, document, button, calls, ready } = ui;
  await render(editing, memberHint);
  assert.equal(ready.at(-1), false);
  assert.ok(!button("Add optional services"));
  await openFinder(ui, "keywords");
  assert.doesNotMatch(document.body.textContent, /traffic|routes|Selected read/);
  assert.ok(!document.body.textContent.includes(memberHint.public_search));
  assert.ok(!button(copySearch));
  assert.equal([...document.querySelectorAll("label > span")].filter(node => node.textContent === "Source").length, 1);
  await edit("Source", "text");
  await edit("Fixed excerpt", "Read this");
  await click("Review additional services", proposal);
  assert.equal(calls[0].bindings.length, 1);
  await render({ ...editing, addition: { ...editing.addition, extension: { ...extension, purpose: "new" } } });
  assert.ok(!button("Apply additional services"));
  assert.ok(button("Review additional services").disabled);
  await click("Discard service update", {});
  assert.deepEqual(calls.at(-1), { action: "skip" });
  await render(view);
  assert.equal(ready.at(-1), true);
  assert.ok(button("Add optional services") && button("Add a read"));
});

test("local retries require the same digest and exact scope and source, with no skip or discard", async t => {
  const retry = { ...extending, addition: { ...extending.addition, retry_sha256: proposal.destination_sha256 } };
  const { edit, click, document, button, calls, ready } = await mount(t, retry);
  assert.match(document.body.textContent, /update was interrupted/);
  assert.ok(!button("Discard service update") && !button("Add a read") && !button("Help me find a service"));
  await edit("Source", "text");
  await edit("Fixed excerpt", "Read this");
  const { review } = proposal;
  for (const change of [{ epoch: "99" }, { destination_sha256: "1".repeat(64) }, { review: review.source },
    { review: { ...review, local_read_v1: { ...localRead, purpose: "other" } } },
    { review: { ...review, local_read_v1: { ...localRead, extra: true } } },
    ...[{ project: "other" }, { snapshots: [{ ...excerpt, member: "editor:main" }] },
      { snapshots: [{ ...excerpt, data: { text: "Changed" } }] }, { snapshots: [{ ...excerpt, operator_reviewed: false }] },
      { snapshots: [excerpt, excerpt] }, { startup_reports: [scope] }].map(patch =>
      ({ review: { ...review, source: { ...review.source, ...patch } } }))]) {
    await click("Review additional services", { ...proposal, ...change });
    assert.ok(!button("Apply additional services"));
    assert.equal(ready.at(-1), false);
  }
  await click("Review additional services", proposal);
  assert.ok(button("Apply additional services"));
  assert.ok(!button("Discard service update"));
  assert.ok(calls.every(command => command.action === "prepare"));
});

test("a malformed local scope never enables deployment, source selection or approval", async t => {
  const { render, ready, button, calls } = await mount(t, emptyTeam);
  for (const row of [{ ...extension, member: "unknown:main" }, { ...extension, operator_reviewed: false },
    { ...extension, tool: "" }, { ...extension, server: null }]) {
    await render({ ...emptyTeam, addition: { ...emptyTeam.addition, extension: row } });
    assert.equal(ready.at(-1), false);
    assert.ok(!button("Add a read") && !button("Review additional services") && !button("Apply additional services"));
  }
  assert.deepEqual(calls, []);
});

test("local remote reads bind the full server operation, arguments, account and result limits", () => {
  const choices = { ...extending, optional: [extension] };
  assert.throws(() => prepareReads(choices, [{}]), /Choose a source/);
  const account = "subject", public_arguments = { id: 1, enabled: true };
  for (const kind of ["hosted", "oauth", "public"]) {
    const location = kind === "hosted" ? { hosted } : { url: endpoint };
    const binding = { kind, operation, public_arguments, ...location, confirm: "read",
      ...(kind === "public" ? { definition_sha256, public_result_kib: 64 } : { account }) };
    const row = { ...extension, raw_operation: operation, ...location, public_arguments: { enabled: true, id: 1 },
      ...(kind === "public" ? { public_definition_sha256: definition_sha256, public_result_kib: 64 } : { account }) };
    const check = patch => checkPreview({ ...proposal, review: { local_read_v1: localRead,
      source: { project: "trails", http_reads: [{ ...row, ...patch }] } } }, choices, [binding], "trails");
    assert.ok(check({}));
    for (const patch of [{ server: "other" }, { url: "https://other.example" }, { account: "other" },
      { raw_operation: "another" }, { public_arguments: { id: "1", enabled: true } }, { public_result_kib: 16 }])
      assert.throws(() => check(patch), /does not match/);
  }
});

test("a selected missing read survives host tool renaming and offers an unsent, editable Finder request", async t => {
  const { render, click, edit, button, document, calls, ready } = await mount(t);
  await render(stoppedFinder, memberHint);
  assert.equal(button("Add optional services").previousElementSibling.textContent,
    "Selected read · writer:main · map.read on traffic for update");
  assert.equal(ready.at(-1), true);
  assert.ok(!document.body.textContent.includes(memberHint.public_search));
  await click("Add optional services");
  assert.equal(ready.at(-1), false);
  assert.equal(document.querySelectorAll("mark").length, 1);
  assert.equal(document.querySelector("mark").closest("section").ariaLabel, "writer:main · traffic");
  assert.ok(button("Review additional services").disabled);
  assert.ok(!document.body.textContent.includes(memberHint.public_search));
  await click("Help me find a service");
  const form = document.querySelector('[aria-label="Connect Finder"]');
  assert.equal(form.querySelector("pre").textContent, memberHint.public_search);
  assert.ok(!form.querySelector("b"));
  assert.ok([...form.querySelectorAll("input, select")].every(input => !input.value));
  await edit("Public request", "Keep this draft");
  assert.ok(!button(copySearch));
  await edit("Public request", "");
  await edit("Finder model", finderModel);
  await edit("Research method", "keywords");
  await click(copySearch);
  assert.ok(document.activeElement === form.querySelector("input"));
  assert.deepEqual([...form.querySelectorAll("input, select")].map(field => field.value),
    [memberHint.public_search, finderModel, "keywords"]);
  assert.ok(!button(copySearch));
  assert.ok(button("Review additional services").disabled);
  assert.deepEqual(calls, []);
  await edit("Public request", needText);
  await click("Review Finder request", finderReview("keywords"));
  assert.deepEqual(calls, [{ action: "finder_preview", need: needText, model: finderModel, mode: "keywords" }]);
  assert.ok(button("Send to model"));
  await render(stoppedFinder, selectedRead);
  assert.ok(!button("Send to model"));
  assert.ok(document.querySelector("mark"));
  await click("Help me find a service");
  assert.ok(!button(copySearch));
  assert.equal(calls.length, 1);
  await render({ ...stoppedFinder, allow_public: false }, memberHint);
  if (button("Help me find a service")) await click("Help me find a service");
  assert.ok(!button(copySearch));
  assert.ok(!document.body.textContent.includes(memberHint.public_search));
});

test("Finder ignores malformed, stale, ambiguous and non-optional member requests", async t => {
  const { render, click, button, document, calls } = await mount(t, stoppedFinder);
  await click("Add optional services");
  await click("Help me find a service");
  const invalid = [null, [], { ...memberHint, tool: later.tool }, { ...memberHint, resource: scope.resource },
    ...Object.keys(selectedRead).map(key => ({ ...memberHint, [key]: "different" })),
    ...[null, {}, "", " padded ", "line\nbreak", "hide\u202e", "hide\u034f", "é".repeat(129)]
      .map(public_search => ({ ...selectedRead, public_search }))];
  for (const hint of invalid) {
    await render(stoppedFinder, hint);
    assert.ok(button("Close Finder"));
    assert.ok(!button(copySearch));
    assert.ok(!document.querySelector("mark"));
  }
  const { addition } = stoppedFinder;
  for (const override of [
    { optional: [skipped, later, { ...later, tool: "duplicate" }] },
    { addition: { ...addition, missing: [skipped] } },
    { addition: { ...addition, missing: [{ ...later, operator_reviewed: false }] } },
    { addition: { ...addition, pending: true } },
    { addition: { ...addition, retry_sha256: update.destination_sha256 } },
    { interrupted: true },
    { authorized: false, addition: null },
  ]) {
    await render({ ...stoppedFinder, ...override }, memberHint);
    if (button("Help me find a service")) await click("Help me find a service");
    assert.ok(!button(copySearch));
    assert.doesNotMatch(document.body.textContent, /Selected read|Traffic around/);
  }
  assert.deepEqual(calls, []);
});

test("Finder is optional, starts empty and discloses only operator-selected public data", async t => {
  const ui = await mount(t);
  const { button, click, edit, calls, document, render } = ui;
  assert.ok(!button("Help me find a service"));
  await render({ ...finderServices, finder_providers: {} });
  assert.ok(!button("Help me find a service"));
  await render(finderServices);
  await edit("Source", "text");
  await edit("Fixed excerpt", "private briefing");
  await click("Help me find a service");
  const form = document.querySelector('[aria-label="Connect Finder"]');
  assert.ok([...form.querySelectorAll("input, select")].every(input => !input.value));
  assert.ok(button("Review Finder request").disabled);
  await edit("Finder model", finderModel);
  await edit("Research method", "keywords");
  for (const invalid of ["é".repeat(129), " padded ", "hidden\u202e"]) {
    await edit("Public request", invalid);
    assert.ok(button("Review Finder request").disabled);
  }
  await edit("Public request", needText);
  assert.deepEqual(calls, []);
  await click("Review Finder request", finderReview("keywords"));
  assert.deepEqual(calls, [{ action: "finder_preview", need: needText, mode: "keywords", model: finderModel }]);
  assert.equal(form.querySelector("pre").textContent, needText);
  assert.match(form.textContent, /without tools or web search/);
  assert.match(form.textContent, /Provider charges/);
  assert.doesNotMatch(form.textContent, /private briefing|trail-map|writer:main/);
  await click("Cancel request");
  assert.ok(!button("Send to model"));
  assert.equal(calls.length, 1);
  await click("Review Finder request", finderReview("keywords"));
  await click("Send to model", { keywords: ["trains", "timetable"] });
  assert.deepEqual(calls.slice(2), [{ action: "finder_query", review_id: "once", confirm: "find" }]);
  assert.match(form.textContent, /trains/);
  assert.ok(!button("Send to model"));
  await click("Review service access", preview);
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [{ kind: "text", text: "private briefing" }] });
});

test("a Finder preview is bound to the exact public need, model, provider, method and team scopes", async t => {
  const ui = await mount(t, finderServices);
  const { click, button, edit, document, calls, render } = ui;
  await openFinder(ui, "web");
  const { finder } = finderReview("web");
  for (const changed of [{ need: "different" }, { model: "other" }, { provider: "other" }, { mode: "exa" }, { review_id: "" }]) {
    await click("Review Finder request", { finder: { ...finder, ...changed } });
    assert.ok(!button("Send and allow web search"));
    assert.match(document.body.textContent, /different Finder request/);
  }
  await click("Review Finder request", { finder });
  assert.match(document.body.textContent, /share your request with a search provider/);
  assert.ok(button("Send and allow web search"));
  await edit("Public request", "change");
  assert.ok(!button("Send and allow web search"));
  await edit("Public request", needText);
  await click("Review Finder request", { finder });
  await edit("Research method", "exa");
  assert.ok(!button("Send to Exa and model"));
  await click("Review Finder request", finderReview("exa"));
  assert.match(document.body.textContent, /Exa for one search.*unverified search excerpts/);
  await click("Close Finder");
  await openFinder(ui, "web");
  assert.ok(!button("Send and allow web search"));
  await click("Review Finder request", { finder });
  await render({ ...finderServices, required: [{ ...scope, resource: "different-scope" }] });
  assert.ok(!button("Send and allow web search"));
  assert.ok(calls.every(call => call.action === "finder_preview"));
});

test("Finder does not follow citations, select a service, grant access, or retry a failed request", async t => {
  const ui = await mount(t, finderServices);
  const { click, button, document, calls, ready, edit } = ui;
  await openFinder(ui, "suggest");
  await click("Review Finder request", finderReview("suggest"));
  assert.match(document.body.textContent, /existing knowledge/);
  const lead = { source: endpoint, provider: "Publisher", operation: "get_map", public_arguments: { id: 2 },
    rationale: '<a href="https://maps.example/">look here</a>' };
  await click("Send to model", { lead });
  assert.match(document.body.textContent, /Unverified suggestion/);
  assert.match(document.body.textContent, /https:\/\/maps.example\/mcp/);
  assert.ok(!document.querySelector("a"));
  assert.equal(document.querySelector('[aria-label="writer:main · trail-map"] select').value, "");
  assert.deepEqual(ready, [false]);
  await edit("Research method", "exa");
  assert.doesNotMatch(document.body.textContent, /Unverified suggestion/);
  await click("Review Finder request", finderReview("exa"));
  await click("Send to Exa and model", { finder_error: "Try a different search." });
  assert.match(document.body.textContent, /Try a different search/);
  assert.ok(!button("Send to Exa and model"));
  await edit("Research method", "web");
  await click("Review Finder request", finderReview("web"));
  await click("Send and allow web search", { lead: { ...lead, source: "http://example.com" } });
  assert.match(document.body.textContent, /No usable suggestion/);
  assert.ok(!button("Send and allow web search"));
  assert.deepEqual(calls.map(call => call.action), Array(3).fill(["finder_preview", "finder_query"]).flat());
});

test("another setup call retires the host's pending Finder request", async t => {
  const ui = await mount(t, finderServices);
  const { click, button, edit, calls } = ui;
  await openFinder(ui, "suggest");
  await click("Review Finder request", finderReview("suggest"));
  assert.ok(button("Send to model"));
  await edit("Source", "public");
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", { listings: [] });
  assert.ok(!button("Send to model"));
  assert.deepEqual(calls.map(call => call.action), ["finder_preview", "registry"]);
});

test("a Finder keyword opens just the selected read’s registry review and keeps every external call explicit", async t => {
  const optional = { ...scope, tool: "later", purpose: "later", server: "connect-2" };
  const ui = await mount(t, { ...finderServices, optional: [optional] });
  const { click, edit, calls, button, document } = ui;
  await edit("Source", "text");
  await edit("Fixed excerpt", "private");
  await openFinder(ui, "keywords");
  await click("Review Finder request", finderReview("keywords"));
  await click("Send to model", { keywords: ["trains", "times", "unsafe keyword"] });
  const review = "Review search for “trains”";
  assert.ok(button(review).disabled);
  assert.ok(!button("Review search for “unsafe keyword”"));
  await edit("Team read", scopeKey(scope));
  assert.ok(button(review).disabled);
  await edit("Team read", scopeKey(optional));
  await click(review);
  const [first, second] = document.querySelectorAll('[aria-label="writer:main · trail-map"]');
  assert.equal(first.querySelector("textarea").value, "private");
  assert.equal(second.querySelector("select").value, "public");
  assert.ok(second.querySelector("details").open);
  assert.equal(document.activeElement === second.querySelector("details input"), true);
  assert.equal(document.activeElement.value, "trains");
  assert.ok(button("Review search for “times”").disabled);
  assert.deepEqual(calls.map(c => c.action), ["finder_preview", "finder_query"]);
  await edit("Public keyword", "edited");
  assert.ok(button(review).disabled);
  const after = "a".repeat(64);
  await click("Search public registry for “edited”", { listings: [], next_after: after });
  assert.deepEqual(calls.at(-1), { action: "registry", keyword: "edited", confirm: "search" });
  assert.equal(calls.length, 3);
  assert.ok(button("Review search for “times”").disabled);
  await click("Load more", { listings: [{ name: "Trains", version: "1", endpoint }] });
  assert.deepEqual(calls.at(-1), { action: "registry", keyword: "edited", confirm: "search", after });
  await click("Use this address");
  assert.equal(second.querySelector("details").open, false);
  assert.equal(button("Use this address").disabled, true);
  assert.equal(button("List tools at maps.example").disabled, true);
  assert.equal(calls.length, 4);
  await edit("Public keyword", "");
  assert.ok(button(review).disabled);
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await click("List tools at maps.example", { url: endpoint, operations: [operation] });
  assert.deepEqual(calls.at(-1), { action: "discover", url: endpoint, confirm: "inspect maps.example" });
  await click("Help me choose an operation");
  assert.ok(!button("Reuse public request"), "editing the keyword dropped the original request");
  await edit("Public HTTPS MCP endpoint", "");
  await edit("Public HTTPS MCP endpoint", endpoint);
  assert.ok(!button("Review tool definition"));
  assert.ok(button("List tools at maps.example").disabled);
  await edit("Source", "", 1);
  await click(review);
  assert.equal(second.querySelector("details input").value, "trains");
  assert.equal(first.querySelector("textarea").value, "private");
});

const suggestion = { provider: "Maps", source: "https://docs.example/maps", operation, rationale: "Public maps",
  public_arguments: { region: "north/1", count: 0, open: false, id: "001" } };
const fill = "I verified the endpoint and operation · Fill arguments";
const link = "Link suggestion to read";

const connector = { provider: "Rail <b>Times</b>", source: "https://docs.example/train",
  rationale: "Lists <a>departures</a>", keywords: ["rail", "trains", "timetable"] };

const webAddress = { ...connector, endpoint: "https://rail.example.org/mcp" };
const copyAddress = "Copy public server address";

test("web Finder copies only a server address to the selected read after an empty registry search", async t => {
  const optional = { ...scope, resource: "train-times", tool: "trains", server: "connect-2" };
  const ui = await mount(t, { ...finderServices, optional: [optional] });
  const { click, edit, button, calls, document, ready } = ui;
  await edit("Source", "text");
  await edit("Fixed excerpt", "private");
  await edit("Source", "public", 1);
  await edit("Public keyword", "rail");
  await click("Search public registry for “rail”", { listings: [] });
  assert.match(document.body.textContent, /No new eligible servers.*Research with web search/);
  await openFinder(ui, "web");
  assert.match(document.body.textContent, /Ask for a public MCP server address/);
  await click("Review Finder request", finderReview("web"));
  await click("Send and allow web search", { hosted: webAddress });
  const finder = document.querySelector('[aria-label="Connect Finder"]');
  assert.deepEqual([...finder.querySelectorAll("code")].map(node => node.textContent), [connector.source, webAddress.endpoint]);
  assert.match(finder.textContent, /Unverified public server.*Verify the address.*list tools/);
  assert.ok(!finder.querySelector("a, b, pre") && !button(link));
  assert.ok(button(copyAddress).disabled);
  await edit("Team read", scopeKey(scope));
  assert.ok(button(copyAddress).disabled);
  await edit("Team read", scopeKey(optional));
  await click(copyAddress);
  assert.equal(document.activeElement.value, webAddress.endpoint);
  assert.ok(button("Search public registry for “rail”"));
  assert.equal(document.querySelector("textarea").value, "private");
  assert.ok(button(copyAddress).disabled);
  assert.ok(button("List tools at rail.example.org").disabled);
  assert.deepEqual(calls.map(command => command.action), ["registry", "finder_preview", "finder_query"]);
  await edit("Type inspect rail.example.org to allow this connection", "inspect rail.example.org");
  await click("List tools at rail.example.org", { url: webAddress.endpoint, operations: ["departures"] });
  assert.deepEqual(calls.at(-1), { action: "discover", url: webAddress.endpoint, confirm: "inspect rail.example.org" });
  assert.ok(button("Review tool definition").disabled);
  assert.deepEqual(ready, [false]);
});

test("a web address can start a fresh public draft or follow a failed lookup without retrying", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, document, button, calls } = ui;
  await openFinder(ui, "web");
  await click("Review Finder request", finderReview("web"));
  await click("Send and allow web search", { hosted: webAddress });
  await click(copyAddress);
  assert.equal(document.querySelector('[aria-label="writer:main · trail-map"] select').value, "public");
  assert.equal(document.activeElement.value, webAddress.endpoint);
  await edit("Public HTTPS MCP endpoint", "");
  await click("Review search for “rail”");
  await click("Search public registry for “rail”", { registry_failed: true });
  await click(copyAddress);
  assert.equal(document.activeElement.value, webAddress.endpoint);
  assert.ok(button("Search public registry for “rail”"));
  assert.ok(button("List tools at rail.example.org").disabled);
  assert.deepEqual(calls.map(command => command.action), ["finder_preview", "finder_query", "registry"]);
});

test("a web address never replaces a source, sign-in, permission, arguments or a registry choice", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, document, button, calls, render } = ui;
  await openFinder(ui, "web");
  await click("Review Finder request", finderReview("web"));
  await click("Send and allow web search", { hosted: webAddress });
  assert.ok(!button(copyAddress).disabled);
  for (const source of ["report", "slack", "hosted:0", "profile:0", "oauth"]) {
    await edit("Source", source);
    assert.ok(button(copyAddress).disabled);
  }
  await click("Review search for “trains”");
  assert.equal(document.activeElement.value, "trains");
  assert.equal(document.querySelector('[aria-label="writer:main · trail-map"] select').value, "oauth");
  assert.ok(button(copyAddress).disabled);
  await edit("Source", "public");
  await click("Review search for “rail”");
  await click("Search public registry for “rail”", { listings: [{ name: "Maps", endpoint, version: "1" }] });
  await click(copyAddress);
  assert.equal(document.activeElement.value, webAddress.endpoint);
  assert.ok(button("Use this address").disabled);
  await edit("Public HTTPS MCP endpoint", "");
  await click("Use this address");
  assert.ok(button(copyAddress).disabled);
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  assert.ok(button(copyAddress).disabled);
  assert.ok(!button("List tools at maps.example").disabled);
  await inspectPublic(ui, operation, { type: "object" });
  await click("Add argument");
  await edit("Name", "mine");
  assert.ok(button(copyAddress).disabled);
  assert.deepEqual(calls.map(command => command.action), ["finder_preview", "finder_query", "registry", "discover", "inspect"]);
  await render({ ...finderServices, allow_public: false });
  assert.ok(!button(copyAddress) && !button("Review search for “rail”"));
});

test("Finder rejects mixed, incomplete or malformed hosted suggestions and every non-web mode", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, document, button } = ui;
  await openFinder(ui, "web");
  const badAddresses = [connector.source, "https://rail.example.org", "http://rail.example.org/mcp",
    "https://a@rail.example.org/mcp", "https://rail.example.org:8443/mcp", "https://rail.example.org/a/../b",
    "https://rail.example.org/%2f", "https://rail.example.org/{tenant}", webAddress.endpoint + "?x",
    webAddress.endpoint + "#", webAddress.endpoint + "a".repeat(512), "https://localhost/mcp",
    "https://127.0.0.1/mcp", "https://rail.internal/mcp", "https://xn--bcher-kva.org/mcp"];
  const invalid = [{ operation }, { public_arguments: {} }, { extra: true }, { provider: "" }, { rationale: "\u200b" },
    { keywords: ["Rail"] }, { keywords: ["aa", "aa"] }, { source: "http://docs.example.org/" },
    { source: "https://rail.example.org", endpoint: "https://rail.example.org/" }, ...badAddresses.map(endpoint => ({ endpoint }))];
  for (const response of [{ hosted: null }, { hosted: connector }, { hosted: webAddress, connector }, { hosted: webAddress, extra: 0 },
    ...invalid.map(change => ({ hosted: { ...webAddress, ...change } }))]) {
    await click("Review Finder request", finderReview("web"));
    await click("Send and allow web search", response);
    assert.match(document.body.textContent, /No usable suggestion/);
    assert.ok(!button(copyAddress) && !button("Review search for “rail”"));
  }
  for (const mode of ["suggest", "keywords", "exa"]) {
    await edit("Research method", mode);
    await click("Review Finder request", finderReview(mode));
    await click(mode === "exa" ? "Send to Exa and model" : "Send to model", { hosted: webAddress });
    assert.match(document.body.textContent, /No usable suggestion/);
    assert.ok(!button(copyAddress));
  }
});

for (const [mode, send] of [["suggest", "Send to model"], ["web", "Send and allow web search"]]) {
  test(`Finder ${mode} shows a service-only suggestion and copies just the chosen keyword for review`, async t => {
    const ui = await mount(t, finderServices);
    const { click, document, calls, button, ready } = ui;
    await openFinder(ui, mode);
    await click("Review Finder request", finderReview(mode));
    assert.match(document.body.textContent, /may suggest a service and registry keywords/);
    const keywords = mode === "web" ? ["trains"] : connector.keywords;
    await click(send, { connector: { ...connector, keywords } });
    const finder = document.querySelector('[aria-label="Connect Finder"]');
    assert.match(finder.textContent, /Unverified suggestion.*service only/);
    for (const text of [connector.provider, connector.rationale, connector.source]) assert.ok(finder.textContent.includes(text));
    assert.ok(!finder.querySelector("a, b, pre") && !button(link));
    assert.doesNotMatch(finder.textContent, /Suggested operation|Suggested public arguments/);
    const read = document.querySelector('[aria-label="writer:main · trail-map"]');
    assert.equal(read.querySelector("select").value, "");
    for (const term of keywords) assert.ok(button(`Review search for “${term}”`));
    await click("Review search for “trains”");
    assert.deepEqual([...read.querySelectorAll("input")].map(input => input.value), ["trains", ""]);
    assert.ok(!read.textContent.includes(connector.source) && !button("Remove suggestion"));
    assert.deepEqual(calls.map(call => call.action), ["finder_preview", "finder_query"]);
    await click("Search public registry for “trains”", { listings: [] });
    assert.deepEqual(calls.slice(2), [{ action: "registry", keyword: "trains", confirm: "search" }]);
    assert.deepEqual(ready, [false]);
  });
}

test("Finder rejects malformed or mixed service suggestions and limits them to suggest and web", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, document, button } = ui;
  await openFinder(ui, "suggest");
  const malformed = [{ operation }, { public_arguments: {} }, { extra: null }, { provider: "" }, { rationale: "hidden\u200b" },
    { source: "http://docs.example" }, { source: "https://docs.example/?private" },
    ...[null, "rail", [], ["rail", "rail"], ["Rail"], ["two words"], ["rail", 1], ["aa", "bb", "cc", "dd"]]
      .map(keywords => ({ keywords }))];
  for (const response of [{ connector: null }, { connector, lead: suggestion }, { connector, extra: true },
    ...malformed.map(change => ({ connector: { ...connector, ...change } }))]) {
    await click("Review Finder request", finderReview("suggest"));
    await click("Send to model", response);
    assert.match(document.body.textContent, /No usable suggestion/);
    assert.doesNotMatch(document.body.textContent, /Unverified suggestion|Review search for/);
    assert.ok(!button(link));
  }
  for (const [mode, send] of [["keywords", "Send to model"], ["exa", "Send to Exa and model"]]) {
    await edit("Research method", mode);
    await click("Review Finder request", finderReview(mode));
    await click(send, { connector });
    assert.match(document.body.textContent, /No usable suggestion/);
    assert.ok(!button("Review search for “rail”"));
  }
});

async function inspectPublic(ui, selected, input_schema, fields) {
  await ui.edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await ui.click("List tools at maps.example", { url: endpoint, operations: [operation, "GET_MAP"] });
  assert.ok(ui.button("Review tool definition").disabled);
  await ui.edit("Operation reported by the server", selected);
  await ui.click("Review tool definition", { url: endpoint, operation: selected, definition_sha256, input_schema, ...(fields && { fields }) });
}

const limitLabel = "Result text limit per read";
const search = { parameter: "query", phrases: ["Azure Functions hosting", "Azure Functions containers"] };
const publicDraft = { kind: "public", url: endpoint, operation, confirmed: true, publicSearch: search,
  inspection: { url: endpoint, operation, definition_sha256 } };

test("public search keeps the exact words, order and case and shares the fixed argument budget", () => {
  const prepare = (publicSearch, patch) => prepareReads(services, [{ ...publicDraft, publicSearch, ...patch }]);
  const args = Array.from({ length: 15 }, (_, i) => ({ name: "x" + i, type: "integer", value: String(i) }));
  const maximum = { parameter: "A" + "_".repeat(63),
    phrases: ["a", "A", "A".repeat(120), "C++ 2.0", "a_b-c", "0", "zero", "one"] };
  const [binding] = prepare(maximum, { args }).bindings;
  assert.deepEqual(binding.public_search, maximum);
  assert.equal(Object.keys(binding.public_arguments).length, 15);
  assert.throws(() => prepare(search, { args: [...args, { ...args[0], name: "extra" }] }), /15 fixed/);
  assert.throws(() => prepare({ ...search, parameter: "x1" }, { args }), /different/);
  for (const parameter of ["", "2q", "q.", " query", "a".repeat(65), null])
    assert.throws(() => prepare({ ...search, parameter }), /parameter/);
  for (const phrases of [[], null, "one", [...maximum.phrases, "nine"], ["same", "same"],
    ...["", "one ", " two", "a  b", "a\tb", "one\n", "a ü", "C .NET", "1 /", "a".repeat(121), 42]
      .map(phrase => ["first", phrase])])
    assert.throws(() => prepare({ ...search, phrases }), /phrase/);
  for (const kind of ["text", "report", "oauth", "hosted", ""])
    assert.throws(() => prepare(search, { kind }), /without sign-in/);
});

test("only an inspected public tool offers manual search phrases and edits invalidate scope confirmation", async t => {
  const ui = await mount(t, finderServices);
  const { document, edit, click, calls, button, window } = ui;
  const add = "Add public search phrases", phrases = "Exact phrases, one per line";
  for (const source of ["oauth", "hosted:0", "public"]) {
    await edit("Source", source);
    assert.ok(!button(add));
  }
  await edit("Public HTTPS MCP endpoint", endpoint);
  await inspectPublic(ui, operation, { type: "object", properties: { query: { type: "string" } } });
  assert.ok(button("Help me draft arguments"));
  const check = () => document.querySelector('[type="checkbox"]');
  await act(async () => check().click());
  await click(add);
  assert.ok(!check().checked && !button("Help me draft arguments"));
  assert.match(document.body.textContent, /agent can choose one approved phrase.*confidential data/);
  assert.equal(document.querySelector("textarea").value, "");
  await edit("Search parameter name", search.parameter);
  await edit(phrases, search.phrases.join("\n") + "\n");
  await act(async () => check().click());
  await click("Review service access");
  assert.deepEqual(calls.map(c => c.action), ["discover", "inspect"]);
  assert.match(document.body.textContent, /no blank lines/);
  await edit(phrases, search.phrases.join("\n"));
  assert.equal(check().checked, false);
  await click("Add argument");
  await edit("Name", "max");
  await edit("Type", "integer");
  await edit("Value", "3");
  await act(async () => check().click());
  const row = { ...scope, url: endpoint, raw_operation: operation, public_definition_sha256: definition_sha256,
    public_arguments: { max: 3 }, public_search: search };
  await click("Review service access", { ...preview, review: { project: "trails", startup_http_reads: [row] } });
  assert.deepEqual(calls.at(-1).bindings, [{ kind: "public", url: endpoint, operation, definition_sha256,
    confirm: "read", public_arguments: { max: 3 }, public_search: search }]);
  const review = document.querySelector('[aria-label="Service access review"]');
  assert.deepEqual([...review.querySelectorAll("ol li")].map(li => li.textContent), search.phrases);
  assert.match(review.textContent, /Only these phrases can be sent as query to https:\/\/maps.example\/mcp/);
  assert.ok(button("Approve service setup").disabled);
  await click("Edit sources");
  await click("Remove public search phrases");
  assert.ok(!check().checked && !document.querySelector("textarea"));
  await act(async () => check().click());
  await click("Review service access", new Error("Try again"));
  assert.deepEqual(calls.at(-1).bindings[0].public_arguments, { max: 3 });
  assert.ok(!Object.hasOwn(calls.at(-1).bindings[0], "public_search"));
  await click(add);
  await edit(phrases, search.phrases[0]);
  await click("Choose again");
  await inspectPublic(ui, operation, {});
  assert.ok(button(add) && !document.querySelector("textarea") && !check().checked);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("public reviews pin the full ordered phrase list, operation, endpoint and fixed arguments through retries", () => {
  for (const mode of ["required", "optional", "extension"]) {
    const local = mode === "extension";
    const selected = local ? extension : scope;
    const choices = local ? { ...extending, optional: [extension],
      addition: { ...extending.addition, retry_sha256: proposal.destination_sha256 } }
      : mode === "required" ? services : { ...services, required: [], optional: [scope] };
    const row = { ...selected, url: endpoint, raw_operation: operation,
      public_definition_sha256: definition_sha256, public_arguments: {} };
    const check = (patch, draft = publicDraft) => {
      const source = { project: "trails", [mode === "required" ? "startup_http_reads" : "http_reads"]: [{ ...row, ...patch }] };
      const result = local ? { ...proposal, review: { local_read_v1: localRead, source } } : { ...preview, review: source };
      return checkPreview(result, choices, prepareReads(choices, [draft]).bindings, "trails");
    };
    const exact = { public_search: search };
    assert.ok(check(exact));
    assert.throws(() => check(exact, { ...publicDraft, publicSearch: undefined }), /does not match/);
    assert.throws(() => check({}), /does not match/);
    for (const patch of [{ public_search: null }, { public_search: { ...search, parameter: "other" } },
      { public_search: { ...search, phrases: search.phrases.toReversed() } }, { public_search: { ...search, extra: true } },
      { public_arguments: { id: 2 } }, { raw_operation: "other" }, { url: "https://other.example" },
      { account: "subject" }, { server: "other" }])
      assert.throws(() => check({ ...exact, ...patch }), /does not match/);
  }
  const [snapshot] = preview.review.snapshots;
  assert.throws(() => checkPreview({ ...preview, review: { ...preview.review,
    snapshots: [{ ...snapshot, public_search: search }] } }, services, [{ kind: "text" }]), /does not match/);
});

for (const optional of [false, true]) {
  test(`${optional ? "optional" : "required"} public reads need explicit confirmation of the chosen text limit`, async t => {
    const ui = await mount(t, optional ? { ...services, required: [], optional: [scope] } : services);
    const { document, edit, click, calls, button } = ui;
    const host = limit => ({ ...preview, review: { project: "trails",
      [optional ? "http_reads" : "startup_http_reads"]: [{ ...scope, raw_operation: operation, url: endpoint,
        public_definition_sha256: definition_sha256, public_arguments: {}, ...limit }] } });
    const binding = { kind: "public", url: endpoint, operation, definition_sha256, public_arguments: {}, confirm: "read" };
    await edit("Source", "public");
    await edit("Public HTTPS MCP endpoint", endpoint);
    assert.ok(!document.body.textContent.includes(limitLabel));
    await inspectPublic(ui, operation, { type: "object" });
    assert.match(document.body.textContent, /16 KiB \(default\).*64 KiB.*truncates.*model costs/);
    const check = () => document.querySelector('[type="checkbox"]');
    await act(async () => check().click());
    await edit(limitLabel, "64");
    assert.equal(check().checked, false);
    await click("Review service access");
    assert.deepEqual(calls.map(c => c.action), ["discover", "inspect"]);
    await act(async () => check().click());
    await click("Review service access", host({}));
    assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [{ ...binding, public_result_kib: 64 }] });
    assert.ok(!button("Approve service setup"));
    await click("Review service access", host({ public_result_kib: 64 }));
    assert.match(document.body.textContent, /Result text limit · 64 KiB per read/);
    assert.ok(button("Approve service setup").disabled);
    await click("Edit sources");
    await edit(limitLabel, "16");
    assert.equal(check().checked, false);
    await act(async () => check().click());
    await click("Review service access", host({ public_result_kib: 64 }));
    assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [binding] });
    assert.ok(!button("Approve service setup"));
    await click("Review service access", host({}));
    assert.match(document.body.textContent, /Result text limit · 16 KiB per read/);
  });
}

test("a larger result limit belongs only to the inspected public operation and endpoint", async t => {
  const ui = await mount(t);
  const { edit, click, document } = ui;
  const limit = () => [...document.querySelectorAll("label")].find(label =>
    label.firstElementChild.textContent === limitLabel)?.querySelector("select");
  await edit("Source", "public");
  await edit("Public HTTPS MCP endpoint", endpoint);
  await inspectPublic(ui, operation, {});
  await edit(limitLabel, "64");
  await click("Choose again");
  await inspectPublic(ui, "GET_MAP", {});
  assert.equal(limit().value, "16");
  await edit(limitLabel, "64");
  const url = "https://maps.example/other";
  await edit("Public HTTPS MCP endpoint", url);
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await click("List tools at maps.example", { url, operations: ["GET_MAP"] });
  await edit("Operation reported by the server", "GET_MAP");
  await click("Review tool definition", { url, operation: "GET_MAP", definition_sha256 });
  assert.equal(limit().value, "16");
  for (const source of ["oauth", "hosted:0", "text", "report"]) {
    await edit("Source", source);
    assert.ok(!limit());
  }
});

test("a linked lead uses no documentation address, needs an exact inspection and fills only a fresh editable draft", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, calls, button, document } = ui;
  await openFinder(ui, "suggest");
  await click("Review Finder request", finderReview("suggest"));
  await click("Send to model", { lead: suggestion });
  await click(link);
  assert.ok(button(link).disabled);
  assert.ok(!button(fill));
  assert.equal(document.querySelector('[aria-label="writer:main · trail-map"] input[maxlength="2048"]').value, "");
  assert.equal(calls.length, 2);
  await edit("Public HTTPS MCP endpoint", endpoint);
  assert.ok(!button(fill));
  await inspectPublic(ui, "GET_MAP", { type: "object" });
  assert.ok(!button(fill));
  assert.match(document.body.textContent, /does not match this suggestion/);
  await click("Choose again");
  await inspectPublic(ui, operation, { type: "object", required: ["missing"] });
  assert.ok(!button(fill));
  await click("Choose again");
  await inspectPublic(ui, operation, { type: "object", properties: { id: { type: "integer" } } });
  assert.ok(!button(fill));
  await click("Choose again");
  await inspectPublic(ui, operation, { type: "object", required: ["count"],
    properties: { count: { type: "integer" }, id: { type: "string" }, open: { type: "boolean" } } });
  assert.ok(button(fill));
  await click("Add argument");
  await edit("Name", "mine");
  assert.ok(!button(fill));
  await click("Remove");
  const check = document.querySelector('[type="checkbox"]');
  await act(async () => check.click());
  assert.ok(!button(fill));
  await act(async () => check.click());
  const before = calls.length;
  await click(fill);
  assert.ok(!button(fill));
  assert.ok(button(link).disabled);
  assert.equal(check.checked, false);
  await click("Review service access");
  assert.equal(calls.length, before);
  await edit("Value", "south/2");
  await act(async () => check.click());
  await click("Review service access", new Error("Host declined"));
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [{ kind: "public", url: endpoint, operation,
    definition_sha256, public_arguments: { ...suggestion.public_arguments, region: "south/2" }, confirm: "read" }] });
  assert.ok(calls.every(c => !JSON.stringify(c).includes(suggestion.source)));
});

test("Finder cannot link a suggested operation over a manual public search", async t => {
  const ui = await mount(t, finderServices);
  const { button, edit, click, document } = ui;
  await edit("Source", "public");
  await edit("Public HTTPS MCP endpoint", endpoint);
  await inspectPublic(ui, operation, { type: "object", properties: { query: { type: "string" } } });
  await click("Add public search phrases");
  await edit("Search parameter name", "query");
  await edit("Exact phrases, one per line", "Rail routes");
  await openFinder(ui, "suggest");
  await click("Review Finder request", finderReview("suggest"));
  await click("Send to model", { lead: suggestion });
  assert.match(document.body.textContent, /This read already has arguments/);
  assert.ok(!button(link) || button(link).disabled);
  await click("Remove public search phrases");
  assert.ok(button(link) && !button(link).disabled);
});

test("linking after inspection stays with the selected read when another uses the same operation", async t => {
  const other = { ...scope, member: "editor:main", tool: "edit", server: "connect-2" };
  const ui = await mount(t, { ...finderServices, required: [scope, other] });
  const { edit, click, button, document, render } = ui;
  await edit("Source", "profile:0");
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await click("List tools at maps.example", { url: endpoint, operations: [operation] });
  await click("Review tool definition", { url: endpoint, operation, definition_sha256, input_schema: { type: "object" } });
  await edit("Source", "profile:0", 1);
  await openFinder(ui, "suggest");
  await click("Review Finder request", finderReview("suggest"));
  await click("Send to model", { lead: suggestion });
  await edit("Team read", scopeKey(other));
  await click(link);
  assert.ok(!button(fill));
  await click("Remove suggestion");
  await edit("Team read", scopeKey(scope));
  await click(link);
  await render({ ...finderServices, required: [other, scope] });
  await click(fill);
  assert.equal(document.querySelector('[aria-label="writer:main · trail-map"] input').value, "region");
  assert.equal(document.querySelector('[aria-label="editor:main · trail-map"] input').value, "");
});

test("Finder cannot link malformed arguments or offer registry handoff without public setup", async t => {
  for (const invalid of [null, {}, ["ok"], "a b", -1, 1.5, Number.MAX_SAFE_INTEGER + 1])
    assert.equal(suggestedRows({ good: 1, bad: invalid }), null);
  assert.equal(suggestedRows({ "bad key": "ok" }), null);
  assert.equal(suggestedRows(Object.fromEntries(Array.from({ length: 17 }, (_, i) => ["k" + i, 0]))), null);
  const ui = await mount(t, finderServices);
  const { click, edit, render, button } = ui;
  await openFinder(ui, "suggest");
  await click("Review Finder request", finderReview("suggest"));
  await click("Send to model", { lead: { ...suggestion, public_arguments: { good: 1, bad: [1] } } });
  assert.ok(!button(link));
  await edit("Research method", "keywords");
  await click("Review Finder request", finderReview("keywords"));
  await click("Send to model", { keywords: ["maps"] });
  await render({ ...finderServices, allow_public: false });
  assert.ok(!button("Review search for “maps”"));
  await edit("Research method", "suggest");
  await click("Review Finder request", finderReview("suggest"));
  await click("Send to model", { connector });
  assert.match(ui.document.body.textContent, /Public registry search is unavailable/);
  assert.ok(!button("Review search for “trains”") && !button(link));
});

test("removing a no-argument lead restores an untouched optional read and keeps a manual source", async t => {
  const ui = await mount(t, { ...finderServices, required: [], optional: [scope] });
  const { button, click, edit, calls } = ui;
  await openFinder(ui, "suggest");
  await click("Review Finder request", finderReview("suggest"));
  await click("Send to model", { lead: { ...suggestion, public_arguments: {} } });
  const skip = "Continue without optional sources";
  assert.ok(button(skip));
  await click(link);
  assert.ok(!button(skip));
  await click("Remove suggestion");
  assert.ok(button(skip));
  await edit("Source", "public");
  await click(link);
  await click("Remove suggestion");
  assert.ok(!button(skip));
  assert.equal(calls.length, 2);
  await click(link);
  await edit("Public HTTPS MCP endpoint", endpoint);
  await inspectPublic(ui, operation, { type: "object", properties: {} });
  assert.ok(!button(fill));
  await click("Remove suggestion");
  assert.ok(button("Choose again"));
});

const chooseOperation = "Help me choose an operation";
const draftArguments = "Help me draft arguments";
const listed = { url: endpoint, operations: [operation, "list_trails"] };
const inputs = { type: "object", required: ["id"], additionalProperties: false,
  properties: { id: { type: "string", description: "<img src=x>" }, count: { type: "integer" }, open: { type: "boolean" } } };
const inspected = { operation, definition_sha256, input_schema: inputs };
const selectionReview = { ...finderReview("select").finder, ...listed };
const argumentsReview = { ...finderReview("draft").finder, operation, definition_sha256, input_schema_json: JSON.stringify(inputs, null, 2) };
const publicArguments = { id: "001", count: 0, open: false };

const fillFields = "Fill required fields";

const hostFields = [
  { name: "count", type: "integer", required: false },
  { name: "id", type: "string", required: true },
  { name: "open", type: "boolean", required: false },
];

test("only the complete host field list for the reviewed schema can supply blank rows", () => {
  const [count, id, open] = hostFields;
  assert.deepEqual(requiredArgumentRows(inputs, hostFields), [{ name: "id", type: "identifier", value: "" }]);
  for (const fields of [
    undefined, null, [], {}, [id], [count, id, null], [count, id, id], [count, id, open, open],
    [count, { ...id, name: "other" }, open], [count, { ...id, value: "pre-filled" }, open],
    [count, { ...id, required: false }, open], [count, { ...id, required: 1 }, open],
    [count, { ...id, type: "integer" }, open], [count, id, { ...open, required: true }],
  ]) assert.equal(requiredArgumentRows(inputs, fields), null);
  for (const patch of [
    { type: ["object"] }, { required: "id" }, { required: [] }, { required: ["id", "id"] },
    { required: ["id", "missing"] }, { required: ["constructor"] }, { properties: null },
    { properties: { ...inputs.properties, open: { type: "string" } } },
  ]) assert.equal(requiredArgumentRows({ ...inputs, ...patch }, hostFields), null);
  for (const amount of [16, 17]) {
    const fields = Array.from({ length: amount }, (_, i) => ({ ...id, name: "arg_" + i }));
    const schema = { type: "object", required: fields.map(row => row.name),
      properties: Object.fromEntries(fields.map(row => [row.name, { type: "string" }])) };
    assert.equal(requiredArgumentRows(schema, fields)?.length, amount === 16 ? 16 : undefined);
  }
});

test("absent or inconsistent public hints keep manual setup and Finder available", async t => {
  const ui = await mount(t, finderServices);
  await ui.edit("Source", "public");
  await ui.edit("Public HTTPS MCP endpoint", endpoint);
  for (const fields of [undefined, hostFields.slice(1)]) {
    await inspectPublic(ui, operation, inputs, fields);
    assert.ok(!ui.button(fillFields) && ui.button("Add argument") && ui.button(draftArguments));
    await ui.click("Choose again");
  }
});

test("a public inspection offers editable required fields without defaults, Finder or approval", async t => {
  const ui = await mount(t);
  const { edit, click, calls, button, document } = ui;
  await edit("Source", "public");
  await edit("Public HTTPS MCP endpoint", endpoint);
  assert.ok(!button(fillFields));
  await inspectPublic(ui, operation, { ...inputs, required: ["count", "id", "open"], properties: {
    id: { type: "string", default: "north" }, open: { type: "boolean", default: true },
    count: { type: "integer", minimum: 0, examples: [23] }, optional: { type: "string" },
  } }, [...hostFields.map(field => ({ ...field, required: true })), { name: "optional", type: "string", required: false }]);
  const check = document.querySelector('[type="checkbox"]');
  await act(async () => check.click());
  assert.ok(!button(fillFields));
  await act(async () => check.click());
  await click("Add public search phrases");
  assert.ok(!button(fillFields));
  await click("Remove public search phrases");
  await click(fillFields);
  assert.ok(!button(fillFields) && !check.checked);
  const rows = [...document.querySelectorAll(".portable-daily-fields")];
  assert.deepEqual(rows.map(row => [...row.querySelectorAll("input, select")].map(input => input.value)),
    [["count", "integer", ""], ["id", "identifier", ""], ["open", "boolean", ""]]);
  await act(async () => check.click());
  await click("Review service access");
  assert.equal(calls.length, 2);
  await edit("Value", "0", 0);
  await edit("Value", "001", 1);
  await edit("Value", "false", 2);
  assert.ok(!check.checked && !button(fillFields));
  await act(async () => check.click());
  await click("Review service access", new Error("Host declined"));
  assert.deepEqual(calls[2], { action: "prepare", bindings: [{ kind: "public", url: endpoint,
    operation, definition_sha256, public_arguments: publicArguments, confirm: "read" }] });
  await click("Choose again");
  assert.ok(!button("Remove") && !button(fillFields));
});

async function listForFinder(ui) {
  await ui.edit("Source", "public");
  await ui.edit("Public HTTPS MCP endpoint", endpoint);
  assert.ok(!ui.button(chooseOperation) && !ui.button(draftArguments));
  await ui.edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await ui.click("List tools at maps.example", listed);
  assert.ok(ui.button(chooseOperation) && !ui.button(draftArguments));
}

async function openReadFinder(ui, action) {
  await ui.click(action);
  const form = ui.document.querySelector(`[aria-label="${action}"]`);
  assert.ok([...form.querySelectorAll("input, select")].every(input => !input.value));
  assert.equal(form.querySelectorAll("select").length, 1);
  assert.match(form.textContent, /Web search is off/);
  assert.ok(ui.button("Review Finder request").disabled);
  await ui.edit("Finder model", finderModel);
  await ui.edit("Public request", needText);
  return form;
}

test("reviewed operation and argument help only copy exact, editable values on request", async t => {
  const ui = await mount(t, { ...finderServices, optional: [{ ...scope, tool: "other" }] });
  const { calls, edit, click, button, document, ready } = ui;
  await edit("Source", "oauth", 1);
  await edit("Verified account subject ID", "private-account");
  await listForFinder(ui);
  const selection = await openReadFinder(ui, chooseOperation);
  await click("Review Finder request", { finder: selectionReview });
  assert.deepEqual(calls.at(-1), { action: "finder_select", url: endpoint, model: finderModel, need: needText });
  assert.deepEqual([...selection.querySelectorAll("pre")].map(node => node.textContent), [needText, JSON.stringify(listed, null, 2)]);
  assert.doesNotMatch(selection.textContent, /private-account|writer:main|trail-map/);
  await click("Send to model", { lead: suggestion });
  assert.deepEqual(calls.at(-1), { action: "finder_query", review_id: "once", confirm: "find" });
  assert.ok(!button("Send to model") && button("Review tool definition").disabled);
  assert.ok(!selection.querySelector("a"));
  assert.doesNotMatch(selection.textContent, /north/);
  await click("Copy operation name");
  assert.ok(!button("Copy operation name") && !button("Review tool definition").disabled);
  assert.equal(calls.length, 3);
  await click("Review tool definition", { url: endpoint, ...inspected, description: "unshared provider description" });
  assert.deepEqual(calls.at(-1), { action: "inspect", url: endpoint, operation });
  assert.ok(!button(chooseOperation) && button(draftArguments));
  const drafting = await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: argumentsReview });
  assert.deepEqual(calls.at(-1), { action: "finder_draft", url: endpoint, operation, definition_sha256,
    model: finderModel, need: needText });
  assert.deepEqual([...drafting.querySelectorAll("pre")].map(node => node.textContent),
    [needText, argumentsReview.input_schema_json]);
  assert.match(drafting.textContent, /Operation · get_map/);
  assert.doesNotMatch(drafting.textContent, /private-account|writer:main|trail-map|unshared provider|maps.example/);
  assert.ok(!document.querySelector("img"));
  await click("Send to model", { public_arguments: publicArguments });
  assert.deepEqual(calls.at(-1), { action: "finder_query", review_id: "once", confirm: "find" });
  assert.ok(!button("Remove") && !button("Send to model"));
  await click("Fill public arguments");
  assert.ok(!button("Fill public arguments") && !button(draftArguments));
  const check = document.querySelector('[type="checkbox"]');
  assert.equal(check.checked, false);
  await click("Review service access");
  assert.equal(calls.length, 6);
  await edit("Value", "002");
  await edit("Source", "", 1);
  await act(async () => check.click());
  await click("Review service access", new Error("Host declined"));
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [{ kind: "public", url: endpoint,
    operation, definition_sha256, public_arguments: { ...publicArguments, id: "002" }, confirm: "read" }, { kind: "skip" }] });
  assert.deepEqual(ready, [false]);
});

test("Finder rejects changed listings, unlisted operations and mismatched schema reviews", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, button, document } = ui;
  await listForFinder(ui);
  await openReadFinder(ui, chooseOperation);
  for (const changed of [{ url: "https://other.example/" }, { operations: [operation] },
    { operations: [...listed.operations].reverse() }, { mode: "web" }, { context: "extra" }]) {
    await click("Review Finder request", { finder: { ...selectionReview, ...changed } });
    assert.ok(!button("Send to model"));
    assert.match(document.body.textContent, /different Finder request/);
  }
  for (const result of [{ connector, lead: suggestion }, { hosted: webAddress }]) {
    await click("Review Finder request", { finder: selectionReview });
    await click("Send to model", result);
    assert.ok(!button("Copy operation name") && !button(copyAddress));
  }
  await click("Review Finder request", { finder: selectionReview });
  await click("Send to model", { lead: { ...suggestion, operation: "GET_MAP" } });
  assert.ok(!button("Copy operation name") && button("Review tool definition").disabled);
  await edit("Operation reported by the server", operation);
  await click("Review tool definition", { ...inspected, url: endpoint });
  await openReadFinder(ui, draftArguments);
  for (const changed of [{ definition_sha256: "a".repeat(64) }, { operation: "GET_MAP" }, { url: endpoint },
    { input_schema_json: JSON.stringify({ ...inputs, required: [] }) }, { input_schema_json: inputs },
    { input_schema_json: "{" }, { input_schema: inputs }, { provider: "other" }, { need: "other" }]) {
    await click("Review Finder request", { finder: { ...argumentsReview, ...changed } });
    assert.ok(!button("Send to model"));
    assert.match(document.body.textContent, /different Finder request/);
  }
  for (const result of [{ connector, public_arguments: publicArguments }, { hosted: webAddress }]) {
    await click("Review Finder request", { finder: argumentsReview });
    await click("Send to model", result);
    assert.ok(!button("Fill public arguments") && !button(copyAddress));
  }
  for (const public_arguments of [null, [], {}, { id: ["nested"] }, { id: "bad value" }, { id: 1 },
    { count: 1 }, { ...publicArguments, extra: false }]) {
    await click("Review Finder request", { finder: argumentsReview });
    await click("Send to model", { public_arguments });
    assert.ok(!button("Fill public arguments") && !button("Remove"));
    assert.match(document.body.textContent, /No usable arguments/);
  }
  await click("Review Finder request", { finder: argumentsReview });
  await click("Send to model", { finder_error: "No matching arguments." });
  assert.match(document.body.textContent, /No matching arguments/);
  assert.ok(!button("Send to model") && !button("Fill public arguments"));
});

test("draft review preserves host JSON numbers and shows hidden characters as valid JSON escapes", async t => {
  const ui = await mount(t, finderServices);
  const { click, button, edit } = ui;
  await listForFinder(ui);
  await edit("Operation reported by the server", operation);
  const input_schema_json = '{\n  "type": "object",\n  "description": "a\u202eb\u200bc\u2028d\u2029e\u{e0001}",\n' +
    '  "properties": {"id": {"maximum": 18446744073709551615}}\n}';
  const input_schema = JSON.parse(input_schema_json);
  await click("Review tool definition", { ...inspected, url: endpoint, input_schema });
  const drafting = await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: { ...argumentsReview, input_schema_json } });
  const displayed = drafting.querySelectorAll("pre")[1].textContent;
  assert.equal(displayed, input_schema_json.replace("a\u202eb\u200bc\u2028d\u2029e\u{e0001}",
    "a\\u202eb\\u200bc\\u2028d\\u2029e\\udb40\\udc01"));
  assert.deepEqual(JSON.parse(displayed), input_schema);
  assert.ok(button("Send to model"));
});

test("schemas allowing only empty arguments keep manual review without a paid draft", async t => {
  const ui = await mount(t, finderServices);
  const { edit, button, click, calls } = ui;
  await edit("Source", "public");
  await edit("Public HTTPS MCP endpoint", endpoint);
  for (const input_schema of [{ maxProperties: 0, properties: { id: {} } },
    { properties: {}, additionalProperties: false }, { additionalProperties: false }]) {
    await inspectPublic(ui, operation, input_schema);
    assert.ok(!button(draftArguments) && button("Add argument") && button("Review service access"));
    await click("Choose again");
  }
  await inspectPublic(ui, operation, { properties: {}, additionalProperties: false, patternProperties: { "^id": {} } });
  assert.ok(button(draftArguments));
  assert.ok(calls.every(({ action }) => action === "discover" || action === "inspect"));
});

test("the host can validate a draft key allowed by a property pattern", async t => {
  const ui = await mount(t, finderServices);
  const schema = { patternProperties: { "^id": { type: "string" } }, additionalProperties: false };
  await listForFinder(ui);
  await ui.edit("Operation reported by the server", operation);
  await ui.click("Review tool definition", { ...inspected, url: endpoint, input_schema: schema });
  await openReadFinder(ui, draftArguments);
  await ui.click("Review Finder request", { finder: { ...argumentsReview, input_schema_json: JSON.stringify(schema) } });
  await ui.click("Send to model", { public_arguments: { id2: "001" } });
  await ui.click("Fill public arguments");
  assert.ok(ui.button("Remove"));
  assert.equal(ui.document.querySelector('[type="checkbox"]').checked, false);
  await ui.click("Review service access");
  assert.equal(ui.calls.length, 4);
});

test("only the latest Finder review can be sent across service discovery and a listed read", async t => {
  const ui = await mount(t, finderServices);
  const { click, calls, document } = ui;
  await listForFinder(ui);
  const selection = await openReadFinder(ui, chooseOperation);
  await click("Review Finder request", { finder: selectionReview });
  assert.match(selection.textContent, /Send to model/);
  await openFinder(ui, "keywords");
  await click("Review Finder request", { finder: { ...finderReview("keywords").finder, review_id: "new" } });
  assert.doesNotMatch(selection.textContent, /Send to model/);
  assert.equal(document.querySelectorAll('[aria-label="Finder request review"]').length, 1);
  await click("Send to model", { keywords: ["transit"] });
  assert.deepEqual(calls.at(-1), { action: "finder_query", review_id: "new", confirm: "find" });
  assert.equal(document.querySelectorAll('[aria-label="Finder request review"]').length, 0);
});

test("read assistance releases stale reviews and never overwrites manual entries or confirmation", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, button, document, render } = ui;
  await listForFinder(ui);
  await openReadFinder(ui, chooseOperation);
  await click("Review Finder request", { finder: selectionReview });
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", { listings: [] });
  assert.ok(!button("Send to model"));
  await openReadFinder(ui, chooseOperation);
  await click("Review Finder request", { finder: selectionReview });
  await click("Send to model", { lead: suggestion });
  await edit("Operation reported by the server", "list_trails");
  assert.ok(!button("Copy operation name"));
  await edit("Operation reported by the server", operation);
  await click("Review tool definition", { ...inspected, url: endpoint });
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: argumentsReview });
  await edit("Public request", "Other public need");
  assert.ok(!button("Send to model"));
  await edit("Public request", needText);
  await click("Review Finder request", { finder: argumentsReview });
  await click("Send to model", { public_arguments: publicArguments });
  await click("Add argument");
  await edit("Name", "mine");
  assert.ok(!button("Fill public arguments") && !button(draftArguments));
  await click("Remove");
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: argumentsReview });
  await act(async () => document.querySelector('[type="checkbox"]').click());
  assert.ok(!button("Send to model") && !button(draftArguments));
  await act(async () => document.querySelector('[type="checkbox"]').click());
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: argumentsReview });
  await render({ ...finderServices, finder_providers: { [finderModel]: "other" } });
  assert.ok(!button("Send to model"));
  await render(services);
  assert.ok(!button(draftArguments) && button("Add argument"));
});

const savedExcerpt = { ...need, tool: "map", operator_reviewed: false, kind: "excerpt" };
const savedReport = { ...need, member: "researcher:main", resource: "alerts", tool: "alerts",
  operator_reviewed: false, kind: "report", max_age_seconds: 3600 };
const savedAccount = { ...need, resource: "routes", tool: "routes_2",
  operator_reviewed: true, kind: "account", origin: "https://maps.example:8443" };
const savedPublic = { ...need, resource: "weather", tool: "forecast",
  operator_reviewed: true, kind: "public", origin: "https://weather.example" };

test("saved sources show only committed scopes, actual tools and safe source metadata", async t => {
  const { render, document, ready, calls } = await mount(t, stopped);
  const summary = () => document.querySelector('[aria-label="Saved service sources"]');
  assert.ok(!summary(), "legacy hosts omit the summary");
  await render({ ...services, saved_sources: [] });
  assert.ok(!summary());
  assert.ok(!document.querySelector('[role="alert"]'), "new plans have no saved sources");
  await render({ ...stopped, required: [scope, { ...need, member: "researcher:main", resource: "alerts" }],
    optional: [skipped, later, { ...need, resource: "weather" }],
    addition: { ...stopped.addition, missing: [later] },
    saved_sources: [savedAccount, savedExcerpt, savedPublic, savedReport] });
  const groups = [...summary().querySelectorAll("details")].map(node => node.textContent);
  assert.equal(groups.length, 3);
  assert.match(groups[0], /Available at startup \(2\).*writer:main.*map.read.*trail-map.*Purpose update.*Fixed excerpt.*Tool map/);
  assert.match(groups[0], /researcher:main.*alerts.*Local JSON report.*Maximum age 3600 seconds.*Tool alerts/);
  assert.match(groups[1], /Optional sources \(2\).*Service with sign-in.*https:\/\/maps.example:8443.*Tool routes_2/);
  assert.match(groups[1], /Public service.*https:\/\/weather.example.*Result text limit · 16 KiB per read.*Tool forecast/);
  assert.match(groups[2], /Skipped optional reads \(1\).*writer:main.*map.read.*traffic.*update/);
  assert.doesNotMatch(groups[2], /Tool/);
  assert.match(summary().textContent, /grants no access.*Earlier grants may still be active/);
  assert.match(document.body.textContent, /Ready to deploy.*Review optional access after deployment/);
  assert.equal(ready.at(-1), true);
  assert.deepEqual(calls, []);
});

test("only public sources can project an expanded result limit in the saved inventory", async t => {
  const saved = { ...savedExcerpt, kind: "public", origin: "https://maps.example", public_result_kib: 64 };
  const { document, ready } = await mount(t, { ...stopped, saved_sources: [saved] });
  assert.match(document.body.textContent, /Public service.*Result text limit · 64 KiB per read/);
  assert.equal(ready.at(-1), true);
  assert.ok(savedSourceSummary({ ...stopped, saved_sources: [{ ...saved, public_result_kib: 16 }] }));
  for (const public_result_kib of ["64", 128, null])
    assert.equal(savedSourceSummary({ ...stopped, saved_sources: [{ ...saved, public_result_kib }] }), null);
  assert.equal(savedSourceSummary({ ...stopped, saved_sources: [{ ...savedExcerpt, public_result_kib: 64 }] }), null);
});

test("saved public sources expose only a validated search phrase count", async t => {
  const saved = { ...savedExcerpt, kind: "public", origin: "https://maps.example", public_search_count: 2 };
  const { document, ready } = await mount(t, { ...stopped, saved_sources: [saved] });
  assert.equal(ready.at(-1), true);
  assert.match(document.body.textContent, /2 approved search phrases/);
  for (const patch of [{ kind: "account" }, { public_search: search },
    ...[0, 9, 1.2, null, "2"].map(public_search_count => ({ public_search_count }))])
    assert.equal(savedSourceSummary({ ...stopped, saved_sources: [{ ...saved, ...patch }] }), null);
});

test("malformed, incomplete or mismatched saved sources withhold readiness and expose no private fields", async t => {
  const valid = { ...stopped, saved_sources: [savedExcerpt] };
  const { render, ready, document, button } = await mount(t, valid);
  assert.equal(ready.at(-1), true);
  const invalidRows = [
    null, undefined, {}, [], [null], [savedExcerpt, savedExcerpt],
    [savedExcerpt, { ...savedExcerpt, tool: "other" }], [savedExcerpt, { ...savedAccount, tool: "map" }],
    [savedExcerpt, { ...savedAccount, operator_reviewed: false }],
    [savedExcerpt, { ...savedAccount, kind: "report", origin: undefined, max_age_seconds: 1 }],
    ...[{ member: "other" }, { resource: "routes" }, { purpose: "other" }, { operation: "map.write" },
      { operator_reviewed: true }, { operator_reviewed: 0 }, { tool: "private/value" }, { tool: "" },
      { kind: "private-value" }, { kind: "report" }, { kind: "report", max_age_seconds: 0 },
      { kind: "report", max_age_seconds: 1.5 }, { kind: "report", max_age_seconds: 604801 },
      { max_age_seconds: 1 }, { origin: "https://maps.example" }, { kind: "account" },
      { label: "private-value" }, { text: "private-value" }, { path: "/private/value" },
      { account: "private-value" }, { public_arguments: { id: "private-value" } },
    ].map(patch => [{ ...savedExcerpt, ...patch }]),
    ...["https://maps.example/private/value", "https://maps.example?private-value",
      "https://private-value@maps.example", "https://maps.example#private-value",
      "file:///private/value", "ftp://private-value", "private-value", null]
      .map(origin => [savedExcerpt, { ...savedAccount, origin }]),
  ];
  for (const saved_sources of invalidRows) {
    await render({ ...valid, saved_sources });
    assert.equal(ready.at(-1), false);
    assert.match(document.body.textContent, /could not verify the saved sources/);
    assert.doesNotMatch(document.body.innerHTML, /private[-/]value|Fixed excerpt/);
    assert.ok(!button("Add optional services"));
  }
  await render(valid);
  assert.equal(ready.at(-1), true);
});

test("saved account scopes agree with host sign-in targets and public origins require HTTPS", () => {
  const view = { ...stopped, addition: null, optional: [], servers: ["server"] };
  const account = { ...savedExcerpt, kind: "account", origin: "https://example.com" };
  const check = (saved, target = saved) => savedSourceSummary({
    ...view, saved_sources: [saved], account_targets: { server: target },
  });
  assert.ok(check(account));
  for (const origin of ["http://127.0.0.1:8080", "http://[::1]"]) {
    assert.ok(check({ ...account, origin }));
    assert.equal(savedSourceSummary({ ...view, servers: [],
      saved_sources: [{ ...account, kind: "public", origin }] }), null);
  }
  assert.equal(check({ ...account, origin: "http://example.com" }), null);
  for (const change of [{ origin: "https://other.example" }, { tool: "another" }, { member: "other" }])
    assert.equal(check(account, { ...account, ...change }), null);
  assert.equal(check(savedExcerpt), null);
  assert.ok(savedSourceSummary({ ...stopped, ready: false, saved_sources: [account],
    addition: { ...stopped.addition, retry_sha256: update.destination_sha256 } }));
});

test("declared missing reads must agree with saved optional sources", async t => {
  const view = { ...stopped, saved_sources: [savedExcerpt, savedAccount],
    addition: { ...stopped.addition, missing: [later] } };
  const { render, ready, document } = await mount(t, view);
  assert.equal(ready.at(-1), true);
  for (const broken of [
    { ...view, saved_sources: [savedExcerpt] },
    { ...view, addition: null, additions_sha256: [update.destination_sha256] },
    { ...view, addition: null, saved_sources: [savedExcerpt], additions_sha256: [update.destination_sha256] },
    { ...view, addition: { ...stopped.addition, missing: [skipped] } },
  ]) {
    await render(broken);
    assert.equal(ready.at(-1), false);
    assert.ok(!document.querySelector('[aria-label="Saved service sources"]'));
  }
});

test("a stopped addition shows the new tool only after the host confirms the saved selection", async t => {
  const view = { ...stopped, saved_sources: [savedExcerpt] };
  const { click, edit, document, render, ready } = await mount(t, view);
  const saved = () => document.querySelector('[aria-label="Saved service sources"]');
  assert.match(saved().textContent, /Skipped optional reads \(2\)/);
  await click("Add optional services");
  assert.ok(!saved());
  await edit("Source", "text");
  await edit("Fixed excerpt", "Alternative route");
  await click("Review additional services", update);
  await render({ ...pending, saved_sources: [savedExcerpt] });
  assert.ok(!saved());
  assert.equal(ready.at(-1), false);
  await edit(`Type apply ${epoch} to approve this service setup`, "apply " + epoch);
  await click("Apply additional services", {});
  await render({ ...view, additions_sha256: [update.destination_sha256],
    addition: { ...stopped.addition, epoch: "9007199254740994", missing: [later] },
    saved_sources: [savedExcerpt, { ...savedExcerpt, resource: "routes", tool: "routes", operator_reviewed: true }] });
  assert.match(saved().textContent, /Optional sources \(1\).*Tool routes.*Skipped optional reads \(1\).*traffic/);
  assert.doesNotMatch(document.body.textContent, /Alternative route/);
  assert.equal(ready.at(-1), true);
});

test("large saved inventories collapse by timing while preserving every read and the grant warning", async t => {
  const required = Array.from({ length: 8 }, (_, i) => ({ ...need, resource: "map-" + i, tool: "map_" + i }));
  const view = { ...services, authorized: true, ready: true, required, optional: [skipped],
    saved_sources: [...required.map(row => ({ ...row, operator_reviewed: false, kind: "excerpt" })), savedAccount] };
  const { document } = await mount(t, view);
  const section = document.querySelector('[aria-label="Saved service sources"]');
  assert.equal(section.querySelectorAll("details[open]").length, 0);
  assert.equal(section.querySelectorAll("li").length, 9);
  assert.match(section.querySelector("p").textContent, /Earlier grants/);
  assert.equal(savedSourceSummary(view).required.length, 8);
});

test("switching a registry address to sign-in discards the public inspection and requires fresh review", async t => {
  const { edit, click, calls, document, button } = await mount(t);
  await edit("Source", "public");
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", { listings: [{ name: "Maps", endpoint, version: "1" }] });
  await click("Use this address");
  await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
  await click("List tools at maps.example", new Error("Account required"));
  assert.match(document.body.textContent, /Account required/);
  await click("Use this address with sign-in");
  assert.equal(document.querySelector("select").value, "oauth");
  assert.ok(!button("List tools at maps.example"));
  assert.doesNotMatch(document.body.textContent, /Account required/);
  assert.deepEqual([...document.querySelectorAll("input")].filter(n => n.type !== "checkbox" && n.value)
    .map(n => n.value), [endpoint]);
  const check = document.querySelector('[type="checkbox"]');
  assert.equal(check.checked, false);
  await edit("Read-only operation on the server", operation);
  await edit("Verified account subject ID", "subject");
  await click("Review service access");
  assert.deepEqual(calls.map(c => c.action), ["registry", "discover"]);
  await act(async () => check.click());
  await click("Review service access", { ...preview, review: { project: "trails",
    startup_http_reads: [{ ...scope, url: endpoint, raw_operation: operation, public_arguments: {}, account: "subject" }] } });
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [
    { kind: "oauth", account: "subject", url: endpoint, operation, public_arguments: {}, confirm: "read" },
  ] });
  assert.match(document.body.textContent, /Account subject · subject/);
  assert.ok(button("Approve service setup").disabled);
});

test("the sign-in form can search directly without contacting a selected server or sharing account details", async t => {
  const { edit, click, calls, button, document, render } = await mount(t, finderServices);
  await edit("Source", "oauth");
  await edit("Public keyword", "maps");
  await click("Search public registry for “maps”", { listings: [{ name: "Maps", endpoint, version: "1" }] });
  await click("Use this address");
  assert.equal(document.querySelector('input[maxlength="2048"]').value, endpoint);
  assert.ok(button("Use this address").disabled);
  await edit("Verified account subject ID", "subject");
  assert.ok(!button("Use this address"));
  assert.deepEqual(calls, [{ action: "registry", keyword: "maps", confirm: "search" }]);
  await edit("Verified account subject ID", "");
  await render({ ...finderServices, allow_public: false });
  assert.ok(!button("Use this address"));
  assert.equal(document.querySelector('input[maxlength="2048"]').value, endpoint);
});

test("a changed hosted catalog retires a review before the operator can approve the prior address", async t => {
  const { edit, click, calls, document, render, button } = await mount(t);
  await edit("Source", "hosted:0");
  await edit("Read-only operation on the server", operation);
  await edit("Verified account subject ID", "subject");
  await act(async () => document.querySelector('[type="checkbox"]').click());
  await click("Review service access", { ...preview, review: { project: "trails",
    startup_http_reads: [{ ...scope, hosted, raw_operation: operation, public_arguments: {}, account: "subject" }] } });
  await edit("Type trails to approve this service setup", "trails");
  assert.equal(button("Approve service setup").disabled, false);
  await render({ ...services, hosted: [] });
  assert.ok(!button("Approve service setup"));
  assert.equal(document.querySelector("select").value, "");
  assert.deepEqual(calls.map(c => c.action), ["prepare"]);
});

test("a reviewed keyword reaches only an empty sign-in form and retains the selected source type", async t => {
  const ui = await mount(t, finderServices);
  const { edit, click, button, calls, document } = ui;
  await edit("Source", "oauth");
  await openFinder(ui, "keywords");
  await click("Review Finder request", finderReview("keywords"));
  await click("Send to model", { keywords: ["trains"] });
  const transfer = "Review search for “trains”";
  await edit("Verified account subject ID", "private");
  assert.ok(button(transfer).disabled);
  await edit("Verified account subject ID", "");
  await click(transfer);
  assert.equal(document.activeElement.value, "trains");
  assert.ok(button(transfer).disabled);
  assert.ok(button("Search public registry for “trains”"));
  assert.equal(document.querySelector('[aria-label="writer:main · trail-map"] select').value, "oauth");
  assert.deepEqual(calls.map(row => row.action), ["finder_preview", "finder_query"]);
});

const slack = { app_id: "A123", client_id: "123.456", callback_port: 3118, secret_file: "/private/slack/client" };
const slackDraft = { kind: "slack", ...slack, callback_port: "3118", workspace: "T123", memberId: "U456",
  channel: "C789", limit: "20", confirmed: true };
const slackBinding = { kind: "slack", account: "T123:U456", slack, channel: "C789", limit: 20, confirm: "read" };
const slackRow = { ...scope, url: "https://mcp.slack.com/mcp", raw_operation: "slack_read_channel",
  public_arguments: { channel_id: "C789", limit: 20 }, account: "T123:U456", slack };

test("Slack accepts one registered public channel read per destination and sends only the reviewed fields", () => {
  const prepare = patch => prepareReads(services, [{ ...slackDraft, ...patch }]).bindings[0];
  assert.deepEqual(prepare({ url: endpoint, operation, args: [], secret: "ignored" }), slackBinding);
  assert.deepEqual(prepare({ workspace: "T1", memberId: "W2", limit: "1", callback_port: "1" }),
    { ...slackBinding, account: "T1:W2", limit: 1, slack: { ...slack, callback_port: 1 } });
  assert.equal(prepare({ client_id: "a._-".repeat(32), limit: "100", callback_port: "65535" }).slack.callback_port, 65535);
  for (const [key, invalid] of Object.entries({
    app_id: ["A", "A123a", "B123", "A".repeat(65)],
    client_id: ["", "a".repeat(129), "abc/123", undefined],
    workspace: ["", "T", "U123", "T123:U456", "T1-", "T".repeat(65), undefined, ["T1"]],
    memberId: ["", "W", "T123", "B123", "U1:U2", "T123:U456", "U-Ab", "W".repeat(65), undefined, ["U1"]],
    callback_port: ["", "0", "80", "65536", "3118.5", "31e2"],
    secret_file: ["client", "/", "/client/", "/a/../b", "/a/./b", "/a//b", "/a\nb", "/" + "é".repeat(2048)],
    channel: ["#announcements", "G123", "C", "C..", "C".repeat(65)],
    limit: ["", "-1", "0", "101", "1.1", "1e1"],
    confirmed: [false, "yes"],
  })) for (const value of invalid) assert.throws(() => prepare({ [key]: value }), /trail-map/, key);
  assert.throws(() => prepare({ kind: "oauth", url: slackRow.url, operation }), /Switch to Slack/);
  assert.throws(() => prepareReads({ ...services, optional: [{ ...scope, tool: "extra" }] },
    [slackDraft, slackDraft]), /only one Slack/);
  assert.throws(() => prepareReads({ ...services, saved_sources: [{ kind: "account", origin: "https://mcp.slack.com" }] },
    [slackDraft]), /only one Slack/);
});

test("Slack previews must preserve the assigned server, registration, account, operation, channel and limit", () => {
  for (const optional of [false, true]) {
    const choices = optional ? { ...services, required: [], optional: [scope] } : services;
    const section = optional ? "http_reads" : "startup_http_reads";
    const verify = (patch, key = section) => checkPreview({ ...preview,
      review: { project: "trails", [key]: [{ ...slackRow, ...patch }] } }, choices, [slackBinding], "trails");
    assert.ok(verify({}));
    assert.throws(() => verify({}, optional ? "startup_http_reads" : "http_reads"), /does not match/);
    for (const patch of [{ server: "slack" }, { raw_operation: "other" }, { url: endpoint }, { hosted },
      { account: "T123:W456" }, { slack: undefined }, { slack: { ...slack, app_id: "A124" } },
      { slack: { ...slack, client_id: "123.457" } }, { slack: { ...slack, callback_port: "3118" } },
      { slack: { ...slack, secret_file: "/other/file" } }, { slack: { ...slack, extra: true } },
      { public_arguments: { channel_id: "C788", limit: 20 } }, { public_arguments: { channel_id: "C789", limit: "20" } }])
      assert.throws(() => verify(patch), /does not match/);
  }
});

test("Slack sign-in starts with a blank registration and requires a fresh read review before separate approval", async t => {
  const { edit, click, calls, button, document, ready, window } = await mount(t, { ...services, allow_public: false });
  const check = () => document.querySelector('[type="checkbox"]');
  await edit("Source", "oauth");
  assert.match(document.body.textContent, /OIDC.*sub.*suggestions identify possible endpoints only/);
  await edit("Read-only operation on the server", operation);
  await edit("Verified account subject ID", "prior");
  await click("Add argument");
  await edit("Name", "channel_id");
  await edit("Value", "C456");
  await act(async () => check().click());
  await edit("HTTPS MCP endpoint", slackRow.url);
  assert.ok(!check());
  await click("Review service access");
  assert.match(document.body.textContent, /Switch to Slack/);
  await click("Switch to Slack channel history");
  assert.equal(document.querySelector("select").value, "slack");
  assert.deepEqual([...document.querySelectorAll("input[type=text], input:not([type])")].map(node => node.value),
    Array(7).fill(""));
  assert.equal(check().checked, false);
  assert.ok(!button("Add argument"));
  assert.match(document.body.textContent, /Set Slack secret.*separate protected window/);
  assert.doesNotMatch(document.body.textContent, /Absolute path to the client secret file/);
  await edit("Slack client secret setup", "file");
  assert.match(document.body.textContent, /0600.*0700.*Never paste a secret/);
  assert.match(document.body.textContent, /channels:history.*one page.*older messages and thread replies/);
  await edit("Slack app ID", slack.app_id);
  await edit("Slack client ID", slack.client_id);
  await edit("Slack workspace ID", "T123");
  await edit("Your Slack member ID", "U456");
  await edit("Registered callback port", "3118");
  assert.ok(document.body.textContent.includes("http://127.0.0.1:3118/mcp/oauth/callback"));
  await edit("Absolute path to the client secret file", slack.secret_file);
  await edit("Public Slack channel ID", "C789");
  await edit("Message limit (1–100)", "10");
  await act(async () => check().click());
  await edit("Message limit (1–100)", "20");
  assert.equal(check().checked, false);
  await click("Review service access");
  assert.deepEqual(calls, []);
  await act(async () => check().click());
  await click("Review service access", { ...preview, review: { project: "trails", startup_http_reads: [slackRow] } });
  assert.deepEqual(calls, [{ action: "prepare", bindings: [slackBinding] }]);
  const review = document.querySelector('[aria-label="Service access review"] .portable-workflows');
  for (const item of [slackRow.url, slackRow.account, slack.app_id, slack.client_id, slack.secret_file,
    "http://127.0.0.1:3118/mcp/oauth/callback", "channels:history", "slack_read_channel", "C789", "20"])
    assert.ok(review.textContent.includes(item), item);
  assert.ok(button("Approve service setup").disabled);
  assert.ok(!ready.includes(true));
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("a public Slack address offers only a manual switch before any inspection", async t => {
  const { edit, click, calls, button, document } = await mount(t);
  await edit("Source", "public");
  await edit("Public HTTPS MCP endpoint", "https://mcp.slack.com.example/mcp");
  assert.ok(!button("Switch to Slack channel history"));
  assert.ok(button("List tools at mcp.slack.com.example"));
  await edit("Public HTTPS MCP endpoint", "https://mcp.slack.com./mcp");
  assert.ok(!button("List tools at mcp.slack.com."));
  assert.ok(!button("Use this address with sign-in"));
  await click("Switch to Slack channel history");
  assert.equal(document.querySelector("select").value, "slack");
  assert.deepEqual(calls, []);
});

test("a failed first sign-in can reload an installed Slack secret with a distinct confirmation", async t => {
  const server = "existing";
  const state = { ...services, ready: false, authorized: true, destination_sha256: preview.destination_sha256,
    servers: [server], accounts: { existing: "authorization_required" },
    account_targets: { existing: { ...need, origin: "https://mcp.slack.com", can_reload_slack: true } } };
  const { edit, click, calls, button } = await mount(t, state);
  const label = "Type existing to sign in or out, or reload existing to replace the secret";
  await edit(label, server);
  assert.ok(button("Reload Slack secret").disabled);
  await edit(label, "reload existing");
  assert.ok(button("Sign in").disabled);
  await click("Reload Slack secret", { message: "Reloaded." });
  assert.deepEqual(calls, [{ action: "account", command: "reload_slack", server, confirm: "reload existing" }]);
});

test("only exact Slack channel links yield IDs, with no inferred workspace from an archive", () => {
  const client = "https://app.slack.com/client/T123/C789";
  const archive = "https://my-team.slack.com/archives/C789";
  assert.deepEqual(slackChannelIds(client), { workspace: "T123", channel: "C789" });
  assert.deepEqual(slackChannelIds(archive), { channel: "C789" });
  for (const invalid of [null, [client], " " + client, client + "\n", client + "#", client + "?token=x",
    archive + "/p123", archive + "/", archive + "?thread_ts=1", client + "/../C123", client + "/thread",
    client.replace("https:", "http:"), client.replace("app.", "user:pass@app."), client.replace("app.", "other."),
    client.replace(".com", ".com:443"), client.replace(".com", ".com.example"),
    client.replace("T123", "E123"), client.replace("C789", "C"), client.replace("C789", "C".repeat(65)),
    client.replace("T123", "%54123"), archive.replace("C789", "G789"), archive.replace("C789", "Cabc"),
    ...["a.b", "-x", "x-", "app", "mcp", "team@other"].map(host => archive.replace("my-team", host))])
    assert.equal(slackChannelIds(invalid), null, String(invalid));
});

test("Slack link review is local and fills only explicitly chosen IDs without replacing an account or approval", async t => {
  const { document, window, calls, edit, click, button } = await mount(t);
  await edit("Source", "slack");
  const workspace = document.querySelector('[placeholder="T123"]');
  const member = document.querySelector('[placeholder="U456"]');
  const channel = document.querySelector('[placeholder="C123"]');
  const check = document.querySelector('[type="checkbox"]');
  const link = "https://app.slack.com/client/T123/C789";
  assert.match(document.body.textContent, /Copy member ID/);
  assert.match(document.body.textContent, /#channel name.*\/client\/T…\/C….*workspace and channel IDs/);
  await act(async () => check.click());
  await click("Use a Slack channel link");
  await edit("Slack channel link", link);
  assert.match(document.body.textContent, /Channel C789 · Workspace T123/);
  assert.deepEqual([workspace.value, member.value, channel.value, check.checked], ["", "", "", true]);
  await edit("Slack channel link", link + "?x=1");
  assert.ok(!button("Fill channel and workspace IDs"));
  await edit("Slack channel link", link);
  await click("Fill channel and workspace IDs");
  assert.deepEqual([workspace.value, member.value, channel.value, check.checked], ["T123", "", "C789", false]);
  assert.ok(!document.querySelector("textarea"));
  await act(async () => check.click());
  await edit("Your Slack member ID", "U456");
  assert.equal(check.checked, false);
  await click("Use a Slack channel link");
  await edit("Slack channel link", link.replace("T123", "T124"));
  assert.ok(!button("Fill channel ID"));
  assert.match(document.body.textContent, /differs from your entries/);
  await edit("Slack channel link", "https://my-team.slack.com/archives/C567");
  assert.match(document.body.textContent, /no workspace ID.*T… ID after \/client\//);
  assert.ok(!button("Fill channel ID"));
  await edit("Public Slack channel ID", "");
  await click("Fill channel ID");
  assert.deepEqual([workspace.value, member.value, channel.value, check.checked], ["T123", "U456", "C567", false]);
  assert.deepEqual(calls, []);
  await edit("Slack app ID", slack.app_id);
  await edit("Slack client ID", slack.client_id);
  await edit("Registered callback port", "3118");
  await edit("Slack client secret setup", "file");
  await edit("Absolute path to the client secret file", slack.secret_file);
  await edit("Message limit (1–100)", "20");
  await act(async () => check.click());
  await click("Use a Slack channel link");
  await edit("Slack channel link", link);
  await click("Review service access", new Error("Review cancelled"));
  assert.deepEqual(calls, [{ action: "prepare", bindings: [{ ...slackBinding, channel: "C567" }] }]);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

const browserSlack = { app_id: "A123", client_id: "123.456", callback_port: 3118, browser_prompt: true };
const browserBinding = { ...slackBinding, slack: browserSlack };

test("Slack secret setup pins exactly one mode through preparation and review", () => {
  const { secret_file, ...draft } = slackDraft;
  const prepare = settings => prepareReads(services, [{ ...draft, ...settings }]).bindings[0];
  assert.deepEqual(prepare({ browser_prompt: true }), browserBinding);
  const malformed = [{}, { browser_prompt: "true" }, { browser_prompt: false }, { browser_prompt: null },
    { browser_prompt: true, secret_file }, { browser_prompt: false, secret_file }];
  for (const patch of malformed) assert.throws(() => prepare(patch), /trail-map/);
  for (const optional of [true, false]) {
    const choices = optional ? { ...services, required: [], optional: [scope] } : services;
    const review = (registration, selected = browserBinding) => checkPreview({ ...preview,
      review: { project: "trails", [optional ? "http_reads" : "startup_http_reads"]:
        [{ ...slackRow, slack: registration }] } }, choices, [selected], "trails");
    assert.ok(review(browserSlack));
    assert.throws(() => review(slack), /does not match/);
    assert.throws(() => review(browserSlack, slackBinding), /does not match/);
    for (const registration of [{ ...browserSlack, secret_file }, { ...browserSlack, browser_prompt: false },
      { ...browserSlack, browser_prompt: "true" }, { ...browserSlack, extra: true }]) {
      assert.throws(() => review(registration), /does not match/);
      assert.throws(() => review(registration, { ...browserBinding, slack: registration }), /does not match/);
    }
  }
});

for (const optional of [false, true]) {
  test(`Slack places source approval before protected setup for a ${optional ? "post-deploy" : "startup"} read`, async t => {
    const { edit, document, button, calls } = await mount(t,
      optional ? { ...services, required: [], optional: [scope] } : services);
    await edit("Source", "slack");
    const text = document.body.textContent;
    assert.match(text, /Review and approve the source before entering a secret/);
    const startup = /sign in before choosing Deploy/;
    const later = /After deployment, open Service access and choose Review Slack secret setup/;
    assert.match(text, optional ? later : startup);
    assert.equal(text.includes("one-time host review of channel history and threads"), optional);
    assert.doesNotMatch(text, optional ? startup : later);
    assert.ok(!button("Set Slack secret") && !button("Sign in"));
    assert.deepEqual(calls, []);
  });
}

test("switching back to browser setup discards file selection and requires fresh scope and destination approvals", async t => {
  const { edit, click, calls, button, document } = await mount(t);
  const confirm = () => document.querySelector('[type="checkbox"]');
  await edit("Source", "slack");
  await edit("Slack app ID", slack.app_id);
  await edit("Slack client ID", slack.client_id);
  await edit("Slack workspace ID", "T123");
  await edit("Your Slack member ID", "U456");
  await edit("Registered callback port", "3118");
  await edit("Public Slack channel ID", "C789");
  await edit("Message limit (1–100)", "20");
  await act(async () => confirm().click());
  await edit("Slack client secret setup", "file");
  assert.equal(confirm().checked, false);
  await edit("Absolute path to the client secret file", slack.secret_file);
  await act(async () => confirm().click());
  await edit("Slack client secret setup", "browser");
  assert.equal(confirm().checked, false);
  await click("Review service access");
  assert.deepEqual(calls, []);
  await act(async () => confirm().click());
  const response = registration => ({ ...preview, review: { project: "trails",
    startup_http_reads: [{ ...slackRow, slack: registration }] } });
  await click("Review service access", response(slack));
  assert.ok(!button("Approve service setup"));
  await click("Review service access", response(browserSlack));
  assert.deepEqual(calls, Array(2).fill({ action: "prepare", bindings: [browserBinding] }));
  assert.ok(button("Approve service setup").disabled);
  assert.match(document.body.textContent, /Set Slack secret.*separate protected window/);
  assert.doesNotMatch(document.body.textContent, /secret_file|private\/slack\/client/);
  await edit("Type trails to approve this service setup", "trails");
  await click("Approve service setup", {});
  assert.deepEqual(calls.at(-1), { action: "authorize", review_id: preview.review_id,
    destination_sha256: preview.destination_sha256, confirm: "trails" });
});

function slackStartup(flags) {
  return { ...services, authorized: true, destination_sha256: preview.destination_sha256,
    servers: ["existing"], accounts: { existing: "authorization_required" },
    account_targets: { existing: { ...need, origin: "https://mcp.slack.com", ...flags } } };
}

test("browser Slack setup, reload and sign-in require distinct confirmations and fresh host status", async t => {
  const state = slackStartup({ slack_prompt: true, can_set_slack: true, can_reload_slack: false });
  const { edit, click, calls, render, ready, document, button } = await mount(t, state);
  const setLabel = "Type set existing to set the Slack secret";
  assert.ok(!button("Sign in") && !button("Reload Slack secret"));
  assert.ok(!document.querySelector('input[type="password"]'));
  for (const value of ["existing", "reload existing", "set other"]) {
    await edit(setLabel, value);
    assert.ok(button("Set Slack secret").disabled);
  }
  await edit(setLabel, "set existing");
  await click("Set Slack secret", { message: "Saved." });
  assert.ok(!button("Sign in"));
  assert.ok(button("Set Slack secret").disabled);
  assert.deepEqual(calls, [{ action: "account", command: "set_slack", server: "existing", confirm: "set existing" }]);
  await render(slackStartup({ slack_prompt: true, can_set_slack: false, can_reload_slack: true }));
  assert.ok(!button("Set Slack secret"));
  assert.ok(button("Sign in").disabled);
  assert.match(document.body.textContent, /separate protected window/);
  assert.doesNotMatch(document.body.textContent, /private file/);
  const label = "Type existing to sign in or out, or reload existing to replace the secret";
  await edit(label, "reload existing");
  assert.ok(button("Sign in").disabled);
  await click("Reload Slack secret", {});
  assert.deepEqual(calls.at(-1), { action: "account", command: "reload_slack", server: "existing", confirm: "reload existing" });
  assert.ok(button("Sign in").disabled);
  await edit(label, "existing");
  assert.ok(button("Reload Slack secret").disabled);
  await click("Sign in", {});
  assert.deepEqual(calls.at(-1), { action: "account", command: "login", server: "existing", confirm: "existing" });
  assert.equal(ready.includes(true), false);
});

test("ambiguous Slack account controls withhold setup and sign-in but preserve status and sign-out", async t => {
  const { render, button, calls, ready, edit, click } = await mount(t, slackStartup({}));
  assert.ok(button("Sign in") && !button("Set Slack secret"));
  for (const flags of [{ can_set_slack: true }, { slack_prompt: true }, { slack_prompt: "true", can_set_slack: true },
    { slack_prompt: true, can_set_slack: true, can_reload_slack: true },
    { slack_prompt: true, can_set_slack: true, origin: "https://maps.example" }]) {
    await render({ ...slackStartup(flags), ready: true });
    assert.ok(!button("Set Slack secret") && !button("Reload Slack secret") && !button("Sign in"));
    assert.ok(button("Check account"));
  }
  assert.deepEqual(calls, []);
  assert.ok(!ready.includes(true));
  await render({ ...slackStartup({ slack_prompt: true }), accounts: { existing: "unknown" } });
  assert.ok(!button("Sign in") && button("Sign out").disabled);
  await edit("Type existing to sign out", "existing");
  await click("Sign out", {});
  assert.deepEqual(calls, [{ action: "account", command: "logout", server: "existing", confirm: "existing" }]);
});

test("a new Slack app manifest contains only the reviewed callback, one user scope and a fixed name", async t => {
  const { document, edit, click, button, calls, ready } = await mount(t);
  const writes = [];
  const previous = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", { configurable: true,
    value: { writeText: async text => writes.push(text) } });
  t.after(() => {
    if (previous) Object.defineProperty(navigator, "clipboard", previous);
    else delete navigator.clipboard;
  });
  await edit("Source", "slack");
  const setup = [...document.querySelectorAll("details")].find(node =>
    node.querySelector("summary")?.textContent === "Set up a new internal Slack app");
  assert.ok(setup && !setup.open);
  await act(async () => setup.querySelector("summary").click());
  assert.ok(setup.open);
  const label = "Copy Slack app manifest";
  assert.ok(!button(label));
  await edit("Slack app ID", "A123");
  await edit("Slack client ID", "123.456");
  await edit("Slack workspace ID", "T123");
  await edit("Your Slack member ID", "U456");
  await edit("Public Slack channel ID", "C123");
  await edit("Slack client secret setup", "file");
  await edit("Absolute path to the client secret file", "/private/location");
  await edit("Registered callback port", "3118");
  assert.deepEqual(writes, []);
  await click(label);
  assert.deepEqual(writes, [setup.querySelector("pre").textContent]);
  assert.deepEqual(JSON.parse(writes[0]), {
    display_information: { name: "Meerkat Channel Reader" },
    oauth_config: { redirect_urls: ["http://127.0.0.1:3118/mcp/oauth/callback"], scopes: { user: ["channels:history"] } },
  });
  assert.match(setup.textContent, /Copied\./);
  await edit("Registered callback port", "3119");
  assert.doesNotMatch(setup.textContent, /Copied\.|3118/);
  assert.match(setup.querySelector("pre").textContent, /:3119\//);
  assert.equal(document.querySelector('[type="checkbox"]').checked, false);
  await edit("Registered callback port", "80");
  assert.ok(!button(label) && !setup.querySelector("pre"));
  assert.deepEqual(calls, []);
  assert.equal(writes.length, 1);
  assert.ok(!ready.some(Boolean));
});

test("a browser without clipboard access keeps the Slack manifest available for manual copy", async t => {
  const { document, edit, click, calls } = await mount(t);
  await edit("Source", "slack");
  await edit("Registered callback port", "4321");
  await click("Copy Slack app manifest");
  assert.match(document.body.textContent, /copy it manually/);
  assert.match(document.querySelector("details pre").textContent, /:4321\/mcp\/oauth\/callback/);
  assert.deepEqual(calls, []);
});

const lookupLabel = "Type “sign in maps.example” to confirm";
const signIn = "Sign in and list tools";
const fillAccount = "Fill account and operation";
const lookupReply = { url: endpoint, account: "verified-subject", operations: [operation, "other"] };

test("verified lookup is temporary and a deliberate choice still needs separate source approval", async t => {
  const { edit, click, calls, document, button, ready } = await mount(t);
  await edit("Source", "oauth");
  assert.ok(!button(signIn));
  await edit("HTTPS MCP endpoint", endpoint);
  assert.ok(button(signIn).disabled);
  await edit(lookupLabel, "inspect maps.example");
  assert.ok(button(signIn).disabled);
  await edit(lookupLabel, "sign in maps.example");
  assert.deepEqual(calls, []);
  await click(signIn, lookupReply);
  assert.deepEqual(calls, [{ action: "lookup_account", url: endpoint, confirm: "sign in maps.example" }]);
  assert.ok(document.body.textContent.includes("verified-subject"));
  assert.ok(button(fillAccount).disabled);
  await edit("Available operations", operation);
  await click(fillAccount);
  assert.ok(!button(signIn) && !button(fillAccount));
  assert.equal(calls.length, 1);
  const check = document.querySelector('[type="checkbox"]');
  assert.equal(check.checked, false);
  await click("Review service access");
  assert.equal(calls.length, 1);
  await act(async () => check.click());
  await click("Review service access", { ...preview, review: { project: "trails",
    startup_http_reads: [{ ...scope, url: endpoint, raw_operation: operation, public_arguments: {}, account: lookupReply.account }] } });
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [
    { kind: "oauth", account: lookupReply.account, url: endpoint, operation, public_arguments: {}, confirm: "read" },
  ] });
  assert.ok(button("Approve service setup").disabled);
  assert.ok(!ready.some(Boolean));
});

test("changing even the path clears lookup confirmations, choices, copied fields and arguments", async t => {
  const { edit, click, calls, document, button } = await mount(t);
  await edit("Source", "oauth");
  await edit("HTTPS MCP endpoint", endpoint);
  await edit(lookupLabel, "sign in maps.example");
  await edit("HTTPS MCP endpoint", endpoint + "/new");
  assert.ok(button(signIn).disabled);
  await edit("HTTPS MCP endpoint", endpoint);
  await edit(lookupLabel, "sign in maps.example");
  await click(signIn, lookupReply);
  await edit("HTTPS MCP endpoint", endpoint + "/new");
  assert.ok(!button(fillAccount));
  assert.doesNotMatch(document.body.textContent, /verified-subject/);
  await edit("HTTPS MCP endpoint", endpoint);
  assert.ok(button(signIn).disabled);
  await edit(lookupLabel, "sign in maps.example");
  await click(signIn, lookupReply);
  await edit("Available operations", operation);
  await click(fillAccount);
  await click("Add argument");
  await edit("Name", "city");
  await edit("HTTPS MCP endpoint", endpoint + "/new");
  assert.ok(button(signIn).disabled);
  assert.deepEqual([...document.querySelectorAll("input")].filter(n => n.type !== "checkbox" && n.value)
    .map(n => n.value), [endpoint + "/new"]);
  assert.equal(calls.length, 2);
});

test("hosted lookup rejects mismatched, ambiguous and malformed inventories and allows explicit discard", async t => {
  const { edit, click, button, calls, document } = await mount(t);
  await edit("Source", "hosted:0");
  for (const patch of [{ url: endpoint + "/other" }, { account: "a b" }, { account: "a".repeat(256) },
    { operations: ["x", "x"] }, { operations: ["a b"] }, { operations: [] },
    { operations: Array.from({ length: 129 }, (_, i) => "op" + i) }, { other: "private" }]) {
    await edit(lookupLabel, "sign in maps.example");
    await click(signIn, { ...lookupReply, ...patch });
    assert.ok(!button(fillAccount));
    assert.ok(button(signIn).disabled);
    assert.doesNotMatch(document.body.textContent, /verified-subject/);
  }
  await edit(lookupLabel, "sign in maps.example");
  await click(signIn, lookupReply);
  await click("Discard lookup");
  assert.doesNotMatch(document.body.textContent, /verified-subject/);
  assert.ok(button(signIn).disabled);
  assert.ok(calls.every(c => c.action === "lookup_account" && c.url === endpoint));
});

test("no lookup for restricted, interrupted or Slack setup and no provider error details in the browser", async t => {
  const { edit, click, render, button, document } = await mount(t);
  await edit("Source", "oauth");
  await edit("HTTPS MCP endpoint", "https://mcp.slack.com/mcp");
  assert.ok(!button(signIn));
  await edit("HTTPS MCP endpoint", endpoint);
  for (const failure of ["verification", "unavailable", "listing", "sign_in", "unexpected provider message"]) {
    await edit(lookupLabel, "sign in maps.example");
    await click(signIn, { url: endpoint, lookup_failed: failure });
    assert.ok(!button(fillAccount));
    assert.ok(button(signIn).disabled);
    assert.doesNotMatch(document.body.textContent, /unexpected provider message/);
  }
  await render({ ...services, allow_public: false });
  assert.ok(!button(signIn));
  await render({ ...services, interrupted: true });
  assert.ok(!button(signIn));
});

test("a root sign-in address needs its trailing slash before any provider contact", async t => {
  const { edit, click, button, document, calls } = await mount(t);
  const root = "https://maps.example";
  await edit("Source", "oauth");
  await edit("HTTPS MCP endpoint", root);
  assert.ok(!button(signIn));
  assert.match(document.body.textContent, /trailing slash/);
  assert.throws(() => prepareReads(services, [{ kind: "oauth", url: root, operation, account: "user",
    confirmed: true }]), /trailing slash/);
  await edit("HTTPS MCP endpoint", root + "/");
  await edit(lookupLabel, "sign in maps.example");
  await click(signIn, { ...lookupReply, url: root + "/" });
  await edit("Available operations", operation);
  await click(fillAccount);
  await act(async () => document.querySelector('[type="checkbox"]').click());
  await click("Review service access");
  assert.equal(calls[0].url, root + "/");
  assert.equal(calls[1].bindings[0].url, calls[0].url);
  assert.equal(calls[1].bindings[0].account, lookupReply.account);
});

const fillRequired = "Fill account, operation and required fields";
const accountFields = [
  { name: "region_id", type: "string", required: true },
  { name: "page-size", type: "integer", required: false },
  { name: "trail", type: "integer", required: true },
  { name: "onlyOpen", type: "boolean", required: true },
];
const hintsReply = { ...lookupReply, operations: [...lookupReply.operations, "no_hints"], inputs: [
  { operation: "other", fields: [{ name: "optionalOnly", type: "string", required: false }] },
  { operation, fields: accountFields },
] };

test("temporary lookup shows only the selected operation's hints and can still fill names alone", async t => {
  const { edit, click, calls, document, button } = await mount(t);
  await edit("Source", "hosted:0");
  await edit(lookupLabel, "sign in maps.example");
  await click(signIn, hintsReply);
  assert.ok(button(fillAccount).disabled && !button(fillRequired));
  assert.doesNotMatch(document.body.textContent, /region_id|optionalOnly/);
  await edit("Available operations", operation);
  assert.match(document.body.textContent, /hints may be incomplete.*Never enter secrets/);
  assert.match(document.body.textContent, /region_id · string · required.*page-size · integer · optional/);
  assert.ok(button(fillRequired) && !button("Remove"));
  await edit("Available operations", "other");
  assert.match(document.body.textContent, /optionalOnly · string · optional/);
  assert.doesNotMatch(document.body.textContent, /region_id/);
  assert.ok(!button(fillRequired));
  await edit("Available operations", "no_hints");
  assert.doesNotMatch(document.body.textContent, /Input hints|optionalOnly/);
  assert.ok(!button(fillRequired) && !button(fillAccount).disabled);
  await edit("Available operations", operation);
  await click(fillAccount);
  assert.ok(!button("Remove") && !button(fillRequired));
  assert.doesNotMatch(document.body.textContent, /region_id/);
  assert.equal(calls.length, 1);
});

test("copying required fields leaves values blank, withholds approval and keeps the lookup out of Finder", async t => {
  const ui = await mount(t, finderServices);
  const { edit, click, calls, document, window, ready } = ui;
  await edit("Source", "oauth");
  await edit("HTTPS MCP endpoint", endpoint);
  await edit(lookupLabel, "sign in maps.example");
  await click(signIn, hintsReply);
  await edit("Available operations", operation);
  await click(fillRequired);
  const rows = [...document.querySelectorAll(".portable-daily-fields")];
  assert.deepEqual(rows.map(row => [...row.querySelectorAll("input, select")].map(input => input.value)),
    [["region_id", "identifier", ""], ["trail", "integer", ""], ["onlyOpen", "boolean", ""]]);
  const check = document.querySelector('[type="checkbox"]');
  assert.equal(check.checked, false);
  await act(async () => check.click());
  await click("Review service access");
  assert.equal(calls.length, 1);
  await edit("Value", "north", 0);
  await edit("Value", "7", 1);
  await edit("Value", "false", 2);
  assert.equal(check.checked, false);
  await openFinder(ui, "keywords");
  await click("Review Finder request", finderReview("keywords"));
  assert.deepEqual(calls[1], { action: "finder_preview", model: finderModel, mode: "keywords", need: needText });
  assert.doesNotMatch(document.querySelector('[aria-label="Connect Finder"]').textContent, /region_id|verified-subject|get_map/);
  await click("Cancel request");
  await act(async () => check.click());
  await click("Review service access", new Error("Host declined"));
  assert.deepEqual(calls[2], { action: "prepare", bindings: [{ kind: "oauth", url: endpoint,
    operation, account: lookupReply.account, public_arguments: { region_id: "north", trail: 7, onlyOpen: false }, confirm: "read" }] });
  assert.ok(!ready.some(Boolean));
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("changing the account or operation retires copied fields and read confirmation", async t => {
  const { edit, click, calls, document, button } = await mount(t);
  for (const label of ["Verified account subject ID", "Read-only operation on the server"]) {
    await edit("Source", "hosted:0");
    await edit(lookupLabel, "sign in maps.example");
    await click(signIn, hintsReply);
    await edit("Available operations", operation);
    await click(fillRequired);
    assert.ok(button("Remove"));
    assert.match(document.body.textContent, /Changing the operation or account clears the arguments/);
    await edit("Value", "old-region");
    const check = document.querySelector('[type="checkbox"]');
    await act(async () => check.click());
    await edit(label, "another");
    assert.ok(!button("Remove"));
    assert.equal(check.checked, false);
    await edit("Source", "text");
  }
  assert.deepEqual(calls.map(c => c.action), ["lookup_account", "lookup_account"]);
});

test("malformed input hints withhold the entire lookup and limits apply across all operations", async t => {
  const { edit, click, button, document } = await mount(t);
  await edit("Source", "hosted:0");
  const lookup = async reply => {
    await edit(lookupLabel, "sign in maps.example");
    await click(signIn, reply);
  };
  const fields = Array.from({ length: 16 }, (_, i) => ({ name: "field" + i, type: "integer", required: true }));
  const operations = Array.from({ length: 128 }, (_, i) => "op" + i);
  const full = operations.slice(0, 8).map(operation => ({ operation, fields }));
  const input = { operation, fields };
  const badFields = [null, [], [null], [fields[0], fields[0]], [...fields, accountFields[0]],
    ...[{ name: "_invalid" }, { name: "a.b" }, { name: "x".repeat(65) }, { name: ["valid"] },
      { type: "number" }, { required: "false" }, { default: "private-default" }, { value: "private-value" }]
      .map(patch => [{ ...fields[0], ...patch }])];
  const bad = [null, [], {}, [null], [input, input], [{ ...input, operation: "unlisted" }],
    [input, { operation: "other", fields: [] }], [{ ...input, description: "private-description" }],
    ...badFields.map(fields => [{ operation, fields }])];
  for (const reply of [...bad.map(inputs => ({ ...lookupReply, inputs })), { ...hintsReply, extra: "private-extra" },
    { ...lookupReply, operations, inputs: [...full, { operation: operations[8], fields: [fields[0]] }] }]) {
    await lookup(reply);
    assert.ok(!button(fillAccount) && !button(fillRequired) && button(signIn).disabled);
    assert.match(document.body.textContent, /lookup did not match/);
    assert.doesNotMatch(document.body.textContent, /verified-subject|field0|private-/);
  }
  await lookup({ ...lookupReply, operations, inputs: full });
  await edit("Available operations", operations[7]);
  assert.ok(button(fillRequired));
  await click("Discard lookup");
  assert.ok(!button(fillRequired));
  assert.doesNotMatch(document.body.textContent, /verified-subject|field0/);
});

const reuseRequest = "Reuse public request";

test("public address and operation suggestions offer only the operator’s last reviewed words for this read", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, button, document, calls } = ui;
  await openFinder(ui, "web");
  await click("Review Finder request", finderReview("web"));
  await click("Send and allow web search", { hosted: webAddress });
  await click(copyAddress);
  await edit("Public request", "Unsent changes");
  await click("Close Finder");
  const url = webAddress.endpoint;
  await edit("Type inspect rail.example.org to allow this connection", "inspect rail.example.org");
  await click("List tools at rail.example.org", { ...listed, url });
  await click(chooseOperation);
  assert.equal(document.querySelector('[aria-label="' + chooseOperation + '"] pre').textContent, needText);
  await edit("Public request", "Other words");
  assert.ok(!button(reuseRequest));
  await edit("Public request", "");
  await click(reuseRequest);
  assert.equal(document.activeElement.value, needText);
  assert.ok(button("Review Finder request").disabled && !button("Send to model"));
  assert.deepEqual(calls.map(c => c.action), ["finder_preview", "finder_query", "discover"]);

  const need = "Zurich station map";
  await edit("Public request", need);
  await edit("Finder model", finderModel);
  await click("Review Finder request", { finder: { ...selectionReview, need, url } });
  assert.deepEqual(calls.at(-1), { action: "finder_select", url, model: finderModel, need });
  await click("Send to model", { lead: suggestion, finderRequest: "provider text" });
  await click("Copy operation name");
  await click("Review tool definition", { ...inspected, url });
  await click(draftArguments);
  await click(reuseRequest);
  assert.equal(document.activeElement.value, need);
  assert.equal(calls.length, 6);
  assert.ok(button("Review Finder request").disabled);
  await edit("Finder model", finderModel);
  await click("Review Finder request", { finder: { ...argumentsReview, need } });
  assert.deepEqual(calls.at(-1), { action: "finder_draft", url, operation, definition_sha256, model: finderModel, need });
  assert.ok(button("Send to model"));
  await edit("Public request", "Updated");
  assert.ok(!button("Send to model"));
});

test("public request reuse follows the chosen registry keyword and is discarded on address edit", async t => {
  const ui = await mount(t, finderServices);
  const { click, edit, button, document, calls } = ui;
  await openFinder(ui, "keywords");
  await click("Review Finder request", finderReview("keywords"));
  await click("Send to model", { keywords: ["maps"] });
  await click("Review search for “maps”");
  await click("Close Finder");
  await click("Search public registry for “maps”", { listings: [], next_after: "b".repeat(64) });
  await click("Load more", { listings: [{ name: "Maps", version: "1", endpoint }] });
  await click("Use this address");
  const list = async () => {
    await edit("Type inspect maps.example to allow this connection", "inspect maps.example");
    await click("List tools at maps.example", listed);
    await click(chooseOperation);
  };
  await list();
  await click(reuseRequest);
  assert.equal(document.activeElement.value, needText);
  await edit("Public HTTPS MCP endpoint", "");
  await click("Use this address");
  await list();
  assert.ok(!button(reuseRequest));
  assert.doesNotMatch(document.body.textContent, /Find public train times/);
  assert.deepEqual(calls.slice(2).map(c => c.action), ["registry", "registry", "discover", "discover"]);
});

test("a second read of the same public endpoint cannot reuse the first read’s request", async t => {
  const optional = { ...scope, resource: "train-times", tool: "trains", server: "connect-2" };
  const ui = await mount(t, { ...finderServices, optional: [optional] });
  const { click, edit, button, document } = ui;
  await openFinder(ui, "web");
  await click("Review Finder request", finderReview("web"));
  await click("Send and allow web search", { hosted: webAddress });
  await edit("Team read", scopeKey(optional));
  await click(copyAddress);
  await click("Close Finder");
  await edit("Source", "public", 0);
  await edit("Public HTTPS MCP endpoint", webAddress.endpoint, 0);
  await edit("Type inspect rail.example.org to allow this connection", "inspect rail.example.org", 0);
  await click("List tools at rail.example.org", { ...listed, url: webAddress.endpoint });
  await click(chooseOperation);
  assert.ok(document.querySelector('[aria-label="writer:main · trail-map"] [aria-label="' + chooseOperation + '"] input'));
  assert.ok(!button(reuseRequest));
  assert.doesNotMatch(document.body.textContent, /Find public train times/);
});

test("a pasted Slack member ID survives link setup and both ID edits clear approval", async t => {
  const { document, calls, edit, click } = await mount(t);
  await edit("Source", "slack");
  await edit("Your Slack member ID", "W999");
  await click("Use a Slack channel link");
  await edit("Slack channel link", "https://app.slack.com/client/T123/C789");
  await click("Fill channel and workspace IDs");
  const check = document.querySelector('[type="checkbox"]');
  const member = document.querySelector('[placeholder="U456"]');
  assert.equal(member.value, "W999");
  await act(async () => check.click());
  await edit("Slack workspace ID", "T456");
  assert.equal(check.checked, false);
  await act(async () => check.click());
  await edit("Your Slack member ID", "U456");
  assert.equal(check.checked, false);
  assert.deepEqual(calls, []);
});

const archive_url = "https://releases.example.org/docs.mcpb", archive_sha256 = "9".repeat(64);
const bundle = { name: "org.example/docs", version: "2.1.0", archive_url, archive_sha256 };
const inspectPackage = { action: "inspect_package", tool: extension.tool, publisher: "example", license: "MIT",
  source: "https://example.org/docs", operation: "get_docs", archive_url, archive_sha256, pin: archive_sha256,
  input_schema_json: '{ "type": "object", "properties": { "id": {"type":"integer"} } }',
  confirm: "releases.example.org" };
const software = { publisher: inspectPackage.publisher, name: "docs", version: bundle.version, source: inspectPackage.source,
  archive_url, archive_sha256, entrypoint: "lib/main.js", node_sha256: "a".repeat(64),
  node_version: "v22.2.0", raw_operation: inspectPackage.operation, schema_sha256: "b".repeat(64) };
const packageReview = { review_id: "a1351926-a539-458e-af48-09c7636fa894", review_sha256: "3".repeat(64), software,
  local_mirror: false, tool: extension.tool, input_schema_json: inspectPackage.input_schema_json, license: "MIT",
  description: "<b>Look up documents</b>", files: ["manifest.json", software.entrypoint] };
const installed = { tool: extension.tool, receipt_sha256: "4".repeat(64), software };
const installedRead = { ...localRead, tool: extension.tool, receipt_sha256: installed.receipt_sha256,
  raw_operation: software.raw_operation, public_arguments: {} };
const packageServices = { ...extending, allow_packages: true };
const installedUpdate = { ...proposal, review: { local_read_v1: localRead,
  source: { project: "trails", installed_reads: [installedRead] } } };
const inspectLabel = "Download and inspect package";
const installLabel = "Install and allow launch";
const installPhrase = "install and allow launch";
const installConfirm = "Type install and allow launch to approve this installation";
const downloadConfirm = "Type releases.example.org to confirm the download host";

test("a kept package can fill only the selected read’s empty download form, never the independent pin", async t => {
  const host = { ...stoppedFinder, allow_packages: true, allow_package_listing: true };
  const { render, click, edit, button, document, window, calls } = await mount(t);
  await render(host, { ...memberHint, registryLead: bundle });
  await click("Add optional services");
  const selected = document.querySelector("mark").closest("section");
  assert.equal(selected.ariaLabel, "writer:main · traffic");
  assert.equal(button("Review kept package").closest("section") === selected, true);
  assert.ok(!button("Use this address") && !selected.querySelector("a"));
  await edit("Source", "text", 1);
  await edit("Fixed excerpt", "Keep this text");
  assert.ok(!button("Review kept package"));
  await edit("Source", "", 1);
  await click("Review kept package");
  const fill = "Fill archive URL and directory digest";
  const value = label => [...selected.querySelectorAll("label")].find(node =>
    node.firstElementChild.textContent === label).querySelector("input").value;
  assert.equal(value("HTTPS release archive URL"), "");
  await edit("Public keyword", "another");
  await edit("Archive source", "local");
  assert.ok(!button(fill));
  await edit("Archive source", "download");
  for (const label of ["Publisher ID", "HTTPS release archive URL", "Directory or release SHA-256", "Independent SHA-256 pin"]) {
    await edit(label, "working");
    assert.ok(!button(fill));
    assert.equal(value(label), "working");
    await edit(label, "");
  }
  await click(fill);
  assert.equal(value("Public keyword"), "another");
  assert.equal(value("HTTPS release archive URL"), archive_url);
  assert.equal(value("Directory or release SHA-256"), archive_sha256);
  for (const label of ["Independent SHA-256 pin", "Publisher ID", "License", "HTTPS publisher citation", downloadConfirm])
    assert.equal(value(label), "");
  assert.ok(button(inspectLabel).disabled && !button(fill));
  assert.deepEqual(calls, []);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("kept packages require current host support, an exact read and an unmodified directory record", async t => {
  const host = { ...stoppedFinder, allow_packages: true };
  const { render, click, button, document, calls } = await mount(t);
  for (const [patch, hint] of [
    [{ allow_public: false }, {}], [{ allow_packages: 1 }, {}], [{ package_node_missing: true, installed: [installed] }, {}],
    [{}, { purpose: "other" }], [{}, { registryLead: { ...bundle, pin: archive_sha256 } }],
    [{}, { registryLead: { ...bundle, archive_url: archive_url + "?private" } }],
  ]) {
    await render({ ...host, ...patch }, { ...memberHint, registryLead: bundle, ...hint });
    if (button("Add optional services")) await click("Add optional services");
    assert.ok(!button("Review kept package"));
    assert.ok(!document.body.textContent.includes(archive_url));
  }
  const hint = { ...proposedRead, registryLead: bundle };
  for (const listing of [{ ...bundle, archive_sha256: "4".repeat(64) },
    { ...bundle, archive_url: "https://releases.example.org/other.mcpb" }, bundle]) {
    await render({ ...noSlots, allow_packages: true }, hint);
    await click(copyRead);
    await click("Choose a source", {});
    await render(packageServices, { ...hint, registryLead: listing });
    assert.equal(!!button("Review kept package"), listing === bundle);
  }
  assert.deepEqual(calls, Array(3).fill({ action: "extend_read", ...localRead }));
});

async function fillRelease({ edit }, manual = true) {
  if (manual) {
    await edit("HTTPS release archive URL", archive_url);
    await edit("Directory or release SHA-256", archive_sha256);
  }
  await edit("Publisher ID", inspectPackage.publisher);
  await edit("License", inspectPackage.license);
  await edit("HTTPS publisher citation", inspectPackage.source);
}

async function fillPackage(ui, manual) {
  const { edit } = ui;
  await fillRelease(ui, manual);
  await edit("Raw read operation", inspectPackage.operation);
  await edit("Public input schema JSON", inspectPackage.input_schema_json);
}

test("a package search, inspection, launch approval and new read update each require a separate decision", async t => {
  const ui = await mount(t, packageServices);
  const { edit, click, button, document, calls, ready, window } = ui;
  await edit("Source", "installed");
  await edit("Public keyword", "docs");
  assert.deepEqual(calls, []);
  await click("Search public registry for “docs”", { listings: [registryLead], packages: [], next_after: "8".repeat(64) });
  assert.doesNotMatch(document.body.textContent, /maps.example.com/);
  await click("Load more", { listings: [], packages: [bundle, { ...bundle, archive_url: "http://unsafe.invalid/pkg.mcpb" }] });
  assert.doesNotMatch(document.body.textContent, /unsafe.invalid/);
  await click("Fill archive URL and directory digest");
  await fillPackage(ui, false);
  await edit(downloadConfirm, inspectPackage.confirm);
  assert.equal(button(inspectLabel).disabled, true);
  assert.match(document.body.textContent, /runs its selected Node executable/);
  await edit("Independent SHA-256 pin", "a".repeat(64));
  assert.equal(button(inspectLabel).disabled, true);
  await edit("Independent SHA-256 pin", archive_sha256);
  assert.deepEqual(calls, [{ action: "registry", keyword: "docs", confirm: "search" },
    { action: "registry", keyword: "docs", confirm: "search", after: "8".repeat(64) }]);
  await click(inspectLabel, packageReview);
  assert.deepEqual(calls.at(-1), inspectPackage);
  for (const value of [...Object.values(software), packageReview.input_schema_json, packageReview.license, "manifest.json",
    "Look up documents", packageReview.review_sha256, "without a sandbox", "files and network", "grant member access"])
    assert.ok(document.body.textContent.includes(value), value);
  assert.ok(!document.querySelector("b"));
  await edit(installConfirm, "install");
  assert.ok(button(installLabel).disabled);
  await edit(installConfirm, installPhrase);
  await click(installLabel, installed);
  await ui.render({ ...packageServices, installed: [installed] });
  assert.deepEqual(calls.at(-1), { action: "install_package", review_id: packageReview.review_id,
    review_sha256: packageReview.review_sha256, confirm: installPhrase });
  assert.equal(calls.length, 4);
  assert.ok(document.body.textContent.includes(inspectPackage.input_schema_json));
  await click("Review additional services");
  assert.equal(calls.length, 4);
  await act(async () => document.querySelector('[type="checkbox"]').click());
  await click("Review additional services", installedUpdate);
  assert.deepEqual(calls.at(-1), { action: "prepare", bindings: [{ kind: "installed",
    receipt_sha256: installed.receipt_sha256, raw_operation: software.raw_operation, public_arguments: {} }] });
  assert.match(document.body.textContent, /Grant this read separately.*Installed Node MCPB package.*get_docs.*Receipt SHA-256.*Fixed public arguments/);
  assert.ok(button("Apply additional services").disabled);
  assert.equal(ready.includes(true), false);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("Edit sources restores the kept package only for the same copied proposal and reviewed draft", async t => {
  const { render, click, edit, button, document, calls } = await mount(t);
  const hint = { ...proposedRead, registryLead: bundle };
  const view = { ...packageServices, allow_package_listing: true };
  const reviewing = { ...view, addition: { ...view.addition, pending: true } };
  async function previewExcerpt() {
    await render({ ...noSlots, allow_packages: true, allow_package_listing: true }, hint);
    await click(copyRead);
    await click("Choose a source", {});
    await render(view, hint);
    assert.ok(!!button("Review kept package"));
    await edit("Source", "text");
    await edit("Fixed excerpt", excerpt.data.text);
    await click("Review additional services", proposal);
    await render(reviewing, hint);
    assert.ok(!!button("Apply additional services"));
    assert.ok(!document.body.textContent.includes(archive_url));
  }
  await previewExcerpt();
  await click("Edit sources", {});
  await render(view, hint);
  assert.equal(document.querySelector("textarea")?.value, excerpt.data.text);
  await edit("Source", "installed");
  assert.ok(!!button("Fill archive URL and directory digest"));
  await click("Fill archive URL and directory digest");
  assert.equal([...document.querySelectorAll("input")].filter(input => input.value === archive_sha256).length, 1);
  assert.deepEqual(calls, [{ action: "extend_read", ...localRead }, { action: "prepare",
    bindings: [{ kind: "text", text: excerpt.data.text }] }, { action: "edit_addition" }]);

  for (const patch of [{ epoch: "11" }, { extension: { ...extension, tool: "different" } },
    { extension: { ...extension, server: "different" } }]) {
    await previewExcerpt();
    await click("Edit sources", {});
    await render({ ...view, addition: { ...view.addition, ...patch } }, hint);
    assert.ok(!document.body.textContent.includes(archive_url));
    await render(view, hint);
    assert.ok(!document.body.textContent.includes(archive_url));
  }
  await previewExcerpt();
  await render(reviewing, { ...hint, registryLead: { ...bundle, archive_sha256: "5".repeat(64) } });
  await click("Edit sources", {});
  await render(view, hint);
  await edit("Source", "installed");
  assert.ok(!button("Fill archive URL and directory digest"));
});

test("editing a pending source keeps the new read and its draft and allows a replacement package inspection", async t => {
  const view = { ...packageServices, installed: [installed] };
  const ui = await mount(t, view);
  const { edit, click, render, calls, document, button, ready } = ui;
  await edit("Source", "installed");
  await click("Use installed package");
  await act(async () => document.querySelector('[type="checkbox"]').click());
  await click("Review additional services", installedUpdate);
  await render({ ...view, addition: { ...view.addition, pending: true } });
  await edit(`Type apply ${epoch} to approve this service setup`, "apply " + epoch);
  await click("Edit sources", new Error("Host could not release the review"));
  assert.match(document.body.textContent, /Host could not release/);
  assert.ok(button("Apply additional services").disabled);
  assert.ok(!button(inspectLabel));
  await click("Edit sources", {});
  await render(view);
  assert.deepEqual(calls.slice(1), [{ action: "edit_addition" }, { action: "edit_addition" }]);
  assert.match(document.body.textContent, /Source for the new local read.*learn-docs.*Installed package.*get_docs/s);
  assert.ok(!button("Apply additional services"));
  await click("Choose another package");
  assert.ok(button("Use installed package"));
  await fillPackage(ui);
  const replacement = { archive_url: archive_url + ".new.mcpb", archive_sha256: "8".repeat(64) };
  await edit("HTTPS release archive URL", replacement.archive_url);
  await edit("Directory or release SHA-256", replacement.archive_sha256);
  await edit("Independent SHA-256 pin", replacement.archive_sha256);
  await edit(downloadConfirm, inspectPackage.confirm);
  await click(inspectLabel, { ...packageReview, software: { ...software, ...replacement } });
  assert.deepEqual(calls.at(-1), { ...inspectPackage, ...replacement, pin: replacement.archive_sha256 });
  assert.ok(button(installLabel).disabled);
  assert.ok(!ready.includes(true));
});

test("a refreshed pending update can release its review for package inspection without discarding the update", async t => {
  const { edit, click, calls, render, button, ready } = await mount(t, { ...pending, allow_packages: true });
  await edit("Source", "installed");
  assert.ok(!button(inspectLabel));
  await click("Edit sources", {});
  await render({ ...stopped, allow_packages: true });
  assert.deepEqual(calls, [{ action: "edit_addition" }]);
  assert.ok(button(inspectLabel));
  assert.ok(!button("Edit sources"));
  assert.ok(!ready.includes(true));
});

async function selectArchive({ document, window }, bytes) {
  const input = document.querySelector('input[type="file"]');
  Object.defineProperty(input, "files", { configurable: true, value: [new window.File([bytes], "private-name.mcpb")] });
  await act(async () => input.dispatchEvent(new window.Event("change", { bubbles: true })));
  // jsdom FileReader completes on the next task after loadstart.
  await act(async () => {
    await new Promise(resolve => setImmediate(() => setImmediate(resolve)));
  });
}

test("a local copy never falls back to a download or sends a file path, even after changing release", async t => {
  const ui = await mount(t, packageServices);
  const { edit, click, button, document, window, calls } = ui;
  await edit("Source", "installed");
  await fillPackage(ui);
  await edit("Independent SHA-256 pin", archive_sha256);
  await edit("Archive source", "local");
  const label = "Inspect local copy", confirm = "Type releases.example.org to confirm the provenance host";
  const select = bytes => selectArchive(ui, bytes);
  await edit(confirm, inspectPackage.confirm);
  assert.ok(button(label).disabled && !button(inspectLabel));
  await select(new Uint8Array(512 * 1024 + 1));
  await edit(confirm, inspectPackage.confirm);
  assert.ok(button(label).disabled && !button(inspectLabel));
  assert.match(document.body.textContent, /nonempty .mcpb file/);
  await select(new Uint8Array([0, 255]));
  assert.ok(button(label).disabled);
  await edit(confirm, inspectPackage.confirm);
  assert.equal(button(label).disabled, false);
  await edit("HTTPS release archive URL", archive_url + ".other");
  await edit("HTTPS release archive URL", archive_url);
  await edit(confirm, inspectPackage.confirm);
  assert.ok(button(label).disabled && !button(inspectLabel));
  await select(new Uint8Array([0, 255]));
  await edit(confirm, inspectPackage.confirm);
  assert.deepEqual(calls, []);
  await click(label, packageReview);
  assert.deepEqual(calls, [{ ...inspectPackage, mirror_base64: "AP8=" }]);
  assert.ok(!button(installLabel));
  await select(new Uint8Array([0, 255]));
  await edit(confirm, inspectPackage.confirm);
  await click(label, { ...packageReview, local_mirror: true });
  assert.match(document.body.textContent, /Local archive copy/);
  assert.ok(button(installLabel).disabled);
  await click("Edit package details");
  assert.ok(button(label).disabled && !button(inspectLabel));
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("a mismatched package review or receipt cannot authorize a launch or a service binding", async t => {
  const ui = await mount(t, packageServices);
  const { edit, click, button, document, calls } = ui;
  await edit("Source", "installed");
  await fillPackage(ui);
  await edit("Independent SHA-256 pin", archive_sha256);
  for (const patch of [{ files: [] }, { files: [software.entrypoint, "../extra"] }, { tool: "other" },
    { software: { ...software, archive_sha256: "a".repeat(64) } }, { software: { ...software, raw_operation: "another" } },
    { input_schema_json: '{"type":"object"}' }, { review_sha256: "short" }]) {
    await edit(downloadConfirm, inspectPackage.confirm);
    await click(inspectLabel, { ...packageReview, ...patch });
    assert.ok(!button(installLabel) && button(inspectLabel).disabled);
  }
  await edit(downloadConfirm, inspectPackage.confirm);
  await click(inspectLabel, packageReview);
  await edit(installConfirm, installPhrase);
  await click(installLabel, { ...installed, software: { ...software, node_sha256: "f".repeat(64) } });
  assert.match(document.body.textContent, /did not confirm the reviewed installation/);
  assert.ok(!document.querySelector('[type="checkbox"]'));
  assert.equal(calls.filter(row => row.action === "install_package").length, 1);
  assert.ok(!button(installLabel));
});

test("a host without Node explains the missing package option without blocking other sources", async t => {
  const { edit, document, click, calls } = await mount(t, { ...stopped, package_node_missing: true });
  await click("Add optional services");
  assert.equal(document.body.textContent.split("New local MCPB packages need Node").length - 1, 1);
  assert.match(document.body.textContent, /Quit Forge.*reinstall the Forge shortcut.*Launch the updated shortcut/s);
  assert.doesNotMatch(document.body.textContent, /Local Node MCPB package/);
  await edit("Source", "text");
  assert.doesNotMatch(document.body.textContent, /New local MCPB packages need Node/);
  assert.deepEqual(calls, []);
});

test("only a stopped optional read can select a staged package for its own tool", async t => {
  const { edit, render, document, click, calls } = await mount(t, { ...services, optional: [later], allow_packages: true });
  assert.doesNotMatch(document.body.textContent, /Local Node MCPB package/);
  await render({ ...stopped, allow_packages: 1 });
  await click("Add optional services");
  assert.doesNotMatch(document.body.textContent, /Local Node MCPB package/);
  const item = { ...installed, tool: skipped.tool };
  await render({ ...stopped, allow_packages: true, installed: [installed, item] });
  await click("Add optional services");
  await edit("Source", "installed");
  assert.equal([...document.querySelectorAll("button")].filter(node => node.textContent === "Use installed package").length, 1);
  await click("Use installed package");
  await click("Add argument");
  await edit("Name", "id");
  await edit("Type", "integer");
  await edit("Value", "120");
  assert.deepEqual(calls, []);
  await act(async () => document.querySelector('[type="checkbox"]').click());
  const row = { ...need, resource: skipped.resource, tool: skipped.tool, receipt_sha256: item.receipt_sha256,
    raw_operation: software.raw_operation, public_arguments: { id: 120 } };
  const review = { project: "trails", installed_reads: [row] };
  for (const patch of [{ receipt_sha256: "8".repeat(64) }, { public_arguments: {} }, { raw_operation: "another" },
    { server: "other" }, { tool: later.tool }, { member: "another" }]) {
    await click("Review additional services", { ...update, review: { ...review, installed_reads: [{ ...row, ...patch }] } });
    assert.match(document.body.textContent, /does not match the selected reads/);
  }
  await click("Review additional services", { ...update, review });
  assert.deepEqual(calls.at(-1).bindings, [{ kind: "installed", raw_operation: software.raw_operation,
    receipt_sha256: item.receipt_sha256, public_arguments: { id: 120 } }, { kind: "skip" }]);
  assert.match(document.body.textContent, /Installed Node MCPB package.*"id": 120.*Left unconfigured/s);
});

test("the installed source summary requires an optional scope, operation and receipt, independently of new installations", async t => {
  const row = { ...localRead, tool: extension.tool, operator_reviewed: true, kind: "installed",
    raw_operation: software.raw_operation, receipt_sha256: installed.receipt_sha256 };
  const saved = { ...emptyTeam, optional: [extension], additions_sha256: [update.destination_sha256], saved_sources: [row] };
  const { document, ready } = await mount(t, saved);
  assert.match(document.body.textContent, /Optional sources.*Installed Node MCPB package.*get_docs.*Receipt SHA-256/);
  assert.equal(ready.at(-1), true);
  for (const patch of [{ kind: "excerpt" }, { operator_reviewed: false }, { receipt_sha256: "" }, { raw_operation: "" },
    { origin: endpoint }, { account: "private" }, { public_arguments: {} }])
    assert.equal(savedSourceSummary({ ...saved, saved_sources: [{ ...row, ...patch }] }), null);
  const draft = { kind: "installed", installed, confirmed: true };
  for (const view of [{ ...packageServices, required: [extension] },
    { ...packageServices, optional: [extension], addition: null }, { ...extending, optional: [extension] },
    { ...packageServices, optional: [later] }])
    assert.throws(() => prepareReads(view, [draft]), /installed package/);
});

test("package suggestions require public directory evidence and inspection requires exact independent inputs", () => {
  assert.ok(validRegistryPackage({ ...bundle, archive_url: "https://other.example.org/v1.2.3+tag/docs.mcpb" }));
  for (const patch of [{ name: "docs" }, { version: " " }, { archive_sha256: "B".repeat(64) },
    { archive_url: "https://127.0.0.1/docs.mcpb" }, { archive_url: "https://example.org/pkg.zip" },
    { archive_url: "https://example.org/download.mcpb?code=x" }, { pin: archive_sha256 }])
    assert.ok(!validRegistryPackage({ ...bundle, ...patch }));
  assert.equal(packageError(inspectPackage), undefined);
  for (const patch of [{ publisher: "MixedCase" }, { operation: "get docs" }, { license: "a\nb" },
    { archive_url: "file:///docs.mcpb" }, { archive_url: "https://user@example.org/docs.mcpb" },
    { source: "http://example.org/" }, { input_schema_json: "[]" }, { input_schema_json: "invalid" },
    { input_schema_json: " ".repeat(16384) + '{"type":"object"}' }, { pin: archive_sha256 + "0" }])
    assert.ok(packageError({ ...inspectPackage, ...patch }));
});

test("another setup action retires the single-use software review and its typed phrase", async t => {
  const ui = await mount(t, { ...stopped, allow_packages: true });
  const { edit, click, button, calls } = ui;
  await click("Add optional services");
  await edit("Source", "installed");
  await fillPackage(ui);
  await edit("Independent SHA-256 pin", archive_sha256);
  const inspection = async () => {
    await edit(downloadConfirm, inspectPackage.confirm);
    await click(inspectLabel, { ...packageReview, tool: skipped.tool });
  };
  await inspection();
  await edit(installConfirm, installPhrase);
  await edit("Source", "public", 1);
  await edit("Public keyword", "docs");
  await click("Search public registry for “docs”", { listings: [] });
  assert.ok(!button(installLabel));
  await inspection();
  assert.ok(button(installLabel).disabled);
  assert.deepEqual(calls.map(row => row.action), ["inspect_package", "registry", "inspect_package"]);
});

test("an interrupted update reuses only the staged receipt and cannot inspect another release", async t => {
  const retry = { ...packageServices, installed: [installed],
    addition: { ...packageServices.addition, retry_sha256: update.destination_sha256 } };
  const { edit, click, calls, button } = await mount(t, retry);
  await edit("Source", "installed");
  assert.ok(!button(inspectLabel));
  await click("Use installed package");
  assert.ok(!button(installLabel));
  assert.deepEqual(calls, []);
});

const listingServices = { ...packageServices, allow_package_listing: true };
const listingCommand = { action: "preview_package_listing", tool: extension.tool, archive_url, archive_sha256,
  publisher: "example", license: "MIT", source: inspectPackage.source, pin: archive_sha256, confirm: inspectPackage.confirm };
const launchReview = { review_id: "8c0115e0-423a-4d23-a9b8-3ea6a5432f1b", review_sha256: "1".repeat(64),
  tool: extension.tool, local_mirror: false, license: "MIT", description: packageReview.description, files: packageReview.files,
  software: { publisher: "example", name: "docs", version: bundle.version, source: inspectPackage.source,
    archive_url, archive_sha256, entrypoint: software.entrypoint, node_sha256: software.node_sha256, node_version: software.node_version } };
const packageTools = { review_id: "85ea26b9-5a14-47a2-b31f-e9c33c809629", review_sha256: "2".repeat(64), tool: extension.tool,
  operations: [{ operation: "other", input_schema_json: '{"type":"object","description":"<img>\\u202e"}' },
    { operation: software.raw_operation, input_schema_json: inspectPackage.input_schema_json }] };
const launchLabel = "Launch once to list tools", launchPhrase = "launch once to list tools";
const launchConfirm = "Type launch once to list tools to approve this launch";
const operationLabel = "Operation reported by the package", selectLabel = "Review installation";

for (const local_mirror of [false, true]) {
  test(`package discovery by ${local_mirror ? "local copy" : "download"} separates launch, selection, installation and access`, async t => {
    const ui = await mount(t, listingServices);
    const { edit, click, button, calls, document, window, ready } = ui;
    await edit("Source", "installed");
    assert.doesNotMatch(document.body.textContent, /Raw read operation|Public input schema JSON/);
    await fillRelease(ui);
    await edit("Independent SHA-256 pin", archive_sha256);
    if (local_mirror) {
      await edit("Archive source", "local");
      await selectArchive(ui, new Uint8Array([0, 255]));
      await edit("Type releases.example.org to confirm the provenance host", inspectPackage.confirm);
    } else await edit(downloadConfirm, inspectPackage.confirm);
    assert.deepEqual(calls, []);
    await click(local_mirror ? "Inspect local copy" : inspectLabel, { ...launchReview, local_mirror });
    assert.deepEqual(calls, [{ ...listingCommand, ...(local_mirror && { mirror_base64: "AP8=" }) }]);
    assert.ok(!document.querySelector("input[type=file]"));
    for (const value of [...Object.values(launchReview.software), launchReview.review_sha256, "Look up documents",
      "manifest.json", "MIT", "five minutes", "without a sandbox", "files and network", "does not install"])
      assert.ok(document.body.textContent.includes(value), value);
    assert.ok(!button(installLabel) && !button(selectLabel) && button(launchLabel).disabled);
    await edit(launchConfirm, installPhrase);
    assert.ok(button(launchLabel).disabled);
    await edit(launchConfirm, launchPhrase);
    await click(launchLabel, packageTools);
    assert.deepEqual(calls[1], { action: "list_package_tools", review_id: launchReview.review_id,
      review_sha256: launchReview.review_sha256, confirm: launchPhrase });
    assert.ok(!button(launchLabel) && !button(installLabel) && button(selectLabel).disabled);
    assert.match(document.body.textContent, /without a sandbox.*read-only.*untrusted/s);
    await edit(operationLabel, "other");
    assert.ok(!document.querySelector("img"));
    assert.ok(document.body.textContent.includes(packageTools.operations[0].input_schema_json));
    await edit(operationLabel, software.raw_operation);
    assert.ok(document.body.textContent.includes(inspectPackage.input_schema_json));
    assert.equal(calls.length, 2);
    await click(selectLabel, { ...packageReview, local_mirror });
    assert.deepEqual(calls[2], { action: "select_package_tool", review_id: packageTools.review_id,
      review_sha256: packageTools.review_sha256, operation: software.raw_operation });
    assert.ok(!button(launchLabel) && !button(selectLabel) && button(installLabel).disabled);
    assert.ok(document.body.textContent.includes(packageReview.review_sha256));
    await edit(installConfirm, launchPhrase);
    assert.ok(button(installLabel).disabled);
    await edit(installConfirm, installPhrase);
    await click(installLabel, installed);
    await ui.render({ ...listingServices, installed: [installed] });
    assert.deepEqual(calls[3], { action: "install_package", review_id: packageReview.review_id,
      review_sha256: packageReview.review_sha256, confirm: installPhrase });
    assert.ok(document.body.textContent.includes(inspectPackage.input_schema_json));
    assert.equal(calls.length, 4);
    assert.ok(!ready.includes(true));
    assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
  });
}

test("package listing requires explicit host support and drops manual fields and approvals on a mode change", async t => {
  const ui = await mount(t, { ...packageServices, allow_package_listing: 1 });
  const { edit, click, calls, button, render, document } = ui;
  await edit("Source", "installed");
  assert.doesNotMatch(document.body.textContent, /Operation setup/);
  await fillRelease(ui);
  await edit("Independent SHA-256 pin", archive_sha256);
  await edit(downloadConfirm, inspectPackage.confirm);
  assert.ok(button(inspectLabel).disabled);
  await render(listingServices);
  await edit("Source", "installed");
  await edit("Operation setup", "manual");
  await fillPackage(ui);
  await edit("Independent SHA-256 pin", archive_sha256);
  await edit(downloadConfirm, inspectPackage.confirm);
  await click(inspectLabel, packageReview);
  assert.deepEqual(calls, [inspectPackage]);
  await click("Edit package details");
  await edit(downloadConfirm, inspectPackage.confirm);
  await edit("Operation setup", "list");
  assert.ok(button(inspectLabel).disabled);
  await edit(downloadConfirm, inspectPackage.confirm);
  await click(inspectLabel, launchReview);
  assert.deepEqual(calls.at(-1), listingCommand);
  await edit(launchConfirm, launchPhrase);
  await render(packageServices);
  assert.ok(!button(launchLabel) && !button(installLabel));
});

test("package listing failures consume the review and cannot advance to an installation", async t => {
  const ui = await mount(t, listingServices);
  const { edit, click, button, document } = ui;
  await edit("Source", "installed");
  await fillRelease(ui);
  await edit("Independent SHA-256 pin", archive_sha256);
  for (const reply of [new Error("Expired review"), { ...packageTools, tool: "wrong" }, packageTools]) {
    await edit(downloadConfirm, inspectPackage.confirm);
    await click(inspectLabel, launchReview);
    assert.ok(button(launchLabel).disabled);
    await edit(launchConfirm, launchPhrase);
    await click(launchLabel, reply);
    if (reply === packageTools) {
      await edit(operationLabel, software.raw_operation);
      await click(selectLabel, { ...packageReview, software: { ...software, node_sha256: "f".repeat(64) } });
    }
    assert.ok(document.querySelector('[role="alert"]'));
    assert.ok(!button(launchLabel) && !button(selectLabel) && !button(installLabel) && button(inspectLabel).disabled);
  }
});

test("package discovery rejects stale reviews, malformed lists and changes to the selected software", () => {
  for (const patch of [{ review_id: "invalid" }, { review_sha256: "" }, { local_mirror: true }, { tool: "wrong" },
    { input_schema_json: "{}" }, { software }, { software: { ...launchReview.software, archive_sha256: "0".repeat(64) } }])
    assert.throws(() => checkPackageReview({ ...launchReview, ...patch }, listingCommand), /package review/);
  const [row] = packageTools.operations;
  for (const patch of [{ review_id: launchReview.review_id }, { review_sha256: launchReview.review_sha256 },
    { review_id: "invalid" }, { review_sha256: "wrong" }, { tool: "wrong" }, { operations: {} }, { description: "extra" },
    { operations: [] }, { operations: [null] }, { operations: [row, row] }, { operations: [{ ...row, description: "extra" }] },
    { operations: [{ ...row, operation: "a b" }] }, { operations: [{ ...row, operation: "id:method" }] },
    { operations: [{ ...row, input_schema_json: "[]" }] },
    { operations: Array.from({ length: 129 }, (_, i) => ({ ...row, operation: "op" + i })) },
    { operations: [{ ...row, input_schema_json: " ".repeat(16384) + row.input_schema_json }] },
    { operations: Array.from({ length: 9 }, (_, i) => ({ operation: "op" + i, input_schema_json: " ".repeat(16000) + row.input_schema_json })) }])
    assert.throws(() => checkPackageTools({ ...packageTools, ...patch }, launchReview), /tool list/);
  for (const patch of [{ review_id: launchReview.review_id }, { review_sha256: packageTools.review_sha256 },
    { tool: "wrong" }, { local_mirror: true }, { license: "ISC" }, { description: "changed" },
    { files: [software.entrypoint, "other.js"] }, { input_schema_json: row.input_schema_json },
    { software: { ...software, raw_operation: row.operation } }, { software: { ...software, version: "2.1.1" } },
    { software: { ...software, node_version: "v23.0.0" } }, { software: { ...software, schema_sha256: "" } }])
    assert.throws(() => checkSelectedPackage({ ...packageReview, ...patch }, launchReview, packageTools, software.raw_operation), /installation review/);
});

const packageFinder = { ...listingServices, allow_package_finder: true };
const packageHelp = "Help me choose a package";
const packageCopy = "Copy suggested archive URL and directory digest";
const packageKeyword = "Review package search for “docs”";
const packageSearch = "Search public registry for “docs”";
const releaseId = "a".repeat(64);
const releasePage = { listings: [], packages: [bundle], package_ids: [releaseId] };
const packageQuestion = { ...finderReview("packages").finder, packages: [bundle], review_id: "package-question" };
const recommendation = { package: bundle, rationale: "Includes <b>documentation</b> tools" };

async function askForKeyword(ui) {
  await openFinder(ui, "keywords");
  await ui.click("Review Finder request", finderReview("keywords"));
  await ui.click("Send to model", { keywords: ["docs", "unsafe keyword"] });
}

async function searchPackages(ui, page = releasePage) {
  await ui.edit("Source", "installed");
  await ui.edit("Public keyword", "docs");
  await ui.click(packageSearch, page);
}

test("a Finder keyword can start an optional package search and a reviewed recommendation copies only two fields", async t => {
  const view = { ...stoppedFinder, allow_packages: true, allow_package_finder: true };
  const ui = await mount(t, view);
  const { edit, click, calls, button, document, window } = ui;
  await click("Add optional services");
  await edit("Source", "text");
  await edit("Fixed excerpt", "private draft");
  await askForKeyword(ui);
  assert.ok(button(packageKeyword).disabled && button("Review search for “docs”").disabled);
  assert.ok(!button("Review package search for “unsafe keyword”"));
  await edit("Team read", scopeKey(skipped));
  assert.ok(button(packageKeyword).disabled);
  const target = view.addition.missing[1];
  await edit("Team read", scopeKey(target));
  assert.ok(!button("Review search for “docs”").disabled);
  await click(packageKeyword);
  assert.ok(button(packageKeyword).disabled && button("Review search for “docs”").disabled);
  assert.equal(document.activeElement.value, "docs");
  assert.equal(document.querySelector("textarea").value, "private draft");
  assert.equal(calls.length, 2);
  await click("Close Finder");
  await click(packageSearch, releasePage);
  assert.deepEqual(calls[2], { action: "registry", keyword: "docs", confirm: "search" });
  await click(packageHelp);
  assert.ok(button("Review Finder request").disabled && !button("Send to model"));
  await click(reuseRequest);
  assert.equal(document.activeElement.value, needText);
  await edit("Finder model", finderModel);
  assert.equal(calls.length, 3);
  // The host may serialize object fields in a different order.
  const record = { archive_url, name: bundle.name, archive_sha256, version: bundle.version };
  await click("Review Finder request", { finder: { ...packageQuestion, packages: [record] } });
  assert.deepEqual(calls[3], { action: "finder_packages", tool: target.tool, need: needText,
    model: finderModel, package_ids: [releaseId] });
  const review = document.querySelector('[aria-label="Finder request review"]').textContent;
  for (const value of [finderModel, needText, "provider", "registry records", ...Object.values(bundle)])
    assert.ok(review.includes(value), value);
  for (const value of [target.tool, target.member, target.purpose, releaseId, "private draft"])
    assert.ok(!review.includes(value), value);
  assert.ok(!button(packageCopy));
  await click("Send to model", { package: record, rationale: recommendation.rationale });
  assert.deepEqual(calls[4], { action: "finder_query", review_id: packageQuestion.review_id, confirm: "find" });
  const suggestion = document.querySelector('[aria-label="Suggested package"]');
  assert.ok(suggestion.textContent.includes(recommendation.rationale) && !suggestion.querySelector("b"));
  const value = label => [...document.querySelectorAll("label")].find(row =>
    row.firstElementChild.textContent === label).querySelector("input").value;
  assert.equal(value("HTTPS release archive URL"), "");
  await click(packageCopy);
  assert.equal(value("HTTPS release archive URL"), archive_url);
  assert.equal(value("Directory or release SHA-256"), archive_sha256);
  for (const label of ["Independent SHA-256 pin", "License", "Publisher ID", "HTTPS publisher citation", "Raw read operation", downloadConfirm])
    assert.equal(value(label), "");
  assert.ok(button(inspectLabel).disabled && !button(packageCopy));
  assert.equal(document.querySelector("textarea").value, "private draft");
  assert.equal(calls.length, 5);
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("package Finder needs host support and an unconfigured optional read for a keyword handoff", async t => {
  const ui = await mount(t, { ...packageFinder, allow_package_finder: 1 });
  const { edit, click, button, render, document } = ui;
  await askForKeyword(ui);
  assert.ok(button("Review search for “docs”") && !button(packageKeyword));
  await searchPackages(ui);
  assert.ok(!button(packageHelp) && button("Fill archive URL and directory digest"));
  await render(packageFinder);
  assert.ok(button(packageKeyword).disabled);
  await click("Close Finder");
  await edit("Independent SHA-256 pin", "keep this entry");
  await click(packageSearch, releasePage);
  assert.ok(!button(packageHelp) && button("Fill archive URL and directory digest").disabled);
  assert.ok([...document.querySelectorAll("input")].some(node => node.value === "keep this entry"));
  await edit("Independent SHA-256 pin", "");
  await openReadFinder(ui, packageHelp);
  await click("Review Finder request", { finder: packageQuestion });
  await edit("Archive source", "local");
  assert.ok(!button("Send to model") && !button(packageHelp));
  await edit("Archive source", "download");
  assert.ok(!button("Send to model"));
  await render({ ...packageFinder, allow_package_finder: false });
  assert.ok(!button(packageHelp));
  await render({ ...finderServices, allow_packages: true, allow_package_finder: true });
  await askForKeyword(ui);
  assert.ok(button("Review search for “docs”") && !button(packageKeyword));
});

test("package Finder binds IDs before filtering, deduplicates across pages and discloses the 16-record limit", async t => {
  const ui = await mount(t, packageFinder);
  const { click, button, calls, document } = ui;
  const records = Array.from({ length: 17 }, (_, i) => ({ ...bundle, version: "1.0." + i }));
  const ids = records.map((_, i) => i.toString(16).padStart(64, "0"));
  await searchPackages(ui, { packages: [{ ...bundle, archive_url: "http://unsafe.invalid/a.mcpb" }, records[0]],
    package_ids: [releaseId, ids[0]], next_after: "b".repeat(64) });
  await click("Load more", { listings: [], packages: records, package_ids: ids });
  assert.equal([...document.querySelectorAll("button")].filter(node => node.textContent === "Fill archive URL and directory digest").length, 17);
  const form = await openReadFinder(ui, packageHelp);
  await click("Review Finder request", { finder: { ...packageQuestion, packages: records.slice(0, 16) } });
  assert.deepEqual(calls.at(-1), { action: "finder_packages", tool: extension.tool, model: finderModel,
    need: needText, package_ids: ids.slice(0, 16) });
  assert.match(form.textContent, /Only the first 16 packages/);
  assert.ok(!form.textContent.includes(records.at(-1).version));
  await click("Send to model", { ...recommendation, package: records.at(-1) });
  assert.ok(!button(packageCopy));
  for (const package_ids of [undefined, [], [ids[0]], ["BAD", ids[1]], [ids[0], ids[0]]]) {
    await click(packageSearch, { packages: records.slice(0, 2), package_ids });
    assert.ok(!button(packageHelp));
  }
});

test("package Finder rejects a changed preview, unlisted suggestions, mixed results and stale search state", async t => {
  const ui = await mount(t, packageFinder);
  const { click, button, edit, document, calls } = ui;
  const other = { ...bundle, archive_sha256: "f".repeat(64) };
  const packages = [bundle, other];
  const page = { packages, package_ids: [releaseId, "d".repeat(64)] };
  const finder = { ...packageQuestion, packages };
  await searchPackages(ui, page);
  await openReadFinder(ui, packageHelp);
  for (const patch of [{ packages: [other, bundle] }, { packages: [bundle] }, { tool: extension.tool },
    { packages: [bundle, { ...other, pin: archive_sha256 }] }, { mode: "select" }, { need: "different" }]) {
    await click("Review Finder request", { finder: { ...finder, ...patch } });
    assert.ok(!button("Send to model"));
    assert.match(document.body.textContent, /different Finder request/);
  }
  for (const reply of [{ ...recommendation, package: { ...bundle, name: "org.example/other" } },
    { ...recommendation, package: { ...bundle, source: "extra" } }, { ...recommendation, rationale: "" },
    { ...recommendation, rationale: "A".repeat(1025) }, { ...recommendation, lead: {} },
    { ...recommendation, finder_error: "mixed" }, { finder_error: "No suitable package" }]) {
    await click("Review Finder request", { finder });
    await click("Send to model", reply);
    assert.ok(!button(packageCopy) && !button("Send to model"));
  }
  assert.match(document.body.textContent, /No suitable package/);
  await click("Review Finder request", { finder });
  await click("Send to model", recommendation);
  assert.ok(button(packageCopy));
  await edit("Publisher ID", "manual");
  assert.ok(!button(packageCopy) && !button(packageHelp));
  await edit("Publisher ID", "");
  assert.ok(!button(packageCopy));
  await openReadFinder(ui, packageHelp);
  await click("Review Finder request", { finder });
  await click("Send to model", recommendation);
  await click(packageSearch, page);
  assert.ok(!button(packageCopy) && !button("Send to model"));
  await openReadFinder(ui, packageHelp);
  await click("Review Finder request", { finder });
  await edit("Public keyword", "changed");
  assert.ok(!button("Send to model") && !button(packageHelp));
  assert.ok(!calls.some(command => ["inspect_package", "preview_package_listing", "install_package", "prepare"].includes(command.action)));
});

test("a reused host review ID cannot revive a package request in another Finder form", async t => {
  const ui = await mount(t, packageFinder);
  const { click, button, document, calls } = ui;
  await searchPackages(ui);
  const form = await openReadFinder(ui, packageHelp);
  await click("Review Finder request", { finder: packageQuestion });
  assert.match(form.textContent, /Send to model/);
  await openFinder(ui, "keywords");
  await click("Review Finder request", { finder: { ...finderReview("keywords").finder, review_id: packageQuestion.review_id } });
  assert.doesNotMatch(form.textContent, /Send to model/);
  assert.equal(document.querySelectorAll('[aria-label="Finder request review"]').length, 1);
  await click("Send to model", { ...recommendation, keywords: ["docs"] });
  assert.ok(!button(packageCopy) && !button(packageKeyword));
  assert.equal(calls.filter(command => command.action === "finder_query").length, 1);
});

const installedQuestion = { ...finderReview("installed_draft").finder, review_id: "installed-question",
  receipt_sha256: installed.receipt_sha256, operation: software.raw_operation, input_schema_json: packageReview.input_schema_json };

async function installForDraft(ui, input_schema_json = packageReview.input_schema_json, fields) {
  const { edit, click, button } = ui;
  await edit("Source", "installed");
  await edit("Operation setup", "manual");
  await fillPackage(ui);
  await edit("Public input schema JSON", input_schema_json);
  await edit("Independent SHA-256 pin", archive_sha256);
  await edit(downloadConfirm, inspectPackage.confirm);
  await click(inspectLabel, { ...packageReview, input_schema_json, ...(fields && { fields }) });
  assert.ok(!button(draftArguments));
  await edit(installConfirm, installPhrase);
  await click(installLabel, installed);
  await ui.render({ ...packageFinder, installed: [installed] });
}

test("package reviews without host field hints keep manual setup and Finder available", async t => {
  const ui = await mount(t, packageFinder);
  await installForDraft(ui, JSON.stringify(inputs));
  assert.ok(!ui.button(fillFields) && ui.button("Add argument") && ui.button(draftArguments));
});

test("only the current reviewed installation offers blank fields and filling retires Finder", async t => {
  const ui = await mount(t, packageFinder);
  const { edit, click, calls, button, document, render } = ui;
  const input_schema_json = JSON.stringify(inputs);
  await installForDraft(ui, input_schema_json, hostFields);
  assert.ok(button(fillFields));
  await render({ ...packageFinder, installed: [{ ...installed, receipt_sha256: "a".repeat(64) }] });
  assert.ok(!button(fillFields));
  await render({ ...packageFinder, installed: [installed] });
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: { ...installedQuestion, input_schema_json } });
  assert.ok(button("Send to model"));
  const before = calls.length;
  await click(fillFields);
  assert.equal(calls.length, before);
  assert.ok(!button("Send to model") && !button(draftArguments) && !button(fillFields));
  assert.equal(document.querySelector('[type="checkbox"]').checked, false);
  assert.deepEqual([...document.querySelectorAll(".portable-daily-fields input, .portable-daily-fields select")]
    .map(input => input.value), ["id", "identifier", ""]);
  await edit("Value", "trail_1");
  await click("Choose another package");
  await click("Use installed package");
  assert.ok(!button(fillFields) && !button("Remove") && button("Add argument"));
  assert.equal(calls.length, before);
});

test("Finder drafts for a reviewed installation only after disclosure and leaves access and edits to the operator", async t => {
  const ui = await mount(t, packageFinder);
  const { click, edit, button, document, calls, window, ready } = ui;
  await searchPackages(ui);
  await openReadFinder(ui, packageHelp);
  await click("Review Finder request", { finder: packageQuestion });
  await click("Send to model", recommendation);
  await click(packageCopy);
  await fillRelease(ui, false);
  await edit("Independent SHA-256 pin", archive_sha256);
  await edit(downloadConfirm, inspectPackage.confirm);
  await click(inspectLabel, launchReview);
  await edit(launchConfirm, launchPhrase);
  await click(launchLabel, packageTools);
  await edit(operationLabel, software.raw_operation);
  await click(selectLabel, packageReview);
  assert.ok(!button(draftArguments));
  await edit(installConfirm, installPhrase);
  await click(installLabel, installed);
  await ui.render({ ...packageFinder, installed: [installed] });
  assert.deepEqual(calls[3], listingCommand);
  assert.equal(calls.length, 7);
  await click(draftArguments);
  assert.ok(button(reuseRequest) && button("Review Finder request").disabled);
  await click(reuseRequest);
  assert.equal(document.activeElement.value, needText);
  const need = "Read document 42";
  await edit("Public request", need);
  await edit("Finder model", finderModel);
  await click("Review Finder request", { finder: { ...installedQuestion, need } });
  assert.deepEqual(calls[7], { action: "finder_installed_draft", tool: extension.tool,
    receipt_sha256: installed.receipt_sha256, model: finderModel, need });
  const review = document.querySelector('[aria-label="Finder request review"]');
  assert.deepEqual([...review.querySelectorAll("pre")].map(node => node.textContent), [need, packageReview.input_schema_json]);
  for (const value of [software.raw_operation, finderModel, "provider", "without tools",
    "Host verification only", installed.receipt_sha256, "untrusted input schema", "won’t launch"])
    assert.ok(review.textContent.includes(value), value);
  for (const value of [extension.tool, extension.member, extension.purpose, archive_url, archive_sha256,
    packageReview.description, software.source, needText]) assert.ok(!review.textContent.includes(value), value);
  assert.equal(calls.length, 8);
  await click("Send to model", { public_arguments: { id: 42 } });
  assert.deepEqual(calls[8], { action: "finder_query", review_id: installedQuestion.review_id, confirm: "find" });
  assert.ok(!button("Remove") && !button("Send to model"));
  await click("Fill public arguments");
  assert.ok(!button(draftArguments) && !button("Fill public arguments") && button("Remove"));
  const check = document.querySelector('[type="checkbox"]');
  assert.equal(check.checked, false);
  await click("Review additional services");
  assert.equal(calls.length, 9);
  await edit("Value", "43");
  await act(async () => check.click());
  await click("Review additional services", new Error("Host declined"));
  assert.deepEqual(calls[9], { action: "prepare", bindings: [{ kind: "installed", receipt_sha256: installed.receipt_sha256,
    raw_operation: software.raw_operation, public_arguments: { id: 43 } }] });
  assert.ok(!ready.includes(true));
  assert.equal(window.localStorage.length + window.sessionStorage.length, 0);
});

test("installed Finder requires the same receipt, operation and exact schema and rejects mixed or invalid drafts", async t => {
  const ui = await mount(t, packageFinder);
  const { click, button, document, calls } = ui;
  const input_schema_json = '{ "type":"object", "description":"a\u202eb<img>", "maximum":18446744073709551615,' +
    ' "properties":{"id":{"type":"integer"}}, "required":["id"], "additionalProperties":false }';
  const finder = { ...installedQuestion, input_schema_json };
  await installForDraft(ui, input_schema_json);
  const form = await openReadFinder(ui, draftArguments);
  for (const patch of [{ receipt_sha256: "b".repeat(64) }, { operation: "other" }, { need: "other" }, { provider: "other" },
    { model: "other" }, { mode: "draft" }, { tool: installed.tool }, { input_schema_json: input_schema_json + " " },
    { input_schema_json: input_schema_json.replace("615", "614") }, { input_schema: JSON.parse(input_schema_json) }]) {
    await click("Review Finder request", { finder: { ...finder, ...patch } });
    assert.ok(!button("Send to model"));
    assert.match(document.body.textContent, /different Finder request/);
  }
  await click("Review Finder request", { finder, unexpected: true });
  assert.ok(!button("Send to model"));
  for (const reply of [{ public_arguments: {} }, { public_arguments: { id: "42" } }, { public_arguments: { id: -1 } },
    { public_arguments: { id: 1, extra: true } }, { public_arguments: { id: 1 }, lead: suggestion },
    { public_arguments: { id: 1 }, finder_error: "Mixed" }, { finder_error: "Enter inputs manually." }]) {
    await click("Review Finder request", { finder });
    assert.equal(form.querySelectorAll("pre")[1].textContent, input_schema_json.replace("\u202e", "\\u202e"));
    assert.ok(!form.querySelector("img"));
    await click("Send to model", reply);
    assert.ok(!button("Send to model") && !button("Fill public arguments") && !button("Remove"));
  }
  assert.match(document.body.textContent, /Enter inputs manually/);
  assert.ok(button("Add argument") && calls.every(command => command.action !== "prepare"));
});

test("installed Finder cannot overwrite manual values, confirmation or a replacement installation", async t => {
  const view = { ...packageFinder, installed: [installed] };
  const ui = await mount(t, view);
  const { click, edit, render, button, document, calls } = ui;
  await installForDraft(ui);
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: installedQuestion });
  await click("Send to model", { public_arguments: { id: 42 } });
  assert.ok(button("Fill public arguments"));
  await click("Add argument");
  await edit("Name", "id");
  await edit("Type", "integer");
  await edit("Value", "123");
  assert.ok(!button("Fill public arguments") && !button(draftArguments));
  await click("Remove");
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: installedQuestion });
  const check = document.querySelector('[type="checkbox"]');
  await act(async () => check.click());
  assert.ok(check.checked && !button("Send to model") && !button(draftArguments));
  await act(async () => check.click());
  for (const patch of [{ allow_package_finder: 1 }, { allow_public: false }, { finder_models: [] },
    { addition: { ...view.addition, pending: true } }]) {
    await render({ ...view, ...patch });
    assert.ok(!button(draftArguments) && button("Add argument"));
  }
  await render(view);
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: installedQuestion });
  await click("Choose another package");
  await click("Use installed package");
  assert.ok(!button("Send to model") && !button(draftArguments) && button("Add argument"));
  assert.equal(calls.filter(command => command.action === "finder_query").length, 1);
  assert.ok(!calls.some(command => command.action === "prepare"));
});

test("a fresh installed read with an empty argument schema keeps manual setup without Finder", async t => {
  const ui = await mount(t, packageFinder);
  await installForDraft(ui, '{"type":"object","additionalProperties":false}');
  assert.ok(!ui.button(draftArguments) && ui.button("Add argument") && ui.button("Review additional services"));
});

test("same-epoch installation changes retire an open Finder review, suggestion and confirmed arguments", async t => {
  const ui = await mount(t, packageFinder);
  const { click, button, render, document, calls } = ui;
  const current = { ...packageFinder, installed: [structuredClone(installed)] };
  const replacement = { ...installed, receipt_sha256: "b".repeat(64) };
  const changed = { ...installed, software: { ...software, node_sha256: "c".repeat(64) } };
  await installForDraft(ui);
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: installedQuestion });
  await render(current);
  assert.ok(button("Send to model"));
  await render({ ...packageFinder, installed: [replacement] });
  assert.ok(!button("Send to model") && !button(draftArguments));
  assert.match(document.querySelector('[role="alert"]').textContent, /installation.*changed/);
  await render(current);
  assert.ok(!button("Send to model"));
  await openReadFinder(ui, draftArguments);
  await click("Review Finder request", { finder: installedQuestion });
  await click("Send to model", { public_arguments: { id: 42 } });
  await render({ ...current, installed: [{ ...installed, tool: "other" }, installed] });
  assert.ok(button("Fill public arguments"));
  await render({ ...current, installed: [changed] });
  assert.ok(!button("Fill public arguments") && !button(draftArguments) && !button("Add argument"));
  await click("Choose another package");
  await click("Use installed package");
  assert.ok(!button(draftArguments) && !button("Remove") && button("Add argument"));
  await act(async () => document.querySelector('[type="checkbox"]').click());
  for (const items of [[], undefined, [changed, installed], [replacement]]) {
    await render({ ...current, installed: items });
    assert.ok(!document.querySelector('[type="checkbox"]') && !button("Add argument"));
    await click("Review additional services");
    assert.ok(!calls.some(command => command.action === "prepare"));
  }
  await click("Choose another package");
  await click("Use installed package");
  assert.ok(document.body.textContent.includes(replacement.receipt_sha256));
  assert.equal(document.querySelector('[type="checkbox"]').checked, false);
});

test("a kept manual listing reaches only its copied read at the same host revision", async t => {
  const { render, click, button, edit, calls } = await mount(t);
  const draft = { manual: true, identity: localRead.member, operation: localRead.operation,
    resource: localRead.resource, purpose: localRead.purpose };
  for (const [listing, label] of [[registryLead, "Use this address"], [bundle, "Review kept package"]]) {
    const hint = { ...draft, registryLead: listing };
    for (const change of ["purpose", "epoch", "listing", "none"]) {
      await render({ ...noSlots, allow_packages: true }, hint);
      await click(copyRead);
      if (change === "purpose") await edit("Purpose", "other");
      await click("Choose a source", {});
      assert.deepEqual(calls.at(-1), { action: "extend_read", ...localRead,
        ...(change === "purpose" && { purpose: "other" }) });
      const addition = { ...extending.addition, ...(change === "epoch" && { epoch: "10" }),
        extension: { ...extension, ...(change === "purpose" && { purpose: "other" }) } };
      await render({ ...packageServices, addition }, change === "listing"
        ? { ...hint, registryLead: { ...listing, version: "99" } } : hint);
      assert.equal(!!button(label), change === "none", label + " " + change);
    }
  }
});

test("new live account, public and package reads survive restart without consuming a skipped slot or a file pin", async t => {
  const live = { ...need, resource: "release-updates", tool: "events_2" };
  const source = { ...live, kind: "account", operator_reviewed: true, origin: "https://mcp.slack.com" };
  const current = { ...stopped, live_reads: [live], saved_sources: [savedExcerpt, source] };
  const { document, ready, calls, render } = await mount(t, current);
  assert.equal(ready.at(-1), true);
  assert.match(document.body.textContent, /Optional sources \(1\).*mcp.slack.com.*events_2.*Skipped optional reads \(2\)/);
  const verify = patch => savedSourceSummary({ ...current, ...patch });
  const installed = { ...live, kind: "installed", operator_reviewed: true, raw_operation: "events", receipt_sha256: "c".repeat(64) };
  for (const row of [source, { ...source, kind: "public", origin: "https://docs.example" }, installed]) {
    const result = verify({ saved_sources: [savedExcerpt, row] });
    assert.deepEqual(result.optional, [row]);
    assert.equal(result.skipped.length, 2);
  }
  for (const patch of [{ live_reads: undefined }, { live_reads: [live, live] }, { live_reads: [{ ...live, tool: "other" }] },
    { live_reads: [{ ...live, purpose: "other" }] }, { saved_sources: [savedExcerpt] }, { saved_sources: undefined },
    { saved_sources: [savedExcerpt, { ...live, operator_reviewed: true, kind: "excerpt" }] },
    { additions_sha256: ["d".repeat(64)] }]) assert.equal(verify(patch), null);
  await render({ ...current, live_reads: [] });
  assert.equal(ready.at(-1), false);
  assert.match(document.body.textContent, /could not verify the saved sources/);
  await render({ ...current, live_reads: [], saved_sources: [savedExcerpt] });
  assert.equal(ready.at(-1), true);
  assert.doesNotMatch(document.body.textContent, /events_2/);
  assert.deepEqual(calls, []);
});

test("studio usage is a required native read with an exact host path and separate approval", async t => {
  const producer = { member: "producer:main", resource: "arcade-usage", purpose: "game-improvement",
    operation: "analytics.read", tool: "usage" };
  const report = { ...producer, path: "/private/.studio/usage.json", max_age_seconds: 604800 };
  const view = { ...services, required: [producer], allow_studio: true, studio_report_path: report.path };
  const offer = row => ({ ...preview, review: { project: "trails", startup_reports: [row] } });
  const bindings = [{ kind: "studio" }];
  for (const change of [{ allow_studio: false }, { required: [scope] }, { studio_report_path: "../.studio/usage.json" },
    { required: [], optional: [producer] }]) {
    assert.throws(() => prepareReads({ ...view, ...change }, bindings));
  }
  for (const change of [{ path: "/other/.studio/usage.json" }, { member: "other:main" },
    { max_age_seconds: 60 }, { data: {} }]) {
    assert.throws(() => checkPreview(offer({ ...report, ...change }), view, bindings));
  }
  const { edit, click, document, button, calls, render } = await mount(t, view);
  await edit("Source", "studio");
  assert.match(document.body.textContent, /aggregate game visits/);
  await click("Review service access", offer(report));
  assert.deepEqual(calls, [{ action: "prepare", bindings }]);
  assert.ok(button("Approve service setup").disabled);
  assert.ok(document.body.textContent.includes(report.path));
  await render({ ...view, studio_report_path: "/other/.studio/usage.json" });
  assert.ok(!button("Approve service setup") && !document.body.textContent.includes(report.path));
});

test("the studio picker displays the Windows host's exact usage report without granting access", async t => {
  const producer = { member: "producer:main", resource: "arcade-usage", purpose: "game-improvement",
    operation: "analytics.read", tool: "usage" };
  const path = "C:\\Users\\Mei Lin\\team\\.studio\\usage.json";
  const view = { ...services, required: [producer], allow_studio: true, studio_report_path: path };
  const offer = value => ({ ...preview, review: { project: "trails", startup_reports: [
    { ...producer, path: value, max_age_seconds: 604800 },
  ] } });
  const bindings = [{ kind: "studio" }];
  const { edit, click, document, button, calls, render } = await mount(t, view);
  await edit("Source", "studio");
  await click("Review service access", offer(path));
  assert.deepEqual(calls, [{ action: "prepare", bindings }]);
  assert.ok(document.body.textContent.includes(path));
  assert.ok(button("Approve service setup").disabled);
  for (const other of [path.toLowerCase(), path.replace("team", "other"), path.replaceAll("\\", "/")])
    assert.throws(() => checkPreview(offer(other), view, bindings));
  for (const other of [path.replace(".studio", "studio"), path.replace("usage.json", "other.json")])
    assert.throws(() => prepareReads({ ...view, studio_report_path: other }, bindings));
  await render({ ...view, studio_report_path: path.replace("team", "other") });
  assert.ok(!button("Approve service setup") && !document.body.textContent.includes(path));
});

test("service inputs preserve native drive paths and reject ambiguous Windows file names", () => {
  const report = path => prepareReads(services, [{ kind: "report", path, age: "60" }]).bindings[0];
  const slackFile = path => prepareReads(services, [{ ...slackDraft, secret_file: path }]).bindings[0].slack;
  const path = "d:\\Private files\\更新.json";
  assert.equal(report(path).path, path);
  assert.equal(slackFile(path).secret_file, path);
  for (const bad of ["C:file", "\\root\\file", "\\\\host\\share\\file", "\\\\?\\C:\\team\\file",
    "C:\\", "C:\\team\\\\file", "C:\\a\\..\\file", "C:\\.\\file", "C:\\a/b", "C:\\a:b",
    "C:\\a.\\file", "C:\\a \\file", "C:\\a\nb", "C:\\a\\"]) {
    assert.throws(() => report(bad));
    assert.throws(() => slackFile(bad));
  }
});
