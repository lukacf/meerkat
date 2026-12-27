import React from "react";
import {
  Button, KeyValueList, Notice, SegmentedControl, SelectField, humanizeEnum,
} from "../../../packages/console-components/src/panel-kit";
import { useModalDialog } from "../../../packages/console-components/src/panel-kit/use-modal-dialog";
import {
  findDecisionGrant, type DecisionCreate, type DecisionEdit, type DecisionLedgerGrant,
  type DecisionLedgerPanelProps, type DecisionLedgerRow,
} from "../lib/decision-ledger";
import { GrantPicker, GrantTerms } from "./DecisionLedgerTerms";
import "./DecisionLedgerForm.css";

type Props = Pick<DecisionLedgerPanelProps,
  "teamName" | "grants" | "error" | "onCreate" | "onUpdate" | "canClaim" | "canRelease" | "onClaim" | "onRelease"
> & {
  row: DecisionLedgerRow | null;
  copyFrom?: DecisionLedgerRow;
  releaseOnly?: boolean;
  blocked: boolean;
  stale?: boolean;
  onClose(): void;
};

type Review = { grant?: DecisionLedgerGrant } & (
  { action: "update"; row: DecisionLedgerRow; input: DecisionEdit }
  | { action: "create"; row: null; input: DecisionCreate }
);
type Claim = "claim" | "release";
type Exception = { text: string; work?: string };
type Target = "work" | "responsibility";

// WorkGraph limits reader text by UTF-8 bytes, not by the browser's UTF-16 length.
const utf8 = new TextEncoder();
const bytes = (text: string) => utf8.encode(text).length;
const hasControl = (text: string) => /\p{Cc}/u.test(text);
const validInteger = (value: string) => /^\d+$/.test(value) && Number.isSafeInteger(Number(value));
function textError(text: string, limit: number, missing?: string) {
  if (!text.trim()) return missing;
  const length = bytes(text);
  if (length > limit) return `Use at most ${limit} UTF-8 bytes. This text uses ${length}.`;
}

