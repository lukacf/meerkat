import React from "react";
import { Button, DrawerSection, Notice, StatusPill } from "../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../types";
import { agentDisplayTitle } from "../lib/agents";
import { instructionOutcomeWords, refusalSentence } from "../lib/identity-changes";
import {
  applyTeamChange, CHANGED, editableTeam, previewTeamChange, targetChanged,
  teamProposal, type TeamResult, type TeamReview, type TeamSettings, type TeamTarget,
} from "../lib/team-instructions";
import type { IdentityChangesApi } from "../lib/use-identity-changes";
import { InstructionVerification } from "./InstructionVerification";

function Result({ result, api }: { result: TeamResult; api: IdentityChangesApi }) {
  switch (result.kind) {
    case "skipped": return <StatusPill tone="neutral">Skipped</StatusPill>;
    case "blocked": return <Notice tone="crit">{result.reason}</Notice>;
    case "unknown": return (
      <Notice tone="warn">
        Outcome unknown. Check request <code>{result.requestId}</code> and the saved record before making another change.
      </Notice>
    );
    case "held": {
      const ended = api.ended.find((row) => row.requestId === result.requestId);
      if (ended) return <Notice tone="crit">{refusalSentence(ended.refusal)}</Notice>;
      const waiting = api.pending.some((row) => row.requestId === result.requestId);
      return (
        <Notice tone="warn">
          {waiting ? "Waiting for approval." : "Approval was requested. Preview again to check the current record."}
          {" "}Decision <code>{result.decisionId}</code>
        </Notice>
      );
    }
    case "saved": return (
      <>
        <StatusPill tone="ok">
          {result.saved.specRevision === undefined ? "Saved" : `Saved revision ${result.saved.specRevision}`}
        </StatusPill>
        {result.preparing ? <Notice tone="warn">Waiting for the host to finish preparation.</Notice> : null}
        {result.saved.instructions && result.saved.instructions.kind !== "applies_at_next_session" ? (
          <span className="identity-notice__line">{instructionOutcomeWords(result.saved.instructions)}</span>
        ) : null}
      </>
    );
  }
}

function Settings({ settings, onChange, draft }: {
  settings: TeamSettings; onChange: (value: TeamSettings) => void; draft: boolean;
}) {
  return (
    <>
      <label className="identity-form__field">
        <span className="identity-form__label">Display group</span>
        <input className="cc-input" aria-label="Display group" readOnly={!draft} disabled={settings.clearGroup}
          value={settings.group ?? ""} onChange={(event) => onChange({ ...settings, group: event.currentTarget.value })} />
      </label>
      <label className="identity-form__option">
        <input type="checkbox" checked={!!settings.clearGroup} disabled={!draft}
          onChange={(event) => onChange({ ...settings, clearGroup: event.currentTarget.checked, group: "" })} />
        Clear the display group
      </label>
      <label className="identity-form__field">
        <span className="identity-form__label">Replacement context (JSON)</span>
        <textarea className="cc-input identity-form__code" aria-label="Replacement context (JSON)" rows={3}
          readOnly={!draft} value={settings.context ?? ""}
          onChange={(event) => onChange({ ...settings, context: event.currentTarget.value })} />
        <span className="identity-form__hint">
          A JSON object replaces the whole saved context. Existing sessions keep their current context.
        </span>
      </label>
      <details open={!draft && !!(settings.profile || settings.runtimeMode) || undefined}>
        <summary>Preview profile and runtime changes</summary>
        <p className="identity-form__hint">
          If either change would replace a member’s setup, that member’s entire update is deferred.
        </p>
        <label className="identity-form__field">
          <span className="identity-form__label">Profile</span>
          <input className="cc-input" aria-label="Profile" readOnly={!draft} value={settings.profile ?? ""}
            onChange={(event) => onChange({ ...settings, profile: event.currentTarget.value })} />
        </label>
        <label className="identity-form__field">
          <span className="identity-form__label">Runtime mode</span>
          <select className="cc-input" aria-label="Runtime mode" disabled={!draft} value={settings.runtimeMode ?? ""}
            onChange={(event) => onChange({ ...settings, runtimeMode: event.currentTarget.value as TeamSettings["runtimeMode"] })}>
            <option value="">Keep current mode</option>
            <option value="turn_driven">Turn driven</option>
            <option value="autonomous_host">Autonomous host</option>
          </select>
        </label>
      </details>
    </>
  );
}

