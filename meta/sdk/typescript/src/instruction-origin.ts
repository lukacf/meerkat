/** Private, host-only instruction provenance over the stock stdio gateway. */
import { createHash } from "node:crypto";
import { isDeepStrictEqual } from "node:util";
import { ContractMismatchError, RpcError, isIdentityRefusalKind } from "./errors.js";
import {
  INSTRUCTION_NEXT_SESSION_REASONS, INSTRUCTION_OUTCOME_KINDS,
  parseIdentityOutcome, type IdentityDone,
} from "./identities.js";

/**
 * Native wire records. Store them intact, separately from the original words.
 * The SDK refuses integers outside JavaScript's safe range.
 */
export interface InstructionOriginReader {
  readonly kind: "human";
  readonly id: string;
  readonly qualification: { readonly kind: "qualified"; readonly trust_domain_id: string };
}
export interface InstructionMessageRef {
  readonly speaker: InstructionOriginReader;
  readonly channel: string;
  readonly message_id: string;
  readonly message_revision: string;
  readonly authored_at: string;
  readonly content_sha256: string;
  readonly body_bytes: number;
}
export interface InstructionEdit {
  readonly operation_id: string;
  readonly request_digest: string;
  readonly requester: { readonly kind: "host"; readonly surface: "rpc" };
  readonly previous_spec_revision: number;
  readonly previous_spec_digest: string;
  readonly source: InstructionMessageRef;
  readonly mob_id: string;
  readonly incarnation: string;
  readonly member: { readonly identity: string; readonly generation: number };
  readonly life: string;
  readonly session_id: string;
  readonly spec_revision: number;
  readonly spec_digest: string;
  readonly target_generation: number;
  readonly applied: {
    readonly namespace: string;
    readonly key: string;
    readonly revision: number;
    readonly content_sha256: string;
    readonly body_bytes: number;
  };
}
export interface InstructionOriginLink {
  readonly edit: InstructionEdit;
  readonly receipt_digest: string;
}
export interface ReserveInstructionOriginOptions {
  readonly name: string;
  readonly requestId: string;
  readonly expectedSpecDigest: string;
  readonly source: InstructionMessageRef;
  readonly words: string;
  readonly includeForks: true;
}
export interface InstructionOriginReservation {
  readonly change: IdentityDone;
  /** A change can commit without a link. Reconcile it separately, never retry automatically. */
  readonly pending: InstructionOriginLink | null;
}

export type InstructionArchiveRequest =
  | { readonly action: "reserve"; readonly edit: InstructionEdit }
  | { readonly action: "committed" | "complete"; readonly link: InstructionOriginLink }
  | { readonly action: "disclose"; readonly link: InstructionOriginLink; readonly reader: InstructionOriginReader };

/**
 * Accept only after checking the authenticated speaker, target, audience and exact original
 * bytes independently. Reserve, record a fresh commit and complete atomically once each.
 * Reopen the original and check access for this reader on every disclosure. Never return
 * words. Failures deny access. An archive write may settle after the gateway timeout.
 */
export type InstructionOriginArchive = (
  request: InstructionArchiveRequest,
) => { accepted: boolean } | Promise<{ accepted: boolean }>;

type Row = Record<string, unknown>;
type OriginRpc = (method: string, params: Row, decide: (request: unknown) => Promise<boolean>) => Promise<unknown>;

function requireValid(ok: unknown): asserts ok {
  if (!ok) throw new ContractMismatchError("Invalid or inconsistent instruction origin record");
}

// Plain data only. Prevent getters or toJSON from changing a checked record on the wire.
function shape(value: unknown, keys: string[], optional: string[] = []): value is Row {
  if (typeof value !== "object" || value === null || Object.getPrototypeOf(value) !== Object.prototype) return false;
  return keys.every((key) => Object.hasOwn(value, key)) && Reflect.ownKeys(value).every((key) => {
    const field = Object.getOwnPropertyDescriptor(value, key);
    return typeof key === "string" && (keys.includes(key) || optional.includes(key)) &&
      field?.enumerable && "value" in field;
  });
}

const text = (v: unknown): v is string =>
  typeof v === "string" && v.length > 0 && v.trim() === v && !/[\p{Cc}\p{Cs}]/u.test(v);
