/**
 * Typed event hierarchy for Meta SDK streaming.
 *
 * Events form a discriminated union on the `type` field (snake_case to match
 * the wire protocol). All other fields use idiomatic camelCase.
 *
 * @example
 * ```ts
 * for await (const event of handle.subscribeAgent("agent-1")) {
 *   switch (event.event.type) {
 *     case "text_delta":
 *       process.stdout.write(event.event.delta);
 *       break;
 *     case "run_completed":
 *       console.log(`Done: ${event.event.result}`);
 *       break;
 *   }
 * }
 * ```
 */

import type { SseEvent } from "./sse.js";

/**
 * Who answered one model call, and how much input it was presented.
 * `provider` and `model` name the request the call's counters belong to.
 * `provider`, `convention` and `aggregation` are open strings: a value this
 * SDK does not know is kept as it was sent.
 */
export interface ProviderTokenAccounting {
  readonly provider: string;
  readonly model: string;
  /** The whole input presented to the model for this call, on every provider. */
  readonly presentedTokens: number;
  readonly convention: string;
  readonly aggregation: string;
}

/**
 * One model call's token counters, as `turn_completed` supplies them.
 *
 * `inputTokens` is the provider's own counter: for a provider that reports
 * cached input separately it is the uncached part only, so add
 * `accounting.presentedTokens`, not `inputTokens`, when adding calls up. An
 * optional counter that is absent was not reported, which is not zero. The
 * SDK computes nothing.
 */
export interface TurnUsage {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cacheCreationTokens?: number;
  readonly cacheReadTokens?: number;
  readonly reasoningTokens?: number;
  /** Absent only on an event written before per-call accounting existed. */
  readonly accounting?: ProviderTokenAccounting;
}

/**
 * A session's token total to date, as `run_completed` supplies it.
 *
 * The session's total, not one run's share: on a session's first run the two
 * are equal, later the total also holds the session's earlier runs. Take the
 * latest value and never add two. `inputTokens` is the sum of each recorded
 * call's presented input. An optional counter that is absent was reported by
 * no call so far. A total names no provider and no model, so it has no
 * `accounting`. The SDK computes nothing.
 */
export interface CumulativeUsage {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cacheCreationTokens?: number;
  readonly cacheReadTokens?: number;
  readonly reasoningTokens?: number;
}

// ---------------------------------------------------------------------------
// Session lifecycle events
// ---------------------------------------------------------------------------

export interface RunStartedEvent {
  readonly type: "run_started";
  readonly sessionId: string;
  readonly prompt: string;
}

export interface RunCompletedEvent {
  readonly type: "run_completed";
  readonly sessionId: string;
  readonly result: string;
  /**
   * Typed value produced by schema extraction when the run was
   * launched with a response schema. Absent (`undefined`) when the
   * run had no schema, or extraction failed (in which case `result`
   * is still the raw text).
   */
  readonly structuredOutput?: unknown;
  /**
   * The session's total to date, not this run's share: see
   * {@link CumulativeUsage}. A run's own share is what its `turn_completed`
   * events report. Absent when the payload carried none, or one that did not
   * fit.
   */
  readonly usage?: CumulativeUsage;
}

/**
 * meerkat's typed failure fact on `run_failed` (`error_report` on the wire):
 * `class`, an optional typed `reason` whose `reason_type` is the stable
 * discriminator (`llm_auth_error`, `llm_rate_limited`, ...), and `message`.
 * `reasonType` mirrors `reason.reason_type` when present.
 */
export interface AgentErrorReport {
  readonly class: string;
  readonly message: string;
  readonly reason?: Record<string, unknown>;
  readonly reasonType?: string;
}

export interface RunFailedEvent {
  readonly type: "run_failed";
  readonly sessionId: string;
  /**
   * Operator-readable failure text. meerkat >= 0.7 carries no flat `error`
   * on the wire; this is derived from `error_report.message` when absent.
   */
  readonly error: string;
  /** The typed report, when the wire carried one. */
  readonly errorReport?: AgentErrorReport;
}

// ---------------------------------------------------------------------------
// Turn / LLM events
// ---------------------------------------------------------------------------

