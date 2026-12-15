import { describe, expect, it } from "vitest";
import { parseAgentRecord } from "./identity-changes";
import { instructionObservation, matchesRecord } from "./instruction-observation";

const agent = {
  agent_id: "reader", member_id: "reader", identity: "reader", session_id: "s1", label: "Reader",
  mob_id: "review", kind: "identity",
};
const saved = { name: "reader", profile: "editor", archived: false, spec_revision: 14, spec_digest: "d14", readiness: "live" };
const wire = {
  identity: agent.identity, session_id: agent.session_id, mob_id: agent.mob_id,
  spec_digest: "d14", spec_revision: 14, revision: 3, state: "effective", recorded_revision: 3, effective_revision: 3,
};
const record = (changes: Record<string, unknown> = {}) =>
  parseAgentRecord({ ...saved, instruction_status: { ...wire, ...changes } })!;

describe("instruction observations for a saved agent", () => {
  it("keeps record and slot counters separate, including an older effective revision", () => {
    expect(instructionObservation(record(), agent)).toEqual({ state: "effective", revision: 3, recorded: 3, effective: 3 });
    for (const state of ["pending", "blocked"]) {
      const reason = "future_reason";
      expect(instructionObservation(record({ state, reason, effective_revision: 2 }), agent)).toEqual({
        state, revision: 3, recorded: 3, effective: 2, reason,
      });
    }
  });
  it("refuses mismatched, stale, incoherent or missing observations", () => {
    for (const change of [
      { identity: "elsewhere" }, { mob_id: "other" }, { session_id: "s2" },
      { spec_digest: "d13" }, { spec_revision: 13 }, { state: "effective", effective_revision: 2 },
      { state: "pending", reason: "unknown" }, { state: "blocked", effective_revision: 2 },
      { recorded_revision: 5 }, { revision: Number.MAX_SAFE_INTEGER + 1 }, { state: "new" },
    ]) expect(instructionObservation(record(change), agent)).toBeUndefined();
    expect(instructionObservation(parseAgentRecord(saved)!, agent)).toBeUndefined();
    expect(instructionObservation(record(), { ...agent, session_id: undefined })).toBeUndefined();
    expect(instructionObservation(record(), { ...agent, unobserved: { reason: "refresh_pending", fields: [] } })).toBeUndefined();
    expect(matchesRecord(record(), agent, { ...record(), specRevision: 13 })).toBe(false);
    expect(matchesRecord(record(), agent, { ...record(), specDigest: "d13" })).toBe(false);
  });
});
