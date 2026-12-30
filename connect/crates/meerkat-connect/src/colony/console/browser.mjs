// Run via the portable host test, with Meta Console's Playwright installed.
// Only the launch page is supplied here. Chromium opens the host's real
// embedded Console and reads the running team's own APIs and event stream.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium } from "../../../../../../meta/console/node_modules/playwright/index.mjs";

const { origin, handoff } = JSON.parse(readFileSync(0, "utf8"));
const destination = new URL(handoff.action).origin;
const browser = await chromium.launch({ executablePath: process.env.MEERKAT_TEST_COLONY_BROWSER });
try {
  const context = await browser.newContext();
  const page = await context.newPage();
  await page.route(origin + "/", route => route.fulfill({
    contentType: "text/html", headers: { "Referrer-Policy": "strict-origin" },
    body: "<!doctype html><title>Open in Meta Console</title>",
  }));
  for (const path of ["/web/colony-setup.mjs", "/web/colony-session.mjs", "/web/state.mjs", "/launchkit/blueprint-limits.json"]) {
    await page.route(origin + path, route => route.fulfill({
      contentType: path.endsWith(".json") ? "application/json" : "text/javascript",
      body: readFileSync(new URL("../../../../../../meta/installer" + path, import.meta.url)),
    }));
  }
  await page.goto(origin);
  const post = page.waitForResponse(r => r.url() === handoff.action);
  const stream = page.waitForResponse(r => r.url().startsWith(destination + "/console/timeline/stream"));
  const rpc = page.waitForResponse(r => r.url() === destination + "/console/rpc");
  await page.evaluate(async handoff => {
    const { openColonyConsole } = await import("/web/colony-setup.mjs");
    openColonyConsole(handoff);
  }, handoff);
  assert.equal((await post).status(), 200);
  await page.waitForURL(destination + "/console");
  assert.equal((await rpc).status(), 200);
  assert.equal((await stream).status(), 200);
  await page.getByText(/Researcher/i).filter({ visible: true }).first().waitFor();
  await page.reload();
  await page.getByText(/Researcher/i).filter({ visible: true }).first().waitFor();
  assert.equal((await page.context().cookies()).length, 0);
  assert.equal((await page.request.get(destination + "/console/experience")).status(), 401);
  const other = await page.context().newPage();
  await other.goto(destination + "/console", { waitUntil: "commit" });
  await other.waitForURL(destination + "/reopen");
} finally {
  await browser.close();
}
