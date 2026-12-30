/**
 * One call of a host tool, as its handler sees it: the call's time limit,
 * what the handler is told when the gateway cuts the call, and the call's
 * dedupe key.
 *
 * A host tool is a tool the host application serves to its agents. When an
 * agent calls one, the gateway sends `callback/call_tool` and waits for the
 * handler's answer for at most its host tool call time limit: 120 seconds
 * with the stock gateway, which advertises the value
 * (`MetaRuntime.hostToolCallTimeLimitMs`). Another bound of the same call can
 * end it sooner, for one a shorter `tools.tool_timeouts` entry of the
 * operator, so every call names what it has left
 * ({@link HostToolCall.timeLimitMs}).
 *
 * A tool handler receives the call as its optional third argument:
 *
 * ```ts
 * opts.registerTool("verify", async (args, _requester, call) => {
 *   const budgetMs = (call?.timeLimitMs ?? 120_000) - 5_000;
 *   try {
 *     return await runVerifier(args, { signal: call?.signal, timeoutMs: budgetMs });
 *   } catch (error) {
 *     if (call?.signal.reason instanceof HostToolCallCutError) {
 *       // The gateway stopped waiting: the error's `reason` says whose
 *       // bound ended the call and `limitMs` the bound.
 *     }
 *     throw error;
 *   }
 * });
 * ```
 *
 * When the gateway stops waiting at a time bound, it tells the host. The SDK
 * then aborts the call's signal with a {@link HostToolCallCutError} and
 * writes no answer: the agent has already been told that the call timed out.
 * A promise cannot be cancelled, so a handler that ignores the signal runs
 * on, and its late answer is dropped. A work that must outlast the limit is
 * a detached tool (`DetachedJobExecution`).
 *
 * A call an agent's run makes in a tool round carries its dedupe key
 * ({@link HostToolCall.dedupeKey}). Delivery is at least once: a run that is
 * resumed after a restart sends the calls of a round whose results were not
 * committed again, as new requests under the same key. A tool whose effect
 * must not happen twice deduplicates on the key:
 *
 * ```ts
 * opts.registerTool("charge", async (args, _requester, call) => {
 *   const key = call?.dedupeKey;
 *   if (key !== undefined) {
 *     const receipt = await receipts.find(key); // the host's own record
 *     if (receipt !== undefined) return receipt; // this call, sent again
 *   }
 *   return chargeAndRecord(args, key);
 * });
 * ```
 */

/** The reasons of a cut the stock gateway and this SDK name. */
export const HOST_TOOL_CALL_CUT_REASONS = {
  /** The gateway's own host tool call time limit. */
  hostToolCallTimeLimit: "host_tool_call_time_limit",
  /**
   * The tool timeout the operator configured for the agent
   * (`tools.tool_timeouts.<tool>` or `tools.default_timeout`).
   */
  toolTimeout: "tool_timeout",
  /** The agent's session runs for a caller that stopped waiting. */
  callerWait: "caller_wait",
  /** Another deadline of the call's dispatch. */
  dispatchDeadline: "dispatch_deadline",
  /**
   * This SDK's own wait for the handler ran out: the backstop under a
   * gateway that tells the host of no cut.
   */
  hostCompletionDeadline: "host_completion_deadline",
} as const;

/**
 * Why a host tool call's handler was stopped before it answered: whose time
 * bound ended the call (`reason`, one of {@link HOST_TOOL_CALL_CUT_REASONS};
 * a reason a newer gateway sends is kept as it came) and that bound in
 * milliseconds.
 */
export interface HostToolCallCut {
  readonly reason: string;
  readonly limitMs: number | null;
}

/**
 * The abort reason of a cut call's signal: the {@link HostToolCallCut}, as an
 * error that also names the tool.
 */
export class HostToolCallCutError extends Error implements HostToolCallCut {
  readonly reason: string;
  readonly limitMs: number | null;
  readonly tool: string;

  constructor(tool: string, cut: HostToolCallCut, message?: string) {
    super(
      message ??
        `host tool call ${tool} was cut (${cut.reason}` +
          (cut.limitMs === null ? ")" : `, ${cut.limitMs} ms)`),
    );
    this.name = "HostToolCallCutError";
    this.reason = cut.reason;
    this.limitMs = cut.limitMs;
    this.tool = tool;
  }
}

/**
 * The dedupe key of one host tool call.
 *
 * The gateway sends it with a call that an agent's run made in a tool round:
 * `runId` is the run, `round` the zero-based index of the round in the run,
 * `callId` the call's id as the model gave it, and `callDigest` a digest of
 * the tool's name and the call's arguments (64 lowercase hex characters). A
 * run that is resumed after a restart sends the call again under the same
 * key, so a tool whose effect must not happen twice deduplicates on all four
 * members. On the wire the members are `run_id`, `round`, `call_id` and
 * `call_digest`.
 */
export interface ToolCallDedupeKey {
  readonly runId: string;
  readonly round: number;
  readonly callId: string;
  readonly callDigest: string;
}

/**
 * One call of a host tool, a tool handler's optional third argument.
 *
 * `timeLimitMs` is what the call had left when the gateway sent it, in
 * milliseconds: the handler's answer is waited for that long. It is `null`
 * when the gateway did not say (an older gateway, or a handler called
 * without one). `signal` aborts when the gateway (or this SDK's own
 * backstop) stopped waiting for the call; its reason is then a
 * {@link HostToolCallCutError}.
 *
 * `dedupeKey` is the call's {@link ToolCallDedupeKey}: the same for a call
 * that a resumed run sends again. A call made outside a run's tool round has
 * none, and neither has a call of a gateway that sends none (an older
 * gateway).
 */
export interface HostToolCall {
  readonly tool: string;
  readonly timeLimitMs: number | null;
  readonly signal: AbortSignal;
  readonly dedupeKey?: ToolCallDedupeKey;
}

/** A positive whole number of milliseconds, or `null`. */
export function parseMilliseconds(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;
}

/**
 * Parse the `dedupe_key` of a `callback/call_tool` request. Unknown members
 * are ignored; an absent value, or one that is not a complete key, is
 * `undefined`: the key is advisory and never fails the call.
 */
export function parseToolCallDedupeKey(value: unknown): ToolCallDedupeKey | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const {
    run_id: runId,
    round,
    call_id: callId,
    call_digest: callDigest,
  } = value as Record<string, unknown>;
  if (
    typeof runId !== "string" ||
    typeof round !== "number" ||
    !Number.isSafeInteger(round) ||
    round < 0 ||
    typeof callId !== "string" ||
    typeof callDigest !== "string"
  ) {
    return undefined;
  }
  return { runId, round, callId, callDigest };
}

/**
 * Parse the params of a `callback/call_tool/cut` notification. `undefined`
 * when they name no reason: such a notification says nothing this SDK can
 * pass on.
 */
export function parseHostToolCallCut(params: unknown): HostToolCallCut | undefined {
  if (typeof params !== "object" || params === null || Array.isArray(params)) return undefined;
  const { reason, limit_ms: limitMs } = params as Record<string, unknown>;
  if (typeof reason !== "string" || reason === "") return undefined;
  return { reason, limitMs: parseMilliseconds(limitMs) };
}
