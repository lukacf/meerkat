const assert = require("node:assert/strict");

async function runAlertPlacementProof({ withWorkbench, openSidebarAgentChat, rpcMethodsFromRequests }) {
  const identity = "identity:luka";
  const pendingId = "decision:" + "a".repeat(64);
  const text = "The release needs a scope decider.\nThe other items can proceed.";
  const frame = (i, kind, payload, time, turn = "release") => ({
    id: "step-" + i, cursor: "console:" + i, kind, payload, timestamp_ms: time,
    identity, interaction_id: turn, session_id: "roadmap", run_id: turn,
  });
  const now = Date.now();
  const options = {
    alerts: [{ pending_id: pendingId, origin: { identity }, text, subject_digest: "sha256:" + "b".repeat(64), created_at_ms: now - 5_000 }],
    holdTimelineStream: true,
    timelineFramesByIdentity: { [identity]: [
      frame(1, "user_input", { content: "Check the release plan." }, now - 30_000),
      frame(2, "run_started", {}, now - 29_000),
      frame(3, "tool_call_requested", { id: "list", name: "workgraph_list", args: {} }, now - 10_000),
    ] },
  };
  await withWorkbench({ width: 1280, height: 800 }, options, async (page, server) => {
    const capture = async name => {
      if (process.env.ALERT_SCREENSHOT_DIR) await page.screenshot({ animations: "disabled", path: `${process.env.ALERT_SCREENSHOT_DIR}/${name}.png` });
    };
    await openSidebarAgentChat(page, /Identity Example/i);
    const feed = page.getByLabel("Conversation transcript", { exact: true });
    const turn = feed.getByTestId("chat-turn:" + identity + ":0");
    const card = feed.getByTestId("alert:" + pendingId);
    const receipt = turn.getByTestId("alert-receipt:" + pendingId);
    const line = receipt.locator("summary");
    await turn.getByText("workgraph_list", { exact: true }).waitFor();
    const action = card.getByRole("button", { name: "Acknowledge" });
    await action.focus();
    await capture("pending");
    await action.press("Enter");
    await line.waitFor();
    assert.equal(await card.count(), 0);
    assert.ok(await line.evaluate(node => node === document.activeElement));
    assert.match(await line.innerText(), /Acknowledged/);
    await line.press("Enter");
    await receipt.getByText(text).waitFor();
    assert.equal(await receipt.locator("button").count(), 0);

    // Work continues on the very same turn, with no new user message.
    const later = Date.now() + 1_000;
    assert.ok(server.emitTimelineStreamFrames([
      frame(4, "tool_call_requested", { id: "read", name: "workgraph_register_read", args: {} }, later),
    ]) > 0);
    const tool = turn.getByText("workgraph_register_read", { exact: true });
    await tool.waitFor();
    const top = async locator => (await locator.boundingBox()).y;
    assert.ok(await top(turn.getByText("workgraph_list", { exact: true })) < await top(receipt));
    assert.ok(await top(receipt) < await top(tool));
    assert.equal(await feed.getByTestId("alert-receipt:" + pendingId).count(), 1);
    await capture("same-turn");
    await page.setViewportSize({ width: 390, height: 780 });
    await line.scrollIntoViewIfNeeded();
    assert.ok(await receipt.evaluate(node => node.scrollWidth <= node.clientWidth + 1));
    await capture("phone");
    await line.press("Enter");
    await page.setViewportSize({ width: 1280, height: 800 });
    assert.ok(server.emitTimelineStreamFrames([
      frame(5, "user_input", { content: "What can proceed?" }, later + 1_000, "follow-up"),
      frame(6, "interaction_complete", { result: "All six proposed outcomes can proceed." }, later + 2_000, "follow-up"),
    ]) > 0);
    const next = feed.getByTestId("chat-turn:" + identity + ":1");
    await next.getByText("All six proposed outcomes can proceed.").waitFor();
    assert.ok(await top(receipt) < await top(next));
    assert.equal(await feed.locator(".conv__updates").getByText("Acknowledged").count(), 0);
    assert.equal(rpcMethodsFromRequests(server.requests).filter(method => method === "meta/gating/decide").length, 1);
    await capture("later-turn");

    // Let the original turn leave the 120-turn window, then scroll back.
    // The folded line must leave and return with the same two tools.
    await page.getByTestId("chat-composer:" + identity).focus();
    assert.ok(server.emitTimelineStreamFrames(Array.from({ length: 125 }, (_, i) =>
      frame(7 + i, "user_input", { content: "Check milestone " + i }, later + 3_000 + i, "milestone-" + i))) > 0);
    await feed.getByTestId("chat-reveal-earlier:" + identity).waitFor({ state: "attached" });
    await feed.evaluate(node => { node.scrollTop = node.scrollHeight; });
    await feed.getByText("Check milestone 124", { exact: true }).waitFor();
    assert.equal(await feed.getByTestId("alert-receipt:" + pendingId).count(), 0);
    await feed.evaluate(node => { node.scrollTop = 0; });
    await feed.getByTestId("chat-reveal-earlier:" + identity).waitFor({ state: "detached" });
    await feed.evaluate(node => { node.scrollTop = 0; });
    await line.waitFor();
    assert.ok(await top(receipt) < await top(tool));
    assert.equal(await feed.getByTestId("alert-receipt:" + pendingId).count(), 1);
  });
}

