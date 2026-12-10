"""Session — the first-class handle for multi-turn agent conversations.

Example::

    async with MeerkatClient() as client:
        session = await client.create_session("Summarise this repo")
        print(session.text)

        # Multi-turn (non-streaming)
        result = await session.turn("Now list the open issues")
        print(result.text)

        # Streaming
        async with session.stream("Explain the CI pipeline") as events:
            async for event in events:
                match event:
                    case TextDelta(delta=chunk):
                        print(chunk, end="", flush=True)
            print()
            print(f"Tokens: {events.result.usage.input_tokens}")

        await session.archive()
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from .generated.types import (
    CommsSendResult,
    CompactSessionResult,
    RecallInputResult,
    StopRunResult,
    WireNoActionRecord,
)
from .guidance import SessionGuidanceStatus
from .instructions import SessionInstructionStatus, SessionInstructionWriteResult
from .reasoning_effort import ReasoningEffortLevel
from .types import (
    ContentBlock,
    ForkInstructionPolicy,
    InstructionActivationReadPage,
    InstructionActivationReceipt,
    InstructionActivationRequest,
    PeerCorrelationId,
    PeerId,
    PublicTurnToolOverlay,
    RunResult,
    SessionForkResult,
    SessionHistory,
    SessionTranscriptRevision,
    SessionTranscriptRevisionList,
    SessionTranscriptRewriteResult,
    SystemPromptUpdateResult,
    SkillKey,
    SkillRef,
    TranscriptEditRunningBehavior,
    TranscriptReplacement,
    TranscriptRewriteInputMessage,
    TranscriptRewriteReason,
    TranscriptRewriteSelection,
    TurnAuthBindingOverride,
    WireToolAccessPolicy,
)

if TYPE_CHECKING:
    from .client import MeerkatClient
    from .streaming import EventStream, EventSubscription


def _normalize_skill_ref(skill_ref: SkillRef) -> SkillKey:
    """Validate a structured skill reference."""
    if isinstance(skill_ref, SkillKey):
        return skill_ref

    raise TypeError("Skill references must be SkillKey objects")


class Session:
    """A live agent session.

    Constructed by :meth:`~meerkat.MeerkatClient.create_session` — not
    directly instantiated.

    The most recent :class:`~meerkat.RunResult` is always accessible via
    :attr:`last_result` and the convenience shortcuts :attr:`text`,
    :attr:`usage`, etc.
    """

    __slots__ = ("_client", "_id", "_ref", "_last_result")

    def __init__(
        self,
        client: MeerkatClient,
        result: RunResult,
    ) -> None:
        self._client = client
        self._id = result.session_id
        self._ref = result.session_ref
        self._last_result = result

    # -- Identity ----------------------------------------------------------

    @property
    def id(self) -> str:
        """The stable UUID for this session."""
        return self._id

    @property
    def ref(self) -> str | None:
        """Optional human-readable session reference."""
        return self._ref

    # -- Last result shortcuts ---------------------------------------------

    @property
    def last_result(self) -> RunResult:
        """The most recent :class:`RunResult`."""
        return self._last_result

    @property
    def text(self) -> str:
        """The assistant's text from the last turn."""
        return self._last_result.text

    @property
    def usage(self) -> Any:
        """Token usage from the last turn."""
        return self._last_result.usage

    @property
    def turns(self) -> int:
        """Number of LLM turns in the last run."""
        return self._last_result.turns

    @property
    def tool_calls(self) -> int:
        """Number of tool calls in the last run."""
        return self._last_result.tool_calls

    @property
    def structured_output(self) -> Any:
        """Structured output from the last run, if requested."""
        return self._last_result.structured_output

    # -- Multi-turn --------------------------------------------------------

    async def turn(
        self,
        prompt: str | list[ContentBlock],
        *,
        injected_context: list[str | list[ContentBlock]] | None = None,
        transient_turn_context: str | None = None,
        skill_refs: list[SkillRef] | None = None,
        turn_tool_overlay: PublicTurnToolOverlay | None = None,
        additional_instructions: list[str] | None = None,
        keep_alive: bool | None = None,
        model: str | None = None,
        provider: str | None = None,
        self_hosted_server_id: str | None = None,
        max_tokens: int | None = None,
        system_prompt: str | None = None,
        output_schema: dict[str, Any] | None = None,
        structured_output_retries: int | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | dict[str, str] | None = None,
        auth_binding: TurnAuthBindingOverride | None = None,
    ) -> RunResult:
        """Run another turn on this session (non-streaming).

        Updates :attr:`last_result` and returns the new
        :class:`~meerkat.RunResult`.

        ``reasoning_effort`` sets the session's provider-neutral reasoning
        effort level for this turn and the turns after it (a level, for
        example ``"high"``), removes it
        (:data:`meerkat.REASONING_EFFORT_CLEAR`), or keeps it (omitted). It
        is its own setting: a turn that replaces ``provider_params`` keeps
        the level. It is sent only to a server whose contract carries the
        option (``_REASONING_EFFORT_MIN_CONTRACT`` in ``meerkat.client``).
        """
        result = await self._client._start_turn(  # noqa: SLF001
            self._id,
            prompt,
            injected_context=injected_context,
            transient_turn_context=transient_turn_context,
            skill_refs=skill_refs,
            turn_tool_overlay=turn_tool_overlay,
            additional_instructions=additional_instructions,
            keep_alive=keep_alive,
            model=model,
            provider=provider,
            self_hosted_server_id=self_hosted_server_id,
            max_tokens=max_tokens,
            system_prompt=system_prompt,
            output_schema=output_schema,
            structured_output_retries=structured_output_retries,
            provider_params=provider_params,
            reasoning_effort=reasoning_effort,
            auth_binding=auth_binding,
        )
        self._last_result = result
        return result

    def stream(
        self,
        prompt: str | list[ContentBlock],
        *,
        injected_context: list[str | list[ContentBlock]] | None = None,
        transient_turn_context: str | None = None,
        skill_refs: list[SkillRef] | None = None,
        turn_tool_overlay: PublicTurnToolOverlay | None = None,
        additional_instructions: list[str] | None = None,
        keep_alive: bool | None = None,
        model: str | None = None,
        provider: str | None = None,
        self_hosted_server_id: str | None = None,
        max_tokens: int | None = None,
        system_prompt: str | None = None,
        output_schema: dict[str, Any] | None = None,
        structured_output_retries: int | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | dict[str, str] | None = None,
        auth_binding: TurnAuthBindingOverride | None = None,
    ) -> EventStream:
        """Run another turn on this session with streaming events.

        Returns an :class:`~meerkat.EventStream` async context manager::

            async with session.stream("prompt") as events:
                async for event in events:
                    ...
                result = events.result

        Updates :attr:`last_result` when the stream completes.
        """
        return self._client._start_turn_streaming(  # noqa: SLF001
            self._id,
            prompt,
            injected_context=injected_context,
            transient_turn_context=transient_turn_context,
            skill_refs=skill_refs,
            turn_tool_overlay=turn_tool_overlay,
            additional_instructions=additional_instructions,
            keep_alive=keep_alive,
            model=model,
            provider=provider,
            self_hosted_server_id=self_hosted_server_id,
            max_tokens=max_tokens,
            system_prompt=system_prompt,
            output_schema=output_schema,
            structured_output_retries=structured_output_retries,
            provider_params=provider_params,
            reasoning_effort=reasoning_effort,
            auth_binding=auth_binding,
            _session=self,
        )

    # -- Lifecycle ---------------------------------------------------------

    async def interrupt(self) -> None:
        """Cancel the currently running turn, if any."""
        await self._client._interrupt(self._id)  # noqa: SLF001

    async def stop_run(self, run_id: str, *, reason: str) -> StopRunResult:
        """Stop one exact run and terminalize every input bound to it.

        ``run_id`` comes from the ``run_started`` event (``identity.run_id``).
        Unlike :meth:`interrupt`, a durable steer that already joined the run
        is cancelled with it instead of taking a follow-up turn. A stale
        ``run_id`` returns a ``not_current`` receipt and touches nothing.
        """
        return await self._client._stop_run(self._id, run_id, reason)  # noqa: SLF001

    async def recall_input(
        self,
        *,
        input_id: str | None = None,
        idempotency_key: str | None = None,
    ) -> RecallInputResult:
        """Withdraw one input of this session, only while it is still queued.

        Name the input by the ``input_id`` its submit answered, or by the
        ``idempotency_key`` it was submitted under (exactly one). The answer's
        ``recall["outcome"]`` is ``abandoned`` (the input was queued and is now
        withdrawn: its terminal is ``cancelled`` and no run will take it),
        ``not_queued`` (a run holds it: nothing was touched and the run is not
        interrupted; ``phase`` and ``run_id`` say where it is) or
        ``already_terminal`` (it already ended; a second recall of a recalled
        input answers this with ``terminal`` ``cancelled``). An input this
        session does not hold is refused as invalid params.
        """
        return await self._client._recall_input(  # noqa: SLF001
            self._id, input_id=input_id, idempotency_key=idempotency_key
        )

    async def no_action_record(
        self, *, run_id: str | None = None
    ) -> WireNoActionRecord | None:
        """Read this session's record of a run that ended by declaring no action.

        The answer is the record, with the id of its run (``run_id``) beside
        the declared ``reason``, or ``None``. With ``run_id`` given, the
        record is answered only if it is that run's; another run's record is
        never answered in its place. Without it, the answer is the one
        record the session's stored document holds, and its ``run_id`` says
        which run that is: compare it with the run you mean (a run's id is
        on its ``run_started`` event, ``identity.run_id``). A later run that
        has stored nothing and that the answering server does not host is
        not known to the read, so the record can name an earlier run than
        the session's newest.

        ``None`` means that nothing is on record for the question asked: the
        run did not declare, or the session holds no record for that run.
        The answer does not tell the two apart. ``reason`` is the word the
        server sent, unchanged: one of :data:`~meerkat.NO_ACTION_REASONS`, or
        a word a later server added. The record shows the session's stored
        document; it does not say who wrote it.
        """
        return await self._client.no_action_record(self._id, run_id=run_id)

    async def compact(self) -> CompactSessionResult:
        """Ask this live session's next compaction check to compact.

        The session is not rebuilt and its compaction thresholds do not
        change: the check before its next model request (in the running turn,
        or in the next one) compacts. The outcome is ``requested``, or
        ``already_requested`` when a request no check consumed yet was
        already recorded. A check that consumes the request and has nothing
        to compact publishes the ``requested_compaction_skipped`` event with
        its ``reason`` instead of ``compaction_started``. A session with no
        live runtime in the server is refused, never loaded or woken.
        """
        return await self._client._compact(self._id)  # noqa: SLF001

    async def archive(self) -> None:
        """Archive (remove) this session from the server."""
        await self._client._archive(self._id)  # noqa: SLF001


    async def inject_context(
        self,
        text: str,
        *,
        source: str | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        """Append one ordinary durable System message to this session."""
        return await self._client.inject_context(
            self._id,
            text,
            source=source,
            idempotency_key=idempotency_key,
        )

    async def send_external_event(
        self,
        event_type: str,
        payload: Any,
        *,
        blocks: list[ContentBlock] | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        """Append a durable external event input into this session runtime.

        ``idempotency_key`` makes a retry admit nothing new; see
        :meth:`MeerkatClient.send_external_event`.
        """
        return await self._client.send_external_event(
            self._id,
            event_type,
            payload,
            blocks=blocks,
            idempotency_key=idempotency_key,
        )

    async def send_peer_response_terminal(
        self,
        peer_id: PeerId,
        request_id: PeerCorrelationId,
        status: str,
        result: Any,
        *,
        display_name: str | None = None,
    ) -> dict[str, Any]:
        """Admit a correlated terminal peer response into this session runtime."""
        return await self._client.send_peer_response_terminal(
            self._id,
            peer_id,
            request_id,
            status,
            result,
            display_name=display_name,
        )

    async def history(
        self,
        *,
        offset: int = 0,
        limit: int | None = None,
    ) -> SessionHistory:
        """Read paginated transcript history for this session."""
        return await self._client.read_session_history(  # noqa: SLF001
            self._id,
            offset=offset,
            limit=limit,
        )

    async def transcript_revision(
        self,
        revision: str,
        *,
        offset: int = 0,
        limit: int | None = None,
    ) -> SessionTranscriptRevision:
        """Read paginated transcript history for a retained revision."""
        return await self._client.read_session_transcript_revision(  # noqa: SLF001
            self._id,
            revision,
            offset=offset,
            limit=limit,
        )

    async def transcript_revisions(
        self,
        *,
        offset: int | None = None,
        limit: int | None = None,
    ) -> SessionTranscriptRevisionList:
        """List retained transcript revision commits with the current head."""
        return await self._client.list_session_transcript_revisions(  # noqa: SLF001
            self._id,
            offset=offset,
            limit=limit,
        )

    async def fork_at(
        self,
        message_index: int,
        *,
        running_behavior: TranscriptEditRunningBehavior | None = None,
        tool_access_policy: WireToolAccessPolicy | dict[str, Any] | None = None,
        inherited_instructions: ForkInstructionPolicy | None = None,
    ) -> SessionForkResult:
        """Fork this idle session at a transcript message index."""
        return await self._client.fork_session_at(  # noqa: SLF001
            self._id,
            message_index,
            running_behavior=running_behavior,
            tool_access_policy=tool_access_policy,
            inherited_instructions=inherited_instructions,
        )

    async def fork_replace(
        self,
        message_index: int,
        replacement: TranscriptReplacement,
        *,
        running_behavior: TranscriptEditRunningBehavior | None = None,
        tool_access_policy: WireToolAccessPolicy | dict[str, Any] | None = None,
        inherited_instructions: ForkInstructionPolicy | None = None,
    ) -> SessionForkResult:
        """Fork this idle session and apply a typed transcript replacement."""
        return await self._client.fork_session_replace(  # noqa: SLF001
            self._id,
            message_index,
            replacement,
            running_behavior=running_behavior,
            tool_access_policy=tool_access_policy,
            inherited_instructions=inherited_instructions,
        )

    async def rewrite_transcript(
        self,
        selection: TranscriptRewriteSelection,
        replacement: list[TranscriptRewriteInputMessage],
        reason: TranscriptRewriteReason,
        *,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
        running_behavior: TranscriptEditRunningBehavior | None = None,
    ) -> SessionTranscriptRewriteResult:
        """Commit a typed same-session transcript rewrite."""
        return await self._client.rewrite_session_transcript(  # noqa: SLF001
            self._id,
            selection,
            replacement,
            reason,
            actor=actor,
            expected_parent_revision=expected_parent_revision,
            running_behavior=running_behavior,
        )

    async def update_system_prompt(
        self,
        key: str,
        content: str,
        *,
        expected_version: int | None = None,
        target_message_index: int | None = None,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
    ) -> SystemPromptUpdateResult:
        """Explicitly replace one durable versioned system-prompt key."""
        return await self._client.update_system_prompt(  # noqa: SLF001
            self._id,
            key,
            content,
            expected_version=expected_version,
            target_message_index=target_message_index,
            actor=actor,
            expected_parent_revision=expected_parent_revision,
        )

    async def activate_instruction(
        self,
        activation: InstructionActivationRequest,
    ) -> InstructionActivationReceipt:
        """Activate one immutable instruction revision at a safe boundary."""
        return await self._client.activate_instruction(self._id, activation)  # noqa: SLF001

    async def instruction_activations(
        self,
        *,
        namespace: str | None = None,
        key: str | None = None,
        offset: int | None = None,
        limit: int = 100,
    ) -> InstructionActivationReadPage:
        """Read authoritative durable activation records."""
        return await self._client.instruction_activations(  # noqa: SLF001
            self._id,
            namespace=namespace,
            key=key,
            offset=offset,
            limit=limit,
        )

    async def set_instruction(
        self,
        namespace: str,
        key: str,
        revision: int,
        body: str,
        *,
        content_sha256: str | None = None,
    ) -> SessionInstructionWriteResult:
        """Record one operator instruction of this session: the slot's body
        at a revision, applied at the session's next fresh run start."""
        return await self._client.set_session_instruction(  # noqa: SLF001
            self._id,
            namespace,
            key,
            revision,
            body,
            content_sha256=content_sha256,
        )

    async def revoke_instruction(
        self, namespace: str, key: str, revision: int
    ) -> SessionInstructionWriteResult:
        """Revoke one operator instruction of this session at a higher
        revision."""
        return await self._client.revoke_session_instruction(  # noqa: SLF001
            self._id, namespace, key, revision
        )

    async def instruction_status(self) -> SessionInstructionStatus:
        """Read this session's committed operator-instruction state."""
        return await self._client.session_instruction_status(self._id)  # noqa: SLF001

    async def guidance_status(self) -> SessionGuidanceStatus:
        """Read where this session stands with each guidance the product
        gives it."""
        return await self._client.session_guidance_status(self._id)  # noqa: SLF001

    async def subscribe_events(self) -> EventSubscription:
        """Open a standalone session-wide event subscription."""
        return await self._client.subscribe_session_events(self._id)  # noqa: SLF001

    async def restore_transcript_revision(
        self,
        revision: str,
        reason: TranscriptRewriteReason,
        *,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
        running_behavior: TranscriptEditRunningBehavior | None = None,
    ) -> SessionTranscriptRewriteResult:
        """Commit a typed rewrite that restores a retained transcript revision."""
        return await self._client.restore_session_transcript_revision(  # noqa: SLF001
            self._id,
            revision,
            reason,
            actor=actor,
            expected_parent_revision=expected_parent_revision,
            running_behavior=running_behavior,
        )

    # -- Skills convenience ------------------------------------------------

    async def invoke_skill(
        self,
        skill_ref: SkillRef,
        prompt: str | list[ContentBlock],
    ) -> RunResult:
        """Invoke a skill in this session.

        Sends the structured ``skill_refs`` parameter to the runtime.
        """
        self._client.require_capability("skills")
        canonical = _normalize_skill_ref(skill_ref)
        return await self.turn(
            prompt,
            skill_refs=[canonical],
        )

    # -- Comms convenience -------------------------------------------------

    async def send(self, **kwargs: Any) -> CommsSendResult:
        """Send a comms command scoped to this session."""
        kwargs.pop("session_id", None)
        return await self._client._send(self._id, **kwargs)  # noqa: SLF001

    async def peers(self) -> list[dict[str, Any]]:
        """List peers visible to this session's comms runtime."""
        result = await self._client._peers(self._id)  # noqa: SLF001
        return result["peers"]

    # -- Dunder ------------------------------------------------------------

    def __repr__(self) -> str:
        ref = f" ref={self._ref!r}" if self._ref else ""
        return f"<Session id={self._id!r}{ref}>"


class DeferredSession:
    """A session created with ``initial_turn="deferred"``.

    Unlike :class:`Session`, no first turn has been executed yet. Use
    :meth:`start_turn` to run the first turn, which returns a
    :class:`~meerkat.RunResult`.

    Example::

        deferred = await client.create_deferred_session(
            "Summarise this repo",
            model="claude-sonnet-5-5",
        )
        result = await deferred.start_turn("Begin analysis")
    """

    __slots__ = ("_client", "_id", "_ref")

    def __init__(
        self,
        client: MeerkatClient,
        session_id: str,
        session_ref: str | None = None,
    ) -> None:
        self._client = client
        self._id = session_id
        self._ref = session_ref

    @property
    def id(self) -> str:
        """The stable UUID for this session."""
        return self._id

    @property
    def ref(self) -> str | None:
        """Optional human-readable session reference."""
        return self._ref

    async def start_turn(
        self,
        prompt: str | list[ContentBlock],
        *,
        injected_context: list[str | list[ContentBlock]] | None = None,
        transient_turn_context: str | None = None,
        skill_refs: list[SkillRef] | None = None,
        turn_tool_overlay: PublicTurnToolOverlay | None = None,
        additional_instructions: list[str] | None = None,
        keep_alive: bool | None = None,
        model: str | None = None,
        provider: str | None = None,
        self_hosted_server_id: str | None = None,
        max_tokens: int | None = None,
        system_prompt: str | None = None,
        output_schema: dict[str, Any] | None = None,
        structured_output_retries: int | None = None,
        provider_params: dict[str, Any] | None = None,
        reasoning_effort: ReasoningEffortLevel | dict[str, str] | None = None,
        auth_binding: TurnAuthBindingOverride | None = None,
    ) -> RunResult:
        """Run the first turn on this deferred session.

        Accepts per-turn overrides (model, provider, etc.) that are applied
        before the session is materialized. Returns a :class:`~meerkat.RunResult`.
        """
        return await self._client._start_turn(  # noqa: SLF001
            self._id,
            prompt,
            injected_context=injected_context,
            transient_turn_context=transient_turn_context,
            skill_refs=skill_refs,
            turn_tool_overlay=turn_tool_overlay,
            additional_instructions=additional_instructions,
            keep_alive=keep_alive,
            model=model,
            provider=provider,
            self_hosted_server_id=self_hosted_server_id,
            max_tokens=max_tokens,
            system_prompt=system_prompt,
            output_schema=output_schema,
            structured_output_retries=structured_output_retries,
            provider_params=provider_params,
            reasoning_effort=reasoning_effort,
            auth_binding=auth_binding,
        )

    async def interrupt(self) -> None:
        """Cancel the currently running turn, if any."""
        await self._client._interrupt(self._id)  # noqa: SLF001

    async def stop_run(self, run_id: str, *, reason: str) -> StopRunResult:
        """Stop one exact run and terminalize every input bound to it.

        ``run_id`` comes from the ``run_started`` event (``identity.run_id``).
        Unlike :meth:`interrupt`, a durable steer that already joined the run
        is cancelled with it instead of taking a follow-up turn. A stale
        ``run_id`` returns a ``not_current`` receipt and touches nothing.
        """
        return await self._client._stop_run(self._id, run_id, reason)  # noqa: SLF001

    async def recall_input(
        self,
        *,
        input_id: str | None = None,
        idempotency_key: str | None = None,
    ) -> RecallInputResult:
        """Withdraw one input of this session, only while it is still queued.

        Name the input by the ``input_id`` its submit answered, or by the
        ``idempotency_key`` it was submitted under (exactly one). The answer's
        ``recall["outcome"]`` is ``abandoned``, ``not_queued`` (a run holds
        the input: nothing was touched and the run is not interrupted) or
        ``already_terminal``. An input this session does not hold is refused
        as invalid params.
        """
        return await self._client._recall_input(  # noqa: SLF001
            self._id, input_id=input_id, idempotency_key=idempotency_key
        )

    async def no_action_record(
        self, *, run_id: str | None = None
    ) -> WireNoActionRecord | None:
        """Read this session's record of a run that ended by declaring no action.

        The answer is the record, with the id of its run (``run_id``) beside
        the declared ``reason``, or ``None`` when nothing is on record for
        the question asked. A session whose first turn has not run holds no
        record and answers ``None``. See :meth:`Session.no_action_record`.
        """
        return await self._client.no_action_record(self._id, run_id=run_id)

    async def compact(self) -> CompactSessionResult:
        """Ask this session's next compaction check to compact.

        The session is not rebuilt and its compaction thresholds do not
        change: the check before its next model request (in the running turn,
        or in the next one) compacts. The outcome is ``requested``, or
        ``already_requested`` when a request no check consumed yet was
        already recorded. A check that consumes the request and has nothing
        to compact publishes the ``requested_compaction_skipped`` event with
        its ``reason`` instead of ``compaction_started``. A deferred session
        has no runtime until its first turn registers it: until then the
        call is refused with ``-32003`` (session not running), and it never
        loads or wakes the session.
        """
        return await self._client._compact(self._id)  # noqa: SLF001

    async def archive(self) -> None:
        """Archive (remove) this session from the server."""
        await self._client._archive(self._id)  # noqa: SLF001


    async def inject_context(
        self,
        text: str,
        *,
        source: str | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        """Append one ordinary durable System message to this session."""
        return await self._client.inject_context(
            self._id,
            text,
            source=source,
            idempotency_key=idempotency_key,
        )

    async def send_external_event(
        self,
        event_type: str,
        payload: Any,
        *,
        blocks: list[ContentBlock] | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        """Append a durable external event input into this deferred session.

        ``idempotency_key`` makes a retry admit nothing new; see
        :meth:`MeerkatClient.send_external_event`.
        """
        return await self._client.send_external_event(
            self._id,
            event_type,
            payload,
            blocks=blocks,
            idempotency_key=idempotency_key,
        )

    async def send_peer_response_terminal(
        self,
        peer_id: PeerId,
        request_id: PeerCorrelationId,
        status: str,
        result: Any,
        *,
        display_name: str | None = None,
    ) -> dict[str, Any]:
        """Admit a correlated terminal peer response into this deferred session."""
        return await self._client.send_peer_response_terminal(
            self._id,
            peer_id,
            request_id,
            status,
            result,
            display_name=display_name,
        )

    async def history(
        self,
        *,
        offset: int = 0,
        limit: int | None = None,
    ) -> SessionHistory:
        """Read paginated transcript history for this deferred session."""
        return await self._client.read_session_history(  # noqa: SLF001
            self._id,
            offset=offset,
            limit=limit,
        )

    async def transcript_revision(
        self,
        revision: str,
        *,
        offset: int = 0,
        limit: int | None = None,
    ) -> SessionTranscriptRevision:
        """Read paginated transcript history for a retained revision."""
        return await self._client.read_session_transcript_revision(  # noqa: SLF001
            self._id,
            revision,
            offset=offset,
            limit=limit,
        )

    async def transcript_revisions(
        self,
        *,
        offset: int | None = None,
        limit: int | None = None,
    ) -> SessionTranscriptRevisionList:
        """List retained transcript revision commits with the current head."""
        return await self._client.list_session_transcript_revisions(  # noqa: SLF001
            self._id,
            offset=offset,
            limit=limit,
        )

    async def fork_at(
        self,
        message_index: int,
        *,
        running_behavior: TranscriptEditRunningBehavior | None = None,
        tool_access_policy: WireToolAccessPolicy | dict[str, Any] | None = None,
        inherited_instructions: ForkInstructionPolicy | None = None,
    ) -> SessionForkResult:
        """Fork this idle session at a transcript message index."""
        return await self._client.fork_session_at(  # noqa: SLF001
            self._id,
            message_index,
            running_behavior=running_behavior,
            tool_access_policy=tool_access_policy,
            inherited_instructions=inherited_instructions,
        )

    async def fork_replace(
        self,
        message_index: int,
        replacement: TranscriptReplacement,
        *,
        running_behavior: TranscriptEditRunningBehavior | None = None,
        tool_access_policy: WireToolAccessPolicy | dict[str, Any] | None = None,
        inherited_instructions: ForkInstructionPolicy | None = None,
    ) -> SessionForkResult:
        """Fork this idle session and apply a typed transcript replacement."""
        return await self._client.fork_session_replace(  # noqa: SLF001
            self._id,
            message_index,
            replacement,
            running_behavior=running_behavior,
            tool_access_policy=tool_access_policy,
            inherited_instructions=inherited_instructions,
        )

    async def rewrite_transcript(
        self,
        selection: TranscriptRewriteSelection,
        replacement: list[TranscriptRewriteInputMessage],
        reason: TranscriptRewriteReason,
        *,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
        running_behavior: TranscriptEditRunningBehavior | None = None,
    ) -> SessionTranscriptRewriteResult:
        """Commit a typed same-session transcript rewrite."""
        return await self._client.rewrite_session_transcript(  # noqa: SLF001
            self._id,
            selection,
            replacement,
            reason,
            actor=actor,
            expected_parent_revision=expected_parent_revision,
            running_behavior=running_behavior,
        )

    async def update_system_prompt(
        self,
        key: str,
        content: str,
        *,
        expected_version: int | None = None,
        target_message_index: int | None = None,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
    ) -> SystemPromptUpdateResult:
        """Explicitly replace one durable versioned system-prompt key."""
        return await self._client.update_system_prompt(  # noqa: SLF001
            self._id,
            key,
            content,
            expected_version=expected_version,
            target_message_index=target_message_index,
            actor=actor,
            expected_parent_revision=expected_parent_revision,
        )

    async def restore_transcript_revision(
        self,
        revision: str,
        reason: TranscriptRewriteReason,
        *,
        actor: str | None = None,
        expected_parent_revision: str | None = None,
        running_behavior: TranscriptEditRunningBehavior | None = None,
    ) -> SessionTranscriptRewriteResult:
        """Commit a typed rewrite that restores a retained transcript revision."""
        return await self._client.restore_session_transcript_revision(  # noqa: SLF001
            self._id,
            revision,
            reason,
            actor=actor,
            expected_parent_revision=expected_parent_revision,
            running_behavior=running_behavior,
        )

    def __repr__(self) -> str:
        ref = f" ref={self._ref!r}" if self._ref else ""
        return f"<DeferredSession id={self._id!r}{ref}>"
