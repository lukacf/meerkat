import { CONSOLE_RPC_METHODS } from "./contract";
import type { ApprovalResourceEnvironment } from "./pending-approvals";
import { questionSetRefusal, readableText, type QuestionSetRefusalKind } from "./pending-questions";

/** One open alert an agent raised to a person (`meta/gating/alerts`). An
 * alert asks nothing: a person who read it acknowledges it, and the agent
 * is then told that it was acknowledged and when, never by whom. */
export interface Alert {
  pendingId: string;
  /** The raising agent, and the mob the entry carries beside its name (the
   * pair of a frame) when it carries one. */
  origin: { identity: string; mobId?: string };
  /** The alert's words, as the agent wrote them. */
  text: string;
  createdAtMs?: number;
  deadlineAtMs?: number;
  /** The digest of what was presented; an acknowledgement sends it back. */
  subjectDigest: string;
  /** The text was longer than the reader's limit and is shown cut. */
  shortened?: true;
}
/** The `meta/gating/decide` request that acknowledges an alert: approve,
 * the digest of what was presented, and nothing else. */
export interface AlertAcknowledgeParams {
  pending_id: string;
  decision: "approve";
  presented_digest: string;
}
/** What the gateway said of an acknowledgement it did not take: the kinds
 * of a question set's refusal, which the decide answers for every kind it
 * decides. Nothing was sent to the agent in any of them. */
export type AlertRefusalKind = QuestionSetRefusalKind;
/** An acknowledgement the gateway refused: nothing was sent to the agent. */
export interface AlertRefusal {
  kind: AlertRefusalKind;
  /** The reason in words for the person, with what to do. */
  words: string;
  /** What the gateway said, where the words do not say it all. */
  detail?: string;
}
export interface AlertDecisionState {
  /** Unavailable means a typed capability refusal before dispatch; refused a
   * typed refusal by the gateway after dispatch (nothing was decided); failed
   * retains outcome uncertainty. */
  phase: "submitting" | "acknowledged" | "failed" | "refused" | "unavailable";
  /** When the gateway took the acknowledgement, by its own clock. */
  decidedAtMs?: number;
  error?: string;
  refusal?: AlertRefusal;
}
/** An alert this console acknowledged, with the gateway's own result. An
 * alert that left the list any other way is not kept. */
export interface ClosedAlert {
  alert: Alert;
  closedAtMs: number;
}
/** Why a card left the screen: the read no longer lists its alert (`gone`),
 * it did so after a send this console could not confirm
 * (`sent_unconfirmed`), or the gateway refused this console's
 * acknowledgement because the alert is no longer open (`not_open`) or timed
 * out (`expired`: the gateway said so, or it said `not_open` after the
 * alert's own deadline). */
export type AlertNoticeKind = "gone" | "sent_unconfirmed" | "not_open" | "expired";
/** One neutral line for a card that left. It holds nothing of the alert:
 * the card's own place on this page (`slot`), why it left, and when. */
export interface AlertNotice {
  slot: number;
  kind: AlertNoticeKind;
  atMs: number;
}
export interface AlertSnapshot {
  scopeKey: string;
  /** Unsupported comes from a gateway without alerts (shown as nothing);
   * unavailable is a transient read failure. */
  status: "loading" | "ready" | "stale" | "unavailable" | "forbidden" | "unsupported";
  /** The open alerts, as the gateway lists them: soonest deadline first. */
  alerts: readonly Alert[];
  /** Alerts this console acknowledged, newest first. */
  closed: readonly ClosedAlert[];
  decisions: Readonly<Record<string, AlertDecisionState>>;
  /** The lines of the cards that left, newest first; each goes a minute
   * after its card. */
  notices: readonly AlertNotice[];
  /** The place of each listed or closed alert's card on this page: a number
   * this console counts, by the alert's `pendingId`. */
  slots: Readonly<Record<string, number>>;
  readOnly: boolean;
  /** Why the alerts are read-only, when the console knows it: `sign_in`
   * when the caller is no signed-in person (only a person acknowledges),
   * and `no_permission` after the gateway said the person may no longer
   * decide. A reason the gateway gave on a decide holds until a later read
   * of the list succeeds. */
  readOnlyReason?: "sign_in" | "no_permission";
  updatedAtMs?: number;
  error?: string;
}
/** One card: an open alert, or one this console acknowledged. */
export interface AlertEntry {
  alert: Alert;
  decision?: AlertDecisionState;
  /** Set once this console acknowledged the alert. */
  closed?: true;
  /** The card's place on this page (see the snapshot's `slots`). */
  slot?: number;
}
export interface AlertResource {
  getSnapshot(): AlertSnapshot;
  subscribe(listener: () => void): () => void;
  refresh(): Promise<void>;
  acknowledge(pendingId: string): Promise<void>;
  dispose(): void;
}

