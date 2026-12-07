// Work orders as the console reads and writes them (lib/work-orders.ts).
// The answers below are written in the shapes of the gateway's order doors
// as they stand in code (Core's read of an order for its reader, the offer
// request, the outcome of a write, and a refusal under its one code). They
// are fixtures, and no row here is evidence of what a gateway answers.
//
// The rows hold the model to these rules:
//
// - Which side the caller is on is the question asked, never the answer's.
// - A token the console does not know (a state, a standing, a refusal) is
//   said as not known or in the plain sentence, and offers nothing.
// - An action is offered only where the side, the order as it was read and
//   the door all say so; a read-only console offers no write.
// - A request names the version that was shown, and a refusal is told by
//   its code alone: no text of an answer is read for meaning.
// - A key is asked for only once a request can be built.
// - "Nothing was changed" is said only where the door's answer says so; a
//   receipt is said as done only where it is the receipt of what was sent.

import { describe, expect, it } from "vitest";

import {
  CLOSE_OUTCOMES,
  FORM_VALUE_NOT_TAKEN_WORDS,
  GATEWAY_ERROR_WORDS,
  GATEWAY_REQUEST_NOT_READ_WORDS,
  GENERIC_REFUSAL,
  GENERIC_REFUSAL_WORDS,
  MAX_HOLDER_LEASE_SECONDS,
  PARTY_WITHOUT_A_TITLE,
  SEVER_ASKS_THE_HOST,
  OPERATOR_NOTHING_TO_END,
  WORK_ORDERS_NO_WRITE_ACCESS,
  WORK_ORDERS_READ_NOT_SENT,
  SEVER_ASK_CONFIRM,
  SEVER_CONFIRM,
  WORK_ORDER_NOT_FOUND_BY_ID,
  workOrderIdOf,
  workOrderOperatorActions,
  workOrderOperatorDoor,
  workOrderOperatorSeverRequest,
  workOrdersUnavailableBy,
  FORM_VALUE_NOT_TAKEN_NO_DETAIL_WORDS,
  REFUSALS_WITH_A_SENTENCE,
  UNKNOWN_REFUSAL_WORDS,
  WORK_ORDERS_READ_ONLY,
  WORK_ORDERS_READ_REFUSED,
  WORK_ORDER_ANSWER_UNREADABLE,
  WORK_ORDER_KEY_CONFLICT,
  WORK_ORDER_RECEIPT_MISMATCH,
  WORK_ORDER_REFUSED_CODE,
  WORK_ORDER_REPLAYED,
  closeDraftProblem,
  emptyOfferDraft,
  evidenceIdsOf,
  offerClosedWords,
  offerRequest,
  offerStatedTimeWords,
  parseWorkOrderOutcome,
  parseWorkOrderRead,
  parseWorkOrdersPage,
  workOrderActionRequest,
  workOrderActions,
  workOrderMark,
  workOrderNoActionWords,
  workOrderOutcomeWords,
  workOrderPartyWords,
  workOrderReadRefusalWords,
  workOrderRefusalOf,
  workOrderRefusalSettles,
  workOrderRefusalWords,
  workOrderShown,
  workOrderSubjectTitle,
  workOrderTermsLines,
  workOrderWithheldWords,
  workOrdersNotShownWords,
  type OfferDraft,
  type WorkOrderAction,
  type WorkOrderDoor,
  type WorkOrderRead,
  type WorkOrderSide,
  type WorkOrderWrite,
} from "./work-orders";

type Wire = Record<string, unknown>;

const at = (ms: number) => `<${new Date(ms).toISOString()}>`;
const UNTIL = "2031-01-01T10:00:00Z";
const UNTIL_WORDS = "<2031-01-01T10:00:00.000Z>";

/** One order as Core's read writes it for its reader: new work asked of a member, still offered.
 * A member's key is written as the gateway writes it (kind `agent`, id `mob/<mob>/agent/<name>`), a person's as kind `principal`. */
function wireOrder(members: Wire = {}): Wire {
  return {
    id: "order-1",
    realm_id: "realm",
    namespace: "team",
    protocol: 1,
    version: 3,
    kind: "assign",
    offerer: { kind: "local", key: { kind: "principal", id: "ana@example.com" } },
    acceptor: { kind: "local", key: { kind: "agent", id: "mob/team/agent/scout" }, seat: { mob_incarnation: "inc-1", member_generation: 2 } },
    subject: { proposed: { title: "Review the release notes", description: "Before Friday." } },
    terms: { offer_expires_at: UNTIL, holder_lease_seconds: 3600, note: "Thank you." },
    state: "offered",
    created_at: "2030-12-31T10:00:00Z",
    updated_at: "2030-12-31T10:00:00Z",
    standing: "current",
    ...members,
  };
}

function order(members: Wire = {}): WorkOrderRead {
  const read = parseWorkOrderRead(wireOrder(members));
  if (!read) throw new Error("the fixture is an order");
  return read;
}

/** The door of a console that may write, and of a read-only console. */
const ALL: WorkOrderDoor = { readOnly: false };
const READ_ONLY: WorkOrderDoor = { readOnly: true };
/** Doors that do not say in so many words that the console may write. */
const NO_WORD: WorkOrderDoor[] = [{}, { readOnly: undefined }, { readOnly: null }, { readOnly: "false" }, { readOnly: 0 }, { readOnly: "no" }].map((door) => door as unknown as WorkOrderDoor);

const actionsOf = (read: WorkOrderRead, side: WorkOrderSide, door: WorkOrderDoor = ALL) => workOrderActions(read, side, door).map((offered) => offered.action);

