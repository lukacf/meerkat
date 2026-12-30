const assert = require("node:assert/strict");

async function runConsoleRecoveryProof({ withWorkbench, openSidebarAgentChat }) {
  await withWorkbench({ width: 1280, height: 800 }, { includeLifecycleActions: true }, async page => {
    // A failed script download must leave a way to retry even before
    // React can mount. The next request receives the real app bundle.
    await page.route("**/console/assets/console-app.js*", route => route.abort(), { times: 1 });
    await page.reload();
    const reload = page.getByRole("link", { name: "Reload" });
    await reload.waitFor();
    const path = "**/console/experience";
    await page.route(path, route => route.fulfill({ status: 503, body: "Unavailable" }));
    await reload.click();
    const retry = page.getByRole("button", { name: "Try again" });
    await retry.waitFor();
    await page.getByText("Technical details", { exact: true }).click();
    await page.getByTestId("console-error").getByText(/503/).waitFor();
    await page.unroute(path);
    await page.route(path, async route => {
      const response = await route.fetch();
      const data = await response.json();
      const labels = ["All signals", "Needs attention", "Critical", "Watching", "Approvals"];
      const presets = labels.map((label, index) => ({ id: "p" + index, label }));
      data.console_config = { ...data.console_config, rail: { filter_presets: presets } };
      await route.fulfill({ response, json: data });
    });
    await retry.press("Enter");
    await page.getByTestId("mkdock").waitFor();
    assert.equal(await page.getByTestId("console-error").count(), 0);

    const handle = page.getByRole("separator", { name: "Resize signals rail" });
    await handle.press("Home");
    const rail = page.getByTestId("signals-rail");
    const pulse = rail.getByTestId("signals-pulse").locator("svg");
    const presets = rail.getByRole("group", { name: "Show signals" });
    assert.ok(await pulse.evaluate(svg => {
      const box = svg.getBoundingClientRect();
      const row = svg.closest(".rail__pulse").getBoundingClientRect();
      return box.left >= row.left && box.right <= row.right;
    }));
    assert.equal(await presets.getAttribute("data-fade-end"), "");
    await rail.getByRole("button", { name: "Show next filters" }).click();
    await rail.locator(".rail__filters[data-fade-start]").waitFor();
    await rail.getByRole("button", { name: "Show previous filters" }).click();
    await page.waitForFunction(() => document.querySelector(".rail__filters")?.scrollLeft <= 1);
    await presets.hover();
    await page.mouse.wheel(0, 1000);
    await rail.locator(".rail__filters[data-fade-start]:not([data-fade-end])").waitFor();
    const last = page.getByTestId("signals-filter:p4");
    await last.click();
    assert.equal(await last.getAttribute("aria-pressed"), "true");
    await handle.press("End");
    await page.waitForFunction(() => {
      const spark = document.querySelector(".rail__pulse svg");
      return spark && spark.getBoundingClientRect().width > 320;
    });

    // A long action error must be readable from its first line to its last,
    // with the dismiss button in view and focus restored to the caller.
    await openSidebarAgentChat(page, "Identity Example");
    await page.route("**/console/rpc", async route => {
      const { id, method } = route.request().postDataJSON();
      if (method !== "meta/respawn") return route.continue();
      await route.fulfill({ json: { jsonrpc: "2.0", id, error: {
        code: -32010, message: "Cannot restart. " + "Waiting for the previous session. ".repeat(35) + "Please retry.",
      } } });
    });
    const menu = page.getByTestId("conv-menu");
    await menu.click();
    await page.getByTestId("conv-action:respawn").click();
    await page.getByTestId("conv-confirm-accept:respawn").click();
    const dismiss = page.getByTestId("console-action-error-dismiss");
    await dismiss.waitFor();
    await page.setViewportSize({ width: 320, height: 550 });
    const message = page.getByTestId("console-action-error").locator("span").first();
    assert.ok(await message.evaluate(node => node.getBoundingClientRect().top >= 0));
    await message.evaluate(node => node.closest(".meta-notices").scrollTop = 10000);
    assert.ok(await message.evaluate(node =>
      node.getBoundingClientRect().bottom <= node.closest(".meta-notices").getBoundingClientRect().bottom + 1));
    assert.ok(await dismiss.evaluate(node => node.getBoundingClientRect().top >= 0));
    await menu.focus();
    await dismiss.press("Enter");
    assert.ok(await menu.evaluate(node => document.activeElement === node));

    // The automatic retry should recover, too, without a click or a reload.
    await page.route(path, route => route.fulfill({ status: 503, body: "Unavailable" }), { times: 1 });
    await page.reload();
    await retry.waitFor();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await page.getByTestId("mkdock").waitFor({ timeout: 5000 });
    assert.equal(await page.getByTestId("console-error").count(), 0);
  });
}

