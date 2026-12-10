/**
 * Typed presentations of the durable decision calls.
 *
 * A `DecisionPresentation` is built from named fields, is checked when it is
 * built, and sends exactly the gateway's closed request object through
 * `decisionsPresent` and inside a `DecisionAttestation`. A raw record stays
 * the unchanged path beside it. `DecisionPresentation.fromRendering` carries
 * the answer of `decisionsRendering` over as it is.
 *
 * The calls here go to a mocked `_rpc`: these rows show what leaves the SDK
 * and what is refused before anything leaves it. What a gateway does with a
 * presentation, and that the local checks are no stricter than the
 * gateway's, is shown by `decision-presentations-real-gateway.test.ts`.
 *
 * The typed names are read from the package when a row runs, so that a tree
 * without them fails each row with the missing name instead of failing to
 * load this file. `decision-presentations.types.ts` holds the compile-time
 * rows.
 */
import assert from "node:assert/strict";
import { it } from "node:test";

import * as sdk from "../src/index.js";
import * as decisions from "../src/decisions.js";
import { MetaRuntime } from "../src/runtime.js";
import { runtimeConfig } from "./runtime-config.js";

const DECISION_ID = `decision:${"a".repeat(64)}`;
const DIGEST = `sha256:${"b".repeat(64)}`;
const OTHER_DIGEST = `sha256:${"0123456789abcdef".repeat(4)}`;
const REVIEWER = 'principal:["personal_agent","example.org","reviewer"]';
const SHOWN_AT_MS = 1_700_000_000_000;

// The request object of one presentation as JSON text: the approver audience
// with both options. The Python suite asserts the same text for the same
// presentation (SAME_IN_BOTH_SDKS in test_decision_presentations.py), so the
// two SDKs send the same members in the same order.
const SAME_IN_BOTH_SDKS =
  '{"audience":{"kind":"approver","approver_id":"team:owners"},' +
  '"subject_digest":"' + DIGEST + '",' +
  '"parts_shown":[{"index":0,"count":1,"part_digest":"' + DIGEST + '"}],' +
  '"channel_ref":"chat:owners",' +
  '"message_ref":"message-1",' +
  '"at_ms":1700000000000,' +
  '"max_part_bytes":16,' +
  '"link":{"reference":"document:1","served_digest":"' + DIGEST + '"}}';

type Wire = Record<string, unknown>;
type PresentationValue = { toDict(): Wire };
type PresentationType = {
  new (options: Wire): PresentationValue;
  fromRendering?: (rendering: unknown, shown: Wire) => PresentationValue;
};

function presentationType(): PresentationType {
  const value = (sdk as unknown as Wire).DecisionPresentation;
  assert.equal(
    typeof value,
    "function",
    "missing public typed presentation export: DecisionPresentation",
  );
  assert.equal(
    value,
    (decisions as unknown as Wire).DecisionPresentation,
    "DecisionPresentation is not the decisions module's own",
  );
  return value as PresentationType;
}

function fromRendering(rendering: unknown, shown: Wire): PresentationValue {
  const build = presentationType().fromRendering;
  assert.equal(typeof build, "function", "missing DecisionPresentation.fromRendering");
  return presentationType().fromRendering!(rendering, shown);
}

function input(audience = "approver", partSize = false, link = false): Wire {
  return {
    audience:
      audience === "approver"
        ? { kind: "approver", approverId: "team:owners" }
        : { kind: "reviewer", reviewer: REVIEWER },
    subjectDigest: DIGEST,
    partsShown: [{ index: 0, count: 1, partDigest: DIGEST }],
    channelRef: "chat:owners",
    messageRef: "message-1",
    atMs: SHOWN_AT_MS,
    ...(partSize ? { maxPartBytes: 16 } : {}),
    ...(link ? { link: { reference: "document:1", servedDigest: DIGEST } } : {}),
  };
}

