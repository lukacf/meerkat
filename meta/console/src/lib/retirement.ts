import type { MemberDoor } from "@console-core";

type Observation = { message: string; settlement?: "in_progress" | "stuck" };

export type RetirementNotice = {
  identity: string;
  message: string;
} & (
  | { kind: "unconfirmed" | "in_progress" | "stuck"; door: MemberDoor; observation: Observation | null }
  | { kind: "cleanup_warning" }
);

/** Only meta/retire's own response says whether the owner accepted the
 * request. A retryable release refusal is a different operation. */
export function retirementFailure(error: unknown, identity: string, door: MemberDoor): RetirementNotice | string | null {
  const rpc = (error as { rpcError?: { code?: unknown; data?: { kind?: unknown; authority_retained?: unknown } } } | null)?.rpcError;
  if (rpc?.code !== -32000) return null;
  const base = { identity, door, observation: null };
  switch (rpc.data?.kind) {
    case "mob_retirement_admission_pending":
      return rpc.data.authority_retained === false
        ? { ...base, kind: "unconfirmed", message: "The gateway didn’t confirm whether it accepted the retirement request." }
        : null;
    case "mob_retirement_in_progress":
      return rpc.data.authority_retained === true
        ? { ...base, kind: "in_progress", message: "The gateway accepted the retirement request. Teardown was still in progress when it replied." }
        : null;
    case "mob_retirement_stuck":
      return rpc.data.authority_retained === true
        ? { ...base, kind: "stuck", message: "The gateway reported a stuck retirement. Check the agent before taking further action." }
        : null;
    case "identity_wake_retryable":
      return `The gateway refused to release ${identity}. Wait for the agent to become idle before trying again.`;
    default:
      return null;
  }
}

export function retirementCleanupWarning(result: unknown, identity: string): RetirementNotice | null {
  const warning = (result as { cleanup_warning?: { message?: unknown } } | null)?.cleanup_warning;
  if (!warning) return null;
  const detail = typeof warning.message === "string" ? warning.message.trim() : "";
  return {
    kind: "cleanup_warning", identity,
    message: `The retire request succeeded, but cleanup needs attention.${detail ? " " + detail : ""}`,
  };
}

/** An inspection describes the agent at the time of the check. A missing
 * or inaccessible agent cannot confirm that a particular command finished. */
export function retirementObservation(result: unknown, identity: string): Observation {
  const record = result as { identity?: unknown } | null;
  const owner = (typeof record?.identity === "object" ? record.identity : record) as
    { identity?: unknown; health?: unknown; state?: unknown; retirement_settlement?: unknown } | null;
  if (owner?.identity === identity) {
    switch (owner.retirement_settlement) {
      case "in_progress":
        return { settlement: "in_progress", message: "The last check found retirement in progress." };
      case "stuck":
        return { settlement: "stuck", message: "The last check found retirement stuck. Investigate before trying again." };
    }
    const observed = owner.health ?? owner.state;
    if (typeof observed === "string" && observed.trim()) {
      return { message: `The last check reported “${observed.trim()}” for the agent. Completion is unconfirmed.` };
    }
  }
  return { message: "The last check couldn’t confirm the agent’s state." };
}
