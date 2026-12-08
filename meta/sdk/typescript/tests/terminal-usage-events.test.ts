/**
 * Fields follow Core's AgentEvent with CumulativeUsage and TurnUsage on the
 * two terminal events. Meta's console_agent_event_payload preserves those
 * usage objects.
 *
 * A `turn_completed` carries one model call's counters, with the provider's
 * accounting: a `TurnUsage`. A `run_completed` carries the session's total to
 * date, which is the run's own share only on a session's first run: a
 * `CumulativeUsage`. The two are different types, named as on the wire, so
 * the type of a completed run's `usage` says that it is a total.
 */
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  EventStream,
  isRunCompleted,
  isTurnCompleted,
  parseAgentEvent,
  parseAgentEventFromSse,
  parseMobEventFromSse,
} from "../dist/index.js";
import type {
  AgentEvent,
  CumulativeUsage,
  ProviderTokenAccounting,
  RunCompletedEvent,
  TurnCompletedEvent,
  TurnUsage,
} from "../dist/index.js";

type TerminalKind = "turn_completed" | "run_completed";
const KINDS = ["turn_completed", "run_completed"] as const;

function terminal(kind: TerminalKind, fields: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    type: kind,
    ...(kind === "run_completed"
      ? { session_id: "session-1", result: "done", structured_output: { ok: true } }
      : { stop_reason: "end_turn" }),
    ...fields,
  };
}

const ACCOUNTING = {
  provider: "anthropic", model: "fixture-model", presented_tokens: 600,
  convention: "anthropic_disjoint_input_components",
  aggregation: "sum_disjoint_provider_components",
};

// What fits neither a call's usage nor a session's total. 2^53 is the first
// integer past the range a JavaScript number holds exactly.
const MALFORMED: unknown[] = [
  {}, [], "unknown", false,
  { input_tokens: 1 },
  { input_tokens: 1, output_tokens: "2" },
  { input_tokens: true, output_tokens: 2 },
  { input_tokens: -1, output_tokens: 2 },
  { input_tokens: 1.5, output_tokens: 2 },
  { input_tokens: 1, output_tokens: 2, cache_read_tokens: "0" },
  { input_tokens: 2 ** 53, output_tokens: 2 },
  { input_tokens: 1, output_tokens: 2 ** 53 },
  { input_tokens: 1, output_tokens: 2, reasoning_tokens: 2 ** 53 },
];
// A call's usage carries an accounting; one that is not whole does not fit.
// A session's total has no such member, so the same values are not its
// concern: see the row for a total that is sent an accounting.
const MALFORMED_ACCOUNTING: unknown[] = [
  {},
  [],
  "anthropic",
  { ...ACCOUNTING, aggregation: undefined },
  { ...ACCOUNTING, provider: 7 },
  { ...ACCOUNTING, presented_tokens: "600" },
  { ...ACCOUNTING, presented_tokens: 2 ** 53 },
];
const UNFIT: [TerminalKind, unknown][] = [
  ...KINDS.flatMap((kind) => MALFORMED.map((raw): [TerminalKind, unknown] => [kind, raw])),
  ...MALFORMED_ACCOUNTING.map((accounting): [TerminalKind, unknown] => [
    "turn_completed", { input_tokens: 1, output_tokens: 2, accounting },
  ]),
];

/** Runs `run` with `console.warn` captured, and restores it afterwards. */
function withWarnings<T>(run: () => T): { value: T; said: string[] } {
  const said: string[] = [];
  const original = console.warn;
  console.warn = (...args: unknown[]) => {
    said.push(args.map(String).join(" "));
  };
  try {
    return { value: run(), said };
  } finally {
    console.warn = original;
  }
}

/** The typed event of a terminal payload. */
function terminalEvent(raw: Record<string, unknown>): RunCompletedEvent | TurnCompletedEvent {
  const event = parseAgentEvent(raw);
  assert.ok(isRunCompleted(event) || isTurnCompleted(event));
  return event;
}

/** One model call's usage, as the typed `turn_completed` carries it. */
function callUsageOf(fields: Record<string, unknown>): TurnUsage | undefined {
  const event = parseAgentEvent(terminal("turn_completed", fields));
  assert.ok(isTurnCompleted(event));
  return event.usage;
}

/** The session's total, as the typed `run_completed` carries it. */
function totalOf(fields: Record<string, unknown>): CumulativeUsage | undefined {
  const event = parseAgentEvent(terminal("run_completed", fields));
  assert.ok(isRunCompleted(event));
  return event.usage;
}

