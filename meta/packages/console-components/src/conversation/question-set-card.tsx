import * as React from "react";
import { usePendingPages } from "./pending-pages";
import {
  FREE_TEXT_MAX_BYTES,
  QUESTION_SET_REFUSAL_WORDS,
  questionSetAnswersOffered,
  questionSetAnswersSendable,
  questionSetEntries,
  questionSetRefusedAnswer,
  questionSetShownWhole,
  sameQuestionAnswer,
  utf8ByteLength,
} from "../../../console-core/src/pending-questions";
import type {
  ClosedQuestionSetOutcome,
  Question,
  QuestionAnswer,
  QuestionSet,
  QuestionSetAnswers,
  QuestionSetDecisionState,
  QuestionSetNoticeKind,
  QuestionSetSnapshot,
  QuestionSetEntry,
} from "../../../console-core/src/pending-questions";
import {
  AgentAvatar,
  Button,
  Chip,
  KeyValueList,
  KitGlyph,
  Notice,
  agentDisplayName,
  agentOpenable,
  cx,
  formatAbsoluteTime,
  formatDuration,
  useAgentDirectory,
  useConsoleNavigation,
} from "../panel-kit";
import type { Tone } from "../panel-kit";
import { DeadlineChip, useApprovalClock } from "./approval-card";
import { RowDetails } from "./presentation-policy";

export interface QuestionSetCardProps {
  set: QuestionSet;
  resourceStatus: QuestionSetSnapshot["status"];
  /** Whether the list is not ready because its last read failed (the
   *  snapshot holds that read's error), not only because it has not been
   *  read for a while. */
  readFailed?: boolean;
  decision?: QuestionSetDecisionState;
  /** Set once this console answered or dismissed the set. */
  closed?: ClosedQuestionSetOutcome;
  /** The card's place on this page, for what the card remembers of itself
   *  (whether its Technical details are open). */
  slot?: number;
  readOnly?: boolean;
  /** Why the card is read-only, when known: `sign_in` names what lets the
   *  caller answer (only a signed-in person answers). */
  readOnlyReason?: QuestionSetSnapshot["readOnlyReason"];
  onAnswer(pendingId: string, answers: QuestionSetAnswers): void | Promise<void>;
  onDismiss(pendingId: string): void | Promise<void>;
  /** Told as the card leaves the screen while the focus is inside it, with
   *  the card's place: the list moves the focus to the line it shows for
   *  the cards that left. */
  onLeaveFocused?(slot: number): void;
}

/** The question sets a host shows and how it answers them: one snapshot
 * feeds the inbox and every conversation. */
export interface QuestionSetsView {
  snapshot: QuestionSetSnapshot;
  onAnswer(pendingId: string, answers: QuestionSetAnswers): void | Promise<void>;
  onDismiss(pendingId: string): void | Promise<void>;
  /** Reads the question sets again: offered when the first read failed. */
  onRefresh?(): void | Promise<void>;
}

const QuestionSetsContext = React.createContext<QuestionSetsView | undefined>(undefined);
/** Provides the question sets to the conversations below it. */
export const QuestionSetsProvider = QuestionSetsContext.Provider;
export function useQuestionSetsView(): QuestionSetsView | undefined {
  return React.useContext(QuestionSetsContext);
}

type QuestionSetCardState = "pending" | "submitting" | "stale" | "failed" | "answered" | "dismissed" | "refused" | "read_only";

const STATE_WORDS: Record<Exclude<QuestionSetCardState, "read_only">, { text: string; tone: Tone }> = {
  pending: { text: "Answer needed", tone: "warn" },
  submitting: { text: "Sending", tone: "info" },
  stale: { text: "May be out of date", tone: "warn" },
  failed: { text: "Not confirmed", tone: "crit" },
  answered: { text: "Answered", tone: "ok" },
  dismissed: { text: "Dismissed", tone: "neutral" },
  // The gateway refused the reply and the set is still listed. One label
  // for every refusal: each sentence under it says the reply was not
  // accepted or not taken, and not every one of them can say that nothing
  // left the browser.
  refused: { text: "Not accepted", tone: "crit" },
};

/** What the card says under who asked: what to do, where the answers go,
 * what happens next and by when. The asking agent is named. `deadlineAtMs`
 * is the gateway's deadline while it is still ahead on this clock: past it
 * the card says nothing of a timeout, which is the gateway's to declare.
 * `readFailed` says whether the list's last read failed. `blocked` is why
 * this caller cannot reply on this card (null when they can): a sentence
 * promises an answer or a resend only to a caller who can send one. */
