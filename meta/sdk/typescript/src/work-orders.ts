/**
 * Work orders from host code: `meta/workgraph/orders/*` and
 * `meta/workgraph/exchanges/*`.
 *
 * A work order is an offer of work from one owner to another, kept in the
 * mob's WorkGraph. A caller of these calls is a principal: the host itself.
 * It offers an order (a transfer of an item it holds, or an assignment of
 * an item the offer proposes) and withdraws one it offered; it accepts or
 * declines an order offered to it and closes one it holds; and it reads the
 * orders it is a party of (and, as an operator of the host, any one order
 * of the mob by its id). The calls are on a `MobHandle`:
 *
 * - `workgraphOrdersOffer`, `workgraphOrdersWithdraw`,
 *   `workgraphOrdersAccept`, `workgraphOrdersDecline`,
 *   `workgraphOrdersClose` and `workgraphOrdersSever` are writes, each made
 *   at most once under the caller's `operationKey`. The SDK never makes a
 *   key. Retry with the original key: a committed write is not repeated.
 *   For the same input, `replayed` returns the original receipt only if
 *   the caller can still read it.
 * - `workgraphOrdersGet`, `workgraphOrdersList`, `workgraphOrdersPending`
 *   and `workgraphOrdersPairs` are reads and write nothing.
 * - `workgraphExchangesGet` and `workgraphExchangesApply` read and apply the
 *   host's exchange declaration: which member of which mob takes offers
 *   from whom. The exchange is the host's own, one for all its mobs.
 *
 * An accept, a decline and a close are the acceptor's own acts and a
 * withdrawal the offerer's: these calls make them for the host where the
 * host is that party. A mob member decides and closes its own orders
 * through its tools, bound to its seat; no call here speaks for a member. A
 * sever ends an accepted order whose holder is gone: the order's offerer
 * may ask it, and so may the host's own connection as an operator of the
 * host.
 *
 * Orders between two mobs. A row of the exchange (a pair) can name two mobs
 * of the host: an offer a member of one mob makes under it is written in
 * that mob's WorkGraph first, and the host then carries it to the other
 * mob. A caller that may view both mobs of a pair follows the orders
 * between them, and the host's own connection follows every pair.
 * `workgraphOrdersPairs` lists the pairs the caller follows at the handle's
 * mob. At the handle of a pair's OFFERING mob, `workgraphOrdersList` with
 * the pair in `exchange` (and no other selection) lists the orders that mob
 * sent under the pair, and `workgraphOrdersGet` with the pair in `exchange`
 * reads one of them: each reduced to what the other side of the pair is
 * told. Such a read says of an order whose offer the host has not carried
 * yet that it is not yet carried (`notYetCarried`), and nothing of why; the
 * cause is on the exchange's read (a pair's `notCarried`), which only a
 * caller with no access view reads: the host's own connection is one.
 *
 * A refused order call rejects with `WorkOrderRefusedError`; a refused or
 * failed exchange call rejects with `WorkOrderExchangeError` (or one of its
 * three subclasses).
 *
 * Vocabulary. The order's own values (an order's `kind`, `state` and
 * `standing`, an outcome's `outcome`, a refusal's kind) are Core's and may
 * gain values: each list here names what this SDK knows, and a value it does
 * not list reaches you as the gateway sent it, with the matching `known*`
 * false. It is never a throw and never read as a known value. The same
 * holds for the exchange's values (`launch`, a member's `standing` and
 * `reason`, an apply's `outcome`), for what an order's read says of its
 * offer (`carried`), for the `direction`, `cause` and `orderRefusal` of
 * what a pair has not carried, for the `side` of a followed pair, and for
 * two values inside a decision of
 * a read, which is kept as the gateway sent it: a reason's `code`
 * ({@link WORK_ORDER_REASON_CODES}) and a sever's `sever_cause`
 * ({@link WORK_ORDER_SEVER_CAUSES}).
 *
 * Every result keeps the members this SDK does not name in `extra`, under
 * the wire's names. Nested objects of an order (its parties, subject, terms,
 * decisions) and of a request (an acceptor's designation, a subject, terms)
 * are Core's own, under the wire's names.
 */
// errors.ts imports nothing, so this runtime import adds no cycle.
import { ContractMismatchError, WORK_ORDER_REFUSAL_KINDS } from "./errors.js";
import {
  filePrincipalToWire, fileRevisionToWire, parseFilePrincipal, parseFileRevision,
  type FilePrincipal, type FileRevision,
} from "./files.js";

/** An object as the wire carries it, under the wire's names. */
export type WorkOrderWireObject = Readonly<Record<string, unknown>>;

/**
 * What an order is about: the whole of an existing item, or an item the
 * offer proposes.
 */
export const WORK_ORDER_KINDS = ["transfer", "assign"] as const;
export type WorkOrderKind = (typeof WORK_ORDER_KINDS)[number];

/**
 * The stored lifecycle state of an order. `offered` and `accepted` are live;
 * every other state is terminal.
 */
export const WORK_ORDER_STATES = [
  "offered",
  "accepted",
  "declined",
  "withdrawn",
  "superseded",
  "expired",
  "closed",
  "lapsed",
  "severed",
] as const;
export type WorkOrderState = (typeof WORK_ORDER_STATES)[number];

/**
 * How an order stood when it was read. A read records nothing, so an order
 * can be stored in a live state and stand otherwise: `current` says the
 * stored state is the present one. `not_classified`: the stored record is
 * one the order's lifecycle cannot classify, so nothing is said of how the
 * order stands now; such a record is never read as `current`, and every
 * input on it is answered as a fault of the store.
 */
export const WORK_ORDER_STANDINGS = [
  "current",
  "offer_expired_unobserved",
  "holder_lapsed_unobserved",
  "item_ended_unobserved",
  "not_classified",
] as const;
export type WorkOrderStanding = (typeof WORK_ORDER_STANDINGS)[number];

/**
 * The answer of a keyed write: the key was new and the input committed, the
 * key was recorded with the same content (nothing written, the first
 * receipt), or the key was recorded with other content (nothing written).
 */
export const WORK_ORDER_OUTCOMES = ["committed", "replayed", "conflict"] as const;
export type WorkOrderOutcomeKind = (typeof WORK_ORDER_OUTCOMES)[number];

/**
 * The part `workgraphOrdersPending` reads the caller's offered orders in.
 * The gateway reads `offerer` when none is given.
 */
export const WORK_ORDER_PENDING_ROLES = ["offerer", "acceptor"] as const;
export type WorkOrderPendingRole = (typeof WORK_ORDER_PENDING_ROLES)[number];

/**
 * How an accepted order ended. A holder closes with `completed` (which
 * needs evidence), `failed` or `cancelled`; `handed_over` is recorded by a
 * successor order's acceptance and cannot be requested.
 */
export const WORK_ORDER_CLOSE_OUTCOMES = [
  "completed",
  "failed",
  "cancelled",
  "handed_over",
] as const;
export type WorkOrderCloseOutcome = (typeof WORK_ORDER_CLOSE_OUTCOMES)[number];

/**
 * The typed cause of a reason (`code`); `unspecified` when none is stated.
 * `offer_expired`: the offer's stated time ran out before it was decided.
 */
export const WORK_ORDER_REASON_CODES = [
  "unspecified",
  "protocol_unsupported",
  "offer_expired",
] as const;
export type WorkOrderReasonCode = (typeof WORK_ORDER_REASON_CODES)[number];

/**
 * Why the host severed an order (`sever_cause` of the decision that
 * severed it). A sever is the host's own act and no party's decision.
 * `exchange_withdrawn`: the host withdrew the exchange that carried the
 * order between two mobs. `party_seat_ended`: the seat of a party the
 * order was pinned to, or of its holder, ended. `exchange_protocol_closed`:
 * the other side answered that it has closed the exchange for the
 * protocol the order was offered under (defined, not produced in this
 * release).
 */
export const WORK_ORDER_SEVER_CAUSES = [
  "exchange_withdrawn",
  "party_seat_ended",
  "exchange_protocol_closed",
] as const;
export type WorkOrderSeverCause = (typeof WORK_ORDER_SEVER_CAUSES)[number];

/**
 * What became of the declaration the launch's options carried. `absent`:
 * they carried none; a table an earlier run applied is kept and admits
 * nothing in this run until an apply in it.
 */
