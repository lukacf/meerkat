const assert = require("node:assert/strict");
const { largeColonyAgents, checkGlanceMeter } = require("./large-colony-fixture.cjs");

async function runLargeColonyProof({ withWorkbench }) {
  const now = Date.now();
  const agents = largeColonyAgents(now);
  const timelineFramesByIdentity = {};
  let ordinal = 0;
  const live = [];
  for (const [i, { identity }] of agents.entries()) {
    const frames = timelineFramesByIdentity[identity] = [];
    const frame = (kind, payload, offset) => ({
      identity, kind, id: "frame-" + (++ordinal), cursor: "console:" + ordinal, timestamp_ms: now - 60000 + offset,
      run_id: "run-" + i, interaction_id: "turn-" + i, session_id: identity, payload,
    });
    frames.push(frame("user_input", { content: "Check manifest " + (i + 1) }, 0));
    frames.push(frame("run_started", { run_id: "run-" + i }, 1));
    if (i < 24) {
      frames.push(frame("tool_call_requested", {
        name: "send_message", id: "call-" + i, args: { to: agents[(i + 1) % 24].identity, body: "Handoff " + i },
      }, 1000));
    } else {
      live.push(frame("member_ready", {}, 2000 + i));
    }
  }
  await withWorkbench({ width: 1440, height: 900 }, {
    sidebarAgents: agents, timelineFramesByIdentity, holdTimelineStream: true,
    inspectByIdentity: {
      "operator-520": {
        identity: { identity: "operator-520", display_name: "Transfer worker 520", health: "ready", addressable: true },
        peers: agents.slice(0, -1).map(agent => agent.identity),
      },
    },
    topologySnapshot: { nodes: agents, node_count: agents.length, mob_id: "operations" },
    routingRoutes: agents.map((agent, i) => ({
      route_key: "transfer-" + (i + 1), channel: "identity", recipient: agent.identity,
      sink: "console", target_module: "meta", retry_max: 2, backoff_ms: 25, rate_limit_per_minute: 60,
    })),
    routingDeliveries: Array.from({ length: 16 }, (_, i) => ({
      delivery_id: "delivery-" + i, route_id: "transfer-520", recipient: "operator-520",
      sink: "console", target_module: "meta", status: "delivered",
      first_attempt_ms: now - 100 - i * 1000, final_attempt_ms: now - i * 1000,
      attempts: [{ attempt: 1, status: "delivered", backoff_ms: 0 }],
    })),
    pendingApprovals: agents.filter((_, i) => i % 3 === 0).map((agent, i) => ({
      pending_id: "review-" + (i * 3 + 1), action_id: "approve-transfer-preview",
      action: "Approve transfer preview", actor_id: agent.identity,
      risk_tier: i % 4 === 0 ? "r3" : "r1", created_at_ms: now - (174 - i) * 5000,
    })),
    healthSnapshot: {
      running: true,
      identities: agents.map(agent => ({
        identity: agent.identity, display_name: agent.label, role: agent.role, state: "active",
        addressability: "addressable", labels: agent.labels,
        progress: { health: agent.response_phase ? "unknown" : "healthy", run_state: agent.response_phase ? "run_open" : "idle" },
      })),
    },
    agentListConfig: { group_by: ["group"] },
  }, async (page, server) => {
    const id = name => page.getByTestId(name);
    await id("nav:timeline").click();
    await id("timeline-view:3h").click();
    const summary = id("timeline-summary");
    await summary.filter({ hasText: /130 working now/ }).waitFor();
    // Even at minimum width, show all three presets and their counts.
    // Keep the 15-minute chart's keyboard readout inside the rail.
    const resizeRail = page.getByRole("separator", { name: "Resize signals rail" });
    await id("signals-search").waitFor();
    await resizeRail.press("Home");
    const rail = id("signals-rail");
    assert.ok(await rail.getByRole("group", { name: "Show signals" }).evaluate(el =>
      el.scrollWidth <= el.clientWidth + 1 && el.children.length === 3
      && [...el.children].every(button => button.scrollWidth <= button.clientWidth + 1)));
    const pulse = id("signals-pulse").getByRole("img");
    for (const key of ["Home", "End"]) {
      await pulse.press(key);
      const tip = rail.locator(".cc-chart-tip");
      await tip.waitFor();
      assert.match(await tip.innerText(), /events? · \d\d:\d\d/);
      assert.ok(await tip.evaluate(node => {
        const b = node.getBoundingClientRect(), panel = node.closest(".rail").getBoundingClientRect();
        return b.left >= panel.left && b.right <= panel.right && b.top >= panel.top;
      }));
    }
    await resizeRail.dblclick();
    await page.locator(".cc-lanes__volume").first().waitFor();
    assert.ok(server.emitTimelineStreamFrames(live) > 0);
    await summary.filter({ hasText: /520 agents active/ }).waitFor();
    assert.match(await summary.textContent(), /130 working now/);
    assert.ok(await page.locator(".cc-lanes__label").count() < 20);
    // Keep an event in view on a short split. Preserve the category and
    // keyboard focus as the selector and the filter buttons trade places.
    const short = { width: 700, height: 320 };
    await page.setViewportSize(short);
    const category = id("timeline-event-type");
    await category.waitFor();
    assert.equal(await id("timeline-swimlanes").count(), 0);
    assert.ok(await page.locator(".today__row").first().evaluate(row => {
      const feed = row.closest(".cc-drawer-layout__main").getBoundingClientRect();
      return row.getBoundingClientRect().top + 24 <= Math.min(innerHeight, feed.bottom);
    }));
    await category.selectOption("messages");
    await category.focus();
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.waitForFunction(() => document.activeElement?.dataset.testid === "timeline-filter:messages");
    assert.equal(await id("timeline-filter:messages").getAttribute("aria-pressed"), "true");
    await page.setViewportSize(short);
    await page.waitForFunction(() => document.activeElement?.dataset.testid === "timeline-event-type");
    assert.equal(await category.inputValue(), "messages");
    await category.selectOption("all");
    await page.setViewportSize({ width: 1440, height: 900 });
    await id("timeline-swimlanes").waitFor();
    const first = await page.locator(".cc-lanes__label-btn").first().textContent();
    await page.getByRole("button", { name: "Next agents" }).click();
    const second = await page.locator(".cc-lanes__label-btn").first().textContent();
    assert.notEqual(second, first);
    const disclosure = page.getByRole("button", { name: "Agent activity", exact: true });
    await disclosure.press("Enter");
    await id("timeline-swimlanes").waitFor({ state: "detached" });
    assert.match(await summary.textContent(), /520 agents active/);
    assert.match(await summary.textContent(), /130 working now/);
    await disclosure.press("Space");
    await id("timeline-swimlanes").waitFor();
    assert.equal(await page.locator(".cc-lanes__label-btn").first().textContent(), second);
    await page.getByRole("button", { name: "Previous agents" }).click();

    // All 520 have live activity, but only the initial 24 histories
    // should have been fetched. Logs shares the same additional reads.
    const history = id("activity-history");
    await history.filter({ hasText: "24/520" }).waitFor();
    await history.click();
    const recent = page.getByRole("dialog", { name: "Recent history" });
    await recent.getByRole("button", { name: "Load next 24" }).click();
    await history.filter({ hasText: "48/520" }).waitFor();
    await page.keyboard.press("Escape");
    assert.ok(await history.evaluate(el => el === document.activeElement));
    const pick = async (control, worker) => {
      await control.click();
      const input = page.getByRole("combobox", { name: "Search agents" });
      await input.press("End");
      await page.waitForFunction(() => {
        const node = document.querySelector(".cc-search-picker input");
        const selected = document.getElementById(node.getAttribute("aria-activedescendant"));
        return selected?.getAttribute("aria-posinset") === selected?.getAttribute("aria-setsize") && !!selected;
      });
      assert.ok(await page.locator(".cc-search-picker [role=option]").count() < 50);
      await input.fill("transfer " + worker);
      await input.press("Enter");
      assert.ok(await control.evaluate(node => node === document.activeElement));
    };
    await page.setViewportSize({ width: 390, height: 812 });
    await pick(id("timeline-agent-picker"), 519);
    await id("timeline-lane:operator-519").filter({ hasText: "Transfer worker 519" }).waitFor();
    const number = id("timeline-lane:operator-519").locator(".cc-numbered-name > :last-child");
    assert.ok(await number.evaluate(span => span.getBoundingClientRect().right <= span.closest(".cc-lanes__label").getBoundingClientRect().right));
    await id("timeline-span:run:operator-519:run-518").waitFor();
    await history.filter({ hasText: "49/520" }).waitFor();
    const volume = page.locator(".cc-lanes__volume").first();
    await volume.hover();
    await page.locator(".cc-lanes__trace").waitFor();
    await volume.click();
    await id("timeline-drawer").waitFor();
    const stepper = page.locator(".today__nearby");
    await stepper.getByRole("button", { name: "Next message" }).click();
    assert.equal(await stepper.locator("select").inputValue(), "1");
    await page.keyboard.press("Escape");
    await id("timeline-drawer").waitFor({ state: "hidden" });

    // A synchronized handoff can put the entire colony on one mark.
    // Search it from a phone without a 520-option native menu.
    const handoffs = agents.map(({ identity }, i) => ({
      ...timelineFramesByIdentity[identity][0],
      id: "handoff-" + i, cursor: "console:" + (++ordinal), timestamp_ms: now - 30 * 60_000,
      kind: "tool_call_requested", payload: {
        name: "send_message", id: "send-" + i,
        args: { to: agents[(i + 1) % agents.length].identity, body: "Manifest " + i + " ready for inspection" },
      },
    }));
    assert.ok(server.emitTimelineStreamFrames(handoffs) > 0);
    await page.getByRole("button", { name: /^520 messages\./ }).first().press("Enter");
    const finder = id("timeline-nearby-picker");
    await finder.press("Space");
    const messages = page.getByRole("combobox", { name: "Search messages" });
    await messages.press("End");
    const lastMessage = page.locator('.cc-search-picker [role=option][aria-posinset="520"]');
    await lastMessage.waitFor();
    // Let the scroll and virtual window settle. A transient match can
    // disappear again if the browser clamps the list during replacement.
    await lastMessage.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.ok(await lastMessage.evaluate(row => {
      const field = row.closest(".cc-search-picker").querySelector('[role="combobox"]');
      const list = row.closest('[role="listbox"]');
      const bounds = row.getBoundingClientRect();
      return field.getAttribute("aria-activedescendant") === row.id &&
        bounds.top >= list.getBoundingClientRect().top - 1 && bounds.bottom <= list.getBoundingClientRect().bottom + 1 &&
        row.scrollWidth <= row.clientWidth;
    }));
    assert.ok(await page.locator(".cc-search-picker [role=option]").count() < 50);
    await messages.fill("manifest 51");
    await messages.press("Enter");
    await id("timeline-drawer").filter({ hasText: "Manifest 51 ready for inspection" }).waitFor();
    assert.ok(await finder.evaluate(node => node === document.activeElement));
    await page.keyboard.press("Escape");
    await id("timeline-drawer").waitFor({ state: "hidden" });

    const fitTime = id("timeline-fit-time");
    const spread = () => page.locator(".cc-lanes__volume").evaluateAll(bars => {
      const xs = bars.map(bar => bar.getBoundingClientRect().left);
      return Math.max(...xs) - Math.min(...xs);
    });
    const fullWindow = await spread();
    await fitTime.press("Space");
    assert.ok(await spread() > 2 * fullWindow);
    assert.ok(await page.locator(".today__fit-range").isVisible());
    assert.match(await summary.textContent(), /520 agents active/);
    await fitTime.press("Enter");
    assert.equal(await page.locator(".today__fit-range").count(), 0);
    await page.setViewportSize({ width: 1400, height: 900 });
    await id("nav:logs").click();
    await history.filter({ hasText: "49/520" }).waitFor();
    // Hold the operator's place during a burst, then include an older
    // arrival without counting the same event twice in live and history.
    const stream = page.locator(".logs__stream");
    const reading = () => stream.evaluate(node => {
      const top = node.getBoundingClientRect().top;
      const row = Array.from(node.querySelectorAll("[data-virtual-key]"))
        .find(item => item.getBoundingClientRect().top - top >= 60);
      return row && { key: row.dataset.virtualKey, y: Math.round(row.getBoundingClientRect().top - top) };
    });
    await stream.evaluate(node => { node.scrollTop = 3200; });
    await page.waitForFunction(() => Number(document.querySelector(".logs__item")?.getAttribute("aria-posinset")) > 2);
    const anchor = await reading();
    assert.ok(anchor?.key);
    const arrival = (i, time) => ({
      ...timelineFramesByIdentity[agents[i].identity][0],
      id: "update-" + i, run_id: "later-" + i, interaction_id: "later-" + i,
      cursor: "console:" + (++ordinal), timestamp_ms: time, payload: { content: "Update " + i },
    });
    assert.ok(server.emitTimelineStreamFrames(Array.from({ length: 16 }, (_, i) => arrival(i, now))) > 0);
    const jump = id("logs-new");
    await jump.filter({ hasText: "16 new" }).waitFor();
    assert.deepEqual(await reading(), anchor);
    await jump.press("Enter");
    await page.waitForFunction(() => document.querySelector(".logs__stream").scrollTop === 0);
    assert.ok(await id("logs-follow").evaluate(node => document.activeElement === node));
    await id("logs-follow").click();
    assert.ok(server.emitTimelineStreamFrames([arrival(16, now), arrival(17, now - 30_000)]) > 0);
    await id("logs-follow").filter({ hasText: "2 new" }).waitFor();
    assert.equal(await id("log-line:update-16").count(), 0);
    await id("logs-follow").click();
    await id("log-line:update-16").waitFor();
    await pick(id("logs-agent-filter"), 518);
    await history.filter({ hasText: "50/520" }).waitFor();
    await id("logs-follow").click();
    await history.waitFor({ state: "hidden" });
    await id("logs-follow").click();
    await history.filter({ hasText: "50/520" }).waitFor();
    await page.locator(".logs__list").getByText(/Check manifest 518/).first().waitFor();
    assert.equal(await page.locator(".logs__list").getByText(/Check manifest 519/).count(), 0);

    // A one-row Workbench still shows the active pane, search and an
    // agent. Paging just the views must leave the roster in place.
    const beforeLandscape = page.viewportSize();
    await page.setViewportSize({ width: 720, height: 320 });
    const earlierViews = page.getByRole("button", { name: "Previous Workbench views" });
    const laterViews = page.getByRole("button", { name: "Next Workbench views" });
    await earlierViews.waitFor();
    const nav = page.locator(".sidebar__navlist");
    const logsVisible = () => page.waitForFunction(() => {
      const row = document.querySelector('[data-testid="nav:logs"]').getBoundingClientRect();
      const bounds = document.querySelector(".sidebar__navlist").getBoundingClientRect();
      return row.top >= bounds.top - 1 && row.bottom <= bounds.bottom + 1;
    });
    await logsVisible();
    const logsOffset = await nav.evaluate(list => list.scrollTop);
    await earlierViews.click();
    assert.ok(await nav.evaluate((list, offset) => list.scrollTop < offset, logsOffset));
    await laterViews.press("Enter");
    await logsVisible();
    assert.ok(await id("sidebar-root").evaluate(side => {
      const firstRow = side.querySelector(".sidebar__virtual-list .agent").getBoundingClientRect();
      const search = side.querySelector('[data-testid="sidebar-search"]').getBoundingClientRect();
      return side.scrollTop === 0 && search.bottom <= firstRow.top && firstRow.bottom <= side.getBoundingClientRect().bottom + 1;
    }));
    await page.setViewportSize(beforeLandscape);
    await page.waitForFunction(() => document.activeElement?.dataset.testid === "sidebar-workbench-toggle");

    // Exercise both ends of a live roster. The drawer can change the
    // column count twice, moving the focused card between DOM parents.
    await id("sidebar-view-menu").click();
    await id("sidebar-view-type:helpers").click();
    assert.equal(await id("sidebar-agent-count").textContent(), "420 of 520 agents");
    await id("sidebar-view-activity:working").click();
    assert.equal(await id("sidebar-agent-count").textContent(), "105 of 520 agents");
    await id("sidebar-view-activity:all").click();
    await id("sidebar-view-type:long-lived").click();
    await page.keyboard.press("Escape");
    assert.equal(await id("sidebar-agent-count").textContent(), "100 of 520 agents");
    await id("sidebar-search").fill("transfer 519");
    await id("sidebar-reveal-matches").press("Enter");
    assert.ok(await id("sidebar-search").evaluate(input => input === document.activeElement));
    assert.equal(await id("sidebar-search").inputValue(), "transfer 519");
    await id("sidebar-agent:operator-519").waitFor();
    assert.match(await id("sidebar-agent-count").textContent(), /1 of 520 agents/);
    await id("sidebar-search").fill("");
    await page.setViewportSize({ width: 1620, height: 940 });
    await id("nav:roster").click();
    await checkGlanceMeter(page, "roster-glance:agents", ".cc-barcode__svg");
    await id("roster-view:cards").click();
    await id("roster-type:long-lived").click();
    assert.equal(await id("roster-summary:matches").textContent(), "100 matches");
    await id("roster-type:helpers").click();
    assert.equal(await id("roster-summary:matches").textContent(), "420 matches");
    // Keep the complete worker names at the four-column breakpoint, even
    // next to a live badge. A shortened prefix keeps its suffix separately.
    await page.locator(".roster__card .cc-numbered-name").first().waitFor();
    assert.deepEqual(await page.locator(".roster__card").evaluateAll(nodes => nodes.filter(card => {
      const name = card.querySelector(".cc-entity__title");
      const prefix = name?.querySelector(".cc-numbered-name > :first-child");
      return !prefix || prefix.scrollWidth > prefix.clientWidth + 1 || card.scrollWidth > card.clientWidth + 1;
    }).map(card => card.dataset.testid)), []);
    await id("roster-parent-picker").click();
    const parentAgent = page.getByRole("dialog", { name: "Filter helpers by parent agent" });
    await parentAgent.getByRole("combobox").fill("reviewer 1");
    // Reviewer 1 is distinct from Reviewer 10 through Reviewer 19.
    await parentAgent.getByRole("combobox").press("Enter");
    assert.equal(await id("roster-parent-picker").textContent(), "Quality reviewer 1");
    assert.equal(await id("roster-summary:matches").textContent(), "21 matches");
    await id("roster-search").fill("transfer 501");
    await id("roster-card:operator-501").waitFor();
    assert.equal(await id("roster-summary:matches").textContent(), "1 match");
    await id("roster-filters").getByRole("button", { name: "Clear", exact: true }).click();
    assert.equal(await id("roster-parent-picker").count(), 0);
    const cell = index => page.locator(`[data-roster-index="${index}"]`);
    const visibleFocus = expected => {
      const title = document.activeElement;
      if (title?.closest("[data-roster-index]")?.dataset.rosterIndex !== String(expected)) return false;
      const { x, y, width, height } = title.getBoundingClientRect();
      return title.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    };
    const focusAt = async index => {
      await page.waitForFunction(visibleFocus, index);
      // Measuring the newly mounted cards can move the focused row.
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      await page.waitForFunction(visibleFocus, index);
    };
    await cell(0).locator(".cc-entity__hit").focus();
    await page.keyboard.press("End");
    await focusAt(519);
    assert.ok(await page.locator(".roster__card").count() < 60);
    // Navigate again without waiting for the scroll events. An immediate
    // ArrowLeft belongs to the last card, even if it just remounted.
    await page.keyboard.press("Home");
    await page.keyboard.press("End");
    await page.keyboard.press("ArrowLeft");
    await focusAt(518);
    const chosen = await cell(518).locator(".cc-entity__hit").getAttribute("aria-label");
    // Inspect the first frame of the slide-in, before a transient
    // horizontal scrollbar can resize the grid and displace the focus.
    const pauseDrawer = await page.addStyleTag({
      content: ".roster .cc-drawer-layout__drawer { animation-play-state: paused; }",
    });
    await page.keyboard.press("Enter");
    await id("roster-layout").locator(".cc-drawer__title").filter({ hasText: chosen }).waitFor();
    assert.ok(await id("roster-layout").evaluate(layout => {
      const panel = layout.closest(".cc-panel");
      return panel.scrollWidth <= panel.clientWidth + 1;
    }), "the drawer entrance must stay within its panel");
    await pauseDrawer.evaluate(node => node.remove());
    await page.keyboard.press("Escape");
    await focusAt(518);
    await page.setViewportSize({ width: 390, height: 812 });
    await focusAt(518);
    assert.ok(await cell(518).evaluate(node => {
      const status = node.querySelector(".cc-entity__status").getBoundingClientRect();
      const actions = node.querySelector(".cc-entity__actions").getBoundingClientRect();
      return status.bottom <= actions.top;
    }));
    await id("roster-view:list").click();
    await id("roster-type").selectOption("helpers");
    assert.equal(await id("roster-summary:matches").textContent(), "420 matches");
    await id("roster-search").fill("transfer 519");
    await id("roster-row:operator-519").waitFor();
    assert.equal(await id("roster-summary:matches").textContent(), "1 match");

    await page.setViewportSize({ width: 550, height: 310 });
    const refine = id("roster-refine");
    await refine.waitFor();
    assert.equal(await refine.getAttribute("aria-expanded"), "false");
    assert.equal(await id("roster-type").isVisible(), false);
    assert.ok(await id("roster-row:operator-519").evaluate(row =>
      row.getBoundingClientRect().bottom <= row.closest(".pane__body").getBoundingClientRect().bottom));
    await refine.click();
    assert.equal(await id("roster-type").inputValue(), "helpers");
    await id("roster-parent-picker").waitFor();
    await refine.click();
    assert.equal(await id("roster-search").inputValue(), "transfer 519");

    await page.setViewportSize({ width: 320, height: 645 });
    await id("roster-menu").click();
    await id("roster-menu:technical-ids").click();
    await page.keyboard.press("Escape");
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin: server.baseUrl });
    const helperRow = id("roster-row:operator-519");
    await helperRow.getByRole("button", { name: "Copy identity of Transfer worker 519" }).click();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "operator-519");
    assert.equal(await id("roster-detail:operator-519").count(), 0);
    assert.ok(await helperRow.evaluate(row => row.scrollWidth <= row.clientWidth + 1));

    // Each of the 20 leads has 21 ephemeral helpers. The grouped overview
    // and Lanes must be distinct, with the same agents reachable in both.
    await page.setViewportSize({ width: 1620, height: 940 });
    await id("nav:topology").click();
    const map = id("topology-dense-map");
    await map.waitFor();
    assert.equal(await map.getAttribute("data-layout"), "clusters");
    assert.equal(await id("topology-view:clusters").getAttribute("aria-pressed"), "true");
    assert.match(await id("topology-glance:agents").textContent(), /420 helpers/);
    // The same worker is reachable by group without panning across hundreds of dots.
    await id("topology-group-switch").click();
    const groupSearch = id("topology-group-search");
    await groupSearch.fill("transfer 519");
    const matchingGroup = page.locator(".topo-groups__card");
    await matchingGroup.click();
    await id("topology-group-member:operator-519").click();
    await id("topology-drawer").filter({ hasText: "Transfer worker 519" }).waitFor();
    await page.keyboard.press("Escape");
    await id("topology-group-back").click();
    assert.equal(await groupSearch.inputValue(), "transfer 519");
    assert.ok(await matchingGroup.evaluate(el => el === document.activeElement));
    await id("topology-group-switch").click();
    await map.waitFor();
    await id("topology-view:graph").click();
    assert.equal(await map.getAttribute("data-layout"), "lanes");
    const find = async () => {
      await id("topology-find").click();
      const input = page.getByRole("combobox", { name: "Search agents" });
      await input.fill("transfer 519");
      await input.press("Enter");
    };
    await find();
    await id("topology-drawer").filter({ hasText: "Transfer worker 519" }).waitFor();
    await page.keyboard.press("Escape");
    await id("topology-view:list").click();
    await find();
    await id("topology-list-row:operator-519").waitFor();
    assert.ok(await page.locator(".cc-viz-list__row").count() < 60);
    await page.keyboard.press("Escape");
    await id("topology-list-row:operator-519").locator(".cc-viz-list__select").focus();
    await page.keyboard.press("End");
    await page.waitForFunction(() => {
      // The list includes channel nodes for the agents with routes.
      const last = document.activeElement?.closest("table")?.getAttribute("aria-rowcount");
      return Number(last) >= 521 && document.activeElement?.closest("tr")?.getAttribute("aria-rowindex") === last;
    });
    await page.keyboard.press("Home");
    await page.waitForFunction(() => document.activeElement?.closest("tr")?.getAttribute("aria-rowindex") === "2");
    await page.setViewportSize({ width: 390, height: 812 });
    await page.getByRole("combobox", { name: "Sort by" }).selectOption("degree");
    await id("topology-view:roles").click();
    await find();
    await id("topology-node:operator-519").waitFor();
    assert.ok(await id("topology-node:operator-519").evaluate(node => node === document.activeElement));
    assert.ok(await page.locator(".topo-roletree__agent").count() <= 48);
    await page.setViewportSize({ width: 320, height: 555 });
    await page.waitForFunction(() => {
      const row = document.activeElement.getBoundingClientRect();
      const panel = document.querySelector(".topo-roletree").getBoundingClientRect();
      return row.top >= panel.top && row.bottom <= panel.bottom;
    });

    // Include chart rows beyond the initial page and the last worker.
    await page.setViewportSize({ width: 1620, height: 940 });
    await id("nav:health").click();
    await id("health-search").waitFor();
    assert.equal(await page.locator(".health__cell").count(), 24);
    await page.getByRole("combobox", { name: "Select range of agents" }).selectOption("21");
    assert.equal(await page.locator(".health__cell").count(), 16);
    await id("health-view:hourly").click();
    const heat = id("health-heat");
    assert.equal(await heat.locator("tbody tr").count(), 24);
    await page.setViewportSize({ width: 320, height: 555 });
    await id("health-search").fill("transfer 520");
    await heat.getByRole("button", { name: "Transfer worker 520" }).waitFor();
    assert.equal(await heat.locator("tbody tr").count(), 1);
    const chart = heat.getByRole("img");
    await chart.press("End");
    assert.match(await heat.getByRole("status").innerText(), /Transfer worker 520/);
    await id("health-view:cards").click();
    await id("health-tile:operator-520").waitFor();
    assert.equal(await page.locator(".health__cell").count(), 1);

    // Opening details next to Health must not rebuild its controls. Closing
    // returns focus to the same worker even after switching to a compact split.
    await page.setViewportSize({ width: 1620, height: 940 });
    await id("health-view:hourly").click();
    const worker = heat.getByRole("button", { name: "Transfer worker 520" });
    await worker.press("Enter");
    await page.locator(".pane.is-focused .pane__title").filter({ hasText: /520/ }).waitFor();
    assert.equal(await id("health-search").inputValue(), "transfer 520");
    assert.equal(await id("health-view:hourly").getAttribute("aria-pressed"), "true");
    await page.setViewportSize({ width: 390, height: 812 });
    await page.getByRole("button", { name: "Previous pane" }).waitFor();
    // Inspect an agent with connections on many pages. Neither scrolling to
    // a result nor a hidden accessibility label may push its pane away.
    await page.setViewportSize({ width: 320, height: 555 });
    const connections = id("inspect-connections:operator-520");
    await connections.waitFor();
    await connections.evaluate(node => node.scrollIntoView({ block: "start" }));
    assert.equal(await connections.evaluate(node => node.closest(".pane").scrollTop), 0);
    assert.equal(await connections.locator(".agent-connections__peer").count(), 16);
    assert.equal(await id("inspect-ego-graph").count(), 0);
    await connections.getByTestId("connections-search").fill("transfer 519");
    await connections.getByRole("button", { name: "Map this connection" }).click();
    await id("inspect-ego-node:operator-519").waitFor();
    assert.equal(await connections.locator(".agent-connections__peer").count(), 1);
    assert.equal(await connections.evaluate(node => node.closest(".pane").scrollTop), 0);
    await page.setViewportSize({ width: 390, height: 812 });
    await page.locator(".pane.is-focused .pane__close").click();
    assert.equal(await id("health-search").inputValue(), "transfer 520");
    assert.ok(await worker.evaluate(node => document.activeElement === node));
    // Review must reveal the exact request, including if filtering hid it
    // and it is far outside the first page. Navigation closes a phone drawer
    // without stealing focus from the destination.
    await id("signals-rail-collapse-toggle").click();
    const search = id("signals-search");
    await search.waitFor();
    assert.ok(await page.locator(".signal").count() < 30);
    await search.press("ArrowDown");
    await page.keyboard.press("End");
    await page.waitForFunction(() => {
      const row = document.activeElement?.closest(".signal");
      return row && row.getAttribute("aria-posinset") === row.getAttribute("aria-setsize");
    });
    await page.getByRole("button", { name: "Back to latest" }).click();
    await page.waitForFunction(() => document.activeElement?.closest(".signal")?.getAttribute("aria-posinset") === "1");
    await search.fill("transfer 520");
    await id("signal-review:review-520").tap();
    const waitForCard = async () => {
      await page.waitForFunction(() => document.activeElement?.dataset.approvalId === "review-520");
      assert.ok(await page.locator("[data-approval-id]").count() <= 12);
      assert.equal(await id("gating-search").inputValue(), "");
    };
    await waitForCard();
    await id("gating-search").fill("reviewer 1");
    assert.equal(await id("gating-pending:review-520").count(), 0);
    await id("signals-rail-collapse-toggle").click();
    await search.fill("transfer 520");
    await search.press("ArrowDown");
    await page.keyboard.press("Enter");
    await waitForCard();

    // The last mark in the strip is older than the first page of deliveries.
    await page.setViewportSize({ width: 1620, height: 940 });
    await id("nav:routing").click();
    await id("routing-fold:identity").locator("button").click();
    await page.getByLabel("Select range of route rows").selectOption("21");
    await page.waitForFunction(() => document.querySelectorAll("[data-route-key]").length === 16);
    await id("routing-search").fill("transfer 520");
    await page.waitForFunction(() => document.querySelectorAll("[data-route-key]").length === 1);
    await page.setViewportSize({ width: 320, height: 555 });
    await id("routing-delivery:delivery-15").press("Enter");
    await page.waitForFunction(() => document.activeElement?.dataset.testid === "routing-drawer-delivery:delivery-15");
    await id("routing-drawer-back").tap();
    await page.waitForFunction(() => document.activeElement?.dataset.testid === "routing-delivery:delivery-15");
  }, { hasTouch: true });
}

