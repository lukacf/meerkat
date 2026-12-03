import { EventSubscription } from "./subscription.js";
import type {
  AgentEventEnvelope,
  AttributedMobEvent,
  ContentBlock,
  MobEventsOptions,
  MobControlScope,
  MobGrantRecord,
  MobEventsResult,
  MobFlowStatus,
  MobLifecycleAction,
  MobMember,
  MobMemberRef,
  MobRunResult,
  MobWireMembersBatchEdgeInput,
  MobWireMembersBatchResult,
  ResolvedModelCapabilities,
  MobSpawnResult,
  MobStatus,
  SpawnManySpec,
  SpawnSpec,
  MobRetireMemberResult,
  MobReleaseMemberResult,
} from "./types.js";
import type {
  BridgeLiveControlOutcome,
  BridgeLiveControlVerb,
  LiveCloseResult,
  LiveOpenResult,
  LiveStatusResult,
  MobBindHostResult,
  MobForkMemberResult,
  MobHostStatus,
  MobMemberHistoryResult,
  MobMemberJobResult,
  MobRevokeHostResult,
  MobRouteInstallsResult,
  MobSpawnManyResultEntry,
  WireAuthBindingRef,
  WireHostBindingDescriptor,
  WireHostRef,
  WireMemberLifecycleCapabilities,
  WireMemberPreviewUnavailable,
  WireMemberRegistrationHookCall,
  WireMemberCustodyDeferralCause,
  WireMemberCustodyRestore,
  WireMobMemberStatus,
  WireMobBackendKind,
  WireMobRuntimeMode,
  WireMemberProgressSnapshot,
  WireNonPortableResourceKind,
  WireReachability,
  MobStopMemberRunResult,
  MobCompactMemberResult,
  MobMemberInboxResult,
} from "./generated/types.js";
import type { MeerkatClient, MobMemberEventsOptions, MobMemberLiveOpenOptions } from "./client.js";
import type {
  InstructionTarget,
  InstructionWriteOptions,
  MobInstructionStatus,
  MobInstructionStatusOptions,
  MobInstructionWriteResult,
} from "./instructions.js";
import type { Usage } from "./events.js";

export type MobHandlingMode = "queue" | "steer";
export type MobRenderClass =
  | "user_prompt"
  | "peer_message"
  | "peer_request"
  | "peer_response"
  | "external_event"
  | "flow_step"
  | "continuation"
  | "system_notice"
  | "tool_scope_notice"
  | "ops_progress";

export interface MobRenderMetadata extends Record<string, unknown> {
  class: MobRenderClass;
  salience?: "background" | "normal" | "important" | "urgent";
}

export interface MemberSendOptions {
  handlingMode?: MobHandlingMode;
  renderMetadata?: MobRenderMetadata;
  /**
   * Optional caller idempotency key, deduplicated for the member identity
   * (it survives a respawn and a re-creation of the mob under the same id;
   * keys never expire). A keyed send is committed as a member
   * continuation and answered with `continuation`: a receipt and a delivery
   * status, not a turn. It is admitted with system origin, ordered only among
   * keyed sends, refuses `renderMetadata`, is refused on a governed runtime,
   * and needs a server contract of 0.9.5 or later.
   */
  idempotencyKey?: string;
}

/**
 * Delivery status of a keyed member send. `admitted` means queued in that
 * session (follow it with `session/input_status`), not that a turn ran.
 * `stranded` is final: resend under a new key. A `pending` that survives a
 * server restart is not proof of loss; do not resend it under a new key.
 */
export type MemberSendContinuationStatus =
  | { state: "pending" }
  | { state: "admitted"; sessionId: string; inputId: string }
  | { state: "stranded" }
  | { state: "refused"; reason: string };

/**
 * Receipt of a keyed member send. `deliveryId` and `committedAtMs` repeat on
 * every replay of the key; `status` may advance.
 */
export interface MemberSendContinuation {
  deliveryId: string;
  committedAtMs: number;
  status: MemberSendContinuationStatus;
}