describe("the read of a work order", () => {
  it("distinguishes all delivery answers from no answer without guessing acceptance", () => {
    const offer = { acceptor: { kind: "counterpart", exchange: "reviews" } };
    const lines = (fields: Wire) => workOrderShown(order({ ...offer, ...fields }), "offerer", at).lines;
    const cases = [
      ["carried", "The other team has received the offer."],
      ["not_yet", "The other team has not received the offer yet. Check this order again instead of sending another offer."],
      ["not_known", "The host cannot tell whether the other team has received the offer."],
      ["future", "The host returned a delivery status this console does not recognize."],
    ] as const;
    for (const [carried, words] of cases) {
      expect(lines({ carried })).toContain(words);
      expect(lines({})).not.toContain(words);
      expect(lines({ not_yet_carried: true })).not.toContain(words);
      expect(workOrderShown(order({ ...offer, carried }), "acceptor", at).lines).not.toContain(words);
    }
  });

  it("attributes only a completed closure's result to the holder", () => {
    const result = "<b>Three checks complete</b>";
    const closure = { outcome: "completed", result };
    expect(workOrderShown(order({ state: "closed", closure }), "offerer", at).lines).toContain(`Result from the holder: ${result}`);
    expect(order({ state: "closed", closure: { ...closure, outcome: "failed" } }).closure).not.toHaveProperty("result");
    expect(order({ state: "accepted", closure }).closure).not.toHaveProperty("result");
  });
  it("reads an order as the gateway writes it for its reader", () => {
    expect(order()).toEqual({
      id: "order-1",
      version: 3,
      kind: "assign",
      offerer: { kind: "local", ownerKind: "principal", ownerId: "ana@example.com" },
      acceptor: { kind: "local", ownerKind: "agent", ownerId: "mob/team/agent/scout", seated: true },
      subject: { kind: "proposed", title: "Review the release notes", description: "Before Friday." },
      terms: { offerExpiresAtMs: Date.parse(UNTIL), holderLeaseSeconds: 3600, note: "Thank you." },
      state: "offered",
      standing: "current",
      createdAtMs: Date.parse("2030-12-31T10:00:00Z"),
      updatedAtMs: Date.parse("2030-12-31T10:00:00Z"),
    });
    const transfer = order({ kind: "transfer", subject: { item: { item_id: "item-7", item_revision: 4 } }, state: "closed", closure: { outcome: "completed", evidence: [{ kind: "item", evidence_id: "e1" }] }, terminal_at: UNTIL });
    expect(transfer.subject).toEqual({ kind: "item", itemId: "item-7", itemRevision: 4 });
    expect(transfer.closure).toEqual({ outcome: "completed", evidence: 1 });
    expect(transfer.terminalAtMs).toBe(Date.parse(UNTIL));
    expect(order({ acceptor: { kind: "counterpart", exchange: "partners", generation: 2, party_ref: "x" } }).acceptor).toEqual({ kind: "counterpart", exchange: "partners" });
  });

  it("reads either half of an order between two teams as an order: the other team is a party in words on either side, and the other team's order id and a digest of its evidence name nothing here", () => {
    // The party, the order id of the other side and the evidence by digest, as the gateway's read carries them.
    const ABROAD = { kind: "counterpart", exchange: "desk-to-elsewhere", generation: 3, party_ref: "elsewhere/desk" };
    const OTHER_SIDE = { counterpart_order: "order_remote_9" };
    const OPERATOR: WorkOrderDoor = { readOnly: false, operator: true };
    const words = (party: WorkOrderRead["offerer"]) => workOrderPartyWords(party, () => undefined);

    // The receiving half: the other team offers, a member of this team is asked.
    const received = order({ ...OTHER_SIDE, offerer: ABROAD });
    expect(received.offerer).toEqual({ kind: "counterpart", exchange: "desk-to-elsewhere" });
    expect(received.acceptor).toEqual({ kind: "local", ownerKind: "agent", ownerId: "mob/team/agent/scout", seated: true });
    expect(words(received.offerer)).toBe("Another team, through a declared exchange");
    // It is answered as any offer is, and nothing is withheld from its acceptor.
    expect(actionsOf(received, "acceptor")).toEqual(["accept", "decline"]);
    expect(workOrderWithheldWords(received, "acceptor", ALL)).toEqual([]);
    // Accepted, it is closed by its holder, and its end is a question to the host as for any holder with a seat.
    const held = order({ ...OTHER_SIDE, offerer: ABROAD, state: "accepted" });
    expect(actionsOf(held, "acceptor")).toEqual(["close"]);
    expect(workOrderOperatorActions(held, OPERATOR)).toEqual([{ action: "sever", label: "End it if the holder is gone", hint: SEVER_ASKS_THE_HOST, asksTheHost: true, confirm: SEVER_ASK_CONFIRM }]);

    // The offering half: the other team decides it and holds it. Nothing is offered here, for a party or for an operator.
    for (const state of ["offered", "accepted"]) {
      const sent = order({ ...OTHER_SIDE, acceptor: ABROAD, state });
      expect(sent.acceptor, state).toEqual({ kind: "counterpart", exchange: "desk-to-elsewhere" });
      expect(actionsOf(sent, "offerer"), state).toEqual([]);
      expect(workOrderOperatorActions(sent, OPERATOR), state).toEqual([]);
    }
    // Closed on the other side: the evidence is a digest and no content. It is counted, and nothing of it is shown.
    const DIGEST = { kind: "counterpart_digest", evidence_kind: "report", digest: "sha256:6f1c" };
    const mirrored = order({ ...OTHER_SIDE, acceptor: ABROAD, state: "closed", closure: { outcome: "completed", evidence: [DIGEST] }, terminal_at: UNTIL });
    expect(mirrored.closure).toEqual({ outcome: "completed", evidence: 1 });
    const shown = workOrderShown(mirrored, "offerer", at);
    expect(shown.lines).toEqual(expect.arrayContaining(["Closed as completed.", "The closure names 1 piece of evidence."]));
    // Neither half keeps the other side's order id, its party's reference or the digest: no row and no request can name them.
    for (const read of [received, held, mirrored]) {
      const kept = JSON.stringify(read) + JSON.stringify(workOrderShown(read, "offerer", at)) + JSON.stringify(workOrderShown(read, "acceptor", at));
      for (const foreign of ["order_remote_9", "elsewhere/desk", "sha256:6f1c", "report"]) expect(kept, foreign).not.toContain(foreign);
    }
  });

  /** A decision of an order's own record as the read carries it: the step it took, the input that made it, and what that input stated. */
  const decided = (step: string, input: string, stated: Wire = {}) => ({ step, input, order_version: 2, at: "2030-12-31T10:00:00Z", ...stated });
  /** A party on the other side of a declared exchange. */
  const OTHER_TEAM = { kind: "counterpart", exchange: "desk-to-elsewhere", generation: 3, party_ref: "elsewhere/desk" };
  const ENDED_PLAINLY = "It was ended without a closure.";
  const VIEWERS = ["offerer", "acceptor", "operator"] as const;

  const SEAT_ENDED = "It was ended without a closure: its holder's seat had ended.";
  const SEAT_END_REPORTED = "It was ended without a closure: the other team reported that its holder's seat had ended.";
  const seatEnded = () => [decided("offer", "offer"), decided("decision", "accept"), decided("closure", "sever", { sever_cause: "party_seat_ended" })];

  it("says of an order the host ended because its holder's seat had ended that it had, where the holder is this team's own: the host saw the seat end itself", () => {
    // The holder is a member of this team, whoever offered the work: this team's own, or the other team through an exchange.
    for (const parties of [{}, { offerer: OTHER_TEAM }]) {
      const read = order({ ...parties, state: "severed", decisions: seatEnded(), terminal_at: UNTIL });
      expect(read.severCause, JSON.stringify(parties)).toBe("party_seat_ended");
      expect(read.acceptor.kind, JSON.stringify(parties)).toBe("local");
      for (const viewer of VIEWERS) {
        const shown = workOrderShown(read, viewer, at);
        expect([shown.mark, shown.label, shown.tone], viewer).toEqual(["ended", "Ended", "neutral"]);
        expect(shown.lines, viewer).toContain(SEAT_ENDED);
        expect(shown.lines, viewer).not.toContain(SEAT_END_REPORTED);
        expect(shown.lines, viewer).not.toContain(ENDED_PLAINLY);
      }
      // It is ended: nothing is offered for it.
      expect(actionsOf(read, "offerer")).toEqual([]);
      expect(actionsOf(read, "acceptor")).toEqual([]);
    }
  });

  it("says of an order held on the other side of an exchange that the other team reported its holder's seat ended: this side cannot see that seat, and says a report as a report", () => {
    // Which half this is is told by the kind of the acceptor's party, a typed fact of the read, whatever any text says.
    const read = order({ acceptor: OTHER_TEAM, state: "severed", decisions: seatEnded(), terminal_at: UNTIL });
    expect(read.severCause).toBe("party_seat_ended");
    expect(read.acceptor.kind).toBe("counterpart");
    for (const viewer of VIEWERS) {
      const shown = workOrderShown(read, viewer, at);
      expect([shown.mark, shown.label, shown.tone], viewer).toEqual(["ended", "Ended", "neutral"]);
      expect(shown.lines, viewer).toContain(SEAT_END_REPORTED);
      expect(shown.lines, viewer).not.toContain(SEAT_ENDED);
      expect(shown.lines, viewer).not.toContain(ENDED_PLAINLY);
    }
    expect(actionsOf(read, "offerer")).toEqual([]);
    expect(actionsOf(read, "acceptor")).toEqual([]);
    // Only this cause is a report: the withdrawal of the exchange is the host's own act on either half, and a cause without words stays plain.
    const withdrawn = order({ acceptor: OTHER_TEAM, state: "severed", decisions: [decided("offer", "offer"), decided("closure", "sever", { sever_cause: "exchange_withdrawn" })] });
    expect(workOrderShown(withdrawn, "offerer", at).lines).toContain("It was ended without a closure: the exchange between the two teams was withdrawn.");
    const unsaid = order({ acceptor: OTHER_TEAM, state: "severed", decisions: [decided("offer", "offer"), decided("closure", "sever", { sever_cause: "exchange_protocol_closed" })] });
    expect(workOrderShown(unsaid, "offerer", at).lines).toContain(ENDED_PLAINLY);
    // A party this console cannot read is neither: it cannot say who saw the seat end, and says neither sentence.
    const unread = workOrderShown(order({ acceptor: { kind: "guild" }, state: "severed", decisions: seatEnded() }), "offerer", at);
    expect(unread.lines).toContain(ENDED_PLAINLY);
    expect(unread.lines).not.toContain(SEAT_ENDED);
    expect(unread.lines).not.toContain(SEAT_END_REPORTED);
  });

  it("says of an order the host ended because the exchange between the two teams was withdrawn that it was: an offer that still waited, and an order that was held", () => {
    const SAID = "It was ended without a closure: the exchange between the two teams was withdrawn.";
    const severing = decided("closure", "sever", { sever_cause: "exchange_withdrawn" });
    for (const record of [[decided("offer", "offer"), severing], [decided("offer", "offer"), decided("decision", "accept"), severing]]) {
      for (const parties of [{ offerer: OTHER_TEAM }, { acceptor: OTHER_TEAM }]) {
        const read = order({ ...parties, state: "severed", decisions: record, terminal_at: UNTIL });
        expect(read.severCause).toBe("exchange_withdrawn");
        for (const viewer of VIEWERS) {
          const shown = workOrderShown(read, viewer, at);
          expect([shown.mark, shown.label], viewer).toEqual(["ended", "Ended"]);
          expect(shown.lines, viewer).toContain(SAID);
          expect(shown.lines, viewer).not.toContain(ENDED_PLAINLY);
        }
        expect(actionsOf(read, "offerer")).toEqual([]);
        expect(actionsOf(read, "acceptor")).toEqual([]);
      }
    }
    // Where the record holds more than one severing decision, the last one says why.
    const twice = order({ state: "severed", decisions: [decided("closure", "sever", { sever_cause: "party_seat_ended" }), severing] });
    expect(workOrderShown(twice, "offerer", at).lines).toContain(SAID);
  });

  it("keeps the plain sentence for an ended order whose cause it has no words for, and shows no code in its place", () => {
    const sever = (stated: Wire) => [decided("offer", "offer"), decided("closure", "sever", stated)];
    // A cause a later host names, a cause of the host's that has no words here, a name every object has, and what is no cause.
    const UNSAID: [string, unknown][] = [
      ["a later cause", sever({ sever_cause: "pair_retired_by_policy" })],
      ["a cause without words", sever({ sever_cause: "exchange_protocol_closed" })],
      ["a name every object has", sever({ sever_cause: "constructor" })],
      ["no cause", sever({})],
      ["a cause that is no text", sever({ sever_cause: 7 })],
      ["a cause that is nothing", sever({ sever_cause: null })],
      ["a cause that is an object", sever({ sever_cause: { cause: "exchange_withdrawn" } })],
      ["an empty cause", sever({ sever_cause: "" })],
      ["a cause on a decision another input made", [decided("closure", "close", { sever_cause: "exchange_withdrawn" })]],
      ["a decision that is no object", ["exchange_withdrawn", null, 3]],
      ["no decisions", undefined],
      ["decisions that are no list", { input: "sever", sever_cause: "exchange_withdrawn" }],
    ];
    for (const [said, decisions] of UNSAID) {
      const read = order({ state: "severed", acceptor: OTHER_TEAM, decisions });
      for (const viewer of VIEWERS) {
        const shown = workOrderShown(read, viewer, at);
        expect([shown.mark, shown.label], said).toEqual(["ended", "Ended"]);
        expect(shown.lines, said).toContain(ENDED_PLAINLY);
        for (const code of ["pair_retired_by_policy", "exchange_protocol_closed", "constructor", "exchange_withdrawn", "party_seat_ended"]) {
          expect(JSON.stringify(shown), `${said}: ${code}`).not.toContain(code);
        }
      }
    }
    // A cause is the severing decision's and a severed order's: an order in another state reads none, whatever its record holds.
    const record = [decided("offer", "offer"), decided("decision", "accept"), decided("closure", "sever", { sever_cause: "exchange_withdrawn" })];
    for (const state of ["lapsed", "closed", "declined", "accepted", "offered", "expired", "withdrawn"]) {
      const read = order({ state, decisions: record });
      expect(read.severCause, state).toBeUndefined();
      expect(JSON.stringify(workOrderShown(read, "offerer", at)), state).not.toContain("exchange between the two teams");
    }
    expect(workOrderShown(order({ state: "lapsed", decisions: record }), "offerer", at).lines).toContain("It ended without a closure: its holder no longer held the item.");
    // The row, too, says a cause of a severed order only and a reason of a declined order only, whatever a read handed to it holds.
    expect(workOrderShown({ ...order({ state: "lapsed" }), severCause: "exchange_withdrawn" }, "offerer", at).lines).toContain("It ended without a closure: its holder no longer held the item.");
    expect(workOrderShown({ ...order({ state: "withdrawn" }), declineReason: "offer_expired" }, "offerer", at).lines).toContain("The offerer withdrew it.");
    expect(workOrderShown({ ...order({ state: "severed" }), declineReason: "offer_expired" }, "offerer", at).lines).toContain(ENDED_PLAINLY);
  });

  it("says of an offer declined with the reason that its time ran out that this is the reason given, whoever declined it, and of any other declined offer that its acceptor declined it", () => {
    const declining = (stated: Wire) => [decided("offer", "offer"), decided("decision", "decline", stated)];
    // The reason is what whoever declined stated: the other team's side for an offer between two teams, or this team's own acceptor.
    for (const parties of [{ acceptor: OTHER_TEAM }, {}]) {
      const ranOut = order({ ...parties, state: "declined", decisions: declining({ reason: { code: "offer_expired" } }), terminal_at: UNTIL });
      expect(ranOut.declineReason).toBe("offer_expired");
      for (const viewer of VIEWERS) {
        const shown = workOrderShown(ranOut, viewer, at);
        expect([shown.mark, shown.label], viewer).toEqual(["declined", "Declined"]);
        expect(shown.lines, viewer).toContain("It was declined; the reason given: the offer's time ran out.");
        expect(shown.lines, viewer).not.toContain("The acceptor declined it.");
        // It is a stated reason, not the sentence of an offer the host recorded as run out.
        expect(shown.lines, viewer).not.toContain("The offer's time ran out before it was answered.");
      }
    }
    // The acceptor's own answer, with a reason of its own or with none, and a reason that cannot be read.
    for (const stated of [{}, { reason: { code: "unspecified" } }, { reason: { code: "no_capacity", note: "offer_expired" } }, { reason: "offer_expired" }, { reason: { code: 4 } }, { reason: null }, { reason: { code: "hasOwnProperty" } }]) {
      const shown = workOrderShown(order({ state: "declined", decisions: declining(stated) }), "offerer", at);
      expect(shown.lines, JSON.stringify(stated)).toContain("The acceptor declined it.");
      expect(JSON.stringify(shown), JSON.stringify(stated)).not.toMatch(/offer_expired|no_capacity|unspecified|hasOwnProperty/);
    }
    // The reason is the declining decision's and a declined order's.
    expect(order({ state: "expired", decisions: declining({ reason: { code: "offer_expired" } }) }).declineReason).toBeUndefined();
    expect(order({ state: "declined", decisions: [decided("decision", "withdraw", { reason: { code: "offer_expired" } })] }).declineReason).toBeUndefined();
    expect(workOrderShown(order({ state: "expired", decisions: declining({ reason: { code: "offer_expired" } }) }), "offerer", at).lines).toContain("The offer's time ran out before it was answered.");
  });

  it("is no order without an id, a version, a state or a standing: none of the four is assumed", () => {
    for (const missing of ["id", "version", "state", "standing"]) {
      expect(parseWorkOrderRead(wireOrder({ [missing]: undefined })), missing).toBeNull();
    }
    for (const version of ["3", -1, 1.5, null]) expect(parseWorkOrderRead(wireOrder({ version })), String(version)).toBeNull();
    for (const value of [null, "order-1", [], 7]) expect(parseWorkOrderRead(value)).toBeNull();
  });

  it("carries only what the read carries: a member that is left out is absent, not filled in", () => {
    const bare = order({ terms: undefined, created_at: undefined, updated_at: undefined, subject: { proposed: { title: "Tidy the backlog" } } });
    expect(bare.terms).toEqual({});
    expect(bare.subject).toEqual({ kind: "proposed", title: "Tidy the backlog" });
    for (const member of ["closure", "createdAtMs", "updatedAtMs", "terminalAtMs"]) expect(member in bare, member).toBe(false);
    expect(workOrderTermsLines(bare, at)).toEqual([]);
    // An instant that is no instant is no time.
    expect(order({ terms: { offer_expires_at: "soon" } }).terms).toEqual({});
  });

  it("keeps a token it does not know, and reads a shape it does not know as not known", () => {
    const odd = order({ kind: "lend", state: "paused", standing: "holder_asleep", offerer: { kind: "guild", id: "x" }, acceptor: { kind: "local", key: "scout" }, subject: { bundle: ["a"] } });
    expect([odd.kind, odd.state, odd.standing]).toEqual(["lend", "paused", "holder_asleep"]);
    expect(odd.offerer).toEqual({ kind: "not_known" });
    expect(odd.acceptor).toEqual({ kind: "not_known" });
    expect(odd.subject).toEqual({ kind: "not_known" });
    expect(order({ kind: undefined }).kind).toBe("not_known");
  });

  it("reads a page of the caller's orders, counts what is no order, and says where more begins", () => {
    const page = parseWorkOrdersPage({ orders: [wireOrder(), { id: "broken" }, wireOrder({ id: "order-2" }), "x"], next_cursor: "c-2" });
    expect(page?.orders.map((read) => read.id)).toEqual(["order-1", "order-2"]);
    expect(page?.unreadable).toBe(2);
    expect(page?.nextCursor).toBe("c-2");
    expect(page?.repeated).toBe(0);
    expect(parseWorkOrdersPage({ orders: [], next_cursor: null })).toEqual({ orders: [], unreadable: 0, repeated: 0 });
    for (const value of [null, {}, { orders: "none" }, []]) expect(parseWorkOrdersPage(value)).toBeNull();
  });

  it("lists an order once: an entry that names an order already listed is counted, not shown", () => {
    const page = parseWorkOrdersPage({ orders: [wireOrder(), wireOrder({ version: 9 }), wireOrder({ id: "order-2" }), wireOrder()] });
    expect(page?.orders.map((read) => [read.id, read.version])).toEqual([["order-1", 3], ["order-2", 3]]);
    expect(page?.repeated).toBe(2);
    expect(page?.unreadable).toBe(0);
  });

  it("adds the next page to what was read: the earlier orders first, the counts summed, the cursor the new answer's", () => {
    const first = parseWorkOrdersPage({ orders: [wireOrder(), { id: "broken" }], next_cursor: "c-2" })!;
    const second = parseWorkOrdersPage({ orders: [wireOrder({ id: "order-2" }), wireOrder({ version: 8 }), "x"], next_cursor: "c-3" }, first)!;
    expect(second.orders.map((read) => [read.id, read.version])).toEqual([["order-1", 3], ["order-2", 3]]);
    expect([second.unreadable, second.repeated, second.nextCursor]).toEqual([2, 1, "c-3"]);
    // The last page has no cursor: the list then says of none that there is more.
    const last = parseWorkOrdersPage({ orders: [wireOrder({ id: "order-3" })], next_cursor: null }, second)!;
    expect(last.orders.map((read) => read.id)).toEqual(["order-1", "order-2", "order-3"]);
    expect("nextCursor" in last).toBe(false);
    // What the earlier pages did not show is still counted.
    expect([last.unreadable, last.repeated]).toEqual([2, 1]);
    // What was read is not changed by the page added to it, and an answer that is no list adds nothing.
    expect(first.orders.map((read) => read.id)).toEqual(["order-1"]);
    expect(parseWorkOrdersPage({ orders: "none" }, first)).toBeNull();
  });

  it("says the entries a list does not show, and nothing where it shows every entry", () => {
    expect(workOrdersNotShownWords({ unreadable: 0, repeated: 0 })).toEqual({});
    expect(workOrdersNotShownWords({ unreadable: 1, repeated: 0 })).toEqual({ unreadable: "1 work order of the answer could not be read and is not shown." });
    expect(workOrdersNotShownWords({ unreadable: 3, repeated: 1 })).toEqual({
      unreadable: "3 work orders of the answer could not be read and are not shown.",
      repeated: "1 entry of the answer names a work order that is already listed; it is shown once.",
    });
    expect(workOrdersNotShownWords({ unreadable: 0, repeated: 2 })).toEqual({ repeated: "2 entries of the answer name work orders that are already listed; each is shown once." });
  });
});

