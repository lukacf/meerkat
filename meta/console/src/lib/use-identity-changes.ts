// The console's changes of long-term agents, as one object the panels call:
// it sends each change under its request id, reads the answer, keeps the
// requests of this page that wait for a person's decision, and tells the
// console when the roster may have changed.

import React from "react";

import { createConsoleId } from "./id";
import {
  answeredRefusalOf,
  hasNoMember,
  identityRefusalOf,
  parseAgentPage,
  parseAgentRecord,
  parseChangePlan,
  parseIdentityDirectory,
  parseIdentityOutcome,
  readAllPages,
  schedulesOweRetry,
  type AgentRecord,
  type AgentSummary,
  type ChangePlan,
  type DirectoryPeer,
  type DirectoryProfile,
  type DirectoryRequester,
  type IdentityChangeFlags,
  type IdentityChangeKind,
  type IdentityOutcome,
  type IdentityRefusal,
} from "./identity-changes";
import { errorMessage } from "./errors";
import { parseAgentTools, toolsAccessRefused, type AgentTools } from "./agent-tools";

/** The console commands of the family (lib/headless.ts). */
export type IdentityCommand =
  | "createAgent"
  | "updateAgent"
  | "archiveAgent"
  | "unarchiveAgent"
  | "removeAgent"
  | "withdrawAgentChange"
  | "getAgentRecord"
  | "listAgentRecords"
  | "getAgentChange"
  | "listAgentDirectory"
  | "getAgentTools"
  | "getResolvedTools"
  | "getRoutingStatus"
  | "planAgentChange";

/** Runs one command of the family and answers its result; a refusal is the
 * transport's error with the family's JSON-RPC error on it. `about` is the
 * agent the command is made for, by the console's key for it: the command
 * is sent to that agent's team, whatever name its params carry. */
export type IdentityCommandRunner = (
  command: IdentityCommand,
  params: Record<string, unknown>,
  about?: string,
  /** `automatic`: the console makes this read on its own (with every read
   * of its lists), so it is not made for an agent whose team is not loaded. */
  by?: { automatic?: boolean },
) => Promise<unknown>;

const CHANGE_COMMANDS: Readonly<Record<IdentityChangeKind, IdentityCommand>> = {
  create: "createAgent",
  update: "updateAgent",
  archive: "archiveAgent",
  unarchive: "unarchiveAgent",
  remove: "removeAgent",
};

/** What sending a change came to. */
export type IdentityChangeResult =
  | { kind: "outcome"; outcome: IdentityOutcome; receiptAfterIncompleteFollow?: true }
  | { kind: "refused"; refusal: IdentityRefusal }
  /** No answer the console can read: the change may or may not have been
   * made. Sending the same request again under the same id is safe. */
  | { kind: "failed"; message: string };

/** What asking the gateway about a change came to. */
export type IdentityPlanResult =
  | { kind: "plan"; plan: ChangePlan }
  /** The gateway refuses the change as planned. */
  | { kind: "refused"; refusal: IdentityRefusal }
  /** The gateway said nothing the console can use: no answer came, it
   * could not be read, or the gateway plans no change for the console. The
   * change is judged when it is sent. */
  | { kind: "unknown" };

/** What reading an agent's tools came to. */
export type AgentToolsResult =
  /** The gateway's answer, as the model reads it (lib/agent-tools.ts). */
  | { kind: "tools"; tools: AgentTools }
  /** The read was answered with a refusal: the family's own (no agent of
   * that name, which is also what a caller who may not see the agent is
   * told; no such profile), or another the gateway answered. */
  | { kind: "refused"; refusal: IdentityRefusal }
  /** No answer the console can read: the call was lost, or it answered no
   * units. Nothing is known of the tools, and nothing is assumed. */
  | { kind: "unreadable" };

/** A request of this page that waits for a person's decision. */
export interface PendingIdentityRequest {
  requestId: string;
  /** The decision the gateway answered the request with. */
  decisionId: string;
  change: IdentityChangeKind;
  /** The agent as people know it. */
  name: string;
  deadlineMs: number;
}

/** A request of this page that waited for a decision and ended refused. */
export interface EndedIdentityRequest {
  requestId: string;
  /** The refusal the operation's read answered. */
  refusal: IdentityRefusal;
}

export interface IdentityDirectory {
  profiles: DirectoryProfile[];
  peers: DirectoryPeer[];
  /** Who the caller is for the host's rules, where the gateway says. */
  requester?: DirectoryRequester;
}

