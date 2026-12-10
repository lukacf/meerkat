/**
 * Durable decisions on the stdio gateway (`meta/decisions/*`).
 *
 * The host reads, presents and withdraws the durable decisions of the
 * runtime's persistent state directory through the `MobHandle` wrappers
 * (`decisionsList`, `decisionsGet`, `decisionsRendering`, `decisionsPresent`,
 * `decisionsWithdraw`, `decisionsDecide`). A `decisionsDecide` without an
 * attestation is the stdio operator's; with a {@link DecisionAttestation}, a
 * decision ingress the launch declares (`runtime_options.decisions`) attests
 * the person who decided.
 *
 * What a host showed is a {@link DecisionPresentation}: built from named
 * fields, checked when it is built, and accepted by `decisionsPresent` and as
 * the `presentation` of a {@link DecisionAttestation}. A record in the
 * gateway's own request shape is accepted in both places as well, and is sent
 * as it is.
 *
 * `decisionsDecide` refuses while this SDK serves a host tool callback
 * ({@link DecideInsideToolCallbackError}): an agent's tool call never becomes
 * a decision.
 */
import { AsyncLocalStorage } from "node:async_hooks";

import { DecideInsideToolCallbackError } from "./errors.js";

const servingToolCallback = new AsyncLocalStorage<boolean>();

/** @internal Run `fn` as the handler of an agent's tool call. */
export function runAsToolCallback<T>(fn: () => Promise<T>): Promise<T> {
  return servingToolCallback.run(true, fn);
}

/** @internal Refuse a decide inside a host tool callback. */
export function refuseInsideToolCallback(): void {
  if (servingToolCallback.getStore() === true) {
    throw new DecideInsideToolCallbackError();
  }
}

/** The audience of a presentation shown to whoever acts for the decision's approver id. */
export interface DecisionApproverAudience {
  readonly kind: "approver";
  readonly approverId: string;
}

/** The audience of a presentation shown to the decision's named reviewer, a principal key. */
export interface DecisionReviewerAudience {
  readonly kind: "reviewer";
  readonly reviewer: string;
}

/** Who a presentation was shown to. */
export type DecisionAudience = DecisionApproverAudience | DecisionReviewerAudience;

/**
 * One canonical part of a rendering, as `decisionsRendering` answers it: its
 * position from 0, how many parts the split has, and the digest of the part's
 * bytes.
 */
export interface DecisionCanonicalPart {
  readonly index: number;
  readonly count: number;
  readonly partDigest: string;
}

/**
 * The link a summary carried to the full presentation, and the digest of the
 * rendering that link served.
 */
export interface DecisionPresentationLink {
  readonly reference: string;
  readonly servedDigest: string;
}

/**
 * What a host showed of a decision's rendering, as a
 * {@link DecisionPresentation} is built from it. `audience` is who it was
 * shown to and `subjectDigest` the digest of the rendering that was shown.
 * `partsShown` are the parts shown; `maxPartBytes` is the part size they were
 * read with, left out when the rendering was read as one part. `channelRef`
 * and `messageRef` say where it was shown, in the host's own terms, and
 * `atMs` when, by the host's clock in UNIX milliseconds. `link` is set for a
 * summary a surface with a size limit showed.
 */
export interface DecisionPresentationOptions {
  readonly audience: DecisionAudience;
  readonly subjectDigest: string;
  readonly partsShown: readonly DecisionCanonicalPart[];
  readonly channelRef: string;
  readonly messageRef: string;
  readonly atMs: number;
  readonly maxPartBytes?: number | null;
  readonly link?: DecisionPresentationLink | null;
}

/**
 * What a host adds to a rendering it showed whole, for
 * {@link DecisionPresentation.fromRendering}: who was shown it, where and
 * when, and the link when the host showed one beside the text. The digest,
 * the part size and the parts are the rendering's own and are not given
 * here.
 */
export interface DecisionRenderingShown {
  readonly audience: DecisionAudience;
  readonly channelRef: string;
  readonly messageRef: string;
  readonly atMs: number;
  readonly link?: DecisionPresentationLink | null;
  readonly subjectDigest?: never;
  readonly partsShown?: never;
  readonly maxPartBytes?: never;
}

