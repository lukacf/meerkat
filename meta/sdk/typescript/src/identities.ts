/**
 * Long-term agents from host code (`meta/identity/*`).
 *
 * A long-term agent is a durable, named member of the mob: it keeps its own
 * conversation and memory across restarts and is addressed by name. An agent
 * made at run time is the same kind of agent as one the host's configuration
 * declares, and every agent is read and changed through the same calls:
 * `MetaRuntime.identities` (an `IdentitiesHandle`) has one call per host
 * method.
 *
 * Writes: `create` (1 to 256 agents, all or nothing), `update`, `archive`,
 * `unarchive`, `remove`, `adopt`, `settlePreparation`, `withdraw` and
 * `changesHold`. Reads: `list`, `get`, `operation`, `directory`, `plan`,
 * `tools` and `launchPreview` (what the next start of the mob would do with
 * each agent, {@link LaunchPreview}). A read never wakes an agent.
 *
 * Requests are spelled once, here, as every surface writes them: a create
 * names `agents: [{name, profile, ...}]` ({@link AgentSpec}), a change of
 * one agent names it `name`, and a refusal's `field` is a path into that
 * request under the wire's names (`agents[1].name`, `set.labels`,
 * `peers_add[0]`).
 *
 * A change resolves one typed outcome, discriminated by `outcome`:
 *
 * - `done`: the change committed;
 * - `pending_decision`: a person must decide. This is a normal answer, not
 *   an error: nothing but the decision is written, and the same `requestId`
 *   and request return the same state. Read the operation later with
 *   `identities.operation({ operationId: outcome.operationId })`;
 * - `pending_preparation`: committed, not usable until the host has prepared
 *   the agent and settled it (`settlePreparation`);
 * - a refusal rejects with `IdentityRefusedError`, the one error of the
 *   family, with the typed `kind`, `field` and `detail`. Only `operation`
 *   resolves a refusal as a value (`refused`): the operation it read ended
 *   with one.
 *
 * Vocabulary: refusal kinds (`IDENTITY_REFUSAL_KINDS`), the outcome tokens
 * ({@link IDENTITY_OUTCOMES}), an instruction outcome's kinds and reasons
 * ({@link INSTRUCTION_OUTCOME_KINDS}, {@link INSTRUCTION_NEXT_SESSION_REASONS}),
 * a seat ({@link AGENT_SEATS}) and the reasons a tool may not be added to an
 * agent or handed back ({@link AGENT_TOOL_REASONS}) are closed: a new value
 * is a breaking change, and each list is checked against the gateway's
 * own. So are a launch preview's words and reasons
 * ({@link LAUNCH_CHANGE_KINDS}, {@link LAUNCH_CHANGE_REASONS},
 * {@link LAUNCH_SESSION_STATES}, {@link LAUNCH_SESSION_REASONS}). A gateway
 * newer than this SDK may still send one this SDK does not
 * list: it reaches you as its token, never as a throw. Advisory values (an
 * agent's `readiness`, a change's `state`, a provenance's `entered` and
 * consent, a directory verdict, the `cause` of a profile the directory
 * refuses and the `kind` of its requester, a plan's `outcome` and `change`,
 * an agent's `addressability` and `runtimeModeOverride` as read back, the
 * `effect` on an agent's schedules) are open: a value this SDK does not
 * know is kept as the gateway sent it.
 */
// errors.ts imports nothing, so this runtime import adds no cycle.
import { ContractMismatchError, parseIdentityRefusal, type IdentityRefusal } from "./errors.js";

/** The outcome tokens of a change, a closed vocabulary. */
export const IDENTITY_OUTCOMES = [
  "done",
  "pending_decision",
  "pending_preparation",
  "refused",
] as const;
/** What became of an update's instructions change, a closed vocabulary. */
export const INSTRUCTION_OUTCOME_KINDS = [
  "applies_at_next_run",
  "applies_after_compaction",
  "applies_at_next_session",
  "unchanged",
] as const;
export type InstructionOutcomeKind = (typeof INSTRUCTION_OUTCOME_KINDS)[number];
/**
 * Why an instructions change applies only when the agent next starts afresh,
 * a closed vocabulary.
 */
export const INSTRUCTION_NEXT_SESSION_REASONS = [
  "prepared_authorization_required",
  "slot_limit_exceeded",
  "active_set_budget_exceeded",
  "lowering_unavailable",
  "body_too_large",
  "record_unavailable",
] as const;
export type InstructionNextSessionReason = (typeof INSTRUCTION_NEXT_SESSION_REASONS)[number];
/** Whether the agent a create committed is seated, a closed vocabulary. */
export const AGENT_SEATS = ["seated", "owed"] as const;
export type AgentSeat = (typeof AGENT_SEATS)[number];
/**
 * Why a tool may not be added to an agent, or handed back by it, a closed
 * vocabulary ({@link AgentToolChoice}). A save of a single tool is refused
 * in the same words: most of the tokens name the `feature` of its
 * `unsupported` refusal, and `access_denied` is a refusal's kind.
 * `no_access_configuration` and `tool_given_by_profile` are said by the read
 * alone: a save that names a tool the profile gives is not refused, the
 * name is left out.
 *
 * `access_denied` on an entry has three meanings, and the page says which
 * (`changeRefusal.kind` of the {@link AgentToolsPage}): the caller's surface
 * refuses it a change of the agent's tools (`access_denied`, or another
 * kind of the surface's, such as `approval_unavailable`); the host's
 * identity policy does not give the change (`change_denied`); the agent is
 * one its host configures (`owner_read_only`).
 */
export const AGENT_TOOL_REASONS = [
  "tool_choices_not_taken_by_this_build",
  "access_denied",
  "no_access_configuration",
  "tool_grant_required",
  "tool_family_has_no_table",
  "tool_given_by_profile",
  "tool_not_offered_by_host",
  "tool_held_by_a_member",
  "tool_overrides_of_a_placed_agent",
  "tool_overrides_by_an_agent",
] as const;
/** One reason of the closed {@link AGENT_TOOL_REASONS} vocabulary. */
export type AgentToolReason = (typeof AGENT_TOOL_REASONS)[number];
/** Whether `reason` is one of {@link AGENT_TOOL_REASONS}. */
export function isAgentToolReason(reason: unknown): reason is AgentToolReason {
  return (
    typeof reason === "string" && (AGENT_TOOL_REASONS as readonly string[]).includes(reason)
  );
}
/** Who reaches an agent, as a create and an update set it. */
export type AgentAddressability = "addressable" | "internal_only";
/** How an agent runs, as a create and an update set it. */
export type AgentRuntimeMode = "autonomous_host" | "turn_driven";
/** The changes of the family, as `plan` names them. */
export const IDENTITY_CHANGES = [
  "create",
  "update",
  "archive",
  "unarchive",
  "remove",
  "adopt",
] as const;
export type IdentityChange = (typeof IDENTITY_CHANGES)[number];

// -- Requests ---------------------------------------------------------------

/**
 * Host-attested evidence of where a request came from. Recorded with the
 * change, never authority.
 */
export interface SourceEvidence {
  attestor: string;
  subject: string;
  sourceRef: string;
  observedAtMs: number;
}

/**
 * What host code adds to every change. `requestId` names the change: the
 * same id and request return the same state and commit at most once, so a
 * retry after a lost answer is safe, and another request under the same id
 * is refused `operation_reused`. `proposer` and `sourceEvidence` are
 * recorded with the change, never authority.
 */
export interface IdentityChangeOptions {
  requestId: string;
  proposer?: string;
  sourceEvidence?: SourceEvidence;
}

/**
 * One agent of a create.
 *
 * `name` is unique in the mob and never available again once the agent is
 * removed. `profile` is one of the mob's profiles: it gives the agent's
 * default model, tools and skills. Optional: `displayName`; `instructions`, its
 * standing brief; `context`, descriptive and never authority; `labels`;
 * `firstMessage`, its first turn, run once (text, or a list of content
 * blocks); `peers`, the agents it can message, by name (agents of the mob,
 * or other agents of the same create); `addressability`, who reaches it
 * (`addressable`, which leaving it out means, or `internal_only`);
 * `runtimeModeOverride`, how it runs (`autonomous_host` or `turn_driven`;
 * left out, as its profile says). The last two are the members and values
 * of a roster row, with the same meaning.
 */