describe("terminal usage payload projection", () => {
  it("types a call's usage and a session's total apart, named as on the wire", () => {
    const call = callUsageOf({ usage: { input_tokens: 300, output_tokens: 40, accounting: ACCOUNTING } });
    const total = totalOf({ usage: { input_tokens: 13720, output_tokens: 440 } });
    assert.ok(call && total);
    // A call names the provider and the model its request was sent to.
    const accounting: ProviderTokenAccounting | undefined = call.accounting;
    assert.equal(accounting?.presentedTokens, 600);
    // A total has no such member: a session can span providers and models.
    // @ts-expect-error `CumulativeUsage` has no `accounting`.
    const none: unknown = total.accounting;
    assert.equal(none, undefined);
    assert.ok(!("accounting" in total));
  });

  for (const kind of KINDS) {
    it(`${kind} exposes typed supplied counters`, () => {
      const usage = terminalEvent(terminal(kind, { usage: {
        input_tokens: 600, output_tokens: 40, cache_creation_tokens: null,
        cache_read_tokens: 200, reasoning_tokens: 10,
      } })).usage;
      assert.ok(usage, "the terminal payload's usage must not be discarded");
      // A counter sent as null was not reported: it is absent, not zero.
      assert.equal(usage.cacheCreationTokens, undefined);
      assert.ok(!("cacheCreationTokens" in usage));
      assert.ok(!("accounting" in usage));
      assert.ok(!("totalTokens" in usage), "these events carry no total_tokens field");
      assert.deepEqual(usage, {
        inputTokens: 600, outputTokens: 40, cacheReadTokens: 200, reasoningTokens: 10,
      });
    });

    for (const fields of [{}, { usage: null }]) {
      it(`${kind} keeps ${"usage" in fields ? "null" : "absent"} usage unavailable`, () => {
        const event = terminalEvent(terminal(kind, fields));
        assert.equal(event.usage, undefined);
        assert.ok(!("usage" in event));
      });
    }

    it(`${kind} preserves explicit zeros without supplying optional counters`, () => {
      const usage = terminalEvent(terminal(kind, { usage: { input_tokens: 0, output_tokens: 0 } })).usage;
      assert.ok(usage);
      assert.equal(usage.cacheCreationTokens, undefined);
      assert.equal(usage.cacheReadTokens, undefined);
      assert.equal(usage.reasoningTokens, undefined);
      assert.deepEqual(usage, { inputTokens: 0, outputTokens: 0 });
    });

    it(`${kind} preserves explicitly zero cache and reasoning counters`, () => {
      const usage = terminalEvent(terminal(kind, { usage: {
        input_tokens: 0, output_tokens: 0, cache_creation_tokens: 0,
        cache_read_tokens: 0, reasoning_tokens: 0,
      } })).usage;
      assert.ok(usage);
      assert.equal(usage.cacheCreationTokens, 0);
      assert.equal(usage.cacheReadTokens, 0);
      assert.equal(usage.reasoningTokens, 0);
    });

    for (const wrapper of ["agent", "mob"] as const) {
      it(`${kind} usage survives the ${wrapper} SSE wrapper`, () => {
        const raw = terminal(kind, { usage: { input_tokens: 600, output_tokens: 40 } });
        const envelope = wrapper === "agent"
          ? parseAgentEventFromSse({ id: null, event: kind, data: JSON.stringify(raw) })
          : parseMobEventFromSse({ id: null, event: kind, data: JSON.stringify({
              member_id: "agent-1", timestamp_ms: 7, payload: raw,
            }) });
        assert.ok(isRunCompleted(envelope.event) || isTurnCompleted(envelope.event));
        assert.equal(envelope.event.usage?.inputTokens, 600);
        assert.equal(envelope.event.usage?.outputTokens, 40);
      });
    }
  }

  it("retains per-call accounting without normalizing raw input", () => {
    const usage = callUsageOf({ usage: {
      input_tokens: 300, output_tokens: 40,
      cache_creation_tokens: 100, cache_read_tokens: 200, reasoning_tokens: 10,
      accounting: ACCOUNTING,
    } });
    assert.ok(usage, "the measured turn's usage must not be discarded");
    assert.equal(usage.inputTokens, 300);
    assert.deepEqual(usage.accounting, {
      provider: "anthropic", model: "fixture-model", presentedTokens: 600,
      convention: "anthropic_disjoint_input_components",
      aggregation: "sum_disjoint_provider_components",
    });
  });

  for (const accounting of [ACCOUNTING, ...MALFORMED_ACCOUNTING]) {
    it(`a session's total reads no accounting: ${JSON.stringify(accounting)}`, () => {
      // The runtime sends no accounting on a total. A value under that name
      // is one more member the total's type does not have: it is not read,
      // so it can neither be reported nor make the total unfit.
      const { value: total, said } = withWarnings(
        () => totalOf({ usage: { input_tokens: 13720, output_tokens: 440, accounting } }),
      );
      assert.deepEqual(total, { inputTokens: 13720, outputTokens: 440 });
      assert.deepEqual(said, []);
    });
  }

  for (const [kind, raw] of UNFIT) {
    it(`${kind}: malformed usage ${JSON.stringify(raw)} makes no counters and loses no event`, () => {
      const { value: event, said } = withWarnings(
        () => parseAgentEvent(terminal(kind, { usage: raw })),
      );
      assert.ok(isRunCompleted(event) || isTurnCompleted(event));
      assert.equal(event.usage, undefined);
      assert.ok(!("usage" in event));
      if (isRunCompleted(event)) {
        assert.equal(event.result, "done");
        assert.deepEqual(event.structuredOutput, { ok: true });
      } else {
        assert.equal(event.stopReason, "end_turn");
      }
      assert.equal(said.length, 1, "the usage left out is said once, not silently");
      const line = said.join("\n");
      assert.ok(line.includes(kind) && line.includes("usage"));
    });
  }

  for (const kind of KINDS) {
    for (const wrapper of ["agent", "mob"] as const) {
      it(`${kind}: a malformed usage does not end the ${wrapper} stream wrapper`, () => {
        const raw = terminal(kind, { usage: { input_tokens: 1 } });
        const { value: envelope, said } = withWarnings(() => wrapper === "agent"
          ? parseAgentEventFromSse({ id: null, event: kind, data: JSON.stringify(raw) })
          : parseMobEventFromSse({ id: null, event: kind, data: JSON.stringify({
              member_id: "agent-1", timestamp_ms: 7, payload: raw,
            }) }));
        assert.ok(isRunCompleted(envelope.event) || isTurnCompleted(envelope.event));
        assert.equal(envelope.event.usage, undefined);
        assert.equal(said.length, 1);
      });
    }
  }

  it("a fitting or missing usage says nothing", () => {
    const { said } = withWarnings(() => {
      for (const kind of KINDS) {
        for (const fields of [{}, { usage: null }, { usage: { input_tokens: 0, output_tokens: 0 } }]) {
          parseAgentEvent(terminal(kind, fields));
        }
      }
    });
    assert.deepEqual(said, []);
  });

  it("preserves structured output, stop reason, and unrelated events", () => {
    const run = parseAgentEvent(terminal("run_completed"));
    assert.ok(isRunCompleted(run));
    assert.deepEqual(run.structuredOutput, { ok: true });
    assert.equal(run.result, "done");
    const turn = parseAgentEvent(terminal("turn_completed"));
    assert.ok(isTurnCompleted(turn));
    assert.equal(turn.stopReason, "end_turn");
    assert.deepEqual(parseAgentEvent({ type: "text_delta", delta: "hello" }), {
      type: "text_delta", delta: "hello",
    });
  });
});

