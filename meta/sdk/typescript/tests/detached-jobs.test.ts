import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { CallbackDispatcher } from "../src/agent-builder.js";
import {
  DetachedJobExecution,
  DetachedJobResult,
  type DetachedJobContext,
  type DetachedJobHandler,
} from "../src/jobs.js";
import { SessionBuildOptions } from "../src/models.js";

const AUTHORITY_1 = { job_id: "job-1", attempt_id: "attempt-1", fence: 7 };
const AUTHORITY_2 = { job_id: "job-1", attempt_id: "attempt-2", fence: 8 };

function startParams(
  authority = AUTHORITY_1,
  runnerHandle = "callback:job-1:attempt:1",
): Record<string, unknown> {
  return {
    authority: { ...authority },
    runner: { name: "example.security_scan", version: "1" },
    restart_class: "non_resumable",
    runner_handle: runnerHandle,
    runner_specification_ref: "blob-args",
    arguments: { target: "lan" },
    credential_scopes: ["network.read"],
  };
}

function gate() {
  let open!: () => void;
  const opened = new Promise<void>((resolve) => { open = resolve; });
  return { open, opened };
}

function adoptableAttempt() {
  return { ...startParams(), restart_class: "adoptable", lease_expires_at_ms: 999 };
}

async function register(
  dispatcher: CallbackDispatcher,
  runner: DetachedJobHandler,
  profileName = "network",
  scopeId = "build-1",
): Promise<Record<string, unknown>> {
  dispatcher.registerBuilder({
    async buildAgent(options: SessionBuildOptions): Promise<void> {
      options.profileName = profileName;
      options.registerTool("security_scan", () => null, {
        execution: new DetachedJobExecution({
          runner: "example.security_scan",
          version: "1",
          restartClass: "non_resumable",
          idempotencyScope: "interaction_and_arguments",
          submissionTimeoutMs: 30_000,
          credentialScopes: ["network.read"],
          handler: runner,
        }),
      });
    },
  });
  return await dispatcher.handleCallback("callback/build_agent", {
    options: { scope_id: scopeId },
  }) as Record<string, unknown>;
}