async function runCompactSchedulesProof({ withWorkbench }) {
  const schedules = Array.from({ length: 14 }, (_, i) => {
    // Twelve coincide, two have an hour of their own.
    const hours = i === 1 ? 2 : i === 13 ? 3 : 1;
    const due = new Date(Date.now() + hours * 3_600_000).toISOString();
    return {
      schedule_id: `schedule-${i}`, identity: "identity:luka", name: `Weekly review ${i + 1}`,
      content: "Review the outstanding tickets", phase: "active", revision: 1,
      trigger: { type: "once", due_at_utc: due }, next_due_at_utc: due,
    };
  });
  await withWorkbench({ width: 320, height: 812 }, { schedules }, async page => {
    await page.getByTestId("sidebar-collapse-toggle").click();
    await page.getByTestId("nav:schedules").click();
    const layout = page.getByTestId("schedules-layout");
    const list = layout.locator(".cc-drawer-layout__main");
    const week = page.getByTestId("schedules-view:week");
    const fits = () => list.evaluate(node => node.scrollWidth <= node.clientWidth + 1);
    // The menu should fit beside the view switch, even while the
    // full-width editor replaces the list and its summary toggle.
    const oneRow = () => week.evaluate(button => {
      const menu = button.closest(".cc-panel-head").querySelector('[data-testid="schedules-menu"]');
      const row = button.getBoundingClientRect();
      const more = menu.getBoundingClientRect();
      return more.top < row.bottom && more.bottom > row.top && more.right <= innerWidth;
    });
    await layout.locator(".cc-agenda__row").first().waitFor();
    assert.ok(await oneRow(), "the touch toolbar fits in portrait");
    const summary = page.getByRole("button", { name: "Show summary" });
    await summary.tap();
    await page.getByTestId("schedules-glance").waitFor();
    await page.getByRole("button", { name: "Hide summary" }).tap();
    assert.ok(await fits());
    await week.click();
    const chart = layout.locator(".cc-heat__svg");
    await chart.waitFor();
    await page.waitForFunction(() => {
      const row = document.querySelector(".cc-heat__box");
      return row && row.scrollWidth <= row.clientWidth + 1;
    });
    assert.ok(await fits());
    await chart.focus();
    await chart.press("Home");
    await chart.press("ArrowRight");
    await chart.press("ArrowDown");
    const tip = layout.locator(".cc-chart-tip");
    assert.match(await tip.innerText(), /01:00/);
    await layout.locator(".cc-heat__cell").last().hover();
    assert.match(await tip.innerText(), /23:00/);
    const hour = page.getByTestId("schedules-hour");
    const firstJob = page.getByTestId("schedules-hour-job:schedule-0");
    await firstJob.waitFor();
    await chart.press("Enter");
    await hour.getByText("No runs planned for this hour.").waitFor();
    await layout.locator('.cc-heat__cell:not([data-level="0"])').first().tap();
    await firstJob.waitFor();
    await hour.getByLabel("Next scheduled hour").click();
    const nextJob = page.getByTestId("schedules-hour-job:schedule-1");
    await nextJob.press("Enter");
    await page.getByTestId("schedules-detail:schedule-1").waitFor();
    await page.keyboard.press("Escape");
    await nextJob.waitFor();
    assert.equal(await nextJob.evaluate(node => document.activeElement === node), true);
    const peak = hour.getByRole("button", { name: "Busiest hour" });
    await peak.press("Enter");
    await firstJob.waitFor();
    assert.equal(await peak.evaluate(node => document.activeElement === node), true);
    const jobs = hour.locator(".schedules__hour-job");
    const visibleJob = () => hour.evaluate(section => {
      const job = document.activeElement;
      const list = section.closest(".cc-drawer-layout__main");
      const head = section.querySelector(".schedules__hour-head");
      const bounds = job.getBoundingClientRect();
      return job.matches(".schedules__hour-job")
        && bounds.top >= head.getBoundingClientRect().bottom - 1
        && bounds.bottom <= list.getBoundingClientRect().bottom + 1;
    });
    assert.equal(await jobs.count(), 8);
    await jobs.last().focus();
    for (let i = 0; i < 7; i++) {
      await page.keyboard.press("Shift+Tab");
      assert.ok(await visibleJob(), "focus clears the sticky hour controls");
    }
    await jobs.last().focus();
    await hour.getByLabel("Next schedules in this hour").tap();
    assert.equal(await jobs.count(), 4);
    assert.ok(await hour.evaluate(section =>
      section.querySelector(".schedules__hour-job").getBoundingClientRect().top
        >= section.querySelector(".schedules__hour-head").getBoundingClientRect().bottom - 1
    ), "the next page starts with its first schedule");
    assert.ok(await fits());

    await page.getByTestId("schedules-view:list").click();
    const last = list.locator(".cc-entity__hit").last();
    await last.scrollIntoViewIfNeeded();
    assert.ok(await fits());
    assert.ok((await last.boundingBox()).width > 100);
    const top = await list.evaluate(node => node.scrollTop);
    assert.ok(top > 0);
    for (const close of ["schedules-drawer-back", "schedules-drawer-close", "Escape"]) {
      await last.press("Enter");
      await layout.getByRole("heading", { name: "Weekly review 14" }).waitFor();
      assert.equal(await page.getByTestId("schedules-glance").isVisible(), false);
      if (close === "Escape") await page.keyboard.press("Escape");
      else await page.getByTestId(close).click();
      await last.waitFor();
      assert.equal(await last.evaluate(node => node === document.activeElement), true);
      assert.equal(await list.evaluate(node => node.scrollTop), top);
    }

    await page.setViewportSize({ width: 320, height: 550 });
    await page.getByRole("button", { name: "Show summary" }).waitFor();
    assert.ok(await oneRow(), "compact schedule actions fit on a single row");
    await page.getByTestId("schedules-new-tool").click();
    await page.getByTestId("schedule-form-save").waitFor();
    assert.ok(await oneRow(), "the drawer reclaims the hidden summary space");
    const message = page.getByTestId("schedule-form-content");
    await page.getByTestId("schedule-form-save").click();
    assert.ok(await message.evaluate(field => {
      const error = document.getElementById(field.getAttribute("aria-describedby"));
      const drawer = field.closest(".cc-drawer");
      const top = drawer.hasAttribute("data-pinned-heading")
        ? drawer.querySelector("header").getBoundingClientRect().bottom
        : drawer.getBoundingClientRect().top;
      return document.activeElement === field && error
        && field.closest("label").getBoundingClientRect().top >= top
        && error.getBoundingClientRect().bottom <= drawer.getBoundingClientRect().bottom;
    }), "the label, focused message and error are all in the drawer's reading area");
    await page.getByTestId("schedule-form-timing").selectOption("daily");
    const days = page.locator('[data-testid^="schedule-form-day:"]');
    assert.equal(await days.count(), 7);
    assert.ok(await days.evaluateAll(inputs =>
      new Set(inputs.map(input => Math.round(input.getBoundingClientRect().top))).size === 1));
    await page.setViewportSize({ width: 320, height: 812 });
    assert.ok(await oneRow(), "the drawer keeps its tools in a row in portrait");
  }, { hasTouch: true, timezoneId: "UTC" });
}