export const WORK_ORDER_EXCHANGE_LAUNCHES = [
  "absent",
  "applied",
  "same_as_applied",
  "older_than_applied",
  "conflicts_with_applied",
  "too_many_withdrawn",
  "not_applied_by_a_candidate",
  "not_applied",
] as const;
export type WorkOrderExchangeLaunch = (typeof WORK_ORDER_EXCHANGE_LAUNCHES)[number];

/**
 * The state of a row of the applied declaration (the kind of a pair's
 * `state`). `not_served`: a stored row whose other mob is another
 * gateway's. The gateway serves no such row: it admits no use.
 */
export const WORK_ORDER_EXCHANGE_PAIR_STATES = ["in_force", "withdrawn", "not_served"] as const;
export type WorkOrderExchangePairState = (typeof WORK_ORDER_EXCHANGE_PAIR_STATES)[number];

/**
 * How a declared member stands at the read. `pinned`: an apply made in this
 * load of its mob pinned the seat the member has now. `not_pinned`: none
 * did, and the reason says which reading was made. `not_known`: the read
 * says neither that the member is pinned nor that it is not, as an offer to
 * it would be told to ask again. Either its mob could not answer for it at
 * this read, or the member is seated and the exchange does not know (an
 * apply is being recorded or is still owed, or the member's pin was made
 * under a table this run no longer declares, with no apply owed); asking
 * again answers in every case but that last one, which only an operator's
 * apply ends.
 */
export const WORK_ORDER_EXCHANGE_MEMBER_STANDINGS = ["pinned", "not_pinned", "not_known"] as const;
export type WorkOrderExchangeMemberStanding =
  (typeof WORK_ORDER_EXCHANGE_MEMBER_STANDINGS)[number];

/**
 * The reason beside a standing that is not `pinned`. With `not_pinned`, one
 * of four readings that were made: `mob_not_loaded`; `no_live_seat`;
 * `no_apply_in_this_load`: the member is seated and no apply was made in
 * this load of its mob; every load begins so, also where the launch carried
 * the declaration; `private_member`: the member is private to a person, and
 * no apply marks the seat of such a member. With `not_known`, the one
 * reason `seat_not_known`, whichever of its two causes it has.
 */
export const WORK_ORDER_EXCHANGE_MEMBER_REASONS = [
  "mob_not_loaded",
  "no_live_seat",
  "no_apply_in_this_load",
  "private_member",
  "seat_not_known",
] as const;
export type WorkOrderExchangeMemberReason =
  (typeof WORK_ORDER_EXCHANGE_MEMBER_REASONS)[number];

/**
 * What an apply did: it applied the declaration, or the declaration was the
 * applied one already (its members are pinned again all the same).
 */
export const WORK_ORDER_EXCHANGE_APPLY_OUTCOMES = ["applied", "unchanged"] as const;
export type WorkOrderExchangeApplyOutcome =
  (typeof WORK_ORDER_EXCHANGE_APPLY_OUTCOMES)[number];

/**
 * Whether the other side of a pair has an offer the reader sent it, as the
 * host answers at the read (an order's `carried`). `not_yet`: the offer is
 * admitted here and its receiving half is not written on the other side
 * yet; no cause is given. `not_known`: the host cannot tell now, which is
 * never `carried` in its place.
 */
export const WORK_ORDER_CARRIED = ["carried", "not_yet", "not_known"] as const;
export type WorkOrderCarried = (typeof WORK_ORDER_CARRIED)[number];

/**
 * What the host has not carried to the other side of a pair: an offer, or
 * what the other side did and the sending half does not read yet.
 */
export const WORK_ORDER_NOT_CARRIED_DIRECTIONS = ["offer", "decision"] as const;
export type WorkOrderNotCarriedDirection =
  (typeof WORK_ORDER_NOT_CARRIED_DIRECTIONS)[number];

/**
 * Why it is not carried. `refused`: Core refused the host's input, and
 * `orderRefusal` holds Core's refusal code. `failed`: a read or a store
 * failed in that pass; the host's next pass tries again, and a pass is
 * started by an event (a moved order, an apply), never by a timer.
 */
export const WORK_ORDER_NOT_CARRIED_CAUSES = [
  "offering_mob_not_loaded",
  "accepting_mob_not_loaded",
  "accepting_mob_has_no_workgraph",
  "refused",
  "failed",
] as const;
export type WorkOrderNotCarriedCause = (typeof WORK_ORDER_NOT_CARRIED_CAUSES)[number];

/** The side of a followed pair the handle's mob is on. */
export const WORK_ORDER_PAIR_SIDES = ["offerer", "acceptor"] as const;
export type WorkOrderPairSide = (typeof WORK_ORDER_PAIR_SIDES)[number];

/**
 * Members the offer door refuses as invalid params: the other side's order
 * is set by host code that admits a counterpart's offer, and the realm is
 * the runtime's own. The SDK sends neither.
 */
const OFFER_NEVER_SENT: readonly string[] = ["counterpart_order", "realm_id"];
/** The same two under the names a caller of this SDK might give them. */
const OFFER_NEVER_GIVEN: readonly string[] = [
  "counterpart_order",
  "counterpartOrder",
  "realm_id",
  "realmId",
];
const OFFER_KEY_NAMES: readonly string[] = ["operation_key", "operationKey"];
const OFFER_NAMED: readonly string[] = [
  "namespace",
  "kind",
  "acceptor",
  "subject",
  "parent",
  "terms",
  "files",
  "supersedes",
  "protocol",
];

function known(list: readonly string[], value: unknown): boolean {
  return typeof value === "string" && list.includes(value);
}

function text(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function count(value: unknown): number | null {
  return typeof value === "number" && Number.isInteger(value) ? value : null;
}

function object(value: unknown): WorkOrderWireObject | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? { ...(value as Record<string, unknown>) }
    : null;
}

function rest(data: Record<string, unknown>, named: readonly string[]): WorkOrderWireObject {
  const others: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(data)) {
    if (!named.includes(key)) others[key] = value;
  }
  return others;
}

/**
 * An answer, or a part of one, as an object. The request left and the
 * gateway acted on it, so an answer that cannot be read is not a `TypeError`
 * (that is for the caller's arguments, refused before anything is sent) but
 * a `ContractMismatchError`.
 */
function answer(raw: unknown, what: string): Record<string, unknown> {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    throw new ContractMismatchError(`${what} must be an object`);
  }
  return raw as Record<string, unknown>;
}

// -- Requests -----------------------------------------------------------------

/** The acceptor of an offer: a member's name, or a designation object. */
export type WorkOrderAcceptor = string | WorkOrderWireObject;

/**
 * The acceptor of an offer, by the name of a member of the handle's mob.
 *
 * The gateway lowers the name to the member's owner key of that mob. It
 * reads the name by the mob's name rule: a name that is a member id names
 * that member, and a name that is none (`team:alice`: a colon, a dot,
 * another character a member id cannot hold, or a leading digit) names the
 * member seated under the id the rule gives the name (`mk--team_calice`). A
 * member id in that form (a string that begins with `mk--`) is read as it is
 * written. A 0.9.21 or 0.9.22 gateway took every name as it was written, so
 * for such a member only the member id was admitted.
 *
 * It does not look the member up: a name no member holds is answered with
 * the one refusal about an acceptor (`authority_not_live`), as every other
 * failure on the acceptor's side of a new offer is.
 */
export function workOrderMember(member: string): { kind: "member"; member: string } {
  if (typeof member !== "string") throw new TypeError("member must be a string");
  if (member.trim() === "") throw new TypeError("member must not be empty");
  return { kind: "member", member };
}

function acceptorToWire(acceptor: unknown): Record<string, unknown> {
  if (typeof acceptor === "string") return workOrderMember(acceptor);
  if (typeof acceptor === "object" && acceptor !== null && !Array.isArray(acceptor)) {
    return { ...(acceptor as Record<string, unknown>) };
  }
  throw new TypeError("acceptor must be a member name or a designation object");
}

/** Exact inputs requested for a local assignment. Only the host can authorize access. */
export interface WorkOrderFiles {
  readonly inputs: readonly FileRevision[];
  readonly rights: readonly ("read" | "derive")[];
  readonly expiresAtMs: number;
  readonly returnTo: FilePrincipal;
  readonly purpose: string;
  readonly resultRequired: boolean;
  /** Explicitly request access for this order. Otherwise existing grants must suffice. */
  readonly grantTemporary?: boolean;
}

