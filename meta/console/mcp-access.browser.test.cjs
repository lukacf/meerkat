// Exercise the shipping bundle under a gateway prefix with an isolated
// two-team Console. Captures contain neither a credential nor a real colony.
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const { test } = require("node:test");
const { chromium } = require("playwright");
const { build } = require("esbuild");

const origin = "https://colony.example.test";
const prefix = "/ops";
const endpoint = origin + prefix + "/console/mcp";

async function setup(page) {
  const target = path.join(__dirname, ".tmp/mcp-test-gateway.cjs");
  await build({
    absWorkingDir: __dirname, entryPoints: ["src/lib/fixtures/two-root-gateway.ts"],
    platform: "node", bundle: true, outfile: target,
  });
  const gateway = require(target).createTwoRootGateway({
    features: ["console_mcp", "console_mcp_personal", "console_mcp_scoped"],
  });
  await page.addInitScript(() => {
    const real = window.fetch.bind(window);
    window.fetch = (input, init) => new URL(String(input), location.href).pathname.endsWith("/timeline/stream")
      ? Promise.resolve(new Response(new ReadableStream(), { headers: { "content-type": "text/event-stream" } }))
      : real(input, init);
  });
  const html = (await fs.readFile(path.join(__dirname, "dist/index.html"), "utf8"))
    .replace('name="meta-base-url" content=""', 'name="meta-base-url" content="/ops"');
  const tokens = [];
  const secret = "mcp_pat_" + "x".repeat(43);
  const now = Math.floor(Date.now() / 1000);
  await page.route("**/*", async route => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin !== origin) return route.abort();
    assert.ok(!url.href.includes(secret));
    if (url.pathname === "/ops/console") return route.fulfill({ contentType: "text/html", body: html });
    if (/^\/console\/assets\/console-app\.(css|js)$/.test(url.pathname)) {
      return route.fulfill({ path: path.join(__dirname, "dist", path.basename(url.pathname)) });
    }
    if (url.href !== endpoint + "/token") {
      const result = await gateway.fetch(url.pathname.slice(prefix.length) + url.search, {
        method: request.method(), body: request.postData(), headers: request.headers(),
      });
      return route.fulfill({ status: result.status, headers: Object.fromEntries(result.headers), body: await result.text() });
    }
    assert.equal(request.headers()["x-meerkat-console"], "personal-mcp");
    const body = request.postDataJSON();
    assert.equal(body.expected_caller_scope, "caller-operator");
    if (body.action === "create") {
      const row = {
        id: "client-" + tokens.length, name: body.name, permissions: body.permissions, created_at: now,
        expires_at: body.expiration.kind === "never" ? null : now + body.expiration.seconds,
        last_used_at: null, revoked_at: null, status: "active",
      };
      tokens.unshift(row);
      return route.fulfill({ json: { token: secret, id: row.id, created_at: now, expires_at: row.expires_at } });
    }
    if (body.action === "revoke_named") {
      const token = tokens.find(item => item.id === body.id);
      token.revoked_at = now;
      token.status = "revoked";
      return route.fulfill({ json: { id: token.id, revoked_at: now } });
    }
    assert.equal(body.action, "list");
    return route.fulfill({ json: { tokens, durable: true, legacy_expires_at: null } });
  });
  await page.goto(origin + prefix + "/console");
  return { tokens, secret };
}

async function capture(page, name) {
  await page.evaluate(() => document.fonts.ready);
  const dialog = page.locator("dialog.mcp-access");
  assert.equal(await dialog.getByRole("banner").count(), 0, "dialog keeps the page's landmarks separate");
  assert.equal(await dialog.getByRole("contentinfo").count(), 0);
  const invalid = await dialog.evaluate(el => {
    const box = el.getBoundingClientRect();
    const outside = box.left < 0 || box.top < 0 || box.right > innerWidth || box.bottom > innerHeight;
    return outside || el.scrollWidth > el.clientWidth + 1 ||
      el.querySelector(".mcp-body").scrollWidth > el.querySelector(".mcp-body").clientWidth + 1;
  });
  const dir = process.env.META_BROWSER_EVIDENCE;
  if (dir) {
    await fs.mkdir(dir, { recursive: true });
    await page.screenshot({ animations: "disabled", path: path.join(dir, name + ".png") });
  }
  assert.equal(invalid, false, name + " fits the viewport without horizontal scrolling");
}