const UINT32_MAX = 0xffff_ffff;

/** `value` as an object with members; anything else is refused. */
function memberObject(path: string, value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new TypeError(`${path} must be an object`);
  }
  return value as Record<string, unknown>;
}

/** Refuse a member of `record` that is none of `members`. */
function knownMembers(
  prefix: string,
  record: Record<string, unknown>,
  members: readonly string[],
  of: string,
): void {
  for (const key of Object.keys(record)) {
    if (!members.includes(key)) {
      throw new TypeError(`${prefix}${key} is not a member of ${of}`);
    }
  }
}

/** `value` is a string, the type of a text member of the request. */
function text(path: string, value: unknown): string {
  if (typeof value !== "string") throw new TypeError(`${path} must be a string`);
  return value;
}

/**
 * `value` is a whole number from 0 to `maximum`, the range the request
 * carries the member in.
 */
function unsigned(path: string, value: unknown, maximum: number, range: string): number {
  if (typeof value !== "number" || !Number.isInteger(value)) {
    throw new TypeError(`${path} must be an integer`);
  }
  if (value < 0 || value > maximum) {
    throw new TypeError(`${path} must be ${range}`);
  }
  return value;
}

// The three value rules of a typed presentation follow. Each mirrors a rule
// the gateway applies to the value alone, whatever decision is held, and
// answers as invalid params without naming the member; none is stricter than
// the gateway's. Every other rule is the gateway's alone: the byte limits,
// control and whitespace characters, the form of a principal key, a time of
// 0, and all that depends on the held decision.

const SHA256_DIGEST = /^sha256:[0-9a-f]{64}$/;

function digestRule(path: string, value: string): string {
  // Mirrors the gateway's digest rule: `is_sha256` in
  // crates/meerkat-core/src/approval/decision/keys.rs, which
  // `Sha256Digest::new` applies when `presentation_from_wire`
  // (crates/meerkat-runtime/src/decision/wire.rs) reads a presentation.
  if (!SHA256_DIGEST.test(value)) {
    throw new TypeError(`${path} must be "sha256:" and 64 lowercase hex digits`);
  }
  return value;
}

function notEmptyRule(path: string, value: string): string {
  // Mirrors the "not empty" part of the gateway's rules for the five texts of
  // a presentation: `is_reference` (the channel, the message and a link's
  // reference), `is_approver_id` and `is_principal_key` (a reviewer) in
  // crates/meerkat-core/src/approval/decision/keys.rs, which
  // `presentation_from_wire` (crates/meerkat-runtime/src/decision/wire.rs)
  // applies through each type's `new`.
  if (value === "") throw new TypeError(`${path} must not be empty`);
  return value;
}

function partSizeRule(path: string, value: number): number {
  // Mirrors the gateway's part size rule: `presentation_from_wire` in
  // crates/meerkat-runtime/src/decision/wire.rs refuses a part size of 0.
  if (value < 1) throw new TypeError(`${path} must be at least 1`);
  return value;
}

function checkedAudience(value: unknown): DecisionAudience {
  const audience = memberObject("audience", value);
  if (audience.kind === "approver") {
    knownMembers("audience.", audience, ["kind", "approverId"], "an approver audience");
    return Object.freeze({
      kind: "approver",
      approverId: notEmptyRule(
        "audience.approverId",
        text("audience.approverId", audience.approverId),
      ),
    });
  }
  if (audience.kind === "reviewer") {
    knownMembers("audience.", audience, ["kind", "reviewer"], "a reviewer audience");
    return Object.freeze({
      kind: "reviewer",
      reviewer: notEmptyRule("audience.reviewer", text("audience.reviewer", audience.reviewer)),
    });
  }
  throw new TypeError('audience.kind must be "approver" or "reviewer"');
}

