import {
  MODEL_FALLBACK_SKIP_REASONS,
  isModelFallbackSkipped,
  type AgentEvent,
  type ModelFallbackCommittedEvent,
  type ModelFallbackEvent,
  type ModelFallbackSkipReason,
  type ModelFallbackSkippedEvent,
  type ModelFallbackStagedEvent,
  type ModelFallbackTargetFailedEvent,
  type UnknownEvent,
} from "../src/index.js";
import type { AgentEvent as WireAgentEvent } from "../src/generated/event_types.js";

// The typed members describe the wire events: each generated wire member is
// one of them, so a schema change that moves a field fails this file.
type Wire<T extends string> = Extract<WireAgentEvent, { type: T }>;
const wireSkipped = {} as Wire<"model_fallback_skipped">;
const wireStaged = {} as Wire<"model_fallback_staged">;
const wireCommitted = {} as Wire<"model_fallback_committed">;
const wireTargetFailed = {} as Wire<"model_fallback_target_failed">;
const skipped: ModelFallbackSkippedEvent = wireSkipped;
const staged: ModelFallbackStagedEvent = wireStaged;
const committed: ModelFallbackCommittedEvent = wireCommitted;
const targetFailed: ModelFallbackTargetFailedEvent = wireTargetFailed;

// Every listed reason is a schema reason, and every schema reason is listed.
const listed: ModelFallbackSkipReason = MODEL_FALLBACK_SKIP_REASONS[0];
const everyReasonIsListed: (typeof MODEL_FALLBACK_SKIP_REASONS)[number] =
  "" as ModelFallbackSkipReason;

// Code written against `UnknownEvent` compiles unchanged: a typed member is
// an `UnknownEvent`, and narrowing on the wire `type` still reads the payload
// as `unknown`.
const asUnknown: UnknownEvent[] = [skipped, staged, committed, targetFailed];
function legacyRead(event: AgentEvent): unknown {
  if (event.type === "model_fallback_skipped") {
    const target: unknown = event.target;
    return target;
  }
  return undefined;
}

// The guards give typed access.
function typedRead(event: AgentEvent): string | undefined {
  if (isModelFallbackSkipped(event)) {
    const model: string = event.target.identity.model;
    const reason: string = event.target.reason;
    const attempt: number = event.retry.plan.attempt;
    return `${model} ${reason} ${attempt}`;
  }
  return undefined;
}
function names(event: ModelFallbackEvent): string {
  return event.type === "model_fallback_skipped"
    ? event.target.identity.model
    : event.target.model;
}

// A reason this SDK version does not list is still a string.
const newerReason: ModelFallbackSkippedEvent["target"]["reason"] = "a_newer_skip_reason";
// @ts-expect-error The reason is a string, not a number.
const numericReason: ModelFallbackSkippedEvent["target"]["reason"] = 7;

void [
  listed,
  everyReasonIsListed,
  asUnknown,
  legacyRead,
  typedRead,
  names,
  newerReason,
  numericReason,
];
