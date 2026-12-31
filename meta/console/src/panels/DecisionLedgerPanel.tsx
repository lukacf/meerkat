import React from "react";
import { CopyButton } from "../../../packages/console-components/src/copy-button";
import {
  Button, DetailDrawer, DrawerLayout, DrawerSection, EmptyState, FilterBar, IconButton,
  KeyValueList, KitGlyph, ListRow, LoadingState, Notice, PanelBody, PanelHeader, PanelShell,
  RelativeTime, RowList, SegmentedControl, StatusMark, StatusPill, TechnicalId, formatAbsoluteTime,
  humanizeEnum, joinMeta, plural, type Tone,
} from "../../../packages/console-components/src/panel-kit";
import { useModalDialog } from "../../../packages/console-components/src/panel-kit/use-modal-dialog";
import {
  decisionActionIdError, findDecisionGrant, type DecisionCreate, type DecisionLedgerGrant, type DecisionLedgerPanelProps, type DecisionLedgerRow,
} from "../lib/decision-ledger";
import { durationLabel, GrantTerms } from "./DecisionLedgerTerms";
import { DecisionLedgerForm } from "./DecisionLedgerForm";
import "./DecisionLedgerPanel.css";

const HISTORICAL_STATES = ["superseded", "revoked", "spent", "expired", "deleted"];

function stateTone(state: string): Tone {
  if (state === "operative") return "ok";
  if (state === "deleted") return "locked";
  if (state === "revoked") return "crit";
  if (state === "superseded") return "info";
  return "neutral";
}

function statePill(state: string) {
  return <StatusPill tone={stateTone(state)}>{humanizeEnum(state)}</StatusPill>;
}

// Only shorten recognized local principal keys. Keep the issuer intact since
// different issuers may assign the same subject to different people.
function actorLabel(value: string): string {
  const prefix = "local@-:principal:principal:";
  if (!value.startsWith(prefix)) return value;
  try {
    const parts: unknown = JSON.parse(value.slice(prefix.length));
    if (!Array.isArray(parts) || parts.length !== 3 ||
      !parts.every(part => typeof part === "string" && part.trim())) return value;
    const [kind, domain, subject] = parts;
    if (!["human", "personal_agent", "shared_agent", "runtime_host", "service_account"].includes(kind)) return value;
    const issuer = domain.replace(/^oidc-issuer:/, "");
    if (!issuer.trim()) return value;
    return joinMeta(subject, kind === "human" ? undefined : humanizeEnum(kind), issuer);
  } catch {
    return value;
  }
}

function actorDetails(value?: string) {
  if (!value) return undefined;
  const label = actorLabel(value);
  if (value === label) return value;
  return <details><summary>{label}</summary><code>{value}</code></details>;
}

// Use the same exact selector as workgraph_register_read. Neither a free-text
// match nor a ruling ID alone identifies a decision across responsibilities.
function citation(row: DecisionLedgerRow) {
  return JSON.stringify({ responsibility_id: row.responsibility, ruling_id: row.id });
}

type Review = { kind: "create" | "release"; row: null }
  | { kind: "copy" | "update" | "delete" | "revoke" | "spend"; row: DecisionLedgerRow };

function canCopy(row: DecisionLedgerRow) {
  return row.can_create === true && ["retired", "spent", "revoked", "deleted", "superseded", "expired"].includes(row.state);
}

function sameScope(left: string[], right: string[]) {
  return left.length === right.length && left.every((topic, index) => topic === right[index]);
}

function canSpend(row: DecisionLedgerRow, grants?: readonly DecisionLedgerGrant[]) {
  return row.can_spend === true && row.state === "operative" && row.verdict === "approved" &&
    row.duration === "once" && !row.exceptions.length && !!grants && !!findDecisionGrant(grants, row);
}

