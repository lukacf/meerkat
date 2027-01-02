import React from "react";
import { z } from "zod";
import { createConsoleId } from "./id";
import { CONSOLE_RPC_METHODS } from "./contract";
import { jsonRpcErrorCode } from "./errors";
import { CONSOLE_COMMAND_NAMES, type ConsoleCapabilities } from "./headless";

// Only the gateway's projection of a ruling reaches the panel. In particular,
// no role or display label can substitute for the row's permissions.
function createLedgerSchemas() {
  const text = z.string().min(1);
  const optionalText = z.string().nullish().transform(value => value ?? undefined).optional();
  const duration = z.enum(["once", "standing"]);
  const grant = z.object({
    work: text,
    revision: z.int().nonnegative(),
    title: z.string(),
    scope: z.array(text).min(1),
    subject: text,
    duration,
    expires_at: optionalText,
    review_at: optionalText,
    grant_revision: text,
    claim: z.enum(["available", "held_by_you", "unavailable"]),
    responsibility: optionalText,
    responsibility_version: z.int().nonnegative().optional(),
  });

  const row = z.object({
    id: text,
    responsibility: text,
    version: z.int().nonnegative(),
    work: z.string(),
    proposal: z.string(),
    question: z.string(),
    statement: z.string(),
    exceptions: z.array(z.object({ text: z.string(), work: optionalText })),
    verdict: text,
    state: text,
    decider: z.string(),
    origin: z.string(),
    ruled_at: text,
    scope: z.array(z.string()),
    affects: z.array(z.string()),
    can_create: z.boolean().optional(),
    can_revoke: z.boolean(),
    can_update: z.boolean(),
    can_delete: z.boolean(),
    can_spend: z.boolean().optional(),
    spent_at: optionalText,
    spent_by: optionalText,
    spent_action_id: optionalText,
    deleted_at: optionalText,
    deleted_by: optionalText,
    deletion_reason: optionalText,
    reason: optionalText,
    supersedes: optionalText,
    superseded_by: optionalText,
    revoked_by: optionalText,
    revoked_at: optionalText,
    revocation_reason: optionalText,
    subject: optionalText,
    duration: duration.optional(),
    review_at: optionalText,
    expires_at: optionalText,
  });

  const page = z.object({ decisions: z.array(row), grants: z.array(grant).optional(), can_create: z.boolean(), next_cursor: text.nullish() });
  const workResult = z.object({ item: z.object({ id: text, revision: z.int().positive() }) });
  const revoked = z.object({ revoked: z.literal(true) });
  const writeResult = z.object({
    outcome: z.enum(["committed", "replayed", "partial"]),
    error_kind: optionalText,
    receipt: z.object({
      step: text, responsibility_id: text, responsibility_version: z.int().nonnegative(),
      ruling_id: text.optional(), supersedes: text.optional(),
    }),
  });
  return { grant, row, page, workResult, revoked, writeResult };
}

// Construct the validators once, when the panel first opens. Only schemas are shared across callers.
type LedgerSchemas = ReturnType<typeof createLedgerSchemas>;
let schemas: LedgerSchemas | undefined;

export type DecisionLedgerGrant = z.infer<LedgerSchemas["grant"]>;

function deadline(grant: DecisionLedgerGrant): number {
  return Math.min(grant.expires_at ? Date.parse(grant.expires_at) : Infinity,
    grant.review_at ? Date.parse(grant.review_at) : Infinity);
}

interface GrantTarget {
  work?: string;
  responsibility?: string;
  scope: readonly string[];
  subject?: string;
}

// A single current declaration has to cover the entire scope. Never
// assemble a broader grant by combining declarations.
export function findDecisionGrant(grants: readonly DecisionLedgerGrant[], target: GrantTarget): DecisionLedgerGrant | undefined {
  if (!target.scope.length || !(target.work || target.responsibility)) return;
  const matches = grants.filter(grant =>
    (target.work ? grant.work === target.work : grant.responsibility === target.responsibility) &&
    (!target.responsibility || !grant.responsibility || grant.responsibility === target.responsibility) &&
    (!target.subject || grant.subject === target.subject) &&
    target.scope.every(topic => grant.scope.includes(topic)) && deadline(grant) > Date.now());
  return matches.length === 1 ? matches[0] : undefined;
}