async function runMcpAccess() {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
  try {
    const context = await browser.newContext({ viewport: { width: 1280, height: 840 }, permissions: ["clipboard-read", "clipboard-write"] });
    const page = await context.newPage();
    page.setDefaultTimeout(7500);
    const { tokens, secret } = await setup(page);
    // Check before filtering by destination. Do not retain console output,
    // request bodies or persisted values in a failure report.
    let leaked = false;
    page.on("console", message => { leaked ||= message.text().includes(secret); });
    page.on("pageerror", error => { leaked ||= error.message.includes(secret); });
    page.on("request", request => {
      leaked ||= request.url().includes(secret) || JSON.stringify(request.headers()).includes(secret)
        || Boolean(request.postData()?.includes(secret));
    });
    const checkPrivacy = async () => {
      assert.equal(leaked, false, "no token in logs, requests or errors");
      assert.ok(await page.evaluate(value =>
        !document.documentElement.outerHTML.includes(value) &&
        !JSON.stringify([history.state, localStorage, sessionStorage]).includes(value), secret),
      "closed or masked credentials stay out of markup and browser storage");
      assert.ok(!JSON.stringify(await context.storageState({ indexedDB: true })).includes(secret),
        "no token in cookies, local storage or IndexedDB");
    };
    const button = name => page.getByRole("button", { name, exact: true });
    const open = async () => {
      await page.getByTestId("identity-chip").locator("button").first().click();
      await button("MCP access").click();
      await button("New token").waitFor();
    };
    await open();
    await page.getByText("No personal tokens yet").waitFor();
    await capture(page, "mcp-empty");
    await button("Copy endpoint").click();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), endpoint);
    await button("New token").click();
    await page.keyboard.type("Operations desk");
    await capture(page, "mcp-name");
    await page.getByRole("combobox", { name: "Expiration" }).selectOption("never");
    await button("Operator").click();
    await button("Custom").click();
    await page.getByRole("checkbox", { name: "Decide approvals" }).check();
    await capture(page, "mcp-custom");
    await button("Review access").click();
    await capture(page, "mcp-review");
    await button("Create token").click();
    await button("Copy token").waitFor();
    assert.ok(tokens[0].permissions.includes("approvals_decide"));
    assert.equal(tokens[0].expires_at, null);
    await checkPrivacy();
    await button("Reveal").click();
    const revealed = page.getByLabel("Personal MCP token", { exact: true });
    assert.ok(await revealed.evaluate((input, value) => input.readOnly && input.value === value, secret));
    await button("Hide").click();
    await revealed.waitFor({ state: "detached" });
    await checkPrivacy();
    await capture(page, "mcp-created");
    await button("Copy token").click();
    assert.ok(await page.evaluate(async expected => (await navigator.clipboard.readText()) === expected, secret));
    await page.getByLabel("Show tools").selectOption("workgraph");
    await button("Copy configuration").click();
    assert.match(await page.evaluate(() => navigator.clipboard.readText()), /"X-Meerkat-MCP-Areas" = "workgraph"/);
    await button("VS Code").click();
    await button("Copy configuration").click();
    assert.equal(await button("Copy token").innerText(), "Copy token");
    const config = await page.evaluate(() => navigator.clipboard.readText());
    assert.ok(!config.includes(secret));
    assert.equal(JSON.parse(config).servers.meerkat.url, endpoint);
    assert.equal(JSON.parse(config).servers.meerkat.headers["X-Meerkat-MCP-Areas"], "workgraph");
    await page.setViewportSize({ width: 375, height: 730 });
    await page.getByLabel("Show tools").selectOption("workgraph,approvals");
    await button("Copy configuration").click();
    const filtered = await page.evaluate(() => navigator.clipboard.readText());
    assert.equal(JSON.parse(filtered).servers.meerkat.headers["X-Meerkat-MCP-Areas"], "workgraph,approvals");
    await capture(page, "mcp-phone-setup");
    await page.setViewportSize({ width: 1280, height: 840 });
    await button("Done").click();
    await checkPrivacy();
    await page.getByText("Operations desk").click();
    await capture(page, "mcp-token");
    await page.keyboard.press("Escape");
    assert.equal(await page.locator("dialog.mcp-access").count(), 0);
    assert.ok(await page.getByTestId("identity-chip").evaluate(el => el.contains(document.activeElement)));
    assert.ok(!await page.evaluate(value => [document.body.innerText, JSON.stringify(localStorage), JSON.stringify(sessionStorage)]
      .some(text => text.includes(value)), secret));
    await page.getByTestId("theme-toggle").click();
    await page.setViewportSize({ width: 375, height: 735 });
    await open();
    await page.getByText("Operations desk").click();
    await capture(page, "mcp-phone");
    await button("Rotate token").click();
    await capture(page, "mcp-phone-rotate");
    await page.setViewportSize({ width: 320, height: 568 });
    await capture(page, "mcp-small");
    await button("Cancel").click();
    await page.getByText("Operations desk").click();
    await button("Revoke").click();
    await button("Revoke token").click();
    await page.getByText("Token revoked.").waitFor();
    assert.equal(tokens[0].status, "revoked");
    // At the per-person limit, exercise the last credential with long
    // unbroken labels, real ID lengths and keyboard-only expansion.
    const last = "x".repeat(80);
    for (let i = 1; i < 32; ++i) {
      tokens.push({ ...tokens[0], id: crypto.randomUUID(), name: i === 31 ? last : "Observer " + i,
        status: "active", revoked_at: null });
    }
    await button("Refresh tokens").click();
    const summary = page.locator("dialog.mcp-access summary").filter({ hasText: last });
    await summary.focus();
    await page.keyboard.press("Enter");
    const metadata = page.getByText(tokens[31].id, { exact: true });
    await metadata.waitFor();
    await page.waitForFunction(() => {
      const body = document.querySelector("dialog.mcp-access .mcp-body");
      const id = body.querySelector("details.mcp-token[open] .mcp-meta code");
      return id && id.getBoundingClientRect().bottom <= body.getBoundingClientRect().bottom;
    });
    assert.ok(await summary.evaluate(el => el === document.activeElement));
    await capture(page, "mcp-small-list");
    await checkPrivacy();
    await page.keyboard.press("Escape");
    assert.ok(await page.getByTestId("identity-chip").evaluate(el => el.contains(document.activeElement)));
  } finally {
    await browser.close();
  }
}

module.exports = { runMcpAccess };
if (require.main === module) {
  test("personal MCP access on desktop and a phone, including real clipboard and keyboard", runMcpAccess);
}
