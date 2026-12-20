import type { ReactNode } from "react";
import { KeyValueList, RelativeTime, StatusPill } from "../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../types";
import { addedToolObservations, familyUsability, type AgentSession, type sessionModels, type SessionTools } from "../lib/agent-observations";
import { toolUnitTitle, type AgentTools } from "../lib/agent-tools";
import { instructionObservation, matchesRecord } from "../lib/instruction-observation";
import { hasNoMember, type AgentOutcome, type AgentRecord } from "../lib/identity-changes";

export interface Observation {
  started: number;
  record?: AgentRecord | null;
  models?: ReturnType<typeof sessionModels>;
  tools?: SessionTools | null;
  families?: AgentTools | null;
}

const states = {
  "in-use": ["ok", "In use"],
  pending: ["warn", "Pending"],
  blocked: ["crit", "Blocked"],
  different: ["warn", "Different"],
  live: ["neutral", "Live list"],
  recorded: ["neutral", "Recorded only"],
  unknown: ["neutral", "Unknown"],
  checking: ["neutral", "Checking…"],
} as const;

function Setting({ testId, label, state, status, children }: {
  testId: string;
  label: string;
  state: keyof typeof states;
  status?: string;
  children: ReactNode;
}) {
  const [tone, words] = states[state];
  return (
    <div className="agent-readback__setting" data-testid={testId} data-state={state}>
      <div className="agent-readback__head">
        <strong>{label}</strong>
        <StatusPill tone={tone}>{status ?? words}</StatusPill>
      </div>
      {children}
    </div>
  );
}

function Model({ identity, seen }: { identity: string; seen: Observation }) {
  const { models, record } = seen;
  const configured = record?.modelOverride && record.modelOverride !== record.model ? undefined : record?.model;
  const state = models === undefined || record === undefined ? "checking"
    : !configured || !models ? "unknown"
    : configured === models.effective ? "in-use"
    : models.pendingTarget === configured ? "pending" : "different";
  return (
    <Setting label="Model" state={state} testId={`inspect-model:${identity}`}>
      <KeyValueList items={[
        { label: "Configured model", value: record === undefined ? "Checking…"
          : configured ? `${configured} (${record?.modelOverride ? "Agent override" : "Profile default"})` : "Unknown" },
        { label: "Effective model", value: models === undefined ? "Checking…" : models?.effective ?? "Unknown" },
      ]} />
      {state === "pending" && <p>The session reports a pending switch to the saved model.</p>}
      {state === "different" && <p>{models?.baseline === configured
        ? "The session baseline matches. Check routing and overrides for the current model."
        : "The session is using another model. Check again after the next run."}</p>}
      <details>
        <summary>Routing and overrides</summary>
        <KeyValueList items={[
          { label: "Session baseline", value: models === undefined ? "Checking…" : models?.baseline ?? "Unknown" },
          { label: "Session provider", value: models?.provider ?? "Unknown" },
          { label: "Turn override", value: models?.turn ?? "Unknown" },
          { label: "Operation override", value: models?.operation ?? "Unknown" },
          { label: "Pending switch", value: models?.pending ?? "Unknown" },
        ]} />
      </details>
    </Setting>
  );
}

function instructionReason(reason: string | undefined) {
  switch (reason) {
    case "delivery_owed": return "Waiting for delivery to this session. A run starting now may still use earlier instructions.";
    case "awaiting_run_start": return "Recorded for the next run. Work in progress keeps its earlier instructions.";
    case "lowering_unavailable": return "The session could not confirm how to send the instructions to this model.";
    case "member_host_unsupported": return "This host cannot deliver instructions to a running agent.";
    case "slot_managed_by_activation": return "This session manages its own instructions.";
    case "durability_unavailable": return "This session cannot store instructions durably.";
    case "owned_by_session": return "The session controls this instruction.";
    case "owned_by_other_mob": return "Another team controls this instruction.";
    default: return reason?.replaceAll("_", " ");
  }
}

function Instructions({ agent, record, nextSession }: {
  agent: ConsoleAgent;
  record: AgentRecord;
  nextSession: boolean;
}) {
  const observation = nextSession ? undefined : instructionObservation(record, agent);
  const state = nextSession ? "pending" : observation?.state === "effective" ? "in-use" : observation?.state ?? "unknown";
  const reason = nextSession ? "Saved for a new conversation. This session cannot apply the change."
    : instructionReason(observation?.reason);
  return (
    <Setting label="Standing instructions" state={state} testId={`inspect-charter:${record.name}`}>
      <KeyValueList items={[
        { label: "Saved instructions", value: observation ? `Revision ${observation.revision}`
          : record.instructions.length ? "Saved · revision unknown" : "None" },
        { label: "In effect", value: observation?.effective ? `Revision ${observation.effective}` : "Unknown" },
      ]} />
      {reason && <p>{reason}</p>}
      {record.instructions.length > 0 && (
        <details>
          <summary>Read saved instructions</summary>
          {record.instructions.map((text, i) => <div className="agent-readback__text" key={i}>{text}</div>)}
        </details>
      )}
    </Setting>
  );
}