describe("how a work order stands", () => {
  it("marks an order by its state and its standing together", () => {
    const mark = (state: string, standing = "current") => workOrderMark({ state, standing });
    expect([mark("offered"), mark("accepted"), mark("closed")]).toEqual(["offered", "accepted", "closed"]);
    expect(mark("offered", "offer_expired_unobserved")).toBe("run_out");
    expect([mark("accepted", "holder_lapsed_unobserved"), mark("accepted", "item_ended_unobserved")]).toEqual(["stale_accepted", "stale_accepted"]);
    expect([mark("declined"), mark("withdrawn"), mark("superseded"), mark("expired"), mark("lapsed"), mark("severed")])
      .toEqual(["declined", "withdrawn", "replaced", "expired", "ended", "ended"]);
  });

  it("says not known for a state or a standing it has no words for, whatever the other says", () => {
    const mark = (state: string, standing: string) => workOrderMark({ state, standing });
    expect(mark("paused", "current")).toBe("not_known");
    expect(mark("offered", "holder_asleep")).toBe("not_known");
    expect(mark("accepted", "offer_expired_unobserved")).toBe("not_known");
    expect(mark("offered", "holder_lapsed_unobserved")).toBe("not_known");
    expect(mark("closed", "item_ended_unobserved")).toBe("not_known");
    expect(mark("constructor", "current")).toBe("not_known");
    const shown = workOrderShown(order({ state: "paused" }), "acceptor", at);
    expect([shown.mark, shown.label, shown.tone]).toEqual(["not_known", "Not known", "neutral"]);
    expect(shown.lines).toContain("How this order stands is not known to this console. Nothing is offered for it.");
  });

  it("says an offer by the side that asked, with the terms the read carries and the stated time as an instant", () => {
    expect(workOrderShown(order(), "acceptor", at)).toEqual({
      mark: "offered",
      label: "Offered",
      tone: "warn",
      lines: [
        "You are asked to take on this work: accepting creates the item, with you as its holder.",
        "It waits for your answer.",
        `The offer stands until ${UNTIL_WORDS}.`,
        "Accepted, the acceptor's claim on the item lasts 1 hour at a time.",
        "Note from the offerer: Thank you.",
      ],
    });
    const mine = workOrderShown(order({ kind: "transfer", terms: undefined }), "offerer", at);
    expect(mine.lines).toEqual(["You offered this item, whole: an acceptance hands it over.", "It waits for the acceptor's answer."]);
    expect(workOrderTermsLines(order({ terms: { holder_lease_seconds: 90 } }), at)).toEqual(["Accepted, the acceptor's claim on the item lasts 90 seconds at a time."]);
    expect(workOrderTermsLines(order({ terms: { holder_lease_seconds: 172_800 } }), at)).toEqual(["Accepted, the acceptor's claim on the item lasts 2 days at a time."]);
  });

  it("says of an offer whose time ran out that it did, when, and that nothing has recorded it", () => {
    const shown = workOrderShown(order({ standing: "offer_expired_unobserved" }), "acceptor", at);
    expect([shown.mark, shown.label]).toEqual(["run_out", "Run out"]);
    expect(shown.lines).toContain(`The offer's time ran out at ${UNTIL_WORDS}. It can no longer be accepted; no input has recorded that on the order yet.`);
    // A read that carries no stated time is not given one.
    expect(workOrderShown(order({ standing: "offer_expired_unobserved", terms: undefined }), "offerer", at).lines)
      .toContain("The offer's time ran out. It can no longer be accepted; no input has recorded that on the order yet.");
  });

  it("says an accepted order, one that is out of date, and how an order ended", () => {
    expect(workOrderShown(order({ state: "accepted" }), "acceptor", at).lines).toContain("You accepted it: you hold the item under this order.");
    expect(workOrderShown(order({ state: "accepted" }), "offerer", at).lines).toContain("The acceptor accepted it and holds the item under this order.");
    const stale = workOrderShown(order({ state: "accepted", standing: "holder_lapsed_unobserved" }), "offerer", at);
    expect([stale.mark, stale.label, stale.tone]).toEqual(["stale_accepted", "Accepted, out of date", "warn"]);
    expect(stale.lines).toContain("The acceptor no longer holds the item. No input has recorded that on the order yet.");
    expect(workOrderShown(order({ state: "accepted", standing: "item_ended_unobserved" }), "acceptor", at).lines)
      .toContain("The item ended outside this order. No input has recorded that on the order yet.");
    const closed = workOrderShown(order({ state: "closed", closure: { outcome: "completed", evidence: [{}, {}] } }), "offerer", at);
    expect(closed.lines).toEqual(expect.arrayContaining(["Closed as completed.", "The closure names 2 pieces of evidence."]));
    expect(workOrderShown(order({ state: "closed", closure: { outcome: "archived" } }), "offerer", at).lines).toContain("Closed.");
    expect(workOrderShown(order({ state: "declined" }), "offerer", at).lines).toContain("The acceptor declined it.");
    expect(workOrderShown(order({ state: "superseded" }), "offerer", at).label).toBe("Replaced");
    // An order that was ended is said so, with no cause the read does not carry.
    expect(workOrderShown(order({ state: "severed" }), "offerer", at).lines).toContain("It was ended without a closure.");
    expect(workOrderShown(order({ state: "lapsed" }), "offerer", at).lines).toContain("It ended without a closure: its holder no longer held the item.");
  });

  it("names a party by its title, never by its id, and what it is about by its own title", () => {
    const titles = (id: string) => (id === "mob/team/agent/scout" ? "Scout" : id === "mob/team/agent/blank" ? "" : undefined);
    expect(workOrderPartyWords(order().acceptor, titles)).toBe("Scout");
    // No title: a neutral word leads. The id is the row's detail and never the name.
    expect(PARTY_WITHOUT_A_TITLE).toBe("Another party");
    expect(workOrderPartyWords(order().offerer, titles)).toBe("Another party");
    expect(workOrderPartyWords({ kind: "local", ownerKind: "agent", ownerId: "mob/team/agent/blank" }, titles)).toBe("Another party");
    expect(workOrderPartyWords({ kind: "local", ownerKind: "principal", ownerId: "bo@example.com" }, () => undefined)).not.toContain("bo@example.com");
    expect(workOrderPartyWords({ kind: "counterpart", exchange: "partners" }, titles)).toBe("Another team, through a declared exchange");
    expect(workOrderPartyWords({ kind: "not_known" }, titles)).toBe("Not known");
    expect(workOrderSubjectTitle(order().subject, () => undefined)).toBe("Review the release notes");
    expect(workOrderSubjectTitle({ kind: "item", itemId: "item-7" }, (id) => (id === "item-7" ? "Ship the fix" : undefined))).toBe("Ship the fix");
    expect(workOrderSubjectTitle({ kind: "item", itemId: "item-7" }, () => undefined)).toBe("A work item");
    expect(workOrderSubjectTitle({ kind: "not_known" }, () => undefined)).toBe("Work this console cannot read");
  });
});

