"use strict";

// The real Console, Rust reference gateway and official TypeScript MCP
// client. No recorded HTTP responses for token management, traces or HARs.
// Set META_EXAMPLE_BIN_DIR to use a prebuilt console_acceptance_fixture.
// Live calls are explicitly opt-in. The default uses RecordingClient.
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const { test } = require("node:test");
const { setTimeout: delay } = require("node:timers/promises");
const { chromium } = require("playwright");
const { Client, StreamableHTTPClientTransport } = require("@modelcontextprotocol/client");
const { startFixture, eventually } = require("./acceptance-runtime.cjs");

const identity = "router:main";
// CI's normal browser shards must be wholly local, even on a developer's
// machine with a provider and environment variables for a standalone run.
const live = require.main === module && process.env.META_MCP_LIVE === "1";

async function issueFromConsole(page, baseUrl, observer = false) {
  const name = observer ? "Restart observer" : "SDK test";
  const button = name => page.getByRole("button", { name, exact: true });
  await page.goto(baseUrl + "/console");
  await page.getByTestId("identity-chip").locator("button").first().click();
  await button("MCP access").click();
  await page.getByText(observer ? "SDK test" : "No personal tokens yet", { exact: true }).waitFor();
  await button("Copy endpoint").click();
  const endpoint = await page.evaluate(() => navigator.clipboard.readText());
  assert.equal(endpoint, baseUrl + "/console/mcp");
  await button("New token").click();
  await page.getByLabel("Token name").fill(name);
  await page.getByRole("combobox", { name: "Expiration", exact: true }).selectOption("never");
  await button(observer ? "Read only" : live ? "Operator" : "Full access").click();
  await button("Review access").click();
  await button("Create token").click();
  await button("Copy token").click();
  await page.getByText("Copied to clipboard").first().waitFor({ state: "attached" });
  const credential = await page.evaluate(async () => {
    const value = await navigator.clipboard.readText();
    await navigator.clipboard.writeText("");
    return value;
  });
  assert.ok(/^mcp_pat_[a-zA-Z0-9_-]{43}$/.test(credential), "copied an opaque personal credential");
  await button("Done").click();
  await page.getByText(name, { exact: true }).waitFor();
  return { endpoint, credential };
}

async function discover(client, fixture) {
  // SDK v2 follows nextCursor automatically and caches the aggregate for
  // output validation. Inspect the wire to verify real page boundaries.
  const listed = await client.listTools();
  const tools = new Map();
  for (const tool of listed.tools) {
    assert.ok(!tools.has(tool.name), "unique " + tool.name);
    assert.equal(tool.inputSchema.type, "object");
    assert.equal(tool.outputSchema.type, "object");
    tools.set(tool.name, tool);
  }
  const pages = fixture.observations
    .filter(row => row.path === "/ops/console/mcp" && row.request && JSON.parse(row.request).method === "tools/list")
    .map(row => ({ request: JSON.parse(row.request), response: JSON.parse(row.response).result }));
  assert.ok(pages.length > 1);
  assert.deepEqual(pages.flatMap(page => page.response.tools.map(tool => tool.name)), [...tools.keys()]);
  for (const [i, { request, response }] of pages.entries()) {
    assert.ok(response.tools.length > 0 && response.tools.length <= 20);
    assert.equal(request.params?.cursor, pages[i - 1]?.response.nextCursor);
  }
  assert.ok(!pages.at(-1).response.nextCursor);
  assert.ok(tools.has("meta_read_timeline"));
  assert.ok(tools.has("meta_send_message"));
  assert.ok(!tools.has("meta_create_token"));
  assert.equal(tools.has("meta_decide_approval"), !live);
  return tools;
}

