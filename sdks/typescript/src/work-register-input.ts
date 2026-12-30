/** The keyed responsibility register write and its receipt. */
import { MeerkatError } from "./generated/errors.js";
import {
  WORK_DECISION_CERTAINTIES, WORK_DECISION_DURATIONS, WORK_DECISION_STRENGTHS,
  WORK_PARTICIPANT_ROLES, WORK_REGISTER_STEPS, WORK_VERDICTS, parseWorkOwnerKey,
  type WorkRegisterInput, type WorkRegisterInputParams, type WorkRegisterOutcome,
} from "./generated/types.js";

type Row = Record<string, unknown>;

function fields(value: unknown, required: string[], optional: string[] = []): value is Row {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  return required.every((key) => Object.hasOwn(value, key)) &&
    Object.keys(value).every((key) => required.includes(key) || optional.includes(key));
}

function text(value: unknown): value is string {
  return typeof value === "string" && !!value.trim() && !/\p{Cs}/u.test(value);
}

function designation(value: unknown): boolean {
  if (fields(value, ["kind", "exchange", "party_ref"]) && value.kind === "counterpart") {
    return text(value.exchange) && text(value.party_ref);
  }
  if (!fields(value, ["kind", "key"]) || value.kind !== "local" ||
      !fields(value.key, ["kind", "id"]) || !text(value.key.id)) return false;
  try {
    parseWorkOwnerKey(value.key);
    return true;
  } catch {
    return false;
  }
}

function validStep(input: WorkRegisterInput): boolean {
  if (!input || typeof input !== "object") return false;
  if (input.step === "open") return fields(input, ["step", "work_id"]) && text(input.work_id);
  // An incremented version must also be representable in the returned receipt.
  if (!Number.isSafeInteger(input.expected_version) || input.expected_version < 0 ||
      input.expected_version >= Number.MAX_SAFE_INTEGER) return false;
  if (input.step === "take_over") {
    return fields(input, ["step", "work_id", "expected_version"]) && text(input.work_id);
  }
  if (!text(input.responsibility_id)) return false;
  const base = ["step", "responsibility_id", "expected_version"];
  switch (input.step) {
    case "delegate":
      return fields(input, [...base, "child_work_id", "to"]) && text(input.child_work_id) && designation(input.to);
    case "name":
      return fields(input, [...base, "participant", "role"]) && designation(input.participant) &&
        WORK_PARTICIPANT_ROLES.includes(input.role);
    case "bind_decider":
      return fields(input, [...base, "decider", "scope"]) && designation(input.decider) &&
        Array.isArray(input.scope) && input.scope.length > 0 && input.scope.every(text);
    case "propose":
      return fields(input, [...base, "scope", "question"], ["affects"]) && text(input.question) &&
        Array.isArray(input.scope) && input.scope.length > 0 && input.scope.every(text) &&
        (input.affects === undefined || (Array.isArray(input.affects) && input.affects.every(text)));
    case "answer": {
      const reading = input.interpretation;
      return fields(input, [...base, "proposal_id", "text"], ["interpretation"]) &&
        text(input.proposal_id) && text(input.text) && (reading == null ||
          (fields(reading, ["quote", "context", "strength", "certainty", "duration"]) &&
            text(reading.quote) && text(reading.context) &&
            WORK_DECISION_STRENGTHS.includes(reading.strength) &&
            WORK_DECISION_CERTAINTIES.includes(reading.certainty) &&
            WORK_DECISION_DURATIONS.includes(reading.duration)));
    }
    case "rule":
      return fields(input, [...base, "proposal_id", "verdict", "statement"], ["reason", "exceptions", "supersedes"]) &&
        text(input.proposal_id) && WORK_VERDICTS.includes(input.verdict) && text(input.statement) &&
        (input.reason == null || text(input.reason)) && (input.supersedes == null || text(input.supersedes)) &&
        (input.exceptions === undefined || (Array.isArray(input.exceptions) && input.exceptions.every((entry) =>
          fields(entry, ["text"], ["work"]) && text(entry.text) && (entry.work == null || text(entry.work)))));
    case "revoke":
    case "delete":
      return fields(input, [...base, "ruling_id", "reason"]) && text(input.ruling_id) && text(input.reason);
    case "spend":
      return fields(input, [...base, "ruling_id", "action_id"]) && text(input.ruling_id) &&
        text(input.action_id) && input.action_id.trim() === input.action_id;
    default:
      return false;
  }
}

/** Keep the exact input for checking the receipt, even if the caller mutates its copy. */
export function checkedRegisterInput(params: WorkRegisterInputParams): WorkRegisterInputParams {
  const invalid = new MeerkatError("INVALID_ARGS", "Invalid workgraph/register/input parameters");
  let request: WorkRegisterInputParams;
  try {
    request = structuredClone(params);
  } catch {
    throw invalid;
  }
  if (!fields(request, ["input_key", "input"]) || !text(request.input_key) ||
      request.input_key.trim() !== request.input_key || /\p{Cc}/u.test(request.input_key) ||
      Buffer.byteLength(request.input_key) > 512 || !validStep(request.input)) throw invalid;
  return request;
}

/** Only a conflict may name a different step. It never carries a receipt. */
export function parseWorkRegisterOutcome(
  value: unknown,
  request: WorkRegisterInputParams,
): WorkRegisterOutcome {
  const invalid = new MeerkatError("INVALID_RESPONSE", "Invalid or mismatched work register outcome");
  const { input_key, input } = request;
  if (fields(value, ["outcome", "input_key", "step"]) && value.outcome === "conflict") {
    if (value.input_key !== input_key || !WORK_REGISTER_STEPS.some((step) => step === value.step)) throw invalid;
    return value as unknown as WorkRegisterOutcome;
  }
  if (!fields(value, ["outcome", "receipt"]) ||
      (value.outcome !== "committed" && value.outcome !== "replayed")) throw invalid;
  const { receipt } = value;
  if (!fields(receipt, ["responsibility_id", "responsibility_version", "step", "identity", "at"],
      ["child_id", "proposal_id", "ruling_id", "supersedes"]) ||
      receipt.step !== input.step || !WORK_REGISTER_STEPS.includes(input.step) ||
      !text(receipt.at) || !text(receipt.responsibility_id) ||
      ("responsibility_id" in input && receipt.responsibility_id !== input.responsibility_id) ||
      !Number.isSafeInteger(receipt.responsibility_version) ||
      receipt.responsibility_version !== (input.step === "open" ? 1 : input.expected_version + 1) ||
      !fields(receipt.identity, ["key", "request_digest"]) || receipt.identity.key !== input_key ||
      !text(receipt.identity.request_digest) || !/^v1:sha256:[0-9a-f]{64}$/.test(receipt.identity.request_digest)) {
    throw invalid;
  }

  const withdrawal = "ruling_id" in input;
  const proposal = input.step === "propose" || "proposal_id" in input || withdrawal;
  const ruling = input.step === "rule" || withdrawal;
  if ((input.step === "delegate" ? !text(receipt.child_id) : receipt.child_id != null) ||
      (proposal ? !text(receipt.proposal_id) : receipt.proposal_id != null) ||
      (ruling ? !text(receipt.ruling_id) : receipt.ruling_id != null) ||
      ("proposal_id" in input && receipt.proposal_id !== input.proposal_id) ||
      (withdrawal && receipt.ruling_id !== input.ruling_id) ||
      (receipt.supersedes ?? null) !== (input.step === "rule" ? input.supersedes ?? null : null)) throw invalid;
  return value as unknown as WorkRegisterOutcome;
}