async function runActivityWindowProof({ withWorkbench }) {
  const identity = i => "station-" + i;
  const extraSidebarAgents = [0, 1, 2].map(i => ({
    member_id: identity(i), identity: identity(i), agent_id: identity(i), kind: "identity",
    label: "Station " + i, state: "active", group: "Team", addressable: true, affordances: { can_send_message: true },
  }));
  const time = Math.max(Date.now() - 10_000, new Date().setHours(0, 0, 0, 0));
  const history = Object.fromEntries(extraSidebarAgents.map(({ identity }, agent) => [identity,
    Array.from({ length: 400 }, (_, i) => {
      const n = 3 * i + agent;
      const label = (i % 5 ? "Toronto" : "Oslo") + " shipment " + n + " with delivery instructions and feedback.";
      return {
        id: "shipment-" + n, identity, timestamp_ms: time + n, cursor: "console:" + (i + 1),
        kind: i % 2 ? "interaction_complete" : "user_input", payload: i % 2 ? { result: label } : { content: label },
        session_id: identity, run_id: "run-" + agent + "-" + Math.floor(i / 2),
        interaction_id: "turn-" + agent + "-" + Math.floor(i / 2),
      };
    }),
  ]));
  const wide = { width: 1440, height: 860 };
  await withWorkbench(wide, { extraSidebarAgents, timelineFramesByIdentity: history, holdTimelineStream: true }, async (page, server) => {
    for (const panel of ["logs", "timeline"]) {
      await page.getByTestId("nav:" + panel).click();
      await page.getByTestId(panel + "-summary").getByText(/1,?200 events/).waitFor();
      const list = page.locator(panel === "logs" ? ".logs__stream" : ".today__story");
      const search = page.getByTestId(panel + "-search");
      const scroller = panel === "logs" ? list : page.locator(".today .cc-drawer-layout__main");
      if (panel === "logs") {
        // With the sidebar open this leaves a 340 px wide, very short pane.
        // Keep the first events and the rightmost severity count on screen.
        await page.setViewportSize({ width: 560, height: 320 });
        const visibleFeed = () => list.evaluate(node => {
          const panel = node.closest(".logs").getBoundingClientRect();
          return Math.min(innerHeight, panel.bottom) - node.getBoundingClientRect().top;
        });
        const chart = page.getByTestId("logs-severity-strip");
        await page.getByRole("button", { name: "Show chart" }).click();
        const plot = chart.locator("svg").first();
        await plot.press("Home");
        await plot.press("Space");
        await page.getByTestId("logs-range").waitFor();
        assert.ok(await visibleFeed() >= 28, "include a matching row below the chart");
        await page.getByRole("button", { name: "Hide chart" }).click();
        await chart.waitFor({ state: "hidden" });
        assert.ok(await visibleFeed() >= 60, "show the filtered stream beneath the controls");
        await page.getByRole("button", { name: /Clear the time range/ }).click();
        await page.getByTestId("logs-range").waitFor({ state: "detached" });
      }
      await page.setViewportSize({ width: 320, height: 550 });
      if (panel === "logs") {
        const chips = page.locator(".logs__toolbar .cc-filterbar__chips");
        assert.ok(await chips.evaluate(node => node.scrollWidth <= node.clientWidth + 1));
      } else {
        const filters = page.locator(".today__filters");
        const chips = filters.locator(".cc-filterbar__chips");
        const next = filters.getByRole("button", { name: "Show next filters" });
        await next.waitFor();
        const all = filters.locator(".cc-filter-chip").first();
        const seen = new Set();
        for (let i = 0; i < 6; i++) {
          const visible = await chips.evaluate(strip => {
            const box = strip.getBoundingClientRect();
            const left = box.left + (strip.hasAttribute("data-fade-start") ? 24 : 0);
            const right = box.right - (strip.hasAttribute("data-fade-end") ? 24 : 0);
            return Array.from(strip.children).flatMap((node, index) => {
              const chip = node.getBoundingClientRect();
              return chip.left >= left - 1 && chip.right <= right + 1 ? [index] : [];
            });
          });
          visible.forEach(index => seen.add(index));
          if (!await next.isVisible()) break;
          await next.click();
          await chips.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
        }
        assert.equal(seen.size, await filters.locator(".cc-filter-chip").count());
        assert.equal(await all.getAttribute("aria-pressed"), "true");
      }
      await scroller.evaluate(node => { node.scrollTop = node.scrollHeight; });
      await list.getByText(/Oslo shipment 0 /).first().waitFor();
      await page.waitForFunction(selector => {
        const node = document.querySelector(selector);
        return node.scrollTop > 1000 && node.scrollHeight - node.clientHeight - node.scrollTop <= 1;
      }, panel === "logs" ? ".logs__stream" : ".today .cc-drawer-layout__main");
      assert.ok(await list.locator("[data-virtual-key]").count() < 90);
      await search.fill("Oslo");
      await list.getByText(/Oslo shipment 1187 /).first().waitFor();
      const visible = await list.getByText(/Oslo shipment 1187 /).first().evaluate(node => {
        const rect = node.getBoundingClientRect();
        const header = document.querySelector(".logs__toolbar, .today__filters").getBoundingClientRect();
        const clear = document.querySelector(".cc-filterbar__clear").getBoundingClientRect();
        return rect.top >= header.bottom - 1 && rect.top < innerHeight && clear.top >= header.top && clear.bottom <= header.bottom;
      });
      assert.ok(visible, panel + " should keep the newest match and Clear visible");
      await search.fill("No such city");
      await list.locator(".cc-panel-empty").waitFor();
      await search.press("Escape");
      await list.locator("[data-virtual-key]").first().waitFor();
      await page.setViewportSize(wide);
    }

    // A burst larger than the virtual window must not unmount the event
    // being read. Hold its offset below the filters as the chart folds.
    const stream = page.locator(".today .cc-drawer-layout__main");
    const reading = focus => stream.evaluate((node, focus) => {
      const top = Math.max(node.getBoundingClientRect().top, node.querySelector(".today__filters").getBoundingClientRect().bottom);
      const event = focus
        ? [...node.querySelectorAll(".today__row")].find(row => row.getBoundingClientRect().top >= top + 8)
        : document.activeElement?.closest(".today__row");
      if (focus) event?.querySelector("button")?.focus({ preventScroll: true });
      return event && { key: event.dataset.virtualKey, y: Math.round(event.getBoundingClientRect().top - top) };
    }, focus);
    await stream.evaluate(node => { node.scrollTop = 5300; });
    await page.waitForFunction(() => {
      const story = document.querySelector(".today__story");
      return story?.querySelector('[role="list"] > [aria-hidden="true"]')?.offsetHeight > 3000 &&
        story.querySelector(".today__row") !== null;
    });
    const anchor = await reading(true);
    assert.ok(anchor?.key);
    const arrivals = Array.from({ length: 105 }, (_, i) => ({
      ...history[identity(i % 3)][0], id: "arrival-" + i, cursor: "console:" + (2000 + i),
      interaction_id: "arrival-" + i, run_id: "arrival-" + i, timestamp_ms: time + 3000 + i,
      payload: { content: "Update on shipment " + i },
    }));
    assert.ok(server.emitTimelineStreamFrames(arrivals) > 0);
    await page.getByTestId("timeline-summary").getByText(/1,?305 events/).waitFor();
    assert.deepEqual(await reading(false), anchor);
    await page.setViewportSize({ width: wide.width, height: 385 });
    await page.getByTestId("timeline-event-type").waitFor();
    await stream.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.deepEqual(await reading(false), anchor);
  }, { isMobile: true, hasTouch: true });
}

module.exports = { scenarios: [
  { id: "large-colony", family: "console", backend: "mock", run: runLargeColonyProof },
  { id: "activity-window", family: "console", backend: "mock", run: runActivityWindowProof },
] };
