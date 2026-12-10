import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

import { MeerkatClient, MeerkatError } from "../dist/index.js";

// The rows carry the wire shape Core serializes: the block values are the ones
// Core's own serialization tests pin (crates/meerkat-core/src/tool_process.rs
// and crates/meerkat-core/src/fork_notice.rs).
function recoveryNoticeRow() {
  return {
    role: "system_notice",
    kind: "tool_process_recovery",
    created_at: "2026-12-10T18:00:00Z",
    blocks: [{
      type: "tool_process_interrupted",
      run_id: "0192f1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b",
      tool_call_id: "call-1",
      spawner: { kind: "background_job", job_id: "job-1" },
      cessation: { kind: "killed_by_recovery", members: 2 },
      disposition: { kind: "inputs_settled", inputs: 2, unrestored: ["peer"] },
    }],
  };
}

function forkNoticeRow() {
  return {
    role: "system_notice",
    kind: "generic",
    created_at: "2026-12-10T18:00:00Z",
    blocks: [{
      type: "fork_boundary",
      child_session_id: "0192f1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1c",
      fork: "transcript",
      source: { session_id: "0192f1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1d" },
      source_system_prompt: "not_carried",
      summary: "This session is a fork of another session.",
      tools: { comparison: "not_compared", reason: "source_not_live" },
    }],
  };
}

function historyPage(message) {
  return MeerkatClient.parseSessionHistory({
    session_id: "session-1",
    message_count: 1,
    offset: 0,
    has_more: false,
    messages: [message],
  });
}

// The generated vocabulary, read from the generated source the client is
// compiled against (types are erased at run time).
const GENERATED = readFileSync(new URL("../src/generated/types.ts", import.meta.url), "utf8");

function generatedUnion(name) {
  const match = GENERATED.match(new RegExp(`^export type ${name} = (.*);$`, "m"));
  assert.ok(match, `generated type ${name}`);
  return match[1].split("|").map((member) => member.trim());
}

function generatedKinds() {
  return generatedUnion("SystemNoticeKind").map((literal) => JSON.parse(literal));
}

function generatedBlockTypes() {
  return generatedUnion("SystemNoticeBlock").map((member) => {
    const body = GENERATED.match(new RegExp(`^export interface ${member} \\{([^}]*)\\}`, "m"));
    assert.ok(body, `generated interface ${member}`);
    const tag = body[1].match(/^\s*type: "([^"]+)";$/m);
    assert.ok(tag, `type tag of ${member}`);
    return tag[1];
  });
}