const POLL_MS = 15_000;
const STALE_MS = 2 * POLL_MS;
/** How many acknowledged alerts the snapshot keeps. */
const CLOSED_LIMIT = 20;
/** How many lines of cards that left the snapshot keeps, and for how long. */
const NOTICE_LIMIT = 5;
const NOTICE_KEEP_MS = 60_000;
/** The most this console reads of one alert's text: the gateway's own
 * limit (1024 bytes), in characters, which never cuts what fits the
 * gateway's bytes. What a server sends beyond it is shown cut, and the card
 * says so. */
export const ALERT_READ_LIMITS = { text: 1024 } as const;
/** The `kind` of the decide's answer for an alert. */
export const ALERT_RESULT_KIND = "alert";
const text = (value: unknown) => typeof value === "string" && value.trim() ? value : undefined;
const millis = (value: unknown) => typeof value === "number" && Number.isFinite(value) && value >= 0 && value <= 8_640_000_000_000_000 ? value : undefined;
const record = (value: unknown) => value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : undefined;
/** A table by an id a server supplies (an alert's `pending_id`). It has no
 * prototype: an id such as `__proto__` or `constructor` is an entry like
 * any other, and an id without an entry reads as undefined. */
function table<T>(entries: Iterable<readonly [string, T]> = []): Record<string, T> {
  const rows: Record<string, T> = Object.create(null);
  for (const [id, value] of entries) rows[id] = value;
  return rows;
}
/** The entry a table has for the id itself, never one it inherits: a
 * snapshot a host or a test built may be a plain object. */
const own = <T>(rows: Readonly<Record<string, T>>, id: string): T | undefined => (
  Object.prototype.hasOwnProperty.call(rows, id) ? rows[id] : undefined
);

/** A tolerant reader: unknown fields are ignored, and an alert this console
 * cannot present (no id, raising agent, digest or readable text) is
 * dropped. A text of only invisible characters is empty. It reads at most
 * `ALERT_READ_LIMITS` and says when it cut. Never throws. */
export function normalizeAlert(value: unknown): Alert | null {
  const raw = record(value);
  const pendingId = text(raw?.pending_id), identity = text(record(raw?.origin)?.identity), subjectDigest = text(raw?.subject_digest);
  const mobId = text(record(raw?.origin)?.mob_id);
  const read = readableText(raw?.text, ALERT_READ_LIMITS.text);
  if (!raw || !pendingId || !identity || !subjectDigest || !read) return null;
  const createdAtMs = millis(raw.created_at_ms), deadlineAtMs = millis(raw.deadline_at_ms);
  return {
    pendingId, origin: { identity, ...(mobId ? { mobId } : {}) }, text: read.text,
    ...(createdAtMs !== undefined ? { createdAtMs } : {}), ...(deadlineAtMs !== undefined ? { deadlineAtMs } : {}),
    subjectDigest,
    ...(read.cut ? { shortened: true as const } : {}),
  };
}

/** Whether this console shows the alert whole. An acknowledgement sends
 * back the digest of the whole alert and says a person read it, so only an
 * alert shown whole takes one from here. */
export function alertShownWhole(alert: Alert): boolean {
  return !alert.shortened;
}

/** The `meta/gating/decide` request that acknowledges the alert. It names
 * no approver: the gateway decides as the signed-in person. */
export function alertAcknowledgeParams(alert: Alert): AlertAcknowledgeParams {
  return { pending_id: alert.pendingId, decision: "approve", presented_digest: alert.subjectDigest };
}

/** The gateway's refusals of an acknowledgement, in words for the person:
 * what happened, that nothing was sent, and what to do. They name nothing
 * of the alert. `not_sent` has four causes, and in one of them (the login
 * had ended) the request left the browser and was refused at the gateway's
 * door: its words claim only what holds for all four. */
