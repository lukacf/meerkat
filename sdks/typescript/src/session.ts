/**
 * Session — the first-class handle for multi-turn agent conversations.
 *
 * @example
 * ```ts
 * const client = await Meerkat.connect();
 * const session = await client.createSession("Summarise this repo");
 * console.log(session.text);
 *
 * // Multi-turn
 * const result = await session.turn("Now list the open issues");
 *
 * // Streaming
 * for await (const event of session.stream("Explain the CI pipeline")) {
 *   if (event.type === "text_delta") {
 *     process.stdout.write(event.delta);
 *   }
 * }
 * ```
 */

import type {
  CompactSessionResult,
  PeerDirectoryEntry,
  RecallInputResult,
  StopRunResult,
} from "./generated/types.js";
import type {
  AgentEventEnvelope,
  CommsCommand,
  CommsSendReceipt,
  ContentBlock,
  InstructionActivationReadOptions,
  InstructionActivationReadPage,
  InstructionActivationReceipt,
  InstructionActivationRequest,
  PeerCorrelationId,
  PeerId,
  PeerResponseTerminalOptions,
  RunResult,
  SessionForkResult,
  SessionHistory,
  SessionIngressOptions,
  SessionTranscriptRevision,
  SessionTranscriptRevisionList,
  SessionTranscriptRewriteResult,
  SystemPromptUpdateOptions,
  SystemPromptUpdateResult,
  SkillRef,
  TranscriptForkOptions,
  TranscriptReplacement,
  TranscriptRewriteInputMessage,
  TranscriptRewriteOptions,
  TranscriptRewriteReason,
  TranscriptRewriteSelection,
  TurnOptions,
  WireNoActionRecord,
} from "./types.js";
import type { MeerkatClient } from "./client.js";
import type {
  InstructionWriteOptions,
  SessionInstructionStatus,
  SessionInstructionWriteResult,
} from "./instructions.js";
import type { SessionGuidanceStatus } from "./guidance.js";
import type { EventStream } from "./streaming.js";
import type { EventSubscription } from "./subscription.js";

export class Session {
  /** @internal */
  _lastResult: RunResult;

  private readonly _client: MeerkatClient;
  private readonly _id: string;
  private readonly _ref: string | undefined;

  /** @internal — constructed by MeerkatClient, not directly. */
  constructor(client: MeerkatClient, result: RunResult) {
    this._client = client;
    this._id = result.sessionId;
    this._ref = result.sessionRef;
    this._lastResult = result;
  }

  get id(): string {
    return this._id;
  }

  get ref(): string | undefined {
    return this._ref;
  }

  get lastResult(): RunResult {
    return this._lastResult;
  }

  get text(): string {
    return this._lastResult.text;
  }

  get usage() {
    return this._lastResult.usage;
  }

  get turns(): number {
    return this._lastResult.turns;
  }

  get toolCalls(): number {
    return this._lastResult.toolCalls;
  }

  get structuredOutput(): unknown {
    return this._lastResult.structuredOutput;
  }

  async turn(
    prompt: string | ContentBlock[],
    options?: TurnOptions,
  ): Promise<RunResult> {
    const result = await this._client._startTurn(this._id, prompt, options);
    this._lastResult = result;
    return result;
  }

  stream(
    prompt: string | ContentBlock[],
    options?: TurnOptions,
  ): EventStream {
    return this._client._startTurnStreaming(this._id, prompt, options, this);
  }

  async interrupt(): Promise<void> {
    await this._client._interrupt(this._id);
  }

  /**
   * Stop one exact run and terminalize every input bound to it. `runId`
   * comes from the `run_started` event (`identity.run_id`). Unlike
   * `interrupt()`, a durable steer that already joined the run is cancelled
   * with it instead of taking a follow-up turn. A stale `runId` returns a
   * `not_current` receipt and touches nothing.
   */
  async stopRun(runId: string, reason: string): Promise<StopRunResult> {
    return this._client._stopRun(this._id, runId, reason);
  }