function expectedWire(audience = "approver", partSize = false, link = false): Wire {
  return {
    audience:
      audience === "approver"
        ? { kind: "approver", approver_id: "team:owners" }
        : { kind: "reviewer", reviewer: REVIEWER },
    subject_digest: DIGEST,
    parts_shown: [{ index: 0, count: 1, part_digest: DIGEST }],
    channel_ref: "chat:owners",
    message_ref: "message-1",
    at_ms: SHOWN_AT_MS,
    ...(partSize ? { max_part_bytes: 16 } : {}),
    ...(link ? { link: { reference: "document:1", served_digest: DIGEST } } : {}),
  };
}

/** The answer of `decisionsRendering`, as a gateway writes it. */
function renderingAnswer(options: { maxPartBytes?: number; parts?: unknown } = {}): Wire {
  const answer: Wire = {
    decision_id: DECISION_ID,
    rendering: "Release build 7.",
    renderer: "render.v1",
    subject_digest: DIGEST,
    parts: options.parts ?? [{ index: 0, count: 1, part_digest: DIGEST }],
  };
  if (options.maxPartBytes !== undefined) answer.max_part_bytes = options.maxPartBytes;
  return answer;
}

/** What a host adds to a rendering it showed whole. */
function shown(changes: Wire = {}): Wire {
  return {
    audience: { kind: "approver", approverId: "team:owners" },
    channelRef: "chat:owners",
    messageRef: "message-1",
    atMs: SHOWN_AT_MS,
    ...changes,
  };
}

function mockHandle() {
  const runtime = new MetaRuntime(runtimeConfig());
  const calls: { method: string; params?: Wire }[] = [];
  (runtime as any)._rpc = async (method: string, params?: Wire) => {
    calls.push({ method, params });
    return { decision: { decision_id: DECISION_ID, phase: "open" } };
  };
  return { handle: runtime.mobHandle() as any, calls };
}

function attestation(presentation: unknown) {
  return {
    ingress: "chat",
    subject: "U123",
    scope: "session-1",
    eventRef: "event-1",
    observedAtMs: SHOWN_AT_MS + 1,
    presentation,
  };
}

/** `build` throws a TypeError whose message begins with the member's path. */
function refused(build: () => unknown, path: string): void {
  assert.throws(build, (error: unknown) => {
    assert.ok(error instanceof TypeError, `not a TypeError: ${String(error)}`);
    assert.ok(
      error.message.startsWith(path),
      `"${error.message}" does not begin with "${path}"`,
    );
    return true;
  });
}

// -- The record path is unchanged ---------------------------------------------

it("a record is sent as it is through both calls", async () => {
  // A record is not checked, not converted and not reordered. It leaves as
  // it was given with a member the SDK does not know, an audience kind it
  // does not know, a null link, and with every value the typed form would
  // refuse: a text that is no digest, a part size of 0, an empty channel, a
  // negative time and parts that are no list. The gateway alone reads a
  // record. The members are given in an order that is neither the typed
  // form's nor alphabetical.
  const raw = {
    message_ref: "message-1",
    audience: { kind: "future" },
    extra: "keep",
    link: null,
    subject_digest: "not a digest",
    max_part_bytes: 0,
    channel_ref: "",
    at_ms: -1,
    parts_shown: "none",
  };
  const given = JSON.stringify(raw);
  const { handle, calls } = mockHandle();
  await handle.decisionsPresent(DECISION_ID, raw);
  await handle.decisionsDecide(DECISION_ID, {
    approve: true,
    presentedDigest: DIGEST,
    attestation: attestation(raw),
  });
  assert.equal(calls[0].method, "meta/decisions/present");
  assert.deepEqual(Object.keys(calls[0].params ?? {}), ["decision_id", "presentation"]);
  // Equal as text: the same members with the same values in the same order.
  assert.equal(JSON.stringify(calls[0].params?.presentation), given);
  assert.equal(JSON.stringify((calls[1].params?.attestation as Wire).presentation), given);
  // The caller's record is as it was.
  assert.equal(JSON.stringify(raw), given);
});

