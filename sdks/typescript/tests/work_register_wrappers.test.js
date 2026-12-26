/**
 * The responsibility register's read on the TypeScript SDK:
 * `workgraph/register/read` sends the exact RPC literal with one snake_case
 * name and reads the answer checked.
 *
 * The read is made for the party the host bound on the server; a server
 * whose host bound none (a plain `rkat-rpc`) refuses `actor_required`, and a
 * responsibility the party takes no part in is refused
 * `responsibility_not_found`. The roles, the states of a responsibility, a
 * proposal and a ruling, a ruling's verdict, a party's `kind` and a
 * refusal's `code` are closed: a value this SDK does not know fails the read
 * (`INVALID_RESPONSE`). The source of a decision grant and where an actor's
 * party was bound from are kept as the server sent them. A keyed write
 * returns a receipt for the exact request or the conflicting key's step.
 */

import { describe, it } from "node:test";
import { createHash } from "node:crypto";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  MeerkatClient,
  MeerkatError,
  WORK_DECISION_CERTAINTIES,
  WORK_DECISION_DURATIONS,
  WORK_DECISION_STRENGTHS,
  WORK_PARTICIPANT_ROLES,
  WORK_PROPOSAL_STATES,
  WORK_REGISTER_REFUSAL_CODES,
  WORK_REGISTER_ROLES,
  WORK_REGISTER_STEPS,
  WORK_RESPONSIBILITY_STATES,
  WORK_RULING_STATES,
  WORK_VERDICTS,
  decisionTraceById,
  operativeWorkRulings,
  parseWorkRegisterReadback,
  parseWorkRegisterRefusal,
  workRegisterRefusal,
  workRulingById,
} from "../dist/index.js";

const INCARNATION = "0190a7c8-1111-4222-8333-444455556666";
const WORK_ID = "work_01a22f26-03b3-7462-bdbc-90f00ab7efd4";
const CHILD_WORK_ID = "work_01a22f26-03b5-7b0c-9f3d-2f1c5a7e9b10";
const RESPONSIBILITY_ID = "resp_01a22f26-03b4-708c-980b-9eb8ff77b8ee";
const PARENT_RESPONSIBILITY_ID = "resp_01a22f26-03b2-7c1e-8a4d-6b0f3e5d7c92";
const CHILD_RESPONSIBILITY_ID = "resp_01a22f26-03b5-7b0c-9f3d-2f1c6c8d0e21";
const FIRST_PROPOSAL_ID = "proposal_01a22f26-03b4-708c-980b-9eb965b9ebee";
const SECOND_PROPOSAL_ID = "proposal_01a22f26-03b4-708c-980b-9ebb225e7c32";
const FIRST_RULING_ID = "ruling_01a22f26-03b4-708c-980b-9eba72063ce7";
const SECOND_RULING_ID = "ruling_01a22f26-03b4-708c-980b-9ebc9348c3c8";

// What the server says with the two refusals the read answers.
const ACTOR_REQUIRED_TEXT = "a register input needs the actor the host bound";
const NOT_FOUND_TEXT = "no such responsibility for this caller";

const WIRE_TYPES = JSON.parse(
  readFileSync(
    fileURLToPath(new URL("../../../artifacts/schemas/wire-types.json", import.meta.url)),
    "utf8",
  ),
);

function member(name, generation) {
  return {
    key: { id: `mob/alpha/agent/${name}`, kind: "agent" },
    kind: "local",
    seat: { member_generation: generation, mob_incarnation: INCARNATION },
  };
}

function actor(name, generation) {
  return { party: member(name, generation), source: "mob_member" };
}

function grant() {
  return {
    reference: "grant-release-chair",
    source: { kind: "host_declaration", reference: "mob-definition/alpha" },
  };
}

/**
 * A readback as the server wrote it for the responsible party (`liaison`):
 * the chair, the decider the host bound, ruled twice, and its second ruling
 * replaced the first. Nothing was delegated, and the server leaves out an
 * empty list, so there is no `delegated`.
 */
function readback() {
  return {
    operative: [
      {
        ruling: {
          affects: [WORK_ID],
          decider: actor("chair", 5),
          exceptions: [{ text: "The notes may follow on Tuesday." }],
          grant: grant(),
          id: SECOND_RULING_ID,
          proposal: SECOND_PROPOSAL_ID,
          responsibility: RESPONSIBILITY_ID,
          ruled_at: "2026-12-01T01:09:10.196887837Z",
          scope: ["release.cut"],
          state: "operative",
          statement: "Cut on Monday.",
          supersedes: FIRST_RULING_ID,
          verdict: "approved",
        },
      },
    ],
    proposals: [
      {
        affects: [WORK_ID],
        created_at: "2026-12-01T01:09:10.196706305Z",
        id: FIRST_PROPOSAL_ID,
        proposer: actor("liaison", 3),
        proposer_role: "responsible",
        question: "Cut on Friday?",
        responsibility: RESPONSIBILITY_ID,
        ruling: FIRST_RULING_ID,
        scope: ["release.cut"],
        state: "ruled",
      },
      {
        affects: [WORK_ID],
        created_at: "2026-12-01T01:09:10.196849820Z",
        id: SECOND_PROPOSAL_ID,
        proposer: actor("liaison", 3),
        proposer_role: "responsible",
        question: "Cut on Monday instead?",
        responsibility: RESPONSIBILITY_ID,
        ruling: SECOND_RULING_ID,
        scope: ["release.cut"],
        state: "ruled",
      },
    ],
    reader_role: "responsible",
    responsibility: {
      created_at: "2026-12-01T01:09:10.196410361Z",
      decider: {
        at: "2026-12-01T01:09:10.196643240Z",
        bound_by: actor("liaison", 3),
        grant: grant(),
        party: member("chair", 5),
        scope: ["release.cut"],
      },
      id: RESPONSIBILITY_ID,
      namespace: "default",
      participants: [
        {
          at: "2026-12-01T01:09:10.196534016Z",
          named_by: actor("liaison", 3),
          party: member("reviewer", 1),
          role: "consulted",
        },
      ],
      realm_id: "realm-a",
      responsible: member("liaison", 3),
      state: "held",
      updated_at: "2026-12-01T01:09:10.196887837Z",
      version: 7,
      work: WORK_ID,
    },
    superseded: [
      {
        ruling: {
          affects: [WORK_ID],
          decider: actor("chair", 5),
          exceptions: [{ text: "Not while the audit is open." }],
          grant: grant(),
          id: FIRST_RULING_ID,
          proposal: FIRST_PROPOSAL_ID,
          responsibility: RESPONSIBILITY_ID,
          ruled_at: "2026-12-01T01:09:10.196788178Z",
          scope: ["release.cut"],
          state: "superseded",
          statement: "Cut on Friday.",
          superseded_by: SECOND_RULING_ID,
          verdict: "approved",
        },
      },
    ],
  };
}