// The worked example of the runtime's usage accounting reference: one session,
// two runs, no extraction and no compaction. The first run makes three model
// calls (the first two ask for tools, the third closes the run), the second
// run makes one.
const CALLS = [
  { rawInput: 1000, cacheWrite: 4000, cacheRead: 0, presented: 5000, output: 200 },
  { rawInput: 300, cacheWrite: 0, cacheRead: 4000, presented: 4300, output: 150 },
  { rawInput: 120, cacheWrite: 0, cacheRead: 4300, presented: 4420, output: 90 },
  { rawInput: 200, cacheWrite: 0, cacheRead: 4500, presented: 4700, output: 60 },
];
// What `run_completed` carries after each run: the session's total to date.
const SESSION_AFTER_FIRST_RUN = {
  input_tokens: 13720, output_tokens: 440, cache_creation_tokens: 4000, cache_read_tokens: 8300,
};
const SESSION_AFTER_SECOND_RUN = {
  input_tokens: 18420, output_tokens: 500, cache_creation_tokens: 4000, cache_read_tokens: 12800,
};

function callUsage(index: number): Record<string, unknown> {
  const call = CALLS[index];
  return {
    input_tokens: call.rawInput,
    output_tokens: call.output,
    cache_creation_tokens: call.cacheWrite,
    cache_read_tokens: call.cacheRead,
    accounting: { ...ACCOUNTING, presented_tokens: call.presented },
  };
}