async function runCompactWorkbenchProof({ withWorkbench }) {
  const extraSidebarAgents = Array.from({ length: 60 }, (_, i) => ({
    member_id: `agent-${i}`, identity: `agent-${i}`, agent_id: `agent-${i}`,
    kind: "identity", label: `Reviewer ${i}`, state: "active", group: "Team",
    addressable: true, affordances: { can_send_message: true },
  }));
  await withWorkbench({ width: 390, height: 812 }, { extraSidebarAgents }, async page => {
    const nav = page.getByTestId("sidebar-collapse-toggle");
    const rail = page.getByTestId("signals-rail-collapse-toggle");
    const list = page.getByTestId("sidebar-agent-list");
    const main = page.getByRole("main");
    assert.ok((await main.boundingBox()).width >= 380);
    const team = page.getByRole("button", { name: /^Team details,/ });
    await team.tap();
    const details = page.getByRole("dialog", { name: "Team details" });
    assert.ok(await details.evaluate(box =>
      box.getBoundingClientRect().right <= innerWidth && box.contains(document.activeElement)));
    await page.keyboard.press("Escape");
    assert.ok(await team.evaluate(button => button === document.activeElement));
    // A first visit on a phone keeps navigation closed. The quiet timeline
    // should still let the operator find and open an agent without a detour.
    await page.getByTestId("timeline-view:1h").click();
    await page.getByRole("button", { name: "Show full day" }).click();
    await page.getByRole("button", { name: "Browse agents" }).click();
    const finder = page.getByRole("combobox", { name: "Find an agent" });
    assert.equal(await page.locator('[data-testid^="pane-menu-view:"]').count(), 0);
    await finder.fill("Identity Example");
    await finder.press("Enter");
    await page.getByTestId("chat-composer:identity:luka").waitFor();
    assert.equal(await nav.getAttribute("aria-expanded"), "false");
    await nav.click();
    assert.equal(await nav.getAttribute("aria-expanded"), "true");
    assert.equal(await page.locator("main").evaluate(node => node.inert), true);
    const search = page.getByTestId("sidebar-search");
    assert.ok(await search.evaluate(node => parseFloat(getComputedStyle(node).fontSize) >= 16));
    assert.ok(await page.locator(".sidebar__navlist").evaluate(node => node.scrollHeight <= node.clientHeight));
    const views = page.locator(".sidebar__navitem");
    await views.first().focus();
    await page.keyboard.press("ArrowRight");
    assert.ok(await views.nth(1).evaluate(node => document.activeElement === node));
    await page.keyboard.press("ArrowDown");
    assert.ok(await views.nth(3).evaluate(node => document.activeElement === node));
    await page.keyboard.press("Home");
    assert.ok(await views.first().evaluate(node => document.activeElement === node));
    const grip = page.locator(".agent__grip").first();
    assert.ok(await grip.evaluate(node => {
      const row = node.closest(".agent-row");
      const pin = row.querySelector(".agent__pin");
      const mark = row.querySelector(".agent__mark, .agent__dot");
      return getComputedStyle(pin).opacity === "1" && node.getBoundingClientRect().right <= mark.getBoundingClientRect().left;
    }));
    await search.press("ArrowDown");
    assert.ok(await list.locator(".agent:focus").count());
    // End must mount and focus a row that was far outside the virtual window.
    await page.keyboard.press("End");
    await page.waitForFunction(() => {
      const list = document.querySelector(".sidebar__virtual-list");
      return list.scrollTop > 1000 && document.activeElement === list.querySelector(".sidebar__virtual-row:last-child .agent");
    });
    await page.keyboard.press("Home");
    await page.waitForFunction(() => {
      const list = document.querySelector(".sidebar__virtual-list");
      return list.scrollTop === 0 && list.querySelector(".sidebar__virtual-row")?.contains(document.activeElement);
    });
    await page.keyboard.press("End");
    await page.waitForFunction(() => {
      const list = document.querySelector(".sidebar__virtual-list");
      const last = [...list.querySelectorAll(".agent")].at(-1)?.getBoundingClientRect();
      return last && last.bottom > list.getBoundingClientRect().bottom - 80;
    });
    const end = await list.evaluate(node => node.scrollTop);
    assert.ok(end > 1000);
    await page.keyboard.press("Escape");
    assert.equal(await nav.evaluate(node => node === document.activeElement), true);
    await nav.click();
    assert.equal(await list.evaluate(node => node.scrollTop), end);
    await page.getByTestId("nav:routing").click();
    await main.waitFor();
    const route = page.getByTestId("routing-route:route-control-1");
    assert.ok((await route.boundingBox()).width > 0);
    await rail.click();
    await page.getByTestId("signal-review:gate-control-1").click();
    await main.waitFor();
    assert.equal(await rail.getAttribute("aria-expanded"), "false");
    await page.setViewportSize({ width: 780, height: 360 });
    await page.getByTestId("nav:roster").click();
    const summary = page.getByRole("button", { name: "Show summary" });
    await summary.waitFor();
    const rows = page.locator(".roster__layout");
    assert.ok((await rows.boundingBox()).height >= 160);
    // At short heights, the summary trigger shares the heading row
    // with the view controls. Test the actual reading area, not just
    // the height of a scrollport extending past the bottom of the pane.
    assert.ok(await summary.evaluate(button => {
      const row = button.closest(".cc-panel").querySelector(".cc-panel-head").getBoundingClientRect();
      const bounds = button.getBoundingClientRect();
      return bounds.y >= row.y && bounds.bottom <= row.bottom
        && button.contains(document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2));
    }));
    assert.ok(await rows.evaluate(list =>
      list.closest(".cc-panel").getBoundingClientRect().bottom - list.getBoundingClientRect().top >= 120));
    await summary.click();
    await page.getByRole("button", { name: "Hide summary" }).click();
    assert.ok((await rows.boundingBox()).height >= 160);

    const display = page.getByTestId("display-options");
    const shell = page.getByTestId("meerkat-console");
    await display.tap();
    assert.ok(await page.getByTestId("display-options-popover").evaluate(menu =>
      menu.scrollHeight <= menu.clientHeight + 1 &&
      menu.getBoundingClientRect().bottom <= innerHeight &&
      [...menu.querySelectorAll("button")].every(button => button.scrollWidth <= button.clientWidth + 1)));
    await page.getByTestId("display-motion:reduced").tap();
    await page.getByTestId("display-style:terminal").tap();
    assert.equal(await shell.getAttribute("data-cc-variant"), "terminal");
    assert.ok(await page.getByTestId("meta-topbar").evaluate(bar =>
      bar.clientHeight <= 42 &&
      [...bar.querySelectorAll(".meta-topbar__brand span:last-child, .meta-topbar__team-name, .meta-topbar__env .cc-chip, .cc-transport-status__label")]
        .every(label => label.scrollWidth <= label.clientWidth + 1)));
    assert.ok(await shell.evaluate(node => node.classList.contains("reduced-motion")));
    await page.getByTestId("display-reset").tap();
    await page.waitForFunction(() => document.activeElement?.matches('[data-testid^="display-theme:"]'));
    assert.equal(await shell.getAttribute("data-cc-variant"), "rams");
    assert.ok(await shell.evaluate(node => !node.classList.contains("reduced-motion")));
    await page.keyboard.press("Escape");
    assert.ok(await display.evaluate(node => node === document.activeElement));

    await page.setViewportSize({ width: 1366, height: 812 });
    await page.getByTestId("resize:activity").waitFor();
    assert.equal(await nav.getAttribute("aria-expanded"), "true");
    assert.equal(await rail.getAttribute("aria-expanded"), "true");

    const title = page.locator(".pane__title").first();
    await title.tap();
    const picker = page.getByTestId("pane-menu-search");
    const results = page.getByRole("listbox", { name: "Views and agents" });
    await picker.press("End");
    const selected = results.getByRole("option", { selected: true });
    assert.equal(await selected.getAttribute("aria-posinset"), await selected.getAttribute("aria-setsize"));
    assert.ok((await results.getByRole("option").count()) < 36);
    await page.setViewportSize({ width: 390, height: 480 });
    await page.waitForFunction(() => {
      const item = document.querySelector('.pane-menu__item[aria-selected="true"]');
      const list = document.querySelector(".pane-menu__list");
      return item && list && item.getBoundingClientRect().bottom <= list.getBoundingClientRect().bottom;
    });
    await picker.press("Home");
    assert.equal(await selected.getAttribute("aria-posinset"), "1");
    await picker.press("Escape");
    assert.ok(await title.evaluate(node => node === document.activeElement));
  }, { isMobile: true, hasTouch: true });
}

