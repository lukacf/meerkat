// Durable decisions on the Approvals panel, read only. `meta/decisions/list`
// answers each decision the signed-in caller may see: whole (`decisions`)
// when the caller holds its approver id, or may read every decision, and as
// a status only (`statuses`) when the caller requested it and its kind keeps
// what it holds from the requester. A card shows the rendering of a whole
// decision; a status card never holds any of its content. The console
// decides none of them: a decision is decided where it was presented.

import { humanizeEnum } from "../../../packages/console-components/src/panel-kit";

export interface DecisionPresentationView {
  channelRef: string;
  messageRef: string;
  atMs: number;
}

export interface DecisionCardView {
  decisionId: string;
  kind: string;
  /** The wire phase: open, approved, rejected, expired, withdrawn, executed
   *  or execution_refused (a phase this console does not know shows as it
   *  is). */
  phase: string;
  deadlineAtMs?: number;
  decidedAtMs?: number;
  endedAtMs?: number;
  approverId?: string;
  approverName?: string;
  requester?: string;
  requesterName?: string;
  /** The decision's rendering, when it was read. */
  rendering?: string;
  /** The gateway's digest of the held rendering, only on whole decisions. */
  subjectDigest?: string;
  /** Only a whole decision can have a reader. */
  readRendering?: () => Promise<string | undefined>;
  presentations?: readonly DecisionPresentationView[];
  /** The caller may read the decision's status, not what it holds. */
  statusOnly: boolean;
  /** For the card of a question set or of an alert that stands in for the
   *  card a person answers or acknowledges: why that card is not here.
   *  `not_listed`: the list of question sets (of alerts) was read and does
   *  not hold it. `not_read`: that list is not read here at all. */
  unanswerable?: QuestionSetUnanswerable;
}

/** Why a question set or an alert has no card a person acts on. */
export type QuestionSetUnanswerable = "not_listed" | "not_read";

type RawRecord = Record<string, unknown>;

function recordOf(value: unknown): RawRecord | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as RawRecord : null;
}

function textOf(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value : undefined;
}

function msOf(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : undefined;
}

/** The words an approver id reads as: its last segment, humanized
 *  (`team:owners` reads "Owners"). */
export function approverName(approverId: string): string {
  const segment = approverId.slice(approverId.lastIndexOf(":") + 1).trim();
  return humanizeEnum(segment || approverId);
}

/** The id a principal key (`principal:["human","domain","carol"]`) names,
 *  or the key itself when it is not one. */
export function principalName(key: string): string {
  if (!key.startsWith("principal:")) return key;
  try {
    const parts: unknown = JSON.parse(key.slice("principal:".length));
    if (Array.isArray(parts)) {
      const id = parts[parts.length - 1];
      if (typeof id === "string" && id.trim()) return id;
    }
  } catch {
    // A key this console cannot read shows as it is.
  }
  return key;
}

function presentationsOf(value: unknown): DecisionPresentationView[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry) => {
    const record = recordOf(entry);
    const channelRef = textOf(record?.channel_ref);
    const messageRef = textOf(record?.message_ref);
    const atMs = msOf(record?.at_ms);
    return channelRef && messageRef && atMs !== undefined ? [{ channelRef, messageRef, atMs }] : [];
  });
}

type Renderings = ReadonlyMap<string, string> | ((decisionId: string) => Promise<string | undefined>);

/** Two views of the same card share the read, including while it is in
 * flight. A fresh list starts with fresh readers. An unavailable answer
 * may be retried, and is never confused with an empty rendering. */
function decisionReader(read: (id: string) => Promise<string | undefined>, id: string) {
  let answer: Promise<string | undefined> | undefined;
  return () => answer ??= read(id).catch(() => undefined).then(value => {
    if (value === undefined) answer = undefined;
    return value;
  });
}

function wholeCard(decision: RawRecord, renderings: Renderings): DecisionCardView | null {
  const decisionId = textOf(decision.decision_id);
  const kind = textOf(decision.kind);
  const phase = textOf(decision.phase);
  if (!decisionId || !kind || !phase) return null;
  const approverId = textOf(decision.approver_id);
  const requester = textOf(decision.requester);
  return {
    decisionId,
    kind,
    phase,
    deadlineAtMs: msOf(decision.deadline_at_ms),
    decidedAtMs: msOf(decision.decided_at_ms),
    endedAtMs: msOf(decision.ended_at_ms),
    approverId,
    approverName: approverId ? approverName(approverId) : undefined,
    requester,
    requesterName: requester ? principalName(requester) : undefined,
    subjectDigest: textOf(decision.subject_digest),
    ...(typeof renderings === "function"
      ? { readRendering: decisionReader(renderings, decisionId) }
      : { rendering: renderings.get(decisionId) }),
    presentations: presentationsOf(decision.presentations),
    statusOnly: false,
  };
}