export interface TurnStartedEvent {
  readonly type: "turn_started";
  readonly turnNumber: number;
}

export interface TextDeltaEvent {
  readonly type: "text_delta";
  readonly delta: string;
}

export interface TextCompleteEvent {
  readonly type: "text_complete";
  readonly content: string;
}

export interface ToolCallRequestedEvent {
  readonly type: "tool_call_requested";
  readonly id: string;
  readonly name: string;
  readonly args: unknown;
}

/**
 * A tool result was fed back to the LLM. The only event that carries the
 * tool's output: `result` is the text of its content.
 * {@link ToolExecutionCompletedEvent} for the same `id` carries the
 * execution facts. An event from an older server, which carried the output
 * on the completion instead, reads `result` as `""`.
 */
export interface ToolResultReceivedEvent {
  readonly type: "tool_result_received";
  readonly id: string;
  readonly name: string;
  readonly result: string;
  readonly isError: boolean;
}

export interface TurnCompletedEvent {
  readonly type: "turn_completed";
  readonly stopReason: string;
  /**
   * This model call's counters: see {@link TurnUsage}. Absent when the
   * provider reported no usage for the call (or the payload carried one that
   * did not fit): it is not a call of zero tokens.
   */
  readonly usage?: TurnUsage;
}

// ---------------------------------------------------------------------------
// Tool execution events
// ---------------------------------------------------------------------------

export interface ToolExecutionStartedEvent {
  readonly type: "tool_execution_started";
  readonly id: string;
  readonly name: string;
}

/**
 * A tool finished executing: whether it failed, and how long it took. It
 * carries no output. The output is on {@link ToolResultReceivedEvent} for
 * the same `id`. An event from an older server that still carries `result`
 * parses, and the field is ignored.
 */
export interface ToolExecutionCompletedEvent {
  readonly type: "tool_execution_completed";
  readonly id: string;
  readonly name: string;
  readonly isError: boolean;
  readonly durationMs: number;
}

// ---------------------------------------------------------------------------
// Catch-all
// ---------------------------------------------------------------------------

export interface UnknownEvent {
  readonly type: string;
  readonly data: Record<string, unknown>;
}

// ---------------------------------------------------------------------------
// Model fallback
// ---------------------------------------------------------------------------

/**
 * Why a model-fallback target can be skipped. A server newer than this SDK
 * may send a reason that is not listed here; it is delivered as its wire
 * string.
 */
export const MODEL_FALLBACK_SKIP_REASONS = [
  "provider_boundary",
  "auth_unavailable",
  "context_fit",
  "context_unknown",
  "output_budget",
  "tool_parity",
  "modality_parity",
  "request_unsupported",
  "admission_unavailable",
  "tool_choice_unsupported",
  "reasoning_effort_unsupported",
] as const;

export type ModelFallbackSkipReason = (typeof MODEL_FALLBACK_SKIP_REASONS)[number];

/** A model that a model-fallback event names, as the wire carries it. */
export interface ModelFallbackModel {
  readonly provider: string;
  readonly model: string;
  readonly [key: string]: unknown;
}

/** The retry schedule of the failed attempt a fallback belongs to. */
export interface ModelFallbackRetry {
  readonly plan: { readonly attempt: number; readonly [key: string]: unknown };
  readonly [key: string]: unknown;
}

/**
 * A fallback target was selected for the retry of a failed request. The run
 * then either goes on with `data.target` (`model_fallback_committed`) or
 * does not use it (`model_fallback_skipped`).
 *
 * The four model-fallback events are typed over the object the stream
 * delivers for them: `data` is the event as the wire carries it, which is
 * what an {@link UnknownEvent} held before these types existed, so code
 * written against `UnknownEvent` reads it unchanged. Use the
 * `isModelFallback*` guards for typed access.
 */
export interface ModelFallbackStagedEvent {
  readonly type: "model_fallback_staged";
  readonly data: {
    readonly retry: ModelFallbackRetry;
    readonly previous: ModelFallbackModel;
    readonly target: ModelFallbackModel;
    readonly [key: string]: unknown;
  };
}

