/**
 * Responsibility register: what a party reads of one responsibility.
 *
 * The responsibility register records who answers for a piece of work and
 * what stands decided about it: the responsible party and the parties before
 * it, what was delegated, who is consulted or informed, who may decide, the
 * proposals put to the decider and its rulings. The RPC serves history and fresh
 * citation reads, made for the party the
 * HOST bound on the server: a party reads a responsibility it takes part in
 * and no other. No request names the party. The read is served where a host
 * binds one; a plain `rkat-rpc` binds none and refuses `actor_required`.
 * Opening, delegating, naming a participant, proposing, answering, ruling
 * and taking over are not RPC methods. The register is unstable: its names
 * and shapes may change in any release.
 *
 * A readback keeps the wire shape (snake_case fields) and is checked on read:
 *
 * - Closed: the reader's role, the role of each participant, proposer and
 *   answer, the `state` of the responsibility, of each proposal and of each
 *   ruling, a ruling's `verdict`, an interpretation's `strength`, `certainty`
 *   and `duration`, the `kind` of every party and the `code`
 *   of a refusal. A value this SDK does not know fails the read
 *   (`INVALID_RESPONSE`). These say who answers, who decided and what
 *   stands, so none is ever read as another. The lists are held to their
 *   names too: an entry of `operative` is an operative ruling, and an entry
 *   of `superseded` is a superseded one that names the ruling that replaced
 *   it.
 * - Kept as sent: the source of a decision grant and where an actor's party
 *   was bound from are the host's own words. A value this SDK does not know
 *   is kept, so a newer server never fails a reader over them. Scopes,
 *   affected work, statements, reasons, exceptions and answers are kept
 *   verbatim. Only a participant can supply an interpretation.
 */

import { createHash } from "node:crypto";
import { MeerkatError } from "./generated/errors.js";
import {
  WORK_DECISION_CERTAINTIES,
  WORK_DECISION_DURATIONS,
  WORK_DECISION_STRENGTHS,
  WORK_PARTICIPANT_ROLES,
  WORK_PROPOSAL_STATES,
  WORK_REGISTER_REFUSAL_CODES,
  WORK_REGISTER_ROLES,
  WORK_RESPONSIBILITY_STATES,
  WORK_RULING_STATES,
  WORK_VERDICTS,
} from "./generated/types.js";
import type {
  WireWorkRegisterRefusal,
  WorkProposal,
  WorkRegisterCitation,
  WorkRegisterCiteParams,
  WorkRegisterReadback,
  WorkRulingRead,
  WorkRulingState,
} from "./generated/types.js";
import { parseWorkOrderParty } from "./work-orders.js";

// The vocabularies are the generated inventories of the schema, each closed
// here: the reader lists no value by hand.
export {
  WORK_DECISION_CERTAINTIES,
  WORK_DECISION_DURATIONS,
  WORK_DECISION_STRENGTHS,
  WORK_PARTICIPANT_ROLES,
  WORK_PROPOSAL_STATES,
  WORK_REGISTER_REFUSAL_CODES,
  WORK_REGISTER_ROLES,
  WORK_RESPONSIBILITY_STATES,
  WORK_RULING_STATES,
  WORK_VERDICTS,
} from "./generated/types.js";

type Wire = Record<string, unknown>;

function invalid(context: string, message: string): MeerkatError {
  return new MeerkatError("INVALID_RESPONSE", `invalid ${context}: ${message}`);
}

function record(value: unknown, context: string): Wire {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw invalid(context, "expected an object");
  }
  return value as Wire;
}

function present(value: unknown): boolean {
  return value !== undefined && value !== null;
}

function str(data: Wire, key: string, context: string): string {
  const value = data[key];
  if (typeof value !== "string") throw invalid(context, `${key} must be a string`);
  return value;
}

function nonBlank(data: Wire, key: string, context: string): string {
  const value = str(data, key, context);
  if (!value.trim()) throw invalid(context, `${key} must not be blank`);
  return value;
}

function optionalStr(data: Wire, key: string, context: string): void {
  if (present(data[key])) str(data, key, context);
}

function count(data: Wire, key: string, context: string): void {
  const value = data[key];
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw invalid(context, `${key} must be a non-negative integer`);
  }
}

function strings(data: Wire, key: string, context: string): void {
  const value = data[key];
  if (!Array.isArray(value) || !value.every((entry) => typeof entry === "string")) {
    throw invalid(context, `${key} must be a list of strings`);
  }
}

function closed(value: unknown, known: readonly string[], field: string, context: string): void {
  if (typeof value !== "string" || !known.includes(value)) {
    throw invalid(context, `unsupported ${field} ${JSON.stringify(value)}`);
  }
}

