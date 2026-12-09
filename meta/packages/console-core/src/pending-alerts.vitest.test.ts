import { describe, expect, it } from "vitest";
import { CONSOLE_RPC_METHODS } from "./contract";
import type { ApprovalResourceEnvironment } from "./pending-approvals";
import {
  ALERT_READ_LIMITS,
  ALERT_REFUSAL_WORDS,
  alertAcknowledgeParams,
  alertEntries,
  alertRefusal,
  alertShownWhole,
  countedAlerts,
  createAlertResource,
  normalizeAlert,
  type Alert,
  type AlertAcknowledgeParams,
} from "./pending-alerts";

const tick = async () => { for (let i = 0; i < 15; i++) await Promise.resolve(); };
function clock() {
  let now = 0, visible = true, id = 0;
  const timers = new Map<number, { at: number; callback(): void }>();
  const visibility = new Set<() => void>();
  const environment: ApprovalResourceEnvironment = {
    now: () => now, visible: () => visible,
    setTimeout(callback, ms) { const key = ++id; timers.set(key, { at: now + ms, callback }); return key; },
    clearTimeout(key) { timers.delete(key as number); },
    onVisibilityChange(callback) { visibility.add(callback); return () => { visibility.delete(callback); }; },
  };
  return {
    environment,
    advance(ms: number) {
      const until = now + ms;
      while (true) {
        const next = Array.from(timers.entries()).filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at)[0];
        if (!next) break;
        now = next[1].at; timers.delete(next[0]); next[1].callback();
      }
      now = until;
    },
  };
}

const PENDING_ID = `decision:${"a".repeat(64)}`;
const OTHER_ID = `decision:${"c".repeat(64)}`;
const DIGEST = `sha256:${"b".repeat(64)}`;
const TEXT = "The nightly export failed twice.\nPlease look before nine.";
const AGENT = "identity:release-planner";
const wire = (id = PENDING_ID, extra: Record<string, unknown> = {}) => ({
  pending_id: id,
  origin: { identity: AGENT },
  text: TEXT,
  created_at_ms: 1_000,
  deadline_at_ms: 3_600_000,
  subject_digest: DIGEST,
  ...extra,
});
const alert = (): Alert => normalizeAlert(wire())!;
const acknowledged = (id = PENDING_ID, extra: Record<string, unknown> = {}) => ({
  pending_id: id, kind: "alert", outcome: "acknowledged", decided_at_ms: 2_000, ...extra,
});
const rpcError = (code: number, data?: string | Record<string, unknown>, message = "refused by the gateway") => Object.assign(new Error(message), {
  rpcError: { code, message, ...(data ? { data: typeof data === "string" ? { kind: data } : data } : {}) },
});
/** The gateway's answer to a decide the alert itself refuses: invalid
 * params with the typed refusal, an object tagged by `kind`. */
const refusedError = (token: string) => rpcError(
  -32602, { kind: "decision_refused", decision_refusal: { kind: token } }, `decision ${PENDING_ID} refused the input: ${token}`,
);
/** The gateway's answer to a decide of an id that is not pending for the
 * caller: an id nobody holds, or an alert the caller may not see. */
const notPending = () => rpcError(-32602, undefined, "gating decision failed");
/** Whether a snapshot holds nothing of the wire alert: no id, raising
 * agent, digest or word of its text. */
const nothingKept = (snapshot: unknown) => {
  const held = JSON.stringify(snapshot);
  return ![PENDING_ID, OTHER_ID, AGENT, DIGEST, "nightly export", "before nine"].some((word) => held.includes(word));
};
/** A resource over a list a row changes, with every decide recorded. */
function resourceOver(input: {
  list?: unknown[];
  decide?(params: AlertAcknowledgeParams): unknown;
  readOnly?: boolean;
  load?(): unknown;
}) {
  const time = clock();
  const state = { list: input.list ?? [wire()], loads: 0, sent: [] as AlertAcknowledgeParams[] };
  const resource = createAlertResource({
    scopeKey: "scope", environment: time.environment, readOnly: input.readOnly,
    load: async () => { state.loads += 1; return input.load ? input.load() : { alerts: state.list }; },
    decide: async (params) => { state.sent.push(params); return input.decide ? input.decide(params) : acknowledged(params.pending_id); },
  });
  return { resource, state, time };
}