describe("system-notice rows in history pages", () => {
  for (const [name, row] of [
    ["tool_process_recovery", recoveryNoticeRow],
    ["fork_boundary", forkNoticeRow],
  ]) {
    it(`a session history page accepts a ${name} notice`, () => {
      const history = historyPage(row());
      assert.equal(history.messages.length, 1);
      assert.equal(history.messages[0].role, "system_notice");
    });

    it(`a single session message parse accepts a ${name} notice`, () => {
      assert.equal(MeerkatClient.parseSessionMessage(row()).role, "system_notice");
    });
  }

  it("a newer tag inside an interrupted block is not refused", () => {
    const row = recoveryNoticeRow();
    row.blocks[0].cessation = { kind: "a_cessation_from_a_later_release" };
    row.blocks[0].tool_call_id = null;
    assert.equal(historyPage(row).messages.length, 1);
  });

  for (const [row, path] of [
    [recoveryNoticeRow, ["run_id"]],
    [recoveryNoticeRow, ["cessation"]],
    [recoveryNoticeRow, ["spawner"]],
    [recoveryNoticeRow, ["disposition"]],
    [recoveryNoticeRow, ["cessation", "kind"]],
    [recoveryNoticeRow, ["spawner", "kind"]],
    [forkNoticeRow, ["child_session_id"]],
    [forkNoticeRow, ["summary"]],
    [forkNoticeRow, ["fork"]],
    [forkNoticeRow, ["source_system_prompt"]],
    [forkNoticeRow, ["source"]],
    [forkNoticeRow, ["tools"]],
    [forkNoticeRow, ["tools", "comparison"]],
  ]) {
    it(`a ${row().blocks[0].type} block without ${path.join(".")} is still refused`, () => {
      const message = row();
      let target = message.blocks[0];
      for (const key of path.slice(0, -1)) target = target[key];
      delete target[path[path.length - 1]];
      assert.throws(
        () => historyPage(message),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });
  }
});

describe("the history validator's vocabularies equal the generated ones", () => {
  it("every generated transcript source kind is accepted and no other", () => {
    const kinds = generatedUnion("WireTranscriptSource").map((member) => {
      const body = GENERATED.match(new RegExp(`^export interface ${member} \\{([^}]*)\\}`, "m"));
      assert.ok(body, `generated interface ${member}`);
      return body[1].match(/^\s*kind: "([^"]+)";$/m)[1];
    });
    assert.ok(kinds.includes("spoken_unmeasured"));
    // An assistant row with a voice transcript block, in the shape Core
    // writes (a measured or unmeasured spoken transcript).
    const page = (source) => historyPage({
      role: "block_assistant",
      created_at: "2026-12-10T18:00:00Z",
      blocks: [{ block_type: "transcript", data: { text: "still speaking", source } }],
      stop_reason: "end_turn",
    });
    for (const kind of kinds) {
      const source = kind === "unknown" ? { kind, debug: "later-lane" } : { kind };
      assert.equal(page(source).messages.length, 1, kind);
    }
    assert.throws(
      () => page({ kind: "not_a_source" }),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });
  it("every generated system-notice kind is accepted and no other", () => {
    const kinds = generatedKinds();
    assert.ok(kinds.includes("tool_process_recovery"));
    for (const kind of kinds) {
      const history = historyPage({ role: "system_notice", kind, created_at: "2026-12-10T18:00:00Z" });
      assert.equal(history.messages.length, 1, kind);
    }
    assert.throws(
      () => historyPage({ role: "system_notice", kind: "not_a_kind", created_at: "2026-12-10T18:00:00Z" }),
      (error) => error instanceof MeerkatError && /unsupported kind/.test(error.message),
    );
  });

  it("every generated system-notice block type is known and no other", () => {
    const types = generatedBlockTypes();
    assert.ok(types.includes("tool_process_interrupted") && types.includes("fork_boundary"));
    const unsupported = (type) => {
      try {
        historyPage({
          role: "system_notice",
          kind: "generic",
          created_at: "2026-12-10T18:00:00Z",
          blocks: [{ type }],
        });
        return false;
      } catch (error) {
        assert.ok(error instanceof MeerkatError, String(error));
        return /unsupported type/.test(error.message);
      }
    };
    for (const type of types) {
      assert.equal(unsupported(type), false, type);
    }
    assert.equal(unsupported("not_a_block_type"), true);
  });

  it("an assistant snapshot without a stop reason is accepted", () => {
    // Core writes a nonterminal voice snapshot with no stop_reason
    // (wire/session.rs: the encoded row has none); the generated type has it
    // optional.
    const history = historyPage({
      role: "block_assistant",
      created_at: "2026-12-10T18:00:00Z",
      blocks: [{ block_type: "transcript", data: { text: "still speaking", source: { kind: "spoken" } } }],
    });
    assert.equal(history.messages.length, 1);
  });

  it("every generated stop reason is accepted and no other", () => {
    const reasons = generatedUnion("WireStopReason").map((literal) => JSON.parse(literal));
    assert.ok(reasons.length > 0);
    const page = (stopReason) => historyPage({
      role: "block_assistant",
      created_at: "2026-12-10T18:00:00Z",
      blocks: [{ block_type: "text", data: { text: "done" } }],
      stop_reason: stopReason,
    });
    for (const reason of reasons) {
      assert.equal(page(reason).messages.length, 1, reason);
    }
    for (const invalid of ["not_a_reason", ["end_turn"], { kind: "end_turn" }, 7]) {
      assert.throws(
        () => page(invalid),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
        JSON.stringify(invalid),
      );
    }
  });

  it("an unknown stop reason is still refused", () => {
    // stop_reason is optional now, not unchecked.
    assert.throws(
      () => historyPage({
        role: "block_assistant",
        created_at: "2026-12-10T18:00:00Z",
        blocks: [{ block_type: "text", data: { text: "done" } }],
        stop_reason: "a_reason_from_a_later_release",
      }),
      (error) => error instanceof MeerkatError && /unsupported stop_reason/.test(error.message),
    );
  });

  it("an unknown system-notice block type is still refused", () => {
    // The closed block-type rule is kept; an unknown inner variant of a known
    // block is a different rule.
    const row = forkNoticeRow();
    row.blocks[0].type = "a_block_from_a_later_release";
    assert.throws(
      () => historyPage(row),
      (error) => error instanceof MeerkatError && /unsupported type/.test(error.message),
    );
  });

  it("every generated comms direction is accepted and no other", () => {
    const directions = generatedUnion("SystemNoticeDirection").map((literal) => JSON.parse(literal));
    const refusedFor = (direction) => {
      try {
        historyPage({
          role: "system_notice",
          kind: "comms",
          created_at: "2026-12-10T18:00:00Z",
          blocks: [{ type: "comms", direction, kind: "message" }],
        });
        return null;
      } catch (error) {
        assert.ok(error instanceof MeerkatError, String(error));
        return error.message;
      }
    };
    for (const direction of directions) {
      assert.equal(refusedFor(direction), null, direction);
    }
    assert.match(refusedFor("sideways") ?? "", /unsupported direction/);
  });

  it("every generated transcript role is accepted and no other", () => {
    const roles = generatedUnion("TranscriptUserRole").map((literal) => JSON.parse(literal));
    const page = (transcriptRole) => historyPage({
      role: "user",
      created_at: "2026-12-10T18:00:00Z",
      content: "hello",
      transcript_role: transcriptRole,
    });
    for (const role of roles) {
      assert.equal(page(role).messages.length, 1, role);
    }
    assert.throws(
      () => page("not_a_role"),
      (error) => error instanceof MeerkatError && /unsupported transcript_role/.test(error.message),
    );
  });
});