function checkedPart(path: string, value: unknown, digest: string): DecisionCanonicalPart {
  const part = memberObject(path, value);
  return Object.freeze({
    index: unsigned(`${path}.index`, part.index, UINT32_MAX, "an unsigned 32-bit integer"),
    count: unsigned(`${path}.count`, part.count, UINT32_MAX, "an unsigned 32-bit integer"),
    partDigest: digestRule(`${path}.${digest}`, text(`${path}.${digest}`, part[digest])),
  });
}

function checkedLink(value: unknown): DecisionPresentationLink {
  const link = memberObject("link", value);
  knownMembers("link.", link, ["reference", "servedDigest"], "a link");
  return Object.freeze({
    reference: notEmptyRule("link.reference", text("link.reference", link.reference)),
    servedDigest: digestRule("link.servedDigest", text("link.servedDigest", link.servedDigest)),
  });
}

function checkedPartSize(path: string, value: unknown): number {
  return partSizeRule(path, unsigned(path, value, UINT32_MAX, "an unsigned 32-bit integer"));
}

/**
 * What a host showed of a decision's rendering: who it was shown to, the
 * digest of the rendering, the parts shown, where and when.
 *
 * Built from a camelCase {@link DecisionPresentationOptions};
 * {@link DecisionPresentation.fromRendering} builds one from the answer of
 * `decisionsRendering` for a host that showed the whole text. Accepted by
 * `MobHandle.decisionsPresent` and as the `presentation` of a
 * {@link DecisionAttestation}. It is a statement of what was shown and
 * grants nothing: the gateway decides whether it counts.
 *
 * Checked when it is built, before anything is sent, and not changed
 * afterwards: the instance is frozen, as everything it keeps is. Each fault
 * is a `TypeError` whose message begins with the member at fault
 * (`partsShown[0].partDigest`): a member that is missing, unknown or of the
 * wrong type; an integer outside the range the request carries; a digest
 * that is not `sha256:` and 64 lowercase hex digits; an empty `approverId`,
 * `reviewer`, `channelRef`, `messageRef` or link `reference`; or a
 * `maxPartBytes` of 0. Everything else is the gateway's to say, and it
 * answers with an `RpcError`: the length and characters of a text, the form
 * of a reviewer's principal key, and whether the presentation counts for the
 * held decision.
 *
 * `atMs` stops at `Number.MAX_SAFE_INTEGER` (2^53 - 1), the largest whole
 * number a JavaScript number holds exactly: a later time cannot be given as
 * a number. That is the bound of the number type, not a rule of the gateway,
 * which carries the time as an unsigned 64-bit integer.
 *
 * The calls take the typed path for an instance of this class. A record in
 * the gateway's own snake_case shape is the other path and is sent as it is:
 * a camelCase object that was not passed through this constructor is such a
 * record, and the gateway refuses its members.
 */
export class DecisionPresentation {
  private readonly shown: {
    readonly audience: DecisionAudience;
    readonly subjectDigest: string;
    readonly partsShown: readonly DecisionCanonicalPart[];
    readonly channelRef: string;
    readonly messageRef: string;
    readonly atMs: number;
    readonly maxPartBytes: number | undefined;
    readonly link: DecisionPresentationLink | undefined;
  };

  constructor(options: DecisionPresentationOptions) {
    const given = memberObject("presentation", options);
    knownMembers(
      "",
      given,
      [
        "audience",
        "subjectDigest",
        "partsShown",
        "channelRef",
        "messageRef",
        "atMs",
        "maxPartBytes",
        "link",
      ],
      "a presentation",
    );
    const audience = checkedAudience(given.audience);
    const subjectDigest = digestRule("subjectDigest", text("subjectDigest", given.subjectDigest));
    if (!Array.isArray(given.partsShown)) throw new TypeError("partsShown must be an array");
    // `Array.from` visits every position, the hole of a sparse array too,
    // which `map` passes over: a hole is refused where it stands and is never
    // kept and sent as null.
    const partsShown = Array.from(given.partsShown, (part: unknown, position: number) => {
      const path = `partsShown[${position}]`;
      knownMembers(`${path}.`, memberObject(path, part), ["index", "count", "partDigest"], "a part");
      return checkedPart(path, part, "partDigest");
    });
    this.shown = Object.freeze({
      audience,
      subjectDigest,
      partsShown: Object.freeze(partsShown),
      channelRef: notEmptyRule("channelRef", text("channelRef", given.channelRef)),
      messageRef: notEmptyRule("messageRef", text("messageRef", given.messageRef)),
      atMs: unsigned(
        "atMs",
        given.atMs,
        Number.MAX_SAFE_INTEGER,
        "an unsigned integer no greater than Number.MAX_SAFE_INTEGER",
      ),
      maxPartBytes:
        given.maxPartBytes === undefined || given.maxPartBytes === null
          ? undefined
          : checkedPartSize("maxPartBytes", given.maxPartBytes),
      link: given.link === undefined || given.link === null ? undefined : checkedLink(given.link),
    });
    // The value was checked as it was built, so nothing of it may be assigned
    // afterwards: the instance is frozen, as everything it keeps is.
    Object.freeze(this);
  }