  /**
   * Withdraw one input of this session, only while it is still queued. Name
   * the input by the `inputId` its submit answered, or by the
   * `idempotencyKey` it was submitted under. `recall.outcome` is `abandoned`
   * (the input was queued and is now withdrawn: its terminal is `cancelled`
   * and no run will take it), `not_queued` (a run holds it: nothing was
   * touched and the run is not interrupted) or `already_terminal`. An input
   * this session does not hold is refused as invalid params. Throws
   * `INVALID_ARGS`, before anything is sent, unless the selector names
   * exactly one of `inputId` and `idempotencyKey`.
   */
  async recallInput(
    selector:
      | { inputId: string; idempotencyKey?: never }
      | { idempotencyKey: string; inputId?: never },
  ): Promise<RecallInputResult> {
    return this._client._recallInput(this._id, selector);
  }

  /**
   * Read this session's record of a run that ended by declaring no action.
   * The answer is the record, with the id of its run (`run_id`) beside the
   * declared `reason`, or `null`. With `runId` given, the record is answered
   * only if it is that run's; another run's record is never answered in its
   * place. Without it, the answer is the one record the session's stored
   * document holds, and its `run_id` says which run that is: compare it
   * with the run you mean (a run's id is on its `run_started` event,
   * `identity.run_id`). A later run that has stored nothing and that the
   * answering server does not host is not known to the read, so the record
   * can name an earlier run than the session's newest. `null` means that
   * nothing is on record for the question asked:
   * the run did not declare, or the session holds no record for that run;
   * the answer does not tell the two apart. `reason` is the word the server
   * sent, unchanged: one of `NO_ACTION_REASONS`, or a word a later server
   * added. The record shows the session's stored document; it does not say
   * who wrote it.
   */
  async noActionRecord(options?: { runId?: string }): Promise<WireNoActionRecord | null> {
    return this._client.noActionRecord(this._id, options);
  }

  /**
   * Ask this live session's next compaction check to compact. The session
   * is not rebuilt and its compaction thresholds do not change: the check
   * before its next model request (in the running turn, or in the next one)
   * compacts. The outcome is `requested`, or `already_requested` when a
   * request no check consumed yet was already recorded. A check that
   * consumes the request and has nothing to compact publishes the
   * `requested_compaction_skipped` event with its `reason` instead of
   * `compaction_started`. A session with no live runtime in the server is
   * refused, never loaded or woken.
   */
  async compact(): Promise<CompactSessionResult> {
    return this._client._compact(this._id);
  }

  async archive(): Promise<void> {
    await this._client._archive(this._id);
  }

  async history(
    options?: { offset?: number; limit?: number },
  ): Promise<SessionHistory> {
    return this._client.readSessionHistory(this._id, options);
  }

  async transcriptRevision(
    revision: string,
    options?: { offset?: number; limit?: number },
  ): Promise<SessionTranscriptRevision> {
    return this._client.readSessionTranscriptRevision(this._id, revision, options);
  }

  async transcriptRevisions(
    options?: { offset?: number; limit?: number },
  ): Promise<SessionTranscriptRevisionList> {
    return this._client.listSessionTranscriptRevisions(this._id, options);
  }

  async forkAt(
    messageIndex: number,
    options?: TranscriptForkOptions,
  ): Promise<SessionForkResult> {
    return this._client.forkSessionAt(this._id, messageIndex, options);
  }

  async forkReplace(
    messageIndex: number,
    replacement: TranscriptReplacement,
    options?: TranscriptForkOptions,
  ): Promise<SessionForkResult> {
    return this._client.forkSessionReplace(this._id, messageIndex, replacement, options);
  }

  async rewriteTranscript(
    selection: TranscriptRewriteSelection,
    replacement: readonly TranscriptRewriteInputMessage[],
    reason: TranscriptRewriteReason,
    options?: TranscriptRewriteOptions,
  ): Promise<SessionTranscriptRewriteResult> {
    return this._client.rewriteSessionTranscript(
      this._id,
      selection,
      replacement,
      reason,
      options,
    );
  }

