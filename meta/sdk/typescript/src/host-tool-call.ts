/**
 * The time limit of a host tool call, and what a handler is told when the
 * gateway cuts the call.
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
 * One call of a host tool, a tool handler's optional third argument.
 *
 * `timeLimitMs` is what the call had left when the gateway sent it, in
 * milliseconds: the handler's answer is waited for that long. It is `null`
 * when the gateway did not say (an older gateway, or a handler called
 * without one). `signal` aborts when the gateway (or this SDK's own
 * backstop) stopped waiting for the call; its reason is then a
 * {@link HostToolCallCutError}.
 */
export interface HostToolCall {
  readonly tool: string;
  readonly timeLimitMs: number | null;
  readonly signal: AbortSignal;
}

/** A positive whole number of milliseconds, or `null`. */
export function parseMilliseconds(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;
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
