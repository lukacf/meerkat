import React from "react";
import type { ConsoleAgent } from "../types";
import { AgentChangeReview, type ReviewedEdit } from "./AgentChangeReview";
import { InstructionFacts } from "./InstructionVerification";
import { AGENT_BUCKET_ORDER } from "../lib/agent-buckets";

import {
  EMPTY_NEW_AGENT_DRAFT,
  REACH_CHOICES,
  RUN_MODE_CHOICES,
  agentChangeConfirmWords,
  agentRefRequest,
  agentShownName,
  archivedAgentControls,
  consentWords,
  canonicalJson,
  createAgentsRequest,
  editDraftOf,
  labelNeedsDecisionWords,
  noPickableProfileWords,
  outcomeWords,
  planWords,
  plannedSchedulesWords,
  answeredRefusalOf,
  readRefusalSentence,
  refusalDetail,
  refusalFormField,
  refusalSentence,
  endedRequestWords,
  requestIdFor,
  requesterWords,
  runModeWords,
  schedulesOweRetry,
  updateAgentRequest,
  verdictWords,
  waitsForItsHost,
  type AgentEditDraft,
  type AgentIdentityControls,
  type AgentRecord,
  type AgentOutcome,
  type AgentSummary,
  type DirectoryVerdict,
  type IdentityChangeKind,
  type IdentityFormField,
  type IdentityRefusal,
  type NewAgentDraft,
  type RequestIdSlot,
  type SettingChoice,
} from "../lib/identity-changes";
import type { IdentityChangeResult, IdentityChangesApi, IdentityDirectory, IdentityPlanResult } from "../lib/use-identity-changes";
import { errorMessage } from "../lib/errors";
import {
  NEW_AGENT_TOOL_CHOICES_NOT_COMPARED,
  NEW_AGENT_TOOL_CHOICES_NOT_JUDGED,
  NEW_AGENT_TOOL_CHOICES_READING,
  TOOL_CHOICES_NOT_JUDGED,
  TOOL_CHOICES_ONLY_RESTATE,
  TOOL_CHOICES_SAVED_READING,
  hasStoredToolChoices,
  hasToolOverrides,
  toolChoicesAsSent,
  toolChoicesCarriedRefusalWords,
  toolChoicesDifferFromStored,
  toolChoicesKeptWords,
  toolChoicesCreatedWords,
  toolChoicesSavedWords,
  toolTitlesOf,
  toolsSentNotHeld,
  toolsCreateOf,
  toolsAccessRefused,
  toolsReadOutdatedBy,
  toolsRefusalTarget,
  toolsRefusalWords,
  toolsSaveOf,
  toolsSectionOfProfile,
  toolsSectionOfRecord,
  toolsSectionOnProfile,
  type ToolsCreate,
  type ToolOverrides,
  type ToolsAccessSaid,
  type ToolsSave,
  type ToolsSection,
} from "../lib/agent-tools";
import { AgentToolsField, type AgentToolsFieldHandle, type ToolsFieldError } from "./AgentToolsField";
import { principalName } from "./decision-cards";
import { useConfirmDialog } from "./LifecycleConfirm";
import {
  AgentName,
  Button,
  Countdown,
  KeyValueList,
  KitGlyph,
  LoadingState,
  Notice,
  StatusPill,
  TechnicalDetails,
  cx,
  formatAbsoluteTime,
  humanizeEnum,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";

/** What the console says of a refusal or a failure: its own sentence, and
 * for the Details disclosure the gateway's own, where it gave one. */
interface Said {
  sentence: string;
  detail?: string;
}

function saidOf(refusal: IdentityRefusal): Said {
  const detail = refusalDetail(refusal);
  return { sentence: refusalSentence(refusal), ...(detail ? { detail } : {}) };
}

/** A failed read in words: a refusal in the console's sentence for a read
 * that was refused, and anything else as an answer that did not come. */
function readFailure(error: unknown): Said {
  const refusal = answeredRefusalOf(error);
  if (!refusal) return { sentence: "The console got no answer it can read.", detail: errorMessage(error) };
  const detail = refusalDetail(refusal);
  return { sentence: readRefusalSentence(refusal), ...(detail ? { detail } : {}) };
}

/**
 * The gateway's own sentence of a refusal, behind a disclosure: the
 * console's sentence is what a person reads, and this is there for whoever
 * needs the exact answer.
 */
export function RefusalDetails({ detail }: { detail?: string | null }): React.JSX.Element | null {
  if (!detail) return null;
  return (
    <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} className="identity-refusal__details" testId="identity-refusal-details">
      <span className="identity-refusal__gateway">{detail}</span>
    </TechnicalDetails>
  );
}

type FieldErrors = Partial<Record<IdentityFormField, Said>>;

/** A save can fail a long way above the submit button. Bring the refused
 * choice and its explanation back together, without moving focus out of a
 * different panel if the operator left this one while the request ran. */
function useFieldErrorFocus(errors: FieldErrors, toolsError: ToolsFieldError | null) {
  const ref = React.useRef<HTMLFormElement>(null);
  const problem = toolsError ?? Object.values(errors).find(Boolean);
  React.useLayoutEffect(() => {
    const form = ref.current;
    if (!form || !problem) return;
    const { activeElement, body } = form.ownerDocument;
    if (activeElement && activeElement !== body && !form.contains(activeElement)) return;
    const field = form.querySelector<HTMLElement>('.identity-form__field[data-invalid="true"]');
    if (!field) return;
    const disclosure = field.closest("details");
    if (disclosure) disclosure.open = true;
    // Tools can have a more specific error on a family or individual entry.
    const error = field.querySelector(".identity-form__error");
    const target = error?.closest<HTMLElement>('[data-invalid="true"]') ?? field;
    const control = target.querySelector<HTMLElement>("input:checked:enabled")
      ?? target.querySelector<HTMLElement>("input:enabled, textarea:enabled, select:enabled, button:enabled");
    (control ?? (target.hasAttribute("tabindex") ? target : null))?.focus({ preventScroll: true });
    (error ?? target).scrollIntoView?.({ block: "center", inline: "nearest" });
  }, [problem]);
  return ref;
}

/** What the notice under a form or a confirmation shows. A note is the
 * console's own word: that nothing is changed yet, or (an alert) that the
 * agent's record could not be read. `settled` is a request that waited
 * for a decision and no longer does. */
type ShownResult =
  | IdentityChangeResult
  | { kind: "withdrawn" }
  /** `refusal`: what the gateway answered of the request once it waited no
   * longer, where it ended refused. */
  | { kind: "settled"; refusal?: IdentityRefusal }
  | { kind: "note"; message: string; detail?: string; alert?: boolean };

/** The actions stay within reach even on a very long form. Bring feedback
 * into view without stealing focus if the operator moved to another pane. */
function useFormFeedback(
  formRef: React.RefObject<HTMLFormElement | null>,
  result: ShownResult | null,
  preview?: IdentityPlanResult | "loading" | null,
) {
  React.useLayoutEffect(() => {
    const form = formRef.current;
    if (!form || (!result && !preview)) return;
    const { activeElement, body } = form.ownerDocument;
    if (activeElement && activeElement !== body && !form.contains(activeElement)) return;
    const feedback = form.querySelector<HTMLElement>(preview ? ".identity-form__plan" : ".identity-notice");
    feedback?.scrollIntoView?.({ block: "center", inline: "nearest" });
    if (result && !keepsForm(result)) form.querySelector<HTMLElement>(".identity-form__actions button:last-child")?.focus({ preventScroll: true });
  }, [formRef, preview, result]);
}

/** A field of a form: its label, its control, a hint, and the refusal that
 * names it. */
function Field({
  field,
  label,
  hint,
  error,
  required,
  children,
}: {
  field: IdentityFormField;
  label: string;
  hint?: React.ReactNode;
  error?: Said;
  required?: boolean;
  children: (ids: { inputId: string; describedBy?: string; invalid: boolean }) => React.ReactNode;
}) {
  const inputId = React.useId();
  const errorId = inputId + "-error";
  const hintId = inputId + "-hint";
  const describedBy = [error && errorId, hint && hintId].filter(Boolean).join(" ") || undefined;
  const group = ["profile", "peers", "addressability", "runtime_mode", "labels"].includes(field);
  return (
    <div className="identity-form__field" data-field={field} data-invalid={error ? "true" : undefined}>
      <span className="identity-form__label">
        {group ? label : <label htmlFor={inputId}>{label}</label>}
        {required && <span className="identity-form__required">Required</span>}
      </span>
      {children({ inputId, describedBy, invalid: Boolean(error) })}
      {hint ? <span id={hintId} className="identity-form__hint">{hint}</span> : null}
      {error ? (
        <>
          <span className="identity-form__error" id={errorId} role="alert" data-testid={`identity-field-error:${field}`}>
            {error.sentence}
          </span>
          <RefusalDetails detail={error.detail} />
        </>
      ) : null}
    </div>
  );
}

const VERDICT_TONE: Record<string, Tone> = { ok: "ok", warn: "warn", crit: "crit", neutral: "neutral" };

/** The verdict of a directory entry: a pill, and the decision's lines or
 * the rule's reason under it. */
function Verdict({ entry }: { entry: DirectoryVerdict }) {
  const words = verdictWords(entry);
  return (
    <>
      <StatusPill tone={VERDICT_TONE[words.tone]} variant="quiet">{words.label}</StatusPill>
      {words.detail.length ? (
        <span className="identity-form__verdict-detail">
          {words.detail.map((line, index) => <span key={index}>{line}</span>)}
        </span>
      ) : null}
    </>
  );
}

/** The profiles of the directory, one to pick. With `verdicts` each shows
 * what the host's rules give a new agent of it, and one they do not allow
 * cannot be picked. Without, every profile can be picked and none carries a
 * verdict: the directory's verdicts are a create's, not those of another
 * change. */
function ProfilePicker({
  directory,
  value,
  onChange,
  describedBy,
  invalid,
  verdicts = true,
}: {
  directory: IdentityDirectory;
  value: string;
  onChange: (profile: string) => void;
  describedBy?: string;
  invalid: boolean;
  verdicts?: boolean;
}) {
  const name = React.useId();
  // A profile the record names that the directory does not list stays
  // shown, so the form never changes what it was opened on by itself.
  const listed = directory.profiles.some((entry) => entry.profile === value) || !value
    ? directory.profiles
    : [{ profile: value, verdict: "", lines: [] }, ...directory.profiles];
  return (
    <div className="identity-form__options" role="radiogroup" aria-label="Profile" aria-required={verdicts || undefined} aria-describedby={describedBy} aria-invalid={invalid || undefined} data-testid="identity-field:profile">
      {listed.map((entry) => {
        const pickable = !verdicts || verdictWords(entry).pickable;
        return (
          <label key={entry.profile} className={cx("identity-form__option", !pickable && "is-refused")}>
            <input
              type="radio"
              name={name}
              value={entry.profile}
              checked={value === entry.profile}
              disabled={!pickable}
              onChange={() => onChange(entry.profile)}
              data-testid={`identity-profile:${entry.profile}`}
            />
            <span className="identity-form__option-name">{humanizeEnum(entry.profile)}</span>
            {verdicts && entry.verdict ? <Verdict entry={entry} /> : null}
          </label>
        );
      })}
      {listed.length === 0 ? <span className="identity-form__hint">This team lists no profile.</span> : null}
    </div>
  );
}

/**
 * Over the profiles of New agent, when the host's rules refuse the caller a
 * new agent of every one of them: why none can be picked, and what in the
 * host's configuration changes that. It is said once, here, and not under
 * each profile. Nothing while a profile can be picked, and nothing for a
 * team that lists no profile: the picker says that itself.
 */
function NoPickableProfileNotice({ directory }: { directory: IdentityDirectory }) {
  const words = noPickableProfileWords(directory);
  if (!words) return null;
  return (
    <Notice tone="warn" role="status" testId="identity-no-profile" className="identity-notice">
      <span className="identity-notice__title">{words.title}</span>
      {words.lines.map((line, index) => <span key={index} className="identity-notice__line">{line}</span>)}
    </Notice>
  );
}

/**
 * One setting of an agent that has a few choices (who reaches it, how it
 * runs): each choice in words with what it means, one to pick. The wire's
 * value is the radio's value and never text.
 */