it("an attestation's null presentation is sent as null, as before", async () => {
  // Only an absent presentation is left out of the request.
  const { handle, calls } = mockHandle();
  await handle.decisionsDecide(DECISION_ID, {
    approve: true,
    presentedDigest: DIGEST,
    attestation: attestation(null),
  });
  const sent = calls[0].params?.attestation as Wire;
  assert.equal("presentation" in sent, true);
  assert.equal(sent.presentation, null);

  const absent = mockHandle();
  await absent.handle.decisionsDecide(DECISION_ID, {
    approve: true,
    presentedDigest: DIGEST,
    attestation: attestation(undefined),
  });
  assert.equal("presentation" in (absent.calls[0].params?.attestation as Wire), false);
});

// -- The typed form -----------------------------------------------------------

it("the typed presentation is exported from the package and the module", () => {
  presentationType();
});

for (const audience of ["approver", "reviewer"]) {
  for (const partSize of [false, true]) {
    for (const link of [false, true]) {
      it(`a typed presentation sends the exact request object: ${audience}, part size=${partSize}, link=${link}`, async () => {
        const Presentation = presentationType();
        const value = new Presentation(input(audience, partSize, link));
        const wire = expectedWire(audience, partSize, link);
        assert.deepEqual(value.toDict(), wire);
        const { handle, calls } = mockHandle();
        await handle.decisionsPresent(DECISION_ID, value);
        await handle.decisionsDecide(DECISION_ID, {
          approve: false,
          presentedDigest: DIGEST,
          reason: "reviewed",
          attestation: attestation(value),
        });
        assert.deepEqual(calls, [
          {
            method: "meta/decisions/present",
            params: { decision_id: DECISION_ID, presentation: wire },
          },
          {
            method: "meta/decisions/decide",
            params: {
              decision_id: DECISION_ID,
              approve: false,
              presented_digest: DIGEST,
              reason: "reviewed",
              attestation: {
                ingress: "chat",
                subject: "U123",
                scope: "session-1",
                event_ref: "event-1",
                observed_at_ms: SHOWN_AT_MS + 1,
                presentation: wire,
              },
            },
          },
        ]);
        // The same request object given as a record sends the same two calls.
        const record = mockHandle();
        await record.handle.decisionsPresent(DECISION_ID, wire);
        await record.handle.decisionsDecide(DECISION_ID, {
          approve: false,
          presentedDigest: DIGEST,
          reason: "reviewed",
          attestation: attestation(wire),
        });
        assert.deepEqual(record.calls, calls);
      });
    }
  }
}

it("a typed presentation is the same JSON text from both SDKs", async () => {
  const Presentation = presentationType();
  const value = new Presentation(input("approver", true, true));
  assert.equal(JSON.stringify(value.toDict()), SAME_IN_BOTH_SDKS);
  const { handle, calls } = mockHandle();
  await handle.decisionsPresent(DECISION_ID, value);
  await handle.decisionsDecide(DECISION_ID, {
    approve: true,
    presentedDigest: DIGEST,
    attestation: attestation(value),
  });
  assert.equal(JSON.stringify(calls[0].params?.presentation), SAME_IN_BOTH_SDKS);
  assert.equal(
    JSON.stringify((calls[1].params?.attestation as Wire).presentation),
    SAME_IN_BOTH_SDKS,
  );
});

it("omitted and null options send the same object, and neither side shares state", () => {
  const Presentation = presentationType();
  const original = input();
  const value = new Presentation(original);
  const nulls = new Presentation({ ...original, maxPartBytes: null, link: null });
  const first = value.toDict();
  assert.equal("max_part_bytes" in first, false);
  assert.equal("link" in first, false);
  // What `toDict` returned is the caller's: changing it changes nothing.
  (first.parts_shown as Wire[])[0].part_digest = "changed-output";
  (first.audience as Wire).approver_id = "changed-output";
  assert.deepEqual(value.toDict(), expectedWire());
  assert.deepEqual(nulls.toDict(), expectedWire());
  // What was given is read, never changed or kept.
  assert.deepEqual(original, input());
  (original.partsShown as Wire[])[0].partDigest = OTHER_DIGEST;
  (original.audience as Wire).approverId = "changed-input";
  assert.deepEqual(value.toDict(), expectedWire());
});