async function runQueueControlsProof({ withWorkbench, openSidebarAgentChat }) {
  const identity = "person-worker-alpha";
  const timeline = ["user_input", "run_started"].map((kind, i) => ({
    id: "request-" + i, cursor: "console:" + (i + 1), kind, identity,
    payload: i ? {} : { content: "Review next week's delivery schedule." },
    timestamp_ms: Date.now() - 3_000 + i, interaction_id: "week", run_id: "friday",
  }));
  const options = { includeBusyWorker: true, timelineFramesByIdentity: { [identity]: timeline } };
  await withWorkbench({ width: 1280, height: 800 }, options, async page => {
    await openSidebarAgentChat(page, /Person Worker Alpha/i);
    const input = page.getByTestId("chat-composer:" + identity);
    const send = page.getByTestId("chat-send:" + identity);
    const queue = page.getByTestId("pending-stack");
    const rows = queue.getByRole("listitem");
    const viewport = { width: 390, height: 840 };
    await page.setViewportSize(viewport);
    for (const text of ["First note", "Second note. ".repeat(20), "Final note"]) {
      await input.fill(text);
      await send.click();
      await queue.getByText(text.trim(), { exact: true }).waitFor();
    }
    await rows.nth(1).getByRole("button", { name: "Edit message" }).click();
    const editor = queue.getByRole("textbox");
    const save = queue.getByRole("button", { name: "Save" });
    await editor.waitFor();
    assert.ok(await save.evaluate(node => node.getBoundingClientRect().bottom <= node.closest("ol").getBoundingClientRect().bottom + 1));
    await editor.fill("Changed note");
    await editor.press("Enter");
    const saved = rows.filter({ hasText: "Changed note" });
    await saved.waitFor();
    await saved.getByRole("button", { name: "Move message up" }).click();
    await rows.first().getByText("Changed note").waitFor();
    await page.keyboard.press("Alt+ArrowDown");
    await rows.nth(1).getByText("Changed note").waitFor();
    await input.focus();
    for (const size of [{ width: 320, height: 550 }, { width: 785, height: 392 }]) {
      await page.setViewportSize(size);
      await queue.getByRole("button", { name: "Expand pending queue" }).waitFor();
      assert.ok(await send.evaluate(node => node.getBoundingClientRect().bottom <= node.closest(".conv").getBoundingClientRect().bottom + 1));
    }
    await queue.getByRole("button", { name: "Expand pending queue" }).click();
    const clear = queue.getByRole("button", { name: "Clear all queued messages" });
    await clear.click();
    await page.getByTestId("queue-confirm-cancel").press("Escape");
    assert.equal(await rows.count(), 3);
    await clear.click();
    await page.getByTestId("queue-confirm-apply").click();
    await queue.waitFor({ state: "detached" });
    await page.waitForFunction(() => document.activeElement?.matches(".composer textarea"));
  }, { isMobile: true, hasTouch: true });
}