/** A fallback target was not used: `data.target.identity` and why. */
export interface ModelFallbackSkippedEvent {
  readonly type: "model_fallback_skipped";
  readonly data: {
    readonly retry: ModelFallbackRetry;
    readonly target: {
      readonly identity: ModelFallbackModel;
      /**
       * One of {@link MODEL_FALLBACK_SKIP_REASONS}, or the wire string of a
       * reason this SDK version does not list.
       */
      readonly reason: ModelFallbackSkipReason | (string & {});
      /** The context budget fact of a skip that is about the context window. */
      readonly context?: Record<string, unknown> | null;
      readonly [key: string]: unknown;
    };
    readonly [key: string]: unknown;
  };
}

/** The run goes on with `data.target` in place of `data.previous`. */
export interface ModelFallbackCommittedEvent {
  readonly type: "model_fallback_committed";
  readonly data: {
    readonly retry: ModelFallbackRetry;
    readonly previous: ModelFallbackModel;
    readonly target: ModelFallbackModel;
    readonly [key: string]: unknown;
  };
}

/** A request failed on a fallback target the session had moved to. */
export interface ModelFallbackTargetFailedEvent {
  readonly type: "model_fallback_target_failed";
  readonly data: {
    readonly previous: ModelFallbackModel;
    readonly target: ModelFallbackModel;
    /** The failure's report, as the wire carries it. */
    readonly error: {
      readonly class: string;
      readonly message: string;
      readonly [key: string]: unknown;
    };
    readonly [key: string]: unknown;
  };
}

/** Any of the four model-fallback events. */
export type ModelFallbackEvent =
  | ModelFallbackStagedEvent
  | ModelFallbackSkippedEvent
  | ModelFallbackCommittedEvent
  | ModelFallbackTargetFailedEvent;

// ---------------------------------------------------------------------------
// Union type
// ---------------------------------------------------------------------------

export type AgentEvent =
  | RunStartedEvent
  | RunCompletedEvent
  | RunFailedEvent
  | TurnStartedEvent
  | TextDeltaEvent
  | TextCompleteEvent
  | ToolCallRequestedEvent
  | ToolResultReceivedEvent
  | TurnCompletedEvent
  | ToolExecutionStartedEvent
  | ToolExecutionCompletedEvent
  | ModelFallbackEvent
  | UnknownEvent;

// ---------------------------------------------------------------------------
// Event parser
// ---------------------------------------------------------------------------

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * A token counter as it was sent. The runtime's counters are unsigned 64-bit
 * integers; above `Number.MAX_SAFE_INTEGER` the number `JSON.parse` returns
 * is no longer the number that was sent, so such a counter does not fit.
 */
function tokenCount(value: unknown, path: string): number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw new Error(`${path} must be a non-negative integer`);
  }
  if (!Number.isSafeInteger(value)) {
    throw new Error(`${path} is past the integers a JavaScript number holds exactly`);
  }
  return value;
}

function accountingString(raw: Record<string, unknown>, name: string): string {
  const value = raw[name];
  if (typeof value !== "string") {
    throw new Error(`usage.accounting.${name} must be a string`);
  }
  return value;
}

/**
 * The five counters a supplied usage object holds. Members it does not name
 * are not read, whatever they hold.
 */
function parseCounters(raw: Record<string, unknown>): CumulativeUsage {
  const optionalCount = (name: string): number | undefined => {
    const value = raw[name];
    return value === undefined || value === null
      ? undefined : tokenCount(value, `usage.${name}`);
  };
  const cacheCreationTokens = optionalCount("cache_creation_tokens");
  const cacheReadTokens = optionalCount("cache_read_tokens");
  const reasoningTokens = optionalCount("reasoning_tokens");
  return {
    inputTokens: tokenCount(raw.input_tokens, "usage.input_tokens"),
    outputTokens: tokenCount(raw.output_tokens, "usage.output_tokens"),
    ...(cacheCreationTokens === undefined ? {} : { cacheCreationTokens }),
    ...(cacheReadTokens === undefined ? {} : { cacheReadTokens }),
    ...(reasoningTokens === undefined ? {} : { reasoningTokens }),
  };
}