/**
 * Check each entry of a list the server leaves out when it is empty: an
 * absent list has no entry.
 */
function each(
  data: Wire,
  key: string,
  context: string,
  check: (entry: unknown, where: string) => void,
): void {
  const value = data[key];
  if (!present(value)) return;
  if (!Array.isArray(value)) throw invalid(context, `${key} must be a list`);
  value.forEach((entry, index) => check(entry, `${context}.${key}[${index}]`));
}

/**
 * The party that made an input. Its party is read whole, with its kind
 * closed; where the host bound it from is kept as it was sent.
 */
function actor(value: unknown, context: string): void {
  const data = record(value, context);
  parseWorkOrderParty(data.party, `${context}.party`);
  str(data, "source", context);
}

/**
 * The grant a decision right rests on. Its source is the host's own
 * statement and is kept as it was sent, whatever its kind.
 */
function grant(value: unknown, context: string): void {
  const data = record(value, context);
  str(data, "reference", context);
  record(data.source, `${context}.source`);
}

function participant(value: unknown, context: string): void {
  const data = record(value, context);
  parseWorkOrderParty(data.party, `${context}.party`);
  closed(data.role, WORK_PARTICIPANT_ROLES, "role", context);
  actor(data.named_by, `${context}.named_by`);
  str(data, "at", context);
}

function decider(value: unknown, context: string): void {
  const data = record(value, context);
  parseWorkOrderParty(data.party, `${context}.party`);
  strings(data, "scope", context);
  grant(data.grant, `${context}.grant`);
  actor(data.bound_by, `${context}.bound_by`);
  str(data, "at", context);
}

function tenure(value: unknown, context: string): void {
  const data = record(value, context);
  parseWorkOrderParty(data.party, `${context}.party`);
  str(data, "until", context);
}

function responsibility(value: unknown, context: string): void {
  const data = record(value, context);
  for (const key of ["id", "realm_id", "namespace", "work", "created_at", "updated_at"]) {
    str(data, key, context);
  }
  count(data, "version", context);
  closed(data.state, WORK_RESPONSIBILITY_STATES, "state", context);
  parseWorkOrderParty(data.responsible, `${context}.responsible`);
  optionalStr(data, "parent", context);
  if (present(data.delegated_by)) actor(data.delegated_by, `${context}.delegated_by`);
  each(data, "predecessors", context, tenure);
  each(data, "participants", context, participant);
  if (present(data.decider)) decider(data.decider, `${context}.decider`);
}

function interpretation(value: unknown, context: string, question: string): void {
  const data = record(value, context);
  const fields = ["quote", "strength", "certainty", "duration", "context"];
  for (const key of Object.keys(data)) {
    if (!fields.includes(key)) throw invalid(context, `unexpected field ${key}`);
  }
  if (!question.includes(nonBlank(data, "quote", context))) {
    throw invalid(context, "quote must be an exact passage from the proposal");
  }
  closed(data.strength, WORK_DECISION_STRENGTHS, "strength", context);
  closed(data.certainty, WORK_DECISION_CERTAINTIES, "certainty", context);
  closed(data.duration, WORK_DECISION_DURATIONS, "duration", context);
  nonBlank(data, "context", context);
}

function answer(value: unknown, context: string, question: string): void {
  const data = record(value, context);
  actor(data.by, `${context}.by`);
  closed(data.role, WORK_REGISTER_ROLES, "role", context);
  str(data, "text", context);
  if (present(data.interpretation)) {
    interpretation(data.interpretation, `${context}.interpretation`, question);
  }
  str(data, "at", context);
}

function proposal(value: unknown, context: string): void {
  const data = record(value, context);
  for (const key of ["id", "responsibility", "created_at"]) {
    str(data, key, context);
  }
  const question = str(data, "question", context);
  actor(data.proposer, `${context}.proposer`);
  closed(data.proposer_role, WORK_REGISTER_ROLES, "proposer role", context);
  strings(data, "scope", context);
  strings(data, "affects", context);
  closed(data.state, WORK_PROPOSAL_STATES, "state", context);
  each(data, "answers", context, (entry, where) => answer(entry, where, question));
  optionalStr(data, "ruling", context);
}

function exception(value: unknown, context: string): void {
  const data = record(value, context);
  str(data, "text", context);
  optionalStr(data, "work", context);
}