function stateSentence(
  state: Exclude<QuestionSetCardState, "refused" | "read_only">, agent: string, action: "answer" | "dismiss" | undefined,
  deadlineAtMs: number | undefined, readFailed: boolean, blocked: string | null,
): string {
  switch (state) {
    case "pending":
      return `Pick one choice per question, then send. Your answers go to ${agent}, which continues with them; a question you leave out reaches it as unanswered.`
        + (deadlineAtMs !== undefined ? ` If nobody answers by ${formatAbsoluteTime(deadlineAtMs)}, ${agent} is told that the questions timed out.` : "");
    case "submitting":
      return action === "dismiss" ? `Telling ${agent} that no answer is coming.` : `Sending your answers to ${agent}.`;
    case "stale":
      // Out of date for one of two reasons, and the card says which: a read
      // failed, or no list was applied for a while (a reply is on its way,
      // or the tab just came back).
      return readFailed
        ? `The Console could not read the questions again just now, so this card may be out of date. It keeps trying${blocked === null ? "; you can answer once it has read them" : ""}.`
        : `The Console has not read the questions for a while, so this card may be out of date. It is reading them again${blocked === null ? "; you can answer once it has" : ""}.`;
    case "failed": {
      // In the words of what was sent, with a resend only where one can be sent.
      const what = action === "dismiss" ? "The Console could not confirm that the dismissal arrived." : "The Console could not confirm that your answer arrived.";
      if (blocked !== null) return `${what} ${blocked}`;
      return `${what} If this question is still listed after the next refresh, ${action === "dismiss" ? "dismiss it again" : "send your answer again"}.`;
    }
    case "answered":
      return `Your answers were sent to ${agent}, which continues with them.`;
    case "dismissed":
      return `Dismissed: no answer is coming, and ${agent} was told so.`;
  }
}

/** Why nobody can answer on this card now, and what to do about it: the
 * chip and the sentence, by the snapshot's read-only reason. */
const READ_ONLY_WORDS = {
  sign_in: { chip: "Sign in to answer", sentence: "Sign in as yourself to answer. Only a signed-in person can answer an agent's questions." },
  no_permission: { chip: "No permission", sentence: "You no longer have permission to answer questions here. Ask an administrator for the permission to decide." },
  read_only: { chip: "Read only", sentence: "You can read these questions but not answer them: your access to this Console is read-only." },
} as const;

/** The one line a card that left the screen leaves where it was. It names
 * nothing of the set, and says no more than the list does: the set is no
 * longer listed to this caller (it may still wait for someone else). */
const NOTICE_WORDS: Record<QuestionSetNoticeKind, string> = {
  gone: "This question is no longer listed here.",
  sent_unconfirmed: "This question is no longer listed here. The Console could not confirm whether your reply arrived.",
  not_open: QUESTION_SET_REFUSAL_WORDS.not_open,
  expired: QUESTION_SET_REFUSAL_WORDS.expired,
};

/** Show the byte counter from here on: near the limit, not before. */
const FREE_TEXT_COUNTER_FROM = 200;
const SOMETHING_ELSE = "Write my own reply";
/** How long after Send or Dismiss the card still takes the focus for its
 * sentence: the state follows the press at once, so anything later is not
 * that press. */
const ACTED_FOCUS_MS = 5_000;

/** One question: its prompt as the group's legend, one native radio per
 * choice (arrow keys and Tab work as in any radio group), the recommended
 * choice marked and never preselected, and, where the agent allowed it, a
 * last choice that reveals a text field. `refused` is what the gateway said
 * of this question's answer in the reply it did not take, while the answer
 * is still the one that was sent: it is shown under the prompt and
 * describes the group. Every word is a React text node. */
function QuestionGroup({ setId, question, answer, disabled, refused, onChange }: {
  setId: string;
  question: Question;
  answer: QuestionAnswer | undefined;
  disabled: boolean;
  refused?: string;
  onChange(answer: QuestionAnswer | undefined): void;
}) {
  const name = React.useId();
  const counterId = React.useId();
  const refusedId = React.useId();
  const group = React.useRef<HTMLFieldSetElement>(null);
  const freeText = answer?.kind === "free_text" ? answer.text : null;
  const bytes = freeText === null ? 0 : utf8ByteLength(freeText.trim());
  const tooLong = bytes > FREE_TEXT_MAX_BYTES;
  const counted = bytes >= FREE_TEXT_COUNTER_FROM;
  const more = question.omittedChoices ?? 0;
  const described = [refused ? refusedId : "", counted ? counterId : ""].filter(Boolean).join(" ");
  return (
    <fieldset
      ref={group}
      className="cc-question"
      disabled={disabled}
      aria-describedby={refused ? refusedId : undefined}
      data-refused={refused ? "true" : undefined}
      data-testid={`question:${setId}:${question.id}`}
    >
      <legend className="cc-question__prompt">{question.prompt}</legend>
      {refused ? (
        <p id={refusedId} className="cc-question__refused" data-testid={`question-refused:${setId}:${question.id}`}>{refused}</p>
      ) : null}
      <div className="cc-question__choices">
        {question.choices.map((choice) => (
          <label key={choice.id} className="cc-question__choice">
            <input
              type="radio"
              name={name}
              value={choice.id}
              disabled={disabled}
              checked={answer?.kind === "choice" && answer.choiceId === choice.id}
              onChange={() => onChange({ kind: "choice", choiceId: choice.id })}
            />
            <span className="cc-question__label">{choice.label}</span>
            {question.recommended === choice.id ? (
              <Chip tone="info" className="cc-question__recommended">Recommended</Chip>
            ) : null}
          </label>
        ))}
        {question.allowFreeText ? (
          <label className="cc-question__choice">
            <input
              type="radio"
              name={name}
              value=""
              disabled={disabled}
              checked={freeText !== null}
              onChange={() => onChange({ kind: "free_text", text: "" })}
            />
            <span className="cc-question__label">{SOMETHING_ELSE}</span>
          </label>
        ) : null}
      </div>
      {freeText !== null ? (
        <div className="cc-question__free">
          <textarea
            className="cc-input cc-question__free-text"
            rows={2}
            value={freeText}
            disabled={disabled}
            aria-label={`Your answer to: ${question.prompt}`}
            aria-describedby={described || undefined}
            aria-invalid={tooLong || Boolean(refused) || undefined}
            onChange={(event) => onChange({ kind: "free_text", text: event.target.value })}
          />
          {counted ? (
            <span
              id={counterId}
              className="cc-question__count"
              data-tone={tooLong ? "crit" : undefined}
              data-testid={`question-free-count:${setId}:${question.id}`}
            >
              {`${tooLong ? "Too long: " : ""}${bytes} of ${FREE_TEXT_MAX_BYTES} bytes`}
            </span>
          ) : null}
        </div>
      ) : null}
      {more > 0 ? (
        <p className="cc-question__more">{`${more} more ${more === 1 ? "choice is" : "choices are"} not shown.`}</p>
      ) : null}
      {answer && !disabled ? (
        <button
          type="button"
          className="cc-question__clear"
          aria-label={`Clear the answer to: ${question.prompt}`}
          onClick={() => {
            onChange(undefined);
            // Clear goes with the answer: focus moves to the question's
            // first choice instead of being lost.
            group.current?.querySelector<HTMLInputElement>("input[type='radio']")?.focus();
          }}
        >
          Clear
        </button>
      ) : null}
    </fieldset>
  );
}

