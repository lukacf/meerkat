import React from "react";
import { Button, KitGlyph, PanelSection, RelativeTime } from "../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../types";
import type { AgentWorkItem, ConsoleInspectView } from "./AgentDetailsPanel";
import {
  inspectedSession,
  sessionModels,
  sessionTools,
  type AgentSession,
} from "../lib/agent-observations";
import { AgentSessionReadback, type Observation } from "./AgentSessionReadback";
import type { AgentOutcome } from "../lib/identity-changes";
import type { IdentityChangesApi } from "../lib/use-identity-changes";

export type AgentObservationApi = Partial<Pick<IdentityChangesApi,
  "revision" | "loadRoutingStatus" | "loadResolvedTools" | "loadObservedRecord" | "loadObservedTools"
>>;

export function AgentModelAndTools({ identity, view, agent, api, work, expected }: {
  identity: string;
  view: ConsoleInspectView;
  expected?: AgentOutcome;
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
    expected?.name, expected?.specRevision, expected?.specDigest, expected?.instructions?.kind,
    view.runtime_key, view.role, agent?.role, view.unobserved, agent?.unobserved, agent?.session_id,
    view.generation, view.state, agent?.mob_id, agent?.member_id, agent?.agent_id, agent?.generation, agent?.state,
    work?.map(item => [item.id, item.status, item.claimedAt]), api.revision,
    view.progress?.run_state, agent?.progress?.run_state, view.progress?.in_flight_work, agent?.progress?.in_flight_work,
    view.progress?.last_progress_at_ms, agent?.progress?.last_progress_at_ms,
    view.last_activity_ms, agent?.last_activity_ms, !!api.loadRoutingStatus, !!api.loadResolvedTools,
    !!api.loadObservedRecord, !!api.loadObservedTools,
  ]);
  return (
    <PanelSection label="Session settings" headerAs="h3" padded testId={`inspect-model-tools:${identity}`}>
      {session ? <SessionCheck key={key} api={api} session={session} agent={agent} expected={expected} /> : (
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

export function SessionCheck({ api, session, agent, expected }: {
  api: AgentObservationApi;
  session: AgentSession;
  agent?: ConsoleAgent;
  expected?: AgentOutcome;
}) {
  const [seen, setSeen] = React.useState<Observation | null>(null);
  const busy = seen !== null && (seen.models === undefined || seen.record === undefined
    || seen.tools === undefined || seen.families === undefined);
  const { identity } = session;

  function check() {
    if (busy) return;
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

  return (
    <div className="agent-readback">
      <div className="agent-readback__head">
        <Button icon={<KitGlyph name="refresh" />} size="sm" aria-disabled={busy}
          onClick={check} data-testid={`inspect-check:${identity}`}>
          {busy ? "Checking…" : "Check model and tools"}
        </Button>
        {seen && <RelativeTime value={seen.started} prefix="requested" />}
      </div>
      <p role="status">
        {!seen ? expected
          ? "Saved. Check which settings this session uses."
          : "Unknown until checked. Compare saved settings with this session without disturbing its work."
          : busy ? "Reading this session. A tool list may take until the current run ends."
          : "Each result reflects a separate read. Check again after changes."}
      </p>
      {seen && <AgentSessionReadback seen={seen} session={session} agent={agent} expected={expected} />}
    </div>
  );
}