function ruling(value: unknown, context: string): Wire {
  const data = record(value, context);
  for (const key of ["id", "responsibility", "proposal", "statement", "ruled_at"]) {
    str(data, key, context);
  }
  actor(data.decider, `${context}.decider`);
  grant(data.grant, `${context}.grant`);
  strings(data, "scope", context);
  strings(data, "affects", context);
  closed(data.verdict, WORK_VERDICTS, "verdict", context);
  closed(data.state, WORK_RULING_STATES, "state", context);
  if (present(data.reason)) nonBlank(data, "reason", context);
  each(data, "exceptions", context, exception);
  optionalStr(data, "supersedes", context);
  optionalStr(data, "superseded_by", context);
  return data;
}

/**
 * The rulings listed under `key`, each held to the state the list is named
 * for: a ruling in another state fails the read, and a superseded ruling
 * names the one that replaced it.
 */
function rulings(data: Wire, key: WorkRulingState, context: string): void {
  each(data, key, context, (entry, where) => {
    const read = record(entry, where);
    const ruled = ruling(read.ruling, `${where}.ruling`);
    if (ruled.state !== key) {
      throw invalid(where, `a ruling in state ${JSON.stringify(ruled.state)} is listed as ${key}`);
    }
    if (key === "superseded" && !present(ruled.superseded_by)) {
      throw invalid(where, "a superseded ruling must name superseded_by");
    }
    if (key === "operative" && present(ruled.superseded_by)) {
      throw invalid(where, "an operative ruling must not name superseded_by");
    }
    optionalStr(read, "inherited_from", where);
  });
}

function delegation(value: unknown, context: string): void {
  const data = record(value, context);
  str(data, "responsibility", context);
  str(data, "work", context);
  parseWorkOrderParty(data.responsible, `${context}.responsible`);
}

/** Check the approved work, topic, slot, origin and verbatim UTF-8 bytes. */
export function parseWorkRegisterCitation(
  value: unknown,
  request: WorkRegisterCiteParams,
): WorkRegisterCitation {
  const context = "WorkRegisterCitation";
  const data = record(value, context);
  const approval = ruling(data.approval, context + ".approval");
  const proposer = record(data.proposed_by, context + ".proposed_by");
  const party = parseWorkOrderParty(proposer.party, context + ".proposed_by.party");
  const { words, revision } = data;
  if (typeof words !== "string") throw invalid(context, "words must be a string");
  const body = Buffer.from(words, "utf8");
  if (
    typeof data.session_id !== "string" || !/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(data.session_id) ||
    !String(record(approval.grant, context + ".approval.grant").reference).trim() ||
    typeof revision !== "string" || !/^[1-9][0-9]{0,19}$/.test(revision) ||
    BigInt(revision) > 18446744073709551615n ||
    data.namespace !== request.namespace || data.key !== request.key ||
    body.toString("utf8") !== words || data.body_bytes !== body.length ||
    data.content_sha256 !== "sha256:" + createHash("sha256").update(body).digest("hex") ||
    data.original_speaker !== "unavailable" || proposer.source !== "host_principal" ||
    party.kind !== "local" || party.key.kind !== "principal" || present(party.seat) ||
    approval.id !== request.ruling_id || approval.proposal !== request.proposal_id ||
    approval.responsibility !== request.responsibility_id ||
    !Array.isArray(approval.affects) || approval.affects.length !== 1 || approval.affects[0] !== request.work_id ||
    !Array.isArray(approval.scope) || !approval.scope.includes(request.topic) ||
    approval.state !== "operative" || approval.verdict !== "approved" ||
    present(approval.superseded_by) || (Array.isArray(approval.exceptions) && approval.exceptions.length !== 0)
  ) {
    throw invalid(context, "expected current, unconditional approval of the requested instruction");
  }
  return data as unknown as WorkRegisterCitation;
}

/**
 * Select operative rulings for one work item and exact decision topic.
 * Use a fresh register read. Rows retain their order, origin, verdict and
 * exceptions. This local query gives no permission to act.
 */
export function operativeWorkRulings(
  snapshot: WorkRegisterReadback,
  action: { work_id: string; topic: string },
): WorkRulingRead[] {
  return (snapshot.operative ?? []).filter(({ ruling }) =>
    ruling.affects.includes(action.work_id) && ruling.scope.includes(action.topic),
  );
}

/**
 * Find the unique ruling with this exact ID in an authorized snapshot.
 * Returns the recorded row without following replacements, or undefined
 * for a missing or ambiguous ID. This history gives no permission to act.
 */
export function workRulingById(
  snapshot: WorkRegisterReadback,
  rulingId: string,
): WorkRulingRead | undefined {
  let match: WorkRulingRead | undefined;
  for (const rows of [snapshot.operative, snapshot.superseded]) {
    for (const row of rows ?? []) {
      if (row.ruling.id !== rulingId) continue;
      if (match) return undefined;
      match = row;
    }
  }
  return match;
}

