/**
 * The no-action record: a run that ended by declaring no action.
 *
 * An agent can end a run by declaring that it takes no action, with a
 * reason. The session keeps one record of it: which run, and the reason.
 * Read it with `Session.noActionRecord()` or `MeerkatClient.noActionRecord()`.
 * The answer is the record with its run's id beside the reason, or `null`.
 */

import { MeerkatError } from "./generated/errors.js";
import type { WireNoActionRecord } from "./types.js";

/**
 * The reasons this SDK knows, in wire order. The set is open: a server may
 * send a word that is not listed here, and the SDK keeps it as received.
 */
export const NO_ACTION_REASONS = [
  "nothing_to_do",
  "already_done",
  "not_addressed_to_me",
  "waiting_on_another",
  "superseded",
] as const;

/** A reason this SDK knows. */
export type KnownNoActionReason = (typeof NO_ACTION_REASONS)[number];

/**
 * Whether `reason` is one of `NO_ACTION_REASONS`. Treat a word that is not
 * among them as a reason this SDK does not know yet, not as an error.
 */
export function isKnownNoActionReason(reason: string): reason is KnownNoActionReason {
  return (NO_ACTION_REASONS as readonly string[]).includes(reason);
}

/**
 * Parse the `record` member of a `session/no_action_record` answer.
 *
 * `null` when the member is absent or null: nothing is on record. A member
 * that is present must be an object with a `run_id` that names a run and a
 * string `reason`; anything else throws `INVALID_RESPONSE`, so an unreadable
 * record is never taken for no record. A reason this SDK does not know is
 * kept as received, and members it does not know beside the two are
 * accepted.
 */
export function parseNoActionRecord(value: unknown, context: string): WireNoActionRecord | null {
  if (value === undefined || value === null) return null;
  if (typeof value !== "object" || Array.isArray(value)) {
    throw new MeerkatError("INVALID_RESPONSE", `${context}: record must be an object`);
  }
  const record = value as Record<string, unknown>;
  if (typeof record.run_id !== "string" || record.run_id === "") {
    throw new MeerkatError("INVALID_RESPONSE", `${context}: record.run_id must name a run`);
  }
  if (typeof record.reason !== "string") {
    throw new MeerkatError("INVALID_RESPONSE", `${context}: record.reason must be a string`);
  }
  return { run_id: record.run_id, reason: record.reason };
}