it("a built presentation cannot be changed", () => {
  // "Checked when it is built" holds because nothing of a built value can be
  // assigned afterwards: the instance and everything it keeps are frozen, at
  // every depth.
  const Presentation = presentationType();
  const value = new Presentation(input("approver", true, true));
  const before = JSON.stringify(value.toDict());
  const seen = new Set<unknown>();
  const frozenAllTheWayDown = (item: unknown): boolean => {
    if (item === null || typeof item !== "object" || seen.has(item)) return true;
    seen.add(item);
    return (
      Object.isFrozen(item) &&
      Reflect.ownKeys(item as object).every((key) =>
        frozenAllTheWayDown((item as Record<PropertyKey, unknown>)[key]),
      )
    );
  };
  assert.equal(frozenAllTheWayDown(value), true);
  for (const key of Reflect.ownKeys(value as object)) {
    assert.throws(() => {
      (value as unknown as Record<PropertyKey, unknown>)[key] = {};
    }, TypeError);
  }
  assert.throws(() => {
    (value as unknown as Wire).extra = 1;
  }, TypeError);
  assert.equal(JSON.stringify(value.toDict()), before);
});

// -- Shape and types, refused when the value is built -------------------------

const malformed: [string, unknown, string][] = [
  ["audience", {}, "audience.kind"],
  ["audience", null, "audience"],
  ["audience", "approver", "audience"],
  ["audience", { kind: "future", reviewer: REVIEWER }, "audience.kind"],
  ["audience", { kind: "approver" }, "audience.approverId"],
  ["audience", { kind: "approver", approverId: 7 }, "audience.approverId"],
  ["audience", { kind: "approver", approverId: "a", reviewer: "r" }, "audience.reviewer"],
  ["audience", { kind: "reviewer" }, "audience.reviewer"],
  ["audience", { kind: "reviewer", reviewer: false }, "audience.reviewer"],
  ["audience", { kind: "reviewer", reviewer: "r", approverId: "a" }, "audience.approverId"],
  ["partsShown", "parts", "partsShown"],
  ["partsShown", null, "partsShown"],
  ["partsShown", [null], "partsShown[0]"],
  ["partsShown", [{ index: 0, count: 1 }], "partsShown[0].partDigest"],
  ["partsShown", [{ index: 0, count: 1, partDigest: 7 }], "partsShown[0].partDigest"],
  ["partsShown", [{ index: "0", count: 1, partDigest: DIGEST }], "partsShown[0].index"],
  [
    "partsShown",
    [
      { index: 0, count: 2, partDigest: DIGEST },
      { index: 1, count: 2, partDigest: DIGEST, extra: 1 },
    ],
    "partsShown[1].extra",
  ],
  ["link", "document:1", "link"],
  ["link", { reference: "r" }, "link.servedDigest"],
  ["link", { servedDigest: DIGEST }, "link.reference"],
  ["link", { reference: "r", servedDigest: [] }, "link.servedDigest"],
  ["link", { reference: "r", servedDigest: DIGEST, extra: 1 }, "link.extra"],
  ["subjectDigest", 4, "subjectDigest"],
  ["channelRef", null, "channelRef"],
  ["messageRef", [], "messageRef"],
  ["atMs", true, "atMs"],
  ["atMs", "1", "atMs"],
  ["atMs", 1.5, "atMs"],
  ["atMs", NaN, "atMs"],
  ["atMs", Infinity, "atMs"],
  ["atMs", -1, "atMs"],
  ["maxPartBytes", true, "maxPartBytes"],
  ["maxPartBytes", 1.5, "maxPartBytes"],
  ["maxPartBytes", -1, "maxPartBytes"],
  ["maxPartBytes", 2 ** 32, "maxPartBytes"],
  ["extra", "a closed request", "extra"],
  // A hole of a sparse array is a position too. It is refused where it
  // stands: it is not passed over, and so it is never sent as null.
  ["partsShown", new Array(1), "partsShown[0] must be an object"],
  [
    "partsShown",
    Object.assign(new Array(3), {
      0: { index: 0, count: 3, partDigest: DIGEST },
      2: { index: 2, count: 3, partDigest: DIGEST },
    }),
    "partsShown[1] must be an object",
  ],
];
for (const [index, [member, value, path]] of malformed.entries()) {
  it(`a typed presentation refuses malformed case ${index}: ${path}`, () => {
    const Presentation = presentationType();
    refused(() => new Presentation({ ...input(), [member]: value }), path);
  });
}