/**
 * The readback with every part the schema names and the base document has
 * none of: a delegation, a ruling made on the responsibility above (it
 * carries `inherited_from` beside `ruling`), an open proposal with an
 * answer, an exception about one work item, the party that delegated the
 * responsibility, its parent and an earlier responsible party.
 */
function fullerReadback() {
  const document = readback();
  document.delegated = [
    {
      responsibility: CHILD_RESPONSIBILITY_ID,
      responsible: member("reviewer", 1),
      work: CHILD_WORK_ID,
    },
  ];
  const inherited = structuredClone(document.operative[0]);
  inherited.inherited_from = PARENT_RESPONSIBILITY_ID;
  inherited.ruling.responsibility = PARENT_RESPONSIBILITY_ID;
  inherited.ruling.exceptions = [
    { text: "The child item ships a day later.", work: CHILD_WORK_ID },
  ];
  delete inherited.ruling.supersedes;
  document.operative.push(inherited);
  document.proposals.push({
    affects: [WORK_ID],
    answers: [
      {
        at: "2026-12-01T01:10:00Z",
        by: actor("reviewer", 1),
        role: "consulted",
        text: "Tuesday suits the reviewers.",
      },
    ],
    created_at: "2026-12-01T01:09:30Z",
    id: "proposal_01a22f26-03b6-7d2e-8c11-0a9b8c7d6e5f",
    proposer: actor("reviewer", 1),
    proposer_role: "consulted",
    question: "Move the notes to Tuesday?",
    responsibility: RESPONSIBILITY_ID,
    scope: ["release.cut"],
    state: "open",
  });
  document.responsibility.parent = PARENT_RESPONSIBILITY_ID;
  document.responsibility.delegated_by = actor("director", 2);
  document.responsibility.predecessors = [
    { party: member("liaison", 2), until: "2026-11-30T09:00:00Z" },
  ];
  return document;
}

function altered(document, path, value) {
  let target = document;
  for (const step of path.slice(0, -1)) target = target[step];
  target[path.at(-1)] = value;
  return document;
}

function fakeClient(results) {
  const client = new MeerkatClient();
  const calls = [];
  client.request = async (method, params) => {
    calls.push([method, params]);
    const result = results[method];
    if (result instanceof Error) throw result;
    return structuredClone(result);
  };
  return { client, calls };
}

function invalidResponse(error) {
  assert.ok(error instanceof MeerkatError, String(error));
  assert.equal(error.code, "INVALID_RESPONSE");
  return true;
}

function consts(schema) {
  return schema.oneOf.map((variant) => variant.const);
}