function RecordUseDialog({ row, grants, blocked, error, onSpend, onClose }: {
  row: DecisionLedgerRow;
  grants?: readonly DecisionLedgerGrant[];
  blocked: boolean;
  error: string | null;
  onSpend: DecisionLedgerPanelProps["onSpend"];
  onClose: () => void;
}) {
  const title = React.useId();
  const description = React.useId();
  const hint = React.useId();
  const input = React.useRef<HTMLInputElement>(null);
  const heading = React.useRef<HTMLHeadingElement>(null);
  const dialog = useModalDialog(input);
  const [actionId, setActionId] = React.useState("");
  const [reviewing, setReviewing] = React.useState(false);
  const [sending, setSending] = React.useState(false);
  const [failed, setFailed] = React.useState(false);
  const currentGrant = grants && findDecisionGrant(grants, row);
  const [grant] = React.useState(currentGrant);
  const changed = !canSpend(row, grants) || currentGrant?.grant_revision !== grant?.grant_revision;
  const invalid = actionId && decisionActionIdError(actionId);
  const disabled = blocked || changed || !actionId || !!invalid || sending;
  React.useLayoutEffect(() => {
    (reviewing ? heading : input).current?.focus();
  }, [reviewing]);
  async function confirm() {
    if (!reviewing || disabled || !grant) return;
    setSending(true);
    try {
      const ok = await onSpend(row, actionId, grant);
      if (ok) onClose();
      else setFailed(true);
    } catch {
      setFailed(true);
    } finally {
      setSending(false);
    }
  }
  return (
    <dialog ref={dialog} className="console-confirm" aria-labelledby={title} aria-describedby={description}
      onCancel={event => { event.preventDefault(); if (!sending) onClose(); }}
      onKeyDown={event => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
        event.stopPropagation();
        event.preventDefault();
        if (!sending) onClose();
      }}>
      <h3 id={title} ref={heading} tabIndex={-1}>{reviewing ? "Review use" : "Record use"}</h3>
      <p id={description}>This records use only. It won’t run the action. The one-time approval will be marked as spent.</p>
      <KeyValueList items={[
        { label: "Decision ID", value: row.id },
        { label: "Statement", value: row.statement },
        { label: "Work", value: row.work },
        { label: "Scope", value: row.scope.join(", ") },
        reviewing && { label: "Action ID", value: actionId },
      ]} />
      {grant && !changed && <GrantTerms grant={grant} />}
      {!reviewing && <label className="decision-ledger__reason">
        Action ID
        <input ref={input} className="cc-input" required spellCheck={false} autoComplete="off" value={actionId}
          aria-invalid={!!invalid} aria-describedby={hint} onChange={event => setActionId(event.target.value)} />
      </label>}
      <p id={hint}>{invalid || "Use the action’s stable ID. Keep the same ID if you retry."}</p>
      {!sending && (error || changed || failed) && <Notice role="alert" tone="warn">
        {error || (changed ? "The grant changed. Refresh the ledger." : "Couldn’t confirm use. Refresh the decision to check its status.")}
      </Notice>}
      <div className="cc-btn-row">
        <Button disabled={sending} onClick={onClose}>Cancel</Button>
        {reviewing ? <>
          {!failed && <Button disabled={sending} onClick={() => setReviewing(false)}>Back to edit</Button>}
          <Button variant="primary" disabled={disabled} aria-busy={sending} onClick={confirm}>
            {sending ? "Recording…" : "Confirm use"}
          </Button>
        </> : <Button variant="primary" disabled={disabled} onClick={() => setReviewing(true)}>Review use</Button>}
      </div>
    </dialog>
  );
}