async function runDecisionReferenceProof({ withWorkbench, openSidebarAgentChat }) {
  const identity = "identity:luka";
  const args = { work_id: "work_launch", ruling_id: "ruling_01a22f26-03b4-708c-980b-9eba72063ce7" };
  const name = "workgraph_register_read";
  const decider = {
    source: "mob_member",
    party: {
      kind: "local", key: { kind: "agent", id: "mob/launch/agent/flight-director" },
      seat: { member_generation: 7, mob_incarnation: "0190a7c8-1111-4222-8333-444455556666" },
    },
  };
  const ruling = {
    id: args.ruling_id, proposal: "proposal_check", responsibility: "resp_flight", decider,
    state: "superseded", superseded_by: "ruling_hold", verdict: "approved",
    grant: { reference: "flight-ops", source: { kind: "principal", key: { kind: "principal", id: "chief" } } },
    affects: [args.work_id], scope: ["launch.check"], statement: "Start the countdown check.",
    reason: "All stations have reported ready.", ruled_at: "2026-12-20T08:30:00Z",
    exceptions: [{ text: "Keep ignition disabled." }],
  };
  const result = { ruling_id: ruling.id, trace: { decision: { ruling }, proposal: null } };
  const frame = (i, kind, payload) => ({
    id: "event-" + i, kind, payload, identity, cursor: "console:" + i, timestamp_ms: Date.now() - 10_000 + i,
    session_id: "flight", run_id: "trace", interaction_id: "check",
  });
  const frames = [
    frame(1, "user_input", { content: "Who authorized the countdown check?" }),
    frame(2, "run_started", {}),
    frame(3, "tool_call_requested", { id: "history", name, args }),
    frame(4, "tool_result_received", {
      id: "history", name, is_error: false, content: [{ type: "text", text: JSON.stringify(result) }],
    }),
    frame(5, "interaction_complete", { result: "The ruling has since been replaced." }),
  ];
  await withWorkbench({ width: 1280, height: 800 }, { timelineFramesByIdentity: { [identity]: frames } }, async (page, server) => {
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin: server.baseUrl });
    await openSidebarAgentChat(page, "Identity Example");
    const header = page.getByRole("button", { name: /workgraph_register_read/ });
    await header.waitFor();
    if (await header.getAttribute("aria-expanded") === "false") await header.click();
    const decision = page.getByRole("region", { name: "Recorded decision" });
    await decision.waitFor();
    assert.match(await decision.innerText(), /Agent mob\/launch\/agent\/flight-director/);
    await decision.getByText("Approved · Superseded").waitFor();
    await decision.getByText("Keep ignition disabled.").waitFor();
    await decision.getByText("Unavailable in this read").waitFor();
    await page.setViewportSize({ width: 320, height: 600 });
    await page.evaluate(() => document.fonts.ready);
    assert.ok(await decision.evaluate(node => node.scrollWidth <= node.clientWidth + 1));
    await decision.getByRole("button", { name: "Copy ruling reference" }).click();
    await decision.getByRole("button", { name: "Copied" }).waitFor();
    assert.deepEqual(JSON.parse(await page.evaluate(() => navigator.clipboard.readText())), args);
  });
}

async function runToolDisclosureProof({ withWorkbench, openSidebarAgentChat }) {
  const identity = "identity:luka";
  const name = "read_project_schedule_and_upcoming_review_deadlines";
  const frame = (id, kind, payload, index) => ({
    id, kind, payload, identity, cursor: `console:${index}`, timestamp_ms: Date.now() - 10_000 + index,
    session_id: "tools", run_id: "read", interaction_id: "calendar",
  });
  const frames = [
    frame("ask", "user_input", { content: "Check my calendar." }, 1),
    frame("start", "run_started", {}, 2),
    frame("call", "tool_call_requested", { id: "check", name, args: { day: "Friday" } }, 3),
    frame("result", "tool_result_received", { id: "check", name, is_error: false, content: [{ type: "text", text: "Review at noon.\n".repeat(36) }] }, 4),
    frame("answer", "text_complete", { text: "Your review is at noon." }, 5),
    frame("complete", "interaction_complete", { result: "Your review is at noon." }, 6),
  ];
  await withWorkbench({ width: 1280, height: 800 }, { timelineFramesByIdentity: { [identity]: frames } }, async (page, server) => {
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin: server.baseUrl });
    await openSidebarAgentChat(page, "Identity Example");
    const tool = page.locator(".cc-tool-call").filter({ hasText: name });
    const header = tool.locator("button.cc-tool-call__header");
    const copy = tool.locator(".cc-tool-call__copy");
    await header.waitFor();
    await page.setViewportSize({ width: 320, height: 550 });
    await page.evaluate(() => document.fonts.ready);
    assert.ok(await copy.evaluate(button => {
      const card = button.closest(".cc-tool-call");
      return getComputedStyle(button).opacity === "1" &&
        button.getBoundingClientRect().right <= card.getBoundingClientRect().right &&
        card.scrollWidth <= card.clientWidth + 1;
    }));
    const state = await header.getAttribute("aria-expanded");
    await header.focus();
    await page.keyboard.press("Tab");
    assert.ok(await copy.evaluate(button => document.activeElement === button));
    await page.keyboard.press("Enter");
    await tool.locator('[data-copy-outcome="copied"]').waitFor();
    assert.match(await page.evaluate(() => navigator.clipboard.readText()), /Review at noon/);
    assert.equal(await header.getAttribute("aria-expanded"), state);
    await header.press("Space");
    assert.notEqual(await header.getAttribute("aria-expanded"), state);
    if (state === "true") await header.press("Enter");
    const result = tool.locator(".cc-tool-call__pre").last();
    await page.waitForFunction(() => document.querySelector(".cc-tool-call__pre[tabindex='0']"));
    await copy.focus();
    await page.keyboard.press("Tab");
    assert.ok(await result.evaluate(node => document.activeElement === node && node.scrollHeight > node.clientHeight));
    await page.keyboard.press("PageDown");
    await page.waitForFunction(() => document.querySelector(".cc-tool-call__pre[tabindex='0']").scrollTop > 0);
    await page.setViewportSize({ width: 1440, height: 900 });
    assert.equal(await tool.locator(".cc-tool-call__pre").first().getAttribute("tabindex"), null);
  }, { isMobile: true, hasTouch: true });
}