function SettingPicker({
  label,
  choices,
  value,
  onChange,
  testIdPrefix,
  describedBy,
  invalid,
}: {
  label: string;
  choices: readonly SettingChoice[];
  value: string;
  onChange: (value: string) => void;
  /** A choice's test id is this and its value; the choice without a value
   * (as the profile says) reads `profile`. */
  testIdPrefix: string;
  describedBy?: string;
  invalid: boolean;
}) {
  const name = React.useId();
  return (
    <div className="identity-form__options" role="radiogroup" aria-label={label} aria-describedby={describedBy} aria-invalid={invalid || undefined}>
      {choices.map((choice) => (
        <label key={choice.value} className="identity-form__option">
          <input
            type="radio"
            name={name}
            value={choice.value}
            checked={value === choice.value}
            onChange={() => onChange(choice.value)}
            data-testid={`${testIdPrefix}:${choice.value || "profile"}`}
          />
          <span className="identity-form__option-name">{choice.label}</span>
          <span className="identity-form__option-hint">{choice.hint}</span>
        </label>
      ))}
    </div>
  );
}

/** The agents of the directory, any number to pick, each with its verdict. */
function PeerPicker({
  directory,
  value,
  exclude,
  onChange,
  describedBy,
}: {
  directory: IdentityDirectory;
  value: string[];
  /** The agent the form edits: it is no peer of itself. */
  exclude?: string;
  onChange: (peers: string[]) => void;
  describedBy?: string;
}) {
  const listed = directory.peers.filter((peer) => peer.name !== exclude);
  // A peer the record names that the directory does not list stays shown.
  const unlisted = value.filter((peer) => !listed.some((entry) => entry.name === peer));
  const toggle = (peer: string, checked: boolean) =>
    onChange(checked ? [...value, peer] : value.filter((entry) => entry !== peer));
  return (
    <div className="identity-form__options" role="group" aria-label="Peers" aria-describedby={describedBy} data-testid="identity-field:peers">
      {listed.map((peer) => {
        const words = verdictWords(peer);
        const checked = value.includes(peer.name);
        return (
          <label key={peer.name} className={cx("identity-form__option", !words.pickable && "is-refused")}>
            <input
              type="checkbox"
              checked={checked}
              // A peer the agent already has can always be taken away.
              disabled={!words.pickable && !checked}
              onChange={(event) => toggle(peer.name, event.target.checked)}
              data-testid={`identity-peer:${peer.name}`}
            />
            <span className="identity-form__option-name" title={peer.name}>{agentShownName(peer)}</span>
            <span className="identity-form__option-meta">{humanizeEnum(peer.profile)}</span>
            {peer.verdict !== "allowed" ? <Verdict entry={peer} /> : null}
          </label>
        );
      })}
      {unlisted.map((peer) => (
        <label key={peer} className="identity-form__option">
          <input type="checkbox" checked onChange={() => toggle(peer, false)} data-testid={`identity-peer:${peer}`} />
          <span className="identity-form__option-name"><AgentName id={peer} /></span>
        </label>
      ))}
      {listed.length + unlisted.length === 0 ? <span className="identity-form__hint">No other agent to connect to yet.</span> : null}
    </div>
  );
}

/**
 * What a change came to, in words: the outcome's headline and what follows
 * from it, a refusal's sentence, or that no answer came. Ids stay in
 * Technical details. A request that waits for a decision shows when the
 * decision closes and offers its withdrawal; a change that may be sent
 * again offers it.
 */
export function IdentityResultNotice({
  change,
  result,
  name,
  busy,
  onRetry,
  onWithdraw,
  onReload,
  refusedAs,
  savedLines,
  savedReading,
}: {
  change: IdentityChangeKind;
  result: ShownResult;
  /** The agent as people know it. */
  name: string;
  busy?: boolean;
  /** The console's sentence for a refusal of something the form sent that
   * has words of its own (the agent's tool choices); the refusal's own
   * sentence where there is none. */
  refusedAs?: string | null;
  /** Lines more under a change that was made, or that is committed with
   * its host's preparation pending: what the form says of something it
   * saved beside the change's own outcome. */
  savedLines?: string[] | null;
  /** The form is reading what it will say in those lines: said meanwhile. */
  savedReading?: string | null;
  /** Sends the same request again under the same id. */
  onRetry?: () => void;
  onWithdraw?: () => void;
  /** Reads the agent again after it changed under the form. */
  onReload?: () => void;
}): React.JSX.Element {
  if (result.kind === "note") {
    return (
      <Notice tone={result.alert ? "crit" : "neutral"} role={result.alert ? "alert" : "status"} testId="identity-notice" className="identity-notice">
        <span data-outcome={result.alert ? "unread" : "note"} className="identity-notice__title">{result.message}</span>
        <RefusalDetails detail={result.detail} />
      </Notice>
    );
  }
  if (result.kind === "withdrawn") {
    return (
      <Notice tone="neutral" role="status" testId="identity-notice" className="identity-notice">
        <span data-outcome="withdrawn" className="identity-notice__title">The request is withdrawn</span>
        <span className="identity-notice__line">Nothing changed.</span>
      </Notice>
    );
  }
  if (result.kind === "settled") {
    // What became of a request whose decision ended without its change,
    // where the gateway's read of it said so: approved and then refused
    // when it was carried out, rejected, not decided before its deadline,
    // or withdrawn. Said as that, and not as a request that was decided or
    // withdrawn and may have been made. The gateway's words are the detail.
    const ended = result.refusal ? endedRequestWords(result.refusal) : null;
    if (result.refusal && ended) {
      return (
        <Notice tone={VERDICT_TONE[ended.tone]} role={ended.alert ? "alert" : "status"} testId="identity-notice" className="identity-notice">
          <span data-outcome={ended.state} className="identity-notice__title">{ended.title}</span>
          <span className="identity-notice__line">{ended.line}</span>
          <RefusalDetails detail={refusalDetail(result.refusal)} />
        </Notice>
      );
    }
    return (
      <Notice tone="neutral" role="status" testId="identity-notice" className="identity-notice">
        <span data-outcome="settled" className="identity-notice__title">The request is no longer waiting for approval</span>
        <span className="identity-notice__line">The roster shows the team as it is now.</span>
      </Notice>
    );
  }
  if (result.kind === "failed") {
    return (
      <Notice
        tone="warn"
        role="alert"
        testId="identity-notice"
        className="identity-notice"
        action={onRetry ? <Button size="sm" disabled={busy} onClick={onRetry} data-testid="identity-retry">Try again</Button> : undefined}
      >
        <span data-outcome="failed" className="identity-notice__title">The console got no answer</span>
        <span className="identity-notice__line">
          The change may or may not have been made.{" "}
          {onRetry
            ? "Trying again sends the same request, so nothing is done twice."
            : "Check the roster before submitting a new request."}
        </span>
        <span className="identity-notice__line identity-notice__line--quiet">{result.message}</span>
      </Notice>
    );
  }
  if (result.kind === "refused") {
    const stale = result.refusal.kind === "stale_spec";
    return (
      <Notice
        tone="crit"
        role="alert"
        testId="identity-notice"
        className="identity-notice"
        action={
          result.refusal.retryable && onRetry
            ? <Button size="sm" disabled={busy} onClick={onRetry} data-testid="identity-retry">Try again</Button>
            : stale && onReload
              ? <Button size="sm" disabled={busy} onClick={onReload} data-testid="identity-reload">Read it again</Button>
              : undefined
        }
      >
        <span data-outcome="refused" className="identity-notice__title">{refusedAs ?? refusalSentence(result.refusal)}</span>
        <RefusalDetails detail={refusalDetail(result.refusal)} />
      </Notice>
    );
  }
  const { outcome, receiptAfterIncompleteFollow } = result;
  const words = outcomeWords(change, outcome, name);
  const pending = outcome.outcome === "pending_decision";
  // A change that could not follow every schedule of its agent: the same
  // request sent again follows the rest.
  const followAgain = (receiptAfterIncompleteFollow || schedulesOweRetry(outcome)) && onRetry;
  const scheduleIds = "agents" in outcome
    ? outcome.agents.flatMap((agent) => agent.schedules?.schedules ?? []).map((schedule) => schedule.scheduleId)
    : [];
  return (
    <Notice
      tone={receiptAfterIncompleteFollow ? "warn" : VERDICT_TONE[words.tone]}
      role="status"
      testId="identity-notice"
      className="identity-notice"
      action={
        pending && onWithdraw
          ? <Button size="sm" disabled={busy} onClick={onWithdraw} data-testid="identity-withdraw">Withdraw request</Button>
          : followAgain
            ? <Button size="sm" disabled={busy} onClick={onRetry} data-testid="identity-retry">Try again</Button>
            : undefined
      }
    >
      <span data-outcome={outcome.outcome} className="identity-notice__title">{words.title}</span>
      {words.lines.map((line, index) => <span key={index} className="identity-notice__line">{line}</span>)}
      {receiptAfterIncompleteFollow ? (
        <span className="identity-notice__line">The retry was refused. Try again to finish changing its schedules.</span>
      ) : null}
      {outcome.outcome === "done" || outcome.outcome === "pending_preparation" ? (savedLines ?? []).map((line, index) => (
        <span className="identity-notice__line" key={index} data-testid="identity-notice-saved">{line}</span>
      )) : null}
      {outcome.outcome === "done" && savedReading ? (
        <span className="identity-notice__line identity-notice__line--quiet" data-testid="identity-notice-saved-reading">{savedReading}</span>
      ) : null}
      {pending ? (
        <span className="identity-notice__line" data-testid="identity-deadline">
          It is waiting for approval until {formatAbsoluteTime(outcome.deadlineMs)} (<Countdown to={outcome.deadlineMs} />).
        </span>
      ) : null}
      {"operationId" in outcome && outcome.operationId ? (
        <TechnicalDetails
          className="identity-notice__tech"
          items={[
            { label: "Operation", value: outcome.operationId },
            pending ? { label: "Decision", value: outcome.decisionId } : null,
            ...scheduleIds.map((scheduleId) => ({ label: "Schedule", value: scheduleId })),
          ]}
        />
      ) : null}
    </Notice>
  );
}

/** The request a form or a confirmation sends, its id, and how it went. */
function useChangeSender(api: IdentityChangesApi, change: IdentityChangeKind, name: string) {
  const slot = React.useRef<RequestIdSlot | null>(null);
  const [busy, setBusy] = React.useState(false);
  const [result, setResult] = React.useState<ShownResult | null>(null);
  const alive = React.useRef(true);
  React.useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);
  const send = async (request: Record<string, unknown>): Promise<ShownResult> => {
    // The same request keeps its id; a changed request takes a new one.
    slot.current = requestIdFor(slot.current, change, request, api.mintRequestId);
    const requestId = slot.current.requestId;
    setBusy(true);
    const answer = await api.change(change, request, requestId, name);
    if (alive.current) {
      setBusy(false);
      setResult(answer);
    }
    return answer;
  };
  const withdraw = async () => {
    if (!slot.current) return;
    setBusy(true);
    const answer = await api.withdraw(slot.current.requestId);
    if (alive.current) {
      setBusy(false);
      setResult(answer);
    }
  };
  // A request that waits for a decision is one of the page's pending
  // requests. Once it has left them (decided, or withdrawn from another
  // place of the console) it waits no longer, and the notice stops saying
  // that it does.
  const waiting = result?.kind === "outcome" && result.outcome.outcome === "pending_decision";
  const requestId = slot.current?.requestId;
  const listed = api.pending.find((entry) => entry.requestId === requestId);
  // Where the request ended refused, the refusal the gateway answered.
  const endedAs = api.ended.find((entry) => entry.requestId === requestId)?.refusal;
  const wasListed = React.useRef<typeof listed>(undefined);
  React.useEffect(() => {
    if (!waiting || listed) {
      wasListed.current = waiting ? listed : undefined;
    } else if (wasListed.current && wasListed.current.requestId === requestId) {
      const receipt = api.editReceipt?.(wasListed.current);
      wasListed.current = undefined;
      setResult(endedAs ? { kind: "settled", refusal: endedAs }
        : receipt ? { kind: "outcome", outcome: receipt } : { kind: "settled" });
    }
  }, [waiting, listed, requestId, endedAs, api.editReceipt]);
  return { busy, result, setResult, send, withdraw };
}

/** Both forms keep the exact ID, including an explicit choice of the
 * profile's default. A formerly offered override is shown but never added
 * to the choices the host supplies. */