describe("what a row offers", () => {
  it("offers an action only for the side asked and the order as it was read", () => {
    expect(actionsOf(order(), "acceptor")).toEqual(["accept", "decline"]);
    expect(actionsOf(order(), "offerer")).toEqual(["withdraw"]);
    expect(actionsOf(order({ state: "accepted" }), "acceptor")).toEqual(["close"]);
    expect(actionsOf(order({ state: "accepted" }), "offerer")).toEqual(["sever"]);
    for (const state of ["closed", "declined", "withdrawn", "superseded", "expired", "lapsed", "severed", "paused"]) {
      for (const side of ["acceptor", "offerer"] as const) expect(actionsOf(order({ state }), side), `${state} ${side}`).toEqual([]);
    }
  });

  it("offers nothing for an order that is not current (run out, out of date, or not known), but its offerer's end of an accepted one", () => {
    for (const [state, standing] of [["offered", "offer_expired_unobserved"], ["accepted", "holder_lapsed_unobserved"], ["accepted", "item_ended_unobserved"], ["offered", "holder_asleep"], ["accepted", "holder_asleep"]]) {
      for (const side of ["acceptor", "offerer"] as const) {
        const ends = side === "offerer" && state === "accepted" && standing !== "holder_asleep";
        expect(actionsOf(order({ state, standing }), side), `${state} ${standing} ${side}`).toEqual(ends ? ["sever"] : []);
        expect(workOrderNoActionWords(order({ state, standing }), side, ALL)).toBeNull();
      }
    }
  });

  it("offers a write only on a door that says the console is not read-only", () => {
    expect(actionsOf(order(), "acceptor", ALL)).toEqual(["accept", "decline"]);
    expect(workOrderNoActionWords(order(), "acceptor", ALL)).toBeNull();
    // Only `false` writes: a door that says anything else, or nothing, is read as read-only.
    for (const door of NO_WORD) {
      const said = JSON.stringify(door);
      expect(actionsOf(order(), "offerer", door), said).toEqual([]);
      expect(actionsOf(order(), "acceptor", door), said).toEqual([]);
      expect(actionsOf(order({ state: "accepted" }), "acceptor", door), said).toEqual([]);
      expect(workOrderNoActionWords(order(), "offerer", door), said).toBe(WORK_ORDERS_READ_ONLY);
      expect(workOrderActionRequest("withdraw", order(), "offerer", door, "key").ok, said).toBe(false);
    }
  });

  it("offers the offerer the end of an accepted order: plainly where the read says the holder holds the item no longer, as a question to the host where it cannot tell", () => {
    // The read says the holder holds the item no longer (its claim is gone, or the item ended outside the order).
    for (const standing of ["holder_lapsed_unobserved", "item_ended_unobserved"]) {
      const gone = order({ state: "accepted", standing });
      expect(workOrderActions(gone, "offerer", ALL), standing).toEqual([{ action: "sever", label: "End this work order", confirm: SEVER_CONFIRM }]);
      expect(actionsOf(gone, "acceptor"), standing).toEqual([]);
      // Only a holder of this team's own work: an order held on the other side of an exchange is not ended here, and the row says so.
      const elsewhere = order({ state: "accepted", standing, acceptor: { kind: "counterpart", exchange: "x-1", generation: 1, party_ref: "p" } });
      expect(actionsOf(elsewhere, "offerer"), standing).toEqual([]);
      expect(workOrderWithheldWords(elsewhere, "offerer", ALL), standing).toEqual(["This work order is held on the other side of an exchange: it cannot be ended here."]);
      expect(workOrderWithheldWords(elsewhere, "acceptor", ALL), standing).toEqual([]);
      expect(workOrderWithheldWords(elsewhere, "offerer", READ_ONLY), standing).toEqual([]);
      expect(workOrderWithheldWords(gone, "offerer", ALL), standing).toEqual([]);
      expect(actionsOf(order({ state: "accepted", standing, acceptor: { kind: "team" } }), "offerer"), standing).toEqual([]);
    }
    // Either end has a second step: what is said before anything is sent, and the button that sends it.
    expect(SEVER_CONFIRM).toEqual({ words: "Ending a work order cannot be taken back.", label: "End the work order" });
    expect(SEVER_ASK_CONFIRM).toEqual({
      words: "The host will check whether this order can be ended. Ending it cannot be taken back.",
      label: "Ask the host to end it",
    });
    // The order reads as current: a read does not tell whether the holder's seat has ended, so the end is a question to the host.
    const current = order({ state: "accepted" });
    expect(workOrderActions(current, "offerer", ALL)).toEqual([{ action: "sever", label: "End it if the holder is gone", hint: SEVER_ASKS_THE_HOST, asksTheHost: true, confirm: SEVER_ASK_CONFIRM }]);
    expect(SEVER_ASKS_THE_HOST).toBe("Ask the host to check the holder. It decides from the seat and item as they stand now.");
    // ... and only where the read carries the holder's seat: the host ends nothing for a holder without one.
    const PERSON = { kind: "local", key: { kind: "principal", id: "bo@example.com" } };
    expect(actionsOf(order({ state: "accepted", acceptor: PERSON }), "offerer")).toEqual([]);
    for (const seat of [null, "inc-1", 2, false]) {
      expect(actionsOf(order({ state: "accepted", acceptor: { ...PERSON, seat } }), "offerer"), String(seat)).toEqual([]);
    }
    expect(actionsOf(order({ state: "accepted", acceptor: { kind: "counterpart", exchange: "x-1", generation: 1, party_ref: "p" } }), "offerer")).toEqual([]);
    // Only an accepted order, and a standing this console knows.
    expect(actionsOf(order(), "offerer")).toEqual(["withdraw"]);
    expect(actionsOf(order({ state: "closed" }), "offerer")).toEqual([]);
    expect(actionsOf(order({ state: "accepted", standing: "holder_asleep" }), "offerer")).toEqual([]);
    // A read-only console offers none, and says so.
    expect(actionsOf(current, "offerer", READ_ONLY)).toEqual([]);
    expect(workOrderNoActionWords(current, "offerer", READ_ONLY)).toBe(WORK_ORDERS_READ_ONLY);
    // The request names the order as it was read, and nothing else.
    expect(workOrderActionRequest("sever", current, "offerer", ALL, "key-9")).toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key-9" } });
    expect(workOrderActionRequest("sever", current, "acceptor", ALL, "key-9").ok).toBe(false);
    // No sever on a door that does not say the console may write.
    for (const door of [READ_ONLY, ...NO_WORD]) {
      expect(actionsOf(current, "offerer", door), JSON.stringify(door)).toEqual([]);
      expect(actionsOf(order({ state: "accepted", standing: "holder_lapsed_unobserved" }), "offerer", door), JSON.stringify(door)).toEqual([]);
      expect(workOrderActionRequest("sever", current, "offerer", door, "key-9").ok, JSON.stringify(door)).toBe(false);
    }
  });

  it("says a sever as ended only by the state its receipt gives: severed, lapsed, and nothing for any other", () => {
    const receipt = (state?: string) => ({ kind: "committed", orderId: "order-1", ...(state ? { state } : {}) }) as const;
    expect(workOrderOutcomeWords("sever", receipt("severed"), "order-1")).toEqual({ tone: "ok", text: "The work order is ended. The item is no longer held under it.", settled: true, done: true });
    expect(workOrderOutcomeWords("sever", receipt("lapsed"), "order-1")).toEqual({ tone: "ok", text: "The work order is ended: its holder held the item no longer.", settled: true, done: true });
    // A host that cannot tell ends nothing: an answer that does not say the order ended is not said as an end.
    for (const state of ["accepted", "closed", "withdrawn", undefined]) {
      expect(workOrderOutcomeWords("sever", receipt(state), "order-1"), String(state)).toEqual({ tone: "warn", text: WORK_ORDER_RECEIPT_MISMATCH, settled: false, done: false });
    }
  });

  it("offers nothing for a side that is neither, whatever the order", () => {
    const orders = [
      order(),
      order({ state: "accepted" }),
      order({ state: "accepted", standing: "holder_lapsed_unobserved" }),
      order({ state: "accepted", standing: "item_ended_unobserved" }),
      order({ standing: "offer_expired_unobserved" }),
      order({ state: "closed" }),
    ];
    for (const side of ["observer", "", "Offerer", undefined, null] as unknown as WorkOrderSide[]) {
      for (const read of orders) {
        const said = `${String(side)} ${read.state} ${read.standing}`;
        expect(workOrderActions(read, side, ALL), said).toEqual([]);
        expect(workOrderNoActionWords(read, side, READ_ONLY), said).toBeNull();
        expect(workOrderWithheldWords(read, side, ALL), said).toEqual([]);
        for (const action of ["accept", "decline", "withdraw", "close", "sever"] as WorkOrderAction[]) {
          expect(workOrderActionRequest(action, read, side, ALL, "key", { close: { outcome: "failed", evidence: "" } }).ok, `${said} ${action}`).toBe(false);
        }
      }
    }
  });

  it("offers nothing, and does not throw, where there is no door at all", () => {
    const draft = { ...emptyOfferDraft(), acceptor: "scout", title: "x" };
    for (const door of [null, undefined] as unknown as WorkOrderDoor[]) {
      expect(workOrderActions(order(), "acceptor", door)).toEqual([]);
      expect(workOrderActions(order({ state: "accepted" }), "offerer", door)).toEqual([]);
      expect(workOrderNoActionWords(order(), "acceptor", door)).toBe(WORK_ORDERS_READ_ONLY);
      expect(workOrderWithheldWords(order({ kind: "lend" }), "acceptor", door)).toEqual([]);
      expect(workOrderActionRequest("accept", order(), "acceptor", door, "key").ok).toBe(false);
      expect(offerClosedWords(door)).toBe(WORK_ORDERS_READ_ONLY);
      expect(offerRequest(draft, door, "key", 0)).toEqual({ ok: false, errors: {}, why: WORK_ORDERS_READ_ONLY });
    }
  });

  it("offers no acceptance of an order it cannot read (its kind, its subject, a party): declining stays, and the row says why", () => {
    const WITHHELD = "This console cannot read what this work order asks or who its parties are, so it cannot be accepted here. It can be declined.";
    const unread: Array<[string, Wire]> = [
      ["kind", { kind: "lend" }],
      ["no kind", { kind: undefined }],
      ["kind of the table's prototype", { kind: "constructor" }],
      ["subject", { subject: { bundle: ["a"] } }],
      ["offerer", { offerer: { kind: "guild", id: "x" } }],
      ["acceptor", { acceptor: { kind: "local", key: "scout" } }],
    ];
    for (const [what, members] of unread) {
      const read = order(members);
      expect(actionsOf(read, "acceptor"), what).toEqual(["decline"]);
      expect(workOrderWithheldWords(read, "acceptor", ALL), what).toEqual([WITHHELD]);
      expect(workOrderActionRequest("accept", read, "acceptor", ALL, "key").ok, what).toBe(false);
      expect(workOrderActionRequest("decline", read, "acceptor", ALL, "key").ok, what).toBe(true);
      // A read-only console says of itself that it offers nothing: no second line.
      expect(workOrderWithheldWords(read, "acceptor", READ_ONLY), what).toEqual([]);
      // The offerer's row of the same order accepts nothing anyway, and says nothing of it.
      expect(workOrderWithheldWords(read, "offerer", ALL), what).toEqual([]);
    }
    // An order it can read: both kinds, both subjects.
    for (const members of [{}, { kind: "transfer", subject: { item: { item_id: "item-7", item_revision: 4 } } }]) {
      expect(actionsOf(order(members), "acceptor")).toEqual(["accept", "decline"]);
      expect(workOrderWithheldWords(order(members), "acceptor", ALL)).toEqual([]);
    }
    // Nothing is said of an order that no longer waits.
    expect(workOrderWithheldWords(order({ kind: "lend", state: "accepted" }), "acceptor", ALL)).toEqual([]);
    expect(workOrderWithheldWords(order({ kind: "lend", standing: "offer_expired_unobserved" }), "acceptor", ALL)).toEqual([]);
  });

  it("offers no withdrawal of an offer the other team decides, told by the kind of the acceptor's party", () => {
    const abroad = order({ acceptor: { kind: "counterpart", exchange: "partners", generation: 2, party_ref: "x" } });
    expect(actionsOf(abroad, "offerer")).toEqual([]);
    expect(workOrderWithheldWords(abroad, "offerer", ALL)).toEqual(["The other team decides this offer on its own side: it cannot be withdrawn here."]);
    expect(workOrderActionRequest("withdraw", abroad, "offerer", ALL, "key").ok).toBe(false);
    expect(workOrderWithheldWords(abroad, "offerer", READ_ONLY)).toEqual([]);
    // The line is the offerer's: the acceptor's row of such an order says nothing of a withdrawal.
    expect(workOrderWithheldWords(abroad, "acceptor", ALL)).toEqual([]);
    // A local acceptor keeps the withdrawal, whoever it is: a member, a person, a party without a title.
    for (const acceptor of [undefined, { kind: "local", key: { kind: "principal", id: "bo@example.com" } }]) {
      const local = order(acceptor ? { acceptor } : {});
      expect(actionsOf(local, "offerer")).toEqual(["withdraw"]);
      expect(workOrderWithheldWords(local, "offerer", ALL)).toEqual([]);
    }
  });

  it("lets an operator end an order it read by its id, and nothing else, only where the door says the caller is one", () => {
    const OPERATOR: WorkOrderDoor = { readOnly: false, operator: true };
    expect(workOrderOperatorDoor(OPERATOR)).toBe(true);
    // Only `true` says so, and only on a console that may write: no read carries it, and nothing works it out.
    const NOT_ONE = [ALL, { readOnly: false, operator: false }, { readOnly: false, operator: "yes" }, { readOnly: false, operator: 1 }, { readOnly: true, operator: true }, { operator: true }, null, undefined]
      .map((door) => door as unknown as WorkOrderDoor);
    const gone = order({ state: "accepted", standing: "holder_lapsed_unobserved" });
    const current = order({ state: "accepted" });
    for (const door of NOT_ONE) {
      const said = JSON.stringify(door);
      expect(workOrderOperatorDoor(door), said).toBe(false);
      expect(workOrderOperatorActions(gone, door), said).toEqual([]);
      expect(workOrderOperatorActions(current, door), said).toEqual([]);
      expect(workOrderOperatorSeverRequest(gone, door, "key").ok, said).toBe(false);
    }
    // The same ends as the offerer has, in the same forms, each behind its second step.
    expect(workOrderOperatorActions(gone, OPERATOR)).toEqual([{ action: "sever", label: "End this work order", confirm: SEVER_CONFIRM }]);
    expect(workOrderOperatorActions(order({ state: "accepted", standing: "item_ended_unobserved" }), OPERATOR)).toEqual([{ action: "sever", label: "End this work order", confirm: SEVER_CONFIRM }]);
    expect(workOrderOperatorActions(current, OPERATOR)).toEqual([{ action: "sever", label: "End it if the holder is gone", hint: SEVER_ASKS_THE_HOST, asksTheHost: true, confirm: SEVER_ASK_CONFIRM }]);
    // Nothing for an order that is not an accepted one with a holder of this team that can be gone.
    const PERSON = { kind: "local", key: { kind: "principal", id: "bo@example.com" } };
    for (const members of [{}, { state: "closed" }, { state: "declined" }, { standing: "offer_expired_unobserved" }, { state: "accepted", standing: "holder_asleep" }, { state: "accepted", acceptor: PERSON },
      { state: "accepted", standing: "holder_lapsed_unobserved", acceptor: { kind: "counterpart", exchange: "x-1", generation: 1, party_ref: "p" } }]) {
      expect(workOrderOperatorActions(order(members), OPERATOR), JSON.stringify(members)).toEqual([]);
      expect(workOrderOperatorSeverRequest(order(members), OPERATOR, "key"), JSON.stringify(members))
        .toEqual({ ok: false, why: "This is not offered for the work order as it was read, so nothing was sent. Read the work orders again." });
    }
    // An operator answers no offer, withdraws none and closes none: the rows' own actions stay with the order's sides.
    expect(actionsOf(order(), "operator" as unknown as WorkOrderSide, OPERATOR)).toEqual([]);
    expect(actionsOf(current, "operator" as unknown as WorkOrderSide, OPERATOR)).toEqual([]);
    expect(workOrderActionRequest("accept", order(), "operator" as unknown as WorkOrderSide, OPERATOR, "key").ok).toBe(false);
    // The door's word gives the caller's own rows nothing more.
    expect(actionsOf(order(), "acceptor", OPERATOR)).toEqual(["accept", "decline"]);
    // The request names the order and the version that was read by the id, and the key is asked with that content.
    const seen: unknown[] = [];
    expect(workOrderOperatorSeverRequest(gone, OPERATOR, (content) => { seen.push(content); return "key-7"; }))
      .toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key-7" } });
    expect(seen).toEqual([{ order_id: "order-1", expected_version: 3 }]);
    expect(workOrderOperatorSeverRequest(gone, OPERATOR, " ")).toEqual({ ok: false, why: "The request has no key, so nothing was sent." });
    expect(OPERATOR_NOTHING_TO_END).toBe("Nothing can be ended for this work order as it reads: only an accepted work order whose holder is gone is ended here.");
  });

  it("shows an order to an operator as to nobody's side: no 'you', the same marks and lines", () => {
    const shown = workOrderShown(order(), "operator", at);
    expect(shown.mark).toBe("offered");
    expect(shown.lines[0]).toBe("New work is asked for: an acceptance creates the item for the acceptor.");
    expect(shown.lines[1]).toBe("It waits for the acceptor's answer.");
    const accepted = workOrderShown(order({ state: "accepted", kind: "transfer" }), "operator", at);
    expect(accepted.lines.slice(0, 2)).toEqual(["An item is offered, whole: an acceptance hands it over.", "The acceptor accepted it and holds the item under this order."]);
    for (const members of [{}, { state: "accepted" }, { state: "accepted", standing: "holder_lapsed_unobserved" }, { state: "closed" }, { kind: "transfer" }]) {
      // (Without the offerer's own note, which is the offerer's text and may say anything.)
      for (const line of workOrderShown(order({ ...members, terms: {} }), "operator", at).lines) expect(line, JSON.stringify(members)).not.toMatch(/\b[Yy]ou(r)?\b/);
    }
  });

  it("reads the id an operator typed without the space around it, and nothing as no id", () => {
    expect(workOrderIdOf("  order-9 ")).toBe("order-9");
    for (const none of ["", "   ", "\n"]) expect(workOrderIdOf(none), JSON.stringify(none)).toBeNull();
  });

  it("offers no write where the caller's listed methods hold no order write, and says that in its own sentence", () => {
    const SEES: WorkOrderDoor = { readOnly: false, writes: false };
    expect(WORK_ORDERS_NO_WRITE_ACCESS).toBe("You can see work orders here, but the host's access settings do not let you change them.");
    for (const side of ["acceptor", "offerer"] as const) {
      expect(actionsOf(order(), side, SEES)).toEqual([]);
      expect(workOrderNoActionWords(order(), side, SEES)).toBe(WORK_ORDERS_NO_WRITE_ACCESS);
    }
    expect(actionsOf(order({ state: "accepted" }), "acceptor", SEES)).toEqual([]);
    expect(actionsOf(order({ state: "accepted" }), "offerer", SEES)).toEqual([]);
    // A row whose state admits nothing says nothing of the door.
    expect(workOrderNoActionWords(order({ state: "closed" }), "acceptor", SEES)).toBeNull();
    expect(offerClosedWords(SEES)).toBe(WORK_ORDERS_NO_WRITE_ACCESS);
    expect(offerRequest({ ...emptyOfferDraft(), acceptor: "scout", title: "x" }, SEES, "key", 0)).toEqual({ ok: false, errors: {}, why: WORK_ORDERS_NO_WRITE_ACCESS });
    expect(workOrderActionRequest("accept", order(), "acceptor", SEES, "key").ok).toBe(false);
    // Nothing is withheld by name on such a door, and nobody is an operator on it: it says of itself that it changes nothing.
    expect(workOrderWithheldWords(order({ kind: "lend" }), "acceptor", SEES)).toEqual([]);
    expect(workOrderOperatorDoor({ readOnly: false, writes: false, operator: true })).toBe(false);
    // Read-only wins where both hold: that is true for everyone.
    const BOTH: WorkOrderDoor = { readOnly: true, writes: false };
    expect(workOrderNoActionWords(order(), "acceptor", BOTH)).toBe(WORK_ORDERS_READ_ONLY);
    expect(offerClosedWords(BOTH)).toBe(WORK_ORDERS_READ_ONLY);
    // Only `true` (or no word at all) leaves the writes: any other value closes them.
    for (const writes of [null, "true", 1, 0, "yes"]) {
      const door = { readOnly: false, writes } as unknown as WorkOrderDoor;
      expect(actionsOf(order(), "offerer", door), String(writes)).toEqual([]);
      expect(offerClosedWords(door), String(writes)).toBe(WORK_ORDERS_NO_WRITE_ACCESS);
    }
    // No word of it changes nothing, and `true` is as no word.
    expect(actionsOf(order(), "offerer", { readOnly: false })).toEqual(["withdraw"]);
    expect(actionsOf(order(), "offerer", { readOnly: false, writes: true })).toEqual(["withdraw"]);
    expect(offerClosedWords({ readOnly: false, writes: true })).toBeNull();
  });

  it("offers no write on a read-only console, and says so", () => {
    for (const side of ["acceptor", "offerer"] as const) {
      expect(actionsOf(order(), side, READ_ONLY)).toEqual([]);
      expect(workOrderNoActionWords(order(), side, READ_ONLY)).toBe(WORK_ORDERS_READ_ONLY);
    }
    expect(actionsOf(order({ state: "accepted" }), "acceptor", READ_ONLY)).toEqual([]);
    expect(offerClosedWords(READ_ONLY)).toBe(WORK_ORDERS_READ_ONLY);
    // A row whose state admits nothing says nothing of the door: its own lines say how it stands.
    expect(workOrderNoActionWords(order({ state: "closed" }), "acceptor", READ_ONLY)).toBeNull();
    expect(offerRequest({ ...emptyOfferDraft(), acceptor: "scout", title: "x" }, READ_ONLY, "key", 0)).toEqual({ ok: false, errors: {}, why: WORK_ORDERS_READ_ONLY });
    expect(workOrderActionRequest("withdraw", order(), "offerer", READ_ONLY, "key").ok).toBe(false);
  });
});