async function runQuoteContextProof({ withWorkbench, openSidebarAgentChat }) {
  const identity = "image-agent";
  const texts = Array.from({ length: 8 }, (_, i) => "Delivery window " + (i + 1));
  const frame = {
    id: "shipment", cursor: "console:1", kind: "interaction_complete",
    identity, interaction_id: "dispatch", timestamp_ms: Date.now() - 15000,
    payload: { text: texts.join("\n\n") },
  };
  await withWorkbench({ width: 1280, height: 810 }, {
    includeImageAgent: true, timelineFramesByIdentity: { [identity]: [frame] },
  }, async page => {
    await openSidebarAgentChat(page, /Image Agent/);
    const composer = page.getByTestId(`chat-composer:${identity}`);
    await composer.fill("Review these dates");
    const quotes = page.locator(".cc-context-chip");
    for (const text of texts) {
      const row = page.locator("[data-quote-message-id] p").filter({ hasText: text }).first();
      await row.scrollIntoViewIfNeeded();
      await row.evaluate(element => {
        const range = document.createRange();
        range.selectNodeContents(element);
        const selection = document.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
      });
      await page.getByRole("button", { name: "Add to message" }).click();
      await quotes.last().filter({ hasText: text }).waitFor();
    }
    assert.equal(await quotes.count(), texts.length);
    const footer = page.locator(".composer__footer");
    await footer.waitFor({ state: "visible" });
    const fits = async locator => {
      await page.waitForFunction(element => {
        const box = element.getBoundingClientRect();
        const mid = document.elementFromPoint(box.x + box.width / 2, box.bottom - 1);
        return box.top >= 0 && box.bottom <= innerHeight && element.contains(mid);
      }, await locator.elementHandle());
    };
    await fits(quotes.last());
    const edit = quotes.first().getByRole("button", { name: /Edit quote/ });
    await edit.click();
    const input = page.getByRole("textbox", { name: /^Quote from/ });
    await input.fill("Correct dates. ".repeat(110));
    await page.setViewportSize({ width: 320, height: 550 });
    await fits(page.getByRole("button", { name: "Save quote" }));
    await input.press("Escape");
    assert.ok(await edit.evaluate(element => element === document.activeElement));
    await edit.click();
    assert.equal(await input.inputValue(), texts[0]);
    await input.fill("Corrected date");
    await input.press("Control+Enter");
    await quotes.first().filter({ hasText: "Corrected date" }).waitFor();
    await fits(page.locator(".composer__send"));
    await quotes.first().getByRole("button", { name: /later/ }).click();
    assert.match(await quotes.nth(1).textContent(), /Corrected date/);
    assert.ok(await quotes.nth(1).locator("summary").evaluate(element => element === document.activeElement));
    await page.setViewportSize({ width: 780, height: 360 });
    await fits(page.locator(".composer__send"));
    await quotes.nth(1).getByRole("button", { name: /Remove quote/ }).click();
    assert.equal(await quotes.count(), texts.length - 1);
    // In a short split the quotes already identify the destination. Keep
    // the footer out of the way until the last quote is removed.
    await footer.waitFor({ state: "hidden" });
    // A warning must remain in view even with both kinds of context open.
    // The final preview can be off to the side. Tab to it and remove it.
    await page.getByLabel("Choose images").setInputFiles(Array.from({ length: 5 }, (_, index) => ({
      name: `window-${index + 1}.png`, mimeType: "image/png",
      buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64"),
    })));
    const warning = footer.getByRole("alert");
    await warning.filter({ hasText: "Maximum 4 images" }).waitFor();
    await fits(warning);
    for (const viewport of [{ width: 780, height: 320 }, { width: 320, height: 368 }]) {
      await page.setViewportSize(viewport);
      await fits(warning);
      await fits(page.locator(".composer__send"));
    }
    const images = page.getByRole("list", { name: "Attached images" });
    assert.equal(await images.getByRole("listitem").count(), 4);
    assert.ok(await page.getByRole("button", { name: "Attach images (4 of 4 attached)" }).isDisabled());
    const preview = async index => {
      const file = `window-${index}.png`;
      const remove = images.getByTitle(`Remove ${file}`);
      assert.ok(await remove.evaluate(element => element === document.activeElement));
      await fits(remove);
      await fits(images.getByAltText(file));
    };
    await images.getByRole("button").first().focus();
    for (const index of [2, 3, 4]) {
      await page.keyboard.press("Tab");
      await preview(index);
    }
    await page.keyboard.press("Shift+Tab");
    await preview(3);
    await page.keyboard.press("Tab");
    await preview(4);
    await page.keyboard.press("Enter");
    await footer.waitFor({ state: "hidden" });
    assert.equal(await images.getByAltText("window-4.png").count(), 0);
    assert.ok(await page.getByRole("button", { name: "Attach images (3 of 4 attached)" }).isEnabled());
    await preview(3);
    await images.getByRole("button").first().click();
    await images.getByRole("button").first().click();
    await images.getByTitle("Remove window-3.png").focus();
    await page.keyboard.press("Enter");
    await images.waitFor({ state: "detached" });
    assert.ok(await page.getByRole("button", { name: "Attach images" }).evaluate(element => element === document.activeElement));
    await page.setViewportSize({ width: 780, height: 360 });
    await composer.press("End");
    await composer.press("Period");
    for (let remaining = texts.length - 1; remaining > 0; remaining -= 1) {
      await quotes.first().getByRole("button", { name: /Remove quote/ }).click();
    }
    await footer.waitFor({ state: "visible" });
    await fits(page.locator(".composer__send"));
    assert.equal(await composer.inputValue(), "Review these dates.");
  }, { isMobile: true, hasTouch: true });
}