export interface AgentSpec {
  name: string;
  profile: string;
  /** Explicit model ID, subject to host policy. Omit to inherit the profile's model. */
  model?: string;
  displayName?: string;
  instructions?: readonly string[];
  context?: unknown;
  labels?: Readonly<Record<string, string>>;
  firstMessage?: string | readonly Readonly<Record<string, unknown>>[];
  peers?: readonly string[];
  addressability?: AgentAddressability;
  runtimeModeOverride?: AgentRuntimeMode;
  /** Legacy helper for the `group` label, which may participate in access policy. */
  displayGroup?: string;
  /** Preferred for display-only grouping in the Console. Leaves labels unchanged. */
  presentationGroup?: string;
}

/** A create of 1 to 256 agents, all or nothing. They may name each other as peers. */
export interface CreateAgents extends IdentityChangeOptions {
  agents: readonly AgentSpec[];
}

/**
 * What an update sets. A member left out is unchanged. `instructions` and
 * `context` are replaced whole. `labels` sets each key it names and keeps
 * the agent's other labels; `labelsRemove` names keys to remove. A reserved
 * label the agent carries (one of Meta's own, or one the policy reserves,
 * that its configuration gave it before its adoption) stays through an
 * update that does not name it; an update that would change or remove it is
 * refused `reserved_key` at `set.labels`, the removal of one of Meta's own
 * labels at `set.labels_remove`. A label
 * change reaches the agent's member at once while the member is idle, on the
 * same conversation; a member that held work then takes it at a retry of
 * the update, at its next update or at its next seat. `profile`
 * moves the agent to that profile's model and tools, on the same
 * conversation. `addressability` and `runtimeModeOverride` take the values
 * they take on a create ({@link AgentSpec}); an update sets a runtime mode
 * and cannot return the agent to its profile's.
 */
export interface AgentSet {
  displayName?: string;
  instructions?: readonly string[];
  context?: unknown;
  labels?: Readonly<Record<string, string>>;
  labelsRemove?: readonly string[];
  profile?: string;
  addressability?: AgentAddressability;
  runtimeModeOverride?: AgentRuntimeMode;
  /** Sets the legacy `group` label. */
  displayGroup?: string;
  /** Removes the legacy `group` label. */
  clearDisplayGroup?: boolean;
  /** Sets the display-only Console group independently of the `group` label. */
  presentationGroup?: string;
  /** Clears the display-only group. Omit presentationGroup when clearing. */
  clearPresentationGroup?: boolean;
}

/** Legacy display group label. Hosts can use this label for access decisions. */
export const DISPLAY_GROUP_LABEL = "group";

const CONTROL_CHARACTER = /\p{Cc}/u;
// The same six characters the Python SDK trims: space, tab, line feed,
// carriage return, vertical tab and form feed.
const OUTER_SPACE = /^[ \t\n\r\v\f]+|[ \t\n\r\v\f]+$/g;

/**
 * A display group as it is sent: a text, trimmed of spaces, tabs and line
 * breaks at its ends, not empty, and without a control character (the
 * gateway's rule for a label's value).
 */
function displayGroupValue(value: unknown, where: string): string {
  if (typeof value !== "string") throw new TypeError(`${where} is a text`);
  const group = value.replace(OUTER_SPACE, "");
  if (group.length === 0) throw new TypeError(`${where} is not empty`);
  if (CONTROL_CHARACTER.test(group)) throw new TypeError(`${where} holds no control character`);
  return group;
}

function presentationGroupValue(value: unknown, where: string): string {
  const group = displayGroupValue(value, where);
  if (/^\p{White_Space}+$/u.test(group)) {
    throw new TypeError(`${where} must contain more than whitespace`);
  }
  return group;
}

/** @internal Shared by the agent and Console roster readers. */
export function readPresentationGroup(value: unknown, what: string): { presentationGroup?: string } {
  if (value == null) return {};
  try {
    return { presentationGroup: presentationGroupValue(value, "presentation_group") };
  } catch {
    throw new ContractMismatchError(`invalid presentation_group in ${what}`);
  }
}

/**
 * `labels` with the display group under its label. A `group` label that
 * names another group beside the member is refused: name the group once.
 * The label is compared trimmed, as the member is sent.
 */
function labelsWithDisplayGroup(
  labels: Readonly<Record<string, string>> | undefined,
  displayGroup: unknown,
  where: string,
): Record<string, string> {
  const merged: Record<string, string> = { ...(labels ?? {}) };
  if (displayGroup === undefined) return merged;
  const group = displayGroupValue(displayGroup, where);
  const named: unknown = merged[DISPLAY_GROUP_LABEL];
  if (named !== undefined && !(typeof named === "string" && named.replace(OUTER_SPACE, "") === group)) {
    throw new TypeError(
      `${where} and the label '${DISPLAY_GROUP_LABEL}' name two display groups; name one`,
    );
  }
  merged[DISPLAY_GROUP_LABEL] = group;
  return merged;
}

/**
 * A change of one agent as a whole: its archive, its unarchive, its removal
 * or its adoption. `expectedSpecDigest` is the agent's `specDigest` as you
 * read it (`get` or `list`): an agent that changed meanwhile refuses
 * `stale_spec` with the current one. There is one spec digest on every
 * surface, the digest of the agent's record: the same value in `list`,
 * `get`, a change's outcome and `stale_spec`'s `current_digest`. An adoption
 * does not change it.
 */
export interface AgentChangeOptions extends IdentityChangeOptions {
  expectedSpecDigest: string;
}

/** An update of one agent: what it sets, and the peers it adds and removes. */
export interface UpdateAgentOptions extends AgentChangeOptions {
  set?: AgentSet;
  peersAdd?: readonly string[];
  peersRemove?: readonly string[];
}

/** A change of one agent as a whole, as `plan` takes it. */
export interface AgentRef extends AgentChangeOptions {
  name: string;
}

/** An update of one agent, as `plan` takes it. */
export interface UpdateAgent extends UpdateAgentOptions {
  name: string;
}

/**
 * An operation, named by your own request's `requestId` or by the
 * `operationId` an outcome named: exactly one.
 */
export type OperationRef =
  | { requestId: string; operationId?: undefined }
  | { operationId: string; requestId?: undefined };

/** Which agents a `list` reads. */
export interface ListAgentsOptions {
  profile?: string;
  includeArchived?: boolean;
  after?: string;
}

/** Which entries a `directory` reads. */
export interface DirectoryOptions {
  query?: string;
  after?: string;
}

function requestId(value: unknown): string {
  if (typeof value !== "string" || value.trim() === "") {
    throw new TypeError(
      "requestId is required: host code names each change, so that the same id " +
        "and request return the same state",
    );
  }
  return value;
}

function envelope(
  params: Record<string, unknown>,
  options: IdentityChangeOptions,
): Record<string, unknown> {
  if (options.proposer !== undefined) params.proposer = options.proposer;
  if (options.sourceEvidence !== undefined) {
    params.source_evidence = {
      attestor: options.sourceEvidence.attestor,
      subject: options.sourceEvidence.subject,
      source_ref: options.sourceEvidence.sourceRef,
      observed_at_ms: options.sourceEvidence.observedAtMs,
    };
  }
  return params;
}

function agentSpecParams(agent: AgentSpec): Record<string, unknown> {
  const params: Record<string, unknown> = { name: agent.name, profile: agent.profile };
  if (agent.model !== undefined) {
    if (typeof agent.model !== "string" || agent.model.trim() === "") {
      throw new TypeError("model must be a non-empty string");
    }
    params.model = agent.model;
  }
  if (agent.displayName !== undefined) params.display_name = agent.displayName;
  if (agent.presentationGroup !== undefined) {
    params.presentation_group = presentationGroupValue(agent.presentationGroup, "presentationGroup");
  }
  if (agent.instructions !== undefined && agent.instructions.length > 0) {
    params.instructions = [...agent.instructions];
  }
  if (agent.context !== undefined && agent.context !== null) params.context = agent.context;
  const labels = labelsWithDisplayGroup(agent.labels, agent.displayGroup, "displayGroup");
  if (Object.keys(labels).length > 0) params.labels = labels;
  if (agent.firstMessage !== undefined) {
    params.first_message =
      typeof agent.firstMessage === "string"
        ? agent.firstMessage
        : agent.firstMessage.map((block) => ({ ...block }));
  }
  if (agent.peers !== undefined && agent.peers.length > 0) params.peers = [...agent.peers];
  if (agent.addressability !== undefined) params.addressability = agent.addressability;
  if (agent.runtimeModeOverride !== undefined) {
    params.runtime_mode_override = agent.runtimeModeOverride;
  }
  return params;
}