export type DecisionLedgerRow = z.infer<LedgerSchemas["row"]>;

// The action ID refers to work performed elsewhere. Preserve its exact
// spelling and reject non-canonical input, as the register does.
export function decisionActionIdError(id: string): string | undefined {
  if (!id.trim()) return "Enter the action ID.";
  if (id.trim() !== id || /\p{Cc}/u.test(id)) return "Remove surrounding spaces and control characters.";
  if (new TextEncoder().encode(id).length > 256) return "Use at most 256 UTF-8 bytes.";
}

export interface DecisionEdit {
  verdict: "approved" | "rejected";
  statement: string;
  reason?: string;
  exceptions?: { text: string; work?: string }[];
}

export type DecisionCreate = DecisionEdit & { scope: string[]; question: string } & (
  { work_id: string } | { responsibility_id: string; expected_version: number }
);

export interface DecisionLedgerPanelProps {
  teamName: string;
  grants?: readonly DecisionLedgerGrant[];
  canCreate: boolean;
  lastCreated?: { id: string; version: number };
  canClaim: boolean;
  canRelease: boolean;
  onClaim(workId: string, revision: number, leaseSeconds: number): Promise<number | null>;
  onRelease(workId: string, revision: number): Promise<number | null>;
  rows: readonly DecisionLedgerRow[];
  canManage: boolean;
  capturedAt: string | null;
  loading: boolean;
  error: string | null;
  saving: "export" | "claim" | "release" | "create" | "update" | "delete" | "revoke" | "spend" | null;
  query: string;
  state: string;
  hasMore: boolean;
  onFilter(query: string, state: string): void;
  onRefresh(): void;
  onLoadMore(): void;
  onExport(row: DecisionLedgerRow): Promise<DecisionLedgerRow | null>;
  onCreate(input: DecisionCreate, grant?: DecisionLedgerGrant): Promise<boolean>;
  onUpdate(row: DecisionLedgerRow, input: DecisionEdit, grant?: DecisionLedgerGrant): Promise<boolean>;
  onDelete(row: DecisionLedgerRow, reason: string, grant?: DecisionLedgerGrant): Promise<boolean>;
  onSpend(row: DecisionLedgerRow, actionId: string, grant?: DecisionLedgerGrant): Promise<boolean>;
  onRevoke(row: DecisionLedgerRow, reason: string, grant?: DecisionLedgerGrant): Promise<boolean>;
}

export function decisionLedgerOffer(capabilities?: ConsoleCapabilities) {
  const methods = Array.isArray(capabilities?.methods) ? capabilities.methods : [];
  const list = methods.includes(CONSOLE_RPC_METHODS.decisionLedgerList);
  const writes = list && capabilities?.readOnly !== true;
  return {
    list,
    claim: writes && methods.includes(CONSOLE_RPC_METHODS.workgraphClaim),
    release: writes && methods.includes(CONSOLE_RPC_METHODS.workgraphRelease),
    create: writes && methods.includes(CONSOLE_RPC_METHODS.decisionLedgerCreate),
    update: writes && methods.includes(CONSOLE_RPC_METHODS.decisionLedgerUpdate),
    delete: writes && methods.includes(CONSOLE_RPC_METHODS.decisionLedgerDelete),
    revoke: writes && methods.includes(CONSOLE_RPC_METHODS.decisionLedgerRevoke),
    spend: writes && methods.includes(CONSOLE_RPC_METHODS.decisionLedgerSpend),
  };
}