function statusCard(status: RawRecord): DecisionCardView | null {
  const decisionId = textOf(status.decision_id);
  const kind = textOf(status.kind);
  const phase = textOf(status.phase);
  if (!decisionId || !kind || !phase) return null;
  return {
    decisionId,
    kind,
    phase,
    deadlineAtMs: msOf(status.deadline_at_ms),
    decidedAtMs: msOf(status.decided_at_ms),
    endedAtMs: msOf(status.ended_at_ms),
    statusOnly: true,
  };
}

/** Soonest deadline first; the decision id breaks ties. */
function byDeadline(left: DecisionCardView, right: DecisionCardView): number {
  return (left.deadlineAtMs ?? Number.MAX_SAFE_INTEGER) - (right.deadlineAtMs ?? Number.MAX_SAFE_INTEGER)
    || left.decisionId.localeCompare(right.decisionId);
}

/** The cards of one `meta/decisions/list` page, soonest deadline first;
 *  `renderings` supplies the text of whole decisions, immediately or on demand. */
export function decisionCardsOf(page: unknown, renderings: Renderings): DecisionCardView[] {
  const record = recordOf(page);
  if (!record) return [];
  const whole = Array.isArray(record.decisions)
    ? record.decisions.flatMap((entry) => {
      const decision = recordOf(entry);
      const card = decision ? wholeCard(decision, renderings) : null;
      return card ? [card] : [];
    })
    : [];
  const statuses = Array.isArray(record.statuses)
    ? record.statuses.flatMap((entry) => {
      const status = recordOf(entry);
      const card = status ? statusCard(status) : null;
      return card ? [card] : [];
    })
    : [];
  return [...whole, ...statuses].sort(byDeadline);
}

/** The decision kind of a question set an agent asked (`ask_user`). */
export const QUESTION_SET_DECISION_KIND = "ask_user.questions";

/** What the decision cards read of the agents' question list: its status,
 *  the open sets it holds and the sets this console answered or dismissed. */
export interface QuestionListView {
  status?: string;
  sets: readonly { pendingId: string }[];
  closed: readonly { set: { pendingId: string } }[];
}

/** The decision cards the Pending tab lists beside the agents' question
 *  sets. A question set is a durable decision too, so the decisions' read
 *  lists it; a set the question list holds is the question list's to show,
 *  as the card a person answers (or as the card of a set this console
 *  closed), and its decision card is left out: nobody gets one set twice.
 *  A set the question list was read without (one the question read does not
 *  list) keeps its decision card, the one place that then shows it. Before
 *  the first read of the question list (`loading`) nothing is known of the
 *  sets yet, and every decision card of a question set waits for that read.
 *  Where the question sets are not read (no list, or one that failed, was
 *  refused or is not offered), the decision card is the one place that
 *  shows a set. */
export function decisionCardsBesideQuestions(
  cards: readonly DecisionCardView[],
  questions: QuestionListView | undefined,
): readonly DecisionCardView[] {
  const status = questions?.status;
  // A question set's card that stays says why nobody can answer it there.
  const standingIn = (why: QuestionSetUnanswerable) => (card: DecisionCardView): DecisionCardView =>
    (card.kind === QUESTION_SET_DECISION_KIND && card.unanswerable !== why ? { ...card, unanswerable: why } : card);
  if (!questions || (status !== "loading" && status !== "ready" && status !== "stale")) return cards.map(standingIn("not_read"));
  if (status === "loading") return cards.filter((card) => card.kind !== QUESTION_SET_DECISION_KIND);
  const held = new Set([
    ...questions.sets.map((set) => set.pendingId),
    ...questions.closed.map((closed) => closed.set.pendingId),
  ]);
  return cards
    .filter((card) => card.kind !== QUESTION_SET_DECISION_KIND || !held.has(card.decisionId))
    .map(standingIn("not_listed"));
}

/** The decision kind of an alert an agent raised (`alert_user`). */
export const ALERT_DECISION_KIND = "alert_user.alert";

