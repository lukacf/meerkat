// Run with node --test test-support/guide-viewport.browser.test.mjs using
// the Console's Playwright installation and Chromium. No server is needed.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { basename, extname } from "node:path";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { build } from "esbuild";
import { forgeBuildOptions } from "../build-config.mjs";
import { GUIDE_KEY } from "../guided-state.mjs";

const { chromium } = createRequire(new URL("../../../console/package.json", import.meta.url))("playwright");
const blueprint = {
  schema_version: 2, project: { name: "Daily briefing", slug: "daily-briefing", description: "" },
  provider: "openai", model: "example", target: "mac",
  agent_classes: [{ id: "lead", name: "Writer", instances: 1, members: [], tools: { mcp: [] } }],
  topology: { mode: "manual", entrypoint: "lead:main", edges: [] }, connections: [], flows: [],
  knowledge: { mode: "none" }, advanced: { port: 4110 },
};
const question = { id: "purpose", stage: "purpose", title: "What needs doing?", options: [], allow_text: true };
const guide = {
  id: null, version: 0, status: "question", stage: "purpose", completed_stages: [], answers: [],
  messages: [], brief: { facts: {}, requirements: [] }, capabilities: { available: false }, question,
};

async function offlineForge(page, status, assets) {
  const types = { ".css": "text/css", ".js": "text/javascript", ".woff2": "font/woff2" };
  const replies = {
    "/api/workbench": { blueprint, architect: { available: false }, local_team_browser: true },
    "/api/guide/list": { setups: [] },
    "/api/guide/new": guide,
    "/api/guide/briefing": {
      ...guide, status, id: "briefing", version: 2, stage: "review", question: null,
      [status === "ready" ? "blueprint" : "proposal"]: blueprint,
      messages: [{ role: "user", text: "Summarize my team's work." },
        { role: "assistant", text: "Review the daily briefing and choose its sources." }],
    },
    "/api/architect/status": { available: false, status: "unavailable", busy: false },
    "/api/provider-settings": { providers: [], runtime_active: false, work_active: false },
  };
  if (status !== "new") await page.addInitScript(key => localStorage.setItem(key, "briefing"), GUIDE_KEY);
  await page.route("**/*", async route => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/") return route.fulfill({ contentType: "text/html", body: await readFile(new URL("../index.html", import.meta.url)) });
    if (path === "/assets/meerkat-transparent.png")
      return route.fulfill({ contentType: "image/png", body: await readFile(new URL("../../assets/meerkat-transparent.png", import.meta.url)) });
    const file = assets.get(basename(path));
    if (file) return route.fulfill({ contentType: types[extname(path)], body: Buffer.from(file) });
    if (path.endsWith("/timeline")) return route.fulfill({ json: { frames: [], bindings: [], exhausted: true } });
    if (replies[path]) return route.fulfill({ json: replies[path] });
    return route.fulfill({ status: 404, json: { detail: "Offline fixture" } });
  });
  await page.goto("https://forge.invalid/");
  await page.locator("#setup-message").waitFor();
  await page.evaluate(() => document.fonts.ready);
}

test("short screens keep the conversation, editor and navigation reachable", async t => {
  const files = await build({ ...forgeBuildOptions(), sourcemap: false, write: false, logLevel: "silent" });
  const assets = new Map(files.outputFiles.map(file => [basename(file.path), file.contents]));
  const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
  t.after(() => browser.close());
  for (const status of ["ready", "review", "new"]) {
    const page = await browser.newPage({ reducedMotion: "reduce", serviceWorkers: "block" });
    page.setDefaultTimeout(4000);
    await offlineForge(page, status, assets);
    for (const [width, height] of [[320, 256], [568, 320], [640, 360], [768, 360], [844, 390],
      [320, 568], [390, 844], [768, 844], [1440, 900]]) {
      const label = status + " " + width + "x" + height;
      await page.setViewportSize({ width, height });
      if (width <= 760) await page.locator(".setup-mobile-menu-toggle").waitFor();
      const shell = page.locator(".setup-shell");
      if (status !== "new") {
        if (height <= 390) {
          // A trial click can scroll overflow:hidden programmatically. Use a real
          // wheel gesture over the header before focusing anything.
          await shell.evaluate(el => { el.scrollTop = 0; });
          await page.mouse.move(10, 12);
          await page.mouse.wheel(0, 1200);
          await page.waitForFunction(() => document.querySelector("#setup-send").getBoundingClientRect().bottom <= innerHeight);
        }
        assert.ok(await page.locator(".setup-chat-scroll").evaluate(el => el.clientHeight >= 120), label);
        if (status === "ready") await page.locator(".setup-current-status > button").click({ trial: true });
        else await page.getByRole("button", { name: "Use this plan" }).click({ trial: true });
      }
      const attach = page.getByRole("button", { name: "Attach files", exact: true });
      const editor = page.locator("#setup-message");
      const notice = page.getByRole("dialog", { name: "Attach files" });
      // Exercise actual pointer activation. A trial click misses a toolbar
      // that moves between pointerdown and click when focus changes.
      await page.locator(".setup-brand").click();
      for (const state of ["idle", "focused", "draft"]) {
        if (state === "focused") await editor.click();
        if (state === "draft") await editor.fill("A daily summary");
        assert.ok(await shell.evaluate(el => el.scrollHeight <= el.clientHeight ||
          ["auto", "scroll"].includes(getComputedStyle(el).overflowY)), label);
        assert.ok(await shell.evaluate(el => el.scrollWidth <= el.clientWidth), label);
        await page.locator("#setup-send").click({ trial: true });
        await attach.click();
        await notice.waitFor();
        assert.ok(await notice.evaluate(el => el.scrollWidth <= el.clientWidth), label);
        await notice.getByRole("button", { name: "Choose files" }).click({ trial: true });
        await page.keyboard.press("Escape");
        await notice.waitFor({ state: "detached" });
        assert.ok(await attach.evaluate(el => el === document.activeElement), label);
      }
      assert.equal(await editor.inputValue(), "A daily summary", label);
      await editor.fill("");
      await page.locator(".forge-learn").click();
      await page.locator(".forge-lessons h3 button").last().click();
      await page.locator(".forge-lessons__heading button").click();
      if (width <= 760) await page.locator(".setup-mobile-menu-toggle").click();
      await page.locator(".setup-history-control > button").click();
      await page.locator(".setup-history-new").click({ trial: true });
      await page.locator(".setup-history-control > button").click();
      await page.locator(".quit-forge").click();
      await page.getByRole("button", { name: "Keep Forge open" }).click();
      const trigger = page.locator(width <= 760 ? ".setup-mobile-menu-toggle" : ".quit-forge");
      assert.ok(await trigger.evaluate(el => el === document.activeElement), label);
    }
    await page.close();
  }
});