async function converse(call) {
  const message = {
    identity, handling_mode: "queue", idempotency_key: "sdk-queue",
    content: "Reply with just the word Apricot. Do not call tools or contact other agents.",
  };
  const sent = await call("meta_send_message", message);
  assert.ok(sent.interaction_id);
  const retry = await call("meta_send_message", message);
  assert.equal(retry.interaction_id, sent.interaction_id);
  const recovered = await call("meta_recover_send", { identity, idempotency_key: message.idempotency_key });
  assert.equal(recovered.interaction_id, sent.interaction_id);
  assert.equal(recovered.input_frame_id, sent.input_frame_id);
  await assert.rejects(() => call("meta_recover_send", {
    identity, idempotency_key: "never-sent",
  }), /Console error/);
  const frames = await eventually(async () => {
    const timeline = await call("meta_read_timeline", { identity, mode: "recent", limit: 100 });
    const turn = timeline.frames.filter(frame => frame.interaction_id === sent.interaction_id);
    return turn.some(frame => frame.kind === "interaction_complete") && turn;
  }, "MCP conversation completion", 90_000);
  const since = await call("meta_read_timeline", { identity, mode: "since", after: frames[0].cursor, limit: 100 });
  assert.ok(!since.frames.some(frame => frame.cursor === frames[0].cursor));
  assert.ok(since.frames.some(frame => frame.interaction_id === sent.interaction_id && frame.kind === "interaction_complete"));
  // Acknowledge the model's actual text, not the echoed prompt.
  const text = frames.filter(frame => ["text_delta", "text_complete"].includes(frame.kind))
    .map(frame => frame.payload?.delta ?? frame.payload?.text ?? frame.payload?.content ?? "").join("");
  assert.ok(live ? /apricot/i.test(text) : text.includes("Acceptance reply"), "assistant text arrived on the timeline");
}

// Transfer a real PNG larger than a single attachment response. Generate it
// off-screen so no browser state or token dialog can appear in the image.
async function imageRoundTrip(call, page) {
  const data = await page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 96;
    const context = canvas.getContext("2d");
    const pixels = context.createImageData(96, 96);
    crypto.getRandomValues(pixels.data);
    for (let i = 3; i < pixels.data.length; i += 4) pixels.data[i] = 255;
    context.putImageData(pixels, 0, 0);
    return canvas.toDataURL("image/png").split(",")[1];
  });
  const image = await call("meta_upload_image", { media_type: "image/png", data });
  const message = {
    identity, idempotency_key: "sdk-image",
    content: [{ type: "text", text: "Describe this test pattern." }, image.content_block],
  };
  const altered = structuredClone(message);
  altered.content[1].media_type = "image/gif";
  await assert.rejects(() => call("meta_send_message", altered), /meta_upload_image/);
  const sent = await call("meta_send_message", message);
  const { frames } = await call("meta_read_timeline", { identity, mode: "recent" });
  const input = frames.find(frame => frame.id === sent.input_frame_id);
  assert.ok(input && !JSON.stringify(input).includes("upload_receipt"));
  const at = { identity, frame_cursor: input.cursor, blob_id: image.blob_id };
  await assert.rejects(() => call("meta_get_attachment", { ...at, frame_cursor: "console:0" }), /timeline/i);
  let offset = 0;
  let received = "";
  do {
    const chunk = await call("meta_get_attachment", { ...at, offset });
    assert.ok(chunk.data.length > 0 && chunk.data.length <= 16_384);
    received += chunk.data;
    assert.ok(received.length <= data.length);
    offset = chunk.next_offset;
    if (offset !== null) assert.equal(offset, received.length);
  } while (offset !== null);
  assert.ok(data.length > 16_384 && received === data, "exact PNG across multiple chunks");
}

