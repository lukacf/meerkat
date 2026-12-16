import React from "react";
import type { IdentityInspectViewState } from "@console-core";
import { Button, KeyValueList, PanelSection, RelativeTime } from "../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../types";
import type { AgentWorkItem } from "./AgentDetailsPanel";
import {
  familyUsability,
  inspectedSession,
  sessionModels,
  sessionTools,
  type AgentSession,
  type SessionTools,
} from "../lib/agent-observations";
import type { AgentTools } from "../lib/agent-tools";
import type { AgentRecord } from "../lib/identity-changes";
import type { IdentityChangesApi } from "../lib/use-identity-changes";

export type AgentObservationApi = Partial<Pick<IdentityChangesApi,
  "revision" | "loadRoutingStatus" | "loadResolvedTools" | "loadObservedRecord" | "loadObservedTools"
>>;

export function AgentModelAndTools({ identity, view, agent, api, work }: {
  identity: string;
  view: IdentityInspectViewState;
  agent?: ConsoleAgent;
  work?: readonly AgentWorkItem[];
  api: AgentObservationApi;
}) {
  if (!api.loadRoutingStatus && !api.loadResolvedTools) return null;
  const session = inspectedSession(identity, view, agent);
  // Remount on a new binding or turn, including while a read is in flight.
  // A routine reinspection of the same facts must not repeat a tools read.
  const key = JSON.stringify([
    identity, session?.sessionId, view.continuity?.agent_runtime_id, view.continuity?.generation,
    view.generation, view.state, agent?.mob_id, agent?.member_id, agent?.agent_id, agent?.generation, agent?.state,
    work?.map(item => [item.id, item.status, item.claimedAt]), api.revision,
    view.progress?.run_state, agent?.progress?.run_state, view.progress?.in_flight_work, agent?.progress?.in_flight_work,
    view.progress?.last_progress_at_ms, agent?.progress?.last_progress_at_ms,
    view.last_activity_ms, agent?.last_activity_ms, !!api.loadRoutingStatus, !!api.loadResolvedTools,
    !!api.loadObservedRecord, !!api.loadObservedTools,
  ]);
  return (
    <PanelSection label="Model and tools" headerAs="h3" padded testId={`inspect-model-tools:${identity}`}>
      {session ? <SessionCheck key={key} api={api} session={session} /> : (
        <p className="agent-details__muted">Unknown. The current session could not be verified.</p>
      )}
    </PanelSection>
  );
}

async function read<T>(load: ((identity: string) => Promise<T>) | undefined, identity: string): Promise<T | null> {
  try {
    return load ? await load(identity) : null;
  } catch {
    return null;
  }
}

interface Observation {
  started: number;
  record?: AgentRecord | null;
  models?: ReturnType<typeof sessionModels>;
  tools?: SessionTools | null;
  families?: AgentTools | null;
}

export function SessionCheck({ api, session }: { api: AgentObservationApi; session: AgentSession }) {
  const [seen, setSeen] = React.useState<Observation | null>(null);
  const busy = seen !== null && (seen.models === undefined || seen.record === undefined
    || seen.tools === undefined || seen.families === undefined);
  const { identity } = session;

  function check() {
    setSeen({ started: Date.now() });
    const add = (values: Partial<Observation>) => setSeen(current => current && { ...current, ...values });
    void read(api.loadObservedRecord, identity).then(record => {
      add({ record: record?.name === identity ? record : null });
    });
    void read(api.loadRoutingStatus, identity).then(value => add({ models: sessionModels(value, session) }));
    // Reading a busy session's tools can take until its run ends. Show the
    // independent routing answer without waiting for either tools read.
    void read(api.loadResolvedTools, identity).then(value => add({ tools: sessionTools(value, session) }));
    void read(api.loadResolvedTools && api.loadObservedTools, identity).then(result => {
      add({ families: result?.kind === "tools" ? result.tools : null });
    });
  }

  const record = seen?.record;
  const models = seen?.models;
  const tools = seen?.tools;
  const rows = familyUsability(record ?? null, session, tools ?? null, seen?.families ?? null);
  return (
    <>
      <div className="agent-details__part">
        <div className="agent-details__part-head">
          <Button size="sm" disabled={busy} onClick={check}>
            {busy ? "Checking…" : "Check model and tools"}
          </Button>
          {seen && <RelativeTime value={seen.started} prefix="requested" />}
        </div>
        <p role="status" className="agent-details__muted">
          {!seen ? "Unknown until checked. This read leaves the agent and its work undisturbed."
            : busy ? "Reading this session. A tool list may take until the current run ends."
            : "Each result reflects a separate read. Check again after changes."}
        </p>
      </div>
      {seen && (
        <KeyValueList items={[
          { label: "Configured model", value: record === undefined ? "Checking…"
            : record?.model ? `${record.model} (${record.modelOverride ? "Agent override" : "Profile default"})` : "Unknown" },
          { label: "Session baseline", value: models === undefined ? "Checking…" : models?.baseline ?? "Unknown" },
          { label: "Effective model", value: models === undefined ? "Checking…" : models?.effective ?? "Unknown" },
          { label: "Session provider", value: models?.provider ?? "Unknown" },
          { label: "Turn override", value: models?.turn ?? "Unknown" },
          { label: "Operation override", value: models?.operation ?? "Unknown" },
          { label: "Pending switch", value: models?.pending ?? "Unknown" },
        ]} />
      )}
      {seen && (
        <div className="agent-details__part">
          <KeyValueList items={[
            { label: "Live tools", value: tools === undefined ? "Checking…" : tools?.source === "live"
              ? tools.names.join(", ") || "None" : "Unknown" },
            tools?.source === "recorded" && { label: "Last recorded build", value: tools.names.join(", ") || "None" },
            tools?.source === "recorded" && tools.revision !== undefined && { label: "Tool record revision", value: tools.revision },
            tools?.source === "recorded" && tools.publishedAt !== undefined &&
              { label: "Recorded", value: <RelativeTime value={tools.publishedAt} /> },
            tools?.source === "no_build_recorded" && { label: "Last recorded build", value: "No build recorded" },
            !rows.length && { label: "Usable tools", value: busy ? "Checking…" : "Unknown" },
          ]} />
          {rows.length > 0 && (
            <>
              <span className="agent-details__part-label">Tool families</span>
              <p className="agent-details__muted">Usable means the agent can call at least one tool in the family.</p>
              <KeyValueList items={rows} />
            </>
          )}
        </div>
      )}
    </>
  );
}
