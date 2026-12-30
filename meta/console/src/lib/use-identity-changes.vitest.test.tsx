/**
 * The console's requests that wait for a person's decision: kept for the
 * life of the page, read again by their request id, and gone once decided,
 * withdrawn or ended.
 */
import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import { CONSOLE_COMMAND_NAMES, consoleCommandMethod } from "./headless";
import { useIdentityChanges, type IdentityCommand } from "./use-identity-changes";

const ALL = { available: true, canCreate: true, canChange: true, canRemove: true };

function setup(flags = ALL, readable = false) {
  const family = createScriptedIdentityFamily();
  const onChanged = vi.fn();
  const run = async (command: IdentityCommand, params: Record<string, unknown>) => {
    const answer = family.handle(consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), params);
    if (answer.lost) throw new Error("timed out");
    if (answer.error) throw Object.assign(new Error(answer.error.message), { rpcError: answer.error });
    return answer.result;
  };
  const hook = renderHook(
    (props: { flags: typeof ALL; readable: boolean }) => useIdentityChanges({ flags: props.flags, readable: props.readable, run, onChanged }),
    { initialProps: { flags, readable } },
  );
  return { family, onChanged, hook };
}

const NONE = { available: false, canCreate: false, canChange: false, canRemove: false };

describe("the console's changes of long-term agents", () => {
  it("is offered where the gateway serves the changes or the reads", () => {
    // Neither the changes nor the reads: nothing of the family.
    expect(setup(NONE).hook.result.current).toBeNull();
    const { hook } = setup();
    expect(hook.result.current?.flags).toEqual(ALL);
    // The same flags keep the same object: a panel reads again only on a change.
    const first = hook.result.current;
    hook.rerender({ flags: { ...ALL }, readable: false });
    expect(hook.result.current).toBe(first);
    // The reads without the changes: the archived agents can be listed, and
    // the flags offer no control.
    const reads = setup(NONE, true).hook.result.current;
    expect(reads?.flags).toEqual(NONE);
  });

  it("keeps a request that waits for a decision until it is decided", async () => {
    const { family, onChanged, hook } = setup();
    const api = () => hook.result.current!;
    const requestId = api().mintRequestId();
    let result: Awaited<ReturnType<ReturnType<typeof api>["change"]>> | undefined;
    await act(async () => {
      result = await api().change("create", { agents: [{ name: "auditor", profile: "reviewer" }] }, requestId, "The auditor");
    });
    expect(result).toMatchObject({ kind: "outcome", outcome: { outcome: "pending_decision", decisionId: "decision-1" } });
    expect(api().pending).toEqual([{ requestId, decisionId: "decision-1", change: "create", name: "The auditor", deadlineMs: expect.any(Number) }]);
    // Nothing changed yet, so nothing is read again.
    expect(onChanged).not.toHaveBeenCalled();

    // Still waiting: it stays.
    await act(async () => { await api().refreshPending(); });
    expect(api().pending).toHaveLength(1);

    // A person decides it: the request leaves the list and the roster is read again.
    family.decide("decision-1");
    const revision = api().revision;
    await act(async () => { await api().refreshPending(); });
    expect(api().pending).toEqual([]);
    expect(onChanged).toHaveBeenCalledTimes(1);
    expect(api().revision).toBe(revision + 1);
    expect(family.agents.has("auditor")).toBe(true);
  });

  it("drops a request that ended without a change, and reads nothing again for it", async () => {
    const { family, onChanged, hook } = setup();
    const api = () => hook.result.current!;
    const requestId = api().mintRequestId();
    await act(async () => {
      await api().change("create", { agents: [{ name: "auditor", profile: "reviewer" }] }, requestId, "The auditor");
    });
    family.decide("decision-1", false);
    await act(async () => { await api().refreshPending(); });
    expect(api().pending).toEqual([]);
    expect(onChanged).not.toHaveBeenCalled();
  });

  it("mock: keeps the refusal a request that waited for a decision ended with, where the approved change was refused when it was carried out", async () => {
    const { family, onChanged, hook } = setup();
    family.setToolsChange("require_approval");
    const api = () => hook.result.current!;
    const record = await api().loadRecord("warden");
    const requestId = api().mintRequestId();
    await act(async () => {
      await api().change("update", { name: "warden", expected_spec_digest: record.specDigest, set: { tool_overrides: { families: { shell: "enable" } } } }, requestId, "The warden");
    });
    expect(api().pending).toHaveLength(1);
    expect(api().ended).toEqual([]);
    // The team stops offering the shell. A person approves, and the scripted gateway refuses the change when it
    // carries it out: the operation's read answers that refusal.
    family.setToolsOffered(family.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    expect(family.decide(api().pending[0].decisionId)).toBe(true);
    await act(async () => { await api().refreshPending(); });
    expect(api().pending).toEqual([]);
    expect(api().ended).toEqual([{
      requestId,
      refusal: expect.objectContaining({
        kind: "decision_closed", retryable: false, detail: "The approved change was refused when it was carried out (unsupported).",
        data: expect.objectContaining({ state: "execution_refused" }),
      }),
    }]);
    // Nothing was made, so nothing is read again for it.
    expect(onChanged).not.toHaveBeenCalled();
    // A request that ended in a change is none of these.
    const made = setup();
    made.family.setToolsChange("require_approval");
    const madeApi = () => made.hook.result.current!;
    const again = await madeApi().loadRecord("warden");
    await act(async () => {
      await madeApi().change("update", { name: "warden", expected_spec_digest: again.specDigest, set: { tool_overrides: { families: { shell: "enable" } } } }, "made-1", "The warden");
    });
    made.family.decide(madeApi().pending[0].decisionId);
    await act(async () => { await madeApi().refreshPending(); });
    expect(madeApi().pending).toEqual([]);
    expect(madeApi().ended).toEqual([]);
    expect(made.onChanged).toHaveBeenCalledTimes(1);
  });

  it("mock: reads the operation of a request that is refused when it is sent again, and keeps the decision it still waits for", async () => {
    const { family, hook } = setup();
    family.setToolsChange("require_approval");
    const api = () => hook.result.current!;
    const record = await api().loadRecord("warden");
    const request = { name: "warden", expected_spec_digest: record.specDigest, set: { tool_overrides: { families: { shell: "enable" } } } };
    const requestId = api().mintRequestId();
    // The request is held, and its answer is lost: the page knows of no decision.
    family.scriptNext("meta/identity/update", { fail: "after" });
    let first: unknown;
    await act(async () => { first = await api().change("update", request, requestId, "The warden"); });
    expect(first).toMatchObject({ kind: "failed" });
    expect(api().pending).toEqual([]);
    // The team stops offering the shell. Sent again under its id, the scripted gateway refuses the request at the
    // family's field while its operation still waits. The operation is read, and what it says is the answer.
    family.setToolsOffered(family.TOOL_FAMILIES.filter((id: string) => id !== "shell"));
    let again: unknown;
    await act(async () => { again = await api().change("update", request, requestId, "The warden"); });
    expect(again).toMatchObject({ kind: "outcome", outcome: { outcome: "pending_decision", decisionId: "decision-1" } });
    expect(api().pending).toEqual([{ requestId, decisionId: "decision-1", change: "update", name: "The warden", deadlineMs: expect.any(Number) }]);
    expect(family.calls.slice(-2)).toEqual([
      { method: "meta/identity/update", params: { ...request, request_id: requestId } },
      { method: "meta/identity/operation", params: { request_id: requestId } },
    ]);
    // A request refused the first time it is sent is refused: no operation is read for it.
    const other = api().mintRequestId();
    let refused: unknown;
    await act(async () => { refused = await api().change("update", request, other, "The warden"); });
    expect(refused).toMatchObject({ kind: "refused", refusal: { kind: "unsupported", field: "set.tool_overrides.families.shell" } });
    expect(family.calls.at(-1)?.method).toBe("meta/identity/update");
    // Sent again, it is refused again; its operation is read, waits for nothing, and the refusal stands.
    await act(async () => { refused = await api().change("update", request, other, "The warden"); });
    expect(refused).toMatchObject({ kind: "refused", refusal: { kind: "unsupported", field: "set.tool_overrides.families.shell" } });
    expect(family.calls.at(-1)).toEqual({ method: "meta/identity/operation", params: { request_id: other } });
    expect(api().pending).toHaveLength(1);
    // The operation's read lost, for a request the page already shows as waiting: the page says what it holds of
    // it, that it waits, and not the refusal of the request sent again.
    family.scriptNext("meta/identity/operation", { fail: "before" });
    let kept: unknown;
    await act(async () => { kept = await api().change("update", request, requestId, "The warden"); });
    expect(kept).toMatchObject({ kind: "outcome", outcome: { outcome: "pending_decision", decisionId: "decision-1" } });
    expect(api().pending).toHaveLength(1);
    // The same loss for a request the page does not show as waiting: the refusal stands.
    family.scriptNext("meta/identity/operation", { fail: "before" });
    await act(async () => { refused = await api().change("update", request, other, "The warden"); });
    expect(refused).toMatchObject({ kind: "refused" });
    expect(api().pending).toHaveLength(1);
    // A read that IS answered, and says that the request waits no longer (it was withdrawn elsewhere): the refusal
    // of the request sent again stands, whatever the page still lists. The refusal of the request sent again is
    // scripted here: what a gateway answers a withdrawn request that is sent again was not seen.
    family.handle("meta/identity/withdraw", { request_id: requestId });
    family.scriptNext("meta/identity/update", { refuse: { kind: "unsupported", field: "set.tool_overrides.families.shell", feature: "tool_family_not_offered_by_host" } });
    await act(async () => { refused = await api().change("update", request, requestId, "The warden"); });
    expect(refused).toMatchObject({ kind: "refused", refusal: { kind: "unsupported" } });
    expect(family.calls.at(-1)).toEqual({ method: "meta/identity/operation", params: { request_id: requestId } });
    expect(family.handle("meta/identity/operation", { request_id: requestId })?.result).toMatchObject({ outcome: "refused", kind: "decision_closed", state: "withdrawn" });
  });

  it("mock: takes the operation's answer that the change was made as the outcome of a request that is refused when it is sent again", async () => {
    // The first try is carried out and its answer lost. The request sent again is refused (scripted: what a gateway
    // answers a request that was carried out and is sent again after the team changed was not seen; the script
    // itself answers the outcome again). The operation's read says that the change was made, and that is the answer:
    // the refusal of the request sent again would say that nothing was changed, which is not so.
    const { family, onChanged, hook } = setup();
    const api = () => hook.result.current!;
    const record = await api().loadRecord("warden");
    const request = { name: "warden", expected_spec_digest: record.specDigest, set: { tool_overrides: { families: { shell: "enable" } } } };
    const requestId = api().mintRequestId();
    family.scriptNext("meta/identity/update", { fail: "after" });
    let first: unknown;
    await act(async () => { first = await api().change("update", request, requestId, "The warden"); });
    expect(first).toMatchObject({ kind: "failed" });
    expect(family.agents.get("warden").tool_overrides).toEqual({ families: { shell: "enable" } });
    const changes = onChanged.mock.calls.length;
    family.scriptNext("meta/identity/update", { refuse: { kind: "unsupported", field: "set.tool_overrides.families.shell", feature: "tool_family_not_offered_by_host" } });
    let again: unknown;
    await act(async () => { again = await api().change("update", request, requestId, "The warden"); });
    expect(again).toMatchObject({ kind: "outcome", outcome: { outcome: "done", agents: [{ name: "warden", state: "committed" }] } });
    expect(family.calls.at(-1)).toEqual({ method: "meta/identity/operation", params: { request_id: requestId } });
    // The change was made: the roster is read again, and nothing is listed as waiting.
    expect(onChanged.mock.calls.length).toBe(changes + 1);
    expect(api().pending).toEqual([]);
    // An operation the gateway knows nothing of is no such answer: the refusal stands.
    const other = api().mintRequestId();
    family.scriptNext("meta/identity/update", { fail: "before" });
    await act(async () => { await api().change("update", request, other, "The warden"); });
    family.scriptNext("meta/identity/update", { refuse: { kind: "unsupported", field: "set.tool_overrides.families.shell", feature: "tool_family_not_offered_by_host" } });
    await act(async () => { again = await api().change("update", request, other, "The warden"); });
    expect(again).toMatchObject({ kind: "refused", refusal: { kind: "unsupported" } });
    expect(family.handle("meta/identity/operation", { request_id: other })?.result).toMatchObject({ outcome: "unknown" });
    // The same for a new agent that is committed with its host's preparation still pending: the operation says so.
    const third = api().mintRequestId();
    const create = { agents: [{ name: "porter", profile: "worker", labels: { preparation: "host" } }] };
    family.scriptNext("meta/identity/create", { fail: "after" });
    await act(async () => { await api().change("create", create, third, "Porter"); });
    family.scriptNext("meta/identity/create", { refuse: { kind: "name_taken", field: "agents[0].name", by: "identity" } });
    await act(async () => { again = await api().change("create", create, third, "Porter"); });
    expect(again).toMatchObject({ kind: "outcome", outcome: { outcome: "pending_preparation", agents: [{ name: "porter" }] } });
  });

  it("reads no operation for a request sent again that the console itself did not send", async () => {
    // The first try gets no answer; the second is not sent at all (the console finds that the gateway does not
    // offer the method). Nothing is asked of the gateway about it.
    const asked: string[] = [];
    let tries = 0;
    const run = async (command: IdentityCommand) => {
      asked.push(command);
      tries += 1;
      if (tries === 1) throw new Error("timed out");
      throw Object.assign(new Error("The gateway does not offer this method."), { kind: "console-capability-unavailable" });
    };
    const hook = renderHook(() => useIdentityChanges({ flags: ALL, readable: true, run, onChanged: () => {} }));
    const api = () => hook.result.current!;
    const request = { name: "warden", expected_spec_digest: "sha256:1", set: { display_name: "The warden" } };
    let result: unknown;
    await act(async () => { result = await api().change("update", request, "again-1", "The warden"); });
    expect(result).toMatchObject({ kind: "failed" });
    await act(async () => { result = await api().change("update", request, "again-1", "The warden"); });
    expect(result).toMatchObject({ kind: "refused", refusal: { origin: "console" } });
    expect(asked).toEqual(["updateAgent", "updateAgent"]);
  });

  it("withdraws its own request by its request id", async () => {
    const { family, hook } = setup();
    const api = () => hook.result.current!;
    const requestId = api().mintRequestId();
    await act(async () => {
      await api().change("create", { agents: [{ name: "auditor", profile: "reviewer" }] }, requestId, "The auditor");
    });
    let withdrawn: unknown;
    await act(async () => { withdrawn = await api().withdraw(requestId); });
    expect(withdrawn).toEqual({ kind: "withdrawn" });
    expect(api().pending).toEqual([]);
    expect(family.calls.at(-1)).toEqual({ method: "meta/identity/withdraw", params: { request_id: requestId } });
    // A request that is no longer held answers the gateway's refusal.
    await act(async () => { withdrawn = await api().withdraw(requestId); });
    expect(withdrawn).toMatchObject({ kind: "refused", refusal: { kind: "decision_not_found", detail: "No such decision." } });
  });

  it("tells a refusal from a lost answer, and reads the roster again only when a change may have been made", async () => {
    const { family, onChanged, hook } = setup();
    const api = () => hook.result.current!;
    let result: unknown;
    await act(async () => {
      result = await api().change("create", { agents: [{ name: "warden", profile: "worker" }] }, "r-1", "warden");
    });
    expect(result).toMatchObject({ kind: "refused", refusal: { kind: "name_taken", field: "agents[0].name" } });
    expect(onChanged).not.toHaveBeenCalled();
    family.scriptNext("meta/identity/create", { fail: "after" });
    await act(async () => {
      result = await api().change("create", { agents: [{ name: "scout", profile: "worker" }] }, "r-2", "scout");
    });
    expect(result).toEqual({ kind: "failed", message: "timed out" });
    expect(onChanged).toHaveBeenCalledTimes(1);
    await act(async () => {
      result = await api().change("create", { agents: [{ name: "scout", profile: "worker" }] }, "r-2", "scout");
    });
    expect(result).toMatchObject({ kind: "outcome", outcome: { outcome: "done" } });
    expect(onChanged).toHaveBeenCalledTimes(2);
  });

  it("reads every answer of the gateway as an answer: only a lost one is no answer", async () => {
    const { family, onChanged, hook } = setup();
    const api = () => hook.result.current!;
    let result: unknown;
    // The gateway's other refusals are answers too: nothing was made, and
    // nothing is read again.
    for (const error of [
      { code: -32030, message: "access denied", data: { kind: "access_denied", action: "agent.identity.manage" } },
      { code: -32010, message: "console is read-only", data: { kind: "read_only" } },
      { code: -32047, message: "a candidate launch changes nothing", data: { kind: "candidate_launch" } },
      { code: -32000, message: "internal error" },
    ]) {
      family.scriptNext("meta/identity/create", { error });
      await act(async () => {
        result = await api().change("create", { agents: [{ name: "scout", profile: "worker" }] }, `r-${error.code}`, "scout");
      });
      expect(result).toMatchObject({
        kind: "refused",
        refusal: { kind: error.data?.kind ?? "", retryable: false, detail: error.message, origin: "gateway" },
      });
    }
    expect(onChanged).not.toHaveBeenCalled();
    expect(family.agents.has("scout")).toBe(false);
    // The family's own refusal carries no such mark.
    await act(async () => {
      result = await api().change("create", { agents: [{ name: "warden", profile: "worker" }] }, "r-own", "warden");
    });
    expect((result as { refusal: { origin?: string } }).refusal.origin).toBeUndefined();
  });

  it("asks the gateway what a change would get, under a request id of its own, and takes only its judgment as one", async () => {
    const { family, onChanged, hook } = setup();
    const api = () => hook.result.current!;
    const digest = family.handle("meta/identity/get", { name: "warden" }).result.spec_digest;
    const request = (profile: string) => ({ name: "warden", expected_spec_digest: digest, set: { profile } });
    let result: unknown;
    await act(async () => { result = await api().plan("update", request("operator")); });
    expect(result).toEqual({ kind: "plan", plan: { outcome: "allow" } });
    family.setProfileChange("reviewer", "deny");
    await act(async () => { result = await api().plan("update", request("reviewer")); });
    // The refusal of a class the rules deny names the class and no field.
    expect(result).toMatchObject({ kind: "refused", refusal: { kind: "change_denied", data: { change: "profile" } } });
    expect((result as { refusal: { field?: string } }).refusal.field).toBeUndefined();
    // A plan that was refused as a read, lost or unreadable says nothing
    // about the change: the gateway judges it when it is sent.
    for (const script of [
      { error: { code: -32030, message: "access denied", data: { kind: "access_denied", action: "agent.view" } } },
      { fail: "before" },
    ]) {
      family.scriptNext("meta/identity/plan", script);
      await act(async () => { result = await api().plan("update", request("operator")); });
      expect(result).toEqual({ kind: "unknown" });
    }
    const plans = family.calls.filter((call: { method: string }) => call.method === "meta/identity/plan").map((call: { params: Record<string, unknown> }) => call.params);
    expect(plans[0]).toEqual({ change: "update", request_id: expect.stringMatching(/\S/), ...request("operator") });
    // Each question is a request of its own.
    expect(new Set(plans.map((params: Record<string, unknown>) => params.request_id)).size).toBe(plans.length);
    // Nothing changed, so nothing is read again and nothing waits.
    expect(onChanged).not.toHaveBeenCalled();
    expect(api().pending).toEqual([]);
    expect(family.agents.get("warden").profile).toBe("worker");
  });

  it("takes the gateway's refusal of a caller it takes no tool choices from as its answer to a plan, and no other error of the gateway's", async () => {
    const { family, onChanged, hook } = setup();
    const api = () => hook.result.current!;
    const digest = family.handle("meta/identity/get", { name: "warden" })!.result.spec_digest;
    const request = { name: "warden", expected_spec_digest: digest, set: { profile: "operator" } };
    let result: unknown;
    // The gateway answers so a change that names tool choices or would carry stored ones, and the plan of one: it
    // is its judgment of the change as planned, and is kept as the refusal it is, marked as the gateway's own.
    family.scriptNext("meta/identity/plan", { error: { code: -32030, message: "access denied: agent.tool_grants.manage", data: { kind: "access_denied", action: "agent.tool_grants.manage", resource: "warden" } } });
    await act(async () => { result = await api().plan("update", request); });
    expect(result).toEqual({
      kind: "refused",
      refusal: { kind: "access_denied", retryable: false, detail: "access denied: agent.tool_grants.manage", data: { kind: "access_denied", action: "agent.tool_grants.manage", resource: "warden" }, origin: "gateway" },
    });
    // Another action, another kind, an error with no data: not a judgment of the change.
    for (const error of [
      { code: -32030, message: "access denied", data: { kind: "access_denied", action: "agent.view" } },
      { code: -32030, message: "access denied", data: { kind: "access_denied" } },
      { code: -32603, message: "internal error", data: { kind: "internal", action: "agent.tool_grants.manage" } },
      { code: -32603, message: "internal error" },
    ]) {
      family.scriptNext("meta/identity/plan", { error });
      await act(async () => { result = await api().plan("update", request); });
      expect(result, JSON.stringify(error)).toEqual({ kind: "unknown" });
    }
    expect(onChanged).not.toHaveBeenCalled();
    expect(family.agents.get("warden").profile).toBe("worker");
  });

  it("reads every page of the directory and of the agents without a member", async () => {
    const family = createScriptedIdentityFamily({ pageSize: 1 });
    family.seed({ name: "oldhand", archived: true });
    // One that still waits for its host is read with the archived ones;
    // an agent that has a member is not.
    family.seed({ name: "porter", readiness: "preparation_pending" });
    family.seed({ name: "relic", archived: true });
    const run = async (command: IdentityCommand, params: Record<string, unknown>) =>
      family.handle(consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), params).result;
    const { result } = renderHook(() => useIdentityChanges({ flags: ALL, readable: true, run, onChanged: () => {} }));
    const directory = await result.current!.loadDirectory();
    expect(directory.profiles.map((entry) => entry.profile)).toEqual(["worker", "reviewer", "operator"]);
    expect(directory.requester).toEqual({ kind: "human" });
    expect(directory.peers.map((entry) => entry.name)).toEqual(["helper", "warden", "porter"]);
    expect((await result.current!.loadOffRoster()).map((agent) => [agent.name, agent.archived]))
      .toEqual([["oldhand", true], ["porter", false], ["relic", true]]);
  });

  it("makes every request of an agent's change about the agent it was asked for, never about a name an answer gave", async () => {
    // An agent the console knows by one key (`support/reviewer`), whose
    // gateway answers with the agent as it knows it (`reviewer`).
    const family = createScriptedIdentityFamily({ agents: [{ name: "reviewer", profile: "worker", instructions: ["Review the work."] }] });
    family.setProfileChange("reviewer", "require_approval");
    const asked: Array<[string, unknown, unknown]> = [];
    const run = async (command: IdentityCommand, params: Record<string, unknown>, about?: string) => {
      asked.push([command, params.name, about]);
      const own = typeof params.name === "string" ? { ...params, name: params.name.replace(/^support\//, "") } : params;
      const answer = family.handle(consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), own);
      if (answer.error) throw Object.assign(new Error(answer.error.message), { rpcError: answer.error });
      return answer.result;
    };
    const hook = renderHook(() => useIdentityChanges({ flags: ALL, readable: true, run, onChanged: () => {} }));
    const api = () => hook.result.current!;

    // The record is the one of the agent asked for: under the key it was asked by.
    const record = await api().loadRecord("support/reviewer");
    expect(record.name).toBe("support/reviewer");
    await (api().loadDirectory as (about?: string) => Promise<unknown>)("support/reviewer");
    const request = { name: record.name, expected_spec_digest: record.specDigest, set: { profile: "reviewer" } };
    await api().plan("update", request);
    const requestId = api().mintRequestId();
    await act(async () => { await api().change("update", request, requestId, "Reviewer"); });
    expect(api().pending.map((entry) => entry.requestId)).toEqual([requestId]);
    // The held request is read and withdrawn by its id: still about that agent.
    await act(async () => { await api().refreshPending(); });
    await act(async () => { await api().withdraw(requestId); });
    expect(asked).toEqual([
      ["getAgentRecord", "support/reviewer", "support/reviewer"],
      ["listAgentDirectory", undefined, "support/reviewer"],
      ["planAgentChange", "support/reviewer", "support/reviewer"],
      ["updateAgent", "support/reviewer", "support/reviewer"],
      ["getAgentChange", undefined, "support/reviewer"],
      ["withdrawAgentChange", undefined, "support/reviewer"],
    ]);
  });
});

// Every row below runs the hook over the scripted identity family: a mock of a gateway. None shows a read through a gateway.
describe("mock: the console's read of an agent's tools", () => {
  function toolsSetup(served: "served" | "not_served" | "not_said" = "served") {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", display_name: "Scout", profile: "worker" });
    const asked: Array<[string, Record<string, unknown>, unknown]> = [];
    const run = async (command: IdentityCommand, params: Record<string, unknown>, about?: string) => {
      asked.push([command, params, about]);
      const answer = family.handle(consoleCommandMethod(CONSOLE_COMMAND_NAMES[command]), params);
      if (answer.lost) throw new Error("timed out");
      if (answer.error) throw Object.assign(new Error(answer.error.message), { rpcError: answer.error });
      return answer.result;
    };
    const hook = renderHook(() => useIdentityChanges({
      flags: ALL, readable: true, run, onChanged: () => {}, ...(served === "not_said" ? {} : { toolsReadable: served === "served" }),
    }));
    return { family, asked, api: () => hook.result.current! };
  }

  it("mock: has no read of tools where the gateway does not serve it, so an earlier gateway is shown no Tools section", () => {
    expect(toolsSetup("not_served").api().loadTools).toBeNull();
    // Nothing said of it is the same as not served: the read is never assumed.
    expect(toolsSetup("not_said").api().loadTools).toBeNull();
    expect(toolsSetup("served").api().loadTools).toBeTypeOf("function");
  });

  it("mock: reads nothing of tools until it is asked, and then the agent it was asked for", async () => {
    const { family, asked, api } = toolsSetup();
    // Making the hook reads nothing: the section is read when a person opens it.
    expect(asked).toEqual([]);
    const read = await api().loadTools!({ name: "scout" });
    expect(asked).toEqual([["getAgentTools", { name: "scout" }, "scout"]]);
    if (read.kind !== "tools") throw new Error("the read is an answer");
    // The read is the model's own, made for the agent that was asked for: it carries the record's digest.
    expect(read.tools.agent).toBe("scout");
    expect(read.tools.specDigest).toBe(family.handle("meta/identity/get", { name: "scout" }).result.spec_digest);
    expect(read.tools.units.map((unit) => unit.id)).toEqual(family.TOOL_FAMILIES);
    expect(read.tools.canChange).toBe(true);
  });

  it("mock: reads a profile alone for a new agent, and an agent as it would stand on another profile", async () => {
    const { asked, api } = toolsSetup();
    const fresh = await api().loadTools!({ profile: "worker" });
    if (fresh.kind !== "tools") throw new Error("the read is an answer");
    expect(fresh.tools.agent).toBeUndefined();
    expect(fresh.tools.profile).toBe("worker");
    const moved = await api().loadTools!({ name: "scout", profile: "reviewer" });
    if (moved.kind !== "tools") throw new Error("the read is an answer");
    expect(moved.tools.agent).toBe("scout");
    expect(moved.tools.profile).toBe("reviewer");
    // A read for a profile alone names no agent and is about none; a read for an agent is about that agent.
    expect(asked).toEqual([
      ["getAgentTools", { profile: "worker" }, undefined],
      ["getAgentTools", { name: "scout", profile: "reviewer" }, "scout"],
    ]);
    // Empty members are not sent.
    await api().loadTools!({ name: "scout", profile: "" });
    expect(asked.at(-1)).toEqual(["getAgentTools", { name: "scout" }, "scout"]);
  });

  it("mock: says an answered refusal of the read as a refusal, and a lost or unreadable one as no answer", async () => {
    const { family, api } = toolsSetup();
    // The family's own refusal: an agent the team does not have (or that the caller may not see).
    expect(await api().loadTools!({ name: "nobody" })).toMatchObject({ kind: "refused", refusal: { kind: "identity_unknown", field: "name" } });
    expect(await api().loadTools!({ profile: "nothing" })).toMatchObject({ kind: "refused", refusal: { kind: "profile_unknown", field: "profile" } });
    // Asked for nothing: no call is made for it.
    const before = family.calls.length;
    expect(await api().loadTools!({})).toEqual({ kind: "unreadable" });
    expect(family.calls.length).toBe(before);
    // A refusal the gateway answered that is not the family's (its own refusal of a caller who may not view) is an
    // answer too: it is kept apart from a call that was lost, as every other call of the family keeps it.
    family.scriptNext("meta/identity/tools", { error: { code: -32030, message: "access denied", data: { kind: "access_denied", action: "agent.view" } } });
    expect(await api().loadTools!({ name: "scout" })).toMatchObject({ kind: "refused", refusal: { kind: "access_denied", origin: "gateway", detail: "access denied" } });
    // A call that was lost, an answer that was lost: nothing is known.
    family.scriptNext("meta/identity/tools", { fail: "before" });
    expect(await api().loadTools!({ name: "scout" })).toEqual({ kind: "unreadable" });
    family.scriptNext("meta/identity/tools", { fail: "after" });
    expect(await api().loadTools!({ name: "scout" })).toEqual({ kind: "unreadable" });
    // And nothing of it changed anything.
    expect(api().pending).toEqual([]);
  });

  it("mock: says an answer that lists no units as no answer, whatever else it holds", async () => {
    const run = async () => ({ profile: "worker", can_change: true });
    const hook = renderHook(() => useIdentityChanges({ flags: ALL, readable: true, toolsReadable: true, run, onChanged: () => {} }));
    expect(await hook.result.current!.loadTools!({ name: "scout" })).toEqual({ kind: "unreadable" });
    expect(await hook.result.current!.loadTools!({ profile: "worker" })).toEqual({ kind: "unreadable" });
  });
});