describe("the register read", () => {
  it("sends the one name and reads the readback", async () => {
    const { client, calls } = fakeClient({ "workgraph/register/read": readback() });

    const byId = await client.readWorkGraphRegister({ responsibilityId: RESPONSIBILITY_ID });
    const byWork = await client.readWorkGraphRegister({ workId: WORK_ID });

    assert.deepEqual(calls, [
      ["workgraph/register/read", { responsibility_id: RESPONSIBILITY_ID }],
      ["workgraph/register/read", { work_id: WORK_ID }],
    ]);
    // The readback keeps the wire shape.
    assert.deepEqual(byId, readback());
    assert.deepEqual(byWork, readback());
    assert.equal(byId.reader_role, "responsible");
    assert.equal(byId.responsibility.state, "held");
    assert.equal(byId.responsibility.version, 7);
    assert.deepEqual(byId.responsibility.responsible, member("liaison", 3));
    assert.deepEqual(byId.responsibility.decider.party, member("chair", 5));
    assert.equal(byId.responsibility.participants[0].role, "consulted");
    assert.equal(byId.operative[0].ruling.state, "operative");
    assert.equal(byId.operative[0].ruling.verdict, "approved");
    assert.equal(byId.operative[0].ruling.supersedes, FIRST_RULING_ID);
    assert.deepEqual(byId.operative[0].ruling.exceptions, [
      { text: "The notes may follow on Tuesday." },
    ]);
    assert.equal(byId.superseded[0].ruling.state, "superseded");
    assert.equal(byId.superseded[0].ruling.superseded_by, SECOND_RULING_ID);
    assert.deepEqual(
      byId.proposals.map((proposal) => [proposal.id, proposal.state, proposal.ruling]),
      [
        [FIRST_PROPOSAL_ID, "ruled", FIRST_RULING_ID],
        [SECOND_PROPOSAL_ID, "ruled", SECOND_RULING_ID],
      ],
    );
    // The server left out the empty list.
    assert.equal(byId.delegated, undefined);
  });

  it("keeps exact scope and inherited rejections in an action query", () => {
    const data = fullerReadback();
    Object.assign(data.operative[1].ruling, {
      verdict: "rejected",
      affects: [WORK_ID, CHILD_WORK_ID],
      scope: ["release.notes", "release.cut"],
    });
    const snapshot = parseWorkRegisterReadback(data);
    const action = { work_id: WORK_ID, topic: "release.cut" };
    assert.deepEqual(operativeWorkRulings(snapshot, action), snapshot.operative);
    assert.deepEqual(operativeWorkRulings(snapshot, { ...action, work_id: CHILD_WORK_ID }), [
      snapshot.operative[1],
    ]);
    assert.deepEqual(operativeWorkRulings(snapshot, { ...action, topic: "release" }), []);
    delete data.operative;
    assert.deepEqual(operativeWorkRulings(parseWorkRegisterReadback(data), action), []);
  });

  it("looks up the original ruling with its actor, grant and terms at commit", () => {
    const data = readback();
    const original = data.superseded[0].ruling;
    original.decider = actor("chair", 4);
    original.grant.reference = "grant-previous-chair";
    const snapshot = parseWorkRegisterReadback(structuredClone(data));

    assert.deepEqual(workRulingById(snapshot, FIRST_RULING_ID), data.superseded[0]);
    assert.deepEqual(workRulingById(snapshot, SECOND_RULING_ID), data.operative[0]);
    assert.equal(workRulingById(snapshot, FIRST_RULING_ID + " "), undefined);
    delete snapshot.superseded;
    assert.equal(workRulingById(snapshot, FIRST_RULING_ID), undefined);
  });

  for (const state of ["operative", "superseded"]) {
    it(`keeps the origin and work-specific exception of an inherited ${state} rejection`, () => {
      const data = readback();
      data.responsibility.parent = PARENT_RESPONSIBILITY_ID;
      data.responsibility.delegated_by = actor("director", 2);
      delete data.proposals;
      for (const row of [data.superseded[0], data.operative[0]]) {
        row.inherited_from = PARENT_RESPONSIBILITY_ID;
        row.ruling.responsibility = PARENT_RESPONSIBILITY_ID;
        row.ruling.exceptions[0].work = WORK_ID;
      }
      const inherited = data[state][0];
      inherited.ruling.verdict = "rejected";
      inherited.ruling.statement = "Do not cut the release.";
      inherited.ruling.exceptions[0].text = "The notes may still ship.";
      const snapshot = parseWorkRegisterReadback(structuredClone(data));

      assert.deepEqual(workRulingById(snapshot, inherited.ruling.id), inherited);
    });
  }

  it("returns no ruling for duplicate IDs within or across lists", () => {
    const data = fullerReadback();
    assert.equal(workRulingById(parseWorkRegisterReadback(data), SECOND_RULING_ID), undefined);
    data.operative[1].ruling.id = FIRST_RULING_ID;
    assert.equal(workRulingById(parseWorkRegisterReadback(data), FIRST_RULING_ID), undefined);
    delete data.operative;
    data.superseded.push(structuredClone(data.superseded[0]));
    assert.equal(workRulingById(parseWorkRegisterReadback(data), FIRST_RULING_ID), undefined);
  });

  it("every part the schema names is read", () => {
    const read = parseWorkRegisterReadback(fullerReadback());

    assert.deepEqual(read, fullerReadback());
    assert.equal(read.delegated[0].work, CHILD_WORK_ID);
    assert.equal(read.operative[0].inherited_from, undefined);
    assert.equal(read.operative[1].inherited_from, PARENT_RESPONSIBILITY_ID);
    assert.equal(read.operative[1].ruling.exceptions[0].work, CHILD_WORK_ID);
    assert.equal(read.proposals[2].state, "open");
    assert.equal(read.proposals[2].ruling, undefined);
    assert.equal(read.proposals[2].answers[0].role, "consulted");
    assert.equal(read.responsibility.parent, PARENT_RESPONSIBILITY_ID);
    assert.deepEqual(read.responsibility.predecessors[0].party, member("liaison", 2));
  });

  it("a read that names both or neither is refused and sends nothing", async () => {
    const { client, calls } = fakeClient({ "workgraph/register/read": readback() });

    for (const target of [
      {},
      { responsibilityId: RESPONSIBILITY_ID, workId: WORK_ID },
      { responsibilityId: undefined },
      { workId: null },
      undefined,
    ]) {
      await assert.rejects(client.readWorkGraphRegister(target), (error) => {
        assert.ok(error instanceof MeerkatError, String(error));
        assert.equal(error.code, "INVALID_ARGS");
        return true;
      });
    }
    assert.deepEqual(calls, []);
  });

  it("a refused read carries its typed refusal", async () => {
    // A plain rkat-rpc binds no party and refuses actor_required; a
    // responsibility the bound party takes no part in is refused
    // responsibility_not_found, exactly as one that does not exist.
    for (const [code, text] of [
      ["actor_required", ACTOR_REQUIRED_TEXT],
      ["responsibility_not_found", NOT_FOUND_TEXT],
    ]) {
      const refused = new MeerkatError("-32602", text, { work_register_refusal: { code } });
      const { client, calls } = fakeClient({ "workgraph/register/read": refused });

      await assert.rejects(client.readWorkGraphRegister({ workId: WORK_ID }), (error) => {
        assert.deepEqual(workRegisterRefusal(error), { code });
        return true;
      });
      assert.deepEqual(calls, [["workgraph/register/read", { work_id: WORK_ID }]]);
    }
  });
});