/** Links an existing item evidence record and publication operation to a pinned result. */
export interface WorkOrderFileResult {
  readonly file: FileRevision;
  readonly evidenceId: string;
  readonly operationId: string;
}

function workOrderFilesToWire(files: WorkOrderFiles) {
  if (!Number.isSafeInteger(files.expiresAtMs)) throw new TypeError("Invalid file expiry");
  return {
    inputs: files.inputs.map(fileRevisionToWire), rights: files.rights,
    expires_at_ms: files.expiresAtMs, return_to: filePrincipalToWire(files.returnTo),
    purpose: files.purpose, result_required: files.resultRequired,
    ...(files.grantTemporary === undefined ? {} : { grant_temporary: files.grantTemporary }),
  };
}

function readFiles(value: unknown): WorkOrderFiles {
  const fields = answer(value, "order file terms");
  const { inputs, rights, expires_at_ms, purpose, result_required, grant_temporary } = fields;
  if (!Array.isArray(inputs) || !Array.isArray(rights) ||
      typeof expires_at_ms !== "number" || !Number.isSafeInteger(expires_at_ms) ||
      typeof purpose !== "string" || typeof result_required !== "boolean" ||
      (grant_temporary !== undefined && typeof grant_temporary !== "boolean")) {
    throw new ContractMismatchError("Invalid order file terms");
  }
  return {
    inputs: inputs.map(parseFileRevision),
    rights: rights.map((right: unknown) => {
      if (right !== "read" && right !== "derive") {
        throw new ContractMismatchError("Unknown order file right");
      }
      return right;
    }),
    expiresAtMs: expires_at_ms, returnTo: parseFilePrincipal(fields.return_to),
    purpose, resultRequired: result_required,
    ...(grant_temporary === undefined ? {} : { grantTemporary: grant_temporary }),
  };
}

function readFileResult(value: unknown): WorkOrderFileResult {
  const { file, evidence_id, operation_id } = answer(value, "order file result");
  if (typeof evidence_id !== "string" || typeof operation_id !== "string") {
    throw new ContractMismatchError("Invalid order file result");
  }
  return { file: parseFileRevision(file), evidenceId: evidence_id, operationId: operation_id };
}

/**
 * The content of an offer: Core's offer request, as the gateway reads it.
 *
 * `kind` is `transfer` or `assign`. `acceptor` is a member name (see
 * {@link workOrderMember}) or a designation object: `{kind: "member",
 * member}`, or Core's own designation of an owner of this graph (`{kind:
 * "local", key}`; the host's principal is `{kind: "principal", id:
 * "host"}`). The gateway refuses a designation of kind `counterpart` as
 * invalid params: an order between two mobs is offered by a member's own
 * tool, never through these calls. `subject`
 * is `{item: {item_id, item_revision}}` for a transfer and `{proposed:
 * {title, description}}` for an assign. `parent` (`{item_id, order_id}`) makes an assign a
 * delegated child of an item the offerer holds. `terms` are
 * `offer_expires_at`, `holder_lease_seconds` and `note`. `supersedes` names
 * a still-offered order of the same offerer that this offer replaces.
 * `protocol` and `namespace` are sent only when set. `extra` holds any
 * further member of Core's request, sent under its own name.
 *
 * {@link workOrderTransfer} and {@link workOrderAssign} build the two kinds.
 *
 * The offerer is the caller and never a member of the offer. The other
 * side's order (`counterpart_order`) and the realm (`realm_id`) are never
 * sent: the gateway refuses both, and an offer that names either throws a
 * `TypeError` and sends nothing.
 */
export interface WorkOrderOffer {
  readonly kind: WorkOrderKind | (string & {});
  readonly acceptor: WorkOrderAcceptor;
  readonly subject: WorkOrderWireObject;
  readonly parent?: WorkOrderWireObject;
  readonly terms?: WorkOrderWireObject;
  /** Serialized under terms.files. Supply this or a raw terms.files, never both. */
  readonly files?: WorkOrderFiles;
  readonly supersedes?: string;
  readonly protocol?: number;
  readonly namespace?: string;
  readonly extra?: WorkOrderWireObject;
}

/**
 * Offer the whole of the item `itemId`, as it is at `itemRevision`, to
 * `acceptor`. The offerer must hold the item's claim; an item that moved
 * past the revision refuses the acceptance.
 */
export function workOrderTransfer(
  acceptor: WorkOrderAcceptor,
  itemId: string,
  itemRevision: number,
  options: {
    readonly terms?: WorkOrderWireObject;
    readonly supersedes?: string;
    readonly namespace?: string;
  } = {},
): WorkOrderOffer {
  if (typeof itemId !== "string") throw new TypeError("itemId must be a string");
  if (!Number.isSafeInteger(itemRevision)) {
    throw new TypeError("itemRevision must be an integer");
  }
  return {
    kind: "transfer",
    acceptor,
    subject: { item: { item_id: itemId, item_revision: itemRevision } },
    ...(options.terms !== undefined ? { terms: options.terms } : {}),
    ...(options.supersedes !== undefined ? { supersedes: options.supersedes } : {}),
    ...(options.namespace !== undefined ? { namespace: options.namespace } : {}),
  };
}

/**
 * Offer a proposed item titled `title` to `acceptor`. Nothing is created
 * until the offer is accepted.
 */
export function workOrderAssign(
  acceptor: WorkOrderAcceptor,
  title: string,
  options: {
    readonly description?: string;
    readonly files?: WorkOrderFiles;
    readonly parent?: WorkOrderWireObject;
    readonly terms?: WorkOrderWireObject;
    readonly supersedes?: string;
    readonly namespace?: string;
  } = {},
): WorkOrderOffer {
  if (typeof title !== "string") throw new TypeError("title must be a string");
  const proposed: Record<string, unknown> = { title };
  if (options.description !== undefined) proposed.description = options.description;
  return {
    kind: "assign",
    acceptor,
    subject: { proposed },
    ...(options.files !== undefined ? { files: options.files } : {}),
    ...(options.parent !== undefined ? { parent: options.parent } : {}),
    ...(options.terms !== undefined ? { terms: options.terms } : {}),
    ...(options.supersedes !== undefined ? { supersedes: options.supersedes } : {}),
    ...(options.namespace !== undefined ? { namespace: options.namespace } : {}),
  };
}

/**
 * The params of `meta/workgraph/orders/offer` for `offer`, without the
 * operation key. An `acceptor` given as a name becomes the member form.
 * Throws a `TypeError` for an offer that names the other side's order, a
 * realm or an operation key (the key is the call's own argument), and for
 * one without `kind`, `acceptor` or `subject`.
 */
export function workOrderOfferToDict(offer: WorkOrderOffer): Record<string, unknown> {
  if (typeof offer !== "object" || offer === null || Array.isArray(offer)) {
    throw new TypeError("offer must be an object");
  }
  const given = offer as unknown as Record<string, unknown>;
  const extra = (offer.extra ?? {}) as Record<string, unknown>;
  for (const key of OFFER_NEVER_GIVEN) {
    if (key in given) {
      throw new TypeError(`${key} is not accepted by meta/workgraph/orders/offer`);
    }
  }
  for (const key of OFFER_NEVER_SENT) {
    if (key in extra) {
      throw new TypeError(`${key} is not accepted by meta/workgraph/orders/offer`);
    }
  }
  for (const key of OFFER_KEY_NAMES) {
    if (key in given || key in extra) {
      throw new TypeError(`${key} is the call's own argument, not a member of the offer`);
    }
  }
  if (offer.kind === undefined || offer.kind === null) throw new TypeError("an offer needs kind");
  if (offer.acceptor === undefined || offer.acceptor === null) {
    throw new TypeError("an offer needs acceptor");
  }
  if (offer.subject === undefined || offer.subject === null) {
    throw new TypeError("an offer needs subject");
  }
  const params: Record<string, unknown> = {
    kind: offer.kind,
    acceptor: acceptorToWire(offer.acceptor),
    subject: { ...offer.subject },
  };
  if (offer.parent !== undefined) params.parent = { ...offer.parent };
  if (offer.terms !== undefined) params.terms = { ...offer.terms };
  if (offer.files !== undefined) {
    if (offer.terms && "files" in offer.terms) throw new TypeError("File terms supplied twice");
    params.terms = { ...offer.terms, files: workOrderFilesToWire(offer.files) };
  }
  if (offer.supersedes !== undefined) params.supersedes = offer.supersedes;
  if (offer.protocol !== undefined) params.protocol = offer.protocol;
  if (offer.namespace !== undefined) params.namespace = offer.namespace;
  for (const [key, value] of Object.entries(extra)) {
    if (OFFER_NAMED.includes(key)) {
      throw new TypeError(`extra names ${key}, a member the offer has a field for`);
    }
    params[key] = value;
  }
  return params;
}