function ReviewFields({ row }: { row: Extract<TeamReview, { kind: "ready" | "deferred" }> }) {
  const { record, request: { set } } = row;
  return (
    <div className="identity-form__field">
      <span className="identity-form__label">
        {set.instructions ? "Current instructions" : "Current record"}
        {record.specRevision !== undefined ? ` · revision ${record.specRevision}` : ""}
      </span>
      {set.instructions && (record.instructions.length ? record.instructions.map((section, index) => (
        <textarea className="cc-input" readOnly key={index} rows={3} value={section}
          aria-label={`${row.name} current instructions, section ${index + 1}`} />
      )) : <span className="identity-form__hint">No instructions recorded.</span>)}
      {(set.presentation_group || set.clear_presentation_group) && (
        <span>Display group · {record.presentationGroup ?? "None"} → <strong>{set.presentation_group ?? "None"}</strong></span>
      )}
      {set.context && (
        <>
          <span>Current context</span>
          <textarea className="cc-input identity-form__code" readOnly rows={3} aria-label={`${row.name} current context`}
            value={record.context === undefined ? "None" : JSON.stringify(record.context, null, 2)} />
          <span>Proposed context</span>
          <textarea className="cc-input identity-form__code" readOnly rows={3} aria-label={`${row.name} proposed context`}
            value={JSON.stringify(set.context, null, 2)} />
        </>
      )}
      {set.profile && <span>Profile · {record.profile || "Unknown"} → {set.profile}</span>}
      {set.runtime_mode_override && (
        <span>Runtime mode · {record.runtimeMode ?? "From profile"} → {set.runtime_mode_override}</span>
      )}
      <StatusPill tone={row.plan === "require_approval" ? "warn" : "ok"}>
        {row.plan === "require_approval" ? "Needs approval" : row.plan === "notify" ? "Allowed with notification" : "Allowed"}
      </StatusPill>
    </div>
  );
}

type Step = "draft" | "previewing" | "review" | "applying" | "results";

function toggle(names: string[], name: string): string[] {
  return names.includes(name) ? names.filter((entry) => entry !== name) : [...names, name];
}

/** Edits stay in this drawer. Closing it discards the review and stops any
 * unsent requests. The regular roster owns requests held for approval. */