function EndDecisionDialog({ row, grants, deleting, blocked, error, onConfirm, onClose }: {
  grants?: readonly DecisionLedgerGrant[];
  row: DecisionLedgerRow;
  deleting: boolean;
  blocked: boolean;
  error: string | null;
  onConfirm: DecisionLedgerPanelProps["onRevoke"];
  onClose: () => void;
}) {
  const title = React.useId();
  const description = React.useId();
  const input = React.useRef<HTMLTextAreaElement>(null);
  const ref = useModalDialog(input);
  const [reason, setReason] = React.useState("");
  const [sending, setSending] = React.useState(false);
  const [failed, setFailed] = React.useState(false);
  const currentGrant = grants && findDecisionGrant(grants, row);
  const [grant] = React.useState(currentGrant);
  const grantChanged = (grants && !currentGrant) || currentGrant?.grant_revision !== grant?.grant_revision;
  const tooLong = new TextEncoder().encode(reason.trim()).length > 4096;
  const disabled = !reason.trim() || tooLong || blocked || sending || grantChanged;
  const confirm = async () => {
    if (disabled) return;
    setSending(true);
    try {
      const saved = grant ? await onConfirm(row, reason.trim(), grant) : await onConfirm(row, reason.trim());
      if (saved) onClose();
      else setFailed(true);
    } catch {
      setFailed(true);
    } finally {
      setSending(false);
    }
  };
  return (
    <dialog ref={ref} className="console-confirm" aria-labelledby={title} aria-describedby={description}
      onCancel={event => { event.preventDefault(); if (!sending) onClose(); }}
      onKeyDown={event => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
        event.stopPropagation();
        event.preventDefault();
        if (!sending) onClose();
      }}>
      <h3 id={title}><StatusMark tone="crit" />{deleting ? "Delete decision?" : "Revoke decision?"}</h3>
      <p id={description}>
        <strong>{row.id}</strong> · {row.statement}
        <br />{deleting
          ? "The decision moves to Deleted. The ledger keeps the record and your reason for audit."
          : `This ends the decision for ${row.scope.join(", ")}. The record and your reason stay in the ledger.`}
      </p>
      {grant && !grantChanged && <GrantTerms grant={grant} />}
      {grantChanged && !error && !sending && <Notice tone="warn" role="alert">The host grant changed. Refresh the ledger.</Notice>}
      <label className="decision-ledger__reason">
        {deleting ? "Reason for deletion" : "Reason for revocation"}
        <textarea ref={input} className="cc-input" required rows={3} value={reason}
          aria-invalid={tooLong} readOnly={sending} onChange={event => setReason(event.target.value)} />
      </label>
      {tooLong && <Notice tone="warn" role="alert">Use at most 4096 UTF-8 bytes for the reason.</Notice>}
      {!sending && (failed || error) && (
        <Notice tone="warn" role="alert">{error || "The change could not be confirmed. Refresh and check the decision."}</Notice>
      )}
      <div className="cc-btn-row">
        <Button disabled={sending} onClick={onClose}>Cancel</Button>
        <Button variant="danger" disabled={disabled} aria-busy={sending} onClick={confirm}>
          {sending ? "Saving…" : deleting ? "Confirm deletion" : "Confirm revocation"}
        </Button>
      </div>
    </dialog>
  );
}