/**
 * A reason for a decline, a withdrawal, an unsuccessful close or a sever:
 * a note (text), or Core's reason object (`{code?, note?}`, in wire form).
 */
export type WorkOrderReasonInput = string | WorkOrderWireObject;

/**
 * One piece of evidence a close is bound to: the id of evidence already
 * recorded on the subject item, or Core's evidence object in wire form
 * (`{kind: "item", evidence_id}`, `{kind: "counterpart_digest",
 * evidence_kind, digest}`).
 */
export type WorkOrderEvidenceInput = string | WorkOrderWireObject;

/**
 * A reason object (Core's `WorkOrderReason`): free text for the other party
 * (`note`) and a typed cause (`code`, one of {@link WORK_ORDER_REASON_CODES};
 * `unspecified` when left out). Each is sent only when given. The note is
 * content for the other party and never an instruction.
 */
export function workOrderReason(
  note?: string,
  options: { readonly code?: WorkOrderReasonCode | (string & {}) } = {},
): Record<string, unknown> {
  const reason: Record<string, unknown> = {};
  if (options.code !== undefined) {
    if (typeof options.code !== "string") throw new TypeError("code must be a string");
    reason.code = options.code;
  }
  if (note !== undefined) {
    if (typeof note !== "string") throw new TypeError("note must be a string");
    if (note === "") throw new TypeError("note must not be empty: leave it out to state none");
    reason.note = note;
  }
  return reason;
}

function reasonToWire(reason: unknown): Record<string, unknown> {
  if (typeof reason === "string") return workOrderReason(reason);
  if (typeof reason === "object" && reason !== null && !Array.isArray(reason)) {
    return { ...(reason as Record<string, unknown>) };
  }
  throw new TypeError("reason must be a note or a reason object");
}

function evidenceToWire(evidence: unknown): Record<string, unknown>[] {
  if (!Array.isArray(evidence)) {
    throw new TypeError("evidence must be a list of evidence ids or evidence objects");
  }
  return evidence.map((reference: unknown) => {
    // An id names evidence already recorded on the subject item.
    if (typeof reference === "string") return { kind: "item", evidence_id: reference };
    if (typeof reference === "object" && reference !== null && !Array.isArray(reference)) {
      return { ...(reference as Record<string, unknown>) };
    }
    throw new TypeError("an evidence reference is an evidence id or an evidence object");
  });
}

/**
 * The options of an input on an existing order (`workgraphOrdersWithdraw`,
 * `workgraphOrdersAccept`, `workgraphOrdersDecline`, `workgraphOrdersSever`).
 * `reason` says why, if stated (an accept has none; a decline takes its
 * reason as an argument). `extra` holds any further member of Core's input,
 * under the wire's name.
 */
export interface WorkOrderInputOptions {
  readonly reason?: WorkOrderReasonInput;
  readonly extra?: WorkOrderWireObject;
}

/**
 * The options of `workgraphOrdersClose`: `evidence` the closure is bound to
 * (required by Core for the outcome `completed`), `reason` for an
 * unsuccessful closure, `result` a text for the other party, read as the
 * closure's `result` (Core takes it only with the outcome `completed`; it
 * is sent only when given, and an empty one is refused before anything is
 * sent).
 */
export interface WorkOrderCloseOptions extends WorkOrderInputOptions {
  /** A completed result must also name the existing evidence in evidence. */
  readonly fileResult?: WorkOrderFileResult;
  readonly evidence?: readonly WorkOrderEvidenceInput[];
  readonly result?: string;
}

/**
 * Members an input on an existing order never carries beside its own: the
 * method names the input's kind, the key, the order and the version are the
 * call's own arguments, and the realm is the runtime's own.
 */
const INPUT_NEVER_GIVEN: readonly string[] = [
  "kind",
  "realm_id",
  "realmId",
  "operation_key",
  "operationKey",
  "order_id",
  "orderId",
  "expected_version",
  "expectedVersion",
];

/**
 * The members of an input on an existing order (Core's `WorkOrderInput`,
 * without its kind): each that is set, and nothing else. `outcome` is a
 * close's. Throws a `TypeError` for options that name `kind` (the method
 * names the input), a realm, or one of the call's own arguments.
 */
export function workOrderInputToDict(
  options: WorkOrderCloseOptions = {},
  outcome?: string,
): Record<string, unknown> {
  optionsObject(options);
  const given = options as unknown as Record<string, unknown>;
  const extra = (options.extra ?? {}) as Record<string, unknown>;
  for (const key of INPUT_NEVER_GIVEN) {
    if (key in given || key in extra) {
      throw new TypeError(`${key} is not a member of an order input`);
    }
  }
  const params: Record<string, unknown> = {};
  if (outcome !== undefined) {
    if (typeof outcome !== "string") throw new TypeError("outcome must be a string");
    params.outcome = outcome;
  }
  if (options.evidence !== undefined) params.evidence = evidenceToWire(options.evidence);
  if (options.fileResult !== undefined) {
    const { file, operationId, evidenceId } = options.fileResult;
    params.file_result = { file: fileRevisionToWire(file), evidence_id: evidenceId, operation_id: operationId };
  }
  if (options.reason !== undefined) params.reason = reasonToWire(options.reason);
  if (options.result !== undefined) {
    if (typeof options.result !== "string") throw new TypeError("result must be a string");
    if (options.result === "") {
      throw new TypeError("result must not be empty: leave it out to state none");
    }
    params.result = options.result;
  }
  for (const [key, value] of Object.entries(extra)) {
    if (key in params) {
      throw new TypeError(`extra names ${key}, a member the call has an option for`);
    }
    params[key] = value;
  }
  return params;
}

/**
 * Core's order filter (`workgraphOrdersList`). `mine` selects the orders in
 * which the caller itself plays that part (`offerer`, `acceptor`, `holder`);
 * `acceptor` and `offerer` select by Core's designation; `states` by stored
 * state (every state when absent); `counterpartOrder` is the reference of
 * the other side's order. `cursor` continues after an earlier page's
 * `nextCursor`. `extra` holds any further member of Core's filter, under
 * the wire's name. The realm is the runtime's own: a filter that names
 * `realm_id` throws a `TypeError` and sends nothing.
 *
 * The key of an `acceptor` or `offerer` designation is compared as an order
 * stores it: a mob member's key holds the member id, as the order answers
 * show it (`mk--team_calice` for a member named `team:alice`). A name is not
 * read in a filter in this release: a key that holds one selects no order,
 * and no error is answered.
 */
export interface WorkOrderListOptions {
  readonly namespace?: string;
  readonly mine?: string;
  readonly acceptor?: WorkOrderWireObject;
  readonly offerer?: WorkOrderWireObject;
  readonly itemId?: string;
  readonly parentItemId?: string;
  readonly exchange?: string;
  readonly counterpartOrder?: string;
  readonly states?: readonly (WorkOrderState | (string & {}))[];
  readonly limit?: number;
  readonly cursor?: string;
  readonly extra?: WorkOrderWireObject;
}

/**
 * The options of `workgraphOrdersPending`: `role` is the part the caller
 * plays in the offered orders, sent only when given (the gateway reads
 * `offerer` otherwise). The rest narrows the read as for
 * {@link WorkOrderListOptions}; the gateway sets the part and the state
 * itself, so there is no `mine` and no `states`.
 */
export interface WorkOrderPendingOptions
  extends Omit<WorkOrderListOptions, "mine" | "states"> {
  readonly role?: WorkOrderPendingRole | (string & {});
}

/** The realm is the runtime's own on a read too. */
const FILTER_NEVER_GIVEN: readonly string[] = ["realm_id", "realmId"];

function optionsObject(options: unknown): void {
  if (typeof options !== "object" || options === null || Array.isArray(options)) {
    throw new TypeError("options must be an object");
  }
}