function parseAccounting(raw: unknown): ProviderTokenAccounting | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isPlainRecord(raw)) throw new Error("usage.accounting must be an object");
  return {
    provider: accountingString(raw, "provider"),
    model: accountingString(raw, "model"),
    presentedTokens: tokenCount(raw.presented_tokens, "usage.accounting.presented_tokens"),
    convention: accountingString(raw, "convention"),
    aggregation: accountingString(raw, "aggregation"),
  };
}

/** One model call's counters, as `turn_completed` supplies them. */
function parseTurnUsage(raw: unknown): TurnUsage | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isPlainRecord(raw)) throw new Error("usage must be an object");
  const counters = parseCounters(raw);
  const accounting = parseAccounting(raw.accounting);
  return accounting === undefined ? counters : { ...counters, accounting };
}

/**
 * The session's total, as `run_completed` supplies it. A total has no
 * accounting: a member of that name is not read.
 */
function parseCumulativeUsage(raw: unknown): CumulativeUsage | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isPlainRecord(raw)) throw new Error("usage must be an object");
  return parseCounters(raw);
}

/**
 * The typed usage a terminal event supplied, read with `read`: `undefined`
 * when none was supplied, and also, with one `console.warn`, when the
 * supplied value does not fit. The event itself is never lost to its usage,
 * and no counter is made from such a value.
 */
function suppliedUsage<T>(
  read: (raw: unknown) => T | undefined, raw: unknown, eventType: string,
): T | undefined {
  try {
    return read(raw);
  } catch (error) {
    console.warn(
      `[meta] ${eventType} carried a usage that does not fit ` +
        `(${error instanceof Error ? error.message : String(error)}); ` +
        "the event is delivered without usage",
    );
    return undefined;
  }
}

function parseAgentErrorReport(raw: unknown): AgentErrorReport | undefined {
  if (!isPlainRecord(raw)) return undefined;
  const reason = isPlainRecord(raw.reason) ? raw.reason : undefined;
  const reasonType = typeof reason?.reason_type === "string" ? reason.reason_type : undefined;
  return {
    class: String(raw.class ?? ""),
    message: String(raw.message ?? ""),
    ...(reason ? { reason } : {}),
    ...(reasonType ? { reasonType } : {}),
  };
}

type EventFactory = (raw: Record<string, unknown>) => AgentEvent;

const EVENT_MAP: Record<string, EventFactory> = {
  run_started: (raw) => ({
    type: "run_started",
    sessionId: String(raw.session_id ?? ""),
    prompt: String(raw.prompt ?? ""),
  }),
  run_completed: (raw) => {
    const usage = suppliedUsage(parseCumulativeUsage, raw.usage, "run_completed");
    // `structured_output` is `skip_serializing_if = "Option::is_none"`
    // upstream, so the field is absent (not `null`) when there's no
    // schema-extracted value. Mirror that on the TS side: undefined
    // when missing, pass-through value otherwise.
    const evt: RunCompletedEvent = {
      type: "run_completed",
      sessionId: String(raw.session_id ?? ""),
      result: String(raw.result ?? ""),
      ...(usage === undefined ? {} : { usage }),
    };
    if (raw.structured_output !== undefined) {
      return { ...evt, structuredOutput: raw.structured_output };
    }
    return evt;
  },
  run_failed: (raw) => {
    const errorReport = parseAgentErrorReport(raw.error_report);
    const evt: RunFailedEvent = {
      type: "run_failed",
      sessionId: String(raw.session_id ?? ""),
      error: String(raw.error ?? errorReport?.message ?? ""),
    };
    return errorReport ? { ...evt, errorReport } : evt;
  },
  turn_started: (raw) => ({
    type: "turn_started",
    turnNumber: Number(raw.turn_number ?? 0),
  }),
  text_delta: (raw) => ({
    type: "text_delta",
    delta: String(raw.delta ?? ""),
  }),
  text_complete: (raw) => ({
    type: "text_complete",
    content: String(raw.content ?? ""),
  }),
  tool_call_requested: (raw) => ({
    type: "tool_call_requested",
    id: String(raw.id ?? ""),
    name: String(raw.name ?? ""),
    args: raw.args ?? null,
  }),
  tool_result_received: (raw) => ({
    type: "tool_result_received",
    id: String(raw.id ?? ""),
    name: String(raw.name ?? ""),
    result: String(raw.result ?? ""),
    isError: Boolean(raw.is_error),
  }),
  turn_completed: (raw) => {
    const usage = suppliedUsage(parseTurnUsage, raw.usage, "turn_completed");
    return {
      type: "turn_completed",
      stopReason: String(raw.stop_reason ?? ""),
      ...(usage === undefined ? {} : { usage }),
    };
  },
  tool_execution_started: (raw) => ({
    type: "tool_execution_started",
    id: String(raw.id ?? ""),
    name: String(raw.name ?? ""),
  }),
  tool_execution_completed: (raw) => ({
    type: "tool_execution_completed",
    id: String(raw.id ?? ""),
    name: String(raw.name ?? ""),
    isError: Boolean(raw.is_error),
    durationMs: Number(raw.duration_ms ?? 0),
  }),
};