/**
 * The input a member's runtime admitted for an unkeyed send, named before
 * the send answered. Match `inputId` against `boundary_append_applied.input_id`
 * and `boundary_appends_discarded.input_ids`, or follow it with
 * `session/input_status`.
 */
export interface MemberInputAdmission {
  sessionId: string;
  inputId: string;
}

export interface MemberDeliveryReceipt {
  mobId: string;
  agentIdentity: string;
  memberRef: MobMemberRef;
  handlingMode: MobHandlingMode;
  continuation?: MemberSendContinuation;
  /**
   * Absent for a keyed send (its `continuation` status names its input),
   * when the answer precedes runtime admission (an autonomous member's inbox
   * delivery), for a member not served by a local runtime, and from a server
   * older than contract 0.9.12.
   */
  admission?: MemberInputAdmission;
}

export interface MemberRespawnReceipt {
  agentIdentity: string;
  memberRef: MobMemberRef;
}

export interface MobRespawnResult {
  status: "completed" | "topology_restore_failed";
  receipt: MemberRespawnReceipt;
  failedPeerIds?: string[];
}

export interface MobUnreachablePeer {
  peer: string;
  reason?: string;
}

export interface MobPeerConnectivitySnapshot {
  reachablePeerCount: number;
  unknownPeerCount: number;
  unreachablePeers: MobUnreachablePeer[];
}

/**
 * Tri-state peer-connectivity projection for a mob member snapshot.
 *
 * Distinguishes a member with no bridge session (`not_applicable`) from a
 * transiently-unresolved live probe (`probe_timed_out`) from a resolved
 * connectivity snapshot (`known`).
 */
export type MobPeerConnectivity =
  | { status: "not_applicable" }
  | { status: "probe_timed_out" }
  | { status: "known"; snapshot: MobPeerConnectivitySnapshot };

export interface MobMemberSnapshot {
  status: WireMobMemberStatus;
  /** Server-resolved opaque handle for subsequent member-targeted calls. */
  memberRef: MobMemberRef;
  outputPreview?: string;
  error?: string;
  tokensUsed: number;
  isFinal: boolean;
  currentSessionId?: string;
  resolvedCapabilities?: ResolvedModelCapabilities;
  kickoff?: Record<string, unknown>;
  externalMember?: unknown;
  peerConnectivity?: MobPeerConnectivity;
  progress?: WireMemberProgressSnapshot;
  /** Owning host; absent means the controlling host. */
  placement?: WireHostRef;
  controlReachability?: WireReachability;
  commsReachability?: WireReachability;
  /** Observer-local monotonic milliseconds since last verified contact. */
  lastSeenMs?: number;
  freshnessReason?: string;
  lifecycleCapabilities?: WireMemberLifecycleCapabilities;
  nonPortableDisabled?: WireNonPortableResourceKind[];
  /**
   * Set when this read did not observe the member's session: `outputPreview`
   * and `tokensUsed` are then missing, not an empty preview and a zero count.
   * Absent when they are observations. A reason this SDK does not know reads
   * as `{ unknown: <value> }`.
   */
  previewUnavailable?: WireMemberPreviewUnavailable | MobMemberPreviewUnavailableUnknown;
  /**
   * Set when the member's host refused its restored registration: the hook
   * call that refused it. The member stays broken until an explicit repair.
   */
  registrationRefusal?: WireMemberRegistrationHookCall;
  /**
   * Set when a mob start deferred the member's custody restore instead of
   * failing the whole start: the restore and the cause its last attempt met.
   * Every operation on the member re-attempts it first.
   */
  custodyDeferred?: MobMemberCustodyDeferral;
}

/**
 * A custody restore or cause this SDK does not know, as the server sent it:
 * the deferral vocabularies may grow, and an unknown value is surfaced, not
 * refused.
 */
export interface MobMemberCustodyUnknown {
  unknown: string;
}