/** Core's order filter as the wire carries it: each member that is set. */
export function workOrderListOptionsToDict(
  options: WorkOrderListOptions = {},
): Record<string, unknown> {
  optionsObject(options);
  const given = options as unknown as Record<string, unknown>;
  const extra = (options.extra ?? {}) as Record<string, unknown>;
  for (const key of FILTER_NEVER_GIVEN) {
    if (key in given || key in extra) {
      throw new TypeError(`${key} is not accepted: work orders are read in the runtime's realm`);
    }
  }
  const params: Record<string, unknown> = {};
  if (options.namespace !== undefined) params.namespace = options.namespace;
  if (options.mine !== undefined) params.mine = options.mine;
  if (options.acceptor !== undefined) {
    // A filter selects by Core's designation; a name is a member of the mob
    // only at the offer door, so it is not lowered here.
    if (typeof options.acceptor !== "object" || options.acceptor === null) {
      throw new TypeError("a filter's acceptor is a designation object, not a name");
    }
    params.acceptor = { ...options.acceptor };
  }
  if (options.offerer !== undefined) params.offerer = { ...options.offerer };
  if (options.itemId !== undefined) params.item_id = options.itemId;
  if (options.parentItemId !== undefined) params.parent_item_id = options.parentItemId;
  if (options.exchange !== undefined) params.exchange = options.exchange;
  if (options.counterpartOrder !== undefined) params.counterpart_order = options.counterpartOrder;
  if (options.states !== undefined) {
    if (typeof options.states === "string") {
      throw new TypeError("states must be a list of states, not one text");
    }
    params.states = [...options.states];
  }
  if (options.limit !== undefined) params.limit = options.limit;
  if (options.cursor !== undefined) params.cursor = options.cursor;
  for (const [key, value] of Object.entries(extra)) {
    if (key in params) {
      throw new TypeError(`extra names ${key}, a member the filter has an option for`);
    }
    params[key] = value;
  }
  return params;
}

/** The params of `meta/workgraph/orders/pending` for `options`. */
export function workOrderPendingOptionsToDict(
  options: WorkOrderPendingOptions = {},
): Record<string, unknown> {
  optionsObject(options);
  const { role, ...filter } = options;
  const params = workOrderListOptionsToDict(filter);
  if (role !== undefined) {
    if (typeof role !== "string") throw new TypeError("role must be a string");
    params.role = role;
  }
  return params;
}

// -- Orders -------------------------------------------------------------------

const ORDER_NAMED: readonly string[] = [
  "id",
  "realm_id",
  "namespace",
  "protocol",
  "version",
  "kind",
  "offerer",
  "acceptor",
  "subject",
  "parent",
  "terms",
  "files_unavailable",
  "state",
  "closure",
  "supersedes",
  "superseded_by",
  "counterpart_order",
  "decisions",
  "created_at",
  "updated_at",
  "terminal_at",
  "standing",
  "carried",
  "not_yet_carried",
];

/**
 * What a party reads of an order (Core's `WorkOrderRead`).
 *
 * `version` is the order's version: a later input states the version it
 * read (`workgraphOrdersWithdraw` takes it as `expectedVersion`). `state` is
 * the stored lifecycle state, one of {@link WORK_ORDER_STATES}; `standing`
 * says how the order stood when it was read, one of
 * {@link WORK_ORDER_STANDINGS}. A read records nothing, so an offer whose
 * stated time has run out is still `offered` in `state` and
 * `offer_expired_unobserved` in `standing`: read both. An order whose stored
 * record the lifecycle cannot classify reads `not_classified` in `standing`,
 * with `state` and `version` as stored: nothing is said of how it stands
 * now, and every input on it is answered as a fault of the store. A value
 * of `kind`, `state` or `standing` this SDK does not list is kept as the
 * gateway sent it (`knownKind`, `knownState`, `knownStanding` say whether it
 * is listed).
 *
 * `offerer` and `acceptor` are the parties, `subject` what the order
 * concerns, `parent` the parent of a delegated child, `terms` the offer's
 * terms, `closure` how it was closed (with the holder's `result` text where
 * a completed closure stated one), `decisions` each decision in the order
 * made (an input's key and digest only where the reader made it): all as
 * the gateway sent them. `counterpartOrder` is the reference of the other
 * side's order, for the receiving half of an exchange. `extra` holds any
 * other member.
 *
 * An order offered to the other side of a pair is written here first and
 * carried to the other side by the host. `carried` says whether the other
 * side has the offer, one of {@link WORK_ORDER_CARRIED} (`knownCarried`):
 * it is on the read of the order's offerer, and of an operator of the host
 * reading one order by its id, while the order is stored as `offered`;
 * `null` on every other read, which means nothing was asked.
 * `notYetCarried` is true on a read that names a pair (`workgraphOrdersGet`
 * with `exchange`) of an order whose offer the host has not carried yet,
 * and false wherever the gateway does not say so. False does not say that
 * the offer is carried: the gateway names what the host's last pass left
 * not carried, and an order offered since that pass is not named yet.
 * Neither says why: the
 * cause is on the exchange's read (a pair's `notCarried`).
 *
 * An order can end without a decision of either party, and the read says
 * how. `state` `severed`: the host ended it, and the last decision's
 * `sever_cause` (one of {@link WORK_ORDER_SEVER_CAUSES}) says why. With the
 * cause `exchange_withdrawn` the host ended an order between two mobs
 * because its pair was removed (or declared again with other parties) or
 * the other mob was destroyed; for the cause `exchange_withdrawn` the item,
 * its claim and its attention are untouched. With the cause
 * `party_seat_ended` the holder's seat ended and the order was ended in the
 * holder's mob (`workgraphOrdersSever` there); that sever, of the order in
 * the holder's mob, releases the item's claim there, through the item's
 * own lifecycle, and stops its attention. The offerer's order in another
 * mob then reads `severed` with the same cause and touches no item: the
 * offering mob holds no item of that work.
 * `state` `declined` with the reason code `offer_expired` (the last
 * decision's `reason`, `code`): the offer's time ran out on the other side,
 * or before the work reached it. `declined` with a note that says that the
 * seat the work was offered to, or the seat that offered it, has ended: an
 * offer bound to a seat that ended was taken back. That note is text for a
 * person; no code states it.
 */
export interface WorkOrderRead {
  readonly id: string;
  readonly version: number | null;
  readonly kind: WorkOrderKind | (string & {});
  readonly knownKind: boolean;
  readonly state: WorkOrderState | (string & {});
  readonly knownState: boolean;
  readonly standing: WorkOrderStanding | (string & {});
  readonly knownStanding: boolean;
  readonly offerer: WorkOrderWireObject | null;
  readonly acceptor: WorkOrderWireObject | null;
  readonly subject: WorkOrderWireObject | null;
  readonly realmId: string | null;
  readonly namespace: string | null;
  readonly protocol: number | null;
  readonly parent: WorkOrderWireObject | null;
  readonly terms: WorkOrderWireObject | null;
  readonly closure: WorkOrderWireObject | null;
  readonly files?: WorkOrderFiles;
  readonly fileResult?: WorkOrderFileResult;
  /** Set when the gateway withheld file references from this reader. */
  readonly filesUnavailable?: boolean;
  readonly supersedes: string | null;
  readonly supersededBy: string | null;
  readonly counterpartOrder: string | null;
  readonly decisions: readonly WorkOrderWireObject[];
  readonly createdAt: string | null;
  readonly updatedAt: string | null;
  readonly terminalAt: string | null;
  readonly carried: WorkOrderCarried | (string & {}) | null;
  readonly knownCarried: boolean;
  readonly notYetCarried: boolean;
  readonly extra: WorkOrderWireObject;
}

/**
 * Read one order. Throws `ContractMismatchError` for an order that is no
 * object or has no id.
 */