/** @internal The params of `meta/identity/create`. */
export function createAgentsParams(request: CreateAgents): Record<string, unknown> {
  return envelope(
    {
      request_id: requestId(request.requestId),
      agents: request.agents.map(agentSpecParams),
    },
    request,
  );
}

function agentSetParams(set: AgentSet): Record<string, unknown> {
  const params: Record<string, unknown> = {};
  if (set.displayName !== undefined) params.display_name = set.displayName;
  if (set.clearPresentationGroup !== undefined && typeof set.clearPresentationGroup !== "boolean") {
    throw new TypeError("set.clearPresentationGroup must be a boolean");
  }
  if (set.clearPresentationGroup) {
    if (set.presentationGroup !== undefined) {
      throw new TypeError("set.presentationGroup and set.clearPresentationGroup conflict");
    }
    params.clear_presentation_group = true;
  } else if (set.presentationGroup !== undefined) {
    params.presentation_group = presentationGroupValue(set.presentationGroup, "set.presentationGroup");
  }
  if (set.instructions !== undefined) params.instructions = [...set.instructions];
  if (set.context !== undefined && set.context !== null) params.context = set.context;
  let labels: Record<string, string> | undefined =
    set.labels !== undefined ? { ...set.labels } : undefined;
  const labelsRemove = [...(set.labelsRemove ?? [])];
  if (set.clearDisplayGroup === true) {
    if (set.displayGroup !== undefined) {
      throw new TypeError("set.displayGroup is set or cleared, not both");
    }
    if (labels !== undefined && DISPLAY_GROUP_LABEL in labels) {
      throw new TypeError(
        `set.clearDisplayGroup removes the label '${DISPLAY_GROUP_LABEL}' that set.labels sets`,
      );
    }
    if (!labelsRemove.includes(DISPLAY_GROUP_LABEL)) labelsRemove.push(DISPLAY_GROUP_LABEL);
  } else if (set.displayGroup !== undefined) {
    if (labelsRemove.includes(DISPLAY_GROUP_LABEL)) {
      throw new TypeError(
        `set.displayGroup sets the label '${DISPLAY_GROUP_LABEL}' that set.labelsRemove removes`,
      );
    }
    labels = labelsWithDisplayGroup(labels, set.displayGroup, "set.displayGroup");
  }
  if (labels !== undefined) params.labels = labels;
  if (labelsRemove.length > 0) params.labels_remove = labelsRemove;
  if (set.profile !== undefined) params.profile = set.profile;
  if (set.addressability !== undefined) params.addressability = set.addressability;
  if (set.runtimeModeOverride !== undefined) {
    params.runtime_mode_override = set.runtimeModeOverride;
  }
  return params;
}

/** @internal The params of `meta/identity/update`. */
export function updateAgentParams(request: UpdateAgent): Record<string, unknown> {
  const params: Record<string, unknown> = {
    request_id: requestId(request.requestId),
    name: request.name,
    expected_spec_digest: request.expectedSpecDigest,
    set: agentSetParams(request.set ?? {}),
  };
  if (request.peersAdd !== undefined && request.peersAdd.length > 0) {
    params.peers_add = [...request.peersAdd];
  }
  if (request.peersRemove !== undefined && request.peersRemove.length > 0) {
    params.peers_remove = [...request.peersRemove];
  }
  return envelope(params, request);
}

/** @internal The params of an archive, an unarchive, a removal or an adoption. */
export function agentRefParams(request: AgentRef): Record<string, unknown> {
  return envelope(
    {
      request_id: requestId(request.requestId),
      name: request.name,
      expected_spec_digest: request.expectedSpecDigest,
    },
    request,
  );
}

/**
 * @internal The params of `meta/identity/settle_preparation`: the agent and
 * the caller's id of the operation, and nothing else (the gateway accepts no
 * other member).
 */
export function settlePreparationParams(
  name: string,
  options: { requestId: string },
): Record<string, unknown> {
  return { name, request_id: requestId(options.requestId) };
}

/** @internal The params that name one operation. */
export function operationRefParams(operation: OperationRef): Record<string, unknown> {
  const named = operation as { requestId?: unknown; operationId?: unknown };
  if ((named.requestId === undefined) === (named.operationId === undefined)) {
    throw new TypeError("name exactly one of requestId and operationId");
  }
  return named.requestId !== undefined
    ? { request_id: named.requestId }
    : { operation_id: named.operationId };
}

/** @internal The params of `meta/identity/plan`. */
export function planParams(
  change: IdentityChange,
  request: CreateAgents | UpdateAgent | AgentRef,
): Record<string, unknown> {
  if (!(IDENTITY_CHANGES as readonly string[]).includes(change)) {
    throw new TypeError(`change is one of ${IDENTITY_CHANGES.join(", ")}`);
  }
  const params =
    change === "create"
      ? createAgentsParams(request as CreateAgents)
      : change === "update"
        ? updateAgentParams(request as UpdateAgent)
        : agentRefParams(request as AgentRef);
  params.change = change;
  return params;
}

// -- Answers ----------------------------------------------------------------

function object(raw: unknown, what: string): Record<string, unknown> {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    throw new ContractMismatchError(`${what} must be an object`);
  }
  return raw as Record<string, unknown>;
}

function text(data: Record<string, unknown>, key: string, what: string): string {
  const value = data[key];
  if (typeof value !== "string") throw new ContractMismatchError(`${what} has no ${key}`);
  return value;
}

function integer(data: Record<string, unknown>, key: string, what: string): number {
  const value = data[key];
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new ContractMismatchError(`${what} has no ${key}`);
  }
  return value;
}

function optionalText(data: Record<string, unknown>, key: string): string | null {
  const value = data[key];
  return typeof value === "string" ? value : null;
}