it("a typed presentation is built from an object", () => {
  const Presentation = presentationType();
  for (const value of [null, undefined, "presentation", [input()]]) {
    refused(() => new Presentation(value as unknown as Wire), "presentation");
  }
});

for (const member of ["audience", "subjectDigest", "partsShown", "channelRef", "messageRef", "atMs"]) {
  it(`a typed presentation requires ${member}`, () => {
    const Presentation = presentationType();
    const missing = input();
    delete missing[member];
    refused(() => new Presentation(missing), member);
  });
}

for (const member of ["index", "count"]) {
  for (const value of [true, -1, 1.5, 2 ** 32]) {
    it(`a part's ${member} is an unsigned 32-bit integer: ${String(value)}`, () => {
      const Presentation = presentationType();
      refused(
        () =>
          new Presentation({
            ...input(),
            partsShown: [{ index: 0, count: 1, partDigest: DIGEST, [member]: value }],
          }),
        `partsShown[0].${member}`,
      );
    });
  }
}

it("the widest integers the typed form carries are accepted", () => {
  const Presentation = presentationType();
  const wire = new Presentation({
    ...input(),
    atMs: Number.MAX_SAFE_INTEGER,
    maxPartBytes: 2 ** 32 - 1,
    partsShown: [{ index: 2 ** 32 - 1, count: 2 ** 32 - 1, partDigest: DIGEST }],
  }).toDict();
  assert.equal(wire.at_ms, Number.MAX_SAFE_INTEGER);
  assert.equal(wire.max_part_bytes, 2 ** 32 - 1);
  assert.deepEqual(wire.parts_shown, [
    { index: 2 ** 32 - 1, count: 2 ** 32 - 1, part_digest: DIGEST },
  ]);
});

it("atMs stops at Number.MAX_SAFE_INTEGER: the bound of a JavaScript number, not a rule of the gateway", () => {
  // The gateway carries the time as an unsigned 64-bit integer. A JavaScript
  // number holds whole numbers exactly only up to 2^53 - 1, so a later time
  // cannot be given as a number at all: this is what the number type can
  // represent, not a rule stricter than the gateway's. The Python form takes
  // the gateway's whole range.
  const Presentation = presentationType();
  assert.equal(Number.MAX_SAFE_INTEGER, 2 ** 53 - 1);
  refused(() => new Presentation({ ...input(), atMs: Number.MAX_SAFE_INTEGER + 1 }), "atMs ");
  refused(() => new Presentation({ ...input(), atMs: 2 ** 64 }), "atMs ");
  assert.equal(
    new Presentation({ ...input(), atMs: Number.MAX_SAFE_INTEGER }).toDict().at_ms,
    2 ** 53 - 1,
  );
});

// -- The three value rules, refused when the value is built -------------------

const NOT_A_DIGEST = [
  "",
  "sha256:",
  `sha256:${"b".repeat(63)}`,
  `sha256:${"b".repeat(65)}`,
  `sha256:${"B".repeat(64)}`,
  `sha256:${"g".repeat(64)}`,
  "b".repeat(64),
  `sha512:${"b".repeat(64)}`,
  ` sha256:${"b".repeat(64)}`,
  `sha256:${"b".repeat(64)}\n`,
  // What a looser reading of "hex digit" lets through: a digit that is not
  // ASCII (U+0661, ARABIC-INDIC DIGIT ONE), an underscore, a sign.
  `sha256:${"b".repeat(63)}\u0661`,
  `sha256:${"b".repeat(62)}_b`,
  `sha256:+${"b".repeat(63)}`,
  "gateway-validates-digests",
];
for (const [index, text] of NOT_A_DIGEST.entries()) {
  it(`a digest is "sha256:" and 64 lowercase hex digits: case ${index}`, () => {
    const Presentation = presentationType();
    refused(() => new Presentation({ ...input(), subjectDigest: text }), "subjectDigest ");
    refused(
      () =>
        new Presentation({
          ...input(),
          partsShown: [
            { index: 0, count: 2, partDigest: DIGEST },
            { index: 1, count: 2, partDigest: text },
          ],
        }),
      "partsShown[1].partDigest ",
    );
    refused(
      () =>
        new Presentation({ ...input(), link: { reference: "document:1", servedDigest: text } }),
      "link.servedDigest ",
    );
  });
}