describe("normalizeAlert", () => {
  it("reads the alert the gateway lists, member for member", () => {
    expect(normalizeAlert(wire())).toEqual({
      pendingId: PENDING_ID,
      origin: { identity: AGENT },
      text: TEXT,
      createdAtMs: 1_000,
      deadlineAtMs: 3_600_000,
      subjectDigest: DIGEST,
    });
  });

  it("reads an alert without its times, and the mob its origin carries", () => {
    const bare = normalizeAlert({ pending_id: PENDING_ID, origin: { identity: AGENT, mob_id: "mob-two" }, text: "Look.", subject_digest: DIGEST })!;
    expect(bare.createdAtMs).toBeUndefined();
    expect(bare.deadlineAtMs).toBeUndefined();
    expect(bare.origin).toEqual({ identity: AGENT, mobId: "mob-two" });
  });

  it("drops an alert it cannot present and never throws", () => {
    for (const malformed of [
      null, undefined, 3, "alert", [], {},
      wire("  "),
      wire(PENDING_ID, { origin: undefined }),
      wire(PENDING_ID, { origin: { identity: 7 } }),
      wire(PENDING_ID, { subject_digest: "" }),
      wire(PENDING_ID, { text: undefined }),
      wire(PENDING_ID, { text: 4 }),
      wire(PENDING_ID, { text: "" }),
      // Only characters that show nothing: a zero-width space and a joiner.
      wire(PENDING_ID, { text: String.fromCodePoint(0x200b, 0x200d, 0x20) }),
    ]) {
      expect(normalizeAlert(malformed)).toBeNull();
    }
  });

  it("ignores members it does not know, so a later gateway's alert still reads", () => {
    const read = normalizeAlert({ ...wire(), severity: "high", origin: { identity: AGENT, conversation_id: "c1" }, acknowledged_by: "someone" })!;
    expect(read).toEqual(alert());
    expect(Object.keys(read).sort()).toEqual(["createdAtMs", "deadlineAtMs", "origin", "pendingId", "subjectDigest", "text"]);
  });

  it("cuts a text past its limit, says so, and does not call the alert shown whole", () => {
    const long = normalizeAlert(wire(PENDING_ID, { text: "x".repeat(ALERT_READ_LIMITS.text + 5) }))!;
    expect(Array.from(long.text).length).toBe(ALERT_READ_LIMITS.text);
    expect(long.shortened).toBe(true);
    expect(alertShownWhole(long)).toBe(false);
    const fits = normalizeAlert(wire(PENDING_ID, { text: "x".repeat(ALERT_READ_LIMITS.text) }))!;
    expect(fits.shortened).toBeUndefined();
    expect(alertShownWhole(fits)).toBe(true);
  });
});

describe("the acknowledgement on the wire", () => {
  it("is approve with the presented digest and nothing else", () => {
    const params = alertAcknowledgeParams(alert());
    expect(params).toEqual({ pending_id: PENDING_ID, decision: "approve", presented_digest: DIGEST });
    expect(Object.keys(params).sort()).toEqual(["decision", "pending_id", "presented_digest"]);
  });
});

describe("alertRefusal", () => {
  it("reads the decide's refusals by their kind, in the alert's own words", () => {
    for (const token of ["not_open", "expired", "subject_changed", "not_eligible"] as const) {
      expect(alertRefusal(refusedError(token))).toEqual({ kind: token, words: ALERT_REFUSAL_WORDS[token] });
    }
    expect(alertRefusal(rpcError(-32057, "approver_unauthenticated"))?.kind).toBe("approver_unauthenticated");
    expect(alertRefusal(rpcError(-32030, "access_denied"))?.kind).toBe("access_denied");
    expect(alertRefusal(notPending())).toEqual({ kind: "not_accepted", words: ALERT_REFUSAL_WORDS.not_accepted, detail: "gating decision failed" });
  });

  it("reads a field the gateway named in an acknowledgement as a refusal of its own, in the alert's own words", () => {
    // An acknowledgement holds nothing a person fills in: the field is kept
    // out of the words, and the gateway's sentence is the detail.
    expect(alertRefusal(rpcError(
      -32602, { kind: "decision_field_invalid", field: { name: "presented_digest" }, reason: "malformed" }, "invalid presented_digest: not a digest",
    ))).toEqual({ kind: "field_invalid", words: ALERT_REFUSAL_WORDS.field_invalid, detail: "invalid presented_digest: not a digest" });
    // A rule or a field a later gateway writes is the plain refusal it was before fields were named.
    for (const data of [
      { kind: "decision_field_invalid", field: { name: "presented_digest" }, reason: "shown_too_long_ago" },
      { kind: "decision_field_invalid", field: { name: "seen_at" }, reason: "malformed" },
    ]) {
      expect(alertRefusal(rpcError(-32602, data, "the alert was shown too long ago")))
        .toEqual({ kind: "not_accepted", words: ALERT_REFUSAL_WORDS.not_accepted, detail: "the alert was shown too long ago" });
    }
  });

  it("keeps only the kind of a refusal it does not know, and reads no refusal into a failure", () => {
    expect(alertRefusal(refusedError("held_elsewhere"))).toEqual({
      kind: "not_taken", words: ALERT_REFUSAL_WORDS.not_taken, detail: "The gateway's refusal: held_elsewhere",
    });
    expect(alertRefusal(new Error("network down"))).toBeNull();
    expect(alertRefusal(rpcError(-32000))).toBeNull();
  });

  it("says nothing of a question in any of its words", () => {
    for (const words of Object.values(ALERT_REFUSAL_WORDS)) expect(words).not.toMatch(/question|answer/i);
  });
});