describe("decisionTraceById", () => {
  it("keeps the agent decision distinct from the discussion", () => {
    const data = readback();
    const original = data.superseded[0].ruling;
    original.reason = "The audit window closes before the weekend.";
    original.grant.source = { kind: "principal", key: { kind: "principal", id: "operator" } };
    data.proposals[0].answers = [{
      at: "2026-12-01T01:09:10.196750000Z",
      by: actor("reviewer", 1),
      role: "consulted",
      text: "I would wait until Monday.",
      interpretation: {
        quote: "Friday", strength: "request", certainty: "low",
        duration: "once", context: "The audit is still underway.",
      },
    }];
    const snapshot = parseWorkRegisterReadback(data);
    const trace = decisionTraceById(snapshot, FIRST_RULING_ID);
    assert.equal(trace.decision, snapshot.superseded[0]);
    assert.deepEqual(trace.decision.ruling.decider.party, member("chair", 5));
    assert.deepEqual(trace.decision.ruling.grant.source, original.grant.source);
    assert.equal(trace.decision.ruling.reason, original.reason);
    assert.equal(trace.proposal, snapshot.proposals[0]);
    assert.equal(trace.proposal.answers[0].interpretation.quote, "Friday");
    const current = decisionTraceById(snapshot, SECOND_RULING_ID);
    assert.equal(current.proposal, snapshot.proposals[1]);
    assert.equal(current.decision.ruling.reason, undefined);
  });

  for (const [path, value] of [
    [["operative", 0, "inherited_from"], PARENT_RESPONSIBILITY_ID],
    [["operative", 0, "ruling", "responsibility"], PARENT_RESPONSIBILITY_ID],
    [["proposals", 1, "responsibility"], PARENT_RESPONSIBILITY_ID],
    [["proposals", 1, "state"], "open"],
    [["proposals", 1, "ruling"], FIRST_RULING_ID],
    [["proposals", 0, "id"], SECOND_PROPOSAL_ID],
    [["proposals", 1, "id"], FIRST_PROPOSAL_ID],
    [["proposals"], undefined],
  ]) {
    it(`omits an unproven source when ${path.join(".")} changes`, () => {
      const snapshot = parseWorkRegisterReadback(altered(readback(), path, value));
      const trace = decisionTraceById(snapshot, SECOND_RULING_ID);
      assert.equal(trace.decision, snapshot.operative[0]);
      assert.equal(trace.proposal, undefined);
    });
  }

  it("requires a unique exact ruling", () => {
    const data = readback();
    data.superseded[0].ruling.id = SECOND_RULING_ID;
    const snapshot = parseWorkRegisterReadback(data);
    assert.equal(decisionTraceById(snapshot, FIRST_RULING_ID), undefined);
    assert.equal(decisionTraceById(snapshot, SECOND_RULING_ID), undefined);
  });
});

describe("participant interpretations and decider reasons", () => {
  const reading = {
    quote: "Move the notes to Tuesday",
    strength: "request",
    certainty: "medium",
    duration: "once",
    context: "  The reviewers meet on Tuesday.\nThe date varies each week.  ",
  };

  it("keeps the participant's own reading and each decider's original explanation", async () => {
    const data = fullerReadback();
    data.proposals[2].answers[0].interpretation = reading;
    data.superseded[0].ruling.reason = "Friday was the scheduled cut.";
    data.operative[0].ruling.reason = "  The audit runs through Friday.\nWait until Monday.  ";
    const { client } = fakeClient({ "workgraph/register/read": data });
    const snapshot = await client.readWorkGraphRegister({ responsibilityId: RESPONSIBILITY_ID });

    assert.deepEqual(snapshot.proposals[2], data.proposals[2]);
    assert.deepEqual(workRulingById(snapshot, FIRST_RULING_ID), data.superseded[0]);
    assert.equal(snapshot.operative[0].ruling.reason, data.operative[0].ruling.reason);
  });

  it("leaves both fields absent in an older readback", () => {
    const snapshot = parseWorkRegisterReadback(fullerReadback());
    assert.equal("interpretation" in snapshot.proposals[2].answers[0], false);
    assert.equal("reason" in snapshot.operative[0].ruling, false);
  });

  it("rejects missing fields, unknown values and quotes outside the proposal", () => {
    function assertInvalid(interpretation) {
      const data = fullerReadback();
      data.proposals[2].answers[0].interpretation = interpretation;
      assert.throws(() => parseWorkRegisterReadback(data), invalidResponse);
    }
    for (const key of Object.keys(reading)) {
      const partial = { ...reading };
      delete partial[key];
      assertInvalid(partial);
    }
    for (const bad of [
      [],
      "request",
      { ...reading, quote: "Tuesday suits the reviewers." },
      { ...reading, quote: " " },
      { ...reading, quote: 123 },
      { ...reading, strength: "optional" },
      { ...reading, certainty: "certain" },
      { ...reading, duration: "forever" },
      { ...reading, context: null },
      { ...reading, context: "\n" },
      { ...reading, verdict: "approved" },
    ]) {
      assertInvalid(bad);
    }
  });
});

