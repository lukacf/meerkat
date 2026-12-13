const assert = require("node:assert/strict");
const { largeColonyAgents } = require("./large-colony-fixture.cjs");

async function runLargeInboxProof({ withWorkbench, rpcMethodsFromRequests }) {
  const now = Date.now();
  const agents = largeColonyAgents(now);
  const card = (agent, index) => {
    const id = index.toString(16).padStart(64, "0");
    return {
      pending_id: "decision:" + id, origin: { identity: agent.identity }, subject_digest: "sha256:" + id,
      created_at_ms: now - index * 1000, deadline_at_ms: now + 3_600_000,
    };
  };
  const sets = agents.map((agent, i) => ({
    ...card(agent, i), title: "Release plan " + (i + 1),
    questions: [{
      id: "q", prompt: "Who should review the release?", allow_free_text: true,
      choices: [{ id: "eu", label: "Europe" }, { id: "am", label: "Americas" }],
    }],
  }));
  const heldDecisions = agents.map((agent, i) => ({
    decision_id: "manifest-" + (i + 1), kind: "route.release", phase: "open", deadline_at_ms: now + 60_000 + i * 5000,
    ...(i === 0 ? {} : {
      requester: agent.identity, approver_id: "team:reviewers", subject_digest: "sha256:" + i.toString(16).padStart(64, "0"),
    }),
  }));
  await withWorkbench({ width: 1520, height: 940 }, {
    sidebarAgents: agents, questionSets: sets, heldDecisions,
    holdTimelineStream: true,
    privateReplies: agents.slice(0, 100).map((agent, i) => ({
      id: "reply-" + (i + 1), kind: "private_reply", text: "Delivery update " + (i + 1),
      created_at_ms: now - i * 1000, origin: { identity: agent.identity, interaction_id: "delivery-" + i, input_frame_id: "input-" + i },
    })),
    timelineFramesByIdentity: {
      "operator-100": [{
        id: "batch", cursor: "console:1", kind: "user_input", timestamp_ms: now - 900_000,
        identity: "operator-100", interaction_id: "shipments", payload: { content: "Check shipments" },
      }],
    },
    alerts: agents.map((agent, i) => ({ ...card(agent, i + agents.length), text: "Check shipment " + (i + 1) })),
    pendingApprovals: agents.filter((_, i) => i % 3 === 0).map((agent, i) => ({
      pending_id: "review-" + i, action_id: "approve-transfer-preview", action: "Approve transfer preview",
      actor_id: agent.identity, risk_tier: "r3", created_at_ms: now - i * 5000,
      origin: { identity: "operator-100", interaction_id: "shipments" }, rationale: "Check shipment " + i,
      deadline_at_ms: now + 300_000 + i * 1000,
    })),
  }, async (page, server) => {
    const id = key => page.getByTestId(key);
    // A coordinator can receive a whole batch in a single turn. Find
    // the last item and return from review without deciding anything.
    await id("sidebar-search").fill("operator-100");
    await id("sidebar-agent:operator-100").click();
    const batch = page.locator(".conv__body .cc-approval-batch");
    await batch.waitFor();
    assert.equal(await batch.locator(".cc-approval-row").count(), 5);
    await page.setViewportSize({ width: 390, height: 812 });
    await batch.getByLabel("Search approval requests").fill("shipment 173");
    const shipment = batch.getByTestId("chat-request:review-173");
    await shipment.press("Enter");
    await page.waitForFunction(() => {
      const title = document.querySelector(".cc-approval-batch .cc-approval__title");
      const r = title?.getBoundingClientRect();
      return r && title.contains(document.elementFromPoint(r.left + r.width / 2, r.top + 6));
    });
    await page.keyboard.press("Escape");
    assert.ok(await shipment.evaluate(el => el === document.activeElement));
    await page.setViewportSize({ width: 1520, height: 940 });
    await id("nav:gating").click();
    const jump = async key => await id("gating-section").isVisible()
      ? id("gating-section").selectOption(key) : id("gating-jump:" + key).press("Enter");
    await jump("questions");
    await id("question-set-search").waitFor();
    assert.equal(await id("question-set-list").locator("article").count(), 4);
    assert.equal(await id("alert-list").locator("article").count(), 6);
    assert.equal(await page.locator("[data-approval-id]").count(), 12);
    await page.keyboard.press("/");
    assert.ok(await id("question-set-search").evaluate(el => el === document.activeElement));
    await id("question-set-search").fill("release 520");
    const last = id("question-set:" + sets.at(-1).pending_id);
    await last.getByRole("radio", { name: "Write my own reply" }).click();
    await last.getByRole("textbox").fill("Check with Operations");
    // The Pending view mixes five independent feeds. Keep an answer open
    // and one read pending through several keyboard activations.
    const reads = [];
    let release, holding = false;
    const slow = new Promise(resolve => { release = resolve; });
    const observe = async route => {
      const { method } = route.request().postDataJSON();
      reads.push(method);
      if (method === "meta/gating/questions") {
        holding = true;
        await slow;
      }
      await route.continue();
    };
    const refresh = id("gating-refresh");
    await page.route("**/console/rpc", observe);
    try {
      const requested = page.waitForRequest(request => request.url().endsWith("/console/rpc") && request.postDataJSON()?.method === "meta/gating/questions", { timeout: 5000 });
      await refresh.press("Enter");
      await requested;
      await refresh.press("Space");
      await refresh.press("Enter");
      assert.ok(holding, "Pending refresh includes the open questions");
      assert.equal(await refresh.getAttribute("aria-busy"), "true");
      assert.ok(await refresh.evaluate(el => el === document.activeElement));
    } finally {
      release();
    }
    await page.waitForFunction(() => !document.querySelector('[data-testid="gating-refresh"]')?.hasAttribute("aria-busy"));
    await page.unroute("**/console/rpc", observe);
    for (const method of ["meta/gating/pending", "meta/gating/questions", "meta/gating/alerts", "meta/console/attention", "meta/decisions/list"]) {
      assert.ok(reads.includes(method), method);
    }
    assert.equal(reads.filter(method => method === "meta/decisions/list").length, 1);
    assert.equal(await last.getByRole("textbox").inputValue(), "Check with Operations");
    await id("question-set-search").fill("");
    await page.setViewportSize({ width: 320, height: 550 });
    for (const [section, search] of [["alerts", "alert-search"], ["requests", "gating-search"], ["questions", "question-set-search"]]) {
      await jump(section);
      await page.keyboard.press("Tab");
      assert.ok(await id(search).evaluate(input => {
        const r = input.getBoundingClientRect();
        return input === document.activeElement && document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) === input;
      }), search);
    }
    await page.getByLabel("Select range of question sets").selectOption("129");
    assert.equal(await last.getByRole("textbox").inputValue(), "Check with Operations");
    // Only the four whole decisions on the first page need rendering.
    // The first one is status-only. A search can span loaded pages.
    await jump("decisions");
    const detailReads = () => rpcMethodsFromRequests(server.requests).filter(method => method === "meta/decisions/rendering").length;
    await id("decision-card:manifest-5").getByTestId("decision-card-rendering").waitFor();
    assert.equal(detailReads(), 4);
    await page.keyboard.press("/");
    assert.ok(await id("decision-search").evaluate(input => input === document.activeElement));
    await id("decision-search").fill("operator-520");
    for (let i = 0; i < 5; i++) {
      const more = id("decision-card-load-more");
      await more.filter({ hasText: "Load more decisions" }).click();
    }
    const decision = id("decision-card:manifest-520");
    await decision.getByText("Dispatch manifest-520").waitFor();
    assert.equal(detailReads(), 5);
    // Another worker's tools refresh this list. Follow the cursor beyond
    // the gateway's 500-row cap and update metadata in place without
    // re-fetching identical text or interrupting the person searching.
    await id("decision-search").focus();
    heldDecisions.at(-1).presentations = [{ channel_ref: "Release desk", message_ref: "ticket", at_ms: now }];
    assert.ok(server.emitTimelineStreamFrames([{
      frame_version: 1, identity: "operator-15", session_id: "operator-15", id: "batch-check",
      run_id: "batch-check", interaction_id: "batch-check", kind: "tool_call_requested", timestamp_ms: Date.now(),
      payload: { tool_name: "check_release", call_id: "batch-tool", arguments: {} },
    }]));
    await decision.getByText(/Release desk/).waitFor();
    assert.ok(await decision.getByText("Dispatch manifest-520").isVisible());
    assert.ok(await id("decision-search").evaluate(input => input === document.activeElement));
    assert.equal(detailReads(), 5);
    // Refresh the loaded search window, even beyond the server's 500
    // row limit, and check that metadata came from the new list.
    heldDecisions.at(-1).presentations = [{ channel_ref: "Dispatch office", message_ref: "ticket", at_ms: now }];
    await refresh.press("Enter");
    await decision.getByText(/Dispatch office/).waitFor();
    assert.equal(await id("decision-search").inputValue(), "operator-520");
    assert.ok(await decision.getByText("Dispatch manifest-520").isVisible());
    assert.equal(detailReads(), 5);
    await jump("replies");
    await page.getByLabel("Select range of private replies").selectOption("19");
    await id("console-attention-dismiss:reply-100").press("Enter");
    await page.waitForFunction(() => document.activeElement?.dataset.testid === "console-attention:reply-99");
    assert.ok(await id("console-attention:reply-99").locator(".cc-approval__title").evaluate(el => {
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
    }));
    assert.equal(rpcMethodsFromRequests(server.requests).filter(method => method === "meta/console/attention/dismiss").length, 1);
    // Reviewing the earliest deadline from far down the page must not
    // leave the title and risk behind a pinned search bar.
    await page.setViewportSize({ width: 1520, height: 940 });
    await id("signal-review:review-0").click();
    await page.waitForFunction(() => document.activeElement?.dataset.approvalId === "review-0");
    assert.ok(await id("gating-pending:review-0").locator(".cc-approval__title").evaluate(el => {
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
    }));
    assert.equal(rpcMethodsFromRequests(server.requests).includes("meta/gating/decide"), false);
  });
}

module.exports = { scenarios: [
  { id: "large-inbox", family: "console", backend: "mock", run: runLargeInboxProof },
] };