for (const text of [DIGEST, OTHER_DIGEST, `sha256:${"0".repeat(64)}`, `sha256:${"f".repeat(64)}`]) {
  it(`a well formed digest is accepted whatever it names: ${text.slice(0, 15)}`, () => {
    // Whether a digest is the held rendering's is the gateway's to say.
    const wire = new (presentationType())({
      ...input(),
      subjectDigest: text,
      partsShown: [{ index: 0, count: 1, partDigest: text }],
      link: { reference: "document:1", servedDigest: text },
    }).toDict();
    assert.equal(wire.subject_digest, text);
    assert.deepEqual(wire.parts_shown, [{ index: 0, count: 1, part_digest: text }]);
    assert.deepEqual(wire.link, { reference: "document:1", served_digest: text });
  });
}

it("the five texts are not empty", () => {
  const Presentation = presentationType();
  const cases: [Wire, string][] = [
    [{ audience: { kind: "approver", approverId: "" } }, "audience.approverId "],
    [{ audience: { kind: "reviewer", reviewer: "" } }, "audience.reviewer "],
    [{ link: { reference: "", servedDigest: DIGEST } }, "link.reference "],
    [{ channelRef: "" }, "channelRef "],
    [{ messageRef: "" }, "messageRef "],
  ];
  for (const [change, path] of cases) {
    refused(() => new Presentation({ ...input(), ...change }), path);
  }
});

it("a text of one character is accepted", () => {
  const Presentation = presentationType();
  const wire = new Presentation({
    audience: { kind: "approver", approverId: "a" },
    subjectDigest: DIGEST,
    partsShown: [],
    channelRef: "c",
    messageRef: "m",
    atMs: SHOWN_AT_MS,
    link: { reference: "r", servedDigest: DIGEST },
  }).toDict();
  assert.deepEqual(wire.audience, { kind: "approver", approver_id: "a" });
  assert.deepEqual([wire.channel_ref, wire.message_ref], ["c", "m"]);
  assert.deepEqual(wire.link, { reference: "r", served_digest: DIGEST });
  const reviewer = new Presentation({
    ...input(),
    audience: { kind: "reviewer", reviewer: "r" },
  }).toDict();
  assert.deepEqual(reviewer.audience, { kind: "reviewer", reviewer: "r" });
});

it("a text of spaces only is not empty and is sent as given", () => {
  // "Not empty" is not "not blank". The gateway takes a space as a channel,
  // a message and a link's reference, so the typed form builds it and sends
  // it untrimmed. It builds a space as an approver id and as a reviewer too:
  // the gateway refuses those two by rules of its own.
  const Presentation = presentationType();
  const wire = new Presentation({
    audience: { kind: "approver", approverId: " " },
    subjectDigest: DIGEST,
    partsShown: [],
    channelRef: " ",
    messageRef: "  ",
    atMs: SHOWN_AT_MS,
    link: { reference: " ", servedDigest: DIGEST },
  }).toDict();
  assert.deepEqual(wire.audience, { kind: "approver", approver_id: " " });
  assert.deepEqual([wire.channel_ref, wire.message_ref], [" ", "  "]);
  assert.deepEqual(wire.link, { reference: " ", served_digest: DIGEST });
  const reviewer = new Presentation({
    ...input(),
    audience: { kind: "reviewer", reviewer: " " },
  }).toDict();
  assert.deepEqual(reviewer.audience, { kind: "reviewer", reviewer: " " });
});

it("a part size is at least one", () => {
  const Presentation = presentationType();
  refused(() => new Presentation({ ...input(), maxPartBytes: 0 }), "maxPartBytes ");
  assert.equal(new Presentation({ ...input(), maxPartBytes: 1 }).toDict().max_part_bytes, 1);
  assert.equal("max_part_bytes" in new Presentation(input()).toDict(), false);
});