function ModelField({ choices, profileModel, value, saved, onChange, error, hint }: {
  choices?: readonly string[];
  profileModel?: string;
  value: string;
  saved?: string;
  onChange: (model: string) => void;
  error?: Said;
  hint?: string;
}) {
  const editable = choices && (choices.length > 0 || saved);
  const unlisted = saved && !choices?.includes(saved);
  return (
    <Field field="model" label="Model" error={error} hint={hint}>
      {(ids) => editable ? (
        <select
          className="cc-input"
          id={ids.inputId}
          data-testid="identity-field:model"
          aria-describedby={ids.describedBy}
          aria-invalid={ids.invalid || undefined}
          value={value}
          onChange={(event) => {
            const id = event.currentTarget.value;
            if (!id || choices.includes(id) || id === saved) onChange(id);
          }}
        >
          <option value="">{profileModel ? `Use profile default (${profileModel})` : "Use profile default"}</option>
          {unlisted && <option value={saved}>Keep saved model ({saved})</option>}
          {choices.map((id) => <option key={id} value={id}>{id}</option>)}
        </select>
      ) : (
        <output id={ids.inputId} aria-describedby={ids.describedBy}>
          {saved || (profileModel ? `Profile default · ${profileModel}` : "Uses the profile default")}
        </output>
      )}
    </Field>
  );
}

function SectionTitle({ children }: { children: React.ReactNode }) {
  return <h3 className="identity-form__heading">{children}</h3>;
}

/** The agent's optional display group, kept separate from its labels. */
function GroupField({ value, onChange, error, hostGroup }: {
  value: string;
  onChange: (value: string) => void;
  error?: Said;
  /** The agent's `console_group` label, where the host has set one. */
  hostGroup?: string | null;
}) {
  const listId = React.useId();
  return (
    <Field
      field="group"
      label="Group"
      hint={hostGroup
        ? `The host's console_group label ("${hostGroup}") takes precedence. This display setting leaves labels and permissions unchanged.`
        : "Choose or type a roster group. Host grouping rules take precedence."}
      error={error}
    >
      {(ids) => (
        <>
          <input
            className="cc-input"
            id={ids.inputId}
            value={value}
            onChange={(event) => onChange(event.target.value)}
            list={listId}
            aria-label="Group"
            aria-describedby={ids.describedBy}
            aria-invalid={ids.invalid || undefined}
            autoComplete="off"
            data-testid="identity-field:group"
          />
          <datalist id={listId}>
            {AGENT_BUCKET_ORDER.map((section) => <option key={section} value={section} />)}
          </datalist>
        </>
      )}
    </Field>
  );
}

function fieldErrorOf(change: IdentityChangeKind, refusal: IdentityRefusal): FieldErrors | null {
  const field = refusalFormField(change, refusal.field);
  return field ? { [field]: saidOf(refusal) } : null;
}

/** The same field errors with the console's own sentence for the refusal,
 * where the kind's sentence does not say what was refused. */
function withSentence(errors: FieldErrors, sentence: string): FieldErrors {
  return Object.fromEntries(Object.entries(errors).map(([field, said]) => [field, said ? { ...said, sentence } : said])) as FieldErrors;
}

/** Whether a result leaves the form open for another try. */
function keepsForm(result: ShownResult | null): boolean {
  return result === null || result.kind === "refused" || result.kind === "failed" || result.kind === "note";
}

/** The directory a form offers from. `about` is the agent an edit is made
 * for: the profiles and peers offered are the ones of that agent's team. */
function useDirectory(api: IdentityChangesApi, about?: string) {
  const [directory, setDirectory] = React.useState<IdentityDirectory | null>(null);
  const [error, setError] = React.useState<Said | null>(null);
  const load = React.useRef(api.loadDirectory);
  load.current = api.loadDirectory;
  React.useEffect(() => {
    let active = true;
    (about ? load.current(about) : load.current()).then(
      (value) => { if (active) setDirectory(value); },
      (failure) => { if (active) setError(readFailure(failure)); },
    );
    return () => { active = false; };
  }, []);
  return { directory, error };
}

/**
 * New agent: a profile of the team (each shown with what the host's rules
 * give it), a name, and what the agent starts with; and, where the gateway
 * serves the read of a profile's tools, the new agent's own tool choices.
 * The form writes the request as it is; the gateway decides it, and a
 * refusal shows at the field it names.
 */
