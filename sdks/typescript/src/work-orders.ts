/**
 * Work orders: what a party reads of its orders.
 *
 * A work order is a versioned agreement between two parties about one work
 * item: an offerer offers, the intended acceptor accepts or declines, and
 * the acceptor closes the order with evidence. The RPC serves reads only
 * (`workgraph/orders/get` and `workgraph/orders/list`), and each read is made
 * for the party the HOST bound on the server's WorkGraph service: a party
 * reads its own orders and nobody else's, with the key and digest of an
 * input only where it made that input. No request names the party. The reads
 * are served where a host binds one (a gateway's own authenticated door, a
 * mob host for its members); a plain `rkat-rpc` binds none and refuses both
 * `actor_required`. Offering, accepting, declining, withdrawing and closing
 * an order are not RPC methods.
 *
 * An order keeps the wire shape (snake_case fields) and is checked on read:
 *
 * - Closed: the order's `state` and `kind`, the `kind` of each party and the
 *   `code` of a refusal. A value this SDK does not know fails the read
 *   (`INVALID_RESPONSE`). A refusal bears authority, and an order's state
 *   decides who holds the work, so neither is ever read as another.
 * - Tolerant: the kind of an order ledger entry. A kind this SDK does not
 *   know reads as `{ unknown: <the kind> }`, so a newer server never fails a
 *   reader, which passes over the entries it does not know. And an order's
 *   `carried` (whether the other side of an exchange has an offer yet): a
 *   value this SDK does not know reads as `not_known`, never as a failure
 *   and never as `carried`.
 */

import { MeerkatError } from "./generated/errors.js";
import {
  WORK_ORDER_CARRIED,
  WORK_ORDER_EVENT_KINDS,
  WORK_ORDER_KINDS,
  WORK_ORDER_REFUSAL_CODES,
  WORK_ORDER_STATES,
  parseWorkOwnerKey,
} from "./generated/types.js";
import type {
  WireWorkOrderRefusal,
  WorkOrderEventKind,
  WorkOrderParty,
  WorkOrderRead,
  WorkOrdersResult,
} from "./generated/types.js";

// The vocabularies are the generated inventories of the schema: the order's
// states and kinds and the refusal codes are closed here; the ledger entry's
// kinds and the values of `carried` are the ones this SDK knows, and both
// lists may grow.
export {
  WORK_ORDER_CARRIED,
  WORK_ORDER_EVENT_KINDS,
  WORK_ORDER_KINDS,
  WORK_ORDER_REFUSAL_CODES,
  WORK_ORDER_STATES,
} from "./generated/types.js";

// The party kinds, keyed so the compiler holds the list to the generated
// union: a kind the schema adds, or one it drops, fails the build until it is
// named here.
const PARTY_KINDS = { local: true, counterpart: true } as const satisfies Record<
  WorkOrderParty["kind"],
  true
>;

/** The kind of an order ledger entry that this SDK does not know, as the server sent it. */
export interface WorkOrderEventKindUnknown {
  unknown: string;
}

function invalid(context: string, message: string): MeerkatError {
  return new MeerkatError("INVALID_RESPONSE", `invalid ${context}: ${message}`);
}

function record(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw invalid(context, "expected an object");
  }
  return value as Record<string, unknown>;
}

function present(value: unknown): boolean {
  return value !== undefined && value !== null;
}

function str(data: Record<string, unknown>, key: string, context: string): void {
  if (typeof data[key] !== "string") throw invalid(context, `${key} must be a string`);
}

function optionalStr(data: Record<string, unknown>, key: string, context: string): void {
  if (present(data[key])) str(data, key, context);
}

function count(data: Record<string, unknown>, key: string, context: string): void {
  const value = data[key];
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw invalid(context, `${key} must be a non-negative integer`);
  }
}

function closed(value: unknown, known: readonly string[], field: string, context: string): void {
  if (typeof value !== "string" || !known.includes(value)) {
    throw invalid(context, `unsupported ${field} ${JSON.stringify(value)}`);
  }
}

