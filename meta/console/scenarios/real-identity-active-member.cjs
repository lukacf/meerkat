"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const { eventually } = require("../acceptance-runtime.cjs");

// Subscribe before releasing the model. Submit the next message directly
// from the completion event, without first asking whether release settled.
async function atCompletion(fixture, start, release, send) {
  const response = await fetch(`${fixture.baseUrl}/console/timeline/stream?identity=${start.identity}`, {
    signal: AbortSignal.timeout(60_000),
  });
  assert.equal(response.status, 200);
  let buffer = "";
  for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
    buffer += chunk;
    let end;
    while ((end = buffer.indexOf("\n\n")) >= 0) {
      const block = buffer.slice(0, end);
      buffer = buffer.slice(end + 2);
      const data = block.split("\n").filter(line => line.startsWith("data:")).map(line => line.slice(5)).join("\n");
      if (!data) continue;
      const event = JSON.parse(data);
      if (event.type === "snapshot_complete") await release();
      const frame = event.frame;
      if (frame?.kind === "interaction_complete" && frame.payload?.source_event_type === "run_completed"
        && frame.interaction_id === start.interaction_id && frame.run_id === start.run_id
        && frame.session_id === start.session_id) return send();
    }
  }
  throw new Error("timeline ended before the edited run completed");
}

