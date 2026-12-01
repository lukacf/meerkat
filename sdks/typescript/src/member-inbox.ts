/**
 * What a mob member was sent: the answer of `mob/member_inbox`.
 *
 * Read it with `Mob.memberInbox()`. The answer lists, without the content of
 * any message, the items the member's comms queue holds (`queued`), its
 * inputs that wait for a run (`waiting`) and the ones a run has taken
 * (`running`), the hand-offs the queue keeps (`delivered`), the most
 * recently ended inputs (`ended`) and counts per sender (`senders`).
 *
 * Each of the five parts, and each of a sender's four counts (`queued`,
 * `waiting`, `running`, `delivered_kept`), is in one of three states, and
 * this module keeps them apart: `observed` with its value, `not_observed`
 * with the cause it could not be read, or `hidden` from this caller. A part
 * that is not observed is never an empty list and never a zero:
 * `memberInboxPartValue` answers `undefined` for both other states. A
 * sender's count is such a part, never a bare number. `senders` itself is
 * left out when nothing a sender is counted in was read (a member that is
 * not built, for one): that is not the empty list, which says senders were
 * looked for and none was seen.
 *
 * This read follows the mob's member audience; `mob/members` and
 * `mob/member_status` do not. A member those two list can therefore be
 * refused here as not found.
 */

import { MeerkatError } from "./generated/errors.js";
import type {
  MobMemberInboxResult,
  WireMemberInboxCountPart,
  WireMemberInboxDeliveredOutcome,
  WireMemberInboxDeliveredPart,
  WireMemberInboxDeliveredRow,
  WireMemberInboxInputRow,
  WireMemberInboxInputsPart,
  WireMemberInboxQueuedPart,
  WireMemberInboxQueuedRow,
  WireMemberInboxSender,
  WireMemberInboxSenderCounts,
  WireMemberInboxUnreadCause,
} from "./generated/types.js";

/** The three states of a part. A part in any other state is refused. */
export const MEMBER_INBOX_PART_STATES = ["observed", "not_observed", "hidden"] as const;

/** A state of a part. */
export type MemberInboxPartState = (typeof MEMBER_INBOX_PART_STATES)[number];

/** The five parts of the answer, each in one of the three states. */
export const MEMBER_INBOX_PARTS = ["queued", "waiting", "running", "delivered", "ended"] as const;

/** A part in one of its three states, whatever it carries when observed. */
export type MemberInboxPart<T> =
  | { readonly state: "observed"; readonly value: T }
  | { readonly state: "not_observed"; readonly cause: WireMemberInboxUnreadCause }
  | { readonly state: "hidden" };

/**
 * Whether nothing is left out of the answer because of who asked. True only
 * for the word `complete`: `may_be_incomplete`, and any word this SDK does
 * not know, is not complete. The answer may then leave rows and counts out,
 * and it does not say whether it does.
 */
export function memberInboxIsComplete(result: { readonly completeness: string }): boolean {
  return result.completeness === "complete";
}

/**
 * The value of a part that was read, else `undefined`. A part that is
 * `not_observed` or `hidden` says nothing about its value, so neither is an
 * empty list or a zero; an observed empty list is returned as the empty list
 * it is. A part in a state this SDK does not know throws.
 */
export function memberInboxPartValue<T>(part: MemberInboxPart<T>): T | undefined {
  const state = (part as { state?: unknown } | null | undefined)?.state;
  if (state === "observed") return (part as { value: T }).value;
  if (state === "not_observed" || state === "hidden") return undefined;
  throw new Error(`a member inbox part is in no known state: ${JSON.stringify(state)}`);
}

function refuse(context: string, what: string): MeerkatError {
  return new MeerkatError("INVALID_RESPONSE", `${context}: ${what}`);
}

function object(value: unknown, context: string, what: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw refuse(context, `${what} must be an object`);
  }
  return value as Record<string, unknown>;
}

function string(value: unknown, context: string, what: string): string {
  if (typeof value !== "string") {
    throw refuse(context, `${what} must be a string`);
  }
  return value;
}