async function runWorkspaceKeyboardProof({ withWorkbench }) {
  await withWorkbench({ width: 1440, height: 860 }, {}, async page => {
    const resize = page.getByRole("separator", { name: "Resize sidebar" });
    const width = () => page.getByTestId("sidebar-root").evaluate(node => node.offsetWidth);
    await page.keyboard.press("Tab");
    assert.ok(await page.getByText("Skip to workspace").evaluate(node => node === document.activeElement));
    await page.keyboard.press("Enter");
    assert.ok(await page.getByRole("main").evaluate(node => node === document.activeElement));

    const start = await width();
    await resize.press("ArrowRight");
    assert.equal(await width(), start + 10);
    await resize.press("Shift+ArrowLeft");
    assert.equal(await width(), start - 30);
    await resize.dblclick();
    assert.equal(await width(), start);
    const grip = await resize.boundingBox();
    const dragFrom = grip.x + grip.width / 2;
    await page.mouse.move(dragFrom, grip.y + 120);
    await page.mouse.down();
    await page.mouse.move(dragFrom + 48, grip.y + 120, { steps: 4 });
    assert.equal(await width(), start + 48);
    await page.mouse.up();
    await page.reload();
    await resize.waitFor();
    assert.equal(await width(), start + 48);
    await resize.dblclick();
    assert.equal(await width(), start);

    const add = page.getByTestId("wstab-add");
    await page.setViewportSize({ width: 390, height: 760 });
    for (let i = 0; i < 6; i++) await add.click();
    const tabs = page.getByRole("tablist", { name: "Workspaces" }).getByRole("tab");
    assert.equal(await tabs.count(), 7);
    await tabs.last().press("Home");
    assert.equal(await tabs.first().getAttribute("aria-selected"), "true");
    await page.keyboard.press("End");
    await page.keyboard.press("Delete");
    assert.equal(await tabs.count(), 6);
    assert.ok(await tabs.last().evaluate(node => {
      const box = node.getBoundingClientRect();
      return node === document.activeElement && box.left >= 0 && box.right <= innerWidth;
    }));
    await page.getByRole("button", { name: "Browse views and agents" }).click();
    const picker = page.getByTestId("pane-menu-search");
    await picker.fill("Identity Example");
    await picker.press("Enter");
    const input = page.getByTestId("chat-composer:identity:luka").filter({ visible: true });
    await input.fill("Keep this draft");
    await input.press("Control+k");
    assert.equal(await picker.count(), 0, "picker shortcuts leave editable controls alone");
    await input.fill("Keep this draft");
    const title = page.locator(".pane.is-focused .pane__title");
    await title.press("Control+k");
    await picker.waitFor();
    await picker.press("Escape");
    assert.ok(await title.evaluate(node => node === document.activeElement));
    await page.getByRole("button", { name: "Split right" }).click();
    await page.getByRole("button", { name: "Previous pane" }).click();
    assert.equal(await input.inputValue(), "Keep this draft");
    await page.setViewportSize({ width: 1440, height: 860 });
    const columns = page.getByRole("separator", { name: "Resize columns" });
    await columns.press("ArrowRight");
    assert.ok(Number(await columns.getAttribute("aria-valuenow")) > 50);
    assert.ok(await page.locator(".dock").evaluate(node => node.scrollWidth === node.clientWidth));

    // Maximizing is temporary. Neither the pane nor the other column
    // should unmount when the workspace grows to fill the shell.
    const chatPane = page.locator(".pane").first();
    const chatInput = chatPane.getByTestId("chat-composer:identity:luka");
    const editor = await chatInput.elementHandle();
    const ratio = await columns.getAttribute("aria-valuenow");
    await chatPane.getByRole("button", { name: "Maximize pane" }).click();
    const restore = chatPane.getByRole("button", { name: "Restore layout" });
    await restore.waitFor();
    assert.equal(await page.locator(".pane:visible").count(), 1);
    assert.equal(await page.getByTestId("sidebar-root").isVisible(), false);
    assert.equal(await page.getByTestId("signals-rail").isVisible(), false);
    assert.ok((await chatPane.boundingBox()).width >= 1438);
    await restore.click();
    await columns.waitFor();
    assert.equal(await columns.getAttribute("aria-valuenow"), ratio);
    assert.equal(await page.locator(".pane:visible").count(), 2);
    assert.ok(await chatInput.evaluate((node, before) => node === before, editor));
    assert.equal(await chatInput.inputValue(), "Keep this draft");
    await title.press("Control+Shift+Enter");
    await restore.waitFor();
    await title.press("Escape");
    await columns.waitFor();
    // The divider reappears before ResizeObserver updates the split slots.
    // Measure only once the second slot reaches the restored dock edge.
    await page.waitForFunction(() => {
      const dock = document.querySelector(".dock__surface");
      const slots = dock?.querySelectorAll(":scope > .dock__slot");
      if (slots?.length !== 2) return false;
      const right = slots[1].getBoundingClientRect().right;
      return Math.abs(right - dock.getBoundingClientRect().right) < 1;
    });
    await editor.dispose();

    // Nest a horizontal divider in the second column. Resizing and
    // closing it must leave the other column and its draft intact.
    const first = await chatPane.boundingBox();
    const other = page.locator(".pane").nth(1);
    await other.locator(".pane__bar").hover();
    await other.getByRole("button", { name: "Split down" }).click();
    const rows = page.getByRole("separator", { name: "Resize rows" });
    await rows.press("End");
    assert.equal(await page.locator(".pane:visible").count(), 3);
    const resized = await chatPane.boundingBox();
    assert.ok(Math.abs(first.width - resized.width) < 1 && Math.abs(first.height - resized.height) < 1);
    await page.locator(".pane.is-focused .pane__close").click();
    await rows.waitFor({ state: "detached" });
    assert.equal(await chatPane.getByTestId("chat-composer:identity:luka").inputValue(), "Keep this draft");
    await chatPane.locator(".pane__bar").click({ position: { x: 5, y: 5 } });

    // Forced colors discard background fills and box shadows. Focus, the
    // currently selected row, and status shapes must still be distinguishable.
    await page.emulateMedia({ forcedColors: "active", reducedMotion: "reduce" });
    await columns.press("ArrowLeft");
    assert.ok(await columns.evaluate(node => node.matches(":focus-visible") && getComputedStyle(node).outlineStyle !== "none"));
    await title.press("Control+k");
    await picker.press("ArrowDown");
    const option = page.getByRole("option", { selected: true });
    assert.ok(await option.evaluate(node => getComputedStyle(node).outlineStyle !== "none"));
    await picker.press("Escape");
    const currentAgent = page.locator('.agent[aria-current="true"]');
    assert.ok(await currentAgent.evaluate(node => {
      const row = getComputedStyle(node);
      const mark = getComputedStyle(node.querySelector(".cc-mark"));
      return row.outlineStyle !== "none" && (mark.borderStyle !== "none" || mark.backgroundColor !== row.backgroundColor);
    }));
  });
}