/** What was sent, read-only: each prompt with the chosen label, the
 * person's own words, or "Not answered". */
function AnswerSummary({ set, answers, testId }: { set: QuestionSet; answers: QuestionSetAnswers; testId?: string }) {
  return (
    <dl className="cc-question-set__summary" data-testid={testId ?? `question-set-summary:${set.pendingId}`}>
      {set.questions.map((question) => {
        const answer = Object.prototype.hasOwnProperty.call(answers, question.id) ? answers[question.id] : undefined;
        const words = !answer ? "Not answered"
          : answer.kind === "free_text" ? answer.text.trim()
            : question.choices.find((choice) => choice.id === answer.choiceId)?.label ?? "Not answered";
        return (
          <React.Fragment key={question.id}>
            <dt className="cc-question-set__asked">{question.prompt}</dt>
            <dd className={cx("cc-question-set__sent", !answer && "is-empty")}>{words}</dd>
          </React.Fragment>
        );
      })}
    </dl>
  );
}

/** The answer a table of answers has for the question itself, never one it
 * inherits: a snapshot a host built may be a plain object. */
function ownAnswer(answers: QuestionSetAnswers, questionId: string): QuestionAnswer | undefined {
  return Object.prototype.hasOwnProperty.call(answers, questionId) ? answers[questionId] : undefined;
}

/** The set's deadline, which is the gateway's. Before it on this clock, a
 * countdown; past it, only the time: this clock ends no set, and a set
 * stays answerable while the gateway lists it. */
function AnswerByChip({ deadlineAtMs, now, testId }: { deadlineAtMs: number; now: number; testId: string }) {
  if (now < deadlineAtMs) return <DeadlineChip deadlineAtMs={deadlineAtMs} now={now} testId={testId} />;
  return (
    <span className="cc-countdown cc-countdown--chip cc-approval__deadline" data-tone="neutral" data-testid={testId}>
      <KitGlyph name="clock" className="cc-countdown__glyph" />
      <time dateTime={new Date(deadlineAtMs).toISOString()}>{`Answer by ${formatAbsoluteTime(deadlineAtMs)}`}</time>
    </span>
  );
}

// A draft belongs only to its card in this mounted list. Never persist
// the reply or carry it to a reused ID, changed prompt or different pane.
const Drafts = React.createContext<Map<string, QuestionSetAnswers> | null>(null);
const draftKey = (set: QuestionSet, slot?: number) =>
  JSON.stringify([set.pendingId, set.origin.identity, set.subjectDigest, slot]);

/** Own these in the pane so inspecting Audit and returning to Pending
 * does not throw away a half-written answer. A chat owns a separate map. */
export function useQuestionSetDrafts(snapshot?: QuestionSetSnapshot) {
  const scopeKey = snapshot?.scopeKey;
  const drafts = React.useMemo(() => ({
    scopeKey, values: new Map<string, QuestionSetAnswers>(),
  }), [scopeKey]);
  React.useLayoutEffect(() => {
    if (!snapshot || !drafts.values.size) return;
    const open = new Set(snapshot.sets.map(set => draftKey(set, snapshot.slots[set.pendingId])));
    for (const key of drafts.values.keys()) if (!open.has(key)) drafts.values.delete(key);
  }, [drafts, snapshot?.sets, snapshot?.slots]);
  return drafts;
}