  /**
   * The presentation of a rendering that was shown whole.
   *
   * `rendering` is the answer of `MobHandle.decisionsRendering`. Its
   * `subject_digest`, its `max_part_bytes` (none when the rendering was read
   * as one part) and its `parts` are carried over as they are, so that the
   * three cannot disagree with what was read; `shown` adds who was shown it,
   * where and when, and the link when the host showed one beside the text.
   *
   * Nothing is added to the answer and nothing is guessed: an answer that
   * holds no part builds a presentation that shows none, which the gateway
   * refuses without a link (`presentation_incomplete`). A member of the
   * answer this SDK does not know is passed over. The digest, the part size
   * and the parts are not taken beside the answer. An answer that is not a
   * rendering answer is refused as the constructor refuses, the message
   * naming the answer's own member under `rendering`
   * (`rendering.parts[1].part_digest`).
   *
   * For a summary that showed no part, build the presentation with the
   * constructor, `partsShown: []` and its `link`.
   */
  static fromRendering(
    rendering: Record<string, unknown>,
    shown: DecisionRenderingShown,
  ): DecisionPresentation {
    if (rendering === null || typeof rendering !== "object" || Array.isArray(rendering)) {
      throw new TypeError("rendering must be the answer of decisionsRendering: an object");
    }
    const added = memberObject("shown", shown);
    for (const member of ["subjectDigest", "partsShown", "maxPartBytes"]) {
      if (member in added) {
        throw new TypeError(`${member} is the rendering's own: it is not given beside it`);
      }
    }
    const subjectDigest = digestRule(
      "rendering.subject_digest",
      text("rendering.subject_digest", rendering.subject_digest),
    );
    const maxPartBytes =
      rendering.max_part_bytes === undefined || rendering.max_part_bytes === null
        ? undefined
        : checkedPartSize("rendering.max_part_bytes", rendering.max_part_bytes);
    if (!Array.isArray(rendering.parts)) throw new TypeError("rendering.parts must be an array");
    // Every position, a hole included, as in the constructor: a hole is
    // refused here, under the answer's own name.
    const partsShown = Array.from(rendering.parts, (part: unknown, position: number) =>
      checkedPart(`rendering.parts[${position}]`, part, "part_digest"),
    );
    return new DecisionPresentation({
      ...(added as unknown as DecisionRenderingShown),
      subjectDigest,
      partsShown,
      maxPartBytes,
    });
  }

  /**
   * The presentation as the gateway's request object, in the gateway's own
   * snake_case names. The two options are left out when they were not given.
   */
  toDict(): Record<string, unknown> {
    const shown = this.shown;
    const wire: Record<string, unknown> = {
      audience:
        shown.audience.kind === "approver"
          ? { kind: "approver", approver_id: shown.audience.approverId }
          : { kind: "reviewer", reviewer: shown.audience.reviewer },
      subject_digest: shown.subjectDigest,
      parts_shown: shown.partsShown.map((part) => ({
        index: part.index,
        count: part.count,
        part_digest: part.partDigest,
      })),
      channel_ref: shown.channelRef,
      message_ref: shown.messageRef,
      at_ms: shown.atMs,
    };
    if (shown.maxPartBytes !== undefined) wire.max_part_bytes = shown.maxPartBytes;
    if (shown.link !== undefined) {
      wire.link = { reference: shown.link.reference, served_digest: shown.link.servedDigest };
    }
    return wire;
  }
}