function optionalString(value: unknown, context: string, what: string): string | undefined {
  if (value === undefined || value === null) return undefined;
  return string(value, context, what);
}

function count(value: unknown, context: string, what: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw refuse(context, `${what} must be a non-negative integer`);
  }
  return value;
}

/** Leave out the members that are `undefined`. */
function present<T extends object>(row: T): T {
  const members = row as Record<string, unknown>;
  for (const key of Object.keys(members)) {
    if (members[key] === undefined) delete members[key];
  }
  return row;
}

/** Who sent a row. A kind this SDK does not know is kept as it was sent. */
function sender(value: unknown, context: string, what: string): WireMemberInboxSender {
  const from = object(value, context, what);
  const kind = string(from.kind, context, `${what}.kind`);
  switch (kind) {
    case "member":
      return {
        kind,
        agent_identity: string(from.agent_identity, context, `${what}.agent_identity`),
      };
    case "peer":
      return present({
        kind,
        peer_id: string(from.peer_id, context, `${what}.peer_id`),
        display_name: optionalString(from.display_name, context, `${what}.display_name`),
      });
    case "no_peer":
    case "not_known":
      return { kind };
    default:
      return { ...from } as unknown as WireMemberInboxSender;
  }
}

function queuedRow(value: unknown, context: string): WireMemberInboxQueuedRow {
  const row = object(value, context, "a queued row");
  return present({
    from: sender(row.from, context, "a queued row's from"),
    kind: string(row.kind, context, "a queued row's kind") as WireMemberInboxQueuedRow["kind"],
    interaction_id: optionalString(row.interaction_id, context, "a queued row's interaction_id"),
    queued_at: optionalString(row.queued_at, context, "a queued row's queued_at"),
  });
}

function inputRow(value: unknown, context: string): WireMemberInboxInputRow {
  const row = object(value, context, "an input row");
  let outcome: Record<string, unknown> | undefined;
  if (row.outcome !== undefined && row.outcome !== null) {
    const sent = object(row.outcome, context, "an input row's outcome");
    string(sent.outcome_type, context, "an input row's outcome_type");
    // The runtime's own form: the outcome's name and what stands beside
    // it, kept whole.
    outcome = { ...sent };
  }
  return present({
    input_id: string(row.input_id, context, "an input row's input_id"),
    from: sender(row.from, context, "an input row's from"),
    phase: string(row.phase, context, "an input row's phase"),
    admitted_at: string(row.admitted_at, context, "an input row's admitted_at"),
    updated_at: string(row.updated_at, context, "an input row's updated_at"),
    admission_sequence:
      row.admission_sequence === undefined || row.admission_sequence === null
        ? undefined
        : count(row.admission_sequence, context, "an input row's admission_sequence"),
    outcome,
  }) as WireMemberInboxInputRow;
}

function deliveredOutcome(value: unknown, context: string): WireMemberInboxDeliveredOutcome {
  const outcome = object(value, context, "a delivered row's outcome");
  const by = string(outcome.by, context, "a delivered row's outcome.by");
  switch (by) {
    case "runtime":
      return { by, answer: string(outcome.answer, context, "a delivered row's outcome.answer") };
    case "control":
    case "not_known":
      return { by };
    default:
      return { ...outcome } as unknown as WireMemberInboxDeliveredOutcome;
  }
}

function deliveredRow(value: unknown, context: string): WireMemberInboxDeliveredRow {
  const row = object(value, context, "a delivered row");
  return present({
    from: sender(row.from, context, "a delivered row's from"),
    kind: string(row.kind, context, "a delivered row's kind") as WireMemberInboxDeliveredRow["kind"],
    interaction_id: optionalString(row.interaction_id, context, "a delivered row's interaction_id"),
    queued_at: optionalString(row.queued_at, context, "a delivered row's queued_at"),
    delivered_at: optionalString(row.delivered_at, context, "a delivered row's delivered_at"),
    outcome: deliveredOutcome(row.outcome, context),
    input_id: optionalString(row.input_id, context, "a delivered row's input_id"),
  });
}

