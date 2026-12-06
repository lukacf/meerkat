/**
 * Decision cards of changes of long-term agents: each says that a person
 * cannot approve their own request, none holds a control for approving, and
 * the card of a request this page made offers its withdrawal.
 */
import { fireEvent, render, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { DecisionCardList } from "./DecisionCard";
import { decisionKindWords, isIdentityChangeDecision, type DecisionCardView } from "./decision-cards";

const NOW = Date.UTC(2030, 0, 1, 9, 0, 0);

function card(overrides: Partial<DecisionCardView> & { decisionId: string; kind: string }): DecisionCardView {
  return { phase: "open", deadlineAtMs: NOW + 3_600_000, statusOnly: false, ...overrides };
}

const whole = card({
  decisionId: "decision-whole",
  kind: "identity.update",
  approverId: "owner",
  approverName: "Owner",
  requester: 'principal:["human","example","carol"]',
  requesterName: "carol",
  rendering: "action: update",
});
const own = card({ decisionId: "decision-own", kind: "identity.create", statusOnly: true });
const other = card({ decisionId: "decision-other", kind: "tool_grant.issue", statusOnly: true });

describe("decision cards of agent changes", () => {
  it("names a change of a long-term agent in words", () => {
    expect(isIdentityChangeDecision("identity.create")).toBe(true);
    expect(isIdentityChangeDecision("tool_grant.issue")).toBe(false);
    expect(decisionKindWords("identity.create")).toBe("New long-term agent");
    expect(decisionKindWords("identity.update")).toBe("Change of a long-term agent");
    expect(decisionKindWords("identity.archive")).toBe("Archive of a long-term agent");
    expect(decisionKindWords("identity.unarchive")).toBe("Unarchive of a long-term agent");
    expect(decisionKindWords("identity.remove")).toBe("Removal of a long-term agent");
    expect(decisionKindWords("identity.adopt")).toBe("Release of an agent from configuration");
    // Another kind reads as before.
    expect(decisionKindWords("tool_grant.issue")).toBe("Tool grant issue");
  });

  it("says a person cannot approve their own request, and holds no control for approving", () => {
    const view = render(<DecisionCardList cards={[whole, own, other]} signedIn />);
    const wholeCard = view.getByTestId("decision-card:decision-whole");
    expect(wholeCard.querySelector(".cc-decision__hint")?.textContent)
      .toBe("Decide where it was presented. A person cannot approve their own request.");
    const ownCard = view.getByTestId("decision-card:decision-own");
    expect(ownCard.querySelector(".cc-decision__note")?.textContent)
      .toBe("You asked for this change. Only its approvers see what it holds, and a person cannot approve their own request.");
    // A decision of another kind reads as it did.
    expect(view.getByTestId("decision-card:decision-other").querySelector(".cc-decision__note")?.textContent)
      .toBe("You asked for this decision. Only its approvers see what it holds.");
    // No card offers a decision, and none a withdrawal the page cannot name.
    for (const element of [wholeCard, ownCard]) {
      expect(within(element).queryByTestId("decision-card-withdraw")).toBeNull();
      expect(Array.from(element.querySelectorAll("button")).some((button) => /approve|reject|decide/i.test(button.textContent || ""))).toBe(false);
    }
  });

  it("names who asked and keeps the person's key under Technical details only", () => {
    const view = render(<DecisionCardList cards={[whole]} signedIn />);
    const element = view.getByTestId("decision-card:decision-whole");
    // The card names the requester as people know them.
    expect(element.querySelector(".cc-decision__requester")?.textContent).toBe("carol");
    // Outside the Technical details the key is nowhere: no text, no
    // tooltip, no other attribute.
    for (const node of [element, ...Array.from(element.querySelectorAll("*"))]) {
      if (node.closest(".cc-approval__details")) continue;
      for (const attribute of Array.from(node.attributes)) {
        expect(`${attribute.name}=${attribute.value}`).not.toContain("principal:");
      }
    }
    // It is text in one place: the collapsed Technical details.
    const holders = Array.from(element.querySelectorAll("*")).filter((node) =>
      Array.from(node.childNodes).some((child) => child.nodeType === 3 && (child.textContent || "").includes("principal:")));
    expect(holders.length).toBeGreaterThan(0);
    for (const node of holders) expect(node.closest(".cc-approval__details")).not.toBeNull();
    expect((element.querySelector(".cc-approval__details") as HTMLDetailsElement).open).toBe(false);
  });

  it("offers the withdrawal on the open card of a request this page made, and only there", async () => {
    const withdraw = vi.fn(async () => null as { sentence: string; detail?: string } | null);
    const closed = card({ decisionId: "decision-closed", kind: "identity.create", phase: "withdrawn", statusOnly: true });
    const ownOther = card({ decisionId: "decision-grant", kind: "tool_grant.issue", statusOnly: true });
    const view = render(
      <DecisionCardList
        cards={[whole, own, closed, ownOther]}
        own={{ decisionIds: new Set(["decision-own", "decision-closed", "decision-grant"]), withdraw }}
      />,
    );
    const offered = ["decision-whole", "decision-own", "decision-closed", "decision-grant"].filter((id) =>
      within(view.getByTestId(`decision-card:${id}`)).queryByTestId("decision-card-withdraw") !== null);
    expect(offered).toEqual(["decision-own"]);
    fireEvent.click(within(view.getByTestId("decision-card:decision-own")).getByTestId("decision-card-withdraw"));
    await waitFor(() => expect(withdraw).toHaveBeenCalledWith("decision-own"));
    expect(view.queryByTestId("decision-card-withdraw-refused")).toBeNull();

    // A refusal shows the console's sentence on the card, and the gateway's
    // own behind Details.
    withdraw.mockResolvedValueOnce({ sentence: "The request is no longer waiting for approval. Ask again if the change is still wanted.", detail: "The decision is closed: it was approved." });
    fireEvent.click(within(view.getByTestId("decision-card:decision-own")).getByTestId("decision-card-withdraw"));
    expect((await view.findByTestId("decision-card-withdraw-refused")).textContent).toBe("The request is no longer waiting for approval. Ask again if the change is still wanted.");
    const details = view.getByTestId("identity-refusal-details") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(details.querySelector(".identity-refusal__gateway")?.textContent).toBe("The decision is closed: it was approved.");
    // A refusal without a sentence of the gateway has no Details.
    withdraw.mockResolvedValueOnce({ sentence: "This team does not offer this here. Nothing was sent." });
    fireEvent.click(within(view.getByTestId("decision-card:decision-own")).getByTestId("decision-card-withdraw"));
    await waitFor(() => expect(view.getByTestId("decision-card-withdraw-refused").textContent).toBe("This team does not offer this here. Nothing was sent."));
    expect(view.queryByTestId("identity-refusal-details")).toBeNull();
  });
});