async function runComposerInteractionProof({ withWorkbench, openSidebarAgentChat, rpcMethodsFromRequests }) {
  const identity = "identity:luka";
  const timelineFramesByIdentity = {
    [identity]: [1, 2].map(n => ({
      id: `step-${n}`, cursor: `console:${n}`, kind: "interaction_complete",
      identity, interaction_id: `turn-${n}`, timestamp_ms: Date.now() - (3 - n) * 1000,
      payload: { text: n === 1 ? "Delivery 1 confirmed" : [
        "Delivery 2 confirmed",
        "See **tracking** in `order history` and [delivery notes](https://example.test/guide).",
        ...Array.from({ length: 10 }, (_, index) => "Order " + index + " was accepted."),
        [
          "| Team | Location | State | Notes | Receipt |",
          "| --- | --- | --- | --- | --- |",
          "| International | Bergen | Complete | Collected | NorthernLights |",
        ].join("\n"),
        ["```json", '{"delivered":true}', "```"].join("\n"),
      ].join("\n\n") },
    })),
  };
  await withWorkbench({ width: 1280, height: 810 }, {
    includeImageAgent: true, timelineFramesByIdentity, holdTimelineStream: true,
  }, async (page, server) => {
    await openSidebarAgentChat(page, /Identity Example/);
    const composer = page.getByTestId(`chat-composer:${identity}`);
    const value = "編集中";
    await composer.fill(value);
    for (const flags of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }]) {
      await composer.dispatchEvent("keydown", { key: "Enter", code: "Enter", ...flags });
    }
    await composer.press("Shift+Enter");
    assert.equal(await composer.inputValue(), value + "\n");
    await page.setViewportSize({ width: 390, height: 730 });
    const trigger = page.getByTestId(`chat-find-open:${identity}`);
    await trigger.click();
    const find = page.getByTestId(`chat-find:${identity}`);
    await find.fill("delivery");
    const count = page.getByTestId(`chat-find-count:${identity}`);
    await count.filter({ hasText: /of 2/ }).waitFor();
    const first = await count.textContent();
    await find.press("Enter");
    assert.notEqual(await count.textContent(), first);
    const phrase = "tracking in order history and delivery notes";
    await find.fill(phrase);
    await page.waitForFunction(text => {
      const match = CSS.highlights.get("transcript-find")?.values().next().value;
      return match?.toString() === text && match.startContainer !== match.endContainer;
    }, phrase, { timeout: 5000 });
    await find.fill("NorthernLights");
    await count.filter({ hasText: /1 of 1/ }).waitFor();
    // The first line of the matching message is well above the hit.
    // The last table column also needs a horizontal scroll on this phone.
    const receiptVisible = () => page.waitForFunction(() => {
      const match = CSS.highlights.get("transcript-find")?.values().next().value;
      const body = document.querySelector(".conv__body");
      const table = match?.startContainer.parentElement?.closest(".cc-rich-table-wrap");
      if (!match || !body || !table) return false;
      const rect = match.getBoundingClientRect();
      const bounds = body.getBoundingClientRect();
      const frame = table.getBoundingClientRect();
      return rect.width && rect.top >= bounds.top && rect.bottom <= bounds.bottom
        && rect.left >= frame.left && rect.right <= frame.right;
    }, null, { timeout: 5000 });
    await receiptVisible();
    for (const viewport of [{ width: 700, height: 394 }, { width: 320, height: 368 }, { width: 390, height: 730 }]) {
      await page.setViewportSize(viewport);
      await receiptVisible();
    }
    await page.getByRole("button", { name: "Copy code" }).waitFor();
    // Returning to a single match works even after manually scrolling away.
    await page.locator(".conv__body").evaluate(node => { node.scrollTop = 0; });
    await find.press("Enter");
    await receiptVisible();
    // A later matching reply must not take over the reader's place.
    assert.ok(server.emitTimelineStreamFrames([{
      id: "step-3", cursor: "console:3", kind: "interaction_complete",
      identity, interaction_id: "turn-3", timestamp_ms: Date.now(),
      payload: { text: "NorthernLights receipt received." },
    }]) > 0);
    await count.filter({ hasText: /1 of 2/ }).waitFor({ timeout: 5000 });
    await find.press("Enter");
    await count.filter({ hasText: /2 of 2/ }).waitFor();
    await find.press("Escape");
    assert.equal(await trigger.evaluate(node => document.activeElement === node), true);
    assert.equal(rpcMethodsFromRequests(server.requests).includes("meta/console/send"), false);
    for (const viewport of [{ width: 780, height: 344 }, { width: 390, height: 420 }]) {
      await page.setViewportSize(viewport);
      await composer.focus();
      const send = page.locator(".composer__send");
      await send.click({ trial: true });
      const box = await send.boundingBox();
      assert.ok(box.y + box.height <= viewport.height);
      assert.equal(await page.locator(".dock").evaluate(node => node.scrollTop), 0);
      assert.equal(await composer.inputValue(), value + "\n");
    }
    await page.setViewportSize({ width: 320, height: 558 });
    // The header and composer must leave room to read a reply even
    // when the split is narrow enough for compact actions and a draft.
    await page.waitForFunction(() => {
      const body = document.querySelector(".conv__body");
      const action = body?.closest(".conv").querySelector(".conv__actions");
      const send = body?.closest(".conv").querySelector(".composer__send");
      const visible = node => {
        const r = node.getBoundingClientRect();
        return node.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
      };
      return body?.clientHeight >= 195 && [send, ...action.querySelectorAll("button")].every(visible);
    }, null, { timeout: 5000 });
    await page.getByTestId("sidebar-collapse-toggle").click();
    await page.locator(".shell[data-drawer=sidebar]").waitFor();
    // Inert suppresses hit testing even for content painted over the drawer.
    // Probe the actual stacking order at both sticky layers of the chat.
    assert.ok(await page.locator("main").evaluate(main => {
      main.inert = false;
      try {
        return [".conv__head", ".composer"].every(selector => {
          const box = main.querySelector(selector).getBoundingClientRect();
          return document.elementFromPoint(box.left + 20, box.top + 10)?.closest(".sidebar");
        });
      } finally {
        main.inert = true;
      }
    }));
    await openSidebarAgentChat(page, /Image Agent/);
    const [chooser] = await Promise.all([
      page.waitForEvent("filechooser"),
      page.getByRole("button", { name: "Attach images" }).click(),
    ]);
    await chooser.setFiles({
      name: "preview.png", mimeType: "image/png",
      buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64"),
    });
    await page.getByAltText("preview.png").waitFor();
    await page.getByRole("button", { name: "Remove attachment" }).click();
    assert.equal(await page.getByAltText("preview.png").count(), 0);
  });
}