// The Console uses the public agent identity as member_id, even for
// names such as router:main with a separate encoded roster key.
async function manageConversation(call, fixture) {
  const agent = (await call("meta_agent_status", { identity })).identity;
  const member = { member_id: agent.identity };
  assert.equal((await call("meta_get_member", member)).agent_identity, identity);
  assert.equal((await call("meta_agent_health", member)).identity, identity);
  const recent = async () => (await call("meta_read_timeline", { identity, mode: "recent", limit: 100 })).frames;
  const send = (content, handling_mode, key) => call("meta_send_message", {
    identity, content, handling_mode, idempotency_key: "sdk-" + key,
  });
  const id = "mcp-test-queue";
  const match_text = "Hold this turn for the operator";
  await fixture.control("model-barrier", {
    action: "arm", plan: { id, match_text, source: "Barrier completed" },
  });
  try {
    const held = await send(match_text, "queue", "hold");
    await eventually(async () => (await fixture.control("model-barrier", { action: "status", id })).entered,
      "agent entered its running turn");
    const running = await eventually(async () => (await recent()).find(frame =>
      frame.kind === "run_started" && frame.interaction_id === held.interaction_id), "held run ID");
    const queued = await send("Follow up with the summary", "queue", "follow");
    assert.notEqual(queued.interaction_id, held.interaction_id);
    await eventually(async () => {
      const inbox = await call("meta_agent_inbox", { identity });
      return inbox.running.value.length === 1 && inbox.waiting.value.length === 1;
    }, "running turn and waiting message");
    const steer = await send("Please include sources", "steer", "steer");
    assert.equal(steer.status, "accepted");
    const stop = { ...member, run_id: running.run_id, reason: "Stop this test" };
    const { receipt } = await call("meta_stop_run", stop);
    assert.equal(receipt.outcome, "stopped");
    assert.equal(receipt.run_id, running.run_id);
    assert.equal((await call("meta_stop_run", stop)).receipt.outcome, "not_current");
  } finally {
    await fixture.control("model-barrier", { action: "release", id });
  }
  await eventually(async () => {
    const inbox = await call("meta_agent_inbox", { identity });
    return ["running", "waiting", "queued"].every(field => inbox[field].value.length === 0);
  }, "idle source for a side chat");
  const fork = await call("meta_fork_conversation", {
    source_member_id: agent.identity, agent_identity: "side-branch", display_name: "Side notes",
  });
  assert.equal(fork.source_member_id, identity);
  assert.equal(fork.agent_identity, "side-branch");
}

// Walk a separate identity through the session lifecycle. A wake or an
// outstanding registration can hold an operation. Retry only a named
// transient refusal and keep the original arguments, including request_id.
async function lifecycle(call) {
  const name = "lighthouse";
  const request = {
    request_id: "register-lighthouse",
    agents: [{ name, profile: "lead", instructions: ["Summarize activity."] }],
  };
  await call("meta_hold_agent_changes", { held: true, reason: "Operator review" });
  await assert.rejects(() => call("meta_create_agents", request), { kind: "changes_held" });
  await call("meta_hold_agent_changes", { held: false });
  assert.equal((await call("meta_create_agents", request)).outcome, "done");
  const settled = async (tool, args) => {
    const deadline = Date.now() + 15_000;
    for (;;) {
      try {
        return await call(tool, args);
      } catch (error) {
        if (!["admission_unsettled", "identity_wake_retryable"].includes(error.kind) ||
            Date.now() >= deadline) throw error;
        await delay(150);
      }
    }
  };
  const warm = await settled("meta_warm_agent", { identity: name });
  assert.equal(warm.identity, name);
  const loaded = await settled("meta_reload_agent", { member_id: name });
  assert.equal(loaded.session_id, warm.session_id);
  assert.equal((await settled("meta_retire_agent", { identity: name })).identity, name);
  const replacement = await settled("meta_respawn_agent", { identity: name });
  assert.equal(replacement.identity, name);
  const reset = await settled("meta_reset_agent", { identity: name });
  assert.notEqual(reset.session_id, replacement.session_id);
  for (const tool of ["meta_archive_agent", "meta_remove_agent"]) {
    const { spec_digest } = await call("meta_get_agent", { name });
    const receipt = await settled(tool, { name, request_id: tool + "-lighthouse", expected_spec_digest: spec_digest });
    assert.equal(receipt.outcome, "done");
  }
}

