import { render, fireEvent, cleanup } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApprovalAttention, ApprovalCard, DepartedApprovalCard, HostAttentionCard, HostDecideSourcesProvider, PrivateReplyCard } from "./approval-card";
import { ConversationApprovals, pendingApprovalTurns } from "./conversation-approvals";
import { ConsoleNavigationProvider } from "../panel-kit";
import { normalizePendingApproval, type PendingApprovalSnapshot } from "../../../console-core/src/pending-approvals";

afterEach(cleanup);
const request = normalizePendingApproval({ pending_id: "request:1", action_id: "action:1", action: "Publish release artifacts", rationale: "Make the tested release available", actor_id: "release-bot", deadline_at_ms: 1, payload: { destination: "production", full: "complete request contents" } })!;
const snapshot = (status: PendingApprovalSnapshot["status"] = "ready"): PendingApprovalSnapshot => ({ scopeKey: "authority", status, requests: [request], decisions: {}, readOnly: false });
describe("placing requests in a long conversation", () => {
  it("uses only the latest matching turn and skips unrelated history", () => {
    const turns = Array.from({ length: 5_000 }, (_, i) => ["i" + i, "i" + (i - 1), "i" + i]);
    const read = vi.fn((ids: string[]) => ids);
    const others = Array.from({ length: 520 }, (_, i) => ({
      ...request, pendingId: "other-" + i, origin: { identity: "other", interactionId: "i" + i },
    }));
    const wrong = [
      { ...request, origin: { identity: "agent", conversationId: "other", interactionId: "i0" } },
      { ...request, origin: { identity: "agent", conversationId: "here" } },
      { ...request, actorId: "agent", origin: undefined },
    ];
    expect(pendingApprovalTurns(turns, read, [...others, ...wrong], "agent", "here").size).toBe(0);
    expect(read).not.toHaveBeenCalled();
    const own = ["i4997", "i4997", "i4999", "i4998"].map((interactionId, i) => ({
      ...request, pendingId: "here-" + i, origin: { identity: "agent", conversationId: "here", interactionId },
    }));
    const matched = pendingApprovalTurns(turns, read, [...others, ...own, ...wrong], "agent", "here");
    expect(matched).toEqual(new Map([[4999, ["i4999", "i4998"]], [4998, ["i4997"]]]));
    expect(read).toHaveBeenCalledTimes(2);
  });
});

describe("a large batch of approvals in chat", () => {
  const requests = Array.from({ length: 520 }, (_, i) => normalizePendingApproval({
    pending_id: "r" + i, action: "Ship release " + i, action_id: "publish",
    origin: { identity: "agent", interaction_id: "release" }, risk_tier: i % 2 ? "r3" : "r1",
    deadline_at_ms: Date.now() + 1_000_000 - i * 1000,
    rationale: "Check manifest " + i, payload: { unrelated: "private" },
  })!);
  const chat = (overrides: Partial<PendingApprovalSnapshot> = {}, onApprovalDecision = vi.fn()) => (
    <ConversationApprovals approvalIdentity="agent" conversationId="chat" interactionIds={["release"]}
      onApprovalDecision={onApprovalDecision} approvalSnapshot={{ ...snapshot(), requests, ...overrides }} />
  );
  it("finds deadlines across pages, returns focus from review, and acts only on the opened card", () => {
    const onDecide = vi.fn();
    const view = render(chat({}, onDecide));
    const rows = () => view.queryAllByTestId(/^chat-request:/);
    expect(rows().length).toBe(5);
    expect(rows()[0].dataset.testid).toBe("chat-request:r519");
    expect(rows()[0].textContent).toContain("High risk");
    expect(view.queryAllByTestId(/^gating-action:/).length).toBe(0);
    fireEvent.change(view.getByLabelText("Select range of approval requests"), { target: { value: "103" } });
    expect(rows()[4].dataset.testid).toBe("chat-request:r0");
    fireEvent.click(rows()[4]);
    expect(view.getByTestId("gating-pending:r0")).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(document.activeElement === rows()[4]).toBe(true);
    fireEvent.change(view.getByLabelText("Select range of approval requests"), { target: { value: "0" } });
    expect(rows()[0].dataset.testid).toBe("chat-request:r519");
    const search = view.getByLabelText("Search approval requests");
    fireEvent.change(search, { target: { value: "private" } });
    expect(rows().length).toBe(0);
    fireEvent.change(search, { target: { value: "manifest high 303" } });
    expect(rows().map(el => el.dataset.testid)).toEqual(["chat-request:r303"]);
    fireEvent.click(rows()[0]);
    view.rerender(chat({ requests: requests.slice(1) }, onDecide));
    expect(onDecide).not.toHaveBeenCalled();
    fireEvent.click(view.getByTestId("gating-action:r303:approve"));
    expect(onDecide.mock.calls).toEqual([["r303", "approve"]]);
    fireEvent.click(view.getByRole("button", { name: "Back to requests" }));
    expect(view.getByDisplayValue("manifest high 303")).toBeTruthy();
    expect(document.activeElement === rows()[0]).toBe(true);
  });

  it("does not substitute a different card when a request closes or the viewer changes", () => {
    const view = render(chat({ readOnly: true }));
    fireEvent.click(view.getByTestId("chat-request:r519"));
    const approve = view.getByTestId("gating-action:r519:approve") as HTMLButtonElement;
    expect(approve.disabled).toBe(true);
    view.rerender(chat({ requests: requests.slice(0, -1) }));
    expect(view.queryAllByTestId(/^gating-pending:/).length).toBe(0);
    view.rerender(chat());
    expect(view.queryByTestId("gating-pending:r519")).toBeNull();
    fireEvent.click(view.getByTestId("chat-request:r518"));
    view.rerender(chat({ scopeKey: "another viewer" }));
    expect(view.queryByTestId("gating-pending:r518")).toBeNull();
    expect(view.getByTestId("chat-request:r518")).toBeTruthy();
  });
});

