import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ConversationRichToolCallBlock } from "@console-core";
import { DecisionRecord } from "./decision-record";

const args = { responsibility_id: "resp_flight", ruling_id: "ruling_hold" };
const agent = {
  source: "mob_member",
  party: {
    kind: "local", key: { kind: "agent", id: "mob/flight/agent/chair" },
    seat: { mob_incarnation: "0190a7c8-1111-4222-8333-444455556666", member_generation: 7 },
  },
};
const principal = {
  source: "host_principal",
  party: { kind: "local", key: { kind: "principal", id: "office" } },
};
const ruling = {
  id: args.ruling_id, responsibility: args.responsibility_id, proposal: "proposal_check",
  decider: agent, grant: { reference: "chair-v2", source: { kind: "principal", key: principal.party.key } },
  state: "operative", supersedes: "ruling_earlier", verdict: "rejected", scope: ["flight.launch"],
  affects: ["work_launch"], statement: "Hold.", ruled_at: "2026-12-01T01:09:10Z",
};
const proposal = {
  id: ruling.proposal, responsibility: ruling.responsibility, proposer: principal,
  ruling: ruling.id, state: "ruled", question: "  Check controls once.\nVerify fuel.  ",
  answers: [{
    by: agent, text: "I prefer daily checks.", interpretation: {
      quote: "Check controls once.", strength: "preference", certainty: "low",
      duration: "once", context: "Preparing for launch.",
    },
  }],
};
const result = { ruling_id: ruling.id, trace: { decision: { ruling }, proposal } };

function block(output: unknown = result, input: unknown = args): ConversationRichToolCallBlock {
  return {
    name: "workgraph_register_read", type: "tool-call", toolCallId: "read", status: "success",
    completionEvidence: { source: "session-history", toolCallId: "read", outcome: "success" },
    arguments: JSON.stringify(input), result: JSON.stringify(output),
  };
}

describe("recorded register reads", () => {
  it("distinguishes the agent's seat from the grantor, proposer, speaker and discussion", () => {
    render(<DecisionRecord block={block({ ...result, original_speaker: "invented" })} />);
    expect(screen.getByText("Rejected · Operative at read")).toBeTruthy();
    expect(screen.getByText(/^Agent mob\/flight\/agent\/chair · generation 7/)).toBeTruthy();
    expect(screen.getByText("chair-v2 · Principal office")).toBeTruthy();
    expect(screen.getByText("Unavailable in this read")).toBeTruthy();
    expect(screen.queryByText(/invented/)).toBeNull();
    expect(screen.getByText("No reason recorded")).toBeTruthy();
    expect(screen.getByText("Proposed by Principal office")).toBeTruthy();
    expect(screen.getByText(/Check controls once.*Verify fuel/).textContent).toBe(proposal.question);
    expect(screen.getByText(/Participant interpretation/).textContent).toContain("low certainty");
    expect(screen.getByText("ruling_earlier")).toBeTruthy();
  });

  it("switches between the exact earlier and replacing decisions without following links", () => {
    const earlier = { ...ruling, id: "ruling_earlier", reason: "Original reason.", state: "superseded",
      supersedes: undefined, superseded_by: ruling.id, verdict: "approved", proposal: "proposal_old" };
    render(<DecisionRecord block={block({
      responsibility: { id: ruling.responsibility, work: "work_launch" },
      operative: [{ ruling }], superseded: [{ ruling: earlier }],
    }, { work_id: "work_launch" })} />);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: earlier.id } });
    expect(screen.getByText("Approved · Superseded")).toBeTruthy();
    expect(screen.getByText("Original reason.")).toBeTruthy();
    expect(screen.getByText("Replaced by").nextSibling?.textContent).toBe(ruling.id);
  });

  it("keeps the inherited origin without assigning it a local proposal", () => {
    const trace = { decision: { ruling, inherited_from: ruling.responsibility }, proposal };
    render(<DecisionRecord block={block({ ...result, trace }, { ...args, responsibility_id: "resp_child" })} />);
    expect(screen.getByText("Inherited from").nextSibling?.textContent).toBe(ruling.responsibility);
    expect(screen.queryByText("Proposed by Principal office")).toBeNull();
  });

  it("only shows a topic read of the requested work and exact topic", () => {
    const input = { work_id: "work_launch", topic: "flight.launch" };
    const page = { ...input, operative: [{ ruling }] };
    const { rerender } = render(<DecisionRecord block={block(page, input)} />);
    expect(screen.getByText("flight.launch")).toBeTruthy();
    rerender(<DecisionRecord block={block(page, { ...input, topic: "flight" })} />);
    expect(screen.queryByRole("region")).toBeNull();
  });

  it("explains an absent trace without treating it as a denial or permission", () => {
    render(<DecisionRecord block={block({ ...result, trace: null })} />);
    expect(screen.getByText("No unique ruling for ruling_hold in this read.")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("leaves unknown, ambiguous and inconsistent results in the raw tool view", () => {
    for (const sample of [
      { ...block(), name: "other_tool" },
      { ...block(), completionEvidence: undefined },
      { ...block(), result: "{partial" },
      { ...block(), completionEvidence: { ...block().completionEvidence!, toolCallId: "different" } },
      block(result, { ...args, work_id: "work_launch" }),
      block(result, { ...args, topic: "flight.launch" }),
      block(result, { ...args, responsibility_id: "resp_other" }),
      block({ ...result, ruling_id: "other" }),
      block({ ...result, trace: { decision: { ruling: { ...ruling, id: "other" } } } }),
      block({ ...result, trace: { decision: { ruling: { ...ruling, exceptions: [{}] } } } }),
      block({ responsibility: { id: ruling.responsibility, work: "work_launch" },
        operative: [{ ruling }, { ruling }] }, { work_id: "work_launch" }),
    ]) {
      const { container } = render(<DecisionRecord block={sample} />);
      expect(container.childElementCount).toBe(0);
    }
  });
});