async function operations(call, fixture, tools) {
  // Use the advertised capabilities. Optional modules are present only
  // on the corresponding host. The SDK checks each result's outputSchema.
  for (const [tool, args] of Object.entries({
    meta_status: {}, meta_list_members: { limit: 1 }, meta_agent_status: { identity },
    meta_team_health: {}, meta_agent_inbox: { identity }, meta_list_teams: {},
    meta_list_alerts: {}, meta_list_questions: {}, meta_list_decisions: {},
    meta_list_attention: {}, meta_list_managed_agents: {}, meta_list_goals: {},
    meta_list_work: {}, meta_ready_work: {}, meta_events: {}, meta_access_status: {},
    meta_routes: {}, meta_deliveries: {}, meta_topology: { limit: 1 },
    meta_work_events: {}, meta_work_facts: {}, meta_list_orders: {}, meta_order_exchanges: {},
    meta_agent_tools: { profile: "lead" }, meta_routing_status: { identity }, meta_resolved_tools: { identity },
    meta_find_members: { label_key: "department", label_value: "services" },
  })) {
    if (tools.has(tool)) await call(tool, args);
  }
  for (const name of ["meta_agent_directory", "meta_create_agents", "meta_get_agent", "meta_update_agent",
    "meta_archive_agent", "meta_unarchive_agent", "meta_create_work", "meta_update_work", "meta_work_snapshot"]) {
    assert.ok(tools.has(name), name + " is discoverable");
  }
  const name = "scout";
  const directory = await call("meta_agent_directory");
  const lead = directory.profiles.find(row => row.profile === "lead");
  assert.deepEqual(lead.model_choices, ["gpt-5.4-mini"]);
  const [model] = lead.model_choices;
  const agents = [
    { name, model, profile: "lead", display_name: "Scout", peers: [identity], instructions: ["Report progress."] },
  ];
  await call("meta_plan_agent_change", { change: "create", request_id: "preview-scout", agents });
  await assert.rejects(() => call("meta_create_agents", {
    request_id: "bad-model", agents: [{ ...agents[0], model: "gpt-5.4" }],
  }), /Console error/);
  await call("meta_create_agents", { request_id: "create-scout", agents });
  const read = () => call("meta_get_agent", { name });
  const created = await read();
  assert.equal(created.display_name, "Scout");
  assert.equal(created.model_override, model);
  assert.equal(created.provenance.requester_kind, "human");
  assert.deepEqual(created.peers, [identity]);
  const set = {
    display_name: "Archive scout", presentation_group: "Release desk",
    context: { project: "Release" }, instructions: ["Report progress to the release desk."],
  };
  const change = { name, expected_spec_digest: created.spec_digest, set, only_if_loaded: true };
  const preview = await call("meta_plan_agent_change", { ...change, change: "update", request_id: "preview-edit" });
  assert.ok(["allow", "notify"].includes(preview.outcome));
  assert.equal((await read()).spec_digest, created.spec_digest);
  await call("meta_update_agent", { request_id: "edit-scout", ...change });
  const updated = await read();
  for (const [field, value] of Object.entries(set)) assert.deepEqual(updated[field], value);
  assert.notEqual(created.spec_digest, updated.spec_digest);
  await assert.rejects(() => call("meta_update_agent", { ...change, request_id: "stale-edit" }), /Console error/);
  await call("meta_update_agent", { request_id: "ungroup", name,
    expected_spec_digest: updated.spec_digest, set: { clear_presentation_group: true } });
  const ungrouped = await read();
  assert.ok(!ungrouped.presentation_group);
  assert.deepEqual(ungrouped.instructions, set.instructions);
  await call("meta_archive_agent", { request_id: "archive-scout", name, expected_spec_digest: ungrouped.spec_digest });
  await call("meta_unarchive_agent", { request_id: "restore-scout", name, expected_spec_digest: (await read()).spec_digest });
  await heldIdentityChange(call, tools);

  const first = (await call("meta_create_work", { title: "Check sources", labels: ["sdk"] })).item;
  const second = (await call("meta_create_work", { title: "Publish", labels: ["sdk"] })).item;
  await call("meta_update_work", { id: first.id, expected_revision: first.revision, priority: "high" });
  await call("meta_link_work", { from_id: first.id, to_id: second.id, kind: "blocks" });
  const snapshot = await call("meta_work_snapshot", { labels: ["sdk"], limit: 1 });
  assert.equal(snapshot.total_items, 2);
  assert.equal(snapshot.operational, true);
  assert.equal(snapshot.supports_disposition, true);
  assert.equal(snapshot.supports_wait_note, true);
  const next = await call("meta_work_snapshot", { labels: ["sdk"], limit: 1, cursor: snapshot.next_cursor });
  assert.notEqual(next.items[0].id, snapshot.items[0].id);
  // The graph keeps a blocker's identity out of a page that doesn't
  // include it. Read both endpoints together before diagnosing the wait.
  const alone = [snapshot.items[0], next.items[0]].find(item => item.id === second.id);
  assert.equal(alone.operational.ready, false);
  assert.ok(!alone.operational.waiting_on.some(reason => reason.item_id === first.id));
  const together = await call("meta_work_snapshot", { labels: ["sdk"], limit: 2 });
  const waiting = together.items.find(item => item.id === second.id);
  assert.ok(waiting.operational.waiting_on.some(reason =>
    reason.kind === "unresolved_blocker" && reason.item_id === first.id));
  const atRevision = item => ({ id: item.id, expected_revision: item.revision });
  const current = async item => (await call("meta_get_work", { id: item.id })).item;
  const claimed = (await call("meta_claim_work", atRevision(await current(first)))).item;
  assert.equal(claimed.status, "in_progress");
  await assert.rejects(() => call("meta_close_work", atRevision(first)), /Console error/);
  const completed = await call("meta_close_work", { ...atRevision(claimed), status: "completed" });
  assert.equal(completed.item.status, "completed");
  const note = { reason: "Release on hold", resume_when: "Build finishes" };
  const blocked = await call("meta_block_work", { ...atRevision(await current(second)), wait_note: note });
  assert.equal(blocked.item.status, "blocked");
  assert.deepEqual(blocked.item.wait_note, note);
  const value = { ...note, resume_when: "Tests pass" };
  const edited = await call("meta_update_work", { ...atRevision(blocked.item), wait_note: { op: "set", value } });
  assert.deepEqual((await current(second)).wait_note, value);
  const cleared = await call("meta_update_work", { ...atRevision(edited.item), wait_note: { op: "clear" } });
  assert.equal(cleared.item.status, "blocked");
  assert.equal(cleared.item.wait_note, undefined);
  await groupedChanges(call, atRevision, current);
  await goalsAndOrders(call, name);

  // Library mode has no Console schedule editor. The production gateway
  // tests exercise its CRUD and audit path. Discovery must respect that split.
  assert.ok(!tools.has("meta_create_schedule"));
  assert.ok(!tools.has("meta_list_schedules"));

  const pending = await fixture.control("approval", { identity, action: "Approve isolated SDK acceptance" });
  const { pending_id } = pending;
  assert.ok(pending_id);
  const visible = await call("meta_list_pending_approvals");
  assert.ok(visible.pending.some(item => item.pending_id === pending_id));
  // The token and connection stay the same as the issuing user's policy
  // changes. Neither an earlier tool listing nor earlier reads are grants.
  await fixture.control("access", { mode: "read-only" });
  await assert.rejects(() => call("meta_decide_approval", { pending_id, decision: "approve" }), /Console error/);
  assert.ok((await call("meta_list_pending_approvals")).pending.some(item => item.pending_id === pending_id));
  await fixture.control("access", { mode: "hide-origin" });
  const hidden = await call("meta_list_agents", { query: "domain:delivery" });
  assert.equal(hidden.total, 0);
  assert.deepEqual(hidden.identities, []);
  await fixture.control("access", { mode: "open" });
  assert.equal((await call("meta_list_agents", { query: "domain:delivery" })).total, 1);

  const escalated = await call("meta_decide_approval", { pending_id, decision: "escalate", reason: "Second review" });
  assert.ok(escalated.next_pending_id);
  const decided = await call("meta_decide_approval", {
    pending_id: escalated.next_pending_id, decision: "approve", reason: "Reviewed the fixture request",
  });
  assert.equal(decided.outcome, "allowed");
  assert.ok((await call("meta_approval_audit")).entries.length);
  await reviewPrompts(call, fixture);
}