it("what only the gateway can say is not refused when the value is built", () => {
  // The typed form mirrors the three rules above and no other. A reference
  // past the gateway's byte limit or with a control character, an approver
  // id with a space, a reviewer that is no principal key, a time of 0, a
  // part outside its own count and a presentation that shows nothing all
  // build: the gateway refuses each of them, in its own words.
  const Presentation = presentationType();
  const wire = new Presentation({
    audience: { kind: "approver", approverId: "team owners" },
    subjectDigest: DIGEST,
    partsShown: [{ index: 5, count: 2, partDigest: DIGEST }],
    channelRef: "c".repeat(2000),
    messageRef: "line one\nline two",
    atMs: 0,
  }).toDict();
  assert.deepEqual(wire.audience, { kind: "approver", approver_id: "team owners" });
  assert.deepEqual(wire.parts_shown, [{ index: 5, count: 2, part_digest: DIGEST }]);
  assert.equal((wire.channel_ref as string).length, 2000);
  assert.equal(wire.message_ref, "line one\nline two");
  assert.equal(wire.at_ms, 0);
  const reviewer = new Presentation({
    ...input(),
    audience: { kind: "reviewer", reviewer: "not a principal key" },
  }).toDict();
  assert.deepEqual(reviewer.audience, { kind: "reviewer", reviewer: "not a principal key" });
  const nothingShown = new Presentation({ ...input(), partsShown: [] }).toDict();
  assert.deepEqual(nothingShown.parts_shown, []);
  assert.equal("link" in nothingShown, false);
});

// -- From the answer of a rendering read --------------------------------------

it("fromRendering carries the digest, the part size and the parts over", async () => {
  const parts = [
    { index: 0, count: 2, part_digest: DIGEST },
    { index: 1, count: 2, part_digest: OTHER_DIGEST },
  ];
  const answer = renderingAnswer({ maxPartBytes: 8, parts });
  const value = fromRendering(answer, shown());
  const wire = {
    audience: { kind: "approver", approver_id: "team:owners" },
    subject_digest: DIGEST,
    max_part_bytes: 8,
    parts_shown: [
      { index: 0, count: 2, part_digest: DIGEST },
      { index: 1, count: 2, part_digest: OTHER_DIGEST },
    ],
    channel_ref: "chat:owners",
    message_ref: "message-1",
    at_ms: SHOWN_AT_MS,
  };
  assert.deepEqual(value.toDict(), wire);
  // The answer is read, never changed or kept.
  parts[0].part_digest = OTHER_DIGEST;
  assert.deepEqual(value.toDict(), wire);

  const { handle, calls } = mockHandle();
  await handle.decisionsPresent(DECISION_ID, value);
  await handle.decisionsDecide(DECISION_ID, {
    approve: true,
    presentedDigest: DIGEST,
    attestation: attestation(value),
  });
  assert.deepEqual(calls[0], {
    method: "meta/decisions/present",
    params: { decision_id: DECISION_ID, presentation: wire },
  });
  assert.deepEqual((calls[1].params?.attestation as Wire).presentation, wire);
});

it("fromRendering of an answer read as one part names no part size", () => {
  assert.deepEqual(fromRendering(renderingAnswer(), shown()).toDict(), expectedWire());
  // A null part size reads as none, as an absent one does.
  const withNull = { ...renderingAnswer(), max_part_bytes: null };
  assert.deepEqual(fromRendering(withNull, shown()).toDict(), expectedWire());
});

it("fromRendering takes the link a host showed beside the text", () => {
  const value = fromRendering(
    renderingAnswer(),
    shown({ link: { reference: "document:1", servedDigest: DIGEST } }),
  );
  assert.deepEqual(value.toDict(), expectedWire("approver", false, true));
});

