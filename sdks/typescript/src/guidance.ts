/**
 * Product guidance: where a session stands with each guidance the product
 * gives it (for one, how to use work orders, given to a session whose tools
 * include the work order tools; the WorkGraph reference says which sessions
 * are not given it).
 *
 * The status result keeps the wire shape (snake_case fields) and is checked
 * on read. The vocabularies may grow: a status, a road or a reason this SDK
 * does not know reads as `{ unknown: <the value> }`, so a newer server never
 * fails the read. Such a value is never read as another one: a caller that
 * counts sessions the text reached counts `"given"` only.
 */

import { MeerkatError } from "./generated/errors.js";
import type {
  WireGuidanceReason,
  WireGuidanceRoad,
  WireGuidanceStatus,
} from "./generated/types.js";

/** A status, road or reason this SDK does not know, as the server sent it. */
export interface GuidanceUnknown {
  unknown: string;
}

/**
 * `given`: the session was given the text at the recorded version.
 * `deferred`: the text is due and the session's next fresh run gives it.
 * `unavailable`: the text is due and cannot be given to this session.
 * `not_applicable`: the session's latest build composed no tool the guidance
 * is for, and the session was never given it.
 */
export type GuidanceStatus = WireGuidanceStatus | GuidanceUnknown;
/**
 * How a session was given the text: `birth` (its first prompt holds it) or
 * `run_start` (a fresh run carried it as one skill-context block).
 */
export type GuidanceRoad = WireGuidanceRoad | GuidanceUnknown;
/**
 * Why the text has not been given (`awaiting_first_run`: the session was
 * created without the text in its first prompt and its first fresh run gives
 * it; `awaiting_run_start`, `folded`: a session that existed before, whose
 * next fresh run gives it) or cannot be given (`governed_host`,
 * `skills_unavailable`, `unresolved`).
 */
export type GuidanceReason = WireGuidanceReason | GuidanceUnknown;

/**
 * One guidance of a session: the version and digest its status speaks of,
 * and the status. `road` is present for `given`; `reason` for `deferred` and
 * `unavailable`.
 */
export interface SessionGuidance {
  guidance: string;
  version: number;
  content_sha256: string;
  status: GuidanceStatus;
  road?: GuidanceRoad;
  reason?: GuidanceReason;
}

/**
 * The result of `session/guidance_status`: the session's committed guidance
 * state, one record per guidance a build of the session observed, sorted by
 * guidance name. Empty for a session no build matched a guidance to.
 */
export interface SessionGuidanceStatus {
  session_id: string;
  guidance: SessionGuidance[];
}

/**
 * The vocabularies, keyed so the compiler holds each list to the generated
 * union: a value the server adds fails the build until it is named here.
 */
const STATUSES = {
  given: true,
  deferred: true,
  unavailable: true,
  not_applicable: true,
} as const satisfies Record<WireGuidanceStatus, true>;

const ROADS = {
  birth: true,
  run_start: true,
} as const satisfies Record<WireGuidanceRoad, true>;

const REASONS = {
  awaiting_run_start: true,
  folded: true,
  governed_host: true,
  skills_unavailable: true,
  unresolved: true,
  awaiting_first_run: true,
} as const satisfies Record<WireGuidanceReason, true>;

function invalid(context: string, message: string): MeerkatError {
  return new MeerkatError("INVALID_RESPONSE", `${context}: ${message}`);
}

function record(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw invalid(context, "expected an object");
  }
  return value as Record<string, unknown>;
}

function str(data: Record<string, unknown>, key: string, context: string): string {
  const value = data[key];
  if (typeof value !== "string") throw invalid(context, `${key} must be a string`);
  return value;
}

function count(data: Record<string, unknown>, key: string, context: string): number {
  const value = data[key];
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw invalid(context, `${key} must be a non-negative integer`);
  }
  return value;
}

function tolerant<T extends string>(
  value: unknown,
  known: Record<T, true>,
  field: string,
  context: string,
): T | GuidanceUnknown {
  if (typeof value !== "string") throw invalid(context, `${field} must be a string`);
  return Object.prototype.hasOwnProperty.call(known, value) ? (value as T) : { unknown: value };
}

/** @internal Check a `session/guidance_status` result. */
export function parseSessionGuidanceStatus(value: unknown, context: string): SessionGuidanceStatus {
  const data = record(value, context);
  const raw = data.guidance;
  if (!Array.isArray(raw)) throw invalid(context, "guidance must be a list");
  const guidance = raw.map((entry, index) => {
    const entryContext = `${context}: guidance[${index}]`;
    const entryData = record(entry, entryContext);
    const parsed: SessionGuidance = {
      guidance: str(entryData, "guidance", entryContext),
      version: count(entryData, "version", entryContext),
      content_sha256: str(entryData, "content_sha256", entryContext),
      status: tolerant(entryData.status, STATUSES, "status", entryContext),
    };
    if (entryData.road !== undefined && entryData.road !== null) {
      parsed.road = tolerant(entryData.road, ROADS, "road", entryContext);
    }
    if (entryData.reason !== undefined && entryData.reason !== null) {
      parsed.reason = tolerant(entryData.reason, REASONS, "reason", entryContext);
    }
    return parsed;
  });
  return { session_id: str(data, "session_id", context), guidance };
}