/**
 * A preview-unavailable reason this SDK does not know, as the server sent
 * it: the vocabulary may grow, and an unknown reason is surfaced, not
 * refused.
 */
export interface MobMemberPreviewUnavailableUnknown {
  unknown: string;
}

/** A member's custody restore a mob start deferred, and the cause its last attempt met. */
export interface MobMemberCustodyDeferral {
  restore: WireMemberCustodyRestore | MobMemberCustodyUnknown;
  cause: WireMemberCustodyDeferralCause | MobMemberCustodyUnknown;
}

export interface MobKickoffWaitOptions {
  memberIds?: string[];
  timeoutMs?: number;
}

/**
 * Member snapshot carried by the `mob/wait_kickoff` / `mob/wait_ready`
 * member lists. The wait wire carries no `member_ref`, so this is its own
 * shape rather than an extension of {@link MobMemberSnapshot}.
 */
export interface MobKickoffMemberSnapshot {
  agentIdentity: string;
  status: string;
  outputPreview?: string;
  error?: string;
  tokensUsed: number;
  isFinal: boolean;
  peerConnectivity?: MobPeerConnectivity;
  /** As on {@link MobMemberSnapshot.previewUnavailable}. */
  previewUnavailable?: WireMemberPreviewUnavailable | MobMemberPreviewUnavailableUnknown;
  /** As on {@link MobMemberSnapshot.registrationRefusal}. */
  registrationRefusal?: WireMemberRegistrationHookCall;
  /** As on {@link MobMemberSnapshot.custodyDeferred}. */
  custodyDeferred?: MobMemberCustodyDeferral;
}

export type MobReadyWaitOptions = MobKickoffWaitOptions;
export type MobReadyMemberSnapshot = MobKickoffMemberSnapshot;

export interface ExternalPeerTarget {
  readonly external: {
    readonly name: string;
    readonly address: string;
    readonly identity: {
      readonly kind: "ed25519_public_key";
      readonly public_key: string;
    };
  };
}

export type MobPeerTarget = string | ExternalPeerTarget;

export type MobBoundedHelperResultStatus =
  | "completed"
  | "completed_truncated"
  | "failed"
  | "failed_truncated"
  | "in_progress"
  | "in_progress_truncated"
  | "unavailable"
  | "unavailable_truncated";

export interface MobBoundedHelperResult {
  label: string;
  status: MobBoundedHelperResultStatus;
  text: string;
}

export interface MobHelperResult {
  output: string;
  tokensUsed: number;
  agentIdentity: string;
  memberRef: MobMemberRef;
  boundedResult: MobBoundedHelperResult;
  sessionId: string;
  usage: Usage;
  turns: number;
  toolCalls: number;
  retirementError?: string;
}

export interface MobHelperOptions {
  resultLabel: string;
  maxTextBytes: number;
  agentIdentity?: string;
  roleName?: string;
  profileName?: string;
  modelOverride?: string;
  authBinding?: WireAuthBindingRef;
  runtimeMode?: WireMobRuntimeMode;
  backend?: WireMobBackendKind;
}

export interface MobForkHelperOptions extends MobHelperOptions {
  forkContext?: Record<string, unknown>;
}

/** Options for a member fork at a message boundary (`mob/fork_member`). */
export interface MobForkMemberOptions {
  /**
   * Where the copied prefix ends, as on `session/fork_at`: the new member's
   * transcript is the source's messages before this index. Absent takes the
   * source's committed end.
   */
  messageIndex?: number;
  /** The new member's profile. Absent takes the source member's. */
  profile?: string;
  /** The new member's runtime mode. Absent takes the source member's. */
  runtimeMode?: WireMobRuntimeMode;
}

export class Member {
  private readonly client: MeerkatClient;
  readonly mobId: string;
  readonly agentIdentity: string;

  /** @internal */
  constructor(client: MeerkatClient, mobId: string, agentIdentity: string) {
    this.client = client;
    this.mobId = mobId;
    this.agentIdentity = agentIdentity;
  }