/** One set of questions an agent asked a person, in the approval card's
 * family. The same set and decision owner can feed an inbox and several
 * panes; each card keeps its own draft until it is sent. */
export function QuestionSetCard({ set, resourceStatus, readFailed = false, decision, closed, slot, readOnly = false, readOnlyReason, onAnswer, onDismiss, onLeaveFocused }: QuestionSetCardProps) {
  const directory = useAgentDirectory();
  const navigation = useConsoleNavigation();
  const now = useApprovalClock([set.deadlineAtMs]);
  const drafts = React.useContext(Drafts);
  const key = draftKey(set, slot);
  const [draft, setDraft] = React.useState<QuestionSetAnswers>(() => drafts?.get(key) ?? {});
  React.useLayoutEffect(() => {
    if (!drafts) return;
    if (closed || !Object.keys(draft).length) drafts.delete(key);
    else drafts.set(key, draft);
  }, [drafts, key, draft, closed]);
  const identity = set.origin.identity;
  const agentName = agentDisplayName(identity, directory) || "an agent";
  const refusal = decision?.phase === "refused" ? decision.refusal : undefined;
  // A set the reader cut is read-only for everyone: a reply would send back
  // the digest of the whole set, which the card did not show.
  const partial = !questionSetShownWhole(set);
  // The state is the gateway's and this console's own decisions: never the
  // browser clock. A list that could not be read again comes before what an
  // earlier reply said of the set.
  const state: QuestionSetCardState = closed === "answered" || decision?.phase === "answered" ? "answered"
    : closed === "dismissed" || decision?.phase === "dismissed" ? "dismissed"
      : decision?.phase === "submitting" ? "submitting"
        : decision?.phase === "failed" ? "failed"
          : resourceStatus !== "ready" ? "stale"
            : refusal ? "refused"
              : readOnly || partial ? "read_only"
                : "pending";
  const locked = partial
    ? { chip: READ_ONLY_WORDS.read_only.chip, sentence: `This set of questions is larger than the Console shows, so it cannot be answered here. Reply to ${agentName} in its chat instead.` }
    : READ_ONLY_WORDS[readOnlyReason ?? "read_only"];
  const words = state === "read_only" ? { text: locked.chip, tone: "locked" as Tone } : STATE_WORDS[state];
  const sentence = state === "refused" ? refusal?.words ?? "" : state === "read_only" ? locked.sentence
    : stateSentence(
      state, agentName, decision?.action, set.deadlineAtMs !== undefined && now < set.deadlineAtMs ? set.deadlineAtMs : undefined,
      readFailed, partial || readOnly ? locked.sentence : null,
    );
  const open = !closed && state !== "answered" && state !== "dismissed";
  // A person changes the draft while the set waits, after an uncertain send,
  // and after a refusal the set outlives (they may correct and send again),
  // unless the cards are read-only or the set is not shown whole. And only
  // on a list that was read: nothing is sent on a list that is out of date,
  // so a card that says "Not confirmed" on such a list (the read after the
  // lost answer failed too) offers no button that would do nothing.
  const editable = open && !readOnly && !partial && resourceStatus === "ready" && (state === "pending" || state === "failed" || state === "refused");
  // What the set offers now: a set that changed may have dropped a question
  // or a choice the draft still holds.
  const answers = questionSetAnswersOffered(set, draft);
  const sendable = editable && questionSetAnswersSendable(set, answers);
  // The question whose answer the gateway named in the reply it refused,
  // marked while this card's answer to it is still the one that was sent:
  // a person who changes the answer has corrected it, and the mark goes.
  const named = state === "refused" ? questionSetRefusedAnswer(set, refusal) : null;
  const marked = named && decision?.answers
    && sameQuestionAnswer(ownAnswer(answers, named.questionId), ownAnswer(decision.answers, named.questionId)) ? named : null;
  const title = set.title || `Questions from ${agentName}`;
  const waiting = open && set.createdAtMs !== undefined ? formatDuration(Math.max(0, now - set.createdAtMs)) : "";
  const openChat = navigation?.openAgent && agentOpenable(identity, directory) ? () => navigation.openAgent?.(identity, "chat") : null;
  const change = (questionId: string, answer: QuestionAnswer | undefined) => setDraft((current) => {
    const { [questionId]: _previous, ...rest } = current;
    return answer ? { ...rest, [questionId]: answer } : rest;
  });
  // Send and Dismiss disable themselves once pressed. Focus then goes to the
  // sentence that says what is happening, on the card that was acted on.
  const sentenceRef = React.useRef<HTMLElement | null>(null);
  const actedAtMs = React.useRef<number | null>(null);
  React.useEffect(() => {
    const acted = actedAtMs.current;
    actedAtMs.current = null;
    if (state === "submitting" && acted !== null && Date.now() - acted < ACTED_FOCUS_MS) sentenceRef.current?.focus();
  }, [state]);
  // A card that leaves the screen while the focus is inside it tells its
  // list, which moves the focus to the line it shows for the cards that
  // left. (The
  // cleanup of a layout effect runs before the card's nodes are removed.)
  const cardRef = React.useRef<HTMLElement | null>(null);
  // When the gateway refuses the reply this card sent and names one
  // question's answer, the focus goes to that answer: the written reply,
  // or the choice that was picked. Only on the card the reply was sent
  // from, and once.
  const sentHere = React.useRef(false);
  const markedQuestion = marked?.questionId;
  React.useEffect(() => {
    if (state === "submitting") return;
    const sent = sentHere.current;
    sentHere.current = false;
    if (state !== "refused" || !sent || markedQuestion === undefined) return;
    const group = cardRef.current?.querySelector<HTMLElement>("[data-refused='true']");
    (group?.querySelector<HTMLElement>("textarea") ?? group?.querySelector<HTMLElement>("input:checked") ?? group?.querySelector<HTMLElement>("input"))?.focus();
  }, [state, markedQuestion]);
  const leave = React.useRef({ slot, onLeaveFocused });
  leave.current = { slot, onLeaveFocused };
  React.useLayoutEffect(() => () => {
    const card = cardRef.current;
    const { slot: place, onLeaveFocused: tell } = leave.current;
    if (card && place !== undefined && tell && typeof document !== "undefined" && card.contains(document.activeElement)) tell(place);
  }, []);
  const omitted = set.omittedQuestions ?? 0;
  const more = [
    omitted > 0 ? `${omitted} more ${omitted === 1 ? "question is" : "questions are"} not shown.` : "",
    set.shortened ? "Some text is too long and is shown shortened." : "",
  ].filter(Boolean).join(" ");
  return (
    <article ref={cardRef} data-inbox-card={set.pendingId} className="cc-approval cc-question-set" data-state={state} data-testid={`question-set:${set.pendingId}`}>
      <header className="cc-approval__header">
        <div className="cc-approval__heading">
          <strong className="cc-approval__title">{title}</strong>
          <span className="cc-approval__status" role="status">
            <Chip tone={words.tone} mark variant={state === "pending" ? "quiet" : undefined}>{words.text}</Chip>
          </span>
        </div>
        {open && set.deadlineAtMs !== undefined ? (
          <AnswerByChip deadlineAtMs={set.deadlineAtMs} now={now} testId={`question-set-deadline:${set.pendingId}`} />
        ) : null}
      </header>
      <p className="cc-approval__asked" data-testid={`question-set-asked:${set.pendingId}`}>
        <span className="cc-approval__asker">
          <AgentAvatar name={agentName} size={22} />
          <span>Asked by <span className="cc-approval__actor">{agentName}</span></span>
        </span>
        {openChat ? (
          <span className="cc-approval__origin">
            <button type="button" className="cc-approval__origin-link" onClick={openChat} aria-label={`Open ${agentName}'s chat`}>
              Open the chat
            </button>
          </span>
        ) : null}
        {waiting ? <span className="cc-approval__waiting">{`Waiting ${waiting}`}</span> : null}
      </p>
      {state === "pending" ? (
        <p ref={sentenceRef as React.Ref<HTMLParagraphElement>} tabIndex={-1} className="cc-question-set__hint cc-question-set__sentence" data-testid={`question-set-sentence:${set.pendingId}`}>{sentence}</p>
      ) : (
        <Notice
          tone={state === "failed" || state === "refused" ? "crit" : state === "stale" ? "warn" : state === "answered" ? "ok" : state === "read_only" ? "locked" : "neutral"}
          role={state === "failed" || state === "refused" ? "alert" : undefined}
        >
          <span ref={sentenceRef as React.Ref<HTMLSpanElement>} tabIndex={-1} className="cc-question-set__sentence" data-testid={`question-set-sentence:${set.pendingId}`}>{sentence}</span>
          {state === "refused" && refusal?.detail ? (
            <details className="cc-question-set__refusal" data-testid={`question-set-refusal:${set.pendingId}`}>
              <summary>Details</summary>
              <span className="cc-question-set__gateway">{refusal.detail}</span>
            </details>
          ) : null}
        </Notice>
      )}
      {state === "answered" ? (
        decision?.answers ? <AnswerSummary set={set} answers={decision.answers} /> : null
      ) : state === "dismissed" ? null : (
        <div className="cc-question-set__questions">
          {set.questions.map((question) => (
            <QuestionGroup
              key={question.id}
              setId={set.pendingId}
              question={question}
              answer={answers[question.id]}
              disabled={!editable}
              refused={marked?.questionId === question.id ? marked.words : undefined}
              onChange={(answer) => change(question.id, answer)}
            />
          ))}
          {more ? <p className="cc-question__more" data-testid={`question-set-more:${set.pendingId}`}>{more}</p> : null}
        </div>
      )}
      <footer className="cc-approval__footer">
        {open ? (
          <div className="cc-approval__actions">
            <Button
              variant="primary"
              disabled={!sendable}
              data-testid={`question-set-send:${set.pendingId}`}
              onClick={() => { actedAtMs.current = Date.now(); sentHere.current = true; void onAnswer(set.pendingId, answers); }}
            >
              Send answers
            </Button>
            <Button
              disabled={!editable}
              data-testid={`question-set-dismiss:${set.pendingId}`}
              onClick={() => { actedAtMs.current = Date.now(); void onDismiss(set.pendingId); }}
            >
              Dismiss
            </Button>
          </div>
        ) : null}
        <RowDetails part={`question-set-details:${slot ?? "card"}`} className="cc-approval__details cc-tech" data-testid={`question-set-details:${set.pendingId}`}>
          <summary className="cc-tech__summary">Technical details</summary>
          <div className="cc-tech__body">
            <KeyValueList
              items={[
                { key: "request", label: "Request", value: <code>{set.pendingId}</code> },
                { key: "agent", label: "Asking agent", value: <code>{identity}</code> },
                { key: "digest", label: "Presented digest", value: <code>{set.subjectDigest}</code> },
                set.deadlineAtMs !== undefined ? { key: "deadline", label: "Deadline", value: formatAbsoluteTime(set.deadlineAtMs) } : null,
                ...set.questions.map((question, index) => ({
                  key: `question:${question.id}`,
                  label: `Question ${index + 1}`,
                  value: <code>{`${question.id}: ${question.choices.map((choice) => choice.id).join(", ")}`}</code>,
                })),
              ]}
            />
          </div>
        </RowDetails>
      </footer>
    </article>
  );
}