// The digest identifies the subject actually reviewed. Even two prompts
// from the same agent in the same team cannot authorize one another.
async function groupedChanges(call, atRevision, current) {
  const create = async title => (await call("meta_create_work", { title, labels: ["group"] })).item;
  const retained = await create("Release checklist");
  const change = args => call("meta_dispose_work", args);
  for (const action of ["cancel", "consolidate", "supersede"]) {
    const sources = [await create(action + " A"), await create(action + " B")];
    const args = {
      action, key: "review-" + action, reason: "Reviewed both duplicates", items: sources.map(atRevision),
      ...(action === "cancel" ? {} : { retained: atRevision(retained) }),
    };
    const stale = args.items.map(pin => ({ ...pin }));
    stale[1].expected_revision++;
    await assert.rejects(() => change({ ...args, items: stale }), /Console error/);
    assert.equal((await current(sources[0])).revision, sources[0].revision);
    const receipt = await change(args);
    assert.deepEqual(await change(args), receipt);
    await assert.rejects(() => change({ ...args, reason: "Changed after commit" }), /Console error/);
    assert.equal(receipt.action, action);
    assert.equal(receipt.actor.kind, "principal");
    assert.deepEqual(receipt.retained, args.retained);
    assert.deepEqual(receipt.items.map(row => row.id), sources.map(row => row.id));
    for (const source of sources) {
      assert.equal((await current(source)).status, action === "consolidate" ? source.status : "cancelled");
    }
    assert.equal((await current(retained)).revision, retained.revision);
  }
  const history = await call("meta_work_snapshot", { labels: ["group"], include_terminal: true });
  assert.ok(history.items.some(item => item.operational.dispositions?.some(row => row.key === "review-cancel")));
}