function turnCompleted(stopReason: string, usage?: Record<string, unknown>): Record<string, unknown> {
  return { type: "turn_completed", stop_reason: stopReason, ...(usage ? { usage } : {}) };
}

function twoRunsOfOneSession(): Record<string, unknown>[] {
  return [
    { type: "run_started", session_id: "session-1", prompt: "first" },
    turnCompleted("tool_use", callUsage(0)),
    turnCompleted("tool_use", callUsage(1)),
    turnCompleted("end_turn", callUsage(2)),
    { type: "run_completed", session_id: "session-1", result: "first done", usage: SESSION_AFTER_FIRST_RUN },
    { type: "run_started", session_id: "session-1", prompt: "second" },
    turnCompleted("end_turn", callUsage(3)),
    { type: "run_completed", session_id: "session-1", result: "second done", usage: SESSION_AFTER_SECOND_RUN },
  ];
}

type Wrapper = "agent" | "mob";

/** The typed events an SDK stream yields for `payloads`, and what the SDK warned of. */
async function readStream(
  payloads: Record<string, unknown>[], wrapper: Wrapper,
): Promise<{ events: AgentEvent[]; said: string[] }> {
  async function* wire() {
    for (const [index, payload] of payloads.entries()) {
      yield {
        id: String(index),
        event: String(payload.type),
        data: JSON.stringify(wrapper === "agent"
          ? payload
          : { member_id: "agent-1", timestamp_ms: index, payload }),
      };
    }
  }
  const said: string[] = [];
  const original = console.warn;
  console.warn = (...args: unknown[]) => {
    said.push(args.map(String).join(" "));
  };
  const events: AgentEvent[] = [];
  try {
    if (wrapper === "agent") {
      for await (const envelope of new EventStream(wire(), parseAgentEventFromSse)) events.push(envelope.event);
    } else {
      for await (const envelope of new EventStream(wire(), parseMobEventFromSse)) events.push(envelope.event);
    }
  } finally {
    console.warn = original;
  }
  return { events, said };
}