export interface IdentityChangesApi {
  flags: IdentityChangeFlags;
  /** These reads and team operations only reach already loaded teams. */
  loadObservedRecord?: (name: string) => Promise<AgentRecord>;
  loadObservedTools?: (name: string) => Promise<AgentToolsResult>;
  loadRoutingStatus?: (identity: string) => Promise<unknown>;
  loadResolvedTools?: (identity: string) => Promise<unknown>;
  team?: {
    workIds(name: string): string[] | undefined;
    refreshWork?(names: string[]): Promise<void>;
    loadRecord(name: string): Promise<AgentRecord>;
    plan: IdentityChangesApi["plan"];
    change: IdentityChangesApi["change"];
  };
  /** Counts up whenever a change of this page may have changed an agent:
   * what a panel reads again on. */
  revision: number;
  /** A new request id, for one action. */
  mintRequestId(): string;
  /** What a create or an update may name: every page. `about` is the agent
   * an update is made for: the directory is the one of that agent's team. */
  loadDirectory(about?: string): Promise<IdentityDirectory>;
  /** One agent's record, read now: its spec digest is what a change of it
   * names. */
  loadRecord(name: string): Promise<AgentRecord>;
  /** The tool families of the agent `name`, or of `profile` alone (what a
   * new agent of it would get); with both, the agent as it would stand on
   * that profile. Read now, and only when it is called: the console reads
   * no tools on its own. Null where the gateway does not serve the read:
   * then there is nothing to show of tools, and no section for them. */
  loadTools: ((asked: { name?: string; profile?: string }) => Promise<AgentToolsResult>) | null;
  /** The agents without a member, so without a row of the roster: the
   * archived ones, and those that still wait for their host. */
  loadOffRoster(): Promise<AgentSummary[]>;
  /** Send `request` as the change `change` under `requestId`. `name` is
   * the agent as people know it, kept with a request that waits for a
   * decision. */
  change(change: IdentityChangeKind, request: Record<string, unknown>, requestId: string, name: string): Promise<IdentityChangeResult>;
  /** Ask the gateway what `request` as the change `change` would get.
   * Nothing is held and nothing is written, and the question has a request
   * id of its own: the change, when it is sent, is another request. */
  plan(change: IdentityChangeKind, request: Record<string, unknown>): Promise<IdentityPlanResult>;
  /** Withdraw this page's own request that waits for a decision. */
  withdraw(requestId: string): Promise<IdentityChangeResult | { kind: "withdrawn" }>;
  /** This page's requests that wait for a decision. */
  pending: PendingIdentityRequest[];
  /** This page's requests that waited for a decision and ended refused,
   * each with the refusal the gateway answered when the request was read
   * again. A request that ended in a change, or of which the gateway says
   * nothing more, is not among them. */
  ended: EndedIdentityRequest[];
  /** A committed edit found while refreshing this exact pending
   * request. No further read, including on a sleeping team. */
  editReceipt?(entry: PendingIdentityRequest): IdentityOutcome | undefined;
  /** Read each waiting request again: a decided or ended one leaves the
   * list. */
  refreshPending(): Promise<void>;
}

/** A failed call as a result: a refusal when the call was answered (or
 * never sent), "no answer" only when none came. */
function failure(error: unknown): IdentityChangeResult {
  const refusal = answeredRefusalOf(error);
  return refusal ? { kind: "refused", refusal } : { kind: "failed", message: errorMessage(error) };
}

/**
 * The family for the panels. `run` carries a command out; `onChanged` is
 * called after a change that committed or may have. `readable` says that
 * the gateway serves the family's reads: the archived agents are then
 * listed even where no change is offered, and the flags alone decide the
 * controls. `toolsReadable` says that the gateway serves the read of an
 * agent's tools; where it is not said, the read is not served. Null while
 * the gateway serves neither the changes nor the reads.
 */