export const ALERT_REFUSAL_WORDS: Readonly<Record<AlertRefusalKind, string>> = {
  not_open: "This alert was already acknowledged or closed, so nothing was sent. Nothing more is needed from you.",
  expired: "This alert timed out before the gateway took your acknowledgement, so nothing was sent. If it still matters, tell the agent in its chat.",
  subject_changed: "This alert changed after you opened it, so nothing was sent. Read it again, then acknowledge it.",
  not_eligible: "You are not one of the people who can acknowledge this alert, so nothing was sent. Ask an administrator if you should be.",
  not_taken: "The gateway did not take this acknowledgement, so nothing was sent. Try again; if it happens again, tell an administrator.",
  // An acknowledgement holds nothing a person fills in: a field the
  // gateway names in one is not theirs to correct.
  field_invalid: "The gateway did not accept this acknowledgement, so nothing was sent. Try again; if it happens again, tell an administrator.",
  not_accepted: "The gateway did not accept this acknowledgement, so nothing was sent. Try again; if it happens again, tell an administrator.",
  approver_unauthenticated: "Only a signed-in person can acknowledge an alert, so nothing was sent. Sign in as yourself, then acknowledge it again.",
  access_denied: "You no longer have permission to acknowledge alerts here, so nothing was sent. Ask an administrator for the permission to decide, then acknowledge it again.",
  caller_changed: "This browser is now signed in as someone else, so nothing was sent or changed. Acknowledge it again as the person signed in now.",
  caller_not_current: "Your sign-in ended before the acknowledgement was sent, so nothing was changed. Sign in again, then acknowledge it again.",
  not_sent: "This acknowledgement was not accepted. Nothing was changed. Sign in again if you are asked to, then acknowledge it again.",
};

/** A refusal the gateway states (nothing was decided), or null when the
 * outcome is uncertain. The decide refuses an alert as it refuses a
 * question set, so the kinds are read by the same rule; the words are the
 * alert's own. */
export function alertRefusal(error: unknown): AlertRefusal | null {
  const refusal = questionSetRefusal(error);
  if (!refusal) return null;
  return { kind: refusal.kind, words: ALERT_REFUSAL_WORDS[refusal.kind], ...(refusal.detail ? { detail: refusal.detail } : {}) };
}

type RpcFailure = { httpStatus?: unknown; rpcError?: { code?: unknown; data?: unknown }; responseRpcError?: { code?: unknown; data?: unknown } };
function rpcFailure(error: unknown): { code?: unknown; kind: string } {
  const failure = error as RpcFailure | null;
  const rpc = failure?.rpcError ?? failure?.responseRpcError;
  const data = record(rpc?.data);
  const kind = typeof data?.kind === "string" ? data.kind : typeof data?.error === "string" ? data.error : "";
  return { code: rpc?.code, kind };
}
const isDenied = (error: unknown) => {
  const { code, kind } = rpcFailure(error);
  return (error as RpcFailure | null)?.httpStatus === 403 || code === -32030 || kind === "access_denied";
};
function unavailableCapability(error: unknown): { method: string } | null {
  const failure = error as { kind?: unknown; method?: unknown; availableMethods?: unknown } | null;
  return failure?.kind === "console-capability-unavailable" && typeof failure.method === "string"
    && Array.isArray(failure.availableMethods) && failure.availableMethods.every((method) => typeof method === "string")
    ? { method: failure.method } : null;
}
/** A gateway older than alerts: its capabilities do not list the read, or
 * it answers method-not-found. */
const isUnsupported = (error: unknown) => unavailableCapability(error)?.method === CONSOLE_RPC_METHODS.gatingAlerts
  || rpcFailure(error).code === -32601;
const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);

function browserEnvironment(): ApprovalResourceEnvironment {
  return {
    now: Date.now,
    visible: () => typeof document === "undefined" || document.visibilityState !== "hidden",
    setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
    clearTimeout: (timer) => globalThis.clearTimeout(timer as ReturnType<typeof setTimeout>),
    onVisibilityChange(callback) {
      if (typeof document === "undefined") return () => {};
      document.addEventListener("visibilitychange", callback);
      return () => document.removeEventListener("visibilitychange", callback);
    },
  };
}

/** The cards of a snapshot: the open alerts as listed, then the ones this
 * console acknowledged, newest first. With `identity`, only the alerts that
 * agent raised. */