export function NewAgentForm({ api, onClose }: { api: IdentityChangesApi; onClose: () => void }): React.JSX.Element {
  const [draft, setDraft] = React.useState<NewAgentDraft>(EMPTY_NEW_AGENT_DRAFT);
  const [errors, setErrors] = React.useState<FieldErrors>({});
  const [preview, setPreview] = React.useState<IdentityPlanResult | "loading" | null>(null);
  // An answer to an earlier preview must not describe a draft edited since.
  const previewVersion = React.useRef(0);
  const clearPreview = React.useCallback(() => {
    previewVersion.current += 1;
    setPreview(null);
  }, []);
  // The new agent's tool choices as the form holds them: null while it
  // made none. They are made on the tools of the profile chosen, judged in
  // the section the Tools field last read, and are the form's until the
  // agent is created.
  const [toolsDraft, setToolsDraft] = React.useState<ToolOverrides | null>(null);
  // The section the choices are judged in, as the Tools field last told it:
  // read by the create at the moment it is made, so kept in a ref.
  const toolsSectionNow = React.useRef<ToolsSection | null>(null);
  const setToolsSection = React.useCallback((section: ToolsSection | null) => {
    if (toolsSectionNow.current !== section) clearPreview();
    toolsSectionNow.current = section;
  }, [clearPreview]);
  const [toolsError, setToolsError] = React.useState<ToolsFieldError | null>(null);
  // The Tools section this form mounts, for the one thing the form asks of
  // it: to be read again after the gateway refused this person.
  const toolsField = React.useRef<AgentToolsFieldHandle | null>(null);
  // Whether another profile was chosen over choices made: they are dropped,
  // and the section says so until a choice is made again.
  const [toolsDropped, setToolsDropped] = React.useState(false);
  // How often the profile was changed. Each choosing of a profile has a
  // Tools section of its own, closed until a person opens it: the form is
  // told a section only when it is read, so a section that was read on an
  // earlier choosing of the same profile must not be shown again as if the
  // form held it.
  const [toolsVisit, setToolsVisit] = React.useState(0);
  // What the notice says of the tool choices of the last create: after a
  // create that carried them, what the new agent's record holds of them
  // (while that record is read, that it is being read); the console's
  // sentence where a refusal of them names no field.
  const [toolsSaid, setToolsSaid] = React.useState<{ stored: string[] | null; reading: boolean; refusedAs: string | null }>({ stored: null, reading: false, refusedAs: null });
  const loadRecord = React.useRef(api.loadRecord);
  loadRecord.current = api.loadRecord;
  const { directory, error: directoryError } = useDirectory(api);
  const selected = directory?.profiles.find((entry) => entry.profile === draft.profile && verdictWords(entry).pickable);
  const choices = selected?.modelChoices ?? [];
  const complete = Boolean(draft.name.trim() && selected && (!draft.model || choices.includes(draft.model)));
  const shownName = draft.displayName.trim() || draft.name.trim();
  const sender = useChangeSender(api, "create", shownName);
  // These two immutable values identify the form that was submitted. A
  // preview is not an edit, and a new draft is not a retry of the old one.
  const [submitted, setSubmitted] = React.useState<{ draft: NewAgentDraft; tools: ToolOverrides | null } | null>(null);
  const canRetry = submitted?.draft === draft && submitted.tools === toolsDraft;
  const set = <K extends keyof NewAgentDraft>(key: K, field: IdentityFormField, value: NewAgentDraft[K]) => {
    if (sender.busy) return;
    clearPreview();
    setDraft((current) => ({ ...current, [key]: value }));
    setErrors((current) => (current[field] ? { ...current, [field]: undefined } : current));
  };
  const chooseProfile = (profile: string) => {
    if (sender.busy) return;
    if (profile !== draft.profile) {
      // Even a choice with the same ID on two profiles is profile-specific.
      set("model", "model", "");
      // Choices are choices on one profile's tools. Another profile has its
      // own section, not read yet: the choices made before are dropped, and
      // that is said, never done in silence.
      if (toolsDraft && hasToolOverrides(toolsDraft)) setToolsDropped(true);
      setToolsDraft(null);
      setToolsError(null);
      setToolsSection(null);
      setToolsVisit((visit) => visit + 1);
    }
    set("profile", "profile", profile);
  };
  const open = keepsForm(sender.result);
  const canSubmit = open && api.flags.canCreate && Boolean(directory) && complete && !sender.busy;
  const submit = async (action: "preview" | "create" = "create") => {
    if (!canSubmit) return;
    clearPreview();
    setErrors({});
    setToolsError(null);
    setToolsSaid({ stored: null, reading: false, refusedAs: null });
    // The new agent's tool choices, where the form made any: judged in the
    // section the Tools field read. Choices with no read to judge them in
    // (the tools are being read again, or the read gave no answer), and
    // choices the section can no longer send, are said: the agent is not
    // created without them in silence. A section is one to judge them in
    // only if it was read for the profile this form holds: the answer to a
    // read begun on the profile chosen before is none, whenever it came.
    const told = toolsSectionNow.current;
    const judgedIn = told && toolsSectionOfProfile(told, draft.profile) ? told : null;
    const tools: ToolsCreate = !toolsDraft || !hasToolOverrides(toolsDraft)
      ? { kind: "none" }
      : judgedIn ? toolsCreateOf(judgedIn, toolsDraft) : { kind: "blocked", why: NEW_AGENT_TOOL_CHOICES_NOT_JUDGED };
    if (tools.kind === "blocked") {
      sender.setResult({ kind: "note", message: tools.why, alert: true });
      return;
    }
    const carried = tools.kind === "member";
    const request = createAgentsRequest(draft, carried ? tools.value : undefined);
    if (action === "preview") {
      const version = previewVersion.current;
      setPreview("loading");
      const answer = await api.plan("create", request);
      if (version !== previewVersion.current) return;
      const fieldError = answer.kind === "refused" ? fieldErrorOf("create", answer.refusal) : null;
      if (fieldError) setErrors(fieldError);
      setPreview(fieldError ? null : answer);
      return;
    }
    setSubmitted({ draft, tools: toolsDraft });
    const answer = await sender.send(request);
    if (carried && answer.kind === "outcome" && answer.outcome.outcome === "done") {
      // What the form says of the tool choices is said of what the new
      // agent's record holds, never of what the form sent: the outcome of
      // a create says nothing of tools, and the gateway stores no switch
      // that only restates the profile, by a rule that is its own. So the
      // record is read once, and until it is the notice says of tool
      // choices only that the record is being read. The record is this
      // create's only at the digest the outcome names for the agent.
      setToolsSaid({ stored: null, reading: true, refusedAs: null });
      const created = draft.name.trim();
      const made = answer.outcome.agents.find((agent) => agent.name === created)?.specDigest;
      const now = await loadRecord.current(created).then((read) => read, () => null);
      const held = now && now.specDigest === made ? now.toolOverrides : null;
      setToolsSaid({ stored: toolChoicesCreatedWords(tools.value, held, toolTitlesOf(judgedIn)), reading: false, refusedAs: null });
    }
    if (carried && answer.kind === "outcome" && answer.outcome.outcome === "pending_preparation") {
      // Committed, with the host's preparation of the new agent pending: the
      // create carried the choices into a record that exists. The form does
      // not compare that record now, and says so instead of saying nothing.
      setToolsSaid({ stored: [NEW_AGENT_TOOL_CHOICES_NOT_COMPARED], reading: false, refusedAs: null });
    }
    if (answer.kind === "refused") {
      // The gateway refused this person: for the new agent's tools, or for
      // the create itself. What the section read of this person before
      // the create is not known to stand any more, so the section a person
      // has open is read again, here and not at a person's click: what it
      // offers after a refusal is what the gateway says now. The choices
      // the form holds stay the form's, and a section that can no longer
      // send them says so.
      if (toolsReadOutdatedBy(answer.refusal)) toolsField.current?.readAgain();
      // A refusal that names the tool choices shows in the Tools section,
      // at the family it names where it names one.
      const target = carried ? toolsRefusalTarget("create", answer.refusal.field, tools.value) : null;
      // What the page the form read says of the host's access configuration:
      // a refused caller is told that someone else can only where it says
      // that the host lists an admin.
      const access = told?.tools.accessConfigured;
      const said = carried ? toolsRefusalWords(answer.refusal, { onlyTools: false, create: true, access }) : null;
      // The gateway's own refusal of this person for the new agent's tools
      // names no field: it is said at the Tools field all the same, where
      // the choices were made.
      const denied = carried && toolsAccessRefused(answer.refusal);
      if (target || denied) {
        const detail = refusalDetail(answer.refusal);
        setToolsError({
          sentence: said ?? refusalSentence(answer.refusal),
          ...(detail ? { detail } : {}),
          ...(target?.unit ? { family: target.unit.id } : {}),
          ...(target?.tool?.name ? { tool: target.tool.name } : {}),
        });
        sender.setResult(null);
        return;
      }
      const fieldError = fieldErrorOf("create", answer.refusal);
      if (fieldError) {
        setErrors(fieldError);
        sender.setResult(null);
      } else if (carried) {
        // A refusal of the tool choices that names no field of them is the
        // form's own notice, in the console's words where it has them.
        setToolsSaid({ stored: null, reading: false, refusedAs: said });
      }
    }
  };
  const planned = preview && preview !== "loading" && preview.kind === "plan" ? planWords(preview.plan) : null;
  const formRef = useFieldErrorFocus(errors, toolsError);
  useFormFeedback(formRef, sender.result, preview);
  return (
    <form
      ref={formRef}
      className="identity-form identity-form--agent"
      data-testid="identity-new-agent"
      aria-label="New agent"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      {open ? (
        directoryError ? (
          <Notice tone="crit" role="alert" testId="identity-directory-error">
            <span className="identity-notice__title">The team's profiles could not be read.</span>
            <span className="identity-notice__line">{directoryError.sentence}</span>
            <RefusalDetails detail={directoryError.detail} />
          </Notice>
        ) : !directory ? (
          <LoadingState label="Loading the team's profiles" rows={3} />
        ) : (
          <fieldset className="identity-form__inputs" disabled={sender.busy}>
            <SectionTitle>Identity</SectionTitle>
            <div className="identity-form__grid">
              <Field field="name" label="Name" required hint="Permanent address. This name stays reserved even after removal." error={errors.name}>
                {(ids) => (
                  <input
                    className="cc-input"
                    id={ids.inputId}
                    value={draft.name}
                    onChange={(event) => set("name", "name", event.target.value)}
                    aria-label="Name"
                    required
                    aria-describedby={ids.describedBy}
                    aria-invalid={ids.invalid || undefined}
                    autoComplete="off"
                    spellCheck={false}
                    data-testid="identity-field:name"
                  />
                )}
              </Field>
              <Field field="display_name" label="Display name" hint="What people see. You can change this later." error={errors.display_name}>
                {(ids) => (
                  <input
                    className="cc-input"
                    id={ids.inputId}
                    value={draft.displayName}
                    onChange={(event) => set("displayName", "display_name", event.target.value)}
                    aria-label="Display name"
                    aria-describedby={ids.describedBy}
                    aria-invalid={ids.invalid || undefined}
                    data-testid="identity-field:display_name"
                  />
                )}
              </Field>
              <GroupField value={draft.group ?? ""} onChange={(value) => set("group", "group", value)} error={errors.group} />
            </div>
            <SectionTitle>Profile and behavior</SectionTitle>
            <NoPickableProfileNotice directory={directory} />
            <Field field="profile" label="Profile" required hint="The profile gives the agent its default model, tools and skills." error={errors.profile}>
              {(ids) => <ProfilePicker directory={directory} value={draft.profile} onChange={chooseProfile} {...ids} />}
            </Field>
            {selected && (
              <ModelField
                choices={choices}
                profileModel={selected.model}
                value={draft.model ?? ""}
                onChange={(model) => set("model", "model", model)}
                error={errors.model}
                hint={choices.length ? "Applies only to this agent. Choosing another profile resets the model." : undefined}
              />
            )}
            <Field field="instructions" label="Standing instructions" hint="The agent’s charter. Describe its responsibilities and limits." error={errors.instructions}>
              {(ids) => (
                <textarea
                  className="cc-input"
                  rows={5}
                  id={ids.inputId}
                  value={draft.instructions}
                  onChange={(event) => set("instructions", "instructions", event.target.value)}
                  aria-label="Standing instructions"
                  aria-describedby={ids.describedBy}
                  aria-invalid={ids.invalid || undefined}
                  data-testid="identity-field:instructions:0"
                />
              )}
            </Field>
            {/* What the chosen profile gives a new agent, where the gateway serves that read; and the new agent's own choices, where the gateway lets the caller. */}
            {api.loadTools ? (
              <AgentToolsField
                loadTools={api.loadTools}
                subject={{ kind: "new_agent", profile: draft.profile, visit: toolsVisit }}
                draft={toolsDraft}
                error={toolsError ?? undefined}
                dropped={toolsDropped}
                onDraft={(next) => {
                  if (sender.busy) return;
                  clearPreview();
                  setToolsDraft(next);
                  // A refusal shown here was of the create before this choice.
                  setToolsError(null);
                  setToolsDropped(false);
                }}
                onSection={setToolsSection}
                handle={toolsField}
              />
            ) : null}
            <SectionTitle>Connections and startup</SectionTitle>
            <Field field="peers" label="Peers" hint="Optional. The agents it can message. Nothing else is connected to it." error={errors.peers}>
              {(ids) => <PeerPicker directory={directory} value={draft.peers} onChange={(peers) => set("peers", "peers", peers)} describedBy={ids.describedBy} />}
            </Field>
            <Field field="addressability" label="Reachability" error={errors.addressability}>
              {(ids) => (
                <SettingPicker
                  label="Reachability"
                  choices={REACH_CHOICES}
                  value={draft.addressability}
                  onChange={(value) => set("addressability", "addressability", value)}
                  testIdPrefix="identity-addressability"
                  {...ids}
                />
              )}
            </Field>
            <Field field="runtime_mode" label="How it runs" error={errors.runtime_mode}>
              {(ids) => (
                <SettingPicker
                  label="How it runs"
                  choices={RUN_MODE_CHOICES}
                  value={draft.runtimeMode}
                  onChange={(value) => set("runtimeMode", "runtime_mode", value)}
                  testIdPrefix="identity-runtime-mode"
                  {...ids}
                />
              )}
            </Field>
            <Field field="first_message" label="First message" hint="Delivered once at startup. The profile decides how the agent starts unless you choose otherwise." error={errors.first_message}>
              {(ids) => (
                <textarea
                  className="cc-input"
                  rows={3}
                  id={ids.inputId}
                  value={draft.firstMessage}
                  onChange={(event) => set("firstMessage", "first_message", event.target.value)}
                  aria-label="First message"
                  aria-describedby={ids.describedBy}
                  aria-invalid={ids.invalid || undefined}
                  data-testid="identity-field:first_message"
                />
              )}
            </Field>
          </fieldset>
        )
      ) : null}
      {open && preview ? (
        <div className="identity-form__plan" role="status" data-testid="identity-create-plan">
          {preview === "loading" ? "Checking this request..." : preview.kind === "refused" ? (
            <>
              <StatusPill tone="crit" variant="quiet">Not allowed</StatusPill>
              <span>{refusalSentence(preview.refusal)}</span>
              <RefusalDetails detail={refusalDetail(preview.refusal)} />
            </>
          ) : planned ? (
            <>
              <StatusPill tone={planned.tone} variant="quiet">{planned.label}</StatusPill>
              <span>{planned.line}</span>
            </>
          ) : "Preview unavailable. The gateway checks the request when you submit it."}
        </div>
      ) : null}
      {sender.result ? (
        <IdentityResultNotice
          change="create"
          result={sender.result}
          name={shownName}
          busy={sender.busy}
          onRetry={canRetry && api.flags.canCreate ? () => void submit() : undefined}
          onWithdraw={() => void sender.withdraw()}
          refusedAs={toolsSaid.refusedAs}
          savedLines={toolsSaid.stored}
          savedReading={toolsSaid.reading ? NEW_AGENT_TOOL_CHOICES_READING : null}
        />
      ) : null}
      <div className="cc-btn-row identity-form__actions">
        {open ? (
          <>
            <Button type="submit" variant="primary" disabled={!canSubmit} data-testid="identity-submit">
              {sender.busy ? "Creating" : "Create agent"}
            </Button>
            <Button type="button" variant="ghost" onClick={() => void submit("preview")} disabled={!canSubmit || preview === "loading"} data-testid="identity-preview">
              Preview
            </Button>
          </>
        ) : null}
        <Button variant="ghost" onClick={onClose} data-testid="identity-cancel">{open ? "Cancel" : "Close"}</Button>
      </div>
    </form>
  );
}

/**
 * What the gateway says a change of the agent's profile to `profile` would
 * get. Asked whenever the form names another profile than the record's, of
 * this agent at the spec the form was opened on; null while the profile is
 * the record's own and until the answer is in.
 *
 * The question is asked of what the save will send. `toolChoices` is the
 * member of tool choices the form holds beside the move, where it holds
 * any that are its own: the gateway's plan judges the whole update it is
 * handed, as the change itself is judged, so the plan is asked for the
 * move and the tool choices together, and asked again when either changes.
 */
function useProfilePlan(
  api: IdentityChangesApi,
  record: AgentRecord | null,
  profile: string,
  toolChoices: Record<string, unknown> | null,
): IdentityPlanResult | null {
  const [answer, setAnswer] = React.useState<{ key: string; result: IdentityPlanResult } | null>(null);
  const plan = React.useRef(api.plan);
  plan.current = api.plan;
  const name = record?.name ?? "";
  const digest = record?.specDigest ?? "";
  // The member is written with its families in the order of their ids: equal choices are equal text.
  const chosen = toolChoices ? JSON.stringify(toolChoices) : "";
  const key = record && profile && profile !== record.profile ? `${name}\n${digest}\n${profile}\n${chosen}` : "";
  React.useEffect(() => {
    if (!key) return undefined;
    let active = true;
    const set = chosen ? { profile, tool_overrides: JSON.parse(chosen) as Record<string, unknown> } : { profile };
    void plan.current("update", { name, expected_spec_digest: digest, set }).then((result) => {
      if (active) setAnswer({ key, result });
    });
    return () => { active = false; };
  }, [key, name, digest, profile, chosen]);
  return answer && answer.key === key ? answer.result : null;
}

/**
 * Edit one agent: its display name, instructions, context, labels, profile,
 * peers, who reaches it and how it runs, against the record read when the
 * form opened. Only what the form changed is sent, at that record's spec
 * digest.
 */