async function reviewPrompts(call, fixture) {
  const ids = await fixture.control("review-prompts", {});
  const questions = async () => (await call("meta_list_questions")).question_sets;
  const alerts = async () => (await call("meta_list_alerts")).alerts;
  const question = (await questions()).find(item => item.pending_id === ids.question);
  const alert = (await alerts()).find(item => item.pending_id === ids.alert);
  assert.ok(question?.subject_digest && alert?.subject_digest);
  assert.notEqual(question.subject_digest, alert.subject_digest);
  const decide = args => call("meta_decide_approval", args);
  const answer = {
    pending_id: ids.question, decision: "approve", presented_digest: question.subject_digest,
    answers: [
      { question_id: "day", answer: { kind: "choice", choice_id: "mon" } },
      { question_id: "note", answer: { kind: "free_text", text: "After review" } },
    ],
  };
  const ack = { pending_id: ids.alert, decision: "approve", presented_digest: alert.subject_digest };
  await assert.rejects(() => decide({ ...answer, presented_digest: alert.subject_digest }), /Console error/);
  const invalid = structuredClone(answer);
  invalid.answers[0].answer.choice_id = "unlisted";
  await assert.rejects(() => decide(invalid), /Console error/);
  assert.equal((await decide(answer)).outcome, "answered");
  await assert.rejects(() => decide(answer), /Console error/);
  await assert.rejects(() => decide({ ...ack, decision: "reject" }), /Console error/);
  await assert.rejects(() => decide({ ...ack, presented_digest: question.subject_digest }), /Console error/);
  assert.equal((await decide(ack)).outcome, "acknowledged");
  await assert.rejects(() => decide(ack), /Console error/);
  assert.ok(!(await questions()).some(item => item.pending_id === ids.question));
  assert.ok(!(await alerts()).some(item => item.pending_id === ids.alert));
}

// A host-held identity change is a durable decision, separate from a
// runtime gate. A full-access credential still speaks for the requester.
async function heldIdentityChange(call, tools) {
  const request_id = "sdk-held";
  const name = "held-one";
  const held = await call("meta_create_agents", { request_id, agents: [{ name, profile: "lead" }] });
  assert.equal(held.outcome, "pending_decision");
  const { operation_id, decision_id } = held;
  assert.equal((await call("meta_agent_operation", { request_id })).decision_id, decision_id);
  const cards = async () => (await call("meta_list_decisions", { phase: "open", limit: 20 })).decisions;
  const card = (await cards()).find(row => row.decision_id === decision_id);
  assert.equal(card.kind, "identity.create");
  assert.equal(card.operation_id, operation_id);
  const { decision } = await call("meta_get_decision", { decision_id });
  const rendering = await call("meta_decision_rendering", { decision_id });
  assert.equal(rendering.subject_digest, decision.subject_digest);
  assert.ok(rendering.rendering);
  assert.ok(!tools.has("meta_decide_decision"));
  await assert.rejects(() => call("meta_decide_approval", {
    pending_id: decision_id, decision: "approve",
  }), /Console error/);
  assert.ok((await cards()).some(row => row.decision_id === decision_id));
  const gone = await call("meta_withdraw_agent_change", { operation_id });
  assert.equal(gone.decision_id, decision_id);
  assert.ok(!(await cards()).some(row => row.decision_id === decision_id));
  assert.ok(!(await call("meta_list_managed_agents")).agents.some(row => row.name === name));
}