  async send(
    content: string | ContentBlock[],
    options?: MemberSendOptions,
  ): Promise<MemberDeliveryReceipt> {
    return this.client.sendMobMemberContent(this.mobId, this.agentIdentity, content, options);
  }

  async events(options?: MobMemberEventsOptions): Promise<EventSubscription<AgentEventEnvelope>> {
    return this.client.subscribeMobMemberEvents(this.mobId, this.agentIdentity, options);
  }
}

export class Mob {
  private readonly client: MeerkatClient;
  readonly mobId: string;
  /**
   * The mob's callback claim token when this handle came from `createMob`
   * (`undefined` otherwise): what a claim of the mob's callback route
   * presents (see `MeerkatClient.mobClaimCallbackRoute`). Keep it secret
   * and out of logs; it is not enumerable, so inspecting, spreading or
   * serializing the handle leaves it out. The server returns it only from
   * `mob/create` and cannot mint a lost one again: a creator that must
   * claim the route after a restart persists it, and destroying and
   * creating the mob again is the only recovery.
   */
  declare readonly claimToken: string | undefined;

  /** @internal */
  constructor(client: MeerkatClient, mobId: string, claimToken?: string) {
    this.client = client;
    this.mobId = mobId;
    Object.defineProperty(this, "claimToken", { value: claimToken, enumerable: false });
  }

  async status(): Promise<MobStatus> {
    return this.client.mobStatus(this.mobId);
  }

  async lifecycle(action: MobLifecycleAction): Promise<void> {
    await this.client.mobLifecycle(this.mobId, action);
  }

  async spawn(spec: SpawnSpec): Promise<MobSpawnResult> {
    return this.client.spawnMobMember(this.mobId, spec);
  }

  async spawnMany(specs: SpawnManySpec[]): Promise<MobSpawnManyResultEntry[]> {
    return this.client.spawnMobMembers(this.mobId, specs);
  }

  async retire(agentIdentity: string): Promise<void> {
    await this.client.retireMobMember(this.mobId, agentIdentity);
  }

  /**
   * Retire a member and resolve the answer. `retire` makes the same call
   * and resolves nothing. `reporting_members` of the answer names the
   * members that reported their work to it: each is refused until the host
   * releases it (`releaseMember`).
   */
  async retireWithResult(agentIdentity: string): Promise<MobRetireMemberResult> {
    return this.client.retireMobMemberWithResult(this.mobId, agentIdentity);
  }

  /**
   * Release an idle member's live session in the host process. The member
   * stays seated on its session and its next delivery wakes it. A member
   * with work in flight is refused and nothing is interrupted.
   * With `expectedSessionId` the member is released only while it is on
   * that session; otherwise nobody is released (`release` is `"stale"`).
   * `reporting_members` of the answer names the members that reported their
   * work to it: each is refused until the host releases it too, after this
   * member.
   */
  async releaseMember(
    agentIdentity: string,
    expectedSessionId?: string,
  ): Promise<MobReleaseMemberResult> {
    return this.client.releaseMobMember(this.mobId, agentIdentity, expectedSessionId);
  }

  /** Record (full-replace) a principal's control-scope grant. */
  async grantScopes(
    principal: string,
    scopes: MobControlScope[],
    expiresAtMs?: number,
  ): Promise<MobGrantRecord> {
    return this.client.grantMobScopes(this.mobId, principal, scopes, expiresAtMs);
  }

  /**
   * Revoke scopes from a principal's grant (omit `scopes` to revoke the
   * entire grant). Returns whether the grant record was removed entirely.
   */
  async revokeScopes(
    principal: string,
    scopes?: MobControlScope[],
  ): Promise<boolean> {
    return this.client.revokeMobScopes(this.mobId, principal, scopes);
  }

  /** List raw wire grant records (expired rows preserve `expires_at_ms`). */
  async grants(): Promise<MobGrantRecord[]> {
    return this.client.listMobGrants(this.mobId);
  }