describe("a readback with an unknown closed value fails the read", () => {
  // One row for each closed vocabulary, at each place the readback holds it.
  const rows = [
    ["reader role", ["reader_role"], "auditor"],
    ["participant role", ["responsibility", "participants", 0, "role"], "observer"],
    ["proposer role", ["proposals", 2, "proposer_role"], "auditor"],
    ["answer role", ["proposals", 2, "answers", 0, "role"], "auditor"],
    ["responsibility state", ["responsibility", "state"], "released"],
    ["proposal state", ["proposals", 0, "state"], "shelved"],
    ["operative ruling state", ["operative", 0, "ruling", "state"], "levitating"],
    ["superseded ruling state", ["superseded", 0, "ruling", "state"], "levitating"],
    ["ruling verdict", ["operative", 0, "ruling", "verdict"], "deferred"],
    ["responsible kind", ["responsibility", "responsible", "kind"], "stranger"],
    ["decider kind", ["responsibility", "decider", "party", "kind"], "stranger"],
    [
      "decider bound_by kind",
      ["responsibility", "decider", "bound_by", "party", "kind"],
      "stranger",
    ],
    ["participant kind", ["responsibility", "participants", 0, "party", "kind"], "stranger"],
    [
      "participant named_by kind",
      ["responsibility", "participants", 0, "named_by", "party", "kind"],
      "stranger",
    ],
    ["delegated_by kind", ["responsibility", "delegated_by", "party", "kind"], "stranger"],
    ["predecessor kind", ["responsibility", "predecessors", 0, "party", "kind"], "stranger"],
    ["ruling decider kind", ["operative", 0, "ruling", "decider", "party", "kind"], "stranger"],
    ["proposer kind", ["proposals", 0, "proposer", "party", "kind"], "stranger"],
    ["answer by kind", ["proposals", 2, "answers", 0, "by", "party", "kind"], "stranger"],
    ["delegated responsible kind", ["delegated", 0, "responsible", "kind"], "stranger"],
  ];
  for (const [name, path, value] of rows) {
    it(name, async () => {
      const document = altered(fullerReadback(), path, value);
      const { client } = fakeClient({ "workgraph/register/read": document });

      await assert.rejects(
        client.readWorkGraphRegister({ responsibilityId: RESPONSIBILITY_ID }),
        (error) => {
          invalidResponse(error);
          // The value was refused as one this SDK does not know, by name.
          assert.match(error.message, /unsupported/);
          assert.ok(error.message.includes(JSON.stringify(value)), error.message);
          return true;
        },
      );
    });
  }
});

describe("a ruling is held to the list it is in", () => {
  // A known state in the wrong list is as wrong as an unknown one: what
  // stands and what was replaced are never read as each other.
  const rows = [
    [
      "a superseded ruling listed as operative",
      (document) => (document.operative[0].ruling.state = "superseded"),
      /listed as operative/,
    ],
    [
      "an operative ruling listed as superseded",
      (document) => (document.superseded[0].ruling.state = "operative"),
      /listed as superseded/,
    ],
    [
      "a superseded ruling that names no replacement",
      (document) => delete document.superseded[0].ruling.superseded_by,
      /superseded_by/,
    ],
    [
      "a superseded ruling whose replacement is null",
      (document) => (document.superseded[0].ruling.superseded_by = null),
      /superseded_by/,
    ],
    [
      "an operative ruling that names a replacement",
      (document) =>
        (document.operative[0].ruling.superseded_by =
          "ruling_01a22f26-03b4-708c-980b-9ebc9348c3c9"),
      /must not name superseded_by/,
    ],
  ];
  for (const [name, alter, said] of rows) {
    it(name, () => {
      const document = readback();
      alter(document);
      assert.throws(
        () => parseWorkRegisterReadback(document),
        (error) => {
          invalidResponse(error);
          assert.match(error.message, said);
          return true;
        },
      );
    });
  }
});

describe("the readback's shape", () => {
  it("a malformed readback fails the read", () => {
    const { responsibility: _responsibility, ...withoutResponsibility } = readback();
    const { reader_role: _role, ...withoutReaderRole } = readback();
    for (const broken of [
      null,
      [],
      withoutResponsibility,
      withoutReaderRole,
      altered(readback(), ["responsibility", "version"], "7"),
      altered(readback(), ["responsibility", "responsible"], "liaison"),
      altered(readback(), ["responsibility", "participants"], {}),
      altered(readback(), ["operative"], {}),
      altered(readback(), ["operative", 0], { state: "operative" }),
      altered(readback(), ["operative", 0, "ruling", "scope"], "release.cut"),
      altered(readback(), ["operative", 0, "ruling", "grant"], "grant-release-chair"),
      altered(readback(), ["operative", 0, "ruling", "grant", "source"], "host"),
      altered(readback(), ["operative", 0, "ruling", "exceptions", 0], "none"),
      altered(readback(), ["operative", 0, "ruling", "reason"], false),
      altered(readback(), ["superseded", 0, "ruling", "reason"], "  "),
      altered(readback(), ["proposals", 0, "affects"], [7]),
      altered(readback(), ["proposals", 0, "proposer"], "liaison"),
    ]) {
      assert.throws(() => parseWorkRegisterReadback(broken), invalidResponse);
    }
  });

  it("a readback keeps the host's own words this SDK does not know", () => {
    // The source of a grant and where an actor's party was bound from are
    // the host's statements, not vocabularies this SDK closes: a kind added
    // later does not fail the read and is kept as it was sent.
    const document = readback();
    document.operative[0].ruling.grant.source = { kind: "a_source_added_later", ticket: "CHG-1" };
    document.responsibility.decider.grant.source = {
      kind: "principal",
      key: { kind: "principal", id: "ops" },
    };
    document.operative[0].ruling.decider.source = "a_source_added_later";
    document.operative[0].ruling.scope = ["release.cut", "a.topic.added.later"];

    const read = parseWorkRegisterReadback(structuredClone(document));

    assert.deepEqual(read, document);
  });
});