const setOf = (entry: QuestionSetEntry) => entry.set;
const describeQuestionSet = (set: QuestionSet) => [
  set.title, ...set.questions.flatMap(question => [question.prompt, ...question.choices.map(choice => choice.label)]),
].join(" ");

/** The cards of a snapshot, for the inbox (every agent) or one agent's
 * conversation. A gateway without question sets, a denied read and a read
 * that has not answered yet show nothing. A card whose set the gateway no
 * longer lists is gone, and where this list showed it one neutral line
 * stays for a while: the newest, when several cards left. */
export function QuestionSetList(props: QuestionSetListProps): React.JSX.Element | null {
  // A different viewer or agent starts with a fresh list, including
  // its visited cards, search and any unsubmitted input.
  const scope = JSON.stringify([props.view?.snapshot.scopeKey, props.identity]);
  return <ScopedQuestionSetList key={scope} {...props} />;
}

type QuestionSetListProps = {
  /** Owned by the inbox while its Pending tab is unmounted. */
  inboxDrafts?: ReturnType<typeof useQuestionSetDrafts>;
  view?: QuestionSetsView;
  /** Only the sets this agent asked. */
  identity?: string;
  /** Only the sets that still need the person: none this console answered
   *  or dismissed. A conversation shows those as receipts instead
   *  ({@link ConversationQuestionReceipts}). */
  open?: boolean;
  /** The host's own read-only mode, on top of the snapshot's. */
  readOnly?: boolean;
  className?: string;
  testId?: string;
  /** Told whether this list shows anything (a card, its own line, the
   *  failed first read), whenever that changes: a host lays out what is
   *  beside the list by what the list shows, not by what the snapshot holds. */
  onContent?(shows: boolean): void;
};