async function goalsAndOrders(call, member) {
  const target = { kind: "identity", identity: member };
  const draft = await call("meta_create_goal", {
    title: "Verify the report", target: { kind: "identity", identity }, mode: "coordinate",
    completion_policy: { kind: "self_attest" },
  });
  const original = { binding_id: draft.attention.binding_id };
  const work = (await call("meta_goal_status", original)).item;
  const escalated = await call("meta_escalate_work_policy", {
    ...original, id: work.id, expected_revision: work.revision,
    completion_policy: { kind: "principal_confirmed" },
  });
  assert.equal(escalated.item.completion_policy.kind, "principal_confirmed");
  const source = await call("meta_goal_status", original);
  const goal = await call("meta_reassign_goal", {
    ...original, expected_revision: source.attention.machine_state.revision, target,
  });
  assert.equal(goal.previous.binding_id, original.binding_id);
  const { binding_id } = goal.attention;
  assert.notEqual(binding_id, original.binding_id);
  assert.equal((await call("meta_goal_status", { binding_id })).item.id, work.id);
  const binding = ({ attention }) => ({ binding_id, expected_revision: attention.machine_state.revision });
  const paused = await call("meta_pause_goal", binding(goal));
  assert.equal(paused.attention.status.state, "paused");
  const resumed = await call("meta_resume_goal", binding(paused));
  assert.equal(resumed.attention.status.state, "active");
  const { item } = await call("meta_goal_status", { binding_id });
  const edit = { id: item.id, expected_revision: item.revision };
  await assert.rejects(() => call("meta_add_work_evidence", {
    ...edit, evidence: { kind: "principal_confirmation", id: "forged" },
  }), /Console error/);
  await assert.rejects(() => call("meta_update_work", {
    ...edit, completion_policy: { kind: "self_attest" },
  }), /Console error/);
  const close = { binding_id, status: "completed", expected_revision: item.revision };
  await assert.rejects(() => call("meta_request_goal_close", close), /Console error/);
  const confirmed = await call("meta_confirm_goal", { binding_id, expected_revision: item.revision });
  assert.ok(confirmed.item.revision > item.revision);
  const closed = await call("meta_request_goal_close", { ...close, expected_revision: confirmed.item.revision });
  assert.equal(closed.item.status, "completed");
  assert.equal(closed.attention.status.state, "stopped");

  const offer = {
    kind: "assign", acceptor: { kind: "member", member },
    subject: { proposed: { title: "Verify citations" } }, operation_key: "sdk-offer",
  };
  const { receipt } = await call("meta_offer_order", offer);
  assert.equal(receipt.state, "offered");
  const replay = await call("meta_offer_order", offer);
  assert.equal(replay.outcome, "replayed");
  assert.equal(replay.receipt.order_id, receipt.order_id);
  const order = await call("meta_get_order", { order_id: receipt.order_id });
  const pending = await call("meta_pending_orders", { role: "offerer" });
  assert.ok(pending.orders.some(row => row.id === order.id));
  const withdrawn = await call("meta_withdraw_order", {
    order_id: order.id, expected_version: order.version, operation_key: "sdk-withdraw",
  });
  assert.equal(withdrawn.receipt.state, "withdrawn");
}

// Opt in to a full gateway load test, including persistence, tool schema
// validation and visibility on each page. Never run this with live models.
async function largeGraph(call, report) {
  const labels = ["load-test"];
  const size = 2001;
  for (let i = 0; i < size; i++) {
    await call("meta_create_work", { title: "Work " + i, labels });
  }
  const ids = new Set();
  let cursor;
  let pages = 0;
  do {
    const page = await call("meta_work_snapshot", { labels, limit: 100, ...(cursor ? { cursor } : {}) });
    assert.equal(page.total_items, size);
    assert.ok(++pages <= size && page.items.length && page.items.length <= 100);
    for (const item of page.items) {
      assert.ok(item.id && !ids.has(item.id));
      ids.add(item.id);
    }
    cursor = page.next_cursor;
  } while (cursor);
  assert.equal(ids.size, size);
  report("Read " + size + " unique work items across " + pages + " pages");
}

async function connect(cleanup, endpoint, credential) {
  const client = new Client({ name: "MeerkatAcceptance", version: "1.0.0" });
  const transport = new StreamableHTTPClientTransport(new URL(endpoint), {
    requestInit: { headers: { Authorization: "Bearer " + credential }, redirect: "error" },
  });
  cleanup.push(() => client.close());
  await client.connect(transport);
  return client;
}