function Field({ label, value, onChange, error, hint, rows, optional, numeric, readOnly }: {
  label: string;
  value: string;
  onChange(value: string): void;
  error?: string;
  hint?: string;
  rows?: number;
  optional?: boolean;
  numeric?: boolean;
  readOnly?: boolean;
}) {
  const id = React.useId();
  const props = {
    id, value, readOnly, required: !optional, className: "cc-input",
    "aria-describedby": error || hint ? id + "-note" : undefined,
    "aria-invalid": !!error,
    onChange: (event: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => onChange(event.target.value),
  };
  return (
    <div className="decision-form__field">
      <label htmlFor={id}>{label}{optional && <span> (optional)</span>}</label>
      {rows ? <textarea {...props} rows={rows} /> :
        <input {...props} inputMode={numeric ? "numeric" : "text"} spellCheck={false} />}
      {(error || hint) && <small id={id + "-note"} className={error ? "decision-form__error" : ""}>{error || hint}</small>}
    </div>
  );
}

function DecisionReview({ review, copied }: { review: Review; copied: boolean }) {
  const { row, input } = review;
  return (
    <KeyValueList items={[
      "work_id" in input && { label: "Work ID", value: input.work_id },
      !copied && "responsibility_id" in input && { label: "Responsibility", value: input.responsibility_id },
      !copied && "expected_version" in input && { label: "Revision", value: input.expected_version },
      !copied && "scope" in input && { label: "Scope", value: input.scope.join("\n") },
      "question" in input && { label: "Question", value: input.question },
      { label: "Verdict", value: humanizeEnum(input.verdict) },
      { label: "Statement", value: input.statement },
      { label: "Reason", value: input.reason || (row?.reason ? "Remove previous reason" : "None") },
      ...(input.exceptions?.length
        ? input.exceptions.map(({ text, work }, index) => ({
          label: `Exception ${index + 1}`, value: work ? <><strong>{work}</strong><br />{text}</> : text,
        }))
        : [{ label: "Exceptions", value: row?.exceptions.length ? "Remove all previous exceptions" : "None" }]),
    ]} />
  );
}

export function DecisionLedgerForm({
  teamName, grants, row, copyFrom, releaseOnly, blocked, stale, error, onCreate, onUpdate,
  canClaim, canRelease, onClaim, onRelease, onClose,
}: Props) {
  // Pin the source at opening. A later read must never retarget an existing draft.
  const [copy] = React.useState(copyFrom);
  const source = row ?? copy;
  const changed = stale || (copy && (copyFrom?.can_create !== true || copyFrom.responsibility !== copy.responsibility
    || copyFrom.id !== copy.id || copyFrom.version !== copy.version || copyFrom.work !== copy.work));
  const title = React.useId();
  const verdictNote = React.useId();
  const heading = React.useRef<HTMLHeadingElement>(null);
  const dialog = useModalDialog(heading);
  const focusException = React.useRef<number | null>(null);
  const [target, setTarget] = React.useState<Target>("work");
  const [work, setWork] = React.useState("");
  const [claim, setClaim] = React.useState<Claim | null>(releaseOnly ? "release" : null);
  const [workRevision, setWorkRevision] = React.useState("");
  const [lease, setLease] = React.useState("600");
  const [receipt, setReceipt] = React.useState("");
  const [responsibility, setResponsibility] = React.useState("");
  const [revision, setRevision] = React.useState("");
  const [topics, setTopics] = React.useState("");
  const [question, setQuestion] = React.useState(copy?.question ?? "");
  const [verdict, setVerdict] = React.useState(source?.verdict ?? "");
  const [statement, setStatement] = React.useState(source?.statement ?? "");
  const [reason, setReason] = React.useState(source?.reason ?? "");
  const [exceptions, setExceptions] = React.useState<Exception[]>(source?.exceptions ?? []);
  const [attempt, setAttempt] = React.useState(0);
  const [review, setReview] = React.useState<Review | null>(null);
  const [checkedTerms, setCheckedTerms] = React.useState(false);
  const [sending, setSending] = React.useState(false);
  const [failed, setFailed] = React.useState(false);

  // A topic may contain commas. Only a new line separates two names.
  const scope = copy?.scope ?? [...new Set(topics.split("\n").filter(Boolean))];
  const byWork = !copy && target === "work";
  const id = byWork ? work.trim() : copy?.responsibility ?? responsibility;
  const grant = grants && findDecisionGrant(grants, source ?? {
    ...(byWork ? { work: id } : { responsibility: id }), scope,
  });
  const workGrant = !source && byWork ? grants?.find(choice => choice.work === id) : undefined;
  const picked = grant && grant.scope.length === scope.length && (byWork
    ? !grant.responsibility
    : grant.responsibility_version === Number(revision));
  const affected = row?.affects ?? (copy ? [copy.work] : byWork ? [id] : grant ? [grant.work] : null);
  const version = copy ? String(copy.version) : revision;
  const invalidId = !id ? "Enter an ID." :
    hasControl(id) || (!byWork && id.trim() !== id) ? "Remove extra spaces or control characters." :
      !byWork && bytes(id) > 256 ? "Use at most 256 UTF-8 bytes." : undefined;
  const invalidRevision = !validInteger(claim ? workRevision : version)
    ? "Enter the current revision as a whole number."
    : claim === "claim" && workGrant && Number(workRevision) !== workGrant.revision
      ? `Use the listed work revision ${workGrant.revision} or refresh the ledger.` : undefined;
  const invalidLease = claim === "claim" && (!validInteger(lease) || Number(lease) < 1 || Number(lease) > 31536000)
    ? "Enter a duration from 1 to 31536000 seconds." : undefined;
  const invalidScope = !scope.length || scope.length > 32 ? "Enter between 1 and 32 topics." :
    scope.some(topic => topic.trim() !== topic || hasControl(topic) || bytes(topic) > 256)
      ? "Each topic can use up to 256 UTF-8 bytes. Remove surrounding spaces and control characters." : undefined;
  const invalidQuestion = textError(question, 16384, "Enter the question this decision answers.");
  const invalidStatement = textError(statement, 16384, "State the decision.");
  const invalidReason = textError(reason, 4096);
  const validVerdict = verdict === "approved" || verdict === "rejected";
  const exceptionErrors = exceptions.map(item => ({
    text: textError(item.text, 4096, "Describe this exception or remove it."),
    work: item.work?.trim() && (hasControl(item.work) ||
      (affected && !affected.includes(item.work.trim())))
      ? "Use an affected work ID or leave this blank." : undefined,
  }));
  const invalid = (!row && (invalidId || (!byWork && invalidRevision) || invalidScope || invalidQuestion))
    || invalidStatement || invalidReason || exceptionErrors.some(item => item.text || item.work);
  const unchanged = row && row.verdict === verdict && row.statement === statement && (row.reason ?? "") === reason
    && row.exceptions.length === exceptions.length && exceptions.every((item, i) =>
      item.text === row.exceptions[i].text && (item.work ?? "") === (row.exceptions[i].work ?? ""));
  const invalidCopy = copy && (invalidId || invalidRevision || invalidScope || !copy.work.trim());
  // A new set of terms requires fresh review, even if the same work ID
  // and topics still appear. Never switch authority under a confirmation.
  const grantChanged = review && (review.grant?.grant_revision !== grant?.grant_revision ||
    review.grant?.duration !== grant?.duration || review.grant?.subject !== grant?.subject);
  const grantProblem = grantChanged ? "The host grant changed. Go back to edit and review its current terms."
    : grants && !grant && (source || (id && scope.length) || attempt || !grants.length)
      ? "No current grant covers this target and scope. Check the work and topics or refresh the ledger."
    : grant && !source && byWork && grant.responsibility
      ? "This work has a responsibility. Choose its grant above to use the current revision."
    : grant && !source && byWork && grant.claim !== "held_by_you"
      ? grant.claim === "available" ? "Claim this work as decider before recording a decision." : "This work is unavailable to claim."
    : grant?.responsibility_version != null && (!byWork || source) &&
        grant.responsibility_version !== (source?.version ?? Number(version))
      ? "The responsibility revision changed. Refresh and check the current revision."
    : undefined;
  const disabled = blocked || changed || !!invalidCopy || sending || !!unchanged
    || (claim === "claim" && !canClaim) || (claim === "release" && !canRelease);

  React.useLayoutEffect(() => {
    if (attempt) dialog.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
  }, [attempt, dialog]);
  React.useLayoutEffect(() => {
    heading.current?.focus();
    if (dialog.current) dialog.current.scrollTop = 0;
  }, [review, claim, dialog]);

  React.useLayoutEffect(() => {
    const index = focusException.current;
    if (index === null) return;
    const next = dialog.current?.querySelectorAll<HTMLTextAreaElement>(".decision-form__exception textarea")[index];
    (next ?? dialog.current?.querySelector<HTMLButtonElement>(".decision-form__add"))?.focus();
    focusException.current = null;
  }, [exceptions, dialog]);

  function changeWork(value: string) {
    setWork(value);
    setReceipt("");
    setWorkRevision("");
  }

  function selectGrant(choice: DecisionLedgerGrant) {
    changeWork(choice.work);
    setWorkRevision(String(choice.revision));
    setTarget(choice.responsibility ? "responsibility" : "work");
    setResponsibility(choice.responsibility ?? "");
    setRevision(choice.responsibility_version == null ? "" : String(choice.responsibility_version));
    setTopics(choice.scope.join("\n"));
    setAttempt(0);
  }

  function showClaim(action: Claim | null) {
    if (action && workGrant && !workRevision) setWorkRevision(String(workGrant.revision));
    setAttempt(0);
    setFailed(false);
    setClaim(action);
  }

  function cancel() {
    if (sending) return;
    if (claim && !releaseOnly) showClaim(null);
    else onClose();
  }

  // A claim changes the work item immediately, independently of this draft.
  async function changeClaim() {
    if (!claim || disabled) return;
    if (invalidId || invalidRevision || invalidLease) {
      setAttempt(n => n + 1);
      return;
    }
    setSending(true);
    setFailed(false);
    try {
      const next = claim === "claim"
        ? await onClaim(id, Number(workRevision), Number(lease))
        : await onRelease(id, Number(workRevision));
      if (next === null) {
        setFailed(true);
        return;
      }
      setWorkRevision(String(next));
      setReceipt(claim === "claim"
        ? `Claimed ${id} as decider for ${lease} seconds. Work revision ${next}.`
        : `Released the claim on ${id}. Work revision ${next}.`);
      showClaim(null);
    } catch {
      setFailed(true);
    } finally {
      setSending(false);
    }
  }

  function prepare() {
    if (disabled || releaseOnly) return;
    if (invalid || !validVerdict || grantProblem || (grants && !grant)) {
      setAttempt(n => n + 1);
      return;
    }
    const input: DecisionEdit = {
      verdict, statement,
      ...(reason.trim() ? { reason } : {}),
      exceptions: exceptions.map(({ text, work }) => work?.trim() ? { text, work: work.trim() } : { text }),
    };
    setFailed(false);
    setCheckedTerms(false);
    if (row) setReview({ action: "update", row, input, grant });
    else setReview({ action: "create", row: null, grant, input: {
      ...input, question, scope,
      ...(byWork ? { work_id: id } : { responsibility_id: id, expected_version: Number(version) }),
    } });
  }

  async function confirm() {
    if (!review || disabled || grantProblem || (review.grant && !checkedTerms)) return;
    setSending(true);
    setFailed(false);
    try {
      const saved = review.action === "create"
        ? await (review.grant ? onCreate(review.input, review.grant) : onCreate(review.input))
        : await (review.grant ? onUpdate(review.row, review.input, review.grant) : onUpdate(review.row, review.input));
      if (saved) onClose();
      else setFailed(true);
    } catch {
      setFailed(true);
    } finally {
      setSending(false);
    }
  }

  return (
    <dialog className="console-confirm decision-form" ref={dialog} aria-labelledby={title}
      onCancel={event => { event.preventDefault(); cancel(); }}
      onKeyDown={event => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
        event.stopPropagation();
        event.preventDefault();
        cancel();
      }}>
      <h3 id={title} tabIndex={-1} ref={heading}>
        {claim === "claim" ? "Claim work as decider" : claim === "release" ? "Release claim"
          : releaseOnly ? "Claim released" : review ? "Review decision"
          : row ? "Update decision" : copy ? "New decision from history" : "New decision"}
      </h3>
      {releaseOnly && !claim ? <>
        <p>{teamName}</p>
        <Notice tone="ok" role="status">{receipt}</Notice>
        <div className="cc-btn-row"><Button onClick={onClose}>Close</Button></div>
      </> : (
      <form noValidate onSubmit={event => { event.preventDefault(); if (!review && !claim) prepare(); }}>
        <p>{teamName && <><strong>{teamName}</strong> · </>}
          {releaseOnly ? "Release your decider claim on this work item."
          : claim ? "This changes the work item immediately, even if you cancel the decision later."
          : row ? "This update replaces the current decision and keeps the original in the ledger."
          : copy ? "This creates a separate decision. The gateway checks your current grant. No decision is restored or replaced, and no permissions carry over."
          : "Record a decision for an existing work item or responsibility."}</p>
        {source && <KeyValueList className="decision-form__context" items={[
          { label: copy ? "Source decision" : "Replaces", value: source.id },
          !!copy && { label: "Source state", value: humanizeEnum(source.state) },
          !!copy && { label: "Source subject", value: source.subject },
          { label: "Responsibility", value: source.responsibility },
          { label: "Revision", value: source.version },
          { label: copy ? "Target work" : "Work", value: source.work },
          !copy && { label: "Affects", value: source.affects.join("\n") },
          { label: "Scope", value: source.scope.join("\n") },
          !copy && { label: "Question", value: source.question },
        ]} />}
        {copy && copy.affects.some(work => work !== copy.work) && (
          <Notice tone="warn" role="status">
            The new decision affects only <strong>{copy.work}</strong>. The original also covered other work.
            Check the statement and exceptions before confirming.
          </Notice>
        )}
        {claim ? <>
          {releaseOnly
            ? <Field label="Work ID" readOnly={sending} value={work} onChange={changeWork}
                error={attempt ? invalidId : undefined} />
            : <KeyValueList className="decision-form__context" items={[{ label: "Work ID", value: id }]} />}
          <Field label="Work revision" readOnly={sending} numeric value={workRevision} onChange={setWorkRevision}
            hint="Use the current revision from Work Graph." error={attempt ? invalidRevision : undefined} />
          {claim === "claim" && <Field label="Lease in seconds" readOnly={sending} numeric value={lease} onChange={setLease}
            error={attempt ? invalidLease : undefined} />}
        </> : review ? <DecisionReview review={review} copied={!!copy} /> : <>
          {!source && <>
            {!!grants?.length && <GrantPicker grants={grants} selected={picked ? grant : undefined} onSelect={selectGrant} />}
            <SegmentedControl ariaLabel="Identify work by" value={target} onChange={setTarget}
              options={[{ id: "work", label: "Work item" }, { id: "responsibility", label: "Responsibility" }]} />
            {byWork ? <>
              <Field label="Work ID" value={work} onChange={changeWork}
                hint="Use work you’ve claimed as decider." error={attempt ? invalidId : undefined} />
              {receipt && <Notice tone="ok" role="status">{receipt}</Notice>}
              {(canClaim || canRelease) && <div className="decision-form__claims">
                {canClaim && <Button size="sm" disabled={disabled || !!invalidId || (!!grants && workGrant?.claim !== "available")}
                  onClick={() => showClaim("claim")}>Claim work as decider</Button>}
                {canRelease && <Button size="sm" disabled={disabled || !!invalidId || (!!workGrant && workGrant.claim !== "held_by_you")}
                  onClick={() => showClaim("release")}>Release claim</Button>}
              </div>}
            </> :
              <div className="decision-form__pair">
                <Field label="Responsibility ID" value={responsibility} onChange={setResponsibility}
                  error={attempt ? invalidId : undefined} />
                <Field label="Revision" numeric value={revision} onChange={setRevision}
                  error={attempt ? invalidRevision : undefined} />
              </div>}
            <Field label="Scope" value={topics} onChange={setTopics} rows={2}
              hint="Enter one topic per line, using the exact names granted for this work."
              error={attempt ? invalidScope : undefined} />
          </>}
          {grant && <GrantTerms grant={grant} showClaim={!source && byWork} />}
          {!row && <Field label="Question" value={question} onChange={setQuestion} rows={2}
            error={attempt ? invalidQuestion : undefined} />}
          <div>
            <SelectField label="Verdict" required value={verdict} onChange={setVerdict}
              aria-invalid={!!attempt && !validVerdict} aria-describedby={attempt && !validVerdict ? verdictNote : undefined}
              options={[
                { value: "", label: "Choose a verdict", disabled: true },
                { value: "approved", label: "Approved" },
                { value: "rejected", label: "Rejected" },
              ]} />
            {!!attempt && !validVerdict && <small id={verdictNote} className="decision-form__error">Choose a verdict.</small>}
          </div>
          <Field label="Statement" rows={3} value={statement} onChange={setStatement}
            error={attempt ? invalidStatement : undefined} />
          <Field label="Reason" optional rows={2} value={reason} onChange={setReason}
            error={attempt ? invalidReason : undefined} />
          {exceptions.map((item, index) => {
            const change = (patch: Partial<Exception>) => setExceptions(exceptions.map((entry, i) =>
              i === index ? { ...entry, ...patch } : entry));
            return (
              <div className="decision-form__exception" key={index} role="group" aria-label={`Details for exception ${index + 1}`}>
                <Field label={`Exception ${index + 1}`} rows={2} value={item.text} onChange={text => change({ text })}
                  error={attempt ? exceptionErrors[index].text : undefined} />
                <div className="decision-form__pair">
                  <Field label="Affected work ID" optional value={item.work ?? ""} onChange={work => change({ work })}
                    error={attempt || copy ? exceptionErrors[index].work : undefined} />
                  <Button variant="ghost" aria-label={`Remove exception ${index + 1}`}
                    onClick={() => {
                      focusException.current = index;
                      setExceptions(exceptions.filter((_, i) => i !== index));
                    }}>Remove</Button>
                </div>
              </div>
            );
          })}
          <Button className="decision-form__add" disabled={exceptions.length >= 64}
            onClick={() => {
              focusException.current = exceptions.length;
              setExceptions([...exceptions, { text: "" }]);
            }}>Add exception</Button>
        </>}
        {review && !grantChanged && (review.grant ? <>
          <GrantTerms grant={review.grant} />
          <label className="decision-form__ack">
            <input type="checkbox" checked={checkedTerms} disabled={sending}
              onChange={event => setCheckedTerms(event.target.checked)} />
            I reviewed the subject and duration.
          </label>
        </> : <Notice tone="warn">This gateway does not show current grant terms. Check with the host before confirming.</Notice>)}
        {!claim && !sending && !changed && !error && grantProblem &&
          <Notice tone="warn" role="alert">{grantProblem}</Notice>}
        {!sending && (changed || invalidCopy || error || failed) && (
          <Notice tone="warn" role="alert">
            {error || (invalidCopy ? "The source decision has incomplete details. Close and refresh the ledger."
              : changed && releaseOnly ? "Claim release is no longer available. Close and refresh the ledger."
              : changed ? "This decision changed. Close and refresh to review the latest version."
              : "Couldn’t confirm the change. Refresh the ledger to check its status.")}
          </Notice>
        )}
        <div className="cc-btn-row">
          <Button disabled={sending} onClick={cancel}>Cancel</Button>
          {claim ? (
            <Button variant="primary" disabled={disabled} aria-busy={sending} onClick={changeClaim}>
              {sending ? "Saving…" : claim === "claim" ? "Confirm claim" : "Confirm release"}
            </Button>
          ) : review ? <>
            <Button disabled={sending} onClick={() => setReview(null)}>Back to edit</Button>
            <Button variant="primary" disabled={disabled || !!grantProblem || (!!review.grant && !checkedTerms)}
              aria-busy={sending} onClick={confirm}>
              {sending ? "Saving…" : row ? "Confirm update" : copy ? "Confirm new decision" : "Confirm creation"}
            </Button>
          </> : <Button type="submit" variant="primary" disabled={disabled || !!grantProblem}>Review decision</Button>}
        </div>
      </form>
      )}
    </dialog>
  );
}