/**
 * Parse a raw event dict into a typed {@link AgentEvent}.
 *
 * Unknown event types are returned as {@link UnknownEvent} for
 * forward-compatibility with newer server versions.
 * A terminal event whose supplied usage does not fit comes back without
 * `usage`, with one `console.warn`; missing or null usage stays absent.
 */
export function parseAgentEvent(raw: Record<string, unknown>): AgentEvent {
  const eventType = String(raw.type ?? "");
  const factory = EVENT_MAP[eventType];
  if (factory) {
    return factory(raw);
  }
  return { type: eventType, data: raw };
}

// ---------------------------------------------------------------------------
// Mob-level event (wraps agent event with source attribution)
// ---------------------------------------------------------------------------

/**
 * A mob-level attributed event from the runtime.
 *
 * Wraps an {@link AgentEvent} with the `memberId` of the agent that produced it.
 */
export interface MobEventEnvelope {
  readonly memberId: string;
  readonly event: AgentEvent;
  readonly timestampMs: number;
}

export function parseMobEventFromSse(sse: SseEvent): MobEventEnvelope {
  let raw: Record<string, unknown>;
  try {
    raw = JSON.parse(sse.data) as Record<string, unknown>;
  } catch {
    raw = {};
  }
  const memberId = String(raw.member_id ?? raw.source ?? "");
  const payload = (
    typeof raw.payload === "object" && raw.payload !== null
      ? raw.payload
      : raw
  ) as Record<string, unknown>;
  return {
    memberId,
    event: parseAgentEvent(payload),
    timestampMs: Number(raw.timestamp_ms ?? 0),
  };
}

// ---------------------------------------------------------------------------
// Agent-level event (typed wrapper for per-agent SSE stream)
// ---------------------------------------------------------------------------

/**
 * A per-agent event from the runtime.
 *
 * The `event` field contains the typed {@link AgentEvent} subtype.
 */
export interface AgentEventEnvelope {
  readonly eventType: string;
  readonly event: AgentEvent;
}

export function parseAgentEventFromSse(sse: SseEvent): AgentEventEnvelope {
  let raw: Record<string, unknown>;
  try {
    raw = JSON.parse(sse.data) as Record<string, unknown>;
  } catch {
    raw = {};
  }
  return {
    eventType: sse.event,
    event: parseAgentEvent(raw),
  };
}

// ---------------------------------------------------------------------------
// Type guards
// ---------------------------------------------------------------------------

export function isTextDelta(event: AgentEvent): event is TextDeltaEvent {
  return event.type === "text_delta";
}

function isWireRecord(raw: unknown): raw is Record<string, unknown> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw);
}

/** A wire model identity: an object that names a provider and a model. */
function isWireModelIdentity(raw: unknown): raw is ModelFallbackModel {
  return isWireRecord(raw) && typeof raw.provider === "string" && typeof raw.model === "string";
}

/** A wire retry schedule: an object whose plan names the failed attempt. */
function isWireRetrySchedule(raw: unknown): raw is ModelFallbackRetry {
  return isWireRecord(raw) && isWireRecord(raw.plan) && typeof raw.plan.attempt === "number";
}