function toolNames(names: string[]) {
  if (names.length <= 6) return names.join(", ") || "None";
  return (
    <details>
      <summary>{names.length} tools</summary>
      {names.join(", ")}
    </details>
  );
}

function Tools({ session, seen }: { session: AgentSession; seen: Observation }) {
  const { tools, record, families } = seen;
  const rows = familyUsability(record ?? null, session, tools ?? null, families ?? null);
  const added = addedToolObservations(record ?? null, session, tools ?? null, families ?? null);
  const overrides = record && record.toolOverrides.state !== "unreadable" ? record.toolOverrides.overrides : null;
  const choices = overrides && Object.entries(overrides.families)
    .map(([id, value]) => `${toolUnitTitle({ kind: "family", id })} (${value})`);
  const busy = tools === undefined || record === undefined || families === undefined;
  const state = busy ? "checking" : tools?.source === "recorded" ? "recorded"
    : tools?.source !== "live" ? "unknown"
    : !added.length ? "live"
    : added.every(entry => entry.state === "usable") ? "in-use"
    : added.some(entry => entry.state === "blocked") ? "blocked"
    : added.some(entry => entry.state === "absent") ? "different" : "unknown";
  return (
    <Setting label="Tools" state={state} testId={`inspect-tools:${session.identity}`}
      status={state === "in-use" ? "Additions usable" : state === "blocked" ? "Access blocked" : undefined}>
      <KeyValueList items={[
        { label: "Saved families", value: record === undefined ? "Checking…"
          : choices ? choices.join(", ") || "Profile defaults" : "Unknown" },
        !added.length && { label: "Saved additions", value: record === undefined ? "Checking…" : overrides ? "None" : "Unknown" },
      ]} />
      {added.length > 0 && (
        <>
          <span className="agent-details__part-label">Saved additions</span>
          <KeyValueList items={added.map(({ name, words }) => ({ label: name, value: busy ? "Checking…" : words }))} />
        </>
      )}
      <KeyValueList items={[
        { label: "Live tools", value: tools === undefined ? "Checking…" : tools?.source === "live"
          ? toolNames(tools.names) : "Unknown" },
        tools?.source === "recorded" && { label: "Last recorded build", value: toolNames(tools.names) },
        tools?.source === "recorded" && tools.revision !== undefined && { label: "Tool record revision", value: tools.revision },
        tools?.source === "recorded" && tools.publishedAt !== undefined &&
          { label: "Recorded", value: <RelativeTime value={tools.publishedAt} /> },
        tools?.source === "no_build_recorded" && { label: "Last recorded build", value: "No build recorded" },
        !rows.length && { label: "Usable tools", value: busy ? "Checking…" : "Unknown" },
      ]} />
      {state === "different" || state === "recorded"
        ? <p>Check again after the next run. A saved choice may still be waiting for a new build.</p>
        : <p>Visibility alone does not grant access. Each call still follows the agent’s policy.</p>}
      {rows.length > 0 && (
        <details>
          <summary>Tool families</summary>
          <p>Usable means the agent can call at least one tool in the family.</p>
          <KeyValueList items={rows} />
        </details>
      )}
    </Setting>
  );
}

/** A receipt names one revision. If it cannot be verified, never pair a
 * previous record with the new save, even when the session ID survived. */
export function AgentSessionReadback({ seen, session, agent, expected }: {
  seen: Observation;
  session: AgentSession;
  agent?: ConsoleAgent;
  expected?: AgentOutcome;
}) {
  const { record } = seen;
  if (expected && record === undefined) return null;
  const stale = record && (hasNoMember(record) || (session.profile && session.profile !== record.profile));
  if (expected && (stale || !agent || !record || !matchesRecord(record, agent, expected))) {
    return (
      <>
        <p role="status">The saved record could not be matched to this session. Only session readings are shown.</p>
        <Model identity={session.identity} seen={{ ...seen, record: null }} />
        <Tools session={session} seen={{ ...seen, record: null, families: null }} />
      </>
    );
  }
  // A name and session on routing and resolved tools still identify those
  // observations independently when the roster disagrees with the record.
  const current = stale ? { ...seen, record: null } : seen;
  return (
    <>
      {stale && <p role="status">The record and the roster disagree. Only session readings are shown.</p>}
      {expected && record && <p>Saved revision {record.specRevision} verified.</p>}
      {current.record?.buildReleaseOwed && (
        <p role="status" data-testid="inspect-build-pending">
          <StatusPill tone="warn">Switch pending</StatusPill>{" "}
          The host still needs to release the previous runtime. Check the model and tools again after work finishes.
        </p>
      )}
      <Model identity={session.identity} seen={current} />
      {agent && current.record && <Instructions agent={agent} record={current.record}
        nextSession={expected?.instructions?.kind === "applies_at_next_session"} />}
      <Tools session={session} seen={current} />
    </>
  );
}