/** What the decision cards read of the agents' alert list: its status, the
 *  open alerts it holds and the alerts this console acknowledged. */
export interface AlertListView {
  status?: string;
  alerts: readonly { pendingId: string }[];
  closed: readonly { alert: { pendingId: string } }[];
}

/** The decision cards the Pending tab lists beside the agents' alerts, by
 *  the rule of the question sets (`decisionCardsBesideQuestions`): an alert
 *  is a durable decision too, so the decisions' read lists it; an alert the
 *  alert list holds is the alert list's to show, as the card a person
 *  acknowledges (or as the card of an alert this console acknowledged), and
 *  its decision card is left out: nobody gets one alert twice. An alert the
 *  alert list was read without keeps its decision card, the one place that
 *  then shows it. Before the first read of the alert list (`loading`) every
 *  decision card of an alert waits for that read. Where the alerts are not
 *  read (no list, or one that failed, was refused or is not offered), the
 *  decision card is the one place that shows an alert. */
export function decisionCardsBesideAlerts(
  cards: readonly DecisionCardView[],
  alerts: AlertListView | undefined,
): readonly DecisionCardView[] {
  const status = alerts?.status;
  // An alert's card that stays says why nobody can acknowledge it there.
  const standingIn = (why: QuestionSetUnanswerable) => (card: DecisionCardView): DecisionCardView =>
    (card.kind === ALERT_DECISION_KIND && card.unanswerable !== why ? { ...card, unanswerable: why } : card);
  if (!alerts || (status !== "loading" && status !== "ready" && status !== "stale")) return cards.map(standingIn("not_read"));
  if (status === "loading") return cards.filter((card) => card.kind !== ALERT_DECISION_KIND);
  const held = new Set([
    ...alerts.alerts.map((alert) => alert.pendingId),
    ...alerts.closed.map((closed) => closed.alert.pendingId),
  ]);
  return cards
    .filter((card) => card.kind !== ALERT_DECISION_KIND || !held.has(card.decisionId))
    .map(standingIn("not_listed"));
}

/** What the card of an alert says in place of the Acknowledge button: why
 *  the button is not here, and where the alert is acknowledged. */
export function alertStandInHint(why: QuestionSetUnanswerable): string {
  return why === "not_listed"
    ? "This card has no Acknowledge button: the list of alerts agents raised does not hold this alert. It is acknowledged here, once the list holds it."
    : "This card has no Acknowledge button: the alerts agents raised could not be read here. This alert is acknowledged here, once they can be read.";
}

/** What the card of a question set says in place of an answer form: why the
 *  form is not here, and where the set is answered. `askedBy` is the name of
 *  the agent that asked, where the decision says it. The conversation draws
 *  its card from the same list as the Approvals view, so the one condition
 *  stands for both places.
 *
 *  Two cases the words do not fit exactly. In the instant before the read of
 *  the question list has started (the console does not know its caller yet)
 *  the card says "could not be read" of a read that was not tried yet; the
 *  first read replaces it. And a set this console can never list (one whose
 *  body it cannot read) is never held by the list, so "once the list holds
 *  it" does not come for it on this console. */
export function questionSetStandInHint(why: QuestionSetUnanswerable, askedBy: string | undefined): string {
  const where = askedBy?.trim() ? `${askedBy.trim()}'s conversation` : "the asking agent's conversation";
  return why === "not_listed"
    ? `This card has no answer form: the list of questions agents asked does not hold this set. It is answered in ${where} or here, once the list holds it.`
    : `This card has no answer form: the questions agents asked could not be read here. This set is answered in ${where} or here, once they can be read.`;
}

/** The params of one `meta/decisions/list` page of open decisions: at most
 *  `limit` rows, after the cursor `after` when the panel follows one. */
export function decisionPageParams(limit: number, after?: string): Record<string, unknown> {
  return after === undefined ? { phase: "open", limit } : { phase: "open", limit, after };
}

/** The cursor of one `meta/decisions/list` page: the decision id to read the
 *  next page after, present only while more may follow. */
export function decisionPageCursor(page: unknown): string | undefined {
  return textOf(recordOf(page)?.next_after);
}

/** `current` and the cards of a further page, one card per decision (the
 *  later read wins), soonest deadline first. */
export function mergeDecisionCards(
  current: readonly DecisionCardView[],
  more: readonly DecisionCardView[],
): DecisionCardView[] {
  const byId = new Map<string, DecisionCardView>();
  for (const card of [...current, ...more]) byId.set(card.decisionId, card);
  return [...byId.values()].sort(byDeadline);
}

