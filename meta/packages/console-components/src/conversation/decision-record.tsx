// The conversation already contains the result the register disclosed.
// Display that snapshot only. A tool call never authenticates a speaker or
// establishes that a grant or decision still applies.
import { useState } from "react";
import type { ConversationRichToolCallBlock } from "@console-core";
import { CopyButton } from "../copy-button";

type Row = Record<string, unknown>;

function row(value: unknown): value is Row {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function text(value: unknown): value is string {
  return typeof value === "string" && !!value.trim();
}

function strings(value: unknown): value is string[] {
  return Array.isArray(value) && value.length > 0 && value.every(text);
}

function actor(value: unknown): string | undefined {
  if (!row(value) || !row(value.party)) return;
  const { party, source } = value;
  if (party.kind === "counterpart" && source === "counterpart" && text(party.party_ref)
    && text(party.exchange) && Number.isSafeInteger(party.generation)) {
    return `Counterpart ${party.party_ref} · ${party.exchange} · generation ${party.generation}`;
  }
  if (party.kind !== "local" || !row(party.key) || !text(party.key.id)) return;
  if (source === "host_principal" && party.key.kind === "principal" && party.seat == null) {
    return `Principal ${party.key.id}`;
  }
  if (source === "mob_member" && party.key.kind === "agent" && row(party.seat)
    && text(party.seat.mob_incarnation) && Number.isSafeInteger(party.seat.member_generation)) {
    return `Agent ${party.key.id} · generation ${party.seat.member_generation} · mob ${party.seat.mob_incarnation}`;
  }
}

function grantSource(value: unknown): string {
  if (row(value)) {
    if (value.kind === "host_declaration" && text(value.reference)) return `Host declaration ${value.reference}`;
    if (value.kind === "principal" && row(value.key) && value.key.kind === "principal" && text(value.key.id)) {
      return `Principal ${value.key.id}`;
    }
  }
  return "Source unavailable";
}

function decision(value: unknown) {
  if (!row(value) || !row(value.ruling)) return;
  const { ruling, inherited_from: inherited } = value;
  const { id, statement, reason, verdict, responsibility, scope, affects, grant, proposal,
    state, supersedes, superseded_by: replacedBy, ruled_at: at } = ruling;
  const decider = actor(ruling.decider);
  if (!text(id) || !text(statement) || !text(responsibility) || !text(proposal) || !text(at)
    || !strings(scope) || !strings(affects) || !decider || !row(grant) || !text(grant.reference)
    || (reason != null && !text(reason)) || (supersedes != null && !text(supersedes))
    || (inherited != null && inherited !== responsibility)
    || (verdict !== "approved" && verdict !== "rejected")
    || !(state === "operative" && replacedBy == null || state === "superseded" && text(replacedBy))) return;
  const exceptions: string[] = [];
  if (ruling.exceptions !== undefined) {
    if (!Array.isArray(ruling.exceptions)) return;
    for (const item of ruling.exceptions) {
      if (!row(item) || !text(item.text) || (item.work != null && !text(item.work))) return;
      exceptions.push(item.work ? `${item.work} · ${item.text}` : item.text);
    }
  }
  return {
    id, statement, verdict, responsibility, scope, affects, proposal, state, at, decider, exceptions,
    reason: text(reason) ? reason : "No reason recorded", inherited: inherited != null,
    replaces: text(supersedes) ? supersedes : undefined,
    replacedBy: text(replacedBy) ? replacedBy : undefined,
    grant: `${grant.reference} · ${grantSource(grant.source)}`,
  };
}

type Ruling = NonNullable<ReturnType<typeof decision>>;
type Snapshot = {
  selector: { responsibility_id: string } | { work_id: string };
  items: Ruling[];
  proposal?: unknown;
};

function read(args: Row, result: Row): Snapshot | { missing: string } | undefined {
  if (Object.entries(args).some(([key, value]) =>
    !["work_id", "responsibility_id", "ruling_id", "topic"].includes(key) || (value != null && !text(value)))) return;
  let selector: Snapshot["selector"];
  if (text(args.responsibility_id) && args.work_id == null) selector = { responsibility_id: args.responsibility_id };
  else if (text(args.work_id) && args.responsibility_id == null) selector = { work_id: args.work_id };
  else return;
  if (text(args.ruling_id)) {
    if (args.topic != null || result.ruling_id !== args.ruling_id) return;
    if (result.trace === null) return { missing: args.ruling_id };
    if (!row(result.trace)) return;
    const item = decision(result.trace.decision);
    if (!item || item.id !== args.ruling_id) return;
    if ("responsibility_id" in selector) {
      const local = selector.responsibility_id === item.responsibility;
      if (local === item.inherited) return;
    } else if (item.inherited && !item.affects.includes(selector.work_id)) return;
    return { selector, items: [item], proposal: result.trace.proposal };
  }
  const items: Ruling[] = [];
  const ids = new Set<string>();
  const owner = result.responsibility;
  if (text(args.topic)) {
    if (args.topic !== result.topic || !text(result.work_id)
      || (args.work_id && args.work_id !== result.work_id)) return;
  } else if (!row(owner) || !text(owner.id) || !text(owner.work)
    || (args.work_id && args.work_id !== owner.work)
    || (args.responsibility_id && args.responsibility_id !== owner.id)) return;
  for (const state of ["operative", "superseded"]) {
    const rows = result[state];
    if (rows === undefined) continue;
    if (!Array.isArray(rows)) return;
    for (const value of rows) {
      const item = decision(value);
      if (!item || item.state !== state || ids.has(item.id)) return;
      if (text(args.topic) && (state !== "operative" || !item.scope.includes(args.topic)
        || !item.affects.includes(String(result.work_id)))) return;
      if (row(owner) && !item.inherited && item.responsibility !== owner.id) return;
      ids.add(item.id);
      items.push(item);
    }
  }
  if (items.length) return { selector, items };
}

function Discussion({ proposal, item }: { proposal: unknown; item: Ruling }) {
  // Only show deliberation linked by Core's exact trace, never a local
  // text match or a proposal found by searching a parent responsibility.
  if (item.inherited || !row(proposal) || proposal.id !== item.proposal
    || proposal.ruling !== item.id || proposal.responsibility !== item.responsibility
    || proposal.state !== "ruled" || !text(proposal.question)) return null;
  const question = proposal.question;
  const proposer = actor(proposal.proposer);
  if (!proposer) return null;
  return (
    <details>
      <summary>Proposal and participant answers</summary>
      <p>Proposed by {proposer}</p>
      <blockquote>{question}</blockquote>
      {Array.isArray(proposal.answers) && proposal.answers.map((answer, i) => {
        if (!row(answer) || !text(answer.text)) return null;
        const by = actor(answer.by);
        const reading = answer.interpretation;
        return (
          <div key={i}>
            <strong>Answer by {by ?? "unavailable participant"}</strong>
            <p>{answer.text}</p>
            {row(reading) && text(reading.quote) && question.includes(reading.quote) && text(reading.strength)
              && text(reading.certainty) && text(reading.duration) && text(reading.context)
              && <p>Participant interpretation of “{reading.quote}” · {reading.strength} · {reading.certainty} certainty · {reading.duration}<br />{reading.context}</p>}
          </div>
        );
      })}
    </details>
  );
}

function DecisionSnapshot({ snapshot }: { snapshot: Snapshot }) {
  const [selected, select] = useState("");
  const { items, selector, proposal } = snapshot;
  const item = items.find(({ id }) => id === selected) ?? items[0];
  return (
    <section className="cc-decision-record" aria-label="Recorded decision">
      <div className="cc-decision-record__head">
        <strong>{item.verdict === "approved" ? "Approved" : "Rejected"} · {item.replacedBy ? "Superseded" : "Operative at read"}</strong>
        <CopyButton key={item.id} label="Copy ruling reference"
          text={() => JSON.stringify({ ...selector, ruling_id: item.id })} />
      </div>
      {items.length > 1
        ? <select aria-label="Find a ruling" value={item.id} onChange={event => select(event.target.value)}>
            {items.map(choice => <option key={choice.id} value={choice.id}>{choice.id} · {choice.verdict} · {choice.state}</option>)}
          </select>
        : <code>{item.id}</code>}
      <blockquote>{item.statement}</blockquote>
      <dl>
        <dt>Decided by</dt><dd>{item.decider}</dd>
        <dt>Reason</dt><dd>{item.reason}</dd>
        <dt>Original speaker</dt><dd>Unavailable in this read</dd>
        <dt>Grant at decision</dt><dd>{item.grant}</dd>
        <dt>Scope</dt><dd>{item.scope.join(", ")}</dd>
        <dt>Work</dt><dd>{item.affects.join(", ")}</dd>
        {item.exceptions.map((exception, i) => <div key={i}><dt>Exception</dt><dd>{exception}</dd></div>)}
        <dt>{item.inherited ? "Inherited from" : "Responsibility"}</dt><dd>{item.responsibility}</dd>
        <dt>Proposal</dt><dd>{item.proposal}</dd>
        {item.replaces && <><dt>Replaces</dt><dd>{item.replaces}</dd></>}
        {item.replacedBy && <><dt>Replaced by</dt><dd>{item.replacedBy}</dd></>}
        <dt>Decided at</dt><dd>{item.at}</dd>
      </dl>
      <Discussion proposal={proposal} item={item} />
      <small>Snapshot only. Use the copied reference with workgraph_register_read to check again. A citation grants no permission.</small>
    </section>
  );
}

export function DecisionRecord({ block }: { block: ConversationRichToolCallBlock }) {
  const evidence = block.completionEvidence;
  if (block.name !== "workgraph_register_read" || !block.result || block.status !== "success"
    || evidence?.outcome !== "success" || evidence.toolCallId !== block.toolCallId
    || (evidence.source !== "runtime-result" && evidence.source !== "session-history")) return null;
  try {
    const args: unknown = JSON.parse(block.arguments);
    const result: unknown = JSON.parse(block.result);
    if (!row(args) || !row(result)) return null;
    const snapshot = read(args, result);
    if (!snapshot) return null;
    if ("missing" in snapshot) return <div className="cc-decision-record">No unique ruling for {snapshot.missing} in this read.</div>;
    return <DecisionSnapshot snapshot={snapshot} />;
  } catch {
    // A partial or unrecognized result remains available in the raw tool view.
    return null;
  }
}
