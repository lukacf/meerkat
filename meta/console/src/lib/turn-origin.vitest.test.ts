import { afterEach, describe, expect, it } from "vitest";

import {
  forgetOwnSends,
  rememberOwnCallerScope,
  rememberOwnSend,
  turnSender,
  turnSenderLine,
} from "./turn-origin";

// The `user_input` frame a console send records: the gateway names its
// sender from the caller it authenticated (`payload.sender`), never from
// the request.
function sentBy(callerScope: string, displayName: string, key: string): Record<string, unknown> {
  return {
    origin: "console",
    origin_kind: "operator",
    idempotency_key: key,
    sender: {
      kind: "person",
      assurance: "person_authenticated",
      display_name: displayName,
      caller_scope: callerScope,
    },
  };
}

describe("own_message_is_you_in_second_tab", () => {
  afterEach(() => forgetOwnSends());

  it("names the caller's own message You in a tab that did not send it", () => {
    // A second tab: it sent nothing itself, and whoami names the caller
    // whose send the frame records.
    rememberOwnCallerScope("console-caller:v1:alice");
    const mine = sentBy("console-caller:v1:alice", "alice@example.test", "sent-in-another-tab");
    expect(turnSender(mine)).toBe("you");
    expect(turnSenderLine(mine, "Router")).toBe("You asked Router");
  });

  it("names another caller's message by its sender's display name", () => {
    rememberOwnCallerScope("console-caller:v1:alice");
    const theirs = sentBy("console-caller:v1:bob", "bob@example.test", "bobs-send");
    expect(turnSender(theirs)).toBe("named");
    expect(turnSenderLine(theirs, "Router")).toBe("bob@example.test asked Router");
  });

  it("keeps the earlier words for a frame that names no sender", () => {
    rememberOwnCallerScope("console-caller:v1:alice");
    const older = { origin: "console", origin_kind: "operator", idempotency_key: "older" };
    expect(turnSender(older)).toBe("operator");
  });
});

// An anonymous caller's send on an Open console. Every anonymous caller of
// an Open console shares one caller scope, which `meta/console/whoami` also
// reports to each of them.
const SHARED_ANONYMOUS_SCOPE = "console-caller:v1:anonymous";

function sentAnonymously(key: string): Record<string, unknown> {
  return {
    origin: "console",
    origin_kind: "operator",
    idempotency_key: key,
    sender: { kind: "anonymous", caller_scope: SHARED_ANONYMOUS_SCOPE },
  };
}

describe("anonymous_tabs_name_only_their_own_messages_you", () => {
  afterEach(() => forgetOwnSends());

  it("names this tab's own message You and the other anonymous tab's not", () => {
    rememberOwnCallerScope(SHARED_ANONYMOUS_SCOPE);
    rememberOwnSend("sent-in-tab-one");
    expect(turnSender(sentAnonymously("sent-in-tab-one"))).toBe("you");
    const fromTabTwo = sentAnonymously("sent-in-tab-two");
    expect(turnSender(fromTabTwo)).toBe("operator");
    expect(turnSenderLine(fromTabTwo, "Router")).toBe("An operator asked Router");
  });

  it("does the same from the other tab", () => {
    rememberOwnCallerScope(SHARED_ANONYMOUS_SCOPE);
    rememberOwnSend("sent-in-tab-two");
    expect(turnSender(sentAnonymously("sent-in-tab-two"))).toBe("you");
    expect(turnSender(sentAnonymously("sent-in-tab-one"))).toBe("operator");
  });

  it("keeps the caller scope rule for a signed-in caller", () => {
    rememberOwnCallerScope("console-caller:v1:alice");
    const mine = sentBy("console-caller:v1:alice", "alice@example.test", "sent-in-another-tab");
    expect(turnSender(mine)).toBe("you");
  });
});

// The `user_input` frame a send through the Console's MCP door records. The
// door sets the origin `mcp` on every send it hands on, and names an
// operator's kind where the call names none. The sender is the caller the
// gateway authenticated, as for a send made on this page.
function sentThroughMcp(
  callerScope: string,
  displayName: string,
  kind: string | null = "operator",
): Record<string, unknown> {
  return {
    origin: "mcp",
    ...(kind ? { origin_kind: kind } : {}),
    idempotency_key: "mcp:0f0e7c2a",
    sender: {
      kind: "person",
      assurance: "person_authenticated",
      display_name: displayName,
      caller_scope: callerScope,
    },
  };
}

describe("a_send_through_mcp_says_so", () => {
  afterEach(() => forgetOwnSends());

  it("names the caller's own send through MCP You, and says it came through MCP", () => {
    // No tab of this console made the send: a client holding the caller's
    // token did.
    rememberOwnCallerScope("console-caller:v1:alice");
    const mine = sentThroughMcp("console-caller:v1:alice", "alice@example.test");
    expect(turnSender(mine)).toBe("you");
    expect(turnSenderLine(mine, "Router")).toBe("You asked Router through MCP");
  });

  it("names another caller's send through MCP by its sender", () => {
    rememberOwnCallerScope("console-caller:v1:alice");
    const theirs = sentThroughMcp("console-caller:v1:bob", "bob@example.test");
    expect(turnSender(theirs)).toBe("named");
    expect(turnSenderLine(theirs, "Router")).toBe("bob@example.test asked Router through MCP");
  });

  it("reads a send through MCP that names no kind as a person's send", () => {
    rememberOwnCallerScope("console-caller:v1:alice");
    const unkinded = sentThroughMcp("console-caller:v1:bob", "bob@example.test", null);
    expect(turnSender(unkinded)).toBe("named");
    expect(turnSenderLine(unkinded, "Router")).toBe("bob@example.test asked Router through MCP");
  });

  it("keeps the kind a send through MCP names", () => {
    const probe = sentThroughMcp("console-caller:v1:bob", "bob@example.test", "operator_probe");
    expect(turnSender(probe)).toBe("probe");
    expect(turnSenderLine(probe, "Router")).toBe("An operator check asked Router through MCP");
  });

  it("says nothing of MCP for a send made on the page", () => {
    rememberOwnCallerScope("console-caller:v1:alice");
    const mine = sentBy("console-caller:v1:alice", "alice@example.test", "sent-here");
    expect(turnSenderLine(mine, "Router")).toBe("You asked Router");
  });
});