function optionalRecord(data: Record<string, unknown>, key: string, context: string): void {
  if (present(data[key])) record(data[key], `${context}.${key}`);
}

/**
 * Read one party of an order.
 *
 * Its `kind` is closed (`local` or `counterpart`): another value throws. A
 * local party carries its owner key and, for a mob member, the seat it is
 * pinned to; a counterpart carries its exchange, the generation of that
 * exchange's declaration and the other side's party reference. A field this
 * SDK does not know is passed over.
 */
export function parseWorkOrderParty(value: unknown, context = "WorkOrderParty"): WorkOrderParty {
  const data = record(value, context);
  const kind = data.kind;
  if (typeof kind !== "string" || !Object.prototype.hasOwnProperty.call(PARTY_KINDS, kind)) {
    throw invalid(context, `unsupported party kind ${JSON.stringify(kind)}`);
  }
  if (kind === "local") {
    parseWorkOwnerKey(data.key);
    if (present(data.seat)) {
      const seat = record(data.seat, `${context}.seat`);
      str(seat, "mob_incarnation", `${context}.seat`);
      count(seat, "member_generation", `${context}.seat`);
    }
  } else {
    str(data, "exchange", context);
    count(data, "generation", context);
    str(data, "party_ref", context);
  }
  return data as unknown as WorkOrderParty;
}

/**
 * Read what a party reads of one order, from its wire form.
 *
 * Throws `MeerkatError` (`INVALID_RESPONSE`) on a missing or mistyped field
 * and on a `state`, `kind` or party `kind` this SDK does not know. The
 * subject, terms, closure, parent and decisions are kept as the server sent
 * them; a decision carries the key and digest of its input (`identity`) only
 * where the reader made that input. `standing` says how the order stood when
 * it was read (a read records nothing, so an offer that has run out can
 * still be `offered` in `state`); it is kept as the server sent it.
 *
 * `carried` is present only on an order the bound party offered to the other
 * side of an exchange while it is still `offered`: `not_yet` (admitted here,
 * not yet written on the other side), `carried` or `not_known` (the host
 * cannot tell). An absent member means that nothing was asked, never that
 * the offer arrived. A value this SDK does not know reads as `not_known`.
 */
export function parseWorkOrder(value: unknown): WorkOrderRead {
  const context = "WorkOrderRead";
  const data = record(value, context);
  for (const key of ["id", "realm_id", "namespace", "created_at", "updated_at", "standing"]) {
    str(data, key, context);
  }
  count(data, "protocol", context);
  count(data, "version", context);
  closed(data.kind, WORK_ORDER_KINDS, "kind", context);
  closed(data.state, WORK_ORDER_STATES, "state", context);
  parseWorkOrderParty(data.offerer, `${context}.offerer`);
  parseWorkOrderParty(data.acceptor, `${context}.acceptor`);
  const subject = record(data.subject, `${context}.subject`);
  for (const [key, entry] of Object.entries(subject)) {
    record(entry, `${context}.subject.${key}`);
  }
  if (present(subject.proposed)) {
    str(subject.proposed as Record<string, unknown>, "title", `${context}.subject.proposed`);
  }
  for (const key of ["parent", "terms", "closure"]) optionalRecord(data, key, context);
  for (const key of ["supersedes", "superseded_by", "counterpart_order", "terminal_at"]) {
    optionalStr(data, key, context);
  }
  if (present(data.decisions)) {
    if (!Array.isArray(data.decisions)) throw invalid(context, "decisions must be a list");
    data.decisions.forEach((entry, index) => {
      const where = `${context}.decisions[${index}]`;
      const decision = record(entry, where);
      if (present(decision.actor)) {
        // A decision keeps the wire shape; the party in it is still held to
        // the closed party kinds.
        parseWorkOrderParty(record(decision.actor, `${where}.actor`).party, `${where}.actor.party`);
      }
    });
  }
  const order = data as unknown as WorkOrderRead;
  if (present(data.carried)) {
    if (typeof data.carried !== "string") throw invalid(context, "carried must be a string");
    // Tolerant: the server said something this SDK cannot tell. That is "not
    // known": never a failure, and never "carried".
    if (!(WORK_ORDER_CARRIED as readonly string[]).includes(data.carried)) {
      return { ...order, carried: "not_known" };
    }
  }
  return order;
}