  async updateSystemPrompt(
    key: string,
    content: string,
    options?: SystemPromptUpdateOptions,
  ): Promise<SystemPromptUpdateResult> {
    return this._client.updateSystemPrompt(this._id, key, content, options);
  }

  async activateInstruction(
    activation: InstructionActivationRequest,
  ): Promise<InstructionActivationReceipt> {
    return this._client.activateInstruction(this._id, activation);
  }

  async instructionActivations(
    options?: InstructionActivationReadOptions,
  ): Promise<InstructionActivationReadPage> {
    return this._client.instructionActivations(this._id, options);
  }

  /**
   * Record one operator instruction of this session: the slot's body at a
   * revision, applied at the session's next fresh run start.
   */
  async setInstruction(
    namespace: string,
    key: string,
    revision: number,
    body: string,
    options?: InstructionWriteOptions,
  ): Promise<SessionInstructionWriteResult> {
    return this._client.setSessionInstruction(this._id, namespace, key, revision, body, options);
  }

  /** Revoke one operator instruction of this session at a higher revision. */
  async revokeInstruction(
    namespace: string,
    key: string,
    revision: number,
  ): Promise<SessionInstructionWriteResult> {
    return this._client.revokeSessionInstruction(this._id, namespace, key, revision);
  }

  /** Read this session's committed operator-instruction state. */
  async instructionStatus(): Promise<SessionInstructionStatus> {
    return this._client.sessionInstructionStatus(this._id);
  }

  /** Read where this session stands with each guidance the product gives it. */
  async guidanceStatus(): Promise<SessionGuidanceStatus> {
    return this._client.sessionGuidanceStatus(this._id);
  }

  async restoreTranscriptRevision(
    revision: string,
    reason: TranscriptRewriteReason,
    options?: TranscriptRewriteOptions,
  ): Promise<SessionTranscriptRewriteResult> {
    return this._client.restoreSessionTranscriptRevision(
      this._id,
      revision,
      reason,
      options,
    );
  }

  async injectContext(
    text: string,
    options?: SessionIngressOptions,
  ): Promise<{ status: string }> {
    return this._client.injectContext(this._id, text, options);
  }

  async sendExternalEvent(
    eventType: string,
    payload: unknown,
    options?: { blocks?: ContentBlock[]; idempotencyKey?: string },
  ): Promise<Record<string, unknown>> {
    return this._client.sendExternalEvent(this._id, eventType, payload, options);
  }

  async sendPeerResponseTerminal(
    peerId: PeerId,
    requestId: PeerCorrelationId,
    status: "completed" | "failed" | "cancelled",
    result: unknown,
    options?: PeerResponseTerminalOptions,
  ): Promise<Record<string, unknown>> {
    return this._client.sendPeerResponseTerminal(
      this._id,
      peerId,
      requestId,
      status,
      result,
      options,
    );
  }

  async subscribeEvents(): Promise<EventSubscription<AgentEventEnvelope>> {
    return this._client.subscribeSessionEvents(this._id);
  }

  async invokeSkill(skillRef: SkillRef, prompt: string | ContentBlock[]): Promise<RunResult> {
    this._client.requireCapability("skills");
    if (
      skillRef === null ||
      typeof skillRef !== "object" ||
      typeof skillRef.sourceUuid !== "string" ||
      typeof skillRef.skillName !== "string"
    ) {
      throw new Error("Skill references must be SkillKey objects");
    }
    return this.turn(prompt, { skillRefs: [skillRef] });
  }

  async send(command: CommsCommand): Promise<CommsSendReceipt> {
    return this._client._send(this._id, command);
  }

  async peers(): Promise<PeerDirectoryEntry[]> {
    const result = await this._client._peers(this._id);
    return result.peers;
  }

  toString(): string {
    const ref = this._ref ? ` ref=${this._ref}` : "";
    return `Session(id=${this._id}${ref})`;
  }
}