/** The recorded decision and its proposal when visible in this snapshot. */
export interface WorkDecisionTrace {
  readonly decision: WorkRulingRead;
  readonly proposal?: WorkProposal;
}

/**
 * Trace an exact ruling without following replacements or granting authority.
 * A missing or ambiguous ruling returns undefined. Only a unique local proposal
 * that points back to the ruling can supply the discussion. Its answers
 * remain separate from the decider's recorded reason.
 */
export function decisionTraceById(
  snapshot: WorkRegisterReadback,
  rulingId: string,
): WorkDecisionTrace | undefined {
  const decision = workRulingById(snapshot, rulingId);
  if (!decision) return undefined;
  const { ruling } = decision;
  if (present(decision.inherited_from) || ruling.responsibility !== snapshot.responsibility.id) {
    return { decision };
  }

  let proposal: WorkProposal | undefined;
  for (const candidate of snapshot.proposals ?? []) {
    if (candidate.id !== ruling.proposal) continue;
    if (proposal) return { decision };
    proposal = candidate;
  }
  if (
    proposal?.state === "ruled" &&
    proposal.responsibility === ruling.responsibility &&
    proposal.ruling === ruling.id
  ) {
    return { decision, proposal };
  }
  return { decision };
}

/**
 * Read what a party reads of one responsibility, from its wire form.
 *
 * Throws `MeerkatError` (`INVALID_RESPONSE`) on a missing or mistyped field,
 * on an interpretation that misquotes the proposal, on an unknown closed
 * value (including strength, certainty or duration), on
 * an entry of `operative` that is not an operative ruling or names a
 * `superseded_by`, and on an entry of `superseded` that is not a superseded
 * one or names no `superseded_by`. A
 * ruling the reader has from a responsibility above its own carries that
 * responsibility in `inherited_from`. The source of a grant and where an
 * actor's party was bound from are kept as the server sent them. The server
 * leaves out an empty list: `delegated`, `operative`, `superseded` and
 * `proposals` (and a record's participants, predecessors, answers and
 * exceptions) are absent then.
 */
export function parseWorkRegisterReadback(value: unknown): WorkRegisterReadback {
  const context = "WorkRegisterReadback";
  const data = record(value, context);
  responsibility(data.responsibility, `${context}.responsibility`);
  closed(data.reader_role, WORK_REGISTER_ROLES, "reader role", context);
  each(data, "delegated", context, delegation);
  rulings(data, "operative", context);
  rulings(data, "superseded", context);
  each(data, "proposals", context, proposal);
  return data as unknown as WorkRegisterReadback;
}

/**
 * Read a register refusal from its wire form.
 *
 * Its `code` is closed: a code this SDK does not know throws `MeerkatError`
 * (`INVALID_RESPONSE`) and is never read as another. The one refusal that
 * names versions, `stale_register_version`, carries `expected` and
 * `current`.
 */
export function parseWorkRegisterRefusal(value: unknown): WireWorkRegisterRefusal {
  const context = "WireWorkRegisterRefusal";
  const data = record(value, context);
  closed(data.code, WORK_REGISTER_REFUSAL_CODES, "refusal code", context);
  if (data.code === "stale_register_version") {
    count(data, "expected", context);
    count(data, "current", context);
  }
  return data as unknown as WireWorkRegisterRefusal;
}

/**
 * The typed refusal of a refused register call.
 *
 * A refused `workgraph/register/read` carries it in
 * `error.data.work_register_refusal`, which the SDK keeps as `details`:
 * `{ code: "actor_required" }` (the server's host bound no party),
 * `{ code: "responsibility_not_found" }` (no such responsibility for this
 * caller: one the party takes no part in, and every read of a server bound
 * for a seat its member has left, is answered exactly as one that does not
 * exist) or `{ code: "authority_not_known" }` (the host could not read its
 * roster; nothing was read and the answer says nothing about any
 * responsibility: read again). Branch on its `code`, never on the error
 * text. `undefined` for an error that carries no register refusal.
 *
 * The code set is closed: a refusal whose code this SDK does not know throws
 * `MeerkatError` (`INVALID_RESPONSE`); it is never returned as `undefined`
 * and never read as another code.
 */
export function workRegisterRefusal(error: unknown): WireWorkRegisterRefusal | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const details = (error as { details?: unknown }).details;
  if (typeof details !== "object" || details === null) return undefined;
  if (!Object.prototype.hasOwnProperty.call(details, "work_register_refusal")) return undefined;
  return parseWorkRegisterRefusal(
    (details as { work_register_refusal: unknown }).work_register_refusal,
  );
}