function ScopedQuestionSetList({ view, inboxDrafts, identity, open = false, readOnly = false, className, testId, onContent }: QuestionSetListProps): React.JSX.Element | null {
  const snapshot = view?.snapshot;
  const entries = React.useMemo(() => snapshot
    ? questionSetEntries(snapshot, identity).filter(entry => !open || entry.closed === undefined)
    : [], [snapshot, identity, open]);
  const page = usePendingPages(entries, snapshot?.notices, setOf, describeQuestionSet, {
    size: 4, label: "question sets", testId: "question-set-search",
  });
  const shared = identity === undefined && inboxDrafts?.scopeKey === snapshot?.scopeKey ? inboxDrafts : undefined;
  const local = useQuestionSetDrafts(shared ? undefined : snapshot);
  const drafts = shared ?? local;
  const notice = view?.snapshot.notices.find((line) => page.shown.current.has(line.slot));
  // The first read failed: nothing was ever listed. The inbox's list says so
  // once, with a way to try again; a conversation does not repeat it.
  const unread = view !== undefined && identity === undefined && view.snapshot.status === "unavailable" && view.snapshot.error !== undefined;
  const shows = entries.length > 0 || notice !== undefined || unread;
  const told = React.useRef<boolean | null>(null);
  const tell = React.useRef(onContent);
  tell.current = onContent;
  React.useEffect(() => {
    if (told.current !== shows) { told.current = shows; onContent?.(shows); }
  });
  // A list that is no longer on screen shows nothing.
  React.useEffect(() => () => { if (told.current) { told.current = null; tell.current?.(false); } }, []);
  // A card that held the focus left: the focus goes to the line this list
  // shows. That is the card's own line, or, when several cards left in one
  // read, the one line shown for them. With no line it goes to the list
  // itself, where the host gave it an element; never to the page. A card
  // that left because its set was answered here has a line of its own in
  // the conversation (its receipt), which takes the focus before this
  // runs: the list then leaves it there.
  const lineRef = React.useRef<HTMLDivElement | null>(null);
  const listRef = page.section;
  const leftFocused = React.useRef(false);
  React.useEffect(() => {
    const left = leftFocused.current;
    leftFocused.current = false;
    const active = typeof document === "undefined" ? null : document.activeElement;
    if (left && (active === null || active === document.body)) (lineRef.current ?? listRef.current)?.focus();
  });
  if (!view || !snapshot || !shows) return null;
  const cards = page.visible.map((entry) => (
    <QuestionSetCard
      key={draftKey(entry.set, entry.slot)}
      set={entry.set}
      resourceStatus={snapshot.status}
      readFailed={snapshot.status !== "ready" && snapshot.error !== undefined}
      decision={entry.decision}
      closed={entry.closed}
      slot={entry.slot}
      readOnly={readOnly || snapshot.readOnly}
      readOnlyReason={readOnly ? undefined : snapshot.readOnlyReason}
      onAnswer={view.onAnswer}
      onDismiss={view.onDismiss}
      onLeaveFocused={() => { leftFocused.current = true; }}
    />
  ));
  const line = notice ? (
    <div key="notice" ref={lineRef} tabIndex={-1} className="cc-question-set__line" data-testid="question-set-line">
      <Notice tone="neutral" role="status" className="cc-question-set__notice" testId="question-set-notice">{NOTICE_WORDS[notice.kind]}</Notice>
    </div>
  ) : null;
  const failed = unread ? (
    <Notice
      key="unavailable" tone="warn" role="status" className="cc-question-set__notice" testId="question-set-unavailable"
      action={view.onRefresh ? <Button size="sm" onClick={() => { void view.onRefresh?.(); }}>Try again</Button> : undefined}
    >
      The questions agents asked could not be loaded. The Console keeps trying; you can also try now.
    </Notice>
  ) : null;
  return (
    <div {...page.container} tabIndex={-1} data-testid={testId} data-search-scope={identity ? "" : undefined} role="region" aria-label="Question sets"
      className={[(className || "cc-pending-pages"), page.filters && "record-pages"].filter(Boolean).join(" ")}>
      {failed}{line}
      {page.filters}
      {page.visible.length === 0 && entries.length > 0 ? (
        <p className="cc-question-set__hint">No question sets match this search.</p>
      ) : <Drafts.Provider value={drafts.values}>{cards}</Drafts.Provider>}
    </div>
  );
}