async function runGateway(report = console.log) {
  const stateDir = await fs.mkdtemp(path.join(os.tmpdir(), "meerkat-console-mcp-"));
  const cleanup = [() => fs.rm(stateDir, { recursive: true, force: true })];
  try {
    await exerciseGateway(stateDir, cleanup, report);
  } finally {
    const failures = [];
    for (const close of cleanup.reverse()) {
      try { await close(); } catch (error) { failures.push(error); }
    }
    if (failures.length) throw new AggregateError(failures, "MCP fixture cleanup");
  }
}

async function exerciseGateway(stateDir, cleanup, report) {
  const options = { mode: "identity", identityPolicy: true, identityToolChoices: live ? false : "team", person: true,
    consoleMcp: true, liveModel: live, stateDir };
  let fixture = await startFixture(options);
  cleanup.push(() => fixture?.close());
  const browser = await chromium.launch({ headless: true, executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
  cleanup.push(() => browser.close());
  const page = await browser.newPage({ permissions: ["clipboard-read", "clipboard-write"] });
  page.setDefaultTimeout(15000);
  const { endpoint, credential } = await issueFromConsole(page, fixture.baseUrl);
  assert.equal(new URL(endpoint).pathname, "/ops/console/mcp");
  const noToken = await fetch(endpoint, { method: "POST" });
  assert.equal(noToken.status, 401, "the proxy must never add a login to MCP");
  assert.equal(noToken.headers.get("www-authenticate"), "Bearer");
  await noToken.body?.cancel();
  const client = await connect(cleanup, endpoint, credential);
  const tools = await discover(client, fixture);
  report("SDK discovered " + tools.size + " tools");
  const call = async (name, args = {}) => {
    const reply = await client.callTool({ name, arguments: args });
    if (reply.isError) {
      const error = reply.structuredContent?.error;
      throw Object.assign(new Error(name + " returned Console error " + error?.code), { kind: error?.data?.kind });
    }
    return reply.structuredContent.result;
  };
  const who = await call("meta_whoami");
  assert.ok(who.token_permissions.includes("messages_send"));
  const roster = await call("meta_list_agents", { query: "router", limit: 1 });
  assert.equal(roster.identities[0].identity, identity);
  await converse(call);
  if (!live) {
    await manageConversation(call, fixture);
    await operations(call, fixture, tools);
    await lifecycle(call);
    await imageRoundTrip(call, page);
    if (require.main === module && process.env.META_MCP_SCALE === "1") await largeGraph(call, report);
  }

  await page.getByRole("button", { name: "Refresh tokens" }).click();
  await page.getByText("SDK test", { exact: true }).click();
  await page.getByRole("button", { name: "Revoke", exact: true }).click();
  await page.getByRole("button", { name: "Revoke token", exact: true }).click();
  await page.getByText("Token revoked.").waitFor();
  await assert.rejects(() => call("meta_whoami"), /401|unauthorized/i);
  assert.ok(!fixture.logs().includes(credential));
  assert.ok(!JSON.stringify(fixture.observations).includes(credential));
  if (live) return;

  const observer = await issueFromConsole(page, fixture.baseUrl, true);
  await page.close();
  await fixture.close();
  fixture = undefined;
  fixture = await startFixture({ ...options, allowExtraMembers: true });
  const restarted = fixture.baseUrl + "/console/mcp";
  await assert.rejects(() => connect(cleanup, restarted, credential), /401|unauthorized/i);
  const reader = await connect(cleanup, restarted, observer.credential);
  const me = await reader.callTool({ name: "meta_whoami", arguments: {} });
  assert.ok(me.structuredContent.result.token_permissions.includes("agents_read"));
  const work = (await reader.callTool({ name: "meta_work_snapshot", arguments: { limit: 1 } })).structuredContent.result;
  assert.equal(work.supports_wait_note, false);
  assert.equal(work.supports_disposition, false);
  for (const name of ["meta_send_message", "meta_decide_approval", "meta_dispose_work"]) {
    await assert.rejects(() => reader.callTool({ name, arguments: {} }), /Outside token permissions/);
  }
  assert.ok(!fixture.logs().includes(observer.credential));
  assert.ok(!JSON.stringify(fixture.observations).includes(observer.credential));
}

module.exports = { runGateway };
if (require.main === module) {
  test("issue in Console, operate the colony over Streamable HTTP and revoke mid-connection",
    t => runGateway(message => t.diagnostic(message)));
}