describe("register refusals", () => {
  it("a refusal reads typed from the error data", () => {
    const stale = new MeerkatError("-32602", "stale", {
      work_register_refusal: { code: "stale_register_version", expected: 6, current: 7 },
    });
    assert.deepEqual(workRegisterRefusal(stale), {
      code: "stale_register_version",
      expected: 6,
      current: 7,
    });

    // An error that carries no register refusal is not one.
    assert.equal(workRegisterRefusal(new MeerkatError("-32602", "plain")), undefined);
    assert.equal(workRegisterRefusal(new MeerkatError("-32020", "x", { kind: "y" })), undefined);
    assert.equal(
      workRegisterRefusal(
        new MeerkatError("-32602", "x", { work_order_refusal: { code: "actor_required" } }),
      ),
      undefined,
    );
    assert.equal(workRegisterRefusal(new MeerkatError("-32603", "the server's fault")), undefined);
    assert.equal(workRegisterRefusal(new Error("not an rpc error")), undefined);
    assert.equal(workRegisterRefusal(undefined), undefined);
  });

  it("a refusal outside the closed vocabulary is an error, never another code", () => {
    // The refusal vocabulary is closed: a code this SDK does not know is
    // neither dropped (read as no refusal) nor read as another.
    for (const refusal of [
      { code: "invented_code" },
      { code: "responsibility_not_found_v2" },
      { code: "order_not_found" },
      { code: 7 },
      {},
      "actor_required",
      { code: "stale_register_version" },
      { code: "stale_register_version", expected: 6 },
      { code: "stale_register_version", expected: "6", current: 7 },
    ]) {
      assert.throws(() => parseWorkRegisterRefusal(refusal), invalidResponse);
      const error = new MeerkatError("-32602", "refused", { work_register_refusal: refusal });
      assert.throws(() => workRegisterRefusal(error), invalidResponse);
    }
  });

  it("the refusal codes are the schema's closed vocabulary", () => {
    const tags = WIRE_TYPES.WireWorkRegisterRefusal.oneOf.map(
      (variant) => variant.properties.code.const,
    );
    assert.deepEqual([...WORK_REGISTER_REFUSAL_CODES], tags);
    assert.equal(tags.length, 19);
    assert.ok(WORK_REGISTER_REFUSAL_CODES.includes("actor_required"));
    assert.ok(WORK_REGISTER_REFUSAL_CODES.includes("responsibility_not_found"));
    const fields = { stale_register_version: { expected: 6, current: 7 } };
    for (const code of WORK_REGISTER_REFUSAL_CODES) {
      const refusal = { code, ...(fields[code] ?? {}) };
      assert.deepEqual(parseWorkRegisterRefusal(structuredClone(refusal)), refusal);
      const error = new MeerkatError("-32602", "refused", { work_register_refusal: refusal });
      assert.deepEqual(workRegisterRefusal(error), refusal);
    }
  });

  it("the closed vocabularies are the schema's", () => {
    const defs = WIRE_TYPES.WorkRegisterReadback.$defs;
    assert.deepEqual([...WORK_REGISTER_ROLES], consts(defs.WorkRegisterRole));
    assert.deepEqual([...WORK_PARTICIPANT_ROLES], consts(defs.WorkParticipantRole));
    assert.deepEqual([...WORK_RESPONSIBILITY_STATES], consts(defs.WorkResponsibilityState));
    assert.deepEqual([...WORK_PROPOSAL_STATES], consts(defs.WorkProposalState));
    assert.deepEqual([...WORK_RULING_STATES], consts(defs.WorkRulingState));
    assert.deepEqual([...WORK_VERDICTS], consts(defs.WorkVerdict));
    assert.deepEqual([...WORK_DECISION_STRENGTHS], consts(defs.WorkDecisionStrength));
    assert.deepEqual([...WORK_DECISION_CERTAINTIES], consts(defs.WorkDecisionCertainty));
    assert.deepEqual([...WORK_DECISION_DURATIONS], consts(defs.WorkDecisionDuration));
    assert.deepEqual([...WORK_RULING_STATES], ["operative", "superseded", "revoked", "spent", "deleted"]);
    assert.deepEqual([...WORK_REGISTER_STEPS], consts(WIRE_TYPES.WorkRegisterOutcome.$defs.WorkRegisterStep));
    for (const role of WORK_REGISTER_ROLES) {
      const document = altered(readback(), ["reader_role"], role);
      assert.equal(parseWorkRegisterReadback(document).reader_role, role);
    }
  });
});

describe("the public register RPC", () => {
  it("has two reads and one keyed input", () => {
    const registerMethods = Object.getOwnPropertyNames(MeerkatClient.prototype)
      .filter((name) => name.includes("WorkGraphRegister") || name.includes("WorkGraphInstruction"))
      .sort();
    assert.deepEqual(registerMethods, [
      "citeWorkGraphInstruction", "readWorkGraphRegister", "submitWorkGraphRegisterInput",
    ]);
  });
});

