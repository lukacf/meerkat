import React from "react";
import { Button, DrawerSection, Notice, StatusPill } from "../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../types";
import { agentDisplayTitle } from "../lib/agents";
import { instructionOutcomeWords, refusalSentence } from "../lib/identity-changes";
import {
  applyInstructions, CHANGED, editableTeam, previewInstructions, targetChanged,
  type TeamResult, type TeamReview, type TeamTarget,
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
    if (busy.current || step !== "draft" || !api.team || !selectedNow.length || !text.trim()) return;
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
      const review = await previewInstructions(target, text, team, () => current(target));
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
        ? await applyInstructions(row, live.current.api, () => current(row))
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
      <label className="identity-form__field">
        <span className="identity-form__label">Replacement instructions</span>
        <textarea className="cc-input" aria-label="Replacement instructions" rows={5} readOnly={!draft}
          value={text} onChange={(event) => setText(event.currentTarget.value)} />
        <span className="identity-form__hint">
          This replaces all instruction sections with one. Each change is independent and may require approval.
        </span>
      </label>
      {draft ? (
        <Button size="sm" variant="primary" disabled={!selectedNow.length || !text.trim()} onClick={preview}>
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
                    {row.kind === "ready" && !result && !changed ? (
                      <>
                        <div className="identity-form__field">
                          <span className="identity-form__label">
                            Current instructions{row.record.specRevision !== undefined ? ` · revision ${row.record.specRevision}` : ""}
                          </span>
                          {row.record.instructions.length ? row.record.instructions.map((section, index) => (
                            <textarea className="cc-input" readOnly key={index} rows={3} value={section}
                              aria-label={`${row.name} current instructions, section ${index + 1}`} />
                          )) : <span className="identity-form__hint">No instructions recorded.</span>}
                        </div>
                        <StatusPill tone={row.plan === "require_approval" ? "warn" : "ok"}>
                          {row.plan === "require_approval" ? "Needs approval" : row.plan === "notify" ? "Allowed with notification" : "Allowed"}
                        </StatusPill>
                        {step === "review" ? (
                          <label className="identity-form__option">
                            <input type="checkbox" checked={checked.includes(row.name)} onChange={() => setChecked(toggle(checked, row.name))}
                              data-testid={`team-reviewed:${row.name}`} />
                            I reviewed this replacement for {row.name}
                          </label>
                        ) : null}
                      </>
                    ) : null}
                    {changed && !result ? <Notice tone="warn">{CHANGED}</Notice>
                      : row.kind === "same" ? <StatusPill tone="neutral">Already matches · no change</StatusPill> : null}
                    {verify && (
                      <InstructionVerification api={api} agent={agent} record={row.record}
                        saved={saved} original={row.original} originalWork={row.originalWork}
                        expectedInstructions={saved || row.kind === "same" ? [text] : undefined} refresh={refresh} />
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