const actions = {
  create: CONSOLE_COMMAND_NAMES.decisionLedgerCreate,
  update: CONSOLE_COMMAND_NAMES.decisionLedgerUpdate,
  delete: CONSOLE_COMMAND_NAMES.decisionLedgerDelete,
  revoke: CONSOLE_COMMAND_NAMES.decisionLedgerRevoke,
  spend: CONSOLE_COMMAND_NAMES.decisionLedgerSpend,
};
const workActions = { claim: CONSOLE_COMMAND_NAMES.workgraphClaim, release: CONSOLE_COMMAND_NAMES.workgraphRelease };
type Action = keyof typeof actions;
type Command = typeof CONSOLE_COMMAND_NAMES.decisionLedgerList | typeof actions[Action] | typeof workActions[keyof typeof workActions];
export interface DecisionLedgerSource {
  canManage: boolean;
  teamName: string;
  offer: ReturnType<typeof decisionLedgerOffer>;
  run(command: Command, params: Record<string, unknown>, signal: AbortSignal): Promise<unknown>;
}

type Selection = { query: string; state: string };
type View = Pick<DecisionLedgerPanelProps,
  "rows" | "grants" | "canCreate" | "lastCreated" | "capturedAt" | "loading" | "error" | "saving" | "query" | "state"
> & { cursor?: string | null };

const initial: View = {
  query: "", state: "operative", rows: [], canCreate: false, capturedAt: null, loading: true, error: null, saving: null,
};

const noActions = { can_create: false, can_update: false, can_delete: false, can_revoke: false, can_spend: false };

function applyGrants(view: View): View {
  if (!view.grants) return view; // Older gateways only supplied row permissions.
  const activeGrants = view.grants.filter(grant => deadline(grant) > Date.now());
  return {
    ...view,
    grants: activeGrants.length === view.grants.length ? view.grants : activeGrants,
    canCreate: view.canCreate && activeGrants.length > 0,
    rows: view.rows.map(row => {
      const grant = findDecisionGrant(activeGrants, row);
      if (!grant || (grant.responsibility_version !== undefined && grant.responsibility_version !== row.version)) {
        return { ...row, ...noActions };
      }
      return row;
    }),
  };
}

function refusalKind(error: unknown) {
  return (error as { rpcError?: { data?: { kind?: unknown } } } | null)?.rpcError?.data?.kind;
}

function failure(error: unknown, writing: boolean) {
  const code = jsonRpcErrorCode(error);
  if ((error as { kind?: unknown } | null)?.kind === "console-capability-unavailable") {
    return "This operation is no longer available. Refresh to check your access.";
  }
  if (code === -32030 || code === -32056 || code === -32057) return "You don’t have access to this operation. Refresh to check your access.";
  if (code === -32010) return "This console is read-only.";
  if (code === -32041) return "This team has no work graph.";
  if (code === -32042) return "The work item changed. Check its current revision before trying again.";
  if (code === -32064) {
    switch (refusalKind(error)) {
      case "grant_changed": return "Your decision grant changed. Refresh the ledger and review the current terms.";
      case "register_unavailable": return "The Decision Ledger is unavailable for this team.";
      case "work_not_held": return "Claim this work as the decider before creating a decision.";
      case "responsibility_exists": return "This work already has a responsibility. Use its ID and current revision.";
      case "outside_decider_scope": return "Choose topics within your decision scope.";
      case "not_the_decider": return "Only the assigned decider can change this decision.";
      case "stale_register_version":
      case "input_conflict":
      case "ruling_not_operative": return "The decision changed. Refresh the ledger and review the latest revision.";
      default: return "The gateway refused this request. Check the current decision and your permissions.";
    }
  }
  if (code === -32602) return "The gateway rejected the request. Check the details and try again.";
  return writing
    ? "The gateway could not confirm the change. Refresh to check its status before trying again."
    : "Couldn’t read the Decision Ledger. Refresh to try again.";
}