export function parseWorkOrderRead(raw: unknown): WorkOrderRead {
  const d = answer(raw, "a work order");
  if (typeof d.id !== "string") {
    throw new ContractMismatchError("a work order's id must be a string");
  }
  // A value that is no text reads as empty: no known value, and never one
  // this SDK chose.
  const kind = text(d.kind) ?? "";
  const state = text(d.state) ?? "";
  const standing = text(d.standing) ?? "";
  const terms = object(d.terms);
  const closure = object(d.closure);
  if (d.files_unavailable !== undefined && typeof d.files_unavailable !== "boolean") {
    throw new ContractMismatchError("Invalid order file availability");
  }
  const decisions: WorkOrderWireObject[] = [];
  for (const decision of Array.isArray(d.decisions) ? d.decisions : []) {
    const read = object(decision);
    if (read !== null) decisions.push(read);
  }
  return {
    id: d.id,
    version: count(d.version),
    kind,
    knownKind: known(WORK_ORDER_KINDS, kind),
    state,
    knownState: known(WORK_ORDER_STATES, state),
    standing,
    knownStanding: known(WORK_ORDER_STANDINGS, standing),
    offerer: object(d.offerer),
    acceptor: object(d.acceptor),
    subject: object(d.subject),
    realmId: text(d.realm_id),
    namespace: text(d.namespace),
    protocol: count(d.protocol),
    parent: object(d.parent),
    terms,
    closure,
    ...(terms?.files !== undefined ? { files: readFiles(terms.files) } : {}),
    ...(closure?.file_result !== undefined ? { fileResult: readFileResult(closure.file_result) } : {}),
    ...(d.files_unavailable !== undefined ? { filesUnavailable: d.files_unavailable } : {}),
    supersedes: text(d.supersedes),
    supersededBy: text(d.superseded_by),
    counterpartOrder: text(d.counterpart_order),
    decisions,
    createdAt: text(d.created_at),
    updatedAt: text(d.updated_at),
    terminalAt: text(d.terminal_at),
    carried: text(d.carried),
    knownCarried: known(WORK_ORDER_CARRIED, d.carried),
    // Said only where the gateway says true: nothing else is one.
    notYetCarried: d.not_yet_carried === true,
    extra: rest(d, ORDER_NAMED),
  };
}

const PAGE_NAMED: readonly string[] = ["orders", "next_cursor", "not_yet_carried"];

/**
 * The options of `workgraphOrdersGet`. `exchange` names a pair the caller
 * follows, at the handle of the pair's offering mob: the read is then of an
 * order that mob sent under the pair. It is sent only when given.
 */
export interface WorkOrderGetOptions {
  readonly exchange?: string;
}

/**
 * One page of orders (`workgraphOrdersList`, `workgraphOrdersPending`).
 * `nextCursor` continues the read as the next call's `cursor`; `null` at the
 * last page.
 *
 * `notYetCarried` holds, on a list that names a pair (`exchange`), the ids
 * of the listed orders whose offer the host has not carried to the other
 * side yet; empty where the gateway names none, and on every other page. An
 * id it does not hold does not say that the order's offer is carried: the
 * gateway names what the host's last pass left not carried. It
 * gives no cause. `extra` holds any other member of the page.
 */
export interface WorkOrderPage {
  readonly orders: readonly WorkOrderRead[];
  readonly nextCursor: string | null;
  readonly notYetCarried: readonly string[];
  readonly extra: WorkOrderWireObject;
}

export function parseWorkOrderPage(raw: unknown): WorkOrderPage {
  const d = answer(raw, "a page of work orders");
  if (!Array.isArray(d.orders)) {
    throw new ContractMismatchError("a page of work orders has no list of orders");
  }
  const waiting: unknown[] = Array.isArray(d.not_yet_carried) ? d.not_yet_carried : [];
  return {
    orders: d.orders.map(parseWorkOrderRead),
    nextCursor: text(d.next_cursor),
    notYetCarried: waiting.filter((id): id is string => typeof id === "string"),
    extra: rest(d, PAGE_NAMED),
  };
}

const FOLLOWED_PAIR_NAMED: readonly string[] = [
  "pair",
  "label",
  "offerer_mob",
  "acceptor_mob",
  "side",
];

/**
 * One pair of the host's exchange in force that names the handle's mob and
 * that the caller follows (`workgraphOrdersPairs`).
 *
 * `pair` is the pair's id: what `workgraphOrdersList` and
 * `workgraphOrdersGet` take as `exchange`. `label` is the host's label for
 * it, `offererMob` and `acceptorMob` its two mobs, and `side` the side the
 * handle's mob is on, one of {@link WORK_ORDER_PAIR_SIDES} (kept as sent
 * when not listed; `knownSide`). The orders sent under a pair are read at
 * the handle of its offering mob. `extra` holds any other member.
 */
export interface WorkOrderFollowedPair {
  readonly pair: string;
  readonly side: WorkOrderPairSide | (string & {});
  readonly knownSide: boolean;
  readonly label: string | null;
  readonly offererMob: string | null;
  readonly acceptorMob: string | null;
  readonly extra: WorkOrderWireObject;
}

/**
 * Read one followed pair. Throws `ContractMismatchError` for a pair that is
 * no object or has no id.
 */
export function parseWorkOrderFollowedPair(raw: unknown): WorkOrderFollowedPair {
  const d = answer(raw, "a followed pair");
  if (typeof d.pair !== "string") {
    throw new ContractMismatchError("a followed pair's id must be a string");
  }
  const side = text(d.side) ?? "";
  return {
    pair: d.pair,
    side,
    knownSide: known(WORK_ORDER_PAIR_SIDES, side),
    label: text(d.label),
    offererMob: text(d.offerer_mob),
    acceptorMob: text(d.acceptor_mob),
    extra: rest(d, FOLLOWED_PAIR_NAMED),
  };
}

/**
 * The pairs of a `meta/workgraph/orders/pairs` answer, in the gateway's
 * order. Throws `ContractMismatchError` for an answer that holds no list of
 * pairs: it is never read as "no pair".
 */
export function parseWorkOrderFollowedPairs(raw: unknown): readonly WorkOrderFollowedPair[] {
  const d = answer(raw, "the pairs a caller follows");
  if (!Array.isArray(d.pairs)) {
    throw new ContractMismatchError("the answer has no list of pairs");
  }
  return d.pairs.map(parseWorkOrderFollowedPair);
}

const RECEIPT_NAMED: readonly string[] = [
  "order_id",
  "step",
  "input",
  "identity",
  "order_version",
  "state",
  "item",
  "supersedes",
  "at",
];

/**
 * The receipt of one committed keyed input (Core's `WorkOrderReceipt`).
 *
 * It records what the input did, not the current state. If the caller can
 * still read the receipt, a replay returns it unchanged even if the order
 * has since changed. `orderId` is the order the input acted on
 * (for an offer, the order it created); `orderVersion` and `state` are the
 * order's after the commit; `identity` is the input's key and digest;
 * `item` what the commit did to the subject item. `state`, `step` and
 * `input` are kept as the gateway sent them.
 */
export interface WorkOrderReceipt {
  readonly orderId: string | null;
  readonly orderVersion: number | null;
  readonly state: WorkOrderState | (string & {}) | null;
  readonly step: string | null;
  readonly input: string | null;
  readonly identity: WorkOrderWireObject | null;
  readonly item: WorkOrderWireObject | null;
  readonly supersedes: string | null;
  readonly at: string | null;
  readonly extra: WorkOrderWireObject;
}

export function parseWorkOrderReceipt(raw: unknown): WorkOrderReceipt {
  const d = answer(raw, "a work order receipt");
  return {
    orderId: text(d.order_id),
    orderVersion: count(d.order_version),
    state: text(d.state),
    step: text(d.step),
    input: text(d.input),
    identity: object(d.identity),
    item: object(d.item),
    supersedes: text(d.supersedes),
    at: text(d.at),
    extra: rest(d, RECEIPT_NAMED),
  };
}

const OUTCOME_NAMED: readonly string[] = ["outcome", "receipt", "input_key", "order_id", "step"];

/**
 * The answer of a keyed order write that was not refused (Core's
 * `WorkOrderOutcome`).
 *
 * `outcome` is one of {@link WORK_ORDER_OUTCOMES}:
 *
 * - `committed`: the key was new and the input committed; `receipt` is the
 *   commit's.
 * - `replayed`: the key was already recorded with the same content. Nothing
 *   was written; `receipt` is the first commit's.
 * - `conflict`: the key was already recorded with other content. Nothing
 *   was written; `inputKey` is the key, `orderId` and `step` say what owns
 *   it. Use another key for another input.
 *
 * `orderId` and `step` are the answer's own where it has them (a conflict)
 * and the receipt's otherwise. An outcome this SDK does not list is kept as
 * the gateway sent it, with `knownOutcome` false and whatever receipt it
 * carried; `extra` holds its other members.
 */
