import React from "react";
import type { ConsoleAgent } from "../types";
import { instructionOutcomeWords, type AgentOutcome, type AgentRecord } from "../lib/identity-changes";
import { instructionObservation, matchesRecord } from "../lib/instruction-observation";
import { matchesTeamSet, type TeamSet } from "../lib/team-instructions";
import { SessionCheck } from "./AgentModelAndTools";
import type { IdentityChangesApi } from "../lib/use-identity-changes";
import { KeyValueList, StatusPill } from "../../../packages/console-components/src/panel-kit";

export function InstructionFacts({ agent, record }: { agent: ConsoleAgent; record: AgentRecord }) {
  const status = instructionObservation(record, agent);
  const words = { effective: "Effective", pending: "Pending", blocked: "Blocked" };
  return (
    <KeyValueList items={[
      { label: "Instructions", value: status ? (
        <><StatusPill tone={status.state === "effective" ? "ok" : status.state === "pending" ? "warn" : "crit"}>
          {words[status.state]}
        </StatusPill>{status.reason ? <> · {status.reason.replaceAll("_", " ")}</> : null}</>
      ) : "Unknown" },
      status ? { label: "Instruction revision", value: String(status.revision) } : null,
      status ? { label: "Recorded in session", value: String(status.recorded ?? "Unknown") } : null,
      status ? { label: "In effect", value: String(status.effective ?? "Unknown") } : null,
    ]} />
  );
}

/** Verify a reviewed record or the exact revision a write committed.
 * Never carry a previous answer into the next check or another session. */
export function InstructionVerification({ api, agent, original, originalWork, record, saved, expectedSet, refresh = 0 }: {
  api: IdentityChangesApi;
  agent: ConsoleAgent;
  original?: ConsoleAgent;
  originalWork?: string[];
  record: AgentRecord;
  saved?: AgentOutcome;
  expectedSet?: TeamSet;
  refresh?: number;
}) {
  const name = record.name;
  const expected = saved ?? record;
  const work = api.team?.workIds(name);
  const same = !original || (original.identity === agent.identity && original.member_id === agent.member_id &&
    original.agent_id === agent.agent_id && original.mob_id === agent.mob_id &&
    original.generation === agent.generation && original.session_id === agent.session_id);
  const sameWork = work && originalWork ? JSON.stringify(work.slice().sort()) === JSON.stringify(originalWork.slice().sort()) : undefined;
  const key = JSON.stringify([name, agent.mob_id, agent.session_id, agent.generation, expected.specDigest,
    expected.specRevision, expectedSet, refresh, Boolean(saved), same]);
  const read = api.team?.loadRecord;
  const [result, setResult] = React.useState<{ key: string; record?: AgentRecord }>();
  React.useEffect(() => {
    if (!read || !same) return;
    let active = true;
    void read(name).then(
      (record) => { if (active) setResult({ key, record }); },
      () => { if (active) setResult({ key }); },
    );
    return () => { active = false; };
  }, [key, name, read, same]);
  const current = result?.key === key && read && same ? result.record : undefined;
  const matches = sameWork !== false && current && matchesRecord(current, agent, expected) &&
    (!expectedSet || matchesTeamSet(current, expectedSet));
  const checkedSession = matches && agent.session_id && instructionObservation(current, agent) ? agent.session_id : null;
  const sessionKey = JSON.stringify([key, agent.state, agent.progress?.run_state, agent.progress?.in_flight_work,
    agent.progress?.last_progress_at_ms, agent.last_activity_ms, work, api.revision]);
  const checkSettings = expectedSet?.presentation_group || expectedSet?.clear_presentation_group || expectedSet?.context;
  const nextSession = saved?.instructions?.kind === "applies_at_next_session" ? saved.instructions : undefined;
  return (
    <div data-testid={`verify-instructions:${name}`} aria-live="polite">
      <KeyValueList items={[
        { label: "Session", value: !same ? "Changed" : agent.session_id || "Unknown" },
        { label: "Work at last read", value: sameWork === undefined ? "Unknown" : sameWork
          ? work?.length ? `Same items · ${work.join(", ")}` : "No open items" : "Changed" },
        { label: "Saved revision", value: matches ? String(current.specRevision) : "Unknown" },
      ]} />
      {!same || sameWork === false ? <p>The session or work changed. Check the member again.</p> : null}
      {checkSettings && (
        <p>{matches ? "Saved settings verified" : "Saved settings · Unknown"}</p>
      )}
      {nextSession ? <p>{instructionOutcomeWords(nextSession)}{nextSession.reason ? ` (${nextSession.reason})` : ""}</p> : null}
      {matches && !nextSession
        ? <InstructionFacts agent={agent} record={current} />
        : <p>{read && same && result?.key !== key ? "Checking instructions…" : "Instructions · Unknown"}</p>}
      {(api.loadRoutingStatus || api.loadResolvedTools) && (
        checkedSession
          ? <SessionCheck key={sessionKey} api={api} session={{ identity: name, sessionId: checkedSession }} />
          : <p>Model and tools · Unknown</p>
      )}
    </div>
  );
}