/** The question sets the conversation's agent asked that still need the
 * person, from the provider: placed with the conversation's approvals,
 * below its newest turn. A set this console answered or dismissed is not
 * among them: the conversation draws it as a receipt
 * ({@link ConversationQuestionReceipts}) where it was answered. */
export function ConversationQuestionSets({ identity }: {
  /** Canonical host-authorized target, never a label or actor ID. */
  identity?: string;
}): React.JSX.Element | null {
  const view = useQuestionSetsView();
  if (!view || !identity) return null;
  return <QuestionSetList view={view} identity={identity} open />;
}

/** Where a conversation draws the receipts of the sets this console
 * closed. */
export interface QuestionReceiptPlacement {
  /** For each turn, in the turns' order, the ids of the sets drawn after
   *  it, the earliest closed first. */
  byTurn: readonly (readonly string[])[];
  /** The sets of a conversation that has no turn. */
  unplaced: readonly string[];
}

const NO_RECEIPTS: readonly string[] = Object.freeze([]);

/**
 * A closed set belongs after the newest turn that had begun when it was
 * closed: later turns come below it. A set closed before every turn goes
 * after the first; with no turn at all it is `unplaced`. `turnStartsMs` is
 * each turn's start in the turns' order; a turn whose start is not known
 * counts as begun with the turn before it.
 *
 * The gateway's reply to the decide carries the time it decided
 * (`decidedAtMs`), on the clock the turns' starts are on: a set is placed
 * by it, and a turn that starts at that instant is the one the answers
 * start, so it comes below. A reply without that time is placed by this
 * page's own closing time (`closedAtMs`), which is another clock: where the
 * two disagree, such a receipt can stand one turn off.
 */
export function questionReceiptPlacement(
  closed: readonly { pendingId: string; closedAtMs: number; decidedAtMs?: number }[],
  turnStartsMs: readonly (number | null | undefined)[],
): QuestionReceiptPlacement {
  const ordered = [...closed].sort((a, b) => a.closedAtMs - b.closedAtMs);
  if (turnStartsMs.length === 0) return { byTurn: [], unplaced: ordered.map((entry) => entry.pendingId) };
  const starts: number[] = [];
  for (const start of turnStartsMs) {
    const known = typeof start === "number" && Number.isFinite(start);
    starts.push(known ? start : starts.length > 0 ? starts[starts.length - 1] : Number.NEGATIVE_INFINITY);
  }
  const byTurn: string[][] = turnStartsMs.map(() => []);
  for (const entry of ordered) {
    const decided = typeof entry.decidedAtMs === "number" && Number.isFinite(entry.decidedAtMs) ? entry.decidedAtMs : undefined;
    let index = 0;
    for (let turn = 0; turn < starts.length; turn += 1) {
      if (decided !== undefined ? starts[turn] < decided : starts[turn] <= entry.closedAtMs) index = turn;
    }
    byTurn[index].push(entry.pendingId);
  }
  return { byTurn, unplaced: NO_RECEIPTS };
}

