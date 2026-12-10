"use strict";
const assert = require("node:assert/strict");
const { test } = require("node:test");
const { EventEmitter } = require("node:events");
const { geometry } = require("./real-conversation.cjs");

// The conversation scenarios' own failure monitor (`browserErrors`): a failed
// request is expected only while an action's allowance is open and matches
// it. The browser's requests of one console document, as a real run of the
// stock console on a gateway that lists mob addressing reported them.
const origin = "http://fixture.test:8080";
function setup() {
  const context = new EventEmitter();
  const page = new EventEmitter();
  const frame = { page: () => page, url: () => `${origin}/console` };
  page.mainFrame = () => frame;
  page.context = () => context;
  context.pages = () => [page];
  const request = (options = {}) => ({
    method: () => options.method || "GET",
    url: () => options.url,
    postData: () => options.body === undefined ? null : JSON.stringify(options.body),
    failure: () => ({ errorText: "net::ERR_ABORTED" }),
    frame: () => frame,
    isNavigationRequest: () => false,
    redirectedFrom: () => null,
    response: async () => options.answer === undefined ? null : { ok: () => true, json: async () => options.answer },
  });
  const start = item => { context.emit("request", item); return item; };
  const finish = item => context.emit("requestfinished", item);
  const answered = item => context.emit("response", { request: () => item, ok: () => true });
  // Playwright reports a failed request on its page and on the context.
  const fail = item => { page.emit("requestfailed", item); context.emit("requestfailed", item); };
  const capabilities = () => request({ method: "POST", url: `${origin}/console/rpc`, body: { method: "meta/capabilities", params: {} },
    answer: { result: { feature_capabilities: ["mob_addressing"] } } });
  const everyMobExperience = () => request({ url: `${origin}/console/experience?mobs=*` });
  const read = () => request({ method: "POST", url: `${origin}/console/rpc`, body: { method: "meta/console/query_timeline", params: { mode: "recent", limit: 200, mobs: "*" } } });
  const stream = () => request({ url: `${origin}/console/timeline/stream?mobs=*` });
  return { page, monitor: geometry.browserErrors(page), start, finish, answered, fail, capabilities, everyMobExperience, read, stream };
}
const turns = () => new Promise(resolve => setImmediate(resolve));

// What the action itself awaits is the page reading "live", which it does on
// the capability's start. The console then reads the experience for every
// mob and starts its subscription once more, cancelling that start's stream.
async function reloadThatReadsLiveOnTheCapabilitysStart(s) {
  let replaced;
  const capabilities = s.capabilities(), experience = s.everyMobExperience();
  const action = s.monitor.during("explicit presentation reload", async () => {
    s.start(capabilities); s.finish(capabilities);
    s.start(experience);
    s.finish(s.start(s.read()));
    replaced = s.start(s.stream()); s.answered(replaced);
  }, geometry.initializationCancellation, { initializes: origin });
  return { action, experience, replaced: () => replaced };
}

test("a start the console replaces after the page first read live is the initializing action's", async () => {
  const s = setup();
  const { action, experience, replaced } = await reloadThatReadsLiveOnTheCapabilitysStart(s);
  await turns();
  // The times of a hosted run: the stream answered, and 33 ms later the
  // console's last start cancelled it.
  s.finish(experience);
  const last = s.start(s.read());
  s.fail(replaced());
  s.finish(last);
  s.answered(s.start(s.stream()));
  await action;
  assert.deepEqual(s.monitor.errors, []);
  assert.deepEqual(s.monitor.expected.map(item => [item.method, item.url, item.error, item.reason]),
    [["GET", `${origin}/console/timeline/stream?mobs=*`, "net::ERR_ABORTED", "explicit presentation reload"]]);
});

test("the initializing action does not end before the console's last initializing start", async () => {
  const s = setup();
  let ended = false;
  const { action, experience, replaced } = await reloadThatReadsLiveOnTheCapabilitysStart(s);
  action.then(() => { ended = true; });
  await turns();
  assert.equal(ended, false, "the experience read for every mob is still out");
  s.finish(experience);
  const last = s.start(s.read());
  s.fail(replaced()); s.finish(last); await turns();
  assert.equal(ended, false, "the last start's stream has not answered");
  s.answered(s.start(s.stream()));
  await action;
  assert.equal(ended, true);
});

test("a stream cancelled after the console's last initializing start is still an error", async () => {
  const s = setup();
  const { action, experience, replaced } = await reloadThatReadsLiveOnTheCapabilitysStart(s);
  await turns();
  s.finish(experience);
  const last = s.start(s.read());
  s.fail(replaced()); s.finish(last);
  const kept = s.start(s.stream()); s.answered(kept);
  await action;
  s.fail(kept);
  assert.deepEqual(s.monitor.errors, [`GET ${origin}/console/timeline/stream?mobs=*: net::ERR_ABORTED `]);
});

test("an action that names no initialization ends on what it awaited, as before", async () => {
  const s = setup();
  const stream = s.start(s.stream());
  await s.monitor.during("deliberate stream drop", async () => { s.fail(stream); });
  assert.deepEqual(s.monitor.errors, []);
  assert.equal(s.monitor.expected.length, 1);
  s.fail(s.start(s.stream()));
  assert.equal(s.monitor.errors.length, 1);
});