// One mount per caller, team (including incarnation) and grant. Superseding a
// filter or leaving that scope cancels the request and any follow-up read.
export function useDecisionLedger(source: DecisionLedgerSource): DecisionLedgerPanelProps {
  const { page, workResult, revoked, writeResult } = schemas ??= createLedgerSchemas();
  const { run, offer, teamName } = source;
  const canManage = source.canManage && (offer.create || offer.update || offer.delete || offer.revoke || offer.spend);
  const [view, setView] = React.useState(initial);
  const active = React.useRef(false);
  const request = React.useRef<AbortController | null>(null);
  const current = React.useRef(view);
  const retries = React.useRef(new Map<string, string>());
  const hasGrantDetails = React.useRef(false);
  function publish(next: View) {
    current.current = applyGrants(next);
    setView(current.current);
  }

  // A review deadline can pass while the dialog is open. The server also
  // checks the exact grant revision at commit, independently of this timer.
  React.useEffect(() => {
    if (!view.grants?.length) return;
    const due = view.grants.reduce((at, item) => Math.min(at, deadline(item)), Infinity);
    if (!Number.isFinite(due)) return;
    let timer: number;
    function check() {
      const remaining = due - Date.now();
      if (remaining > 0) timer = window.setTimeout(check, Math.min(remaining, 2_147_483_647));
      else if (active.current) publish(current.current);
    }
    check();
    return () => window.clearTimeout(timer);
  }, [view.grants]);

  function beginRequest() {
    request.current?.abort();
    request.current = new AbortController();
    return request.current.signal;
  }

  async function readPage({ query, state }: Selection, signal: AbortSignal, cursor?: string | null) {
    const result = await run(CONSOLE_COMMAND_NAMES.decisionLedgerList, {
      ...(query ? { query } : {}),
      ...(state ? { state } : {}),
      ...(cursor ? { cursor } : {}),
      limit: 50,
    }, signal);
    const { decisions, next_cursor, can_create, grants } = page.parse(result);
    signal.throwIfAborted();
    if (grants) hasGrantDetails.current = true;
    if (can_create && !grants && hasGrantDetails.current) throw new Error("Incomplete grant projection");
    if (cursor && next_cursor === cursor) throw new Error("Ledger cursor did not advance");
    // The page-level flag reflects a current decision grant for this
    // team. Losing it also removes actions on rows from earlier pages.
    const granted = canManage && can_create;
    const canCreate = granted && offer.create;
    const project = (item: DecisionLedgerRow) => ({
      ...item,
      can_create: canCreate && item.can_create === true,
      can_update: granted && offer.update && item.can_update,
      can_delete: granted && offer.delete && item.can_delete,
      can_revoke: granted && offer.revoke && item.can_revoke,
      can_spend: granted && offer.spend && !!grants?.length && item.can_spend === true &&
        item.state === "operative" && item.verdict === "approved" && item.duration === "once" && !item.exceptions.length,
    });
    const retain = (rows: readonly DecisionLedgerRow[]) => granted ? rows : rows.map(project);
    return { rows: decisions.map(project), canCreate, cursor: next_cursor, retain,
      grants: granted ? grants : undefined };
  }

  async function read({ query, state }: Selection, more = false, lastCreated?: View["lastCreated"]) {
    const before = current.current;
    if (!active.current || !offer.list || before.saving || (more && (before.loading || !before.cursor))) return;
    const signal = beginRequest();
    const pending = { ...(more ? before : initial), query, state, loading: true, error: null };
    publish(pending);
    try {
      const { rows, canCreate, cursor, retain, grants } = await readPage({ query, state }, signal, more ? before.cursor : null);
      if (signal.aborted) return;
      publish({
        ...pending, rows: [...retain(pending.rows), ...rows], cursor, lastCreated, grants,
        canCreate, loading: false, capturedAt: new Date().toISOString(),
      });
    } catch (error) {
      // A refused read removes the old projection and its actions.
      if (!signal.aborted) publish({ ...initial, query, state, loading: false, error: failure(error, false) });
    }
  }

  React.useLayoutEffect(() => {
    active.current = true;
    void read(initial);
    return () => {
      active.current = false;
      request.current?.abort();
    };
  }, []);

  // Recheck access at export time. Search can also match mentions of an
  // ID in other decisions, so verify both IDs and the reviewed revision.
  async function onExport(item: DecisionLedgerRow): Promise<DecisionLedgerRow | null> {
    const before = current.current;
    if (!active.current || !offer.list || before.loading || before.saving || !before.rows.includes(item)) return null;
    const signal = beginRequest();
    publish({ ...before, saving: "export", error: null });
    const cleared = { ...initial, query: before.query, state: before.state, loading: false };
    try {
      const visited = new Set<string>();
      let cursor: string | null | undefined;
      do {
        const result = await readPage({ query: item.id, state: "" }, signal, cursor);
        if (signal.aborted) return null;
        const fresh = result.rows.find(row => row.id === item.id && row.responsibility === item.responsibility);
        if (fresh) {
          if (fresh.version !== item.version || fresh.state !== item.state) break;
          publish({ ...before, error: null, canCreate: result.canCreate, grants: result.grants,
            rows: result.retain(before.rows.map(row => row === item ? fresh : row)) });
          return fresh;
        }
        cursor = result.cursor;
        if (cursor && visited.has(cursor)) throw new Error("Repeated decision page");
        if (cursor) visited.add(cursor);
      } while (cursor);
      publish({ ...cleared, error: "The decision changed or is no longer available. Refresh before exporting." });
    } catch (error) {
      if (!signal.aborted) publish({ ...cleared, error: failure(error, false) });
    }
    return null;
  }

  function writeFailed(error: unknown, before: View) {
    const denied = refusalKind(error) === "grant_changed" || [-32030, -32056, -32057, -32010].includes(jsonRpcErrorCode(error) ?? 0)
      || (error as { kind?: unknown } | null)?.kind === "console-capability-unavailable";
    publish({ ...(denied ? { ...initial, query: before.query, state: before.state } : before),
      loading: false, error: failure(error, true) });
  }

  // Changing the claim is an explicit act. Creating a decision never claims
  // or releases work on the caller's behalf.
  // A decider whose grant expired can still return work they hold. The
  // gateway checks ownership for the requested work at release time.
  const mayRelease = (state: View) => source.canManage && offer.release && !!state.capturedAt;
  async function changeClaim(action: keyof typeof workActions, work: string, revision: number, lease?: number) {
    const before = current.current;
    const allowed = action === "release" ? mayRelease(before) : before.canCreate && offer.claim;
    if (!active.current || !allowed || before.loading || before.saving) return null;
    if (action === "claim" && before.grants && !before.grants.some(grant =>
      grant.work === work && grant.revision === revision && grant.claim === "available" && deadline(grant) > Date.now())) return null;
    const signal = beginRequest();
    publish({ ...before, saving: action, error: null });
    try {
      const result = await run(workActions[action], {
        id: work, expected_revision: revision, as_decider: true,
        ...(action === "claim" ? { lease_seconds: lease } : {}),
      }, signal);
      if (signal.aborted) return null;
      const { item } = workResult.parse(result);
      if (item.id !== work || item.revision <= revision) throw new Error("Unexpected work item receipt");
      const grants = before.grants?.map((grant): DecisionLedgerGrant => grant.work === work
        ? { ...grant, revision: item.revision, claim: action === "claim" ? "held_by_you" : "available" }
        : grant);
      publish({ ...before, error: null, grants });
      return item.revision;
    } catch (error) {
      if (!signal.aborted) writeFailed(error, before);
      return null;
    }
  }

  async function write(action: Action, params: Record<string, unknown>, grant?: DecisionLedgerGrant, item?: DecisionLedgerRow): Promise<boolean> {
    const before = current.current;
    if (!active.current || !canManage || !offer[action] || before.loading || before.saving) return false;
    if (action === "create") {
      if (!before.canCreate) return false;
    } else if (!item || !before.rows.includes(item) || !item[`can_${action}`]) return false;
    if ((action === "delete" || action === "revoke") && !params.reason) return false;
    if (action === "spend" && (!before.grants || typeof params.action_id !== "string" || decisionActionIdError(params.action_id))) return false;
    if (before.grants) {
      const target = item ?? {
        work: params.work_id as string | undefined,
        responsibility: params.responsibility_id as string | undefined,
        scope: params.scope as string[],
      };
      const currentGrant = findDecisionGrant(before.grants, target);
      if (!currentGrant || currentGrant.grant_revision !== grant?.grant_revision ||
          (params.work_id && (currentGrant.claim !== "held_by_you" || currentGrant.responsibility)) ||
          (currentGrant.responsibility_version !== undefined && currentGrant.responsibility_version !== params.expected_version)) return false;
      params.expected_grant = currentGrant.grant_revision;
    } else if (grant) return false;

    // The key belongs to the exact draft and observed revision. A lost or
    // partial reply can be retried without committing the first steps twice.
    let lastCreated: View["lastCreated"];
    const draft = JSON.stringify([action, params]);
    if (action !== "revoke") {
      const key = retries.current.get(draft) ?? createConsoleId("decision");
      retries.current.set(draft, key);
      params.input_key = key;
    }
    const signal = beginRequest();
    publish({ ...before, saving: action, error: null });
    try {
      const result = await run(actions[action], params, signal);
      if (signal.aborted) return false;
      if (action === "revoke") {
        revoked.parse(result);
      } else {
        const { outcome, receipt, error_kind } = writeResult.parse(result);
        if (outcome === "partial") {
          const progress = `Responsibility ${receipt.responsibility_id} reached revision ${receipt.responsibility_version} at step ${receipt.step}.`;
          if (error_kind === "grant_changed" || error_kind === "access_denied") {
            publish({ ...initial, query: before.query, state: before.state, loading: false,
              error: `Only part of the change was saved. ${progress} Refresh to review your current access.` });
            return false;
          }
          const next = error_kind && ["stale_register_version", "input_conflict", "input_key_conflict", "ruling_not_operative"].includes(error_kind)
            ? "Refresh the ledger and review the latest revision before continuing."
            : "Retry with the same details to complete it.";
          publish({ ...before, error: `Only part of the change was saved. ${progress} ${next}` });
          return false;
        }
        if (!receipt.ruling_id ||
            (params.responsibility_id && receipt.responsibility_id !== params.responsibility_id) ||
            (action === "delete" || action === "spend"
              ? receipt.step !== action || receipt.ruling_id !== item?.id
              : receipt.step !== "rule") ||
            (action === "update" && receipt.supersedes !== item?.id)) {
          throw new Error("Unexpected decision receipt");
        }
        if (action === "create") lastCreated = { id: receipt.ruling_id, version: receipt.responsibility_version };
      }
    } catch (error) {
      if (signal.aborted) return false;
      writeFailed(error, before);
      return false;
    }
    retries.current.delete(draft);
    current.current = before;
    request.current = null;
    await read(before, false, lastCreated);
    return active.current;
  }

  // Explicit fields only. The form cannot override the request mob, the
  // caller scope or the target of an edit.
  const edit = ({ statement, verdict, reason, exceptions }: DecisionEdit) => ({
    statement, verdict, ...(reason ? { reason } : {}), ...(exceptions ? { exceptions } : {}),
  });
  const revision = (item: DecisionLedgerRow) => ({
    responsibility_id: item.responsibility, ruling_id: item.id, expected_version: item.version,
  });
  return {
    ...view, teamName, canManage, onExport, hasMore: !!view.cursor,
    onFilter: (query, state) => void read({ query: query.trim(), state }),
    onLoadMore: () => void read(current.current, true),
    onRefresh: () => void read(current.current),
    canClaim: view.canCreate && offer.claim,
    canRelease: mayRelease(view),
    onClaim: (id, revision, lease) => changeClaim("claim", id, revision, lease),
    onRelease: (id, revision) => changeClaim("release", id, revision),
    onCreate: (input, grant) => write("create", {
      ...edit(input), question: input.question, scope: input.scope,
      ...("work_id" in input ? { work_id: input.work_id }
        : { responsibility_id: input.responsibility_id, expected_version: input.expected_version }),
    }, grant),
    onUpdate: (item, input, grant) => write("update", { ...edit(input), ...revision(item) }, grant, item),
    onSpend: (item, actionId, grant) => write("spend", { ...revision(item), action_id: actionId }, grant, item),
    onDelete: (item, reason, grant) => write("delete", { ...revision(item), reason: reason.trim() }, grant, item),
    onRevoke: (item, reason, grant) => write("revoke", {
      responsibility: item.responsibility, ruling: item.id, expected_version: item.version, reason: reason.trim(),
    }, grant, item),
  };
}