async function runTopologyViewportProof({ withWorkbench }) {
  const extraSidebarAgents = Array.from({ length: 16 }, (_, i) => ({
    member_id: `agent-${i}`, identity: `agent-${i}`, agent_id: `agent-${i}`,
    kind: "identity", label: `Reviewer ${i}`, state: "active", group: ["Research", "Review", "Support"][i % 3],
    addressable: true, affordances: { can_send_message: true },
  }));
  await withWorkbench({ width: 1280, height: 720 }, { extraSidebarAgents }, async page => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.getByTestId("nav:topology").click();
    const map = page.getByTestId("topology-dense-map");
    const waitForClearNodes = () => page.waitForFunction(() => {
      const element = document.querySelector('[data-testid="topology-dense-map"]');
      if (!element) return false;
      const area = element.getBoundingClientRect();
      const bounds = selector => Array.from(element.querySelectorAll(selector), el => el.getBoundingClientRect());
      const tools = bounds(".cc-viz-legend, .cc-viz-controls, .cc-viz-minimap");
      const marks = bounds("[data-node-id] .cc-viz-glyph");
      return marks.length >= 16 && marks.every(box => {
        const x = box.x + box.width / 2;
        const y = box.y + box.height / 2;
        return x > area.left && x < area.right && y > area.top && y < area.bottom &&
          tools.every(rect => x < rect.left || x > rect.right || y < rect.top || y > rect.bottom);
      });
    }, null, { timeout: 5000 });
    await map.waitFor();
    await waitForClearNodes();
    await page.mouse.move(2, 2);
    assert.ok(await page.getByTestId("topology-refresh").evaluate(button =>
      button.checkVisibility({ checkOpacity: true })),
    "a panel toolbar is visible before hovering over it");
    await page.setViewportSize({ width: 560, height: 460 });
    await page.locator('[data-testid="topology-view:list"][aria-pressed="true"]').waitFor({ timeout: 5000 });
    await page.getByTestId("topology-view:graph").click();
    await page.getByTestId("topology-zoom:fit").press("Enter");
    await waitForClearNodes();
    assert.equal(await page.getByTestId("topology-zoom:minimap").count(), 0);
    const legend = page.getByTestId("topology-legend");
    await legend.getByRole("button", { name: "Legend" }).click();
    await legend.getByRole("button", { name: /collapse legend/i }).click();

    // Without a topology query the map reads membership from experience.
    // A failed refresh keeps the last roster. Retry must fetch the new one
    // even if no member event arrives and the next poll is still far away.
    const leaving = map.locator('[data-node-id="agent-15"]');
    await leaving.waitFor({ timeout: 3000 });
    const path = "**/console/experience";
    await page.route(path, route => route.fulfill({ status: 503, body: "Unavailable" }));
    await page.getByTestId("topology-refresh").click();
    const error = page.getByTestId("topology-error");
    await error.waitFor({ timeout: 3000 });
    assert.ok(await leaving.isVisible());
    extraSidebarAgents.pop();
    await page.unroute(path);
    await page.getByRole("button", { name: "Retry", exact: true }).click();
    await error.waitFor({ state: "hidden", timeout: 3000 });
    await leaving.waitFor({ state: "detached", timeout: 3000 });
  });
}

module.exports = { scenarios: [
  { id: "console-recovery", family: "console", backend: "mock", run: runConsoleRecoveryProof },
  { id: "compact-schedules", family: "console", backend: "mock", run: runCompactSchedulesProof },
  { id: "compact-workbench", family: "console", backend: "mock", run: runCompactWorkbenchProof },
  { id: "workspace-keyboard", family: "console", backend: "mock", run: runWorkspaceKeyboardProof },
  { id: "topology-viewport", family: "topology", backend: "mock", run: runTopologyViewportProof },
] };