describe("countedAlerts", () => {
  it("counts the alerts of a list that was read, and none of one that was not", () => {
    expect(countedAlerts("ready", 3)).toBe(3);
    expect(countedAlerts(undefined, 3)).toBe(3);
    for (const status of ["loading", "stale", "unavailable", "forbidden", "unsupported"] as const) expect(countedAlerts(status, 3)).toBe(0);
  });
});

describe("createAlertResource", () => {
  it("lists the alerts in the gateway's order, each once, with a place on the page", async () => {
    const { resource } = resourceOver({ list: [wire(OTHER_ID), wire(), wire(OTHER_ID), { pending_id: "broken" }] });
    await tick();
    const snapshot = resource.getSnapshot();
    expect(snapshot.status).toBe("ready");
    expect(snapshot.alerts.map((entry) => entry.pendingId)).toEqual([OTHER_ID, PENDING_ID]);
    expect(alertEntries(snapshot).map((entry) => entry.slot)).toEqual([1, 2]);
    expect(alertEntries(snapshot, "identity:another")).toEqual([]);
    resource.dispose();
  });

  it("reads an empty list as no alert, and an answer without the list as unavailable", async () => {
    const empty = resourceOver({ list: [] });
    await tick();
    expect(empty.resource.getSnapshot()).toMatchObject({ status: "ready", alerts: [] });
    empty.resource.dispose();
    const wrong = resourceOver({ load: () => ({ question_sets: [] }) });
    await tick();
    expect(wrong.resource.getSnapshot()).toMatchObject({ status: "unavailable", alerts: [] });
    wrong.resource.dispose();
  });

  it("acknowledges with approve and the digest alone, and keeps the gateway's own time", async () => {
    const { resource, state } = resourceOver({});
    await tick();
    state.list = [];
    await resource.acknowledge(PENDING_ID);
    expect(state.sent).toEqual([{ pending_id: PENDING_ID, decision: "approve", presented_digest: DIGEST }]);
    const snapshot = resource.getSnapshot();
    expect(snapshot.alerts).toEqual([]);
    expect(snapshot.closed.map((entry) => entry.alert.pendingId)).toEqual([PENDING_ID]);
    expect(snapshot.decisions[PENDING_ID]).toEqual({ phase: "acknowledged", decidedAtMs: 2_000 });
    expect(alertEntries(snapshot)).toMatchObject([{ closed: true, decision: { phase: "acknowledged" } }]);
    // A second press sends nothing: the alert is no longer open.
    await resource.acknowledge(PENDING_ID);
    expect(state.sent.length).toBe(1);
    resource.dispose();
  });

  it("does not call an alert acknowledged on an answer of another kind, outcome or id", async () => {
    for (const answer of [
      acknowledged(PENDING_ID, { kind: "question_set" }),
      acknowledged(PENDING_ID, { outcome: "answered" }),
      acknowledged(PENDING_ID, { outcome: "dismissed" }),
      acknowledged(OTHER_ID),
      { approved: true },
      null,
    ]) {
      const { resource } = resourceOver({ decide: () => answer });
      await tick();
      await resource.acknowledge(PENDING_ID);
      const snapshot = resource.getSnapshot();
      expect(snapshot.decisions[PENDING_ID]?.phase).toBe("failed");
      expect(snapshot.closed).toEqual([]);
      expect(snapshot.alerts.map((entry) => entry.pendingId)).toEqual([PENDING_ID]);
      resource.dispose();
    }
  });

  it("sends nothing while read-only, for an alert shown cut, and for an id it does not list", async () => {
    const locked = resourceOver({ readOnly: true });
    await tick();
    await locked.resource.acknowledge(PENDING_ID);
    expect(locked.state.sent).toEqual([]);
    expect(locked.resource.getSnapshot().readOnly).toBe(true);
    locked.resource.dispose();
    const cut = resourceOver({ list: [wire(PENDING_ID, { text: "x".repeat(ALERT_READ_LIMITS.text + 1) })] });
    await tick();
    await cut.resource.acknowledge(PENDING_ID);
    await cut.resource.acknowledge(OTHER_ID);
    expect(cut.state.sent).toEqual([]);
    cut.resource.dispose();
  });

  it("takes an alert the gateway says is no longer open off the page, with one line that holds nothing of it", async () => {
    const { resource, state } = resourceOver({ decide: () => { throw refusedError("not_open"); } });
    await tick();
    state.list = [];
    await resource.acknowledge(PENDING_ID);
    const snapshot = resource.getSnapshot();
    expect(snapshot.alerts).toEqual([]);
    expect(snapshot.closed).toEqual([]);
    expect(snapshot.notices).toMatchObject([{ slot: 1, kind: "not_open" }]);
    expect(nothingKept(snapshot)).toBe(true);
    resource.dispose();
  });

  it("reads a refusal after the alert's own deadline as a timeout", async () => {
    const { resource, state, time } = resourceOver({ list: [wire(PENDING_ID, { deadline_at_ms: 5_000 })], decide: () => { throw refusedError("not_open"); } });
    await tick();
    time.advance(6_000);
    state.list = [];
    await resource.acknowledge(PENDING_ID);
    expect(resource.getSnapshot().notices).toMatchObject([{ kind: "expired" }]);
    resource.dispose();
  });

  it("settles a refusal that names no reason by the next read: gone when unlisted, refused when still listed", async () => {
    const unlisted = resourceOver({ decide: () => { throw notPending(); } });
    await tick();
    unlisted.state.list = [];
    await unlisted.resource.acknowledge(PENDING_ID);
    expect(unlisted.resource.getSnapshot().notices).toMatchObject([{ kind: "gone" }]);
    expect(nothingKept(unlisted.resource.getSnapshot())).toBe(true);
    unlisted.resource.dispose();
    const listed = resourceOver({ decide: () => { throw notPending(); } });
    await tick();
    await listed.resource.acknowledge(PENDING_ID);
    expect(listed.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "refused", refusal: { kind: "not_accepted" } });
    expect(listed.resource.getSnapshot().alerts.length).toBe(1);
    listed.resource.dispose();
  });

  it("settles a field the gateway named in an acknowledgement by the next read too, and offers no acknowledge that would send nothing meanwhile", async () => {
    // An acknowledgement holds nothing a person corrects, so its card waits
    // for the read as it does after a refusal that names no reason: it
    // reads as sending until then, and a second press sends nothing.
    let release: (() => void) | undefined;
    const held = resourceOver({
      decide: () => { throw rpcError(-32602, { kind: "decision_field_invalid", field: { name: "presented_digest" }, reason: "malformed" }, "invalid presented_digest: not a digest"); },
      load: async () => {
        if (held.state.loads === 2) await new Promise<void>((resolve) => { release = resolve; });
        return { alerts: held.state.list };
      },
    });
    await tick();
    const refused = held.resource.acknowledge(PENDING_ID);
    await tick();
    expect(held.state.loads).toBe(2);
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "submitting" });
    const pressedAgain = held.resource.acknowledge(PENDING_ID);
    await tick();
    expect(held.state.sent).toHaveLength(1);
    release?.(); await refused; await pressedAgain;
    expect(held.state.sent).toHaveLength(1);
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "refused", refusal: { kind: "field_invalid", detail: "invalid presented_digest: not a digest" } });
    expect(held.resource.getSnapshot().alerts.length).toBe(1);
    // After the read the card offers the acknowledgement again, and it is sent.
    await held.resource.acknowledge(PENDING_ID);
    expect(held.state.sent).toHaveLength(2);
    held.resource.dispose();
  });

  it.each([
    ["subject_changed", () => refusedError("subject_changed")],
    ["not_eligible", () => refusedError("not_eligible")],
    ["not_taken", () => refusedError("presentation_incomplete")],
    ["caller_changed", () => rpcError(-32056, "caller_changed")],
    ["caller_not_current", () => rpcError(-32056, "caller_not_current")],
    ["not_sent", () => Object.assign(new Error("caller unknown"), { transportFailure: "caller_unknown" })],
  ] as const)("settles a refusal that does not say the alert stands as shown (%s) by the next read too: sending until then, no acknowledge that would send nothing meanwhile, and the next one is sent", async (kind, refuse) => {
    // The refusal does not say what the alert is now; the read that follows
    // does. Until it has ended the card reads as sending: it shows no
    // refusal yet, and a second press sends nothing.
    let release: (() => void) | undefined;
    const held = resourceOver({
      decide: (params) => {
        if (held.state.sent.length === 1) throw refuse();
        return acknowledged(params.pending_id);
      },
      load: async () => {
        if (held.state.loads === 2) await new Promise<void>((resolve) => { release = resolve; });
        return { alerts: held.state.list };
      },
    });
    await tick();
    const refused = held.resource.acknowledge(PENDING_ID);
    await tick();
    expect(held.state.loads).toBe(2);
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toEqual({ phase: "submitting" });
    expect(held.resource.getSnapshot().readOnly).toBe(false);
    const pressedAgain = held.resource.acknowledge(PENDING_ID);
    await tick();
    expect(held.state.sent).toHaveLength(1);
    // The read has ended and still lists the alert: the refusal is shown,
    // and the next acknowledgement is sent.
    release?.(); await refused; await pressedAgain;
    expect(held.state.sent).toHaveLength(1);
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "refused", refusal: { kind } });
    expect(held.resource.getSnapshot().alerts.length).toBe(1);
    await held.resource.acknowledge(PENDING_ID);
    expect(held.state.sent).toHaveLength(2);
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "acknowledged" });
    held.resource.dispose();
  });

  it.each([
    ["subject_changed", () => refusedError("subject_changed")],
    ["not_sent", () => Object.assign(new Error("caller unknown"), { transportFailure: "caller_unknown" })],
  ] as const)("shows such a refusal (%s) also when the read that follows it fails: the last list stands, with the alert and the refusal", async (kind, refuse) => {
    let refused = false;
    const failing = resourceOver({
      decide: () => { refused = true; throw refuse(); },
      load: () => {
        if (refused) throw new Error("network");
        return { alerts: failing.state.list };
      },
    });
    await tick();
    await failing.resource.acknowledge(PENDING_ID);
    const snapshot = failing.resource.getSnapshot();
    expect(snapshot.status).toBe("stale");
    expect(snapshot.alerts.length).toBe(1);
    expect(snapshot.decisions[PENDING_ID]).toMatchObject({ phase: "refused", refusal: { kind } });
    failing.resource.dispose();
  });

  it.each([
    ["subject_changed", false, () => refusedError("subject_changed")],
    ["subject_changed", true, () => refusedError("subject_changed")],
    ["not_accepted", false, () => notPending()],
    ["not_accepted", true, () => notPending()],
    ["field_invalid", false, () => rpcError(-32602, { kind: "decision_field_invalid", field: { name: "presented_digest" }, reason: "malformed" }, "invalid presented_digest: not a digest")],
    ["field_invalid", true, () => rpcError(-32602, { kind: "decision_field_invalid", field: { name: "presented_digest" }, reason: "malformed" }, "invalid presented_digest: not a digest")],
  ] as const)("shows a refusal that waited for its read (%s) only once its acknowledgement is over, so that one pressed in the moment it is shown goes out (a refresh asked for during that read: %s)", async (kind, refreshed, refuse) => {
    // The read that follows the refused acknowledgement is held. With a
    // refresh asked for meanwhile (the page became visible again, or a host
    // asked) the list is read once more after it, and that read is held too.
    let releaseSecond: (() => void) | undefined; let releaseThird: (() => void) | undefined;
    const held = resourceOver({
      decide: (params) => {
        if (held.state.sent.length === 1) throw refuse();
        return acknowledged(params.pending_id);
      },
      load: async () => {
        if (held.state.loads === 2) await new Promise<void>((resolve) => { releaseSecond = resolve; });
        if (refreshed && held.state.loads === 3) await new Promise<void>((resolve) => { releaseThird = resolve; });
        return { alerts: held.state.sent.length < 2 ? held.state.list : [] };
      },
    });
    // The person presses Acknowledge in the very moment the card shows the
    // refusal: the earliest press a card can take.
    let pressed: Promise<void> | undefined; let shown: string | undefined;
    held.resource.subscribe(() => {
      const decision = held.resource.getSnapshot().decisions[PENDING_ID];
      if (pressed || decision?.phase !== "refused") return;
      shown = decision.refusal?.kind;
      pressed = held.resource.acknowledge(PENDING_ID);
    });
    await tick();
    const refused = held.resource.acknowledge(PENDING_ID);
    await tick();
    expect(held.state.loads).toBe(2);
    expect(pressed).toBeUndefined();
    const asked = refreshed ? held.resource.refresh() : Promise.resolve();
    await tick();
    releaseSecond?.();
    await tick(); await tick(); await tick();
    if (refreshed) {
      // The first of the two reads was applied. The refused acknowledgement
      // waits for the second and is not over: the card still reads as
      // sending, and shows no refusal whose press would be handed to it.
      expect(held.state.loads).toBe(3);
      expect(held.resource.getSnapshot().decisions[PENDING_ID]).toEqual({ phase: "submitting" });
      expect(pressed).toBeUndefined();
      releaseThird?.();
    }
    await refused; await asked;
    await tick(); await tick(); await tick();
    // The refusal was shown, the press went out, and the gateway took it.
    expect(shown).toBe(kind);
    expect(pressed).toBeDefined();
    await pressed;
    expect(held.state.sent).toHaveLength(2);
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "acknowledged" });
    held.resource.dispose();
  });

  it("holds every card read-only once the gateway says the person may not decide", async () => {
    const { resource } = resourceOver({ list: [wire(), wire(OTHER_ID)], decide: () => { throw rpcError(-32030, "access_denied"); } });
    await tick();
    await resource.acknowledge(PENDING_ID);
    const snapshot = resource.getSnapshot();
    expect(snapshot).toMatchObject({ readOnly: true, readOnlyReason: "no_permission" });
    expect(snapshot.decisions[PENDING_ID]).toMatchObject({ phase: "refused", refusal: { kind: "access_denied" } });
    resource.dispose();
  });

  it.each([
    ["access_denied", () => rpcError(-32030, "access_denied"), "no_permission"],
    ["approver_unauthenticated", () => rpcError(-32057, "approver_unauthenticated"), "sign_in"],
  ] as const)("shows what the gateway said of the person (%s) at once, before the read that follows has ended, and locks every card", async (kind, refuse, reason) => {
    // Unlike the refusals that wait for their read, this one says what
    // holds now, for every card: it is not held back.
    let release: (() => void) | undefined;
    const held = resourceOver({
      list: [wire(), wire(OTHER_ID)],
      decide: () => { throw refuse(); },
      load: async () => {
        if (held.state.loads === 2) await new Promise<void>((resolve) => { release = resolve; });
        return { alerts: held.state.list };
      },
    });
    await tick();
    const refused = held.resource.acknowledge(PENDING_ID);
    await tick();
    expect(held.state.loads).toBe(2);
    expect(held.resource.getSnapshot()).toMatchObject({ readOnly: true, readOnlyReason: reason });
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "refused", refusal: { kind } });
    release?.(); await refused;
    expect(held.resource.getSnapshot()).toMatchObject({ readOnly: true, readOnlyReason: reason });
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "refused", refusal: { kind } });
    held.resource.dispose();
  });

  it("leaves an uncertain send as not confirmed, and says so when the alert then leaves the list", async () => {
    const { resource, state, time } = resourceOver({ decide: () => { throw new Error("network down"); } });
    await tick();
    await resource.acknowledge(PENDING_ID);
    expect(resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "failed" });
    state.list = [];
    time.advance(15_000);
    await tick();
    expect(resource.getSnapshot().notices).toMatchObject([{ kind: "sent_unconfirmed" }]);
    expect(nothingKept(resource.getSnapshot())).toBe(true);
    resource.dispose();
  });

  it.each([
    ["an answer that was lost", ["lost"]],
    ["an answer that does not confirm the outcome", ["unconfirmed"]],
    ["a retry, not sent, of an acknowledgement whose answer was lost", ["lost", "not_sent"]],
  ] as const)("shows %s as not confirmed only once the acknowledgement is over, so that one pressed in the moment it is shown goes out", async (_label, script) => {
    // The read after the last scripted acknowledgement is held; the gateway
    // lists the alert until it took an acknowledgement.
    let release: (() => void) | undefined;
    const heldRead = script.length + 1;
    const held = resourceOver({
      decide: (params) => {
        const step = script[held.state.sent.length - 1];
        if (step === "lost") throw new Error("network down");
        if (step === "unconfirmed") return { pending_id: params.pending_id, kind: "alert" };
        if (step === "not_sent") throw Object.assign(new Error("caller unknown"), { transportFailure: "caller_unknown" });
        return acknowledged(params.pending_id);
      },
      load: async () => {
        if (held.state.loads === heldRead) await new Promise<void>((resolve) => { release = resolve; });
        return { alerts: held.state.sent.length <= script.length ? held.state.list : [] };
      },
    });
    await tick();
    // The acknowledgements before the last one, each to its end.
    for (let index = 0; index < script.length - 1; index++) await held.resource.acknowledge(PENDING_ID);
    // From here on the person presses Acknowledge in the very moment the
    // card shows "Not confirmed" on a list it has read: the earliest press
    // that card can take.
    let pressed: Promise<void> | undefined;
    held.resource.subscribe(() => {
      const snapshot = held.resource.getSnapshot();
      if (pressed || snapshot.status !== "ready" || snapshot.readOnly || snapshot.decisions[PENDING_ID]?.phase !== "failed") return;
      pressed = held.resource.acknowledge(PENDING_ID);
    });
    const last = held.resource.acknowledge(PENDING_ID);
    await tick(); await tick(); await tick();
    expect(held.state.loads).toBe(heldRead);
    // The acknowledgement is not over: the read after it is on its way. The
    // card reads as sending and shows no state whose button would do nothing.
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toEqual({ phase: "submitting" });
    expect(pressed).toBeUndefined();
    release?.(); await last;
    await tick(); await tick(); await tick();
    // "Not confirmed" was shown, the press went out, and the gateway took it.
    expect(pressed).toBeDefined();
    await pressed;
    expect(held.state.sent).toHaveLength(script.length + 1);
    expect(held.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "acknowledged" });
    held.resource.dispose();
  });

  it("shows a lost answer as not confirmed on the last list when the read after it fails too, sends nothing while that list is out of date, and sends again after the next read", async () => {
    let down = false;
    const failing = resourceOver({
      decide: (params) => {
        if (failing.state.sent.length === 1) { down = true; throw new Error("network down"); }
        return acknowledged(params.pending_id);
      },
      load: () => {
        if (down) throw new Error("network down");
        return { alerts: failing.state.sent.length < 2 ? failing.state.list : [] };
      },
    });
    await tick();
    await failing.resource.acknowledge(PENDING_ID);
    const snapshot = failing.resource.getSnapshot();
    expect(snapshot.status).toBe("stale");
    expect(snapshot.alerts.length).toBe(1);
    expect(snapshot.decisions[PENDING_ID]).toMatchObject({ phase: "failed" });
    // The list is out of date: nothing is sent on it, which is why the card
    // offers no button in this state.
    await failing.resource.acknowledge(PENDING_ID);
    expect(failing.state.sent).toHaveLength(1);
    // The next read succeeds and still lists the alert: the resend goes out.
    down = false; await failing.resource.refresh();
    expect(failing.resource.getSnapshot().status).toBe("ready");
    await failing.resource.acknowledge(PENDING_ID);
    expect(failing.state.sent).toHaveLength(2);
    expect(failing.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "acknowledged" });
    failing.resource.dispose();
  });

  it("says in the line of an alert that leaves in the very read after a lost answer that the acknowledgement could not be confirmed", async () => {
    const { resource, state } = resourceOver({ decide: () => { state.list = []; throw new Error("network down"); } });
    await tick();
    await resource.acknowledge(PENDING_ID);
    const snapshot = resource.getSnapshot();
    expect(snapshot.alerts).toEqual([]);
    expect(snapshot.decisions).toEqual({});
    expect(snapshot.notices).toMatchObject([{ kind: "sent_unconfirmed" }]);
    expect(nothingKept(snapshot)).toBe(true);
    resource.dispose();
  });

  it.each([
    ["an answer that was lost", () => new Error("network down"), "failed"],
    ["a refusal that waits for its read", () => notPending(), "refused"],
  ] as const)("shows what an acknowledgement that ended while another was on its way left waiting (%s) once that one is over, also when the read after it fails", async (_label, fate, phase) => {
    const taken = new Set<string>();
    let loseOther: (() => void) | undefined; let first = true; let otherFirst = true;
    const both = resourceOver({
      // Read 1 lists both alerts. Read 2 follows the first acknowledgement to
      // end, while the other is still on its way, and is not applied. Read 3
      // follows the last one and fails. Later reads succeed.
      load: () => {
        if (both.state.loads === 3) throw new Error("network down");
        return { alerts: [wire(), wire(OTHER_ID)].filter((row) => !taken.has(row.pending_id)) };
      },
      decide: async (params) => {
        const id = params.pending_id;
        if (id === OTHER_ID && otherFirst) {
          otherFirst = false;
          await new Promise<void>((resolve) => { loseOther = resolve; });
          throw new Error("network down");
        }
        if (id === PENDING_ID && first) { first = false; throw fate(); }
        taken.add(id);
        return acknowledged(id);
      },
    });
    await tick();
    // The other acknowledgement is on its way while this one is sent and ends.
    const otherReply = both.resource.acknowledge(OTHER_ID);
    await tick();
    await both.resource.acknowledge(PENDING_ID);
    // This one is over, but another is on its way: no list is applied
    // meanwhile, and what this one left waits.
    expect(both.state.loads).toBe(2);
    expect(both.resource.getSnapshot().decisions[PENDING_ID]).toEqual({ phase: "submitting" });
    expect(both.resource.getSnapshot().decisions[OTHER_ID]).toEqual({ phase: "submitting" });
    // The other answer is lost, and the read after it fails. None is on its
    // way now, so each card says what became of its acknowledgement, on the
    // last list: none is left reading as sending with nothing sent.
    loseOther?.(); await otherReply;
    const snapshot = both.resource.getSnapshot();
    expect(both.state.loads).toBe(3);
    expect(snapshot.status).toBe("stale");
    expect(snapshot.alerts.length).toBe(2);
    expect(snapshot.decisions[PENDING_ID]).toMatchObject({ phase });
    expect(snapshot.decisions[OTHER_ID]).toMatchObject({ phase: "failed" });
    // The next read succeeds and lists both: each is acknowledged again.
    await both.resource.refresh();
    expect(both.resource.getSnapshot().status).toBe("ready");
    expect(both.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase });
    await both.resource.acknowledge(PENDING_ID); await both.resource.acknowledge(OTHER_ID);
    expect(both.state.sent).toHaveLength(4);
    expect(both.resource.getSnapshot().alerts).toEqual([]);
    expect(both.resource.getSnapshot().closed.length).toBe(2);
    both.resource.dispose();
  });

  it("leaves what an acknowledgement left waiting to it while it is not over, also when another ends first on the same read", async () => {
    const taken = new Set<string>();
    let release: (() => void) | undefined; let loseOther: (() => void) | undefined;
    let first = true; let otherFirst = true;
    const both = resourceOver({
      // Read 2, after the first acknowledgement to end, is held: the other
      // ends while it is on its way, and both wait for the same read.
      load: async () => {
        if (both.state.loads === 2) await new Promise<void>((resolve) => { release = resolve; });
        return { alerts: [wire(), wire(OTHER_ID)].filter((row) => !taken.has(row.pending_id)) };
      },
      decide: async (params) => {
        const id = params.pending_id;
        if (id === OTHER_ID && otherFirst) {
          otherFirst = false;
          await new Promise<void>((resolve) => { loseOther = resolve; });
          throw new Error("network down");
        }
        if (id === PENDING_ID && first) { first = false; throw new Error("network down"); }
        taken.add(id);
        return acknowledged(id);
      },
    });
    await tick();
    // The person acknowledges the other alert again in the very moment its
    // card shows "Not confirmed" on a list it has read.
    let pressed: Promise<void> | undefined;
    both.resource.subscribe(() => {
      const snapshot = both.resource.getSnapshot();
      if (pressed || snapshot.status !== "ready" || snapshot.readOnly || snapshot.decisions[OTHER_ID]?.phase !== "failed") return;
      pressed = both.resource.acknowledge(OTHER_ID);
    });
    const otherReply = both.resource.acknowledge(OTHER_ID);
    await tick();
    const reply = both.resource.acknowledge(PENDING_ID);
    await tick();
    expect(both.state.loads).toBe(2);
    // The other answer is lost while the first acknowledgement's read is on
    // its way.
    loseOther?.();
    await tick();
    expect(both.resource.getSnapshot().decisions[OTHER_ID]).toEqual({ phase: "submitting" });
    expect(pressed).toBeUndefined();
    // The read ends. The first acknowledgement is over first and shows its
    // own "Not confirmed"; the other shows its own when it is over, so the
    // press in that moment is an acknowledgement of its own and goes out.
    release?.(); await reply; await otherReply;
    await tick(); await tick(); await tick();
    expect(pressed).toBeDefined();
    await pressed;
    expect(both.state.sent).toHaveLength(3);
    expect(both.resource.getSnapshot().decisions[PENDING_ID]).toMatchObject({ phase: "failed" });
    expect(both.resource.getSnapshot().decisions[OTHER_ID]).toMatchObject({ phase: "acknowledged" });
    both.resource.dispose();
  });

  it("shows nothing on a gateway without alerts, and reads no more", async () => {
    for (const failure of [
      rpcError(-32601),
      Object.assign(new Error("Meta capability missing"), { kind: "console-capability-unavailable", method: CONSOLE_RPC_METHODS.gatingAlerts, availableMethods: [CONSOLE_RPC_METHODS.gatingQuestions] }),
    ]) {
      const { resource, state, time } = resourceOver({ load: () => { throw failure; } });
      await tick();
      expect(resource.getSnapshot()).toMatchObject({ status: "unsupported", alerts: [], readOnly: true });
      const loads = state.loads;
      time.advance(60_000);
      await tick();
      expect(state.loads).toBe(loads);
      resource.dispose();
    }
  });

  it("shows nothing to a caller the gateway denies the read", async () => {
    const { resource } = resourceOver({ load: () => { throw rpcError(-32030, "access_denied"); } });
    await tick();
    expect(resource.getSnapshot()).toMatchObject({ status: "forbidden", alerts: [], readOnly: true });
    resource.dispose();
  });

  it("drops an alert the gateway stops listing, whatever this clock says, and keeps nothing of it", async () => {
    const { resource, state, time } = resourceOver({});
    await tick();
    expect(resource.getSnapshot().alerts.length).toBe(1);
    state.list = [];
    time.advance(15_000);
    await tick();
    const snapshot = resource.getSnapshot();
    expect(snapshot.alerts).toEqual([]);
    expect(snapshot.notices).toMatchObject([{ slot: 1, kind: "gone" }]);
    expect(nothingKept(snapshot)).toBe(true);
    resource.dispose();
  });
});