describe("the request of an action", () => {
  it("names the order, the version that was shown and the request's own key", () => {
    expect(workOrderActionRequest("accept", order(), "acceptor", ALL, "key-1")).toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key-1" } });
    expect(workOrderActionRequest("withdraw", order({ version: 9 }), "offerer", ALL, "key-2")).toEqual({ ok: true, params: { order_id: "order-1", expected_version: 9, operation_key: "key-2" } });
    expect(workOrderActionRequest("accept", order(), "acceptor", ALL, " ")).toEqual({ ok: false, why: "The request has no key, so nothing was sent." });
  });

  it("asks for the key only once the request can be built: no key is made for a request that is not sent", () => {
    let asked = 0;
    const key = () => {
      asked += 1;
      return `key-${asked}`;
    };
    const accepted = order({ state: "accepted" });
    // Not offered, a read-only door, a close form that cannot be sent: nothing is asked.
    expect(workOrderActionRequest("accept", order(), "offerer", ALL, key).ok).toBe(false);
    expect(workOrderActionRequest("accept", order(), "acceptor", READ_ONLY, key).ok).toBe(false);
    expect(workOrderActionRequest("close", accepted, "acceptor", ALL, key, { close: { outcome: "completed", evidence: "" } }).ok).toBe(false);
    expect(workOrderActionRequest("close", accepted, "acceptor", ALL, key).ok).toBe(false);
    expect(asked).toBe(0);
    // A request that is built asks once, and carries what it got.
    expect(workOrderActionRequest("accept", order(), "acceptor", ALL, key)).toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key-1" } });
    expect(asked).toBe(1);
    expect(workOrderActionRequest("close", accepted, "acceptor", ALL, key, { close: { outcome: "failed", evidence: "" } }))
      .toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key-2", outcome: "failed", evidence: [] } });
    expect(asked).toBe(2);
    // A key that is none sends nothing.
    expect(workOrderActionRequest("accept", order(), "acceptor", ALL, () => "  ")).toEqual({ ok: false, why: "The request has no key, so nothing was sent." });
    // A source of keys that fails is never reached by a request that is not built.
    const never = () => { throw new Error("no key may be made"); };
    expect(workOrderActionRequest("withdraw", order(), "acceptor", ALL, never).ok).toBe(false);
    expect(() => workOrderActionRequest("withdraw", order(), "offerer", ALL, never)).toThrow("no key may be made");
  });

  it("builds nothing for an action the order's row does not offer", () => {
    const NOT_OFFERED = { ok: false, why: "This is not offered for the work order as it was read, so nothing was sent. Read the work orders again." };
    expect(workOrderActionRequest("accept", order(), "offerer", ALL, "key")).toEqual(NOT_OFFERED);
    expect(workOrderActionRequest("withdraw", order(), "acceptor", ALL, "key")).toEqual(NOT_OFFERED);
    expect(workOrderActionRequest("close", order(), "acceptor", ALL, "key", { close: { outcome: "completed", evidence: "e1" } })).toEqual(NOT_OFFERED);
    expect(workOrderActionRequest("accept", order({ standing: "offer_expired_unobserved" }), "acceptor", ALL, "key")).toEqual(NOT_OFFERED);
    expect(workOrderActionRequest("accept", order(), "acceptor", READ_ONLY, "key")).toEqual(NOT_OFFERED);
  });

  it("includes the holder's result in the keyed request only on completion", () => {
    const close = { outcome: "completed", evidence: "e1", result: "Three checks complete." };
    const send = (outcome: string) => workOrderActionRequest("close", order({ state: "accepted" }), "acceptor", ALL, "key", { close: { ...close, outcome } });
    expect(send("completed")).toMatchObject({ ok: true, params: { result: close.result } });
    expect(send("failed")).not.toHaveProperty("params.result");
  });

  it("declines with a reason, and with the note where one was written", () => {
    expect(workOrderActionRequest("decline", order(), "acceptor", ALL, "key", { note: "  Not this week.  " }))
      .toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key", reason: { code: "unspecified", note: "Not this week." } } });
    expect(workOrderActionRequest("decline", order(), "acceptor", ALL, "key", { note: "  " }))
      .toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key", reason: { code: "unspecified" } } });
  });

  it("closes with the outcome and the evidence named, each once, and not as completed without evidence", () => {
    const accepted = order({ state: "accepted", version: 5 });
    expect(evidenceIdsOf(" e1, e2\ne1 ,, \n e3 ")).toEqual(["e1", "e2", "e3"]);
    expect(workOrderActionRequest("close", accepted, "acceptor", ALL, "key", { close: { outcome: "completed", evidence: "e1\ne2" } })).toEqual({
      ok: true,
      params: { order_id: "order-1", expected_version: 5, operation_key: "key", outcome: "completed", evidence: [{ kind: "item", evidence_id: "e1" }, { kind: "item", evidence_id: "e2" }] },
    });
    const NEEDS = "Closing as completed needs evidence: name at least one piece of evidence recorded on the item.";
    expect(closeDraftProblem({ outcome: "completed", evidence: " , " })).toBe(NEEDS);
    expect(workOrderActionRequest("close", accepted, "acceptor", ALL, "key", { close: { outcome: "completed", evidence: "" } })).toEqual({ ok: false, why: NEEDS });
    // A close that is not a completion needs none.
    expect(closeDraftProblem({ outcome: "cancelled", evidence: "" })).toBeNull();
    expect(workOrderActionRequest("close", accepted, "acceptor", ALL, "key", { close: { outcome: "failed", evidence: "" } }))
      .toEqual({ ok: true, params: { order_id: "order-1", expected_version: 5, operation_key: "key", outcome: "failed", evidence: [] } });
    // Only the outcomes a person can state here.
    expect(CLOSE_OUTCOMES.map((outcome) => outcome.value)).toEqual(["completed", "failed", "cancelled"]);
    expect(closeDraftProblem({ outcome: "handed_over", evidence: "e1" })).toBe("Choose how the work ended.");
    expect(workOrderActionRequest("close", accepted, "acceptor", ALL, "key")).toEqual({ ok: false, why: "Choose how the work ended." });
  });
});