export function useIdentityChanges({
  flags,
  readable,
  toolsReadable = false,
  recordReadable = readable,
  routingReadable = false,
  resolvedReadable = false,
  workIds,
  refreshWork,
  run,
  onChanged,
}: {
  flags: IdentityChangeFlags;
  readable: boolean;
  toolsReadable?: boolean;
  recordReadable?: boolean;
  routingReadable?: boolean;
  resolvedReadable?: boolean;
  workIds?: (name: string) => string[] | undefined;
  refreshWork?: (names: string[]) => Promise<void>;
  run: IdentityCommandRunner;
  onChanged: () => void;
}): IdentityChangesApi | null {
  const [pending, setPending] = React.useState<PendingIdentityRequest[]>([]);
  const [ended, setEnded] = React.useState<EndedIdentityRequest[]>([]);
  const [revision, setRevision] = React.useState(0);
  const workRef = React.useRef(workIds);
  workRef.current = workIds;
  const refreshWorkRef = React.useRef(refreshWork);
  refreshWorkRef.current = refreshWork;
  const runRef = React.useRef(run);
  runRef.current = run;
  const changedRef = React.useRef(onChanged);
  changedRef.current = onChanged;
  const pendingRef = React.useRef(pending);
  pendingRef.current = pending;

  // The agent each request of this page was made for, by request id: a
  // request that waits for a decision is read again and withdrawn by its
  // id alone, and still goes where its agent is.
  const aboutRef = React.useRef(new Map<string, string>());
  // A receipt confirms the identity change alone. Remember whether the
  // last change reply left schedules outstanding, without keeping its list.
  const sentRef = React.useRef(new Map<string, "sent" | "schedules_incomplete">());
  const api = React.useMemo(() => {
    const changed = () => {
      setRevision((current) => current + 1);
      changedRef.current();
    };
    // Every command of an agent's change is made for one agent: the one
    // the person acted on, never one named by an answer.
    const ask = (command: IdentityCommand, params: Record<string, unknown>, about?: string): Promise<unknown> =>
      about ? runRef.current(command, params, about) : runRef.current(command, params);
    // "automatic" is the transport's no-wake mode. A team action is
    // explicitly requested, but is never permission to load a sleeping mob.
    const loaded: typeof ask = (command, params, about) => {
      if (!about) return Promise.reject(new Error("A team member is required."));
      return runRef.current(command, params, about, { automatic: true });
    };
    const loadObservedRecord = async (name: string): Promise<AgentRecord> => {
      const raw = await loaded("getAgentRecord", { name }, name);
      if (!raw || typeof raw !== "object" || !("instructions" in raw) || !Array.isArray(raw.instructions)
          || raw.instructions.some(entry => typeof entry !== "string")) {
        throw new Error("The agent's saved instructions were not readable.");
      }
      const record = parseAgentRecord(raw);
      if (!record || record.name !== name) throw new Error("No matching agent record.");
      return record;
    };
    const agentOf = (request: Record<string, unknown>): string | undefined =>
      typeof request.name === "string" && request.name ? request.name : undefined;
    const loadRecord = async (name: string): Promise<AgentRecord> => {
      const record = parseAgentRecord(await ask("getAgentRecord", { name }, name));
      if (!record) throw new Error("The gateway's answer was not an agent's record.");
      // The record of the agent asked for, under the key it was asked by:
      // a change built from it names that agent, whatever the answer calls it.
      return record.name === name ? record : { ...record, name };
    };
    // Keep the receipt only while the original form holds this request.
    // Neither a later request for the same name nor a re-opened form can
    // inherit it. The submitted settings stay in the form.
    const pendingEdits = new WeakMap<PendingIdentityRequest, {
      operation: string; agent: string; receipt?: IdentityOutcome;
    }>();
    const makeChange = (send: typeof ask): IdentityChangesApi["change"] => async (kind, request, requestId, name) => {
      let answer: unknown;
      const about = agentOf(request);
      if (about) aboutRef.current.set(requestId, about);
      const sentAgain = sentRef.current.has(requestId);
      if (!sentAgain) sentRef.current.set(requestId, "sent");
      const waits = (outcome: Extract<IdentityOutcome, { outcome: "pending_decision" }>): IdentityChangeResult => {
        const entry = { requestId, decisionId: outcome.decisionId, change: kind, name, deadlineMs: outcome.deadlineMs };
        if (kind === "update" && about && outcome.operationId.trim()) {
          pendingEdits.set(entry, { operation: outcome.operationId, agent: about });
        }
        setPending((current) => [...current.filter((row) => row.requestId !== requestId), entry]);
        return { kind: "outcome", outcome };
      };
      // The change was made (or is committed with its host's preparation
      // pending): the request waits for nothing, and the roster is read again.
      const made = (
        outcome: Extract<IdentityOutcome, { outcome: "done" | "pending_preparation" }>,
        source: "change" | "receipt",
      ): IdentityChangeResult => {
        setPending((current) => current.filter((entry) => entry.requestId !== requestId));
        changed();
        if (source === "change") {
          // A superseded change also answers directly, with no work left.
          sentRef.current.set(requestId, schedulesOweRetry(outcome) ? "schedules_incomplete" : "sent");
        } else if (sentRef.current.get(requestId) === "schedules_incomplete") {
          return { kind: "outcome", outcome, receiptAfterIncompleteFollow: true };
        }
        return { kind: "outcome", outcome };
      };
      try {
        answer = await send(CHANGE_COMMANDS[kind], { ...request, request_id: requestId }, about);
      } catch (error) {
        const result = failure(error);
        // A lost answer may be a change that was made.
        if (result.kind === "failed") changed();
        // A request that is sent AGAIN and refused is not judged by that
        // refusal alone. Its first answer may have been lost after the
        // gateway held it for a person's decision, or after the gateway
        // made the change; and a gateway may judge a request that is sent
        // again anew, against the team as it has become, before it finds
        // the one it holds. The refusal of the request sent again neither
        // ends a held request nor undoes a change. So the operation is
        // read, and where it says that the request waits, or that the
        // change was made, that is the answer: a decision is not lost, and
        // a change that was made is not said to have changed nothing.
        // A request the console itself did not send is not read for.
        if (result.kind === "refused" && sentAgain && result.refusal.origin !== "console") {
          let read: IdentityOutcome | null = null;
          let answered = true;
          try {
            read = parseIdentityOutcome(await send("getAgentChange", { request_id: requestId }, about));
          } catch {
            answered = false;
          }
          if (read?.outcome === "pending_decision") return waits(read);
          if (read?.outcome === "done" || read?.outcome === "pending_preparation") return made(read, "receipt");
          // The read gave no answer: a request this page already shows as
          // waiting is still said to wait, by what the page holds of it.
          const shown = answered ? undefined : pendingRef.current.find((entry) => entry.requestId === requestId);
          if (shown) return { kind: "outcome", outcome: { outcome: "pending_decision", operationId: "", decisionId: shown.decisionId, deadlineMs: shown.deadlineMs } };
        }
        return result;
      }
      const outcome = parseIdentityOutcome(answer);
      if (!outcome) {
        changed();
        return { kind: "failed", message: "The gateway's answer could not be read." };
      }
      if (outcome.outcome === "refused") return { kind: "refused", refusal: outcome.refusal };
      if (outcome.outcome === "pending_decision") return waits(outcome);
      if (outcome.outcome === "done" || outcome.outcome === "pending_preparation") return made(outcome, "change");
      setPending((current) => current.filter((entry) => entry.requestId !== requestId));
      changed();
      return { kind: "outcome", outcome };
    };
    const readTools = (send: typeof ask) => async (asked: { name?: string; profile?: string }): Promise<AgentToolsResult> => {
      const name = asked.name || undefined;
      const profile = asked.profile || undefined;
      // A read that names neither is no question: nothing is asked.
      if (!name && !profile) return { kind: "unreadable" };
      let answer: unknown;
      try {
        // A read for an agent is about that agent, and goes to its team.
        answer = await send("getAgentTools", { ...(name ? { name } : {}), ...(profile ? { profile } : {}) }, name);
      } catch (error) {
        // An answered refusal is kept apart from a call that was lost, as
        // for every other call of the family.
        const refusal = answeredRefusalOf(error);
        return refusal ? { kind: "refused", refusal } : { kind: "unreadable" };
      }
      // Whether there is an agent is the question's, never the answer's.
      const tools = parseAgentTools(answer, name ? { name } : {});
      return tools ? { kind: "tools", tools } : { kind: "unreadable" };
    };
    const makePlan = (send: typeof ask): IdentityChangesApi["plan"] => async (kind, request): Promise<IdentityPlanResult> => {
      let answer: unknown;
      try {
        answer = await send("planAgentChange", { ...request, change: kind, request_id: createConsoleId("agent-plan") }, agentOf(request));
      } catch (error) {
        // The family's own refusal is the gateway's judgment of the
        // change. So is one refusal of the gateway's own: that it takes
        // no tool choices from the caller, which it answers a change
        // that names tool choices or would carry stored ones, and the
        // plan of one. A plan that was not answered, not asked or
        // refused as a read says nothing about the change.
        const refusal = identityRefusalOf(error);
        if (refusal) return { kind: "refused", refusal };
        const answered = answeredRefusalOf(error);
        return answered?.origin === "gateway" && toolsAccessRefused(answered) ? { kind: "refused", refusal: answered } : { kind: "unknown" };
      }
      const plan = parseChangePlan(answer);
      return plan ? { kind: "plan", plan } : { kind: "unknown" };
    };
    return {
      loadObservedRecord,
      loadRoutingStatus: (identity: string) => loaded("getRoutingStatus", { identity }, identity),
      loadResolvedTools: (identity: string) => loaded("getResolvedTools", { identity }, identity),
      team: {
        workIds: (name: string) => workRef.current?.(name),
        refreshWork: async (names: string[]) => { await refreshWorkRef.current?.(names); },
        loadRecord: loadObservedRecord,
        plan: makePlan(loaded),
        change: makeChange(loaded),
      },
      mintRequestId: () => createConsoleId("agent-change"),
      loadDirectory: async (about?: string): Promise<IdentityDirectory> => {
        const profiles: DirectoryProfile[] = [];
        // Who asks is one fact of the read, however many pages it has: the
        // first page that says it is kept.
        let requester: DirectoryRequester | undefined;
        const peers = await readAllPages(async (after) => {
          const page = parseIdentityDirectory(await ask("listAgentDirectory", after ? { after } : {}, about));
          requester ??= page.requester;
          for (const profile of page.profiles) {
            if (!profiles.some((known) => known.profile === profile.profile)) profiles.push(profile);
          }
          return { items: page.peers, next: page.next };
        });
        return { profiles, peers, ...(requester ? { requester } : {}) };
      },
      loadRecord,
      loadTools: readTools(ask),
      loadObservedTools: (name: string) => readTools(loaded)({ name }),
      loadOffRoster: async (): Promise<AgentSummary[]> => {
        const agents = await readAllPages(async (after) => {
          const page = parseAgentPage(await runRef.current("listAgentRecords", { include_archived: true, ...(after ? { after } : {}) }));
          return { items: page.agents, next: page.next };
        });
        return agents.filter(hasNoMember);
      },
      change: makeChange(ask),
      plan: makePlan(ask),
      withdraw: async (requestId: string): Promise<IdentityChangeResult | { kind: "withdrawn" }> => {
        try {
          await ask("withdrawAgentChange", { request_id: requestId }, aboutRef.current.get(requestId));
        } catch (error) {
          return failure(error);
        }
        setPending((current) => current.filter((entry) => entry.requestId !== requestId));
        return { kind: "withdrawn" };
      },
      editReceipt: (entry: PendingIdentityRequest) => pendingEdits.get(entry)?.receipt,
      refreshPending: async (): Promise<void> => {
        const settled: string[] = [];
        const refused: EndedIdentityRequest[] = [];
        let committed = false;
        for (const entry of pendingRef.current) {
          let outcome: IdentityOutcome | null;
          try {
            // The console's own read, made with every read of its lists: it
            // is not made for an agent whose team is not loaded (the team
            // would be loaded again each time). The request stays listed.
            const about = aboutRef.current.get(entry.requestId);
            outcome = parseIdentityOutcome(about
              ? await runRef.current("getAgentChange", { request_id: entry.requestId }, about, { automatic: true })
              : await runRef.current("getAgentChange", { request_id: entry.requestId }));
          } catch {
            continue;
          }
          if (!outcome || outcome.outcome === "pending_decision") continue;
          const edit = pendingEdits.get(entry);
          if (edit && outcome.outcome === "done" && outcome.operationId === edit.operation
              && outcome.agents.length === 1 && outcome.agents[0].name === edit.agent
              && outcome.agents[0].state === "committed") {
            edit.receipt = outcome;
          }
          settled.push(entry.requestId);
          if (outcome.outcome === "done" || outcome.outcome === "pending_preparation") committed = true;
          // A request that ended refused: the refusal is kept, so that what
          // became of the request can be said where it was made.
          if (outcome.outcome === "refused") refused.push({ requestId: entry.requestId, refusal: outcome.refusal });
        }
        if (settled.length === 0) return;
        // Set before the request leaves the list, in the one update: a
        // panel that sees the request gone finds its refusal already here.
        if (refused.length > 0) setEnded((current) => [...current.filter((entry) => !settled.includes(entry.requestId)), ...refused]);
        setPending((current) => current.filter((entry) => !settled.includes(entry.requestId)));
        if (committed) changed();
      },
    };
  }, []);

  const { available, canCreate, canChange, canRemove } = flags;
  const teamAvailable = canChange && recordReadable && Boolean(workIds);
  return React.useMemo(
    () => (available || readable
      ? {
          ...api,
          team: teamAvailable ? api.team : undefined,
          loadObservedRecord: recordReadable ? api.loadObservedRecord : undefined,
          loadTools: toolsReadable ? api.loadTools : null,
          loadObservedTools: toolsReadable ? api.loadObservedTools : undefined,
          loadRoutingStatus: routingReadable ? api.loadRoutingStatus : undefined,
          loadResolvedTools: resolvedReadable ? api.loadResolvedTools : undefined,
          flags: { available, canCreate, canChange, canRemove }, pending, ended, revision,
        }
      : null),
    [api, available, readable, recordReadable, toolsReadable, routingReadable, resolvedReadable, teamAvailable, canCreate, canChange, canRemove, pending, ended, revision],
  );
}