describe("a run that made several model calls", () => {
  for (const wrapper of ["agent", "mob"] as const) {
    it(`reads each call and the session total on the ${wrapper} stream`, async () => {
      const { events, said } = await readStream(twoRunsOfOneSession(), wrapper);
      const turns = events.filter(isTurnCompleted);
      const runs = events.filter(isRunCompleted);

      // Every model call has a typed row of its own, in order.
      assert.deepEqual(turns.map((row) => row.stopReason), ["tool_use", "tool_use", "end_turn", "end_turn"]);
      const calls: (TurnUsage | undefined)[] = turns.map((row) => row.usage);
      assert.deepEqual(calls.map((call) => ({
        rawInput: call?.inputTokens,
        cacheWrite: call?.cacheCreationTokens,
        cacheRead: call?.cacheReadTokens,
        presented: call?.accounting?.presentedTokens,
        output: call?.outputTokens,
      })), CALLS);
      for (const call of calls) {
        assert.equal(call?.accounting?.provider, "anthropic");
        assert.equal(call?.accounting?.model, "fixture-model");
      }

      // A completed run carries the session's total to date, exactly as
      // supplied, and its type says so.
      assert.equal(runs.length, 2);
      const first: CumulativeUsage | undefined = runs[0].usage;
      const second: CumulativeUsage | undefined = runs[1].usage;
      assert.deepEqual(first, {
        inputTokens: 13720, outputTokens: 440, cacheCreationTokens: 4000, cacheReadTokens: 8300,
      });
      assert.deepEqual(second, {
        inputTokens: 18420, outputTokens: 500, cacheCreationTokens: 4000, cacheReadTokens: 12800,
      });
      assert.ok(first && second);

      // On the session's first run that total is what the run's three calls
      // presented and produced: each call's presented input, never its raw
      // `inputTokens`.
      const firstRun = calls.slice(0, 3);
      const sum = (values: (number | undefined)[]) => values.reduce<number>((total, value) => total + (value ?? 0), 0);
      assert.equal(first.inputTokens, sum(firstRun.map((call) => call?.accounting?.presentedTokens)));
      assert.equal(first.outputTokens, sum(firstRun.map((call) => call?.outputTokens)));
      assert.notEqual(first.inputTokens, sum(firstRun.map((call) => call?.inputTokens)));

      // On the second run it is still the session's total, not that run's
      // share (4700 presented, 60 produced). The share is the difference
      // between the two totals, which is what the run's one call reported.
      assert.notDeepEqual([second.inputTokens, second.outputTokens], [4700, 60]);
      assert.equal(second.inputTokens - first.inputTokens, 4700);
      assert.equal(second.outputTokens - first.outputTokens, 60);
      assert.equal(calls[3]?.accounting?.presentedTokens, 4700);
      assert.equal(calls[3]?.outputTokens, 60);
      assert.deepEqual(said, []);
    });

    it(`keeps a call that reported no usage absent among measured calls on the ${wrapper} stream`, async () => {
      // The second call's provider sent no usage. Its row carries none, the
      // runtime says so in an event of its own, and the session's total does
      // not move for that call.
      const unmeasured = {
        type: "turn_usage_accounting_unmeasured", session_id: "session-1",
        unmeasured: { provider: "anthropic", model: "fixture-model" },
      };
      const { events, said } = await readStream([
        turnCompleted("tool_use", callUsage(0)),
        unmeasured,
        turnCompleted("tool_use"),
        turnCompleted("end_turn", callUsage(2)),
        { type: "run_completed", session_id: "session-1", result: "done", usage: {
          input_tokens: 9420, output_tokens: 290, cache_creation_tokens: 4000, cache_read_tokens: 4300,
        } },
      ], wrapper);
      assert.equal(events.length, 5);
      const [first, marker, second, third, run] = events;
      assert.equal(marker.type, "turn_usage_accounting_unmeasured");
      assert.ok("data" in marker);
      assert.deepEqual(marker.data, unmeasured);
      assert.ok(isTurnCompleted(first) && isTurnCompleted(second) && isTurnCompleted(third));
      assert.equal(second.stopReason, "tool_use");
      assert.equal(second.usage, undefined, "a call nobody measured is absent, never a row of zeros");
      assert.ok(!("usage" in second));
      assert.equal(first.usage?.accounting?.presentedTokens, 5000);
      assert.equal(third.usage?.accounting?.presentedTokens, 4420);
      assert.ok(isRunCompleted(run));
      assert.deepEqual(run.usage, {
        inputTokens: 9420, outputTokens: 290, cacheCreationTokens: 4000, cacheReadTokens: 4300,
      });
      assert.deepEqual(said, []);
    });
  }
});

describe("a gateway newer than this SDK", () => {
  const measured = (): Record<string, unknown> & { accounting: Record<string, unknown> } => ({
    input_tokens: 300, output_tokens: 40,
    cache_creation_tokens: 100, cache_read_tokens: 200, reasoning_tokens: 10,
    accounting: { ...ACCOUNTING },
  });
  const knownTotal: CumulativeUsage = {
    inputTokens: 300, outputTokens: 40,
    cacheCreationTokens: 100, cacheReadTokens: 200, reasoningTokens: 10,
  };
  const knownCall: TurnUsage = {
    ...knownTotal,
    accounting: {
      provider: "anthropic", model: "fixture-model", presentedTokens: 600,
      convention: "anthropic_disjoint_input_components",
      aggregation: "sum_disjoint_provider_components",
    },
  };

  for (const kind of KINDS) {
    it(`${kind}: members this SDK does not know do not break the reader`, () => {
      const usage = measured();
      usage.audio_tokens = 7;
      usage.tiers = { batch: { input_tokens: "many" } };
      usage.later_member = null;
      usage.accounting.region = "elsewhere";
      usage.accounting.later_detail = [1, { deep: true }];
      const { value: event, said } = withWarnings(() => parseAgentEvent(terminal(kind, {
        usage,
        assistant_message_id: "message-1",
        terminal_cause_kind: "later_cause",
        later_member: { usage: "not a usage" },
      })));
      assert.deepEqual(said, []);
      assert.ok(isRunCompleted(event) || isTurnCompleted(event));
      assert.ok(!("later_member" in event) && !("laterMember" in event));
      if (isRunCompleted(event)) {
        assert.deepEqual(event.usage, knownTotal);
        assert.deepEqual([event.sessionId, event.result], ["session-1", "done"]);
      } else {
        assert.deepEqual(event.usage, knownCall);
        assert.equal(event.stopReason, "end_turn");
      }
    });
  }

  it("keeps accounting strings this SDK does not know as supplied", () => {
    const usage = measured();
    Object.assign(usage.accounting, {
      provider: "later_provider", convention: "later_convention", aggregation: "later_aggregation",
    });
    const { value: read, said } = withWarnings(() => callUsageOf({ usage }));
    assert.deepEqual(said, []);
    assert.deepEqual(
      [read?.accounting?.provider, read?.accounting?.convention, read?.accounting?.aggregation],
      ["later_provider", "later_convention", "later_aggregation"],
    );
  });

  it("keeps the counters of a turn usage that has no accounting", () => {
    // Events written before per-call accounting existed carry bare counters.
    const read = callUsageOf({ usage: { input_tokens: 300, output_tokens: 40 } });
    assert.deepEqual(read, { inputTokens: 300, outputTokens: 40 });
  });
});