// The fixture is an isolated gateway using a recording model. Its barrier
// holds the second request of the run, after a real WorkGraph write. The
// browser edits the member with the ordinary human identity policy.
async function activeMemberStory({ page, fixture, agent, openAgent, outcome, call, archivedRow, sent, evidence }, timing = "idle") {
  const name = "reviewer";
  const original = "Check the source document.";
  const revised = "Check the source document and its references.";
  const model = "gpt-5.4-mini";
  const id = "active-review";
  const toolCall = `fixture-${id}-create-event-item`;
  const first = `[fixture:${id}] Create a WorkGraph item for this review.`;
  const answer = "The review item is open.";
  const queuedMessage = "Check the page count before proceeding.";
  const followUp = "Continue reviewing the same document.";
  const read = async (method, params) => {
    const body = await call(method, params);
    assert(!body.error && body.result, `${method}: ${JSON.stringify(body.error)}`);
    return body.result;
  };
  const get = () => read("meta/identity/get", { name });
  const local = async route => {
    const response = await fetch(fixture.backendUrl + "/__fixture/" + route);
    assert.equal(response.status, 200, route);
    return response.json();
  };
  const envelope = (content, key) => ({
    identity: name, content, origin: "console:active-member", origin_kind: "operator",
    idempotency_key: key, handling_mode: "queue",
  });
  const send = (content, key) => read("meta/console/send", envelope(content, key));
  const waitForRelease = () => eventually(async () => (await get()).readiness === "dormant", "idle release of the edited member", 60_000);
  const immediateSend = () => send(followUp, "continue-review");
  const frames = async () => {
    const response = await fetch(`${fixture.baseUrl}/console/timeline?identity=${name}&mode=recent&limit=500`);
    assert.equal(response.status, 200);
    return (await response.json()).frames;
  };
  const event = async (turn, kind) => {
    assert(turn.interaction_id && turn.input_frame_id);
    const found = await eventually(async () => (await frames()).find(frame =>
      frame.source?.kind === "console_event" && frame.identity === name
      && frame.interaction_id === turn.interaction_id
      && [kind, "interaction_failed"].includes(frame.kind)), `${kind} of ${turn.interaction_id}`, 60_000);
    assert.equal(found.kind, kind, `${turn.interaction_id} in ${turn.session_id}: ${JSON.stringify(found.payload)}`);
    return found;
  };
  const completed = async turn => {
    const end = await event(turn, "interaction_complete");
    assert.equal(end.payload.source_event_type, "run_completed");
    return end;
  };
  const toolResults = messages => messages.flatMap(message => message.results ?? [])
    .filter(result => result.tool_use_id === toolCall);
  const hasDate = request => request.tools.some(tool => tool.name === "datetime");
  const charterCount = request => request.messages.filter(message =>
    message.role === "system" && message.content.includes(revised)).length;
  const dispatched = async content => {
    const matches = (await local("requests")).filter(request =>
      request.messages.some(message => message.role === "user" && JSON.stringify(message.content).includes(content)));
    assert.equal(matches.length, 1, `one model request for ${content}`);
    return matches[0];
  };
  const sibling = await read("meta/identity/get", { name: "router:main" });

  await page.getByTestId("roster-new-agent").click();
  const form = page.getByTestId("identity-new-agent");
  await form.getByTestId("identity-profile:lead").check();
  await form.getByTestId("identity-field:name").fill(name);
  await form.getByTestId("identity-field:instructions:0").fill(original);
  await form.getByTestId("identity-submit").click();
  await outcome(name + " is created");
  await agent(name).waitFor();
  await page.getByTestId("identity-cancel").click();
  const created = await get();
  assert.equal(created.model, "gpt-5.5");
  assert.deepEqual(created.instructions, [original]);

  await fixture.control("model", { source: "Review continued.", scenario: { kind: "workgraph_events", run_id: id } });
  await fixture.control("model-barrier", {
    action: "arm", plan: { id, match_text: first, after_tool_result: toolCall, source: answer },
  });
  const turn = await send(first, "open-review");
  const barrier = action => fixture.control("model-barrier", { action, id });
  let start, item, changed, queued, immediate;
  let released = false;
  const release = async () => {
    await barrier("release");
    released = true;
  };
  try {
    await eventually(async () => (await barrier("status")).waiting_requests === 1, "model receives the WorkGraph result");
    start = await event(turn, "run_started");
    assert(start.run_id && start.session_id);
    const held = (await local("requests")).find(request => toolResults(request.messages).length);
    assert.equal(held.model, created.model);
    assert.equal(hasDate(held), false);
    assert.equal(charterCount(held), 0);
    assert(held.messages.some(message => message.role === "system" && message.content.includes(original)));
    const [result] = toolResults(held.messages);
    assert.equal(result.is_error, false);
    const text = typeof result.content === "string" ? result.content : result.content.map(block => block.text).join("");
    const { receipt } = JSON.parse(text);
    assert.equal(receipt.changed.kind, "created");
    assert(receipt.id);
    item = (await read("meta/workgraph/get", { id: receipt.id })).item;
    assert.equal(item.status, "open");
    assert.equal(item.revision, receipt.revision);

    if (timing === "queued") {
      queued = await send(queuedMessage, "queued-before-edit");
      assert(queued.input_frame_id && queued.interaction_id !== turn.interaction_id);
      await eventually(async () => (await frames()).some(frame =>
        frame.id === queued.input_frame_id && frame.status === "delivered"), "second message admitted before edit");
      assert.equal((await barrier("status")).waiting_requests, 1);
      assert(!(await local("requests")).some(request => JSON.stringify(request.messages).includes(queuedMessage)));
    }

    await openAgent(name);
    await page.getByTestId(`roster-action:${name}:edit`).click();
    const edit = page.getByTestId(`identity-edit:${name}`);
    await edit.getByTestId("identity-field:instructions:0").fill(revised);
    await edit.getByTestId("identity-field:model").selectOption(model);
    // The model cannot release its session until this edit is submitted.
    // The editor must still receive the stored choices promptly, without
    // suggesting that this blocked session reported a live catalog.
    const [reply] = await Promise.all([
      page.waitForResponse(response => {
        const request = response.request();
        if (request.method() !== "POST" || !response.url().endsWith("/console/rpc")) return false;
        const rpc = request.postDataJSON();
        return rpc.method === "meta/identity/tools" && rpc.params.name === name;
      }, { timeout: 2_000 }),
      edit.getByTestId("identity-tools-open").click(),
    ]);
    const busy = (await reply.json()).result;
    assert.equal(busy.spec_digest, created.spec_digest);
    assert.equal(busy.session_id, undefined);
    const entries = busy.units.flatMap(unit => unit.entries ?? []);
    assert(entries.some(entry => entry.name === "datetime" && entry.add.allowed));
    assert(entries.every(entry => !Object.hasOwn(entry, "active") && !Object.hasOwn(entry, "usable")));
    await edit.getByTestId("identity-tools-find").click();
    const search = page.getByRole("dialog", { name: "Find a tool" });
    await search.getByRole("combobox").fill("datetime");
    await search.getByRole("option").click();
    await edit.getByTestId("identity-tool-entry-control:datetime").click();
    await edit.getByTestId("identity-tool-entry-unsaved:datetime").waitFor();
    await edit.getByTestId("identity-review").click();
    for (const field of ["model", "instructions", "tools"]) {
      await edit.getByTestId(`identity-review-${field}`).waitFor();
    }
    const updates = () => sent(fixture, "meta/identity/update");
    assert.deepEqual(updates(), [], "review does not commit the edit");
    await edit.getByTestId("identity-submit").click();
    await outcome(/is updated$/);
    assert.equal(updates().length, 1);
    assert.equal(updates()[0].expected_spec_digest, created.spec_digest);
    changed = await get();
    assert.notEqual(changed.spec_digest, created.spec_digest);
    assert.deepEqual(changed.instructions, [revised]);
    assert.equal(changed.model_override, model);
    assert.deepEqual(changed.tool_overrides, { tools: ["datetime"] });
    const pending = changed.instruction_status;
    assert.equal(pending.spec_digest, changed.spec_digest);
    assert.equal(pending.state, "pending");
    assert(pending.revision);
    assert.equal((await barrier("status")).waiting_requests, 1, "the edit must not cancel the pending model request");
    await page.getByTestId("identity-cancel").click();
    if (timing === "immediate") immediate = await atCompletion(fixture, start, release, immediateSend);
  } finally {
    if (!released) await release();
  }

  const end = await completed(turn);
  assert.equal(end.session_id, start.session_id);
  assert.equal(end.run_id, start.run_id);
  if (queued) {
    const drained = await completed(queued);
    assert.equal(drained.session_id, start.session_id);
    assert(drained.run_id && drained.run_id !== start.run_id);
    const accepted = await dispatched(queuedMessage);
    assert.equal(accepted.model, created.model, "already admitted work uses the original registration");
    assert.equal(hasDate(accepted), false);
    // The session records the charter independently of executor release.
    assert(charterCount(accepted) <= 1);
  }
  const grants = () => read("meta/identity/tools", { name });
  const datetime = tools => tools.units.find(unit => unit.id === "builtins").entries.find(entry => entry.name === "datetime");
  if (timing !== "immediate") {
    await waitForRelease();
    await eventually(async () => (await get()).instruction_status.recorded_revision === changed.instruction_status.revision,
      "the session records the revised charter");
    const dormant = await grants();
    assert.equal(dormant.session_id, undefined);
    assert.equal(datetime(dormant).active, undefined);
    assert.equal(datetime(dormant).usable, undefined);
  }
  const continuation = timing === "immediate" ? immediate : await send(followUp, "continue-review");
  const next = await completed(continuation);
  assert.equal(next.session_id, start.session_id);
  assert(next.run_id && next.run_id !== start.run_id);
  if (timing === "immediate") {
    const replay = await send(followUp, "continue-review");
    assert.equal(replay.input_frame_id, immediate.input_frame_id);
    assert.equal(replay.interaction_id, immediate.interaction_id);
    // A committed session_history row may coexist with its live send.
    const matching = (await frames()).filter(frame => frame.interaction_id === immediate.interaction_id);
    assert.equal(matching.filter(frame => frame.kind === "user_input" && frame.source.kind === "send").length, 1);
    assert.equal(matching.filter(frame => frame.kind === "interaction_complete").length, 1);
    assert.equal(matching.filter(frame => frame.kind === "interaction_failed").length, 0);
  }
  const effective = await dispatched(followUp);
  assert.equal(effective.model, model);
  assert(hasDate(effective), "the model is actually offered datetime");
  assert.equal(charterCount(effective), 1);
  assert.equal(toolResults(effective.messages).length, 1, "the tool result is retained once on the new request");
  const live = await read("meta/identity/resolved_tools", { identity: name });
  assert.equal(live.tools_source, "live");
  assert(live.tools.includes("datetime"));
  const current = await grants();
  assert.equal(current.session_id, start.session_id);
  assert.deepEqual(datetime(current).active, { state: "on", source: "live" });
  assert.equal(datetime(current).usable.state, "yes");
  const history = await local("session-history?session_id=" + encodeURIComponent(start.session_id));
  assert.equal(history.session_id, start.session_id);
  const replies = history.messages.filter(message => message.role === "block_assistant" && message.identity?.run_id === start.run_id);
  assert.equal(replies.filter(message => JSON.stringify(message.blocks).includes(answer)).length, 1);
  assert.deepEqual((await read("meta/workgraph/get", { id: item.id })).item, item);
  assert.equal((await read("meta/identity/get", { name: "router:main" })).spec_digest, sibling.spec_digest);

  if (timing !== "idle") return;
  const resumedRun = await event(continuation, "run_started");
  assert.equal(resumedRun.run_id, next.run_id);
  const { identity } = await read("meta/console/inspect_identity", { identity: name });
  assert.equal(identity.session_id, next.session_id);
  assert(identity.runtime_member_id);
  const status = () => read("meta/member_status", { member_id: identity.runtime_member_id });
  const idle = progress => progress?.run_state === "idle" && progress.in_flight_work === 0;
  const settled = (row, progress) => row?.session_id === next.session_id
    && row.last_activity_ms >= next.timestamp_ms && idle(row.progress)
    && row.progress.last_progress_at_ms === progress.last_progress_at_ms;

  // A status read can start before the turn and observe its completion.
  // Its progress stamp need not follow run_started. The first read may join
  // that observation. Compare the roster with a fresh read of the same member.
  await status();
  const progress = await eventually(async () => {
    const member = await status();
    assert.equal(member.current_session_id, next.session_id);
    assert(idle(member.progress) && Number.isFinite(member.progress.last_progress_at_ms),
      "the member has not reported idle progress");
    const response = await fetch(`${fixture.baseUrl}/console/experience?mobs=*`);
    assert.equal(response.status, 200);
    const row = (await response.json()).agent_sidebar.live_snapshot.agents.find(row => row.identity === name);
    assert(settled(row, member.progress),
      `roster activity ${row?.last_activity_ms} vs completion ${next.timestamp_ms}, `
      + `roster progress ${JSON.stringify(row?.progress)} vs member ${JSON.stringify(member.progress)}`);
    return member.progress;
  }, "the reviewer is idle after the follow-up turn");
  await openAgent(name);
  await page.getByTestId(`roster-detail:${name}`).getByRole("button", { name: "Details", exact: true }).click();
  const panel = page.getByTestId(`inspect-panel:${name}`);
  // Refresh both Console sources against the settled turn before checking.
  const [experience] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname === "/console/experience"),
    panel.getByTestId(`inspect-refresh:${name}`).click(),
  ]);
  assert.equal(experience.status(), 200);
  const roster = (await experience.json()).agent_sidebar.live_snapshot.agents;
  const reviewer = roster.find(row => row.identity === name);
  assert.equal(reviewer?.session_id, start.session_id);
  assert(settled(reviewer, progress), "the roster has observed the completed turn and its idle progress");
  await panel.locator(`[data-testid="inspect-refresh:${name}"]:enabled`).waitFor();
  await panel.getByTestId(`inspect-check:${name}`).click();
  // Require all three settings in the same observation.
  const inUse = ["model", "charter", "tools"]
    .map(field => `:has([data-testid="inspect-${field}:${name}"][data-state="in-use"])`).join("");
  await panel.locator(`[data-testid="inspect-model-tools:${name}"]${inUse}`).waitFor();
  await fs.mkdir(evidence, { recursive: true });
  await page.screenshot({ path: path.join(evidence, "real-identity-active-member.png"), fullPage: true });
  await page.locator('[data-testid^="pane:"]').filter({ has: panel }).locator('[data-testid^="pane-close:"]').click();

  const confirm = async (change, message) => {
    if (change === "unarchive") {
      await archivedRow(name);
      await page.getByTestId(`roster-archived-action:${name}:unarchive`).click();
    } else {
      await openAgent(name);
      await page.getByTestId(`roster-action:${name}:${change}`).click();
    }
    const dialog = page.getByTestId(`identity-confirm:${name}:${change}`);
    await dialog.getByTestId("identity-confirm-yes").click();
    await outcome(message);
    await agent(name).waitFor({ state: change === "unarchive" ? "visible" : "detached" });
    await page.getByTestId("identity-confirm-cancel").click();
  };
  await confirm("archive", /is stopping$|is archived$/);
  await confirm("unarchive", /is back$/);
  const restored = await get();
  assert.equal(restored.archived, false);
  assert.equal(restored.spec_digest, changed.spec_digest);
  const resumed = await completed(await send("Resume the review after restoration.", "resume-review"));
  assert.equal(resumed.session_id, start.session_id);
  assert.deepEqual((await read("meta/workgraph/get", { id: item.id })).item, item);
  await confirm("remove", /is stopping$|is removed$/);
  await eventually(async () => !(await read("meta/identity/list", { include_archived: true })).agents
    .some(row => row.name === name), "the test member has been removed");
}

const immediateMemberStory = context => activeMemberStory(context, "immediate");
const queuedMemberStory = context => activeMemberStory(context, "queued");
module.exports = { activeMemberStory, immediateMemberStory, queuedMemberStory };