/** A routine activity read with the same principal and runtime has
 * confirmed the caller still sees this decision whole. Only its text can
 * be reused, and only when the server confirms the same rendering digest.
 * Take every other field, including presentations, from the new list. */
export function keepDecisionRenderings(previous: readonly DecisionCardView[], fresh: DecisionCardView[]) {
  const prior = new Map(previous.map(card => [card.decisionId, card]));
  return fresh.map(card => {
    const old = prior.get(card.decisionId);
    if (!old?.readRendering || !card.readRendering || old.statusOnly || card.statusOnly
      || !card.subjectDigest || old.subjectDigest !== card.subjectDigest
      || old.kind !== card.kind || old.phase !== card.phase
      || old.requester !== card.requester || old.approverId !== card.approverId) return card;
    return { ...card, readRendering: old.readRendering };
  });
}

type DecisionPage = { cards: DecisionCardView[]; nextAfter?: string };

/** A background refresh must re-authorize the cards a person has already
 * loaded. Keep the same depth, even past the gateway's 500-row cap, and
 * never append unseen pages or retain rows a new answer left out. Limit
 * the number of reads too, in case the gateway repeats a cursor or serves
 * unexpectedly short pages. */
export async function refreshDecisionWindow(
  loaded: number,
  pageSize: number,
  read: (after: string | undefined, limit: number) => Promise<DecisionPage>,
): Promise<DecisionPage> {
  const maxRows = 500;
  const depth = Math.max(loaded, pageSize);
  let page = await read(undefined, Math.min(depth, maxRows));
  const seen = new Set<string>();
  const cards = [...page.cards];
  for (let offset = maxRows; offset < depth && page.nextAfter && !seen.has(page.nextAfter); offset += maxRows) {
    seen.add(page.nextAfter);
    page = await read(page.nextAfter, Math.min(depth - offset, maxRows));
    cards.push(...page.cards);
  }
  return { cards: seen.size ? mergeDecisionCards([], cards) : cards, nextAfter: page.nextAfter };
}

/** The rendering of one `meta/decisions/rendering` answer, as the decision
 *  holds it. For an open question set the gateway ends the text with a
 *  closing note for a page that cannot answer the set, and names what it
 *  added in `rendering_suffix`. This console says in its own words where a
 *  set is answered (`questionSetStandInHint`), so it cuts exactly that
 *  added text; an answer that names none is taken whole. */
export function renderingOf(answer: unknown): string | undefined {
  const record = recordOf(answer);
  const rendering = record?.rendering;
  if (typeof rendering !== "string") return undefined;
  const added = record?.rendering_suffix;
  return typeof added === "string" && added !== "" && rendering.endsWith(added)
    ? rendering.slice(0, rendering.length - added.length)
    : rendering;
}

/** A phase in words: "Open", "Execution refused". */
export function phaseWords(phase: string): string {
  return humanizeEnum(phase);
}

const IDENTITY_CHANGE_KIND_WORDS: Readonly<Record<string, string>> = {
  "identity.create": "New long-term agent",
  "identity.update": "Change of a long-term agent",
  "identity.archive": "Archive of a long-term agent",
  "identity.unarchive": "Unarchive of a long-term agent",
  "identity.remove": "Removal of a long-term agent",
  "identity.adopt": "Release of an agent from configuration",
};

/** Whether a decision is held for a change of a long-term agent. */
export function isIdentityChangeDecision(kind: string): boolean {
  return kind.startsWith("identity.");
}

/** A decision's kind in words; a kind this console has no words for reads
 *  as its token in words. */
export function decisionKindWords(kind: string): string {
  return IDENTITY_CHANGE_KIND_WORDS[kind] ?? humanizeEnum(kind);
}

/**
 * The withdrawal of this page's own requests from their decision cards.
 * `decisionIds` are the decisions the gateway answered this page's own
 * changes with: the cards the console knows to be the requester's own, from
 * that answer and nothing else. `withdraw` withdraws the request such a
 * decision is held for and answers null, or what the console says when the
 * withdrawal is refused: its own sentence, and for the card's Details the
 * gateway's own where it gave one.
 */
export interface OwnDecisionWithdrawal {
  decisionIds: ReadonlySet<string>;
  withdraw: (decisionId: string) => Promise<WithdrawalRefused | null>;
}

export interface WithdrawalRefused {
  sentence: string;
  detail?: string;
}