describe("the offer form", () => {
  const NOW = Date.parse("2030-12-31T12:00:00Z");
  const draft = (members: Partial<OfferDraft> = {}): OfferDraft => ({ ...emptyOfferDraft(), acceptor: "scout", title: "Review the release notes", ...members });

  it("offers new work to a member by name, with only the terms the form states", () => {
    expect(offerRequest(draft(), ALL, "key-1", NOW)).toEqual({
      ok: true,
      params: { operation_key: "key-1", kind: "assign", acceptor: { kind: "member", member: "scout" }, subject: { proposed: { title: "Review the release notes" } } },
    });
    const full = offerRequest(draft({ description: " Before Friday. ", offerExpiresAtMs: Date.parse(UNTIL), holderLeaseSeconds: "3600", note: " Thank you. " }), ALL, "key-2", NOW);
    expect(full).toEqual({
      ok: true,
      params: {
        operation_key: "key-2",
        kind: "assign",
        acceptor: { kind: "member", member: "scout" },
        subject: { proposed: { title: "Review the release notes", description: "Before Friday." } },
        terms: { offer_expires_at: "2031-01-01T10:00:00.000Z", holder_lease_seconds: 3600, note: "Thank you." },
      },
    });
  });

  it("hands over an item with the revision the form showed, and not one it did not show", () => {
    expect(offerRequest(draft({ kind: "transfer", itemId: "item-7", itemRevision: 4 }), ALL, "key", NOW)).toEqual({
      ok: true,
      params: { operation_key: "key", kind: "transfer", acceptor: { kind: "member", member: "scout" }, subject: { item: { item_id: "item-7", item_revision: 4 } } },
    });
    expect(offerRequest(draft({ kind: "transfer", itemId: "item-7", itemRevision: null }), ALL, "key", NOW))
      .toEqual({ ok: false, errors: { item: "The console did not show this item's version, so it cannot be offered. Read the item again." } });
    expect(offerRequest(draft({ kind: "transfer" }), ALL, "key", NOW)).toEqual({ ok: false, errors: { item: "Choose the item to hand over." } });
  });

  it("says what is at fault in the form, field by field, and sends nothing", () => {
    expect(offerRequest({ ...emptyOfferDraft(), holderLeaseSeconds: "an hour", offerExpiresAtMs: NOW }, ALL, "key", NOW)).toEqual({
      ok: false,
      errors: {
        acceptor: "Choose who the work is offered to.",
        title: "Say what the work is, in a title.",
        offer_expires_at: "The time the offer stands until must be later than now.",
        holder_lease_seconds: "The lease is a whole number of seconds, from 1 to 31536000 (365 days).",
      },
    });
    for (const lease of ["0", "-5", "1.5", "1e3", "99999999999999999999"]) {
      expect(offerRequest(draft({ holderLeaseSeconds: lease }), ALL, "key", NOW).ok, lease).toBe(false);
    }
    // The lease is bounded by what the host takes: 365 days, and not one second more.
    expect(MAX_HOLDER_LEASE_SECONDS).toBe(31_536_000);
    const longest = offerRequest(draft({ holderLeaseSeconds: "31536000" }), ALL, "key", NOW);
    expect(longest.ok && longest.params.terms).toEqual({ holder_lease_seconds: 31_536_000 });
    expect(offerRequest(draft({ holderLeaseSeconds: "31536001" }), ALL, "key", NOW))
      .toEqual({ ok: false, errors: { holder_lease_seconds: "The lease is a whole number of seconds, from 1 to 31536000 (365 days)." } });
    expect(offerRequest(draft({ offerExpiresAtMs: Number.NaN }), ALL, "key", NOW).ok).toBe(false);
    expect(offerRequest(draft(), ALL, "", NOW)).toEqual({ ok: false, errors: {}, why: "The request has no key, so nothing was sent." });
  });

  it("asks for the offer's key only once the form can be sent", () => {
    let asked = 0;
    const key = () => {
      asked += 1;
      return `key-${asked}`;
    };
    expect(offerRequest(draft({ title: "" }), ALL, key, NOW).ok).toBe(false);
    expect(offerRequest(draft({ holderLeaseSeconds: "an hour" }), ALL, key, NOW).ok).toBe(false);
    expect(offerRequest(draft({ kind: "transfer" }), ALL, key, NOW).ok).toBe(false);
    expect(offerRequest(draft(), READ_ONLY, key, NOW).ok).toBe(false);
    expect(asked).toBe(0);
    const sent = offerRequest(draft(), ALL, key, NOW);
    expect(sent.ok && sent.params.operation_key).toBe("key-1");
    expect(asked).toBe(1);
    expect(offerRequest(draft(), ALL, () => " ", NOW)).toEqual({ ok: false, errors: {}, why: "The request has no key, so nothing was sent." });
  });

  it("says the time it states as the instant itself, and nothing where it states none", () => {
    expect(offerStatedTimeWords(draft({ offerExpiresAtMs: Date.parse(UNTIL) }), at)).toBe(`The offer stands until ${UNTIL_WORDS}. After that it can no longer be accepted.`);
    expect(offerStatedTimeWords(draft(), at)).toBeNull();
    expect(offerStatedTimeWords(draft({ offerExpiresAtMs: Number.NaN }), at)).toBeNull();
  });

  it("offers work only on a door that says the console is not read-only", () => {
    expect(offerClosedWords(ALL)).toBeNull();
    expect(offerRequest(draft(), ALL, "key", NOW).ok).toBe(true);
    for (const door of [READ_ONLY, ...NO_WORD]) {
      const said = JSON.stringify(door);
      expect(offerClosedWords(door), said).toBe(WORK_ORDERS_READ_ONLY);
      expect(offerRequest(draft(), door, "key", NOW), said).toEqual({ ok: false, errors: {}, why: WORK_ORDERS_READ_ONLY });
    }
  });
});

describe("the answer of a write", () => {
  it("reads the three outcomes, and nothing else as one", () => {
    const receipt = { order_id: "order-1", step: "decision", input: "accept", order_version: 4, state: "accepted" };
    expect(parseWorkOrderOutcome({ outcome: "committed", receipt })).toEqual({ kind: "committed", orderId: "order-1", state: "accepted" });
    expect(parseWorkOrderOutcome({ outcome: "replayed", receipt })).toEqual({ kind: "replayed", orderId: "order-1", state: "accepted" });
    expect(parseWorkOrderOutcome({ outcome: "conflict", input_key: "k", order_id: "order-1", step: "decision" })).toEqual({ kind: "conflict" });
    for (const value of [null, {}, { outcome: "done", receipt }, { outcome: "committed" }, { outcome: "committed", receipt: {} }, "committed"]) {
      expect(parseWorkOrderOutcome(value), JSON.stringify(value)).toBeNull();
    }
  });

  it("says what was done by the state the receipt gives, for the order that was named", () => {
    const committed = (state: string, orderId = "order-1") => ({ kind: "committed", orderId, state }) as const;
    const DONE = { tone: "ok", settled: true, done: true };
    expect(workOrderOutcomeWords("offer", committed("offered", "order-9"))).toEqual({ ...DONE, text: "The work was offered. It waits for the acceptor's answer." });
    expect(workOrderOutcomeWords("accept", committed("accepted"), "order-1")).toEqual({ ...DONE, text: "Accepted. You hold the item under this work order." });
    expect(workOrderOutcomeWords("decline", committed("declined"), "order-1").text).toBe("Declined.");
    expect(workOrderOutcomeWords("withdraw", committed("withdrawn"), "order-1").text).toBe("Withdrawn. The offer no longer stands.");
    expect(workOrderOutcomeWords("close", committed("closed"), "order-1").text).toBe("The work order is closed.");
  });

  it("affirms nothing of a receipt that is not of what was sent: another order, no state, or a state the write does not lead to", () => {
    const MISMATCH = { tone: "warn", text: WORK_ORDER_RECEIPT_MISMATCH, settled: false, done: false };
    expect(WORK_ORDER_RECEIPT_MISMATCH).toBe("The gateway's answer is not the receipt of what was sent, so the console cannot say whether this was done. The work orders are being read again.");
    // Another order.
    expect(workOrderOutcomeWords("accept", { kind: "committed", orderId: "order-2", state: "accepted" }, "order-1")).toEqual(MISMATCH);
    expect(workOrderOutcomeWords("withdraw", { kind: "replayed", orderId: "order-2", state: "withdrawn" }, "order-1")).toEqual(MISMATCH);
    // No state.
    expect(workOrderOutcomeWords("accept", { kind: "committed", orderId: "order-1" }, "order-1")).toEqual(MISMATCH);
    expect(workOrderOutcomeWords("offer", { kind: "committed", orderId: "order-9" })).toEqual(MISMATCH);
    // A state the write does not lead to, and a state of the table's prototype.
    const leads: Array<[WorkOrderWrite, string]> = [["offer", "offered"], ["accept", "accepted"], ["decline", "declined"], ["withdraw", "withdrawn"], ["close", "closed"]];
    for (const [write] of leads) {
      for (const [, state] of leads) {
        const words = workOrderOutcomeWords(write, { kind: "committed", orderId: "order-1", state }, "order-1");
        expect(words.done, `${write} ${state}`).toBe(leads.some(([w, s]) => w === write && s === state));
      }
      for (const state of ["paused", "constructor", "toString"]) {
        expect(workOrderOutcomeWords(write, { kind: "committed", orderId: "order-1", state }, "order-1"), `${write} ${state}`).toEqual(MISMATCH);
      }
    }
    // An offer names no order, so its receipt's order is not compared.
    expect(workOrderOutcomeWords("offer", { kind: "committed", orderId: "any", state: "offered" }).done).toBe(true);
  });

  it("says a repeat as a receipt of what was done then, not as how the order stands now, and a used key as nothing changed", () => {
    expect(WORK_ORDER_REPLAYED).toBe("This request was already taken before, and nothing was changed again. The work orders are being read again: see how it stands now.");
    for (const [write, state] of [["accept", "accepted"], ["withdraw", "withdrawn"], ["close", "closed"], ["sever", "severed"]] as Array<[WorkOrderWrite, string]>) {
      expect(workOrderOutcomeWords(write, { kind: "replayed", orderId: "order-1", state }, "order-1"), write).toEqual({ tone: "ok", text: WORK_ORDER_REPLAYED, settled: true, done: true });
    }
    expect(WORK_ORDER_REPLAYED).not.toMatch(/You hold|no longer stands|is closed|is ended/);
    expect(WORK_ORDER_KEY_CONFLICT).toBe("The host already took another request under this request's key, so this one changed nothing. The work orders are being read again: see what stands, then send this again if it is still wanted.");
    expect(workOrderOutcomeWords("offer", { kind: "conflict" })).toEqual({ tone: "warn", text: WORK_ORDER_KEY_CONFLICT, settled: true, done: false });
    expect(workOrderOutcomeWords("accept", { kind: "conflict" }, "order-1")).toEqual({ tone: "warn", text: WORK_ORDER_KEY_CONFLICT, settled: true, done: false });
    expect(WORK_ORDER_ANSWER_UNREADABLE).toBe("The gateway's answer could not be read, so the console cannot say whether this was done. The work orders are being read again.");
  });
});