/**
 * @internal The request object of a presentation: a typed presentation as it
 * says itself, and anything else as it was given.
 */
export function decisionPresentationWire(
  presentation: DecisionPresentation | Record<string, unknown>,
): Record<string, unknown> {
  return presentation instanceof DecisionPresentation ? presentation.toDict() : presentation;
}

/**
 * A host ingress's attestation of the person who decided: `ingress` names a
 * decision ingress the launch declares, `subject` the person it
 * authenticated, `scope` the authentication scope (for example the chat
 * session), `eventRef` the ingress's reference of the decide event (no other
 * decision may use it), and `observedAtMs` the time the ingress observed it.
 * `presentation` is what the ingress showed the person, when it showed the
 * decision itself: a {@link DecisionPresentation}, or a record in the
 * `meta/decisions/present` shape, which is sent as it is.
 */
export interface DecisionAttestation {
  ingress: string;
  subject: string;
  scope: string;
  eventRef: string;
  observedAtMs: number;
  presentation?: DecisionPresentation | Record<string, unknown>;
}

/** The filters and page of a `decisionsList`. */
export interface DecisionListOptions {
  kind?: string;
  phase?: string;
  approverId?: string;
  requester?: string;
  after?: string;
  limit?: number;
}

/** A `decisionsDecide`. */
export interface DecisionDecideOptions {
  approve: boolean;
  presentedDigest: string;
  reason?: string;
  attestation?: DecisionAttestation;
}

/**
 * One decision ingress a launch declares (`runtime_options.decisions`): a
 * host channel that authenticates the people who decide through it.
 * `ingress` is 1 to 64 of `a-z`, `0-9`, `.`, `_` and `-`, never
 * `operator` (the built-in stdio operator); `maxClockSkewMs` is how far
 * ahead of the gateway's clock an attested event's time may be, at most one
 * hour (3_600_000).
 */
export interface DecisionIngressDeclaration {
  ingress: string;
  attests: "person";
  maxClockSkewMs: number;
}

/** @internal The wire form of `runtime_options.decisions`. */
export function decisionIngressesOption(
  ingresses: readonly DecisionIngressDeclaration[],
): Record<string, unknown> {
  return {
    ingresses: ingresses.map((entry) => ({
      ingress: entry.ingress,
      attests: entry.attests,
      max_clock_skew_ms: entry.maxClockSkewMs,
    })),
  };
}

/** @internal The wire params of a `meta/decisions/list`. */
export function decisionListParams(
  options: DecisionListOptions = {},
): Record<string, unknown> {
  const params: Record<string, unknown> = {};
  if (options.kind !== undefined) params.kind = options.kind;
  if (options.phase !== undefined) params.phase = options.phase;
  if (options.approverId !== undefined) params.approver_id = options.approverId;
  if (options.requester !== undefined) params.requester = options.requester;
  if (options.after !== undefined) params.after = options.after;
  if (options.limit !== undefined) params.limit = options.limit;
  return params;
}

/** @internal The wire params of a `meta/decisions/decide`. */
export function decisionDecideParams(
  decisionId: string,
  options: DecisionDecideOptions,
): Record<string, unknown> {
  const params: Record<string, unknown> = {
    decision_id: decisionId,
    approve: options.approve,
    presented_digest: options.presentedDigest,
  };
  if (options.reason !== undefined) params.reason = options.reason;
  if (options.attestation !== undefined) {
    const attestation = options.attestation;
    const wire: Record<string, unknown> = {
      ingress: attestation.ingress,
      subject: attestation.subject,
      scope: attestation.scope,
      event_ref: attestation.eventRef,
      observed_at_ms: attestation.observedAtMs,
    };
    if (attestation.presentation !== undefined) {
      wire.presentation = decisionPresentationWire(attestation.presentation);
    }
    params.attestation = wire;
  }
  return params;
}