/** Turn-time override options for deferred sessions. */
export interface DeferredTurnOptions {
  injectedContext?: TurnOptions["injectedContext"];
  transientTurnContext?: TurnOptions["transientTurnContext"];
  skillRefs?: SkillRef[];
  turnToolOverlay?: TurnOptions["turnToolOverlay"];
  additionalInstructions?: TurnOptions["additionalInstructions"];
  keepAlive?: TurnOptions["keepAlive"];
  model?: TurnOptions["model"];
  provider?: TurnOptions["provider"];
  selfHostedServerId?: TurnOptions["selfHostedServerId"];
  maxTokens?: TurnOptions["maxTokens"];
  systemPrompt?: TurnOptions["systemPrompt"];
  outputSchema?: TurnOptions["outputSchema"];
  structuredOutputRetries?: TurnOptions["structuredOutputRetries"];
  providerParams?: TurnOptions["providerParams"];
  reasoningEffort?: TurnOptions["reasoningEffort"];
  authBinding?: TurnOptions["authBinding"];
}

/**
 * A session created with `initial_turn: "deferred"`.
 *
 * No first turn has been executed yet. Use {@link startTurn} to run the first
 * turn with optional per-turn overrides.
 */
export class DeferredSession {
  private readonly _client: MeerkatClient;
  private readonly _id: string;
  private readonly _ref: string | undefined;

  /** @internal — constructed by MeerkatClient, not directly. */
  constructor(
    client: MeerkatClient,
    sessionId: string,
    sessionRef?: string,
  ) {
    this._client = client;
    this._id = sessionId;
    this._ref = sessionRef;
  }

  get id(): string {
    return this._id;
  }

  get ref(): string | undefined {
    return this._ref;
  }

  /**
   * Run the first turn on this deferred session.
   *
   * Accepts per-turn overrides (model, provider, etc.) that are applied
   * before the session is materialized.
   */
  async startTurn(
    prompt: string | ContentBlock[],
    options?: DeferredTurnOptions,
  ): Promise<RunResult> {
    return this._client._startTurn(this._id, prompt, options);
  }

  stream(
    prompt: string | ContentBlock[],
    options?: DeferredTurnOptions,
  ): EventStream {
    return this._client._startTurnStreaming(this._id, prompt, options);
  }

  async interrupt(): Promise<void> {
    await this._client._interrupt(this._id);
  }

  /**
   * Stop one exact run and terminalize every input bound to it. `runId`
   * comes from the `run_started` event (`identity.run_id`). Unlike
   * `interrupt()`, a durable steer that already joined the run is cancelled
   * with it instead of taking a follow-up turn. A stale `runId` returns a
   * `not_current` receipt and touches nothing.
   */
  async stopRun(runId: string, reason: string): Promise<StopRunResult> {
    return this._client._stopRun(this._id, runId, reason);
  }

  /**
   * Withdraw one input of this session, only while it is still queued. Name
   * the input by the `inputId` its submit answered, or by the
   * `idempotencyKey` it was submitted under. `recall.outcome` is `abandoned`
   * (the input was queued and is now withdrawn: its terminal is `cancelled`
   * and no run will take it), `not_queued` (a run holds it: nothing was
   * touched and the run is not interrupted) or `already_terminal`. An input
   * this session does not hold is refused as invalid params. Throws
   * `INVALID_ARGS`, before anything is sent, unless the selector names
   * exactly one of `inputId` and `idempotencyKey`.
   */
  async recallInput(
    selector:
      | { inputId: string; idempotencyKey?: never }
      | { idempotencyKey: string; inputId?: never },
  ): Promise<RecallInputResult> {
    return this._client._recallInput(this._id, selector);
  }

  /**
   * Read this session's record of a run that ended by declaring no action.
   * The answer is the record, with the id of its run (`run_id`) beside the
   * declared `reason`, or `null` when nothing is on record for the question
   * asked. A session whose first turn has not run holds no record and
   * answers `null`. See `Session.noActionRecord`.
   */
  async noActionRecord(options?: { runId?: string }): Promise<WireNoActionRecord | null> {
    return this._client.noActionRecord(this._id, options);
  }