describe("a refusal, in a sentence a person can act on", () => {
  /** Core's refusal codes, as its source lists them. */
  const CODES = [
    "actor_required", "not_intended_acceptor", "not_offerer", "not_holder", "stale_order_version", "order_state_mismatch", "offer_expired",
    "item_revision_moved", "old_owner_mismatch", "old_owner_lease_expired", "item_not_transferable", "acceptor_not_seated", "parent_not_held",
    "order_pending", "order_held", "order_close_required", "evidence_required", "evidence_unknown", "attention_target_occupied",
    "authority_not_live", "authority_fence_unsupported", "protocol_unsupported", "custody_stays_local", "counterpart_decides",
    "order_not_found", "operation_not_served", "authority_not_installed", "authority_not_known",
  ];
  const rpc = (kind: string, message = "refused", more: Wire = {}) => ({ rpcError: { code: WORK_ORDER_REFUSED_CODE, message, data: { kind, ...more } } });
  const words = (kind: string, message?: string) => workOrderRefusalWords(workOrderRefusalOf(rpc(kind, message))!);

  it("tells the order service's refusal by its code and data.kind, and any other answered error as the gateway's", () => {
    expect(workOrderRefusalOf(rpc("stale_order_version", "stale work order version", { order_id: "order-1", expected: 3, current: 4 })))
      .toEqual({ kind: "stale_order_version", data: { kind: "stale_order_version", order_id: "order-1", expected: 3, current: 4 }, detail: "stale work order version" });
    const denied = workOrderRefusalOf({ rpcError: { code: -32030, message: "access denied: workgraph.manage", data: { kind: "access_denied" } } });
    expect(denied).toEqual({ kind: "access_denied", data: { kind: "access_denied" }, detail: "access denied: workgraph.manage", origin: "gateway", code: -32030 });
    // The order code without a kind is no refusal of the order service.
    expect(workOrderRefusalOf({ rpcError: { code: WORK_ORDER_REFUSED_CODE, message: "x" } })?.origin).toBe("gateway");
    // No answer at all: nothing is known, and nothing is made of it.
    for (const lost of [new Error("timed out"), null, undefined, {}]) expect(workOrderRefusalOf(lost)).toBeNull();
  });

  it("reads a request the console never sent as the console's own, only where the error says so in so many words", () => {
    const notSent = Object.assign(new Error("Meta capability missing for meta/workgraph/orders/accept"), { workOrderNotSent: true });
    expect(workOrderRefusalOf(notSent)).toEqual({ kind: "", data: {}, detail: "Meta capability missing for meta/workgraph/orders/accept", origin: "console" });
    expect(workOrderRefusalWords(workOrderRefusalOf(notSent)!, "accept")).toBe("The console sent nothing: it cannot reach the work order door. Nothing was changed.");
    expect(workOrderRefusalSettles(workOrderRefusalOf(notSent)!)).toBe(true);
    // A read that was never sent says so, with no word of a change.
    expect(workOrderReadRefusalWords(workOrderRefusalOf(notSent)!)).toBe(WORK_ORDERS_READ_NOT_SENT);
    expect(WORK_ORDERS_READ_NOT_SENT).toBe("The console did not send this read: it cannot reach the work order door.");
    // Only `true` marks it: anything else is no answer at all, and nothing is made of it.
    for (const mark of ["true", 1, {}, false, null]) expect(workOrderRefusalOf(Object.assign(new Error("x"), { workOrderNotSent: mark })), String(mark)).toBeNull();
    // An answered error is the answer's, whatever mark it carries.
    const answered = Object.assign(new Error("x"), { workOrderNotSent: true, rpcError: { code: WORK_ORDER_REFUSED_CODE, message: "stale", data: { kind: "stale_order_version" } } });
    expect(workOrderRefusalOf(answered)?.kind).toBe("stale_order_version");
    expect(workOrderRefusalOf(answered)?.origin).toBeUndefined();
  });

  it("says the door's own answers each in a sentence of its own, told by the kind and never by the text", () => {
    const gateway = (code: number, kind?: string, message = "refused") => workOrderRefusalWords(workOrderRefusalOf({ rpcError: { code, message, ...(kind ? { data: { kind } } : {}) } })!);
    const DENIED = "The host's access settings do not allow you to do this with work orders. Nothing was changed.";
    expect(gateway(-32030, "access_denied", "access denied: workgraph.manage")).toBe(DENIED);
    expect(gateway(-32030)).toBe(DENIED);
    expect(gateway(-32010, "read_only")).toBe("This console is read-only. Nothing was changed.");
    expect(gateway(-32050, "workgraph_unavailable")).toBe("This host has no shared work ledger set up, so it keeps no work orders. Nothing was changed.");
    expect(gateway(-32051, "workgraph_error")).toBe("The host's work ledger answered an error. The console cannot say whether anything was changed. The work orders are being read again.");
    expect(gateway(-32602, undefined, "expected_version is required: the order version that was read")).toBe(GATEWAY_REQUEST_NOT_READ_WORDS);
    expect(GATEWAY_REQUEST_NOT_READ_WORDS).toBe("The gateway could not read the request as this console wrote it. Nothing was changed: reload the console, and tell the host's operator if it stays.");
    // Any other answered error, and a kind that is no key of the table, is the plain gateway sentence.
    for (const kind of [undefined, "internal", "constructor", "toString", "__proto__"]) expect(gateway(-32000, kind), String(kind)).toBe(GATEWAY_ERROR_WORDS);
    // The text decides nothing: a text that names another answer changes no sentence.
    expect(gateway(-32000, "internal", "access denied: workgraph.manage")).toBe(GATEWAY_ERROR_WORDS);
    expect(gateway(-32010, "read_only", "invalid params")).toBe("This console is read-only. Nothing was changed.");
    // The two tables do not read each other's codes: an order code the gateway answered under its own code is not the
    // order service's, and a door kind under the order service's code is a code this console does not know.
    expect(gateway(-32000, "not_offerer")).toBe(GATEWAY_ERROR_WORDS);
    expect(words("read_only")).toBe(UNKNOWN_REFUSAL_WORDS);
    expect(words("access_denied")).toBe(UNKNOWN_REFUSAL_WORDS);
  });

  it("does not infer a holder or seat fact from a sever refusal", () => {
    for (const message of ["the holder is seated", "the other team cannot be reached"]) {
      expect(workOrderRefusalWords(workOrderRefusalOf(rpc("order_state_mismatch", message))!, "sever")).toBe(words("order_state_mismatch"));
      expect(workOrderRefusalWords(workOrderRefusalOf(rpc(GENERIC_REFUSAL, message))!, "sever")).toBe(GENERIC_REFUSAL_WORDS);
    }
  });

  it("says a used key as what it tells: the host took another request under it", () => {
    expect(WORK_ORDER_KEY_CONFLICT).toBe("The host already took another request under this request's key, so this one changed nothing. The work orders are being read again: see what stands, then send this again if it is still wanted.");
    expect(workOrderOutcomeWords("offer", { kind: "conflict" })).toEqual({ tone: "warn", text: WORK_ORDER_KEY_CONFLICT, settled: true, done: false });
  });

  it("promises the details of a refused form value only where the answer carries a text", () => {
    const refused = (message?: string) => workOrderRefusalOf({ rpcError: { code: -32602, ...(message === undefined ? {} : { message }) } })!;
    for (const write of ["offer", "decline", "close"] as const) {
      expect(workOrderRefusalWords(refused("the offer is invalid: lease"), write), write).toBe(FORM_VALUE_NOT_TAKEN_WORDS);
      for (const none of [undefined, "", "   "]) expect(workOrderRefusalWords(refused(none), write), `${write} ${JSON.stringify(none)}`).toBe(FORM_VALUE_NOT_TAKEN_NO_DETAIL_WORDS);
    }
    expect(FORM_VALUE_NOT_TAKEN_NO_DETAIL_WORDS).toBe("The host did not take a value of the form. Nothing was changed: check the values, then send it again.");
    expect(FORM_VALUE_NOT_TAKEN_NO_DETAIL_WORDS).not.toMatch(/details/);
  });

  it("asks for the key of an act with what the request carries beside the key, so that another content is another request", () => {
    const seen: unknown[] = [];
    const key = (content: Readonly<Record<string, unknown>>) => { seen.push(content); return "key-1"; };
    const declined = workOrderActionRequest("decline", order(), "acceptor", ALL, key, { note: "Not this week." });
    expect(declined).toEqual({ ok: true, params: { order_id: "order-1", expected_version: 3, operation_key: "key-1", reason: { code: "unspecified", note: "Not this week." } } });
    const offered = offerRequest({ ...emptyOfferDraft(), acceptor: "scout", title: "Review" }, ALL, key, 0);
    expect(offered.ok).toBe(true);
    // The content is the request without its key: everything the door reads beside it.
    expect(seen).toEqual([
      { order_id: "order-1", expected_version: 3, reason: { code: "unspecified", note: "Not this week." } },
      { kind: "assign", acceptor: { kind: "member", member: "scout" }, subject: { proposed: { title: "Review" } } },
    ]);
  });

  it("has a sentence of its own for every code of Core's list, without the code in it", () => {
    expect([...REFUSALS_WITH_A_SENTENCE].sort()).toEqual([...CODES].sort());
    const sentences = CODES.map((code) => words(code));
    expect(new Set(sentences).size).toBe(CODES.length);
    sentences.forEach((sentence, index) => {
      expect(sentence, CODES[index]).not.toBe(UNKNOWN_REFUSAL_WORDS);
      expect(sentence, CODES[index]).toMatch(/^[A-Z].*\.$/);
      expect(sentence, CODES[index]).not.toContain("_");
    });
    expect(words("stale_order_version")).toBe("The work order changed since it was shown here. Nothing was changed. The work orders are being read again: decide on what is shown then.");
    expect(words("evidence_required")).toBe("Closing a work order as completed needs evidence. Nothing was changed: name evidence recorded on the item.");
    expect(words("not_offerer")).toBe("You did not offer this work order. Nothing was changed.");
    expect(words("not_holder")).toBe("You do not hold this item under the work order. Nothing was changed.");
    expect(words("attention_target_occupied")).toBe("The one who would take this work is attending to other work now. Nothing was changed: try again later.");
  });

  it("says of an answer that is no final answer that the host cannot say yet, and to try again: the same for an acceptance and an offer", () => {
    const NOT_YET = "The host could not confirm what this request depends on. Nothing was changed. You can try the same request again.";
    const refusal = workOrderRefusalOf(rpc("authority_not_known"))!;
    expect(workOrderRefusalWords(refusal)).toBe(NOT_YET);
    for (const write of ["accept", "offer", "decline", "close", "withdraw", "sever"] as const) {
      expect(workOrderRefusalWords(refusal, write), write).toBe(NOT_YET);
    }
    // It is none of the answers beside it: the one answer for several causes, an answer without words, or a refusal that is final.
    expect(NOT_YET).not.toBe(GENERIC_REFUSAL_WORDS);
    expect(NOT_YET).not.toBe(UNKNOWN_REFUSAL_WORDS);
    expect(NOT_YET).not.toMatch(/was not taken|cannot be|did not take/);
    // A retry is the same act, with the same key.
    expect(workOrderRefusalSettles(refusal)).toBe(false);
  });

  it("says that nothing was changed only where the door's answer says so", () => {
    const UNCHANGED = /[Nn]othing was (changed|done)/;
    // Of Core's codes, two are refused by an input that may itself have recorded what it found on the order.
    const MAY_RECORD = ["offer_expired", "order_state_mismatch"];
    for (const code of CODES) expect(UNCHANGED.test(words(code)), code).toBe(!MAY_RECORD.includes(code));
    expect(words("offer_expired")).toBe("The offer's time had run out, so this was not taken. The work orders are being read again: see how it stands now.");
    expect(words("order_state_mismatch")).toBe("The work order is not in the state this needs, so this was not taken. The work orders are being read again: see how it stands now.");
    // A code, a gateway error and a ledger error the console has no word of: it cannot say, and says so.
    const CANNOT_SAY = /cannot say whether anything was changed\. The work orders are being read again\.$/;
    expect(UNKNOWN_REFUSAL_WORDS).toBe("The request was refused with an answer this console has no words for. It cannot say whether anything was changed. The work orders are being read again.");
    expect(GATEWAY_ERROR_WORDS).toBe("The gateway answered an error. The console cannot say whether anything was changed. The work orders are being read again.");
    const ledger = workOrderRefusalWords(workOrderRefusalOf({ rpcError: { code: -32051, message: "disk", data: { kind: "workgraph_error", detail: "disk" } } })!);
    for (const sentence of [UNKNOWN_REFUSAL_WORDS, GATEWAY_ERROR_WORDS, ledger]) {
      expect(sentence).toMatch(CANNOT_SAY);
      expect(sentence).not.toMatch(UNCHANGED);
    }
    // A method the door does not have (no kind, the transport's own code) is such a gateway error.
    const notFound = workOrderRefusalOf({ rpcError: { code: -32601, message: "method not found" } })!;
    for (const write of [undefined, "sever", "offer"] as const) expect(workOrderRefusalWords(notFound, write), String(write)).toBe(GATEWAY_ERROR_WORDS);
    expect(workOrderRefusalSettles(notFound)).toBe(false);
  });

  it("says a request the gateway did not take by who wrote it: a form's value where a person typed one, the console otherwise", () => {
    const invalid = (message: string) => workOrderRefusalOf({ rpcError: { code: -32602, message } })!;
    expect(FORM_VALUE_NOT_TAKEN_WORDS).toBe("The host did not take a value of the form. Nothing was changed: the details say which value, so change it and send it again.");
    for (const write of ["offer", "decline", "close"] as const) {
      expect(workOrderRefusalWords(invalid("the offer is invalid: work order holder lease must be between 1 and 31536000 seconds"), write), write).toBe(FORM_VALUE_NOT_TAKEN_WORDS);
    }
    for (const write of ["accept", "withdraw", "sever", undefined] as const) {
      expect(workOrderRefusalWords(invalid("expected_version is required: the order version that was read"), write), String(write)).toBe(GATEWAY_REQUEST_NOT_READ_WORDS);
    }
    // The text decides nothing here either.
    expect(workOrderRefusalWords(invalid("expected_version is required"), "offer")).toBe(FORM_VALUE_NOT_TAKEN_WORDS);
    // A door answer with a kind keeps its own sentence under any write.
    const readOnly = workOrderRefusalOf({ rpcError: { code: -32010, message: "read only", data: { kind: "read_only" } } })!;
    expect(workOrderRefusalWords(readOnly, "offer")).toBe("This console is read-only. Nothing was changed.");
  });

  it("says 'you' where the caller is the party the plain sentence names, and only for that write", () => {
    const of = (kind: string, write?: WorkOrderWrite) => workOrderRefusalWords(workOrderRefusalOf(rpc(kind))!, write);
    const OWN: Array<[WorkOrderWrite, string, string]> = [
      ["offer", "item_revision_moved", "The item changed since this form showed it. Nothing was changed: read the item again, then offer it as it is now."],
      ["offer", "old_owner_mismatch", "You do not hold this item, so you cannot hand it over. Nothing was changed."],
      ["offer", "old_owner_lease_expired", "Your hold on this item has run out, so you cannot hand it over. Nothing was changed."],
      ["accept", "attention_target_occupied", "You are attending to other work now. Nothing was changed: try again later."],
      ["withdraw", "not_offerer", "You did not offer this work order, so you cannot withdraw it. Nothing was changed."],
      ["sever", "not_offerer", "You did not offer this work order, so you cannot end it. Nothing was changed."],
      ["sever", "item_revision_moved", "The item changed while this was decided. Nothing was changed. The work orders are being read again: decide on what is shown then."],
    ];
    const WRITES: WorkOrderWrite[] = ["offer", "accept", "decline", "withdraw", "close", "sever"];
    for (const [write, kind, sentence] of OWN) {
      expect(of(kind, write), `${write} ${kind}`).toBe(sentence);
      expect(sentence, `${write} ${kind}`).not.toBe(words(kind));
      // Every write without a sentence of its own for the code says the plain one.
      for (const other of WRITES.filter((w) => !OWN.some(([ownWrite, ownKind]) => ownWrite === w && ownKind === kind))) {
        expect(of(kind, other), `${other} ${kind}`).toBe(words(kind));
      }
    }
    // The plain sentences where the offerer is the other party.
    expect(words("item_revision_moved")).toBe("The item changed since it was offered. Nothing was changed: it has to be offered again as it is now.");
    expect(words("old_owner_mismatch")).toBe("The offerer does not hold this item, so it cannot be handed over. Nothing was changed.");
    expect(words("old_owner_lease_expired")).toBe("The offerer's hold on the item has run out, so it cannot be handed over. Nothing was changed.");
    // A write is read as the table's own key: a write of the prototype has no sentences.
    expect(of("not_offerer", "constructor" as unknown as WorkOrderWrite)).toBe(words("not_offerer"));
    expect(of("constructor", "sever")).toBe(UNKNOWN_REFUSAL_WORDS);
    // The generic refusal is one sentence under every write.
    for (const write of WRITES) expect(of(GENERIC_REFUSAL, write), write).toBe(GENERIC_REFUSAL_WORDS);
  });

  it("knows a refused read that says there is no work ledger, by the gateway's kind and nothing else", () => {
    const of = (code: number, kind?: string, message = "workgraph is not configured on this runtime") =>
      workOrderRefusalOf({ rpcError: { code, message, ...(kind ? { data: { kind } } : {}) } })!;
    expect(workOrdersUnavailableBy(of(-32041, "workgraph_unavailable"))).toBe(true);
    // Any other answer of the gateway, the same words in a text, and the same kind under the order service's code: not that.
    for (const other of [of(-32041), of(-32000, "workgraph_error"), of(-32030, "access_denied"), of(-32000, "internal", "workgraph_unavailable"), of(-32000, "constructor")]) {
      expect(workOrdersUnavailableBy(other), JSON.stringify(other)).toBe(false);
    }
    expect(workOrdersUnavailableBy(workOrderRefusalOf(rpc("workgraph_unavailable"))!)).toBe(false);
    expect(workOrdersUnavailableBy({ kind: "workgraph_unavailable", data: {}, detail: "", origin: "console" })).toBe(false);
  });

  it("says a refused read without a word of any change", () => {
    const gateway = (code: number, kind?: string) => workOrderReadRefusalWords(workOrderRefusalOf({ rpcError: { code, message: "refused", ...(kind ? { data: { kind } } : {}) } })!);
    expect(gateway(-32030, "access_denied")).toBe("The host's access settings do not let you see these work orders.");
    expect(gateway(-32030)).toBe("The host's access settings do not let you see these work orders.");
    expect(gateway(-32010, "read_only")).toBe("This console is read-only, and the host did not answer this read.");
    expect(gateway(-32050, "workgraph_unavailable")).toBe("This host has no shared work ledger set up, so it keeps no work orders.");
    expect(gateway(-32051, "workgraph_error")).toBe("The host's work ledger answered an error, so these work orders could not be read.");
    expect(WORK_ORDERS_READ_REFUSED).toBe("The host did not answer this read of work orders.");
    for (const [code, kind] of [[-32000, "internal"], [-32602, undefined], [-32601, undefined], [-32000, "constructor"], [-32000, "not_offerer"]] as Array<[number, string | undefined]>) {
      expect(gateway(code, kind), `${code} ${String(kind)}`).toBe(WORK_ORDERS_READ_REFUSED);
    }
    const core = (kind: string) => workOrderReadRefusalWords(workOrderRefusalOf(rpc(kind))!);
    expect(core("actor_required")).toBe("The host does not know who you are for work orders. Sign in, then read them again.");
    // The order service's other codes, a code it does not know and a door kind under the order code: the plain sentence.
    for (const kind of ["authority_not_installed", GENERIC_REFUSAL, "order_paused", "access_denied"]) expect(core(kind), kind).toBe(WORK_ORDERS_READ_REFUSED);
    // A read by an id the host shows no order for: one sentence for the host's one answer (no such order, or not one the caller may read).
    expect(core("order_not_found")).toBe(WORK_ORDER_NOT_FOUND_BY_ID);
    expect(WORK_ORDER_NOT_FOUND_BY_ID).toBe("The host shows no work order for this id: none has it, or it is not one you may read.");
    expect(gateway(-32000, "order_not_found")).toBe(WORK_ORDERS_READ_REFUSED);
    // A gateway error that happens to carry the order service's kind is the gateway's.
    expect(gateway(-32000, "actor_required")).toBe(WORK_ORDERS_READ_REFUSED);
    // None of the read sentences speaks of a change.
    const every = [gateway(-32030), gateway(-32010, "read_only"), gateway(-32050, "workgraph_unavailable"), gateway(-32051, "workgraph_error"), WORK_ORDERS_READ_REFUSED, core("actor_required"), WORK_ORDER_NOT_FOUND_BY_ID];
    for (const sentence of every) expect(sentence).not.toMatch(/chang|nothing was/i);
  });

  it("says the one generic refusal in one sentence that guesses no cause", () => {
    expect(GENERIC_REFUSAL).toBe("authority_not_live");
    expect(words(GENERIC_REFUSAL)).toBe(GENERIC_REFUSAL_WORDS);
    expect(GENERIC_REFUSAL_WORDS).toBe("The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed.");
    // It names no cause: not the acceptor, a seat, a declaration, or an access.
    expect(GENERIC_REFUSAL_WORDS).not.toMatch(/acceptor|member|seat|declar|access|hidden|not allowed|because/i);
  });

  it("says a code it does not know in the plain sentence, and never reads the refusal's text", () => {
    for (const code of ["order_paused", "constructor", "toString", "__proto__"]) expect(words(code), code).toBe(UNKNOWN_REFUSAL_WORDS);
    // The same code says the same sentence whatever its text says, also where the text names another refusal.
    expect(words("not_offerer", "the offer of work order order-1 expired at 2031-01-01T10:00:00Z")).toBe(words("not_offerer"));
    expect(words("order_paused", "stale work order version for order-1: expected 3, current 4")).toBe(UNKNOWN_REFUSAL_WORDS);
    expect(words(GENERIC_REFUSAL, "the designated acceptor has no seat now")).toBe(GENERIC_REFUSAL_WORDS);
  });

  it("knows which refusals settle an act: the ones it has a sentence for, and none it cannot read", () => {
    for (const code of CODES) expect(workOrderRefusalSettles(workOrderRefusalOf(rpc(code))!), code).toBe(code !== "authority_not_known");
    // A code it does not know does not, nor does a key of the table's prototype.
    for (const code of ["order_paused", "constructor", "toString", "includes", "length"]) expect(workOrderRefusalSettles(workOrderRefusalOf(rpc(code))!), code).toBe(false);
    const gateway = (code: number, kind?: string) => workOrderRefusalSettles(workOrderRefusalOf({ rpcError: { code, message: "x", ...(kind ? { data: { kind } } : {}) } })!);
    // The door's own answers that say nothing was changed settle; the ledger's error and any other error do not.
    expect([gateway(-32030, "access_denied"), gateway(-32030), gateway(-32010, "read_only"), gateway(-32050, "workgraph_unavailable"), gateway(-32602)]).toEqual([true, true, true, true, true]);
    expect([gateway(-32051, "workgraph_error"), gateway(-32000, "internal"), gateway(-32601), gateway(-32000), gateway(-32000, "not_offerer"), gateway(-32000, "constructor")])
      .toEqual([false, false, false, false, false, false]);
    // What the console itself did not send changed nothing.
    expect(workOrderRefusalSettles({ kind: "", data: {}, detail: "", origin: "console" })).toBe(true);
  });
});