  /**
   * Read a member transcript page by identity — one shape local and
   * remote, with typed placement + provenance on the envelope.
   */
  async memberHistory(
    agentIdentity: string,
    opts?: { fromIndex?: number; limit?: number },
  ): Promise<MobMemberHistoryResult> {
    return this.client.mobMemberHistory(this.mobId, agentIdentity, opts);
  }

  /**
   * Read one durable job of a member by member (`mob/member_job`).
   *
   * `memberRef` is the opaque handle returned by spawn and member-list
   * responses; the server resolves the mob from it. The call reads a
   * member's background shell job, also after the member is retired. The
   * answer holds `job` and `cancel_cause` (why the job's cancel was
   * requested, where the request named a cause; a word this SDK does not
   * know is kept as it came). Every miss rejects with the same error
   * `jobsGet` rejects with for an unknown job id.
   */
  async memberJob(memberRef: MobMemberRef, jobId: string): Promise<MobMemberJobResult> {
    return this.client.mobMemberJob(memberRef, jobId);
  }

  /** List tracked member hosts with bind phase and capabilities. */
  async hosts(): Promise<MobHostStatus[]> {
    return this.client.mobHosts(this.mobId);
  }

  /** Outstanding cross-host route-install obligations. */
  async routeInstalls(): Promise<MobRouteInstallsResult> {
    return this.client.mobRouteInstalls(this.mobId);
  }

  /** Bind a member-host daemon from its binding descriptor. */
  async bindHost(
    descriptor: WireHostBindingDescriptor,
  ): Promise<MobBindHostResult> {
    return this.client.bindMobHost(this.mobId, descriptor);
  }

  /** Revoke a bound (or bind-requested) member host. */
  async revokeHost(hostId: string): Promise<MobRevokeHostResult> {
    return this.client.revokeMobHost(this.mobId, hostId);
  }

  /**
   * Hard-cancel a member (immediate user-interrupt authority; `reason`
   * is required).
   */
  async hardCancel(agentIdentity: string, reason: string): Promise<boolean> {
    return this.client.hardCancelMobMember(this.mobId, agentIdentity, reason);
  }

  /** Stop one exact run of a member and terminalize its contributors. */
  async stopMemberRun(
    agentIdentity: string,
    runId: string,
    reason: string,
  ): Promise<MobStopMemberRunResult> {
    return this.client.stopMobMemberRun(this.mobId, agentIdentity, runId, reason);
  }

  /**
   * Ask a live member's next compaction check to compact. No respawn and no
   * threshold change; a dormant member is refused, never woken.
   */
  async compactMember(agentIdentity: string): Promise<MobCompactMemberResult> {
    return this.client.compactMobMember(this.mobId, agentIdentity);
  }

  /**
   * Open a live realtime channel on a member. The result carries the
   * owning host's bootstrap (a WebSocket URL and token, or a WebRTC token
   * whose offer is answered with `liveWebrtcAnswer`) VERBATIM; treat it as
   * opaque. `executionIdentity` selects a channel-scoped execution profile
   * such as gpt-live-1; see `MeerkatClient.openMobMemberLive`.
   */
  async memberLiveOpen(
    agentIdentity: string,
    opts?: MobMemberLiveOpenOptions,
  ): Promise<LiveOpenResult> {
    return this.client.openMobMemberLive(this.mobId, agentIdentity, opts);
  }

  /** Close one NAMED live channel on a member (close-what-you-name). */
  async memberLiveClose(
    agentIdentity: string,
    channelId: string,
  ): Promise<LiveCloseResult> {
    return this.client.closeMobMemberLive(this.mobId, agentIdentity, channelId);
  }

  /**
   * Read live channel status; omit `channelId` for the reply-loss
   * discovery read.
   */
  async memberLiveStatus(
    agentIdentity: string,
    channelId?: string,
  ): Promise<LiveStatusResult> {
    return this.client.mobMemberLiveStatus(this.mobId, agentIdentity, channelId);
  }