export function TeamInstructions({ api, agents, onClose }: {
  api: IdentityChangesApi;
  agents: ConsoleAgent[];
  onClose: () => void;
}) {
  const members = React.useMemo(() => editableTeam(agents, api), [agents, api]);
  const [step, setStep] = React.useState<Step>("draft");
  const [selected, setSelected] = React.useState<string[]>([]);
  const [text, setText] = React.useState("");
  const [settings, setSettings] = React.useState<TeamSettings>({});
  const proposal = React.useMemo(() => teamProposal(text, settings), [text, settings]);
  const canPreview = "set" in proposal && Object.keys(proposal.set).length > 0;
  const [reviews, setReviews] = React.useState<TeamReview[]>([]);
  const [checked, setChecked] = React.useState<string[]>([]);
  const [results, setResults] = React.useState(new Map<string, TeamResult>());
  const [refresh, setRefresh] = React.useState(0);
  const [stale, setStale] = React.useState(new Set<string>());
  const live = React.useRef({ members, api, stale });
  const targets = React.useRef<TeamTarget[]>([]);
  const mounted = React.useRef(false);
  const busy = React.useRef(false);

  React.useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  // A member that disappeared and returned still needs a new preview.
  React.useLayoutEffect(() => {
    const changed = targets.current.filter((target) =>
      !stale.has(target.name) && targetChanged(target, members.get(target.name), api.team));
    const invalid = changed.length ? new Set([...stale, ...changed.map((target) => target.name)]) : stale;
    live.current = { members, api, stale: invalid };
    if (invalid !== stale) setStale(invalid);
  });

  const selectedNow = selected.filter((name) => members.has(name));
  const ready = reviews.filter((row) => row.kind === "ready" && !stale.has(row.name) && checked.includes(row.name));
  const current = (target: TeamTarget) => mounted.current && !live.current.stale.has(target.name) && !targetChanged(
    target, live.current.members.get(target.name), live.current.api.team,
  );

  const preview = async () => {
    if (busy.current || step !== "draft" || !api.team || !selectedNow.length || !canPreview) return;
    busy.current = true;
    const team = api.team;
    setStep("previewing");
    await team.refreshWork?.(selectedNow);
    if (!mounted.current) return;
    targets.current = selectedNow.map((name) => ({
      name, original: members.get(name)!, originalWork: team.workIds(name)?.slice(),
    }));
    for (const target of targets.current) {
      if (!mounted.current) return;
      const review = await previewTeamChange(target, text, team, () => current(target), settings);
      if (!mounted.current) return;
      setReviews((rows) => [...rows, review]);
    }
    busy.current = false;
    setStep("review");
  };

  const apply = async () => {
    if (busy.current || step !== "review" || !ready.length) return;
    busy.current = true;
    setChecked(ready.map((row) => row.name));
    setStep("applying");
    await api.team?.refreshWork?.(ready.map(row => row.name));
    // Each reviewed member gets one request. The next member is checked
    // against the latest roster even after a partial failure.
    for (const row of reviews) {
      if (!mounted.current) return;
      if (row.kind !== "ready") continue;
      const result: TeamResult = ready.includes(row)
        ? await applyTeamChange(row, live.current.api, () => current(row))
        : stale.has(row.name) ? { kind: "blocked", reason: CHANGED } : { kind: "skipped" };
      if (!mounted.current) return;
      setResults((previous) => new Map(previous).set(row.name, result));
    }
    await live.current.api.team?.refreshWork?.(reviews.map(row => row.name));
    if (!mounted.current) return;
    setRefresh(value => value + 1);
    busy.current = false;
    setStep("results");
  };

  const verifyAgain = async () => {
    if (busy.current) return;
    busy.current = true;
    await api.team?.refreshWork?.(reviews.map(row => row.name));
    if (mounted.current) setRefresh(value => value + 1);
    busy.current = false;
  };

  const edit = () => {
    targets.current = [];
    setSelected(selectedNow);
    setReviews([]);
    setStale(new Set());
    setChecked([]);
    setResults(new Map());
    setStep("draft");
  };

  const draft = step === "draft";
  const working = step === "previewing" || step === "applying";
  return (
    <div className="identity-form" data-testid="team-instructions">
      {draft && members.size === 0 ? <Notice tone="warn">No members are available to edit.</Notice> : null}
      {draft && members.size > 0 ? (
        <div className="identity-form__field">
          <span className="identity-form__label">Members · {selectedNow.length} selected</span>
          <div className="identity-form__options" role="group" aria-label="Members">
            {[...members].map(([name, agent]) => (
              <label key={name} className="identity-form__option">
                <input type="checkbox" checked={selected.includes(name)} onChange={() => setSelected(toggle(selected, name))}
                  data-testid={`team-member:${name}`} />
                <span className="identity-form__option-name">{agentDisplayTitle(agent)}</span>
                <span className="identity-form__option-meta">{name}</span>
              </label>
            ))}
          </div>
        </div>
      ) : null}
      <p className="identity-form__hint">Leave fields blank to keep each member’s settings. The gateway judges each change separately.</p>
      <label className="identity-form__field">
        <span className="identity-form__label">Replacement instructions</span>
        <textarea className="cc-input" aria-label="Replacement instructions" rows={5} readOnly={!draft}
          value={text} onChange={(event) => setText(event.currentTarget.value)} />
        <span className="identity-form__hint">
          New text replaces all instruction sections with one. A run in progress keeps its instructions.
        </span>
      </label>
      <Settings settings={settings} onChange={setSettings} draft={draft} />
      {"error" in proposal && <Notice tone="crit">{proposal.error}</Notice>}
      {draft ? (
        <Button size="sm" variant="primary" disabled={!selectedNow.length || !canPreview} onClick={preview}>
          Preview changes
        </Button>
      ) : null}
      {working ? (
        <span role="status">
          {step === "previewing" ? "Reading records and previewing changes…" : "Applying reviewed changes…"}
          {" "}Closing stops unsent changes.
        </span>
      ) : null}
      {step === "results" ? (
        <span role="status">
          The gateway confirmed {Array.from(results.values()).filter((r) => r.kind === "saved").length} of {checked.length} reviewed changes. Check each result below.
        </span>
      ) : null}
      {reviews.map((row) => {
        const agent = members.get(row.name);
        const result = results.get(row.name);
        const changed = stale.has(row.name);
        const saved = result?.kind === "saved" ? result.saved : undefined;
        const verify = !working && (saved || (!changed && (row.kind === "same" || step === "review")));
        return (
          <DrawerSection key={row.name} label={row.name} testId={`team-review:${row.name}`}>
            <div className="identity-form__field">
              {!agent ? <Notice tone="warn">This member is no longer available to edit.</Notice>
                : row.kind === "blocked" ? <Notice tone="crit">{row.reason}</Notice>
                : (
                  <>
                    {row.kind === "deferred" ? (
                      <Notice tone="warn">Deferred. A profile or runtime change would replace this member’s setup. Nothing will be sent for this member.</Notice>
                    ) : null}
                    {(row.kind === "ready" || row.kind === "deferred") && !result && !changed ? (
                      <>
                        <ReviewFields row={row} />
                        {step === "review" && row.kind === "ready" ? (
                          <label className="identity-form__option">
                            <input type="checkbox" checked={checked.includes(row.name)} onChange={() => setChecked(toggle(checked, row.name))}
                              data-testid={`team-reviewed:${row.name}`} />
                            I reviewed this change for {row.name}
                          </label>
                        ) : null}
                      </>
                    ) : null}
                    {changed && !result ? <Notice tone="warn">{CHANGED}</Notice>
                      : row.kind === "same" ? <StatusPill tone="neutral">Already matches · no change</StatusPill> : null}
                    {verify && (
                      <InstructionVerification api={api} agent={agent} record={row.record}
                        saved={saved} original={row.original} originalWork={row.originalWork}
                        expectedSet={(saved || row.kind === "same") && "set" in proposal ? proposal.set : undefined} refresh={refresh} />
                    )}
                  </>
                )}
              {result ? <Result result={result} api={api} /> : null}
            </div>
          </DrawerSection>
        );
      })}
      {!working ? (
        <div className="cc-btn-row identity-form__actions">
          {step === "review" ? (
            <Button variant="primary" size="sm" disabled={!ready.length} onClick={apply}>
              Apply reviewed ({ready.length})
            </Button>
          ) : null}
          {reviews.some((row) => members.has(row.name) && (
            (row.kind === "same" && !stale.has(row.name)) || results.get(row.name)?.kind === "saved"
          )) ? (
            <Button size="sm" onClick={verifyAgain}>Verify again</Button>
          ) : null}
          {!draft ? <Button size="sm" onClick={edit}>Edit selection</Button> : null}
          <Button size="sm" variant="ghost" onClick={onClose}>Close</Button>
        </div>
      ) : null}
    </div>
  );
}