/** The wire event `event` carries when its type is `type`, else nothing. */
function modelFallbackData(event: AgentEvent, type: string): Record<string, unknown> | undefined {
  if (event.type !== type) return undefined;
  const data = (event as UnknownEvent).data;
  return isWireRecord(data) ? data : undefined;
}

/**
 * `event` is a `model_fallback_staged` event that names both models. An
 * event of that type with another shape stays an {@link UnknownEvent}.
 */
export function isModelFallbackStaged(event: AgentEvent): event is ModelFallbackStagedEvent {
  const data = modelFallbackData(event, "model_fallback_staged");
  return (
    data !== undefined &&
    isWireRetrySchedule(data.retry) &&
    isWireModelIdentity(data.previous) &&
    isWireModelIdentity(data.target)
  );
}

/**
 * `event` is a `model_fallback_skipped` event that names the model and the
 * reason. An event of that type with another shape stays an
 * {@link UnknownEvent}.
 */
export function isModelFallbackSkipped(event: AgentEvent): event is ModelFallbackSkippedEvent {
  const data = modelFallbackData(event, "model_fallback_skipped");
  return (
    data !== undefined &&
    isWireRetrySchedule(data.retry) &&
    isWireRecord(data.target) &&
    isWireModelIdentity(data.target.identity) &&
    typeof data.target.reason === "string"
  );
}

/**
 * `event` is a `model_fallback_committed` event that names both models. An
 * event of that type with another shape stays an {@link UnknownEvent}.
 */
export function isModelFallbackCommitted(
  event: AgentEvent,
): event is ModelFallbackCommittedEvent {
  const data = modelFallbackData(event, "model_fallback_committed");
  return (
    data !== undefined &&
    isWireRetrySchedule(data.retry) &&
    isWireModelIdentity(data.previous) &&
    isWireModelIdentity(data.target)
  );
}

/**
 * `event` is a `model_fallback_target_failed` event that names both models
 * and carries the failure's report. An event of that type with another
 * shape stays an {@link UnknownEvent}.
 */
export function isModelFallbackTargetFailed(
  event: AgentEvent,
): event is ModelFallbackTargetFailedEvent {
  const data = modelFallbackData(event, "model_fallback_target_failed");
  return (
    data !== undefined &&
    isWireModelIdentity(data.previous) &&
    isWireModelIdentity(data.target) &&
    isWireRecord(data.error) &&
    typeof data.error.class === "string" &&
    typeof data.error.message === "string"
  );
}

/** `event` is one of the four model-fallback events, in the shape this SDK types. */
export function isModelFallbackEvent(event: AgentEvent): event is ModelFallbackEvent {
  return (
    isModelFallbackStaged(event) ||
    isModelFallbackSkipped(event) ||
    isModelFallbackCommitted(event) ||
    isModelFallbackTargetFailed(event)
  );
}

export function isTextComplete(event: AgentEvent): event is TextCompleteEvent {
  return event.type === "text_complete";
}

export function isRunCompleted(
  event: AgentEvent,
): event is RunCompletedEvent {
  return event.type === "run_completed";
}

export function isRunFailed(event: AgentEvent): event is RunFailedEvent {
  return event.type === "run_failed";
}

export function isTurnCompleted(
  event: AgentEvent,
): event is TurnCompletedEvent {
  return event.type === "turn_completed";
}

export function isToolCallRequested(
  event: AgentEvent,
): event is ToolCallRequestedEvent {
  return event.type === "tool_call_requested";
}

// ---------------------------------------------------------------------------
// EventStream (typed async iterator wrapping SSE → domain events)
// ---------------------------------------------------------------------------

/**
 * Typed async iterator wrapping raw SSE events into domain events.
 */
export class EventStream<T> implements AsyncIterable<T> {
  constructor(
    private readonly _source: AsyncIterable<SseEvent>,
    private readonly _parse: (sse: SseEvent) => T,
  ) {}

  async *[Symbol.asyncIterator](): AsyncGenerator<T, void, undefined> {
    for await (const sse of this._source) {
      yield this._parse(sse);
    }
  }
}