  /** Drive one turn-level live control verb on a member channel. */
  async memberLiveControl(
    agentIdentity: string,
    channelId: string,
    verb: BridgeLiveControlVerb,
  ): Promise<BridgeLiveControlOutcome> {
    return this.client.controlMobMemberLive(
      this.mobId,
      agentIdentity,
      channelId,
      verb,
    );
  }

  async respawn(
    agentIdentity: string,
    initialMessage?: string | ContentBlock[],
  ): Promise<MobRespawnResult> {
    return this.client.respawnMobMember(this.mobId, agentIdentity, initialMessage);
  }

  async forceCancel(agentIdentity: string): Promise<void> {
    await this.client.forceCancelMobMember(this.mobId, agentIdentity);
  }

  async memberStatus(agentIdentity: string): Promise<MobMemberSnapshot> {
    return this.client.mobMemberStatus(this.mobId, agentIdentity);
  }

  /**
   * Read what a member was sent (`mob/member_inbox`), without content.
   *
   * The answer's five parts are `queued` (the items the member's comms
   * queue holds), `waiting` and `running` (its admitted inputs), `delivered`
   * (the hand-offs the queue keeps) and `ended` (the most recently ended
   * inputs: at most `endedTail` of them, 16 when left out, never more than
   * 512); `senders` counts per sender.
   *
   * Each part, and each of a sender's counts (`queued`, `waiting`,
   * `running`, `delivered_kept`), is in one of three states:
   * `{ state: "observed", value }`, `{ state: "not_observed", cause }` (it
   * could not be read; nothing is said of its value) or
   * `{ state: "hidden" }`. A part that is not observed is never an empty
   * list or a zero: read a part with `memberInboxPartValue`, which answers
   * `undefined` for both other states. `senders` is left out when nothing a
   * sender is counted in was read (a member that is not built, for one);
   * that is not the empty list, which says senders were looked for and none
   * was seen. The answer holds no total.
   *
   * The read is made with no caller member: the mob's member tool audience
   * is asked as for any call made by no member of the mob. A mob without an
   * audience answers `completeness` `complete`. With one, the answer says
   * `may_be_incomplete` unless the host's audience says such a call is shown
   * every member; it then withholds `delivered`, `ended`, every
   * `admission_sequence` and the inputs no peer sent. `may_be_incomplete` is
   * said from who asked alone: it does not say whether anything was left
   * out (`memberInboxIsComplete` is true only for `complete`). A member the
   * audience hides and a member the mob does not hold are refused with the
   * same error. This read follows the mob's member audience while
   * `listMembers` and `memberStatus` (`mob/members`, `mob/member_status`)
   * do not, so a member listed there can be refused here as not found.
   *
   * The words that may grow (`completeness`, a cause, a row's `kind` and
   * `phase`, an input's `outcome`, a sender's kind) are kept as they were
   * sent. An answer whose part names no known state rejects with
   * `INVALID_RESPONSE`.
   */
  async memberInbox(
    agentIdentity: string,
    options?: { endedTail?: number },
  ): Promise<MobMemberInboxResult> {
    return this.client.mobMemberInbox(this.mobId, agentIdentity, options);
  }

  async waitForKickoffComplete(
    options?: MobKickoffWaitOptions,
  ): Promise<MobKickoffMemberSnapshot[]> {
    return this.client.waitMobKickoff(this.mobId, options);
  }

  async waitForReady(
    options?: MobReadyWaitOptions,
  ): Promise<MobReadyMemberSnapshot[]> {
    return this.client.waitMobReady(this.mobId, options);
  }

  async spawnHelper(
    prompt: string,
    options: MobHelperOptions,
  ): Promise<MobHelperResult> {
    return this.client.spawnMobHelper(this.mobId, prompt, options);
  }