/** The placement of the receipts of the conversation's agent, from the
 * provider. Each turn's list keeps its identity while its ids are the
 * same, so a turn that gained no receipt is not drawn again. */
export function useQuestionReceiptPlacement(
  identity: string | undefined,
  turnStartsMs: readonly (number | null | undefined)[],
): QuestionReceiptPlacement {
  const snapshot = useQuestionSetsView()?.snapshot;
  const closed = snapshot?.closed;
  const decisions = snapshot?.decisions;
  const previous = React.useRef<QuestionReceiptPlacement>({ byTurn: [], unplaced: NO_RECEIPTS });
  return React.useMemo(() => {
    const decidedAt = (pendingId: string) =>
      decisions && Object.prototype.hasOwnProperty.call(decisions, pendingId) ? decisions[pendingId]?.decidedAtMs : undefined;
    const mine = identity && closed
      ? closed.filter((entry) => entry.set.origin.identity === identity)
        .map((entry) => ({ pendingId: entry.set.pendingId, closedAtMs: entry.closedAtMs, decidedAtMs: decidedAt(entry.set.pendingId) }))
      : [];
    const placed = questionReceiptPlacement(mine, turnStartsMs);
    const same = (a: readonly string[] | undefined, b: readonly string[]) =>
      a !== undefined && a.length === b.length && a.every((id, index) => id === b[index]);
    const kept = (a: readonly string[] | undefined, b: readonly string[]) => (b.length === 0 ? NO_RECEIPTS : same(a, b) ? a! : b);
    const next: QuestionReceiptPlacement = {
      byTurn: placed.byTurn.map((ids, index) => kept(previous.current.byTurn[index], ids)),
      unplaced: kept(previous.current.unplaced, placed.unplaced),
    };
    previous.current = next;
    return next;
  }, [closed, decisions, identity, turnStartsMs]);
}

/** One set this console answered or dismissed, as its conversation keeps
 * it: one line, which opens to the questions with the answers given.
 * Nothing in it can be answered again, and it shows no id. */
function QuestionSetReceipt({ set, outcome, answers, closedAtMs }: {
  set: QuestionSet;
  outcome: ClosedQuestionSetOutcome;
  answers?: QuestionSetAnswers;
  closedAtMs: number;
}) {
  const directory = useAgentDirectory();
  const title = set.title || `Questions from ${agentDisplayName(set.origin.identity, directory) || "an agent"}`;
  const count = set.questions.length === 1 ? "1 question" : `${set.questions.length} questions`;
  // The card that held the focus left with the reply: the focus goes to
  // the line that stands for it, never to the page.
  const lineRef = React.useRef<HTMLElement | null>(null);
  React.useEffect(() => {
    const active = typeof document === "undefined" ? null : document.activeElement;
    if (Date.now() - closedAtMs < ACTED_FOCUS_MS && (active === null || active === document.body)) lineRef.current?.focus();
    // On arrival only: a receipt that is drawn again takes no focus.
  }, []);
  return (
    <details className="cc-question-set__receipt" data-outcome={outcome} data-testid={`question-set-receipt:${set.pendingId}`}>
      <summary ref={lineRef} className="cc-question-set__receipt-line" title={formatAbsoluteTime(closedAtMs)}>
        <span className="cc-question-set__receipt-state">{outcome === "answered" ? "Answered" : "Dismissed"}</span>
        <span className="cc-question-set__receipt-title">{title}</span>
        <span className="cc-question-set__receipt-count">{count}</span>
      </summary>
      <AnswerSummary set={set} answers={outcome === "answered" ? answers ?? {} : {}} testId={`question-set-receipt-summary:${set.pendingId}`} />
    </details>
  );
}

/** The receipts of the sets the conversation's agent asked and this
 * console answered or dismissed, for the ids the conversation places here
 * ({@link useQuestionReceiptPlacement}), in that order. */
export function ConversationQuestionReceipts({ identity, pendingIds }: {
  /** Canonical host-authorized target, never a label or actor ID. */
  identity?: string;
  pendingIds?: readonly string[];
}): React.JSX.Element | null {
  const view = useQuestionSetsView();
  if (!view || !identity || !pendingIds || pendingIds.length === 0) return null;
  const closed = new Map(view.snapshot.closed
    .filter((entry) => entry.set.origin.identity === identity)
    .map((entry) => [entry.set.pendingId, entry] as const));
  const receipts = pendingIds.flatMap((pendingId) => {
    const entry = closed.get(pendingId);
    if (!entry) return [];
    const decision = Object.prototype.hasOwnProperty.call(view.snapshot.decisions, pendingId) ? view.snapshot.decisions[pendingId] : undefined;
    return [<QuestionSetReceipt key={pendingId} set={entry.set} outcome={entry.outcome} answers={decision?.answers} closedAtMs={entry.closedAtMs} />];
  });
  return receipts.length > 0 ? <>{receipts}</> : null;
}
