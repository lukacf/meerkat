/**
 * Fields follow Core's AgentEvent/Usage/TurnUsage on the two terminal events.
 * Meta's console_agent_event_payload preserves those usage objects.
 *
 * A `turn_completed` carries one model call's counters, with the provider's
 * accounting. A `run_completed` carries the session's total to date, which is
 * the run's own share only on a session's first run.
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
import type { AgentEvent, Usage, ProviderTokenAccounting } from "../dist/index.js";

type TerminalKind = "turn_completed" | "run_completed";

function terminal(kind: TerminalKind, fields: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    type: kind,
    ...(kind === "run_completed"
      ? { session_id: "session-1", result: "done", structured_output: { ok: true } }
      : { stop_reason: "end_turn" }),
    ...fields,
  };
}

const MALFORMED: unknown[] = [
  {}, [], "unknown", false,
  { input_tokens: 1 },
  { input_tokens: 1, output_tokens: "2" },
  { input_tokens: true, output_tokens: 2 },
  { input_tokens: -1, output_tokens: 2 },
  { input_tokens: 1, output_tokens: 2, cache_read_tokens: "0" },
  { input_tokens: 1, output_tokens: 2, accounting: {} },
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

function usageOf(raw: Record<string, unknown>): Usage | undefined {
  const event = parseAgentEvent(raw);
  assert.ok(isRunCompleted(event) || isTurnCompleted(event));
  return event.usage;
}

describe("terminal usage payload projection", () => {
  for (const kind of ["turn_completed", "run_completed"] as const) {
    it(`${kind} exposes typed supplied counters`, () => {
      const usage = usageOf(terminal(kind, { usage: {
        input_tokens: 600, output_tokens: 40, cache_creation_tokens: null,
        cache_read_tokens: 200, reasoning_tokens: 10,
      } }));
      assert.ok(usage, "the terminal payload's usage must not be discarded");
      assert.equal(usage.inputTokens, 600);
      assert.equal(usage.outputTokens, 40);
      assert.equal(usage.cacheCreationTokens, undefined);
      assert.equal(usage.cacheReadTokens, 200);
      assert.equal(usage.reasoningTokens, 10);
      assert.equal(usage.accounting, undefined);
      assert.ok(!("totalTokens" in usage), "these events carry no total_tokens field");
    });

    for (const fields of [{}, { usage: null }]) {
      it(`${kind} keeps ${"usage" in fields ? "null" : "absent"} usage unavailable`, () => {
        assert.equal(usageOf(terminal(kind, fields)), undefined);
      });
    }

    it(`${kind} preserves explicit zeros without supplying optional counters`, () => {
      const usage = usageOf(terminal(kind, { usage: { input_tokens: 0, output_tokens: 0 } }));
      assert.ok(usage);
      assert.equal(usage.inputTokens, 0);
      assert.equal(usage.outputTokens, 0);
      assert.equal(usage.cacheCreationTokens, undefined);
      assert.equal(usage.cacheReadTokens, undefined);
      assert.equal(usage.reasoningTokens, undefined);
      assert.equal(usage.accounting, undefined);
    });

    it(`${kind} preserves explicitly zero cache and reasoning counters`, () => {
      const usage = usageOf(terminal(kind, { usage: {
        input_tokens: 0, output_tokens: 0, cache_creation_tokens: 0,
        cache_read_tokens: 0, reasoning_tokens: 0,
      } }));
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
    const usage = usageOf(terminal("turn_completed", { usage: {
      input_tokens: 300, output_tokens: 40,
      cache_creation_tokens: 100, cache_read_tokens: 200, reasoning_tokens: 10,
      accounting: {
        provider: "anthropic", model: "fixture-model", presented_tokens: 600,
        convention: "anthropic_disjoint_input_components",
        aggregation: "sum_disjoint_provider_components",
      },
    } }));
    assert.ok(usage, "the measured turn's usage must not be discarded");
    const accounting: ProviderTokenAccounting | undefined = usage.accounting;
    assert.equal(usage.inputTokens, 300);
    assert.deepEqual(accounting, {
      provider: "anthropic", model: "fixture-model", presentedTokens: 600,
      convention: "anthropic_disjoint_input_components",
      aggregation: "sum_disjoint_provider_components",
    });
  });

  for (const kind of ["turn_completed", "run_completed"] as const) {
    for (const raw of MALFORMED) {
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
      for (const kind of ["turn_completed", "run_completed"] as const) {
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
    accounting: {
      provider: "anthropic", model: "fixture-model", presented_tokens: call.presented,
      convention: "anthropic_disjoint_input_components",
      aggregation: "sum_disjoint_provider_components",
    },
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
      assert.deepEqual(turns.map((row) => ({
        rawInput: row.usage?.inputTokens,
        cacheWrite: row.usage?.cacheCreationTokens,
        cacheRead: row.usage?.cacheReadTokens,
        presented: row.usage?.accounting?.presentedTokens,
        output: row.usage?.outputTokens,
      })), CALLS);
      for (const row of turns) {
        assert.equal(row.usage?.accounting?.provider, "anthropic");
        assert.equal(row.usage?.accounting?.model, "fixture-model");
      }

      // A completed run carries the session's total to date, exactly as supplied.
      assert.equal(runs.length, 2);
      const [first, second] = runs;
      assert.deepEqual(first.usage, {
        inputTokens: 13720, outputTokens: 440, cacheCreationTokens: 4000, cacheReadTokens: 8300,
      });
      assert.deepEqual(second.usage, {
        inputTokens: 18420, outputTokens: 500, cacheCreationTokens: 4000, cacheReadTokens: 12800,
      });
      assert.ok(first.usage && second.usage);

      // On the session's first run that total is what the run's three calls
      // presented and produced: each call's presented input, never its raw
      // `inputTokens`.
      const firstRun = turns.slice(0, 3);
      const sum = (values: (number | undefined)[]) => values.reduce<number>((total, value) => total + (value ?? 0), 0);
      assert.equal(first.usage.inputTokens, sum(firstRun.map((row) => row.usage?.accounting?.presentedTokens)));
      assert.equal(first.usage.outputTokens, sum(firstRun.map((row) => row.usage?.outputTokens)));
      assert.notEqual(first.usage.inputTokens, sum(firstRun.map((row) => row.usage?.inputTokens)));

      // On the second run it is still the session's total, not that run's
      // share (4700 presented, 60 produced). The share is the difference
      // between the two totals, which is what the run's one call reported.
      assert.notDeepEqual([second.usage.inputTokens, second.usage.outputTokens], [4700, 60]);
      assert.equal(second.usage.inputTokens - first.usage.inputTokens, 4700);
      assert.equal(second.usage.outputTokens - first.usage.outputTokens, 60);
      assert.equal(turns[3].usage?.accounting?.presentedTokens, 4700);
      assert.equal(turns[3].usage?.outputTokens, 60);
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
    accounting: {
      provider: "anthropic", model: "fixture-model", presented_tokens: 600,
      convention: "anthropic_disjoint_input_components",
      aggregation: "sum_disjoint_provider_components",
    },
  });
  const known: Usage = {
    inputTokens: 300, outputTokens: 40,
    cacheCreationTokens: 100, cacheReadTokens: 200, reasoningTokens: 10,
    accounting: {
      provider: "anthropic", model: "fixture-model", presentedTokens: 600,
      convention: "anthropic_disjoint_input_components",
      aggregation: "sum_disjoint_provider_components",
    },
  };

  for (const kind of ["turn_completed", "run_completed"] as const) {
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
      assert.deepEqual(event.usage, known);
      assert.ok(!("later_member" in event) && !("laterMember" in event));
      if (isRunCompleted(event)) {
        assert.deepEqual([event.sessionId, event.result], ["session-1", "done"]);
      } else {
        assert.equal(event.stopReason, "end_turn");
      }
    });
  }

  it("keeps accounting strings this SDK does not know as supplied", () => {
    const usage = measured();
    Object.assign(usage.accounting, {
      provider: "later_provider", convention: "later_convention", aggregation: "later_aggregation",
    });
    const { value: read, said } = withWarnings(() => usageOf(terminal("turn_completed", { usage })));
    assert.deepEqual(said, []);
    assert.deepEqual(
      [read?.accounting?.provider, read?.accounting?.convention, read?.accounting?.aggregation],
      ["later_provider", "later_convention", "later_aggregation"],
    );
  });

  it("keeps the counters of a turn usage that has no accounting", () => {
    // Events written before per-call accounting existed carry bare counters.
    const read = usageOf(terminal("turn_completed", { usage: { input_tokens: 300, output_tokens: 40 } }));
    assert.deepEqual(read, { inputTokens: 300, outputTokens: 40 });
  });
});

describe("counters outside the exact integer range", () => {
  // The runtime's counters are unsigned 64-bit integers. Above 2^53 - 1 the
  // number JSON.parse returns is no longer the number that was sent: this
  // one comes back as 18446744073709552000.
  const SENT = "18446744073709551615";
  const ROUNDED: [string, string][] = [
    ["a required counter", `{"input_tokens":${SENT},"output_tokens":2}`],
    ["an optional counter", `{"input_tokens":1,"output_tokens":2,"cache_read_tokens":${SENT}}`],
    ["the presented input", `{"input_tokens":1,"output_tokens":2,"accounting":{` +
      `"provider":"anthropic","model":"fixture-model","presented_tokens":${SENT},` +
      `"convention":"anthropic_disjoint_input_components",` +
      `"aggregation":"sum_disjoint_provider_components"}}`],
  ];

  for (const kind of ["turn_completed", "run_completed"] as const) {
    it(`${kind} keeps the largest exact counter`, () => {
      const { value: usage, said } = withWarnings(() => usageOf(terminal(kind, { usage: {
        input_tokens: Number.MAX_SAFE_INTEGER, output_tokens: Number.MAX_SAFE_INTEGER - 1,
      } })));
      assert.deepEqual(said, []);
      assert.equal(usage?.inputTokens, 9007199254740991);
      assert.equal(usage?.outputTokens, 9007199254740990);
    });

    it(`${kind}: the first integer past the exact range does not fit`, () => {
      const { value: usage, said } = withWarnings(
        () => usageOf(terminal(kind, { usage: { input_tokens: 2 ** 53, output_tokens: 2 } })),
      );
      assert.equal(usage, undefined);
      assert.equal(said.length, 1, "the usage left out is said once, not silently");
    });

    for (const [where, usage] of ROUNDED) {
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
  }
});