const digest = (v: unknown) => text(v) && /^sha256:[0-9a-f]{64}$/.test(v);
const sha256 = (s: string) => "sha256:" + createHash("sha256").update(s).digest("hex");
// JSON.parse can round a native u64. Reject it before disclosure, storage or retransmission.
const uint = (v: unknown, min = 1): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= min;

function reader(v: unknown): v is InstructionOriginReader {
  return shape(v, ["kind", "id", "qualification"]) && v.kind === "human" && text(v.id) &&
    shape(v.qualification, ["kind", "trust_domain_id"]) && v.qualification.kind === "qualified" &&
    text(v.qualification.trust_domain_id);
}

function source(v: unknown): v is InstructionMessageRef {
  return shape(v, ["speaker", "channel", "message_id", "message_revision", "authored_at", "content_sha256", "body_bytes"]) &&
    reader(v.speaker) && text(v.channel) && text(v.message_id) && text(v.message_revision) &&
    text(v.authored_at) && digest(v.content_sha256) && uint(v.body_bytes);
}

function edit(v: unknown): v is InstructionEdit {
  return shape(v, [
    "operation_id", "request_digest", "requester", "previous_spec_revision", "previous_spec_digest",
    "source", "mob_id", "incarnation", "member", "life", "session_id", "spec_revision",
    "spec_digest", "target_generation", "applied",
  ]) && text(v.operation_id) && /^host\.[0-9a-f]{32}\..+$/.test(v.operation_id) && digest(v.request_digest) &&
    shape(v.requester, ["kind", "surface"]) && v.requester.kind === "host" && v.requester.surface === "rpc" &&
    uint(v.previous_spec_revision) && digest(v.previous_spec_digest) && source(v.source) &&
    text(v.mob_id) && text(v.incarnation) && shape(v.member, ["identity", "generation"]) &&
    text(v.member.identity) && uint(v.member.generation, 0) && text(v.life) &&
    /^[0-9]+\.[0-9]+$/.test(v.life) && text(v.session_id) &&
    uint(v.spec_revision) && v.spec_revision === v.previous_spec_revision + 1 && digest(v.spec_digest) &&
    uint(v.target_generation) && shape(v.applied, ["namespace", "key", "revision", "content_sha256", "body_bytes"]) &&
    v.applied.namespace === "meerkat.identity.instructions" && text(v.applied.key) && uint(v.applied.revision) &&
    digest(v.applied.content_sha256) && uint(v.applied.body_bytes);
}

function link(v: unknown): v is InstructionOriginLink {
  return shape(v, ["edit", "receipt_digest"]) && edit(v.edit) && digest(v.receipt_digest);
}

/** Only the exact acknowledgement crosses back to the gateway, never exception text. */
async function accepts(archive: InstructionOriginArchive, request: InstructionArchiveRequest): Promise<boolean> {
  try {
    const reply = await archive(structuredClone(request));
    return shape(reply, ["accepted"]) && reply.accepted === true;
  } catch {
    return false;
  }
}

function changeResult(raw: unknown, name: string, reserved: InstructionEdit, hasPending: boolean): IdentityDone {
  requireValid(shape(raw, ["outcome", "operation_id", "agents"]) && raw.outcome === "done" &&
    raw.operation_id === reserved.operation_id && Array.isArray(raw.agents) && raw.agents.length === 1);
  const agent: unknown = raw.agents[0];
  requireValid(shape(agent, ["name", "state", "spec_digest", "spec_revision"], ["session_id", "instructions"]) &&
    agent.name === name && agent.state === "committed" && agent.spec_digest === reserved.spec_digest &&
    // Intervening edits can restore the old digest at a higher revision.
    // Report the native commit, but only the reserved revision can carry a link.
    uint(agent.spec_revision, reserved.spec_revision) && (!hasPending || agent.spec_revision === reserved.spec_revision) &&
    (!("session_id" in agent) || agent.session_id === reserved.session_id));
  if ("instructions" in agent) {
    const step = agent.instructions;
    requireValid(shape(step, ["kind"], ["reason"]) &&
      INSTRUCTION_OUTCOME_KINDS.some((kind) => step.kind === kind) &&
      (step.kind === "applies_at_next_session"
        ? INSTRUCTION_NEXT_SESSION_REASONS.some((reason) => step.reason === reason)
        : !("reason" in step)));
  }
  const result = parseIdentityOutcome(raw);
  requireValid(result.outcome === "done");
  return result;
}

