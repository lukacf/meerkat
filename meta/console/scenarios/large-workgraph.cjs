const assert = require("node:assert/strict");
const { largeColonyAgents, checkGlanceMeter } = require("./large-colony-fixture.cjs");

async function runLargeWorkGraphProof({ withWorkbench }) {
  const now = Date.now();
  const agents = largeColonyAgents(now);
  const items = agents.map((agent, i) => ({
    id: "task-" + (i + 1),
    title: (i % 13 === 0 ? "Release " : "Check the transfer manifest ") + (i + 1),
    status: i % 13 === 1 ? "in_progress" : "open",
    owner: { key: { kind: "identity", id: agent.identity }, display_name: agent.label },
    revision: 1, created_at: new Date(now - i * 60000).toISOString(),
  }));
  for (const index of [0, 13]) items[index].title =
    "Audit release dates for deliveries with missing departure times in multiple time zones · #" + (100 + index);
  items[517].title = "Check the overnight transfer manifest with the new carrier, confirm the warehouse address, and attach the updated departure dates for shipment 518";
  const edges = items.flatMap((item, i) => i % 13 === 0 ? [] : [
    { kind: "parent", from_id: item.id, to_id: items[i - i % 13].id },
  ]);
  edges.push(
    { kind: "related", from_id: "task-1", to_id: "task-14" },
    { kind: "derived_from", from_id: "task-3", to_id: "task-24" },
    { kind: "related", from_id: "task-12", to_id: "task-25" },
  );
  await withWorkbench({ width: 1620, height: 940 }, {
    sidebarAgents: agents,
    holdTimelineStream: true,
    workGraphSnapshot: { items, edges, attention: [], captured_at: new Date(now).toISOString(), event_high_water_mark: 1 },
    workGraphEvents: [{ kind: "item_updated", seq: 1, item_id: items[0].id, at: new Date(now).toISOString() }],
  }, async page => {
    const id = name => page.getByTestId(name);
    await id("nav:workgraph").click();
    await id("workgraph-overview").waitFor();
    const sections = id("workgraph-overview").getByRole("heading", { level: 3 });
    assert.equal(await sections.filter({ hasText: /^Linked work/ }).count(), 1);
    assert.equal(await sections.count(), await id("workgraph-overview").getByRole("heading").count());
    assert.equal(await page.locator(".workgraph-row, .workgraph-goal").count(), 0);
    // Keep the activity action beside the view switch, including on a
    // short screen where the overview scrolls with the whole panel.
    const action = id("workgraph-activity-read");
    const showCards = id("workgraph-show-diagram");
    const sameRow = async () => {
      const [a, b] = await Promise.all([action.boundingBox(), showCards.boundingBox()]);
      return a && b && Math.abs(a.y + a.height / 2 - b.y - b.height / 2) < 2;
    };
    assert.ok(await sameRow());
    await page.setViewportSize({ width: 915, height: 412 });
    await page.waitForFunction(() => document.querySelector(".workgraph")?.clientHeight < 340);
    assert.ok(await sameRow());
    assert.ok(await showCards.evaluate(button => button.getBoundingClientRect().bottom <= innerHeight));
    await page.setViewportSize({ width: 1620, height: 940 });
    await page.waitForFunction(() => document.querySelector(".workgraph__measure")?.clientWidth > 900);
    // Long goals can differ only at the end. Use the extra lines, keep
    // the number and align the status bars, even next to a short title.
    const goalsInView = id("workgraph-overview").locator('[data-section="goals"] [data-group]');
    assert.equal(await goalsInView.count(), 12);
    assert.deepEqual(await goalsInView.evaluateAll(nodes => nodes.slice(0, 2).map(node => {
      const row = node.querySelector(".work-map__title");
      const suffix = row.querySelector(".cc-numbered-name > :last-child");
      const box = row.getBoundingClientRect();
      return box.height > 24 && suffix && suffix.getBoundingClientRect().right <= box.right + 1
        ? suffix.textContent : null;
    })), [" · #100", " · #113"]);
    assert.ok(await goalsInView.evaluateAll(nodes => {
      const top = node => node.querySelector(".work-map__bar").getBoundingClientRect().top;
      return Math.abs(top(nodes[0]) - top(nodes[2])) < 1;
    }));
    // Opening on the default Graph is enough. A narrower split should not
    // switch to Outline and discard the page or the open item's return point.
    const outside = page.getByLabel("Select range of items outside these links");
    await outside.selectOption("42");
    const remaining = id("workgraph-overview").locator('[data-section="outside"] [data-item-id]');
    assert.equal(await remaining.count(), 520 - 6 - 42 * 12);
    const last = remaining.last();
    const lastId = await last.getAttribute("data-item-id");
    await page.setViewportSize({ width: 390, height: 760 });
    await page.waitForFunction(() => document.querySelector(".workgraph__measure")?.getBoundingClientRect().width < 400);
    await last.press("Enter");
    await id("workgraph-graph-detail").waitFor();
    await page.keyboard.press("Escape");
    assert.ok(await last.evaluate(el => el === document.activeElement));
    await page.setViewportSize({ width: 1620, height: 940 });
    await page.waitForFunction(() => document.querySelector(".workgraph__measure")?.getBoundingClientRect().width > 900);
    assert.equal(await outside.inputValue(), "42");
    assert.equal(await last.getAttribute("data-item-id"), lastId);
    await id("workgraph-view-toggle:tree").click();
    const ranges = page.getByLabel("Select range of outline rows");
    const goals = id("workgraph-outline-jump");
    await goals.press("Enter");
    const goalSearch = page.getByRole("combobox", { name: "Search goals" });
    await goalSearch.fill("task-287");
    await goalSearch.press("Enter");
    const goalButton = id("workgraph-goal-open:task-287");
    assert.ok(await goalButton.evaluate(el => el === document.activeElement));
    await goalButton.press("Enter");
    await page.keyboard.press("Escape");
    assert.ok(await goalButton.evaluate(el => el === document.activeElement));
    await ranges.selectOption("13");
    await id("workgraph-panel-item:task-1").waitFor();
    assert.equal(await page.locator(".workgraph-row, .workgraph-goal").count(), 13);
    await id("workgraph-filter-holder").click();
    const picker = page.getByRole("combobox", { name: "Search holders" });
    await picker.fill("worker 520");
    await picker.press("Enter");
    await picker.press("Escape");
    await id("workgraph-panel-item:task-520").waitFor();
    assert.equal(await page.locator(".workgraph-row").count(), 1);
    await id("workgraph-filters-clear").click();
    await id("workgraph-view-toggle:graph").click();
    // Every goal remains reachable at normal text size. Cross-goal links
    // are legible without selecting one of their endpoints first.
    const overview = id("workgraph-overview");
    await overview.waitFor();
    assert.equal(await id("workgraph-graph-node").count(), 0);
    assert.equal(await id("workgraph-overview-link").count(), 3);
    const origin = overview.locator('[data-item-id="task-3"]');
    assert.ok(await origin.evaluate(el => el.getBoundingClientRect().width > 200 && parseFloat(getComputedStyle(el).fontSize) >= 12));
    await origin.press("Enter");
    await id("workgraph-graph-detail").waitFor();
    await page.keyboard.press("Escape");
    await id("workgraph-graph-detail").waitFor({ state: "hidden" });
    assert.ok(await origin.evaluate(el => el === document.activeElement));
    await overview.getByLabel("Select range of goals").selectOption("3");
    const goal = overview.locator("[data-group]").last();
    const key = await goal.getAttribute("data-group");
    await goal.press("Enter");
    assert.equal(await overview.locator(".work-map__item").count(), 13);
    const groupItems = overview.locator('[data-section="items"] [data-item-id]');
    const itemIds = await groupItems.evaluateAll(rows => rows.map(row => row.dataset.itemId).sort());
    await id("workgraph-show-diagram").press("Enter");
    await id("workgraph-card-group").waitFor();
    assert.deepEqual(await id("workgraph-graph-node").evaluateAll(rows => rows.map(row => row.dataset.itemId).sort()), itemIds);
    assert.equal(await groupItems.count(), 0);
    await id("workgraph-show-overview").press("Enter");
    assert.equal(await groupItems.count(), 13);
    await page.keyboard.press("Escape");
    assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("data-group")), key);
    await id("workgraph-show-diagram").click();
    await id("workgraph-graph-fit").click();
    await overview.waitFor();
    assert.equal(await overview.getByLabel("Select range of goals").inputValue(), "3");
    assert.equal(await overview.locator("[data-group]").count(), 4);
    await id("workgraph-show-diagram").click();
    await id("workgraph-graph-overflow").waitFor();
    const frame = id("workgraph-graph-frame");
    await frame.locator(".cc-viz-glyph--card").first().waitFor();
    assert.ok(await frame.locator(".cc-viz-glyph--card").count() < 80);
    // An offscreen button has no painted children. Focusing it directly
    // (as assistive technology can) must reveal the corresponding card.
    const distant = frame.locator('[data-node-id][role="button"]:empty').last();
    assert.ok(await distant.getAttribute("aria-label"));
    const distantId = await distant.getAttribute("data-node-id");
    await distant.focus();
    await page.waitForFunction(target => {
      const active = document.activeElement;
      if (active?.getAttribute("data-node-id") !== target || !active.querySelector(".cc-viz-glyph--card")) return false;
      const rect = active.getBoundingClientRect();
      const bounds = active.closest("svg").getBoundingClientRect();
      return rect.width > 0 && rect.top >= bounds.top && rect.bottom <= bounds.bottom;
    }, distantId);
    await page.keyboard.press("Home");
    // Searching after a long scroll has to reveal the results, even if the
    // old viewport was thousands of pixels below this much smaller graph.
    await frame.dispatchEvent("wheel", { deltaY: 14000, bubbles: true, cancelable: true });
    const translation = () => id("workgraph-graph-viewport").getAttribute("transform");
    await page.waitForFunction(() => {
      const t = document.querySelector(".cc-viz-world")?.getAttribute("transform");
      return t && Number(/translate\([-.0-9]+[ ,]+([-.0-9]+)/.exec(t)?.[1]) < -1000;
    });
    const scrolled = await translation();
    await id("workgraph-search").fill("manifest 520");
    const result = frame.locator('[data-node-id="task-520"]');
    await result.locator(".cc-viz-card").waitFor();
    await page.waitForFunction(() => {
      const card = document.querySelector('[data-node-id="task-520"]')?.getBoundingClientRect();
      const bounds = document.querySelector(".workgraph-graph__canvas")?.getBoundingClientRect();
      return card && bounds && card.top >= bounds.top && card.bottom <= bounds.bottom;
    });
    assert.notEqual(await translation(), scrolled);
    await id("workgraph-search").fill("");
    // Opening an item also loads activity. Its actions and the graph
    // controls must stay clickable when the graph has less than 160px.
    await page.setViewportSize({ width: 915, height: 412 });
    await page.waitForFunction(() => {
      const graph = document.querySelector(".workgraph-graph__view")?.getBoundingClientRect();
      const controls = document.querySelectorAll(".workgraph-graph__footer button");
      return graph && graph.height < 160 && controls.length >= 6 && [...controls].every(button => {
        const rect = button.getBoundingClientRect();
        return rect.top >= graph.bottom && button.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
      });
    });
    await page.setViewportSize({ width: 390, height: 810 });
    await id("workgraph-graph-overflow").tap();
    await ranges.waitFor();
    assert.ok(await id("workgraph-view-toggle:tree").evaluate(el => document.activeElement === el));
    await id("workgraph-refine").tap();
    await id("workgraph-filter-holder").tap();
    await picker.fill("worker 518");
    await page.getByRole("option", { name: /Transfer worker 518/ }).tap();
    await page.locator(".cc-search-picker").getByRole("button", { name: "Done" }).tap();
    await id("workgraph-panel-item:task-518").locator(".cc-row__title").tap();
    const drawer = id("workgraph-graph-detail");
    await drawer.waitFor();
    await page.setViewportSize({ width: 660, height: 350 });
    // The title alone can fill a short pane. Details at the end must
    // remain visible and tappable, with enough room to read the values.
    await drawer.locator(".cc-tech__summary").last().tap();
    const itemId = drawer.locator(".workgraph-graph__detail-id code");
    await itemId.scrollIntoViewIfNeeded();
    assert.equal(await itemId.textContent(), "task-518");
    assert.ok(await itemId.evaluate(el => {
      const box = el.closest(".cc-drawer").getBoundingClientRect();
      const bounds = el.getBoundingClientRect();
      return bounds.top >= box.top && bounds.bottom <= box.bottom &&
        document.elementFromPoint(bounds.left + 2, bounds.top + 2) === el;
    }));
  }, { hasTouch: true });

  // Many independent tasks, with exceptions after both the SVG budget
  // and a normal page. Each worker has the same number of items.
  const independent = agents.map((agent, index) => ({
    ...items[index],
    status: index === 511 ? "blocked" : "in_progress",
    priority: index === 517 ? "high" : "medium",
    title: index === 517 ? items[index].title : "Review transfer manifest " + (index + 1),
  }));
  await withWorkbench({ width: 1620, height: 940 }, {
    sidebarAgents: agents,
    holdTimelineStream: true,
    workGraphSnapshot: { items: independent, edges: [], attention: [], ready_item_ids: ["task-518"],
      captured_at: new Date(now).toISOString(), event_high_water_mark: 0 },
    workGraphEvents: [],
  }, async page => {
    const id = name => page.getByTestId("workgraph-" + name);
    await page.getByTestId("nav:workgraph").click();
    const browser = id("cards");
    const list = id("card-items");
    const tasks = list.locator("button");
    const groups = id("card-groups").locator("button");
    const active = () => page.evaluate(() => document.activeElement?.dataset.itemId);
    const first = () => tasks.first().getAttribute("data-item-id");
    const pick = (choice, value) => id("card-" + choice).selectOption(value);
    const visible = async item => page.waitForFunction(item => {
      const row = document.querySelector('.work-cards__task[data-item-id="' + item + '"]');
      if (!row) return false;
      const bounds = row.closest('[role="list"]').getBoundingClientRect();
      const rect = row.getBoundingClientRect();
      return rect.bottom > bounds.top && rect.top < bounds.bottom;
    }, item);
    await browser.waitFor();
    assert.equal(await browser.getAttribute("data-size"), "25");
    assert.equal(await first(), "task-512");
    assert.equal(await id("graph-frame").count(), 0);
    assert.ok(await groups.count() < 60 && await tasks.count() < 60);
    assert.equal(await list.getByRole("listitem").first().getAttribute("aria-setsize"), "520");
    await id("group-order").selectOption("attention");
    assert.equal(await groups.first().getAttribute("data-group"), "holder:identity:" + agents[511].identity);
    await id("card-jump").press("Enter");
    const search = page.getByRole("combobox", { name: "Search holders" });
    await search.fill("worker 518");
    await search.press("Enter");
    await list.locator('[data-item-id="task-518"]').waitFor();
    assert.equal(await tasks.count(), 1);
    // Title and status fit completely at normal type size.
    assert.ok(await tasks.first().evaluate(button => {
      const title = button.querySelector(".work-cards__title");
      return parseFloat(getComputedStyle(title).fontSize) >= 13 &&
        title.scrollHeight <= title.clientHeight + 1 && title.scrollWidth <= title.clientWidth + 1 &&
        button.innerText.includes("shipment 518") && button.innerText.includes("Ready to reclaim");
    }));
    await id("card-clear").click();
    await tasks.first().press("End");
    await page.waitForFunction(() => document.activeElement?.closest('[role="listitem"]')?.getAttribute("aria-posinset") === "520");
    const last = await active();
    await page.keyboard.press("Enter");
    await page.getByLabel("Previous work item").click();
    const previous = await list.locator('[aria-pressed="true"]').getAttribute("data-item-id");
    assert.ok(previous && previous !== last);
    await page.keyboard.press("Escape");
    assert.equal(await active(), previous);
    await visible(previous);
    await tasks.first().press("Home");
    assert.equal(await active(), "task-512");
    await list.evaluate(node => { node.scrollTop = 5000; });
    await page.waitForFunction(() => !document.querySelector('.work-cards__task[data-index="0"]'));
    const reading = await list.evaluate(root => Array.from(root.querySelectorAll("button")).find(row =>
      row.getBoundingClientRect().top >= root.getBoundingClientRect().top + 8)?.dataset.itemId);
    assert.ok(reading);
    await pick("size", "50");
    await visible(reading);
    await pick("size", "100");
    await visible(reading);
    await pick("size", "25");
    await visible(reading);
    await id("view-toggle:tree").click();
    await id("view-toggle:cards").click();
    await visible(reading);
    await pick("order", "priority");
    await list.locator('[data-index="0"]').waitFor();
    assert.equal(await first(), "task-518");
    await pick("by", "status");
    await id("card-groups").locator('[data-group="status:blocked"]').click();
    assert.equal(await tasks.count(), 1);
    assert.equal(await first(), "task-512");
    await id("card-clear").click();
    await page.setViewportSize({ width: 390, height: 760 });
    await id("card-jump").tap();
    const status = page.getByRole("combobox", { name: "Search groups" });
    await status.fill("reclaim");
    await status.press("Enter");
    await tasks.first().tap();
    await id("graph-detail").waitFor();
    await page.keyboard.press("Escape");
    await visible("task-518");
    assert.equal(await active(), "task-518");
    await page.setViewportSize({ width: 1620, height: 940 });
    await id("card-clear").click();
    await pick("size", "100");
    await id("view-toggle:graph").click();
    await id("show-diagram").click();
    await id("graph-frame").waitFor();
    for (let i = 0; i < 6 && await id("graph-frame").isVisible(); i++) {
      const scale = await id("graph-zoom:reset").textContent();
      await id("graph-zoom:out").click();
      await page.waitForFunction(old => document.querySelector('[data-testid="workgraph-graph-zoom:reset"]')?.textContent !== old, scale);
    }
    await browser.waitFor();
    assert.equal(await browser.getAttribute("data-size"), "25");
    assert.equal(await id("graph-frame").count(), 0);
    assert.equal(await first(), "task-518");
    await id("view-toggle:graph").click();
    await id("graph-frame").waitFor();
    await page.waitForFunction(() => document.querySelector('[data-testid="workgraph-graph-zoom:reset"]')?.textContent === "100%");
  }, { hasTouch: true });

  // A larger open window must survive Show finished. In a long-lived
  // ledger, the first two mixed pages may contain only recent claims.
  const backlog = Array.from({ length: 5200 }, (_, i) => ({
    ...independent[i % independent.length],
    id: "shipment-" + i, status: i === 5199 ? "blocked" : "in_progress",
    title: "Review shipment " + i,
    created_at: new Date(now - i * 60000).toISOString(),
  }));
  const withHistory = backlog.concat(Array.from({ length: 1538 }, (_, i) => ({
    id: "done-" + i, title: "Archived shipment " + i, revision: 1,
    status: i < 2 ? "failed" : "completed", created_at: new Date(now - (5200 + i) * 60000).toISOString(),
  })));
  await withWorkbench({ width: 1620, height: 940 }, {
    sidebarAgents: agents, holdTimelineStream: true,
    workGraphSnapshot({ include_terminal, statuses, cursor, limit }) {
      const all = include_terminal ? withHistory : backlog;
      const rows = statuses ? all.filter(row => statuses.includes(row.status)) : all;
      const start = Number(cursor || 0);
      const end = start + limit;
      return {
        items: rows.slice(start, end), edges: [], attention: [], total_items: rows.length, truncated: end < rows.length,
        next_cursor: limit && end < rows.length ? String(end) : undefined,
        captured_at: new Date(now).toISOString(), event_high_water_mark: 17, anchor_event_seq: 17,
      };
    },
  }, async page => {
    const id = name => page.getByTestId("workgraph-" + name);
    await page.getByTestId("nav:workgraph").click();
    const list = id("card-items");
    const count = total => list.locator(`[aria-setsize="${total}"]`).first().waitFor();
    await count(2000);
    await id("load-more").click();
    await count(4000);
    await id("load-more").click();
    await count(5200);
    const first = () => list.locator("button").first().getAttribute("data-item-id");
    assert.equal(await first(), "shipment-5199");
    await id("show-finished").click();
    await count(6000);
    assert.equal(await first(), "shipment-5199");
    assert.ok(await list.locator("button").count() < 45);
    await id("load-more").click();
    await count(6738);
    await id("show-finished").click();
    await count(5200);
    await id("panel-refresh").click();
    await page.locator('[data-testid="workgraph-panel-refresh"]:not([aria-busy])').waitFor();
    assert.equal(await first(), "shipment-5199");
    assert.equal(await id("load-more").count(), 0);
  });

  // One long chain, a fan out to all the later tasks, and lateral links.
  items[517].status = "blocked";
  const dense = items.slice(1).flatMap((target, i) => [
    { kind: "blocks", from_id: items[i].id, to_id: target.id },
    ...(i ? [{ kind: "blocks", from_id: items[0].id, to_id: target.id }] : []),
    ...(i > 4 ? [{ kind: "related", from_id: items[i - 4].id, to_id: target.id }] : []),
  ]);
  await withWorkbench({ width: 1620, height: 940 }, {
    sidebarAgents: agents, holdTimelineStream: true,
    workGraphSnapshot: { items, edges: dense, attention: [], captured_at: new Date(now).toISOString(), event_high_water_mark: 200 },
    workGraphEvents: Array.from({ length: 200 }, (_, i) => ({
      kind: i % 2 ? "item_updated" : "item_created", seq: i + 1,
      item_id: items[i % 20].id, at: new Date(now - (200 - i) * 1000).toISOString(),
    })),
  }, async page => {
    const id = name => page.getByTestId(name);
    await id("nav:workgraph").click();
    await id("workgraph-view-toggle:graph").click();
    const center = id("workgraph-trace-center").locator(".work-map__item");
    const active = () => center.getAttribute("data-item-id");
    const map = id("workgraph-overview");
    await map.waitFor();
    assert.equal(await active(), "task-1");
    assert.ok(await map.locator("*").count() < 700, "DOM must not grow with all the edges or pages");
    await id("workgraph-activity-read").click();
    const activity = id("workgraph-activity");
    await activity.waitFor();
    assert.equal(await activity.locator(".workgraph-event").count(), 20);
    const events = id("workgraph-activity-drawer");
    const find = events.getByLabel("Search work events", { exact: true });
    await find.fill("updated");
    await events.getByLabel("Next work events", { exact: true }).click();
    const update = activity.locator("button.workgraph-event").nth(11);
    assert.equal(await update.getAttribute("data-seq"), "138");
    await update.press("Enter");
    await id("workgraph-graph-detail").waitFor();
    await page.keyboard.press("Escape");
    await events.waitFor();
    assert.equal(await find.inputValue(), "updated");
    assert.equal(await update.getAttribute("data-seq"), "138");
    await page.setViewportSize({ width: 560, height: 320 });
    await page.waitForFunction(() => {
      const row = document.activeElement;
      const rect = row.getBoundingClientRect();
      return row.dataset.seq === "138" && row.contains(document.elementFromPoint(
        rect.x + rect.width / 2, rect.y + rect.height / 2,
      ));
    });
    await page.keyboard.press("Escape");
    await events.waitFor({ state: "hidden" });
    assert.ok(await id("workgraph-activity-all").evaluate(button => document.activeElement === button));
    await page.setViewportSize({ width: 1620, height: 940 });
    await map.getByRole("button", { name: "Impact", exact: true }).click();
    const impact = id("workgraph-impact");
    const sources = impact.locator(".work-impact__trace");
    assert.equal(await sources.count(), 6);
    assert.deepEqual(await sources.first().locator("b").allTextContents(), ["519", "519", "1"]);
    await impact.getByLabel("Rank blockers by").selectOption("direct");
    await impact.getByLabel("Next blockers").click();
    assert.equal(await sources.first().getAttribute("data-source"), "task-7");
    await sources.first().press("Enter");
    assert.equal(await active(), "task-7");
    await id("workgraph-trace-back").click();
    assert.equal(await sources.first().getAttribute("data-source"), "task-7");
    assert.ok(await sources.first().evaluate(el => el === document.activeElement));
    // A worker can depend on tasks from two different holders. Find
    // either direction without filtering away the other end of the link.
    await impact.getByRole("button", { name: "Holders" }).click();
    const pairs = impact.locator("button[data-pair]");
    assert.equal(await pairs.count(), 6);
    await id("workgraph-impact-filter").click();
    const holder = page.getByRole("combobox", { name: "Search holders" });
    await holder.fill("worker 520");
    await holder.press("Enter");
    assert.equal(await pairs.count(), 2);
    assert.ok((await pairs.allTextContents()).every(text => text.includes("Transfer worker 520")));
    await page.setViewportSize({ width: 320, height: 555 });
    assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth));
    await pairs.first().tap();
    const backToHolders = impact.getByRole("button", { name: "Back to holders" });
    await backToHolders.waitFor();
    assert.equal(await id("workgraph-overview-link").count(), 1);
    await id("workgraph-trace-find").click();
    const linked = page.getByRole("combobox", { name: "Search linked items" });
    await linked.fill("task-321");
    await linked.press("Enter");
    assert.equal(await active(), "task-321");
    await id("workgraph-trace-back").click();
    assert.ok(await backToHolders.evaluate(el => el === document.activeElement));
    await page.keyboard.press("Escape");
    assert.ok(await pairs.first().evaluate(el => el === document.activeElement));
    await impact.getByRole("button", { name: "Items" }).click();
    assert.equal(await sources.first().getAttribute("data-source"), "task-7");
    await page.setViewportSize({ width: 1620, height: 940 });
    await map.getByRole("button", { name: "Trace", exact: true }).click();
    const slider = map.getByRole("slider");
    await slider.press("End");
    assert.equal(await active(), "task-520");
    await slider.press("ArrowLeft");
    assert.equal(await active(), "task-519");
    const jump = map.getByLabel("Jump to step");
    await jump.fill("312");
    await jump.press("Enter");
    assert.equal(await active(), "task-312");
    const blockedStep = map.getByRole("button", { name: /^Next blocked step/ });
    await blockedStep.press("Enter");
    assert.equal(await active(), "task-518");
    // All four edges of the active card and the focused controls must
    // survive the change to stacked links in a short phone pane.
    await page.setViewportSize({ width: 280, height: 510 });
    await page.waitForFunction(() => {
      const current = document.querySelector(".work-links__center");
      const control = document.activeElement;
      return control.matches(".work-links__alert") && [current, control].every(el => {
        const b = el.getBoundingClientRect();
        return el.contains(document.elementFromPoint(b.left + 5, b.top + 5))
          && el.contains(document.elementFromPoint(b.right - 5, b.bottom - 5));
      });
    });
    assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth));
    await map.getByTestId("workgraph-trace-back").tap();
    assert.equal(await active(), "task-312");
    await page.setViewportSize({ width: 1620, height: 940 });
    const follow = map.locator('[data-neighbor-id="task-313"] .cc-btn');
    await follow.press("Enter");
    assert.equal(await active(), "task-313");
    assert.ok(await center.evaluate(el => document.activeElement === el));
    await id("workgraph-trace-back").click();
    assert.equal(await active(), "task-312");
    await id("workgraph-trace-find").click();
    const search = page.getByRole("combobox", { name: "Search linked items" });
    await search.fill("task-487");
    await search.press("Enter");
    assert.equal(await active(), "task-487");
    await center.press("Enter");
    await id("workgraph-focus-item").click();
    const dependencies = id("workgraph-dependency-map");
    await dependencies.waitFor();
    assert.equal(await id("workgraph-graph-node").count(), 0);
    const focalCard = dependencies.locator(".work-links__center .work-map__item");
    assert.equal(await focalCard.getAttribute("data-item-id"), "task-487");
    await page.keyboard.press("Escape");
    await id("workgraph-graph-detail").waitFor({ state: "hidden" });
    await dependencies.getByRole("slider").press("End");
    assert.equal(await focalCard.getAttribute("data-item-id"), "task-520");
    await id("workgraph-focus-exit").click();
    await map.waitFor();
    assert.equal(await active(), "task-487");
    assert.ok(await center.evaluate(el => document.activeElement === el));
    await page.setViewportSize({ width: 390, height: 810 });
    await page.waitForFunction(() => document.querySelectorAll(".work-links__row").length === 2);
    assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth));
    assert.equal(await active(), "task-487");
    await map.getByRole("button", { name: "Impact", exact: true }).tap();
    assert.equal(await impact.getByLabel("Rank blockers by").inputValue(), "direct");
    await page.setViewportSize({ width: 320, height: 555 });
    assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth));
    await map.getByRole("button", { name: "List", exact: true }).tap();
    assert.equal(await id("workgraph-overview-link").count(), 6);
    await map.getByRole("button", { name: "Trace", exact: true }).tap();
    assert.equal(await active(), "task-487");
    // In landscape there is only one scroll surface for filters and work.
    // Replacing it with a drawer must restore the same on-screen task.
    await page.setViewportSize({ width: 560, height: 320 });
    await map.getByRole("button", { name: "Impact", exact: true }).tap();
    const card = impact.locator(".work-map__item").nth(4);
    const focusedTop = locator => locator.evaluate(el => {
      const { x, y, width, height } = el.getBoundingClientRect();
      return document.activeElement === el && el.contains(document.elementFromPoint(x + width / 2, y + height / 2))
        ? y : null;
    });
    await card.focus();
    const top = await focusedTop(card);
    assert.notEqual(top, null);
    await card.press("Enter");
    await id("workgraph-graph-detail").waitFor();
    await page.keyboard.press("Escape");
    await id("workgraph-graph-detail").waitFor({ state: "hidden" });
    assert.equal(await focusedTop(card), top);
    const group = map.locator("button[data-group]").last();
    await group.tap();
    const back = map.locator(".work-map__back");
    await back.waitFor();
    assert.notEqual(await focusedTop(back), null);
    await page.keyboard.press("Escape");
    await back.waitFor({ state: "hidden" });
    assert.equal(await impact.getByLabel("Rank blockers by").inputValue(), "direct");
    assert.equal(await sources.first().getAttribute("data-source"), "task-7");
    assert.notEqual(await focusedTop(group), null);
    await page.setViewportSize({ width: 1620, height: 940 });
    await id("workgraph-view-toggle:tree").click();
    assert.match(await id("workgraph-other").textContent(), /1–48 of 520/);
    await id("workgraph-critical-path").click();
    const path = id("workgraph-dependency-map");
    await path.waitFor();
    assert.equal(await path.getByRole("slider").inputValue(), "2");
  }, { hasTouch: true });

  // A real colony can have years of closed work and a few hundred
  // open items. Old failures and dependencies must survive page turns.
  const ledger = items.slice(0, 200).concat(Array.from({ length: 2338 }, (_, index) => ({
    id: "archive-" + index,
    title: index === 2337 ? "Review the oldest delivery" : "Archived transfer " + index,
    status: index >= 2336 ? "failed" : "completed",
    revision: 1, created_at: new Date(now - (200 + index) * 60000).toISOString(),
  })));
  const cursors = [];
  const statusReads = [];
  let moving = false;
  await withWorkbench({ width: 1620, height: 940 }, {
    sidebarAgents: agents, holdTimelineStream: true,
    workGraphSnapshot({ include_terminal, statuses, limit, cursor }) {
      const rows = !include_terminal ? ledger.slice(0, 200) : statuses ? ledger.filter(item => statuses.includes(item.status)) : ledger;
      const start = cursor ? Number(cursor.slice("from-".length)) : 0;
      const end = start + limit;
      if (cursor) cursors.push(cursor);
      if (statuses && limit) statusReads.push(statuses);
      const connections = start ? [{ kind: "related", from_id: rows[start].id, to_id: rows[0].id }] : [];
      return {
        items: rows.slice(start, end), edges: connections, attention: [],
        total_items: rows.length, truncated: end < rows.length,
        next_cursor: limit && end < rows.length ? "from-" + end : undefined,
        captured_at: new Date(now).toISOString(), event_high_water_mark: 12, anchor_event_seq: 12,
        changed_since_anchor: moving && Boolean(cursor),
      };
    },
  }, async page => {
    const id = name => page.getByTestId(name);
    await id("nav:workgraph").click();
    await id("workgraph-cards").waitFor();
    await id("workgraph-view-toggle:graph").click();
    await id("workgraph-overview").waitFor();
    assert.match(await id("workgraph-summary").textContent(), /2,538 items/);
    await checkGlanceMeter(page, "workgraph-glance:done", ".cc-ring");
    const toggle = id("workgraph-show-finished");
    const more = id("workgraph-load-more");
    const notice = id("workgraph-truncated");
    await toggle.click();
    await more.waitFor();
    assert.deepEqual(cursors, ["from-1000"]);
    assert.match(await notice.textContent(), /2 failures are outside this page/);
    assert.match(await id("workgraph-summary").textContent(), /2,000 of 2,538/);
    assert.equal(await id("workgraph-overview-link").count(), 1);
    await toggle.click();
    await notice.waitFor({ state: "hidden" });
    assert.match(await id("workgraph-scope").textContent(), /2,338 finished items hidden \(2 failed\)/);
    await toggle.click();
    await more.waitFor();
    // An explicit Failed filter can reach old work without bringing in
    // all the intervening completions. A complete history needs no query.
    assert.deepEqual(statusReads, []);
    await id("workgraph-filter:failed").click();
    await id("workgraph-summary").filter({ hasText: "2,002 of 2,538" }).waitFor();
    assert.deepEqual(statusReads, [["failed"]]);
    assert.doesNotMatch(await notice.textContent(), /failures are outside/);
    await id("workgraph-filter:failed").click();
    await page.setViewportSize({ width: 320, height: 555 });
    assert.ok(await notice.evaluate(el => el.scrollWidth <= el.clientWidth));
    // If the ledger changes between reads, a stale page must not be
    // mixed in. A refresh with a stable anchor recovers the full view.
    const beforeExtension = cursors.length;
    moving = true;
    await more.tap();
    await notice.filter({ hasText: "changed while loading" }).waitFor();
    // Try the next page first, then recheck the prefix after the move.
    assert.deepEqual(cursors.slice(beforeExtension), ["from-2000", "from-1000"]);
    assert.equal(await more.count(), 0);
    assert.equal(await id("workgraph-overview-link").count(), 0);
    moving = false;
    await page.setViewportSize({ width: 1620, height: 940 });
    // Hold the first snapshot. The user can still read the old graph
    // and repeat Enter without a second full cursor walk.
    const refresh = id("workgraph-panel-refresh");
    const beforeRefresh = cursors.length;
    let release;
    const pending = new Promise(resolve => { release = resolve; });
    const pauseSnapshot = async route => {
      if (route.request().postDataJSON().method === "meta/workgraph/snapshot") await pending;
      await route.continue();
    };
    await page.route("**/console/rpc", pauseSnapshot);
    try {
      await refresh.press("Enter");
      await id("workgraph-summary").filter({ hasText: "Updating" }).waitFor();
      assert.equal(await refresh.getAttribute("aria-busy"), "true");
      assert.equal(await refresh.getAttribute("aria-disabled"), "true");
      await page.keyboard.press("Enter");
      await page.keyboard.press("Space");
      assert.ok(await notice.isVisible());
      assert.ok(await id("workgraph-overview").isVisible());
    } finally {
      release();
    }
    await notice.waitFor({ state: "hidden" });
    await page.locator('[data-testid="workgraph-panel-refresh"]:not([aria-busy])').waitFor();
    await page.unroute("**/console/rpc", pauseSnapshot);
    assert.ok(await refresh.evaluate(button => button === document.activeElement));
    assert.deepEqual(cursors.slice(beforeRefresh), ["from-1000", "from-2000"]);
    assert.equal(await id("workgraph-overview-link").count(), 2);
    await id("workgraph-glance-failures").press("Enter");
    assert.equal(await id("workgraph-filter:failed").getAttribute("aria-pressed"), "true");
    const search = id("workgraph-search");
    await search.fill("oldest");
    await id("workgraph-view-toggle:tree").click();
    await id("workgraph-panel-item:archive-2337").waitFor();
    assert.equal(await page.locator(".workgraph-row").count(), 1);
    assert.deepEqual(statusReads, [["failed"]]);
  }, { hasTouch: true });
}

module.exports = { scenarios: [
  { id: "large-workgraph", family: "console", backend: "mock", run: runLargeWorkGraphProof },
] };