export interface WorkOrderOutcome {
  readonly outcome: WorkOrderOutcomeKind | (string & {});
  readonly knownOutcome: boolean;
  readonly receipt: WorkOrderReceipt | null;
  readonly inputKey: string | null;
  readonly orderId: string | null;
  readonly step: string | null;
  readonly extra: WorkOrderWireObject;
}

/**
 * Read the answer of a keyed order write. Throws `ContractMismatchError`
 * for an answer that is no object or names no outcome.
 */
export function parseWorkOrderOutcome(raw: unknown): WorkOrderOutcome {
  const d = answer(raw, "a work order outcome");
  if (typeof d.outcome !== "string") {
    throw new ContractMismatchError("a work order outcome's outcome must be a string");
  }
  const receipt = object(d.receipt) !== null ? parseWorkOrderReceipt(d.receipt) : null;
  return {
    outcome: d.outcome,
    knownOutcome: known(WORK_ORDER_OUTCOMES, d.outcome),
    receipt,
    inputKey: text(d.input_key),
    orderId: text(d.order_id) ?? receipt?.orderId ?? null,
    step: text(d.step) ?? receipt?.step ?? null,
    extra: rest(d, OUTCOME_NAMED),
  };
}

// -- The exchange declaration -------------------------------------------------

const NOT_CARRIED_NAMED: readonly string[] = ["order_id", "direction", "cause", "order_refusal"];

/**
 * One thing the host's last pass left not carried under a pair, and why: an
 * entry of a pair's `notCarried`.
 *
 * `orderId` is the sending half's id. `direction` is what waits, one of
 * {@link WORK_ORDER_NOT_CARRIED_DIRECTIONS}: the `offer`, or a `decision`
 * the other side made that the sending half does not read yet. `cause` is
 * why, one of {@link WORK_ORDER_NOT_CARRIED_CAUSES}. `orderRefusal` is
 * Core's refusal code where the cause is `refused` (one of
 * `WORK_ORDER_REFUSAL_KINDS`), and `null` for every other cause: the
 * gateway sends none then. A value this SDK does not list is kept as the
 * gateway sent it, with the matching `known*` false. `extra` holds any
 * other member.
 */
export interface WorkOrderNotCarried {
  readonly orderId: string | null;
  readonly direction: WorkOrderNotCarriedDirection | (string & {});
  readonly knownDirection: boolean;
  readonly cause: WorkOrderNotCarriedCause | (string & {});
  readonly knownCause: boolean;
  readonly orderRefusal: string | null;
  readonly knownOrderRefusal: boolean;
  readonly extra: WorkOrderWireObject;
}

export function parseWorkOrderNotCarried(raw: unknown): WorkOrderNotCarried {
  const d = answer(raw, "an entry of what a pair has not carried");
  const direction = text(d.direction) ?? "";
  const cause = text(d.cause) ?? "";
  const orderRefusal = text(d.order_refusal);
  return {
    orderId: text(d.order_id),
    direction,
    knownDirection: known(WORK_ORDER_NOT_CARRIED_DIRECTIONS, direction),
    cause,
    knownCause: known(WORK_ORDER_NOT_CARRIED_CAUSES, cause),
    orderRefusal,
    knownOrderRefusal: orderRefusal !== null && WORK_ORDER_REFUSAL_KINDS.has(orderRefusal),
    extra: rest(d, NOT_CARRIED_NAMED),
  };
}

const PAIR_NAMED: readonly string[] = [
  "id",
  "generation",
  "state",
  "pending",
  "label",
  "offerer_mob",
  "offerers",
  "acceptor_mob",
  "acceptor_member",
  "route",
  "disclose",
  "not_carried",
];

/**
 * One row of the applied exchange declaration: who may offer to which
 * member.
 *
 * `state` is the row's state as the gateway sent it: `{kind: "in_force"}`,
 * `{kind: "withdrawn", revision}` or `{kind: "not_served"}` (a stored row
 * whose other mob is another gateway's: the gateway serves no such row, and
 * it admits no use); `stateKind` is its kind, one of
 * {@link WORK_ORDER_EXCHANGE_PAIR_STATES} (a kind this SDK does not list is
 * kept as sent, with `knownStateKind` false), and `inForce`
 * whether the row is in force and no apply has marked it (a row of a table
 * an earlier run of the gateway applied reads so too: the row admits a use
 * only where the exchange's `declaredInThisRun` is true, see
 * {@link WorkOrderExchange}).
 * `pending` is true
 * for a row an apply has marked and not swapped: it answers unknown until a
 * declaration is applied again. `offerers` (`every_member`, `members` with
 * their names, `the_pair`) and `route` (`same_host`, `to_gateway`,
 * `from_gateway`) are the gateway's objects; `disclose` lists the fields
 * the row discloses.
 *
 * `notCarried` lists what the host's last pass left not carried under the
 * row between its two mobs, each with its cause
 * ({@link WorkOrderNotCarried}). It is empty where every order of the row
 * is carried: the gateway then sends no such member. Only a caller that
 * came with no access view reads it (the host's own connection is one);
 * for every other caller it is empty whatever waits.
 */
export interface WorkOrderExchangePair {
  readonly id: string;
  readonly generation: number | null;
  readonly state: WorkOrderWireObject | null;
  readonly stateKind: WorkOrderExchangePairState | (string & {}) | null;
  readonly knownStateKind: boolean;
  readonly inForce: boolean;
  readonly pending: boolean;
  readonly label: string | null;
  readonly offererMob: string | null;
  readonly offerers: WorkOrderWireObject | null;
  readonly acceptorMob: string | null;
  readonly acceptorMember: string | null;
  readonly route: WorkOrderWireObject | null;
  readonly disclose: readonly unknown[];
  readonly notCarried: readonly WorkOrderNotCarried[];
  readonly extra: WorkOrderWireObject;
}

export function parseWorkOrderExchangePair(raw: unknown): WorkOrderExchangePair {
  const d = answer(raw, "an exchange pair");
  if (typeof d.id !== "string") {
    throw new ContractMismatchError("an exchange pair's id must be a string");
  }
  const state = object(d.state);
  const stateKind = state !== null ? text(state.kind) : null;
  const pending = d.pending === true;
  // What is no list, and an entry that is no object, is read as nothing
  // waiting: never as an entry this SDK made up.
  const notCarried: WorkOrderNotCarried[] = [];
  for (const entry of Array.isArray(d.not_carried) ? d.not_carried : []) {
    if (object(entry) !== null) notCarried.push(parseWorkOrderNotCarried(entry));
  }
  return {
    id: d.id,
    generation: count(d.generation),
    state,
    stateKind,
    knownStateKind: known(WORK_ORDER_EXCHANGE_PAIR_STATES, stateKind),
    inForce: stateKind === "in_force" && !pending,
    pending,
    label: text(d.label),
    offererMob: text(d.offerer_mob),
    offerers: object(d.offerers),
    acceptorMob: text(d.acceptor_mob),
    acceptorMember: text(d.acceptor_member),
    route: object(d.route),
    disclose: Array.isArray(d.disclose) ? [...d.disclose] : [],
    notCarried,
    extra: rest(d, PAIR_NAMED),
  };
}

/**
 * The seat an apply pinned for a declared member: the incarnation of its
 * mob and the member's own generation within it.
 */
export interface WorkOrderExchangeSeat {
  readonly mobIncarnation: string | null;
  readonly memberGeneration: number | null;
}

const MEMBER_NAMED: readonly string[] = ["mob", "member", "pairs", "standing", "seat", "reason"];