it("fromRendering takes no digest, parts or part size beside the answer", () => {
  // The three come from the answer alone, so that they cannot disagree with
  // what was read: a part size that differs from the one the parts were read
  // with cannot be given. Each value here is one the constructor takes, so
  // the refusal is of the member, not of its value.
  const Presentation = presentationType();
  const beside: Wire = {
    subjectDigest: OTHER_DIGEST,
    partsShown: [{ index: 0, count: 1, partDigest: DIGEST }],
    maxPartBytes: 16,
  };
  new Presentation(shown(beside));
  for (const member of Object.keys(beside)) {
    refused(
      () => fromRendering(renderingAnswer({ maxPartBytes: 8 }), shown({ [member]: beside[member] })),
      `${member} `,
    );
  }
});

it("fromRendering does not guess parts an answer does not hold", () => {
  // An answer without parts builds a presentation that shows none. The SDK
  // adds nothing: whether that counts is the gateway's to say.
  const wire = fromRendering(renderingAnswer({ parts: [] }), shown()).toDict();
  assert.deepEqual(wire.parts_shown, []);
  assert.equal("link" in wire, false);
});

it("fromRendering reads past a member it does not know", () => {
  // The rendering answer's shape is the gateway's to grow.
  const answer = renderingAnswer({
    parts: [{ index: 0, count: 1, part_digest: DIGEST, byte_length: 16 }],
  });
  answer.rendered_at_ms = 7;
  assert.deepEqual(fromRendering(answer, shown()).toDict(), expectedWire());
});

const notARendering: [unknown, string][] = [
  ["a rendering", "rendering "],
  [null, "rendering "],
  [undefined, "rendering "],
  [[], "rendering "],
  [{ parts: [] }, "rendering.subject_digest "],
  [{ subject_digest: 7, parts: [] }, "rendering.subject_digest "],
  [{ subject_digest: "sha256:1", parts: [] }, "rendering.subject_digest "],
  [{ subject_digest: DIGEST }, "rendering.parts "],
  [{ subject_digest: DIGEST, parts: {} }, "rendering.parts "],
  [{ subject_digest: DIGEST, parts: "parts" }, "rendering.parts "],
  [{ subject_digest: DIGEST, parts: ["part"] }, "rendering.parts[0] "],
  [
    { subject_digest: DIGEST, parts: [{ index: 0, count: 1 }] },
    "rendering.parts[0].part_digest ",
  ],
  [
    {
      subject_digest: DIGEST,
      parts: [
        { index: 0, count: 2, part_digest: DIGEST },
        { index: 1, count: 2, part_digest: "sha256:1" },
      ],
    },
    "rendering.parts[1].part_digest ",
  ],
  [
    { subject_digest: DIGEST, parts: [{ index: "0", count: 1, part_digest: DIGEST }] },
    "rendering.parts[0].index ",
  ],
  [{ subject_digest: DIGEST, parts: [], max_part_bytes: "8" }, "rendering.max_part_bytes "],
  [{ subject_digest: DIGEST, parts: [], max_part_bytes: 0 }, "rendering.max_part_bytes "],
  // A hole among the answer's parts is refused where it stands, under the
  // answer's own name.
  [{ subject_digest: DIGEST, parts: new Array(1) }, "rendering.parts[0] must be an object"],
  [
    {
      subject_digest: DIGEST,
      parts: Object.assign(new Array(3), {
        0: { index: 0, count: 3, part_digest: DIGEST },
        2: { index: 2, count: 3, part_digest: DIGEST },
      }),
    },
    "rendering.parts[1] must be an object",
  ],
];
for (const [index, [answer, path]] of notARendering.entries()) {
  it(`fromRendering refuses what is not a rendering answer: case ${index}`, () => {
    refused(() => fromRendering(answer, shown()), path);
  });
}

it("fromRendering checks what the host adds as the constructor does", () => {
  refused(
    () => fromRendering(renderingAnswer(), shown({ audience: { kind: "approver" } })),
    "audience.approverId ",
  );
  refused(() => fromRendering(renderingAnswer(), shown({ channelRef: "" })), "channelRef ");
  refused(() => fromRendering(renderingAnswer(), shown({ extra: 1 })), "extra ");
  refused(() => fromRendering(renderingAnswer(), null as unknown as Wire), "shown ");
});