  /**
   * Ask this session's next compaction check to compact. The session is not
   * rebuilt and its compaction thresholds do not change: the check before
   * its next model request (in the running turn, or in the next one)
   * compacts. The outcome is `requested`, or `already_requested` when a
   * request no check consumed yet was already recorded. A check that
   * consumes the request and has nothing to compact publishes the
   * `requested_compaction_skipped` event with its `reason` instead of
   * `compaction_started`. A deferred session has no runtime until its first
   * turn registers it: until then the call is refused with `-32003`
   * (session not running), and it never loads or wakes the session.
   */
  async compact(): Promise<CompactSessionResult> {
    return this._client._compact(this._id);
  }

  async archive(): Promise<void> {
    await this._client._archive(this._id);
  }

  async history(
    options?: { offset?: number; limit?: number },
  ): Promise<SessionHistory> {
    return this._client.readSessionHistory(this._id, options);
  }

  async transcriptRevision(
    revision: string,
    options?: { offset?: number; limit?: number },
  ): Promise<SessionTranscriptRevision> {
    return this._client.readSessionTranscriptRevision(this._id, revision, options);
  }

  async transcriptRevisions(
    options?: { offset?: number; limit?: number },
  ): Promise<SessionTranscriptRevisionList> {
    return this._client.listSessionTranscriptRevisions(this._id, options);
  }

  async forkAt(
    messageIndex: number,
    options?: TranscriptForkOptions,
  ): Promise<SessionForkResult> {
    return this._client.forkSessionAt(this._id, messageIndex, options);
  }

  async forkReplace(
    messageIndex: number,
    replacement: TranscriptReplacement,
    options?: TranscriptForkOptions,
  ): Promise<SessionForkResult> {
    return this._client.forkSessionReplace(this._id, messageIndex, replacement, options);
  }

  async rewriteTranscript(
    selection: TranscriptRewriteSelection,
    replacement: readonly TranscriptRewriteInputMessage[],
    reason: TranscriptRewriteReason,
    options?: TranscriptRewriteOptions,
  ): Promise<SessionTranscriptRewriteResult> {
    return this._client.rewriteSessionTranscript(
      this._id,
      selection,
      replacement,
      reason,
      options,
    );
  }

  async updateSystemPrompt(
    key: string,
    content: string,
    options?: SystemPromptUpdateOptions,
  ): Promise<SystemPromptUpdateResult> {
    return this._client.updateSystemPrompt(this._id, key, content, options);
  }

  async restoreTranscriptRevision(
    revision: string,
    reason: TranscriptRewriteReason,
    options?: TranscriptRewriteOptions,
  ): Promise<SessionTranscriptRewriteResult> {
    return this._client.restoreSessionTranscriptRevision(
      this._id,
      revision,
      reason,
      options,
    );
  }

  async injectContext(
    text: string,
    options?: SessionIngressOptions,
  ): Promise<{ status: string }> {
    return this._client.injectContext(this._id, text, options);
  }

  async sendExternalEvent(
    eventType: string,
    payload: unknown,
    options?: { blocks?: ContentBlock[]; idempotencyKey?: string },
  ): Promise<Record<string, unknown>> {
    return this._client.sendExternalEvent(this._id, eventType, payload, options);
  }

  async sendPeerResponseTerminal(
    peerId: PeerId,
    requestId: PeerCorrelationId,
    status: "completed" | "failed" | "cancelled",
    result: unknown,
    options?: PeerResponseTerminalOptions,
  ): Promise<Record<string, unknown>> {
    return this._client.sendPeerResponseTerminal(
      this._id,
      peerId,
      requestId,
      status,
      result,
      options,
    );
  }

  toString(): string {
    const ref = this._ref ? ` ref=${this._ref}` : "";
    return `DeferredSession(id=${this._id}${ref})`;
  }
}