/**
 * One part in exactly one of its three states. A part that names no state,
 * or a state this SDK does not know, is refused: it is never read as
 * observed and never as an empty value.
 */
function part<T>(
  value: unknown,
  context: string,
  name: string,
  readValue: (value: unknown) => T,
): MemberInboxPart<T> {
  const sent = object(value, context, name);
  switch (sent.state) {
    case "observed":
      if (!("value" in sent)) {
        throw refuse(context, `an observed ${name} must carry its value`);
      }
      return { state: "observed", value: readValue(sent.value) };
    case "not_observed":
      return { state: "not_observed", cause: string(sent.cause, context, `${name}.cause`) };
    case "hidden":
      return { state: "hidden" };
    default:
      throw refuse(
        context,
        `${name} is in no state this SDK knows: ${JSON.stringify(sent.state)}`,
      );
  }
}

function rows<T>(
  context: string,
  name: string,
  readRow: (row: unknown, context: string) => T,
): (value: unknown) => T[] {
  return (value) => {
    if (!Array.isArray(value)) {
      throw refuse(context, `an observed ${name} must be a list`);
    }
    return value.map((row) => readRow(row, context));
  };
}

/**
 * A sender's count for one part: a part holding a non-negative integer. A
 * bare number is refused: it could be a zero said of a part that was not
 * read.
 */
function countPart(value: unknown, context: string, name: string): WireMemberInboxCountPart {
  return part(value, context, name, (n) => count(n, context, name)) as WireMemberInboxCountPart;
}

function senderCounts(value: unknown, context: string): WireMemberInboxSenderCounts {
  const counts = object(value, context, "a sender's counts");
  return {
    from: sender(counts.from, context, "a sender's from"),
    queued: countPart(counts.queued, context, "a sender's queued"),
    waiting: countPart(counts.waiting, context, "a sender's waiting"),
    running: countPart(counts.running, context, "a sender's running"),
    delivered_kept: countPart(counts.delivered_kept, context, "a sender's delivered_kept"),
  };
}

/**
 * Parse a `mob/member_inbox` answer.
 *
 * Every part, and every count of a sender, must be in one of its three
 * states, with its value when it is observed and its cause when it is not:
 * an answer that says otherwise throws `INVALID_RESPONSE`, so a part this
 * SDK cannot read is never returned as observed, empty or zero. An answer
 * without a sender list (nothing a sender is counted in was read) is
 * returned without one; it is never made an empty list.
 *
 * The words that may grow
 * (`completeness`, a cause, a row's `kind` and `phase`, an input's outcome,
 * a sender's or a hand-off's kind) are kept as they were sent. Members this
 * SDK does not know are left out.
 */
export function parseMemberInbox(result: unknown, context: string): MobMemberInboxResult {
  const answer = object(result, context, "the answer");
  const senders = answer.senders;
  if (senders !== undefined && senders !== null && !Array.isArray(senders)) {
    throw refuse(context, "senders must be a list when the answer has one");
  }
  return present({
    mob_id: string(answer.mob_id, context, "mob_id"),
    agent_identity: string(answer.agent_identity, context, "agent_identity"),
    completeness: string(answer.completeness, context, "completeness"),
    queued: part(
      answer.queued,
      context,
      "queued",
      rows(context, "queued", queuedRow),
    ) as WireMemberInboxQueuedPart,
    waiting: part(
      answer.waiting,
      context,
      "waiting",
      rows(context, "waiting", inputRow),
    ) as WireMemberInboxInputsPart,
    running: part(
      answer.running,
      context,
      "running",
      rows(context, "running", inputRow),
    ) as WireMemberInboxInputsPart,
    delivered: part(
      answer.delivered,
      context,
      "delivered",
      rows(context, "delivered", deliveredRow),
    ) as WireMemberInboxDeliveredPart,
    ended: part(
      answer.ended,
      context,
      "ended",
      rows(context, "ended", inputRow),
    ) as WireMemberInboxInputsPart,
    // No sender list in the answer: none in the result, never an empty one.
    senders: Array.isArray(senders)
      ? senders.map((counts) => senderCounts(counts, context))
      : undefined,
  });
}
