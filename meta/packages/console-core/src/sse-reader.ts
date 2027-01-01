/** Incremental SSE decoding with an explicit choice of ownership for delivered frames. */
export interface SseReadOptions<T> {
  parseBlock(block: string): readonly T[];
  accept?(frame: T): boolean;
  onFrame?(frame: T): void;
  terminal?(frame: T): boolean;
  signal?: AbortSignal;
}

/** A consumer exception is not a network fault and must never trigger replay. */
export class ConsoleConsumerError extends Error {
  readonly cause: unknown;
  constructor(cause: unknown) {
    super(cause instanceof Error ? cause.message : String(cause));
    this.name = "ConsoleConsumerError";
    this.cause = cause;
  }
}

export function acceptConsoleFrame<T>(consumer: ((frame: T) => void) | undefined, frame: T): void {
  try {
    const result: unknown = consumer?.(frame);
    if (result && typeof (result as unknown as PromiseLike<unknown>).then === "function") {
      // Synchronous acceptance is the contract. Consume a rejection so misuse
      // cannot also become an unhandled promise rejection.
      void Promise.resolve(result).catch(() => {});
      throw new Error("Console frame consumers must accept synchronously");
    }
  } catch (error) {
    throw error instanceof ConsoleConsumerError ? error : new ConsoleConsumerError(error);
  }
}

export function consumeSseResponse<T>(response: Response, options: SseReadOptions<T> & { mode: "collect" }): Promise<T[]>;
export function consumeSseResponse<T>(response: Response, options: SseReadOptions<T> & { mode: "consume" }): Promise<void>;
export async function consumeSseResponse<T>(
  response: Response,
  options: SseReadOptions<T> & { mode: "collect" | "consume" },
): Promise<T[] | void> {
  // Continuous subscriptions never create a collector. A finite caller owns
  // its result and explicitly opts into collection.
  const collected = options.mode === "collect" ? [] as T[] : undefined;
  let terminal = false;
  let buffer = "";
  const dispatch = (block: string) => {
    for (const frame of options.parseBlock(block)) {
      if (options.signal?.aborted || terminal) break;
      if (options.accept && !options.accept(frame)) continue;
      acceptConsoleFrame(options.onFrame, frame);
      collected?.push(frame);
      if (options.terminal?.(frame)) terminal = true;
    }
  };
  // CR already ends a line. Consume its optional LF even if empty
  // decoder results arrive between the two halves of a CRLF.
  let skipLeadingLf = false;
  const decodeLines = (chunk: string) => {
    if (!chunk) return "";
    if (skipLeadingLf && chunk.startsWith("\n")) chunk = chunk.slice(1);
    skipLeadingLf = chunk.endsWith("\r");
    return chunk.replace(/\r\n|\r/g, "\n");
  };
  // A network read can end anywhere in a large event. Search only the
  // new decoded text, carrying one bit for a delimiter split across reads.
  let trailingLf = false;
  const feed = (chunk: string, final = false) => {
    let start = 0;
    if (trailingLf && chunk.startsWith("\n")) {
      dispatch(buffer + "\n");
      buffer = "";
      start = 1;
    }
    let boundary: number;
    while (!terminal && (boundary = chunk.indexOf("\n\n", start)) >= 0) {
      dispatch(buffer + chunk.slice(start, boundary + 2));
      buffer = "";
      start = boundary + 2;
    }
    if (terminal) return;
    if (start < chunk.length) {
      buffer += chunk.slice(start);
      trailingLf = chunk.endsWith("\n");
    } else if (start > 0) {
      trailingLf = false;
    }
    if (final && buffer.trim()) dispatch(buffer);
  };
  if (options.signal?.aborted) return collected;
  if (!response.body || typeof response.body.getReader !== "function") {
    const body = await response.text();
    if (!options.signal?.aborted) feed(decodeLines(body), true);
    return collected;
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  const abort = () => { void reader.cancel().catch(() => {}); };
  options.signal?.addEventListener("abort", abort, { once: true });
  try {
    while (!terminal && !options.signal?.aborted) {
      const { value, done } = await reader.read();
      if (done) break;
      feed(decodeLines(decoder.decode(value, { stream: true })));
    }
    if (!terminal && !options.signal?.aborted) {
      feed(decodeLines(decoder.decode()), true);
    }
  } finally {
    options.signal?.removeEventListener("abort", abort);
    try { await reader.cancel(); } catch { /* Cancellation is best effort. */ }
    reader.releaseLock();
  }
  return collected;
}