function ExportDecision({ row, blocked, onExport }: {
  row: DecisionLedgerRow;
  blocked: boolean;
  onExport: DecisionLedgerPanelProps["onExport"];
}) {
  const [pending, setPending] = React.useState(false);
  const [failed, setFailed] = React.useState(false);
  const download = async (event: React.MouseEvent<HTMLButtonElement>) => {
    const button = event.currentTarget;
    setPending(true);
    setFailed(false);
    try {
      // Never serialize the cached list entry. The gateway checks current
      // read access again and may return a narrower projection.
      const fresh = await onExport(row);
      if (!button.isConnected) return;
      if (!fresh || citation(fresh) !== citation(row) || fresh.version !== row.version || fresh.state !== row.state) {
        setFailed(true);
        return;
      }
      const anchor = button.ownerDocument.createElement("a");
      const blob = new Blob([JSON.stringify(fresh, null, 2), "\n"], { type: "application/json;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      try {
        anchor.href = url;
        anchor.download = `decision-${fresh.id.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 120)}.json`;
        button.ownerDocument.body.appendChild(anchor);
        anchor.click();
      } finally {
        anchor.remove();
        window.setTimeout(() => URL.revokeObjectURL(url), 0);
      }
    } catch {
      setFailed(true);
    } finally {
      setPending(false);
    }
  };
  return (
    <div className="decision-ledger__export">
      <Button size="sm" disabled={blocked || pending} aria-busy={pending} onClick={download}>
        {pending ? "Checking access…" : "Export decision"}
      </Button>
      {failed && !blocked && <Notice role="alert" tone="warn">Couldn’t export this decision. Refresh and try again.</Notice>}
    </div>
  );
}

function DecisionDetails({ row, canManage, canCreate, spend, blocked, onReview, onFind, onExport, onClose }: {
  row: DecisionLedgerRow;
  canManage: boolean;
  canCreate: boolean;
  spend: boolean;
  blocked: boolean;
  onReview: (review: Review) => void;
  onFind: (id: string) => void;
  onExport: DecisionLedgerPanelProps["onExport"];
  onClose: () => void;
}) {
  const copy = canCreate && canCopy(row);
  const related = (id?: string) => id && (
    <Button size="sm" className="decision-ledger__related" disabled={blocked} onClick={() => onFind(id)} aria-label={`Search for decision ${id}`}>
      {id}
    </Button>
  );
  return (
    <DetailDrawer title={humanizeEnum(row.verdict)} status={statePill(row.state)}
      subtitle={actorLabel(row.decider)} ariaLabel="Decision details" onClose={onClose} testId="decision-ledger-details">
      <DrawerSection label="Decision">
        <p className="decision-ledger__text">{row.statement}</p>
        <KeyValueList className="decision-ledger__facts" items={[
          { label: "Reason", value: row.reason || "No reason recorded" },
          { label: "Subject", value: row.subject },
          { label: "Scope", value: row.scope.join("\n") },
          { label: "Affects", value: row.affects.join("\n") },
          ...row.exceptions.map(({ work, text }) => ({ label: "Exception", value: joinMeta(work, text) })),
        ]} />
        {canManage && (copy || spend || row.can_update || row.can_revoke || row.can_delete) && (
          <div className="cc-btn-row decision-ledger__actions">
            {spend && <Button disabled={blocked} onClick={() => onReview({ kind: "spend", row })}>Record use…</Button>}
            {copy && <Button disabled={blocked} onClick={() => onReview({ kind: "copy", row })}>Use as new decision</Button>}
            {row.can_update && <Button disabled={blocked} onClick={() => onReview({ kind: "update", row })}>Update decision</Button>}
            {row.can_revoke && <Button disabled={blocked} onClick={() => onReview({ kind: "revoke", row })}>Revoke decision</Button>}
            {row.can_delete && <Button variant="danger" disabled={blocked} onClick={() => onReview({ kind: "delete", row })}>Delete decision</Button>}
          </div>
        )}
      </DrawerSection>
      <DrawerSection label="Lifecycle">
        <KeyValueList items={[
          { label: "Decided by", value: actorDetails(row.decider) },
          { label: "Decided", value: formatAbsoluteTime(row.ruled_at) },
          { label: "Duration", value: durationLabel(row.duration) },
          { label: "Review date", value: formatAbsoluteTime(row.review_at) },
          { label: row.state === "expired" ? "Expired" : "Expires", value: formatAbsoluteTime(row.expires_at) },
          { label: "Replaces", value: related(row.supersedes) },
          { label: "Replaced by", value: related(row.superseded_by) },
          { label: "Spent", value: formatAbsoluteTime(row.spent_at) },
          { label: "Spent by", value: actorDetails(row.spent_by) },
          { label: "Action ID", value: row.spent_action_id },
          { label: "Revoked", value: formatAbsoluteTime(row.revoked_at) },
          { label: "Revoked by", value: actorDetails(row.revoked_by) },
          { label: "Revocation reason", value: row.revocation_reason },
          { label: "Deleted", value: formatAbsoluteTime(row.deleted_at) },
          { label: "Deleted by", value: actorDetails(row.deleted_by) },
          { label: "Deletion reason", value: row.deletion_reason },
        ]} />
      </DrawerSection>
      <DrawerSection label="Sources">
        <KeyValueList items={[
          { label: "Question", value: row.question },
          { label: "Origin", value: humanizeEnum(row.origin) },
          { label: "Work", value: row.work },
          { label: "Proposal", value: row.proposal },
          { label: "Responsibility", value: row.responsibility },
          { label: "Revision", value: row.version },
          { label: "Decision ID", value: <TechnicalId value={row.id} label="Decision ID" /> },
        ]} />
      </DrawerSection>
      <DrawerSection label="Citation">
        <div className="decision-ledger__citation">
          <code>{citation(row)}</code>
          <CopyButton text={citation(row)} label="Copy citation" copiedLabel="Citation copied" />
        </div>
        <p className="decision-ledger__note">
          Search by decision ID and check the responsibility, or use this citation with workgraph_register_read
          if that tool is enabled. A citation grants no permission.
        </p>
        <ExportDecision row={row} blocked={blocked} onExport={onExport} />
      </DrawerSection>
    </DetailDrawer>
  );
}

export function DecisionLedgerPanel({
  teamName, rows, query, state, canManage, canCreate, grants, loading, capturedAt, error, saving, hasMore, lastCreated,
  onFilter, onRefresh, onLoadMore, onExport, onSpend, onRevoke, onDelete, onCreate, onUpdate, canClaim, canRelease, onClaim, onRelease,
}: DecisionLedgerPanelProps) {
  const [draft, setDraft] = React.useState(query);
  const [selected, setSelected] = React.useState<string | null>(null);
  // Keep the reviewed row. Never substitute a revision returned by a later read.
  const [review, setReview] = React.useState<Review | null>(null);
  const [success, setSuccess] = React.useState("");
  const dismiss = () => setReview(null);
  const begin = (action: Review) => {
    setSuccess("");
    setReview(action);
  };
  const report = async (change: Promise<boolean>, message: string) => {
    const ok = await change;
    if (ok) setSuccess(message);
    return ok;
  };
  const searching = draft.trim() !== query;
  const active = state === "operative";
  const busy = loading || Boolean(saving) || searching;
  const detail = selected && rows.find(row => citation(row) === selected);
  function staleReview(action: Review | null): boolean {
    if (!action) return false;
    if (action.kind === "release") return !canRelease;
    if (!canManage) return true;
    if (action.kind === "create") return !canCreate;
    const source = action.row;
    if (!detail || citation(source) !== citation(detail) || source.version !== detail.version) return true;
    if (action.kind === "spend") return !canSpend(detail, grants) || detail.work !== source.work ||
      detail.subject !== source.subject || !sameScope(detail.scope, source.scope);
    if (action.kind !== "copy") return !detail[`can_${action.kind}`];
    return !canCreate || !canCopy(detail) || source.work !== detail.work || source.state !== detail.state ||
      source.subject !== detail.subject || !sameScope(source.scope, detail.scope);
  }
  const stale = staleReview(review);
  const create = (input: DecisionCreate, grant?: DecisionLedgerGrant) => {
    if (busy || stale || !canManage || !canCreate) return Promise.resolve(false);
    if (review?.kind === "copy") {
      // The create RPC on an existing responsibility affects its own work.
      // Reject a changed target instead of silently correcting the form.
      const source = review.row;
      if ("work_id" in input || input.responsibility_id !== source.responsibility ||
          input.expected_version !== source.version || !sameScope(input.scope, source.scope)) {
        return Promise.resolve(false);
      }
      return report(grant ? onCreate(input, grant) : onCreate(input), "New decision created. The original remains in history.");
    }
    return report(grant ? onCreate(input, grant) : onCreate(input), "Decision created.");
  };
  const close = () => setSelected(null);
  // The console can render on every live event. Keep the latest callback
  // without postponing the search every time another event arrives.
  const filter = React.useRef(onFilter);
  React.useLayoutEffect(() => { filter.current = onFilter; }, [onFilter]);
  function show(nextState: string, text = draft.trim()) {
    if (nextState === state && text === query) {
      setDraft(text);
      return;
    }
    close();
    setDraft(text);
    onFilter(text, nextState);
  }
  const clear = () => show("operative", "");
  React.useEffect(() => {
    if (!searching || saving) return;
    const timer = window.setTimeout(() => filter.current(draft.trim(), state), 250);
    return () => window.clearTimeout(timer);
  }, [draft, state, searching, saving]);
  React.useEffect(() => {
    if (!success) return;
    const timer = window.setTimeout(() => setSuccess(""), 6000);
    return () => window.clearTimeout(timer);
  }, [success]);
  React.useEffect(() => {
    if (!detail && selected) setSelected(null);
  }, [detail, selected]);
  // Leave no copy of the reviewed decision in a dialog after a denied
  // write or lost access. A changed revision can still explain the conflict.
  React.useLayoutEffect(() => {
    if (!review || loading || saving) return;
    if (review.kind === "release") {
      if (!canRelease) setReview(null);
    } else if (!canManage || (review.kind === "create" ? !canCreate : !detail)) setReview(null);
  }, [review, loading, saving, canManage, canCreate, canRelease, detail]);

  const retry = <Button size="sm" disabled={busy} onClick={onRefresh}>Try again</Button>;
  const resultCount = hasMore ? `${plural(rows.length, "decision")} loaded`
    : query ? plural(rows.length, "match", "matches")
    : active ? plural(rows.length, "active decision") : plural(rows.length, "decision");
  const body = searching || (loading && !rows.length) ? (
    <LoadingState label="Loading decisions" />
  ) : error && !rows.length ? (
    <EmptyState role="alert" kind="error" illustration="error" title="Couldn’t load decisions"
      body={error} action={retry} />
  ) : !rows.length && !hasMore ? (
    active ? (
      <EmptyState kind="filtered" illustration="search" role="status"
        title={query ? "No active decisions match" : "No active decisions"}
        body={query ? "Check earlier decisions with the same search." : "You can still check previous decisions for this team."}
        action={<Button onClick={() => show("")}>{query ? "Search all states" : "View all decisions"}</Button>} />
    ) : query || state ? (
      <EmptyState kind="filtered" illustration="search" role="status" title="No matching decisions"
        body="Try a different name, scope or work ID." action={<Button onClick={clear}>Clear filters</Button>} />
    ) : (
      <EmptyState illustration="work" role="status" title="No decisions yet"
        body="Decisions recorded for this team will appear here with their scope, sources and history." />
    )
  ) : (
    <DrawerLayout open={Boolean(detail)} onClose={close} persistKey="decision-ledger"
      backLabel="Back to decisions" defaultWidth={390}
      main={(
        <>
          <RowList className="decision-ledger__list">
            {rows.map(row => (
              <ListRow key={citation(row)} title={row.statement}
                subtitle={joinMeta(row.scope.join(", "), actorLabel(row.decider))}
                meta={<>
                  <span className="decision-ledger__outcome">
                    <strong data-verdict={row.verdict}>{humanizeEnum(row.verdict)}</strong>
                    {(!active || row.state !== "operative") && statePill(row.state)}
                  </span>
                  <RelativeTime value={row.ruled_at} />
                </>}
                selected={detail === row} ariaExpanded={detail === row}
                testId={`decision-ledger-row:${row.id}`} onActivate={() => setSelected(citation(row))} />
            ))}
          </RowList>
          {hasMore && (
            <Button className="decision-ledger__more" disabled={busy} onClick={onLoadMore}>
              {loading ? "Loading…" : "Load more decisions"}
            </Button>
          )}
        </>
      )}
      drawer={detail && (
        <DecisionDetails key={citation(detail)} row={detail} canManage={canManage} canCreate={canCreate}
          spend={canSpend(detail, grants)} blocked={busy || Boolean(error)} onReview={begin}
          onFind={id => show("", id)} onExport={onExport} onClose={close} />
      )}
    />
  );

  return (
    <PanelShell className="decision-ledger" testId="decision-ledger-panel" ariaLabel="Decision Ledger">
      <PanelHeader title="Decision Ledger" refreshing={loading}
        summary={[
          teamName && { text: teamName },
          !searching && (rows.length > 0 || (!loading && !error)) && { text: resultCount },
        ]}
        freshness={capturedAt ? { at: capturedAt, updating: loading } : undefined}
        actions={canManage && canCreate ? (
          <Button variant="primary" aria-label="New decision" collapsible title="New decision" disabled={busy} icon={<KitGlyph name="plus" />}
            onClick={() => begin({ kind: "create", row: null })}>New decision</Button>
        ) : canRelease && (
          <Button disabled={busy} onClick={() => begin({ kind: "release", row: null })}>Release claim</Button>
        )}
        tools={<IconButton glyph="refresh" label="Refresh decisions" busy={busy} onClick={onRefresh} />}
      />
      <fieldset className="decision-ledger__controls" disabled={Boolean(saving)}>
        <FilterBar className="decision-ledger__filters" ariaLabel="Filter decisions"
          search={{
            label: "Search decisions", placeholder: "Words, scope, name or ID", value: draft,
            onChange: value => { close(); setDraft(value); }, testId: "decision-ledger-search",
          }}
          afterSearch={<SegmentedControl ariaLabel="Decision view"
            value={active ? "operative" : ""}
            options={[{ id: "operative", label: "Active" }, { id: "", label: "All & history" }]}
            onChange={value => show(value)} />}
          chips={active ? undefined : HISTORICAL_STATES.map(value => ({
            key: value, label: humanizeEnum(value), tone: stateTone(value), pressed: state === value,
            onToggle: on => show(on ? value : ""),
          }))}
          modified={Boolean(draft || !active)} onClear={clear}
        />
      </fieldset>
      {error && !review && rows.length > 0 && (
        <Notice flush tone="warn" role="alert" action={retry}>{error} Showing the last available results.</Notice>
      )}
      {lastCreated && !review ? (
        <Notice flush tone="ok" role="status" action={(
          <Button size="sm" disabled={busy} onClick={() => {
            setSuccess("");
            show("", lastCreated.id);
          }}>Find decision</Button>
        )}>
          Created decision {lastCreated.id} at responsibility revision {lastCreated.version}.
        </Notice>
      ) : success && <Notice flush tone="ok" role="status">{success}</Notice>}
      <PanelBody className="decision-ledger__body">{body}</PanelBody>
      {review && (review.kind === "spend" ? (
        <RecordUseDialog row={review.row} grants={grants} blocked={busy || stale} onClose={dismiss}
          error={error || (stale ? "The decision changed during review. Close and refresh to check the latest decision." : null)}
          onSpend={(row, actionId, grant) => report(onSpend(row, actionId, grant),
            "Use recorded. The approval is now spent.")} />
      ) : review.kind !== "delete" && review.kind !== "revoke" ? (
        <DecisionLedgerForm teamName={teamName} grants={grants} row={review.kind === "update" ? review.row : null}
          releaseOnly={review.kind === "release"} copyFrom={review.kind === "copy" ? review.row : undefined}
          blocked={busy} stale={stale}
          canClaim={canClaim} canRelease={canRelease} onClaim={onClaim} onRelease={onRelease}
          error={error} onClose={dismiss}
          onCreate={create}
          onUpdate={(row, input, grant) => report(grant ? onUpdate(row, input, grant) : onUpdate(row, input),
            "Decision updated. The previous version remains in the ledger.")} />
      ) : (
        <EndDecisionDialog grants={grants} row={review.row} deleting={review.kind === "delete"} blocked={busy || stale}
          error={error || (stale ? "The decision changed during review. Close and refresh to check the latest decision." : null)}
          onConfirm={(row, reason, grant) => review.kind === "delete"
            ? report(grant ? onDelete(row, reason, grant) : onDelete(row, reason), "Decision deleted. View its history under Deleted.")
            : report(grant ? onRevoke(row, reason, grant) : onRevoke(row, reason), "Decision revoked.")}
          onClose={dismiss} />
      ))}
    </PanelShell>
  );
}