export function EditAgentForm({
  api,
  onSaved,
  onDetails,
  name,
  displayName,
  onClose,
}: {
  api: IdentityChangesApi;
  onSaved?: (outcome: AgentOutcome) => void;
  onDetails?: () => void;
  /** The agent's name: what the change names. */
  name: string;
  /** The agent as people know it. */
  displayName: string;
  onClose: () => void;
}): React.JSX.Element {
  const [review, setReview] = React.useState<ReviewedEdit | null>(null);
  const [modelDropped, setModelDropped] = React.useState(false);
  const [record, setRecord] = React.useState<AgentRecord | null>(null);
  const [draft, setDraft] = React.useState<AgentEditDraft | null>(null);
  const [loadError, setLoadError] = React.useState<Said | null>(null);
  const [errors, setErrors] = React.useState<FieldErrors>({});
  // The agent's tool choices as the form holds them: null while it holds
  // what the record holds. They are judged in the section the Tools field
  // last read, and are the form's until the form is saved.
  const [toolsDraft, setToolsDraft] = React.useState<ToolOverrides | null>(null);
  // The section the choices are judged in, as the Tools field last told it.
  // The save reads it at the moment it is made, so it is kept in a ref and
  // not in a state a render later. What its page says of the host's access
  // configuration is kept in a state beside it: the sentences of a planned
  // refusal are rendered, and say what the page a person has open says.
  const toolsSectionNow = React.useRef<ToolsSection | null>(null);
  const [toolsAccess, setToolsAccess] = React.useState<ToolsAccessSaid | undefined>(undefined);
  const setToolsSection = React.useCallback((section: ToolsSection | null) => {
    toolsSectionNow.current = section;
    setToolsAccess(section?.tools.accessConfigured);
  }, []);
  const [toolsError, setToolsError] = React.useState<ToolsFieldError | null>(null);
  // The Tools section this form mounts, for the one thing the form asks of
  // it: to be read again after the gateway refused this person.
  const toolsField = React.useRef<AgentToolsFieldHandle | null>(null);
  // Whether the profile was changed in the form over tool choices made:
  // they are dropped, and the section says so until a choice is made again.
  const [toolsDropped, setToolsDropped] = React.useState(false);
  // How often the profile was changed in the form. Each choosing of a
  // profile has a Tools section of its own, closed until a person opens it.
  const [toolsVisit, setToolsVisit] = React.useState(0);
  // What the notice says of the tool choices of the last save: after a
  // save that carried them, what the agent's record then holds of them
  // (while that record is read, that it is being read); the console's
  // sentence where a refusal of them names no field.
  const [toolsSaid, setToolsSaid] = React.useState<{ saved: string[] | null; reading: boolean; refusedAs: string | null }>({ saved: null, reading: false, refusedAs: null });
  const { directory, error: directoryError } = useDirectory(api, name);
  const sender = useChangeSender(api, "update", displayName);
  const loadRecord = React.useRef(api.loadRecord);
  loadRecord.current = api.loadRecord;
  const read = React.useCallback(() => {
    let active = true;
    setLoadError(null);
    loadRecord.current(name).then(
      (value) => {
        if (!active) return;
        setRecord(value);
        setReview(null);
        setModelDropped(false);
        setDraft(editDraftOf(value));
        // Another record: the choices made against the one before are gone
        // with it, and so is the section they were judged in.
        setToolsDraft(null);
        setToolsError(null);
        setToolsSection(null);
        setToolsDropped(false);
      },
      (failure) => { if (active) setLoadError(readFailure(failure)); },
    );
    return () => { active = false; };
  }, [name, setToolsSection]);
  React.useEffect(() => read(), [read]);

  const set = <K extends keyof AgentEditDraft>(key: K, field: IdentityFormField, value: AgentEditDraft[K]) => {
    if (sender.busy || review) return;
    setDraft((current) => (current ? { ...current, [key]: value } : current));
    setErrors((current) => (current[field] ? { ...current, [field]: undefined } : current));
  };
  // Another profile in the form is a move, once the form is saved. Tool
  // choices are made on the rows of one profile (the agent as it stands
  // on it): choices that are the form's alone are not carried over a
  // change of the profile, and that is said. The section is another one.
  const chooseProfile = (profile: string) => {
    if (sender.busy || review) return;
    if (record && draft && profile !== draft.profile) {
      if (draft.model !== undefined && draft.model !== (record.modelOverride ?? "")) {
        setModelDropped(true);
        set("model", "model", record.modelOverride ?? "");
      }
      if (toolChoicesDifferFromStored(record.toolOverrides, toolsDraft)) setToolsDropped(true);
      setToolsDraft(null);
      setToolsError(null);
      setToolsSection(null);
      setToolsVisit((visit) => visit + 1);
    }
    set("profile", "profile", profile);
  };
  const submit = async () => {
    if (!record || !draft || sender.busy) return;
    setErrors({});
    setToolsError(null);
    setToolsSaid({ saved: null, reading: false, refusedAs: null });
    const built = updateAgentRequest(record, draft);
    if ("contextError" in built) {
      setErrors({ context: { sentence: built.contextError } });
      return;
    }
    if ("modelError" in built) {
      setErrors({ model: { sentence: built.modelError } });
      return;
    }
    if ("labelsError" in built) {
      setErrors({ labels: { sentence: built.labelsError } });
      return;
    }
    // The agent's tool choices, where the form holds any: judged in the
    // section the Tools field read.
    // Choices with no read to judge them in (the tools are being read
    // again, or the read gave no answer) are not saved, and are not left
    // out in silence either. A section is one to judge them in only if it
    // was made on the record this form holds, and shows the agent on the
    // profile this form names: the answer to a read begun on the record
    // before, or for another profile, is none, whenever it came.
    const told = toolsSectionNow.current;
    const judgedIn = told && toolsSectionOfRecord(told, record.specDigest) && toolsSectionOnProfile(told, draft.profile) ? told : null;
    // A form whose tool choices are what the record holds (it made none, or
    // made one and took it back) changes nothing of tools, and needs no
    // section to say so.
    const tools: ToolsSave = !toolsDraft || !toolChoicesDifferFromStored(record.toolOverrides, toolsDraft)
      ? { kind: "unchanged" }
      : judgedIn ? toolsSaveOf(judgedIn, toolsDraft) : { kind: "blocked", why: TOOL_CHOICES_NOT_JUDGED };
    // A choice that cannot be saved is said, and nothing of the form is
    // sent without it.
    if (tools.kind === "blocked") {
      setReview(null);
      sender.setResult({ kind: "note", message: tools.why, alert: true });
      return;
    }
    // A choice that only restates the profile goes with a save that changes
    // something else (the console drops no choice on its own judgment), and
    // is no save on its own.
    const carriesTools = tools.kind === "member" || (tools.kind === "restates_profile" && built.changed);
    const set = (built.request.set ?? {}) as Record<string, unknown>;
    // A move (the form names another profile) goes in the same update as
    // the tool choices, where the form holds any: they were made on the
    // rows of the agent as it would stand on that profile, and the gateway
    // judges them on it. A move that names no tool choice keeps the stored
    // choices as they are.
    const moves = set.profile !== undefined;
    // Whether the save changes the agent's labels: sets one, or takes one off.
    const relabels = set.labels !== undefined || set.labels_remove !== undefined;
    if (!built.changed && !carriesTools) {
      setReview(null);
      sender.setResult({ kind: "note", message: tools.kind === "restates_profile" ? TOOL_CHOICES_ONLY_RESTATE : "Nothing is changed yet." });
      return;
    }
    const request = carriesTools ? { ...built.request, set: { ...set, tool_overrides: tools.value } } : built.request;
    // Revalidate the full request on the second click. Reads can finish
    // during review. Never send a different patch from the one shown.
    if (!review || canonicalJson(request) !== canonicalJson(review.request)) {
      sender.setResult(null);
      setReview({ request, tools: carriesTools ? toolsDraft : null, titleOf: toolTitlesOf(told) });
      return;
    }
    const onlyTools = carriesTools && !built.changed;
    // Whether the tool choices the save carries are a reset: no choice of the agent's own is left.
    const reset = carriesTools && toolsDraft !== null && !hasToolOverrides(toolsDraft);
    // What the page a person has open says of the host's access
    // configuration, whether or not the save is judged in it: a refused
    // caller is told that someone else can only where it says that the
    // host lists an admin.
    const access = told?.tools.accessConfigured;
    const answer = await sender.send(request);
    if (answer.kind === "refused" && !answer.refusal.retryable) setReview(null);
    if (carriesTools && answer.kind === "outcome" && answer.outcome.outcome === "done") {
      // What the form says of the tool choices is said of what the agent's
      // record holds after the save, never of what the form sent: the
      // outcome of a change says nothing of tools, and the gateway stores
      // no switch that only restates the profile, by a rule that is its
      // own. So the record is read once more, and until it is the notice
      // says of tool choices only that the record is being read.
      setToolsSaid({ saved: null, reading: true, refusedAs: null });
      const made = answer.outcome.agents.find((agent) => agent.name === name)?.specDigest;
      const now = await loadRecord.current(name).then((read) => read, () => null);
      // The record read is this save's only at the digest the save's outcome
      // names. Another revision (another writer changed the agent between
      // the save and the read), and an outcome that names no digest, are
      // compared with nothing: what the record holds or lacks is not said
      // as this save's doing.
      const held = now && now.specDigest === made ? now.toolOverrides : null;
      // A tool the save carried that this record does not hold was left out
      // by the gateway, whose answer to the save names none. What is said of
      // it is what the agent's tools say after the save: they are read once
      // more, and count only at the digest the save's outcome names.
      const after = api.loadTools && toolsSentNotHeld(tools.value, held).length
        ? await api.loadTools({ name }).then((read) => (read.kind === "tools" && read.tools.specDigest === made ? read.tools : null), () => null)
        : null;
      setToolsSaid({ saved: toolChoicesSavedWords(tools.value, held, record.toolOverrides, toolTitlesOf(told), after), reading: false, refusedAs: null });
    }
    if (!carriesTools && moves && hasStoredToolChoices(record.toolOverrides) && answer.kind === "outcome" && answer.outcome.outcome === "done") {
      // A move that named no tool choice, of an agent that stores some: the
      // gateway keeps them as they are. That too is said of the record read
      // after the move, at the digest the move's outcome names, and of no
      // other.
      setToolsSaid({ saved: null, reading: true, refusedAs: null });
      const made = answer.outcome.agents.find((agent) => agent.name === name)?.specDigest;
      const now = await loadRecord.current(name).then((read) => read, () => null);
      const held = now && now.specDigest === made ? now.toolOverrides : null;
      setToolsSaid({ saved: toolChoicesKeptWords(record.toolOverrides, held, toolTitlesOf(told)), reading: false, refusedAs: null });
    }
    if (answer.kind === "refused") {
      // The gateway refused this person: for the agent's tools (a choice
      // the save named, or the stored ones a move or a change of labels
      // would carry), or for the change itself. What the section read of
      // this person and this agent before the save is not known to stand
      // any more, so the section a person has open is read again, here and
      // not at a person's click: what it offers after a refusal is what the
      // gateway says now. The choices the form holds stay the form's, and
      // a section that can no longer send them says so.
      if (toolsReadOutdatedBy(answer.refusal)) toolsField.current?.readAgain();
      // A refusal that names the tool choices shows in the Tools section,
      // at the family it names where it names one, in the console's words
      // for that refusal. Only a save that carried tool choices is refused
      // at them.
      const target = carriesTools ? toolsRefusalTarget("update", answer.refusal.field, tools.value) : null;
      if (target) {
        const detail = refusalDetail(answer.refusal);
        setToolsError({
          sentence: toolsRefusalWords(answer.refusal, { onlyTools, reset, access }) ?? refusalSentence(answer.refusal),
          ...(detail ? { detail } : {}),
          ...(target.unit ? { family: target.unit.id } : {}),
          ...(target.tool?.name ? { tool: target.tool.name } : {}),
        });
        setReview(null);
        sender.setResult(null);
        return;
      }
      // The gateway's own refusal of this person for the agent's tools
      // names no field either. A save that carried tool choices is refused
      // for them: this person may not, or may no longer, change this
      // agent's tools. It is said at the Tools field, where the choices
      // were made, with the gateway's own words as the detail.
      if (carriesTools && toolsAccessRefused(answer.refusal)) {
        const detail = refusalDetail(answer.refusal);
        setToolsError({
          sentence: toolsRefusalWords(answer.refusal, { onlyTools, reset, access }) ?? refusalSentence(answer.refusal),
          ...(detail ? { detail } : {}),
        });
        setReview(null);
        sender.setResult(null);
        return;
      }
      // A move the host's rules deny is refused by its class, with no
      // field: the gateway's refusal of a class names none. It belongs at
      // the field the person changed, and is placed there by that class.
      const deniedMove = moves && answer.refusal.kind === "change_denied" && !answer.refusal.field && answer.refusal.data.change === "profile";
      // So is a change of a label the host's rules decide by, which they
      // refuse with no field: by its class (`authority`), or because only
      // a person's decision sets such a label. It belongs at the Labels
      // field, where the person made it, also where the save carried tool
      // choices beside it. They are not what was refused.
      const deniedLabels = relabels && !answer.refusal.field
        && ((answer.refusal.kind === "change_denied" && answer.refusal.data.change === "authority") || answer.refusal.kind === "authority_field_needs_approval");
      // Where the refusal names the label that needs a person's decision,
      // the sentence names it as one the agent would carry after the save:
      // the gateway names such a label, which may be one the person did
      // not touch, so the sentence gives no advice about it.
      const labelWords = deniedLabels ? labelNeedsDecisionWords(answer.refusal) : null;
      const labelsSaid: Said = labelWords ? { ...saidOf(answer.refusal), sentence: labelWords } : saidOf(answer.refusal);
      // A move or a change of labels of an agent that stores tool choices,
      // which the gateway does not put to a decision for this person, is
      // refused at the member it was sent in. It is said at that field, in
      // the console's sentence for it and not in the kind's own, which
      // speaks of a team with nobody to ask.
      const carriedWords = toolChoicesCarriedRefusalWords(answer.refusal, { relabel: relabels, access });
      const atField = fieldErrorOf("update", answer.refusal);
      const fieldError = (atField && answer.refusal.field && carriedWords ? withSentence(atField, carriedWords) : atField)
        ?? (deniedMove ? { profile: saidOf(answer.refusal) } : deniedLabels ? { labels: labelsSaid } : null);
      if (fieldError) {
        setErrors(fieldError);
        setReview(null);
        sender.setResult(null);
      } else if (carriesTools) {
        // A refusal of the tool choices that names no field of them is the
        // form's own notice, in the console's words where it has them.
        setToolsSaid({ saved: null, reading: false, refusedAs: toolsRefusalWords(answer.refusal, { onlyTools, reset, access }) });
      } else if (hasStoredToolChoices(record.toolOverrides)) {
        // A save that carried no tool choice, of an agent that stores some,
        // refused as a change of tools: the change would have carried the
        // stored choices with it. The notice says that they are the reason.
        // A save that changed the agent's labels, with a move or without
        // one, is said in the labels' sentence: a reset does not settle
        // the change of the labels.
        setToolsSaid({ saved: null, reading: false, refusedAs: toolChoicesCarriedRefusalWords(answer.refusal, { relabel: relabels, access }) });
      }
    }
  };
  const reload = () => {
    setReview(null);
    sender.setResult(null);
    read();
  };
  const open = keepsForm(sender.result);
  const formRef = useFieldErrorFocus(errors, toolsError);
  useFormFeedback(formRef, sender.result);
  const lastField = React.useRef<HTMLElement | null>(null);
  const returning = React.useRef(false);
  React.useLayoutEffect(() => {
    if (review || !returning.current) return;
    returning.current = false;
    const field = lastField.current;
    const target = field?.isConnected && !field.matches(":disabled") ? field : formRef.current;
    target?.focus({ preventScroll: true });
    target?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [review, formRef]);
  const ready = record && draft && directory;
  const failed = loadError ?? directoryError;
  // A profile change is its own change under its own rules: the gateway
  // says what it would get, and a refusal of it shows at the profile. The
  // question is asked of what the save will send: where the form holds
  // tool choices of its own beside the move, of the move and those choices
  // together. A planned refusal that names the tool choices is the Tools
  // section's, in the console's words for it; every other is the profile's.
  const plannedTools = record && draft && toolsDraft && draft.profile !== record.profile && toolChoicesDifferFromStored(record.toolOverrides, toolsDraft)
    ? toolChoicesAsSent(toolsDraft)
    : null;
  const profilePlan = useProfilePlan(api, record, draft?.profile ?? "", plannedTools);
  // Whether the tool choices the plan was asked with are a reset.
  const plannedReset = plannedTools !== null && toolsDraft !== null && !hasToolOverrides(toolsDraft);
  const planned = profilePlan?.kind === "plan" ? planWords(profilePlan.plan) : null;
  const planRefusal = profilePlan?.kind === "refused" ? profilePlan.refusal : null;
  const planToolsTarget = planRefusal && plannedTools ? toolsRefusalTarget("update", planRefusal.field, plannedTools) : null;
  const planToolsDetail = planRefusal && planToolsTarget ? refusalDetail(planRefusal) : null;
  const planToolsError: ToolsFieldError | null = planRefusal && planToolsTarget
    ? {
      sentence: toolsRefusalWords(planRefusal, { onlyTools: false, reset: plannedReset, access: toolsAccess }) ?? refusalSentence(planRefusal),
      ...(planToolsDetail ? { detail: planToolsDetail } : {}),
      ...(planToolsTarget.unit ? { family: planToolsTarget.unit.id } : {}),
      ...(planToolsTarget.tool?.name ? { tool: planToolsTarget.tool.name } : {}),
    }
    : null;
  // The plan of a move that names no tool choice, of an agent that stores
  // some, refused as a change of tools: the stored choices are the reason,
  // and the line at the profile says so before the save.
  const planCarriedWords = planRefusal && !plannedTools && record && hasStoredToolChoices(record.toolOverrides)
    ? toolChoicesCarriedRefusalWords(planRefusal, { access: toolsAccess })
    : null;
  // The plan of a move with tool choices of the form's own (a reset is one), refused as a change of tools with no
  // field of them: the line at the profile says it in the words the save's notice would, before the save.
  const planOwnWords = planRefusal && plannedTools && !planToolsTarget
    ? toolsRefusalWords(planRefusal, { onlyTools: false, reset: plannedReset, access: toolsAccess })
    : null;
  const planSaid = planRefusal && !planToolsTarget ? saidOf(planRefusal) : undefined;
  const planToolsWords = planCarriedWords ?? planOwnWords;
  // A plan the gateway refused this person (their right on the agent's
  // tools, or a change of tools it does not put to a decision for them)
  // says the same of the Tools section a person has open as a refused save
  // does: what it read before no longer stands. It is read again, once
  // for each such answer, and offers what the gateway says now. Nothing
  // was saved, and the choices the form holds stay the form's.
  React.useEffect(() => {
    if (planRefusal && toolsReadOutdatedBy(planRefusal)) toolsField.current?.readAgain();
  }, [planRefusal]);
  // A receipt identifies a saved choice. The active session is verified
  // separately in Details, and a pending decision carries no receipt.
  const receipt = sender.result?.kind === "outcome" && sender.result.outcome.outcome === "done"
    && sender.result.outcome.agents.length === 1 ? sender.result.outcome.agents[0] : undefined;
  const committed = receipt?.name === name && receipt.state === "committed" ? receipt : undefined;
  const onSavedRef = React.useRef(onSaved);
  onSavedRef.current = onSaved;
  React.useEffect(() => {
    if (committed) onSavedRef.current?.(committed);
  }, [committed]);
  const saved = committed ? review?.request.set as Record<string, unknown> | undefined : undefined;
  const modelReceipt = typeof saved?.model === "string" ? `Saved model choice · ${saved.model}`
    : saved?.clear_model || (saved?.profile && record?.modelOverride) ? "Saved model choice · Profile default" : null;
  // Approval can arrive on an automatic refresh. Do not wake a team to
  // check which requested tool choices the host kept.
  const toolReceipt = saved?.tool_overrides && !toolsSaid.reading && !toolsSaid.saved
    ? ["Check Details for saved tool choices and current availability."] : toolsSaid.saved;
  const profileError = errors.profile ?? (planSaid && planToolsWords ? { ...planSaid, sentence: planToolsWords } : planSaid);
  return (
    <form
      ref={formRef}
      className="identity-form identity-form--agent"
      data-testid={`identity-edit:${name}`}
      tabIndex={-1}
      aria-label={`Edit ${displayName}`}
      onSubmit={(event) => {
        event.preventDefault();
        if (open && ready && !sender.busy) void submit();
      }}
    >
      {open ? (
        failed ? (
          <Notice tone="crit" role="alert" testId="identity-load-error">
            <span className="identity-notice__title">{failed.sentence}</span>
            <RefusalDetails detail={failed.detail} />
          </Notice>
        ) : !ready ? (
          <LoadingState label="Loading the agent's record" rows={3} />
        ) : (
          <fieldset
            className="identity-form__inputs"
            hidden={Boolean(review)}
            disabled={sender.busy || Boolean(review)}
            onFocusCapture={(event) => { lastField.current = event.target; }}
          >
            <details className="identity-form__profile">
              <summary>
                <span>Profile</span>
                <strong>{humanizeEnum(draft.profile)}</strong>
                <span className="identity-form__profile-action">Change <KitGlyph name="chevron" /></span>
              </summary>
              <Field field="profile" label="Profile" hint="Changing profile also changes model and tool defaults." error={profileError}>
                {(ids) => (
                  <>
                    <ProfilePicker directory={directory} value={draft.profile} onChange={chooseProfile} verdicts={false} {...ids} />
                    {planned && profilePlan?.kind === "plan" ? (
                      <span className="identity-form__plan" role="status" data-testid="identity-profile-plan" data-plan={profilePlan.plan.outcome}>
                        <StatusPill tone={VERDICT_TONE[planned.tone]} variant="quiet">{planned.label}</StatusPill>
                        <span>{planned.line}</span>
                        {plannedTools ? (
                          <span data-testid="identity-profile-plan-covers">
                            {plannedReset
                              ? "Asked for the move together with the reset of this agent's own tool choices."
                              : "Asked for the move together with the tool choices this form holds."}
                          </span>
                        ) : null}
                      </span>
                    ) : null}
                  </>
                )}
              </Field>
            </details>
            {record.modelChoices !== undefined || record.model || record.modelOverride ? (
              draft.profile === record.profile ? (
                <ModelField
                  choices={record.modelChoices}
                  profileModel={record.profileModel ?? (!record.modelOverride ? record.model : undefined)}
                  value={draft.model ?? ""}
                  saved={record.modelOverride}
                  onChange={(model) => {
                    setModelDropped(false);
                    set("model", "model", model);
                  }}
                  error={errors.model}
                  hint={record.modelChoices === undefined
                    ? "This host does not offer model changes for this agent."
                    : "Only this agent changes. A turn already underway keeps its model."}
                />
              ) : (
                <span className="identity-form__hint">
                  {record.modelOverride
                    ? `Saving clears the model choice (${record.modelOverride}). You can choose another model after the move.`
                    : "Save the profile change before choosing a model for this agent."}
                </span>
              )
            ) : null}
            {modelDropped && <span className="identity-form__hint" role="status">Changing the profile cleared your unsaved model choice.</span>}
            <Field
              field="instructions"
              label="Standing instructions"
              hint="The agent’s charter. New runs can use the changes after delivery. Earlier turns stay intact."
              error={errors.instructions}
            >
              {(ids) => (
                <>
                  {draft.instructions.map((section, index) => (
                    <label key={index} className="identity-form__instruction">
                      {draft.instructions.length > 1 && <span>Section {index + 1}</span>}
                      <textarea
                        className="cc-input"
                        rows={draft.instructions.length > 1 ? 3 : 5}
                        id={index === 0 ? ids.inputId : undefined}
                        value={section}
                        onChange={(event) => set("instructions", "instructions", draft.instructions.map((entry, at) => (at === index ? event.target.value : entry)))}
                        aria-label={draft.instructions.length > 1 ? `Standing instructions, section ${index + 1}` : "Standing instructions"}
                        aria-describedby={ids.describedBy}
                        aria-invalid={ids.invalid || undefined}
                        data-testid={`identity-field:instructions:${index}`}
                      />
                    </label>
                  ))}
                </>
              )}
            </Field>
            {/* The agent's tools, where the gateway serves their read; and its own choices, where the gateway lets the caller. */}
            {api.loadTools ? (
              <AgentToolsField
                loadTools={api.loadTools}
                subject={{ kind: "agent", name, record, profile: draft.profile, visit: toolsVisit }}
                draft={toolsDraft}
                error={toolsError ?? planToolsError ?? undefined}
                dropped={toolsDropped}
                onDraft={(next) => {
                  if (sender.busy || review) return;
                  setToolsDraft(next);
                  // A refusal shown here was of the save before this choice.
                  setToolsError(null);
                  setToolsDropped(false);
                }}
                onSection={setToolsSection}
                onReloadAgent={reload}
                handle={toolsField}
              />
            ) : null}
            <SectionTitle>Identity</SectionTitle>
            <div className="identity-form__grid">
              <Field field="display_name" label="Display name" error={errors.display_name}>
                {(ids) => (
                  <input
                    className="cc-input"
                    id={ids.inputId}
                    value={draft.displayName}
                    onChange={(event) => set("displayName", "display_name", event.target.value)}
                    aria-label="Display name"
                    aria-describedby={ids.describedBy}
                    aria-invalid={ids.invalid || undefined}
                    data-testid="identity-field:display_name"
                  />
                )}
              </Field>
              <GroupField
                value={draft.group ?? ""}
                onChange={(value) => set("group", "group", value)}
                error={errors.group}
                hostGroup={record.labels.console_group?.trim() || null}
              />
            </div>
            <SectionTitle>Connections and startup</SectionTitle>
            <Field field="peers" label="Peers" hint="The agents it can message." error={errors.peers}>
              {(ids) => <PeerPicker directory={directory} value={draft.peers} exclude={name} onChange={(peers) => set("peers", "peers", peers)} describedBy={ids.describedBy} />}
            </Field>
            <Field field="addressability" label="Reachability" error={errors.addressability}>
              {(ids) => (
                <SettingPicker
                  label="Reachability"
                  choices={REACH_CHOICES}
                  value={draft.addressability}
                  onChange={(value) => set("addressability", "addressability", value)}
                  testIdPrefix="identity-addressability"
                  {...ids}
                />
              )}
            </Field>
            <Field
              field="runtime_mode"
              label="How it runs"
              // An update cannot hand the way an agent runs back to its
              // profile, so that choice is listed only for an agent whose
              // record names no way.
              hint={record.runtimeMode ? "It can be changed, not handed back to the profile." : undefined}
              error={errors.runtime_mode}
            >
              {(ids) => (
                <SettingPicker
                  label="How it runs"
                  choices={record.runtimeMode ? RUN_MODE_CHOICES.filter((choice) => choice.value !== "") : RUN_MODE_CHOICES}
                  value={draft.runtimeMode}
                  onChange={(value) => set("runtimeMode", "runtime_mode", value)}
                  testIdPrefix="identity-runtime-mode"
                  {...ids}
                />
              )}
            </Field>
            <details className="identity-form__advanced">
              <summary>Labels and context</summary>
              <Field field="labels" label="Labels" error={errors.labels}>
                {(ids) => (
                  <div className="identity-form__labels" aria-describedby={ids.describedBy}>
                    {draft.labels.map((label, index) => (
                      <div className="identity-form__label-row" key={index}>
                        <input
                          className="cc-input"
                          value={label.key}
                          placeholder="Key"
                          aria-label={`Label ${index + 1} key`}
                          onChange={(event) => set("labels", "labels", draft.labels.map((entry, at) => (at === index ? { ...entry, key: event.target.value } : entry)))}
                          data-testid={`identity-label-key:${index}`}
                        />
                        <input
                          className="cc-input"
                          value={label.value}
                          placeholder="Value"
                          aria-label={`Label ${index + 1} value`}
                          onChange={(event) => set("labels", "labels", draft.labels.map((entry, at) => (at === index ? { ...entry, value: event.target.value } : entry)))}
                          data-testid={`identity-label-value:${index}`}
                        />
                        <Button size="sm" variant="ghost" onClick={() => set("labels", "labels", draft.labels.filter((_, at) => at !== index))} data-testid={`identity-label-remove:${index}`}>
                          Remove
                        </Button>
                      </div>
                    ))}
                    <Button size="sm" onClick={() => set("labels", "labels", [...draft.labels, { key: "", value: "" }])} data-testid="identity-label-add">
                      Add a label
                    </Button>
                  </div>
                )}
              </Field>
              <Field field="context" label="Context" hint="Optional, as JSON. Descriptive only; it is replaced whole and gives the agent no permission." error={errors.context}>
                {(ids) => (
                  <textarea
                    className="cc-input identity-form__code"
                    rows={4}
                    id={ids.inputId}
                    value={draft.context}
                    onChange={(event) => set("context", "context", event.target.value)}
                    aria-label="Context"
                    aria-describedby={ids.describedBy}
                    aria-invalid={ids.invalid || undefined}
                    spellCheck={false}
                    data-testid="identity-field:context"
                  />
                )}
              </Field>
            </details>
          </fieldset>
        )
      ) : null}
      {open && review && record && (
        <AgentChangeReview
          record={record}
          review={review}
          plan={api.plan}
          destinationModel={directory?.profiles.find((profile) => profile.profile === draft?.profile)?.model}
        />
      )}
      {sender.result ? (
        <IdentityResultNotice
          change="update"
          result={sender.result}
          name={displayName}
          busy={sender.busy}
          onRetry={review ? () => void submit() : undefined}
          onWithdraw={() => void sender.withdraw()}
          onReload={reload}
          refusedAs={toolsSaid.refusedAs}
          savedLines={modelReceipt
            ? [`${modelReceipt}. Check Details for the model in use.`, ...(toolReceipt ?? [])]
            : toolReceipt}
          savedReading={toolsSaid.reading ? TOOL_CHOICES_SAVED_READING : null}
        />
      ) : null}
      <div className="cc-btn-row identity-form__actions">
        {open && !failed ? (
          review ? (
            <>
              <Button type="submit" variant="primary" disabled={sender.busy} data-testid="identity-submit">
                {sender.busy ? "Saving…" : "Save changes"}
              </Button>
              <Button disabled={sender.busy} onClick={() => {
                returning.current = true;
                setReview(null);
              }} data-testid="identity-back">Back to edit</Button>
            </>
          ) : (
            <Button type="submit" variant="primary" disabled={!ready || sender.busy} data-testid="identity-review">
              Review changes
            </Button>
          )
        ) : null}
        {committed && onDetails && (
          <Button icon={<KitGlyph name="open" />} onClick={onDetails} data-testid="identity-open-details">Open Details</Button>
        )}
        <Button variant="ghost" disabled={sender.busy} onClick={onClose} data-testid="identity-cancel">{open ? "Cancel" : "Close"}</Button>
      </div>
    </form>
  );
}

/**
 * The confirmation of a change of one agent as a whole: archive, unarchive
 * or remove. It names the agent as people know it and says what happens;
 * a removal says that the name can never be used again and, for an agent
 * that is not archived, that archive is the reversible choice.
 *
 * When it opens it reads the agent's record once, for its spec digest, and
 * asks the gateway what the change would take with it (`meta/identity/plan`,
 * which changes nothing): where the plan lists schedules, the question says
 * what will become of them, by name. A read or a plan that fails is not
 * said, and the question then says nothing of schedules. Confirm sends the
 * change at the digest read when the dialog opened (it reads the record
 * itself where that read failed); trying again sends that request.
 */
export function AgentChangeConfirm({
  api,
  change,
  name,
  displayName,
  waiting,
  archived,
  onClose,
  onArchiveInstead,
}: {
  api: IdentityChangesApi;
  change: "archive" | "unarchive" | "remove";
  name: string;
  displayName: string;
  /** The agent still waits for its host: it never started. */
  waiting?: boolean;
  /** The agent is archived already: it left the team at its archive. */
  archived?: boolean;
  onClose: () => void;
  /** Offered beside a removal when the viewer may archive the agent. */
  onArchiveInstead?: () => void;
}): React.JSX.Element {
  const words = agentChangeConfirmWords(change, displayName, { waiting, archived });
  const sender = useChangeSender(api, change, displayName);
  const request = React.useRef<Record<string, unknown> | null>(null);
  const [reading, setReading] = React.useState(false);
  // What the plan says the change will do to the agent's schedules, in words.
  const [schedules, setSchedules] = React.useState<string | null>(null);
  // Counts up at Read it again: the record and the plan are read again.
  const [asked, setAsked] = React.useState(0);
  // The read of the record the dialog makes when it opens, while Confirm
  // has not taken it: the request it read, or null where it read none.
  const opening = React.useRef<Promise<Record<string, unknown> | null> | null>(null);
  const loadRecord = React.useRef(api.loadRecord);
  loadRecord.current = api.loadRecord;
  const plan = React.useRef(api.plan);
  plan.current = api.plan;
  const questionId = React.useId();
  const consequenceId = React.useId();
  React.useEffect(() => {
    setSchedules(null);
    opening.current = null;
    // An agent that waits for its host never started and no schedule
    // targets it: nothing is read for it before Confirm.
    if (waiting) return undefined;
    let active = true;
    const read = loadRecord.current(name).then(
      (record) => {
        if (!active) return null;
        request.current = agentRefRequest(record);
        return request.current;
      },
      // A read that fails here is not said: Confirm reads the record itself,
      // and says so when it cannot.
      () => null,
    );
    opening.current = read;
    void read.then(async (asks) => {
      if (!asks) return;
      // A plan that is not answered, is refused or says nothing of schedules
      // leaves the question without a word of them: the gateway judges the
      // change when it is sent.
      let answer: IdentityPlanResult;
      try {
        answer = await plan.current(change, asks);
      } catch {
        return;
      }
      if (active && answer.kind === "plan") setSchedules(plannedSchedulesWords(answer.plan.schedules));
    });
    return () => { active = false; };
  }, [name, change, waiting, asked]);
  const confirm = async () => {
    if (!request.current) {
      setReading(true);
      try {
        // The read made when the dialog opened may not have ended: Confirm
        // waits for it, so that the record is not read twice. Where it read
        // nothing, or none was made, the record is read now.
        const opened = opening.current;
        opening.current = null;
        request.current = (opened ? await opened : null) ?? agentRefRequest(await api.loadRecord(name));
      } catch (error) {
        // The record could not be read, so no change was sent.
        const said = readFailure(error);
        sender.setResult({ kind: "note", message: said.sentence, detail: said.detail, alert: true });
        return;
      } finally {
        setReading(false);
      }
    }
    await sender.send(request.current);
  };
  const reload = () => {
    // The agent changed since it was read: a new read is a new request.
    request.current = null;
    sender.setResult(null);
    // The record is read again now, and the plan asked again: the question
    // says what the change will do to the agent as it is.
    setAsked((count) => count + 1);
  };
  const busy = reading || sender.busy;
  const open = keepsForm(sender.result);
  // The dialog of a lifecycle confirmation: focus on the safe choice, Tab
  // kept inside, Escape and a click outside leave it (not while the change
  // is being sent: its answer must be seen), focus back to what opened it.
  const { rootRef, cancelRef, onKeyDown } = useConfirmDialog(onClose, busy);
  // Both Confirm and Try again can disappear on a reply. Keep focus
  // inside the dialog even when the previous reply was already an outcome.
  // Leave the reader on a control that survived the update.
  React.useLayoutEffect(() => {
    const root = rootRef.current;
    if (!open && root && !root.contains(root.ownerDocument.activeElement)) {
      cancelRef.current?.focus({ preventScroll: true });
    }
  }, [open, busy, sender.result, rootRef, cancelRef]);
  return (
    <div
      ref={rootRef}
      role="alertdialog"
      aria-modal="true"
      aria-labelledby={open ? questionId : undefined}
      aria-describedby={open ? consequenceId : undefined}
      aria-label={open ? undefined : `${CHANGE_WORDS[change]} ${displayName}`}
      className="lifecycle-confirm identity-confirm"
      data-action={change}
      data-testid={`identity-confirm:${name}:${change}`}
      onKeyDown={onKeyDown}
    >
      {open ? (
        <>
          <p className="lifecycle-confirm__question" id={questionId}>
            <KitGlyph name={change === "remove" ? "warning" : change === "archive" ? "clock" : "refresh"} />
            {words.question}
          </p>
          <p className="lifecycle-confirm__consequence" id={consequenceId}>
            {words.consequence}
            {schedules ? (
              // Part of what the dialog is described by, on a line of its own.
              <>{" "}<span className="identity-confirm__schedules" data-testid="identity-confirm-schedules">{schedules}</span></>
            ) : null}
          </p>
        </>
      ) : null}
      {sender.result ? (
        <IdentityResultNotice
          change={change}
          result={sender.result}
          name={displayName}
          busy={busy}
          onRetry={() => void confirm()}
          onWithdraw={() => void sender.withdraw()}
          onReload={reload}
        />
      ) : null}
      <div className="cc-btn-row lifecycle-confirm__actions">
        {open ? (
          <Button variant={change === "remove" ? "danger" : "primary"} disabled={busy} onClick={() => void confirm()} data-testid="identity-confirm-yes">
            {words.confirm}
          </Button>
        ) : null}
        {open && change === "remove" && onArchiveInstead ? (
          <Button disabled={busy} onClick={onArchiveInstead} data-testid="identity-confirm-archive-instead">Archive instead</Button>
        ) : null}
        <Button ref={cancelRef} disabled={busy} variant={open ? "default" : "ghost"} onClick={onClose} data-testid="identity-confirm-cancel">{open ? "Cancel" : "Close"}</Button>
      </div>
    </div>
  );
}

/** The change of an agent a panel has open. */
export type OpenAgentChange = "edit" | "archive" | "unarchive" | "remove";

/** The form or confirmation of the change a panel has open. */
export function AgentChangePanel({
  api,
  onSaved,
  onDetails,
  change,
  name,
  displayName,
  controls,
  waiting,
  archived,
  onClose,
  onSwitch,
}: {
  api: IdentityChangesApi;
  change: OpenAgentChange;
  onSaved?: (outcome: AgentOutcome) => void;
  onDetails?: () => void;
  name: string;
  displayName: string;
  controls: Pick<AgentIdentityControls, "archive">;
  /** The agent still waits for its host: it never started. */
  waiting?: boolean;
  /** The agent is archived already: it left the team at its archive. */
  archived?: boolean;
  onClose: () => void;
  onSwitch: (change: OpenAgentChange) => void;
}): React.JSX.Element {
  if (change === "edit") return <EditAgentForm api={api} onSaved={onSaved} onDetails={onDetails} name={name} displayName={displayName} onClose={onClose} />;
  return (
    <AgentChangeConfirm
      // A switch from Remove to Archive is another action: a new request.
      key={change}
      api={api}
      change={change}
      name={name}
      displayName={displayName}
      waiting={waiting}
      archived={archived}
      onClose={onClose}
      onArchiveInstead={change === "remove" && controls.archive ? () => onSwitch("archive") : undefined}
    />
  );
}

/** The buttons that open a change of one agent: only those the gateway
 * offers this viewer for this agent. */
export function AgentChangeButtons({
  controls,
  open,
  onOpen,
  testIdPrefix,
}: {
  controls: AgentIdentityControls;
  open: OpenAgentChange | null;
  onOpen: (change: OpenAgentChange) => void;
  testIdPrefix: string;
}): React.JSX.Element | null {
  if (!controls.edit && !controls.archive && !controls.remove) return null;
  return (
    <div className="cc-btn-row identity-record-actions" role="group" aria-label="Agent record">
      {controls.edit ? (
        <Button size="sm" icon={<KitGlyph name="lanes" />} aria-expanded={open === "edit"} onClick={() => onOpen("edit")} data-testid={`${testIdPrefix}:edit`}>Edit</Button>
      ) : null}
      {controls.archive ? (
        <Button size="sm" aria-expanded={open === "archive"} onClick={() => onOpen("archive")} data-testid={`${testIdPrefix}:archive`}>Archive</Button>
      ) : null}
      {controls.remove ? (
        <Button size="sm" variant="danger" aria-expanded={open === "remove"} onClick={() => onOpen("remove")} data-testid={`${testIdPrefix}:remove`}>Remove</Button>
      ) : null}
    </div>
  );
}

/**
 * The agents without a member, which the roster's own rows do not hold:
 * the archived ones, each by its name as people know it, with Unarchive and
 * Remove where the gateway offers them; and those that still wait for
 * their host's preparation, by name, with their state in words and no
 * control (nothing can be done with one yet).
 *
 * They are read when the person opens them: the roster shows the control
 * alone, without a count, and reads nothing for it. An open list is read
 * again after a change this page made, and when it is closed and opened
 * again; the roster's own reads do not read it.
 */
export function ArchivedAgents({
  api,
  onOpen,
}: {
  api: IdentityChangesApi;
  /** Opens the change of an archived agent. */
  onOpen: (agent: AgentSummary, change: "unarchive" | "remove") => void;
}): React.JSX.Element {
  const [open, setOpen] = React.useState(false);
  const [agents, setAgents] = React.useState<AgentSummary[] | null>(null);
  const [error, setError] = React.useState<Said | null>(null);
  const load = React.useRef(api.loadOffRoster);
  load.current = api.loadOffRoster;
  const listId = React.useId();
  React.useEffect(() => {
    if (!open) return undefined;
    let active = true;
    load.current().then(
      (value) => {
        if (!active) return;
        setAgents(value);
        setError(null);
      },
      (failure) => { if (active) setError(readFailure(failure)); },
    );
    return () => { active = false; };
  }, [open, api.revision]);
  const controls = archivedAgentControls(api.flags);
  // An agent that waits can be given up where the launch offers removals:
  // the gateway judges the removal when it is sent, as for an archived one.
  const canGiveUp = controls.remove;
  const toggle = () => {
    // A closed list keeps nothing: opening it reads it.
    if (open) {
      setAgents(null);
      setError(null);
    }
    setOpen(!open);
  };
  const waiting = (agents ?? []).filter(waitsForItsHost);
  const archived = (agents ?? []).filter((agent) => agent.archived);
  return (
    <div className="identity-archived">
      <Button size="sm" variant="ghost" aria-expanded={open} aria-controls={open ? listId : undefined} onClick={toggle} data-testid="roster-archived-open">
        <KitGlyph name="chevron" />Archived and waiting agents
      </Button>
      {open ? (
        <section className="identity-archived__section" id={listId} aria-label="Archived and waiting agents" data-testid="roster-archived">
          {error ? (
            <Notice tone="crit" role="alert" testId="roster-archived-error">
              <span className="identity-notice__title">The archived and waiting agents could not be read.</span>
              <span className="identity-notice__line">{error.sentence}</span>
              <RefusalDetails detail={error.detail} />
            </Notice>
          ) : agents === null ? (
            <LoadingState label="Loading the archived and waiting agents" rows={2} />
          ) : waiting.length + archived.length === 0 ? (
            <span className="identity-form__hint">No archived agents, and none that waits for its host.</span>
          ) : (
            <>
              {waiting.length ? (
                <>
                  <div className="roster__group-head">Waiting for their host <span className="cc-count">{waiting.length}</span></div>
                  <ul className="identity-archived__list">
                    {waiting.map((agent) => (
                      // It has no member yet, so nothing can be done with
                      // it but to give it up: where the launch offers
                      // removals, Remove is its one control. It joins the
                      // roster when its host is done.
                      <li key={agent.name} className="identity-archived__row" data-testid={`roster-waiting:${agent.name}`}>
                        <span className="identity-archived__name" title={agent.name}>{agentShownName(agent)}</span>
                        <span className="identity-archived__meta">{humanizeEnum(agent.profile)}</span>
                        <span className="cc-btn-row identity-archived__actions">
                          <StatusPill tone="warn" variant="quiet">Waiting for its host</StatusPill>
                          {canGiveUp ? (
                            <Button size="sm" variant="danger" onClick={() => onOpen(agent, "remove")} data-testid={`roster-waiting-action:${agent.name}:remove`}>
                              Remove
                            </Button>
                          ) : null}
                        </span>
                      </li>
                    ))}
                  </ul>
                  <span className="identity-form__hint identity-archived__hint">
                    Its host is still preparing it. It joins the roster when that ends.
                  </span>
                </>
              ) : null}
              {archived.length ? (
                <>
                  <div className="roster__group-head">Archived <span className="cc-count">{archived.length}</span></div>
                  <ul className="identity-archived__list">
                    {archived.map((agent) => (
                      <li key={agent.name} className="identity-archived__row" data-testid={`roster-archived:${agent.name}`}>
                        <span className="identity-archived__name" title={agent.name}>{agentShownName(agent)}</span>
                        <span className="identity-archived__meta">{humanizeEnum(agent.profile)}</span>
                        <span className="cc-btn-row identity-archived__actions">
                          {controls.unarchive ? (
                            <Button size="sm" onClick={() => onOpen(agent, "unarchive")} data-testid={`roster-archived-action:${agent.name}:unarchive`}>
                              Unarchive
                            </Button>
                          ) : null}
                          {controls.remove ? (
                            <Button size="sm" variant="danger" onClick={() => onOpen(agent, "remove")} data-testid={`roster-archived-action:${agent.name}:remove`}>
                              Remove
                            </Button>
                          ) : null}
                        </span>
                      </li>
                    ))}
                  </ul>
                </>
              ) : null}
            </>
          )}
        </section>
      ) : null}
    </div>
  );
}

const CHANGE_WORDS: Record<IdentityChangeKind, string> = {
  create: "New agent",
  update: "Edit",
  archive: "Archive",
  unarchive: "Unarchive",
  remove: "Remove",
};

/** This page's requests that wait for a person's decision, each with when
 * the decision closes and its withdrawal. */
export function PendingIdentityRequests({ api }: { api: IdentityChangesApi }): React.JSX.Element | null {
  const [busy, setBusy] = React.useState("");
  const [error, setError] = React.useState<Said | null>(null);
  if (api.pending.length === 0 && !error) return null;
  const withdraw = async (requestId: string) => {
    setBusy(requestId);
    setError(null);
    const answer = await api.withdraw(requestId);
    setBusy("");
    if (answer.kind === "refused") setError(saidOf(answer.refusal));
    else if (answer.kind === "failed") setError({ sentence: "The console got no answer. The request may still be open.", detail: answer.message });
  };
  return (
    <section className="identity-pending" aria-label="Requests waiting for approval" data-testid="identity-pending">
      {api.pending.map((entry) => (
        <Notice
          key={entry.requestId}
          tone="warn"
          role="status"
          className="identity-notice"
          testId={`identity-pending:${entry.name}`}
          action={<Button size="sm" disabled={busy === entry.requestId} onClick={() => void withdraw(entry.requestId)} data-testid={`identity-pending-withdraw:${entry.name}`}>Withdraw request</Button>}
        >
          <span className="identity-notice__title">{CHANGE_WORDS[entry.change]}: {entry.name} is waiting for a person's approval</span>
          <span className="identity-notice__line">
            Nothing has changed yet. It is waiting for approval until {formatAbsoluteTime(entry.deadlineMs)} (<Countdown to={entry.deadlineMs} />).
          </span>
        </Notice>
      ))}
      {error ? (
        <Notice tone="crit" role="alert" testId="identity-pending-error">
          <span className="identity-notice__title">{error.sentence}</span>
          <RefusalDetails detail={error.detail} />
        </Notice>
      ) : null}
    </section>
  );
}

/**
 * Who asked for an agent and when, and how it runs, as its record says: a
 * record, not a mark on the agent. The spec digest and revision stay in
 * Technical details.
 */
export function AgentRecordFacts({
  load,
  agent,
  name,
  refreshToken,
}: {
  agent?: ConsoleAgent;
  /** Reads the agent's record. */
  load: (name: string) => Promise<AgentRecord>;
  name: string;
  /** Reads the record again when it changes. */
  refreshToken?: unknown;
}): React.JSX.Element | null {
  const [record, setRecord] = React.useState<AgentRecord | null>(null);
  const loadRef = React.useRef(load);
  loadRef.current = load;
  React.useEffect(() => {
    let active = true;
    // An agent without a readable record shows none.
    loadRef.current(name).then((value) => { if (active) setRecord(value); }, () => { if (active) setRecord(null); });
    return () => { active = false; };
  }, [name, refreshToken]);
  if (!record) return null;
  const provenance = record.provenance;
  const requester = provenance ? requesterWords(provenance, principalName) : null;
  return (
    <section className="cc-section identity-record" data-testid={`inspect-record:${name}`} aria-label="Record">
      <div className="cc-section-head"><h3 className="cc-section-head__label">Record</h3></div>
      <div className="cc-section__content cc-section__content--padded">
        <KeyValueList
          items={[
            requester
              ? {
                  label: "Asked for by",
                  value: requester.kind === "agent"
                    ? <AgentName id={requester.identity} link />
                    : requester.kind === "person"
                      ? requester.name
                      : requester.words,
                }
              : null,
            provenance ? { label: "When", value: <time dateTime={new Date(provenance.atMs).toISOString()}>{formatAbsoluteTime(provenance.atMs)}</time> } : null,
            provenance?.consentForm ? { label: "Consent", value: consentWords(provenance.consentForm) } : null,
            record.model ? {
              label: "Configured model",
              value: `${record.model} (${record.modelOverride ? "Agent override" : "Profile default"})`,
            } : null,
            // How the agent runs, as its record says; who reaches it is
            // the status's word, in the pane's overview.
            { label: "How it runs", value: runModeWords(record.runtimeMode) },
            record.presentationGroup ? { label: "Group", value: record.presentationGroup } : null,
            record.openOperations.length
              ? { label: "Open requests", value: `${record.openOperations.length} waiting` }
              : null,
          ]}
        />
        {agent ? <InstructionFacts agent={agent} record={record} /> : null}
        <TechnicalDetails
          items={[
            { label: "Name", value: record.name },
            { label: "Spec digest", value: record.specDigest },
            typeof record.specRevision === "number" ? { label: "Spec revision", value: record.specRevision } : null,
            // What is open for the agent, by id: the count is the record's
            // own line above.
            ...record.openOperations.map((operationId) => ({ label: "Open operation", value: operationId })),
          ]}
        />
      </div>
    </section>
  );
}