describe("counters outside the exact integer range", () => {
  // The runtime's counters are unsigned 64-bit integers. Above 2^53 - 1 the
  // number JSON.parse returns is no longer the number that was sent: this
  // one comes back as 18446744073709552000.
  const SENT = "18446744073709551615";
  const ROUNDED: [TerminalKind, string, string][] = [
    ...KINDS.flatMap((kind): [TerminalKind, string, string][] => [
      [kind, "a required counter", `{"input_tokens":${SENT},"output_tokens":2}`],
      [kind, "an optional counter", `{"input_tokens":1,"output_tokens":2,"cache_read_tokens":${SENT}}`],
    ]),
    ["turn_completed", "the presented input", `{"input_tokens":1,"output_tokens":2,"accounting":{` +
      `"provider":"anthropic","model":"fixture-model","presented_tokens":${SENT},` +
      `"convention":"anthropic_disjoint_input_components",` +
      `"aggregation":"sum_disjoint_provider_components"}}`],
  ];

  for (const kind of KINDS) {
    it(`${kind} keeps the largest exact counter, 2^53 - 1`, () => {
      const top = Number.MAX_SAFE_INTEGER;
      assert.equal(top, 2 ** 53 - 1);
      const { value: event, said } = withWarnings(() => terminalEvent(terminal(kind, { usage: {
        input_tokens: top, output_tokens: top, cache_creation_tokens: top,
        cache_read_tokens: top, reasoning_tokens: top,
        accounting: { ...ACCOUNTING, presented_tokens: top },
      } })));
      assert.deepEqual(said, []);
      const counters = {
        inputTokens: 9007199254740991, outputTokens: 9007199254740991,
        cacheCreationTokens: 9007199254740991, cacheReadTokens: 9007199254740991,
        reasoningTokens: 9007199254740991,
      };
      if (isRunCompleted(event)) {
        assert.deepEqual(event.usage, counters);
      } else {
        assert.deepEqual(event.usage, {
          ...counters,
          accounting: {
            provider: "anthropic", model: "fixture-model", presentedTokens: 9007199254740991,
            convention: "anthropic_disjoint_input_components",
            aggregation: "sum_disjoint_provider_components",
          },
        });
      }
    });
  }

  for (const [kind, where, usage] of ROUNDED) {
    for (const wrapper of ["agent", "mob"] as const) {
      it(`${kind}: ${where} JSON.parse has rounded leaves the usage out on the ${wrapper} stream`, () => {
        const payload = `{"type":"${kind}","stop_reason":"end_turn",` +
          `"session_id":"session-1","result":"done","usage":${usage}}`;
        const data = wrapper === "agent"
          ? payload
          : `{"member_id":"agent-1","timestamp_ms":7,"payload":${payload}}`;
        const { value: envelope, said } = withWarnings(() => wrapper === "agent"
          ? parseAgentEventFromSse({ id: null, event: kind, data })
          : parseMobEventFromSse({ id: null, event: kind, data }));
        const event = envelope.event;
        assert.ok(isRunCompleted(event) || isTurnCompleted(event));
        assert.equal(
          event.usage, undefined,
          "a counter that is no longer the number that was sent is not reported",
        );
        if (isRunCompleted(event)) {
          assert.deepEqual([event.sessionId, event.result], ["session-1", "done"]);
        } else {
          assert.equal(event.stopReason, "end_turn");
        }
        assert.equal(said.length, 1, "the usage left out is said once, not silently");
        assert.ok(said[0].includes(kind) && said[0].includes("usage"), said[0]);
      });
    }
  }
});