export function alertEntries(snapshot: AlertSnapshot, identity?: string): AlertEntry[] {
  const mine = (alert: Alert) => identity === undefined || alert.origin.identity === identity;
  const slot = (alert: Alert) => {
    const place = own(snapshot.slots, alert.pendingId);
    return place === undefined ? {} : { slot: place };
  };
  return [
    ...snapshot.alerts.filter(mine).map((alert) => ({ alert, decision: own(snapshot.decisions, alert.pendingId), ...slot(alert) })),
    ...snapshot.closed.filter((entry) => mine(entry.alert)).map((entry) => ({ alert: entry.alert, decision: own(snapshot.decisions, entry.alert.pendingId), closed: true as const, ...slot(entry.alert) })),
  ];
}

/** How many open alerts a count may hold: those of a list that was read,
 * by the rule of the question sets (`countedQuestionSets`), so the numbers
 * of "Needs you", the Approvals badge and the inbox's Pending tab agree. A
 * host that does not know the state of the read counts what it was given. */
export function countedAlerts(status: AlertSnapshot["status"] | undefined, open: number): number {
  return status === undefined || status === "ready" ? open : 0;
}

/** One active scoped owner feeds the inbox. It polls like the question
 * sets' resource: every 15 s while the page is visible, and on becoming
 * visible. */