/**
 * One member a row in force names, and how it stands: a row of
 * `WorkOrderExchange.members` (named as a row's acceptor) or of
 * `WorkOrderExchange.offerers` (one that may offer under a row). Both lists
 * have this one shape, and both list a member only by a row in force. A
 * member only a withdrawn row names as its acceptor is not listed, and an
 * offer to it is answered as an offer to a member no row declares; a member
 * only a withdrawn row lets offer is not listed, and it offers nothing
 * under that row.
 *
 * `standing` is one of {@link WORK_ORDER_EXCHANGE_MEMBER_STANDINGS}.
 * `pinned`: an apply made in this load of the member's mob reached its seat
 * (`seat`), so it takes new offers under its rows (an acceptor) or is
 * marked to offer under them (an offerer). `not_pinned`: it is not, and
 * `reason` says why, one of four readings that were made (`mob_not_loaded`,
 * `no_live_seat`; `no_apply_in_this_load`: the member is seated and no
 * apply was made in this load of its mob, so apply the declaration, the
 * same revision included; `private_member`). `not_known`: the read says
 * neither that the member is pinned nor that it is not, as an offer to it
 * would be told to ask again; `reason` is `seat_not_known` and `seat` is
 * `null`. Either the member's mob could not answer for it at this read. Or
 * the member is seated and the exchange does not know: an apply that names
 * a new acceptor in its mob is being recorded, or an apply of this run is
 * still owed (its write has no known outcome, or its pin could not be
 * made). While one is owed, a seated member no apply pinned reads so, and
 * so does every member listed among the offerers; an acceptor an earlier
 * apply pinned still reads `pinned`, except where the record the gateway
 * read back holds a table this run did not declare, and there it reads so
 * too. The gateway makes that apply again by
 * itself. Or an earlier apply pinned the member under a table that is no
 * longer the one this run declared, and no apply is owed: it reads so until
 * an operator applies a declaration (a member no apply pinned reads
 * `no_apply_in_this_load` there). The seat is read first: a member whose
 * mob is not loaded, that
 * has no live seat or that is private to a person reads `not_pinned` with
 * that reason whatever the exchange holds. In every case but the last a
 * later read answers by itself; in the last only an operator's apply
 * does. The reasons are listed in
 * {@link WORK_ORDER_EXCHANGE_MEMBER_REASONS}. Every load of a mob begins
 * with no member pinned, also where the launch carried the declaration.
 * A standing or reason this SDK does not list is kept as the gateway sent
 * it, and the SDK does not check that a reason belongs to its standing.
 * `pairs` are the ids of the rows that name the member.
 *
 * The reason is shown here and nowhere a member reads: an offer that is
 * refused gets one answer whatever the cause.
 */
export interface WorkOrderExchangeMember {
  readonly mob: string | null;
  readonly member: string | null;
  readonly pairs: readonly string[];
  readonly standing: WorkOrderExchangeMemberStanding | (string & {});
  readonly knownStanding: boolean;
  /** Whether the member's seat is pinned (`standing` `pinned`). */
  readonly pinned: boolean;
  readonly seat: WorkOrderExchangeSeat | null;
  readonly reason: WorkOrderExchangeMemberReason | (string & {}) | null;
  /** Whether `reason` is listed; false when there is none. */
  readonly knownReason: boolean;
  readonly extra: WorkOrderWireObject;
}

export function parseWorkOrderExchangeMember(raw: unknown): WorkOrderExchangeMember {
  const d = answer(raw, "a declared member");
  const standing = text(d.standing) ?? "";
  const reason = text(d.reason);
  const seat = object(d.seat);
  return {
    mob: text(d.mob),
    member: text(d.member),
    pairs: (Array.isArray(d.pairs) ? d.pairs : []).filter(
      (pair): pair is string => typeof pair === "string",
    ),
    standing,
    knownStanding: known(WORK_ORDER_EXCHANGE_MEMBER_STANDINGS, standing),
    pinned: standing === "pinned",
    seat:
      seat !== null
        ? {
            mobIncarnation: text(seat.mob_incarnation),
            memberGeneration: count(seat.member_generation),
          }
        : null,
    reason,
    knownReason: known(WORK_ORDER_EXCHANGE_MEMBER_REASONS, reason),
    extra: rest(d, MEMBER_NAMED),
  };
}

const EXCHANGE_NAMED: readonly string[] = [
  "revision",
  "pairs",
  "unreadable",
  "kept",
  "launch",
  "declared_in_this_run",
  "members",
  "offerers",
  "outcome",
];

/**
 * The host's applied exchange declaration, as `workgraphExchangesGet` reads
 * it and `workgraphExchangesApply` answers it.
 *
 * `revision` is the applied declaration's; `null` when none is applied (no
 * row is in force). `pairs` are its rows, a withdrawn row included, with
 * its state and revision; `members` each member a row in force names as
 * its acceptor, with how it stands; `offerers` each member that may offer
 * under a row in force, in the same shape. An apply marks offerers as it
 * marks acceptors, and every load of a mob begins with no mark for them
 * too. A row that admits every member of its mob names nobody: of its mob,
 * the members an apply marked in this load are listed and a member with no
 * mark is not. A member only a withdrawn row names is in neither list. A
 * gateway that answers no `offerers` reads as an empty
 * list. `unreadable` says why the stored
 * declaration is not in force when it could not be read. `kept` is whether
 * the host's records keep an applied declaration past this launch. `launch`
 * says what became of the declaration the launch's options carried, one of
 * {@link WORK_ORDER_EXCHANGE_LAUNCHES} (kept as sent when not listed).
 *
 * `declaredInThisRun` (the wire's `declared_in_this_run`) is whether this
 * run of the gateway declared the applied table: its launch's declaration
 * stands as the applied one, or an operator's apply answered in this run.
 * A pair listed with a `state` of kind `in_force` admits a use only where
 * it is true. It is on the read and on an apply's answer; `null` where the
 * gateway answers no such member (one from before it), which says nothing
 * either way.
 *
 * A table admits uses only in the run of the gateway that declared it. A
 * kept table is read back after a restart, so `pairs` still lists its rows
 * (`launch` reads `absent` where the launch carried none) while
 * `declaredInThisRun` is false, and every use of a row is refused
 * `authority_not_live` until `workgraphExchangesApply` is called in the new
 * run.
 *
 * `outcome` is an apply's: one of {@link WORK_ORDER_EXCHANGE_APPLY_OUTCOMES}
 * (`applied`, or `unchanged` for the declaration that was applied already;
 * its members are pinned again all the same). `null` on a read.
 */
export interface WorkOrderExchange {
  readonly revision: number | null;
  readonly pairs: readonly WorkOrderExchangePair[];
  readonly members: readonly WorkOrderExchangeMember[];
  readonly offerers: readonly WorkOrderExchangeMember[];
  readonly launch: WorkOrderExchangeLaunch | (string & {});
  readonly knownLaunch: boolean;
  readonly kept: boolean;
  /** Whether this run declared the applied table; `null` when not said. */
  readonly declaredInThisRun: boolean | null;
  readonly unreadable: string | null;
  readonly outcome: WorkOrderExchangeApplyOutcome | (string & {}) | null;
  /** Whether `outcome` is listed; false on a read. */
  readonly knownOutcome: boolean;
  readonly extra: WorkOrderWireObject;
}

/**
 * Read the exchange declaration. Throws `ContractMismatchError` for an
 * answer without its list of pairs or its list of members.
 */
export function parseWorkOrderExchange(raw: unknown): WorkOrderExchange {
  const d = answer(raw, "the exchange declaration");
  if (!Array.isArray(d.pairs) || !Array.isArray(d.members)) {
    throw new ContractMismatchError(
      "the exchange declaration has no list of pairs or no list of members",
    );
  }
  // A gateway from before the offerers list answers none: no row, which is
  // what such a gateway marks. A value that is no list is not an answer
  // this SDK reads.
  const offerers = d.offerers ?? [];
  if (!Array.isArray(offerers)) {
    throw new ContractMismatchError("the exchange declaration's offerers must be a list");
  }
  // Whether this run declared the table is the gateway's to say. One that
  // says nothing (from before the member) leaves it unsaid: never read as
  // false. A value that is no boolean is not an answer this SDK reads.
  const declared = d.declared_in_this_run ?? null;
  if (declared !== null && typeof declared !== "boolean") {
    throw new ContractMismatchError(
      "the exchange declaration's declared_in_this_run must be a boolean",
    );
  }
  const launch = text(d.launch) ?? "";
  const outcome = text(d.outcome);
  return {
    revision: count(d.revision),
    pairs: d.pairs.map(parseWorkOrderExchangePair),
    members: d.members.map(parseWorkOrderExchangeMember),
    offerers: offerers.map(parseWorkOrderExchangeMember),
    launch,
    knownLaunch: known(WORK_ORDER_EXCHANGE_LAUNCHES, launch),
    kept: d.kept === true,
    declaredInThisRun: declared,
    unreadable: text(d.unreadable),
    outcome,
    knownOutcome: known(WORK_ORDER_EXCHANGE_APPLY_OUTCOMES, outcome),
    extra: rest(d, EXCHANGE_NAMED),
  };
}