describe("detached callback jobs", () => {
  it("serializes the exact private execution declaration", () => {
    const options = new SessionBuildOptions();
    options.profileName = "network";
    options.registerTool("security_scan", () => null, {
      description: "Scan the LAN",
      inputSchema: { type: "object" },
      execution: new DetachedJobExecution({
        runner: "example.security_scan",
        version: "1",
        restartClass: "non_resumable",
        idempotencyScope: "interaction_and_arguments",
        submissionTimeoutMs: 30_000,
        credentialScopes: ["network.read"],
        handler: async () => undefined,
      }),
    });

    assert.deepEqual(options.toDict().tools, [{
      name: "security_scan",
      description: "Scan the LAN",
      input_schema: { type: "object" },
      execution: {
        mode: "detached",
        runner: { name: "example.security_scan", version: "1" },
        restart_class: "non_resumable",
        idempotency_scope: "interaction_and_arguments",
        submission_timeout_ms: 30_000,
        credential_scopes: ["network.read"],
      },
    }]);
  });

  it("returns from start before work and reports exact authority", async () => {
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => {
      release = resolve;
    });
    let entered!: () => void;
    const started = new Promise<void>((resolve) => {
      entered = resolve;
    });
    const calls: Array<[string, Record<string, unknown>]> = [];
    const resolverCalls: Array<[string | null, readonly string[]]> = [];

    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async (method, params) => {
      calls.push([method, params]);
      return { job: { job_id: "job-1" } };
    });
    dispatcher.registerJobCredentialResolver(async (profile, scopes) => {
      resolverCalls.push([profile, scopes]);
      return { token: "secret-current-attempt" };
    });
    await register(dispatcher, async (context: DetachedJobContext) => {
      assert.deepEqual(context.arguments, { target: "lan" });
      assert.deepEqual(context.credentials, { token: "secret-current-attempt" });
      await context.progress(1, "started", { observedAtMs: 101 });
      entered();
      await blocked;
      return new DetachedJobResult("artifact:scan");
    });

    const result = await dispatcher.handleCallback(
      "callback/job/start",
      startParams(),
    );
    assert.deepEqual(result, {
      accepted: true,
      runner_handle: "callback:job-1:attempt:1",
    });
    await started;
    assert.deepEqual(resolverCalls, [["network", ["network.read"]]]);
    assert.deepEqual(calls[0], [
      "meta/jobs/progress",
      {
        authority: AUTHORITY_1,
        cursor: 1,
        detail: "started",
        observed_at_ms: 101,
      },
    ]);

    release();
    await dispatcher.waitForJobTasks();
    assert.equal(calls.at(-1)?.[0], "meta/jobs/complete");
    assert.deepEqual(calls.at(-1)?.[1].authority, AUTHORITY_1);
    assert.equal(calls.at(-1)?.[1].result_ref, "artifact:scan");
    assert.equal(JSON.stringify(calls).includes("secret-current-attempt"), false);
  });

  it("deduplicates an exact start and rejects an older fence after a later claim", async () => {
    const starts: number[] = [];
    const controllers = new Map<number, AbortSignal>();
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async () => null);
    dispatcher.registerJobCredentialResolver(async () => ({}));
    await register(dispatcher, async (context: DetachedJobContext) => {
      starts.push(context.authority.fence);
      controllers.set(context.authority.fence, context.signal);
      await new Promise<void>((resolve) => {
        context.signal.addEventListener("abort", () => resolve(), { once: true });
      });
    });

    const first = await dispatcher.handleCallback("callback/job/start", startParams());
    const duplicate = await dispatcher.handleCallback("callback/job/start", startParams());
    await Promise.resolve();
    assert.deepEqual(first, duplicate);
    assert.deepEqual(starts, [7]);

    await dispatcher.handleCallback(
      "callback/job/start",
      startParams(AUTHORITY_2, "callback:job-1:attempt:2"),
    );
    await Promise.resolve();
    assert.deepEqual(starts, [7, 8]);
    assert.equal(controllers.get(7)?.aborted, true);

    assert.deepEqual(
      await dispatcher.handleCallback("callback/job/start", startParams()),
      { accepted: false, runner_handle: "callback:job-1:attempt:1" },
    );
    await dispatcher.handleCallback("callback/job/cancel", {
      authority: AUTHORITY_2,
    });
    await dispatcher.waitForJobTasks();
  });

  it("serializes concurrent duplicate starts before credential resolution", async () => {
    let releaseResolver!: () => void;
    const resolverBlocked = new Promise<void>((resolve) => {
      releaseResolver = resolve;
    });
    let releaseRunner!: () => void;
    const runnerBlocked = new Promise<void>((resolve) => {
      releaseRunner = resolve;
    });
    let resolverEntered!: () => void;
    const resolverStarted = new Promise<void>((resolve) => {
      resolverEntered = resolve;
    });
    let resolverCalls = 0;
    let starts = 0;

    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async () => null);
    dispatcher.registerJobCredentialResolver(async () => {
      resolverCalls += 1;
      resolverEntered();
      await resolverBlocked;
      return { token: "fresh" };
    });
    await register(dispatcher, async () => {
      starts += 1;
      await runnerBlocked;
    });

    const first = dispatcher.handleCallback("callback/job/start", startParams());
    await resolverStarted;
    const duplicate = dispatcher.handleCallback("callback/job/start", startParams());
    await Promise.resolve();
    releaseResolver();
    const [firstResult, duplicateResult] = await Promise.all([first, duplicate]);
    await Promise.resolve();

    assert.deepEqual(firstResult, duplicateResult);
    assert.equal(resolverCalls, 1);
    assert.equal(starts, 1);
    releaseRunner();
    await dispatcher.waitForJobTasks();
  });

  it("keeps one runner across concurrent adoptions and an exact start", async () => {
    const entered = gate();
    const release = gate();
    const hooks: string[] = [];
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async () => null);
    const runner = (name: string) => ({
      run() { hooks.push("run " + name); },
      async reconcile() {
        hooks.push("adopt " + name);
        entered.open();
        await release.opened;
        return true;
      },
      cancel() { hooks.push("cancel " + name); },
    });
    await register(dispatcher, runner("first"));
    const reconcile = (attempt = adoptableAttempt()) =>
      dispatcher.handleCallback("callback/job/reconcile", { attempts: [attempt] });
    const first = reconcile();
    await entered.opened;
    await register(dispatcher, runner("second"), "network", "build-2");
    const second = reconcile();
    const start = dispatcher.handleCallback("callback/job/start", startParams());
    release.open();
    assert.deepEqual(await first, { live_attempts: [AUTHORITY_1] });
    assert.deepEqual(await second, { live_attempts: [AUTHORITY_1] });
    assert.deepEqual(await start, {
      accepted: true, runner_handle: "callback:job-1:attempt:1",
    });
    const cancel = () => dispatcher.handleCallback("callback/job/cancel", {
      authority: AUTHORITY_1,
    });
    assert.deepEqual(await cancel(), { accepted: true });
    for (const change of [
      { runner_handle: "other" },
      { authority: { ...AUTHORITY_1, attempt_id: "other" } },
      {},
    ]) {
      assert.deepEqual(await reconcile({ ...adoptableAttempt(), ...change }), {
        live_attempts: [],
      });
    }
    assert.deepEqual(await cancel(), { accepted: true });
    assert.deepEqual(hooks, ["adopt first", "cancel first"]);
  });

  it("keeps cancellation prompt while a start resolves credentials and a reconcile waits", async () => {
    const entered = gate();
    const release = gate();
    const reports: [string, unknown][] = [];
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async (method, params) => {
      reports.push([method, params.authority]);
      return null;
    });
    dispatcher.registerJobCredentialResolver(async () => {
      entered.open();
      await release.opened;
      return {};
    });
    let adoptions = 0;
    let cancellations = 0;
    await register(dispatcher, {
      async run(context) {
        await new Promise<void>((resolve) => {
          context.signal.addEventListener("abort", () => resolve(), { once: true });
        });
      },
      reconcile() { adoptions += 1; return true; },
      cancel() { cancellations += 1; },
    });
    const start = dispatcher.handleCallback("callback/job/start", startParams());
    await entered.opened;
    const reconcile = dispatcher.handleCallback("callback/job/reconcile", {
      attempts: [adoptableAttempt()],
    });
    const cancel = () => dispatcher.handleCallback("callback/job/cancel", {
      authority: AUTHORITY_1,
    });
    // No worker exists yet. The gateway repeats the request after acceptance.
    assert.deepEqual(await cancel(), { accepted: false });
    release.open();
    assert.deepEqual(await start, {
      accepted: true, runner_handle: "callback:job-1:attempt:1",
    });
    assert.deepEqual(await reconcile, { live_attempts: [AUTHORITY_1] });
    assert.deepEqual(await cancel(), { accepted: true });
    await dispatcher.waitForJobTasks();
    assert.equal(adoptions, 0);
    assert.equal(cancellations, 1);
    assert.deepEqual(reports, [
      ["meta/jobs/heartbeat", AUTHORITY_1],
      ["meta/jobs/cancel_ack", AUTHORITY_1],
    ]);
  });

  it("keeps an acknowledged cancel when adoption renewal finishes late", async () => {
    for (const fail of [false, true]) {
      const entered = gate();
      const release = gate();
      const dispatcher = new CallbackDispatcher();
      dispatcher.registerJobRpc(async () => {
        entered.open();
        await release.opened;
        if (fail) throw new Error("renewal failed");
        return null;
      });
      let cancellations = 0;
      await register(dispatcher, {
        run() { throw new Error("adoption must not run the job"); },
        reconcile() { return true; },
        cancel() { cancellations += 1; },
      });
      const reconcile = dispatcher.handleCallback("callback/job/reconcile", {
        attempts: [adoptableAttempt()],
      });
      await entered.opened;
      const cancel = () => dispatcher.handleCallback("callback/job/cancel", {
        authority: AUTHORITY_1,
      });
      assert.deepEqual(await cancel(), { accepted: true });
      release.open();
      assert.deepEqual(await reconcile, { live_attempts: [] });
      assert.deepEqual(await cancel(), { accepted: true });
      assert.equal(cancellations, 1);
    }
  });

  it("reconciles only exact live or runner-adopted attempts without starting work", async () => {
    let runs = 0;
    const rpcCalls: Array<[string, Record<string, unknown>]> = [];
    const runner = {
      async run(): Promise<void> {
        runs += 1;
        throw new Error("reconcile must not start work");
      },
      async reconcile(attempt: Record<string, unknown>): Promise<boolean> {
        return attempt.runner_handle === "external:live";
      },
      async cancel(): Promise<void> {},
    };
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async (method, params) => {
      rpcCalls.push([method, params]);
      return null;
    });
    await register(dispatcher, runner);

    const result = await dispatcher.handleCallback("callback/job/reconcile", {
      attempts: [
        {
          authority: AUTHORITY_1,
          runner: { name: "example.security_scan", version: "1" },
          restart_class: "adoptable",
          runner_handle: "external:live",
          lease_expires_at_ms: 999,
        },
        {
          authority: {
            job_id: "job-replay",
            attempt_id: "attempt-replay",
            fence: 1,
          },
          runner: { name: "example.security_scan", version: "1" },
          restart_class: "replayable",
          runner_handle: "external:live",
          lease_expires_at_ms: 999,
        },
      ],
    });
    assert.deepEqual(result, { live_attempts: [AUTHORITY_1] });
    assert.equal(runs, 0);
    assert.equal(rpcCalls.at(-1)?.[0], "meta/jobs/heartbeat");
    assert.deepEqual(rpcCalls.at(-1)?.[1].authority, AUTHORITY_1);
    assert.ok(
      Number(rpcCalls.at(-1)?.[1].lease_expires_at_ms) >
        Number(rpcCalls.at(-1)?.[1].heartbeat_at_ms),
    );
    assert.deepEqual(
      await dispatcher.handleCallback("callback/job/cancel", {
        authority: AUTHORITY_2,
      }),
      { accepted: false },
    );
    assert.deepEqual(
      await dispatcher.handleCallback("callback/job/cancel", {
        authority: AUTHORITY_1,
      }),
      { accepted: true },
    );
  });

  it("publishes the successor before a predecessor's abort listener can cancel", async () => {
    for (const adopt of [false, true]) {
      const dispatcher = new CallbackDispatcher();
      const reports: [string, unknown][] = [];
      const runs: number[] = [];
      const cancellations: unknown[] = [];
      const replies: Promise<unknown>[] = [];
      dispatcher.registerJobRpc(async (method, params) => {
        reports.push([method, params.authority]);
        return null;
      });
      dispatcher.registerJobCredentialResolver(async () => ({}));
      await register(dispatcher, {
        async run(context) {
          runs.push(context.authority.fence);
          if (context.authority.fence !== AUTHORITY_1.fence) return;
          await new Promise<void>((resolve) => {
            context.signal.addEventListener("abort", () => {
              for (const authority of [AUTHORITY_1, AUTHORITY_2]) {
                replies.push(dispatcher.handleCallback("callback/job/cancel", { authority }));
              }
              resolve();
            }, { once: true });
          });
        },
        reconcile() { return true; },
        cancel(authority) { cancellations.push(authority); },
      });
      await dispatcher.handleCallback("callback/job/start", startParams());
      const next = startParams(AUTHORITY_2, "callback:job-1:attempt:2");
      if (adopt) {
        assert.deepEqual(await dispatcher.handleCallback("callback/job/reconcile", {
          attempts: [{ ...next, restart_class: "adoptable", lease_expires_at_ms: 999 }],
        }), { live_attempts: [] });
      } else {
        await dispatcher.handleCallback("callback/job/start", next);
      }
      assert.deepEqual(await Promise.all(replies), [{ accepted: false }, { accepted: true }]);
      await dispatcher.waitForJobTasks();
      assert.deepEqual(runs, [AUTHORITY_1.fence]);
      assert.deepEqual(cancellations, [AUTHORITY_2]);
      assert.deepEqual(reports, adopt ? [] : [["meta/jobs/cancel_ack", AUTHORITY_2]]);
    }
  });

  it("keeps the original adopter through a failed heartbeat without accepting a start", async () => {
    const dispatcher = new CallbackDispatcher();
    const hooks: string[] = [];
    let renewals = 0;
    dispatcher.registerJobRpc(async () => {
      if (++renewals === 1) throw new Error("heartbeat unavailable");
      return null;
    });
    const runner = (name: string) => ({
      run() { hooks.push("run " + name); },
      reconcile() { hooks.push("adopt " + name); return true; },
      cancel() { hooks.push("cancel " + name); },
    });
    const reconcile = () => dispatcher.handleCallback("callback/job/reconcile", {
      attempts: [adoptableAttempt()],
    });
    const start = () => dispatcher.handleCallback("callback/job/start", startParams());
    await register(dispatcher, runner("first"));
    assert.deepEqual(await reconcile(), { live_attempts: [] });
    await register(dispatcher, runner("second"), "network", "build-2");
    const runner_handle = "callback:job-1:attempt:1";
    assert.deepEqual(await start(), { accepted: false, runner_handle });
    assert.deepEqual(await reconcile(), { live_attempts: [AUTHORITY_1] });
    assert.deepEqual(await start(), { accepted: true, runner_handle });
    await dispatcher.handleCallback("callback/job/cancel", { authority: AUTHORITY_1 });
    assert.deepEqual(hooks, ["adopt first", "cancel first"]);
    assert.equal(renewals, 2);
  });

  it("accepts nested cancel without blocking and retries failed hooks", { timeout: 5000 }, async () => {
    const dispatcher = new CallbackDispatcher();
    const cancel = () => dispatcher.handleCallback("callback/job/cancel", {
      authority: AUTHORITY_1,
    });
    const reports: string[] = [];
    dispatcher.registerJobRpc(async (method) => { reports.push(method); return null; });
    let calls = 0;
    await register(dispatcher, {
      run() { throw new Error("adoption must not start work"); },
      reconcile() { return true; },
      async cancel() {
        calls += 1;
        // A request routed through the gateway can return on a later turn.
        await new Promise<void>((resolve) => setImmediate(resolve));
        assert.deepEqual(await cancel(), { accepted: true });
        if (calls === 1) throw new Error("temporary refusal");
      },
    });
    await dispatcher.handleCallback("callback/job/reconcile", {
      attempts: [adoptableAttempt()],
    });
    await assert.rejects(cancel(), /temporary refusal/);
    assert.deepEqual(await cancel(), { accepted: true });
    assert.deepEqual(await cancel(), { accepted: true });
    assert.equal(calls, 2);
    assert.deepEqual(reports, ["meta/jobs/heartbeat"]);
  });

  it("coalesces successful cancels on the original runner and retries a failure", async () => {
    const calls: Record<string, unknown>[] = [];
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async () => null);
    await register(dispatcher, {
      async run(): Promise<void> {
        throw new Error("reconciliation must not start work");
      },
      async reconcile(): Promise<boolean> {
        return true;
      },
      async cancel(authority: Record<string, unknown>): Promise<void> {
        calls.push(authority);
        await Promise.resolve();
        if (calls.length === 1) throw new Error("temporary refusal");
      },
    });
    await dispatcher.handleCallback("callback/job/reconcile", {
      attempts: [{
        ...startParams(),
        restart_class: "adoptable",
        lease_expires_at_ms: 999,
      }],
    });

    // A later build reuses the runner key. The original attempt keeps its hook.
    await register(dispatcher, async () => {
      throw new Error("replacement must not run");
    }, "network", "build-2");
    const cancel = () => dispatcher.handleCallback("callback/job/cancel", {
      authority: AUTHORITY_1,
    });
    await assert.rejects(cancel(), /temporary refusal/);
    assert.deepEqual(await Promise.all([cancel(), cancel()]), [
      { accepted: true },
      { accepted: true },
    ]);
    assert.deepEqual(await cancel(), { accepted: true });
    assert.deepEqual(calls, [AUTHORITY_1, AUTHORITY_1]);
  });

  it("re-resolves credentials per attempt and rejects runner/profile ambiguity", async () => {
    const resolved: string[] = [];
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async () => null);
    dispatcher.registerJobCredentialResolver(async (profile) => {
      const token = `${profile}-${resolved.length + 1}`;
      resolved.push(token);
      return { token };
    });
    await register(dispatcher, async () => undefined);
    await dispatcher.handleCallback("callback/job/start", startParams());
    await dispatcher.waitForJobTasks();
    await dispatcher.handleCallback(
      "callback/job/start",
      startParams(AUTHORITY_2, "callback:job-1:attempt:2"),
    );
    await dispatcher.waitForJobTasks();
    assert.deepEqual(resolved, ["network-1", "network-2"]);

    await assert.rejects(
      register(dispatcher, async () => undefined, "security", "build-2"),
      /already bound to profile "network"/,
    );
  });

  it("rejects cleanly when scoped credentials cannot resolve", async () => {
    const dispatcher = new CallbackDispatcher();
    dispatcher.registerJobRpc(async () => null);
    await register(dispatcher, async () => undefined);
    assert.deepEqual(
      await dispatcher.handleCallback("callback/job/start", startParams()),
      {
        accepted: false,
        runner_handle: "callback:job-1:attempt:1",
      },
    );
  });
});
