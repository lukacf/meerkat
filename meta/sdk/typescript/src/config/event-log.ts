/**
 * Event-log durability declaration for Meta runtime.
 *
 * The gateway ingests operational events only when
 * `runtime_options.event_log` is configured; the absence of the key means
 * no ingestion at all (the honest silent case). The two wire-supported
 * storage kinds are both *declared ephemeral* choices:
 *
 * - {@link memory}: a queryable in-process store
 *   (`{"storage": "memory"}`); serves `meta/query_events`. It keeps its
 *   newest events within two limits, a number of events (`maxEvents`) and a
 *   number of bytes as the gateway counts them (`maxBytes`); a limit that is
 *   not named has the gateway's default, and `unbounded: true` keeps every
 *   event until the gateway stops. A reader whose cursor lies before dropped
 *   rows of its selection is refused with `EventLogHistoryTrimmedError`,
 *   never answered short.
 * - {@link nullStore}: events are explicitly dropped
 *   (`{"storage": "null"}`); queries return empty.
 *
 * The limits are read by a gateway that lists the `event_log_retention`
 * feature capability. An earlier gateway ignores them and keeps every event,
 * so a launch that names `maxEvents`, `maxBytes` or `unbounded` against such
 * a gateway is refused with `CapabilityUnavailableError` once `meta/init`
 * has settled, and the gateway is stopped.
 *
 * Durable event-log backends are embedder-only today: the Rust
 * `UnifiedRuntimeBuilder` accepts any `EventLogStore` implementation, but
 * the gateway wire supports only the declarations above and rejects
 * anything else at startup. The resolved choice is visible in the storage
 * census (`meta/status` → `storage.slots`).
 */

/** A typed event-log declaration for `MetaBuilder.eventLog()`. */
export interface EventLogDeclaration {
  toDict(): Record<string, unknown>;
}

/**
 * The wire keys of the declaration that say how much a memory event log
 * keeps. A gateway reads them when it lists the `event_log_retention`
 * feature capability.
 */
export const RETENTION_KEYS = ["max_events", "max_bytes", "unbounded"] as const;

/** What {@link memory} takes. */
export interface MemoryEventLogOptions {
  batchSize?: number;
  flushIntervalMs?: number;
  /** The most events the store keeps: its newest ones. */
  maxEvents?: number;
  /**
   * The most bytes of events the store keeps, as the gateway counts an
   * event in memory (several times its JSON size).
   */
  maxBytes?: number;
  /** Keep every event until the gateway stops. Not with a limit. */
  unbounded?: boolean;
}

function requirePositiveInteger(name: string, value: number | undefined): void {
  if (value !== undefined && (!Number.isSafeInteger(value) || value <= 0)) {
    throw new Error(`eventLog.memory: ${name} must be a positive integer (got ${value})`);
  }
}

/**
 * Declare a queryable in-process event store.
 *
 * The store keeps its newest events within `maxEvents` events and `maxBytes`
 * bytes; a limit left out has the gateway's default. `unbounded: true` keeps
 * every event until the gateway stops. Naming any of the three needs a
 * gateway with the `event_log_retention` feature capability (see the module
 * documentation).
 */
export function memory(options?: MemoryEventLogOptions): EventLogDeclaration {
  // A zero interval panics the gateway's ingestion task
  // (`tokio::time::interval` requires a non-zero period), and the wire
  // only accepts positive integers.
  const flushIntervalMs = options?.flushIntervalMs;
  if (
    flushIntervalMs !== undefined &&
    (!Number.isInteger(flushIntervalMs) || flushIntervalMs <= 0)
  ) {
    throw new Error(
      `eventLog.memory: flushIntervalMs must be a positive integer (got ${flushIntervalMs})`,
    );
  }
  requirePositiveInteger("maxEvents", options?.maxEvents);
  requirePositiveInteger("maxBytes", options?.maxBytes);
  const unbounded = options?.unbounded;
  if (unbounded !== undefined && typeof unbounded !== "boolean") {
    throw new Error(`eventLog.memory: unbounded must be a boolean (got ${String(unbounded)})`);
  }
  if (
    unbounded === true &&
    (options?.maxEvents !== undefined || options?.maxBytes !== undefined)
  ) {
    throw new Error(
      "eventLog.memory: unbounded keeps every event: it cannot be combined with maxEvents or maxBytes",
    );
  }
  return {
    toDict() {
      const result: Record<string, unknown> = { storage: "memory" };
      if (options?.batchSize !== undefined) result.batch_size = options.batchSize;
      if (options?.flushIntervalMs !== undefined) {
        result.flush_interval_ms = options.flushIntervalMs;
      }
      if (options?.maxEvents !== undefined) result.max_events = options.maxEvents;
      if (options?.maxBytes !== undefined) result.max_bytes = options.maxBytes;
      // `unbounded: false` says what leaving it out says: nothing is sent.
      if (options?.unbounded === true) result.unbounded = true;
      return result;
    },
  };
}

/**
 * Declare that operational events are dropped. (Named `nullStore` because
 * `null` is a reserved word; re-exported as `eventLog.nullStore`.)
 */
export function nullStore(): EventLogDeclaration {
  return {
    toDict() {
      return { storage: "null" };
    },
  };
}