export function createAlertResource(input: {
  scopeKey: string;
  load(signal: AbortSignal): Promise<unknown>;
  /** Sends one `meta/gating/decide` request. */
  decide(params: AlertAcknowledgeParams, signal: AbortSignal): Promise<unknown>;
  readOnly?: boolean;
  /** Why `readOnly` holds, for the cards' words (see the snapshot's field). */
  readOnlyReason?: "sign_in";
  environment?: ApprovalResourceEnvironment;
}): AlertResource {
  const env = input.environment || browserEnvironment();
  let snapshot: AlertSnapshot = {
    scopeKey: input.scopeKey, status: "loading", alerts: [], closed: [], decisions: table(), notices: [], slots: table(), readOnly: input.readOnly === true,
    ...(input.readOnly === true && input.readOnlyReason ? { readOnlyReason: input.readOnlyReason } : {}),
  };
  const listeners = new Set<() => void>();
  const lifetime = new AbortController();
  let disposed = false;
  let denied = false;
  let timer: unknown;
  let activeRead: Promise<void> | undefined;
  let invalidated = false;
  let decisionGeneration = 0;
  /** The acknowledgements on their way. No read is applied meanwhile: each
   * is followed by a read of its own. */
  let deciding = 0;
  const decisionJobs = new Map<string, Promise<void>>();
  // The place of each card on this page: counted here, never read from an alert.
  const places = new Map<string, number>();
  let lastPlace = 0;
  /** The gateway's capabilities stopped listing the decide. */
  let undecidable = false;
  /** What the gateway said of the person on a decide: every card is
   * read-only, through the decide's own read (`reads`) and until the
   * successful read after it. */
  let hold: { reason: "sign_in" | "no_permission"; reads: number } | undefined;
  /** What an acknowledgement left to be shown once it is over and none is
   * on its way, by the alert's id: what the card says if the alert is still
   * listed. A refusal that waits for a read: the gateway answers an id that
   * is not pending the same way as a request it does not accept, and only
   * the list says which it was; and a refusal that does not say the alert
   * stands as it was shown leaves it to the list to say what the alert is
   * now. And an acknowledgement whose answer was lost: whether to send
   * again is for the list that is read after it to say. */
  const unsettled = new Map<string, AlertDecisionState>();
  const access = (): Pick<AlertSnapshot, "readOnly" | "readOnlyReason"> => {
    if (input.readOnly === true) return { readOnly: true, readOnlyReason: input.readOnlyReason };
    if (undecidable) return { readOnly: true, readOnlyReason: undefined };
    return hold ? { readOnly: true, readOnlyReason: hold.reason } : { readOnly: false, readOnlyReason: undefined };
  };
  const publish = (patch: Partial<AlertSnapshot>) => {
    if (disposed) return;
    snapshot = { ...snapshot, ...patch };
    for (const listener of listeners) listener();
  };
  const stale = () => {
    if (snapshot.status === "ready" && snapshot.updatedAtMs !== undefined && env.now() - snapshot.updatedAtMs >= STALE_MS) publish({ status: "stale" });
  };
  /** Ends the resource for this scope: nothing is listed and nothing more is read. */
  const end = (status: "forbidden" | "unsupported", error?: unknown) => {
    denied = true;
    places.clear();
    unsettled.clear();
    hold = undefined;
    publish({ alerts: [], closed: [], decisions: table(), notices: [], slots: table(), status, readOnly: true, readOnlyReason: undefined, error: error === undefined ? undefined : errorText(error) });
    lifetime.abort();
  };
  /** The decisions and the places of the listed and the closed alerts, and
   * of no other: what an alert had here goes with it. */
  const keptFor = (alerts: readonly Alert[], closed: readonly ClosedAlert[], decisions: AlertSnapshot["decisions"]) => {
    const kept = new Set([...alerts.map((alert) => alert.pendingId), ...closed.map((entry) => entry.alert.pendingId)]);
    for (const id of Array.from(places.keys())) if (!kept.has(id)) places.delete(id);
    return {
      decisions: table(Object.entries(decisions).filter(([id]) => kept.has(id))),
      slots: table(places),
    };
  };
  const schedule = () => {
    if (timer !== undefined) env.clearTimeout(timer);
    timer = undefined;
    if (disposed || denied || !env.visible()) return;
    timer = env.setTimeout(() => {
      timer = undefined;
      stale();
      // A slow read owns the sole slot. Poll ticks do not enqueue more reads.
      if (!activeRead) void refresh(false);
      schedule();
    }, POLL_MS);
  };
  const refresh = (explicit: boolean): Promise<void> => {
    if (disposed || denied) return Promise.resolve();
    if (activeRead) {
      if (explicit) invalidated = true;
      return activeRead;
    }
    const generation = decisionGeneration;
    activeRead = (async () => {
      try {
        const value = await Promise.resolve().then(() => input.load(lifetime.signal));
        if (disposed || denied) return;
        if (generation !== decisionGeneration) { invalidated = true; return; }
        // An acknowledgement is on its way: its answer says what became of
        // its alert, and the read that follows it lists the rest.
        if (deciding > 0) return;
        const raw = Array.isArray(value) ? value : record(value)?.alerts;
        if (!Array.isArray(raw)) throw new Error("Alert response is unavailable");
        const alerts: Alert[] = [];
        const ids = new Set<string>();
        // An alert this console cannot present is left out; the others stay.
        for (const row of raw) {
          const alert = normalizeAlert(row);
          if (alert && !ids.has(alert.pendingId)) { ids.add(alert.pendingId); alerts.push(alert); }
        }
        const now = env.now();
        // An alert the gateway no longer lists leaves, whatever this clock
        // says about its deadline, and nothing of it is kept: its card's
        // place gets one line. Only an alert this console acknowledged, with
        // the gateway's own result, stays as a closed card.
        const left = snapshot.alerts.filter((old) => !ids.has(old.pendingId));
        const lines: AlertNotice[] = [];
        for (const old of left) {
          const slot = places.get(old.pendingId);
          places.delete(old.pendingId);
          if (slot === undefined) continue;
          // After a send this console could not confirm, the line says so:
          // also when the alert leaves in the very read after that send,
          // while the card still reads as sending and "Not confirmed" waits.
          const last = unsettled.get(old.pendingId) ?? own(snapshot.decisions, old.pendingId);
          lines.push({ slot, kind: last?.phase === "failed" ? "sent_unconfirmed" : "gone", atMs: now });
        }
        for (const alert of alerts) if (!places.has(alert.pendingId)) places.set(alert.pendingId, ++lastPlace);
        const closed = snapshot.closed.filter((old) => !ids.has(old.alert.pendingId));
        // What an acknowledgement left to be shown, a refusal or "Not
        // confirmed": no longer listed, the alert went with the others
        // above; still listed, the card says so. An acknowledgement that is
        // still registered shows it when it ends, in the step in which it
        // gives up its registration: shown here, the card would offer a
        // button whose press is handed to that acknowledgement and sends
        // nothing, for as long as it waits for a read that a refresh asked
        // for meanwhile.
        let decisions = snapshot.decisions;
        for (const [id, waiting] of Array.from(unsettled)) {
          if (ids.has(id) && decisionJobs.has(id)) continue;
          if (ids.has(id)) decisions = { ...decisions, [id]: waiting };
          unsettled.delete(id);
        }
        // What the gateway said of the person holds through the decide's own
        // read; the successful read after it lets the cards offer the button
        // again.
        if (hold) { if (hold.reads > 0) hold.reads -= 1; else hold = undefined; }
        publish({
          alerts, closed, ...keptFor(alerts, closed, decisions), ...access(),
          notices: [...lines, ...snapshot.notices.filter((line) => now - line.atMs < NOTICE_KEEP_MS)].slice(0, NOTICE_LIMIT),
          status: "ready", updatedAtMs: now, error: undefined,
        });
      } catch (error) {
        if (disposed || denied) return;
        if (isUnsupported(error)) end("unsupported");
        else if (isDenied(error)) end("forbidden", error);
        else if (generation === decisionGeneration) {
          publish({ status: snapshot.updatedAtMs === undefined ? "unavailable" : "stale", error: errorText(error) });
        }
      } finally {
        activeRead = undefined;
        // A read an acknowledgement overtook is read again before the caller goes on.
        if (invalidated && !disposed && !denied) { invalidated = false; await refresh(false); }
      }
    })();
    return activeRead;
  };
  const setDecision = (id: string, value: AlertDecisionState) => {
    // Only the listed and the closed alerts keep a decision.
    const kept = new Set([...snapshot.alerts.map((alert) => alert.pendingId), ...snapshot.closed.map((entry) => entry.alert.pendingId)]);
    publish({ decisions: table(Object.entries({ ...snapshot.decisions, [id]: value }).filter(([key]) => kept.has(key))) });
  };
  /** Takes an alert the gateway said is no longer open off the screen, with
   * everything of it, and leaves that refusal as its card's one line. */
  const remove = (pendingId: string, kind: AlertNoticeKind) => {
    const slot = places.get(pendingId);
    const open = snapshot.alerts.filter((candidate) => candidate.pendingId !== pendingId);
    if (open.length === snapshot.alerts.length) return;
    publish({
      alerts: open, ...keptFor(open, snapshot.closed, snapshot.decisions),
      notices: slot === undefined ? snapshot.notices : [{ slot, kind, atMs: env.now() }, ...snapshot.notices].slice(0, NOTICE_LIMIT),
    });
  };
  const acknowledge = (pendingId: string): Promise<void> => {
    if (disposed) return Promise.resolve();
    const existing = decisionJobs.get(pendingId);
    if (existing) return existing;
    const alert = snapshot.alerts.find((candidate) => candidate.pendingId === pendingId);
    // An acknowledgement attests the whole alert by its digest and says a
    // person read it: none is sent for an alert this console shows cut.
    if (snapshot.readOnly || denied || snapshot.status !== "ready" || !alert || unsettled.has(pendingId) || !alertShownWhole(alert)) {
      return Promise.resolve();
    }
    const previous = own(snapshot.decisions, pendingId);
    ++decisionGeneration;
    ++deciding;
    setDecision(pendingId, { phase: "submitting" });
    const job = (async () => {
      try {
        const result = record(await Promise.resolve().then(() => input.decide(alertAcknowledgeParams(alert), lifetime.signal)));
        if (disposed || denied) return;
        if (!result || result.pending_id !== pendingId || result.kind !== ALERT_RESULT_KIND || result.outcome !== "acknowledged") {
          throw new Error("The outcome is unconfirmed; refreshing the alerts");
        }
        const decidedAtMs = millis(result.decided_at_ms);
        // The response is authoritative for this alert: it is no longer open.
        const open = snapshot.alerts.filter((candidate) => candidate.pendingId !== pendingId);
        const closed = [
          { alert, closedAtMs: env.now() },
          ...snapshot.closed.filter((old) => old.alert.pendingId !== pendingId),
        ].slice(0, CLOSED_LIMIT);
        publish({
          alerts: open, closed,
          ...keptFor(open, closed, { ...snapshot.decisions, [pendingId]: { phase: "acknowledged", ...(decidedAtMs !== undefined ? { decidedAtMs } : {}) } }),
        });
      } catch (error) {
        if (disposed || denied) return;
        const capability = unavailableCapability(error);
        const refusal = alertRefusal(error);
        if (capability?.method === CONSOLE_RPC_METHODS.gatingDecide) {
          undecidable = true;
          publish(access());
          // A refused retry says nothing about an earlier dispatched attempt.
          setDecision(pendingId, previous?.phase === "failed" ? previous : {
            phase: "unavailable", error: "Acknowledging is unavailable with current access",
          });
        } else if (!refusal) {
          // The answer was lost, or it does not confirm the outcome: the
          // acknowledgement may have arrived. Whether to send again is for
          // the list that is read after it to say, so "Not confirmed" waits
          // for that read as a refusal does. Shown at once, its card would
          // offer a button that sends nothing until this one is over.
          unsettled.set(pendingId, { phase: "failed", error: errorText(error) });
        } else if (refusal.kind === "not_open" || refusal.kind === "expired") {
          // The gateway says the alert is no longer open: its card goes. An
          // acknowledgement after the deadline is refused `not_open` too, and
          // the refusal does not say how the alert ended. The alert's own
          // deadline does: past it, by this page's clock, the line is the one
          // of an alert that timed out; before it, or for an alert that names
          // none, someone else acknowledged it or it was withdrawn.
          const timedOut = refusal.kind === "not_open" && alert.deadlineAtMs !== undefined && env.now() >= alert.deadlineAtMs;
          remove(pendingId, timedOut ? "expired" : refusal.kind);
        } else if (refusal.kind === "not_sent" && previous?.phase === "failed") {
          // A retry that never reached the gateway's decide says nothing
          // about the earlier acknowledgement, which may have arrived. The
          // card goes back to "Not confirmed" once this retry is over.
          unsettled.set(pendingId, previous);
        } else if (refusal.kind === "access_denied" || refusal.kind === "approver_unauthenticated") {
          // What the gateway said of the person holds for every card: each
          // would be refused in turn. It is shown at once.
          if (refusal.kind === "access_denied") hold = { reason: "no_permission", reads: 1 };
          else if (refusal.kind === "approver_unauthenticated") hold = { reason: "sign_in", reads: 1 };
          if (hold) publish(access());
          setDecision(pendingId, { phase: "refused", refusal, error: refusal.words });
        } else {
          // Every other refusal waits for the read that follows it. A
          // request the gateway did not accept does not say whether its
          // alert is still there. A field the gateway named is not a
          // person's to correct: an acknowledgement holds nothing a person
          // fills in. An alert that changed, a person who is not one of
          // those who can acknowledge it, a caller the gateway did not take
          // and a request that was not sent do not say that the alert stands
          // as it was shown. The alert reads as sending until that read has
          // ended and is never shown as refused before: until then this
          // acknowledgement is not over, and its card would offer one that
          // sends nothing.
          unsettled.set(pendingId, { phase: "refused", refusal, error: refusal.words });
        }
      } finally {
        ++decisionGeneration;
        --deciding;
        if (!disposed && !denied) await refresh(true);
        // This acknowledgement is over. It gives up its registration before
        // anything of it is shown, so that the card never shows a refusal or
        // "Not confirmed" while a press would still be handed to this
        // acknowledgement. (An alert has one acknowledgement at a time: the
        // registration is its own.)
        decisionJobs.delete(pendingId);
        // The reads that followed the acknowledgement said whether the alert
        // is still listed, and what waited for them is shown now. When the
        // read failed, the last list stands. While another acknowledgement
        // is on its way no read is applied and nothing is shown, so what
        // this one left stays behind without an acknowledgement of its own.
        // The last one to end shows it with its own: everything that waits,
        // except what an acknowledgement that is not over yet will show
        // itself. Without this, one that ended first would read as sending,
        // with nothing on its way, whenever the read after the last one
        // fails.
        if (deciding === 0 && !disposed && !denied) {
          for (const [id, waiting] of Array.from(unsettled)) {
            if (decisionJobs.has(id)) continue;
            unsettled.delete(id);
            setDecision(id, waiting);
          }
        }
      }
    })();
    decisionJobs.set(pendingId, job);
    return job;
  };
  const unsubscribeVisibility = env.onVisibilityChange(() => {
    if (env.visible()) { stale(); void refresh(true); }
    schedule();
  });
  const resource: AlertResource = {
    getSnapshot: () => snapshot,
    subscribe(listener) { if (disposed) return () => {}; listeners.add(listener); return () => { listeners.delete(listener); }; },
    refresh: () => refresh(true),
    acknowledge,
    dispose() {
      if (disposed) return;
      disposed = true;
      lifetime.abort();
      if (timer !== undefined) env.clearTimeout(timer);
      unsubscribeVisibility();
      listeners.clear();
      places.clear();
      unsettled.clear();
      // Preserve a stable detached empty snapshot for references retained by a
      // view while React swaps to the next authority-scoped resource.
      snapshot = { scopeKey: input.scopeKey, status: "unavailable", alerts: [], closed: [], decisions: table(), notices: [], slots: table(), readOnly: true };
    },
  };
  schedule();
  void refresh(false);
  return resource;
}