export async function reserveOrigin(
  rpc: OriginRpc, options: ReserveInstructionOriginOptions, archive: InstructionOriginArchive, mobId?: string,
): Promise<InstructionOriginReservation> {
  requireValid(typeof archive === "function" &&
    shape(options, ["name", "requestId", "expectedSpecDigest", "source", "words", "includeForks"]));
  const { name, requestId, expectedSpecDigest, words, includeForks } = options;
  requireValid(text(name) && text(requestId) && digest(expectedSpecDigest) && includeForks === true &&
    source(options.source) && typeof words === "string" && !/\p{Cs}/u.test(words) &&
    options.source.body_bytes === Buffer.byteLength(words) &&
    options.source.content_sha256 === sha256(words));
  const original = structuredClone(options.source);
  let reserved: InstructionEdit | undefined;
  let committed: InstructionOriginLink | undefined;
  let next: "reserve" | "committed" | null = "reserve";
  const result = await rpc("meta/identity/instruction_origin/reserve", {
    name, request_id: requestId, expected_spec_digest: expectedSpecDigest,
    source: original, words, include_forks: true,
  }, async (request) => {
    const action = next;
    next = null; // Claim each step before yielding to the host.
    if (action === "reserve" && shape(request, ["action", "edit"]) && request.action === action &&
        edit(request.edit) && request.edit.previous_spec_digest === expectedSpecDigest &&
        request.edit.operation_id.replace(/^host\.[0-9a-f]{32}\./, "") === requestId &&
        (request.edit.applied.key === name || request.edit.applied.key === sha256(name)) &&
        (mobId === undefined || request.edit.mob_id === mobId) && isDeepStrictEqual(request.edit.source, original) &&
        await accepts(archive, { action, edit: request.edit })) {
      reserved = request.edit;
      next = "committed";
      return true;
    }
    if (action === "committed" && shape(request, ["action", "link"]) && request.action === action &&
        link(request.link) && isDeepStrictEqual(request.link.edit, reserved) &&
        await accepts(archive, { action, link: request.link })) {
      committed = request.link;
      return true;
    }
    return false;
  });
  requireValid(reserved && shape(result, ["change", "pending"]));
  const change = changeResult(result.change, name, reserved, result.pending !== null);
  if (result.pending === null) return { change, pending: null };
  requireValid(committed && isDeepStrictEqual(result.pending, committed));
  return { change, pending: committed };
}

export function originResult(response: unknown, id: string, method: string): unknown {
  requireValid(shape(response, ["jsonrpc", "id"], ["result", "error"]) &&
    response.jsonrpc === "2.0" && response.id === id && Object.keys(response).length === 3);
  if ("error" in response) {
    const error = response.error;
    requireValid(shape(error, ["code", "message"], ["data"]) && typeof error.code === "number" &&
      Number.isSafeInteger(error.code) && typeof error.message === "string");
    const kind = (error.data as Row | undefined)?.kind;
    const known = typeof kind === "string" && (isIdentityRefusalKind(kind) || kind === "candidate_launch" ||
      kind === "instruction_origin_unavailable" || kind === "instruction_origin_sections_unsupported");
    throw new RpcError(error.code, "Instruction origin request refused", id, method, known ? { kind } : undefined);
  }
  return response.result;
}

export async function confirmOrigin(
  rpc: OriginRpc, pending: InstructionOriginLink, archive: InstructionOriginArchive,
  audience: InstructionOriginReader | null, mobId?: string,
): Promise<InstructionOriginLink> {
  requireValid(typeof archive === "function" && link(pending) &&
    (mobId === undefined || pending.edit.mob_id === mobId) && (audience === null || reader(audience)));
  const exact = structuredClone(pending);
  const who = structuredClone(audience);
  const expected: InstructionArchiveRequest = who
    ? { action: "disclose", link: exact, reader: who } : { action: "complete", link: exact };
  let attempted = false;
  let accepted = false;
  const result = await rpc(
    who ? "meta/identity/instruction_origin/verify" : "meta/identity/instruction_origin/complete",
    who ? { reader: who, link: exact } : { pending: exact },
    async (request) => {
      if (attempted) return false;
      attempted = true;
      accepted = isDeepStrictEqual(request, expected) && await accepts(archive, expected);
      return accepted;
    },
  );
  requireValid(accepted && (who
    ? shape(result, ["verified"]) && result.verified === true
    : shape(result, ["link"]) && isDeepStrictEqual(result.link, exact)));
  return exact;
}