describe("fresh operator citation", () => {
  const request = {
    responsibility_id: RESPONSIBILITY_ID, proposal_id: SECOND_PROPOSAL_ID,
    ruling_id: SECOND_RULING_ID, work_id: WORK_ID, topic: "release.cut",
    namespace: "release", key: "notes",
  };
  function citation() {
    const words = "  Keep café labels.\nDo not send.  ";
    const approval = readback().operative[0].ruling;
    delete approval.exceptions;
    return {
      session_id: "0190a7c8-0000-7000-8000-000000000001",
      namespace: "release", key: "notes", revision: "18446744073709551615",
      original_speaker: "unavailable",
      content_sha256: "sha256:" + createHash("sha256").update(words).digest("hex"),
      body_bytes: Buffer.byteLength(words), words, approval,
      proposed_by: {
        party: { kind: "local", key: { id: "office", kind: "principal" } },
        source: "host_principal",
      },
    };
  }

  it("pins the decision and slot without forwarding identity or words", async () => {
    const doc = citation();
    doc.approval.reason = "The reviewer verified the café labels.";
    const { client, calls } = fakeClient({ "workgraph/register/cite": doc });
    const result = await client.citeWorkGraphInstruction({ ...request, actor: "someone", words: "forged" });
    assert.deepEqual(calls, [["workgraph/register/cite", request]]);
    assert.deepEqual(result, doc);
    assert.notEqual(result.words, result.approval.statement);
  });

  for (const [path, value] of [
    [["session_id"], "not-a-session"],
    [["approval", "grant", "reference"], ""],
    [["approval", "responsibility"], PARENT_RESPONSIBILITY_ID],
    [["approval", "proposal"], FIRST_PROPOSAL_ID],
    [["approval", "id"], FIRST_RULING_ID],
    [["approval", "state"], "superseded"],
    [["approval", "superseded_by"], FIRST_RULING_ID],
    [["approval", "exceptions"], [{ text: "Except today." }]],
    [["approval", "verdict"], "rejected"],
    [["approval", "reason"], []],
    [["approval", "scope"], ["another.topic"]],
    [["approval", "affects"], [WORK_ID, CHILD_WORK_ID]],
    [["proposed_by", "source"], "mob_member"],
    [["proposed_by", "party", "key", "kind"], "agent"],
    [["original_speaker"], "office"],
    [["namespace"], "ops"],
    [["key"], "today"],
    [["revision"], "18446744073709551616"],
    [["revision"], "0"],
    [["words"], "Keep labels."],
    [["body_bytes"], 1],
    [["content_sha256"], "sha256:" + "0".repeat(64)],
  ]) {
    it("refuses mismatched " + path.join("."), async () => {
      const doc = altered(citation(), path, value);
      const { client } = fakeClient({ "workgraph/register/cite": doc });
      await assert.rejects(client.citeWorkGraphInstruction(request), invalidResponse);
    });
  }
});

describe("keyed register inputs", () => {
  const method = "workgraph/register/input";
  const base = { responsibility_id: RESPONSIBILITY_ID, expected_version: 7 };
  const party = { kind: "local", key: { kind: "agent", id: "mob/alpha/agent/chair" } };
  const scope = ["release.cut"];
  const proposal = { proposal_id: SECOND_PROPOSAL_ID };
  const ruling = { ruling_id: SECOND_RULING_ID };
  const inputs = [
    [{ step: "open", work_id: WORK_ID }, {}],
    [{ step: "delegate", ...base, child_work_id: CHILD_WORK_ID, to: party }, { child_id: CHILD_RESPONSIBILITY_ID }],
    [{ step: "name", ...base, participant: party, role: "consulted" }, {}],
    [{ step: "bind_decider", ...base, decider: party, scope }, {}],
    [{ step: "propose", ...base, scope, affects: [WORK_ID], question: "Cut on Monday?" }, proposal],
    [{
      step: "answer", ...base, ...proposal, text: "  Yes.\n",
      interpretation: { quote: "Monday", strength: "request", certainty: "medium", duration: "once", context: "Cut date" },
    }, proposal],
    [{
      step: "rule", ...base, ...proposal, verdict: "approved", statement: "Cut Monday.", reason: "Ready.",
      exceptions: [{ work: WORK_ID, text: "Exclude documentation." }], supersedes: FIRST_RULING_ID,
    }, { ...proposal, ...ruling, supersedes: FIRST_RULING_ID }],
    [{ step: "revoke", ...base, ...ruling, reason: "Need more time." }, { ...proposal, ...ruling }],
    [{ step: "delete", ...base, ...ruling, reason: "Archive." }, { ...proposal, ...ruling }],
    [{ step: "spend", ...base, ...ruling, action_id: "release-7" }, { ...proposal, ...ruling }],
    [{ step: "take_over", expected_version: 7, work_id: WORK_ID }, {}],
  ];
  function receipt(step, ids) {
    return {
      step, ...ids, responsibility_id: RESPONSIBILITY_ID, responsibility_version: step === "open" ? 1 : 8,
      identity: { key: "release-1", request_digest: "v1:sha256:" + "a".repeat(64) },
      at: "2026-12-01T01:09:10.196887837Z",
    };
  }

  it("covers each generated step", () => {
    assert.deepEqual(new Set(inputs.map(([input]) => input.step)), new Set(WORK_REGISTER_STEPS));
  });

  for (const [input, ids] of inputs) {
    it("sends the exact " + input.step + " input and returns committed and replayed receipts", async () => {
      const request = { input_key: "release-1", input };
      for (const outcome of ["committed", "replayed"]) {
        const result = { outcome, receipt: receipt(input.step, ids) };
        const { client, calls } = fakeClient({ [method]: result });
        assert.deepEqual(await client.submitWorkGraphRegisterInput(request), result);
        assert.deepEqual(calls, [[method, request]]);
      }
    });
  }

  const spend = { input_key: "release-1", input: { ...base, ...ruling, step: "spend", action_id: "release-7" } };

  it("returns the conflicting step without retrying and preserves the typed refusal", async () => {
    const conflict = { input_key: spend.input_key, outcome: "conflict", step: "propose" };
    const { client, calls } = fakeClient({ [method]: conflict });
    assert.deepEqual(await client.submitWorkGraphRegisterInput(spend), conflict);
    assert.equal(calls.length, 1);
    const refusal = { code: "stale_register_version", expected: 7, current: 8 };
    const error = new MeerkatError("-32602", "refused", { work_register_refusal: refusal });
    const refused = fakeClient({ [method]: error });
    await assert.rejects(refused.client.submitWorkGraphRegisterInput(spend), (err) => {
      assert.deepEqual(workRegisterRefusal(err), refusal);
      return true;
    });
    assert.equal(refused.calls.length, 1);
  });

  it("rejects unknown steps, malformed fields, imprecise versions and host-only facts before sending", async () => {
    const { client, calls } = fakeClient({});
    for (const request of [
      null, { ...spend, input_key: " " }, { ...spend, actor: party },
      ...[
        { ...spend.input, step: "other" }, { ...spend.input, action_id: "" },
        { ...spend.input, expected_version: 2 ** 53 }, { ...spend.input, expected_version: 7.5 },
        { ...spend.input, grant: grant() }, { ...spend.input, authority: "principal" },
        { step: "name", ...base, participant: member("chair", 5), role: "informed" },
        { step: "revoke", ...base, ...ruling }, { step: "delete", ...base, ...ruling, reason: " " },
        { step: "rule", ...base, ...proposal, verdict: "approved", statement: "Go.", exceptions: [{ actor: party }] },
      ].map((input) => ({ ...spend, input })),
    ]) {
      await assert.rejects(client.submitWorkGraphRegisterInput(request), { code: "INVALID_ARGS" });
    }
    assert.deepEqual(calls, []);
  });

  it("fails closed on a mismatched receipt or conflict", async () => {
    const ok = receipt("spend", { ...proposal, ...ruling });
    for (const result of [
      null, { outcome: "later", receipt: ok },
      { outcome: "conflict", input_key: "unrelated", step: "open" },
      { outcome: "conflict", input_key: spend.input_key, step: "other" },
      { outcome: "conflict", input_key: spend.input_key, step: "rule", receipt: ok },
      ...[
        { step: "delete" }, { identity: { ...ok.identity, key: "other" } }, { identity: { key: spend.input_key } },
        { identity: { ...ok.identity, request_digest: "other" } },
        { responsibility_version: 7 }, { responsibility_version: 2 ** 53 }, { responsibility_id: CHILD_RESPONSIBILITY_ID },
        { ruling_id: FIRST_RULING_ID }, { proposal_id: null }, { child_id: CHILD_RESPONSIBILITY_ID },
        { supersedes: FIRST_RULING_ID }, { at: 1 },
      ].map((change) => ({ outcome: "committed", receipt: { ...ok, ...change } })),
    ]) {
      const { client } = fakeClient({ [method]: result });
      await assert.rejects(client.submitWorkGraphRegisterInput(spend), invalidResponse);
    }
  });
});