async function runPagedTurnRailProof({ withWorkbench, openSidebarAgentChat }) {
  const identity = "person-worker-alpha";
  const start = Date.now() - 300_000;
  const frames = Array.from({ length: 200 }, (_, i) => ({
    id: `rail-${i}`, identity, timestamp_ms: start + i * 1_000,
    interaction_id: `rail-turn-${Math.floor(i / 2)}`, cursor: `console:${i + 1}`,
    kind: i % 2 ? "interaction_complete" : "user_input",
    payload: i % 2 ? { text: `Transfer confirmed by worker ${i}.` } : { content: `Verify transfer ${i}.` },
  }));
  await withWorkbench({ width: 1440, height: 900 }, {
    includeBusyWorker: true, timelineFramesByIdentity: { [identity]: frames },
  }, async page => {
    await openSidebarAgentChat(page, "Person Worker Alpha");
    const rail = page.getByRole("navigation", { name: "Conversation turns" });
    await rail.locator('[data-rail-turn="99"].is-active').waitFor();
    await rail.getByRole("button").last().focus();
    for (const [key, direction] of [["Home", "overflow"], ["End", "later"]]) {
      await page.keyboard.press(key);
      const edge = rail.locator('[data-testid$=":' + direction + '"]');
      assert.ok(await edge.evaluate(el => el === document.activeElement));
      const target = await edge.getAttribute("data-rail-turn");
      await page.keyboard.press("Enter");
      await page.waitForFunction(index => {
        const node = document.activeElement;
        return node?.dataset.railTurn === index && node.classList.contains("is-active");
      }, target);
      assert.ok(await rail.evaluate(el => {
        const buttons = [...el.querySelectorAll("button")];
        return buttons.length <= 48 && buttons.filter(b => b.tabIndex === 0).length === 1
          && buttons.every(button => {
            const b = button.getBoundingClientRect();
            const hit = y => button.contains(document.elementFromPoint(b.x + b.width / 2, y));
            return hit(b.top + 1) && hit(b.bottom - 1);
          });
      }));
    }
    await page.setViewportSize({ width: 390, height: 830 });
    await page.locator(".conv__body").evaluate(el => { el.scrollTop = 0; });
    await rail.locator('[data-rail-turn="0"].is-active').waitFor();
    assert.equal(await rail.locator('[data-testid$=":overflow"]').count(), 0);
    await rail.locator('[data-testid$=":later"]').click();
    await page.waitForFunction(() => {
      const current = document.querySelector(".conv-turn-rail__button.is-active");
      return current && Number(current.dataset.railTurn) > 0;
    });
  });
}

module.exports = { scenarios: [
  { id: "chat-alert-placement", family: "console", backend: "mock", run: runAlertPlacementProof },
  { id: "queue-controls", family: "console", backend: "mock", run: runQueueControlsProof },
  { id: "decision-reference", family: "console", backend: "mock", run: runDecisionReferenceProof },
  { id: "tool-disclosure", family: "console", backend: "mock", run: runToolDisclosureProof },
  { id: "quote-context", family: "console", backend: "mock", run: runQuoteContextProof },
  { id: "composer-interaction", family: "console", backend: "mock", run: runComposerInteractionProof },
  { id: "chat-pane-paged-turn-rail", family: "presentation", backend: "mock", run: runPagedTurnRailProof },
] };