describe("ApprovalCard", () => {
  it("shows the requested approver separately from actor and describes notification IDs as references", () => {
    const routed = normalizePendingApproval({ ...request.raw, requested_approver: "human:reviewer",
      approval_recipient: "review-queue", approval_channel: "notification",
      approval_route_id: "route:1", approval_delivery_id: "delivery:1" })!;
    const view = render(<ApprovalCard request={routed} resourceStatus="ready" onDecide={() => {}} />);
    // Who asked reads as a sentence above the details: "Release bot asked".
    expect(view.getByTestId("gating-asked:request:1").textContent?.includes("Release bot asked")).toBe(true);
    expect(view.queryByText("Actor") === null).toBe(true);
    expect(view.getByText("Requested approver").nextElementSibling?.textContent).toBe("human:reviewer");
    expect(view.getByText("Notification recipient").nextElementSibling?.textContent).toBe("review-queue");
    expect(view.getByText("Notification channel").nextElementSibling?.textContent).toBe("notification");
    expect(view.getByText("Route reference").nextElementSibling?.textContent).toBe("route:1");
    expect(view.getByText("Delivery reference").nextElementSibling?.textContent).toBe("delivery:1");
    expect(view.getByText("Notification references do not confirm receipt or a human decision.")).toBeTruthy();
    expect(view.queryByText("Delivered")).toBeNull();
    expect(view.queryByText("Approved")).toBeNull();
  });

  it("does not infer an approver or delivery when the owner omits them", () => {
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={() => {}} />);
    expect(view.getByText("Requested approver").nextElementSibling?.textContent).toBe("Not specified");
    expect(view.queryByText("Route reference")).toBeNull();
    expect(view.queryByText("Delivery reference")).toBeNull();
    expect(view.queryByText("Notification references do not confirm receipt or a human decision.")).toBeNull();
  });

  it("shows readable scope, full request details and supported decisions", () => {
    const decide = vi.fn();
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={decide} />);
    expect(view.getByText("Publish release artifacts")).toBeTruthy();
    expect(view.getByText("Make the tested release available")).toBeTruthy();
    expect(view.getByText("Complete request details")).toBeTruthy();
    expect(view.container.querySelector("pre")?.textContent).toContain("complete request contents");
    fireEvent.click(view.getByRole("button", { name: "Approve" }));
    expect(decide).toHaveBeenCalledWith("request:1", "approve");
    expect(view.getByText("Approval needed")).toBeTruthy();
  });
  it("disables all decisions while submitting, stale or read-only", () => {
    const decide = vi.fn();
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={decide} decision={{ phase: "submitting", action: "approve" }} />);
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(true);
    view.rerender(<ApprovalCard request={request} resourceStatus="stale" onDecide={decide} />);
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(true);
    view.rerender(<ApprovalCard request={request} resourceStatus="ready" onDecide={decide} readOnly />);
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(true);
    expect(decide).not.toHaveBeenCalled();
  });
  it("links a read-only session to the host's decide pages instead of a dead Approve", () => {
    const decideLinks = [{ sourceId: "host", label: "Host", href: "/host/decide?decision=request%3A1" }];
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={vi.fn()} readOnly decideLinks={decideLinks} />);
    const link = view.getByRole("link", { name: "Decide in Host: Publish release artifacts" });
    expect(link.getAttribute("href")).toBe("/host/decide?decision=request%3A1");
    expect(link.getAttribute("target")).toBe("_top");
    // Drawn as a console button, like the host card's Open link.
    expect(link.classList.contains("cc-btn")).toBe(true);
    expect(link.textContent).toBe("Decide in Host");
    expect(view.queryByRole("button", { name: "Approve" }) === null).toBe(true);
    expect(view.queryByText("Read-only access") === null).toBe(true);
    // A session that can decide keeps its buttons; the links are for read-only sessions only.
    view.rerender(<ApprovalCard request={request} resourceStatus="ready" onDecide={vi.fn()} decideLinks={decideLinks} />);
    expect(view.queryByRole("link", { name: /Decide in/ }) === null).toBe(true);
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("links only a pending approval: a settled or expired card keeps its read-only note", () => {
    const decideLinks = [{ sourceId: "host", label: "Host", href: "/host/decide/request%3A1" }];
    const expired = normalizePendingApproval({ ...request.raw, status: "expired" })!;
    expect(expired.status).toBe("expired");
    const view = render(<ApprovalCard request={expired} resourceStatus="ready" onDecide={vi.fn()} readOnly decideLinks={decideLinks} />);
    expect(view.queryByRole("link", { name: /Decide in/ }) === null).toBe(true);
    expect(view.getByText("Read-only access")).toBeTruthy();
    view.rerender(<ApprovalCard request={request} resourceStatus="ready" onDecide={vi.fn()} readOnly decideLinks={decideLinks}
      decision={{ phase: "settled", action: "approve" }} />);
    expect(view.queryByRole("link", { name: /Decide in/ }) === null).toBe(true);
    expect(view.getByText("Read-only access")).toBeTruthy();
  });

  it("keeps the disabled buttons on a read-only card with no usable link", () => {
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={vi.fn()} readOnly decideLinks={[]} />);
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(true);
    expect(view.getByText("Read-only access")).toBeTruthy();
    expect(view.queryByRole("link", { name: /Decide in/ }) === null).toBe(true);
  });

  it("names an unlabelled request in its decide link as the card's title reads it", () => {
    const unlabelled = normalizePendingApproval({ pending_id: "request:2", action_id: "read-calendar" })!;
    const view = render(<ApprovalCard request={unlabelled} resourceStatus="ready" onDecide={vi.fn()} readOnly
      decideLinks={[{ sourceId: "host", label: "Host", href: "/host/decide/request%3A2" }]} />);
    expect(view.getByRole("link", { name: "Decide in Host: Read calendar" }).getAttribute("href")).toBe("/host/decide/request%3A2");
  });

  it("links a card whose decision was refused for the session's access", () => {
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={vi.fn()} readOnly
      decideLinks={[{ sourceId: "host", label: "Host", href: "/host/decide/request%3A1" }]}
      decision={{ phase: "unavailable", action: "approve", error: "Approval decisions are unavailable with current access" }} />);
    expect(view.getByRole("link", { name: "Decide in Host: Publish release artifacts" })).toBeTruthy();
    expect(view.queryByRole("button", { name: "Approve" }) === null).toBe(true);
  });

  it("labels a known pre-dispatch refusal as unavailable with neutral state", () => {
    const decide = vi.fn();
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={decide} readOnly
      decision={{ phase: "unavailable", action: "approve", error: "Approval decisions are unavailable with current access" }} />);
    expect(view.getByRole("status").textContent).toBe("Decision unavailable");
    expect(view.getByTestId("gating-pending:request:1").dataset.state).toBe("unavailable");
    expect(view.getByText("Read-only access")).toBeTruthy();
    expect(view.queryByText("Decision unconfirmed")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Approve" }));
    expect(decide).not.toHaveBeenCalled();
  });
  it("keeps a lost decision acknowledgement unconfirmed even after access becomes read-only", () => {
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={() => {}} readOnly
      decision={{ phase: "failed", action: "approve", error: "Approval decisions are unavailable with current access" }} />);
    expect(view.getByRole("status").textContent).toBe("Decision unconfirmed");
    expect(view.getByTestId("gating-pending:request:1").dataset.state).toBe("failed");
    expect(view.queryByText("Decision unavailable")).toBeNull();
  });
  it("keeps decision context visible and exact opaque scope available in the disclosure", () => {
    const scopedRequest = { ...request, origin: { identity: "router:main" }, riskTier: "r3" };
    const view = render(<ApprovalCard request={scopedRequest} resourceStatus="ready" onDecide={() => {}} />);
    const details = view.container.querySelector("details")!;
    expect(details.hasAttribute("open")).toBe(false);
    expect(details.textContent).toContain("request:1");
    expect(details.textContent).toContain("action:1");
    expect(view.getByText("Request").closest("details")).toBe(details);
    expect(view.getByText("Action scope").closest("details")).toBe(details);
    expect(details.querySelector("pre")?.textContent).toBe(JSON.stringify(request.raw, null, 2));
    expect(view.getByText("Router main").closest("details") === null).toBe(true);
    // The risk tier reads in words in its tone, with the tier code in the tooltip.
    const risk = view.getByText("High risk");
    expect(risk.closest("details") === null).toBe(true);
    expect(risk.getAttribute("data-tone")).toBe("crit");
    expect(risk.getAttribute("title")).toBe("Risk tier R3");
    expect(view.queryByText("R3", { exact: true }) === null).toBe(true);
    expect(view.container.querySelector("time")?.closest("details")).toBeNull();
    for (const action of ["approve", "reject", "escalate"]) {
      expect(view.getByTestId(`gating-action:request:1:${action}`).dataset.action).toBe(action);
    }
    // Approve affirms in the positive tone; the accent fill stays off it.
    const approve = view.getByTestId("gating-action:request:1:approve");
    expect(approve.classList.contains("cc-btn--positive")).toBe(true);
    expect(approve.classList.contains("cc-btn--primary")).toBe(false);
  });
  it("says how long a request has waited and uses the console buttons for decisions", () => {
    const waiting = { ...request, createdAtMs: Date.now() - 18 * 60 * 1000 };
    const view = render(<ApprovalCard request={waiting} resourceStatus="ready" onDecide={() => {}} />);
    expect(view.getByText("Waiting 18 min")).toBeTruthy();
    expect(view.getByText("Approval needed").getAttribute("data-tone")).toBe("warn");
    expect(view.getByRole("button", { name: "Approve" }).classList.contains("cc-btn--positive")).toBe(true);
    expect(view.getByRole("button", { name: "Reject" }).classList.contains("cc-btn--danger")).toBe(true);
    expect(view.getByRole("button", { name: "Escalate" }).classList.contains("cc-btn")).toBe(true);
    view.rerender(<ApprovalCard request={{ ...waiting, status: "expired" }} resourceStatus="ready" onDecide={() => {}} />);
    expect(view.queryByText("Waiting 18 min")).toBeNull();
  });
  it("reads an unlabelled request's action ID as words and keeps the exact ID in the tooltip", () => {
    const unlabelled = normalizePendingApproval({ pending_id: "request:2", action_id: "read-calendar" })!;
    const view = render(<ApprovalCard request={unlabelled} resourceStatus="ready" onDecide={() => {}} />);
    const title = view.getByText("Read calendar");
    expect(title.getAttribute("title")).toBe("read-calendar");
    // The raw ID shows only inside the collapsed request details.
    expect(view.getByText("read-calendar", { exact: true }).closest("details") !== null).toBe(true);
  });
  it("cannot treat a local deadline as expired and shows authoritative expiry only", () => {
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={() => {}} />);
    expect(view.getByText("Approval needed")).toBeTruthy();
    view.rerender(<ApprovalCard request={{ ...request, status: "expired" }} resourceStatus="ready" onDecide={() => {}} />);
    expect(view.getByText("Expired")).toBeTruthy();
    expect(view.queryByRole("button", { name: "Approve" })).toBeNull();
  });
  it("counts down to the deadline in its tone and fills the time used", () => {
    const now = Date.now();
    const timed = { ...request, createdAtMs: now - 12 * 60_000 - 50_000, deadlineAtMs: now + 2 * 60_000 + 10_000 };
    const view = render(<ApprovalCard request={timed} resourceStatus="ready" onDecide={() => {}} />);
    const chip = view.getByTestId("gating-countdown:request:1");
    expect(chip.textContent).toBe("in 2m");
    expect(chip.getAttribute("data-tone")).toBe("warn");
    const bar = view.getByTestId("gating-time-used:request:1");
    expect(bar.getAttribute("data-tone")).toBe("warn");
    expect(bar.querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("2 min left of 15 min to decide");
    view.rerender(<ApprovalCard request={{ ...timed, deadlineAtMs: now - 5_000 }} resourceStatus="ready" onDecide={() => {}} />);
    expect(view.getByTestId("gating-countdown:request:1").textContent).toBe("Expired, waiting for refresh");
    expect(view.getByTestId("gating-countdown:request:1").getAttribute("data-tone")).toBe("crit");
    // The owner decides expiry: the request stays decidable until it says so.
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(false);
  });
  it("offers Escalate disabled with its reason when the request has no escalation route", () => {
    const decide = vi.fn();
    const routeless = normalizePendingApproval({ ...request.raw, supported_actions: ["approve", "reject"] })!;
    expect(routeless.escalation).toBe("unavailable");
    const view = render(<ApprovalCard request={routeless} resourceStatus="ready" onDecide={decide} />);
    const escalate = view.getByTestId("gating-action:request:1:escalate") as HTMLButtonElement;
    expect(escalate.disabled).toBe(true);
    expect(view.getByTestId("gating-no-escalation:request:1").textContent).toBe("No escalation route");
    fireEvent.click(escalate);
    expect(decide).not.toHaveBeenCalled();
    expect(normalizePendingApproval(request.raw)!.escalation).toBe("unknown");
  });
  it("says why the owner refused a decision, in words, and keeps the request decidable", () => {
    const words = "No escalation route is set up for this request, so it can't be escalated. It is still waiting for a decision.";
    const view = render(<ApprovalCard request={request} resourceStatus="ready" onDecide={() => {}}
      decision={{ phase: "refused", action: "escalate", error: words, refusal: { kind: "no_escalation_route", words } }} />);
    expect(view.getByRole("status").textContent).toBe("Decision refused");
    expect(view.getByText(words).closest(".cc-notice")?.getAttribute("data-tone")).toBe("warn");
    expect((view.getByTestId("gating-action:request:1:escalate") as HTMLButtonElement).disabled).toBe(true);
    expect((view.getByTestId("gating-action:request:1:approve") as HTMLButtonElement).disabled).toBe(false);
    expect(view.queryByText("Decision unconfirmed")).toBeNull();
  });
  it("opens the chat the request came from when the host can open agents", () => {
    const openAgent = vi.fn();
    const scoped = { ...request, origin: { identity: "router:main" } };
    const view = render(
      <ConsoleNavigationProvider value={{ openAgent }}>
        <ApprovalCard request={scoped} resourceStatus="ready" onDecide={() => {}} />
      </ConsoleNavigationProvider>,
    );
    fireEvent.click(view.getByRole("button", { name: "Open Router main's chat" }));
    expect(openAgent).toHaveBeenCalledWith("router:main", "chat");
    fireEvent.click(view.getByRole("button", { name: "Release bot" }));
    expect(openAgent).toHaveBeenLastCalledWith("release-bot", "details");
  });
  it("attention has unavailable states instead of a false zero count and opens the request in the inbox", () => {
    const onOpen = vi.fn();
    const view = render(<ApprovalAttention snapshot={{ ...snapshot("unavailable"), requests: [] }} onOpen={onOpen} />);
    expect(view.getByText("Approvals unavailable")).toBeTruthy();
    expect(view.queryByText("0 pending")).toBeNull();
    view.rerender(<ApprovalAttention snapshot={snapshot()} onOpen={onOpen} />);
    expect(view.queryByText("Publish release artifacts")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Needs you, 1 pending approval" }));
    expect(onOpen).toHaveBeenCalledWith("request:1");
  });
  it.each(["forbidden", "unsupported"] as const)("omits global attention when approval access is %s", (status) => {
    const view = render(<ApprovalAttention snapshot={snapshot(status)} onOpen={vi.fn()} />);
    expect(view.queryByTestId("approval-attention")).toBeNull();
  });
  it("retains global attention for an authorized stale request and unconfirmed decision", () => {
    const view = render(<ApprovalAttention snapshot={{ ...snapshot("stale"), decisions: { "request:1": { phase: "failed", action: "approve", error: "Network response lost" } } }} onOpen={vi.fn()} />);
    expect(view.getByTestId("approval-attention")).toBeTruthy();
    expect(view.getByText("Approvals may be out of date")).toBeTruthy();
    expect(view.queryByText("Publish release artifacts")).toBeNull();
    expect(view.getAllByRole("button")).toHaveLength(1);
  });
  it("keeps a large inbox to one navigation row and opens all requests", () => {
    const onOpen = vi.fn();
    const requests = Array.from({ length: 25 }, (_, index) => ({ ...request, pendingId: `request:${index}` }));
    const view = render(<ApprovalAttention snapshot={{ ...snapshot(), requests }} onOpen={onOpen} />);
    expect(view.getAllByRole("button")).toHaveLength(1);
    expect(view.queryByText("Publish release artifacts")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Needs you, 25 pending approvals" }));
    expect(onOpen).toHaveBeenCalledWith(undefined);
  });
  it("counts only unresolved pending requests and announces an empty ready inbox", () => {
    const view = render(<ApprovalAttention snapshot={{ ...snapshot(), decisions: { "request:1": { phase: "settled", action: "approve" } } }} onOpen={vi.fn()} />);
    expect(view.getByRole("button", { name: "Needs you, 0 pending approvals" })).toBeTruthy();
    expect(view.getByRole("status").textContent).toBe("0 pending approvals");
  });
});

describe("host-provided attention", () => {
  const item = { sourceId: "host", sourceLabel: "Host", id: "a", title: "Confirm a setting", href: "/host/items/a",
    details: [{ label: "For", value: "plugin:x" }, { label: "Fingerprint", value: "1a2b3c4d" }] };
  it("is a link card: details, its source and one Open link, never a decision", () => {
    const view = render(<HostAttentionCard item={item} />);
    expect(view.getByText("Confirm a setting").classList.contains("cc-approval__title")).toBe(true);
    // The source is a neutral kit chip; the details are a kit key/value list.
    const source = view.getByText("From Host");
    expect(source.classList.contains("cc-host-attention__source")).toBe(true);
    expect(source.classList.contains("cc-chip")).toBe(true);
    expect(source.getAttribute("data-tone")).toBe("neutral");
    expect(view.getByText("Fingerprint").nextElementSibling?.textContent).toBe("1a2b3c4d");
    expect(view.getByText("For").closest(".cc-kv") !== null).toBe(true);
    // One Open link, drawn as a console button, that leaves the console.
    const open = view.getByRole("link", { name: "Open: Confirm a setting" });
    expect(open.getAttribute("href")).toBe("/host/items/a");
    expect(open.getAttribute("target")).toBe("_top");
    expect(open.textContent).toBe("Open");
    expect(open.classList.contains("cc-btn")).toBe(true);
    expect(view.queryByRole("button") === null).toBe(true);
    // Not dressed as a pending gating approval.
    const card = view.getByTestId("host-attention:host:a");
    expect(card.getAttribute("data-kind")).toBe("host");
    expect(card.getAttribute("data-state")).toBeNull();
    expect(view.queryByRole("status") === null).toBe(true);
    expect(view.queryByText("Approval needed") === null).toBe(true);
  });
  it("keeps a long source label whole in its chip's tooltip", () => {
    const sourceLabel = "Regional operations approvals desk for plugin permissions";
    const view = render(<HostAttentionCard item={{ ...item, sourceLabel }} />);
    const source = view.getByText(`From ${sourceLabel}`);
    expect(source.classList.contains("cc-chip")).toBe(true);
    expect(source.getAttribute("title")).toBe(`From ${sourceLabel}`);
  });
  it("names every Open link after its item", () => {
    const view = render(<>{[item, { ...item, id: "b", title: "Renew a token" }].map((entry) => <HostAttentionCard key={entry.id} item={entry} />)}</>);
    expect(view.getAllByRole("link").map((link) => link.getAttribute("aria-label"))).toEqual(["Open: Confirm a setting", "Open: Renew a token"]);
  });
  it("shows a card without details as its title, source and Open link", () => {
    const view = render(<HostAttentionCard item={{ ...item, details: [] }} />);
    expect(view.container.querySelector(".cc-kv") === null).toBe(true);
    expect(view.getByRole("link", { name: "Open: Confirm a setting" }).getAttribute("href")).toBe("/host/items/a");
  });
  it("adds to the Needs you count and still opens a single approval directly", () => {
    const onOpen = vi.fn();
    const view = render(<ApprovalAttention snapshot={snapshot()} hostItems={2} onOpen={onOpen} />);
    const button = view.getByRole("button", { name: "Needs you, 1 pending approval, 2 items from the host" });
    expect(button.querySelector(".cc-approval-attention__count")?.textContent).toBe("3");
    fireEvent.click(button);
    expect(onOpen).toHaveBeenCalledWith("request:1");
  });
  it.each(["forbidden", "unsupported"] as const)("still shows host items when approval access is %s", (status) => {
    const view = render(<ApprovalAttention snapshot={snapshot(status)} hostItems={1} onOpen={vi.fn()} />);
    expect(view.getByRole("button", { name: "Needs you, 1 item from the host" })).toBeTruthy();
  });
  it("shows host items without an approval resource and hides when there is nothing", () => {
    const view = render(<ApprovalAttention hostItems={1} onOpen={vi.fn()} />);
    expect(view.getByTestId("approval-attention")).toBeTruthy();
    view.rerender(<ApprovalAttention hostItems={0} onOpen={vi.fn()} />);
    expect(view.queryByTestId("approval-attention") === null).toBe(true);
  });
});

describe("private replies", () => {
  const reply = {
    id: "reply-1",
    kind: "private_reply" as const,
    createdAtMs: Date.now() - 120_000,
    text: "Approved.\nThe release goes out tonight.",
    redacted: false,
    origin: { identity: "release-bot", interactionId: "interaction-1", inputFrameId: "frame-1" },
  };
  it("is a reply card: who answered, only for you, the text with its line breaks, and when", () => {
    const view = render(<PrivateReplyCard item={reply} />);
    const card = view.getByTestId("console-attention:reply-1");
    expect(card.getAttribute("data-kind")).toBe("private-reply");
    expect(view.getByText("Reply from Release bot").classList.contains("cc-approval__title")).toBe(true);
    const audience = view.getByText("Only you");
    expect(audience.classList.contains("cc-chip")).toBe(true);
    expect(audience.getAttribute("title")).toBe("Only you can see this reply");
    const text = card.querySelector(".cc-private-reply__text");
    expect(text?.textContent).toBe("Approved.\nThe release goes out tonight.");
    expect(view.getByText(/^Answered /).tagName).toBe("TIME");
    // Nothing to decide: no status, and without a host or a dismiss handler no action.
    expect(view.queryByRole("status") === null).toBe(true);
    expect(view.queryByRole("button") === null).toBe(true);
  });
  it("opens the chat it answers through the host's navigation and dismisses through its handler", () => {
    const openAgent = vi.fn();
    const onDismiss = vi.fn();
    const view = render(
      <ConsoleNavigationProvider value={{ openAgent }}>
        <PrivateReplyCard item={reply} onDismiss={onDismiss} />
      </ConsoleNavigationProvider>,
    );
    fireEvent.click(view.getByRole("button", { name: "Open Release bot's chat" }));
    expect(openAgent).toHaveBeenCalledWith("release-bot", "chat");
    fireEvent.click(view.getByRole("button", { name: "Dismiss the reply from Release bot" }));
    expect(onDismiss).toHaveBeenCalledWith(reply);
  });
  it("says a reply's content is hidden by policy when a policy left no text, and still dismisses it", () => {
    const hidden = { ...reply, id: "reply-2", text: null, redacted: true };
    const onDismiss = vi.fn();
    const view = render(<PrivateReplyCard item={hidden} onDismiss={onDismiss} />);
    const card = view.getByTestId("console-attention:reply-2");
    expect(card.getAttribute("data-redacted")).toBe("true");
    const text = card.querySelector(".cc-private-reply__text");
    expect(text?.textContent).toBe("Content hidden by policy");
    expect(text?.classList.contains("cc-private-reply__text--hidden")).toBe(true);
    fireEvent.click(view.getByRole("button", { name: "Dismiss the reply from Release bot" }));
    expect(onDismiss).toHaveBeenCalledWith(hidden);
  });
  it("adds to the Needs you count with approvals and host items", () => {
    const view = render(<ApprovalAttention snapshot={snapshot()} hostItems={1} replies={2} onOpen={vi.fn()} />);
    const button = view.getByRole("button", { name: "Needs you, 1 pending approval, 1 item from the host, 2 replies for you" });
    expect(button.querySelector(".cc-approval-attention__count")?.textContent).toBe("4");
  });
  it("shows replies without an approval resource and hides when there is nothing", () => {
    const view = render(<ApprovalAttention replies={1} onOpen={vi.fn()} />);
    expect(view.getByRole("button", { name: "Needs you, 1 reply for you" })).toBeTruthy();
    view.rerender(<ApprovalAttention replies={0} onOpen={vi.fn()} />);
    expect(view.queryByTestId("approval-attention") === null).toBe(true);
  });
});

describe("ConversationApprovals host decide links", () => {
  const inChat = normalizePendingApproval({ ...request.raw, pending_id: "chat 1", origin: { identity: "agent", conversation_id: "review" } })!;
  const chatSnapshot = (readOnly: boolean): PendingApprovalSnapshot => ({ scopeKey: "agent", status: "ready", requests: [inChat], decisions: {}, readOnly });
  const sources = [{ id: "host", label: "Host", url: "/host/attention", decide_href: "/host/decide/{decision_id}" }];
  const chat = (props: Partial<React.ComponentProps<typeof ConversationApprovals>>) => (
    <ConversationApprovals approvalIdentity="agent" conversationId="review" approvalSnapshot={chatSnapshot(false)} onApprovalDecision={vi.fn()} {...props} />
  );
  it("links a read-only chat card to the host's decide page, like the inbox", () => {
    const view = render(<HostDecideSourcesProvider value={sources}>{chat({ approvalSnapshot: chatSnapshot(true) })}</HostDecideSourcesProvider>);
    expect(view.getByRole("link", { name: "Decide in Host: Publish release artifacts" }).getAttribute("href")).toBe("/host/decide/chat%201");
    expect(view.queryByRole("button", { name: "Approve" }) === null).toBe(true);
    // No decide handler is read-only too.
    view.rerender(<HostDecideSourcesProvider value={sources}>{chat({ onApprovalDecision: undefined })}</HostDecideSourcesProvider>);
    expect(view.getByRole("link", { name: "Decide in Host: Publish release artifacts" })).toBeTruthy();
  });
  it("keeps a writable chat card's buttons, and a read-only one's without sources", () => {
    const view = render(<HostDecideSourcesProvider value={sources}>{chat({})}</HostDecideSourcesProvider>);
    expect(view.queryByRole("link", { name: /Decide in/ }) === null).toBe(true);
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(false);
    view.rerender(chat({ approvalSnapshot: chatSnapshot(true) }));
    expect(view.queryByRole("link", { name: /Decide in/ }) === null).toBe(true);
    expect((view.getByRole("button", { name: "Approve" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("DepartedApprovalCard", () => {
  it("shows a withdrawn request as withdrawn by the requester, with nothing to decide", () => {
    const view = render(<DepartedApprovalCard departed={{ request, departedAtMs: 1, decided: { action: "withdrawn" } }} />);
    expect(view.getByRole("status").textContent).toBe("Withdrawn by the requester");
    expect(view.queryAllByRole("button")).toHaveLength(0);
    expect(view.getByTestId("gating-departed:request:1").getAttribute("data-state")).toBe("departed");
  });
});