  async forkHelper(
    sourceMemberId: string,
    prompt: string,
    options: MobForkHelperOptions,
  ): Promise<MobHelperResult> {
    return this.client.forkMobHelper(this.mobId, sourceMemberId, prompt, options);
  }

  /** Fork a member's session at a message boundary into a new member. */
  async forkMember(
    sourceMemberId: string,
    agentIdentity: string,
    options?: MobForkMemberOptions,
  ): Promise<MobForkMemberResult> {
    return this.client.forkMobMember(this.mobId, sourceMemberId, agentIdentity, options);
  }

  async wire(member: string, peer: MobPeerTarget): Promise<void> {
    await this.client.wireMobMembers(this.mobId, member, peer);
  }

  async wireMembersBatch(
    edges: readonly MobWireMembersBatchEdgeInput[],
  ): Promise<MobWireMembersBatchResult> {
    return this.client.mobWireMembersBatch(this.mobId, edges);
  }

  async unwire(member: string, peer: MobPeerTarget): Promise<void> {
    await this.client.unwireMobMembers(this.mobId, member, peer);
  }

  async listMembers(): Promise<MobMember[]> {
    return this.client.listMobMembers(this.mobId);
  }

  member(agentIdentity: string): Member {
    return new Member(this.client, this.mobId, agentIdentity);
  }

  async appendSystemContext(
    agentIdentity: string,
    text: string,
    options?: { source?: string; idempotencyKey?: string },
  ): Promise<Record<string, unknown>> {
    return this.client.appendMobSystemContext(this.mobId, agentIdentity, text, options);
  }

  /**
   * Write one operator instruction for the members `target` selects;
   * delivery to them is asynchronous.
   */
  async setInstruction(
    namespace: string,
    key: string,
    revision: number,
    body: string,
    target: InstructionTarget,
    options?: InstructionWriteOptions,
  ): Promise<MobInstructionWriteResult> {
    return this.client.setMobInstruction(
      this.mobId,
      namespace,
      key,
      revision,
      body,
      target,
      options,
    );
  }

  /** Revoke one operator instruction at a higher revision; the record keeps its target. */
  async revokeInstruction(
    namespace: string,
    key: string,
    revision: number,
  ): Promise<MobInstructionWriteResult> {
    return this.client.revokeMobInstruction(this.mobId, namespace, key, revision);
  }

  /** Read the mob's operator-instruction records and one page of members, without waking a member. */
  async instructionStatus(options?: MobInstructionStatusOptions): Promise<MobInstructionStatus> {
    return this.client.mobInstructionStatus(this.mobId, options);
  }

  async listFlows(): Promise<string[]> {
    return this.client.listMobFlows(this.mobId);
  }

  async runFlow(flowId: string, params: Record<string, unknown> = {}): Promise<string> {
    return this.client.runMobFlow(this.mobId, flowId, params);
  }

  async run(
    params: Record<string, unknown> = {},
    options: { prompt?: string; flowId?: string } = {},
  ): Promise<string> {
    return this.client.runMob(this.mobId, params, options);
  }

  async flowStatus(runId: string): Promise<MobFlowStatus | null> {
    return this.client.getMobFlowStatus(this.mobId, runId);
  }

  async runResult(runId: string): Promise<MobRunResult | null> {
    return this.client.getMobRunResult(this.mobId, runId);
  }

  async cancelFlow(runId: string): Promise<void> {
    await this.client.cancelMobFlow(this.mobId, runId);
  }

  async subscribeMemberEvents(
    agentIdentity: string,
    options?: MobMemberEventsOptions,
  ): Promise<EventSubscription<AgentEventEnvelope>> {
    return this.client.subscribeMobMemberEvents(this.mobId, agentIdentity, options);
  }

  async subscribeEvents(): Promise<EventSubscription<AttributedMobEvent>> {
    return this.client.subscribeMobEvents(this.mobId);
  }

  async readEvents(options?: MobEventsOptions): Promise<MobEventsResult> {
    return this.client.readMobEvents(this.mobId, options);
  }
}