function optionalInteger(data: Record<string, unknown>, key: string): number | null {
  const value = data[key];
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function strings(raw: unknown): string[] {
  return Array.isArray(raw) ? raw.filter((item): item is string => typeof item === "string") : [];
}

/** One schedule, as an answer names it: its id, and its name when it has one. */
export interface ScheduleRef {
  readonly scheduleId: string;
  readonly name: string | null;
}

/**
 * An agent's schedules as a change of the agent leaves them or, in a plan,
 * would leave them.
 *
 * The schedules that target an agent follow three changes, so that no
 * schedule keeps firing at an agent that takes no delivery: an archive
 * pauses its Active schedules, an unarchive resumes exactly the schedules
 * that were paused that way (one somebody paused by name stays paused), and
 * a removal ends every one. `effect` says which (advisory; today `paused`,
 * `resumed`, `ended`), `count` how many and `schedules` which, as they stand
 * after the change: after an archive the schedules that are paused for the
 * agent, after an unarchive the agent's schedules that are active (one
 * somebody resumed by name while the agent was archived included), after a
 * removal the ended ones. A schedule somebody paused by name is on neither
 * of the first two lists. `incomplete` is `true` when a schedule could not
 * be read or changed: the same request asked again follows the rest.
 *
 * `effect` and `count` are told to every caller of the change. The list is
 * the host's: the stdio gateway, which this SDK calls, gives it, and the
 * Console gives it to a caller that administers the runtime
 * (`runtime.admin`). An agent that asks for the change through its tools,
 * and any other Console caller, is answered without the list, since a
 * schedule that targets an agent may be anybody's. An answer without the
 * list reads here as an empty `schedules`, and `count` still says how many:
 * do not take the list's length for the count.
 */
export interface SchedulesFollowed {
  readonly effect: string;
  readonly count: number;
  readonly schedules: readonly ScheduleRef[];
  readonly incomplete: boolean;
}

function parseSchedulesFollowed(data: Record<string, unknown>): SchedulesFollowed | null {
  if (data.schedules === undefined || data.schedules === null) return null;
  const what = "an agent's schedules";
  const followed = object(data.schedules, what);
  const schedules = Array.isArray(followed.schedules) ? followed.schedules : [];
  return {
    effect: text(followed, "effect", what),
    count: integer(followed, "count", what),
    schedules: schedules.map((entry) => {
      const schedule = object(entry, "a schedule");
      return {
        scheduleId: text(schedule, "schedule_id", "a schedule"),
        name: optionalText(schedule, "name"),
      };
    }),
    incomplete: followed.incomplete === true,
  };
}

/**
 * What became of an update's instructions change.
 *
 * The new text is in the agent's record at once, whatever the outcome, and
 * earlier instructions are never rewritten. When it reaches the agent is
 * what the outcome says.
 *
 * `kind` is one of {@link INSTRUCTION_OUTCOME_KINDS}: `applies_at_next_run`
 * (the answer on every model that takes a system instruction; a run that
 * starts within moments of the change may still use the earlier
 * instructions); `applies_after_compaction` (answered by an earlier
 * gateway only, for an agent whose model takes new instructions only at
 * the head of what it reads: there the change waits for a compaction at the
 * start of a run, which a short conversation may never reach, and a reset
 * of the agent brings it into effect and gives the agent's conversation up;
 * the gateway now answers `applies_at_next_run` for such an agent);
 * `applies_at_next_session` (the change does not reach the
 * agent as it runs now and applies when it next starts afresh, for `reason`,
 * one of {@link INSTRUCTION_NEXT_SESSION_REASONS}); `unchanged`.
 *
 * The instruction status read (`instructionStatus` of the runtime) is the
 * authority for whether a change is in effect: the agent's slot reads
 * `pending` until it is, then `effective`.
 */
export interface InstructionOutcome {
  readonly kind: InstructionOutcomeKind | (string & {});
  readonly reason: InstructionNextSessionReason | (string & {}) | null;
}

/**
 * One agent of a committed change.
 *
 * `state` says what the change did to it (advisory; today `committed`,
 * `pending_preparation`, `archiving`, `archived`, `restored`, `retiring`,
 * `removed`). `specDigest` is its spec digest after the change, what its
 * next change names as `expectedSpecDigest`; `null` for a removed agent.
 * `seat` is on a create's outcome only, one of {@link AGENT_SEATS}: `owed`
 * means the agent is committed and durable and its first message did not
 * start; it is seated without a restart at its next delivery.
 * `instructions` is on an update's outcome only. `schedules` says how the
 * agent's schedules stand after the change ({@link SchedulesFollowed}):
 * when the host connects schedules, each archive, unarchive or removal
 * that still applies reports its own attempt. A removal retry counts
 * schedules ended on that pass.
 *
 * `seat` and `sessionId` say how the agent stands when the outcome is
 * answered: a replay of the request, and a later `operation` read, answer
 * today's session, and no `seat` once the agent is neither seated nor owed
 * its seat (it was archived or removed since). An `operation` read does
 * not run or report a schedule attempt. Compare retries by `operationId`
 * and each agent's `state` and `specDigest`.
 */
export interface AgentOutcome {
  readonly name: string;
  readonly state: string;
  readonly specDigest: string | null;
  readonly specRevision: number | null;
  readonly sessionId: string | null;
  readonly seat: AgentSeat | (string & {}) | null;
  readonly instructions: InstructionOutcome | null;
  readonly schedules: SchedulesFollowed | null;
}

function parseAgentOutcome(raw: unknown): AgentOutcome {
  const what = "an agent outcome";
  const data = object(raw, what);
  let instructions: InstructionOutcome | null = null;
  if (data.instructions !== undefined && data.instructions !== null) {
    const outcome = object(data.instructions, "an instruction outcome");
    instructions = {
      kind: text(outcome, "kind", "an instruction outcome"),
      reason: optionalText(outcome, "reason"),
    };
  }
  return {
    name: text(data, "name", what),
    state: text(data, "state", what),
    specDigest: optionalText(data, "spec_digest"),
    specRevision: optionalInteger(data, "spec_revision"),
    sessionId: optionalText(data, "session_id"),
    seat: optionalText(data, "seat"),
    instructions,
    schedules: parseSchedulesFollowed(data),
  };
}

function agentOutcomes(data: Record<string, unknown>): AgentOutcome[] {
  if (!Array.isArray(data.agents)) {
    throw new ContractMismatchError("a committed outcome has no agents");
  }
  return data.agents.map(parseAgentOutcome);
}

/** The change committed. `agents` are the agents it changed, in the order the request names them. */
export interface IdentityDone {
  readonly outcome: "done";
  readonly operationId: string;
  readonly agents: readonly AgentOutcome[];
}

/**
 * A decision is held for the change: a person must decide it. Nothing else
 * is written. The same `requestId` and request return this state again, so
 * do not repeat the change under a new id. Read what became of it with
 * `identities.operation({ operationId })`; `deadlineMs` is when the decision
 * expires (UNIX ms).
 */
export interface IdentityPendingDecision {
  readonly outcome: "pending_decision";
  readonly operationId: string;
  readonly decisionId: string;
  readonly deadlineMs: number;
}

/**
 * The change committed, and at least one of its agents is not usable yet:
 * the host prepares what the agent needs first.
 *
 * A create answers it for an agent of a profile whose preparation the
 * launch's policy names `required`. Such an agent reads `readiness`
 * `preparation_pending`, takes no delivery (a retryable refusal), runs
 * nothing and wakes nothing. Prepare what it needs, then call
 * `identities.settlePreparation(name, { requestId })`: the agent is seated
 * dormant and its first message, if it has one, runs once. A host that
 * cannot prepare an agent leaves it pending, or removes it.
 */
export interface IdentityPendingPreparation {
  readonly outcome: "pending_preparation";
  readonly operationId: string;
  readonly agents: readonly AgentOutcome[];
}

/**
 * The change was refused: nothing of it was written. A change call rejects
 * with this as `IdentityRefusedError`; only `operation` resolves it as a
 * value.
 */
export interface IdentityRefused {
  readonly outcome: "refused";
  readonly refusal: IdentityRefusal;
}

/**
 * No change committed under the operation and no decision is held for it: it
 * was never asked, or it was refused. Asking it commits it at most once.
 * `operationId` is the operation the read named.
 */
export interface IdentityOperationUnknown {
  readonly outcome: "unknown";
  readonly operationId: string;
}

/** The typed outcome of a change. */
export type IdentityOutcome =
  | IdentityDone
  | IdentityPendingDecision
  | IdentityPendingPreparation
  | IdentityRefused;
/** What a change call resolves: every outcome but a refusal, which it rejects with. */
export type IdentityChangeResult =
  | IdentityDone
  | IdentityPendingDecision
  | IdentityPendingPreparation;
/** What `operation` resolves. */
export type IdentityOperation = IdentityOutcome | IdentityOperationUnknown;

/**
 * The typed outcome of a change, from the gateway's answer. Throws
 * `ContractMismatchError` for an answer that is no outcome this SDK reads: an
 * outcome token outside {@link IDENTITY_OUTCOMES}, or an outcome without its
 * members.
 */
export function parseIdentityOutcome(raw: unknown): IdentityOutcome {
  const data = object(raw, "an identity outcome");
  const token = data.outcome;
  if (token === "done") {
    return {
      outcome: "done",
      operationId: text(data, "operation_id", "a done outcome"),
      agents: agentOutcomes(data),
    };
  }
  if (token === "pending_decision") {
    const what = "a pending_decision outcome";
    return {
      outcome: "pending_decision",
      operationId: text(data, "operation_id", what),
      decisionId: text(data, "decision_id", what),
      deadlineMs: integer(data, "deadline_ms", what),
    };
  }
  if (token === "pending_preparation") {
    return {
      outcome: "pending_preparation",
      operationId: text(data, "operation_id", "a pending_preparation outcome"),
      agents: agentOutcomes(data),
    };
  }
  if (token === "refused") {
    const refusal = parseIdentityRefusal(data);
    if (refusal === null) throw new ContractMismatchError("a refused outcome has no kind");
    return { outcome: "refused", refusal };
  }
  throw new ContractMismatchError(
    `identity outcome ${JSON.stringify(token)} is none this SDK reads ` +
      `(${IDENTITY_OUTCOMES.join(", ")})`,
  );
}

/** @internal What `meta/identity/operation` answers. */
export function parseIdentityOperation(raw: unknown): IdentityOperation {
  if (
    typeof raw === "object" &&
    raw !== null &&
    (raw as Record<string, unknown>).outcome === "unknown"
  ) {
    return {
      outcome: "unknown",
      operationId: text(raw as Record<string, unknown>, "operation_id", "an unknown operation"),
    };
  }
  return parseIdentityOutcome(raw);
}

/**
 * How, when and at whose request an agent came to exist. Recorded and shown;
 * nothing reads it for a decision.
 *
 * `entered` is advisory (today `created`, `adopted`, `imported`).
 * `requesterKind` is the kind of requester that asked (`agent`, `host`,
 * `human`) and `requester` who: an agent's name, a host surface, or a
 * person's principal key. `consent` is the consent the change committed
 * under, as the gateway sent it; `consentForm` is its form (advisory; today
 * `allowed`, `notified`, `decided`, `imported`).
 */
export interface AgentProvenance {
  readonly entered: string;
  readonly requesterKind: string;
  readonly requester: string;
  readonly atMs: number;
  readonly consent: Readonly<Record<string, unknown>>;
  readonly consentForm: string | null;
}

function parseAgentProvenance(raw: unknown): AgentProvenance {
  const what = "an agent's provenance";
  const data = object(raw, what);
  const consent =
    typeof data.consent === "object" && data.consent !== null && !Array.isArray(data.consent)
      ? { ...(data.consent as Record<string, unknown>) }
      : {};
  return {
    entered: text(data, "entered", what),
    requesterKind: text(data, "requester_kind", what),
    requester: text(data, "requester", what),
    atMs: integer(data, "at_ms", what),
    consent,
    consentForm: typeof consent.form === "string" ? consent.form : null,
  };
}

/**
 * One agent as a list names it. Every agent of the mob is listed the same
 * way, whoever asked for it and by whatever route it came to exist.
 *
 * `specDigest` is what a change names as `expectedSpecDigest`. `readiness`
 * says where its member stands (advisory; today `dormant`, `live`, `broken`,
 * `preparation_pending`, `retiring`, `unseated`). `openOperations` are the
 * ids of the operations open for it: its create while it waits for its
 * host's preparation (until the settle), and each change of it that is held
 * for a person's decision or approved and not yet carried out; empty when
 * nothing is open. Read one with `identities.operation({ operationId })`.
 * `addressability` and `runtimeModeOverride` read back what a create or an
 * update set, each only when it is not the default: `addressability` is
 * `internal_only` or `null` (the agent is addressable), and
 * `runtimeModeOverride` is `null` for an agent that runs as its profile
 * says. `rosterListingSuperseded` is `true` when the host's roster lists
 * this name while the agent is served from its record (an adopted agent
 * whose roster still lists it, for one): the roster's entry for the name is
 * not applied, and a change of the agent is a change of its record. The
 * gateway writes it only when it is so; an answer this SDK parsed always
 * carries it, `false` when the gateway left it out.
 */
export interface AgentSummary {
  readonly name: string;
  readonly profile: string;
  readonly specDigest: string;
  readonly archived: boolean;
  readonly readiness: string;
  readonly displayName: string | null;
  readonly specRevision: number | null;
  readonly provenance: AgentProvenance | null;
  readonly openOperations: readonly string[];
  readonly addressability: AgentAddressability | (string & {}) | null;
  readonly runtimeModeOverride: AgentRuntimeMode | (string & {}) | null;
  readonly rosterListingSuperseded?: boolean;
  /** The display-only Console group, independent of the legacy label. */
  readonly presentationGroup?: string;
}

function parseAgentSummaryOf(data: Record<string, unknown>, what: string): AgentSummary {
  if (typeof data.archived !== "boolean") {
    throw new ContractMismatchError(`${what} has no archived`);
  }
  return {
    name: text(data, "name", what),
    profile: text(data, "profile", what),
    specDigest: text(data, "spec_digest", what),
    archived: data.archived,
    readiness: text(data, "readiness", what),
    ...readPresentationGroup(data.presentation_group, what),
    displayName: optionalText(data, "display_name"),
    specRevision: optionalInteger(data, "spec_revision"),
    provenance:
      data.provenance !== undefined && data.provenance !== null
        ? parseAgentProvenance(data.provenance)
        : null,
    openOperations: strings(data.open_operations),
    addressability: optionalText(data, "addressability"),
    runtimeModeOverride: optionalText(data, "runtime_mode_override"),
    rosterListingSuperseded: data.roster_listing_superseded === true,
  };
}

/** @internal */
export function parseAgentSummary(raw: unknown): AgentSummary {
  return parseAgentSummaryOf(object(raw, "an agent"), "an agent");
}

/**
 * One agent in full: what a list says of it, and the rest of what a create
 * or an update may set, under the names they set it by.
 */
export interface AgentRecord extends AgentSummary {
  /** The configured model ID, when reported by the gateway. */
  readonly model?: string;
  /** The explicit model ID, absent when the agent inherits its model. */
  readonly modelOverride?: string;
  readonly instructions: readonly string[];
  readonly context: unknown;
  readonly labels: Readonly<Record<string, string>>;
  readonly peers: readonly string[];
  /** The trimmed legacy `group` label, absent when the label is missing or blank. */
  readonly displayGroup?: string;
}

/** @internal */
export function parseAgentRecord(raw: unknown): AgentRecord {
  const what = "an agent record";
  const data = object(raw, what);
  const labels: Record<string, string> = {};
  if (typeof data.labels === "object" && data.labels !== null && !Array.isArray(data.labels)) {
    for (const [key, value] of Object.entries(data.labels as Record<string, unknown>)) {
      if (typeof value === "string") labels[key] = value;
    }
  }
  const displayGroup = (labels[DISPLAY_GROUP_LABEL] ?? "").replace(OUTER_SPACE, "");
  const model = optionalText(data, "model");
  const modelOverride = optionalText(data, "model_override");
  return {
    ...parseAgentSummaryOf(data, what),
    instructions: strings(data.instructions),
    context: data.context ?? null,
    labels,
    peers: strings(data.peers),
    ...(model === null ? {} : { model }),
    ...(modelOverride === null ? {} : { modelOverride }),
    ...(displayGroup.length > 0 ? { displayGroup } : {}),
  };
}

/**
 * A page of the mob's agents, in one stable order. `next` is the name to
 * read the next page after (`list({ after: page.next })`), which continues
 * that order; `null` on the last page. Do not rely on the order being
 * alphabetical.
 */
export interface AgentPage {
  readonly agents: readonly AgentSummary[];
  readonly next: string | null;
}

/** @internal */
export function parseAgentPage(raw: unknown): AgentPage {
  const data = object(raw, "an agent page");
  if (!Array.isArray(data.agents)) {
    throw new ContractMismatchError("an agent page has no agents");
  }
  return { agents: data.agents.map(parseAgentSummary), next: optionalText(data, "next") };
}

/**
 * One profile of the directory, with what the host's rules give a create of
 * an agent of it. `verdict` is advisory (today `allowed`; `needs_decision`,
 * with the `lines` the decision shows; `not_allowed`).
 *
 * `cause` on a `not_allowed` entry explains the refusal for an unlisted
 * name without authority labels. Advisory; today `no_rule` (no rule covers
 * that create, so the default denies it), `rule_denies` (a rule denies it),
 * `approval_unavailable` (the rules ask for a person for the create, by a
 * rule that covers it or by the default where none does, and nobody can be
 * named for this caller) and `no_policy` (the launch gives no identity
 * policy, or a disabled one). It is absent on every other entry, and from
 * a gateway that does not send it. A gateway gives a profile's entry no
 * `reason`.
 */
export interface DirectoryProfile {
  readonly profile: string;
  /** The model ID inherited when a create omits the model. */
  readonly model?: string;
  /** Explicit choices, not permission to create an agent. */
  readonly modelChoices?: readonly string[];
  readonly verdict: string;
  readonly lines: readonly string[];
  readonly reason: string | null;
  readonly cause?: string;
}

/**
 * One agent of the directory, with what the host's rules give listing it as
 * a peer: `verdict` and `lines` as on a {@link DirectoryProfile}, and the
 * rule's `reason` on an entry that is `not_allowed` when the rule gives
 * one. `rosterListingSuperseded` is as on an {@link AgentSummary}.
 */
export interface DirectoryPeer {
  readonly name: string;
  readonly profile: string;
  readonly displayName: string | null;
  readonly verdict: string;
  readonly lines: readonly string[];
  readonly reason: string | null;
  readonly rosterListingSuperseded?: boolean;
}

/**
 * Who the caller of a directory read is for the host's rules: what a rule's
 * `requester` selects the caller by. `kind` is advisory (today `agent`,
 * `host`, `human`). `surface` is the host's surface (`rpc` for a host on the
 * stdio gateway, which is what this SDK is; `console` for the Console);
 * `null` for an agent and for a person. It names neither the agent nor the
 * person.
 */
export interface DirectoryRequester {
  readonly kind: string;
  readonly surface: string | null;
}

/**
 * A page of what the caller may name in a create or an update: the mob's
 * profiles, and the agents it may list as peers. `next` is the name to read
 * the next page after; `null` on the last page.
 *
 * `requester` is who the caller is for the host's rules
 * ({@link DirectoryRequester}); it is absent from a gateway that does not
 * send it. For `no_rule`, the default denies a create by this caller with
 * an unlisted name and no authority labels. A rule may still match this
 * caller for a particular name.
 */
export interface AgentDirectoryPage {
  readonly profiles: readonly DirectoryProfile[];
  readonly peers: readonly DirectoryPeer[];
  readonly next: string | null;
  readonly requester?: DirectoryRequester;
}

function parseDirectoryRequester(raw: unknown): DirectoryRequester | null {
  if (raw === undefined || raw === null) return null;
  const what = "a directory requester";
  const data = object(raw, what);
  return { kind: text(data, "kind", what), surface: optionalText(data, "surface") };
}

/** @internal */
export function parseAgentDirectoryPage(raw: unknown): AgentDirectoryPage {
  const data = object(raw, "a directory page");
  const profiles = Array.isArray(data.profiles) ? data.profiles : [];
  const peers = Array.isArray(data.peers) ? data.peers : [];
  const requester = parseDirectoryRequester(data.requester);
  return {
    ...(requester === null ? {} : { requester }),
    profiles: profiles.map((entry) => {
      const what = "a directory profile";
      const profile = object(entry, what);
      const model = optionalText(profile, "model");
      const cause = optionalText(profile, "cause");
      return {
        profile: text(profile, "profile", what),
        verdict: text(profile, "verdict", what),
        lines: strings(profile.lines),
        reason: optionalText(profile, "reason"),
        ...(model === null ? {} : { model }),
        ...(Array.isArray(profile.model_choices)
          ? { modelChoices: strings(profile.model_choices) }
          : {}),
        ...(cause === null ? {} : { cause }),
      };
    }),
    peers: peers.map((entry) => {
      const what = "a directory peer";
      const peer = object(entry, what);
      return {
        name: text(peer, "name", what),
        profile: text(peer, "profile", what),
        displayName: optionalText(peer, "display_name"),
        verdict: text(peer, "verdict", what),
        lines: strings(peer.lines),
        reason: optionalText(peer, "reason"),
        rosterListingSuperseded: peer.roster_listing_superseded === true,
      };
    }),
    next: optionalText(data, "next"),
  };
}

/**
 * The plan of a change: the outcome and the rendering it would get. Nothing
 * is held and nothing is written.
 *
 * `outcome` is what the host's rules give it (advisory; today `allow` and
 * `require_approval`); a change they deny is refused, not planned. `change`
 * is the change class whose rule decided (advisory). `toolsOutcome` is on
 * the plan of a change of a class that also changes or carries an agent's
 * tools: what the host's rules for a change of tools gave by themselves
 * (advisory, the vocabulary of `outcome`); `outcome` is then the stricter
 * of the two. It is absent on a plan with no tools in it and on the plan of
 * an update of tools alone, whose `change` is `tools` and whose `outcome`
 * is that answer. `approverId` is who decides, when the outcome names one.
 * `subjectDigest` is the digest of
 * `rendering`, the text a decider would be shown, whole: it is what a
 * decision would bind. `schedules` is on the plan of an archive, an
 * unarchive and a removal: the schedules the change would take with it
 * ({@link SchedulesFollowed}), as they are when the plan is made; it is no
 * part of the rendering. `rosterListingSuperseded` is `true` when the
 * host's roster lists the agent the change names while the agent is served
 * from its record, so the change is of the record alone; the gateway writes
 * it only when it is so, and a parsed plan always carries it.
 */
export interface IdentityChangePlan {
  readonly outcome: string;
  readonly change: string;
  readonly approverId: string | null;
  readonly timeoutMs: number;
  readonly requestDigest: string;
  readonly subjectDigest: string;
  readonly rendering: string;
  readonly schedules: SchedulesFollowed | null;
  readonly rosterListingSuperseded?: boolean;
  readonly toolsOutcome?: string;
}

/** @internal */
export function parseIdentityChangePlan(raw: unknown): IdentityChangePlan {
  const what = "a change plan";
  const data = object(raw, what);
  const toolsOutcome = optionalText(data, "tools_outcome");
  return {
    outcome: text(data, "outcome", what),
    change: text(data, "change", what),
    approverId: optionalText(data, "approver_id"),
    timeoutMs: integer(data, "timeout_ms", what),
    requestDigest: text(data, "request_digest", what),
    subjectDigest: text(data, "subject_digest", what),
    rendering: text(data, "rendering", what),
    schedules: parseSchedulesFollowed(data),
    rosterListingSuperseded: data.roster_listing_superseded === true,
    ...(toolsOutcome === null ? {} : { toolsOutcome }),
  };
}

/** A withdrawn change: its decision ended, and nothing was written. */
export interface IdentityWithdrawn {
  readonly operationId: string;
  readonly decisionId: string;
}

/** @internal */
export function parseIdentityWithdrawn(raw: unknown): IdentityWithdrawn {
  const what = "a withdrawal";
  const data = object(raw, what);
  return {
    operationId: text(data, "operation_id", what),
    decisionId: text(data, "decision_id", what),
  };
}

/** Whether the mob's changes of agents are held now. */
export interface IdentityChangesHold {
  readonly held: boolean;
}

/** @internal */
export function parseIdentityChangesHold(raw: unknown): IdentityChangesHold {
  const data = object(raw, "a changes hold");
  if (typeof data.held !== "boolean") {
    throw new ContractMismatchError("a changes hold has no held");
  }
  return { held: data.held };
}

// -- An agent's tools (`meta/identity/tools`) --------------------------------

/**
 * Which tools a `tools` read reads: the agent's (`name`), a profile's alone
 * (`profile`: what a new agent of it would get), or the agent's as it would
 * stand on a profile (both). At least one is named.
 */
export type AgentToolsOptions =
  | { name: string; profile?: string }
  | { profile: string; name?: undefined };

/** @internal The params of `meta/identity/tools`. */
export function toolsReadParams(options: AgentToolsOptions): Record<string, unknown> {
  const named = (options ?? {}) as { name?: unknown; profile?: unknown };
  if (named.name === undefined && named.profile === undefined) {
    throw new TypeError("name the agent, a profile, or both");
  }
  const params: Record<string, unknown> = {};
  if (named.name !== undefined) params.name = named.name;
  if (named.profile !== undefined) params.profile = named.profile;
  return params;
}

/** On, off, or not known: a preset, a resolved state, an active state. */
export type AgentToolState = "on" | "off" | "not_known";

/**
 * Whether one tool may be added to an agent, or handed back by it, by the
 * caller that read the page.
 *
 * `reason` says why not, one of {@link AGENT_TOOL_REASONS}. It is `null`
 * where `allowed` is `true`, and it may be `null` where `allowed` is `false`
 * too: a tool the agent's record already holds, or whose family the record
 * enables, is not added again and reads `allowed` `false` with no reason. A
 * hand-back speaks for the caller's right at the read: it is allowed on
 * every entry, also one the record holds nothing for, and the reasons a
 * tool is not added (`tool_given_by_profile`, `tool_family_has_no_table`,
 * `tool_grant_required`, `tool_not_offered_by_host`) never sit on it.
 * For current availability, check the entry's `active` and `usable` on a
 * page that names a live session.
 *
 * Where the caller may not change the agent's tools at all, both choices of
 * every entry read that one reason, in place of any other. `access_denied`
 * is the reason of every such case that has no token of its own: the
 * caller's surface refuses it, the host's identity policy does not give it
 * this change, or the agent is one its host configures. Which of them it
 * is, and so what a person can do about it, is said by the page
 * (`changeRefusal.kind` of the {@link AgentToolsPage}), not by the entry.
 * The cases that have a token read it: `no_access_configuration` (the host
 * lists no administrator), `tool_choices_not_taken_by_this_build` and
 * `tool_overrides_of_a_placed_agent`.
 *
 * A person adds a tool with the right to assign that tool (the action
 * `agent.tools.assign:<tool name>` of the host's access rules) and
 * `agent.tool_grants.manage` on the agent; handing a tool back takes
 * `agent.tool_grants.manage` alone.
 *
 * The vocabulary is closed, and a gateway newer than this SDK may still
 * send a token this SDK does not list: it is kept as its token, and
 * {@link isAgentToolReason} is false for it. Treat such an entry as not
 * allowed for a reason you do not know.
 */
export interface AgentToolChoice {
  readonly allowed: boolean;
  readonly reason: AgentToolReason | (string & {}) | null;
}

/**
 * One tool of a family, as the tools read lists it for an agent.
 *
 * `name` is the tool's name, what a stored choice names. `title` is what
 * to show for it (today the tool's name) and `description` says what it
 * does where the gateway gives one.
 * `profile` says whether the agent's profile gives the tool. `stored` is
 * `add` where the agent's record adds the tool beyond its profile and
 * `null` where it stores nothing for it: no record takes a tool away. A
 * tool the profile gives is never stored: an addition that only restates
 * the profile is left out of the record, and the tool reads
 * `tool_given_by_profile`. `add` and `handBack` say whether the caller may
 * add the tool to the agent and hand it back ({@link AgentToolChoice}).
 * On a live read, `active` reports whether the model can reach this tool
 * and `usable` reports callability. Both are `null` without a live observation.
 */
export interface AgentToolEntry {
  readonly name: string;
  readonly title: string;
  readonly description: string | null;
  readonly profile: AgentToolState | (string & {});
  readonly stored: "add" | (string & {}) | null;
  readonly active: AgentToolActive | null;
  readonly usable: AgentToolUsable | null;
  readonly add: AgentToolChoice;
  readonly handBack: AgentToolChoice;
}

/**
 * What the agent's next build mounts of one family, and `lock`, what holds
 * whatever the switch says (`null` when nothing does).
 */
export interface AgentToolResolved {
  readonly state: AgentToolState | (string & {});
  readonly lock: string | null;
}

/**
 * What the member has mounted of a tool or family now, read from `source`
 * (`live`, its session; `recorded`, its last recorded build, published at
 * `asOfMs`; `none`).
 */
export interface AgentToolActive {
  readonly state: AgentToolState | (string & {});
  readonly source: "live" | "recorded" | "none" | (string & {});
  readonly asOfMs: number | null;
}

/** Whether a tool or family can be called now, and why not where a reason is known. */
export interface AgentToolUsable {
  readonly state: "yes" | "no" | "not_known" | (string & {});
  readonly reason: string | null;
}

/**
 * Which switches a change by the caller may store for one family as a
 * whole, and why not where one is `false`.
 *
 * `enable` is answered for the caller that read the page. A person the
 * access rules of a Console give the agent's tools adds single tools alone,
 * and reads `enable` `false` with the reason `access_denied` on every unit
 * whose enable the family offers; a unit whose enable was refused already
 * keeps its own reason. Every other caller reads what the family offers,
 * and whether that caller may change the agent's tools at all is the page's
 * `canChange`. `disable` is `false` for every caller: no record takes a
 * family away.
 */
export interface AgentToolSwitchable {
  readonly enable: boolean;
  readonly disable: boolean;
  readonly reason: string | null;
}

/**
 * One unit of an agent's tools: a tool family (`kind` `family`, `id` its
 * name).
 *
 * `preset` is the profile's switch for the family. Four states are kept
 * apart, four facts with four sources: `override` (what the agent's record
 * stores for the family: `inherit`, `enable`, `disable`; `null` on a read of
 * a profile alone), `resolved` (what the next build mounts), `active` (what
 * the member has mounted now) and `usable` (whether it can be called now),
 * the last two `null` on a read of a profile alone. A family is on for an
 * agent only where `active.state` is `on` from a `live` source and
 * `usable.state` is `yes`. `grants` are the grants the family comes with
 * when it is mounted and `tools` the family's tools the member has mounted;
 * each is empty when there is none.
 *
 * A `resolved` `on` says that the agent's next build mounts the family, not
 * that it mounts all of it. Where the agent's record adds single tools of a
 * family its profile has off, that build mounts the family for those tools
 * alone: the unit reads `preset` `off`, `override` `inherit` and `resolved`
 * `on`, and its entries say which tools (`stored` `add`). To tell the whole
 * family from single tools of it, read the entries, or `override`.
 *
 * `entries` lists every tool of the family once ({@link AgentToolEntry}):
 * what the agent's profile gives, what its record adds, and whether the
 * caller may add the tool or hand it back. The state words and the locks
 * are advisory: a word this SDK does not know is kept as the gateway sent
 * it.
 */
export interface AgentToolUnit {
  readonly kind: "family" | (string & {});
  readonly id: string;
  readonly preset: AgentToolState | (string & {});
  readonly override: "inherit" | "enable" | "disable" | (string & {}) | null;
  readonly resolved: AgentToolResolved;
  readonly active: AgentToolActive | null;
  readonly usable: AgentToolUsable | null;
  readonly switchable: AgentToolSwitchable;
  readonly grants: readonly string[];
  readonly tools: readonly string[];
  readonly entries: readonly AgentToolEntry[];
}

/**
 * Why a change of the agent's tools by the caller would be refused,
 * whatever it stores: the `kind` of the refusal such a change would get,
 * the `feature` an `unsupported` one names, and the `change` class a
 * `change_denied` one names.
 *
 * `kind` is where a page says why its entries read `access_denied`. It is
 * one of the gateway's refusal kinds, kept as sent. A refusal by the
 * caller's surface reads `access_denied` (the caller holds no right to this
 * change, or the host's rules are not enforced for it: an administrator can
 * make the change), `approval_unavailable` (the host's rules would hold the
 * change for a decision, and this caller can ask for none: a person a
 * Console judges by right) or another kind of the
 * surface's. `change_denied` says that the host's identity policy does not
 * give the change, to any caller it judges, and `owner_read_only` that the
 * agent is one its host configures: it is changed there. Of these only
 * `access_denied` is ever an entry's reason.
 */
export interface AgentToolsChangeRefusal {
  readonly kind: string;
  readonly feature: string | null;
  readonly change: string | null;
}

/**
 * The tools of one agent, or of a profile alone: what the tools read
 * answers.
 *
 * `profile` is the profile the units were read on. `specDigest` and
 * `specRevision` are the agent's record's, the ones `get` answers and an
 * update names as `expectedSpecDigest`; `null` on a read of a profile
 * alone. `canChange` says whether a change of the agent's tools by the
 * caller would be judged on its content; where it is `false`,
 * `changeRefusal` says how such a change would be refused.
 * `accessConfigured` is `false` where nobody can add a tool until the host
 * lists an administrator. `removal` says whether a tool can be taken away
 * from what the agent's profile gives: `not_supported`, the one value there
 * is. `units` lists every tool family once ({@link AgentToolUnit}), each
 * with its tools as `entries`.
 *
 * This SDK reads an agent's tools and sends no choice of them: an update
 * never names the agent's stored tools, so it leaves them as they are.
 */
export interface AgentToolsPage {
  readonly profile: string;
  /** The live session that answered this read. Its tools may differ from the saved revision. */
  readonly sessionId: string | null;
  readonly specDigest: string | null;
  readonly specRevision: number | null;
  readonly canChange: boolean;
  readonly changeRefusal: AgentToolsChangeRefusal | null;
  readonly accessConfigured: boolean;
  readonly removal: "not_supported" | (string & {});
  readonly units: readonly AgentToolUnit[];
}

function flag(data: Record<string, unknown>, key: string, what: string): boolean {
  const value = data[key];
  if (typeof value !== "boolean") throw new ContractMismatchError(`${what} has no ${key}`);
  return value;
}

function parseAgentToolChoice(raw: unknown, what: string): AgentToolChoice {
  const data = object(raw, what);
  return { allowed: flag(data, "allowed", what), reason: optionalText(data, "reason") };
}

function parseToolAvailability(data: Record<string, unknown>, what: string) {
  let active: AgentToolActive | null = null;
  if (data.active !== undefined && data.active !== null) {
    const label = `${what}'s active`;
    const mounted = object(data.active, label);
    active = {
      state: text(mounted, "state", label),
      source: text(mounted, "source", label),
      asOfMs: optionalInteger(mounted, "as_of_ms"),
    };
  }
  let usable: AgentToolUsable | null = null;
  if (data.usable !== undefined && data.usable !== null) {
    const label = `${what}'s usable`;
    const callable = object(data.usable, label);
    usable = {
      state: text(callable, "state", label),
      reason: optionalText(callable, "reason"),
    };
  }
  return { active, usable };
}

function parseAgentToolEntry(raw: unknown): AgentToolEntry {
  const what = "a tool entry";
  const data = object(raw, what);
  return {
    name: text(data, "name", what),
    title: text(data, "title", what),
    description: optionalText(data, "description"),
    profile: text(data, "profile", what),
    stored: optionalText(data, "stored"),
    ...parseToolAvailability(data, what),
    add: parseAgentToolChoice(data.add, "a tool entry's add"),
    handBack: parseAgentToolChoice(data.hand_back, "a tool entry's hand_back"),
  };
}

function parseAgentToolUnit(raw: unknown): AgentToolUnit {
  const what = "a tool unit";
  const data = object(raw, what);
  if (!Array.isArray(data.entries)) {
    throw new ContractMismatchError("a tool unit has no entries");
  }
  const resolved = object(data.resolved, "a tool unit's resolved");
  const switchable = object(data.switchable, "a tool unit's switchable");
  return {
    kind: text(data, "kind", what),
    id: text(data, "id", what),
    preset: text(data, "preset", what),
    override: optionalText(data, "override"),
    resolved: {
      state: text(resolved, "state", "a tool unit's resolved"),
      lock: optionalText(resolved, "lock"),
    },
    ...parseToolAvailability(data, what),
    switchable: {
      enable: flag(switchable, "enable", "a tool unit's switchable"),
      disable: flag(switchable, "disable", "a tool unit's switchable"),
      reason: optionalText(switchable, "reason"),
    },
    grants: strings(data.grants),
    tools: strings(data.tools),
    entries: data.entries.map(parseAgentToolEntry),
  };
}

/** @internal What `meta/identity/tools` answers. */
export function parseAgentToolsPage(raw: unknown): AgentToolsPage {
  const what = "a tools page";
  const data = object(raw, what);
  if (!Array.isArray(data.units)) {
    throw new ContractMismatchError("a tools page has no units");
  }
  let changeRefusal: AgentToolsChangeRefusal | null = null;
  if (data.change_refusal !== undefined && data.change_refusal !== null) {
    const refusal = object(data.change_refusal, "a tools change refusal");
    changeRefusal = {
      kind: text(refusal, "kind", "a tools change refusal"),
      feature: optionalText(refusal, "feature"),
      change: optionalText(refusal, "change"),
    };
  }
  return {
    profile: text(data, "profile", what),
    specDigest: optionalText(data, "spec_digest"),
    specRevision: optionalInteger(data, "spec_revision"),
    sessionId: optionalText(data, "session_id"),
    canChange: flag(data, "can_change", what),
    changeRefusal,
    accessConfigured: flag(data, "access_configured", what),
    removal: text(data, "removal", what),
    units: data.units.map(parseAgentToolUnit),
  };
}

// -- The preview of the mob's next start (`meta/identity/launch_preview`) ----

/**
 * What a start would do with an agent, in a word: a closed vocabulary
 * ({@link LaunchChange}).
 */
export const LAUNCH_CHANGE_KINDS = ["create", "keep", "change_role", "refused", "unknown"] as const;
/** One word of the closed {@link LAUNCH_CHANGE_KINDS} vocabulary. */
export type LaunchChangeKind = (typeof LAUNCH_CHANGE_KINDS)[number];
/**
 * Why a start would do it, a closed vocabulary ({@link LaunchChange}): the
 * verdict the stored mob gives the agent's declaration, its refusal or note
 * of it, or the cause that kept it from deciding.
 */
export const LAUNCH_CHANGE_REASONS = [
  "kept",
  "seat_owed",
  "hosted_on_first_use",
  "await_held_creation",
  "preparation_pending",
  "runtime_mode_restamp",
  "role_migrate",
  "role_rotate",
  "role_migration_held",
  "lifecycle_in_flight",
  "name_held_by_worker",
  "host_adopted",
  "record_only",
  "duplicate_declaration",
  "name_removed",
  "name_unreadable",
  "owned_by_store",
  "first_boot_row_refused",
  "reserved_name",
  "undecided",
] as const;
/** One reason of the closed {@link LAUNCH_CHANGE_REASONS} vocabulary. */
export type LaunchChangeReason = (typeof LAUNCH_CHANGE_REASONS)[number];
/**
 * Where an agent's session stands, in a word: a closed vocabulary
 * ({@link LaunchSession}).
 */
export const LAUNCH_SESSION_STATES = [
  "resumable",
  "fresh",
  "unrestorable",
  "unknown_until_launch",
] as const;
/** One word of the closed {@link LAUNCH_SESSION_STATES} vocabulary. */
export type LaunchSessionState = (typeof LAUNCH_SESSION_STATES)[number];
/** Why an agent's session stands there, a closed vocabulary ({@link LaunchSession}). */
export const LAUNCH_SESSION_REASONS = [
  "durable_copy_held",
  "session_never_built",
  "no_stored_session",
  "first_boot_fresh",
  "rotation",
  "durable_copy_missing",
  "member_broken",
  "no_local_session",
  "session_not_read",
  "not_decided",
] as const;
/** One reason of the closed {@link LAUNCH_SESSION_REASONS} vocabulary. */
export type LaunchSessionReason = (typeof LAUNCH_SESSION_REASONS)[number];

/**
 * What a start would do with one agent. `kind` is the word
 * ({@link LAUNCH_CHANGE_KINDS}): `create` (the stored mob holds no life of
 * the agent to continue), `keep` (it holds the agent under the role the
 * roster names), `change_role` (it holds the agent under another role),
 * `refused` (the start would refuse the agent) or `unknown` (it cannot be
 * told before the start). `reason` says why ({@link LAUNCH_CHANGE_REASONS})
 * and `detail` says it as a sentence a person can read. A gateway newer
 * than this SDK may send a word or a reason this SDK does not list: it is
 * kept as its token.
 */
export interface LaunchChange {
  readonly kind: LaunchChangeKind | (string & {});
  readonly reason: LaunchChangeReason | (string & {});
  readonly detail: string;
}

/**
 * The role the stored mob holds an agent under (`stored`; `null` where it
 * records none or the record did not read) and the role the launch's roster
 * names (`requested`).
 */
export interface LaunchRole {
  readonly stored: string | null;
  readonly requested: string;
}

/**
 * Where an agent's session stands. `state` is the word
 * ({@link LAUNCH_SESSION_STATES}): `resumable` (a durable copy of the
 * session the agent would continue on is held), `fresh` (the agent would
 * start on a session with no history), `unrestorable` (the session the
 * agent was on cannot be continued) or `unknown_until_launch`. `reason`
 * says why ({@link LAUNCH_SESSION_REASONS}) and `detail` says it as a
 * sentence.
 */
export interface LaunchSession {
  readonly state: LaunchSessionState | (string & {});
  readonly reason: LaunchSessionReason | (string & {});
  readonly detail: string;
}

/**
 * One agent of a launch preview: its `name`, what the start would do with
 * it (`change`), its roles (`role`) and where its session stands
 * (`session`).
 */
export interface LaunchPreviewAgent {
  readonly name: string;
  readonly change: LaunchChange;
  readonly role: LaunchRole;
  readonly session: LaunchSession;
}

/**
 * What the next start of the mob would do with each agent the launch
 * registered, read without starting anything.
 *
 * A preview promises nothing about a later start: that start decides again
 * on the state it finds. It names the agents the launch's roster lists (and
 * the ones served from their own records) and no other: a stored agent the
 * roster no longer lists is not in it. `identities` is in name order.
 * `revision` is the revision of the mob's stored definition the preview was
 * read over; the Console answers it to an administrator only, so it is
 * `null` for any other Console caller, and for a mob whose store holds no
 * definition.
 */
export interface LaunchPreview {
  readonly identities: readonly LaunchPreviewAgent[];
  readonly revision: number | null;
}

/** @internal What `meta/identity/launch_preview` answers. */
export function parseLaunchPreview(raw: unknown): LaunchPreview {
  const data = object(raw, "a launch preview");
  if (!Array.isArray(data.identities)) {
    throw new ContractMismatchError("a launch preview has no identities");
  }
  return {
    identities: data.identities.map((entry) => {
      const what = "a previewed agent";
      const agent = object(entry, what);
      const change = object(agent.change, "a previewed change");
      const role = object(agent.role, "a previewed role");
      const session = object(agent.session, "a previewed session");
      return {
        name: text(agent, "name", what),
        change: {
          kind: text(change, "kind", "a previewed change"),
          reason: text(change, "reason", "a previewed change"),
          detail: text(change, "detail", "a previewed change"),
        },
        role: {
          stored: optionalText(role, "stored"),
          requested: text(role, "requested", "a previewed role"),
        },
        session: {
          state: text(session, "state", "a previewed session"),
          reason: text(session, "reason", "a previewed session"),
          detail: text(session, "detail", "a previewed session"),
        },
      };
    }),
    revision: optionalInteger(data, "revision"),
  };
}