/**
 * Read a page of `workgraph/orders/list`: each order as
 * {@link parseWorkOrder} reads it, and the cursor of the next page while
 * orders remain.
 */
export function parseWorkOrdersResult(value: unknown): WorkOrdersResult {
  const context = "WorkOrdersResult";
  const data = record(value, context);
  if (!Array.isArray(data.orders)) throw invalid(context, "orders must be a list");
  optionalStr(data, "next_cursor", context);
  const result: WorkOrdersResult = {
    orders: data.orders.map((order) => parseWorkOrder(order)),
  };
  if (typeof data.next_cursor === "string") result.next_cursor = data.next_cursor;
  return result;
}

/**
 * Read the kind of an order ledger entry.
 *
 * The vocabulary is tolerant: a kind this SDK knows is returned as it is,
 * and one it does not know as `{ unknown: <the kind> }`, never as a failure,
 * so a reader shows the entries it knows and passes over the rest. A kind
 * that is not text is malformed and throws.
 */
export function parseWorkOrderEventKind(
  value: unknown,
): WorkOrderEventKind | WorkOrderEventKindUnknown {
  if (typeof value !== "string") throw invalid("WorkOrderEventKind", "expected a string");
  return (WORK_ORDER_EVENT_KINDS as readonly string[]).includes(value)
    ? (value as WorkOrderEventKind)
    : { unknown: value };
}

/**
 * Read a work order refusal from its wire form.
 *
 * Its `code` is closed: a code this SDK does not know throws `MeerkatError`
 * (`INVALID_RESPONSE`) and is never read as another. The fields beside the
 * code keep the wire shape, except the two that are closed elsewhere too: a
 * `holder` is read as a party and an order `state` is held to the order
 * states.
 */
export function parseWorkOrderRefusal(value: unknown): WireWorkOrderRefusal {
  const context = "WireWorkOrderRefusal";
  const data = record(value, context);
  closed(data.code, WORK_ORDER_REFUSAL_CODES, "refusal code", context);
  if (data.code === "not_holder" || data.code === "order_state_mismatch") {
    if (present(data.holder)) {
      parseWorkOrderParty(data.holder, `${context}.holder`);
    } else if (data.code === "not_holder") {
      throw invalid(context, "holder is required");
    }
  }
  if (data.code === "order_state_mismatch") {
    closed(data.state, WORK_ORDER_STATES, "state", context);
  }
  return data as unknown as WireWorkOrderRefusal;
}

/**
 * The typed refusal of a refused work order call.
 *
 * A refused `workgraph/orders/*` call carries it in
 * `error.data.work_order_refusal`, which the SDK keeps as `details`: for
 * example `{ code: "actor_required" }` (the server's WorkGraph service is
 * bound to no party) or `{ code: "order_not_found", order_id }`. Branch on
 * its `code`, never on the error text. `undefined` for an error that carries
 * no work order refusal.
 *
 * The code set is closed: a refusal whose code this SDK does not know throws
 * `MeerkatError` (`INVALID_RESPONSE`); it is never returned as `undefined`
 * and never read as another code.
 */
export function workOrderRefusal(error: unknown): WireWorkOrderRefusal | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const details = (error as { details?: unknown }).details;
  if (typeof details !== "object" || details === null) return undefined;
  if (!Object.prototype.hasOwnProperty.call(details, "work_order_refusal")) return undefined;
  return parseWorkOrderRefusal((details as { work_order_refusal: unknown }).work_order_refusal);
}