describe("historical rulings", () => {
  const fact = { actor: actor("chair", 5), grant: grant(), at: "2026-12-02T01:00:00Z", responsibility_version: 8 };
  const revocation = { ...fact, reason: "Withdrawn." };
  const spend = { ...fact, action_id: "release-7" };
  const deletion = { ...fact, responsibility_version: 9, reason: "Retain for audit." };

  function history(list, audit) {
    const data = readback();
    const row = data.operative.pop();
    delete row.ruling.exceptions;
    row.ruling.grant.source = {
      kind: "host_declaration_with_terms", reference: "mob-definition/alpha",
      terms: {
        authority: { kind: "delegated_agent", grant_ends_at: "2026-12-03T00:00:00Z" },
        subject: { kind: "mob", id: "alpha" }, duration: "once", expires_at: null, review_at: null,
      },
    };
    Object.assign(row.ruling, { state: list === "lapsed" ? "operative" : list, ...audit });
    data[list] = [row];
    return data;
  }

  for (const [list, facts] of [
    ["lapsed", {}], ["revoked", { revocation }], ["spent", { spend }],
    ["deleted", { deletion }], ["deleted", { revocation, deletion }], ["deleted", { spend, deletion }],
    ["deleted", { superseded_by: "replacement", deletion }],
  ]) {
    it("retains " + list + " history with " + Object.keys(facts).join(", "), () => {
      const data = history(list, facts);
      const snapshot = parseWorkRegisterReadback(structuredClone(data));
      assert.deepEqual(snapshot, data);
      assert.deepEqual(operativeWorkRulings(snapshot, { work_id: WORK_ID, topic: "release.cut" }), []);
      assert.equal(workRulingById(snapshot, SECOND_RULING_ID), snapshot[list][0]);
      assert.equal(decisionTraceById(snapshot, SECOND_RULING_ID).proposal, snapshot.proposals[1]);
    });
  }

  it("checks the state, audit and grant terms without reclassifying expired rows", () => {
    for (const bad of [
      history("spent", {}), history("revoked", { spend }), history("deleted", { revocation }),
      history("deleted", { deletion, revocation, spend }), history("lapsed", { deletion }),
      history("revoked", { revocation: { ...revocation, reason: "" } }),
      history("spent", { spend: { ...spend, actor: {} } }),
      history("deleted", { deletion: { ...deletion, responsibility_version: 2 ** 53 } }),
      altered(history("lapsed", {}), ["lapsed", 0, "ruling", "grant", "source", "terms", "duration"], "unspecified"),
    ]) assert.throws(() => parseWorkRegisterReadback(bad), invalidResponse);
  });
});
